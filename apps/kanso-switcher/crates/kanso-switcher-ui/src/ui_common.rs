//! Shared low-level GTK3 / Cairo / icon utilities used by both the classic
//! horizontal switcher and the from-scratch vertical list switcher.

use crate::layer_shell::Edge;
use gtk::cairo::{self, Operator};
use gtk::gdk::EventMask;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, IconLookupFlags, IconTheme, Label, Orientation,
    Window,
};
use kanso_switcher_core::icon::DesktopIconIndex;
use kanso_switcher_core::model::WindowEntry;
use kanso_ui as ui;
use std::collections::HashMap;
use std::path::Path;

/// Render a realized widget cleanly into a HiDPI offscreen Cairo `ImageSurface`
/// at its current logical allocation size so it can collapse and fade out without scaling.
pub fn snapshot_widget(
    widget: &impl IsA<gtk::Widget>,
    scale_factor: i32,
) -> Option<(cairo::ImageSurface, i32, i32)> {
    let alloc = widget.allocation();
    let w = alloc.width();
    let h = alloc.height();
    if w <= 0 || h <= 0 {
        return None;
    }
    let scale = scale_factor.max(1);
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w * scale, h * scale).ok()?;
    surface.set_device_scale(f64::from(scale), f64::from(scale));
    let cr = cairo::Context::new(&surface).ok()?;
    cr.set_operator(Operator::Clear);
    let _ = cr.paint();
    cr.set_operator(Operator::Over);
    widget.draw(&cr);
    drop(cr);
    surface.flush();
    Some((surface, w, h))
}

pub fn cairo_rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.clamp(0.0, (w.min(h)) * 0.5);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn lookup_accent_rgba(area: &DrawingArea) -> (f64, f64, f64) {
    let ctx = area.style_context();
    for name in ["kanso_accent", "accent_bg_color", "theme_selected_bg_color"] {
        if let Some(rgba) = ctx.lookup_color(name) {
            return (rgba.red(), rgba.green(), rgba.blue());
        }
    }
    (0.894, 0.894, 0.906)
}

// GTK uses the destination style for transitions. Snap both ends of a step,
// then restore the ordinary hover fade on the next pointer crossing.
pub fn set_item_selected(item: &GtkBox, selected: bool) {
    let ctx = item.style_context();
    if ctx.has_class("selected") == selected {
        return;
    }
    ctx.add_class("instant-selection");
    if selected {
        ctx.add_class("selected");
    } else {
        ctx.remove_class("selected");
    }
    // Queue damage immediately so a synchronous `flush_window_paint` commits
    // the highlight change without waiting for GTK3's next frame-clock tick.
    item.queue_draw();
}

pub fn set_item_hovered(item: &GtkBox, hovered: bool) {
    let ctx = item.style_context();
    ctx.remove_class("instant-selection");
    if hovered {
        ctx.add_class("hovered");
    } else {
        ctx.remove_class("hovered");
    }
}

pub fn set_event_window_pointer(window: Option<&gtk::gdk::Window>, pointer: bool) {
    if let Some(window) = window {
        if pointer {
            let cursor = gtk::gdk::Cursor::from_name(&window.display(), "pointer");
            window.set_cursor(cursor.as_ref());
        } else {
            window.set_cursor(None);
        }
    }
}

pub fn animations_enabled(widget: &impl IsA<gtk::Widget>) -> bool {
    widget
        .settings()
        .is_some_and(|s| s.is_gtk_enable_animations())
}

pub fn window_accessible_name(win: &WindowEntry) -> String {
    let title = win.display_title().replace(['\r', '\n', '\t'], " ");
    let app = win.app_id.trim();
    let mut name = if !app.is_empty()
        && app != "nil"
        && !title
            .to_ascii_lowercase()
            .contains(&app.to_ascii_lowercase())
    {
        format!("{title} — {app}")
    } else {
        title
    };
    if win.minimized {
        name.push_str(" (minimized)");
    }
    name
}

pub fn nav_action_label(edge: Edge, count: usize) -> String {
    let direction = match edge {
        Edge::Left => "to the left",
        Edge::Right => "to the right",
        Edge::Top => "above",
        Edge::Bottom => "below",
    };
    match count {
        0 => format!("Show windows {direction}"),
        1 => format!("Show 1 more window {direction}"),
        n => format!("Show {n} more windows {direction}"),
    }
}

pub fn lookup_token_rgba(
    area: &DrawingArea,
    token: &str,
    fallback: (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    area.style_context()
        .lookup_color(token)
        .map(|rgba| (rgba.red(), rgba.green(), rgba.blue(), rgba.alpha()))
        .unwrap_or(fallback)
}

/// In-memory `(app_id, size_px)` `GdkPixbuf` cache so repeated `Alt+Tab` opens
/// never re-read or re-rasterize icons from disk unless the icon theme or
/// `.desktop` index reloads.
#[derive(Default)]
pub struct IconCache {
    entries: HashMap<(String, i32), Option<Pixbuf>>,
    fallbacks: HashMap<i32, Option<Pixbuf>>,
}

impl IconCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.fallbacks.clear();
    }

    pub fn warm(
        &mut self,
        app_id: &str,
        icon_index: &DesktopIconIndex,
        config: &kanso_switcher_core::config::SwitcherConfig,
    ) {
        use kanso_switcher_core::config::SwitcherLayoutMode;
        // Bound speculative work for clients that change IDs frequently.
        // Only the normal on-demand path may look up an app ID as a file.
        if self.entries.len() >= 128 || app_id.contains('/') {
            return;
        }
        let theme = IconTheme::default();
        let mut load = |size| {
            self.pixbuf_for_app(app_id, icon_index, theme.as_ref(), size);
        };
        match config.layout_mode {
            SwitcherLayoutMode::Vertical => load(config.vertical_icon_size_px),
            SwitcherLayoutMode::Horizontal => {
                load(config.icon_size_px);
                load(48);
            }
        }
    }

    pub fn pixbuf_for_app(
        &mut self,
        app_id: &str,
        icon_index: &DesktopIconIndex,
        theme: Option<&IconTheme>,
        size: i32,
    ) -> Option<Pixbuf> {
        let key = (app_id.trim().to_ascii_lowercase(), size);
        if let Some(cached) = self.entries.get(&key) {
            if let Some(pb) = cached {
                return Some(pb.clone());
            }
            return self.fallback_pixbuf(theme, size);
        }

        let candidates = icon_index.icon_candidates(app_id);
        let loaded = load_app_icon_pixbuf_no_fallback(&candidates, theme, size);
        let result = loaded.clone();
        self.entries.insert(key, loaded);
        result.or_else(|| self.fallback_pixbuf(theme, size))
    }

    fn fallback_pixbuf(&mut self, theme: Option<&IconTheme>, size: i32) -> Option<Pixbuf> {
        if let Some(cached) = self.fallbacks.get(&size) {
            return cached.clone();
        }
        let loaded = load_fallback_pixbuf(theme, size);
        self.fallbacks.insert(size, loaded.clone());
        loaded
    }
}

fn load_app_icon_pixbuf_no_fallback(
    candidates: &[String],
    theme: Option<&IconTheme>,
    size: i32,
) -> Option<Pixbuf> {
    for spec in candidates {
        let p = Path::new(spec);
        if p.is_absolute() && p.is_file() {
            if let Ok(pb) = Pixbuf::from_file_at_scale(p, size, size, true) {
                return Some(pb);
            }
        }
        if let Some(theme) = theme {
            if let Ok(Some(pb)) = theme.load_icon(spec, size, IconLookupFlags::FORCE_SIZE) {
                return Some(pb);
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                if stem != spec {
                    if let Ok(Some(pb)) = theme.load_icon(stem, size, IconLookupFlags::FORCE_SIZE) {
                        return Some(pb);
                    }
                }
            }
        }
    }
    None
}

fn load_fallback_pixbuf(theme: Option<&IconTheme>, size: i32) -> Option<Pixbuf> {
    if let Some(theme) = theme {
        for fallback in [
            "application-x-executable",
            "window",
            "preferences-system-windows",
        ] {
            if let Ok(Some(pb)) = theme.load_icon(fallback, size, IconLookupFlags::FORCE_SIZE) {
                return Some(pb);
            }
        }
    }
    None
}

pub fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = gtk::prelude::WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

/// Prevent an active `Layer::Overlay` switcher window from ever entering GTK's
/// `:backdrop` state so `wl_keyboard.enter` after Frame 1 never triggers a
/// redundant full-viewport restyle and repaint that stalls the next tap.
pub fn suppress_window_backdrop(window: &Window) {
    window.unset_state_flags(gtk::StateFlags::BACKDROP);
    window.connect_state_flags_changed(|w, _| {
        if w.state_flags().contains(gtk::StateFlags::BACKDROP) {
            w.unset_state_flags(gtk::StateFlags::BACKDROP);
        }
    });
}

/// Flush pending Wayland requests after a selection step.
pub fn flush_window_paint(window: &Window) {
    if !window.is_visible() || !window.is_mapped() {
        return;
    }
    if let Some(disp) = gtk::gdk::Display::default() {
        disp.flush();
    }
}

/// Toggle Wayland pointer input passthrough on a top-level GTK3 window.
///
/// Setting an empty Cairo region makes the surface invisible to Wayfire's pointer
/// hit-testing so an active `wl_data_device` drag grab stays alive on the real
/// underlying windows when the switcher maps and unmaps.
pub fn set_window_input_passthrough(window: &Window, passthrough: bool) {
    if passthrough {
        let empty = cairo::Region::create();
        window.input_shape_combine_region(Some(&empty));
    } else {
        window.input_shape_combine_region(None);
    }
}

/// Returns true if GDK marked `ev` as an emulated legacy discrete scroll event
/// paired with a `ScrollDirection::Smooth` event from the same Wayland pointer frame.
pub fn is_emulated_scroll_event(ev: &gtk::gdk::EventScroll) -> bool {
    unsafe { gtk::gdk::ffi::gdk_event_get_pointer_emulated(ev.as_ptr()) != 0 }
}

/// The two layouts use different hit areas, but share the same quiet action
/// and overflow semantics. The switcher owns arrow keys and Alt release.
pub fn build_nav_button(edge: Edge) -> (Button, Label) {
    let symbol = match edge {
        Edge::Left => "go-previous-symbolic",
        Edge::Right => "go-next-symbolic",
        Edge::Top => "go-up-symbolic",
        Edge::Bottom => "go-down-symbolic",
    };
    let vertical = matches!(edge, Edge::Top | Edge::Bottom);
    let btn = ui::action_button(Button::new(), ui::Action::Quiet);
    btn.set_can_focus(false);
    btn.set_hexpand(vertical);
    btn.set_halign(if vertical { Align::Fill } else { Align::Center });
    btn.set_valign(Align::Center);
    btn.add_events(
        EventMask::BUTTON_PRESS_MASK
            | EventMask::ENTER_NOTIFY_MASK
            | EventMask::LEAVE_NOTIFY_MASK
            | EventMask::SCROLL_MASK
            | EventMask::SMOOTH_SCROLL_MASK,
    );
    btn.style_context().add_class("instant-nav");
    if vertical {
        btn.style_context().add_class("ku-compact");
        btn.style_context().add_class("kanso-vswitcher-nav-btn");
    } else {
        btn.style_context().add_class("kanso-switcher-nav-btn");
    }
    btn.connect_enter_notify_event(|w, ev| {
        if ev.detail() != gtk::gdk::NotifyType::Inferior {
            w.style_context().remove_class("instant-nav");
        }
        gtk::glib::Propagation::Proceed
    });
    btn.connect_leave_notify_event(|w, ev| {
        if ev.detail() != gtk::gdk::NotifyType::Inferior {
            w.style_context().remove_class("instant-nav");
        }
        gtk::glib::Propagation::Proceed
    });
    let hbox = GtkBox::new(Orientation::Horizontal, if vertical { 8 } else { 6 });
    hbox.set_halign(Align::Center);
    hbox.set_valign(Align::Center);
    let icon = ui::icon(symbol);
    icon.set_pixel_size(if vertical { 22 } else { 44 });
    let count = ui::label(
        "",
        if vertical {
            "kanso-subtitle"
        } else {
            "kanso-title-2"
        },
    );
    if edge == Edge::Right {
        hbox.add(&count);
        hbox.add(&icon);
    } else {
        hbox.add(&icon);
        hbox.add(&count);
    }
    btn.add(&hbox);
    set_nav_indicator(&btn, &count, edge, 0);
    (btn, count)
}

pub fn set_nav_indicator(btn: &Button, count_label: &Label, edge: Edge, count: usize) {
    let ctx = btn.style_context();
    let is_empty = count == 0;
    let was_empty = ctx.has_class("empty");
    let next_text = if count > 0 {
        count.to_string()
    } else {
        String::new()
    };
    if was_empty == is_empty && count_label.text().as_str() == next_text.as_str() {
        return;
    }

    let description = nav_action_label(edge, count);
    if was_empty != is_empty {
        // Snap empty/disabled visibility changes so keyboard scrolling never starts a
        // 120ms CSS transition on the nav buttons that locks Wayland's frame callback.
        ctx.add_class("instant-nav");
    }
    if count > 0 {
        count_label.set_text(&next_text);
        ctx.remove_class("empty");
        btn.set_tooltip_text(Some(&description));
    } else {
        count_label.set_text("");
        ctx.add_class("empty");
        btn.set_tooltip_text(None);
    }
    if let Some(accessible) = btn.accessible() {
        accessible.set_name(&description);
    }
    btn.set_sensitive(count > 0);
}

/// Pre-rasterize symbolic overflow nav icons and a tiny font glyph sample at daemon
/// startup so `librsvg`, FreeType, and GTK's icon pipeline are warm before the first paint.
pub fn warm_nav_icons(buttons: &[(&Button, Edge)]) {
    if let Some(theme) = IconTheme::default() {
        for &(btn, edge) in buttons {
            let (symbol, size) = match edge {
                Edge::Left => ("go-previous-symbolic", 44),
                Edge::Right => ("go-next-symbolic", 44),
                Edge::Top => ("go-up-symbolic", 22),
                Edge::Bottom => ("go-down-symbolic", 22),
            };
            let scale = btn.scale_factor().max(1);
            if let Some(info) =
                theme.lookup_icon_for_scale(symbol, size, scale, IconLookupFlags::FORCE_SIZE)
            {
                let _ = info.load_symbolic_for_context(&btn.style_context());
            } else {
                let _ = theme.load_icon(symbol, size, IconLookupFlags::FORCE_SIZE);
            }
        }
    }
    if let Some(&(btn, _)) = buttons.first() {
        if let Ok(surface) = cairo::ImageSurface::create(cairo::Format::ARgb32, 32, 32) {
            if let Ok(cr) = cairo::Context::new(&surface) {
                let layout = btn.create_pango_layout(Some("Ag0123456789"));
                gtk::render_layout(&btn.style_context(), &cr, 0.0, 0.0, &layout);
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn assert_selection_fill(item: &GtkBox, selected: bool) {
    let ctx = item.style_context();
    let fill = ctx
        .style_property_for_state("background-color", ctx.state())
        .get::<gtk::gdk::RGBA>()
        .unwrap();
    if selected {
        assert_eq!(fill, ctx.lookup_color("kanso_active").unwrap());
    } else {
        assert_eq!(fill.alpha(), 0.0, "previous highlight still visible");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_switcher_core::model::WindowGeometry;

    #[test]
    fn nav_action_label_formats_singular_plural_and_empty_counts() {
        assert_eq!(nav_action_label(Edge::Left, 0), "Show windows to the left");
        assert_eq!(
            nav_action_label(Edge::Right, 1),
            "Show 1 more window to the right"
        );
        assert_eq!(nav_action_label(Edge::Top, 4), "Show 4 more windows above");
        assert_eq!(
            nav_action_label(Edge::Bottom, 2),
            "Show 2 more windows below"
        );
    }

    #[test]
    fn window_accessible_name_includes_title_distinct_app_and_minimized_state() {
        let mut win = WindowEntry {
            id: 1,
            app_id: "foot".into(),
            title: "Shell".into(),
            output_id: 1,
            output_name: "DP-1".into(),
            geometry: WindowGeometry::default(),
            last_focus_timestamp: 1,
            activated: false,
            minimized: false,
            sticky: false,
            fullscreen: false,
            wset_index: 1,
            icon_name: None,
        };
        assert_eq!(window_accessible_name(&win), "Shell — foot");
        win.minimized = true;
        assert_eq!(window_accessible_name(&win), "Shell — foot (minimized)");
        win.title = "Mozilla Firefox".into();
        win.app_id = "firefox".into();
        win.minimized = false;
        assert_eq!(window_accessible_name(&win), "Mozilla Firefox");
    }

    fn assert_icons_warmed_for_layout() {
        use kanso_switcher_core::config::{SwitcherConfig, SwitcherLayoutMode};
        let mut cache = IconCache::new();
        let index = DesktopIconIndex::default();
        let mut config = SwitcherConfig::default();
        cache.warm("/untrusted/path", &index, &config);
        assert!(cache.entries.is_empty());
        cache.warm("Foot", &index, &config);
        assert!(cache
            .entries
            .contains_key(&("foot".into(), config.vertical_icon_size_px)));
        cache.clear();
        config.layout_mode = SwitcherLayoutMode::Horizontal;
        cache.warm("Foot", &index, &config);
        for size in [config.icon_size_px, 48] {
            assert!(cache.entries.contains_key(&("foot".into(), size)));
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn overflow_actions_keep_keyboard_ownership_and_hide_when_empty() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        assert_icons_warmed_for_layout();
        let _style = crate::style::create_provider(
            &kanso_switcher_core::paths::KansoSwitcherPaths::new(None),
        );
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let (button, count) = build_nav_button(edge);
            let host = gtk::OffscreenWindow::new();
            host.add(&button);
            host.show_all();
            let ctx = button.style_context();
            let vertical = matches!(edge, Edge::Top | Edge::Bottom);
            assert!(ctx.has_class("ku-quiet") && ctx.has_class("ku-pointer"));
            assert_eq!(ctx.has_class("ku-compact"), vertical);
            assert!(ctx.has_class("empty") && !button.is_sensitive());
            assert!(!button.can_focus());
            assert_eq!(button.tooltip_text(), None);
            assert_eq!(
                button
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some(nav_action_label(edge, 0).as_str())
            );
            assert!(
                !count.style_context().has_class("kanso-page-title"),
                "nav counter must not reuse single-per-page kanso-page-title"
            );
            assert!(count.style_context().has_class(if vertical {
                "kanso-subtitle"
            } else {
                "kanso-title-2"
            }));

            let (_, empty_h) = button.preferred_height();
            set_nav_indicator(&button, &count, edge, 9);
            assert!(button.is_sensitive() && !ctx.has_class("empty"));
            assert_eq!(count.text(), "9");
            let expected_desc = nav_action_label(edge, 9);
            assert_eq!(
                button.tooltip_text().as_deref(),
                Some(expected_desc.as_str())
            );
            assert_eq!(
                button
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some(expected_desc.as_str())
            );

            let (_, active_h) = button.preferred_height();
            if vertical {
                assert!(
                    active_h >= 30,
                    "vertical nav button compact height {active_h} < 30px"
                );
                let (_, label_h) = count.preferred_height();
                assert!(
                    active_h >= label_h,
                    "vertical nav button height {active_h} clips count label height {label_h}"
                );
                assert_eq!(
                    empty_h, active_h,
                    "vertical nav button height must stay stable when count changes"
                );
            }

            set_nav_indicator(&button, &count, edge, 0);
            assert!(ctx.has_class("empty") && !button.is_sensitive());
            assert_eq!(count.text(), "");
            assert_eq!(button.tooltip_text(), None);
            assert_eq!(
                button
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some(nav_action_label(edge, 0).as_str())
            );
            host.hide();
        }

        // Accent lookup returns resolved theme color or neutral grayscale (never Adwaita blue).
        let probe = DrawingArea::new();
        let (r, g, b) = lookup_accent_rgba(&probe);
        assert!(
            !((r - 0.208).abs() < 0.01 && (g - 0.518).abs() < 0.01 && (b - 0.894).abs() < 0.01),
            "accent fallback must not be Adwaita blue: ({r}, {g}, {b})"
        );

        // Both horizontal and vertical switcher scroll views keep the global 14px target.
        let hscroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        kanso_ui::style_scroll(&hscroll);
        hscroll.set_policy(gtk::PolicyType::Always, gtk::PolicyType::Never);
        hscroll.style_context().add_class("kanso-switcher-scroll");
        let wide = GtkBox::new(Orientation::Horizontal, 8);
        for i in 0..8 {
            let item = Label::new(Some(&format!("Window {i}")));
            item.set_size_request(120, 40);
            wide.add(&item);
        }
        hscroll.add(&wide);
        let hhost = gtk::OffscreenWindow::new();
        hhost.set_default_size(320, 80);
        hhost.add(&hscroll);
        hhost.show_all();
        hhost.check_resize();
        assert_eq!(hscroll.hscrollbar().unwrap().allocated_height(), 14);
        hhost.hide();

        let vscroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        kanso_ui::style_scroll(&vscroll);
        vscroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Always);
        vscroll.style_context().add_class("kanso-vswitcher-scroll");
        let tall = GtkBox::new(Orientation::Vertical, 4);
        for i in 0..12 {
            tall.add(&Label::new(Some(&format!("Window {i}"))));
        }
        vscroll.add(&tall);
        let vhost = gtk::OffscreenWindow::new();
        vhost.set_default_size(320, 120);
        vhost.add(&vscroll);
        vhost.show_all();
        vhost.check_resize();
        assert_eq!(vscroll.vscrollbar().unwrap().allocated_width(), 14);
        vhost.hide();

        // Exercise horizontal and vertical switcher RTL, accessibility, flat styling & reduced motion.
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(true);
        crate::horizontal::assert_horizontal_switcher_gtk_invariants();
        crate::vertical::assert_vertical_switcher_gtk_invariants();
    }
}

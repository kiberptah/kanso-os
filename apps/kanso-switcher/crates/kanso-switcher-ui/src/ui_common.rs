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

pub fn lookup_accent_rgba(area: &DrawingArea) -> (f64, f64, f64) {
    let ctx = area.style_context();
    for name in ["kanso_accent", "accent_bg_color", "theme_selected_bg_color"] {
        if let Some(rgba) = ctx.lookup_color(name) {
            return (rgba.red(), rgba.green(), rgba.blue());
        }
    }
    (0.208, 0.518, 0.894)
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
    let (symbol, action) = match edge {
        Edge::Left => ("go-previous-symbolic", "Show windows to the left"),
        Edge::Right => ("go-next-symbolic", "Show windows to the right"),
        Edge::Top => ("go-up-symbolic", "Show windows above"),
        Edge::Bottom => ("go-down-symbolic", "Show windows below"),
    };
    let vertical = matches!(edge, Edge::Top | Edge::Bottom);
    let btn = ui::action_button(Button::new(), ui::Action::Quiet);
    btn.set_can_focus(false);
    btn.set_hexpand(vertical);
    btn.set_halign(if vertical { Align::Fill } else { Align::Center });
    btn.set_valign(Align::Center);
    btn.add_events(
        EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
    );
    btn.style_context().add_class(if vertical {
        "kanso-vswitcher-nav-btn"
    } else {
        "kanso-switcher-nav-btn"
    });
    if let Some(accessible) = btn.accessible() {
        accessible.set_name(action);
    }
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
            "kanso-page-title"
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
    set_nav_indicator(&btn, &count, 0);
    (btn, count)
}

pub fn set_nav_indicator(btn: &Button, count_label: &Label, count: usize) {
    let ctx = btn.style_context();
    if count > 0 {
        count_label.set_text(&count.to_string());
        ctx.remove_class("empty");
    } else {
        count_label.set_text("");
        ctx.add_class("empty");
    }
    btn.set_sensitive(count > 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn overflow_actions_keep_keyboard_ownership_and_hide_when_empty() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let _style = crate::style::create_provider(
            &kanso_switcher_core::paths::KansoSwitcherPaths::new(None),
        );
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let (button, count) = build_nav_button(edge);
            let ctx = button.style_context();
            assert!(ctx.has_class("ku-quiet") && ctx.has_class("ku-pointer"));
            assert!(ctx.has_class("empty") && !button.is_sensitive());
            assert!(!button.can_focus());
            set_nav_indicator(&button, &count, 9);
            assert!(button.is_sensitive() && !ctx.has_class("empty"));
            assert_eq!(count.text(), "9");
            set_nav_indicator(&button, &count, 0);
            assert!(ctx.has_class("empty") && !button.is_sensitive());
            assert_eq!(count.text(), "");
        }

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
    }
}

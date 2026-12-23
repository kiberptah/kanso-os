use gtk::cairo::Context;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, IconLookupFlags, IconTheme, Image, Label, MenuItem, Orientation,
    SeparatorMenuItem, StyleContext,
};
use kanso_launcher_core::config::PinnedTileSize;
use kanso_launcher_core::model::LauncherItem;
use kanso_launcher_core::pinned::{GridDropPlan, PinnedBoardMetrics};
use std::collections::HashMap;
use std::f64::consts::FRAC_PI_2;
use std::path::Path;

/// Multi-size in-memory `GdkPixbuf` cache so list rows (small icon size),
/// small pinned tiles (same small icon size), and big pinned tiles (2x tile,
/// larger crisp icon) never re-read or re-rasterize icons from disk unless the
/// active icon theme or base icon size changes.
pub struct IconCache {
    startup: Option<std::collections::VecDeque<PendingIcon>>,
    base_icon_size_px: i32,
    entries: HashMap<(String, i32), Option<Pixbuf>>,
    fallbacks: HashMap<i32, Option<Pixbuf>>,
}

struct PendingIcon {
    image: gtk::glib::WeakRef<Image>,
    spec: Option<String>,
    size: i32,
}

impl IconCache {
    pub fn defer_startup_icons(&mut self) {
        self.startup = Some(Default::default());
    }

    pub fn load_next_icon(&mut self) -> bool {
        let Some(queue) = self.startup.as_mut() else {
            return false;
        };
        while let Some(job) = queue.pop_front() {
            if let Some(image) = job.image.upgrade() {
                self.fill_image(
                    &image,
                    job.spec.as_deref(),
                    IconTheme::default().as_ref(),
                    job.size,
                );
                return true;
            }
        }
        self.startup = None;
        false
    }

    pub fn new(base_icon_size_px: i32) -> Self {
        Self {
            startup: None,
            base_icon_size_px,
            entries: HashMap::new(),
            fallbacks: HashMap::new(),
        }
    }

    pub fn invalidate(&mut self, base_icon_size_px: i32) {
        self.base_icon_size_px = base_icon_size_px;
        self.entries.clear();
        self.fallbacks.clear();
    }

    /// Crisp icon size for small (`1x1`) pinned tiles, matching the taskbar's
    /// icon-to-border proportion (`1px` border + `4px` inner clearance per side).
    pub fn small_tile_icon_size(&self, tile_side_px: i32) -> i32 {
        (tile_side_px - 10).clamp(24, 64)
    }

    /// Crisp icon size for big (`2x2`) pinned tiles with title labels.
    pub fn big_tile_icon_size(&self) -> i32 {
        ((self.base_icon_size_px * 21) / 10).clamp(46, 62)
    }

    pub fn image_for(&mut self, icon_spec: Option<&str>, theme: Option<&IconTheme>) -> Image {
        self.image_for_size(icon_spec, theme, self.base_icon_size_px)
    }

    pub fn image_for_size(
        &mut self,
        icon_spec: Option<&str>,
        theme: Option<&IconTheme>,
        size_px: i32,
    ) -> Image {
        let size = size_px.clamp(16, 96);
        if let Some(spec) = icon_spec.map(str::trim).filter(|s| !s.is_empty()) {
            // GTK recolors symbolic icons for the current theme and row state.
            if spec.ends_with("-symbolic") && !spec.contains('/') {
                let image = kanso_ui::icon(spec);
                image.set_pixel_size(size);
                return image;
            }
        }
        let image = Image::new();
        if let Some(queue) = self.startup.as_mut() {
            // Keep row and tile geometry stable until the idle loader reaches us.
            image.set_size_request(size, size);
            queue.push_back(PendingIcon {
                image: image.downgrade(),
                spec: icon_spec.map(str::to_owned),
                size,
            });
        } else {
            self.fill_image(&image, icon_spec, theme, size);
        }
        image
    }

    fn fill_image(
        &mut self,
        image: &Image,
        icon_spec: Option<&str>,
        theme: Option<&IconTheme>,
        size: i32,
    ) {
        if let Some(spec) = icon_spec.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(pb) = self
                .entries
                .entry((spec.to_owned(), size))
                .or_insert_with(|| resolve_app_pixbuf(spec, theme, size))
            {
                image.set_from_pixbuf(Some(pb));
                return;
            }
        }

        let fallback_pb = self.fallbacks.entry(size).or_insert_with(|| {
            theme.and_then(|t| {
                t.load_icon(
                    "application-x-executable",
                    size,
                    IconLookupFlags::FORCE_SIZE,
                )
                .ok()
                .flatten()
            })
        });

        if let Some(pb) = fallback_pb {
            image.set_from_pixbuf(Some(pb));
            return;
        }

        image.set_from_icon_name(Some("application-x-executable"), gtk::IconSize::Dnd);
        image.set_pixel_size(size);
    }
}

/// Live tile widget placed inside the pinned `gtk::Fixed` canvas.
pub struct PinnedTileWidget {
    pub desktop_id: String,
    pub item: LauncherItem,
    pub size: PinnedTileSize,
    pub widget: GtkBox,
    pub x: i32,
    pub y: i32,
    pub side_px: i32,
}

impl PinnedTileWidget {
    pub fn contains_point(&self, px: f64, py: f64) -> bool {
        let x0 = f64::from(self.x);
        let y0 = f64::from(self.y);
        let s = f64::from(self.side_px);
        px >= x0 && px <= x0 + s && py >= y0 && py <= y0 + s
    }

    pub fn tooltip_text(&self) -> String {
        match self.item.subtitle.as_deref() {
            Some(sub) if !sub.trim().is_empty() => format!("{}\n{}", self.item.title, sub),
            _ => self.item.title.clone(),
        }
    }
}

/// RAII owner for a floating drag-preview tile placed inside `drag_overlay_fixed`.
/// Dropping it guarantees the widget is detached from its parent container even if
/// drag state is overwritten or unwound early, preventing permanently orphaned ghosts.
pub struct DragGhost {
    widget: GtkBox,
}

impl DragGhost {
    pub fn new(widget: GtkBox) -> Self {
        Self { widget }
    }

    pub fn widget(&self) -> &GtkBox {
        &self.widget
    }
}

impl Drop for DragGhost {
    fn drop(&mut self) {
        if let Some(parent) = self
            .widget
            .parent()
            .and_then(|p| p.downcast::<gtk::Container>().ok())
        {
            parent.remove(&self.widget);
            parent.queue_draw();
        }
    }
}

/// Active drag session state for a tile on the pinned Start board.
pub struct PinnedDragState {
    pub desktop_id: String,
    pub item: LauncherItem,
    pub size: PinnedTileSize,
    pub press_x: f64,
    pub press_y: f64,
    pub orig_x: i32,
    pub orig_y: i32,
    pub offset_x: f64,
    pub offset_y: f64,
    pub current_x: i32,
    pub current_y: i32,
    pub last_view_x: f64,
    pub last_view_y: f64,
    pub last_win_x: f64,
    pub last_win_y: f64,
    pub max_canvas_height: i32,
    pub dragging: bool,
    pub over_unpin_zone: bool,
    pub preview_plan: Option<GridDropPlan>,
    pub ghost_widget: Option<DragGhost>,
}

/// Active drag session state for an app row dragged from the All Apps list toward
/// the pinned Start board.
pub struct AppListDragState {
    pub item: LauncherItem,
    pub row_index: i32,
    pub size: PinnedTileSize,
    pub press_win_x: f64,
    pub press_win_y: f64,
    pub last_win_x: f64,
    pub last_win_y: f64,
    pub last_pinned_view_x: f64,
    pub last_pinned_view_y: f64,
    pub target_x: i32,
    pub target_y: i32,
    pub max_canvas_height: i32,
    pub dragging: bool,
    pub over_pinned: bool,
    pub preview_plan: Option<GridDropPlan>,
    pub ghost_widget: Option<DragGhost>,
}

/// Builds a non-Metro, soft rounded Kanso Acrylic pinned tile widget.
/// - `Small`: compact `1x1` square, icon-only at the current app-list icon size, no label.
/// - `Big`: `2x2` square (`2x` small + gap), larger crisp icon with left-aligned single-line
///   truncated label underneath.
pub fn build_pinned_tile_widget(
    item: &LauncherItem,
    size: PinnedTileSize,
    metrics: PinnedBoardMetrics,
    icon_theme: Option<&IconTheme>,
    icon_cache: &mut IconCache,
) -> GtkBox {
    let side = metrics.tile_size_px(size);
    let tile = GtkBox::new(Orientation::Vertical, 4);
    tile.set_size_request(side, side);
    tile.set_hexpand(false);
    tile.set_vexpand(false);
    tile.style_context().add_class("kanso-pinned-tile");
    if let Some(a) = tile.accessible() {
        a.set_name(&item.title);
        if let Some(sub) = item.subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
            a.set_description(sub);
        }
    }

    match size {
        PinnedTileSize::Small => {
            tile.style_context().add_class("kanso-pinned-tile-small");
            let small_px = icon_cache.small_tile_icon_size(side);
            let icon = icon_cache.image_for_size(item.icon.as_deref(), icon_theme, small_px);
            icon.set_halign(Align::Center);
            icon.set_valign(Align::Center);
            icon.set_hexpand(true);
            icon.set_vexpand(true);
            tile.pack_start(&icon, true, true, 0);
        }
        PinnedTileSize::Big => {
            tile.style_context().add_class("kanso-pinned-tile-big");
            let big_px = icon_cache.big_tile_icon_size();
            let icon = icon_cache.image_for_size(item.icon.as_deref(), icon_theme, big_px);
            icon.set_halign(Align::Center);
            icon.set_valign(Align::Center);
            icon.set_hexpand(true);
            icon.set_vexpand(true);

            // Constrain natural width to 1 char while filling the tile width so GtkFixed
            // never expands the 2x2 tile beyond `side x side` for long application names.
            let label = Label::new(Some(&item.title));
            label.set_halign(Align::Fill);
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_single_line_mode(true);
            label.set_ellipsize(EllipsizeMode::End);
            label.set_width_chars(1);
            label.set_max_width_chars(1);
            label.style_context().add_class("kanso-caption");
            label.style_context().add_class("kanso-pinned-tile-label");

            tile.pack_start(&icon, true, true, 0);
            tile.pack_end(&label, false, false, 0);
        }
    }

    tile
}

/// Builds a crisp Acrylic context-menu action item for Wayland `xdg_popup` `GtkMenu`s.
pub fn build_context_menu_item(icon_name: &str, label_text: &str, active: bool) -> MenuItem {
    build_context_menu_item_inner(icon_name, label_text, active, false)
}

/// Builds a destructive Acrylic context-menu action item (e.g., Uninstall).
pub fn build_danger_context_menu_item(icon_name: &str, label_text: &str) -> MenuItem {
    build_context_menu_item_inner(icon_name, label_text, false, true)
}

fn build_context_menu_item_inner(
    icon_name: &str,
    label_text: &str,
    active: bool,
    destructive: bool,
) -> MenuItem {
    let item = MenuItem::new();
    item.set_halign(Align::Fill);
    item.style_context().add_class("kanso-context-item");
    if active {
        item.style_context().add_class("active");
    }
    if destructive {
        item.style_context().add_class("kanso-context-item-danger");
    }

    let hbox = GtkBox::new(Orientation::Horizontal, 8);
    hbox.set_halign(Align::Fill);
    let icon = Image::from_icon_name(Some(icon_name), gtk::IconSize::Menu);
    icon.set_pixel_size(15);
    icon.set_halign(Align::Start);
    icon.style_context().add_class("kanso-context-item-icon");

    let label = Label::new(Some(label_text));
    label.set_halign(Align::Start);
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.style_context().add_class("kanso-body-medium");
    label.style_context().add_class("kanso-context-item-label");

    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&label, true, true, 0);
    item.add(&hbox);
    item
}

/// Builds a crisp Acrylic context-menu item that opens a styled submenu popup.
pub fn build_context_submenu_item(
    icon_name: &str,
    label_text: &str,
    items: Vec<MenuItem>,
) -> MenuItem {
    let submenu = kanso_ui::context_menu();
    submenu.style_context().add_class("kanso-context-menu");
    for child in items {
        submenu.append(&child);
    }
    submenu.show_all();

    let item = build_context_menu_item(icon_name, label_text, false);
    item.set_submenu(Some(&submenu));
    item
}

pub fn build_context_separator() -> SeparatorMenuItem {
    let sep = SeparatorMenuItem::new();
    sep.style_context().add_class("kanso-context-sep");
    sep
}

/// Draws subtle grid cell guides and the live accent drop-target preview behind pinned tiles
/// while a tile or app row is actively being dragged over the board in Grid mode.
pub fn draw_pinned_grid_overlay(
    cr: &Context,
    style_ctx: &StyleContext,
    metrics: PinnedBoardMetrics,
    canvas_height_px: i32,
    drag_size: PinnedTileSize,
    preview_plan: Option<&GridDropPlan>,
) {
    let cell_fill = style_ctx
        .lookup_color("kanso_control_bg")
        .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
        .unwrap_or((0.5, 0.5, 0.5, 0.045));
    let cell_border = style_ctx
        .lookup_color("kanso_subtle_border")
        .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
        .unwrap_or((0.5, 0.5, 0.5, 0.075));
    let drop_fill = style_ctx
        .lookup_color("kanso_active")
        .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
        .unwrap_or((0.894, 0.894, 0.906, 0.24));
    let drop_border = style_ctx
        .lookup_color("kanso_accent_edge")
        .map(|c| (c.red(), c.green(), c.blue(), c.alpha()))
        .unwrap_or((0.894, 0.894, 0.906, 0.55));

    let pitch = metrics.pitch_px().max(1);
    let visible_rows = ((canvas_height_px - metrics.padding_px) / pitch).max(6);
    let cell_side = f64::from(metrics.small_tile_px);

    // 1. Subtle rounded cell guide outlines across the visible grid.
    for row in 0..visible_rows {
        for col in 0..metrics.columns {
            let (x, y) = metrics.grid_to_px(col, row);
            rounded_rect_path(
                cr,
                f64::from(x) + 0.5,
                f64::from(y) + 0.5,
                cell_side - 1.0,
                cell_side - 1.0,
                9.0,
            );
            cr.set_source_rgba(cell_fill.0, cell_fill.1, cell_fill.2, cell_fill.3);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(cell_border.0, cell_border.1, cell_border.2, cell_border.3);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
    }

    // 2. Highlighted drop-target slot matching the exact resolved GridDropPlan.
    if let Some(plan) = preview_plan {
        let (col, row) = plan.destination_cell();
        let (x, y) = metrics.grid_to_px(col, row);
        let side = f64::from(metrics.tile_size_px(drag_size));
        let radius = if drag_size == PinnedTileSize::Big {
            12.0
        } else {
            10.0
        };

        rounded_rect_path(
            cr,
            f64::from(x) + 0.75,
            f64::from(y) + 0.75,
            side - 1.5,
            side - 1.5,
            radius,
        );
        cr.set_source_rgba(drop_fill.0, drop_fill.1, drop_fill.2, drop_fill.3);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(drop_border.0, drop_border.1, drop_border.2, drop_border.3);
        cr.set_line_width(1.5);
        let _ = cr.stroke();
    }
}

fn rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

// Some desktop entries include an extension on a theme name (e.g. foo.png).
// Try the exact name first, including for reverse-DNS application IDs.
pub(super) fn theme_icon_names(spec: &str) -> impl Iterator<Item = &str> {
    let stem = Path::new(spec).file_stem().and_then(|s| s.to_str());
    std::iter::once(spec).chain(stem.filter(|&s| s != spec))
}

fn resolve_app_pixbuf(spec: &str, theme: Option<&IconTheme>, size: i32) -> Option<Pixbuf> {
    let p = Path::new(spec);
    if p.is_absolute() && p.is_file() {
        if let Ok(pb) = Pixbuf::from_file_at_scale(p, size, size, true) {
            return Some(pb);
        }
    }

    let theme = theme?;
    theme_icon_names(spec).find_map(|name| {
        theme
            .load_icon(name, size, IconLookupFlags::FORCE_SIZE)
            .ok()
            .flatten()
    })
}

#[test]
#[ignore = "requires a GTK display"]
fn startup_icons_yield_and_skip_discarded_rows() {
    kanso_ui::foundation::assert_isolated_session();
    gtk::init().unwrap();
    let mut cache = IconCache::new(24);
    cache.defer_startup_icons();
    drop(cache.image_for(Some("discarded"), None));
    let first = cache.image_for(Some("application-x-executable"), None);
    let second = cache.image_for(Some("application-x-executable"), None);
    assert_eq!(first.width_request(), 24);
    assert!(first.pixbuf().is_none());
    assert!(cache.load_next_icon());
    assert!(first.pixbuf().is_some());
    assert!(second.pixbuf().is_none());
    assert!(cache.load_next_icon());
    assert_eq!(first.pixbuf(), second.pixbuf());
    assert!(!cache.load_next_icon());
    assert_eq!(cache.entries.len(), 1);
    assert_eq!(
        cache
            .image_for(Some("application-x-executable"), None)
            .pixbuf(),
        first.pixbuf()
    );
}

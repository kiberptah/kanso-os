use crate::pages::{make_card, make_page_scaffold, make_setting_row};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, FileChooserAction, FileChooserButton, FileFilter, Image, Label,
    Orientation, ScrolledWindow,
};
use kanso_settings_core::acrylic::{apply_wallpaper, read_current_wallpaper};
use kanso_settings_core::paths::KansoPaths;
use std::path::Path;
use std::rc::Rc;

pub fn build_wallpaper_page(paths: KansoPaths) -> ScrolledWindow {
    let (scrolled, body) = make_page_scaffold(
        "Wallpaper",
        "Applies smooth backdrop transitions via awww and keeps the lock screen synchronized.",
    );

    let current_wp = read_current_wallpaper(&paths);

    // ── Card 1: Active Wallpaper Preview ────────────────────────────────────
    let preview_card = make_card("Current Wallpaper", None);
    let preview_row = GtkBox::new(Orientation::Horizontal, 18);
    preview_row.set_valign(Align::Center);

    let preview_img = Image::new();
    preview_img
        .style_context()
        .add_class("kanso-wallpaper-preview");
    load_scaled_image(&preview_img, &current_wp, 320, 180);

    let meta_col = GtkBox::new(Orientation::Vertical, 6);
    meta_col.set_valign(Align::Center);
    meta_col.set_hexpand(true);

    let active_name = Label::new(Some(&wallpaper_display_name(&current_wp)));
    active_name.set_halign(Align::Start);
    active_name.style_context().add_class("kanso-setting-title");

    let active_path = Label::new(Some(&current_wp.display().to_string()));
    active_path.set_halign(Align::Start);
    active_path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    active_path.style_context().add_class("kanso-muted");

    let status_lbl = Label::new(Some(
        "Ready — select a Kanso backdrop or custom image below.",
    ));
    status_lbl.set_halign(Align::Start);
    status_lbl.style_context().add_class("kanso-status-ok");

    meta_col.pack_start(&active_name, false, false, 0);
    meta_col.pack_start(&active_path, false, false, 0);
    meta_col.pack_start(&status_lbl, false, false, 4);

    preview_row.pack_start(&preview_img, false, false, 0);
    preview_row.pack_start(&meta_col, true, true, 0);
    preview_card.pack_start(&preview_row, false, false, 0);
    body.pack_start(&preview_card, false, false, 0);

    let update_selection: Rc<dyn Fn(&Path)> = {
        let paths = paths.clone();
        let preview_img = preview_img.clone();
        let active_name = active_name.clone();
        let active_path = active_path.clone();
        let status_lbl = status_lbl.clone();
        Rc::new(move |wp: &Path| match apply_wallpaper(&paths, wp, false) {
            Ok(_) => {
                load_scaled_image(&preview_img, wp, 320, 180);
                let name = wallpaper_display_name(wp);
                active_name.set_text(&name);
                active_path.set_text(&wp.display().to_string());
                status_lbl.style_context().remove_class("kanso-status-warn");
                status_lbl.style_context().add_class("kanso-status-ok");
                status_lbl.set_text(&format!(
                    "Applied '{name}' via awww and synced lock screen."
                ));
            }
            Err(err) => {
                status_lbl.style_context().remove_class("kanso-status-ok");
                status_lbl.style_context().add_class("kanso-status-warn");
                status_lbl.set_text(&format!("Wallpaper error: {err}"));
            }
        })
    };

    // ── Card 2: Built-In Kanso Backdrops ────────────────────────────────────
    let builtin_card = make_card("Built-In Backdrops", None);
    let tiles_row = GtkBox::new(Orientation::Horizontal, 16);

    let dark_wp = paths.default_wallpaper(true);
    let light_wp = paths.default_wallpaper(false);

    let dark_tile = build_wallpaper_tile("Kanso Dark", &dark_wp, update_selection.clone());
    let light_tile = build_wallpaper_tile("Kanso Light", &light_wp, update_selection.clone());

    tiles_row.pack_start(&dark_tile, false, false, 0);
    tiles_row.pack_start(&light_tile, false, false, 0);
    builtin_card.pack_start(&tiles_row, false, false, 0);
    body.pack_start(&builtin_card, false, false, 0);

    // ── Card 3: Custom Image ────────────────────────────────────────────────
    let custom_card = make_card("Custom Image", None);
    let (choose_row, choose_ctrl) =
        make_setting_row("Image File", "Supports PNG, JPEG, and WebP wallpapers.");

    let wp_chooser = FileChooserButton::new("Select Wallpaper", FileChooserAction::Open);
    wp_chooser.set_width_request(240);
    let img_filter = FileFilter::new();
    img_filter.set_name(Some("Images (PNG, JPEG, WebP)"));
    img_filter.add_pattern("*.png");
    img_filter.add_pattern("*.jpg");
    img_filter.add_pattern("*.jpeg");
    img_filter.add_pattern("*.webp");
    wp_chooser.add_filter(img_filter);

    choose_ctrl.pack_start(&wp_chooser, false, false, 0);
    custom_card.pack_start(&choose_row, false, false, 0);
    body.pack_start(&custom_card, false, false, 0);

    wp_chooser.connect_file_set(move |btn| {
        if let Some(file) = btn.filename() {
            update_selection(&file);
        }
    });

    scrolled
}

fn build_wallpaper_tile(label: &str, wp_path: &Path, on_apply: Rc<dyn Fn(&Path)>) -> Button {
    let btn = Button::new();
    btn.style_context().add_class("kanso-wallpaper-tile");

    let vbox = GtkBox::new(Orientation::Vertical, 8);
    let img = Image::new();
    load_scaled_image(&img, wp_path, 220, 124);
    let lbl = Label::new(Some(label));
    lbl.set_halign(Align::Center);
    lbl.style_context().add_class("kanso-setting-title");

    vbox.pack_start(&img, false, false, 0);
    vbox.pack_start(&lbl, false, false, 0);
    btn.add(&vbox);

    let target = wp_path.to_path_buf();
    btn.connect_clicked(move |_| {
        on_apply(&target);
    });
    btn
}

fn load_scaled_image(img: &Image, path: &Path, width: i32, height: i32) {
    if let Ok(pixbuf) = Pixbuf::from_file_at_scale(path, width, height, true) {
        img.set_from_pixbuf(Some(&pixbuf));
    } else {
        img.set_from_icon_name(
            Some("preferences-desktop-wallpaper-symbolic"),
            gtk::IconSize::Dialog,
        );
    }
}

fn wallpaper_display_name(path: &Path) -> String {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("kanso-dark.png") => "Kanso Dark".to_string(),
        Some("kanso-light.png") => "Kanso Light".to_string(),
        Some(other) => other.to_string(),
        None => "Custom Wallpaper".to_string(),
    }
}

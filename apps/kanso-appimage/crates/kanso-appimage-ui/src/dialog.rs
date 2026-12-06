//! Thin Acrylic GTK3 dialogs for opening/integrating and uninstalling AppImages.

use crate::style::install_css;
use gtk::gdk::keys::constants as keys;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib::{self, Propagation};
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CheckButton, IconSize, Image, Label, Orientation, Window,
    WindowPosition, WindowType,
};
use kanso_appimage_core::format::format_bytes;
use kanso_appimage_core::inspect::{AppImageKind, AppImageMetadata, ExtractedIcon};
use kanso_appimage_core::manager::IntegratedAppSummary;
use kanso_appimage_core::paths::KansoAppImagePaths;
use std::cell::Cell;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use tempfile::Builder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenDialogChoice {
    Cancel,
    RunOnce,
    IntegrateAndRun { move_source: bool },
}

pub struct OpenDialogInput<'a> {
    pub display_name: &'a str,
    pub version: Option<&'a str>,
    pub comment: Option<&'a str>,
    pub file_name: &'a str,
    pub file_size_bytes: u64,
    pub kind: AppImageKind,
    pub icon: Option<&'a ExtractedIcon>,
    pub already_in_applications: bool,
    pub existing_match: Option<&'a IntegratedAppSummary>,
    pub fuse2_available: bool,
}

impl<'a> OpenDialogInput<'a> {
    pub fn from_metadata(
        meta: &'a AppImageMetadata,
        already_in_applications: bool,
        existing_match: Option<&'a IntegratedAppSummary>,
        fuse2_available: bool,
    ) -> Self {
        Self {
            display_name: &meta.display_name,
            version: meta.version.as_deref(),
            comment: meta.comment.as_deref(),
            file_name: &meta.file_name,
            file_size_bytes: meta.file_size_bytes,
            kind: meta.kind,
            icon: meta.icon.as_ref(),
            already_in_applications,
            existing_match,
            fuse2_available,
        }
    }
}

/// Presents the Acrylic GTK3 AppImage prompt (`Run Once` / `Integrate & Run` / `Update & Run`).
pub fn show_open_dialog(
    paths: &KansoAppImagePaths,
    input: &OpenDialogInput<'_>,
) -> Result<OpenDialogChoice, String> {
    init_gtk_app()?;
    let _provider = install_css(paths);

    let window = build_kanso_dialog_window(
        if input.existing_match.is_some() {
            "Update AppImage"
        } else {
            "Open AppImage"
        },
        500,
    );

    let root = GtkBox::new(Orientation::Vertical, 14);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(22);
    root.set_margin_end(22);
    root.style_context().add_class("kanso-appimage-root");

    // Header: extracted 72px (1.5x) icon badge top-aligned with App Name + Description + Metadata
    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Start);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-appimage-icon-badge");
    let icon_widget = build_icon_widget(input.icon, 72, "applications-other-symbolic");
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let text_col = GtkBox::new(Orientation::Vertical, 4);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Start);

    let title_text = match input.version.filter(|v| !v.trim().is_empty()) {
        Some(ver) => format!("{}  v{}", input.display_name, ver.trim_start_matches('v')),
        None => input.display_name.to_string(),
    };
    let title_lbl = Label::new(Some(&title_text));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_line_wrap(true);
    title_lbl.set_line_wrap_mode(WrapMode::WordChar);
    title_lbl.set_max_width_chars(34);
    title_lbl.style_context().add_class("kanso-title-4");
    title_lbl.style_context().add_class("kanso-appimage-title");
    text_col.pack_start(&title_lbl, false, false, 0);

    if let Some(comment) = input
        .comment
        .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case(input.display_name))
    {
        let sub_lbl = Label::new(Some(comment));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_line_wrap(true);
        sub_lbl.set_line_wrap_mode(WrapMode::WordChar);
        sub_lbl.set_max_width_chars(44);
        sub_lbl.style_context().add_class("kanso-body");
        sub_lbl.style_context().add_class("kanso-appimage-subtitle");
        text_col.pack_start(&sub_lbl, false, false, 0);
    }

    // Metadata row: size first in primary foreground color, followed by subtler filename & format
    let meta_row = GtkBox::new(Orientation::Horizontal, 6);
    meta_row.set_halign(Align::Fill);
    meta_row.set_margin_top(2);

    let size_lbl = Label::new(Some(&format_bytes(input.file_size_bytes)));
    size_lbl.set_halign(Align::Start);
    size_lbl.style_context().add_class("kanso-caption");
    size_lbl
        .style_context()
        .add_class("kanso-appimage-meta-size");

    let other_meta = format!("·  {}  ·  {}", input.file_name, input.kind.label());
    let other_lbl = Label::new(Some(&other_meta));
    other_lbl.set_halign(Align::Start);
    other_lbl.set_xalign(0.0);
    other_lbl.set_hexpand(true);
    other_lbl.set_ellipsize(EllipsizeMode::Middle);
    other_lbl.set_max_width_chars(38);
    other_lbl.style_context().add_class("kanso-caption");
    other_lbl
        .style_context()
        .add_class("kanso-appimage-meta-subtle");

    meta_row.pack_start(&size_lbl, false, false, 0);
    meta_row.pack_start(&other_lbl, true, true, 0);
    text_col.pack_start(&meta_row, false, false, 0);

    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Optional update banner if an earlier version is already integrated
    if let Some(existing) = input.existing_match {
        let info_box = GtkBox::new(Orientation::Horizontal, 8);
        info_box
            .style_context()
            .add_class("kanso-appimage-info-box");
        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
        info_icon
            .style_context()
            .add_class("kanso-appimage-info-icon");
        let ver_note = existing
            .version
            .as_deref()
            .map(|v| format!(" (v{})", v.trim_start_matches('v')))
            .unwrap_or_default();
        let info_text = format!(
            "Already integrated as “{}”{ver_note}. Updating replaces the existing version in ~/Applications while keeping launcher pins.",
            existing.name
        );
        let info_lbl = Label::new(Some(&info_text));
        info_lbl.set_halign(Align::Start);
        info_lbl.set_xalign(0.0);
        info_lbl.set_line_wrap(true);
        info_lbl.set_max_width_chars(44);
        info_lbl.style_context().add_class("kanso-caption");
        info_lbl
            .style_context()
            .add_class("kanso-appimage-info-label");
        info_box.pack_start(&info_icon, false, false, 0);
        info_box.pack_start(&info_lbl, true, true, 0);
        root.pack_start(&info_box, false, false, 0);
    }

    // Optional FUSE 2 runtime warning
    if !input.fuse2_available {
        let warn_box = GtkBox::new(Orientation::Horizontal, 8);
        warn_box
            .style_context()
            .add_class("kanso-appimage-warning-box");
        let warn_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
        warn_icon
            .style_context()
            .add_class("kanso-appimage-warning-icon");
        let warn_lbl = Label::new(Some(
            "FUSE 2 (fuse2) is not installed. Most Type 2 AppImages require fuse2 to launch.",
        ));
        warn_lbl.set_halign(Align::Start);
        warn_lbl.set_xalign(0.0);
        warn_lbl.set_line_wrap(true);
        warn_lbl.set_max_width_chars(44);
        warn_lbl.style_context().add_class("kanso-caption");
        warn_lbl
            .style_context()
            .add_class("kanso-appimage-warning-label");
        warn_box.pack_start(&warn_icon, false, false, 0);
        warn_box.pack_start(&warn_lbl, true, true, 0);
        root.pack_start(&warn_box, false, false, 0);
    }

    // Move-to-~/Applications checkbox
    let move_check = CheckButton::with_label("Move file to ~/Applications");
    move_check.set_active(true);
    move_check.set_halign(Align::Start);
    if !input.already_in_applications {
        root.pack_start(&move_check, false, false, 0);
    }

    // Action row: Cancel | Run Once | Integrate & Run (or Update & Run)
    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn
        .style_context()
        .add_class("kanso-appimage-secondary");

    let run_once_btn = Button::with_label("Run Once");
    run_once_btn.set_tooltip_text(Some(
        "Launch this AppImage now without adding it to the launcher or modifying the file.",
    ));
    run_once_btn
        .style_context()
        .add_class("kanso-appimage-secondary");

    let (primary_label, primary_tooltip) = if input.existing_match.is_some() {
        (
            "Update & Run",
            "Replaces the existing app in ~/Applications with this version while keeping your launcher pins.",
        )
    } else {
        (
            "Integrate & Run",
            "Integrating adds this app to the Kanso launcher with its icon and makes it easy to uninstall later.",
        )
    };
    let integrate_btn = Button::with_label(primary_label);
    integrate_btn.set_tooltip_text(Some(primary_tooltip));
    integrate_btn.style_context().add_class("suggested-action");
    integrate_btn
        .style_context()
        .add_class("kanso-appimage-primary");
    integrate_btn.set_can_default(true);

    actions.pack_start(&cancel_btn, false, false, 0);
    actions.pack_end(&integrate_btn, false, false, 0);
    actions.pack_end(&run_once_btn, false, false, 0);
    root.pack_start(&actions, false, false, 0);

    window.add(&root);
    window.set_default(Some(&integrate_btn));

    let outcome = Rc::new(Cell::new(OpenDialogChoice::Cancel));

    {
        let out = Rc::clone(&outcome);
        let win = window.clone();
        cancel_btn.connect_clicked(move |_| {
            out.set(OpenDialogChoice::Cancel);
            win.close();
        });
    }
    {
        let out = Rc::clone(&outcome);
        let win = window.clone();
        run_once_btn.connect_clicked(move |_| {
            out.set(OpenDialogChoice::RunOnce);
            win.close();
        });
    }
    {
        let out = Rc::clone(&outcome);
        let win = window.clone();
        let chk = move_check.clone();
        let already = input.already_in_applications;
        integrate_btn.connect_clicked(move |_| {
            out.set(OpenDialogChoice::IntegrateAndRun {
                move_source: !already && chk.is_active(),
            });
            win.close();
        });
    }

    {
        let out = Rc::clone(&outcome);
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape {
                out.set(OpenDialogChoice::Cancel);
                win.close();
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }
    window.connect_destroy(|_| {
        gtk::main_quit();
    });

    window.show_all();
    window.present();
    integrate_btn.grab_focus();
    gtk::main();

    Ok(outcome.get())
}

/// Presents an Acrylic GTK3 confirmation dialog before uninstalling a managed AppImage.
pub fn show_uninstall_dialog(
    paths: &KansoAppImagePaths,
    record: &IntegratedAppSummary,
) -> Result<bool, String> {
    init_gtk_app()?;
    let _provider = install_css(paths);

    let window = build_kanso_dialog_window("Uninstall AppImage", 450);

    let root = GtkBox::new(Orientation::Vertical, 14);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(22);
    root.set_margin_end(22);
    root.style_context().add_class("kanso-appimage-root");

    let header = GtkBox::new(Orientation::Horizontal, 14);
    header.set_valign(Align::Center);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-appimage-icon-badge-compact");
    let icon_widget = build_icon_from_path(record.icon_path.as_deref(), 44, "edit-delete-symbolic");
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let text_col = GtkBox::new(Orientation::Vertical, 4);
    text_col.set_hexpand(true);

    let title = Label::new(Some(&format!("Uninstall “{}”?", record.name)));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.set_max_width_chars(34);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-appimage-title");

    let subtitle = Label::new(Some(
        "This removes the AppImage bundle, launcher entry, and cached icon.",
    ));
    subtitle.set_halign(Align::Start);
    subtitle.set_xalign(0.0);
    subtitle.set_line_wrap(true);
    subtitle.set_max_width_chars(44);
    subtitle.style_context().add_class("kanso-body");
    subtitle
        .style_context()
        .add_class("kanso-appimage-subtitle");

    text_col.pack_start(&title, false, false, 0);
    text_col.pack_start(&subtitle, false, false, 0);
    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Show exact path being removed
    let card = GtkBox::new(Orientation::Vertical, 4);
    card.style_context().add_class("kanso-appimage-detail-card");
    let key_lbl = Label::new(Some("Location"));
    key_lbl.set_halign(Align::Start);
    key_lbl.style_context().add_class("kanso-micro-heading");
    key_lbl
        .style_context()
        .add_class("kanso-appimage-detail-key");
    let val_lbl = Label::new(Some(&record.appimage_path.to_string_lossy()));
    val_lbl.set_halign(Align::Start);
    val_lbl.set_xalign(0.0);
    val_lbl.set_ellipsize(EllipsizeMode::Middle);
    val_lbl.set_max_width_chars(48);
    val_lbl.style_context().add_class("kanso-caption");
    val_lbl.style_context().add_class("kanso-monospace");
    val_lbl
        .style_context()
        .add_class("kanso-appimage-detail-val");
    card.pack_start(&key_lbl, false, false, 0);
    card.pack_start(&val_lbl, false, false, 0);
    root.pack_start(&card, false, false, 0);

    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    actions.set_margin_top(4);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn
        .style_context()
        .add_class("kanso-appimage-secondary");

    let remove_btn = Button::with_label("Uninstall");
    remove_btn
        .style_context()
        .add_class("kanso-appimage-danger");

    actions.pack_start(&cancel_btn, false, false, 0);
    actions.pack_start(&remove_btn, false, false, 0);
    root.pack_start(&actions, false, false, 0);

    window.add(&root);

    let confirmed = Rc::new(Cell::new(false));
    {
        let c = Rc::clone(&confirmed);
        let win = window.clone();
        cancel_btn.connect_clicked(move |_| {
            c.set(false);
            win.close();
        });
    }
    {
        let c = Rc::clone(&confirmed);
        let win = window.clone();
        remove_btn.connect_clicked(move |_| {
            c.set(true);
            win.close();
        });
    }
    {
        let c = Rc::clone(&confirmed);
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape {
                c.set(false);
                win.close();
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }
    window.connect_destroy(|_| {
        gtk::main_quit();
    });

    window.show_all();
    window.present();
    cancel_btn.grab_focus();
    gtk::main();

    Ok(confirmed.get())
}

/// Shows an Acrylic GTK3 error dialog when opening an invalid/unreadable AppImage from Thunar.
pub fn show_error_dialog(paths: &KansoAppImagePaths, title_text: &str, detail: &str) {
    if init_gtk_app().is_err() {
        return;
    }
    let _provider = install_css(paths);
    let window = build_kanso_dialog_window("AppImage Error", 430);

    let root = GtkBox::new(Orientation::Vertical, 14);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(22);
    root.set_margin_end(22);
    root.style_context().add_class("kanso-appimage-root");

    let header = GtkBox::new(Orientation::Horizontal, 12);
    let icon = Image::from_icon_name(Some("dialog-error-symbolic"), IconSize::Dialog);
    icon.set_pixel_size(28);
    icon.style_context()
        .add_class("kanso-appimage-warning-icon");

    let col = GtkBox::new(Orientation::Vertical, 4);
    let title = Label::new(Some(title_text));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-appimage-title");

    let body = Label::new(Some(detail));
    body.set_halign(Align::Start);
    body.set_xalign(0.0);
    body.set_line_wrap(true);
    body.set_max_width_chars(44);
    body.style_context().add_class("kanso-body");
    body.style_context().add_class("kanso-appimage-subtitle");

    col.pack_start(&title, false, false, 0);
    col.pack_start(&body, false, false, 0);
    header.pack_start(&icon, false, false, 0);
    header.pack_start(&col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    let ok_btn = Button::with_label("Close");
    ok_btn.set_halign(Align::End);
    ok_btn.style_context().add_class("kanso-appimage-primary");
    {
        let win = window.clone();
        ok_btn.connect_clicked(move |_| win.close());
    }
    root.pack_start(&ok_btn, false, false, 0);

    window.add(&root);
    {
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape || ev.keyval() == keys::Return {
                win.close();
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }
    window.connect_destroy(|_| gtk::main_quit());

    window.show_all();
    window.present();
    ok_btn.grab_focus();
    gtk::main();
}

fn init_gtk_app() -> Result<(), String> {
    glib::set_prgname(Some("kanso-appimage"));
    glib::set_application_name("Kanso AppImage Manager");
    gtk::init().map_err(|e| format!("failed to initialize GTK3 display: {e}"))
}

fn build_kanso_dialog_window(title: &str, width: i32) -> Window {
    let window = Window::new(WindowType::Toplevel);
    window.set_title(title);
    window.set_role("kanso-appimage");
    window.set_position(WindowPosition::Center);
    window.set_resizable(false);
    window.set_default_size(width, -1);
    window.set_size_request(width, -1);
    window.set_icon_name(Some("applications-other-symbolic"));
    window.style_context().add_class("kanso-appimage-window");

    if let Some(screen) = gtk::prelude::WidgetExt::screen(&window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
    window
}

fn build_icon_widget(
    extracted: Option<&ExtractedIcon>,
    size_px: i32,
    fallback_symbolic: &str,
) -> Image {
    if let Some(icon) = extracted {
        if let Ok(mut tmp) = Builder::new()
            .prefix("kanso-appimage-preview-")
            .suffix(&format!(".{}", icon.format.extension()))
            .tempfile()
        {
            if tmp.write_all(&icon.bytes).is_ok() && tmp.flush().is_ok() {
                if let Ok(pb) = Pixbuf::from_file_at_scale(tmp.path(), size_px, size_px, true) {
                    return Image::from_pixbuf(Some(&pb));
                }
            }
        }
    }
    fallback_symbolic_image(fallback_symbolic, size_px)
}

fn build_icon_from_path(path: Option<&Path>, size_px: i32, fallback_symbolic: &str) -> Image {
    if let Some(p) = path.filter(|p| p.is_file()) {
        if let Ok(pb) = Pixbuf::from_file_at_scale(p, size_px, size_px, true) {
            return Image::from_pixbuf(Some(&pb));
        }
    }
    fallback_symbolic_image(fallback_symbolic, size_px)
}

fn fallback_symbolic_image(name: &str, size_px: i32) -> Image {
    let img = Image::from_icon_name(Some(name), IconSize::Dialog);
    img.set_pixel_size((size_px * 2 / 3).max(24));
    img.style_context()
        .add_class("kanso-appimage-icon-fallback");
    img
}

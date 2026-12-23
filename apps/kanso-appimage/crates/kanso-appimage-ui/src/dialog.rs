//! Thin Acrylic GTK3 dialogs for opening/integrating and uninstalling AppImages.

use crate::style::install_css;
use gtk::gdk::keys::constants as keys;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib::{self, Propagation};
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, IconSize, Image, Label, Orientation, Window, WindowPosition, WindowType,
};
use kanso_appimage_core::format::format_bytes;
use kanso_appimage_core::inspect::{AppImageKind, AppImageMetadata, ExtractedIcon};
use kanso_appimage_core::manager::IntegratedAppSummary;
use kanso_appimage_core::paths::KansoAppImagePaths;
use kanso_taskbar::{Activity, State};
use kanso_ui::{self as ui, Action};
use std::cell::Cell;
use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use tempfile::Builder;
const INSTALLER_ICON: &str = "system-software-install";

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
type LauncherDetails = (String, Option<ExtractedIcon>);

fn load_custom_icon(path: &Path) -> Result<(Pixbuf, ExtractedIcon), String> {
    if !path.is_file() {
        return Err("Choose a local image file.".into());
    }
    let image = Pixbuf::from_file_at_scale(path, 256, 256, true).map_err(|e| e.to_string())?;
    let icon = ExtractedIcon {
        bytes: image
            .save_to_bufferv("png", &[])
            .map_err(|e| e.to_string())?,
        format: kanso_appimage_core::format::ImageFormat::Png,
        source_member: String::new(),
    };
    let preview = image
        .scale_simple(
            (image.width() / 4).max(1),
            (image.height() / 4).max(1),
            gtk::gdk_pixbuf::InterpType::Bilinear,
        )
        .ok_or("Could not preview the selected image.")?;
    Ok((preview, icon))
}

pub fn show_launcher_review(
    paths: &KansoAppImagePaths,
    meta: &AppImageMetadata,
) -> Result<Option<LauncherDetails>, String> {
    init_gtk_app()?;
    let _provider = install_css(paths);
    let window = build_kanso_dialog_window("Add to Launcher", 480);
    let body = ui::styled(ui::column(16), "ku-prompt-body");
    window.add(&body);
    let header = ui::row();
    let badge = ui::styled(ui::column(0), "ku-app-icon");
    badge.set_size_request(72, 72);
    badge.set_valign(Align::Center);
    let preview = build_icon_widget(meta.icon.as_ref(), 64, INSTALLER_ICON);
    preview.set_size_request(64, 64);
    badge.add(&preview);
    header.add(&badge);
    let info = ui::column(4);
    let file = ui::label(&meta.file_name, "kanso-subtitle");
    file.set_ellipsize(EllipsizeMode::Middle);
    file.set_max_width_chars(32);
    file.set_tooltip_text(Some(&meta.source_path.to_string_lossy()));
    info.add(&file);
    info.add(&ui::supporting(
        "Add this AppImage to Applications without running it. The original file stays in place.",
    ));
    header.pack_start(&info, true, true, 0);
    body.add(&header);

    let name = ui::entry();
    name.set_text(&meta.display_name);
    let label = ui::body("Name");
    label.set_mnemonic_widget(Some(&name));
    if let Some(accessible) = name.accessible() {
        accessible.set_name("Name");
    }
    let row = ui::row();
    row.add(&label);
    row.pack_start(&name, true, true, 0);
    body.add(&row);
    let row = ui::row();
    let choose = ui::button("Choose Icon…", Action::Secondary);
    let reset = ui::button("Reset", Action::Quiet);
    reset.set_tooltip_text(Some("Restore the detected name and icon"));
    row.add(&choose);
    row.add(&reset);
    body.add(&row);
    let hint = ui::supporting("");
    hint.set_lines(1);
    hint.set_ellipsize(EllipsizeMode::End);
    body.add(&hint);
    let custom = Rc::new(Cell::new(None));
    {
        let parent = window.downgrade();
        let folder = meta.source_path.parent().map(Path::to_path_buf);
        let preview = preview.clone();
        let custom = custom.clone();
        let hint = hint.clone();
        choose.connect_clicked(move |_| {
            let Some(window) = parent.upgrade() else {
                return;
            };
            let picker = ui::file_picker::open(&window, "Choose an icon", "_Choose");
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Images"));
            filter.add_pixbuf_formats();
            picker.add_filter(filter);
            if let Some(folder) = &folder {
                picker.set_current_folder(folder);
            }
            let preview = preview.clone();
            let custom = custom.clone();
            let hint = hint.clone();
            ui::file_picker::present(&picker, move |files| {
                let Some(path) = files.first() else { return };
                match load_custom_icon(path) {
                    Ok((pixbuf, icon)) => {
                        preview.set_from_pixbuf(Some(&pixbuf));
                        custom.set(Some(icon));
                        hint.set_text("");
                    }
                    Err(_) => hint.set_text("Could not load this image. Choose another icon."),
                }
            });
        });
    }
    {
        let initial = meta.display_name.clone();
        let original = build_icon_widget(meta.icon.as_ref(), 64, INSTALLER_ICON);
        let name = name.clone();
        let custom = custom.clone();
        let hint = hint.clone();
        reset.connect_clicked(move |_| {
            name.set_text(&initial);
            if let Some(pb) = original.pixbuf() {
                preview.set_from_pixbuf(Some(&pb));
            } else {
                preview.set_from_icon_name(Some(INSTALLER_ICON), IconSize::Dialog);
                preview.set_pixel_size(64);
            }
            custom.set(None);
            hint.set_text("");
        });
    }
    let buttons = ui::row();
    let cancel = ui::button("Cancel", Action::Secondary);
    let add = ui::button("Add", Action::Primary);
    buttons.pack_end(&add, false, false, 0);
    let outcome = Rc::new(Cell::new(None));
    let saved = outcome.clone();
    let parent = window.downgrade();
    let field = name.clone();
    add.connect_clicked(move |_| {
        saved.set(Some((field.text().to_string(), custom.take())));
        if let Some(w) = parent.upgrade() {
            w.close()
        }
    });
    let validate = move |name: &gtk::Entry| {
        let valid = !name.text().trim().is_empty();
        add.set_sensitive(valid);
        hint.set_text(if valid {
            ""
        } else {
            "Enter a name for the app."
        });
    };
    validate(&name);
    name.connect_changed(validate);
    buttons.pack_end(&cancel, false, false, 0);
    body.add(&buttons);
    let parent = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = parent.upgrade() {
            w.close()
        }
    });
    window.connect_key_press_event(|w, e| {
        if e.keyval() == keys::Escape {
            w.close();
            return Propagation::Stop;
        }
        Propagation::Proceed
    });
    window.connect_destroy(|_| gtk::main_quit());
    cancel.set_can_default(true);
    window.set_default(Some(&cancel));
    window.show_all();
    window.present();
    cancel.grab_focus();
    gtk::main();
    Ok(outcome.take())
}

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
    root.style_context().add_class("ku-prompt-body");

    // Header: extracted 72px (1.5x) icon badge top-aligned with App Name + Description + Metadata
    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Start);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge.style_context().add_class("ku-app-icon");
    let icon_widget = build_icon_widget(input.icon, 72, INSTALLER_ICON);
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
        sub_lbl.style_context().add_class("ku-muted");
        text_col.pack_start(&sub_lbl, false, false, 0);
    }

    // Metadata row: size first in primary foreground color, followed by subtler filename & format
    let meta_row = GtkBox::new(Orientation::Horizontal, 6);
    meta_row.set_halign(Align::Fill);
    meta_row.set_margin_top(2);

    let size_lbl = Label::new(Some(&format_bytes(input.file_size_bytes)));
    size_lbl.set_halign(Align::Start);
    size_lbl.style_context().add_class("kanso-caption");

    let other_meta = format!("·  {}  ·  {}", input.file_name, input.kind.label());
    let other_lbl = Label::new(Some(&other_meta));
    other_lbl.set_halign(Align::Start);
    other_lbl.set_xalign(0.0);
    other_lbl.set_hexpand(true);
    other_lbl.set_ellipsize(EllipsizeMode::Middle);
    other_lbl.set_max_width_chars(38);
    other_lbl.style_context().add_class("kanso-caption");
    other_lbl.style_context().add_class("ku-muted");

    meta_row.pack_start(&size_lbl, false, false, 0);
    meta_row.pack_start(&other_lbl, true, true, 0);
    text_col.pack_start(&meta_row, false, false, 0);

    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Optional update banner if an earlier version is already integrated
    if let Some(existing) = input.existing_match {
        let info_box = GtkBox::new(Orientation::Horizontal, 8);
        info_box.style_context().add_class("ku-notice");
        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
        let ver_note = existing
            .version
            .as_deref()
            .map(|v| format!(" (v{})", v.trim_start_matches('v')))
            .unwrap_or_default();
        let info_text = format!(
            "Already integrated as “{}”{ver_note}. Updating keeps your launcher pins and moves the previous AppImage to Trash if replaced.",
            existing.name
        );
        let info_lbl = Label::new(Some(&info_text));
        info_lbl.set_halign(Align::Start);
        info_lbl.set_xalign(0.0);
        info_lbl.set_line_wrap(true);
        info_lbl.set_max_width_chars(44);
        info_lbl.style_context().add_class("kanso-body");
        info_box.pack_start(&info_icon, false, false, 0);
        info_box.pack_start(&info_lbl, true, true, 0);
        root.pack_start(&info_box, false, false, 0);
    }

    // Optional FUSE 2 runtime warning
    if !input.fuse2_available {
        let warn_box = GtkBox::new(Orientation::Horizontal, 8);
        warn_box.style_context().add_class("ku-alert");
        let warn_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
        let warn_lbl = Label::new(Some(
            "FUSE 2 (fuse2) is not installed. Most Type 2 AppImages require fuse2 to launch.",
        ));
        warn_lbl.set_halign(Align::Start);
        warn_lbl.set_xalign(0.0);
        warn_lbl.set_line_wrap(true);
        warn_lbl.set_max_width_chars(44);
        warn_lbl.style_context().add_class("kanso-body");
        warn_box.pack_start(&warn_icon, false, false, 0);
        warn_box.pack_start(&warn_lbl, true, true, 0);
        root.pack_start(&warn_box, false, false, 0);
    }

    // Move-to-~/Applications checkbox
    let move_check = ui::checkbox("Move file to ~/Applications");
    move_check.set_tooltip_text(Some(
        "For moves across drives, the original goes to Trash after integration. Clear this option to keep the original.",
    ));
    move_check.set_active(true);
    move_check.set_halign(Align::Start);
    if !input.already_in_applications {
        root.pack_start(&move_check, false, false, 0);
    }

    // Action row: Cancel | Run Once | Integrate & Run (or Update & Run)
    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let cancel_btn = ui::button("Cancel", Action::Secondary);

    let run_once_btn = ui::button("Run Once", Action::Secondary);
    run_once_btn.set_tooltip_text(Some(
        "Launch this AppImage now without adding it to the launcher or modifying the file.",
    ));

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
    let integrate_btn = ui::button(primary_label, Action::Primary);
    integrate_btn.set_tooltip_text(Some(primary_tooltip));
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
    root.style_context().add_class("ku-prompt-body");

    let header = GtkBox::new(Orientation::Horizontal, 14);
    header.set_valign(Align::Center);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge.style_context().add_class("ku-app-icon-compact");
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

    let subtitle = Label::new(Some(if record.binary_exists {
        "Kanso will move the AppImage to Trash and remove its launcher entry and cached icon."
    } else {
        "The AppImage is missing. Kanso will remove its launcher entry and cached icon."
    }));
    subtitle.set_halign(Align::Start);
    subtitle.set_xalign(0.0);
    subtitle.set_line_wrap(true);
    subtitle.set_max_width_chars(44);
    subtitle.style_context().add_class("kanso-body");
    subtitle.style_context().add_class("ku-muted");

    text_col.pack_start(&title, false, false, 0);
    text_col.pack_start(&subtitle, false, false, 0);
    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Show exact path being removed
    let card = GtkBox::new(Orientation::Vertical, 4);
    card.style_context().add_class("ku-detail");
    let key_lbl = Label::new(Some("Location"));
    key_lbl.set_halign(Align::Start);
    key_lbl.style_context().add_class("kanso-caption-heading");
    key_lbl.style_context().add_class("ku-muted");
    let val_lbl = Label::new(Some(&record.appimage_path.to_string_lossy()));
    val_lbl.set_halign(Align::Start);
    val_lbl.set_xalign(0.0);
    val_lbl.set_ellipsize(EllipsizeMode::Middle);
    val_lbl.set_max_width_chars(48);
    val_lbl.style_context().add_class("kanso-caption");
    val_lbl.style_context().add_class("kanso-monospace");
    card.pack_start(&key_lbl, false, false, 0);
    card.pack_start(&val_lbl, false, false, 0);
    root.pack_start(&card, false, false, 0);

    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    actions.set_margin_top(4);

    let cancel_btn = ui::button("Cancel", Action::Secondary);

    let remove_btn = ui::button("Uninstall", Action::Destructive);

    actions.pack_start(&cancel_btn, false, false, 0);
    actions.pack_start(&remove_btn, false, false, 0);
    root.pack_start(&actions, false, false, 0);

    window.add(&root);

    cancel_btn.set_can_default(true);
    window.set_default(Some(&cancel_btn));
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
    let activity = Activity::new("kanso-appimage");
    activity.set(State::Error);

    let root = GtkBox::new(Orientation::Vertical, 14);
    root.style_context().add_class("ku-prompt-body");

    let header = GtkBox::new(Orientation::Horizontal, 12);
    let icon = Image::from_icon_name(Some("dialog-error-symbolic"), IconSize::Dialog);
    icon.set_pixel_size(28);
    icon.style_context().add_class("ku-error");

    let col = GtkBox::new(Orientation::Vertical, 4);
    let title = Label::new(Some(title_text));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.style_context().add_class("kanso-title-4");

    let body = Label::new(Some(detail));
    body.set_halign(Align::Start);
    body.set_xalign(0.0);
    body.set_line_wrap(true);
    body.set_max_width_chars(44);
    body.style_context().add_class("kanso-body");
    body.style_context().add_class("ku-muted");

    col.pack_start(&title, false, false, 0);
    col.pack_start(&body, false, false, 0);
    header.pack_start(&icon, false, false, 0);
    header.pack_start(&col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    let ok_btn = ui::button("Close", Action::Primary);
    ok_btn.set_can_default(true);
    ok_btn.set_halign(Align::End);
    {
        let win = window.clone();
        ok_btn.connect_clicked(move |_| win.close());
    }
    root.pack_start(&ok_btn, false, false, 0);

    window.add(&root);
    window.set_default(Some(&ok_btn));
    {
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if matches!(ev.keyval(), keys::Escape | keys::Return | keys::KP_Enter) {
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

/// Fast local moves need no extra window. For a slow copy or inspection,
/// keep a real toplevel for the taskbar and service GTK until the worker exits.
/// These file operations have no safe cancellation point.
pub fn with_activity<T: Send>(
    paths: &KansoAppImagePaths,
    label: &str,
    completion: Option<&str>,
    work: impl FnOnce() -> Result<T, String> + Send,
) -> Result<T, String> {
    use std::time::Duration;
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = tx.send(work());
        });
        let stopped = || "AppImage worker stopped unexpectedly.".to_string();
        match rx.recv_timeout(Duration::from_millis(180)) {
            Ok(result) => return result,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(stopped()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if init_gtk_app().is_err() {
            return rx.recv().map_err(|_| stopped())?;
        }
        let _provider = install_css(paths);
        let window = build_kanso_dialog_window("AppImage", 360);
        window.set_deletable(false);
        let body = GtkBox::new(Orientation::Horizontal, 12);
        body.style_context().add_class("ku-prompt-body");
        let status = ui::styled(Label::new(Some(label)), "kanso-body-medium");
        body.pack_start(&status, true, true, 0);
        window.add(&body);
        window.show_all();
        let activity = Activity::new("kanso-appimage");
        activity.set(State::Busy);
        let result = glib::MainContext::default().block_on(async {
            loop {
                match rx.try_recv() {
                    Ok(result) => break result,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break Err(stopped()),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        glib::timeout_future(Duration::from_millis(32)).await;
                    }
                }
            }
        });
        if let (Ok(_), Some(text)) = (&result, completion) {
            activity.set(State::Success);
            status.set_text(text);
            glib::MainContext::default().block_on(glib::timeout_future(Duration::from_millis(650)));
        }
        window.set_deletable(true);
        window.close();
        result
    })
}

fn init_gtk_app() -> Result<(), String> {
    if gtk::is_initialized_main_thread() {
        return Ok(());
    }
    glib::set_prgname(Some("kanso-appimage"));
    glib::set_application_name("Kanso AppImage Manager");
    gtk::init().map_err(|e| format!("failed to initialize GTK3 display: {e}"))
}

fn build_kanso_dialog_window(title: &str, width: i32) -> Window {
    let window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&window);
    window.set_title(title);
    window.set_role("kanso-appimage");
    window.set_position(WindowPosition::Center);
    window.set_resizable(false);
    window.set_default_size(width, -1);
    window.set_size_request(width, -1);
    window.set_icon_name(Some(INSTALLER_ICON));
    window.style_context().add_class("ku-prompt");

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
    fallback_icon: &str,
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
    fallback_icon_image(fallback_icon, size_px)
}

fn build_icon_from_path(path: Option<&Path>, size_px: i32, fallback_icon: &str) -> Image {
    if let Some(p) = path.filter(|p| p.is_file()) {
        if let Ok(pb) = Pixbuf::from_file_at_scale(p, size_px, size_px, true) {
            return Image::from_pixbuf(Some(&pb));
        }
    }
    fallback_icon_image(fallback_icon, size_px)
}

fn fallback_icon_image(name: &str, size_px: i32) -> Image {
    let img = Image::from_icon_name(Some(name), IconSize::Dialog);
    img.set_pixel_size((size_px * 2 / 3).max(24));
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn slow_work_keeps_a_taskbar_window() {
        kanso_ui::foundation::assert_isolated_session();
        let paths = KansoAppImagePaths::from_env();
        let visible = Rc::new(Cell::new(false));
        let observed = Rc::clone(&visible);
        glib::timeout_add_local_once(std::time::Duration::from_millis(40), move || {
            observed.set(Window::list_toplevels().iter().any(|w| w.is_mapped()));
        });
        let result = with_activity(&paths, "Inspecting…", None, || {
            std::thread::sleep(std::time::Duration::from_millis(450));
            Ok(42)
        });
        assert_eq!(result, Ok(42));
        assert!(visible.get());
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn uninstall_defaults_to_cancel() {
        kanso_ui::foundation::assert_isolated_session();
        let paths = KansoAppImagePaths::from_env();
        let record = IntegratedAppSummary {
            id: "sample".into(),
            app_key: "sample".into(),
            name: "Sample".into(),
            version: None,
            comment: None,
            appimage_path: paths.applications_storage_dir().join("Sample.AppImage"),
            desktop_path: paths.desktop_file_for_id("sample"),
            icon_path: None,
            binary_exists: false,
        };
        let safe_default = Rc::new(Cell::new(false));
        let observed = Rc::clone(&safe_default);
        glib::idle_add_local_once(move || {
            for widget in Window::list_toplevels() {
                if let Ok(win) = widget.downcast::<Window>() {
                    if win.title().as_deref() == Some("Uninstall AppImage") {
                        let default = win.default_widget();
                        observed.set(
                            default == win.focused_widget()
                                && default
                                    .and_then(|w| w.downcast::<gtk::Button>().ok())
                                    .is_some_and(|b| {
                                        b.label().as_deref() == Some("Cancel")
                                            && b.style_context().has_class("ku-secondary")
                                    }),
                        );
                        win.close();
                        return;
                    }
                }
            }
            gtk::main_quit();
        });
        assert!(!show_uninstall_dialog(&paths, &record).unwrap());
        assert!(safe_default.get());
    }
}

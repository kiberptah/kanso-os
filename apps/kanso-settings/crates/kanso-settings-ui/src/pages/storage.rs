use crate::pages::{
    make_page_scaffold_with_undo, make_section, make_setting_row, schedule_refocus_own_window,
    BuiltPage, PageUndoHandle, UndoFooter,
};
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{Align, Box as GtkBox, Button, IconSize, Image, Label, Orientation};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::storage::{
    apply_storage_config, discover_drives, eject_drive, format_bytes_human, load_storage_config,
    mount_drive, open_mountpoint_in_file_manager, query_automount_service_active,
    remount_connected_drives, run_pkexec_pin_drive, run_pkexec_unpin_drive, suggest_pin_name,
    validate_pin_name, RemountReport, StorageConfig, StorageDrive,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[derive(Clone)]
struct StorageUiRefs {
    paths: KansoPaths,
    state: Rc<RefCell<StorageConfig>>,
    drives: Rc<RefCell<Vec<StorageDrive>>>,
    footer: UndoFooter,
    service_badge: Label,
    usage_box: GtkBox,
    remount_banner: GtkBox,
    remount_btn: Button,
    remount_msg: Label,
    drives_box: GtkBox,
    internal_section: GtkBox,
    internal_box: GtkBox,
    refresh_btn: Button,
    busy: Rc<Cell<bool>>,
}

struct ProbeResult {
    usage: std::io::Result<Vec<kanso_drives::Volume>>,
    drives: Result<Vec<StorageDrive>, String>,
    service_active: bool,
}

fn spawn_async<T, F, C>(work: F, on_done: C)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    C: FnOnce(T) + 'static,
{
    let (tx, rx) = mpsc::channel::<T>();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    let mut callback = Some(on_done);
    glib::timeout_add_local(Duration::from_millis(35), move || match rx.try_recv() {
        Ok(res) => {
            if let Some(cb) = callback.take() {
                cb(res);
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

fn make_pill(text: &str, class: &str) -> Label {
    let lbl = Label::new(Some(text));
    lbl.set_halign(Align::Start);
    lbl.style_context().add_class("kanso-caption-strong");
    lbl.style_context().add_class(class);
    lbl
}

fn format_fs_badge(fs: &str) -> String {
    match fs.trim().to_ascii_lowercase().as_str() {
        "vfat" => "FAT32".to_string(),
        "exfat" => "exFAT".to_string(),
        "ntfs" | "ntfs3" => "NTFS".to_string(),
        "crypto_luks" => "LUKS".to_string(),
        "" => "UNKNOWN".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

fn drive_icon_name(drive: &StorageDrive) -> &'static str {
    if drive.is_encrypted {
        "lock-symbolic"
    } else if drive.is_external {
        if drive.transport == "usb" {
            "drive-harddisk-usb-symbolic"
        } else {
            "drive-removable-media-symbolic"
        }
    } else {
        "drive-harddisk-symbolic"
    }
}

fn policy_sync_targets(drives: &[StorageDrive]) -> (bool, bool) {
    let has_mounted = drives
        .iter()
        .any(|d| d.is_external && d.is_connected && d.is_mounted());
    let has_pinned = drives.iter().any(|d| d.is_external && d.is_pinned());
    (has_mounted, has_pinned)
}

fn refresh_usage(refs: &StorageUiRefs, result: std::io::Result<Vec<kanso_drives::Volume>>) {
    for child in refs.usage_box.children() {
        refs.usage_box.remove(&child);
    }
    let volumes = result.unwrap_or_default();
    if volumes.is_empty() {
        refs.usage_box.add(&kanso_ui::supporting(
            "Drive usage unavailable. Refresh drives to try again.",
        ));
    }
    for drive in volumes {
        let summary = format!(
            "{} used of {} · {} available",
            format_bytes_human(drive.used),
            format_bytes_human(drive.capacity),
            format_bytes_human(drive.available)
        );
        let (row, controls) = make_setting_row(&drive.name(), &summary);
        let analyze = kanso_ui::button("Analyze", kanso_ui::Action::Secondary);
        let footer = refs.footer.clone();
        analyze.connect_clicked(move |_| {
            use gtk::gio;
            let Some(app) = gio::DesktopAppInfo::new("kanso-storage.desktop") else {
                footer.set_status_warn("Install Kanso Storage to analyze this drive.");
                return;
            };
            if let Err(err) = app.launch(
                &[gio::File::for_path(&drive.path)],
                None::<&gio::AppLaunchContext>,
            ) {
                footer.set_status_warn(&format!("Cannot open Kanso Storage: {err}"));
            }
        });
        controls.add(&analyze);
        refs.usage_box.add(&row);
    }
    refs.usage_box.show_all();
}

fn refresh_drives_async(refs: Rc<StorageUiRefs>) {
    if refs.busy.get() {
        return;
    }
    refs.busy.set(true);
    refs.refresh_btn.set_sensitive(false);
    let paths = refs.paths.clone();
    spawn_async(
        move || ProbeResult {
            usage: kanso_drives::volumes(),
            drives: discover_drives(&paths),
            service_active: query_automount_service_active(),
        },
        move |res| {
            refs.busy.set(false);
            refs.refresh_btn.set_sensitive(true);

            refresh_usage(&refs, res.usage);
            let ctx = refs.service_badge.style_context();
            ctx.remove_class("kanso-badge-accent");
            ctx.remove_class("kanso-badge-neutral");
            if res.service_active {
                refs.service_badge.set_text("Automounter Active");
                ctx.add_class("kanso-badge-accent");
            } else {
                refs.service_badge.set_text("Automounter Inactive");
                ctx.add_class("kanso-badge-neutral");
            }

            match res.drives {
                Ok(drives) => {
                    *refs.drives.borrow_mut() = drives;
                    rebuild_drive_lists(&refs);
                }
                Err(err) => {
                    refs.footer
                        .set_status_warn(&format!("Failed to inspect drives: {err}"));
                }
            }
        },
    );
}

fn rebuild_drive_lists(refs: &Rc<StorageUiRefs>) {
    for child in refs.drives_box.children() {
        refs.drives_box.remove(&child);
    }
    for child in refs.internal_box.children() {
        refs.internal_box.remove(&child);
    }

    let drives = refs.drives.borrow().clone();
    let external: Vec<&StorageDrive> = drives
        .iter()
        .filter(|d| d.is_external || d.is_pinned())
        .collect();
    let internal: Vec<&StorageDrive> = drives
        .iter()
        .filter(|d| !d.is_external && !d.is_pinned())
        .collect();

    if external.is_empty() {
        let empty = Label::new(Some(
            "No external or pinned drives detected. Plug in a USB HDD, SSD, or flash drive and click Refresh.",
        ));
        empty.set_halign(Align::Start);
        empty.set_xalign(0.0);
        empty.set_line_wrap(true);
        empty.style_context().add_class("kanso-caption");
        empty.style_context().add_class("kanso-muted");
        refs.drives_box.pack_start(&empty, false, false, 4);
    } else {
        for drive in external {
            let row = build_drive_row(refs, drive);
            refs.drives_box.pack_start(&row, false, false, 0);
        }
    }
    refs.drives_box.show_all();

    if internal.is_empty() {
        refs.internal_section.hide();
    } else {
        for drive in internal {
            let row = build_drive_row(refs, drive);
            refs.internal_box.pack_start(&row, false, false, 0);
        }
        refs.internal_section.show_all();
    }

    let (has_mounted, has_pinned) = policy_sync_targets(&drives);
    if !has_mounted && !has_pinned {
        refs.remount_banner.hide();
    }
}

fn build_drive_row(refs: &Rc<StorageUiRefs>, drive: &StorageDrive) -> GtkBox {
    let outer = GtkBox::new(Orientation::Vertical, 6);
    outer.set_hexpand(true);

    let card = GtkBox::new(Orientation::Vertical, 6);
    card.set_hexpand(true);
    card.style_context().add_class("kanso-lang-row");
    if drive.is_pinned() || drive.is_mounted() {
        card.style_context().add_class("kanso-lang-row-active");
    }

    let top = GtkBox::new(Orientation::Horizontal, 10);
    top.set_hexpand(true);

    let icon = Image::from_icon_name(Some(drive_icon_name(drive)), IconSize::LargeToolbar);
    icon.set_valign(Align::Center);
    top.pack_start(&icon, false, false, 0);

    let info = GtkBox::new(Orientation::Vertical, 3);
    info.set_hexpand(true);

    let title_line = GtkBox::new(Orientation::Horizontal, 6);
    let title = Label::new(Some(&drive.display_name()));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_ellipsize(pango::EllipsizeMode::End);
    title.style_context().add_class("kanso-body-lg");
    title_line.pack_start(&title, false, false, 0);

    title_line.pack_start(
        &make_pill(&format_fs_badge(&drive.fstype), "kanso-badge-neutral"),
        false,
        false,
        0,
    );

    if drive.is_pinned() && !drive.is_connected {
        title_line.pack_start(
            &make_pill("Pinned · Unplugged", "kanso-badge-warn"),
            false,
            false,
            0,
        );
    } else if drive.is_pinned() && drive.is_mounted() {
        title_line.pack_start(&make_pill("Pinned", "kanso-badge-accent"), false, false, 0);
    } else if drive.is_pinned() {
        title_line.pack_start(
            &make_pill("Pinned · Unmounted", "kanso-badge-accent"),
            false,
            false,
            0,
        );
    } else if drive.is_encrypted {
        title_line.pack_start(&make_pill("Encrypted", "kanso-badge-warn"), false, false, 0);
    } else if drive.is_mounted() {
        title_line.pack_start(&make_pill("Mounted", "kanso-badge-accent"), false, false, 0);
    } else {
        title_line.pack_start(
            &make_pill("Unmounted", "kanso-badge-neutral"),
            false,
            false,
            0,
        );
    }
    info.pack_start(&title_line, false, false, 0);

    let mut meta_parts: Vec<String> = Vec::new();
    if drive.size_bytes > 0 {
        meta_parts.push(format_bytes_human(drive.size_bytes));
    }
    if !drive.transport.is_empty() && drive.is_connected {
        meta_parts.push(drive.transport.to_ascii_uppercase());
    }
    if !drive.device.is_empty() {
        meta_parts.push(drive.device.clone());
    }
    if let Some(mp) = &drive.mountpoint {
        meta_parts.push(mp.clone());
    } else if let Some(pin_mp) = &drive.pinned_mountpoint {
        meta_parts.push(format!("Pinned to {pin_mp}"));
    } else if !drive.model.is_empty() {
        meta_parts.push(drive.model.clone());
    }
    let meta = Label::new(Some(&meta_parts.join(" · ")));
    meta.set_halign(Align::Start);
    meta.set_xalign(0.0);
    meta.set_ellipsize(pango::EllipsizeMode::End);
    meta.set_tooltip_text(Some(&meta_parts.join(" · ")));
    meta.style_context().add_class("kanso-caption");
    meta.style_context().add_class("kanso-muted");
    info.pack_start(&meta, false, false, 0);

    top.pack_start(&info, true, true, 0);

    // Compact action buttons on the right
    let actions = GtkBox::new(Orientation::Horizontal, 6);
    actions.set_valign(Align::Center);

    if drive.is_connected && drive.is_mounted() {
        if let Some(mp) = drive.mountpoint.clone() {
            let open_btn = kanso_ui::icon_button("folder-open-symbolic", "Open in Thunar");
            open_btn.style_context().add_class("ku-compact");
            let footer = refs.footer.clone();
            open_btn.connect_clicked(move |_| {
                if let Err(err) = open_mountpoint_in_file_manager(&mp) {
                    footer.set_status_warn(&err);
                }
            });
            actions.pack_start(&open_btn, false, false, 0);
        }

        let eject_btn = kanso_ui::icon_button(
            "media-eject-symbolic",
            if drive.is_external {
                "Safely eject and power off"
            } else {
                "Safely unmount"
            },
        );
        eject_btn.style_context().add_class("ku-compact");
        let refs_c = refs.clone();
        let drive_c = drive.clone();
        eject_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let name = drive_c.display_name();
            let verb = if drive_c.is_external {
                "Ejecting"
            } else {
                "Unmounting"
            };
            refs_c.footer.set_status_ok(&format!("{verb} {name}..."));
            let refs_done = refs_c.clone();
            let d = drive_c.clone();
            spawn_async(
                move || eject_drive(&d),
                move |res| match res {
                    Ok(msg) => {
                        refs_done.footer.set_status_ok(&msg);
                        refresh_drives_async(refs_done);
                    }
                    Err(err) => {
                        refs_done.footer.set_status_warn(&err);
                        refresh_drives_async(refs_done);
                    }
                },
            );
        });
        actions.pack_start(&eject_btn, false, false, 0);
    } else if drive.is_connected && !drive.is_encrypted {
        let mount_btn = kanso_ui::button("Mount", kanso_ui::Action::Secondary);
        let refs_c = refs.clone();
        let drive_c = drive.clone();
        mount_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let qr = drive_c.is_external && refs_c.state.borrow().quick_removal;
            let name = drive_c.display_name();
            refs_c.footer.set_status_ok(&format!("Mounting {name}..."));
            let refs_done = refs_c.clone();
            let d = drive_c.clone();
            spawn_async(
                move || mount_drive(&d, qr),
                move |res| match res {
                    Ok(msg) => {
                        refs_done.footer.set_status_ok(&msg);
                        refresh_drives_async(refs_done);
                    }
                    Err(err) => {
                        refs_done.footer.set_status_warn(&err);
                        refresh_drives_async(refs_done);
                    }
                },
            );
        });
        actions.pack_start(&mount_btn, false, false, 0);
    }

    // Inline pin drawer (built lazily below card when drive is pinnable)
    let mut pin_drawer_opt: Option<GtkBox> = None;

    if drive.is_pinned() {
        let unpin_btn = Button::with_label("Unpin");
        unpin_btn.set_tooltip_text(Some("Remove permanent /mnt mount entry"));
        kanso_ui::set_action(&unpin_btn, kanso_ui::Action::Secondary);
        let refs_c = refs.clone();
        let uuid = drive.uuid.clone();
        let name = drive.display_name();
        unpin_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            refs_c
                .footer
                .set_status_ok(&format!("Authenticating to unpin {name}..."));
            let refs_done = refs_c.clone();
            let uuid_c = uuid.clone();
            let name_done = name.clone();
            spawn_async(
                move || run_pkexec_unpin_drive(&uuid_c),
                move |res| {
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => {
                            refs_done.footer.set_status_ok(&if msg.is_empty() {
                                format!("Unpinned {name_done}.")
                            } else {
                                msg
                            });
                            refresh_drives_async(refs_done);
                        }
                        Err(err) => {
                            refs_done.footer.set_status_warn(&err);
                            refresh_drives_async(refs_done);
                        }
                    }
                },
            );
        });
        actions.pack_start(&unpin_btn, false, false, 0);
    } else if drive.is_connected && !drive.is_encrypted {
        let pin_btn = Button::with_label("Pin…");
        pin_btn.set_tooltip_text(Some(
            "Lock this drive to a permanent /mnt/<Name> path at boot",
        ));
        kanso_ui::set_action(&pin_btn, kanso_ui::Action::Secondary);

        let drawer = build_pin_drawer(refs, drive);
        drawer.set_no_show_all(true);
        drawer.hide();

        let drawer_c = drawer.clone();
        pin_btn.connect_clicked(move |_| {
            if drawer_c.is_visible() {
                drawer_c.hide();
            } else {
                drawer_c.set_no_show_all(false);
                drawer_c.show_all();
            }
        });
        actions.pack_start(&pin_btn, false, false, 0);
        pin_drawer_opt = Some(drawer);
    }

    top.pack_end(&actions, false, false, 0);
    card.pack_start(&top, false, false, 0);
    outer.pack_start(&card, false, false, 0);

    if let Some(drawer) = pin_drawer_opt {
        outer.pack_start(&drawer, false, false, 0);
    }

    outer
}

fn build_pin_drawer(refs: &Rc<StorageUiRefs>, drive: &StorageDrive) -> GtkBox {
    let drawer = GtkBox::new(Orientation::Vertical, 8);
    drawer.style_context().add_class("kanso-sound-builder-box");

    let heading = Label::new(Some(&format!(
        "Pin '{}' to a permanent /mnt/<Name> path",
        drive.display_name()
    )));
    heading.set_halign(Align::Start);
    heading.set_xalign(0.0);
    heading.set_line_wrap(true);
    heading.style_context().add_class("kanso-body-lg");
    drawer.pack_start(&heading, false, false, 0);

    let note = Label::new(Some(
        "Mounts automatically at boot with nofail (never stalls startup if unplugged) and write-protects the empty mount folder so apps can't write to your OS drive. Requires administrator authentication once.",
    ));
    note.set_halign(Align::Start);
    note.set_xalign(0.0);
    note.set_line_wrap(true);
    note.style_context().add_class("kanso-caption");
    note.style_context().add_class("kanso-muted");
    drawer.pack_start(&note, false, false, 0);

    let suggested = suggest_pin_name(&drive.label, &drive.model, &drive.uuid);

    let input_row = GtkBox::new(Orientation::Horizontal, 8);
    let prefix = Label::new(Some("/mnt/"));
    prefix.style_context().add_class("kanso-monospace");
    prefix.style_context().add_class("kanso-muted");
    input_row.pack_start(&prefix, false, false, 0);

    let entry = kanso_ui::entry();
    entry.set_text(&suggested);
    entry.set_width_chars(18);
    entry.set_hexpand(true);
    input_row.pack_start(&entry, true, true, 0);

    let preview = Label::new(Some(&format!("/mnt/{suggested}")));
    preview.set_ellipsize(pango::EllipsizeMode::End);
    preview.style_context().add_class("kanso-caption-strong");
    preview.style_context().add_class("kanso-monospace");
    preview.style_context().add_class("kanso-value-badge");
    input_row.pack_start(&preview, false, false, 0);
    drawer.pack_start(&input_row, false, false, 0);

    let err_lbl = Label::new(None);
    err_lbl.set_halign(Align::Start);
    err_lbl.set_xalign(0.0);
    err_lbl.set_line_wrap(true);
    err_lbl.style_context().add_class("kanso-caption");
    err_lbl.style_context().add_class("kanso-status-warn");
    err_lbl.set_no_show_all(true);
    err_lbl.hide();
    drawer.pack_start(&err_lbl, false, false, 0);

    let btn_row = GtkBox::new(Orientation::Horizontal, 8);
    let cancel_btn = kanso_ui::button("Cancel", kanso_ui::Action::Secondary);
    let confirm_btn = kanso_ui::button(
        &format!("Pin to /mnt/{suggested}"),
        kanso_ui::Action::Primary,
    );
    btn_row.pack_end(&confirm_btn, false, false, 0);
    btn_row.pack_end(&cancel_btn, false, false, 0);
    drawer.pack_start(&btn_row, false, false, 2);

    {
        let preview = preview.clone();
        let err_lbl = err_lbl.clone();
        let confirm_btn = confirm_btn.clone();
        entry.connect_changed(move |e| {
            let text = e.text();
            let trimmed = text.trim();
            match validate_pin_name(trimmed) {
                Ok(()) => {
                    preview.set_text(&format!("/mnt/{trimmed}"));
                    confirm_btn.set_label(&format!("Pin to /mnt/{trimmed}"));
                    confirm_btn.set_sensitive(true);
                    err_lbl.hide();
                }
                Err(msg) => {
                    preview.set_text("/mnt/...");
                    confirm_btn.set_sensitive(false);
                    err_lbl.set_text(&msg);
                    err_lbl.set_no_show_all(false);
                    err_lbl.show();
                }
            }
        });
    }

    {
        let drawer_c = drawer.clone();
        cancel_btn.connect_clicked(move |_| {
            drawer_c.hide();
        });
    }

    {
        let refs_c = refs.clone();
        let entry_c = entry.clone();
        let drawer_c = drawer.clone();
        let uuid = drive.uuid.clone();
        let fstype = drive.fstype.clone();
        let is_external = drive.is_external;
        confirm_btn.connect_clicked(move |btn| {
            let chosen = entry_c.text().trim().to_string();
            if validate_pin_name(&chosen).is_err() {
                return;
            }
            btn.set_sensitive(false);
            let qr = is_external && refs_c.state.borrow().quick_removal;
            refs_c
                .footer
                .set_status_ok(&format!("Authenticating to pin drive to /mnt/{chosen}..."));
            let refs_done = refs_c.clone();
            let drawer_done = drawer_c.clone();
            let uuid_c = uuid.clone();
            let fs_c = fstype.clone();
            let chosen_c = chosen.clone();
            spawn_async(
                move || run_pkexec_pin_drive(&uuid_c, &chosen_c, &fs_c, is_external, qr),
                move |res| {
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => {
                            drawer_done.hide();
                            refs_done.footer.set_status_ok(&if msg.is_empty() {
                                format!("Pinned drive to /mnt/{chosen}.")
                            } else {
                                msg
                            });
                            refresh_drives_async(refs_done);
                        }
                        Err(err) => {
                            refs_done.footer.set_status_warn(&err);
                            refresh_drives_async(refs_done);
                        }
                    }
                },
            );
        });
    }

    drawer
}

fn summarize_remount_report(report: &RemountReport, quick_removal: bool) -> (bool, String) {
    let mode = if quick_removal {
        "Quick Removal"
    } else {
        "Better Performance"
    };
    let mut parts = Vec::new();
    if !report.remounted.is_empty() {
        parts.push(format!(
            "Remounted {} with {mode}",
            report.remounted.join(", ")
        ));
    }
    if !report.busy.is_empty() {
        parts.push(format!("in use (skipped): {}", report.busy.join(", ")));
    }
    if !report.failed.is_empty() {
        parts.push(format!("failed: {}", report.failed.join("; ")));
    }
    if let Some(err) = &report.policy_error {
        parts.push(format!("cache/pin policy note: {err}"));
    }

    let ok = report.busy.is_empty() && report.failed.is_empty() && report.policy_error.is_none();
    if parts.is_empty() {
        if report.policy_synced {
            (true, format!("Updated pinned drive policy to {mode}."))
        } else {
            (true, format!("Policy updated to {mode}."))
        }
    } else {
        (ok, parts.join(" · "))
    }
}

pub fn build_storage_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Storage & Drives",
        &[
            ("Disk usage", "storage#usage"),
            ("External drives", "storage#behavior"),
            ("Connected and pinned drives", "storage#drives"),
        ],
        "New settings apply the next time a drive is mounted.",
    );

    let initial_cfg = load_storage_config(&paths);
    let state = Rc::new(RefCell::new(initial_cfg.clone()));
    let drives_state: Rc<RefCell<Vec<StorageDrive>>> = Rc::new(RefCell::new(Vec::new()));
    let history = Rc::new(RefCell::new(UndoStack::new(initial_cfg.clone())));
    let suppress = Rc::new(Cell::new(false));
    let busy = Rc::new(Cell::new(false));

    let refresh_undo_buttons: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let cur = state.borrow().clone();
            let h = history.borrow();
            let dirty = *h.current() != cur;
            footer.update_sensitivity(h.can_undo() || dirty, h.can_redo() && !dirty);
        })
    };

    // ── External Drive Behavior ─────────────────────────────────────
    let usage_card = make_section("Disk usage", None);
    let usage_box = GtkBox::new(Orientation::Vertical, 8);
    usage_box.add(&kanso_ui::supporting("Checking drive space…"));
    usage_card.add(&usage_box);
    body.add(&usage_card);
    let behavior_card = make_section(
        "External drives",
        Some("Internal and encrypted drives are excluded from automatic mounting."),
    );

    let (am_row, am_ctrl) = make_setting_row(
        "Auto-mount external drives",
        "Mount at login or when connected while the screen is unlocked.",
    );
    let auto_mount_sw = kanso_ui::settings::toggle(initial_cfg.auto_mount);
    am_ctrl.pack_start(&auto_mount_sw, false, false, 0);
    behavior_card.pack_start(&am_row, false, false, 0);

    let (qr_row, qr_ctrl) = make_setting_row(
        "Quick removal",
        "Write changes more frequently on FAT32, ext4 and Btrfs. Always eject exFAT and NTFS drives first. With quick removal off, eject every drive before unplugging.",
    );
    let quick_removal_sw = kanso_ui::settings::toggle(initial_cfg.quick_removal);
    qr_ctrl.pack_start(&quick_removal_sw, false, false, 0);
    behavior_card.pack_start(&qr_row, false, false, 0);

    // Inline 1-click remount offer banner (hidden until Quick Removal is toggled with active mounts)
    let remount_banner = GtkBox::new(Orientation::Vertical, 8);
    remount_banner
        .style_context()
        .add_class("kanso-info-banner");
    remount_banner
        .style_context()
        .add_class("kanso-info-banner-accent");
    remount_banner.set_no_show_all(true);
    remount_banner.hide();

    let remount_top = GtkBox::new(Orientation::Horizontal, 8);
    let remount_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
    remount_icon.set_valign(Align::Start);
    remount_top.pack_start(&remount_icon, false, false, 0);
    let remount_msg = Label::new(Some(
        "Quick Removal changed. New mounts use this mode automatically — remount connected drives to apply it immediately.",
    ));
    remount_msg.set_halign(Align::Start);
    remount_msg.set_xalign(0.0);
    remount_msg.set_line_wrap(true);
    remount_msg.style_context().add_class("kanso-caption");
    remount_top.pack_start(&remount_msg, true, true, 0);
    remount_banner.pack_start(&remount_top, false, false, 0);

    let remount_btns = GtkBox::new(Orientation::Horizontal, 8);
    let remount_later_btn = kanso_ui::button("Later", kanso_ui::Action::Secondary);
    let remount_btn = kanso_ui::button("Remount Connected Drives", kanso_ui::Action::Primary);
    remount_btns.pack_end(&remount_btn, false, false, 0);
    remount_btns.pack_end(&remount_later_btn, false, false, 0);
    remount_banner.pack_start(&remount_btns, false, false, 0);
    behavior_card.pack_start(&remount_banner, false, false, 0);

    // Service status badge + Reset Defaults
    let meta_bar = GtkBox::new(Orientation::Horizontal, 8);
    let service_badge = make_pill("Checking Automounter…", "kanso-badge-neutral");
    meta_bar.pack_start(&service_badge, false, false, 0);
    let reset_btn = kanso_ui::button("Reset Defaults", kanso_ui::Action::Secondary);
    meta_bar.pack_end(&reset_btn, false, false, 0);
    behavior_card.pack_start(&meta_bar, false, false, 2);

    body.pack_start(&behavior_card, false, false, 0);

    // ── Connected & Pinned Drives ───────────────────────────────────
    let drives_card = make_section("Connected and pinned drives", None);

    let header_bar = kanso_ui::row();
    header_bar.pack_start(
        &kanso_ui::supporting(
            "Pin a drive to keep the same folder under /mnt each time you connect it.",
        ),
        true,
        true,
        0,
    );
    let refresh_btn = kanso_ui::icon_button("view-refresh-symbolic", "Refresh drives");
    header_bar.add(&refresh_btn);
    drives_card.add(&header_bar);

    let drives_box = GtkBox::new(Orientation::Vertical, 8);
    let loading_lbl = Label::new(Some("Scanning connected drives..."));
    loading_lbl.set_halign(Align::Start);
    loading_lbl.set_xalign(0.0);
    loading_lbl.style_context().add_class("kanso-caption");
    loading_lbl.style_context().add_class("kanso-muted");
    drives_box.pack_start(&loading_lbl, false, false, 4);
    drives_card.pack_start(&drives_box, false, false, 0);

    // Secondary internal data drives subsection (hidden if none exist)
    let internal_section = GtkBox::new(Orientation::Vertical, 8);
    internal_section.set_margin_top(6);
    let int_title = Label::new(Some("Other Internal Data Drives"));
    int_title.set_halign(Align::Start);
    int_title.set_xalign(0.0);
    int_title.style_context().add_class("kanso-body-lg");
    internal_section.pack_start(&int_title, false, false, 0);

    let int_sub = Label::new(Some(
        "Secondary internal partitions are never auto-mounted by default, but can be mounted on demand or pinned to /mnt/<Name>.",
    ));
    int_sub.set_halign(Align::Start);
    int_sub.set_xalign(0.0);
    int_sub.set_line_wrap(true);
    int_sub.style_context().add_class("kanso-caption");
    int_sub.style_context().add_class("kanso-muted");
    internal_section.pack_start(&int_sub, false, false, 0);

    let internal_box = GtkBox::new(Orientation::Vertical, 8);
    internal_section.pack_start(&internal_box, false, false, 0);
    internal_section.set_no_show_all(true);
    internal_section.hide();
    drives_card.pack_start(&internal_section, false, false, 0);

    body.pack_start(&drives_card, false, false, 0);

    let refs = Rc::new(StorageUiRefs {
        paths: paths.clone(),
        state: state.clone(),
        drives: drives_state,
        footer: footer.clone(),
        usage_box,
        service_badge,
        remount_banner: remount_banner.clone(),
        remount_btn: remount_btn.clone(),
        remount_msg: remount_msg.clone(),
        drives_box,
        internal_section,
        internal_box,
        refresh_btn: refresh_btn.clone(),
        busy,
    });

    let apply_cfg_now: Rc<dyn Fn(bool, bool)> = {
        let refs = refs.clone();
        Rc::new(move |qr_changed: bool, am_turned_on: bool| {
            let cfg = refs.state.borrow().clone();
            match apply_storage_config(&refs.paths, &cfg, false) {
                Ok(_) => {
                    let mode = if cfg.quick_removal {
                        "Quick Removal"
                    } else {
                        "Better Performance"
                    };
                    refs.footer.set_status_ok(&format!(
                        "Saved storage settings (Auto-mount: {}, Mode: {mode}).",
                        if cfg.auto_mount { "On" } else { "Off" }
                    ));
                    if qr_changed {
                        let (has_mounted, has_pinned) = policy_sync_targets(&refs.drives.borrow());
                        if has_mounted || has_pinned {
                            let (msg, btn_label) = match (has_mounted, has_pinned) {
                                (true, true) => (
                                    format!(
                                        "Switched to {mode}. Apply now to remount connected drives and update pinned /etc/fstab entries."
                                    ),
                                    "Apply & Remount Drives",
                                ),
                                (true, false) => (
                                    format!(
                                        "Switched to {mode}. New mounts use it automatically — remount connected drives to apply it now."
                                    ),
                                    "Remount Connected Drives",
                                ),
                                (false, true) => (
                                    format!(
                                        "Switched to {mode}. Update pinned /etc/fstab entries so pinned drives use this mode on next mount."
                                    ),
                                    "Update Pinned Drive Policy",
                                ),
                                (false, false) => unreachable!(),
                            };
                            refs.remount_msg.set_text(&msg);
                            refs.remount_btn.set_label(btn_label);
                            refs.remount_banner.set_no_show_all(false);
                            refs.remount_banner.show_all();
                        }
                    }
                    // If auto_mount was just turned on, refresh drive state after automount sweep.
                    if am_turned_on && cfg.auto_mount {
                        let refs_delayed = refs.clone();
                        glib::timeout_add_local_once(Duration::from_millis(450), move || {
                            refresh_drives_async(refs_delayed);
                        });
                    }
                }
                Err(err) => {
                    refs.footer
                        .set_status_warn(&format!("Failed to save storage settings: {err}"));
                }
            }
        })
    };

    // Wire switches
    {
        let state = state.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let apply = apply_cfg_now.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        auto_mount_sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                let was_on = state.borrow().auto_mount;
                state.borrow_mut().auto_mount = active;
                history.borrow_mut().record(state.borrow().clone());
                refresh_undo();
                apply(false, !was_on && active);
            }
            glib::Propagation::Proceed
        });
    }

    {
        let state = state.clone();
        let history = history.clone();
        let suppress = suppress.clone();
        let apply = apply_cfg_now.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        quick_removal_sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                state.borrow_mut().quick_removal = active;
                history.borrow_mut().record(state.borrow().clone());
                refresh_undo();
                apply(true, false);
            }
            glib::Propagation::Proceed
        });
    }

    // Wire Remount banner buttons
    {
        let banner = remount_banner.clone();
        remount_later_btn.connect_clicked(move |_| {
            banner.hide();
        });
    }

    {
        let refs = refs.clone();
        remount_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let qr = refs.state.borrow().quick_removal;
            let paths = refs.paths.clone();
            refs.footer
                .set_status_ok("Remounting connected drives with updated policy...");
            let refs_done = refs.clone();
            spawn_async(
                move || remount_connected_drives(&paths, qr),
                move |report| {
                    schedule_refocus_own_window();
                    refs_done.remount_btn.set_sensitive(true);
                    let (ok, summary) = summarize_remount_report(&report, qr);
                    if ok {
                        refs_done.remount_banner.hide();
                        refs_done.footer.set_status_ok(&summary);
                    } else {
                        refs_done.footer.set_status_warn(&summary);
                    }
                    refresh_drives_async(refs_done);
                },
            );
        });
    }

    // Wire Refresh button
    {
        let refs = refs.clone();
        refresh_btn.connect_clicked(move |_| {
            refresh_drives_async(refs.clone());
        });
    }

    // Sync widgets helper
    let sync_switches: Rc<dyn Fn(&StorageConfig)> = {
        let auto_mount_sw = auto_mount_sw.clone();
        let quick_removal_sw = quick_removal_sw.clone();
        let suppress = suppress.clone();
        Rc::new(move |cfg: &StorageConfig| {
            suppress.set(true);
            auto_mount_sw.set_active(cfg.auto_mount);
            quick_removal_sw.set_active(cfg.quick_removal);
            suppress.set(false);
        })
    };

    // Wire Reset Defaults
    {
        let state = state.clone();
        let history = history.clone();
        let sync = sync_switches.clone();
        let apply = apply_cfg_now.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        reset_btn.connect_clicked(move |_| {
            let defaults = StorageConfig::default();
            let prev = state.borrow().clone();
            let qr_changed = prev.quick_removal != defaults.quick_removal;
            let am_turned_on = !prev.auto_mount && defaults.auto_mount;
            *state.borrow_mut() = defaults.clone();
            sync(&defaults);
            history.borrow_mut().record(defaults);
            refresh_undo();
            apply(qr_changed, am_turned_on);
        });
    }

    // Wire Undo / Redo
    let do_undo: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        let history = history.clone();
        let sync = sync_switches.clone();
        let apply = apply_cfg_now.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        Rc::new(move || {
            let prev = history.borrow_mut().undo();
            if let Some(cfg) = prev {
                let old = state.borrow().clone();
                let qr_changed = old.quick_removal != cfg.quick_removal;
                let am_turned_on = !old.auto_mount && cfg.auto_mount;
                *state.borrow_mut() = cfg.clone();
                sync(&cfg);
                refresh_undo();
                apply(qr_changed, am_turned_on);
                true
            } else {
                false
            }
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let state = state.clone();
        let history = history.clone();
        let sync = sync_switches.clone();
        let apply = apply_cfg_now.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        Rc::new(move || {
            let next = history.borrow_mut().redo();
            if let Some(cfg) = next {
                let old = state.borrow().clone();
                let qr_changed = old.quick_removal != cfg.quick_removal;
                let am_turned_on = !old.auto_mount && cfg.auto_mount;
                *state.borrow_mut() = cfg.clone();
                sync(&cfg);
                refresh_undo();
                apply(qr_changed, am_turned_on);
                true
            } else {
                false
            }
        })
    };

    let do_reset_history: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        Rc::new(move || {
            history.borrow_mut().reset(state.borrow().clone());
            refresh_undo();
        })
    };

    {
        let u = do_undo.clone();
        footer.undo_btn.connect_clicked(move |_| {
            u();
        });
    }
    {
        let r = do_redo.clone();
        footer.redo_btn.connect_clicked(move |_| {
            r();
        });
    }
    refresh_undo_buttons();

    let do_reload: Rc<dyn Fn()> = {
        let refs = refs.clone();
        let history = history.clone();
        let sync = sync_switches.clone();
        let refresh_undo = refresh_undo_buttons.clone();
        Rc::new(move || {
            let reloaded = load_storage_config(&refs.paths);
            *refs.state.borrow_mut() = reloaded.clone();
            sync(&reloaded);
            history.borrow_mut().reset(reloaded);
            refresh_undo();
            refresh_drives_async(refs.clone());
        })
    };

    // Initial asynchronous drive scan
    refresh_drives_async(refs);

    let undo_handle = PageUndoHandle::new(
        move || do_undo(),
        move || do_redo(),
        move || do_reset_history(),
    );

    BuiltPage {
        root: container.upcast(),
        scroller: scrolled,
        undo: Some(undo_handle),
        reload: Some(do_reload),
        anchors: Default::default(),
    }
    .with_anchor("usage", &usage_card)
    .with_anchor("behavior", &behavior_card)
    .with_anchor("drives", &drives_card)
}

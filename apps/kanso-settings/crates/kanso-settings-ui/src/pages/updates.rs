use crate::pages::{make_card, make_page_scaffold, make_setting_row, BuiltPage};
use gtk::glib;
use gtk::prelude::*;
use gtk::{Align, Box as GtkBox, Button, Label, Orientation, ProgressBar};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::tools::launch_detached;
use kanso_settings_core::updates::{
    build_upgrade_shell_command, probe_disk_space, run_update_check, UpdateChannel,
    UpdateCheckReport,
};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct UpdateUiRefs {
    snapshot_val: Label,
    repo_val: Label,
    status_lbl: Label,
    root_bar: ProgressBar,
    root_desc: Label,
    esp_bar: ProgressBar,
    esp_desc: Label,
    notices_box: GtkBox,
    pkg_list_box: GtkBox,
    check_btn: Button,
    install_btn: Button,
}

pub fn build_updates_page(paths: KansoPaths) -> BuiltPage {
    let (scrolled, body) = make_page_scaffold(
        "System Updates",
        "Staged Arch snapshot & [kanso] updates with automatic Btrfs pre/post snapshots via snap-pac.",
    );

    // ── Card 1: Snapshot & Action Controls ──────────────────────────────────
    let status_card = make_card(
        "Staged Snapshot Status",
        Some("Updates always run a full atomic `pacman -Syu` against the pinned snapshot — never partial upgrades."),
    );

    let (snap_row, snap_ctrl) = make_setting_row(
        "Active Snapshot Date",
        "Pinned Arch Linux Archive / staged mirror date managed by kanso-mirrorlist.",
    );
    let snapshot_val = Label::new(Some("Checking..."));
    snapshot_val
        .style_context()
        .add_class("kanso-caption-strong");
    snapshot_val.style_context().add_class("kanso-monospace");
    snapshot_val.style_context().add_class("kanso-value-badge");
    snap_ctrl.pack_start(&snapshot_val, false, false, 0);
    status_card.pack_start(&snap_row, false, false, 0);

    let (repo_row, repo_ctrl) = make_setting_row(
        "Repository Priority",
        "[kanso] must sit above [extra] to preserve patched Wayfire and custom packages.",
    );
    let repo_val = Label::new(Some("Checking..."));
    repo_val.style_context().add_class("kanso-caption-strong");
    repo_val.style_context().add_class("kanso-monospace");
    repo_val.style_context().add_class("kanso-value-badge");
    repo_ctrl.pack_start(&repo_val, false, false, 0);
    status_card.pack_start(&repo_row, false, false, 0);

    let status_lbl = Label::new(Some("Ready to check for staged updates."));
    status_lbl.set_halign(Align::Start);
    status_lbl.set_xalign(0.0);
    status_lbl.set_line_wrap(true);
    status_lbl.style_context().add_class("kanso-caption");
    status_lbl.style_context().add_class("kanso-muted");

    let action_bar = GtkBox::new(Orientation::Horizontal, 8);
    let check_btn = Button::with_label("Check for Updates");
    check_btn.style_context().add_class("kanso-btn-secondary");

    let install_btn = Button::with_label("Install Updates (pacman -Syu)");
    install_btn.style_context().add_class("kanso-btn-primary");
    install_btn.set_sensitive(false);

    action_bar.pack_end(&install_btn, false, false, 0);
    action_bar.pack_end(&check_btn, false, false, 0);
    status_card.pack_start(&status_lbl, false, false, 0);
    status_card.pack_start(&action_bar, false, false, 4);
    body.pack_start(&status_card, false, false, 0);

    // ── Card 2: Root & 2 GB ESP Space Guard ─────────────────────────────────
    let space_card = make_card(
        "Pre-Upgrade Space Guard",
        Some("Verifies headroom on both root (/) and the 2 GB UEFI ESP (/boot) for dual kernels before upgrading."),
    );

    let initial_space = probe_disk_space();

    let root_desc = Label::new(Some(&format!(
        "Root (/): {:.2} GiB free of {:.2} GiB",
        initial_space.root.avail_gib(),
        initial_space.root.total_gib()
    )));
    root_desc.set_halign(Align::Start);
    root_desc.set_xalign(0.0);
    root_desc.set_line_wrap(true);
    root_desc.style_context().add_class("kanso-body-strong");
    root_desc.style_context().add_class("kanso-setting-title");
    let root_bar = ProgressBar::new();
    root_bar.set_fraction(initial_space.root.used_fraction());
    space_card.pack_start(&root_desc, false, false, 0);
    space_card.pack_start(&root_bar, false, false, 0);

    let esp_desc = Label::new(Some(
        &initial_space
            .esp
            .as_ref()
            .map(|e| {
                format!(
                    "ESP ({}): {:.0} MiB free of {:.0} MiB",
                    e.mount_point,
                    e.avail_mib(),
                    e.total_bytes as f64 / (1024.0 * 1024.0)
                )
            })
            .unwrap_or_else(|| "ESP (/boot): not mounted".to_string()),
    ));
    esp_desc.set_halign(Align::Start);
    esp_desc.set_xalign(0.0);
    esp_desc.set_line_wrap(true);
    esp_desc.style_context().add_class("kanso-body-strong");
    esp_desc.style_context().add_class("kanso-setting-title");
    let esp_bar = ProgressBar::new();
    esp_bar.set_fraction(
        initial_space
            .esp
            .as_ref()
            .map(|e| e.used_fraction())
            .unwrap_or(0.0),
    );
    space_card.pack_start(&esp_desc, false, false, 4);
    space_card.pack_start(&esp_bar, false, false, 0);
    body.pack_start(&space_card, false, false, 0);

    // ── Card 3: Release Notes, Reboot & Warnings ────────────────────────────
    let notes_card = make_card(
        "Release Notes & Advisories",
        Some("Highlights, security advisories, and reboot requirements for the active candidate batch."),
    );
    let notices_box = GtkBox::new(Orientation::Vertical, 6);
    let placeholder_notice = Label::new(Some(
        "Click 'Check for Updates' to inspect pending updates.",
    ));
    placeholder_notice.set_halign(Align::Start);
    placeholder_notice.set_xalign(0.0);
    placeholder_notice.set_line_wrap(true);
    placeholder_notice
        .style_context()
        .add_class("kanso-caption");
    placeholder_notice.style_context().add_class("kanso-muted");
    notices_box.pack_start(&placeholder_notice, false, false, 0);
    notes_card.pack_start(&notices_box, false, false, 0);
    body.pack_start(&notes_card, false, false, 0);

    // ── Card 4: Pending Packages ────────────────────────────────────────────
    let pkg_card = make_card(
        "Pending Packages",
        Some("Packages ready to upgrade from the active snapshot and [kanso] repository."),
    );
    let pkg_list_box = GtkBox::new(Orientation::Vertical, 4);
    let placeholder_pkg = Label::new(Some("No check performed yet."));
    placeholder_pkg.set_halign(Align::Start);
    placeholder_pkg.set_xalign(0.0);
    placeholder_pkg.set_line_wrap(true);
    placeholder_pkg.style_context().add_class("kanso-caption");
    placeholder_pkg.style_context().add_class("kanso-muted");
    pkg_list_box.pack_start(&placeholder_pkg, false, false, 0);
    pkg_card.pack_start(&pkg_list_box, false, false, 0);
    body.pack_start(&pkg_card, false, false, 0);

    let refs = Rc::new(UpdateUiRefs {
        snapshot_val,
        repo_val,
        status_lbl,
        root_bar,
        root_desc,
        esp_bar,
        esp_desc,
        notices_box,
        pkg_list_box,
        check_btn,
        install_btn,
    });

    let trigger_check = {
        let paths = paths.clone();
        let refs = refs.clone();
        Rc::new(move || {
            refs.check_btn.set_sensitive(false);
            refs.install_btn.set_sensitive(false);
            refs.status_lbl
                .set_text("Checking staged snapshot and [kanso] repository...");

            let (tx, rx) = mpsc::channel::<UpdateCheckReport>();
            let paths_bg = paths.clone();
            thread::spawn(move || {
                let report = run_update_check(&paths_bg);
                let _ = tx.send(report);
            });

            let refs_ui = refs.clone();
            glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
                Ok(report) => {
                    populate_report(&refs_ui, &report);
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    refs_ui.check_btn.set_sensitive(true);
                    refs_ui.status_lbl.set_text("Update check interrupted.");
                    glib::ControlFlow::Break
                }
            });
        })
    };

    {
        let trigger = trigger_check.clone();
        refs.check_btn.connect_clicked(move |_| trigger());
    }

    {
        let status_lbl = refs.status_lbl.clone();
        refs.install_btn.connect_clicked(move |_| {
            let shell_cmd = build_upgrade_shell_command();
            match launch_detached("foot", &["--title", "Kanso OS System Update", "sh", "-c", shell_cmd]) {
                Ok(()) => status_lbl.set_text(
                    "Launched `pacman -Syu` in Foot terminal (snap-pac will create Btrfs snapshots).",
                ),
                Err(err) => status_lbl.set_text(&format!("Could not launch Foot terminal: {err}")),
            }
        });
    }

    // Run initial non-blocking check right after page creation (now only on first visit!)
    trigger_check();

    let do_reload: Rc<dyn Fn()> = {
        let refs = refs.clone();
        Rc::new(move || {
            let space = probe_disk_space();
            refs.root_desc.set_text(&format!(
                "Root (/): {:.2} GiB free of {:.2} GiB ({})",
                space.root.avail_gib(),
                space.root.total_gib(),
                if space.root.ok { "OK" } else { "LOW SPACE" }
            ));
            refs.root_bar.set_fraction(space.root.used_fraction());
            if let Some(esp) = &space.esp {
                refs.esp_desc.set_text(&format!(
                    "ESP ({}): {:.0} MiB free of {:.0} MiB ({})",
                    esp.mount_point,
                    esp.avail_mib(),
                    esp.total_bytes as f64 / (1024.0 * 1024.0),
                    if esp.ok { "OK" } else { "LOW SPACE" }
                ));
                refs.esp_bar.set_fraction(esp.used_fraction());
            }
        })
    };

    BuiltPage {
        root: scrolled.clone().upcast(),
        scroller: scrolled,
        undo: None,
        reload: Some(do_reload),
        anchors: Default::default(),
    }
    .with_anchor("status", &status_card)
    .with_anchor("space", &space_card)
    .with_anchor("notes", &notes_card)
    .with_anchor("packages", &pkg_card)
}

fn populate_report(refs: &UpdateUiRefs, report: &UpdateCheckReport) {
    refs.check_btn.set_sensitive(true);

    refs.snapshot_val.set_text(
        report
            .snapshot_date
            .as_deref()
            .unwrap_or("Not pinned / unknown"),
    );

    if report.kanso_above_extra {
        refs.repo_val.set_text("PASS ([kanso] > [extra])");
    } else if report.repo_order.is_empty() {
        refs.repo_val.set_text("pacman-conf unavailable");
    } else {
        refs.repo_val.set_text("WARN ([kanso] below [extra])");
    }

    refs.root_desc.set_text(&format!(
        "Root (/): {:.2} GiB free of {:.2} GiB ({})",
        report.space.root.avail_gib(),
        report.space.root.total_gib(),
        if report.space.root.ok {
            "OK"
        } else {
            "LOW SPACE"
        }
    ));
    refs.root_bar
        .set_fraction(report.space.root.used_fraction());

    if let Some(esp) = &report.space.esp {
        refs.esp_desc.set_text(&format!(
            "ESP ({}): {:.0} MiB free of {:.0} MiB ({})",
            esp.mount_point,
            esp.avail_mib(),
            esp.total_bytes as f64 / (1024.0 * 1024.0),
            if esp.ok { "OK" } else { "LOW SPACE" }
        ));
        refs.esp_bar.set_fraction(esp.used_fraction());
    }

    // Clear and repopulate notices
    for child in refs.notices_box.children() {
        refs.notices_box.remove(&child);
    }

    if let Some(manifest) = &report.release_manifest {
        let chan = match manifest.channel {
            UpdateChannel::Security => "Security Update",
            UpdateChannel::Scheduled => "Scheduled System Update",
        };
        let header = Label::new(Some(&format!(
            "{chan} — Kanso {} ({}): {}",
            manifest.version, manifest.snapshot_date, manifest.summary
        )));
        header.set_halign(Align::Start);
        header.set_line_wrap(true);
        header.style_context().add_class("kanso-body-strong");
        header.style_context().add_class("kanso-setting-title");
        refs.notices_box.pack_start(&header, false, false, 0);

        for item in &manifest.highlights {
            let lbl = Label::new(Some(&format!("• {item}")));
            lbl.set_halign(Align::Start);
            lbl.set_line_wrap(true);
            lbl.style_context().add_class("kanso-caption");
            lbl.style_context().add_class("kanso-muted");
            refs.notices_box.pack_start(&lbl, false, false, 0);
        }
    }

    if report.reboot_required {
        let reboot = Label::new(Some(
            "Reboot recommended after installing: kernel, NVIDIA driver, Wayfire, or core system libraries will be updated.",
        ));
        reboot.set_halign(Align::Start);
        reboot.set_line_wrap(true);
        reboot.style_context().add_class("kanso-caption-strong");
        reboot.style_context().add_class("kanso-status-warn");
        refs.notices_box.pack_start(&reboot, false, false, 2);
    }

    if report.keyring_update_needed {
        let kr = Label::new(Some(
            "Keyring update included (`archlinux-keyring` / `kanso-keyring`) — handled cleanly by full `pacman -Syu`.",
        ));
        kr.set_halign(Align::Start);
        kr.set_line_wrap(true);
        kr.style_context().add_class("kanso-caption-strong");
        kr.style_context().add_class("kanso-status-ok");
        refs.notices_box.pack_start(&kr, false, false, 2);
    }

    for warn in &report.warnings {
        let w = Label::new(Some(&format!("Warning: {warn}")));
        w.set_halign(Align::Start);
        w.set_line_wrap(true);
        w.style_context().add_class("kanso-caption-strong");
        w.style_context().add_class("kanso-status-warn");
        refs.notices_box.pack_start(&w, false, false, 2);
    }

    if refs.notices_box.children().is_empty() {
        let ok = Label::new(Some("No advisories or warnings for the current snapshot."));
        ok.set_halign(Align::Start);
        ok.style_context().add_class("kanso-caption-strong");
        ok.style_context().add_class("kanso-status-ok");
        refs.notices_box.pack_start(&ok, false, false, 0);
    }
    refs.notices_box.show_all();

    // Clear and repopulate pending packages
    for child in refs.pkg_list_box.children() {
        refs.pkg_list_box.remove(&child);
    }

    if report.pending.is_empty() {
        let up_to_date = Label::new(Some(&format!(
            "Your system is up to date for this snapshot (checked via {}).",
            report.check_method
        )));
        up_to_date.set_halign(Align::Start);
        up_to_date.style_context().add_class("kanso-caption-strong");
        up_to_date.style_context().add_class("kanso-status-ok");
        refs.pkg_list_box.pack_start(&up_to_date, false, false, 0);
        refs.status_lbl.set_text("System is up to date.");
        refs.install_btn.set_sensitive(false);
    } else {
        refs.status_lbl.set_text(&format!(
            "{} package update(s) available (via {}).",
            report.pending.len(),
            report.check_method
        ));
        refs.install_btn.set_sensitive(report.space.ok);

        for pkg in &report.pending {
            let row = GtkBox::new(Orientation::Horizontal, 12);
            row.style_context().add_class("kanso-pkg-row");

            let name_lbl = Label::new(Some(&pkg.name));
            name_lbl.set_halign(Align::Start);
            name_lbl.style_context().add_class("kanso-body-strong");
            name_lbl.style_context().add_class("kanso-setting-title");

            let ver_lbl = Label::new(Some(&format!("{} → {}", pkg.old_version, pkg.new_version)));
            ver_lbl.set_halign(Align::End);
            ver_lbl.style_context().add_class("kanso-caption");
            ver_lbl.style_context().add_class("kanso-monospace");
            ver_lbl.style_context().add_class("kanso-muted");

            row.pack_start(&name_lbl, true, true, 0);
            if pkg.requires_reboot {
                let tag = Label::new(Some("Reboot"));
                tag.style_context().add_class("kanso-caption-strong");
                tag.style_context().add_class("kanso-status-warn");
                row.pack_start(&tag, false, false, 0);
            }
            row.pack_end(&ver_lbl, false, false, 0);
            refs.pkg_list_box.pack_start(&row, false, false, 0);
        }
    }
    refs.pkg_list_box.show_all();
}

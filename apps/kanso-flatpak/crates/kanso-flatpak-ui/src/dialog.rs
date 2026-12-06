//! Minimalistic Acrylic GTK3 dialogs for installing Flatpak apps/links/repos and uninstalling apps.

use crate::style::install_css;
use gtk::gdk::keys::constants as keys;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib::{self, ControlFlow, Propagation};
use gtk::pango::{EllipsizeMode, WrapMode};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, CheckButton, Expander, IconSize, Image, Label, Orientation,
    PolicyType, ProgressBar, ScrolledWindow, Stack, StackTransitionType, TextView, Window,
    WindowPosition, WindowType,
};
use kanso_flatpak_core::format::{format_bytes, LoadedIcon};
use kanso_flatpak_core::manager::{
    find_installed_app, launch_flatpak_app_detached, CancelHandle, InstallScope, InstalledApp,
    ProgressUpdate,
};
use kanso_flatpak_core::paths::KansoFlatpakPaths;
use kanso_flatpak_core::permissions::{PermissionRisk, SandboxSummary};
use kanso_flatpak_core::target::{
    execute_install, execute_uninstall, inspect_target, InspectOptions, InspectedApp,
    InspectedRepo, InspectedTarget, TargetKind,
};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tempfile::Builder;

enum WorkerMessage {
    Progress(ProgressUpdate),
    Done(Result<String, String>),
}

/// Runs the full interactive Acrylic GTK3 install flow for any Flatpak file or link:
/// Loading -> Confirmation -> In-Place Progress -> Complete (Open) / Error.
pub fn show_open_flow(paths: &KansoFlatpakPaths, raw_input: &str) -> Result<bool, String> {
    init_gtk_app()?;
    let _provider = install_css(paths);

    let window = build_kanso_dialog_window("Install Flatpak", 500);
    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    stack.set_vhomogeneous(false);
    stack.set_hhomogeneous(true);

    let active_cancel: Rc<RefCell<Option<Arc<CancelHandle>>>> = Rc::new(RefCell::new(None));
    let succeeded = Rc::new(Cell::new(false));

    // Page 1: Immediate loading state while inspecting remote/local metadata off the GTK thread
    let (loading_page, loading_bar) = build_loading_page(&window, raw_input);
    stack.add_named(&loading_page, "loading");
    stack.set_visible_child_name("loading");

    window.add(&stack);

    {
        let cancel_ref = Rc::clone(&active_cancel);
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape {
                if let Some(handle) = cancel_ref.borrow().as_ref() {
                    handle.cancel();
                } else {
                    win.close();
                }
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }
    {
        let cancel_ref = Rc::clone(&active_cancel);
        window.connect_destroy(move |_| {
            if let Some(handle) = cancel_ref.borrow().as_ref() {
                handle.cancel();
            }
            gtk::main_quit();
        });
    }

    // Spawn inspection worker thread
    let (inspect_tx, inspect_rx) = mpsc::channel::<Result<InspectedTarget, String>>();
    {
        let paths_bg = paths.clone();
        let input_bg = raw_input.to_string();
        std::thread::spawn(move || {
            let res = inspect_target(&paths_bg, &input_bg, InspectOptions { offline: false });
            let _ = inspect_tx.send(res);
        });
    }

    // Poll inspection completion & gently pulse loading bar
    {
        let stack_ui = stack.clone();
        let window_ui = window.clone();
        let cancel_ui = Rc::clone(&active_cancel);
        let ok_ui = Rc::clone(&succeeded);
        let paths_ui = paths.clone();
        glib::timeout_add_local(Duration::from_millis(75), move || {
            match inspect_rx.try_recv() {
                Ok(Ok(target)) => {
                    let target_rc = Rc::new(RefCell::new(Some(target)));
                    let confirm_page = build_confirm_page(
                        &window_ui,
                        &stack_ui,
                        &paths_ui,
                        Rc::clone(&target_rc),
                        Rc::clone(&cancel_ui),
                        Rc::clone(&ok_ui),
                    );
                    stack_ui.add_named(&confirm_page, "confirm");
                    confirm_page.show_all();
                    stack_ui.set_visible_child_name("confirm");
                    ControlFlow::Break
                }
                Ok(Err(err)) => {
                    window_ui.set_title("Flatpak Error");
                    let err_page = build_error_page(&window_ui, "Cannot open Flatpak", &err, None);
                    stack_ui.add_named(&err_page, "error");
                    err_page.show_all();
                    stack_ui.set_visible_child_name("error");
                    ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => {
                    loading_bar.pulse();
                    ControlFlow::Continue
                }
                Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
            }
        });
    }

    window.show_all();
    window.present();
    gtk::main();

    Ok(succeeded.get())
}

/// Runs the Acrylic GTK3 uninstall confirmation + live progress dialog for an installed Flatpak app.
pub fn show_uninstall_flow(
    paths: &KansoFlatpakPaths,
    app_id: &str,
    scope_filter: Option<InstallScope>,
) -> Result<bool, String> {
    init_gtk_app()?;
    let _provider = install_css(paths);

    let Some(app) = find_installed_app(app_id, scope_filter) else {
        show_error_dialog(
            paths,
            "Flatpak not found",
            &format!("No installed Flatpak application matching '{app_id}' was found."),
        );
        return Ok(false);
    };

    show_uninstall_dialog_for_app(paths, app, false)
}

fn show_uninstall_dialog_for_app(
    paths: &KansoFlatpakPaths,
    app: InstalledApp,
    demo_mode: bool,
) -> Result<bool, String> {
    let window = build_kanso_dialog_window("Uninstall Flatpak", 460);
    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    stack.set_vhomogeneous(false);
    stack.set_hhomogeneous(true);

    let active_cancel: Rc<RefCell<Option<Arc<CancelHandle>>>> = Rc::new(RefCell::new(None));
    let uninstalled = Rc::new(Cell::new(false));

    let root = make_page_root();

    let header = GtkBox::new(Orientation::Horizontal, 14);
    header.set_valign(Align::Center);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-flatpak-icon-badge-compact");
    let icon_path = paths.find_exported_icon(&app.app_id);
    let icon_widget = build_icon_for_installed(
        icon_path.as_deref(),
        &app.app_id,
        44,
        "edit-delete-symbolic",
    );
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let text_col = GtkBox::new(Orientation::Vertical, 4);
    text_col.set_hexpand(true);

    let title = Label::new(Some(&format!("Uninstall “{}”?", app.name)));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.set_max_width_chars(34);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-flatpak-title");

    let subtitle = Label::new(Some(
        "This removes the Flatpak application and its launcher entry.",
    ));
    subtitle.set_halign(Align::Start);
    subtitle.set_xalign(0.0);
    subtitle.set_line_wrap(true);
    subtitle.set_max_width_chars(44);
    subtitle.style_context().add_class("kanso-body");
    subtitle.style_context().add_class("kanso-flatpak-subtitle");

    text_col.pack_start(&title, false, false, 0);
    text_col.pack_start(&subtitle, false, false, 0);
    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Detail card: App ID + installation scope & size
    let card = GtkBox::new(Orientation::Vertical, 4);
    card.style_context().add_class("kanso-flatpak-detail-card");

    let key_lbl = Label::new(Some("Application ID"));
    key_lbl.set_halign(Align::Start);
    key_lbl.style_context().add_class("kanso-micro-heading");
    key_lbl
        .style_context()
        .add_class("kanso-flatpak-detail-key");

    let val_lbl = Label::new(Some(&app.app_id));
    val_lbl.set_halign(Align::Start);
    val_lbl.set_xalign(0.0);
    val_lbl.set_ellipsize(EllipsizeMode::Middle);
    val_lbl.set_max_width_chars(46);
    val_lbl.style_context().add_class("kanso-caption");
    val_lbl.style_context().add_class("kanso-monospace");
    val_lbl
        .style_context()
        .add_class("kanso-flatpak-detail-val");

    let mut meta_parts = vec![app.scope.display_label().to_string()];
    if !app.origin.is_empty() {
        meta_parts.push(app.origin.clone());
    }
    if let Some(ref sz) = app.installed_size {
        meta_parts.push(sz.clone());
    }
    let meta_lbl = Label::new(Some(&meta_parts.join("  ·  ")));
    meta_lbl.set_halign(Align::Start);
    meta_lbl.style_context().add_class("kanso-micro");
    meta_lbl
        .style_context()
        .add_class("kanso-flatpak-meta-subtle");

    card.pack_start(&key_lbl, false, false, 0);
    card.pack_start(&val_lbl, false, false, 0);
    card.pack_start(&meta_lbl, false, false, 0);
    root.pack_start(&card, false, false, 0);

    // Optional delete-data checkbox (unchecked by default)
    let data_dir = paths.user_app_data_dir(&app.app_id);
    let delete_data_chk = CheckButton::with_label("Also delete app data (~/.var/app)");
    delete_data_chk.set_active(false);
    delete_data_chk.set_halign(Align::Start);
    delete_data_chk.set_tooltip_text(Some(&format!(
        "Permanently deletes user settings and caches stored in {}.",
        data_dir.display()
    )));
    root.pack_start(&delete_data_chk, false, false, 0);

    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    actions.set_margin_top(4);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn
        .style_context()
        .add_class("kanso-flatpak-secondary");

    let remove_btn = Button::with_label("Uninstall");
    remove_btn.style_context().add_class("kanso-flatpak-danger");

    actions.pack_start(&cancel_btn, false, false, 0);
    actions.pack_start(&remove_btn, false, false, 0);
    root.pack_start(&actions, false, false, 0);

    stack.add_named(&root, "confirm");
    stack.set_visible_child_name("confirm");
    window.add(&stack);

    {
        let win = window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }
    {
        let win = window.clone();
        let stack_ui = stack.clone();
        let cancel_ref = Rc::clone(&active_cancel);
        let done_flag = Rc::clone(&uninstalled);
        let chk = delete_data_chk.clone();
        let app_clone = app.clone();
        let icon_p = icon_path.clone();

        remove_btn.connect_clicked(move |_| {
            if demo_mode {
                done_flag.set(true);
                win.close();
                return;
            }
            let delete_data = chk.is_active();
            let handle = CancelHandle::new();
            *cancel_ref.borrow_mut() = Some(Arc::clone(&handle));

            let prog_icon = build_icon_for_installed(
                icon_p.as_deref(),
                &app_clone.app_id,
                72,
                "edit-delete-symbolic",
            );
            let (prog_page, bar, status_lbl, prog_cancel) =
                build_progress_page(prog_icon, &format!("Uninstalling {}…", app_clone.name));
            {
                let h = Arc::clone(&handle);
                prog_cancel.connect_clicked(move |btn| {
                    btn.set_sensitive(false);
                    btn.set_label("Cancelling…");
                    h.cancel();
                });
            }
            stack_ui.add_named(&prog_page, "progress");
            prog_page.show_all();
            stack_ui.set_visible_child_name("progress");

            let (tx, rx) = mpsc::channel::<WorkerMessage>();
            let app_id_bg = app_clone.app_id.clone();
            let scope_bg = app_clone.scope;
            let handle_bg = Arc::clone(&handle);

            std::thread::spawn(move || {
                let res = execute_uninstall(&app_id_bg, scope_bg, delete_data, &handle_bg, |upd| {
                    let _ = tx.send(WorkerMessage::Progress(upd));
                });
                let _ = tx.send(WorkerMessage::Done(res));
            });

            let win_poll = win.clone();
            let stack_poll = stack_ui.clone();
            let cancel_poll = Rc::clone(&cancel_ref);
            let done_poll = Rc::clone(&done_flag);
            let log_lines: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
            let had_fraction = Rc::new(Cell::new(false));

            glib::timeout_add_local(Duration::from_millis(60), move || {
                let mut finished = false;
                loop {
                    match rx.try_recv() {
                        Ok(WorkerMessage::Progress(upd)) => {
                            status_lbl.set_text(&upd.status);
                            if let Some(frac) = upd.fraction {
                                had_fraction.set(true);
                                bar.set_fraction(frac);
                            }
                            if let Some(line) = upd.log_line {
                                let mut logs = log_lines.borrow_mut();
                                if logs.len() >= 150 {
                                    logs.remove(0);
                                }
                                logs.push(line);
                            }
                        }
                        Ok(WorkerMessage::Done(result)) => {
                            *cancel_poll.borrow_mut() = None;
                            finished = true;
                            match result {
                                Ok(_) => {
                                    done_poll.set(true);
                                    win_poll.close();
                                }
                                Err(err) => {
                                    if handle.is_cancelled() {
                                        win_poll.close();
                                    } else {
                                        let log_text = log_lines.borrow().join("\n");
                                        let err_page = build_error_page(
                                            &win_poll,
                                            "Uninstall failed",
                                            &err,
                                            (!log_text.is_empty()).then_some(log_text.as_str()),
                                        );
                                        stack_poll.add_named(&err_page, "error");
                                        err_page.show_all();
                                        stack_poll.set_visible_child_name("error");
                                    }
                                }
                            }
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            finished = true;
                            break;
                        }
                    }
                }
                if finished {
                    ControlFlow::Break
                } else {
                    if !had_fraction.get() {
                        bar.pulse();
                    }
                    ControlFlow::Continue
                }
            });
        });
    }

    {
        let cancel_ref = Rc::clone(&active_cancel);
        let win = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == keys::Escape {
                if let Some(handle) = cancel_ref.borrow().as_ref() {
                    handle.cancel();
                } else {
                    win.close();
                }
                Propagation::Stop
            } else {
                Propagation::Proceed
            }
        });
    }
    {
        let cancel_ref = Rc::clone(&active_cancel);
        window.connect_destroy(move |_| {
            if let Some(handle) = cancel_ref.borrow().as_ref() {
                handle.cancel();
            }
            gtk::main_quit();
        });
    }

    window.show_all();
    window.present();
    cancel_btn.grab_focus();
    gtk::main();

    Ok(uninstalled.get())
}

/// Shows an Acrylic GTK3 error dialog standalone.
pub fn show_error_dialog(paths: &KansoFlatpakPaths, title_text: &str, detail: &str) {
    if init_gtk_app().is_err() {
        return;
    }
    let _provider = install_css(paths);
    let window = build_kanso_dialog_window("Flatpak Error", 440);
    let page = build_error_page(&window, title_text, detail, None);
    window.add(&page);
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
    gtk::main();
}

/// Interactive preview dialog for local styling checks (`kanso-flatpak demo --mode ...`).
pub fn show_demo_dialog(paths: &KansoFlatpakPaths, mode: &str) -> Result<(), String> {
    init_gtk_app()?;
    let _provider = install_css(paths);

    match mode {
        "uninstall" => {
            let fake = InstalledApp {
                app_id: "org.telegram.desktop".to_string(),
                name: "Telegram".to_string(),
                version: Some("7.5".to_string()),
                branch: "stable".to_string(),
                origin: "flathub".to_string(),
                scope: InstallScope::System,
                installed_size: Some("278.6 MB".to_string()),
                comment: Some("New era of messaging".to_string()),
                runtime: Some("org.gnome.Platform/x86_64/51".to_string()),
            };
            let _ = show_uninstall_dialog_for_app(paths, fake, true)?;
            Ok(())
        }
        "error" => {
            show_error_dialog(
                paths,
                "Cannot open Flatpak link",
                "Insecure flatpak+http:// links are blocked for security. Use flatpak+https:// instead.",
            );
            Ok(())
        }
        other => {
            let sample_target = build_demo_target(other);
            let window = build_kanso_dialog_window("Install Flatpak", 500);
            let stack = Stack::new();
            stack.set_vhomogeneous(false);
            stack.set_hhomogeneous(true);
            let cancel_ref = Rc::new(RefCell::new(None));
            let ok_flag = Rc::new(Cell::new(false));
            let target_rc = Rc::new(RefCell::new(Some(sample_target)));

            let confirm =
                build_confirm_page(&window, &stack, paths, target_rc, cancel_ref, ok_flag);
            stack.add_named(&confirm, "confirm");
            stack.set_visible_child_name("confirm");
            window.add(&stack);
            {
                let win = window.clone();
                window.connect_key_press_event(move |_, ev| {
                    if ev.keyval() == keys::Escape {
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
            gtk::main();
            Ok(())
        }
    }
}

fn build_demo_target(mode: &str) -> InspectedTarget {
    use kanso_flatpak_core::flathub::FlathubVerification;
    use kanso_flatpak_core::permissions::analyze_permissions_ini;
    use kanso_flatpak_core::target::AppInstallSource;
    use std::path::PathBuf;

    if mode == "repo" {
        return InspectedTarget::Repo(Box::new(InspectedRepo {
            kind: TargetKind::FlatpakRepoFile,
            raw_input: "flathub-beta.flatpakrepo".to_string(),
            source_label: "flathub-beta.flatpakrepo".to_string(),
            remote_name: "flathub-beta".to_string(),
            title: "Flathub Beta".to_string(),
            url: "https://dl.flathub.org/beta-repo/".to_string(),
            homepage: Some("https://flathub.org/".to_string()),
            comment: Some("Beta builds of Flatpak applications from Flathub".to_string()),
            description: None,
            default_branch: Some("beta".to_string()),
            has_gpg_key: true,
            configured_scopes: Vec::new(),
            preferred_scope: InstallScope::System,
            icon: None,
            repo_file_path: PathBuf::from("/tmp/flathub-beta.flatpakrepo"),
            temp_guard: None,
        }));
    }

    let existing = match mode {
        "installed" => Some(InstalledApp {
            app_id: "com.discordapp.Discord".to_string(),
            name: "Discord".to_string(),
            version: Some("1.0.172".to_string()),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            scope: InstallScope::System,
            installed_size: Some("599.1 MB".to_string()),
            comment: Some("Talk, play, hang out".to_string()),
            runtime: Some("org.freedesktop.Platform/x86_64/26.08".to_string()),
        }),
        "update" => Some(InstalledApp {
            app_id: "com.discordapp.Discord".to_string(),
            name: "Discord".to_string(),
            version: Some("1.0.168".to_string()),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            scope: InstallScope::System,
            installed_size: Some("585.0 MB".to_string()),
            comment: Some("Talk, play, hang out".to_string()),
            runtime: Some("org.freedesktop.Platform/x86_64/26.08".to_string()),
        }),
        _ => None,
    };

    let sandbox = analyze_permissions_ini(
        "[Context]\nshared=ipc;network;\nsockets=wayland;fallback-x11;pulseaudio;\ndevices=all;\nfilesystems=xdg-run/pipewire-0;\n",
    );

    // Note: demo mode won't construct a real temp file; only displayed visually.
    InspectedTarget::App(Box::new(InspectedApp {
        kind: TargetKind::FlatpakHttpsRef,
        raw_input:
            "flatpak+https://dl.flathub.org/repo/appstream/com.discordapp.Discord.flatpakref"
                .to_string(),
        source_label: "com.discordapp.Discord.flatpakref".to_string(),
        app_id: "com.discordapp.Discord".to_string(),
        display_name: "Discord".to_string(),
        version: Some("1.0.172".to_string()),
        branch: "stable".to_string(),
        summary: Some("Talk, play, hang out".to_string()),
        developer_name: Some("Discord Inc.".to_string()),
        license: Some("Proprietary".to_string()),
        homepage: Some("https://discord.com".to_string()),
        remote_name: "flathub".to_string(),
        remote_url: Some("https://dl.flathub.org/repo/".to_string()),
        remote_configured: true,
        verification: Some(FlathubVerification {
            verified: true,
            label: "Verified · discordapp.com".to_string(),
        }),
        download_size: Some("253.4 MB".to_string()),
        installed_size: Some("599.1 MB".to_string()),
        bundle_file_size_bytes: None,
        runtime: Some("org.freedesktop.Platform/x86_64/26.08".to_string()),
        is_runtime: false,
        has_gpg_key: true,
        sandbox,
        existing_install: existing,
        preferred_scope: InstallScope::System,
        icon: None,
        install_source: AppInstallSource::RemoteRef {
            remote: "flathub".to_string(),
            app_id: "com.discordapp.Discord".to_string(),
            branch: Some("stable".to_string()),
        },
        temp_guard: None,
    }))
}

fn build_loading_page(window: &Window, raw_input: &str) -> (GtkBox, ProgressBar) {
    let root = make_page_root();

    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Center);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge
        .style_context()
        .add_class("kanso-flatpak-icon-badge-compact");
    let icon = fallback_symbolic_image("software-update-available-symbolic", 44);
    icon_badge.pack_start(&icon, false, false, 0);

    let col = GtkBox::new(Orientation::Vertical, 4);
    col.set_hexpand(true);

    let title = Label::new(Some("Inspecting Flatpak…"));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-flatpak-title");

    let display_src = raw_input
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_input);
    let sub = Label::new(Some(display_src));
    sub.set_halign(Align::Start);
    sub.set_xalign(0.0);
    sub.set_ellipsize(EllipsizeMode::Middle);
    sub.set_max_width_chars(44);
    sub.style_context().add_class("kanso-caption");
    sub.style_context().add_class("kanso-flatpak-subtitle");

    col.pack_start(&title, false, false, 0);
    col.pack_start(&sub, false, false, 0);
    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    let bar = ProgressBar::new();
    bar.style_context().add_class("kanso-flatpak-progress");
    bar.set_pulse_step(0.18);
    root.pack_start(&bar, false, false, 0);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.set_halign(Align::End);
    cancel_btn
        .style_context()
        .add_class("kanso-flatpak-secondary");
    {
        let win = window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }
    root.pack_start(&cancel_btn, false, false, 0);

    (root, bar)
}

fn build_confirm_page(
    window: &Window,
    stack: &Stack,
    paths: &KansoFlatpakPaths,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: Rc<RefCell<Option<Arc<CancelHandle>>>>,
    succeeded: Rc<Cell<bool>>,
) -> GtkBox {
    let borrow = target_rc.borrow();
    let Some(target) = borrow.as_ref() else {
        return make_page_root();
    };

    match target {
        InspectedTarget::App(app) => build_app_confirm_page(
            window,
            stack,
            paths,
            app,
            Rc::clone(&target_rc),
            active_cancel,
            succeeded,
        ),
        InspectedTarget::Repo(repo) => build_repo_confirm_page(
            window,
            stack,
            repo,
            Rc::clone(&target_rc),
            active_cancel,
            succeeded,
        ),
    }
}

fn build_app_confirm_page(
    window: &Window,
    stack: &Stack,
    paths: &KansoFlatpakPaths,
    app: &InspectedApp,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: Rc<RefCell<Option<Arc<CancelHandle>>>>,
    succeeded: Rc<Cell<bool>>,
) -> GtkBox {
    let is_installed = app.existing_install.is_some();
    let same_version = app.existing_install.as_ref().is_some_and(|ex| {
        matches!((ex.version.as_deref(), app.version.as_deref()), (Some(a), Some(b)) if a == b)
    });

    window.set_title(if is_installed && !same_version {
        "Update Flatpak"
    } else if is_installed {
        "Flatpak Installed"
    } else {
        "Install Flatpak"
    });

    let root = make_page_root();

    // Header: 72px Acrylic icon badge top-aligned with Name + Summary + Verified + Metadata (matching kanso-appimage)
    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Start);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-flatpak-icon-badge");
    let icon_widget = build_icon_widget(
        app.icon.as_ref(),
        Some(&app.app_id),
        72,
        "software-update-available-symbolic",
    );
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let text_col = GtkBox::new(Orientation::Vertical, 4);
    text_col.set_hexpand(true);
    text_col.set_valign(Align::Start);

    let title_text = match app.version.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(ver) => format!("{}  v{}", app.display_name, ver.trim_start_matches('v')),
        None => app.display_name.clone(),
    };
    let title_lbl = Label::new(Some(&title_text));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_line_wrap(true);
    title_lbl.set_line_wrap_mode(WrapMode::WordChar);
    title_lbl.set_max_width_chars(34);
    title_lbl.style_context().add_class("kanso-title-4");
    title_lbl.style_context().add_class("kanso-flatpak-title");
    text_col.pack_start(&title_lbl, false, false, 0);

    if let Some(summary) = app
        .summary
        .as_deref()
        .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case(&app.display_name))
    {
        let sub_lbl = Label::new(Some(summary));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_line_wrap(true);
        sub_lbl.set_line_wrap_mode(WrapMode::WordChar);
        sub_lbl.set_max_width_chars(44);
        sub_lbl.style_context().add_class("kanso-body");
        sub_lbl.style_context().add_class("kanso-flatpak-subtitle");
        text_col.pack_start(&sub_lbl, false, false, 0);
    }

    // Verified pill & publisher row
    if app.verification.is_some() || app.developer_name.is_some() {
        let trust_row = GtkBox::new(Orientation::Horizontal, 8);
        trust_row.set_margin_top(2);

        if let Some(ref ver) = app.verification {
            let pill = GtkBox::new(Orientation::Horizontal, 4);
            pill.style_context()
                .add_class("kanso-flatpak-verified-badge");
            let check = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
            check.set_pixel_size(12);
            check
                .style_context()
                .add_class("kanso-flatpak-verified-icon");
            let v_lbl = Label::new(Some(&ver.label));
            v_lbl.style_context().add_class("kanso-micro-strong");
            pill.pack_start(&check, false, false, 0);
            pill.pack_start(&v_lbl, false, false, 0);
            trust_row.pack_start(&pill, false, false, 0);
        }

        if let Some(ref dev) = app.developer_name {
            let dev_lbl = Label::new(Some(dev));
            dev_lbl.set_halign(Align::Start);
            dev_lbl.set_ellipsize(EllipsizeMode::End);
            dev_lbl.set_max_width_chars(24);
            dev_lbl.style_context().add_class("kanso-micro");
            dev_lbl
                .style_context()
                .add_class("kanso-flatpak-meta-subtle");
            trust_row.pack_start(&dev_lbl, false, false, 0);
        }
        text_col.pack_start(&trust_row, false, false, 0);
    }

    // Primary size + subtle metadata row (matching kanso-appimage visual rhythm)
    let meta_row = GtkBox::new(Orientation::Horizontal, 6);
    meta_row.set_halign(Align::Fill);
    meta_row.set_margin_top(2);

    let primary_meta = app
        .download_size
        .as_deref()
        .map(|s| format!("{s} download"))
        .or_else(|| {
            app.installed_size
                .as_deref()
                .map(|s| format!("{s} installed"))
        })
        .or_else(|| app.bundle_file_size_bytes.map(format_bytes))
        .unwrap_or_else(|| app.remote_name.clone());

    let primary_lbl = Label::new(Some(&primary_meta));
    primary_lbl.set_halign(Align::Start);
    primary_lbl.style_context().add_class("kanso-caption");
    primary_lbl
        .style_context()
        .add_class("kanso-flatpak-meta-primary");

    let mut subtle_parts: Vec<String> = Vec::new();
    if app.download_size.is_some() {
        if let Some(ref inst) = app.installed_size {
            subtle_parts.push(format!("{inst} installed"));
        }
    }
    if primary_meta != app.remote_name {
        subtle_parts.push(app.remote_name.clone());
    }
    subtle_parts.push(app.kind.label().to_string());

    let subtle_text = format!("·  {}", subtle_parts.join("  ·  "));
    let subtle_lbl = Label::new(Some(&subtle_text));
    subtle_lbl.set_halign(Align::Start);
    subtle_lbl.set_xalign(0.0);
    subtle_lbl.set_hexpand(true);
    subtle_lbl.set_ellipsize(EllipsizeMode::Middle);
    subtle_lbl.set_max_width_chars(38);
    subtle_lbl.style_context().add_class("kanso-caption");
    subtle_lbl
        .style_context()
        .add_class("kanso-flatpak-meta-subtle");

    meta_row.pack_start(&primary_lbl, false, false, 0);
    meta_row.pack_start(&subtle_lbl, true, true, 0);
    text_col.pack_start(&meta_row, false, false, 0);

    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Already-installed banner
    if let Some(ref ex) = app.existing_install {
        let info_box = GtkBox::new(Orientation::Horizontal, 8);
        info_box.style_context().add_class("kanso-flatpak-info-box");
        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
        info_icon
            .style_context()
            .add_class("kanso-flatpak-info-icon");

        let ver_note = ex
            .version
            .as_deref()
            .map(|v| format!(" v{}", v.trim_start_matches('v')))
            .unwrap_or_default();
        let info_text = if same_version {
            format!(
                "Already installed ({ver_note_trimmed}, {}) and up to date.",
                ex.scope.label(),
                ver_note_trimmed = ver_note.trim()
            )
        } else {
            format!(
                "Already installed ({}{}). Updating keeps your app data and launcher pins.",
                ex.scope.label(),
                if ver_note.is_empty() {
                    String::new()
                } else {
                    format!(",{ver_note}")
                }
            )
        };
        let info_lbl = Label::new(Some(&info_text));
        info_lbl.set_halign(Align::Start);
        info_lbl.set_xalign(0.0);
        info_lbl.set_line_wrap(true);
        info_lbl.set_max_width_chars(44);
        info_lbl.style_context().add_class("kanso-caption");
        info_lbl
            .style_context()
            .add_class("kanso-flatpak-info-label");
        info_box.pack_start(&info_icon, false, false, 0);
        info_box.pack_start(&info_lbl, true, true, 0);
        root.pack_start(&info_box, false, false, 0);
    }

    // Minimalistic 1-line sandbox summary row (when permission metadata is available)
    if !app.sandbox.is_empty() {
        let row = build_sandbox_headline_row(&app.sandbox);
        root.pack_start(&row, false, false, 0);
    }

    // Collapsible Details & Permissions expander (collapsed by default for clean minimalism)
    let expander = Expander::new(Some("Details & Permissions"));
    expander.style_context().add_class("kanso-flatpak-expander");
    expander.set_expanded(false);
    let details_body = build_app_details_card(app);
    expander.add(&details_body);
    root.pack_start(&expander, false, false, 0);

    // Scope toggle (hidden when updating an existing installation so scope stays consistent)
    let user_only_chk = CheckButton::with_label("Install for current user only");
    user_only_chk.set_active(app.preferred_scope == InstallScope::User);
    user_only_chk.set_halign(Align::Start);
    user_only_chk.set_tooltip_text(Some(
        "Unchecked installs system-wide (/var/lib/flatpak); checked installs only for your user account (~/.local/share/flatpak).",
    ));
    if !is_installed {
        root.pack_start(&user_only_chk, false, false, 0);
    }

    // Action row
    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn
        .style_context()
        .add_class("kanso-flatpak-secondary");
    {
        let win = window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }
    actions.pack_start(&cancel_btn, false, false, 0);

    let existing_scope = app.existing_install.as_ref().map(|e| e.scope);
    let app_id_launch = app.app_id.clone();
    let app_branch_launch = app.branch.clone();
    let display_name_str = app.display_name.clone();
    let icon_clone = app.icon.clone();
    let is_runtime = app.is_runtime;

    if is_installed {
        let launch_btn = Button::with_label("Launch");
        launch_btn.set_tooltip_text(Some("Launch the currently installed version immediately."));
        {
            let win = window.clone();
            let id = app_id_launch.clone();
            let br = app_branch_launch.clone();
            let sc = existing_scope;
            let ok = Rc::clone(&succeeded);
            let paths_err = paths.clone();
            launch_btn.connect_clicked(move |_| {
                match launch_flatpak_app_detached(&id, Some(&br), sc) {
                    Ok(()) => {
                        ok.set(true);
                        win.close();
                    }
                    Err(err) => {
                        show_error_dialog(&paths_err, "Launch failed", &err);
                    }
                }
            });
        }

        let action_btn = Button::with_label(if same_version { "Reinstall" } else { "Update" });
        action_btn.set_tooltip_text(Some(if same_version {
            "Re-downloads and reinstalls this Flatpak app while keeping user data."
        } else {
            "Updates this Flatpak app and its runtimes to the latest version."
        }));

        if same_version {
            launch_btn.style_context().add_class("suggested-action");
            launch_btn
                .style_context()
                .add_class("kanso-flatpak-primary");
            launch_btn.set_can_default(true);
            action_btn
                .style_context()
                .add_class("kanso-flatpak-secondary");
            actions.pack_end(&launch_btn, false, false, 0);
            actions.pack_end(&action_btn, false, false, 0);
            window.set_default(Some(&launch_btn));
        } else {
            action_btn.style_context().add_class("suggested-action");
            action_btn
                .style_context()
                .add_class("kanso-flatpak-primary");
            action_btn.set_can_default(true);
            launch_btn
                .style_context()
                .add_class("kanso-flatpak-secondary");
            actions.pack_end(&action_btn, false, false, 0);
            actions.pack_end(&launch_btn, false, false, 0);
            window.set_default(Some(&action_btn));
        }

        wire_install_button(
            &action_btn,
            window,
            stack,
            target_rc,
            active_cancel,
            succeeded,
            existing_scope,
            None,
            same_version,
            icon_clone,
            app_id_launch,
            app_branch_launch,
            display_name_str,
            if same_version {
                "Reinstalling"
            } else {
                "Updating"
            },
            if same_version {
                "Reinstalled"
            } else {
                "Updated"
            },
            !is_runtime,
        );
    } else {
        let install_btn = Button::with_label("Install");
        install_btn.set_tooltip_text(Some(
            "Installs this Flatpak app and any required runtimes, then adds it to Kanso Launcher.",
        ));
        install_btn.style_context().add_class("suggested-action");
        install_btn
            .style_context()
            .add_class("kanso-flatpak-primary");
        install_btn.set_can_default(true);
        actions.pack_end(&install_btn, false, false, 0);
        window.set_default(Some(&install_btn));

        wire_install_button(
            &install_btn,
            window,
            stack,
            target_rc,
            active_cancel,
            succeeded,
            None,
            Some(user_only_chk),
            false,
            icon_clone,
            app_id_launch,
            app_branch_launch,
            display_name_str,
            "Installing",
            "Installed",
            !is_runtime,
        );
    }

    root.pack_start(&actions, false, false, 0);
    root
}

fn build_repo_confirm_page(
    window: &Window,
    stack: &Stack,
    repo: &InspectedRepo,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: Rc<RefCell<Option<Arc<CancelHandle>>>>,
    succeeded: Rc<Cell<bool>>,
) -> GtkBox {
    window.set_title("Add Flatpak Repository");
    let root = make_page_root();

    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Start);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-flatpak-icon-badge");
    let icon_widget = build_icon_widget(repo.icon.as_ref(), None, 72, "folder-remote-symbolic");
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let text_col = GtkBox::new(Orientation::Vertical, 4);
    text_col.set_hexpand(true);

    let title_lbl = Label::new(Some(&repo.title));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_line_wrap(true);
    title_lbl.set_max_width_chars(34);
    title_lbl.style_context().add_class("kanso-title-4");
    title_lbl.style_context().add_class("kanso-flatpak-title");
    text_col.pack_start(&title_lbl, false, false, 0);

    if let Some(desc) = repo.comment.as_deref().or(repo.description.as_deref()) {
        let sub_lbl = Label::new(Some(desc));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_line_wrap(true);
        sub_lbl.set_max_width_chars(44);
        sub_lbl.style_context().add_class("kanso-body");
        sub_lbl.style_context().add_class("kanso-flatpak-subtitle");
        text_col.pack_start(&sub_lbl, false, false, 0);
    }

    let meta_row = GtkBox::new(Orientation::Horizontal, 6);
    meta_row.set_margin_top(2);
    let gpg_lbl = Label::new(Some(if repo.has_gpg_key {
        "GPG Signed"
    } else {
        "Unsigned"
    }));
    gpg_lbl.style_context().add_class("kanso-caption");
    gpg_lbl
        .style_context()
        .add_class("kanso-flatpak-meta-primary");

    let subtle = Label::new(Some(&format!(
        "·  {}  ·  {}",
        repo.remote_name,
        repo.kind.label()
    )));
    subtle.set_halign(Align::Start);
    subtle.set_ellipsize(EllipsizeMode::Middle);
    subtle.style_context().add_class("kanso-caption");
    subtle
        .style_context()
        .add_class("kanso-flatpak-meta-subtle");
    meta_row.pack_start(&gpg_lbl, false, false, 0);
    meta_row.pack_start(&subtle, true, true, 0);
    text_col.pack_start(&meta_row, false, false, 0);

    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&text_col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    // Repository URL detail card
    let card = GtkBox::new(Orientation::Vertical, 4);
    card.style_context().add_class("kanso-flatpak-detail-card");
    let key_lbl = Label::new(Some("Repository URL"));
    key_lbl.set_halign(Align::Start);
    key_lbl.style_context().add_class("kanso-micro-heading");
    key_lbl
        .style_context()
        .add_class("kanso-flatpak-detail-key");

    let url_lbl = Label::new(Some(&repo.url));
    url_lbl.set_halign(Align::Start);
    url_lbl.set_xalign(0.0);
    url_lbl.set_ellipsize(EllipsizeMode::Middle);
    url_lbl.set_max_width_chars(48);
    url_lbl.style_context().add_class("kanso-caption");
    url_lbl.style_context().add_class("kanso-monospace");
    url_lbl
        .style_context()
        .add_class("kanso-flatpak-detail-val");
    card.pack_start(&key_lbl, false, false, 0);
    card.pack_start(&url_lbl, false, false, 0);
    root.pack_start(&card, false, false, 0);

    if !repo.configured_scopes.is_empty() {
        let info_box = GtkBox::new(Orientation::Horizontal, 8);
        info_box.style_context().add_class("kanso-flatpak-info-box");
        let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
        info_icon
            .style_context()
            .add_class("kanso-flatpak-info-icon");
        let scope_names: Vec<&str> = repo.configured_scopes.iter().map(|s| s.label()).collect();
        let info_lbl = Label::new(Some(&format!(
            "Already configured ({}).",
            scope_names.join(", ")
        )));
        info_lbl.set_halign(Align::Start);
        info_lbl.style_context().add_class("kanso-caption");
        info_lbl
            .style_context()
            .add_class("kanso-flatpak-info-label");
        info_box.pack_start(&info_icon, false, false, 0);
        info_box.pack_start(&info_lbl, true, true, 0);
        root.pack_start(&info_box, false, false, 0);
    }

    let user_only_chk = CheckButton::with_label("Add for current user only");
    user_only_chk.set_active(repo.preferred_scope == InstallScope::User);
    user_only_chk.set_halign(Align::Start);
    root.pack_start(&user_only_chk, false, false, 0);

    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_margin_top(4);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn
        .style_context()
        .add_class("kanso-flatpak-secondary");
    {
        let win = window.clone();
        cancel_btn.connect_clicked(move |_| win.close());
    }

    let add_btn = Button::with_label("Add Repository");
    add_btn.style_context().add_class("suggested-action");
    add_btn.style_context().add_class("kanso-flatpak-primary");
    add_btn.set_can_default(true);

    actions.pack_start(&cancel_btn, false, false, 0);
    actions.pack_end(&add_btn, false, false, 0);
    root.pack_start(&actions, false, false, 0);
    window.set_default(Some(&add_btn));

    wire_install_button(
        &add_btn,
        window,
        stack,
        target_rc,
        active_cancel,
        succeeded,
        None,
        Some(user_only_chk),
        false,
        repo.icon.clone(),
        repo.remote_name.clone(),
        String::new(),
        repo.title.clone(),
        "Adding",
        "Added repository",
        false,
    );

    root
}

#[allow(clippy::too_many_arguments)]
fn wire_install_button(
    btn: &Button,
    window: &Window,
    stack: &Stack,
    target_rc: Rc<RefCell<Option<InspectedTarget>>>,
    active_cancel: Rc<RefCell<Option<Arc<CancelHandle>>>>,
    succeeded: Rc<Cell<bool>>,
    fixed_scope: Option<InstallScope>,
    user_chk: Option<CheckButton>,
    reinstall: bool,
    icon_opt: Option<LoadedIcon>,
    app_id: String,
    branch: String,
    display_name: String,
    verb_ing: &'static str,
    verb_done: &'static str,
    can_launch: bool,
) {
    let win = window.clone();
    let stack_ui = stack.clone();
    btn.connect_clicked(move |_| {
        let Some(target) = target_rc.borrow_mut().take() else {
            return;
        };
        let scope = fixed_scope.unwrap_or_else(|| {
            if user_chk.as_ref().is_some_and(|c| c.is_active()) {
                InstallScope::User
            } else {
                InstallScope::System
            }
        });

        let handle = CancelHandle::new();
        *active_cancel.borrow_mut() = Some(Arc::clone(&handle));

        let fallback = if can_launch {
            "software-update-available-symbolic"
        } else {
            "folder-remote-symbolic"
        };
        let prog_icon = build_icon_widget(icon_opt.as_ref(), Some(&app_id), 72, fallback);
        let (prog_page, bar, status_lbl, cancel_btn) =
            build_progress_page(prog_icon, &format!("{verb_ing} {display_name}…"));
        {
            let h = Arc::clone(&handle);
            cancel_btn.connect_clicked(move |b| {
                b.set_sensitive(false);
                b.set_label("Cancelling…");
                h.cancel();
            });
        }
        stack_ui.add_named(&prog_page, "progress");
        prog_page.show_all();
        stack_ui.set_visible_child_name("progress");

        let (tx, rx) = mpsc::channel::<WorkerMessage>();
        let handle_bg = Arc::clone(&handle);
        std::thread::spawn(move || {
            let res = execute_install(&target, scope, reinstall, &handle_bg, |upd| {
                let _ = tx.send(WorkerMessage::Progress(upd));
            });
            // Keep `target` alive through execute_install so any temp descriptor file persists.
            drop(target);
            let _ = tx.send(WorkerMessage::Done(res));
        });

        let win_poll = win.clone();
        let stack_poll = stack_ui.clone();
        let cancel_poll = Rc::clone(&active_cancel);
        let ok_poll = Rc::clone(&succeeded);
        let icon_done = icon_opt.clone();
        let app_id_done = app_id.clone();
        let branch_done = branch.clone();
        let name_done = display_name.clone();
        let log_lines: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let had_fraction = Rc::new(Cell::new(false));

        glib::timeout_add_local(Duration::from_millis(60), move || {
            let mut finished = false;
            loop {
                match rx.try_recv() {
                    Ok(WorkerMessage::Progress(upd)) => {
                        status_lbl.set_text(&upd.status);
                        if let Some(frac) = upd.fraction {
                            had_fraction.set(true);
                            bar.set_fraction(frac);
                        }
                        if let Some(line) = upd.log_line {
                            let mut logs = log_lines.borrow_mut();
                            if logs.len() >= 150 {
                                logs.remove(0);
                            }
                            logs.push(line);
                        }
                    }
                    Ok(WorkerMessage::Done(result)) => {
                        *cancel_poll.borrow_mut() = None;
                        finished = true;
                        match result {
                            Ok(_) => {
                                ok_poll.set(true);
                                let done_icon = build_icon_widget(
                                    icon_done.as_ref(),
                                    Some(&app_id_done),
                                    72,
                                    fallback,
                                );
                                let done_page = build_done_page(
                                    &win_poll,
                                    done_icon,
                                    &format!("{verb_done} {name_done}"),
                                    if can_launch {
                                        "Ready to launch and available in Kanso Launcher."
                                    } else {
                                        "The Flatpak repository is now configured."
                                    },
                                    can_launch.then_some((
                                        app_id_done.clone(),
                                        branch_done.clone(),
                                        scope,
                                    )),
                                );
                                stack_poll.add_named(&done_page, "done");
                                done_page.show_all();
                                stack_poll.set_visible_child_name("done");
                            }
                            Err(err) => {
                                if handle.is_cancelled() {
                                    win_poll.close();
                                } else {
                                    let log_text = log_lines.borrow().join("\n");
                                    let err_page = build_error_page(
                                        &win_poll,
                                        &format!("{verb_ing} failed"),
                                        &err,
                                        (!log_text.is_empty()).then_some(log_text.as_str()),
                                    );
                                    stack_poll.add_named(&err_page, "error");
                                    err_page.show_all();
                                    stack_poll.set_visible_child_name("error");
                                }
                            }
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }
            if finished {
                ControlFlow::Break
            } else {
                if !had_fraction.get() {
                    bar.pulse();
                }
                ControlFlow::Continue
            }
        });
    });
}

fn build_sandbox_headline_row(sandbox: &SandboxSummary) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    let (box_class, icon_name, icon_class) = match sandbox.overall_risk {
        Some(PermissionRisk::High) => (
            "kanso-flatpak-sandbox-high",
            "security-low-symbolic",
            "kanso-flatpak-sandbox-high-icon",
        ),
        Some(PermissionRisk::Safe) | None => (
            "kanso-flatpak-sandbox-row",
            "security-high-symbolic",
            "kanso-flatpak-sandbox-safe-icon",
        ),
        Some(PermissionRisk::Notice) => (
            "kanso-flatpak-sandbox-row",
            "security-medium-symbolic",
            "kanso-flatpak-sandbox-notice-icon",
        ),
    };

    row.style_context().add_class(box_class);
    let icon = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    icon.style_context().add_class(icon_class);

    let lbl = Label::new(Some(&sandbox.headline));
    lbl.set_halign(Align::Start);
    lbl.set_xalign(0.0);
    lbl.set_ellipsize(EllipsizeMode::End);
    lbl.set_max_width_chars(46);
    lbl.style_context().add_class("kanso-caption");
    lbl.style_context()
        .add_class(if sandbox.overall_risk == Some(PermissionRisk::High) {
            "kanso-flatpak-warning-label"
        } else {
            "kanso-flatpak-detail-val"
        });

    row.pack_start(&icon, false, false, 0);
    row.pack_start(&lbl, true, true, 0);
    row
}

fn build_app_details_card(app: &InspectedApp) -> GtkBox {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.set_margin_top(6);
    card.style_context().add_class("kanso-flatpak-detail-card");

    let add_kv = |k: &str, v: &str, mono: bool| {
        let row = GtkBox::new(Orientation::Horizontal, 8);
        let key = Label::new(Some(k));
        key.set_halign(Align::Start);
        key.set_xalign(0.0);
        key.set_width_chars(11);
        key.style_context().add_class("kanso-micro-heading");
        key.style_context().add_class("kanso-flatpak-detail-key");

        let val = Label::new(Some(v));
        val.set_halign(Align::Start);
        val.set_xalign(0.0);
        val.set_hexpand(true);
        val.set_ellipsize(EllipsizeMode::Middle);
        val.set_max_width_chars(38);
        val.style_context().add_class("kanso-micro");
        if mono {
            val.style_context().add_class("kanso-monospace");
        }
        val.style_context().add_class("kanso-flatpak-detail-val");

        row.pack_start(&key, false, false, 0);
        row.pack_start(&val, true, true, 0);
        card.pack_start(&row, false, false, 0);
    };

    add_kv("App ID", &app.app_id, true);
    add_kv("Remote", &app.remote_name, false);
    add_kv("Branch", &app.branch, true);
    if let Some(ref rt) = app.runtime {
        add_kv("Runtime", rt, true);
    }
    if let Some(ref lic) = app.license {
        add_kv("License", lic, false);
    }
    if let Some(ref url) = app.remote_url {
        add_kv("Source", url, true);
    }

    if !app.sandbox.is_empty() {
        let perm_hdr = Label::new(Some("Permissions"));
        perm_hdr.set_halign(Align::Start);
        perm_hdr.set_margin_top(4);
        perm_hdr.style_context().add_class("kanso-micro-heading");
        perm_hdr
            .style_context()
            .add_class("kanso-flatpak-detail-key");
        card.pack_start(&perm_hdr, false, false, 0);

        for item in &app.sandbox.items {
            let prow = GtkBox::new(Orientation::Horizontal, 6);
            let bullet = Label::new(Some("•"));
            bullet.style_context().add_class("kanso-micro-strong");
            bullet.style_context().add_class(match item.risk {
                PermissionRisk::High => "kanso-flatpak-warning-label",
                PermissionRisk::Notice => "kanso-flatpak-detail-key",
                PermissionRisk::Safe => "kanso-flatpak-sandbox-safe-icon",
            });

            let plbl = Label::new(Some(&format!("{} — {}", item.label, item.detail)));
            plbl.set_halign(Align::Start);
            plbl.set_xalign(0.0);
            plbl.set_line_wrap(true);
            plbl.set_max_width_chars(44);
            plbl.style_context().add_class("kanso-micro");
            plbl.style_context()
                .add_class(if item.risk == PermissionRisk::High {
                    "kanso-flatpak-warning-label"
                } else {
                    "kanso-flatpak-detail-val"
                });

            prow.pack_start(&bullet, false, false, 0);
            prow.pack_start(&plbl, true, true, 0);
            card.pack_start(&prow, false, false, 0);
        }
    }

    card
}

fn build_progress_page(
    icon_widget: Image,
    title_text: &str,
) -> (GtkBox, ProgressBar, Label, Button) {
    let root = make_page_root();

    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Center);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-flatpak-icon-badge");
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let col = GtkBox::new(Orientation::Vertical, 6);
    col.set_hexpand(true);

    let title = Label::new(Some(title_text));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.set_max_width_chars(34);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-flatpak-title");

    let status_lbl = Label::new(Some("Preparing transaction…"));
    status_lbl.set_halign(Align::Start);
    status_lbl.set_xalign(0.0);
    status_lbl.set_ellipsize(EllipsizeMode::End);
    status_lbl.set_max_width_chars(44);
    status_lbl.style_context().add_class("kanso-caption");
    status_lbl
        .style_context()
        .add_class("kanso-flatpak-subtitle");

    let bar = ProgressBar::new();
    bar.style_context().add_class("kanso-flatpak-progress");
    bar.set_pulse_step(0.16);
    bar.set_margin_top(4);

    col.pack_start(&title, false, false, 0);
    col.pack_start(&status_lbl, false, false, 0);
    col.pack_start(&bar, false, false, 0);

    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    let cancel_btn = Button::with_label("Cancel");
    cancel_btn.set_halign(Align::End);
    cancel_btn
        .style_context()
        .add_class("kanso-flatpak-secondary");
    root.pack_start(&cancel_btn, false, false, 0);

    (root, bar, status_lbl, cancel_btn)
}

fn build_done_page(
    window: &Window,
    icon_widget: Image,
    title_text: &str,
    subtitle_text: &str,
    launch_spec: Option<(String, String, InstallScope)>,
) -> GtkBox {
    let root = make_page_root();

    let header = GtkBox::new(Orientation::Horizontal, 16);
    header.set_valign(Align::Center);

    let icon_badge = GtkBox::new(Orientation::Vertical, 0);
    icon_badge.set_valign(Align::Start);
    icon_badge
        .style_context()
        .add_class("kanso-flatpak-icon-badge");
    icon_badge.pack_start(&icon_widget, false, false, 0);

    let col = GtkBox::new(Orientation::Vertical, 4);
    col.set_hexpand(true);

    let title_row = GtkBox::new(Orientation::Horizontal, 6);
    let ok_icon = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
    ok_icon
        .style_context()
        .add_class("kanso-flatpak-verified-icon");
    let title = Label::new(Some(title_text));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.set_max_width_chars(32);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-flatpak-title");
    title_row.pack_start(&ok_icon, false, false, 0);
    title_row.pack_start(&title, true, true, 0);

    let sub = Label::new(Some(subtitle_text));
    sub.set_halign(Align::Start);
    sub.set_xalign(0.0);
    sub.set_line_wrap(true);
    sub.set_max_width_chars(44);
    sub.style_context().add_class("kanso-body");
    sub.style_context().add_class("kanso-flatpak-subtitle");

    col.pack_start(&title_row, false, false, 0);
    col.pack_start(&sub, false, false, 0);
    header.pack_start(&icon_badge, false, false, 0);
    header.pack_start(&col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    let actions = GtkBox::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    actions.set_margin_top(4);

    if let Some((app_id, branch, scope)) = launch_spec {
        let close_btn = Button::with_label("Close");
        close_btn
            .style_context()
            .add_class("kanso-flatpak-secondary");
        {
            let win = window.clone();
            close_btn.connect_clicked(move |_| win.close());
        }

        let open_btn = Button::with_label("Open");
        open_btn.style_context().add_class("suggested-action");
        open_btn.style_context().add_class("kanso-flatpak-primary");
        open_btn.set_can_default(true);
        {
            let win = window.clone();
            open_btn.connect_clicked(move |_| {
                let _ = launch_flatpak_app_detached(&app_id, Some(&branch), Some(scope));
                win.close();
            });
        }
        actions.pack_start(&close_btn, false, false, 0);
        actions.pack_start(&open_btn, false, false, 0);
        window.set_default(Some(&open_btn));
    } else {
        let done_btn = Button::with_label("Done");
        done_btn.style_context().add_class("suggested-action");
        done_btn.style_context().add_class("kanso-flatpak-primary");
        done_btn.set_can_default(true);
        {
            let win = window.clone();
            done_btn.connect_clicked(move |_| win.close());
        }
        actions.pack_start(&done_btn, false, false, 0);
        window.set_default(Some(&done_btn));
    }

    root.pack_start(&actions, false, false, 0);
    root
}

fn build_error_page(
    window: &Window,
    title_text: &str,
    detail: &str,
    log_output: Option<&str>,
) -> GtkBox {
    let root = make_page_root();

    let header = GtkBox::new(Orientation::Horizontal, 12);
    let icon = Image::from_icon_name(Some("dialog-error-symbolic"), IconSize::Dialog);
    icon.set_pixel_size(28);
    icon.style_context().add_class("kanso-flatpak-warning-icon");

    let col = GtkBox::new(Orientation::Vertical, 4);
    let title = Label::new(Some(title_text));
    title.set_halign(Align::Start);
    title.set_xalign(0.0);
    title.set_line_wrap(true);
    title.style_context().add_class("kanso-title-4");
    title.style_context().add_class("kanso-flatpak-title");

    let body = Label::new(Some(detail));
    body.set_halign(Align::Start);
    body.set_xalign(0.0);
    body.set_line_wrap(true);
    body.set_max_width_chars(44);
    body.style_context().add_class("kanso-body");
    body.style_context().add_class("kanso-flatpak-subtitle");

    col.pack_start(&title, false, false, 0);
    col.pack_start(&body, false, false, 0);
    header.pack_start(&icon, false, false, 0);
    header.pack_start(&col, true, true, 0);
    root.pack_start(&header, false, false, 0);

    if let Some(log) = log_output.filter(|s| !s.trim().is_empty()) {
        let exp = Expander::new(Some("Technical Details"));
        exp.style_context().add_class("kanso-flatpak-expander");
        let scroller = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroller.set_policy(PolicyType::Automatic, PolicyType::Automatic);
        scroller.set_min_content_height(110);
        let tv = TextView::new();
        tv.set_editable(false);
        tv.set_cursor_visible(false);
        tv.set_wrap_mode(gtk::WrapMode::WordChar);
        tv.style_context().add_class("kanso-flatpak-log");
        tv.style_context().add_class("kanso-monospace");
        tv.style_context().add_class("kanso-micro");
        if let Some(buf) = tv.buffer() {
            buf.set_text(log);
        }
        scroller.add(&tv);
        exp.add(&scroller);
        root.pack_start(&exp, false, false, 0);
    }

    let ok_btn = Button::with_label("Close");
    ok_btn.set_halign(Align::End);
    ok_btn.style_context().add_class("kanso-flatpak-primary");
    {
        let win = window.clone();
        ok_btn.connect_clicked(move |_| win.close());
    }
    root.pack_start(&ok_btn, false, false, 0);
    root
}

fn make_page_root() -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 14);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(22);
    root.set_margin_end(22);
    root.style_context().add_class("kanso-flatpak-root");
    root
}

fn init_gtk_app() -> Result<(), String> {
    glib::set_prgname(Some("kanso-flatpak"));
    glib::set_application_name("Kanso Flatpak Installer");
    gtk::init().map_err(|e| format!("failed to initialize GTK3 display: {e}"))
}

fn build_kanso_dialog_window(title: &str, width: i32) -> Window {
    let window = Window::new(WindowType::Toplevel);
    window.set_title(title);
    window.set_role("kanso-flatpak");
    window.set_position(WindowPosition::Center);
    window.set_resizable(false);
    window.set_default_size(width, -1);
    window.set_size_request(width, -1);
    window.set_icon_name(Some("software-update-available-symbolic"));
    window.style_context().add_class("kanso-flatpak-window");

    if let Some(screen) = gtk::prelude::WidgetExt::screen(&window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
    window
}

fn build_icon_widget(
    loaded: Option<&LoadedIcon>,
    theme_app_id: Option<&str>,
    size_px: i32,
    fallback_symbolic: &str,
) -> Image {
    if let Some(icon) = loaded {
        if let Ok(mut tmp) = Builder::new()
            .prefix("kanso-flatpak-preview-")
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
    if let Some(id) = theme_app_id {
        if let Some(theme) = gtk::IconTheme::default() {
            if theme.has_icon(id) {
                if let Ok(Some(pb)) = theme.load_icon(id, size_px, gtk::IconLookupFlags::FORCE_SIZE)
                {
                    return Image::from_pixbuf(Some(&pb));
                }
            }
        }
    }
    fallback_symbolic_image(fallback_symbolic, size_px)
}

fn build_icon_for_installed(
    exported_path: Option<&std::path::Path>,
    app_id: &str,
    size_px: i32,
    fallback_symbolic: &str,
) -> Image {
    if let Some(p) = exported_path.filter(|p| p.is_file()) {
        if let Ok(pb) = Pixbuf::from_file_at_scale(p, size_px, size_px, true) {
            return Image::from_pixbuf(Some(&pb));
        }
    }
    build_icon_widget(None, Some(app_id), size_px, fallback_symbolic)
}

fn fallback_symbolic_image(name: &str, size_px: i32) -> Image {
    let img = Image::from_icon_name(Some(name), IconSize::Dialog);
    img.set_pixel_size((size_px * 2 / 3).max(24));
    img.style_context().add_class("kanso-flatpak-icon-fallback");
    img
}

//! Both Thunar and external file drops go through the same review window.
//! Release the launcher's exclusive keyboard grab before presenting a normal
//! toplevel so the fields and native file chooser work under Wayfire.
use super::*;
use gtk::gdk::DragAction;
use gtk::{DestDefaults, Entry, TargetEntry, TargetFlags};
use kanso_launcher_core::desktop::import::{classify, Candidate, Import};
use kanso_launcher_core::desktop_edit::check_editable;
use kanso_launcher_core::entries::{
    check_new_executable, shortcut_desktop_path, validate_executable, Details, Source,
};
use kanso_launcher_core::sources::local_path;
use std::path::Path;

const PREVIEW_ICON_SIZE: i32 = 48;

pub(super) fn registration_reply(result: Result<Option<String>, String>) -> IpcResponse {
    IpcResponse {
        ok: result.is_ok(),
        visible: false,
        app_count: None,
        category_count: None,
        message: result.unwrap_or_else(Some),
    }
}

struct Registration {
    mime: String,
    reply: mpsc::Sender<IpcResponse>,
}

impl LauncherDaemon {
    pub(super) fn register_handler(
        &mut self,
        path: PathBuf,
        mime: String,
        reply: mpsc::Sender<IpcResponse>,
    ) -> Result<(), String> {
        self.apply_disk_sync(true, false, false, false, false);
        validate_executable(&path)?;
        kanso_launcher_core::entries::validate_mime(&mime)?;
        let (source, details) =
            if let Some((id, _)) = self.config.shortcuts.iter().find(|(_, s)| s.path == path) {
                let item = self
                    .index
                    .items
                    .iter()
                    .find(|i| i.id == *id)
                    .ok_or("Shortcut unavailable.")?;
                (
                    Source::existing(item, &self.config).ok_or("Shortcut unavailable.")?,
                    Details {
                        name: item.title.clone(),
                        description: item.subtitle.clone().unwrap_or_default(),
                        icon: item.icon.clone().unwrap_or_default(),
                    },
                )
            } else {
                let source = Source::Add(path);
                let details = source.defaults(&self.index, &self.config)?;
                (source, details)
            };
        self.show_editor(source, details, false, Some(Registration { mime, reply }))
    }

    pub(super) fn connect_executable_drop(&self) {
        let targets = [TargetEntry::new("text/uri-list", TargetFlags::OTHER_APP, 0)];
        self.window.drag_dest_set(
            DestDefaults::MOTION | DestDefaults::HIGHLIGHT,
            &targets,
            DragAction::COPY,
        );
        self.window.connect_drag_drop(|window, ctx, _, _, time| {
            let Some(target) = window.drag_dest_find_target(ctx, None) else {
                return false;
            };
            if !ctx.actions().contains(DragAction::COPY) {
                return false;
            }
            window.drag_get_data(ctx, &target, time);
            true
        });
        let daemon = self.self_weak.clone();
        self.window
            .connect_drag_data_received(move |_, ctx, _, _, data, _, time| {
                let path = match data.uris().as_slice() {
                    [uri] => local_path(uri).filter(|p| classify(p).is_ok()),
                    _ => None,
                };
                ctx.drag_finish(path.is_some(), false, time);
                let Some(path) = path else {
                    crate::launch::notify_failure(
                        "Add to Launcher",
                        "Drop one local executable, desktop file or AppImage.",
                    );
                    return;
                };
                if let Some(d) = daemon.upgrade() {
                    let _ = d.borrow_mut().review_executable(path);
                }
            });
    }

    fn import_desktop(&mut self, path: &Path) -> Result<(), &'static str> {
        let import = Import::read(path)?;
        self.hide(false);
        if let Some(existing) = self.editor.upgrade() {
            existing.present();
            return Err("Finish reviewing the current shortcut first.");
        }
        let window = ui::styled(Window::new(WindowType::Toplevel), "ku-prompt");
        ui::foundation::bind_window(&window);
        apply_rgba_visual(&window);
        window.set_title("Add to Launcher");
        window.set_default_size(460, -1);
        window.set_resizable(false);
        window.set_position(gtk::WindowPosition::Center);
        self.editor.set(Some(&window));
        let body = ui::styled(ui::column(16), "ku-prompt-body");
        window.add(&body);
        let name = ui::label(&import.app.name, "kanso-subtitle");
        name.set_max_width_chars(38);
        name.set_ellipsize(EllipsizeMode::End);
        let header = ui::row();
        let preview = IconCache::new(PREVIEW_ICON_SIZE)
            .image_for(import.app.icon.as_deref(), IconTheme::default().as_ref());
        header.add(&preview);
        header.add(&name);
        body.add(&header);
        body.add(&file_label(path));
        body.add(&ui::supporting(
            "Only add shortcuts you trust. Opening this app will run the following command.",
        ));
        let mut text = import.app.exec.clone();
        if import.app.terminal {
            text.push_str("\nRun in terminal");
        }
        if let Some(dir) = &import.app.working_dir {
            text.push_str(&format!("\nWorking folder: {dir}"));
        }
        let command = ui::body(&text);
        command.set_selectable(true);
        command.set_line_wrap(true);
        command.set_line_wrap_mode(WrapMode::WordChar);
        command.set_max_width_chars(48);
        let scroll = launcher_scroll(false);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_min_content_height(96);
        scroll.add(&command);
        body.add(&scroll);
        let buttons = ui::row();
        let cancel = ui::button("Cancel", Action::Secondary);
        let add = ui::button("Add", Action::Primary);
        buttons.pack_end(&add, false, false, 0);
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
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let parent = window.downgrade();
        let daemon = self.self_weak.clone();
        add.connect_clicked(move |_| {
            if let Some(owner) = daemon.upgrade() {
                let mut state = owner.borrow_mut();
                state.sync_from_disk(false);
                let dir = state.paths.data_home().join("applications");
                match import.save(&dir, &state.index.apps) {
                    Ok(()) => state.sync_from_disk(true),
                    Err(reason) => crate::launch::notify_failure("Add to Launcher", reason),
                }
            }
            if let Some(w) = parent.upgrade() {
                w.close();
            }
        });
        cancel.set_can_default(true);
        window.set_default(Some(&cancel));
        window.set_focus(Some(&cancel));
        window.show_all();
        window.present();
        Ok(())
    }

    fn integrate_bundle(&mut self, path: &Path) -> Result<(), &'static str> {
        use gtk::gio::{Subprocess, SubprocessFlags};
        self.hide(false);
        let child = Subprocess::newv(
            &[
                "kanso-appimage".as_ref(),
                "add-to-launcher".as_ref(),
                path.as_os_str(),
            ],
            SubprocessFlags::NONE,
        )
        .map_err(|_| "Could not start the AppImage installer.")?;
        let daemon = self.self_weak.clone();
        glib::MainContext::default().spawn_local(async move {
            if child.wait_check_future().await.is_err() {
                // The AppImage review distinguishes dismissal from an installation failure.
                if child.has_exited() && child.exit_status() == 3 {
                    return;
                }
                crate::launch::notify_failure(
                    "AppImage not added",
                    "Open the AppImage to check the file or review an existing installation.",
                );
            } else {
                if let Some(owner) = daemon.upgrade() {
                    owner.borrow_mut().sync_from_disk(true);
                }
                crate::launch::notify_added();
            }
        });
        Ok(())
    }

    pub(super) fn review_executable(&mut self, path: PathBuf) -> Result<(), String> {
        self.apply_disk_sync(true, false, false, false, false);
        let result = match classify(&path) {
            Ok(Candidate::Desktop) => self.import_desktop(&path),
            Ok(Candidate::AppImage) => self.integrate_bundle(&path),
            Ok(Candidate::Executable) => {
                if let Err(reason) = check_new_executable(&self.config, &path) {
                    crate::launch::notify_failure("Add to Launcher", reason);
                    return Err(reason.into());
                }
                let source = Source::Add(path);
                let details = source.defaults(&self.index, &self.config)?;
                return self.show_editor(source, details, false, None);
            }
            Err(reason) => Err(reason),
        };
        result.map_err(|reason| {
            crate::launch::notify_failure("Add to Launcher", reason);
            reason.into()
        })
    }

    pub(super) fn edit_menu_item(
        daemon: &Rc<RefCell<Self>>,
        item: &LauncherItem,
        remove: bool,
    ) -> MenuItem {
        let button = if remove {
            build_danger_context_menu_item("list-remove-symbolic", "Remove from Launcher…")
        } else {
            build_context_menu_item("document-edit-symbolic", "Edit…", false)
        };
        let id = item.id.clone();
        let weak = Rc::downgrade(daemon);
        button.connect_activate(move |_| {
            let Some(daemon) = weak.upgrade() else { return };
            let mut state = daemon.borrow_mut();
            state.close_popup_menus();
            let Some(app) = state.index.items.iter().find(|i| i.id == id) else {
                return;
            };
            let Some(source) = Source::existing(app, &state.config) else {
                return;
            };
            let details = Details {
                name: app.title.clone(),
                description: app.subtitle.clone().unwrap_or_default(),
                icon: app.icon.clone().unwrap_or_default(),
            };
            let _ = state.show_editor(source, details, remove, None);
        });
        button
    }

    fn show_editor(
        &mut self,
        source: Source,
        details: Details,
        remove: bool,
        registration: Option<Registration>,
    ) -> Result<(), String> {
        let defaults = source.defaults(&self.index, &self.config)?;
        self.hide(false);
        if let Some(existing) = self.editor.upgrade() {
            existing.present();
            return Err("Finish editing the current shortcut first.".into());
        }
        let adding = matches!(source, Source::Add(_));
        let published = match &source {
            Source::Shortcut { id, .. }
                if self
                    .config
                    .shortcuts
                    .get(id)
                    .is_some_and(|s| s.published.is_some()) =>
            {
                Some(shortcut_desktop_path(&self.paths, id)?)
            }
            _ => None,
        };
        let (title, action) = if adding {
            ("Add to Launcher", "Add")
        } else if remove {
            ("Remove from Launcher", "Remove")
        } else {
            ("Edit app", "Save")
        };
        let window = ui::styled(Window::new(WindowType::Toplevel), "ku-prompt");
        ui::foundation::bind_window(&window);
        apply_rgba_visual(&window);
        window.set_title(title);
        window.set_icon_name(Some("view-app-grid"));
        window.set_default_size(460, -1);
        window.set_position(gtk::WindowPosition::Center);
        window.set_resizable(false);
        self.editor.set(Some(&window));

        let body = ui::styled(ui::column(16), "ku-prompt-body");
        window.add(&body);
        let header = ui::row();
        let preview = ui::styled(ui::column(0), "ku-app-icon-compact");
        preview.set_valign(Align::Center);
        header.add(&preview);
        let heading = ui::column(4);
        let name_preview = ui::label(&details.name, "kanso-subtitle");
        name_preview.set_ellipsize(EllipsizeMode::End);
        name_preview.set_max_width_chars(28);
        heading.add(&name_preview);
        let scope = ui::supporting(if adding {
            "Adding this shortcut won’t move or run the file."
        } else if remove && published.is_some() {
            "Remove this shortcut and its generated desktop file? The executable will stay in place."
        } else if remove {
            "Remove this shortcut from the launcher? The file will stay where it is."
        } else {
            "Changes appear only in Kanso Launcher."
        });
        scope.set_max_width_chars(40);
        heading.add(&scope);
        header.pack_start(&heading, true, true, 0);
        body.add(&header);
        let registering = registration.is_some();
        let mut initial_types = match &source {
            Source::Shortcut { id, .. } => self.config.shortcuts[id].mime_types.clone(),
            _ => Vec::new(),
        };
        let required_type = registration.as_ref().map(|reg| reg.mime.clone());
        let reply = Rc::new(RefCell::new(None));
        if let Some(reg) = registration {
            if !initial_types.contains(&reg.mime) {
                initial_types.push(reg.mime);
            }
            *reply.borrow_mut() = Some(reg.reply);
            let pending = reply.clone();
            window.connect_destroy(move |_| {
                if let Some(sender) = pending.take() {
                    let _ = sender.send(registration_reply(Ok(None)));
                }
            });
        }
        let initial_types = initial_types.join(", ");
        let types = field("File types", &initial_types);
        types.set_placeholder_text(Some("Optional, e.g. image/png, image/jpeg"));
        types.set_tooltip_text(Some("Enter comma-separated MIME types to pass files to the app. Leave blank to disable file opening."));
        let source = Rc::new(RefCell::new(source));
        match &*source.borrow() {
            Source::Shortcut { path, .. } if !remove => {
                let row = ui::row();
                let location = file_label(path);
                let locate = ui::button("Locate…", Action::Secondary);
                locate.set_tooltip_text(Some("Choose the executable’s new location"));
                row.pack_start(&location, true, true, 0);
                row.add(&locate);
                body.add(&row);
                let parent = window.downgrade();
                let source = source.clone();
                locate.connect_clicked(move |_| {
                    if let Some(parent) = parent.upgrade() {
                        choose_executable(&parent, &source, &location);
                    }
                });
            }
            Source::Shortcut { path, .. } | Source::Add(path) => body.add(&file_label(path)),
            Source::Desktop { .. } => {}
        }

        if remove {
            if let Some(path) = &published {
                body.add(&file_label(path));
            }
        }
        let confirm = ui::button(
            action,
            if remove {
                Action::Destructive
            } else {
                Action::Primary
            },
        );
        let cancel = ui::button("Cancel", Action::Secondary);
        let file_switch = ui::settings::toggle(false);
        let create = ui::checkbox("Create desktop file");
        let name = field("Name", &details.name);
        let description = field("Description", &details.description);
        let icon = field("Icon", &details.icon);
        let buttons = ui::row();
        if !remove {
            let name_row = ui::column(4);
            name_row.add(&labeled("Name", &name));
            name_row.add(&ui::settings::require_text(
                &name,
                &confirm,
                "Enter a name for the app.",
            ));
            body.add(&name_row);
            name.connect_changed(move |e| name_preview.set_text(&e.text()));
            body.add(&labeled("Description", &description));
            let icon_row = labeled("Icon", &icon);
            icon.set_placeholder_text(Some("Theme icon name or image path"));
            let choose = ui::icon_button("folder-open-symbolic", "Choose an icon image");
            let entry = icon.clone();
            let icon_source = source.clone();
            let parent = window.downgrade();
            choose.connect_clicked(move |_| {
                if let Some(parent) = parent.upgrade() {
                    choose_icon(&parent, &entry, &icon_source.borrow());
                }
            });
            icon_row.add(&choose);
            body.add(&icon_row);

            let desktop = match &*source.borrow() {
                Source::Desktop { path, .. } => Some(path.clone()),
                _ => published.clone().filter(|path| path.is_file()),
            };
            if let Some(path) = desktop {
                body.add(&advanced_options(&path, &file_switch, &scope));
            } else {
                let advanced = ui::column(4);
                let destination = match &*source.borrow() {
                    Source::Shortcut { id, .. } => shortcut_desktop_path(&self.paths, id)?,
                    _ => self.paths.data_home().join("applications"),
                };
                let tip = "Clear this option to keep the shortcut in Kanso Launcher only.";
                create.set_tooltip_text(Some(tip));
                advanced.add(&create);
                advanced.add(&ui::supporting(
                    "Other apps can use this shortcut until you remove it.",
                ));
                advanced.add(&file_label(&destination));
                body.add(&ui::settings::disclosure("Advanced", &advanced));
                let scope = scope.clone();
                let original = scope.text();
                create.connect_toggled(move |check| {
                    scope.set_text(if check.is_active() {
                        "Creates a desktop file for other apps without moving or running the executable."
                    } else {
                        &original
                    });
                });
                create.set_active(adding);
            }
            if !matches!(*source.borrow(), Source::Desktop { .. }) {
                let published = published.as_ref().is_some_and(|p| p.is_file());
                if registering {
                    if published {
                        file_switch.set_active(true);
                    } else {
                        create.set_active(true);
                    }
                    file_switch.set_sensitive(false);
                    create.set_sensitive(false);
                    scope.set_text("Save this application for opening the listed file types.");
                }
                if published {
                    file_switch
                        .bind_property("active", &types, "sensitive")
                        .sync_create()
                        .build();
                } else {
                    create
                        .bind_property("active", &types, "sensitive")
                        .sync_create()
                        .build();
                }
                body.add(&labeled("File types", &types));
            }
            let reset_types = types.clone();
            let reset = ui::button("Reset", Action::Quiet);
            reset.set_tooltip_text(Some("Restore the original details and default settings"));
            let fields = (
                name.clone(),
                description.clone(),
                icon.clone(),
                file_switch.clone(),
                create.clone(),
            );
            reset.connect_clicked(move |_| {
                fields.0.set_text(&defaults.name);
                fields.1.set_text(&defaults.description);
                fields.2.set_text(&defaults.icon);
                reset_types.set_text(&initial_types);
                if !registering {
                    fields.3.set_active(false);
                    fields.4.set_active(adding);
                }
            });
            buttons.add(&reset);
        }
        let update_icon = move |e: &Entry| {
            for old in preview.children() {
                preview.remove(&old);
            }
            let image = IconCache::new(PREVIEW_ICON_SIZE)
                .image_for(Some(&e.text()), IconTheme::default().as_ref());
            preview.add(&image);
            image.show();
        };
        update_icon(&icon);
        icon.connect_changed(update_icon);

        let error = ui::styled(ui::supporting(""), "ku-error");
        error.set_no_show_all(true);
        error.set_line_wrap_mode(WrapMode::WordChar);
        body.add(&error);
        buttons.pack_end(&confirm, false, false, 0);
        buttons.pack_end(&cancel, false, false, 0);
        body.add(&buttons);
        let owner = window.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(window) = owner.upgrade() {
                window.close();
            }
        });
        window.connect_key_press_event(|w, e| {
            if e.keyval() == keys::Escape {
                w.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        let owner = window.downgrade();
        let weak = self.self_weak.clone();
        let focus = if adding || remove || registering {
            cancel.clone().upcast::<Widget>()
        } else {
            name.clone().upcast()
        };
        confirm.connect_clicked(move |_| {
            let Some(daemon) = weak.upgrade() else { return };
            let mut state = daemon.borrow_mut();
            state.sync_from_disk(false);
            let source = source.borrow();
            let result = if remove {
                source
                    .remove(&state.paths, &state.config)
                    .map(|_| String::new())
            } else {
                let details = Details {
                    name: name.text().trim().to_owned(),
                    description: description.text().trim().to_owned(),
                    icon: icon.text().trim().to_owned(),
                };
                let mut mime_types = Vec::new();
                for mime in types
                    .text()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !mime_types.iter().any(|t| t == mime) {
                        mime_types.push(mime.to_owned());
                    }
                }
                if let Some(required) = required_type.as_ref().filter(|m| !mime_types.contains(m)) {
                    error.set_text(&format!("Include {required} to open this file type."));
                    error.show();
                    return;
                }
                source.save_with_types(
                    &state.paths,
                    &state.config,
                    &state.index,
                    &details,
                    file_switch.is_active() || create.is_active(),
                    Some(mime_types),
                )
            };
            let id = match result {
                Ok(id) => id,
                Err(reason) => {
                    error.set_text(&reason);
                    error.show();
                    return;
                }
            };
            state.apply_disk_sync(true, false, true, true, false);
            if !matches!(*source, Source::Desktop { .. })
                && (remove || create.is_active() || file_switch.is_active())
            {
                let directory = state.paths.data_home().join("applications");
                let desktop = shortcut_desktop_path(&state.paths, &id)
                    .ok()
                    .and_then(|p| p.file_name()?.to_str().map(str::to_owned));
                let sender = reply.take();
                // Complete the MIME cache update before Thunar queries GIO again.
                std::thread::spawn(move || {
                    let status = std::process::Command::new("update-desktop-database")
                        .arg(directory)
                        .status();
                    let result = if status.is_ok_and(|s| s.success()) {
                        Ok(desktop)
                    } else {
                        Err(
                            "Shortcut saved, but refreshing the application database failed."
                                .to_string(),
                        )
                    };
                    if let Some(sender) = sender {
                        let _ = sender.send(registration_reply(result));
                    } else if let Err(err) = result {
                        eprintln!("{err}");
                    }
                });
            }
            if state.visible {
                state.rebuild_dirty_views_if_visible();
            } else {
                state.rebuild_dirty_views_while_hidden();
            }
            if let Some(window) = owner.upgrade() {
                window.close();
            }
        });
        let default = if adding || remove || registering {
            &cancel
        } else {
            &confirm
        };
        default.set_can_default(true);
        window.set_default(Some(default));
        window.set_focus(Some(&focus));
        window.show_all();
        window.present();
        Ok(())
    }
}

fn advanced_options(path: &Path, file_switch: &gtk::Switch, scope: &Label) -> gtk::Expander {
    let advanced = ui::column(4);
    let row = ui::settings::preference("Edit desktop file", file_switch);
    let tip = "Leave off to change only Kanso Launcher. Turn on to also save the name, description and icon in the original .desktop file.";
    row.set_tooltip_text(Some(tip));
    file_switch.set_tooltip_text(Some(tip));
    advanced.add(&row);
    if let Err(reason) = check_editable(path) {
        file_switch.set_sensitive(false);
        advanced.add(&ui::supporting(&reason));
    }
    advanced.add(&file_label(path));
    let scope = scope.clone();
    file_switch.connect_active_notify(move |switch| {
        scope.set_text(if switch.is_active() {
            "Saving also changes the desktop file used by other apps."
        } else {
            "Changes appear only in Kanso Launcher."
        });
    });
    ui::settings::disclosure("Advanced", &advanced)
}

fn choose_executable(
    parent: &Window,
    source: &Rc<RefCell<Source>>,
    location: &Label,
) -> ui::file_picker::Picker {
    let picker = ui::file_picker::open(parent, "Locate executable", "_Choose");
    if let Source::Shortcut { path, .. } = &*source.borrow() {
        ui::file_picker::select_file(&picker, path);
    }
    let source = source.clone();
    let location = location.clone();
    ui::file_picker::present(&picker, move |paths| {
        if let (Some(selected), Source::Shortcut { path, .. }) =
            (paths.first(), &mut *source.borrow_mut())
        {
            path.clone_from(selected);
            location.set_text(&path.to_string_lossy());
            location.set_tooltip_text(Some(&path.to_string_lossy()));
        }
    });
    picker
}

fn file_label(path: &Path) -> Label {
    let label = ui::label(&path.to_string_lossy(), "ku-detail kanso-caption");
    label.set_tooltip_text(Some(&path.to_string_lossy()));
    label.set_lines(3);
    label.set_ellipsize(EllipsizeMode::Middle);
    label.set_line_wrap(true);
    label.set_line_wrap_mode(WrapMode::WordChar);
    label.set_max_width_chars(44);
    label
}

fn field(title: &str, initial: &str) -> Entry {
    let entry = ui::entry();
    entry.set_hexpand(true);
    entry.set_text(initial);
    if let Some(a) = entry.accessible() {
        a.set_name(title);
    }
    entry
}

fn labeled(title: &str, entry: &Entry) -> GtkBox {
    let row = ui::row();
    let label = ui::body(title);
    label.set_width_chars(11);
    label.set_mnemonic_widget(Some(entry));
    row.add(&label);
    row.pack_start(entry, true, true, 0);
    row
}

fn current_icon_path(spec: &str) -> Option<PathBuf> {
    let spec = spec.trim();
    if Path::new(spec).is_absolute() {
        return Some(PathBuf::from(spec));
    }
    if spec.is_empty() || spec.contains('/') {
        return None;
    }
    let theme = IconTheme::default()?;
    crate::pinned_ui::theme_icon_names(spec).find_map(|name| {
        theme
            .lookup_icon(name, PREVIEW_ICON_SIZE, gtk::IconLookupFlags::FORCE_SIZE)?
            .filename()
    })
}

fn choose_icon(parent: &Window, entry: &Entry, source: &Source) -> ui::file_picker::Picker {
    let dialog = ui::file_picker::open(parent, "Choose an icon", "_Choose");
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Images"));
    filter.add_pixbuf_formats();
    dialog.add_filter(filter);
    let current = current_icon_path(&entry.text());
    let binary_folder = match source {
        Source::Add(path) | Source::Shortcut { path, .. } => path.parent(),
        Source::Desktop { .. } => None,
    };
    if let Some(folder) = binary_folder
        .filter(|dir| !current.as_ref().is_some_and(|icon| icon.is_file()) && dir.is_dir())
    {
        dialog.set_current_folder(folder);
    } else if let Some(path) = &current {
        ui::file_picker::select_file(&dialog, path);
    }
    let entry = entry.clone();
    ui::file_picker::present(&dialog, move |paths| {
        // Choosing the preselection keeps the icon theme-aware.
        if let Some(path) = paths.first().filter(|p| Some(*p) != current.as_ref()) {
            entry.set_text(&path.to_string_lossy());
        }
    });
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descendants<T: IsA<Widget>>(root: &impl IsA<Widget>) -> Vec<T> {
        let mut matches = vec![];
        let widget = root.upcast_ref::<Widget>();
        if let Ok(child) = widget.clone().downcast::<T>() {
            matches.push(child);
        }
        if let Some(container) = widget.downcast_ref::<gtk::Container>() {
            for child in container.children() {
                matches.extend(descendants::<T>(&child));
            }
        }
        matches
    }

    fn button(window: &Window, name: &str) -> Button {
        descendants::<Button>(window)
            .into_iter()
            .find(|b| b.label().as_deref() == Some(name))
            .unwrap()
    }

    fn flush() {
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
    }

    #[track_caller]
    fn wait_until(ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < deadline, "icon chooser did not update");
            flush();
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn icon_chooser_starts_at_the_current_image() {
        use glib::translate::IntoGlib;
        use gtk::ResponseType;

        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let parent = Window::new(WindowType::Toplevel);
        let entry = ui::entry();
        parent.add(&entry);
        parent.show_all();
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("My icon.svg");
        fs::write(
            &image,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"/>"#,
        )
        .unwrap();
        let source = Source::Desktop {
            id: "test.desktop".into(),
            path: dir.path().join("test.desktop"),
        };
        let themed = current_icon_path("folder").unwrap();
        assert!(themed.is_file());
        assert_eq!(current_icon_path("folder.png"), Some(themed.clone()));
        assert!(current_icon_path("").is_none());
        assert!(current_icon_path("kanso-nonexistent-icon").is_none());
        for (spec, file) in [
            ("folder", themed.as_path()),
            (image.to_str().unwrap(), image.as_path()),
        ] {
            entry.set_text(spec);
            let dialog = choose_icon(&parent, &entry, &source);
            wait_until(|| dialog.filename().as_deref() == Some(file));
            assert_eq!(dialog.current_folder().as_deref(), file.parent());
            dialog.emit_by_name::<()>("response", &[&ResponseType::Accept.into_glib()]);
            flush();
            assert_eq!(entry.text(), spec);
        }
        let binary = dir.path().join("Moved/app");
        fs::create_dir(binary.parent().unwrap()).unwrap();
        let shortcut = Source::Shortcut {
            id: "executable:1".into(),
            original: dir.path().join("app"),
            path: binary.clone(),
        };
        for spec in ["", "kanso-nonexistent-icon"] {
            entry.set_text(spec);
            let dialog = choose_icon(&parent, &entry, &shortcut);
            wait_until(|| dialog.current_folder().as_deref() == binary.parent());
            dialog.emit_by_name::<()>("response", &[&ResponseType::Cancel.into_glib()]);
            flush();
            assert_eq!(entry.text(), spec);
        }
        let missing = dir.path().join("old.svg");
        entry.set_text(missing.to_str().unwrap());
        for (response, expected) in [
            (ResponseType::Cancel, &missing),
            (ResponseType::Accept, &image),
        ] {
            let dialog = choose_icon(&parent, &entry, &source);
            wait_until(|| dialog.current_folder().as_deref() == Some(dir.path()));
            dialog.set_filename(&image);
            wait_until(|| dialog.filename().as_ref() == Some(&image));
            dialog.emit_by_name::<()>("response", &[&response.into_glib()]);
            flush();
            assert_eq!(entry.text(), expected.to_str().unwrap());
        }
        parent.close();
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn locate_missing_executable_preserves_shortcut_and_requires_save() {
        use glib::translate::IntoGlib;
        use gtk::ResponseType;

        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let old = home.path().join("Old");
        let new = home.path().join("Moved");
        fs::copy("/usr/bin/true", &new).unwrap();
        let cfg = serde_json::from_value(serde_json::json!({"shortcuts": {
            "executable:1": {"path": old, "added_epoch_secs": 15}
        }}))
        .unwrap();
        save_launcher_config(&paths, &cfg).unwrap();
        let index = LauncherIndex::from_apps(vec![], &cfg);
        let source = Rc::new(RefCell::new(
            Source::existing(&index.items[0], &cfg).unwrap(),
        ));
        let parent = Window::new(WindowType::Toplevel);
        let location = file_label(&old);
        parent.add(&location);
        parent.show_all();
        for (response, expected) in [(ResponseType::Cancel, &old), (ResponseType::Accept, &new)] {
            let picker = choose_executable(&parent, &source, &location);
            wait_until(|| picker.current_folder().as_deref() == Some(home.path()));
            picker.set_filename(&new);
            wait_until(|| picker.filename().as_ref() == Some(&new));
            picker.emit_by_name::<()>("response", &[&response.into_glib()]);
            flush();
            assert_eq!(location.text(), expected.to_str().unwrap());
            assert_eq!(
                load_launcher_config(&paths).shortcuts["executable:1"].path,
                old
            );
        }
        let save = || {
            source.borrow().save(
                &paths,
                &cfg,
                &index,
                &Details {
                    name: "Keep name".into(),
                    ..Default::default()
                },
                false,
            )
        };
        fs::set_permissions(&new, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(save().is_err());
        fs::set_permissions(&new, fs::Permissions::from_mode(0o700)).unwrap();
        save().unwrap();
        let updated = load_launcher_config(&paths);
        assert_eq!(updated.shortcuts.len(), 1);
        assert_eq!(updated.shortcuts["executable:1"].path, new);
        assert_eq!(
            LauncherIndex::from_apps(vec![], &updated).items[0].title,
            "Keep name"
        );
        parent.close();
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn edit_reset_write_and_confirm_shortcuts() {
        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let path = paths.application_dirs()[0].join("example.desktop");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raw = "[Desktop Entry]\nType=Application\nName=Sample\nComment=Original\nExec=true\nIcon=folder\n";
        fs::write(&path, raw).unwrap();
        let daemon = LauncherDaemon::new(paths.clone());
        daemon.borrow_mut().pin_app_and_save("example.desktop");
        let edit = || {
            let app = daemon.borrow().index.items[0].clone();
            LauncherDaemon::edit_menu_item(&daemon, &app, false).activate();
            flush();
            let editor = daemon.borrow().editor.upgrade().unwrap();
            let switch = descendants::<gtk::Switch>(&editor).remove(0);
            assert!(!switch.is_active());
            assert!(switch
                .tooltip_text()
                .unwrap()
                .contains("only Kanso Launcher"));
            let fields = descendants::<Entry>(&editor);
            (editor, fields, switch)
        };
        {
            let (w, fields, _) = edit();
            fields[0].set_text(" ");
            assert!(!button(&w, "Save").is_sensitive());
            fields[0].set_text("My editor");
            fields[1].set_text("A better description");
            fields[2].set_text("application-x-executable");
            button(&w, "Save").emit_clicked();
            flush();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            let state = daemon.borrow();
            let pinned = &state.pinned_tiles[0].item;
            assert_eq!(pinned.title, "My editor");
            assert_eq!(pinned.subtitle.as_deref(), Some("A better description"));
            assert_eq!(pinned.icon.as_deref(), Some("application-x-executable"));
            assert_eq!(state.index.search("better")[0], *pinned);
        }
        {
            let (w, fields, switch) = edit();
            assert_eq!(fields[0].text(), "My editor");
            switch.set_active(true);
            button(&w, "Reset").emit_clicked();
            assert!(!switch.is_active());
            assert_eq!(fields[0].text(), "Sample");
            button(&w, "Cancel").emit_clicked();
            flush();
            assert_eq!(daemon.borrow().index.items[0].title, "My editor");
        }
        {
            let (w, _, switch) = edit();
            descendants::<gtk::Expander>(&w)[0].set_expanded(true);
            switch.set_active(true);
            button(&w, "Save").emit_clicked();
            flush();
            assert!(fs::read_to_string(&path)
                .unwrap()
                .contains("Name=My editor"));
            assert!(load_launcher_config(&paths).app_overrides.is_empty());
        }
        let path = home.path().join("Local program");
        fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        for action in ["Cancel", "Add"] {
            let (reply, _) = daemon
                .borrow_mut()
                .handle_ipc(IpcRequest::AddExecutable { path: path.clone() });
            assert!(reply.ok);
            flush();
            let w = daemon.borrow().editor.upgrade().unwrap();
            assert_eq!(w.default_widget(), Some(button(&w, "Cancel").upcast()));
            assert_eq!(w.focused_widget(), Some(button(&w, "Cancel").upcast()));
            assert!(load_launcher_config(&paths).shortcuts.is_empty());
            assert!(descendants::<gtk::Switch>(&w).is_empty());
            descendants::<gtk::Expander>(&w)[0].set_expanded(true);
            let create = descendants::<gtk::CheckButton>(&w).remove(0);
            assert!(create.is_active());
            create.set_active(false);
            button(&w, "Reset").emit_clicked();
            assert!(create.is_active());
            create.set_active(action == "Cancel");
            button(&w, action).emit_clicked();
            flush();
        }
        assert_eq!(load_launcher_config(&paths).shortcuts.len(), 1);
        let item = daemon.borrow().index.search("Local program").remove(0);
        let desktop = shortcut_desktop_path(&paths, &item.id).unwrap();
        assert!(!desktop.exists());
        LauncherDaemon::edit_menu_item(&daemon, &item, false).activate();
        flush();
        let w = daemon.borrow().editor.upgrade().unwrap();
        descendants::<gtk::Expander>(&w)[0].set_expanded(true);
        let create = descendants::<gtk::CheckButton>(&w).remove(0);
        assert!(!create.is_active());
        create.set_active(true);
        button(&w, "Save").emit_clicked();
        flush();
        assert!(desktop.is_file());
        LauncherDaemon::edit_menu_item(&daemon, &item, false).activate();
        flush();
        let w = daemon.borrow().editor.upgrade().unwrap();
        let switch = descendants::<gtk::Switch>(&w).remove(0);
        assert!(!switch.is_active());
        switch.set_active(true);
        descendants::<Entry>(&w)[0].set_text("Shared");
        button(&w, "Save").emit_clicked();
        flush();
        assert!(fs::read_to_string(&desktop)
            .unwrap()
            .contains("Name=Shared"));
        LauncherDaemon::edit_menu_item(&daemon, &item, true).activate();
        flush();
        let w = daemon.borrow().editor.upgrade().unwrap();
        button(&w, "Remove").emit_clicked();
        flush();
        assert!(load_launcher_config(&paths).shortcuts.is_empty());
        assert!(path.exists());
        assert!(!desktop.exists());
    }
}

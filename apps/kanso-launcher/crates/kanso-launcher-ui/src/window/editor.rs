//! Both Thunar and external file drops go through the same review window.
//! Release the launcher's exclusive keyboard grab before presenting a normal
//! toplevel so the fields and native file chooser work under Wayfire.
use super::*;
use gtk::gdk::DragAction;
use gtk::{
    DestDefaults, Entry, FileChooserAction, FileChooserNative, ResponseType, TargetEntry,
    TargetFlags,
};
use kanso_launcher_core::desktop_edit::check_editable;
use kanso_launcher_core::entries::{validate_executable, Details, Source};
use kanso_launcher_core::sources::local_path;
use std::path::Path;

const PREVIEW_ICON_SIZE: i32 = 48;

impl LauncherDaemon {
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
                    [uri] => local_path(uri).filter(|p| validate_executable(p).is_ok()),
                    _ => None,
                };
                ctx.drag_finish(path.is_some(), false, time);
                let Some(path) = path else {
                    crate::launch::notify_failure(
                        "Add to Launcher",
                        "Drop one local file marked as executable.",
                    );
                    return;
                };
                if let Some(d) = daemon.upgrade() {
                    let _ = d.borrow_mut().review_executable(path);
                }
            });
    }

    pub(super) fn review_executable(&mut self, path: PathBuf) -> Result<(), String> {
        validate_executable(&path)?;
        if self.config.shortcuts.values().any(|s| s.path == path) {
            crate::launch::notify_failure(
                "Add to Launcher",
                "This file already has a launcher shortcut.",
            );
            return Err("This file already has a launcher shortcut.".into());
        }
        let source = Source::Add(path);
        let details = source.defaults(&self.index)?;
        self.show_editor(source, details, false)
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
            let _ = state.show_editor(source, details, remove);
        });
        button
    }

    fn show_editor(
        &mut self,
        source: Source,
        details: Details,
        remove: bool,
    ) -> Result<(), String> {
        let defaults = source.defaults(&self.index)?;
        self.hide(false);
        if let Some(existing) = self.editor.upgrade() {
            existing.present();
            return Err("Finish editing the current shortcut first.".into());
        }
        let adding = matches!(source, Source::Add(_));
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
        } else if remove {
            "Remove this shortcut from the launcher? The file will stay where it is."
        } else {
            "Changes appear only in Kanso Launcher."
        });
        scope.set_max_width_chars(40);
        heading.add(&scope);
        header.pack_start(&heading, true, true, 0);
        body.add(&header);
        if let Source::Shortcut { path, .. } | Source::Add(path) = &source {
            body.add(&file_label(path));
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
            let parent = window.downgrade();
            choose.connect_clicked(move |_| {
                if let Some(parent) = parent.upgrade() {
                    choose_icon(&parent, &entry);
                }
            });
            icon_row.add(&choose);
            body.add(&icon_row);

            if let Source::Desktop { path, .. } = &source {
                body.add(&advanced_options(path, &file_switch, &scope));
                let reset = ui::button("Reset", Action::Quiet);
                reset.set_tooltip_text(Some("Use the current desktop file’s details"));
                let fields = (
                    name.clone(),
                    description.clone(),
                    icon.clone(),
                    file_switch.clone(),
                );
                reset.connect_clicked(move |_| {
                    fields.0.set_text(&defaults.name);
                    fields.1.set_text(&defaults.description);
                    fields.2.set_text(&defaults.icon);
                    fields.3.set_active(false);
                });
                buttons.add(&reset);
            }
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
        let focus = if adding || remove {
            cancel.clone().upcast::<Widget>()
        } else {
            name.clone().upcast()
        };
        confirm.connect_clicked(move |_| {
            let Some(daemon) = weak.upgrade() else { return };
            let mut state = daemon.borrow_mut();
            state.sync_from_disk(false);
            let result = if remove {
                source.remove(&state.paths, &state.config)
            } else {
                let details = Details {
                    name: name.text().trim().to_owned(),
                    description: description.text().trim().to_owned(),
                    icon: icon.text().trim().to_owned(),
                };
                source.save(
                    &state.paths,
                    &state.config,
                    &state.index,
                    &details,
                    file_switch.is_active(),
                )
            };
            if let Err(reason) = result {
                error.set_text(&reason);
                error.show();
                return;
            }
            state.apply_disk_sync(true, false, true, true, false);
            if state.visible {
                state.rebuild_dirty_views_if_visible();
            } else {
                state.rebuild_dirty_views_while_hidden();
            }
            if let Some(window) = owner.upgrade() {
                window.close();
            }
        });
        let default = if adding || remove { &cancel } else { &confirm };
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

fn choose_icon(parent: &Window, entry: &Entry) -> FileChooserNative {
    let dialog = FileChooserNative::new(
        Some("Choose an icon"),
        Some(parent),
        FileChooserAction::Open,
        Some("_Choose"),
        Some("_Cancel"),
    );
    dialog.set_modal(true);
    dialog.set_local_only(true);
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Images"));
    filter.add_pixbuf_formats();
    dialog.add_filter(filter);
    let current = current_icon_path(&entry.text());
    if let Some(path) = &current {
        if path.is_file() {
            dialog.set_filename(path);
        } else if let Some(folder) = path.parent().filter(|dir| dir.is_dir()) {
            dialog.set_current_folder(folder);
        }
    }
    // A NativeDialog is not a toplevel widget. Hold it for the request
    // and close the portal request if its editor is destroyed first.
    let chooser = dialog.clone();
    let close = Cell::new(Some(parent.connect_destroy(move |_| chooser.destroy())));
    let parent = parent.downgrade();
    let entry = entry.clone();
    dialog.connect_response(move |dialog, response| {
        if let (Some(parent), Some(id)) = (parent.upgrade(), close.take()) {
            parent.disconnect(id);
        }
        if response == ResponseType::Accept {
            // Accepting the preselection should keep a theme name theme-aware.
            if let Some(path) = dialog.filename().filter(|p| Some(p) != current.as_ref()) {
                entry.set_text(&path.to_string_lossy());
            }
        }
        dialog.destroy();
    });
    dialog.show();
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

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn icon_chooser_starts_at_the_current_image() {
        use glib::translate::IntoGlib;

        #[track_caller]
        fn wait_until(ready: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !ready() {
                assert!(Instant::now() < deadline, "icon chooser did not update");
                flush();
                thread::sleep(Duration::from_millis(10));
            }
        }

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
            let dialog = choose_icon(&parent, &entry);
            wait_until(|| dialog.filename().as_deref() == Some(file));
            assert_eq!(dialog.current_folder().as_deref(), file.parent());
            dialog.emit_by_name::<()>("response", &[&ResponseType::Accept.into_glib()]);
            flush();
            assert_eq!(entry.text(), spec);
        }
        let missing = dir.path().join("old.svg");
        entry.set_text(missing.to_str().unwrap());
        for (response, expected) in [
            (ResponseType::Cancel, &missing),
            (ResponseType::Accept, &image),
        ] {
            let dialog = choose_icon(&parent, &entry);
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
            button(&w, action).emit_clicked();
            flush();
        }
        assert_eq!(load_launcher_config(&paths).shortcuts.len(), 1);
        let item = daemon.borrow().index.search("Local program").remove(0);
        LauncherDaemon::edit_menu_item(&daemon, &item, true).activate();
        flush();
        let w = daemon.borrow().editor.upgrade().unwrap();
        button(&w, "Remove").emit_clicked();
        flush();
        assert!(load_launcher_config(&paths).shortcuts.is_empty());
        assert!(path.exists());
    }
}

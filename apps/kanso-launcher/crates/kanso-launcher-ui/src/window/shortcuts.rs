use super::*;
use gtk::gio::{
    self,
    prelude::{MountExt, VolumeMonitorExt},
};
use kanso_launcher_core::entries::validate_executable;
use std::path::Path;

pub(super) struct ShortcutListeners {
    _volumes: gio::VolumeMonitor,
    _proxy: gio::DBusProxy,
    owner: Option<gio::OwnerId>,
}

impl Drop for ShortcutListeners {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            gio::bus_unown_name(owner);
        }
    }
}

impl LauncherDaemon {
    pub(super) fn listen_for_shortcut_moves(&self) {
        if self.paths.is_explicit_home() {
            return;
        }
        let weak = self.self_weak.clone();
        glib::MainContext::default().spawn_local(async move {
            // Only accept the current Thunar bus owner's signals. Never start
            // the file manager just to listen for cross-filesystem moves.
            let Ok(proxy) = gio::DBusProxy::for_bus_future(
                gio::BusType::Session,
                gio::DBusProxyFlags::DO_NOT_AUTO_START
                    | gio::DBusProxyFlags::DO_NOT_LOAD_PROPERTIES,
                None,
                "org.xfce.Thunar",
                "/org/xfce/FileManager",
                "org.kanso.Thunar",
            )
            .await
            else {
                return;
            };
            let Some(daemon) = weak.upgrade() else { return };
            // Drop handles before a desktop eject request so they don't keep
            // removable media busy. File monitors alone can report this too late.
            let volumes = gio::VolumeMonitor::get();
            let owner = weak.clone();
            volumes.connect_mount_pre_unmount(move |_, mount| {
                if let (Some(daemon), Some(root)) = (owner.upgrade(), mount.root().path()) {
                    if let Ok(mut state) = daemon.try_borrow_mut() {
                        state.shortcut_tracker.release_mount(&root);
                    }
                }
            });
            let owner = weak.clone();
            volumes.connect_mount_added(move |_, _| {
                if let Some(daemon) = owner.upgrade() {
                    if let Ok(mut state) = daemon.try_borrow_mut() {
                        state.schedule_shortcut_refresh();
                    }
                }
            });
            proxy.connect_local("g-signal::ExecutableMoved", false, move |args| {
                let (from, to, dev, ino) =
                    args[3]
                        .get::<glib::Variant>()
                        .ok()?
                        .get::<(String, String, u32, u64)>()?;
                let daemon = weak.upgrade()?;
                let mut state = daemon.try_borrow_mut().ok()?;
                if state
                    .shortcut_tracker
                    .transferred(Path::new(&from), Path::new(&to), dev, ino)
                {
                    state.schedule_shortcut_refresh();
                }
                None
            });
            // Use the shared session bus. On disconnect the name-lost callback
            // receives None, which gio 0.18's on-connection helper can't handle.
            let owner = gio::bus_own_name(
                gio::BusType::Session,
                "org.kanso.Launcher",
                gio::BusNameOwnerFlags::DO_NOT_QUEUE,
                |_, _| {},
                |_, _| {},
                |_, _| {},
            );
            daemon.borrow_mut().shortcut_listeners = Some(ShortcutListeners {
                _volumes: volumes,
                _proxy: proxy,
                owner: Some(owner),
            });
        });
    }

    fn schedule_shortcut_refresh(&mut self) {
        self.pending_config_refresh = true;
        self.schedule_debounced_refresh();
    }

    pub(super) fn refresh_shortcuts(&mut self) -> bool {
        let moved = self.shortcut_tracker.refresh(&self.paths, &mut self.config);
        if moved {
            self.save_config_and_sync_fingerprint();
        }
        let names = self.shortcut_tracker.watch_paths();
        self.shortcut_monitors
            .retain(|path, _| names.contains(path));
        for name in names {
            if self.shortcut_monitors.contains_key(name) {
                continue;
            }
            let flags = FileMonitorFlags::WATCH_MOVES | FileMonitorFlags::WATCH_MOUNTS;
            let Ok(monitor) = GioFile::for_path(name).monitor_file(flags, Cancellable::NONE) else {
                continue;
            };
            let weak = self.self_weak.clone();
            monitor.connect_changed(move |_, file, _, event| {
                let Some(daemon) = weak.upgrade() else { return };
                let Ok(mut state) = daemon.try_borrow_mut() else {
                    return;
                };
                if matches!(
                    event,
                    FileMonitorEvent::PreUnmount | FileMonitorEvent::Unmounted
                ) {
                    if let Some(path) = file.path() {
                        state.shortcut_tracker.release_mount(&path);
                    }
                } else if is_relevant_monitor_event(event)
                    || event == FileMonitorEvent::AttributeChanged
                {
                    state.schedule_shortcut_refresh();
                }
            });
            self.shortcut_monitors.insert(name.clone(), monitor);
        }
        moved
    }

    // An open context menu or a rapid activation can predate the debounced
    // monitor refresh. Resolve the shortcut by ID again before Open or Restart.
    pub(super) fn current_app<'a>(
        &'a mut self,
        item: &'a LauncherItem,
    ) -> Result<&'a LauncherItem, String> {
        if item.desktop_path.is_some() {
            return Ok(item);
        }
        self.apply_disk_sync(true, false, false, false, false);
        self.config
            .shortcuts
            .get(&item.id)
            .filter(|s| {
                validate_executable(&s.path).is_ok()
                    && self.shortcut_tracker.at_saved_path(&item.id)
            })
            .and_then(|_| self.index.items.iter().find(|app| app.id == item.id))
            .ok_or_else(|| {
                let reason =
                    "Executable unavailable. Choose its location in More → Edit… → Locate…";
                crate::launch::notify_failure(&item.title, reason);
                reason.into()
            })
    }
}

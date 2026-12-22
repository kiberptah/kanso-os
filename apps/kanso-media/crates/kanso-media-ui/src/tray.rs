//! The taskbar reads a StatusNotifierItem on the session bus. sfwbar hides
//! Passive items and uses the Ayatana label for the recording timer.
use gtk::{
    gio,
    glib::{self, variant::ToVariant, Variant},
};
use std::{
    cell::OnceCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

const ITEM: &str = "org.kde.StatusNotifierItem";
const PATH: &str = "/StatusNotifierItem";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const XML: &str = r#"<node><interface name="org.kde.StatusNotifierItem">
  <method name="Activate"><arg type="i"/><arg type="i"/></method>
  <method name="SecondaryActivate"><arg type="i"/><arg type="i"/></method>
  <method name="ContextMenu"><arg type="i"/><arg type="i"/></method>
  <method name="ProvideXdgActivationToken"><arg type="s"/></method>
  <property name="Category" type="s" access="read"/>
  <property name="Id" type="s" access="read"/>
  <property name="Title" type="s" access="read"/>
  <property name="Status" type="s" access="read"/>
  <property name="IconName" type="s" access="read"/>
  <property name="ItemIsMenu" type="b" access="read"/>
  <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
  <property name="XAyatanaLabel" type="s" access="read"/>
  <signal name="NewStatus"><arg type="s"/></signal>
  <signal name="NewIcon"/>
  <signal name="NewToolTip"/>
  <signal name="XAyatanaNewLabel"><arg type="s"/><arg type="s"/></signal>
</interface></node>"#;

#[derive(Clone, Copy, Default, PartialEq)]
struct Activity {
    recording: Option<(u64, bool)>,
    replay: bool,
}

impl Activity {
    fn status(self) -> &'static str {
        if self.recording.is_some() || self.replay {
            "Active"
        } else {
            "Passive"
        }
    }

    fn icon(self) -> &'static str {
        match self.recording {
            Some((_, true)) => "media-playback-pause-symbolic",
            Some((_, false)) => "media-record-symbolic",
            None => "media-playlist-repeat-symbolic",
        }
    }

    fn label(self) -> String {
        match self.recording {
            Some((s, _)) => format!("{:02}:{:02}", s / 60, s % 60),
            None => String::new(),
        }
    }

    fn description(self) -> String {
        let mut parts = Vec::new();
        if let Some((_, paused)) = self.recording {
            let action = if paused { "Paused" } else { "Recording" };
            parts.push(format!("{action} {}", self.label()));
        }
        if self.replay {
            parts.push("Instant replay on".into());
        }
        parts.join(" · ")
    }

    fn property(self, name: &str) -> Variant {
        match name {
            "Category" => "SystemServices".to_variant(),
            "Id" => "kanso-media".to_variant(),
            "Title" => "Kanso Media".to_variant(),
            "ItemIsMenu" => false.to_variant(),
            "Status" => self.status().to_variant(),
            "IconName" => self.icon().to_variant(),
            "XAyatanaLabel" => self.label().to_variant(),
            "ToolTip" => {
                let pixmaps = Vec::<(i32, i32, Vec<u8>)>::new();
                (self.icon(), pixmaps, "Kanso Media", self.description()).to_variant()
            }
            _ => "".to_variant(),
        }
    }
}

struct Export {
    bus: gio::DBusConnection,
    cleanup: Option<Box<dyn FnOnce()>>,
}

impl Drop for Export {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

pub struct Tray {
    activity: Arc<Mutex<Activity>>,
    export: Rc<OnceCell<Export>>,
}

impl Tray {
    pub fn update(&self, recording: Option<(u64, bool)>, replay: bool) {
        let next = Activity { recording, replay };
        let old = std::mem::replace(&mut *self.activity.lock().unwrap(), next);
        let Some(export) = self.export.get() else {
            return;
        };
        if old == next {
            return;
        }
        let emit = |signal: &str, args: Option<&Variant>| {
            let _ = export.bus.emit_signal(None, PATH, ITEM, signal, args);
        };
        if old.status() != next.status() {
            emit("NewStatus", Some(&(next.status(),).to_variant()));
        }
        if old.icon() != next.icon() {
            emit("NewIcon", None);
        }
        if old.label() != next.label() {
            emit("XAyatanaNewLabel", Some(&(next.label(), "").to_variant()));
        }
        emit("NewToolTip", None);
    }
}

fn publish(
    bus: gio::DBusConnection,
    activity: Arc<Mutex<Activity>>,
    open: async_channel::Sender<()>,
) -> Result<Export, glib::Error> {
    let info = gio::DBusNodeInfo::for_xml(XML)?
        .lookup_interface(ITEM)
        .unwrap();
    let registration = bus.register_object(
        PATH,
        &info,
        move |_, _, _, _, method, _, invocation| {
            if matches!(method, "Activate" | "SecondaryActivate" | "ContextMenu") {
                let _ = open.try_send(());
            }
            invocation.return_value(None);
        },
        move |_, _, _, _, name| activity.lock().unwrap().property(name),
        |_, _, _, _, _, _| false,
    )?;

    // Register by object path on our existing unique connection. Re-register
    // with each new watcher owner, including after a taskbar restart.
    let watch = gio::bus_watch_name_on_connection(
        &bus,
        WATCHER,
        gio::BusNameWatcherFlags::NONE,
        |bus, _, owner| {
            bus.call(
                Some(owner),
                WATCHER_PATH,
                WATCHER,
                "RegisterStatusNotifierItem",
                Some(&(PATH,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                3000,
                gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result {
                        eprintln!("kanso-media: register taskbar indicator: {error}");
                    }
                },
            );
        },
        |_, _| {},
    );
    Ok(Export {
        bus: bus.clone(),
        cleanup: Some(Box::new(move || {
            gio::bus_unwatch_name(watch);
            let _ = bus.unregister_object(registration);
        })),
    })
}

pub fn install(on_open: impl Fn() + 'static) -> Tray {
    let tray = Tray {
        activity: Arc::default(),
        export: Rc::default(),
    };
    let slot = Rc::downgrade(&tray.export);
    let state = tray.activity.clone();
    let (open, events) = async_channel::bounded(1);
    glib::MainContext::ref_thread_default().spawn_local(async move {
        while events.recv().await.is_ok() {
            on_open();
        }
    });
    gio::bus_get(
        gio::BusType::Session,
        gio::Cancellable::NONE,
        move |result| {
            let Some(slot) = slot.upgrade() else { return };
            match result.and_then(|bus| publish(bus, state, open)) {
                Ok(export) => {
                    let _ = slot.set(export);
                }
                Err(error) => eprintln!("kanso-media: export taskbar indicator: {error}"),
            }
        },
    );
    tray
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_tracks_pause_and_replay_independently() {
        let mut state = Activity::default();
        assert_eq!(state.status(), "Passive");
        state.replay = true;
        assert_eq!(state.status(), "Active");
        assert_eq!(state.label(), "");
        state.recording = Some((65, false));
        assert_eq!(state.description(), "Recording 01:05 · Instant replay on");
        state.replay = false;
        state.recording = Some((65, true));
        assert_eq!(state.status(), "Active");
        assert_eq!(state.description(), "Paused 01:05");
        assert_eq!(state.property("ToolTip").type_().as_str(), "(sa(iiay)ss)");
    }

    #[test]
    #[ignore = "requires an isolated D-Bus session"]
    fn watcher_restart_and_click() {
        use std::{
            cell::Cell,
            time::{Duration, Instant},
        };

        kanso_ui::foundation::assert_isolated_session();
        let context = glib::MainContext::ref_thread_default();
        let wait = |predicate: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !predicate() {
                assert!(Instant::now() < deadline, "taskbar response timed out");
                context.iteration(false);
                std::thread::sleep(Duration::from_millis(3));
            }
        };
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).unwrap();
        let watcher = gio::DBusNodeInfo::for_xml(
            r#"<node><interface name="org.kde.StatusNotifierWatcher">
               <method name="RegisterStatusNotifierItem"><arg type="s"/></method>
               </interface></node>"#,
        )
        .unwrap()
        .lookup_interface(WATCHER)
        .unwrap();
        let (tx, rx) = async_channel::bounded(2);
        let id = bus
            .register_object(
                WATCHER_PATH,
                &watcher,
                move |_, _, _, _, _, params, invocation| {
                    let _ = tx.try_send(params);
                    invocation.return_value(None);
                },
                |_, _, _, _, _| ().to_variant(),
                |_, _, _, _, _, _| false,
            )
            .unwrap();
        let activated = Rc::new(Cell::new(false));
        let clicked = activated.clone();
        let tray = install(move || clicked.set(true));
        tray.update(Some((70, false)), false);
        for _ in 0..2 {
            let owner = gio::bus_own_name_on_connection(
                &bus,
                WATCHER,
                gio::BusNameOwnerFlags::NONE,
                |_, _| {},
                |_, _| {},
            );
            wait(&|| !rx.is_empty());
            assert_eq!(rx.try_recv().unwrap(), (PATH,).to_variant());
            gio::bus_unown_name(owner);
        }
        context
            .block_on(bus.call_future(
                bus.unique_name().as_deref(),
                PATH,
                ITEM,
                "Activate",
                Some(&(0_i32, 0_i32).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                2000,
            ))
            .unwrap();
        wait(&|| activated.get());
        bus.unregister_object(id).unwrap();
    }
}

//! Best-effort taskbar activity. Keep the handle on the GLib main thread.
use gio::glib::{self, variant::ToVariant};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
    time::Duration,
};

const PATH: &str = "/org/kanso/Taskbar";
const INTERFACE: &str = "org.kanso.Taskbar1";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Idle,
    Busy,
    Progress(f64),
    Success,
    Error,
}

impl State {
    fn wire(self) -> (&'static str, f64) {
        match self {
            Self::Idle => ("idle", 0.0),
            Self::Progress(f) if f.is_finite() => ("progress", f.clamp(0.0, 1.0)),
            Self::Progress(_) | Self::Busy => ("busy", 0.0),
            Self::Success => ("success", 0.0),
            Self::Error => ("error", 0.0),
        }
    }
}

struct Publisher {
    app: &'static str,
    state: Cell<State>,
    expiry: Cell<Option<glib::SourceId>>,
    bus: OnceCell<(gio::DBusConnection, gio::SignalSubscriptionId)>,
}

impl Publisher {
    fn publish(&self) {
        if let Some((bus, _)) = self.bus.get() {
            let (name, fraction) = self.state.get().wire();
            let args = (self.app, name, fraction).to_variant();
            let _ = bus.emit_signal(None, PATH, INTERFACE, "Changed", Some(&args));
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        if let Some(timer) = self.expiry.take() {
            timer.remove();
        }
        if self.state.replace(State::Idle) != State::Idle {
            self.publish();
        }
        if let Some((bus, id)) = self.bus.take() {
            bus.signal_unsubscribe(id);
        }
    }
}

#[derive(Clone)]
pub struct Activity(Rc<Publisher>);

impl Activity {
    pub fn new(app: &'static str) -> Self {
        let publisher = Rc::new(Publisher {
            app,
            state: Cell::new(State::Idle),
            expiry: Cell::new(None),
            bus: OnceCell::new(),
        });
        let weak = Rc::downgrade(&publisher);
        gio::bus_get(
            gio::BusType::Session,
            None::<&gio::Cancellable>,
            move |result| {
                let (Some(publisher), Ok(bus)) = (weak.upgrade(), result) else {
                    return;
                };
                let id = bus.signal_subscribe(
                    None,
                    Some(INTERFACE),
                    Some("Refresh"),
                    Some(PATH),
                    None,
                    gio::DBusSignalFlags::NONE,
                    move |_, _, _, _, _, _| {
                        if let Some(publisher) = weak.upgrade() {
                            if publisher.state.get() != State::Idle {
                                publisher.publish();
                            }
                        }
                    },
                );
                let _ = publisher.bus.set((bus, id));
                if publisher.state.get() != State::Idle {
                    publisher.publish();
                }
            },
        );
        Self(publisher)
    }

    pub fn set(&self, state: State) {
        if self.0.state.replace(state) == state {
            return;
        }
        if let Some(timer) = self.0.expiry.take() {
            timer.remove();
        }
        self.0.publish();
        if matches!(state, State::Success | State::Error) {
            let weak = Rc::downgrade(&self.0);
            let timer = glib::timeout_add_local_once(Duration::from_millis(1600), move || {
                if let Some(publisher) = weak.upgrade() {
                    publisher.expiry.take();
                    Activity(publisher).set(State::Idle);
                }
            });
            self.0.expiry.set(Some(timer));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_is_bounded_and_unknown_work_is_busy() {
        assert_eq!(State::Progress(f64::NAN).wire(), ("busy", 0.0));
        assert_eq!(State::Progress(-0.5).wire(), ("progress", 0.0));
        assert_eq!(State::Progress(0.42).wire(), ("progress", 0.42));
        assert_eq!(State::Progress(1.5).wire(), ("progress", 1.0));
    }
}

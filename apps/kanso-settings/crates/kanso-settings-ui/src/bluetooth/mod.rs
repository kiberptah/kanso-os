//! Shared async BlueZ transport for the Settings page, tray and read-only CLI.
mod agent;
mod tray;

use glib::{variant::ObjectPath, Variant};
use gtk::{gio, glib, prelude::*};
use kanso_settings_core::bluetooth::{
    gamepad_input, is_gamepad, Action, Adapter, Device, Snapshot,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
const BATTERY: &str = "org.bluez.Battery1";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const OBJECTS: &str = "org.freedesktop.DBus.ObjectManager";

type Properties = HashMap<String, Variant>;
type Objects = HashMap<ObjectPath, HashMap<String, Properties>>;

fn decode(reply: &Variant) -> Result<Snapshot, String> {
    let (objects,) = reply
        .get::<(Objects,)>()
        .ok_or("Unexpected BlueZ device list")?;
    let mut snapshot = Snapshot::default();
    for (path, interfaces) in objects {
        let adapter = interfaces.get(ADAPTER);
        let Some(props) = adapter.or_else(|| interfaces.get(DEVICE)) else {
            continue;
        };
        let string = |key| {
            props
                .get(key)
                .and_then(Variant::str)
                .unwrap_or("")
                .to_string()
        };
        let flag = |key| props.get(key).and_then(Variant::get).unwrap_or(false);
        let address = string("Address");
        let name = ["Alias", "Name", "Address"]
            .into_iter()
            .map(string)
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown device".into())
            .replace(char::is_control, " ");
        if adapter.is_some() {
            snapshot.adapters.push(Adapter {
                path: path.into(),
                address,
                name,
                powered: flag("Powered"),
                discoverable: flag("Discoverable"),
                discovering: flag("Discovering"),
            });
        } else {
            let gamepad = is_gamepad(
                &string("Icon"),
                props
                    .get("Appearance")
                    .and_then(Variant::get)
                    .unwrap_or_default(),
                props
                    .get("Class")
                    .and_then(Variant::get)
                    .unwrap_or_default(),
                &name,
            );
            let connected = flag("Connected");
            let input = if connected && gamepad {
                gamepad_input(Path::new("/sys/class/input"), &address)
            } else {
                None
            };
            snapshot.devices.push(Device {
                path: path.into(),
                adapter: string("Adapter"),
                name,
                address,
                paired: flag("Paired"),
                bonded: props.get("Bonded").and_then(Variant::get),
                trusted: flag("Trusted"),
                connected,
                blocked: flag("Blocked"),
                battery: interfaces
                    .get(BATTERY)
                    .and_then(|b| b.get("Percentage"))
                    .and_then(Variant::get)
                    .filter(|v| *v <= 100),
                gamepad,
                input,
            });
        }
    }
    snapshot.sort();
    Ok(snapshot)
}

pub async fn system_bus() -> Result<gio::DBusConnection, String> {
    gio::bus_get_future(gio::BusType::System)
        .await
        .map_err(|e| e.to_string())
}

async fn call(
    bus: &gio::DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    args: Option<Variant>,
) -> Result<Variant, String> {
    let timeout = match method {
        "Pair" => 100_000,
        "Connect" => 45_000,
        _ => 10_000,
    };
    bus.call_future(
        Some(BLUEZ),
        path,
        interface,
        method,
        args.as_ref(),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        timeout,
    )
    .await
    .map_err(|err| {
        let message = err
            .message()
            .strip_prefix("GDBus.Error:")
            .unwrap_or(err.message());
        match message.split(':').next().unwrap_or("") {
            "org.bluez.Error.AuthenticationFailed" | "org.bluez.Error.AuthenticationTimeout" => {
                "Pairing failed. Put the device in pairing mode and try again.".into()
            }
            "org.bluez.Error.AuthenticationCanceled" => "Pairing canceled.".into(),
            "org.bluez.Error.NotReady" => "The Bluetooth adapter is off or unavailable.".into(),
            "org.bluez.Error.InProgress" => "A Bluetooth operation is already in progress.".into(),
            _ => format!("{method} failed. {message}"),
        }
    })
}

pub async fn snapshot(bus: &gio::DBusConnection) -> Result<Snapshot, String> {
    decode(&call(bus, "/", OBJECTS, "GetManagedObjects", None).await?)
}

async fn set(
    bus: &gio::DBusConnection,
    path: &str,
    iface: &str,
    key: &str,
    value: Variant,
) -> Result<(), String> {
    call(
        bus,
        path,
        PROPS,
        "Set",
        Some((iface, key, value).to_variant()),
    )
    .await?;
    Ok(())
}

pub async fn power(bus: &gio::DBusConnection, path: &str, on: bool) -> Result<(), String> {
    set(bus, path, ADAPTER, "Powered", on.to_variant()).await
}

pub async fn visible(bus: &gio::DBusConnection, path: &str, on: bool) -> Result<(), String> {
    if on {
        // BlueZ enforces the limit even if the user closes Settings or logs out.
        set(
            bus,
            path,
            ADAPTER,
            "DiscoverableTimeout",
            120u32.to_variant(),
        )
        .await?;
    }
    set(bus, path, ADAPTER, "Discoverable", on.to_variant()).await
}

pub async fn cancel_pairing(bus: &gio::DBusConnection, path: &str) -> Result<(), String> {
    call(bus, path, DEVICE, "CancelPairing", None).await?;
    Ok(())
}

pub async fn act(bus: &gio::DBusConnection, device: &Device, action: Action) -> Result<(), String> {
    let path = &device.path;
    let invoke = |method| call(bus, path, DEVICE, method, None);
    match action {
        Action::Trust(on) => set(bus, path, DEVICE, "Trusted", on.to_variant()).await?,
        Action::Block(on) => set(bus, path, DEVICE, "Blocked", on.to_variant()).await?,
        Action::Forget => {
            let object = ObjectPath::try_from(path.as_str()).map_err(|e| e.to_string())?;
            call(
                bus,
                &device.adapter,
                ADAPTER,
                "RemoveDevice",
                Some((object,).to_variant()),
            )
            .await?;
        }
        Action::Disconnect => {
            invoke("Disconnect").await?;
        }
        Action::Pair | Action::Connect | Action::Reconnect => {
            if action == Action::Pair {
                invoke("Pair").await?;
                let state = snapshot(bus).await?;
                let paired = state
                    .device(path)
                    .ok_or("Device disappeared during pairing. Scan again.")?;
                if !paired.paired {
                    return Err(
                        "Pairing did not finish. Put the device in pairing mode and retry.".into(),
                    );
                }
                // Only trust the device after an explicit Pair & connect and confirmed pairing.
                if !paired.trusted {
                    set(bus, path, DEVICE, "Trusted", true.to_variant()).await?;
                }
                if paired.connected {
                    return Ok(());
                }
            } else if action == Action::Reconnect {
                invoke("Disconnect").await?;
            }
            if let Err(e) = invoke("Connect").await {
                // A peripheral can initiate its own connection while we are connecting.
                if !snapshot(bus)
                    .await
                    .is_ok_and(|s| s.device(path).is_some_and(|d| d.connected && d.paired))
                {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

// Discovery is reference counted per bus client. Release only sessions we
// acquired, including a start that completes after the page was hidden.
pub struct Discovery(gio::DBusConnection, String);
impl Discovery {
    pub async fn start(bus: &gio::DBusConnection, path: &str) -> Result<Self, String> {
        call(bus, path, ADAPTER, "StartDiscovery", None).await?;
        Ok(Self(bus.clone(), path.to_string()))
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.0.call(
            Some(BLUEZ),
            &self.1,
            ADAPTER,
            "StopDiscovery",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            5000,
            gio::Cancellable::NONE,
            |result| {
                if let Err(e) = result {
                    eprintln!("Could not stop Bluetooth scan: {e}");
                }
            },
        );
    }
}

// Coalesce device/adapter signals and serialize refreshes. Do not query
// GetManagedObjects for every advertisement, RSSI or GATT value change.
pub struct Watch {
    pub bus: gio::DBusConnection,
    subscriptions: Vec<gio::SignalSubscriptionId>,
    monitor: Option<gio::FileMonitor>,
    running: Cell<bool>,
    dirty: Cell<bool>,
    changed: Box<dyn Fn(Result<Snapshot, String>)>,
}

impl Watch {
    pub fn new(
        bus: gio::DBusConnection,
        changed: impl Fn(Result<Snapshot, String>) + 'static,
    ) -> Rc<Self> {
        let monitor = gio::File::for_path("/dev/input")
            .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            .ok();
        let watch = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let mut subscriptions = Vec::new();
            for (sender, interface, signal, arg) in [
                (BLUEZ, OBJECTS, "InterfacesAdded", None),
                (BLUEZ, OBJECTS, "InterfacesRemoved", None),
                (BLUEZ, PROPS, "PropertiesChanged", None),
                (
                    "org.freedesktop.DBus",
                    "org.freedesktop.DBus",
                    "NameOwnerChanged",
                    Some(BLUEZ),
                ),
            ] {
                let weak = weak.clone();
                subscriptions.push(bus.signal_subscribe(
                    Some(sender),
                    Some(interface),
                    Some(signal),
                    None,
                    arg,
                    gio::DBusSignalFlags::NONE,
                    move |_, _, _, _, _, params| {
                        if signal == "PropertiesChanged" {
                            let iface = params.child_value(0);
                            if !matches!(iface.str(), Some(ADAPTER | DEVICE | BATTERY)) {
                                return;
                            }
                            if params.child_value(2).n_children() == 0
                                && !params.child_value(1).iter().any(|entry| {
                                    matches!(
                                        entry.child_value(0).str(),
                                        Some(
                                            "Alias"
                                                | "Name"
                                                | "Address"
                                                | "Powered"
                                                | "Discoverable"
                                                | "Discovering"
                                                | "Connected"
                                                | "Paired"
                                                | "Bonded"
                                                | "Trusted"
                                                | "Blocked"
                                                | "Appearance"
                                                | "Class"
                                                | "Icon"
                                                | "Percentage"
                                                | "ServicesResolved"
                                        )
                                    )
                                })
                            {
                                return;
                            }
                        }
                        if let Some(w) = weak.upgrade() {
                            w.refresh();
                        }
                    },
                ));
            }
            if let Some(m) = &monitor {
                let weak = weak.clone();
                m.connect_changed(move |_, _, _, _| {
                    if let Some(w) = weak.upgrade() {
                        w.refresh();
                    }
                });
            }
            Self {
                bus,
                subscriptions,
                monitor,
                running: Cell::new(false),
                dirty: Cell::new(false),
                changed: Box::new(changed),
            }
        });
        watch.refresh();
        watch
    }

    pub fn refresh(self: &Rc<Self>) {
        if self.running.replace(true) {
            self.dirty.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        let bus = self.bus.clone();
        glib::MainContext::default().spawn_local(async move {
            glib::timeout_future(Duration::from_millis(125)).await;
            let Some(w) = weak.upgrade() else { return };
            w.dirty.set(false);
            drop(w);
            let state = snapshot(&bus).await;
            if let Some(w) = weak.upgrade() {
                (w.changed)(state);
                w.running.set(false);
                if w.dirty.get() {
                    w.refresh();
                }
            }
        });
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for id in self.subscriptions.drain(..) {
            self.bus.signal_unsubscribe(id);
        }
        if let Some(m) = &self.monitor {
            m.cancel();
        }
    }
}

pub fn run(applet: bool, json: bool) -> ExitCode {
    if applet {
        return tray::run();
    }
    match glib::MainContext::default().block_on(async { snapshot(&system_bus().await?).await }) {
        Ok(state) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&state).unwrap());
            } else if state.adapters.is_empty() {
                println!("No Bluetooth adapter found.");
            } else {
                for a in state.adapters {
                    println!(
                        "{} ({}) · {}",
                        a.name,
                        a.address,
                        if a.powered { "On" } else { "Off" }
                    );
                    for d in state.devices.iter().filter(|d| d.adapter == a.path) {
                        println!("  {} · {}", d.name, d.description());
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Bluetooth unavailable. {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;

//! Exercise the real transport without touching the workstation's system bus.
use super::*;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

struct TestBus(Child);
impl Drop for TestBus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const RADIO: &str = "/org/bluez/hci0";
const PAD: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";

fn managed(paired: bool, connected: bool) -> Variant {
    let objects = Objects::from([
        (
            ObjectPath::try_from(RADIO).unwrap(),
            HashMap::from([(
                ADAPTER.to_string(),
                Properties::from([("Powered".into(), true.to_variant())]),
            )]),
        ),
        (
            ObjectPath::try_from(PAD).unwrap(),
            HashMap::from([
                (
                    DEVICE.to_string(),
                    Properties::from([
                        (
                            "Adapter".into(),
                            ObjectPath::try_from(RADIO).unwrap().to_variant(),
                        ),
                        ("Address".into(), "AA:BB:CC:DD:EE:FF".to_variant()),
                        ("Appearance".into(), 0x03c4u16.to_variant()),
                        ("Connected".into(), connected.to_variant()),
                        ("Paired".into(), paired.to_variant()),
                        ("Bonded".into(), paired.to_variant()),
                    ]),
                ),
                (
                    BATTERY.to_string(),
                    Properties::from([("Percentage".into(), 63u8.to_variant())]),
                ),
            ]),
        ),
    ]);
    (objects,).to_variant()
}

#[test]
fn pairing_and_reconnection_on_private_bus() {
    let mut daemon = TestBus(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    BufReader::new(daemon.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let connect = || {
        gio::DBusConnection::for_address_sync(
            address.trim(),
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        )
        .unwrap()
    };

    glib::MainContext::new().block_on(exercise(connect(), connect()));
}

async fn exercise(server: gio::DBusConnection, client: gio::DBusConnection) {
    server
        .call_future(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            Some(&(BLUEZ, 4u32).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            3000,
        )
        .await
        .unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let current = Arc::new(Mutex::new(managed(false, true)));
    for (path, iface, methods) in [
        (
            "/",
            OBJECTS,
            r#"<method name="GetManagedObjects"><arg type="a{oa{sa{sv}}}" direction="out"/></method>"#,
        ),
        (
            PAD,
            DEVICE,
            r#"<method name="Pair"/><method name="Connect"/><method name="Disconnect"/>"#,
        ),
        (
            PAD,
            PROPS,
            r#"<method name="Set"><arg type="s"/><arg type="s"/><arg type="v"/></method>"#,
        ),
        (
            RADIO,
            ADAPTER,
            r#"<method name="RemoveDevice"><arg type="o"/></method><method name="StartDiscovery"/><method name="StopDiscovery"/>"#,
        ),
    ] {
        let xml = format!(r#"<node><interface name="{iface}">{methods}</interface></node>"#);
        let info = gio::DBusNodeInfo::for_xml(&xml)
            .unwrap()
            .lookup_interface(iface)
            .unwrap();
        let calls = calls.clone();
        let current = current.clone();
        server
            .register_object(
                path,
                &info,
                move |_, _, _, _, method, args, reply| {
                    if method == "GetManagedObjects" {
                        reply.return_value(Some(&current.lock().unwrap()));
                    } else {
                        calls.lock().unwrap().push((method.to_owned(), args));
                        reply.return_value(None);
                    }
                },
                |_, _, _, _, _| ().to_variant(),
                |_, _, _, _, _, _| false,
            )
            .unwrap();
    }
    let take = || std::mem::take(&mut *calls.lock().unwrap());
    let state = snapshot(&client).await.unwrap();
    let d = &state.devices[0];
    assert_eq!(d.adapter, RADIO);
    assert!(d.connected && d.gamepad && !d.ready());
    assert_eq!(d.battery, Some(63));
    // Even a successful method reply cannot substitute for Paired=true.
    assert!(act(&client, d, d.primary()).await.is_err());
    assert_eq!(take(), [("Pair".into(), ().to_variant())]);
    *current.lock().unwrap() = managed(true, false);
    act(&client, d, d.primary()).await.unwrap();
    assert_eq!(
        take(),
        [
            ("Pair".into(), ().to_variant()),
            (
                "Set".into(),
                (DEVICE, "Trusted", true.to_variant()).to_variant()
            ),
            ("Connect".into(), ().to_variant()),
        ]
    );
    *current.lock().unwrap() = managed(true, true);
    act(&client, d, Action::Pair).await.unwrap();
    assert_eq!(
        take(),
        [
            ("Pair".into(), ().to_variant()),
            (
                "Set".into(),
                (DEVICE, "Trusted", true.to_variant()).to_variant()
            ),
        ]
    );
    let state = snapshot(&client).await.unwrap();
    let d = &state.devices[0];
    act(&client, d, d.primary()).await.unwrap();
    assert_eq!(
        take(),
        [
            ("Disconnect".into(), ().to_variant()),
            ("Connect".into(), ().to_variant())
        ]
    );
    let scan = Discovery::start(&client, RADIO).await.unwrap();
    drop(scan);
    act(&client, d, Action::Forget).await.unwrap();
    assert_eq!(
        take(),
        [
            ("StartDiscovery".into(), ().to_variant()),
            ("StopDiscovery".into(), ().to_variant()),
            (
                "RemoveDevice".into(),
                (ObjectPath::try_from(PAD).unwrap(),).to_variant()
            ),
        ]
    );
}

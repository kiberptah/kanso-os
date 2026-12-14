//! BlueZ Agent1. Only the current owner of org.bluez can open or cancel a
//! prompt. The system bus delivers method calls on GTK's main context.
use super::{tray::notify, BLUEZ};
use glib::{variant::ObjectPath, Variant};
use gtk::{gio, glib, prelude::*, Dialog, Label, ResponseType};
use kanso_settings_core::bluetooth::{passkey, Snapshot};
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

const PATH: &str = "/org/kansoos/Bluetooth/Agent";
const INTERFACE: &str = "org.bluez.Agent1";
const XML: &str = r#"<node>
<interface name="org.bluez.Agent1">
    <method name="Release"/>
    <method name="Cancel"/>
    <method name="RequestPinCode"><arg type="o"/><arg type="s" direction="out"/></method>
    <method name="DisplayPinCode"><arg type="o"/><arg type="s"/></method>
    <method name="RequestPasskey"><arg type="o"/><arg type="u" direction="out"/></method>
    <method name="DisplayPasskey"><arg type="o"/><arg type="u"/><arg type="q"/></method>
    <method name="RequestConfirmation"><arg type="o"/><arg type="u"/></method>
    <method name="RequestAuthorization"><arg type="o"/></method>
    <method name="AuthorizeService"><arg type="o"/><arg type="s"/></method>
</interface>
</node>"#;

thread_local! {
    static OWNER: RefCell<String> = const { RefCell::new(String::new()) };
    static NAMES: RefCell<HashMap<String,String>> = RefCell::default();
    static PROMPT: RefCell<Option<Prompt>> = const { RefCell::new(None) };
}

struct Prompt {
    device: String,
    dialog: Dialog,
    body: Label,
    reply: Option<gio::DBusMethodInvocation>,
}

pub fn devices(state: &Snapshot) {
    NAMES.with(|names| {
        *names.borrow_mut() = state
            .devices
            .iter()
            .map(|d| (d.path.clone(), format!("{} ({})", d.name, d.address)))
            .collect();
    });
}

fn cancel() {
    if let Some(p) = PROMPT.with(|slot| slot.take()) {
        if let Some(reply) = p.reply {
            reply.return_dbus_error("org.bluez.Error.Canceled", "Request canceled");
        }
        p.dialog.close();
    }
}

fn from_bluez(sender: &str) -> bool {
    OWNER.with(|owner| !sender.is_empty() && *owner.borrow() == sender)
}

pub fn install(bus: &gio::DBusConnection) -> Result<(), glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let iface = node.lookup_interface(INTERFACE).expect("Agent1 interface");
    bus.register_object(
        PATH,
        &iface,
        |_, sender, _, _, method, params, reply| {
            if !from_bluez(sender) {
                reply.return_dbus_error(
                    "org.freedesktop.DBus.Error.AccessDenied",
                    "Only BlueZ may use this agent",
                );
            } else if matches!(method, "Release" | "Cancel") {
                cancel();
                reply.return_value(None);
            } else {
                prompt(method, &params, reply);
            }
        },
        |_, _, _, _, _| ().to_variant(),
        |_, _, _, _, _, _| false,
    )?;
    gio::bus_watch_name_on_connection(
        bus,
        BLUEZ,
        gio::BusNameWatcherFlags::NONE,
        |bus, _, owner| {
            let owner = owner.to_string();
            OWNER.with(|cell| cell.replace(owner.clone()));
            glib::MainContext::default().spawn_local(register(bus, owner));
        },
        |_, _| {
            OWNER.with(|owner| owner.borrow_mut().clear());
            NAMES.with(|names| names.borrow_mut().clear());
            cancel();
        },
    );
    Ok(())
}

async fn register(bus: gio::DBusConnection, owner: String) {
    let path = ObjectPath::try_from(PATH).unwrap();
    for (method, args) in [
        (
            "RegisterAgent",
            (path.clone(), "KeyboardDisplay").to_variant(),
        ),
        ("RequestDefaultAgent", (path,).to_variant()),
    ] {
        if !from_bluez(&owner) {
            break;
        }
        let result = bus
            .call_future(
                Some(&owner),
                "/org/bluez",
                "org.bluez.AgentManager1",
                method,
                Some(&args),
                None,
                gio::DBusCallFlags::NONE,
                10_000,
            )
            .await;
        if let Err(e) = result {
            if from_bluez(&owner) {
                eprintln!("BlueZ {method} failed: {e}");
                notify(
                    "Bluetooth pairing unavailable",
                    "Could not register the pairing agent. Restart the Bluetooth applet.",
                );
            }
            break;
        }
    }
}

fn pairing_dialog(method: &str, display: bool) -> Dialog {
    use kanso_ui::{button, Action};

    let dialog = Dialog::new();
    dialog.set_title("Bluetooth pairing");
    kanso_ui::foundation::bind_window(&dialog);
    let cancel = button(if display { "Close" } else { "Reject" }, Action::Secondary);
    cancel.set_can_default(true);
    dialog.add_action_widget(&cancel, ResponseType::Cancel);
    if !display {
        let label = if method == "AuthorizeService" {
            "Allow"
        } else {
            "Pair"
        };
        dialog.add_action_widget(&button(label, Action::Primary), ResponseType::Accept);
    }
    dialog.set_default_response(ResponseType::Cancel);
    dialog
}

fn prompt(method: &str, params: &Variant, reply: gio::DBusMethodInvocation) {
    let device = params.child_get::<ObjectPath>(0).to_string();
    let name = NAMES
        .with(|names| names.borrow().get(&device).cloned())
        .unwrap_or_else(|| {
            device
                .rsplit("dev_")
                .next()
                .unwrap_or(&device)
                .replace('_', ":")
        });
    let display = matches!(method, "DisplayPinCode" | "DisplayPasskey");
    let question = match method {
        "RequestPinCode" => "Enter the PIN for this device.".to_string(),
        "RequestPasskey" => "Enter the numeric passkey shown on the device.".into(),
        "DisplayPinCode" => format!(
            "Type {} on the device and press Enter.",
            params.child_get::<String>(1)
        ),
        "DisplayPasskey" => format!(
            "Type {:06} on the device and press Enter.\n{} digits entered.",
            params.child_get::<u32>(1),
            params.child_get::<u16>(2).min(6)
        ),
        "RequestConfirmation" => format!(
            "Does the code {:06} match the one on the device?",
            params.child_get::<u32>(1)
        ),
        "RequestAuthorization" => "Allow this device to pair with your computer?".into(),
        "AuthorizeService" => format!(
            "Allow this device to use the Bluetooth service {}?",
            params.child_get::<String>(1)
        ),
        _ => return reply.return_dbus_error("org.bluez.Error.Rejected", "Unsupported request"),
    };
    // BlueZ repeats DisplayPasskey after each keystroke. Update in place.
    if display
        && PROMPT.with(|slot| {
            if let Some(p) = slot
                .borrow()
                .as_ref()
                .filter(|p| p.device == device && p.reply.is_none())
            {
                p.body.set_text(&question);
                true
            } else {
                false
            }
        })
    {
        reply.return_value(None);
        return;
    }
    cancel();
    let dialog = pairing_dialog(method, display);
    dialog.set_icon_name(Some("bluetooth-active"));
    dialog.set_default_width(390);
    dialog.set_resizable(false);
    let area = dialog.content_area();
    area.set_border_width(18);
    area.set_spacing(12);
    let title = Label::new(Some(&name));
    title.style_context().add_class("kanso-body-strong");
    let body = Label::new(Some(&question));
    for label in [&title, &body] {
        label.set_xalign(0.);
        label.set_line_wrap(true);
        label.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_max_width_chars(40);
        area.add(label);
    }
    let numeric = method == "RequestPasskey";
    let pin = method == "RequestPinCode";
    let entry = kanso_ui::entry();
    if numeric || pin {
        entry.set_max_length(if numeric { 6 } else { 16 });
        entry.set_placeholder_text(Some(if numeric { "Passkey" } else { "PIN" }));
        entry.set_input_purpose(if numeric {
            gtk::InputPurpose::Digits
        } else {
            gtk::InputPurpose::FreeForm
        });
        area.add(&entry);
        let weak = dialog.downgrade();
        dialog.set_response_sensitive(ResponseType::Accept, false);
        entry.connect_changed(move |e| {
            if let Some(d) = weak.upgrade() {
                let valid = if numeric {
                    passkey(&e.text()).is_some()
                } else {
                    !e.text().is_empty()
                };
                d.set_response_sensitive(ResponseType::Accept, valid);
            }
        });
    }
    let reply = if display {
        reply.return_value(None);
        None
    } else {
        Some(reply)
    };
    PROMPT.with(|slot| {
        slot.replace(Some(Prompt {
            device,
            dialog: dialog.clone(),
            body,
            reply,
        }))
    });
    dialog.connect_response(move |dialog, response| {
        let prompt = PROMPT.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|p| &p.dialog == dialog) {
                slot.take()
            } else {
                None
            }
        });
        let Some(p) = prompt else { return };
        if let Some(reply) = p.reply {
            if response != ResponseType::Accept {
                reply.return_dbus_error("org.bluez.Error.Rejected", "Pairing request rejected");
            } else if numeric {
                if let Some(n) = passkey(&entry.text()) {
                    reply.return_value(Some(&(n,).to_variant()));
                } else {
                    reply.return_dbus_error("org.bluez.Error.Rejected", "Invalid passkey");
                }
            } else if pin {
                reply.return_value(Some(&(entry.text().as_str(),).to_variant()));
            } else {
                reply.return_value(None);
            }
        }
        if response != ResponseType::DeleteEvent {
            dialog.close();
        }
    });
    let weak = dialog.downgrade();
    glib::timeout_add_local_once(Duration::from_secs(60), move || {
        if let Some(dialog) = weak.upgrade() {
            dialog.response(ResponseType::Cancel);
        }
    });
    dialog.show_all();
    dialog.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn pairing_uses_shared_actions_and_defaults_to_refusal() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        for (method, label) in [
            ("DisplayPasskey", None),
            ("AuthorizeService", Some("Allow")),
            ("RequestPinCode", Some("Pair")),
        ] {
            let dialog = pairing_dialog(method, label.is_none());
            let cancel = dialog.widget_for_response(ResponseType::Cancel).unwrap();
            assert_eq!(dialog.default_widget().as_ref(), Some(&cancel));
            assert!(cancel.style_context().has_class("ku-secondary"));
            let accept = dialog.widget_for_response(ResponseType::Accept);
            assert_eq!(accept.is_some(), label.is_some());
            if let Some(accept) = accept {
                assert!(accept.style_context().has_class("ku-primary"));
                assert_eq!(
                    accept.downcast::<gtk::Button>().unwrap().label().as_deref(),
                    label
                );
            }
            dialog.close();
        }
    }

    #[test]
    fn only_a_live_bluez_owner_can_prompt() {
        let xml = gio::DBusNodeInfo::for_xml(XML).unwrap();
        assert!(xml.lookup_interface(INTERFACE).is_some());
        assert!(!from_bluez(""));
        OWNER.with(|owner| owner.replace(":1.2".into()));
        assert!(from_bluez(":1.2"));
        assert!(!from_bluez(":1.3"));
        OWNER.with(|owner| owner.borrow_mut().clear());
        assert!(!from_bluez(":1.2"));
    }
}

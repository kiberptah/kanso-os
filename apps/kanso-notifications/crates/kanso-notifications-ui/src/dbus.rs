//! Native GIO `GDBus` server implementing `org.freedesktop.Notifications` v1.2
//! (including `ActivationToken` and `NotificationReplied` for inline replies).

use gtk::gio::{
    self, BusNameOwnerFlags, BusType, DBusConnection, DBusNodeInfo, OwnerId, RegistrationId,
};
use gtk::glib::{self, ToVariant, Variant};
use kanso_notifications_core::model::{
    validate_raw_image_metadata, CloseReason, IncomingNotification, NotificationAction,
    NotificationHints, NotificationImage, RawImageData, Urgency,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

const BUS_NAME: &str = "org.freedesktop.Notifications";
const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
const INTERFACE_NAME: &str = "org.freedesktop.Notifications";

const INTROSPECTION_XML: &str = r#"
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities">
      <arg type="as" name="result" direction="out"/>
    </method>
    <method name="Notify">
      <arg type="s" name="app_name" direction="in"/>
      <arg type="u" name="replaces_id" direction="in"/>
      <arg type="s" name="app_icon" direction="in"/>
      <arg type="s" name="summary" direction="in"/>
      <arg type="s" name="body" direction="in"/>
      <arg type="as" name="actions" direction="in"/>
      <arg type="a{sv}" name="hints" direction="in"/>
      <arg type="i" name="expire_timeout" direction="in"/>
      <arg type="u" name="result" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg type="u" name="id" direction="in"/>
    </method>
    <method name="GetServerInformation">
      <arg type="s" name="name" direction="out"/>
      <arg type="s" name="vendor" direction="out"/>
      <arg type="s" name="version" direction="out"/>
      <arg type="s" name="spec_version" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg type="u" name="id"/>
      <arg type="u" name="reason"/>
    </signal>
    <signal name="ActionInvoked">
      <arg type="u" name="id"/>
      <arg type="s" name="action_key"/>
    </signal>
    <signal name="ActivationToken">
      <arg type="u" name="id"/>
      <arg type="s" name="activation_token"/>
    </signal>
    <signal name="NotificationReplied">
      <arg type="u" name="id"/>
      <arg type="s" name="text"/>
    </signal>
  </interface>
</node>
"#;

pub const SERVER_CAPABILITIES: &[&str] = &[
    "actions",
    "action-icons",
    "body",
    "body-hyperlinks",
    "body-markup",
    "icon-static",
    "persistence",
    "inline-reply",
];

struct BusHandlers {
    on_notify: Rc<dyn Fn(IncomingNotification) -> u32>,
    on_close: Rc<dyn Fn(u32)>,
    is_live: Rc<dyn Fn(u32) -> bool>,
}

thread_local! {
    static BUS_HANDLERS: RefCell<Option<BusHandlers>> = const { RefCell::new(None) };
}

pub struct NotificationBus {
    conn: Arc<Mutex<Option<DBusConnection>>>,
    senders: Arc<Mutex<HashMap<u32, String>>>,
    _owner_id: OwnerId,
    _reg_id: Arc<Mutex<Option<RegistrationId>>>,
}

impl NotificationBus {
    pub fn start<FNotify, FClose, FLive>(
        on_notify: FNotify,
        on_close: FClose,
        is_live: FLive,
    ) -> Self
    where
        FNotify: Fn(IncomingNotification) -> u32 + 'static,
        FClose: Fn(u32) + 'static,
        FLive: Fn(u32) -> bool + 'static,
    {
        BUS_HANDLERS.with(|slot| {
            *slot.borrow_mut() = Some(BusHandlers {
                on_notify: Rc::new(on_notify),
                on_close: Rc::new(on_close),
                is_live: Rc::new(is_live),
            });
        });

        let conn_slot: Arc<Mutex<Option<DBusConnection>>> = Arc::new(Mutex::new(None));
        let senders_slot: Arc<Mutex<HashMap<u32, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let reg_slot: Arc<Mutex<Option<RegistrationId>>> = Arc::new(Mutex::new(None));

        let conn_for_acquired = conn_slot.clone();
        let senders_for_acquired = senders_slot.clone();
        let reg_for_acquired = reg_slot.clone();

        let owner_id = gio::bus_own_name(
            BusType::Session,
            BUS_NAME,
            BusNameOwnerFlags::ALLOW_REPLACEMENT | BusNameOwnerFlags::REPLACE,
            move |connection, _name| {
                if let Ok(mut guard) = conn_for_acquired.lock() {
                    *guard = Some(connection.clone());
                }

                // Only register once per acquired bus connection.
                if reg_for_acquired.lock().is_ok_and(|g| g.is_some()) {
                    return;
                }

                let node_info = match DBusNodeInfo::for_xml(INTROSPECTION_XML) {
                    Ok(info) => info,
                    Err(err) => {
                        eprintln!("[ERROR] kanso-notifications D-Bus XML parse failed: {err}");
                        return;
                    }
                };
                let Some(iface_info) = node_info.lookup_interface(INTERFACE_NAME) else {
                    eprintln!("[ERROR] kanso-notifications missing interface info");
                    return;
                };

                let senders_for_notify = senders_for_acquired.clone();
                let reg = connection.register_object(
                    OBJECT_PATH,
                    &iface_info,
                    move |_conn, sender, _path, _iface, method, params, invocation| match method {
                        "GetCapabilities" => {
                            let caps: Vec<&str> = SERVER_CAPABILITIES.to_vec();
                            invocation.return_value(Some(&(caps,).to_variant()));
                        }
                        "GetServerInformation" => {
                            invocation.return_value(Some(
                                &(
                                    "kanso-notifications",
                                    "Kanso OS",
                                    env!("CARGO_PKG_VERSION"),
                                    "1.2",
                                )
                                    .to_variant(),
                            ));
                        }
                        "Notify" => {
                            let id = if let Some(incoming) = parse_notify_params(&params) {
                                BUS_HANDLERS.with(|slot| {
                                    let cb = slot.borrow().as_ref().map(|h| h.on_notify.clone());
                                    cb.map_or(0, |f| f(incoming))
                                })
                            } else {
                                0
                            };
                            if id > 0 {
                                // A notification may already have been closed inside
                                // `on_notify` (e.g. transient during Do Not Disturb), in which
                                // case `NotificationClosed` already ran; don't leak its sender.
                                let live = BUS_HANDLERS.with(|slot| {
                                    let cb = slot.borrow().as_ref().map(|h| h.is_live.clone());
                                    cb.is_none_or(|f| f(id))
                                });
                                if let Ok(mut map) = senders_for_notify.lock() {
                                    record_notify_sender(&mut map, id, sender, live);
                                }
                            }
                            invocation.return_value(Some(&(id,).to_variant()));
                        }
                        "CloseNotification" => {
                            if let Some(id) = params.child_value(0).get::<u32>() {
                                BUS_HANDLERS.with(|slot| {
                                    let cb = slot.borrow().as_ref().map(|h| h.on_close.clone());
                                    if let Some(f) = cb {
                                        f(id);
                                    }
                                });
                            }
                            invocation.return_value(None);
                        }
                        _ => {
                            invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.UnknownMethod",
                                &format!("Unknown method: {method}"),
                            );
                        }
                    },
                    |_conn, _sender, _path, _iface, _prop| "".to_variant(),
                    |_conn, _sender, _path, _iface, _prop, _val| false,
                );

                match reg {
                    Ok(id) => {
                        if let Ok(mut guard) = reg_for_acquired.lock() {
                            *guard = Some(id);
                        }
                    }
                    Err(err) => {
                        eprintln!("[ERROR] kanso-notifications register_object failed: {err}");
                    }
                }
            },
            |_conn, _name| {},
            |_conn, name| {
                eprintln!("[WARN] kanso-notifications lost D-Bus name ownership: {name}");
            },
        );

        Self {
            conn: conn_slot,
            senders: senders_slot,
            _owner_id: owner_id,
            _reg_id: reg_slot,
        }
    }

    fn sender_for(&self, id: u32) -> Option<String> {
        self.senders.lock().ok()?.get(&id).cloned()
    }

    pub fn emit_closed(&self, id: u32, reason: CloseReason) {
        if let Ok(guard) = self.conn.lock() {
            if let Some(ref conn) = *guard {
                let _ = conn.emit_signal(
                    None,
                    OBJECT_PATH,
                    INTERFACE_NAME,
                    "NotificationClosed",
                    Some(&(id, reason.as_u32()).to_variant()),
                );
            }
        }
        if let Ok(mut map) = self.senders.lock() {
            map.remove(&id);
        }
    }

    pub fn emit_activation_token(&self, id: u32, token: &str) {
        if token.is_empty() {
            return;
        }
        let Some(sender) = self.sender_for(id) else {
            return;
        };
        let Ok(guard) = self.conn.lock() else {
            return;
        };
        let Some(ref conn) = *guard else {
            return;
        };
        let _ = conn.emit_signal(
            Some(sender.as_str()),
            OBJECT_PATH,
            INTERFACE_NAME,
            "ActivationToken",
            Some(&(id, token).to_variant()),
        );
    }

    pub fn emit_action_invoked(&self, id: u32, action_key: &str) {
        let Ok(guard) = self.conn.lock() else {
            return;
        };
        let Some(ref conn) = *guard else {
            return;
        };
        let _ = conn.emit_signal(
            None,
            OBJECT_PATH,
            INTERFACE_NAME,
            "ActionInvoked",
            Some(&(id, action_key).to_variant()),
        );
    }

    pub fn emit_replied(&self, id: u32, text: &str) {
        let Some(sender) = self.sender_for(id) else {
            return;
        };
        let Ok(guard) = self.conn.lock() else {
            return;
        };
        let Some(ref conn) = *guard else {
            return;
        };
        let _ = conn.emit_signal(
            Some(sender.as_str()),
            OBJECT_PATH,
            INTERFACE_NAME,
            "NotificationReplied",
            Some(&(id, text).to_variant()),
        );
    }
}

/// Records (or forgets) the D-Bus unique name that owns notification `id`.
///
/// Only ids that are still live are recorded, so a notification closed during `Notify`
/// (whose `NotificationClosed` already removed the entry) cannot leave a stale sender.
fn record_notify_sender(map: &mut HashMap<u32, String>, id: u32, sender: &str, live: bool) {
    let s = sender.trim();
    if live && !s.is_empty() {
        map.insert(id, s.to_string());
    } else {
        map.remove(&id);
    }
}

fn unbox_variant(v: &Variant) -> Variant {
    if v.is_type(glib::VariantTy::VARIANT) {
        if let Some(inner) = v.get::<Variant>() {
            return inner;
        }
    }
    v.clone()
}

fn variant_as_bool(v: &Variant) -> Option<bool> {
    if let Some(b) = v.get::<bool>() {
        return Some(b);
    }
    if let Some(n) = v.get::<i32>() {
        return Some(n != 0);
    }
    if let Some(n) = v.get::<u8>() {
        return Some(n != 0);
    }
    if let Some(n) = v.get::<u32>() {
        return Some(n != 0);
    }
    None
}

fn variant_as_i32(v: &Variant) -> Option<i32> {
    if let Some(n) = v.get::<i32>() {
        return Some(n);
    }
    if let Some(n) = v.get::<u32>() {
        return i32::try_from(n).ok();
    }
    if let Some(n) = v.get::<i64>() {
        return i32::try_from(n).ok();
    }
    if let Some(n) = v.get::<u8>() {
        return Some(i32::from(n));
    }
    if let Some(n) = v.get::<f64>() {
        return Some(n.round() as i32);
    }
    None
}

fn parse_raw_image(v: &Variant) -> Option<RawImageData> {
    if v.n_children() < 7 {
        return None;
    }
    let width = v.child_value(0).get::<i32>()?;
    let height = v.child_value(1).get::<i32>()?;
    let rowstride = v.child_value(2).get::<i32>()?;
    let has_alpha = v.child_value(3).get::<bool>()?;
    let bits_per_sample = v.child_value(4).get::<i32>()?;
    let channels = v.child_value(5).get::<i32>()?;

    let bytes_var = v.child_value(6);
    let raw_bytes = bytes_var.data_as_bytes();
    let slice = raw_bytes.as_ref();
    let min_len = validate_raw_image_metadata(
        width,
        height,
        rowstride,
        has_alpha,
        bits_per_sample,
        channels,
        slice.len(),
    )?;
    let data = slice[..min_len].to_vec();
    Some(RawImageData {
        width,
        height,
        rowstride,
        has_alpha,
        bits_per_sample,
        channels,
        data,
    })
}

fn parse_image_path_or_name(raw: &str) -> Option<NotificationImage> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(stripped) = trimmed.strip_prefix("file://") {
        let decoded = glib::filename_from_uri(trimmed)
            .ok()
            .map(|(p, _)| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| stripped.to_string());
        return Some(NotificationImage::FilePath(decoded));
    }
    if trimmed.starts_with('/') {
        return Some(NotificationImage::FilePath(trimmed.to_string()));
    }
    Some(NotificationImage::IconName(trimmed.to_string()))
}

fn parse_notify_params(params: &Variant) -> Option<IncomingNotification> {
    if params.n_children() < 8 {
        return None;
    }

    let app_name = params.child_value(0).str().unwrap_or("").to_string();
    let replaces_id = params.child_value(1).get::<u32>().unwrap_or(0);
    let app_icon = params.child_value(2).str().unwrap_or("").to_string();
    let summary = params.child_value(3).str().unwrap_or("").to_string();
    let body = params.child_value(4).str().unwrap_or("").to_string();

    // Parse actions array (`[key0, label0, key1, label1, ...]`)
    let actions_var = params.child_value(5);
    let n_act = actions_var.n_children();
    let mut actions = Vec::with_capacity(n_act / 2);
    let mut idx = 0;
    while idx + 1 < n_act {
        let key = actions_var.child_value(idx).str().unwrap_or("").to_string();
        let label = actions_var
            .child_value(idx + 1)
            .str()
            .unwrap_or("")
            .to_string();
        if !key.is_empty() {
            actions.push(NotificationAction { key, label });
        }
        idx += 2;
    }

    // Parse hints dict (`a{sv}`) with exact freedesktop image precedence:
    // image-data > image-path > app_icon > icon_data
    let hints_var = params.child_value(6);
    let mut hints = NotificationHints::default();
    let mut image_data_primary: Option<RawImageData> = None;
    let mut image_data_legacy: Option<RawImageData> = None;
    let mut image_path_hint: Option<NotificationImage> = None;

    for i in 0..hints_var.n_children() {
        let entry = hints_var.child_value(i);
        if entry.n_children() < 2 {
            continue;
        }
        let Some(key) = entry.child_value(0).str().map(str::to_owned) else {
            continue;
        };
        let val = unbox_variant(&entry.child_value(1));

        match key.as_str() {
            "urgency" => {
                if let Some(u) = variant_as_i32(&val) {
                    hints.urgency = Urgency::from_u8(u.clamp(0, 2) as u8);
                }
            }
            "desktop-entry" => {
                if let Some(s) = val.str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        hints.desktop_entry = Some(t.to_string());
                    }
                }
            }
            "category" => {
                if let Some(s) = val.str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        hints.category = Some(t.to_string());
                    }
                }
            }
            "transient" => {
                if let Some(b) = variant_as_bool(&val) {
                    hints.transient = b;
                }
            }
            "resident" => {
                if let Some(b) = variant_as_bool(&val) {
                    hints.resident = b;
                }
            }
            "action-icons" => {
                if let Some(b) = variant_as_bool(&val) {
                    hints.action_icons = b;
                }
            }
            "value" => {
                if let Some(v) = variant_as_i32(&val) {
                    hints.value = Some(v.clamp(0, 100));
                }
            }
            "synchronous" | "x-canonical-private-synchronous" | "x-dunst-stack-tag" => {
                if let Some(s) = val.str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        hints.synchronous = Some(t.to_string());
                    }
                }
            }
            "x-kde-reply-placeholder-text" | "inline-reply-placeholder" => {
                if let Some(s) = val.str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        hints.inline_reply_placeholder = Some(t.to_string());
                    }
                }
            }
            "image-data" | "image_data" => {
                if image_data_primary.is_none() {
                    image_data_primary = parse_raw_image(&val);
                }
            }
            "icon_data" => {
                if image_data_legacy.is_none() {
                    image_data_legacy = parse_raw_image(&val);
                }
            }
            "image-path" | "image_path" => {
                if let Some(s) = val.str() {
                    image_path_hint = parse_image_path_or_name(s);
                }
            }
            _ => {}
        }
    }

    hints.image = if let Some(raw) = image_data_primary {
        Some(NotificationImage::Raw(raw))
    } else if let Some(path_img) = image_path_hint {
        Some(path_img)
    } else {
        image_data_legacy.map(NotificationImage::Raw)
    };

    let expire_timeout_ms = params.child_value(7).get::<i32>().unwrap_or(-1);

    Some(IncomingNotification {
        app_name,
        resolved_app_name: None,
        resolved_app_icon: None,
        replaces_id,
        app_icon,
        summary,
        body,
        actions,
        hints,
        expire_timeout_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_sender_only_for_live_notifications() {
        let mut map = HashMap::new();
        record_notify_sender(&mut map, 7, " :1.42 ", true);
        assert_eq!(map.get(&7).map(String::as_str), Some(":1.42"));

        // Closed inside `Notify` (transient during DND): no stale entry is left behind.
        record_notify_sender(&mut map, 8, ":1.43", false);
        assert!(!map.contains_key(&8));

        // A replacement that is no longer live drops the previous owner.
        record_notify_sender(&mut map, 7, ":1.42", false);
        assert!(!map.contains_key(&7));

        // Empty senders never get recorded.
        record_notify_sender(&mut map, 9, "  ", true);
        assert!(map.is_empty());
    }
}

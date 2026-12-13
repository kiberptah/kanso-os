//! BlueZ device policy, independent of GTK and D-Bus.
use serde::Serialize;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Adapter {
    pub path: String,
    pub name: String,
    pub address: String,
    pub powered: bool,
    pub discoverable: bool,
    pub discovering: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Device {
    pub path: String,
    pub adapter: String,
    pub name: String,
    pub address: String,
    pub paired: bool,
    pub bonded: Option<bool>,
    pub connected: bool,
    pub trusted: bool,
    pub blocked: bool,
    pub battery: Option<u8>,
    pub gamepad: bool,
    pub input: Option<Input>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub adapters: Vec<Adapter>,
    pub devices: Vec<Device>,
}

impl Snapshot {
    pub fn device(&self, path: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.path == path)
    }

    pub fn sort(&mut self) {
        self.adapters.sort_by(|a, b| a.path.cmp(&b.path));
        self.devices.sort_by_cached_key(|d| {
            (
                !d.connected,
                !d.saved(),
                d.name.to_lowercase(),
                d.path.clone(),
            )
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Input {
    Unidentified,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pair,
    Connect,
    Disconnect,
    Reconnect,
    Trust(bool),
    Block(bool),
    Forget,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pair => "Pair & connect",
            Self::Connect => "Connect",
            Self::Disconnect => "Disconnect",
            Self::Reconnect => "Reconnect",
            Self::Trust(true) => "Trust",
            Self::Trust(false) => "Untrust",
            Self::Block(false) => "Unblock",
            Self::Block(true) => "Block",
            Self::Forget => "Forget",
        }
    }
}

impl Device {
    pub fn saved(&self) -> bool {
        self.paired || self.bonded == Some(true) || self.trusted || self.blocked
    }

    pub fn ready(&self) -> bool {
        self.connected
            && self.paired
            && !self.blocked
            && (!self.gamepad || self.input == Some(Input::Ready))
    }

    pub fn primary(&self) -> Action {
        if self.blocked {
            Action::Block(false)
        } else if !self.paired {
            // Device1.Connect can succeed before a controller has exchanged keys.
            Action::Pair
        } else if !self.connected {
            Action::Connect
        } else if self.gamepad && !self.ready() {
            Action::Reconnect
        } else {
            Action::Disconnect
        }
    }

    pub fn status(&self) -> &'static str {
        if self.blocked {
            "Blocked"
        } else if !self.paired && self.connected {
            "Connected without pairing"
        } else if !self.paired {
            "Not paired"
        } else if !self.connected {
            "Paired"
        } else if self.gamepad {
            match self.input {
                None => "Waiting for gamepad input",
                Some(Input::Unidentified) => "Gamepad unidentified · try reconnecting",
                Some(Input::Ready) => "Ready to play",
            }
        } else {
            "Connected"
        }
    }

    pub fn description(&self) -> String {
        let mut parts = vec![self.status().to_string()];
        if self.paired && self.bonded == Some(false) {
            parts.push("Pairing not saved".into());
        }
        if self.trusted {
            parts.push("Trusted".into());
        }
        if let Some(level) = self.battery.filter(|_| self.connected) {
            parts.push(format!("{level}% battery"));
        }
        if self.name != self.address {
            parts.push(self.address.clone());
        }
        parts.join(" · ")
    }
}

pub fn is_gamepad(icon: &str, appearance: u16, class: u32, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    icon == "input-gaming"
        || matches!(appearance, 0x03c3 | 0x03c4)
        || matches!(class & 0x1ffc, 0x0504 | 0x0508)
        || lower.contains("gamepad")
        || (lower.contains("xbox") && lower.contains("controller"))
}

// Match the Bluetooth identity and game controls, never an unrelated joystick
// (or a keyboard interface belonging to the same composite device).
pub fn gamepad_input(root: &Path, address: &str) -> Option<Input> {
    if address.is_empty() {
        return None;
    }
    let mut found = None;
    for entry in fs::read_dir(root).ok()?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("event") {
            continue;
        }
        let base = entry.path().join("device");
        let read = |key| fs::read_to_string(base.join(key)).unwrap_or_default();
        if !read("uniq").trim().eq_ignore_ascii_case(address) || read("id/bustype").trim() != "0005"
        {
            continue;
        }
        // Linux sysfs prints native-word bitmaps, most significant word first.
        let has_bit = |bits: &str, bit: usize| {
            let width = usize::BITS as usize;
            bits.split_whitespace()
                .rev()
                .nth(bit / width)
                .and_then(|s| usize::from_str_radix(s, 16).ok())
                .is_some_and(|word| word & (1 << (bit % width)) != 0)
        };
        let keys = read("capabilities/key");
        let axes = read("capabilities/abs");
        if !has_bit(&axes, 0)
            || !has_bit(&axes, 1)
            || !(0x120..0x140).any(|bit| has_bit(&keys, bit))
        {
            continue;
        }
        if ["id/vendor", "id/product"]
            .iter()
            .all(|key| u16::from_str_radix(read(key).trim(), 16).is_ok_and(|id| id != 0))
        {
            return Some(Input::Ready);
        }
        found = Some(Input::Unidentified);
    }
    found
}

pub fn passkey(text: &str) -> Option<u32> {
    (text.len() <= 6 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xbox_link_is_not_a_completed_pairing_or_a_working_gamepad() {
        let mut d = Device {
            connected: true,
            gamepad: true,
            ..Default::default()
        };
        assert_eq!(d.primary(), Action::Pair);
        assert!(!d.ready());
        d.paired = true;
        assert_eq!(d.primary(), Action::Reconnect);
        d.input = Some(Input::Unidentified);
        assert!(!d.ready());
        assert_eq!(d.primary(), Action::Reconnect);
        d.input = Some(Input::Ready);
        assert!(d.ready());
        assert_eq!(d.primary(), Action::Disconnect);
        d.connected = false;
        assert_eq!(d.primary(), Action::Connect);
        assert!(!d.ready());
        d.blocked = true;
        assert_eq!(d.primary(), Action::Block(false));
    }

    #[test]
    fn audio_does_not_require_input_and_trust_is_not_pairing() {
        let mut d = Device {
            trusted: true,
            connected: true,
            ..Default::default()
        };
        assert_eq!(d.primary(), Action::Pair);
        d.paired = true;
        assert!(d.ready());
        assert!(is_gamepad("", 0x3c4, 0, ""));
        assert!(is_gamepad("", 0, 0x2508, ""));
        assert!(!is_gamepad("audio-headset", 0, 0, "Xbox headphones"));
    }

    #[test]
    fn matches_bluetooth_address_axes_buttons_and_identity() {
        let dir = tempfile::tempdir().unwrap();
        let event = dir.path().join("event22/device");
        fs::create_dir_all(event.join("capabilities")).unwrap();
        fs::create_dir_all(event.join("id")).unwrap();
        let write = |path: &str, value| fs::write(event.join(path), value).unwrap();
        write("uniq", "aa:bb\n");
        write("id/bustype", "0005");
        write("capabilities/abs", "30627");
        write("capabilities/key", "1 0");
        let detect = || gamepad_input(dir.path(), "AA:BB");
        assert_eq!(detect(), None);
        write("capabilities/key", "7fff000000000000 0 8000000000 0 0");
        write("id/vendor", "0000");
        write("id/product", "0000");
        assert_eq!(detect(), Some(Input::Unidentified));
        write("id/vendor", "045e");
        write("id/product", "0b13");
        assert_eq!(detect(), Some(Input::Ready));
        assert_eq!(gamepad_input(dir.path(), "aa:cc"), None);
        write("id/bustype", "0003");
        assert_eq!(detect(), None);
    }

    #[test]
    fn numeric_passkeys_are_bounded_and_can_have_leading_zeroes() {
        assert_eq!(passkey("000123"), Some(123));
        assert_eq!(passkey("0"), Some(0));
        for value in ["", "+1", "1234567", "12 34", "abcd"] {
            assert_eq!(passkey(value), None);
        }
    }
}

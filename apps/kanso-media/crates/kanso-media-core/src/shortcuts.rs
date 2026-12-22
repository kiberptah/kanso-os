//! One source of truth for the overlay, Settings and Wayfire Config Manager.
//! WCM may renumber command slots, so resolve each one by its paired command.
use anyhow::{bail, ensure, Context, Result};
use std::{
    env,
    ffi::CStr,
    fs,
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Copy, Clone)]
pub struct Shortcut {
    pub title: &'static str,
    id: &'static str,
    command: &'static str,
}

pub const ACTIONS: [Shortcut; 6] = [
    Shortcut {
        title: "Open or close Media",
        id: "media_overlay",
        command: "kanso-media toggle",
    },
    Shortcut {
        title: "Save replay",
        id: "media_save",
        command: "kanso-media save",
    },
    Shortcut {
        title: "Start or stop recording",
        id: "media_record",
        command: "kanso-media record",
    },
    Shortcut {
        title: "Mute or unmute microphone",
        id: "media_mic",
        command: "kanso-media mic-mute",
    },
    Shortcut {
        title: "Full screenshot",
        id: "screenshot_full",
        command: "kanso-screenshot full",
    },
    Shortcut {
        title: "Region screenshot",
        id: "screenshot_region",
        command: "kanso-screenshot region",
    },
];

pub fn path() -> PathBuf {
    env::var_os("WAYFIRE_CONFIG_FILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("XDG_CONFIG_HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| crate::home().join(".config"))
                .join("wayfire.ini")
        })
}

#[link(name = "evdev")]
extern "C" {
    fn libevdev_event_code_get_name(kind: u32, code: u32) -> *const libc::c_char;
}

/// GDK keycodes use the evdev code plus 8 regardless of the active XKB layout.
pub fn binding(hardware: u16, logo: bool, ctrl: bool, alt: bool, shift: bool) -> Result<String> {
    // libevdev returns a static NUL-terminated name or null for unknown EV_KEY codes.
    let code = unsafe { libevdev_event_code_get_name(1, u32::from(hardware.saturating_sub(8))) };
    ensure!(!code.is_null(), "Choose a different key.");
    let key = unsafe { CStr::from_ptr(code) }.to_str()?;
    ensure!(
        key.starts_with("KEY_") && key != "KEY_RESERVED",
        "Choose a keyboard key."
    );
    let function = key.strip_prefix("KEY_F").and_then(|f| f.parse::<u8>().ok());
    ensure!(
        logo || ctrl
            || alt
            || function.is_some()
            || matches!(key, "KEY_SYSRQ" | "KEY_PRINT" | "KEY_PAUSE"),
        "Add Super, Ctrl or Alt so typing stays available."
    );
    ensure!(
        !(ctrl && alt && !logo && !shift && matches!(function, Some(1..=12))),
        "This combination switches virtual consoles."
    );
    let mut mods = String::new();
    for (pressed, name) in [
        (logo, "<super> "),
        (ctrl, "<ctrl> "),
        (alt, "<alt> "),
        (shift, "<shift> "),
    ] {
        if pressed {
            mods.push_str(name);
        }
    }
    if matches!(key, "KEY_SYSRQ" | "KEY_PRINT") {
        Ok(format!("{mods}KEY_SYSRQ | {mods}KEY_PRINT"))
    } else {
        Ok(format!("{mods}{key}"))
    }
}

// Normalize modifier order and the two Print Screen scancodes both for the
// reminders and for conflict detection, including alternative activators.
fn chords(value: &str) -> Vec<String> {
    let mut result = Vec::new();
    for part in value.split('|') {
        let mut keys = Vec::new();
        let part = part.to_ascii_uppercase().replace('>', "> ");
        for name in part.split_whitespace() {
            let token = match name {
                "<SUPER>" => "Super",
                "<CTRL>" => "Ctrl",
                "<ALT>" => "Alt",
                "<SHIFT>" => "Shift",
                "KEY_PRINT" | "KEY_SYSRQ" => "Print",
                "KEY_SPACE" => "Space",
                "KEY_TAB" => "Tab",
                "DISABLED" | "NONE" => continue,
                _ => name.strip_prefix("KEY_").unwrap_or(name),
            };
            keys.push(token);
        }
        keys.sort_by_key(|k| match *k {
            "Super" => 0,
            "Ctrl" => 1,
            "Alt" => 2,
            "Shift" => 3,
            _ => 4,
        });
        let chord = keys.join("+");
        if !chord.is_empty() && !result.contains(&chord) {
            result.push(chord);
        }
    }
    result
}

struct Entry<'a> {
    section: &'a str,
    key: &'a str,
    value: String,
    span: Range<usize>,
}

fn entries(text: &str) -> Vec<Entry<'_>> {
    let mut result = Vec::new();
    let mut section = "";
    let mut lines = text.split_inclusive('\n');
    let mut offset = 0;
    while let Some(line) = lines.next() {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = name.trim();
            continue;
        }
        if trimmed.starts_with(['#', ';']) {
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        let mut current = line;
        while current.trim_end().ends_with('\\') {
            let Some(next) = lines.next() else { break };
            offset += next.len();
            current = next;
        }
        let value_start = start + key.len() + 1;
        let raw = text[value_start..offset]
            .split('#')
            .next()
            .unwrap_or_default()
            .trim_end_matches(['\r', '\n']);
        let value = raw.trim();
        let begin = value_start + raw.len() - raw.trim_start().len();
        result.push(Entry {
            section,
            key: key.trim(),
            value: value.replace("\\\r\n", " ").replace("\\\n", " "),
            span: begin..begin + value.len(),
        });
    }
    result
}

fn slot<'a>(data: &'a [Entry<'_>], action: Shortcut) -> Result<Option<&'a Entry<'a>>> {
    let mut ids = data
        .iter()
        .filter(|e| {
            e.section == "command"
                && e.value
                    .split_ascii_whitespace()
                    .eq(action.command.split_ascii_whitespace())
        })
        .filter_map(|e| e.key.strip_prefix("command_"));
    let Some(id) = ids.next() else {
        return Ok(None);
    };
    let binding = format!("binding_{id}");
    let command = format!("command_{id}");
    let mut matches = data
        .iter()
        .filter(|e| e.section == "command" && e.key == binding);
    let result = matches.next();
    ensure!(
        result.is_some()
            && matches.next().is_none()
            && ids.next().is_none()
            && data
                .iter()
                .filter(|e| e.section == "command" && e.key == command)
                .count()
                == 1,
        "Check duplicate or special bindings in Wayfire Config Manager."
    );
    Ok(result)
}

pub fn labels() -> [String; ACTIONS.len()] {
    let Ok(text) = fs::read_to_string(path()) else {
        return ACTIONS.map(|_| "Unavailable".to_owned());
    };
    let data = entries(&text);
    ACTIONS.map(|action| match slot(&data, action) {
        Ok(entry) => {
            let keys = entry.map(|e| chords(&e.value)).unwrap_or_default();
            if keys.is_empty() {
                "Unassigned".to_owned()
            } else {
                keys.join(" / ")
            }
        }
        Err(_) => "Check in WCM".to_owned(),
    })
}

fn rebind(text: &str, action: Shortcut, value: &str) -> Result<String> {
    let data = entries(text);
    let target = slot(&data, action)?;
    let keys = chords(value);
    for entry in &data {
        if target.is_some_and(|e| e.span == entry.span)
            || !entry.value.to_ascii_uppercase().contains("KEY_")
        {
            continue;
        }
        if chords(&entry.value).iter().any(|c| keys.contains(c)) {
            bail!("Already used by {} / {}.", entry.section, entry.key);
        }
    }
    let mut updated = text.to_owned();
    if let Some(entry) = target {
        updated.replace_range(entry.span.clone(), value);
    } else {
        let id = action.id;
        let reserved = [format!("command_{id}"), format!("binding_{id}")];
        ensure!(
            !data.iter().any(|e| e.section == "command"
                && (e.key == reserved[0] || e.key.ends_with(&reserved[1]))),
            "This command slot is customized. Check Wayfire Config Manager."
        );
        let mut offset = 0;
        for line in text.split_inclusive('\n') {
            offset += line.len();
            if line.trim() == "[command]" {
                updated.insert_str(
                    offset,
                    &format!(
                        "\nbinding_{id} = {value}\ncommand_{id} = {}\n",
                        action.command
                    ),
                );
                return Ok(updated);
            }
        }
        bail!("No [command] section in wayfire.ini.");
    }
    Ok(updated)
}

pub enum Change {
    Set(String),
    Clear,
    Reset,
}

pub fn apply(action: Shortcut, change: Change) -> Result<()> {
    let value = match change {
        Change::Set(value) => value,
        Change::Clear => "none".into(),
        Change::Reset => {
            let text = fs::read_to_string("/etc/skel/.config/wayfire.ini")
                .context("System shortcuts unavailable")?;
            slot(&entries(&text), action)?
                .context("Default shortcut missing")?
                .value
                .clone()
        }
    };
    ensure!(!value.contains(['\n', '\r']), "Invalid shortcut.");
    update_file(&path(), action, &value)
}

fn update_file(path: &Path, action: Shortcut, value: &str) -> Result<()> {
    let path = path.canonicalize().context("Cannot locate wayfire.ini")?;
    let before = fs::read_to_string(&path)?;
    let changed = rebind(&before, action, value)?;
    if before == changed {
        return Ok(());
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing directory")?)?;
    temp.write_all(changed.as_bytes())?;
    temp.as_file()
        .set_permissions(path.metadata()?.permissions())?;
    temp.as_file().sync_all()?;
    ensure!(
        fs::read_to_string(&path)? == before,
        "Shortcuts changed elsewhere. Try again."
    );
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_and_duplicate_command_slots_do_not_damage_other_entries() {
        let input = "[command]\ncommand_0 = kanso-media toggle\nbinding_0 = \ncommand_1 = custom\n";
        assert_eq!(
            rebind(input, ACTIONS[0], "KEY_F6").unwrap(),
            input.replace("binding_0 = ", "binding_0 = KEY_F6")
        );
        let ambiguous = format!("{input}command_0 = my-custom-command\n");
        assert!(rebind(&ambiguous, ACTIONS[0], "KEY_F6").is_err());
    }
    #[test]
    fn capture_uses_physical_keycodes_and_avoids_normal_typing() {
        assert_eq!(
            binding(42, true, false, true, false).unwrap(),
            "<super> <alt> KEY_G"
        );
        assert!(binding(42, false, false, false, true).is_err());
        assert_eq!(
            chords(&binding(107, false, true, false, false).unwrap()),
            ["Ctrl+Print"]
        );
        assert!(binding(67, false, true, true, false).is_err());
    }
    #[test]
    fn renamed_slots_and_multiple_alternatives() {
        let old = "[command]\ncommand_1 = kanso-media toggle\nbinding_1= KEY_F9 | KEY_F8  # retain\n\n[core]\nclose_top_view = <alt> KEY_F4 | \\\n <ctrl> <super> KEY_Q\n";
        let updated = rebind(old, ACTIONS[0], "<super> KEY_G").unwrap();
        assert_eq!(updated, old.replace("KEY_F9 | KEY_F8", "<super> KEY_G"));
        assert!(rebind(old, ACTIONS[0], "<super> <ctrl> KEY_Q").is_err());
        assert!(rebind(old, ACTIONS[2], "KEY_F9").is_err());
        assert!(rebind(old, ACTIONS[0], "KEY_F9").is_ok());
    }
    #[test]
    fn missing_slots_custom_commands_and_disabled_shortcuts() {
        let old = "[command]\ncommand_media_record = custom\nbinding_media_record = none\n";
        assert!(rebind(old, ACTIONS[2], "KEY_F12").is_err());
        let new = rebind(old, ACTIONS[1], "KEY_F12").unwrap();
        assert_eq!(
            slot(&entries(&new), ACTIONS[1]).unwrap().unwrap().value,
            "KEY_F12"
        );
        assert_eq!(chords("none"), Vec::<String>::new());
    }
    #[test]
    fn preserves_symlink_mode_and_other_settings_on_success_and_error() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfiles");
        let path = dir.path().join("wayfire.ini");
        let old = "[command]\nbinding_1=KEY_F8\ncommand_1=kanso-media record\n";
        fs::write(&target, old).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&target, &path).unwrap();
        assert!(update_file(&path, ACTIONS[0], "KEY_F8").is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), old);
        update_file(&path, ACTIONS[2], "KEY_F6").unwrap();
        assert!(path.is_symlink());
        assert_eq!(
            target.metadata().unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            old.replace("KEY_F8", "KEY_F6")
        );
    }
}

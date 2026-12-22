//! Tray placement is shared with sfwbar. Only the bar writes tray-order.conf.
use crate::{fs_util::write_atomic, ini, paths::KansoPaths};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::io;
use std::path::PathBuf;

pub const PREFERENCES: &str = "tray-icons.ini";
pub const ORDER: &str = "tray-order.conf";

pub fn directory(paths: &KansoPaths) -> PathBuf {
    paths.xdg_config_dir().join("sfwbar")
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Placement {
    #[default]
    Automatic,
    Show,
    Hide,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrayIcons {
    pub hide_new: bool,
    pub attention: bool,
    overrides: BTreeMap<String, Placement>,
}

impl Default for TrayIcons {
    fn default() -> Self {
        Self {
            hide_new: true,
            attention: true,
            overrides: BTreeMap::new(),
        }
    }
}

// GKeyFile keys cannot contain arbitrary SNI IDs. Use the exact UTF-8 bytes,
// including the "sni:" prefix, in lowercase hex on both sides.
fn encode(id: &str) -> String {
    let mut key = String::with_capacity(id.len() * 2);
    for byte in id.bytes() {
        write!(&mut key, "{byte:02x}").unwrap();
    }
    key
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("sni:")
        .is_some_and(|s| !s.trim().is_empty())
        && !id.contains(char::is_control)
}

fn decode(key: &str) -> Option<String> {
    if !key.len().is_multiple_of(2)
        || !key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    let bytes = (0..key.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&key[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    String::from_utf8(bytes).ok().filter(|id| valid_id(id))
}

fn read(paths: &KansoPaths, file: &str) -> io::Result<String> {
    match fs::read_to_string(directory(paths).join(file)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

impl TrayIcons {
    pub fn load(paths: &KansoPaths) -> io::Result<Self> {
        let raw = read(paths, PREFERENCES)?;
        let enabled = |key| {
            !matches!(
                ini::get_key(&raw, "tray", key).as_deref(),
                Some("false" | "0")
            )
        };
        let overrides = ini::list_section_entries(&raw, "icons")
            .into_iter()
            .filter_map(|(key, value)| {
                let placement = match value.as_str() {
                    "show" => Placement::Show,
                    "hide" => Placement::Hide,
                    _ => return None,
                };
                Some((decode(&key)?, placement))
            })
            .collect();
        Ok(Self {
            hide_new: enabled("hide-new"),
            attention: enabled("attention"),
            overrides,
        })
    }

    pub fn placement(&self, id: &str) -> Placement {
        self.overrides.get(id).copied().unwrap_or_default()
    }

    pub fn set_placement(&mut self, id: &str, placement: Placement) {
        if placement == Placement::Automatic {
            self.overrides.remove(id);
        } else if valid_id(id) {
            self.overrides.insert(id.to_owned(), placement);
        }
    }

    /// Merge the user's edits into the latest file. Preserve intervening tray
    /// drops, comments and unrelated keys when applying or undoing a change.
    pub fn apply(&self, paths: &KansoPaths, previous: &Self) -> io::Result<()> {
        if self == previous {
            return Ok(());
        }
        let mut raw = read(paths, PREFERENCES)?;
        let mut tray = BTreeMap::new();
        if previous.hide_new != self.hide_new {
            tray.insert("hide-new".into(), self.hide_new.to_string());
        }
        if previous.attention != self.attention {
            tray.insert("attention".into(), self.attention.to_string());
        }
        let mut icons = BTreeMap::new();
        for id in previous.overrides.keys() {
            if !self.overrides.contains_key(id) {
                raw = ini::remove_key(&raw, "icons", &encode(id));
            }
        }
        for (id, placement) in &self.overrides {
            if previous.placement(id) != *placement {
                let value = match placement {
                    Placement::Show => "show",
                    Placement::Hide => "hide",
                    Placement::Automatic => continue,
                };
                icons.insert(encode(id), value.into());
            }
        }
        let edits = BTreeMap::from([("tray".into(), tray), ("icons".into(), icons)]);
        write_atomic(
            &directory(paths).join(PREFERENCES),
            &ini::update_sections(&raw, &edits, false),
        )
    }

    /// One preference per app, even for several simultaneous tray instances.
    pub fn known_apps(&self, paths: &KansoPaths) -> io::Result<Vec<String>> {
        let raw = read(paths, ORDER)?;
        let mut ids = self.overrides.keys().cloned().collect::<BTreeSet<_>>();
        for id in raw.lines().map(str::trim).filter(|id| valid_id(id)) {
            let base = match id.rsplit_once('#') {
                Some((base, n)) if n.parse::<u32>().is_ok_and(|n| n > 1) && valid_id(base) => base,
                _ => id,
            };
            ids.insert(base.to_owned());
        }
        // The recording indicator must remain visible while capturing.
        ids.remove("sni:kanso-media");
        let mut apps = Vec::from_iter(ids);
        apps.sort_by_cached_key(|id| app_label(id).to_lowercase());
        Ok(apps)
    }
}

pub fn app_label(id: &str) -> &str {
    let name = id.strip_prefix("sni:").unwrap_or(id);
    match name {
        "nm-applet" => "Network",
        "kanso-bluetooth" => "Bluetooth",
        "TelegramDesktop" => "Telegram",
        "discord_status_icon_1" => "Discord",
        "blueman" => "Bluetooth (Blueman)",
        _ => name
            .rsplit_once("_status_icon_")
            .filter(|(app, n)| !app.is_empty() && n.parse::<u32>().is_ok())
            .map_or(name, |(app, _)| app),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_each_app_once_and_includes_closed_pins() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        let cfg = TrayIcons::load(&paths).unwrap();
        assert_eq!(cfg, TrayIcons::default());
        assert!(cfg.known_apps(&paths).unwrap().is_empty());
        assert!(!directory(&paths).exists());
        fs::create_dir_all(directory(&paths)).unwrap();
        let order = "# comment\nwidget:audio\nsni:kanso-media\nsni:kanso-media#2\nsni:TelegramDesktop#2\nsni:TelegramDesktop\nwidget:language\nsni:discord_status_icon_1\nsni:nm-applet\n";
        fs::write(directory(&paths).join(ORDER), order).unwrap();
        fs::write(directory(&paths).join(PREFERENCES), "[tray]\nhide-new=false\n[icons]\n736e693a537465616d=show\n736e693a00=hide\nnope=show\n").unwrap();
        let loaded = TrayIcons::load(&paths).unwrap();
        assert_eq!(loaded.placement("sni:Steam"), Placement::Show);
        assert!(!loaded.hide_new && loaded.attention);
        assert_eq!(
            loaded.known_apps(&paths).unwrap(),
            [
                "sni:discord_status_icon_1",
                "sni:nm-applet",
                "sni:Steam",
                "sni:TelegramDesktop"
            ]
        );
        assert_eq!(
            loaded
                .known_apps(&paths)
                .unwrap()
                .iter()
                .map(|id| app_label(id))
                .collect::<Vec<_>>(),
            ["Discord", "Network", "Steam", "Telegram"]
        );
        assert_eq!(read(&paths, ORDER).unwrap(), order);
    }

    #[test]
    fn automatic_removes_override_and_undo_preserves_external_choices() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        let before = TrayIcons::default();
        let mut prefs = before.clone();
        prefs.apply(&paths, &before).unwrap();
        assert!(!directory(&paths).exists());
        let id = "sni:🖥 [test]=x";
        prefs.set_placement(id, Placement::Hide);
        prefs.attention = false;
        prefs.apply(&paths, &before).unwrap();
        assert_eq!(TrayIcons::load(&paths).unwrap(), prefs);
        let file = directory(&paths).join(PREFERENCES);
        let latest = format!(
            "{}\n[other]\n# keep\ntest=1\n",
            read(&paths, PREFERENCES).unwrap()
        );
        fs::write(&file, latest).unwrap();
        let mut dragged = prefs.clone();
        dragged.set_placement("sni:Steam", Placement::Show);
        dragged.apply(&paths, &prefs).unwrap();
        before.apply(&paths, &prefs).unwrap();
        let restored = TrayIcons::load(&paths).unwrap();
        assert!(restored.attention && restored.hide_new);
        assert_eq!(restored.placement(id), Placement::Automatic);
        assert_eq!(restored.placement("sni:Steam"), Placement::Show);
        let text = fs::read_to_string(file).unwrap();
        assert!(!text.contains(&encode(id)));
        assert!(text.contains("# keep\ntest=1"));
        assert!(text.contains("736e693a537465616d=show"));
    }
}

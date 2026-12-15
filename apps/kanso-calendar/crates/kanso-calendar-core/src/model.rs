use crate::calendar::CivilDate;
use crate::paths::KansoCalendarPaths;
use crate::smart_time::{format_time_range, format_time_range_mode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailPanel {
    Plans,
    Timer,
    Zones,
}

impl RailPanel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plans => "plans",
            Self::Timer => "timer",
            Self::Zones => "zones",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "plans" | "agenda" | "todo" => Some(Self::Plans),
            "timer" => Some(Self::Timer),
            "zones" | "timezones" | "clocks" => Some(Self::Zones),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerPreset {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
}

impl TimerPreset {
    pub const fn new(hours: u8, minutes: u8, seconds: u8) -> Self {
        Self {
            hours: if hours > 23 { 23 } else { hours },
            minutes: if minutes > 59 { 59 } else { minutes },
            seconds: if seconds > 59 { 59 } else { seconds },
        }
    }

    pub const fn zero() -> Self {
        Self {
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    }

    pub fn total_seconds(self) -> u32 {
        u32::from(self.hours) * 3600 + u32::from(self.minutes) * 60 + u32::from(self.seconds)
    }

    pub fn from_total_seconds(secs: u32) -> Self {
        let clamped = secs.min(23 * 3600 + 59 * 60 + 59);
        let h = (clamped / 3600) as u8;
        let m = ((clamped % 3600) / 60) as u8;
        let s = (clamped % 60) as u8;
        Self::new(h, m, s)
    }

    pub fn format_chip(self) -> String {
        let mut parts = Vec::new();
        if self.hours > 0 {
            parts.push(format!("{}h", self.hours));
        }
        if self.minutes > 0 {
            parts.push(format!("{}m", self.minutes));
        }
        if self.seconds > 0 {
            parts.push(format!("{}s", self.seconds));
        }
        if parts.is_empty() {
            "0s".to_string()
        } else {
            parts.join(" ")
        }
    }

    pub fn to_ini_token(self) -> String {
        format!("{:02}:{:02}:{:02}", self.hours, self.minutes, self.seconds)
    }

    pub fn parse_ini_token(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(mins) = trimmed.parse::<u32>() {
            return Some(Self::from_total_seconds(mins.saturating_mul(60)));
        }
        let parts: Vec<&str> = trimmed.split(':').collect();
        match parts.as_slice() {
            [h, m, s] => {
                let hh: u8 = h.parse().ok()?;
                let mm: u8 = m.parse().ok()?;
                let ss: u8 = s.parse().ok()?;
                Some(Self::new(hh, mm, ss))
            }
            [m, s] => {
                let mm: u8 = m.parse().ok()?;
                let ss: u8 = s.parse().ok()?;
                Some(Self::new(0, mm, ss))
            }
            _ => None,
        }
    }
}

pub fn format_countdown(total_secs: u32) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Normalizes arbitrary `(hours, minutes, seconds)` carrying overflow minutes/seconds
/// into hours/minutes (e.g. `99m -> 1h 39m`, `99s -> 1m 39s`) and capping at `23:59:59`.
pub fn normalize_timer_hms(hours: u32, minutes: u32, seconds: u32) -> (u8, u8, u8) {
    const MAX_SECS: u32 = 23 * 3600 + 59 * 60 + 59;
    let total = hours
        .saturating_mul(3600)
        .saturating_add(minutes.saturating_mul(60))
        .saturating_add(seconds)
        .min(MAX_SECS);
    let h = (total / 3600) as u8;
    let m = ((total % 3600) / 60) as u8;
    let s = (total % 60) as u8;
    (h, m, s)
}

/// Always formats a countdown with zero-padded hours, minutes, and seconds (`HH:MM:SS`).
pub fn format_countdown_hms(total_secs: u32) -> String {
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn default_timer_presets() -> Vec<TimerPreset> {
    vec![
        TimerPreset::new(0, 5, 0),
        TimerPreset::new(0, 15, 0),
        TimerPreset::new(0, 25, 0),
    ]
}

pub fn default_zones() -> Vec<String> {
    vec!["Europe/London".to_string(), "America/New_York".to_string()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarConfig {
    pub timer_presets: Vec<TimerPreset>,
    /// Ordered list of IANA zone identifiers (Local is always shown pinned first).
    pub zones: Vec<String>,
    pub show_week_numbers: bool,
    /// Optional explicit override for seconds display; `None` inherits `sfwbar.config`
    /// (`kanso-settings` Time & Date "Show Seconds" toggle).
    pub show_seconds: Option<bool>,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self {
            timer_presets: default_timer_presets(),
            zones: default_zones(),
            show_week_numbers: true,
            show_seconds: None,
        }
    }
}

impl CalendarConfig {
    pub fn parse_ini(raw: &str) -> Self {
        let mut cfg = Self::default();
        let mut section = String::new();

        for line in raw.lines() {
            let trimmed = line.split('#').next().unwrap_or("").trim();
            if trimmed.is_empty() || trimmed.starts_with(';') {
                continue;
            }
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                section = trimmed[1..trimmed.len() - 1].trim().to_ascii_lowercase();
                continue;
            }
            let Some((lhs, rhs)) = trimmed.split_once('=') else {
                continue;
            };
            let key = lhs.trim().to_ascii_lowercase();
            let val = rhs.trim();

            match (section.as_str(), key.as_str()) {
                ("calendar" | "", "show_week_numbers") => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_week_numbers = b;
                    }
                }
                ("calendar" | "", "show_seconds") => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_seconds = Some(b);
                    }
                }
                ("timer" | "", "presets" | "timer_presets") => {
                    let parsed: Vec<TimerPreset> = val
                        .split(',')
                        .filter_map(TimerPreset::parse_ini_token)
                        .filter(|p| p.total_seconds() > 0)
                        .collect();
                    if !parsed.is_empty() {
                        cfg.timer_presets = parsed;
                    }
                }
                ("zones" | "", "cities" | "zones") => {
                    let mut list = Vec::new();
                    for tok in val.split(',') {
                        let z = tok.trim();
                        if !z.is_empty() && !list.iter().any(|existing: &String| existing == z) {
                            list.push(z.to_string());
                        }
                    }
                    cfg.zones = list;
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn effective_show_seconds(&self, taskbar_show_seconds: bool) -> bool {
        self.show_seconds.unwrap_or(taskbar_show_seconds)
    }

    pub fn to_ini(&self) -> String {
        let presets = self
            .timer_presets
            .iter()
            .map(|p| p.to_ini_token())
            .collect::<Vec<_>>()
            .join(", ");
        let zones = self.zones.join(", ");
        let sec_line = match self.show_seconds {
            Some(b) => format!("show_seconds = {b}\n"),
            None => String::new(),
        };
        format!(
            "# Kanso OS Calendar configuration\n\
             [calendar]\n\
             show_week_numbers = {}\n\
             {}\
             \n\
             [timer]\n\
             presets = {}\n\
             \n\
             [zones]\n\
             zones = {}\n",
            self.show_week_numbers, sec_line, presets, zones
        )
    }

    pub fn load(paths: &KansoCalendarPaths) -> Self {
        match fs::read_to_string(paths.calendar_ini_path()) {
            Ok(raw) => Self::parse_ini(&raw),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, paths: &KansoCalendarPaths) -> io::Result<()> {
        write_file_atomic(&paths.calendar_ini_path(), self.to_ini().as_bytes(), 0o644)
    }

    /// Removes any zero-duration timer presets (e.g. an untouched newly added `00:00:00` row),
    /// falling back to the default presets if none remain.
    pub fn prune_empty_timer_presets(&mut self) {
        self.timer_presets.retain(|p| p.total_seconds() > 0);
        if self.timer_presets.is_empty() {
            self.timer_presets = default_timer_presets();
        }
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledItem {
    pub id: u64,
    pub hour: u8,
    pub minute: u8,
    #[serde(default)]
    pub duration_minutes: u16,
    pub title: String,
}

impl ScheduledItem {
    pub fn formatted_time(&self) -> String {
        format_time_range(self.hour, self.minute, self.duration_minutes)
    }

    pub fn formatted_time_mode(&self, use_24h: bool) -> String {
        format_time_range_mode(self.hour, self.minute, self.duration_minutes, use_24h)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayPlans {
    #[serde(default)]
    pub events: Vec<ScheduledItem>,
    #[serde(default)]
    pub todos: Vec<TodoItem>,
}

impl DayPlans {
    pub fn active_count(&self) -> usize {
        self.events.len() + self.todos.iter().filter(|t| !t.done).count()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.todos.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlansStore {
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    #[serde(default)]
    pub days: BTreeMap<String, DayPlans>,
}

fn default_next_id() -> u64 {
    1
}

impl Default for PlansStore {
    fn default() -> Self {
        Self {
            next_id: 1,
            days: BTreeMap::new(),
        }
    }
}

impl PlansStore {
    pub fn load(paths: &KansoCalendarPaths) -> Self {
        let Ok(raw) = fs::read_to_string(paths.plans_store_path()) else {
            return Self::default();
        };
        let mut store: Self = serde_json::from_str(&raw).unwrap_or_default();
        store.ensure_valid_next_id();
        store
    }

    pub fn ensure_valid_next_id(&mut self) {
        let max_id = self
            .days
            .values()
            .flat_map(|day| {
                day.events
                    .iter()
                    .map(|e| e.id)
                    .chain(day.todos.iter().map(|t| t.id))
            })
            .max()
            .unwrap_or(0);
        if self.next_id <= max_id {
            self.next_id = max_id.saturating_add(1);
        }
    }

    pub fn save(&self, paths: &KansoCalendarPaths) -> io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        write_file_atomic(&paths.plans_store_path(), json.as_bytes(), 0o600)
    }

    pub fn day(&self, date: CivilDate) -> Option<&DayPlans> {
        self.days.get(&date.key())
    }

    pub fn active_count_for(&self, date: CivilDate) -> usize {
        self.day(date).map_or(0, DayPlans::active_count)
    }

    pub fn has_active_in_month(&self, year: i32, month: u8) -> bool {
        let start = format!("{year:04}-{month:02}-00");
        let end = format!("{year:04}-{month:02}-99");
        self.days
            .range(start..=end)
            .any(|(_, day)| day.active_count() > 0)
    }

    pub fn has_active_in_year(&self, year: i32) -> bool {
        let start = format!("{year:04}-00-00");
        let end = format!("{year:04}-99-99");
        self.days
            .range(start..=end)
            .any(|(_, day)| day.active_count() > 0)
    }

    pub fn total_active_count(&self) -> usize {
        self.days.values().map(DayPlans::active_count).sum()
    }

    pub fn add_event(
        &mut self,
        date: CivilDate,
        hour: u8,
        minute: u8,
        duration_minutes: u16,
        title: String,
    ) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let entry = self.days.entry(date.key()).or_default();
        entry.events.push(ScheduledItem {
            id,
            hour: hour.min(23),
            minute: minute.min(59),
            duration_minutes,
            title,
        });
        entry.events.sort_by_key(|ev| (ev.hour, ev.minute, ev.id));
        id
    }

    pub fn remove_event(&mut self, date: CivilDate, id: u64) -> bool {
        let key = date.key();
        let Some(day) = self.days.get_mut(&key) else {
            return false;
        };
        let before = day.events.len();
        day.events.retain(|e| e.id != id);
        let removed = day.events.len() != before;
        if day.is_empty() {
            self.days.remove(&key);
        }
        removed
    }

    pub fn add_todo(&mut self, date: CivilDate, text: String) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let entry = self.days.entry(date.key()).or_default();
        entry.todos.push(TodoItem {
            id,
            text,
            done: false,
        });
        id
    }

    pub fn toggle_todo(&mut self, date: CivilDate, id: u64) -> Option<bool> {
        let key = date.key();
        let day = self.days.get_mut(&key)?;
        let item = day.todos.iter_mut().find(|t| t.id == id)?;
        item.done = !item.done;
        Some(item.done)
    }

    pub fn remove_todo(&mut self, date: CivilDate, id: u64) -> bool {
        let key = date.key();
        let Some(day) = self.days.get_mut(&key) else {
            return false;
        };
        let before = day.todos.len();
        day.todos.retain(|t| t.id != id);
        let removed = day.todos.len() != before;
        if day.is_empty() {
            self.days.remove(&key);
        }
        removed
    }
}

pub fn write_file_atomic(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("calendar");
    let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.flush()?;
    drop(file);
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn timer_preset_formatting_and_roundtrip() {
        let p1 = TimerPreset::new(0, 5, 0);
        assert_eq!(p1.total_seconds(), 300);
        assert_eq!(p1.format_chip(), "5m");
        assert_eq!(p1.to_ini_token(), "00:05:00");
        assert_eq!(TimerPreset::parse_ini_token("00:05:00"), Some(p1));
        assert_eq!(TimerPreset::parse_ini_token("5"), Some(p1));

        let p2 = TimerPreset::new(1, 30, 15);
        assert_eq!(p2.format_chip(), "1h 30m 15s");
        assert_eq!(format_countdown(p2.total_seconds()), "01:30:15");
        assert_eq!(format_countdown(1500), "25:00");
        assert_eq!(format_countdown_hms(7), "00:00:07");
        assert_eq!(format_countdown_hms(300), "00:05:00");
        assert_eq!(format_countdown_hms(p2.total_seconds()), "01:30:15");
        assert_eq!(normalize_timer_hms(0, 99, 0), (1, 39, 0));
        assert_eq!(normalize_timer_hms(0, 0, 99), (0, 1, 39));
        assert_eq!(normalize_timer_hms(0, 59, 90), (1, 0, 30));
        assert_eq!(normalize_timer_hms(1, 99, 0), (2, 39, 0));
        assert_eq!(normalize_timer_hms(23, 99, 99), (23, 59, 59));
    }

    #[test]
    fn config_ini_roundtrips_cleanly() {
        let mut cfg = CalendarConfig::default();
        cfg.timer_presets.push(TimerPreset::new(1, 0, 0));
        cfg.zones.push("Asia/Tokyo".to_string());
        cfg.show_seconds = Some(false);
        assert!(!cfg.effective_show_seconds(true));
        assert!(CalendarConfig::default().effective_show_seconds(true));
        assert!(!CalendarConfig::default().effective_show_seconds(false));

        let raw = cfg.to_ini();
        let parsed = CalendarConfig::parse_ini(&raw);
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn plans_store_persists_events_and_todos() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoCalendarPaths::from_roots(
            tmp.path().join("cfg"),
            tmp.path().join("state"),
            tmp.path().join("run"),
        );
        let d = CivilDate::new(2026, 12, 10).unwrap();
        let mut store = PlansStore::default();
        let e1 = store.add_event(d, 14, 30, 45, "Review".to_string());
        let e2 = store.add_event(d, 10, 0, 30, "Sync".to_string());
        let t1 = store.add_todo(d, "Ship widget".to_string());

        assert_eq!(store.active_count_for(d), 3);
        // Events sorted chronologically
        assert_eq!(store.day(d).unwrap().events[0].id, e2);
        assert_eq!(store.day(d).unwrap().events[1].id, e1);

        assert_eq!(store.toggle_todo(d, t1), Some(true));
        assert_eq!(store.active_count_for(d), 2);

        store.save(&paths).unwrap();
        let reloaded = PlansStore::load(&paths);
        assert_eq!(reloaded, store);
    }

    #[test]
    fn plans_load_repairs_stale_next_id_and_prunes_zero_presets() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoCalendarPaths::from_roots(
            tmp.path().join("cfg"),
            tmp.path().join("state"),
            tmp.path().join("run"),
        );
        fs::create_dir_all(paths.kanso_state_dir()).unwrap();
        fs::write(
            paths.plans_store_path(),
            r#"{"days":{"2026-12-10":{"events":[{"id":42,"hour":9,"minute":0,"title":"Sync"}],"todos":[]}}}"#,
        )
        .unwrap();
        let mut loaded = PlansStore::load(&paths);
        assert_eq!(loaded.next_id, 43);
        let new_id = loaded.add_todo(CivilDate::new(2026, 12, 10).unwrap(), "Check".into());
        assert_eq!(new_id, 43);

        let mut cfg = CalendarConfig::parse_ini("[timer]\npresets = 00:00:00, 00:10:00\n");
        assert_eq!(cfg.timer_presets, vec![TimerPreset::new(0, 10, 0)]);
        cfg.timer_presets = vec![TimerPreset::zero()];
        cfg.prune_empty_timer_presets();
        assert_eq!(cfg.timer_presets, default_timer_presets());
    }
}

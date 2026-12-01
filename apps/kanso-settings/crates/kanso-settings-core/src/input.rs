use crate::fs_util::write_or_plan;
use crate::ini::{get_key, update_sections};
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccelProfile {
    Default,
    Adaptive,
    Flat,
    None,
}

impl AccelProfile {
    pub const ALL: [Self; 4] = [Self::Default, Self::Adaptive, Self::Flat, Self::None];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Adaptive => "adaptive",
            Self::Flat => "flat",
            Self::None => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default (Device)",
            Self::Adaptive => "Adaptive (Accelerated)",
            Self::Flat => "Flat (Raw / No Accel)",
            Self::None => "None",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "adaptive" => Some(Self::Adaptive),
            "flat" => Some(Self::Flat),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Self::Default => 0,
            Self::Adaptive => 1,
            Self::Flat => 2,
            Self::None => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            1 => Self::Adaptive,
            2 => Self::Flat,
            3 => Self::None,
            _ => Self::Default,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputConfig {
    // Mouse (Wayfire [input] libinput options)
    pub mouse_cursor_speed: f64,
    pub mouse_accel_profile: AccelProfile,
    pub mouse_scroll_speed: f64,
    pub mouse_natural_scroll: bool,
    pub left_handed_mode: bool,
    pub middle_emulation: bool,
    pub cursor_size: i32,

    // Touchpad
    pub touchpad_cursor_speed: f64,
    pub touchpad_accel_profile: AccelProfile,
    pub touchpad_scroll_speed: f64,
    pub tap_to_click: bool,
    pub natural_scroll: bool,
    pub tap_and_drag: bool,
    pub disable_touchpad_while_typing: bool,

    // Keyboard
    pub xkb_layout: String,
    pub xkb_variant: String,
    pub kb_repeat_delay: i32,
    pub kb_repeat_rate: i32,
    pub kb_numlock_default_state: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            mouse_cursor_speed: 0.0,
            mouse_accel_profile: AccelProfile::Default,
            mouse_scroll_speed: 1.0,
            mouse_natural_scroll: false,
            left_handed_mode: false,
            middle_emulation: false,
            cursor_size: 24,

            touchpad_cursor_speed: 0.0,
            touchpad_accel_profile: AccelProfile::Default,
            touchpad_scroll_speed: 1.0,
            tap_to_click: true,
            natural_scroll: false,
            tap_and_drag: true,
            disable_touchpad_while_typing: false,

            xkb_layout: "us".to_string(),
            xkb_variant: String::new(),
            kb_repeat_delay: 300,
            kb_repeat_rate: 35,
            kb_numlock_default_state: false,
        }
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Loads `[input]` mouse, touchpad, and keyboard settings from `~/.config/wayfire.ini`.
pub fn load_input_config(paths: &KansoPaths) -> InputConfig {
    let mut cfg = InputConfig::default();

    if let Ok(wf_text) = fs::read_to_string(paths.wayfire_ini()) {
        if let Some(v) =
            get_key(&wf_text, "input", "mouse_cursor_speed").and_then(|s| s.parse().ok())
        {
            cfg.mouse_cursor_speed = v;
        }
        if let Some(p) =
            get_key(&wf_text, "input", "mouse_accel_profile").and_then(|s| AccelProfile::parse(&s))
        {
            cfg.mouse_accel_profile = p;
        }
        if let Some(v) =
            get_key(&wf_text, "input", "mouse_scroll_speed").and_then(|s| s.parse().ok())
        {
            cfg.mouse_scroll_speed = v;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "mouse_natural_scroll").and_then(|s| parse_bool(&s))
        {
            cfg.mouse_natural_scroll = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "left_handed_mode").and_then(|s| parse_bool(&s))
        {
            cfg.left_handed_mode = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "middle_emulation").and_then(|s| parse_bool(&s))
        {
            cfg.middle_emulation = b;
        }
        if let Some(v) = get_key(&wf_text, "input", "cursor_size").and_then(|s| s.parse().ok()) {
            cfg.cursor_size = v;
        }

        if let Some(v) =
            get_key(&wf_text, "input", "touchpad_cursor_speed").and_then(|s| s.parse().ok())
        {
            cfg.touchpad_cursor_speed = v;
        }
        if let Some(p) = get_key(&wf_text, "input", "touchpad_accel_profile")
            .and_then(|s| AccelProfile::parse(&s))
        {
            cfg.touchpad_accel_profile = p;
        }
        if let Some(v) =
            get_key(&wf_text, "input", "touchpad_scroll_speed").and_then(|s| s.parse().ok())
        {
            cfg.touchpad_scroll_speed = v;
        }
        if let Some(b) = get_key(&wf_text, "input", "tap_to_click").and_then(|s| parse_bool(&s)) {
            cfg.tap_to_click = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "natural_scroll").and_then(|s| parse_bool(&s)) {
            cfg.natural_scroll = b;
        }
        if let Some(b) = get_key(&wf_text, "input", "tap_and_drag").and_then(|s| parse_bool(&s)) {
            cfg.tap_and_drag = b;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "disable_touchpad_while_typing").and_then(|s| parse_bool(&s))
        {
            cfg.disable_touchpad_while_typing = b;
        }

        if let Some(s) = get_key(&wf_text, "input", "xkb_layout") {
            if !s.is_empty() {
                cfg.xkb_layout = s;
            }
        }
        if let Some(s) = get_key(&wf_text, "input", "xkb_variant") {
            cfg.xkb_variant = s;
        }
        if let Some(v) = get_key(&wf_text, "input", "kb_repeat_delay").and_then(|s| s.parse().ok())
        {
            cfg.kb_repeat_delay = v;
        }
        if let Some(v) = get_key(&wf_text, "input", "kb_repeat_rate").and_then(|s| s.parse().ok()) {
            cfg.kb_repeat_rate = v;
        }
        if let Some(b) =
            get_key(&wf_text, "input", "kb_numlock_default_state").and_then(|s| parse_bool(&s))
        {
            cfg.kb_numlock_default_state = b;
        }
    }

    cfg
}

/// Applies `InputConfig` atomically to `~/.config/wayfire.ini` `[input]` (live-reloaded by Wayfire)
/// and syncs `gtk-cursor-theme-size` across GTK3/GTK4 configs.
pub fn apply_input_config(
    paths: &KansoPaths,
    cfg: &InputConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();
    let cursor_sz = cfg.cursor_size.clamp(16, 64);
    let layout = if cfg.xkb_layout.trim().is_empty() {
        "us"
    } else {
        cfg.xkb_layout.trim()
    };

    let wf_path = paths.wayfire_ini();
    let existing_wf = fs::read_to_string(&wf_path).unwrap_or_default();

    let input_map = BTreeMap::from([
        (
            "mouse_cursor_speed".to_string(),
            format!("{:.2}", cfg.mouse_cursor_speed.clamp(-1.0, 1.0)),
        ),
        (
            "mouse_accel_profile".to_string(),
            cfg.mouse_accel_profile.as_str().to_string(),
        ),
        (
            "mouse_scroll_speed".to_string(),
            format!("{:.2}", cfg.mouse_scroll_speed.clamp(0.1, 5.0)),
        ),
        (
            "mouse_natural_scroll".to_string(),
            cfg.mouse_natural_scroll.to_string(),
        ),
        (
            "left_handed_mode".to_string(),
            cfg.left_handed_mode.to_string(),
        ),
        (
            "middle_emulation".to_string(),
            cfg.middle_emulation.to_string(),
        ),
        ("cursor_size".to_string(), cursor_sz.to_string()),
        (
            "touchpad_cursor_speed".to_string(),
            format!("{:.2}", cfg.touchpad_cursor_speed.clamp(-1.0, 1.0)),
        ),
        (
            "touchpad_accel_profile".to_string(),
            cfg.touchpad_accel_profile.as_str().to_string(),
        ),
        (
            "touchpad_scroll_speed".to_string(),
            format!("{:.2}", cfg.touchpad_scroll_speed.clamp(0.1, 5.0)),
        ),
        ("tap_to_click".to_string(), cfg.tap_to_click.to_string()),
        ("natural_scroll".to_string(), cfg.natural_scroll.to_string()),
        ("tap_and_drag".to_string(), cfg.tap_and_drag.to_string()),
        (
            "disable_touchpad_while_typing".to_string(),
            cfg.disable_touchpad_while_typing.to_string(),
        ),
        ("xkb_layout".to_string(), layout.to_string()),
        (
            "xkb_variant".to_string(),
            cfg.xkb_variant.trim().to_string(),
        ),
        (
            "kb_repeat_delay".to_string(),
            cfg.kb_repeat_delay.clamp(100, 1000).to_string(),
        ),
        (
            "kb_repeat_rate".to_string(),
            cfg.kb_repeat_rate.clamp(5, 120).to_string(),
        ),
        (
            "kb_numlock_default_state".to_string(),
            cfg.kb_numlock_default_state.to_string(),
        ),
    ]);

    let updates = BTreeMap::from([("input".to_string(), input_map)]);
    let updated_wf = update_sections(&existing_wf, &updates, true);
    actions.push(write_or_plan(&wf_path, &updated_wf, dry_run)?);

    // Sync cursor size in GTK3/GTK4 settings.ini
    let gtk_updates = BTreeMap::from([(
        "Settings".to_string(),
        BTreeMap::from([("gtk-cursor-theme-size".to_string(), cursor_sz.to_string())]),
    )]);
    for gtk_ini in [paths.gtk3_settings_ini(), paths.gtk4_settings_ini()] {
        if gtk_ini.is_file() {
            let text = fs::read_to_string(&gtk_ini)?;
            let updated = update_sections(&text, &gtk_updates, false);
            actions.push(write_or_plan(&gtk_ini, &updated, dry_run)?);
        }
    }

    if dry_run {
        actions.push(format!(
            "[DRY-RUN] exec gsettings set org.gnome.desktop.interface cursor-size {cursor_sz}"
        ));
    } else if paths.is_live_home() {
        let sz_str = cursor_sz.to_string();
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.interface", "cursor-size", &sz_str])
            .status();
    }

    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn input_dry_run_makes_zero_mutations_and_apply_persists() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path(), tmp.path());
        fs::create_dir_all(paths.config_dir().join("gtk-3.0")).unwrap();
        fs::write(
            paths.wayfire_ini(),
            "[core]\nvwidth = 2\n\n[input]\nxkb_layout = us\nmouse_cursor_speed = 0.0\n",
        )
        .unwrap();
        fs::write(
            paths.gtk3_settings_ini(),
            "[Settings]\ngtk-cursor-theme-size=24\n",
        )
        .unwrap();

        let mut cfg = load_input_config(&paths);
        cfg.mouse_cursor_speed = -0.35;
        cfg.mouse_accel_profile = AccelProfile::Flat;
        cfg.mouse_scroll_speed = 1.5;
        cfg.mouse_natural_scroll = true;
        cfg.left_handed_mode = true;
        cfg.middle_emulation = true;
        cfg.cursor_size = 32;
        cfg.kb_repeat_delay = 250;
        cfg.kb_repeat_rate = 45;

        let dry = apply_input_config(&paths, &cfg, true).unwrap();
        assert!(dry.iter().all(|a| a.starts_with("[DRY-RUN]")));
        assert!((load_input_config(&paths).mouse_cursor_speed - 0.0).abs() < 1e-6);

        let applied = apply_input_config(&paths, &cfg, false).unwrap();
        assert!(applied.iter().any(|a| a.starts_with("[UPDATED]")));

        let reloaded = load_input_config(&paths);
        assert!((reloaded.mouse_cursor_speed - (-0.35)).abs() < 1e-4);
        assert_eq!(reloaded.mouse_accel_profile, AccelProfile::Flat);
        assert!((reloaded.mouse_scroll_speed - 1.5).abs() < 1e-4);
        assert!(reloaded.mouse_natural_scroll);
        assert!(reloaded.left_handed_mode);
        assert!(reloaded.middle_emulation);
        assert_eq!(reloaded.cursor_size, 32);
        assert_eq!(reloaded.kb_repeat_delay, 250);
        assert_eq!(reloaded.kb_repeat_rate, 45);
        assert!(fs::read_to_string(paths.wayfire_ini())
            .unwrap()
            .contains("vwidth = 2"));
        assert!(fs::read_to_string(paths.gtk3_settings_ini())
            .unwrap()
            .contains("gtk-cursor-theme-size=32"));
    }
}

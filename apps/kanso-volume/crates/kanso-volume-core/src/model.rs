use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Hard ceiling for master and per-app volumes (matches Wayfire media key `-l 1.0` cap).
pub const MAX_VOLUME_PERCENT: u32 = 100;

/// Step size for taskbar scroll wheel volume adjustment.
pub const SCROLL_STEP_PERCENT: i32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasterState {
    pub sink_index: Option<u32>,
    pub sink_name: String,
    pub description: String,
    pub volume_percent: u32,
    pub muted: bool,
}

impl Default for MasterState {
    fn default() -> Self {
        Self {
            sink_index: None,
            sink_name: String::new(),
            description: "Output Device".to_string(),
            volume_percent: 0,
            muted: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStream {
    pub index: u32,
    pub name: String,
    #[serde(default)]
    pub media_name: Option<String>,
    #[serde(default)]
    pub icon_name: Option<String>,
    #[serde(default)]
    pub binary: Option<String>,
    pub volume_percent: u32,
    pub muted: bool,
    #[serde(default)]
    pub corked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AudioSnapshot {
    pub connected: bool,
    pub master: MasterState,
    pub apps: Vec<AppStream>,
}

/// Clamps an arbitrary signed percentage into `[0, MAX_VOLUME_PERCENT]`.
pub fn clamp_volume_percent(raw: i32) -> u32 {
    raw.clamp(0, MAX_VOLUME_PERCENT as i32) as u32
}

/// Applies a signed step (`+5`, `-5`, etc.) to a current volume percentage with clamping.
pub fn step_volume_percent(current: u32, delta: i32) -> u32 {
    clamp_volume_percent(current as i32 + delta)
}

/// Maps a volume percentage and mute flag to Kanso's Fluent symbolic speaker icons.
pub fn volume_icon_name(volume_percent: u32, muted: bool) -> &'static str {
    if muted || volume_percent == 0 {
        "audio-volume-muted-symbolic"
    } else if volume_percent <= 33 {
        "audio-volume-low-symbolic"
    } else if volume_percent <= 66 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

/// Resolves a readable display name for a PulseAudio/PipeWire sink input.
pub fn normalize_app_display_name(
    app_name: Option<&str>,
    binary: Option<&str>,
    media_name: Option<&str>,
) -> String {
    for candidate in [app_name, binary, media_name].into_iter().flatten() {
        let trimmed = candidate.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "Application".to_string()
}

/// Filters out redundant media subtitles that duplicate the app display name or generic placeholders.
pub fn normalize_media_subtitle(display_name: &str, media_name: Option<&str>) -> Option<String> {
    let raw = media_name?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.eq_ignore_ascii_case(display_name)
        || raw.eq_ignore_ascii_case("AudioStream")
        || raw.eq_ignore_ascii_case("Playback")
        || raw.eq_ignore_ascii_case("audio-stream")
    {
        return None;
    }
    Some(raw.to_string())
}

/// Resolves a GTK icon theme name for an audio playback application.
pub fn resolve_app_icon_name(
    icon_name: Option<&str>,
    binary: Option<&str>,
    app_name: Option<&str>,
) -> String {
    if let Some(icon) = icon_name.map(str::trim).filter(|s| !s.is_empty()) {
        return icon.to_string();
    }
    if let Some(bin) = binary.map(str::trim).filter(|s| !s.is_empty()) {
        let base = bin.rsplit('/').next().unwrap_or(bin).to_ascii_lowercase();
        if let Some(mapped) = known_binary_icon(&base) {
            return mapped.to_string();
        }
        return base;
    }
    if let Some(name) = app_name.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = name.to_ascii_lowercase();
        if let Some(mapped) = known_binary_icon(&lower) {
            return mapped.to_string();
        }
    }
    "applications-multimedia-symbolic".to_string()
}

fn known_binary_icon(token: &str) -> Option<&'static str> {
    match token {
        "firefox" | "firefox-bin" | "mozilla firefox" => Some("firefox"),
        "chromium" | "chrome" | "google-chrome" => Some("chromium"),
        "discord" | "vesktop" => Some("discord"),
        "telegram-desktop" | "telegram" => Some("telegram"),
        "spotify" => Some("spotify"),
        "mpv" => Some("mpv"),
        "vlc" => Some("vlc"),
        "obs" => Some("com.obsproject.Studio"),
        "steam" => Some("steam"),
        _ => None,
    }
}

/// Deterministic ordering for per-app streams so rows never jump during volume adjustments.
pub fn sort_app_streams(apps: &mut [AppStream]) {
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.index.cmp(&b.index))
    });
}

/// Headless backend trait enabling pure unit testing of mixer operations.
pub trait AudioBackend {
    fn snapshot(&self) -> AudioSnapshot;
    fn set_master_volume(&mut self, percent: u32);
    fn set_master_mute(&mut self, muted: bool);
    fn toggle_master_mute(&mut self) {
        let muted = self.snapshot().master.muted;
        self.set_master_mute(!muted);
    }
    fn set_app_volume(&mut self, index: u32, percent: u32);
    fn set_app_mute(&mut self, index: u32, muted: bool);
    fn toggle_app_mute(&mut self, index: u32) {
        if let Some(app) = self.snapshot().apps.into_iter().find(|a| a.index == index) {
            self.set_app_mute(index, !app.muted);
        }
    }
}

/// Deterministic in-memory audio backend for headless testing.
#[derive(Debug, Clone)]
pub struct MockAudioBackend {
    connected: bool,
    master: MasterState,
    apps: BTreeMap<u32, AppStream>,
}

impl MockAudioBackend {
    pub fn new(master: MasterState, apps: Vec<AppStream>) -> Self {
        let mut map = BTreeMap::new();
        for mut app in apps {
            app.volume_percent = app.volume_percent.min(MAX_VOLUME_PERCENT);
            map.insert(app.index, app);
        }
        let mut master = master;
        master.volume_percent = master.volume_percent.min(MAX_VOLUME_PERCENT);
        Self {
            connected: true,
            master,
            apps: map,
        }
    }
}

impl AudioBackend for MockAudioBackend {
    fn snapshot(&self) -> AudioSnapshot {
        let mut apps: Vec<AppStream> = self.apps.values().cloned().collect();
        sort_app_streams(&mut apps);
        AudioSnapshot {
            connected: self.connected,
            master: self.master.clone(),
            apps,
        }
    }

    fn set_master_volume(&mut self, percent: u32) {
        self.master.volume_percent = percent.min(MAX_VOLUME_PERCENT);
    }

    fn set_master_mute(&mut self, muted: bool) {
        self.master.muted = muted;
    }

    fn set_app_volume(&mut self, index: u32, percent: u32) {
        if let Some(app) = self.apps.get_mut(&index) {
            app.volume_percent = percent.min(MAX_VOLUME_PERCENT);
        }
    }

    fn set_app_mute(&mut self, index: u32, muted: bool) {
        if let Some(app) = self.apps.get_mut(&index) {
            app.muted = muted;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_and_steps_volumes_within_zero_to_hundred() {
        assert_eq!(clamp_volume_percent(-10), 0);
        assert_eq!(clamp_volume_percent(42), 42);
        assert_eq!(clamp_volume_percent(150), 100);
        assert_eq!(step_volume_percent(97, SCROLL_STEP_PERCENT), 100);
        assert_eq!(step_volume_percent(3, -SCROLL_STEP_PERCENT), 0);
        assert_eq!(step_volume_percent(40, SCROLL_STEP_PERCENT), 45);
    }

    #[test]
    fn picks_expected_fluent_speaker_icons() {
        assert_eq!(volume_icon_name(80, true), "audio-volume-muted-symbolic");
        assert_eq!(volume_icon_name(0, false), "audio-volume-muted-symbolic");
        assert_eq!(volume_icon_name(1, false), "audio-volume-low-symbolic");
        assert_eq!(volume_icon_name(33, false), "audio-volume-low-symbolic");
        assert_eq!(volume_icon_name(34, false), "audio-volume-medium-symbolic");
        assert_eq!(volume_icon_name(66, false), "audio-volume-medium-symbolic");
        assert_eq!(volume_icon_name(67, false), "audio-volume-high-symbolic");
        assert_eq!(volume_icon_name(100, false), "audio-volume-high-symbolic");
    }

    #[test]
    fn normalizes_names_subtitles_and_icons() {
        assert_eq!(
            normalize_app_display_name(Some("Firefox"), Some("firefox"), Some("AudioStream")),
            "Firefox"
        );
        assert_eq!(normalize_app_display_name(None, Some("mpv"), None), "mpv");
        assert_eq!(
            normalize_media_subtitle("Firefox", Some("AudioStream")),
            None
        );
        assert_eq!(normalize_media_subtitle("Firefox", Some("Firefox")), None);
        assert_eq!(
            normalize_media_subtitle("Firefox", Some("YouTube — Music")),
            Some("YouTube — Music".to_string())
        );
        assert_eq!(
            resolve_app_icon_name(None, Some("/usr/lib/firefox/firefox"), Some("Firefox")),
            "firefox"
        );
    }

    #[test]
    fn mock_backend_sorts_apps_and_mutates_state() {
        let mut backend = MockAudioBackend::new(
            MasterState {
                sink_index: Some(1),
                sink_name: "default".into(),
                description: "Studio 26c".into(),
                volume_percent: 40,
                muted: false,
            },
            vec![
                AppStream {
                    index: 20,
                    name: "Spotify".into(),
                    media_name: None,
                    icon_name: Some("spotify".into()),
                    binary: Some("spotify".into()),
                    volume_percent: 80,
                    muted: false,
                    corked: false,
                },
                AppStream {
                    index: 10,
                    name: "Firefox".into(),
                    media_name: Some("Video".into()),
                    icon_name: Some("firefox".into()),
                    binary: Some("firefox".into()),
                    volume_percent: 65,
                    muted: false,
                    corked: false,
                },
            ],
        );

        let snap = backend.snapshot();
        assert_eq!(snap.apps[0].name, "Firefox");
        assert_eq!(snap.apps[1].name, "Spotify");

        backend.set_master_volume(140);
        backend.toggle_master_mute();
        backend.set_app_volume(10, 50);
        backend.toggle_app_mute(20);

        let updated = backend.snapshot();
        assert_eq!(updated.master.volume_percent, 100);
        assert!(updated.master.muted);
        assert_eq!(updated.apps[0].volume_percent, 50);
        assert!(!updated.apps[0].muted);
        assert!(updated.apps[1].muted);
    }
}

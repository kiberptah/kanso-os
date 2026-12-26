pub mod audio;
pub mod capture;
pub mod encoding;
pub mod engine;
pub mod export;
pub mod library;
pub mod metrics;
pub mod region;
pub mod shortcuts;
pub mod sources;
pub mod trash;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf};

pub fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").expect("HOME required"))
}
pub fn runtime() -> Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("XDG_RUNTIME_DIR").context("No session runtime directory")?,
    ))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub enum Sound {
    App,
    #[default]
    System,
    Silent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub desktop: bool,
    pub duration: u32,
    pub sound: Sound,
    pub mic: bool,
    pub pin_performance: bool,
    pub quality: usize,
    pub record_quality: usize,
    pub gif_quality: usize,
    #[serde(skip)]
    pub region: Option<region::Region>,
    pub encoder: encoding::Encoder,
    pub replay_enabled: bool,
    #[serde(skip)]
    pub power_saving: bool,
    pub quiet: bool,
    pub close_on_record: bool,
    pub pointer: bool,
    pub delay: u32,
    pub shot: usize,
    pub after: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            desktop: false,
            duration: 60,
            sound: Sound::default(),
            mic: false,
            pin_performance: false,
            quality: 0,
            record_quality: 2,
            gif_quality: 2,
            region: None,
            encoder: encoding::Encoder::Automatic,
            replay_enabled: false,
            power_saving: false,
            quiet: false,
            close_on_record: false,
            pointer: false,
            delay: 0,
            shot: 0,
            after: 0,
        }
    }
}
impl Options {
    fn file() -> PathBuf {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".config"))
            .join("kanso/media.json")
    }
    pub fn read() -> Self {
        fs::read(Self::file())
            .ok()
            .and_then(|bytes| Self::decode(&bytes))
            .unwrap_or_default()
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        // Older profiles used one quality for both capture modes.
        if value.get("record_quality").is_none() && value.get("quality").is_some() {
            value["record_quality"] = value["quality"].clone();
        }
        let mut s: Self = serde_json::from_value(value).ok()?;
        if ![15, 30, 60].contains(&s.duration) {
            s.duration = 60
        }
        if ![0, 3, 5, 10].contains(&s.delay) {
            s.delay = 0
        }
        s.quality = s.quality.min(2);
        s.record_quality = s.record_quality.min(2);
        s.gif_quality = s.gif_quality.min(2);
        s.shot = s.shot.min(3);
        s.after = s.after.min(2);
        Some(s)
    }
    pub fn write(&self) -> Result<()> {
        let path = Self::file();
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(file.as_file(), self)?;
        file.persist(path)?;
        Ok(())
    }
    pub fn video(&self, replay: bool) -> (u32, u32, u32) {
        if self.encoder == encoding::Encoder::Cpu || self.power_saving {
            return (1280, 720, 30);
        }
        match if replay {
            self.quality
        } else {
            self.record_quality
        } {
            1 => (1920, 1080, 30),
            2 => (1920, 1080, 60),
            _ => (1280, 720, 30),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn capture_defaults_and_legacy_preferences() {
        let mut o = Options::default();
        assert!(!o.replay_enabled && !o.desktop && !o.mic);
        assert_eq!(o.duration, 60);
        assert_eq!(o.video(true), (1280, 720, 30));
        assert_eq!(o.video(false), (1920, 1080, 60));
        o.power_saving = true;
        assert_eq!(o.video(false), (1280, 720, 30));
        o.power_saving = false;
        o.encoder = encoding::Encoder::Cpu;
        assert!(!o.close_on_record);
        o.close_on_record = true;
        o.replay_enabled = true;
        o.quality = 2;
        assert_eq!(o.video(true), (1280, 720, 30));
        assert_eq!(o.video(false), (1280, 720, 30));
        let next = Options::decode(&serde_json::to_vec(&o).unwrap()).unwrap();
        assert!(next.replay_enabled && next.close_on_record);
        assert_eq!(next.encoder, encoding::Encoder::Cpu);
        let old = Options::decode(br#"{"desktop":true,"quality":1}"#).unwrap();
        assert!(old.desktop);
        assert!(!old.replay_enabled && !old.close_on_record);
        assert_eq!(old.video(true), old.video(false));
        assert_eq!(old.video(false), (1920, 1080, 30));
    }
    #[test]
    fn legacy_background_field_is_ignored_on_upgrade() {
        let options: Options = serde_json::from_value(json!({
            "background": {"tint": false, "blur": true},
            "duration": 15
        }))
        .unwrap();
        assert_eq!(options.duration, 15);
    }
}

// The output monitor already contains app playback. Never mix it twice.
impl Sound {
    pub fn playback(app: bool, system: bool) -> Self {
        match (app, system) {
            (false, _) => Self::Silent,
            (true, false) => Self::App,
            (true, true) => Self::System,
        }
    }
}

#[cfg(test)]
mod capture_preferences {
    use super::*;
    #[test]
    fn playback_never_duplicates_the_app_or_leaks_it_when_excluded() {
        assert_eq!(Sound::playback(false, false), Sound::Silent);
        assert_eq!(Sound::playback(false, true), Sound::Silent);
        assert_eq!(Sound::playback(true, false), Sound::App);
        assert_eq!(Sound::playback(true, true), Sound::System);
    }
    #[test]
    fn replay_and_recording_share_audio_choices() {
        let mut options: Options = serde_json::from_str(r#"{"record_sound":"Silent"}"#).unwrap();
        assert_eq!(options.sound, Sound::System);
        assert!(!options.mic);
        for sound in [Sound::System, Sound::App, Sound::Silent] {
            for mic in [false, true] {
                options.sound = sound;
                options.mic = mic;
                for recording in [false, true] {
                    let clip = export::Clip::new(&options, recording);
                    assert_eq!((clip.sound, clip.mic), (sound, mic));
                }
            }
        }
    }

    #[test]
    fn remember_mic_and_performance_pin_independently() {
        let mut options = Options::decode(br#"{"sound":"App"}"#).unwrap();
        assert!(!options.mic && !options.pin_performance);
        for (mic, pin) in [(true, false), (true, true), (false, true), (false, false)] {
            options.mic = mic;
            options.pin_performance = pin;
            options = Options::decode(&serde_json::to_vec(&options).unwrap()).unwrap();
            assert_eq!(options.pin_performance, pin);
            assert_eq!(options.sound, Sound::App);
            for recording in [false, true] {
                assert_eq!(export::Clip::new(&options, recording).mic, mic);
            }
        }
    }
}

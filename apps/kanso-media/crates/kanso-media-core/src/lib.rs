pub mod audio;
pub mod capture;
pub mod engine;
pub mod export;
pub mod metrics;
pub mod shortcuts;
pub mod sources;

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
    System,
    #[default]
    Silent,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Background {
    pub tint: bool,
    pub blur: bool,
}
impl Default for Background {
    fn default() -> Self {
        Self {
            tint: true,
            blur: true,
        }
    }
}

fn read_background<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Background, D::Error> {
    // The old "Blur" preset included tint. Preserve it on upgrade.
    #[derive(Deserialize)]
    enum Preset {
        Blur,
        Tint,
        Clear,
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Flags(Background),
        Legacy(Preset),
    }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Flags(flags) => flags,
        Stored::Legacy(preset) => Background {
            tint: !matches!(preset, Preset::Clear),
            blur: matches!(preset, Preset::Blur),
        },
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    #[serde(deserialize_with = "read_background")]
    pub background: Background,
    pub desktop: bool,
    pub duration: u32,
    pub sound: Sound,
    pub mic: bool,
    pub record_desktop: bool,
    pub record_sound: Sound,
    pub record_mic: bool,
    pub quality: usize,
    pub quiet: bool,
    pub pointer: bool,
    pub delay: u32,
    pub shot: usize,
    pub after: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            background: Background::default(),
            desktop: false,
            duration: 60,
            sound: Sound::App,
            mic: false,
            record_desktop: false,
            record_sound: Sound::App,
            record_mic: false,
            quality: 0,
            quiet: false,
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
        let mut s: Self = fs::read(Self::file())
            .ok()
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        if ![15, 30, 60].contains(&s.duration) {
            s.duration = 60
        }
        if ![0, 3, 5, 10].contains(&s.delay) {
            s.delay = 0
        }
        s.quality = s.quality.min(2);
        s.shot = s.shot.min(3);
        s.after = s.after.min(2);
        s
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
    pub fn video(&self) -> (u32, u32, u32) {
        match self.quality {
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
    fn background_defaults_and_previous_presets() {
        let defaults: Options = serde_json::from_value(json!({})).unwrap();
        assert!(defaults.background.tint && defaults.background.blur);
        for (preset, tint, blur) in [
            ("Blur", true, true),
            ("Tint", true, false),
            ("Clear", false, false),
        ] {
            let options: Options =
                serde_json::from_value(json!({"background": preset, "duration": 15})).unwrap();
            assert_eq!(options.background, Background { tint, blur });
            assert_eq!(options.duration, 15);
        }
    }

    #[test]
    fn background_effects_round_trip_independently() {
        for tint in [false, true] {
            for blur in [false, true] {
                let background = Background { tint, blur };
                let options = Options {
                    background,
                    ..Options::default()
                };
                let saved = serde_json::to_vec(&options).unwrap();
                assert_eq!(
                    serde_json::from_slice::<Options>(&saved)
                        .unwrap()
                        .background,
                    background
                );
            }
        }
    }
}

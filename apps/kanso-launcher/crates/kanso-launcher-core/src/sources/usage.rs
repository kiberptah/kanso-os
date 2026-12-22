//! Bounded, per-user ranking hints. Only desktop IDs are ever persisted.

use crate::paths::KansoLauncherPaths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_APPS: usize = 256;
const HALF_LIFE_SECONDS: u64 = 14 * 24 * 60 * 60;

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Launches {
    weight: f64,
    last: u64,
}

impl Launches {
    fn at(&self, time: u64) -> f64 {
        let elapsed = time.saturating_sub(self.last);
        self.weight * (-(elapsed as f64) / HALF_LIFE_SECONDS as f64).exp2()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage(BTreeMap<String, Launches>);

impl Usage {
    pub fn load(paths: &KansoLauncherPaths) -> Self {
        let path = paths.state_home().join("kanso/launcher-usage.json");
        fs::read(path)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .filter(|usage: &Self| usage.0.len() <= MAX_APPS)
            .unwrap_or_default()
    }

    pub(super) fn score(&self, id: &str, time: u64) -> f64 {
        self.0.get(id).map_or(0.0, |entry| entry.at(time))
    }

    fn increment(&mut self, id: &str, time: u64) {
        let weight = self.score(id, time) + 1.0;
        self.0
            .insert(id.to_owned(), Launches { weight, last: time });
        if self.0.len() > MAX_APPS {
            if let Some((oldest, _)) = self.0.iter().min_by_key(|(_, usage)| usage.last) {
                self.0.remove(&oldest.clone());
            }
        }
    }

    pub fn record(&mut self, paths: &KansoLauncherPaths, id: &str) {
        self.increment(id, now());
        if let Err(err) = self.save(paths) {
            eprintln!("kanso-launcher: unable to save application usage: {err}");
        }
    }

    fn save(&self, paths: &KansoLauncherPaths) -> io::Result<()> {
        let dir = paths.state_home().join("kanso");
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!(".launcher-usage.{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .mode(0o600)
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let result = file
            .write_all(&serde_json::to_vec(self)?)
            .and_then(|_| fs::rename(&tmp, dir.join("launcher-usage.json")));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn decay_and_storage_limits() {
        let mut usage = Usage::default();
        usage.increment("a.desktop", 0);
        usage.increment("a.desktop", HALF_LIFE_SECONDS);
        assert_eq!(usage.score("a.desktop", HALF_LIFE_SECONDS), 1.5);
        assert_eq!(usage.score("a.desktop", 2 * HALF_LIFE_SECONDS), 0.75);
        for n in 0..MAX_APPS {
            usage.increment(&format!("{n}.desktop"), 2 * HALF_LIFE_SECONDS);
        }
        assert_eq!(usage.0.len(), MAX_APPS);
        assert!(!usage.0.contains_key("a.desktop"));
    }

    #[test]
    fn private_state_roundtrip() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().to_owned()));
        let mut usage = Usage::load(&paths);
        usage.record(&paths, "app.desktop");
        assert_eq!(Usage::load(&paths).score("app.desktop", 0), 1.0);
        let path = paths.state_home().join("kanso/launcher-usage.json");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        fs::write(path, "broken").unwrap();
        assert!(Usage::load(&paths).0.is_empty());
    }
}

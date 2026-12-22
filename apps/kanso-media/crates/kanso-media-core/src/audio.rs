//! Kanso Volume owns the active device, microphone and stream inventory. The
//! overlay reads its snapshot and uses PulseAudio for per-channel level writes.
use anyhow::{anyhow, ensure, Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::{env, fs, path::PathBuf, process::Command};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub connected: bool,
    pub master: Master,
    pub default_mic: Mic,
    pub outputs: Vec<Output>,
    pub apps: Vec<App>,
    #[serde(skip)]
    pub boost: bool,
}

#[derive(Default, Deserialize)]
pub struct Master {
    pub sink_index: Option<u32>,
    pub volume_percent: u32,
    pub muted: bool,
}

#[derive(Default, Deserialize)]
pub struct Mic {
    pub available: bool,
    pub muted: bool,
    pub description: String,
}

#[derive(Deserialize)]
pub struct App {
    pub index: u32,
    pub name: String,
    pub volume_percent: u32,
    pub muted: bool,
}

#[derive(Deserialize)]
pub struct Output {
    pub index: u32,
    pub description: String,
    pub name: String,
    #[serde(default)]
    kanso_parent_node: String,
    #[serde(default)]
    kanso_managed: bool,
}

fn boosted(ini: &str) -> bool {
    let mut sound = false;
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            sound = line == "[sound]";
        } else if let Some((key, val)) = line.split_once('=') {
            if sound && key.trim() == "over_amplification" {
                return matches!(
                    val.trim().to_lowercase().as_str(),
                    "true" | "yes" | "1" | "on"
                );
            }
        }
    }
    false
}

impl Sound {
    fn filter_parents(&mut self) {
        let parents: Vec<_> = self
            .outputs
            .iter()
            .filter(|o| o.kanso_managed && !o.kanso_parent_node.is_empty())
            .map(|o| o.kanso_parent_node.clone())
            .collect();
        self.outputs
            .retain(|o| Some(o.index) == self.master.sink_index || !parents.contains(&o.name));
    }

    pub fn read() -> Result<Self> {
        let response = Command::new("kanso-volume")
            .args(["list", "--json"])
            .output()?;
        ensure!(response.status.success(), "Sound service unavailable");
        let mut snap: Self = serde_json::from_slice(&response.stdout)?;
        let dir = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .context("No configuration directory")?
            .join("kanso");
        snap.boost = fs::read_to_string(dir.join("sound.ini")).is_ok_and(|ini| boosted(&ini));
        let routing = fs::read(dir.join("audio-routing.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
        if routing.and_then(|v| v["policy"]["hide_split_parent_nodes"].as_bool()) != Some(false) {
            snap.filter_parents();
        }
        Ok(snap)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Output(u32),
    App(u32),
}

impl Target {
    fn device(self) -> (&'static str, u32) {
        match self {
            Target::Output(n) => ("sink", n),
            Target::App(n) => ("sink-input", n),
        }
    }
}

#[derive(Copy, Clone)]
pub enum Change {
    Output(u32),
    Microphone,
    Mute(Target),
    Level(Target, u32),
}

impl Change {
    pub fn apply(self) -> Result<()> {
        let mut volume = Command::new("kanso-volume");
        let mut pulse = Command::new("pactl");
        let command = match self {
            Change::Output(n) => volume.arg("set-output").arg(n.to_string()),
            Change::Microphone => volume.args(["mic-mute", "toggle"]),
            Change::Mute(target) => {
                let (kind, index) = target.device();
                pulse
                    .arg(format!("set-{kind}-mute"))
                    .arg(index.to_string())
                    .arg("toggle")
            }
            Change::Level(target, percent) => {
                let (kind, index) = target.device();
                let devices = Command::new("pactl")
                    .args(["--format=json", "list", &format!("{kind}s")])
                    .output()?;
                ensure!(devices.status.success(), "Unable to query channel levels");
                let devices: Vec<Value> = serde_json::from_slice(&devices.stdout)?;
                let current = devices
                    .iter()
                    .find(|v| v["index"] == index)
                    .context("Audio stream closed")?;
                let levels = channel_levels(current, percent).context("Missing audio channels")?;
                pulse
                    .arg(format!("set-{kind}-volume"))
                    .arg(index.to_string())
                    .args(levels)
            }
        };
        let output = command.output()?;
        if !output.status.success() {
            return Err(anyhow!(
                "{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

fn channel_levels(device: &Value, percent: u32) -> Option<Vec<String>> {
    // Map order matters for surround output. JSON object keys are unordered.
    let channels: Vec<_> = device["channel_map"]
        .as_str()?
        .split(',')
        .map(|key| {
            device["volume"][key.trim()]["value"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
        })
        .collect::<Option<_>>()?;
    let peak = u64::from(*channels.iter().max()?);
    let level = (u64::from(percent.min(150)) * 65_536 + 50) / 100;
    Some(
        channels
            .into_iter()
            .map(|v| {
                (u64::from(v) * level + peak / 2)
                    .checked_div(peak)
                    .unwrap_or(level)
                    .to_string()
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserve_channel_order_balance_and_zero() {
        let mut device = json!({"channel_map":"right,left,center","volume":{
            "left":{"value":65536},"right":{"value":32768},"center":{"value":0}}});
        assert_eq!(
            channel_levels(&device, 50).unwrap(),
            ["16384", "32768", "0"]
        );
        device["channel_map"] = json!("center");
        assert_eq!(channel_levels(&device, 150).unwrap(), ["98304"]);
        device["channel_map"] = json!("missing");
        assert!(channel_levels(&device, 100).is_none());
    }

    #[test]
    fn keep_active_output_and_honor_boost_setting() {
        let mut snap: Sound = serde_json::from_value(json!({"master":{"sink_index":3,"volume_percent":10,"muted":false},"outputs":[
            {"index":1,"name":"parent","description":"Raw"},
            {"index":3,"name":"child","description":"Headset","kanso_managed":true,"kanso_parent_node":"parent"}
        ]})).unwrap();
        snap.master.sink_index = Some(1);
        snap.filter_parents();
        assert_eq!(snap.outputs.len(), 2);
        snap.master.sink_index = Some(3);
        snap.filter_parents();
        assert_eq!(snap.outputs.len(), 1);
        assert_eq!(snap.outputs[0].index, 3);
        assert!(boosted("[sound]\nover_amplification = True"));
        assert!(!boosted("[input]\nover_amplification=true"));
    }
}

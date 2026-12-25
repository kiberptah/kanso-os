//! Read-only performance sources sampled while a Media surface is visible.
use crate::sources::query;
use std::{fs, process::Command};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gpu {
    pub busy: Option<u8>,
    pub temperature: Option<i32>,
}

impl Gpu {
    fn from_text(busy: &str, temperature: &str) -> Self {
        Self {
            busy: busy
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| (0.0..=100.0).contains(n))
                .map(|n| n.round() as u8),
            temperature: temperature
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| (-50.0..=150.0).contains(n))
                .map(|n| n.round() as i32),
        }
    }
}

fn gpu() -> Gpu {
    let mut cards = Vec::new();
    let mut nvidia = false;
    for entry in fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
    {
        if !entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix("card"))
            .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            continue;
        }
        let dev = entry.path().join("device");
        let read = |name: &str| fs::read_to_string(dev.join(name)).unwrap_or_default();
        if read("power/runtime_status").trim() == "suspended" {
            continue;
        }
        if read("vendor").trim() == "0x10de" {
            nvidia = true;
            continue;
        }
        let temp = fs::read_dir(dev.join("hwmon"))
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|entry| {
                fs::read_to_string(entry.path().join("temp1_input"))
                    .ok()?
                    .trim()
                    .parse::<i32>()
                    .ok()
            })
            .map(|mc| (mc / 1000).to_string())
            .unwrap_or_default();
        cards.push(Gpu::from_text(&read("gpu_busy_percent"), &temp));
    }
    if nvidia {
        if let Ok(data) = Command::new("timeout")
            .args([
                "-k",
                "1",
                "1",
                "nvidia-smi",
                "--query-gpu=utilization.gpu,temperature.gpu",
                "--format=csv,noheader,nounits",
            ])
            .output()
        {
            if data.status.success() {
                cards.extend(
                    String::from_utf8_lossy(&data.stdout)
                        .lines()
                        .filter_map(|line| {
                            let (load, temp) = line.split_once(',')?;
                            Some(Gpu::from_text(load, temp))
                        }),
                );
            }
        }
    }
    // Never combine the temperature of one device with another device's load.
    cards
        .into_iter()
        .max_by_key(|g| (g.busy, g.temperature.is_some()))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub fps: f64,
    pub ms: f64,
}

fn timing(reply: &serde_json::Value) -> Option<Timing> {
    let fps = reply["fps"].as_f64()?;
    let ms = reply["ms"].as_f64()?;
    (fps > 0. && ms > 0.).then_some(Timing { fps, ms })
}

#[derive(Default, Clone, Copy)]
pub struct Cpu {
    total: u64,
    idle: u64,
}
impl Cpu {
    fn parse(stat: &str) -> Option<Self> {
        // Exclude guest and guest_nice, already accounted under user/nice.
        let values = stat
            .lines()
            .next()?
            .strip_prefix("cpu ")?
            .split_whitespace()
            .take(8)
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Some(Self {
            total: values.iter().sum(),
            idle: values.get(3)? + values.get(4)?,
        })
    }

    pub fn usage(self, previous: Self) -> Option<u8> {
        let total = self.total.checked_sub(previous.total)?;
        let idle = self.idle.checked_sub(previous.idle)?;
        percent(total.checked_sub(idle)?, total)
    }
}

fn cpu_temperature(root: &std::path::Path) -> Option<i32> {
    fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let name = fs::read_to_string(dir.join("name")).ok()?;
            let read = |index| {
                let mc = fs::read_to_string(dir.join(format!("temp{index}_input")))
                    .ok()?
                    .trim()
                    .parse::<i32>()
                    .ok()?;
                (-50_000..=150_000)
                    .contains(&mc)
                    .then(|| (mc as f64 / 1000.).round() as i32)
            };
            match name.trim() {
                // AMD exposes Tctl first and, on some models, offset-free Tdie second.
                "k10temp" | "zenpower" => {
                    if fs::read_to_string(dir.join("temp2_label")).is_ok_and(|s| s.trim() == "Tdie")
                    {
                        read(2).or_else(|| read(1))
                    } else {
                        read(1)
                    }
                }
                "coretemp" | "k8temp" | "cpu_thermal" | "x86_pkg_temp" => read(1),
                _ => None,
            }
        })
        .max()
}

fn percent(used: u64, total: u64) -> Option<u8> {
    (total != 0 && used <= total).then(|| (used as f64 * 100. / total as f64).round() as u8)
}
fn memory(info: &str) -> Option<u8> {
    let kb = |key: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = kb("MemTotal:")?;
    percent(total.checked_sub(kb("MemAvailable:")?)?, total)
}

#[derive(Default)]
pub struct Sample {
    pub gpu: Gpu,
    pub app: Option<Timing>,
    pub cpu: Option<Cpu>,
    pub cpu_temperature: Option<i32>,
    pub ram: Option<u8>,
}

pub fn sample() -> Sample {
    Sample {
        app: query("kanso-media/performance").as_ref().and_then(timing),
        cpu: fs::read_to_string("/proc/stat")
            .ok()
            .as_deref()
            .and_then(Cpu::parse),
        cpu_temperature: cpu_temperature(std::path::Path::new("/sys/class/hwmon")),
        ram: fs::read_to_string("/proc/meminfo")
            .ok()
            .as_deref()
            .and_then(memory),
        gpu: gpu(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_sensors_prefer_die_and_ignore_unrelated_devices() {
        let root = tempfile::tempdir().unwrap();
        let sensor = |id: &str, name: &str, temp: &str| {
            let dir = root.path().join(id);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("name"), name).unwrap();
            fs::write(dir.join("temp1_input"), temp).unwrap();
            dir
        };
        sensor("hwmon0", "amdgpu", "90000");
        let intel = sensor("hwmon1", "coretemp", "200000");
        assert_eq!(cpu_temperature(root.path()), None);
        let amd = sensor("hwmon2", "k10temp\n", "62500\n");
        fs::write(amd.join("temp2_input"), "51000").unwrap();
        assert_eq!(cpu_temperature(root.path()), Some(63));
        fs::write(amd.join("temp2_label"), "Tdie\n").unwrap();
        assert_eq!(cpu_temperature(root.path()), Some(51));
        fs::write(intel.join("temp1_input"), "59000").unwrap();
        assert_eq!(cpu_temperature(root.path()), Some(59));
        fs::write(amd.join("temp2_input"), "bad").unwrap();
        assert_eq!(cpu_temperature(root.path()), Some(63));
    }

    #[test]
    fn use_cpu_deltas_and_available_memory() {
        let before = Cpu::parse("cpu   10 0 20 50 20 0 0 0 10").unwrap();
        let now = Cpu::parse("cpu 30 0 25 100 45 0 0 0 15").unwrap();
        assert_eq!(now.usage(before), Some(25));
        assert_eq!(now.usage(now), None);
        assert_eq!(memory("MemTotal: 1000 kB\nMemAvailable: 300 kB"), Some(70));
        assert_eq!(memory("MemTotal: 1000 kB"), None);
    }
    #[test]
    fn only_report_observed_app_timings() {
        use serde_json::json;
        assert!(timing(&json!({"result": "ok","view-id":1})).is_none());
        assert!(timing(&json!({"fps": 60,"ms":0})).is_none());
        assert_eq!(
            timing(&json!({"fps": 50,"ms":20})),
            Some(Timing { fps: 50., ms: 20. })
        );
    }
    #[test]
    fn bad_or_unavailable_sensors_stay_empty() {
        assert_eq!(Gpu::from_text("N/A", "500"), Gpu::default());
        assert_eq!(Gpu::from_text("66", " 41 ").temperature, Some(41));
        assert_eq!(Gpu::from_text("19.0", " 48.44 ").temperature, Some(48));
        assert_eq!(Gpu::from_text("0", "-").busy, Some(0));
    }
}

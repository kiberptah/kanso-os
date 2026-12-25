//! Capture policy is resolved on the worker at session boundaries. Probing
//! other GPUs is reserved for the device picker, never a login requirement.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Encoder {
    #[default]
    Automatic,
    Cpu,
    Gpu(String),
}

fn nodes(root: &Path) -> Vec<(String, PathBuf)> {
    let mut nodes = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !name.as_encoded_bytes().starts_with(b"renderD") {
            continue;
        }
        // DRM minor numbers can change at boot. Keep the bus address.
        if let Ok(device) = entry.path().join("device").canonicalize() {
            if let Some(id) = device.file_name().and_then(|s| s.to_str()) {
                nodes.push((id.to_owned(), Path::new("/dev/dri").join(name)));
            }
        }
    }
    nodes.sort();
    nodes
}

pub fn devices() -> Vec<(Encoder, String)> {
    let mut list = vec![(Encoder::Automatic, "Automatic (recommended)".into())];
    for (id, path) in nodes(Path::new("/sys/class/drm")) {
        let Ok(probe) = Command::new("kanso-media-capture")
            .arg("probe")
            .arg(path)
            .output()
        else {
            continue;
        };
        let name = String::from_utf8_lossy(&probe.stdout);
        if probe.status.success() && !name.trim().is_empty() {
            list.push((
                Encoder::Gpu(id.clone()),
                format!("{} · {}", name.trim(), id.trim_start_matches("0000:")),
            ));
        }
    }
    list.push((Encoder::Cpu, "CPU · software".into()));
    list
}

impl Encoder {
    pub fn configure(&self, command: &mut Command) {
        match self {
            Self::Automatic => return,
            Self::Cpu => {
                command.env("KANSO_MEDIA_SOFTWARE", "1");
            }
            Self::Gpu(id) => {
                if let Some((_, node)) = nodes(Path::new("/sys/class/drm"))
                    .into_iter()
                    .find(|(key, _)| key == id)
                {
                    command.env("KANSO_MEDIA_RENDER_DEVICE", node);
                } else {
                    eprintln!("Kanso Media: selected GPU unavailable, using automatic selection");
                }
            }
        }
        command.env_remove("KANSO_MEDIA_VAAPI_DEVICE");
    }
}

pub fn on_battery() -> bool {
    discharging(Path::new("/sys/class/power_supply"))
}

fn discharging(root: &Path) -> bool {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let read = |name: &str| fs::read_to_string(entry.path().join(name)).unwrap_or_default();
            read("type").trim() == "Battery"
                && read("scope").trim() != "Device"
                && read("status").trim() == "Discharging"
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn battery_ignores_peripherals_and_charging() {
        let root = tempfile::tempdir().unwrap();
        let battery = root.path().join("BAT0");
        fs::create_dir(&battery).unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        fs::write(battery.join("status"), "Discharging\n").unwrap();
        fs::write(battery.join("scope"), "Device\n").unwrap();
        assert!(!discharging(root.path()));
        fs::write(battery.join("scope"), "System\n").unwrap();
        assert!(discharging(root.path()));
        fs::write(battery.join("status"), "Charging\n").unwrap();
        assert!(!discharging(root.path()));
    }

    #[test]
    fn drm_renumbering_preserves_identity() {
        let root = tempfile::tempdir().unwrap();
        let pci = root.path().join("0000:10:00.0");
        fs::create_dir(&pci).unwrap();
        let node = root.path().join("renderD128");
        fs::create_dir(&node).unwrap();
        std::os::unix::fs::symlink(pci, node.join("device")).unwrap();
        let id = nodes(root.path())[0].0.clone();
        fs::rename(node, root.path().join("renderD130")).unwrap();
        assert_eq!(
            nodes(root.path()),
            [(id, PathBuf::from("/dev/dri/renderD130"))]
        );
    }
}

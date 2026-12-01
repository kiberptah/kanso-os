use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

pub const MIN_ROOT_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
pub const MIN_ESP_FREE_BYTES: u64 = 250 * 1024 * 1024; // 250 MiB on 2 GB ESP

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceCheck {
    pub mount_point: String,
    pub avail_bytes: u64,
    pub total_bytes: u64,
    pub min_required_bytes: u64,
    pub ok: bool,
}

impl SpaceCheck {
    pub fn avail_gib(&self) -> f64 {
        self.avail_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    }

    pub fn total_gib(&self) -> f64 {
        self.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    }

    pub fn avail_mib(&self) -> f64 {
        self.avail_bytes as f64 / (1024.0 * 1024.0)
    }

    pub fn used_fraction(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        let used = self.total_bytes.saturating_sub(self.avail_bytes);
        (used as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpaceReport {
    pub root: SpaceCheck,
    pub esp: Option<SpaceCheck>,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPackage {
    pub name: String,
    pub old_version: String,
    pub new_version: String,
    pub requires_reboot: bool,
    pub is_keyring: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Scheduled,
    Security,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub version: String,
    pub snapshot_date: String,
    pub channel: UpdateChannel,
    pub summary: String,
    #[serde(default)]
    pub highlights: Vec<String>,
    #[serde(default)]
    pub security_advisories: Vec<String>,
    #[serde(default)]
    pub requires_reboot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckReport {
    pub os_name: String,
    pub snapshot_date: Option<String>,
    pub repo_order: Vec<String>,
    pub kanso_above_extra: bool,
    pub space: DiskSpaceReport,
    pub pending: Vec<PendingPackage>,
    pub reboot_required: bool,
    pub keyring_update_needed: bool,
    pub check_method: String,
    pub warnings: Vec<String>,
    pub release_manifest: Option<ReleaseManifest>,
}

/// Pure space-guard evaluator for `/` and `/boot` (2 GB ESP).
pub fn evaluate_space_guard(
    root_avail: u64,
    root_total: u64,
    esp: Option<(String, u64, u64)>,
) -> DiskSpaceReport {
    let root = SpaceCheck {
        mount_point: "/".to_string(),
        avail_bytes: root_avail,
        total_bytes: root_total,
        min_required_bytes: MIN_ROOT_FREE_BYTES,
        ok: root_avail >= MIN_ROOT_FREE_BYTES,
    };
    let esp_check = esp.map(|(mount_point, avail, total)| SpaceCheck {
        mount_point,
        avail_bytes: avail,
        total_bytes: total,
        min_required_bytes: MIN_ESP_FREE_BYTES,
        ok: avail >= MIN_ESP_FREE_BYTES,
    });
    let ok = root.ok && esp_check.as_ref().map(|e| e.ok).unwrap_or(true);
    DiskSpaceReport {
        root,
        esp: esp_check,
        ok,
    }
}

pub fn statvfs_bytes(path: &Path) -> Option<(u64, u64)> {
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is a valid NUL-terminated path and `stat` points to valid memory.
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: `statvfs` returned 0, so `stat` is initialized.
    let s = unsafe { stat.assume_init() };
    let frsize = s.f_frsize;
    let avail = s.f_bavail.saturating_mul(frsize);
    let total = s.f_blocks.saturating_mul(frsize);
    Some((avail, total))
}

pub fn probe_disk_space() -> DiskSpaceReport {
    let (root_avail, root_total) = statvfs_bytes(Path::new("/")).unwrap_or((0, 0));
    let esp_candidate = [Path::new("/boot"), Path::new("/efi")]
        .into_iter()
        .find(|p| p.is_dir())
        .and_then(|p| {
            let (avail, total) = statvfs_bytes(p)?;
            Some((p.display().to_string(), avail, total))
        });
    evaluate_space_guard(root_avail, root_total, esp_candidate)
}

pub fn package_requires_reboot(pkg_name: &str) -> bool {
    matches!(
        pkg_name,
        "linux"
            | "linux-lts"
            | "wayfire"
            | "mesa"
            | "systemd"
            | "systemd-libs"
            | "glibc"
            | "dbus"
            | "dbus-broker"
    ) || pkg_name.starts_with("nvidia")
        || pkg_name.starts_with("wlroots")
        || pkg_name.starts_with("linux-firmware")
}

/// Parses standard `checkupdates` / `pacman -Qu` lines: `pkgname old_ver -> new_ver`.
pub fn parse_checkupdates_output(stdout: &str) -> Vec<PendingPackage> {
    let mut pkgs = Vec::new();
    for raw in stdout.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 4 && parts[2] == "->" {
            let name = parts[0].to_string();
            let requires_reboot = package_requires_reboot(&name);
            let is_keyring = name == "archlinux-keyring" || name == "kanso-keyring";
            pkgs.push(PendingPackage {
                name,
                old_version: parts[1].to_string(),
                new_version: parts[3].to_string(),
                requires_reboot,
                is_keyring,
            });
        }
    }
    pkgs
}

pub fn parse_mirrorlist_snapshot_date(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.find("archive.archlinux.org/repos/") {
            let after = &trimmed[idx + "archive.archlinux.org/repos/".len()..];
            let segs: Vec<&str> = after.split('/').collect();
            if segs.len() >= 3 && segs[0].len() == 4 && segs[1].len() == 2 && segs[2].len() == 2 {
                return Some(format!("{}/{}/{}", segs[0], segs[1], segs[2]));
            }
        }
        if let Some(rest) = trimmed.strip_prefix("# Pinned snapshot date:") {
            let val = rest.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

pub fn parse_os_pretty_name(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("PRETTY_NAME=") {
            return Some(rest.trim_matches('"').trim_matches('\'').to_string());
        }
    }
    None
}

pub fn check_kanso_above_extra(repos: &[String]) -> bool {
    let kanso_idx = repos.iter().position(|r| r == "kanso");
    let extra_idx = repos.iter().position(|r| r == "extra");
    match (kanso_idx, extra_idx) {
        (Some(k), Some(e)) => k < e,
        _ => false,
    }
}

pub fn parse_release_manifest_json(raw: &str) -> Result<ReleaseManifest, serde_json::Error> {
    serde_json::from_str(raw)
}

/// Runs a safe, non-mutating staged update check (never invokes `pacman -Sy <pkg>`).
pub fn run_update_check(paths: &KansoPaths) -> UpdateCheckReport {
    let os_name = fs::read_to_string(paths.os_release())
        .ok()
        .and_then(|s| parse_os_pretty_name(&s))
        .unwrap_or_else(|| "Kanso OS".to_string());

    let snapshot_date = fs::read_to_string(paths.kanso_mirrorlist())
        .ok()
        .and_then(|s| parse_mirrorlist_snapshot_date(&s));

    let mut warnings = Vec::new();
    let repo_order = Command::new("pacman-conf")
        .arg("--repo-list")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let kanso_above_extra = check_kanso_above_extra(&repo_order);
    if !repo_order.is_empty() && !kanso_above_extra {
        warnings.push(
            "Repository priority warning: [kanso] is not prioritized above [extra] in pacman.conf."
                .to_string(),
        );
    }

    let space = probe_disk_space();
    if !space.root.ok {
        warnings.push(format!(
            "Low root disk space: {:.2} GiB free (minimum {:.1} GiB required).",
            space.root.avail_gib(),
            MIN_ROOT_FREE_BYTES as f64 / (1024.0 * 1024.0 * 1024.0)
        ));
    }
    if let Some(esp) = &space.esp {
        if !esp.ok {
            warnings.push(format!(
                "Low ESP ({}) space: {:.0} MiB free (minimum {} MiB required for dual kernels).",
                esp.mount_point,
                esp.avail_mib(),
                MIN_ESP_FREE_BYTES / (1024 * 1024)
            ));
        }
    }

    // Prefer `checkupdates` (syncs an isolated temp DB with zero partial-upgrade risk);
    // fall back to read-only `pacman -Qu` if `checkupdates` is unavailable or offline.
    let (pending, check_method) = match Command::new("checkupdates").output() {
        Ok(out) if out.status.code() == Some(0) => (
            parse_checkupdates_output(&String::from_utf8_lossy(&out.stdout)),
            "checkupdates".to_string(),
        ),
        Ok(out) if out.status.code() == Some(2) => {
            // `checkupdates` exits 2 when the system is already up to date.
            (Vec::new(), "checkupdates".to_string())
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !err.is_empty() {
                warnings.push(format!("checkupdates could not reach mirrors ({err}); falling back to local DB (pacman -Qu)."));
            }
            let fallback = Command::new("pacman")
                .arg("-Qu")
                .output()
                .ok()
                .map(|o| parse_checkupdates_output(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_default();
            (fallback, "pacman -Qu (local DB)".to_string())
        }
        Err(_) => {
            let fallback = Command::new("pacman")
                .arg("-Qu")
                .output()
                .ok()
                .map(|o| parse_checkupdates_output(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_default();
            (fallback, "pacman -Qu (local DB)".to_string())
        }
    };

    let reboot_required = pending.iter().any(|p| p.requires_reboot);
    let keyring_update_needed = pending.iter().any(|p| p.is_keyring);

    // Load optional local/cached Phase 1 or Phase 2 release manifest if present
    let manifest_path = paths.sys_root.join("usr/share/kanso/release-manifest.json");
    let release_manifest = fs::read_to_string(manifest_path)
        .ok()
        .and_then(|raw| parse_release_manifest_json(&raw).ok());

    UpdateCheckReport {
        os_name,
        snapshot_date,
        repo_order,
        kanso_above_extra,
        space,
        pending,
        reboot_required,
        keyring_update_needed,
        check_method,
        warnings,
        release_manifest,
    }
}

/// Returns the full non-partial upgrade command sequence executed in a terminal when the user
/// clicks "Install Updates". Never uses partial `pacman -Sy <pkg>` invocations.
pub fn build_upgrade_shell_command() -> &'static str {
    "echo '=== Kanso OS Staged System Update ==='; \
     echo 'Note: snap-pac will automatically create pre/post Btrfs snapshots.'; \
     echo; \
     sudo pacman -Syu; \
     rc=$?; \
     echo; \
     if [ $rc -eq 0 ]; then \
       echo 'Update completed cleanly. Press Enter to close...'; \
     else \
       echo \"Update exited with status $rc. Review diagnostics above and press Enter to close...\"; \
     fi; \
     read -r _"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_guard_enforces_root_and_esp_minimums() {
        let ok = evaluate_space_guard(
            10 * 1024 * 1024 * 1024,
            100 * 1024 * 1024 * 1024,
            Some(("/boot".into(), 1500 * 1024 * 1024, 2048 * 1024 * 1024)),
        );
        assert!(ok.ok);
        assert!(ok.root.ok);
        assert!(ok.esp.as_ref().unwrap().ok);

        let low_esp = evaluate_space_guard(
            10 * 1024 * 1024 * 1024,
            100 * 1024 * 1024 * 1024,
            Some(("/boot".into(), 120 * 1024 * 1024, 2048 * 1024 * 1024)),
        );
        assert!(!low_esp.ok);
        assert!(!low_esp.esp.as_ref().unwrap().ok);

        let low_root = evaluate_space_guard(
            1024 * 1024 * 1024,
            50 * 1024 * 1024 * 1024,
            Some(("/boot".into(), 1500 * 1024 * 1024, 2048 * 1024 * 1024)),
        );
        assert!(!low_root.ok);
        assert!(!low_root.root.ok);
    }

    #[test]
    fn parses_checkupdates_and_classifies_reboot_and_keyring() {
        let sample = "\
archlinux-keyring 20261101-1 -> 20261127-1
firefox 160.0-1 -> 161.0-1
nvidia-open-dkms 620.70.01-1 -> 620.73.04-1
wayfire 0.11.0-1.1 -> 0.11.0-1.2
";
        let pkgs = parse_checkupdates_output(sample);
        assert_eq!(pkgs.len(), 4);
        assert!(pkgs[0].is_keyring);
        assert!(!pkgs[0].requires_reboot);
        assert!(!pkgs[1].requires_reboot);
        assert!(pkgs[2].requires_reboot);
        assert!(pkgs[3].requires_reboot);
    }

    #[test]
    fn parses_mirrorlist_date_and_repo_priority() {
        let ml = "# Pinned snapshot date: 2026/11/27\nServer = https://archive.archlinux.org/repos/2026/11/27/$repo/os/$arch\n";
        assert_eq!(
            parse_mirrorlist_snapshot_date(ml).as_deref(),
            Some("2026/11/27")
        );
        assert!(check_kanso_above_extra(&[
            "core".into(),
            "kanso".into(),
            "extra".into(),
            "multilib".into()
        ]));
        assert!(!check_kanso_above_extra(&[
            "core".into(),
            "extra".into(),
            "kanso".into()
        ]));
    }

    #[test]
    fn parses_phase2_release_manifest_json() {
        let json = r#"{
            "version": "0.1.1",
            "snapshot_date": "2026/12/15",
            "channel": "security",
            "summary": "Kernel and OpenSSL security batch",
            "highlights": ["linux 7.3.8", "wayfire 0.11.0-1.2 full-res Acrylic noise"],
            "security_advisories": ["ASA-202612-1"],
            "requires_reboot": true
        }"#;
        let m = parse_release_manifest_json(json).unwrap();
        assert_eq!(m.channel, UpdateChannel::Security);
        assert_eq!(m.version, "0.1.1");
        assert!(m.requires_reboot);
        assert_eq!(m.security_advisories, vec!["ASA-202612-1"]);
    }
}

use crate::fs_util::write_or_plan;
use crate::ini;
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

pub const STORAGE_HELPER_PATH: &str = "/usr/lib/kanso/kanso-storage-helper";
pub const AUTOMOUNT_SERVICE: &str = "kanso-automount.service";
pub const PIN_BEGIN_MARKER: &str =
    "# >>> kanso-storage-pins (managed by kanso-storage-helper; do not edit inside this block)";
pub const PIN_END_MARKER: &str = "# <<< kanso-storage-pins";

const SYSTEM_PARTTYPES: &[&str] = &[
    // EFI System Partition
    "c12a7328-f81f-11d2-ba4b-00a0c93ec93b",
    // Microsoft Reserved Partition
    "e3c9e316-0b5c-4db8-817d-f92df00215ae",
    // Windows Recovery Environment
    "de94bba4-06d1-4d40-a16a-bfd50179d6ac",
    // Linux Swap
    "0657fd6d-a4ab-43c4-84e5-0933c84b4f4f",
    // BIOS Boot Partition
    "21686148-6449-6e6f-744e-656564454649",
];

const EXTERNAL_TRANSPORTS: &[&str] = &["usb", "ieee1394", "mmc", "sdio", "thunderbolt", "thumb"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageConfig {
    pub auto_mount: bool,
    pub quick_removal: bool,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            auto_mount: true,
            quick_removal: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedDriveEntry {
    pub uuid: String,
    pub mountpoint: String,
    pub name: String,
    pub fstype: String,
    pub options: String,
    pub is_external: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageDrive {
    pub device: String,
    pub uuid: String,
    pub label: String,
    pub model: String,
    pub fstype: String,
    pub size_bytes: u64,
    pub transport: String,
    pub is_external: bool,
    pub is_encrypted: bool,
    pub is_connected: bool,
    pub mountpoint: Option<String>,
    pub pinned_mountpoint: Option<String>,
    pub pinned_name: Option<String>,
    pub read_only: bool,
}

impl StorageDrive {
    pub fn display_name(&self) -> String {
        if !self.label.trim().is_empty() {
            return self.label.trim().to_string();
        }
        if let Some(name) = &self.pinned_name {
            if !name.trim().is_empty() {
                return name.trim().to_string();
            }
        }
        if !self.model.trim().is_empty() {
            return self.model.trim().to_string();
        }
        if !self.device.is_empty() {
            return self.device.clone();
        }
        self.uuid.clone()
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned_mountpoint.is_some()
    }

    pub fn is_mounted(&self) -> bool {
        self.mountpoint.as_deref().is_some_and(|m| !m.is_empty())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageMutationReport {
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemountReport {
    pub remounted: Vec<String>,
    pub busy: Vec<String>,
    pub failed: Vec<String>,
    pub policy_synced: bool,
    pub policy_error: Option<String>,
}

fn parse_bool(raw: Option<String>, default: bool) -> bool {
    match raw.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref v) if matches!(v.as_str(), "true" | "1" | "yes" | "on") => true,
        Some(ref v) if matches!(v.as_str(), "false" | "0" | "no" | "off") => false,
        _ => default,
    }
}

pub fn load_storage_config(paths: &KansoPaths) -> StorageConfig {
    let Ok(text) = fs::read_to_string(paths.storage_ini()) else {
        return StorageConfig::default();
    };
    StorageConfig {
        auto_mount: parse_bool(ini::get_key(&text, "storage", "auto_mount"), true),
        quick_removal: parse_bool(ini::get_key(&text, "storage", "quick_removal"), true),
    }
}

pub fn render_storage_ini(existing: Option<&str>, cfg: &StorageConfig) -> String {
    let base = existing.unwrap_or(
        "# Kanso OS — External Storage & Removable Drives Configuration\n\
         # Managed by kanso-settings (Storage & Drives) and read by kanso-automount.\n\n\
         [storage]\n",
    );
    let mut sections: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut kv = BTreeMap::new();
    kv.insert(
        "auto_mount".to_string(),
        if cfg.auto_mount { "true" } else { "false" }.to_string(),
    );
    kv.insert(
        "quick_removal".to_string(),
        if cfg.quick_removal { "true" } else { "false" }.to_string(),
    );
    sections.insert("storage".to_string(), kv);
    ini::update_sections(base, &sections, true)
}

pub fn apply_storage_config(
    paths: &KansoPaths,
    cfg: &StorageConfig,
    dry_run: bool,
) -> io::Result<StorageMutationReport> {
    let mut actions = Vec::new();
    let ini_path = paths.storage_ini();
    let existing = fs::read_to_string(&ini_path).ok();
    let rendered = render_storage_ini(existing.as_deref(), cfg);
    actions.push(write_or_plan(&ini_path, &rendered, dry_run)?);

    if paths.is_live_home() {
        if dry_run {
            actions.push(format!(
                "[DRY-RUN] systemctl --user reload-or-restart --no-block {AUTOMOUNT_SERVICE}"
            ));
        } else {
            let status = Command::new("systemctl")
                .args(["--user", "reload", AUTOMOUNT_SERVICE])
                .status();
            match status {
                Ok(st) if st.success() => {
                    actions.push(format!("[RELOADED] {AUTOMOUNT_SERVICE}"));
                }
                _ => {
                    // Best-effort start if installed and not yet running.
                    let _ = Command::new("systemctl")
                        .args(["--user", "start", "--no-block", AUTOMOUNT_SERVICE])
                        .status();
                    actions.push(format!("[SIGNALED] {AUTOMOUNT_SERVICE}"));
                }
            }
        }
    }

    Ok(StorageMutationReport { actions })
}

pub fn quick_removal_mount_options(fstype: &str, quick_removal: bool) -> Option<&'static str> {
    if !quick_removal {
        return None;
    }
    match fstype.trim().to_ascii_lowercase().as_str() {
        "vfat" => Some("flush"),
        "ext4" | "ext3" | "btrfs" => Some("dirsync,commit=1"),
        "exfat" | "ntfs" | "ntfs3" | "ext2" | "xfs" | "f2fs" => Some("dirsync"),
        _ => None,
    }
}

pub fn validate_pin_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Enter a folder name for /mnt/<Name>.".to_string());
    }
    if trimmed.len() > 64 {
        return Err("Mount name must be 64 characters or fewer.".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("Mount name cannot be '.' or '..'.".to_string());
    }
    let mut chars = trimmed.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_alphanumeric() {
        return Err("Mount name must start with a letter or number (A-Z, 0-9).".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(
            "Use only letters, numbers, hyphens (-), underscores (_), and dots (.).".to_string(),
        );
    }
    Ok(())
}

pub fn suggest_pin_name(label: &str, model: &str, uuid: &str) -> String {
    let raw = if !label.trim().is_empty() {
        label.trim()
    } else if !model.trim().is_empty() {
        model.trim()
    } else {
        uuid.trim()
    };

    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            out.push(ch);
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '/') && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }

    let cleaned = out
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(48)
        .collect::<String>();

    if validate_pin_name(&cleaned).is_ok() {
        cleaned
    } else {
        let short_uuid: String = uuid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        if short_uuid.is_empty() {
            "ExternalDrive".to_string()
        } else {
            format!("Drive-{short_uuid}")
        }
    }
}

pub fn parse_pinned_fstab_entries(fstab_text: &str) -> Vec<PinnedDriveEntry> {
    let mut inside = false;
    let mut entries = Vec::new();
    for line in fstab_text.lines() {
        let trimmed = line.trim();
        if trimmed == PIN_BEGIN_MARKER {
            inside = true;
            continue;
        }
        if trimmed == PIN_END_MARKER {
            inside = false;
            continue;
        }
        if !inside || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (entry_part, comment_part) = match trimmed.split_once('#') {
            Some((entry, comment)) => (entry.trim(), comment),
            None => (trimmed, ""),
        };
        let is_external = !comment_part
            .split_whitespace()
            .any(|tok| tok == "kanso-bus=internal");
        let parts: Vec<&str> = entry_part.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let Some(uuid) = parts[0].strip_prefix("UUID=") else {
            continue;
        };
        let mountpoint = parts[1].to_string();
        let name = Path::new(&mountpoint)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&mountpoint)
            .to_string();
        entries.push(PinnedDriveEntry {
            uuid: uuid.to_string(),
            mountpoint,
            name,
            fstype: parts[2].to_string(),
            options: parts[3].to_string(),
            is_external,
        });
    }
    entries
}

pub fn load_pinned_entries(paths: &KansoPaths) -> Vec<PinnedDriveEntry> {
    let Ok(text) = fs::read_to_string(paths.system_fstab()) else {
        return Vec::new();
    };
    parse_pinned_fstab_entries(&text)
}

pub fn format_bytes_human(bytes: u64) -> String {
    const KB: f64 = 1000.0;
    const MB: f64 = 1000.0 * 1000.0;
    const GB: f64 = 1000.0 * 1000.0 * 1000.0;
    const TB: f64 = 1000.0 * 1000.0 * 1000.0 * 1000.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Debug, Deserialize)]
struct LsblkRoot {
    #[serde(default)]
    blockdevices: Vec<LsblkNode>,
}

#[derive(Debug, Deserialize)]
struct LsblkNode {
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(rename = "type", default)]
    dev_type: String,
    #[serde(default)]
    fstype: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    vendor: Option<String>,
    #[serde(default)]
    tran: Option<String>,
    #[serde(default)]
    rm: bool,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    ro: bool,
    #[serde(default)]
    mountpoint: Option<String>,
    #[serde(default)]
    mountpoints: Vec<Option<String>>,
    #[serde(default)]
    parttype: Option<String>,
    #[serde(default)]
    children: Vec<LsblkNode>,
}

#[derive(Clone, Default)]
struct DiskContext {
    model: String,
    transport: String,
    rm: bool,
}

fn is_system_mountpoint(mp: &str) -> bool {
    let m = mp.trim();
    if m.is_empty() {
        return false;
    }
    if matches!(
        m,
        "/" | "/boot"
            | "/boot/efi"
            | "/efi"
            | "/home"
            | "/var"
            | "/var/log"
            | "/var/cache"
            | "/var/cache/pacman/pkg"
            | "/.snapshots"
            | "/usr"
            | "/etc"
            | "/opt"
            | "/srv"
            | "/nix"
            | "[SWAP]"
    ) {
        return true;
    }
    m.starts_with("/boot/")
        || m.starts_with("/efi/")
        || m.starts_with("/var/")
        || m.starts_with("/sys/")
        || m.starts_with("/proc/")
        || m.starts_with("/dev/")
}

fn is_hidden_parttype(parttype: Option<&str>) -> bool {
    let Some(pt) = parttype.map(|s| s.trim().to_ascii_lowercase()) else {
        return false;
    };
    SYSTEM_PARTTYPES.contains(&pt.as_str())
}

fn primary_mountpoint(node: &LsblkNode) -> Option<String> {
    for mp in &node.mountpoints {
        if let Some(s) = mp.as_deref() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    node.mountpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn has_any_system_mount(node: &LsblkNode) -> bool {
    if node.mountpoint.as_deref().is_some_and(is_system_mountpoint) {
        return true;
    }
    node.mountpoints
        .iter()
        .flatten()
        .any(|m| is_system_mountpoint(m))
}

fn collect_drives_recursive(
    node: &LsblkNode,
    parent_ctx: Option<&DiskContext>,
    pin_map: &HashMap<String, &PinnedDriveEntry>,
    seen_uuids: &mut HashSet<String>,
    out: &mut Vec<StorageDrive>,
) {
    // Skip virtual loop/zram/optical-empty devices.
    if matches!(node.dev_type.as_str(), "loop" | "zram" | "rom") {
        return;
    }

    let own_model = {
        let vendor = node.vendor.as_deref().unwrap_or("").trim();
        let model = node.model.as_deref().unwrap_or("").trim();
        if !model.is_empty() {
            model.to_string()
        } else {
            vendor.to_string()
        }
    };

    let ctx = match parent_ctx {
        Some(p) => DiskContext {
            model: if !own_model.is_empty() {
                own_model
            } else {
                p.model.clone()
            },
            transport: node
                .tran
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| p.transport.clone()),
            rm: node.rm || p.rm,
        },
        None => DiskContext {
            model: own_model,
            transport: node
                .tran
                .as_deref()
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default(),
            rm: node.rm,
        },
    };

    if !node.children.is_empty() {
        for child in &node.children {
            collect_drives_recursive(child, Some(&ctx), pin_map, seen_uuids, out);
        }
        return;
    }

    let fstype = node.fstype.as_deref().unwrap_or("").trim().to_string();
    if fstype.is_empty()
        || matches!(
            fstype.as_str(),
            "swap" | "LVM2_member" | "linux_raid_member"
        )
    {
        return;
    }

    if has_any_system_mount(node) || is_hidden_parttype(node.parttype.as_deref()) {
        return;
    }

    let uuid = node.uuid.as_deref().unwrap_or("").trim().to_string();
    if uuid.is_empty() {
        return;
    }

    let is_external = ctx.rm || EXTERNAL_TRANSPORTS.contains(&ctx.transport.as_str());

    let pin = pin_map.get(&uuid).copied();
    let is_encrypted = fstype == "crypto_LUKS";
    let device = node
        .path
        .clone()
        .unwrap_or_else(|| format!("/dev/{}", node.name));
    seen_uuids.insert(uuid.clone());

    out.push(StorageDrive {
        device,
        uuid,
        label: node.label.as_deref().unwrap_or("").trim().to_string(),
        model: ctx.model,
        fstype,
        size_bytes: node.size.unwrap_or(0),
        transport: ctx.transport,
        is_external,
        is_encrypted,
        is_connected: true,
        mountpoint: primary_mountpoint(node),
        pinned_mountpoint: pin.map(|p| p.mountpoint.clone()),
        pinned_name: pin.map(|p| p.name.clone()),
        read_only: node.ro,
    });
}

pub fn parse_lsblk_json(
    json_text: &str,
    pins: &[PinnedDriveEntry],
) -> Result<Vec<StorageDrive>, String> {
    let parsed: LsblkRoot = serde_json::from_str(json_text)
        .map_err(|e| format!("Failed to parse lsblk output: {e}"))?;
    let pin_map: HashMap<String, &PinnedDriveEntry> =
        pins.iter().map(|p| (p.uuid.clone(), p)).collect();
    let mut seen_uuids = HashSet::new();
    let mut drives = Vec::new();

    for node in &parsed.blockdevices {
        collect_drives_recursive(node, None, &pin_map, &mut seen_uuids, &mut drives);
    }

    // Append currently-unplugged pinned drives so users can see or unpin them anytime.
    for pin in pins {
        if !seen_uuids.contains(&pin.uuid) {
            drives.push(StorageDrive {
                device: String::new(),
                uuid: pin.uuid.clone(),
                label: pin.name.clone(),
                model: String::new(),
                fstype: pin.fstype.clone(),
                size_bytes: 0,
                transport: if pin.is_external {
                    "usb".to_string()
                } else {
                    String::new()
                },
                is_external: pin.is_external,
                is_encrypted: false,
                is_connected: false,
                mountpoint: None,
                pinned_mountpoint: Some(pin.mountpoint.clone()),
                pinned_name: Some(pin.name.clone()),
                read_only: false,
            });
        }
    }

    // Sort: external first, then pinned, then mounted, then display name.
    drives.sort_by(|a, b| {
        b.is_external
            .cmp(&a.is_external)
            .then_with(|| b.is_pinned().cmp(&a.is_pinned()))
            .then_with(|| b.is_connected.cmp(&a.is_connected))
            .then_with(|| b.is_mounted().cmp(&a.is_mounted()))
            .then_with(|| {
                a.display_name()
                    .to_ascii_lowercase()
                    .cmp(&b.display_name().to_ascii_lowercase())
            })
    });

    Ok(drives)
}

pub fn discover_drives(paths: &KansoPaths) -> Result<Vec<StorageDrive>, String> {
    let pins = load_pinned_entries(paths);
    let output = Command::new("lsblk")
        .args([
            "-J",
            "-b",
            "-o",
            "NAME,PATH,TYPE,FSTYPE,UUID,LABEL,MODEL,VENDOR,TRAN,RM,SIZE,RO,MOUNTPOINT,MOUNTPOINTS,PKNAME,PARTTYPE",
        ])
        .output()
        .map_err(|e| format!("Failed to run lsblk: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "lsblk exited with a non-zero status.".to_string()
        } else {
            stderr
        });
    }
    let json = String::from_utf8_lossy(&output.stdout);
    parse_lsblk_json(&json, &pins)
}

pub fn query_automount_service_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", AUTOMOUNT_SERVICE])
        .status()
        .is_ok_and(|s| s.success())
}

pub fn mount_drive(drive: &StorageDrive, quick_removal: bool) -> Result<String, String> {
    if !drive.is_connected || drive.device.is_empty() {
        return Err("Drive is not currently connected.".to_string());
    }
    if drive.is_encrypted {
        return Err(
            "Encrypted drives must be unlocked via Thunar so you can enter the passphrase."
                .to_string(),
        );
    }

    let opts = if drive.is_pinned() || !drive.is_external {
        None
    } else {
        quick_removal_mount_options(&drive.fstype, quick_removal)
    };

    let run = |extra_opts: Option<&str>| -> io::Result<std::process::Output> {
        let mut cmd = Command::new("udisksctl");
        cmd.args(["mount", "-b", &drive.device]);
        if let Some(o) = extra_opts {
            cmd.args(["-o", o]);
        }
        cmd.output()
    };

    let output = run(opts).map_err(|e| format!("Failed to run udisksctl: {e}"))?;
    if output.status.success() {
        let msg = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok(if msg.is_empty() {
            format!("Mounted {}", drive.display_name())
        } else {
            msg
        });
    }

    // Retry once without custom Quick Removal options if driver rejected an option.
    if opts.is_some() {
        if let Ok(retry) = run(None) {
            if retry.status.success() {
                let msg = String::from_utf8_lossy(&retry.stdout).trim().to_string();
                return Ok(if msg.is_empty() {
                    format!("Mounted {}", drive.display_name())
                } else {
                    msg
                });
            }
        }
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        format!("Failed to mount {}", drive.display_name())
    } else {
        stderr
    })
}

pub fn unmount_drive(drive: &StorageDrive) -> Result<String, String> {
    if !drive.is_connected || drive.device.is_empty() {
        return Err("Drive is not currently connected.".to_string());
    }
    let output = Command::new("udisksctl")
        .args(["unmount", "-b", &drive.device])
        .output()
        .map_err(|e| format!("Failed to run udisksctl: {e}"))?;
    if output.status.success() {
        let msg = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(if msg.is_empty() {
            format!("Safely unmounted {}", drive.display_name())
        } else {
            msg
        })
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.to_ascii_lowercase().contains("busy")
            || stderr.to_ascii_lowercase().contains("target is busy")
        {
            Err(format!(
                "{} is currently in use. Close open files or folders and try again.",
                drive.display_name()
            ))
        } else if stderr.is_empty() {
            Err(format!("Failed to unmount {}", drive.display_name()))
        } else {
            Err(stderr)
        }
    }
}

pub fn eject_drive(drive: &StorageDrive) -> Result<String, String> {
    let unmount_msg = unmount_drive(drive)?;
    if !drive.is_external {
        return Ok(unmount_msg);
    }
    // Best-effort power-off for external drives; UDisks2 refuses if sibling partitions
    // remain mounted or if CanPowerOff=false, in which case unmount already succeeded.
    if let Ok(output) = Command::new("udisksctl")
        .args(["power-off", "-b", &drive.device])
        .output()
    {
        if output.status.success() {
            return Ok(format!(
                "Safely ejected {} (powered off — safe to unplug).",
                drive.display_name()
            ));
        }
    }
    Ok(unmount_msg)
}

pub fn open_mountpoint_in_file_manager(mountpoint: &str) -> Result<(), String> {
    let mp = mountpoint.trim();
    if mp.is_empty() {
        return Err("Drive is not mounted.".to_string());
    }
    Command::new("thunar")
        .arg(mp)
        .spawn()
        .or_else(|_| Command::new("xdg-open").arg(mp).spawn())
        .map(|_| ())
        .map_err(|e| format!("Failed to open file manager: {e}"))
}

fn run_pkexec_storage_helper(args: &[String]) -> Result<String, String> {
    if !Path::new(STORAGE_HELPER_PATH).is_file() {
        return Err(format!(
            "Storage helper not installed at {STORAGE_HELPER_PATH}."
        ));
    }
    let output = Command::new("pkexec")
        .arg(STORAGE_HELPER_PATH)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to invoke pkexec: {e}"))?;

    if output.status.success() {
        let msg = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(msg)
    } else {
        let code = output.status.code().unwrap_or(1);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if code == 126 || code == 127 {
            Err("Authentication cancelled or polkit unavailable.".to_string())
        } else if stderr.is_empty() {
            Err(format!("Storage helper failed (exit {code})."))
        } else {
            Err(stderr)
        }
    }
}

pub fn build_pin_helper_args(
    uuid: &str,
    name: &str,
    fstype: &str,
    uid: u32,
    gid: u32,
    is_external: bool,
    quick_removal: bool,
) -> Vec<String> {
    let effective_qr = is_external && quick_removal;
    vec![
        "pin".to_string(),
        "--uuid".to_string(),
        uuid.trim().to_string(),
        "--name".to_string(),
        name.trim().to_string(),
        "--fstype".to_string(),
        fstype.trim().to_string(),
        "--uid".to_string(),
        uid.to_string(),
        "--gid".to_string(),
        gid.to_string(),
        "--external".to_string(),
        if is_external { "1" } else { "0" }.to_string(),
        "--quick-removal".to_string(),
        if effective_qr { "1" } else { "0" }.to_string(),
    ]
}

pub fn run_pkexec_pin_drive(
    uuid: &str,
    name: &str,
    fstype: &str,
    is_external: bool,
    quick_removal: bool,
) -> Result<String, String> {
    validate_pin_name(name)?;
    let uid = unsafe { libc::getuid() };
    let gid = unsafe { libc::getgid() };
    let args = build_pin_helper_args(uuid, name, fstype, uid, gid, is_external, quick_removal);
    run_pkexec_storage_helper(&args)
}

pub fn run_pkexec_unpin_drive(uuid: &str) -> Result<String, String> {
    let args = vec![
        "unpin".to_string(),
        "--uuid".to_string(),
        uuid.trim().to_string(),
    ];
    run_pkexec_storage_helper(&args)
}

pub fn run_pkexec_sync_policy(quick_removal: bool, remount_pinned: bool) -> Result<String, String> {
    let mut args = vec![
        "sync-policy".to_string(),
        "--quick-removal".to_string(),
        if quick_removal { "1" } else { "0" }.to_string(),
    ];
    if remount_pinned {
        args.push("--remount".to_string());
    }
    run_pkexec_storage_helper(&args)
}

/// Parses `remounted:<mnt>`, `busy:<mnt>`, and `failed:<mnt>` status lines emitted by
/// `kanso-storage-helper sync-policy --remount`, mapping mountpoints to drive display names.
pub fn parse_sync_policy_remount_output(
    stdout: &str,
    drives: &[StorageDrive],
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mount_to_name: HashMap<&str, String> = drives
        .iter()
        .filter_map(|d| {
            d.pinned_mountpoint
                .as_deref()
                .map(|mp| (mp, d.display_name()))
        })
        .collect();
    let label_for = |mnt: &str| -> String {
        mount_to_name
            .get(mnt)
            .cloned()
            .unwrap_or_else(|| mnt.to_string())
    };

    let mut remounted = Vec::new();
    let mut busy = Vec::new();
    let mut failed = Vec::new();

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if let Some(mnt) = line.strip_prefix("remounted:") {
            let mnt = mnt.trim();
            if !mnt.is_empty() {
                remounted.push(label_for(mnt));
            }
        } else if let Some(mnt) = line.strip_prefix("busy:") {
            let mnt = mnt.trim();
            if !mnt.is_empty() {
                busy.push(label_for(mnt));
            }
        } else if let Some(mnt) = line.strip_prefix("failed:") {
            let mnt = mnt.trim();
            if !mnt.is_empty() {
                failed.push(format!("{}: failed to remount", label_for(mnt)));
            }
        }
    }

    (remounted, busy, failed)
}

/// Remounts currently mounted external (and pinned) drives so a Quick Removal toggle takes effect
/// immediately. Unpinned external drives remount passwordlessly via `udisksctl`; if pinned drives
/// exist, invokes `kanso-storage-helper sync-policy` to update `/etc/fstab` and remount mounted pins.
pub fn remount_connected_drives(paths: &KansoPaths, quick_removal: bool) -> RemountReport {
    let mut report = RemountReport::default();
    let drives = match discover_drives(paths) {
        Ok(d) => d,
        Err(err) => {
            report.failed.push(err);
            return report;
        }
    };

    let mut has_mounted_pinned = false;
    let mut has_any_pinned = false;

    for drive in &drives {
        if drive.is_pinned() {
            if drive.is_external {
                has_any_pinned = true;
                if drive.is_connected && drive.is_mounted() {
                    has_mounted_pinned = true;
                }
            }
            continue;
        }
        if !drive.is_external || !drive.is_connected || !drive.is_mounted() || drive.is_encrypted {
            continue;
        }

        let name = drive.display_name();
        match unmount_drive(drive) {
            Ok(_) => match mount_drive(drive, quick_removal) {
                Ok(_) => report.remounted.push(name),
                Err(err) => report.failed.push(format!("{name}: {err}")),
            },
            Err(err) => {
                if err.to_ascii_lowercase().contains("in use")
                    || err.to_ascii_lowercase().contains("busy")
                {
                    report.busy.push(name);
                } else {
                    report.failed.push(format!("{name}: {err}"));
                }
            }
        }
    }

    if has_any_pinned {
        match run_pkexec_sync_policy(quick_removal, has_mounted_pinned) {
            Ok(stdout) => {
                report.policy_synced = true;
                if has_mounted_pinned {
                    let (pin_remounted, pin_busy, pin_failed) =
                        parse_sync_policy_remount_output(&stdout, &drives);
                    report.remounted.extend(pin_remounted);
                    report.busy.extend(pin_busy);
                    report.failed.extend(pin_failed);
                }
            }
            Err(err) => {
                report.policy_error = Some(err);
            }
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn storage_config_defaults_and_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoPaths::new(tmp.path().join("home"), tmp.path().join("sys"));
        assert_eq!(
            load_storage_config(&paths),
            StorageConfig {
                auto_mount: true,
                quick_removal: true,
            }
        );

        let custom = StorageConfig {
            auto_mount: false,
            quick_removal: true,
        };
        let dry = apply_storage_config(&paths, &custom, true).unwrap();
        assert!(dry.actions.iter().any(|a| a.starts_with("[DRY-RUN]")));
        assert!(!paths.storage_ini().exists());

        apply_storage_config(&paths, &custom, false).unwrap();
        assert_eq!(load_storage_config(&paths), custom);
    }

    #[test]
    fn validate_and_suggest_pin_names() {
        assert!(validate_pin_name("Games_SSD").is_ok());
        assert!(validate_pin_name("Music-and-Stuff").is_ok());
        assert!(validate_pin_name("").is_err());
        assert!(validate_pin_name("..").is_err());
        assert!(validate_pin_name("bad/name").is_err());
        assert!(validate_pin_name("has space").is_err());
        assert!(validate_pin_name("-leading-dash").is_err());

        assert_eq!(
            suggest_pin_name("Music and Stuff", "Samsung", "ABCD-1234"),
            "Music-and-Stuff"
        );
        assert_eq!(
            suggest_pin_name("   ", "Samsung T7", "ABCD-1234"),
            "Samsung-T7"
        );
        assert_eq!(
            suggest_pin_name("", "", "0872DD0672DCFA00"),
            "0872DD0672DCFA00"
        );
        assert_eq!(suggest_pin_name("!!!", "", "a1b2-c3d4"), "Drive-a1b2c3d4");
    }

    #[test]
    fn parse_fenced_fstab_pins() {
        let fstab = format!(
            "UUID=root-1 / btrfs rw 0 0\n\n{PIN_BEGIN_MARKER}\n\
             UUID=1111-2222 /mnt/Games ext4 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev,dirsync,commit=1 0 0\n\
             UUID=3333-4444 /mnt/Backup ntfs3 nofail,x-gvfs-show,users,exec,nosuid,nodev,uid=1000,gid=1000,dirsync 0 0\n\
             UUID=5555-6666 /mnt/InternalData ext4 nofail,x-systemd.device-timeout=3s,x-gvfs-show,users,exec,nosuid,nodev 0 0 # kanso-bus=internal\n\
             {PIN_END_MARKER}\n"
        );
        let pins = parse_pinned_fstab_entries(&fstab);
        assert_eq!(pins.len(), 3);
        assert_eq!(pins[0].uuid, "1111-2222");
        assert_eq!(pins[0].mountpoint, "/mnt/Games");
        assert_eq!(pins[0].name, "Games");
        assert!(pins[0].is_external);
        assert_eq!(pins[1].uuid, "3333-4444");
        assert_eq!(pins[1].fstype, "ntfs3");
        assert!(pins[1].is_external);
        assert_eq!(pins[2].uuid, "5555-6666");
        assert_eq!(pins[2].mountpoint, "/mnt/InternalData");
        assert!(!pins[2].is_external);
    }

    #[test]
    fn build_pin_helper_args_scopes_quick_removal_to_external_drives() {
        let ext_args = build_pin_helper_args("U1", "Games", "ext4", 1000, 1000, true, true);
        assert!(ext_args.windows(2).any(|w| w == ["--external", "1"]));
        assert!(ext_args.windows(2).any(|w| w == ["--quick-removal", "1"]));

        let int_args = build_pin_helper_args("U2", "NVMeData", "ext4", 1000, 1000, false, true);
        assert!(int_args.windows(2).any(|w| w == ["--external", "0"]));
        assert!(int_args.windows(2).any(|w| w == ["--quick-removal", "0"]));
    }

    #[test]
    fn parse_lsblk_filters_system_partitions_and_merges_unplugged_pins() {
        let json = r#"{
          "blockdevices": [
            {
              "name": "sdb", "path": "/dev/sdb", "type": "disk", "tran": "sata",
              "rm": false, "hotplug": false, "model": "OS SSD", "size": 500000000000,
              "children": [
                {
                  "name": "sdb1", "path": "/dev/sdb1", "type": "part", "fstype": "vfat",
                  "uuid": "EFI-1", "size": 2147483648, "mountpoints": ["/boot"],
                  "parttype": "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
                },
                {
                  "name": "sdb2", "path": "/dev/sdb2", "type": "part", "fstype": "btrfs",
                  "uuid": "ROOT-1", "size": 400000000000, "mountpoints": ["/", "/home", "/var/log"]
                }
              ]
            },
            {
              "name": "sdc", "path": "/dev/sdc", "type": "disk", "tran": "usb",
              "rm": false, "hotplug": true, "model": "External SSD", "size": 1000000000000,
              "children": [
                {
                  "name": "sdc1", "path": "/dev/sdc1", "type": "part", "fstype": "ntfs",
                  "uuid": "USB-1", "label": "Music and Stuff", "size": 1000000000000,
                  "mountpoints": ["/run/media/test/Music and Stuff"]
                }
              ]
            },
            {
              "name": "sda", "path": "/dev/sda", "type": "disk", "tran": "sata",
              "rm": false, "hotplug": false, "model": "Samsung 870 EVO", "size": 1000000000000,
              "children": [
                {
                  "name": "sda2", "path": "/dev/sda2", "type": "part", "fstype": "ntfs",
                  "uuid": "DATA-1", "label": "Sync", "size": 1000000000000,
                  "mountpoints": ["/run/media/test/Sync"]
                }
              ]
            }
          ]
        }"#;

        let pins = vec![PinnedDriveEntry {
            uuid: "UNPLUGGED-9".to_string(),
            mountpoint: "/mnt/Backup".to_string(),
            name: "Backup".to_string(),
            fstype: "ext4".to_string(),
            options: "nofail".to_string(),
            is_external: true,
        }];

        let drives = parse_lsblk_json(json, &pins).unwrap();
        assert_eq!(drives.len(), 3);
        // External pinned/connected first, then internal data drive last.
        assert_eq!(drives[0].uuid, "UNPLUGGED-9");
        assert!(drives[0].is_pinned());
        assert!(!drives[0].is_connected);

        assert_eq!(drives[1].uuid, "USB-1");
        assert!(drives[1].is_external);
        assert_eq!(drives[1].model, "External SSD");
        assert_eq!(
            drives[1].mountpoint.as_deref(),
            Some("/run/media/test/Music and Stuff")
        );

        assert_eq!(drives[2].uuid, "DATA-1");
        assert!(!drives[2].is_external);
        assert_eq!(drives[2].label, "Sync");
    }

    #[test]
    fn quick_removal_options_mapping() {
        assert_eq!(quick_removal_mount_options("vfat", true), Some("flush"));
        assert_eq!(
            quick_removal_mount_options("ext4", true),
            Some("dirsync,commit=1")
        );
        assert_eq!(
            quick_removal_mount_options("btrfs", true),
            Some("dirsync,commit=1")
        );
        assert_eq!(quick_removal_mount_options("ntfs", true), Some("dirsync"));
        assert_eq!(quick_removal_mount_options("exfat", true), Some("dirsync"));
        assert_eq!(quick_removal_mount_options("ext4", false), None);
    }

    #[test]
    fn hotplug_internal_sata_is_not_classified_external() {
        let json = r#"{
          "blockdevices": [
            {
              "name": "sdd", "path": "/dev/sdd", "type": "disk", "tran": "sata",
              "rm": false, "hotplug": true, "model": "HotSwap Internal SATA", "size": 2000000000000,
              "children": [
                {
                  "name": "sdd1", "path": "/dev/sdd1", "type": "part", "fstype": "ext4",
                  "uuid": "SATA-HOTSWAP-1", "label": "Archive", "size": 2000000000000
                }
              ]
            }
          ]
        }"#;
        let drives = parse_lsblk_json(json, &[]).unwrap();
        assert_eq!(drives.len(), 1);
        assert!(!drives[0].is_external);
    }

    #[test]
    fn parse_sync_policy_remount_output_categorizes_remounted_busy_and_failed() {
        let drives = vec![
            StorageDrive {
                device: "/dev/sdc1".to_string(),
                uuid: "U1".to_string(),
                label: "Games SSD".to_string(),
                model: String::new(),
                fstype: "ext4".to_string(),
                size_bytes: 0,
                transport: "usb".to_string(),
                is_external: true,
                is_encrypted: false,
                is_connected: true,
                mountpoint: Some("/mnt/Games".to_string()),
                pinned_mountpoint: Some("/mnt/Games".to_string()),
                pinned_name: Some("Games".to_string()),
                read_only: false,
            },
            StorageDrive {
                device: "/dev/sdd1".to_string(),
                uuid: "U2".to_string(),
                label: "Backup HDD".to_string(),
                model: String::new(),
                fstype: "ntfs3".to_string(),
                size_bytes: 0,
                transport: "usb".to_string(),
                is_external: true,
                is_encrypted: false,
                is_connected: true,
                mountpoint: Some("/mnt/Backup".to_string()),
                pinned_mountpoint: Some("/mnt/Backup".to_string()),
                pinned_name: Some("Backup".to_string()),
                read_only: false,
            },
            StorageDrive {
                device: "/dev/sde1".to_string(),
                uuid: "U3".to_string(),
                label: "Media".to_string(),
                model: String::new(),
                fstype: "exfat".to_string(),
                size_bytes: 0,
                transport: "usb".to_string(),
                is_external: true,
                is_encrypted: false,
                is_connected: true,
                mountpoint: Some("/mnt/Media".to_string()),
                pinned_mountpoint: Some("/mnt/Media".to_string()),
                pinned_name: Some("Media".to_string()),
                read_only: false,
            },
        ];

        let stdout =
            "remounted:/mnt/Games\nbusy:/mnt/Backup\nfailed:/mnt/Media\nSynced quick_removal=0\n";
        let (remounted, busy, failed) = parse_sync_policy_remount_output(stdout, &drives);
        assert_eq!(remounted, vec!["Games SSD"]);
        assert_eq!(busy, vec!["Backup HDD"]);
        assert_eq!(failed, vec!["Media: failed to remount"]);
    }
}

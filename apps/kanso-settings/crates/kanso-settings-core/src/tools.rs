use std::env;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct ToolLauncher {
    pub label: &'static str,
    pub binary: &'static str,
    pub args: &'static [&'static str],
    pub description: &'static str,
    pub icon_name: &'static str,
}

#[derive(Debug, Clone)]
pub struct UtilityCategory {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub icon_name: &'static str,
    pub tools: &'static [ToolLauncher],
}

pub const UTILITY_CATEGORIES: &[UtilityCategory] = &[
    UtilityCategory {
        id: "displays",
        title: "Displays",
        subtitle: "Monitor arrangement, resolution, refresh rate, scaling, and hotplug profiles.",
        icon_name: "video-display-symbolic",
        tools: &[ToolLauncher {
            label: "Open Display Layout (wdisplays)",
            binary: "wdisplays",
            args: &[],
            description: "Arrange multiple monitors, adjust resolution/refresh rate, and scale outputs via wlr-output-management.",
            icon_name: "video-display-symbolic",
        }],
    },
    UtilityCategory {
        id: "sound",
        title: "Sound",
        subtitle: "PipeWire output devices, microphones, per-app volume, and audio profiles.",
        icon_name: "audio-volume-high-symbolic",
        tools: &[ToolLauncher {
            label: "Open Volume Control (pavucontrol)",
            binary: "pavucontrol",
            args: &[],
            description: "Manage PipeWire sinks, sources, HDMI/DP audio outputs, and per-application streams.",
            icon_name: "audio-volume-high-symbolic",
        }],
    },
    UtilityCategory {
        id: "network",
        title: "Network",
        subtitle: "Wi-Fi, Ethernet, VPN tunnels, DNS, and NetworkManager connection profiles.",
        icon_name: "network-wireless-symbolic",
        tools: &[ToolLauncher {
            label: "Open Network Connections",
            binary: "nm-connection-editor",
            args: &[],
            description: "Configure Wi-Fi networks, static IPs, WireGuard/OpenVPN profiles, and Ethernet settings.",
            icon_name: "network-wireless-symbolic",
        }],
    },
    UtilityCategory {
        id: "bluetooth",
        title: "Bluetooth",
        subtitle: "Pair audio headsets, keyboards, mice, and manage Bluetooth adapters.",
        icon_name: "bluetooth-active-symbolic",
        tools: &[ToolLauncher {
            label: "Open Bluetooth Manager (blueman)",
            binary: "blueman-manager",
            args: &[],
            description: "Scan, pair, trust, and connect Bluetooth devices via BlueZ.",
            icon_name: "bluetooth-active-symbolic",
        }],
    },
    UtilityCategory {
        id: "wm",
        title: "Window Manager & Keys",
        subtitle: "Wayfire plugins, animations, snapping, and 100% of Kanso OS keybindings.",
        icon_name: "preferences-desktop-keyboard-shortcuts-symbolic",
        tools: &[ToolLauncher {
            label: "Open Wayfire Config Manager (wcm)",
            binary: "wcm",
            args: &[],
            description: "Inspect and rebind all Kanso OS shortcuts, workspace layout, snapping, and compositor plugins.",
            icon_name: "preferences-desktop-keyboard-shortcuts-symbolic",
        }],
    },
    UtilityCategory {
        id: "snapshots",
        title: "Snapshots & Rollback",
        subtitle: "Browse automatic snap-pac Btrfs snapshots, inspect diffs, and restore system state.",
        icon_name: "drive-harddisk-symbolic",
        tools: &[ToolLauncher {
            label: "Open Btrfs Assistant",
            binary: "btrfs-assistant",
            args: &[],
            description: "View Snapper timelines, pre/post upgrade snapshots, subvolumes, and restore previous states.",
            icon_name: "drive-harddisk-symbolic",
        }],
    },
    UtilityCategory {
        id: "theming",
        title: "Advanced GTK & Qt Theming",
        subtitle: "Fine-tune GTK3/GTK4 icons/cursors, Qt5/Qt6 palettes, and Kvantum SVG themes.",
        icon_name: "preferences-desktop-theme-symbolic",
        tools: &[
            ToolLauncher {
                label: "Open GTK Appearance (nwg-look)",
                binary: "nwg-look",
                args: &[],
                description: "Inspect and customize GTK3/GTK4 widget theme, icon set, cursor theme, and hinting.",
                icon_name: "preferences-desktop-theme-symbolic",
            },
            ToolLauncher {
                label: "Open Qt6 Configuration (qt6ct)",
                binary: "qt6ct",
                args: &[],
                description: "Configure Qt6 styles, icon themes, and font rendering without KDE System Settings.",
                icon_name: "preferences-desktop-theme-symbolic",
            },
            ToolLauncher {
                label: "Open Kvantum Manager",
                binary: "kvantummanager",
                args: &[],
                description: "Inspect and tweak KansoAcrylicDark / KansoAcrylicLight Qt SVG themes.",
                icon_name: "preferences-desktop-theme-symbolic",
            },
        ],
    },
];

pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn launch_detached(binary: &str, args: &[&str]) -> std::io::Result<()> {
    Command::new(binary)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// Returns concise, non-blocking status lines shown inside each Hardware & System category page.
pub fn probe_category_summary(category_id: &str) -> Vec<(String, String)> {
    match category_id {
        "displays" => {
            let gpu = Command::new("sh")
                .args(["-c", "lspci | grep -E 'VGA|3D|Display' | sed 's/^[^ ]* //'"])
                .output()
                .ok()
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Unknown GPU".into());
            let kanshi_cfg = env::var_os("HOME")
                .map(PathBuf::from)
                .map(|h| h.join(".config/kanshi/config").is_file())
                .unwrap_or(false);
            vec![
                ("Detected GPUs".into(), gpu),
                (
                    "Persistent Output Profiles (kanshi)".into(),
                    if kanshi_cfg {
                        "Configured (~/.config/kanshi/config)".into()
                    } else {
                        "Not configured yet — export profiles via wdisplays".into()
                    },
                ),
            ]
        }
        "sound" => {
            let pipewire = systemd_user_active("pipewire.service");
            let wireplumber = systemd_user_active("wireplumber.service");
            vec![
                ("PipeWire Audio Server".into(), pipewire),
                ("WirePlumber Session Manager".into(), wireplumber),
            ]
        }
        "network" => {
            let nm = systemd_active("NetworkManager.service");
            let active = Command::new("nmcli")
                .args([
                    "-t",
                    "-f",
                    "NAME,TYPE,DEVICE",
                    "connection",
                    "show",
                    "--active",
                ])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "None reported".into());
            vec![
                ("NetworkManager".into(), nm),
                ("Active Connections".into(), active),
            ]
        }
        "bluetooth" => {
            let bt = systemd_active("bluetooth.service");
            vec![("BlueZ Bluetooth Daemon".into(), bt)]
        }
        "wm" => vec![
            ("Compositor".into(), "Wayfire (GLES2 Acrylic)".into()),
            (
                "Keybinding Source of Truth".into(),
                "~/.config/wayfire.ini (100% GUI-rebindable in wcm)".into(),
            ),
        ],
        "snapshots" => {
            let has_root_cfg = PathBuf::from("/etc/snapper/configs/root").exists();
            let paccache = systemd_enabled("paccache.timer");
            vec![
                (
                    "Snapper Root Config".into(),
                    if has_root_cfg {
                        "Active (/etc/snapper/configs/root + snap-pac hooks)".into()
                    } else {
                        "Not initialized".into()
                    },
                ),
                ("Automatic Package Cache Pruning".into(), paccache),
            ]
        }
        "theming" => vec![
            (
                "GTK Base Theme".into(),
                "adw-gtk-theme + Kanso Acrylic CSS overlay".into(),
            ),
            (
                "Qt Theme Engine".into(),
                "qt5ct / qt6ct + Kvantum (KansoAcrylicDark / Light)".into(),
            ),
        ],
        _ => Vec::new(),
    }
}

fn systemd_active(unit: &str) -> String {
    Command::new("systemctl")
        .args(["is-active", unit])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn systemd_enabled(unit: &str) -> String {
    Command::new("systemctl")
        .args(["is-enabled", unit])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn systemd_user_active(unit: &str) -> String {
    Command::new("systemctl")
        .args(["--user", "is-active", unit])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utility_categories_cover_all_spec_launchers() {
        let binaries: Vec<&str> = UTILITY_CATEGORIES
            .iter()
            .flat_map(|c| c.tools.iter().map(|t| t.binary))
            .collect();
        for required in [
            "wdisplays",
            "pavucontrol",
            "nm-connection-editor",
            "blueman-manager",
            "wcm",
            "btrfs-assistant",
            "nwg-look",
            "qt6ct",
            "kvantummanager",
        ] {
            assert!(
                binaries.contains(&required),
                "missing SPEC launcher: {required}"
            );
        }
    }
}

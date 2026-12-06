//! Human-readable Flatpak sandbox permission classifier.
//!
//! Parses Flatpak metadata/permissions INI (`[Context]`, `[Session Bus Policy]`,
//! `[System Bus Policy]`) into concise, scannable summaries with risk severity.

use crate::ini::parse_ini;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionRisk {
    High,
    Notice,
    Safe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionItem {
    pub label: String,
    pub detail: String,
    pub risk: PermissionRisk,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxSummary {
    pub items: Vec<PermissionItem>,
    pub overall_risk: Option<PermissionRisk>,
    pub headline: String,
}

impl SandboxSummary {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Analyzes Flatpak INI metadata (`[Context]`, `[Session Bus Policy]`, `[System Bus Policy]`).
pub fn analyze_permissions_ini(raw_ini: &str) -> SandboxSummary {
    let sections = parse_ini(raw_ini);
    let mut items: Vec<PermissionItem> = Vec::new();
    let mut seen_labels: BTreeSet<String> = BTreeSet::new();

    let mut push = |label: &str, detail: String, risk: PermissionRisk| {
        if seen_labels.insert(label.to_string()) {
            items.push(PermissionItem {
                label: label.to_string(),
                detail,
                risk,
            });
        }
    };

    if let Some(ctx) = sections.get("Context") {
        // Filesystems
        if let Some(fs_raw) = ctx.get("filesystems") {
            for token in split_semicolon(fs_raw) {
                if token.starts_with('!') {
                    continue;
                }
                let (path_part, mode) = split_fs_mode(token);
                let ro = mode == Some("ro");
                match path_part {
                    "host" | "host-os" => push(
                        if ro {
                            "System files (read-only)"
                        } else {
                            "Full filesystem access"
                        },
                        format!("Can access all host files ({token})"),
                        PermissionRisk::High,
                    ),
                    "host-etc" => push(
                        "System configuration (/etc)",
                        format!("Can read host /etc configuration ({token})"),
                        PermissionRisk::Notice,
                    ),
                    "home" => push(
                        if ro {
                            "Home folder (read-only)"
                        } else {
                            "Home folder access"
                        },
                        format!("Can access files across your Home folder ({token})"),
                        if ro {
                            PermissionRisk::Notice
                        } else {
                            PermissionRisk::High
                        },
                    ),
                    "xdg-download" => push(
                        if ro {
                            "Downloads (read-only)"
                        } else {
                            "Downloads folder"
                        },
                        format!("Access to ~/Downloads ({token})"),
                        PermissionRisk::Notice,
                    ),
                    "xdg-documents" => push(
                        "Documents folder",
                        format!("Access to ~/Documents ({token})"),
                        PermissionRisk::Notice,
                    ),
                    "xdg-pictures" => push(
                        "Pictures folder",
                        format!("Access to ~/Pictures ({token})"),
                        PermissionRisk::Notice,
                    ),
                    "xdg-music" => push(
                        "Music folder",
                        format!("Access to ~/Music ({token})"),
                        PermissionRisk::Notice,
                    ),
                    "xdg-videos" => push(
                        "Videos folder",
                        format!("Access to ~/Videos ({token})"),
                        PermissionRisk::Notice,
                    ),
                    "xdg-desktop" => push(
                        "Desktop folder",
                        format!("Access to ~/Desktop ({token})"),
                        PermissionRisk::Notice,
                    ),
                    p if p.starts_with("xdg-run/pipewire")
                        || p.starts_with("xdg-run/app/")
                        || p.starts_with("xdg-run/dconf")
                        || p == "xdg-config/gtk-3.0"
                        || p == "xdg-config/gtk-4.0"
                        || p == "xdg-config/Kvantum"
                        || p == "xdg-config/fontconfig" =>
                    {
                        // Standard desktop/audio/theme integration; no alarm needed
                    }
                    p if p.starts_with("xdg-run/podman") || p.starts_with("xdg-run/docker") => {
                        push(
                            "Container runtime access",
                            format!("Can talk to host container socket ({token})"),
                            PermissionRisk::High,
                        )
                    }
                    other => {
                        let nice = other.trim_start_matches("~/");
                        push(
                            &format!("Folder: {nice}"),
                            format!("Direct filesystem access: {token}"),
                            PermissionRisk::Notice,
                        );
                    }
                }
            }
        }

        // Shared namespaces
        if let Some(shared_raw) = ctx.get("shared") {
            for token in split_semicolon(shared_raw) {
                if token == "network" {
                    push(
                        "Network",
                        "Can connect to the internet and local network".to_string(),
                        PermissionRisk::Notice,
                    );
                }
            }
        }

        // Sockets
        if let Some(sockets_raw) = ctx.get("sockets") {
            let sockets: BTreeSet<&str> = split_semicolon(sockets_raw).into_iter().collect();
            if sockets.contains("x11") && !sockets.contains("fallback-x11") {
                push(
                    "Legacy X11 display",
                    "Uses X11 socket directly instead of Wayland-first fallback".to_string(),
                    PermissionRisk::Notice,
                );
            }
            if sockets.contains("session-bus") {
                push(
                    "Full session bus",
                    "Unrestricted access to all user D-Bus services".to_string(),
                    PermissionRisk::High,
                );
            }
            if sockets.contains("system-bus") {
                push(
                    "Full system bus",
                    "Unrestricted access to system D-Bus services".to_string(),
                    PermissionRisk::High,
                );
            }
            if sockets.contains("ssh-auth") {
                push(
                    "SSH agent",
                    "Can use your SSH keys via ssh-agent".to_string(),
                    PermissionRisk::High,
                );
            }
            if sockets.contains("gpg-agent") {
                push(
                    "GPG agent",
                    "Can request signatures/decryption from gpg-agent".to_string(),
                    PermissionRisk::High,
                );
            }
            if sockets.contains("pulseaudio") {
                push(
                    "Audio",
                    "Can play and record audio via PipeWire / PulseAudio".to_string(),
                    PermissionRisk::Notice,
                );
            }
            if sockets.contains("pcsc") {
                push(
                    "Smart cards",
                    "Can communicate with PC/SC smart card readers".to_string(),
                    PermissionRisk::Notice,
                );
            }
        }

        // Devices
        if let Some(devices_raw) = ctx.get("devices") {
            for token in split_semicolon(devices_raw) {
                match token {
                    "all" => push(
                        "Host devices",
                        "Can access webcams, gamepads, USB, and GPU devices".to_string(),
                        PermissionRisk::Notice,
                    ),
                    "kvm" => push(
                        "Virtualization (KVM)",
                        "Can access hardware virtualization (/dev/kvm)".to_string(),
                        PermissionRisk::Notice,
                    ),
                    "shm" => push(
                        "Shared memory",
                        "Access to host /dev/shm shared memory".to_string(),
                        PermissionRisk::Notice,
                    ),
                    _ => {}
                }
            }
        }
    }

    // Session bus escape check
    if let Some(bus) = sections.get("Session Bus Policy") {
        for (name, policy) in bus {
            if policy == "none" {
                continue;
            }
            if name == "org.freedesktop.Flatpak" || name == "org.freedesktop.Flatpak.*" {
                push(
                    "Host command execution",
                    format!("Can spawn commands outside sandbox ({name}={policy})"),
                    PermissionRisk::High,
                );
            }
        }
    }

    // Sort highest risk first for crisp visual hierarchy
    items.sort_by(|a, b| a.risk.cmp(&b.risk).then_with(|| a.label.cmp(&b.label)));

    if items.is_empty() {
        items.push(PermissionItem {
            label: "Strict sandbox".to_string(),
            detail: "No broad host filesystem, network, or bus permissions requested.".to_string(),
            risk: PermissionRisk::Safe,
        });
    }

    let overall_risk = items.iter().map(|i| i.risk).min();
    let headline = match overall_risk {
        Some(PermissionRisk::High) => {
            let high_labels: Vec<&str> = items
                .iter()
                .filter(|i| i.risk == PermissionRisk::High)
                .take(2)
                .map(|i| i.label.as_str())
                .collect();
            format!("Broad access: {}", high_labels.join(", "))
        }
        Some(PermissionRisk::Notice) => {
            let preview: Vec<&str> = items.iter().take(3).map(|i| i.label.as_str()).collect();
            format!("Sandboxed · {}", preview.join(" · "))
        }
        Some(PermissionRisk::Safe) | None => "Strict sandbox".to_string(),
    };

    SandboxSummary {
        items,
        overall_risk,
        headline,
    }
}

fn split_semicolon(raw: &str) -> Vec<&str> {
    raw.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn split_fs_mode(token: &str) -> (&str, Option<&str>) {
    if let Some((path, mode)) = token.rsplit_once(':') {
        if matches!(mode, "ro" | "rw" | "create") {
            return (path, Some(mode));
        }
    }
    (token, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_broad_host_permissions_as_high_risk() {
        let meta = r#"
[Context]
shared=ipc;network;
sockets=wayland;fallback-x11;pulseaudio;
filesystems=host;home;
[Session Bus Policy]
org.freedesktop.Flatpak=talk
"#;
        let summary = analyze_permissions_ini(meta);
        assert_eq!(summary.overall_risk, Some(PermissionRisk::High));
        assert!(summary.headline.starts_with("Broad access:"));
        assert!(summary
            .items
            .iter()
            .any(|i| i.label == "Full filesystem access" && i.risk == PermissionRisk::High));
        assert!(summary
            .items
            .iter()
            .any(|i| i.label == "Host command execution" && i.risk == PermissionRisk::High));
    }

    #[test]
    fn classifies_standard_sandboxed_app_cleanly() {
        let meta = r#"
[Context]
shared=ipc;network;
sockets=wayland;fallback-x11;pulseaudio;
devices=dri;
filesystems=xdg-run/pipewire-0;
"#;
        let summary = analyze_permissions_ini(meta);
        assert_eq!(summary.overall_risk, Some(PermissionRisk::Notice));
        assert!(summary.headline.starts_with("Sandboxed ·"));
        assert!(summary.items.iter().any(|i| i.label == "Network"));
        assert!(summary.items.iter().any(|i| i.label == "Audio"));
    }

    #[test]
    fn reports_strict_sandbox_when_minimal() {
        let meta = r#"
[Context]
sockets=wayland;fallback-x11;
devices=dri;
"#;
        let summary = analyze_permissions_ini(meta);
        assert_eq!(summary.overall_risk, Some(PermissionRisk::Safe));
        assert_eq!(summary.headline, "Strict sandbox");
    }
}

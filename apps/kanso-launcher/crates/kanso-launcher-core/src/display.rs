//! Per-entry launch policy. Keep the original command intact for activation and restart.
use crate::restart::unwrap_command_argv;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayMode {
    #[default]
    Automatic,
    Xwayland,
    /// The terminal or sandbox controls access to the display.
    Managed,
}

impl DisplayMode {
    pub fn for_command(argv: &[String], terminal: bool, flatpak: bool, enabled: bool) -> Self {
        let program = unwrap_command_argv(argv)
            .first()
            .and_then(|p| Path::new(p).file_name())
            .and_then(|name| name.to_str());
        if terminal || flatpak || matches!(program, Some("flatpak" | "foot" | "footclient")) {
            Self::Managed
        } else if enabled {
            Self::Xwayland
        } else {
            Self::Automatic
        }
    }

    /// Leave the launcher, the session and other applications on their usual backends.
    pub fn apply(self, command: &mut Command) {
        if self == Self::Xwayland {
            // winit 0.30 selects Wayland if either variable is present and non-empty.
            command
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET")
                .env("GDK_BACKEND", "x11")
                .env("QT_QPA_PLATFORM", "xcb")
                .env("MOZ_ENABLE_WAYLAND", "0")
                .env("ELECTRON_OZONE_PLATFORM_HINT", "x11");
        }
    }
}

pub fn xwayland_available() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_and_sandbox_keep_their_display_access() {
        for (args, terminal, flatpak) in [
            (vec!["foot", "-e", "app"], true, false),
            (vec!["/usr/bin/footclient"], false, false),
            (vec!["wrapper"], false, true),
            (
                vec!["env", "FOO=1", "/usr/bin/flatpak", "run", "org.app"],
                false,
                false,
            ),
        ] {
            let argv = args.into_iter().map(str::to_string).collect::<Vec<_>>();
            assert_eq!(
                DisplayMode::for_command(&argv, terminal, flatpak, true),
                DisplayMode::Managed
            );
        }
    }

    #[test]
    fn only_explicit_compatibility_changes_the_child_environment() {
        for mode in [
            DisplayMode::Automatic,
            DisplayMode::Managed,
            DisplayMode::Xwayland,
        ] {
            let mut cmd = Command::new("app");
            cmd.env("DISPLAY", ":7")
                .env("WAYLAND_DISPLAY", "wayland-1")
                .env("WAYLAND_SOCKET", "9")
                .env("XDG_SESSION_TYPE", "wayland");
            mode.apply(&mut cmd);
            let vars: std::collections::BTreeMap<_, _> = cmd
                .get_envs()
                .map(|(k, v)| (k.to_str().unwrap(), v.map(|s| s.to_str().unwrap())))
                .collect();
            assert_eq!(vars["DISPLAY"], Some(":7"));
            assert_eq!(vars["XDG_SESSION_TYPE"], Some("wayland"));
            if mode == DisplayMode::Xwayland {
                assert_eq!(vars["WAYLAND_DISPLAY"], None);
                assert_eq!(vars["WAYLAND_SOCKET"], None);
                assert_eq!(vars["GDK_BACKEND"], Some("x11"));
                assert_eq!(vars["QT_QPA_PLATFORM"], Some("xcb"));
            } else {
                assert_eq!(vars.len(), 4);
                assert_eq!(vars["WAYLAND_DISPLAY"], Some("wayland-1"));
                assert_eq!(vars["WAYLAND_SOCKET"], Some("9"));
            }
        }
    }
}

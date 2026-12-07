use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerActionKind {
    Lock,
    Sleep,
    Logout,
    Reboot,
    Shutdown,
}

impl PowerActionKind {
    pub fn verb(self) -> &'static str {
        match self {
            Self::Lock => "lock",
            Self::Sleep => "sleep",
            Self::Logout => "logout",
            Self::Reboot => "reboot",
            Self::Shutdown => "shutdown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerActionDescriptor {
    pub kind: PowerActionKind,
    pub label: &'static str,
    pub icon_name: &'static str,
    pub destructive: bool,
    pub separator_before: bool,
}

/// Ordered power menu options for the launcher's utility rail.
pub fn default_power_actions() -> Vec<PowerActionDescriptor> {
    vec![
        PowerActionDescriptor {
            kind: PowerActionKind::Lock,
            label: "Lock screen",
            icon_name: "system-lock-screen-symbolic",
            destructive: false,
            separator_before: false,
        },
        PowerActionDescriptor {
            kind: PowerActionKind::Sleep,
            label: "Sleep",
            icon_name: "weather-clear-night-symbolic",
            destructive: false,
            separator_before: false,
        },
        PowerActionDescriptor {
            kind: PowerActionKind::Logout,
            label: "Log out",
            icon_name: "system-log-out-symbolic",
            destructive: false,
            separator_before: false,
        },
        PowerActionDescriptor {
            kind: PowerActionKind::Reboot,
            label: "Reboot",
            icon_name: "system-reboot-symbolic",
            destructive: false,
            separator_before: true,
        },
        PowerActionDescriptor {
            kind: PowerActionKind::Shutdown,
            label: "Shut down",
            icon_name: "system-shutdown-symbolic",
            destructive: true,
            separator_before: false,
        },
    ]
}

/// Resolves a power action verb (`lock`, `sleep`, `logout`, `reboot`, `shutdown`) to its
/// Kanso OS command argv.
pub fn resolve_power_command(verb: &str) -> Option<Vec<String>> {
    match verb.trim().to_ascii_lowercase().as_str() {
        "lock" => Some(vec!["kanso-lock".to_string()]),
        "sleep" | "suspend" => Some(vec!["systemctl".to_string(), "suspend".to_string()]),
        "logout" | "log-out" | "signout" | "sign-out" => Some(vec![
            "kanso-session-fade".to_string(),
            "--".to_string(),
            "pkill".to_string(),
            "-TERM".to_string(),
            "-x".to_string(),
            "wayfire".to_string(),
        ]),
        "reboot" | "restart" => Some(vec![
            "kanso-session-fade".to_string(),
            "--".to_string(),
            "systemctl".to_string(),
            "reboot".to_string(),
        ]),
        "shutdown" | "poweroff" => Some(vec![
            "kanso-session-fade".to_string(),
            "--".to_string(),
            "systemctl".to_string(),
            "poweroff".to_string(),
        ]),
        _ => None,
    }
}

/// Command argv to open Kanso Settings from the launcher utility rail.
pub fn settings_command() -> Vec<String> {
    vec!["kanso-settings".to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_five_power_actions_with_valid_commands() {
        let actions = default_power_actions();
        let labels: Vec<&str> = actions.iter().map(|a| a.label).collect();
        assert_eq!(
            labels,
            vec!["Lock screen", "Sleep", "Log out", "Reboot", "Shut down"]
        );
        assert!(!actions[2].separator_before);
        assert!(actions[3].separator_before);

        for action in &actions {
            let cmd = resolve_power_command(action.kind.verb());
            assert!(cmd.is_some(), "missing command for {:?}", action.kind);
        }

        assert_eq!(
            resolve_power_command("lock"),
            Some(vec!["kanso-lock".into()])
        );
        assert_eq!(
            resolve_power_command("sleep"),
            Some(vec!["systemctl".into(), "suspend".into()])
        );
        let expected_logout = Some(vec![
            "kanso-session-fade".into(),
            "--".into(),
            "pkill".into(),
            "-TERM".into(),
            "-x".into(),
            "wayfire".into(),
        ]);
        assert_eq!(resolve_power_command("logout"), expected_logout);
        assert_eq!(resolve_power_command("log-out"), expected_logout);
        assert_eq!(resolve_power_command("signout"), expected_logout);
        assert_eq!(resolve_power_command("sign-out"), expected_logout);
        assert_eq!(
            resolve_power_command("reboot"),
            Some(vec![
                "kanso-session-fade".into(),
                "--".into(),
                "systemctl".into(),
                "reboot".into(),
            ])
        );
        assert_eq!(
            resolve_power_command("shutdown"),
            Some(vec![
                "kanso-session-fade".into(),
                "--".into(),
                "systemctl".into(),
                "poweroff".into(),
            ])
        );
        assert_eq!(resolve_power_command("unknown"), None);
        assert_eq!(settings_command(), vec!["kanso-settings".to_string()]);
    }
}

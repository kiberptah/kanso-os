use std::process::{Command, Stdio};

fn run_systemctl(args: &[&str]) -> bool {
    Command::new("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Returns `true` if `systemctl --user cat <unit>` succeeds.
pub(crate) fn user_unit_exists(unit: &str) -> bool {
    run_systemctl(&["--user", "cat", unit])
}

/// Returns `true` if `systemctl --user is-active --quiet <unit>` succeeds.
pub(crate) fn user_unit_active(unit: &str) -> bool {
    run_systemctl(&["--user", "is-active", "--quiet", unit])
}

/// Resets `unit`'s failed/start-limit state and queues a non-blocking restart.
///
/// Always invokes `systemctl --user reset-failed <unit>` first (ignoring non-zero
/// exit when the unit has not yet been loaded) so repeated intentional restarts
/// (such as dragging an unlocked taskbar across edges or tweaking settings rapidly)
/// never trip `Result=start-limit-hit` and previously failed units recover cleanly.
pub(crate) fn restart_user_unit_resetting_limit(unit: &str) -> bool {
    restart_user_unit_resetting_limit_with(unit, run_systemctl)
}

fn restart_user_unit_resetting_limit_with<F>(unit: &str, mut run: F) -> bool
where
    F: FnMut(&[&str]) -> bool,
{
    let _ = run(&["--user", "reset-failed", unit]);
    run(&["--user", "restart", "--no-block", unit])
}

/// Resets `unit`'s failed/start-limit state and queues a non-blocking start.
pub(crate) fn start_user_unit_resetting_limit(unit: &str) -> bool {
    start_user_unit_resetting_limit_with(unit, run_systemctl)
}

fn start_user_unit_resetting_limit_with<F>(unit: &str, mut run: F) -> bool
where
    F: FnMut(&[&str]) -> bool,
{
    let _ = run(&["--user", "reset-failed", unit]);
    run(&["--user", "start", "--no-block", unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_always_resets_start_limit_before_restarting() {
        let mut calls: Vec<Vec<String>> = Vec::new();
        let ok = restart_user_unit_resetting_limit_with("kanso-sfwbar.service", |args| {
            calls.push(args.iter().map(|s| (*s).to_string()).collect());
            true
        });
        assert!(ok);
        assert_eq!(
            calls,
            vec![
                vec!["--user", "reset-failed", "kanso-sfwbar.service"],
                vec!["--user", "restart", "--no-block", "kanso-sfwbar.service"],
            ]
        );
    }

    #[test]
    fn restart_proceeds_when_reset_failed_exits_nonzero() {
        // systemd exits non-zero from `reset-failed` if the unit is not yet loaded.
        let mut calls: Vec<Vec<String>> = Vec::new();
        let ok = restart_user_unit_resetting_limit_with("kanso-sfwbar.service", |args| {
            calls.push(args.iter().map(|s| (*s).to_string()).collect());
            args.get(1) != Some(&"reset-failed")
        });
        assert!(ok);
        assert_eq!(
            calls,
            vec![
                vec!["--user", "reset-failed", "kanso-sfwbar.service"],
                vec!["--user", "restart", "--no-block", "kanso-sfwbar.service"],
            ]
        );
    }

    #[test]
    fn start_always_resets_start_limit_before_starting() {
        let mut calls: Vec<Vec<String>> = Vec::new();
        let ok = start_user_unit_resetting_limit_with("kanso-opacity-watcher.service", |args| {
            calls.push(args.iter().map(|s| (*s).to_string()).collect());
            true
        });
        assert!(ok);
        assert_eq!(
            calls,
            vec![
                vec!["--user", "reset-failed", "kanso-opacity-watcher.service"],
                vec![
                    "--user",
                    "start",
                    "--no-block",
                    "kanso-opacity-watcher.service"
                ],
            ]
        );
    }

    #[test]
    fn restart_returns_false_when_systemctl_restart_fails() {
        let ok = restart_user_unit_resetting_limit_with("kanso-sfwbar.service", |args| {
            args.get(1) == Some(&"reset-failed")
        });
        assert!(!ok);
    }
}

//! Blank-password account detection matching Kanso OS's `kanso-lock` semantics.
//!
//! Covers both explicit passwordless accounts (`passwd -S` status `NP`, e.g. `passwd -d`)
//! and hashed empty passwords created by Calamares (verified via `unix_chkpwd <user> nullok`
//! without touching `pam_faillock`).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(any(test, debug_assertions))]
pub const TEST_BLANK_PASSWORD_ENV: &str = "KANSO_PROMPTER_TEST_BLANK_PASSWORD";

/// Resolve the effective username for the current process.
pub fn current_username() -> Option<String> {
    if let Ok(out) = Command::new("id")
        .arg("-un")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    if let Ok(user) = std::env::var("USER") {
        let trimmed = user.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

/// Parse `passwd -S <user>` output and return true if the status column is `NP`.
pub fn parse_passwd_status_is_np(stdout: &str) -> bool {
    stdout.split_whitespace().nth(1) == Some("NP")
}

/// Detect whether the current Linux account has an empty/blank login password.
pub fn has_blank_password() -> bool {
    #[cfg(any(test, debug_assertions))]
    if let Ok(override_val) = std::env::var(TEST_BLANK_PASSWORD_ENV) {
        return override_val.trim() == "1";
    }

    let Some(user) = current_username() else {
        return false;
    };
    has_blank_password_for_user(&user)
}

pub fn has_blank_password_for_user(user: &str) -> bool {
    // 1. Explicit NP (no password, e.g. `passwd -d`)
    if let Ok(output) = Command::new("passwd")
        .args(["-S", user])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if output.status.success()
            && parse_passwd_status_is_np(&String::from_utf8_lossy(&output.stdout))
        {
            return true;
        }
    }

    // 2. Hashed empty password (e.g. Calamares blank-password install) via unix_chkpwd
    let chkpwd = Path::new("/usr/bin/unix_chkpwd");
    if chkpwd.is_file() {
        if let Ok(mut child) = Command::new(chkpwd)
            .args([user, "nullok"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&[0u8]);
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    return true;
                }
            }
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_np_status_from_passwd_output() {
        assert!(parse_passwd_status_is_np(
            "kanso NP 2026-12-01 0 99999 7 -1"
        ));
        assert!(!parse_passwd_status_is_np("test P 2026-11-30 -1 -1 -1 -1"));
        assert!(!parse_passwd_status_is_np("root L 2026-11-30 -1 -1 -1 -1"));
        assert!(!parse_passwd_status_is_np(""));
    }
}

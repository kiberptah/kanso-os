mod activation;
pub use activation::{cancel_pending_focus, launch_item};
mod restart;
pub use restart::restart_item;

use gtk::glib::variant::ToVariant;
use gtk::{gio, glib};
use kanso_launcher_core::display::{xwayland_available, DisplayMode};
use kanso_launcher_core::model::{LaunchAction, LauncherItem};
use kanso_launcher_core::power::resolve_power_command;
use kanso_launcher_core::restart::build_restart_match_spec;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const STARTUP_WINDOW: Duration = Duration::from_secs(3);

/// GIO also starts desktop entries outside Start (e.g. media keys and
/// taskbar fallbacks). Subscribe for the daemon lifetime, without reading
/// the URIs or arguments. The AppImage prompt reports its own actual child.
pub fn observe_desktop_launches() {
    glib::MainContext::default().spawn_local(async {
        let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await else {
            return;
        };
        let _subscription = bus.signal_subscribe(
            None,
            Some("org.gtk.gio.DesktopAppInfo"),
            Some("Launched"),
            Some("/org/gtk/gio/DesktopAppInfo"),
            None,
            gio::DBusSignalFlags::NONE,
            |_, _, _, _, _, data| {
                if let Some(pid) = desktop_launch_pid(data) {
                    kanso_launch_feedback::started(pid);
                }
            },
        );
    });
}

fn desktop_launch_pid(data: &glib::Variant) -> Option<u32> {
    if data.type_().as_str() != "(aysxasa{sv})" {
        return None;
    }
    // Thunar already acknowledges the launch in the originating tab.
    let extras = glib::VariantDict::new(Some(&data.child_value(4)));
    if let Ok(Some(origin)) = extras.lookup::<Vec<u8>>("origin-prgname") {
        let name = origin.strip_suffix(&[0]).unwrap_or(&origin);
        if name.eq_ignore_ascii_case(b"thunar") {
            return None;
        }
    }
    let desktop = data.child_value(0);
    let bytes = desktop.fixed_array::<u8>().ok()?;
    if bytes
        .strip_suffix(&[0])
        .unwrap_or(bytes)
        .rsplit(|&b| b == b'/')
        .next()
        == Some(b"kanso-appimage.desktop")
    {
        return None;
    }
    u32::try_from(data.child_value(2).get::<i64>()?)
        .ok()
        .filter(|&pid| pid > 1)
}

pub fn spawn_item(item: &LauncherItem) -> Result<(), String> {
    match &item.action {
        LaunchAction::ExecCommand {
            argv,
            working_dir,
            display,
        } => {
            let flatpak = build_restart_match_spec(item).flatpak_id.is_some();
            spawn_observed(argv, working_dir.as_deref(), &item.title, flatpak, *display)
        }
        LaunchAction::CopyText { .. } => {
            Err("clipboard/copy actions are planned for a future milestone".to_string())
        }
        LaunchAction::SessionPower { verb } => {
            let argv = resolve_power_command(verb)
                .ok_or_else(|| format!("unknown session power action '{verb}'"))?;
            spawn_detached(&argv, None)
        }
    }
}

fn display_label(title: &str) -> String {
    let name: String = title
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '<' | '>' | '&' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(80)
        .collect();
    if name.trim().is_empty() {
        "Application".into()
    } else {
        name.trim().to_string()
    }
}

/// Never include an argument, a path or a line of third-party stderr in a notification.
pub(super) fn notify_failure(title: &str, message: &'static str) {
    let label = display_label(title);
    eprintln!("[kanso-launcher] {label}: {message}");
    glib::idle_add_once(move || {
        glib::MainContext::default().spawn_local(async move {
            let args = (
                "Kanso Launcher",
                0u32,
                "dialog-warning",
                label,
                message,
                Vec::<String>::new(),
                HashMap::<String, glib::Variant>::new(),
                6000i32,
            )
                .to_variant();
            if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
                let _ = bus
                    .call_future(
                        Some("org.freedesktop.Notifications"),
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "Notify",
                        Some(&args),
                        None,
                        gio::DBusCallFlags::NONE,
                        2000,
                    )
                    .await;
            }
        });
    });
}

pub fn spawn_detached(argv: &[String], working_dir: Option<&str>) -> Result<(), String> {
    let name = argv
        .first()
        .and_then(|cmd| Path::new(cmd).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("Application");
    spawn_observed(argv, working_dir, name, false, DisplayMode::Automatic)
}

fn spawn_observed(
    argv: &[String],
    working_dir: Option<&str>,
    title: &str,
    flatpak: bool,
    display: DisplayMode,
) -> Result<(), String> {
    let label = display_label(title);
    let child = spawn_child(argv, working_dir, &label, display).map_err(|err| {
        notify_failure(
            &label,
            "Could not start the application. Check that it is installed.",
        );
        format!("failed to start {label}: {err}")
    })?;
    kanso_launch_feedback::started(child.id());
    observe_child(child, move |status, elapsed| {
        if status.success() {
            return; // Normal exit includes a handoff to an existing instance.
        }
        eprintln!("[kanso-launcher] {label} exited after {elapsed:?} ({status})");
        if elapsed <= STARTUP_WINDOW {
            notify_failure(
                &label,
                if flatpak {
                    "Flatpak failed to start. Run kanso-doctor to check the document portal."
                } else {
                    "The application exited during startup. Check the launcher journal for details."
                },
            );
        }
    });
    Ok(())
}

fn observe_child(child: Child, mut on_exit: impl FnMut(ExitStatus, Duration) + Send + 'static) {
    // GLib reaps the process, including long-lived apps. No dedicated thread or stderr pipe.
    let start = Instant::now();
    glib::child_watch_add(glib::Pid(child.id() as i32), move |_, status| {
        on_exit(ExitStatus::from_raw(status), start.elapsed());
    });
}

fn spawn_child(
    argv: &[String],
    working_dir: Option<&str>,
    label: &str,
    display: DisplayMode,
) -> std::io::Result<Child> {
    let Some(program) = argv.first().filter(|s| !s.is_empty()) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    let freetype_props = read_freetype_properties_from_env_d();
    let locale_env = read_locale_env_from_env_d();
    let spawn = |cmd: &mut Command| {
        // Without an X display, keep the original Wayland environment usable.
        if xwayland_available() {
            display.apply(cmd);
        }
        apply_workdir(cmd, working_dir);
        apply_freetype_env(cmd, freetype_props.as_deref());
        apply_locale_env(cmd, locale_env.as_deref());
        // The user service has journal-backed stderr. Avoid private argv in unit descriptions.
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        // SAFETY: setsid is async-signal-safe between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd.spawn()
    };

    // --scope preserves Wayland activation and the caller's environment. Only fall
    // back when the helper itself could not be spawned, never after a nonzero exit.
    let mut scope = Command::new("systemd-run");
    scope
        .args(["--user", "--scope", "--quiet", "--expand-environment=no"])
        .arg(format!("--description=Kanso application {label}"))
        .arg("--")
        .args(argv);
    spawn(&mut scope).or_else(|_| spawn(Command::new(program).args(&argv[1..])))
}

fn apply_workdir(cmd: &mut Command, working_dir: Option<&str>) {
    if let Some(dir) = working_dir.filter(|s| !s.trim().is_empty()) {
        let p = Path::new(dir);
        if p.is_dir() {
            cmd.current_dir(p);
        }
    }
}

fn apply_freetype_env(cmd: &mut Command, props: Option<&str>) {
    if let Some(val) = props {
        cmd.env("FREETYPE_PROPERTIES", val);
    }
}

fn apply_locale_env(cmd: &mut Command, vars: Option<&[(String, String)]>) {
    let Some(pairs) = vars else {
        return;
    };
    let mut has_language = false;
    for (k, v) in pairs {
        if k == "LANGUAGE" {
            has_language = true;
        }
        cmd.env(k, v);
    }
    if !has_language {
        cmd.env_remove("LANGUAGE");
    }
}

fn environment_d_conf_path(filename: &str) -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("environment.d").join(filename));
    }
    env::var_os("HOME").filter(|v| !v.is_empty()).map(|home| {
        PathBuf::from(home)
            .join(".config/environment.d")
            .join(filename)
    })
}

fn read_freetype_properties_from_env_d() -> Option<String> {
    let path = environment_d_conf_path("60-kanso-fonts.conf")?;
    let text = fs::read_to_string(path).ok()?;
    parse_env_var(&text, "FREETYPE_PROPERTIES")
}

fn read_locale_env_from_env_d() -> Option<Vec<(String, String)>> {
    let path = environment_d_conf_path("65-kanso-locale.conf")?;
    let text = fs::read_to_string(path).ok()?;
    let pairs = parse_locale_env_vars(&text);
    (!pairs.is_empty()).then_some(pairs)
}

fn is_allowed_locale_env_key(key: &str) -> bool {
    matches!(
        key,
        "LANG"
            | "LANGUAGE"
            | "LC_ADDRESS"
            | "LC_IDENTIFICATION"
            | "LC_MEASUREMENT"
            | "LC_MONETARY"
            | "LC_NAME"
            | "LC_NUMERIC"
            | "LC_PAPER"
            | "LC_TELEPHONE"
            | "LC_TIME"
    )
}

fn parse_locale_env_vars(content: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if !is_allowed_locale_env_key(key) {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        if !val.is_empty() {
            out.push((key.to_string(), val.to_string()));
        }
    }
    out
}

fn parse_env_var(content: &str, key: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != key {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        if !val.is_empty() {
            return Some(val.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gio_feedback_skips_file_manager_launches() {
        for (origin, expected) in [("thunar\0", None), ("Thunar", None), ("gio\0", Some(42))] {
            let extras = HashMap::from([("origin-prgname", origin.as_bytes().to_variant())]);
            let event = (
                b"app.desktop".as_slice(),
                "",
                42_i64,
                Vec::<String>::new(),
                extras,
            );
            assert_eq!(desktop_launch_pid(&event.to_variant()), expected);
        }
    }

    #[test]
    fn gio_feedback_requires_a_child_and_skips_appimage_prompts() {
        let launched = |path: &str, pid: i64| {
            (
                path.as_bytes(),
                "",
                pid,
                Vec::<String>::new(),
                HashMap::<String, glib::Variant>::new(),
            )
                .to_variant()
        };
        assert_eq!(desktop_launch_pid(&launched("app.desktop", 42)), Some(42));
        assert_eq!(
            desktop_launch_pid(&launched("/apps/kanso-appimage.desktop\0", 42)),
            None
        );
        assert_eq!(desktop_launch_pid(&launched("app.desktop", -1)), None);
        assert_eq!(desktop_launch_pid(&"bad".to_variant()), None);
    }

    #[test]
    fn labels_strip_markup_controls_and_limit_length() {
        assert_eq!(display_label("<Title>\n\u{202e}&"), "Title");
        assert_eq!(display_label("\t"), "Application");
        assert_eq!(display_label(&"ä".repeat(200)).chars().count(), 80);
    }

    #[test]
    fn watches_early_exit_and_reaps_even_successful_handoffs() {
        let context = glib::MainContext::default();
        for expected in [0, 42] {
            let child = Command::new("/bin/sh")
                .args(["-c", &format!("exit {expected}")])
                .spawn()
                .unwrap();
            let pid = child.id();
            let (tx, rx) = std::sync::mpsc::channel();
            observe_child(child, move |status, _| tx.send(status.code()).unwrap());
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                context.iteration(false);
                if let Ok(code) = rx.try_recv() {
                    assert_eq!(code, Some(expected));
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!Path::new(&format!("/proc/{pid}")).exists());
        }
    }

    #[test]
    fn parses_quoted_freetype_properties_from_environment_d() {
        let sample = "\
# Kanso OS — FreeType rendering properties
FREETYPE_PROPERTIES=\"truetype:interpreter-version=40 autofitter:no-stem-darkening=0\"
";
        assert_eq!(
            parse_env_var(sample, "FREETYPE_PROPERTIES").as_deref(),
            Some("truetype:interpreter-version=40 autofitter:no-stem-darkening=0")
        );
        assert_eq!(parse_env_var(sample, "OTHER_KEY"), None);
    }

    #[test]
    fn parses_locale_env_vars_from_environment_d() {
        let sample = "\
# Kanso OS — User locale environment
LANG=en_US.UTF-8
LC_TIME=de_DE.UTF-8
LC_NUMERIC=\"en_SE.UTF-8\"
IGNORED_VAR=foo
";
        assert_eq!(
            parse_locale_env_vars(sample),
            vec![
                ("LANG".to_string(), "en_US.UTF-8".to_string()),
                ("LC_TIME".to_string(), "de_DE.UTF-8".to_string()),
                ("LC_NUMERIC".to_string(), "en_SE.UTF-8".to_string()),
            ]
        );
    }
}

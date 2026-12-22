use super::{notify_failure, restart::read_process, spawn_item};
use kanso_launcher_core::activation::{matching_windows, preferred, Window};
use kanso_launcher_core::desktop::window_hints;
use kanso_launcher_core::model::{ItemKind, LaunchAction, LauncherItem};
use kanso_launcher_core::restart::{process_matches_spec, RestartMatchSpec};
use kanso_wayfire_ipc as wayfire;
use serde_json::json;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn cancel_pending_focus() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

pub fn launch_item(item: &LauncherItem) -> Result<(), String> {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let app = item.clone();
    // Never wait for the compositor on GTK's main loop.
    match thread::Builder::new()
        .name("kanso-activate".into())
        .spawn(move || activate(&app, generation))
    {
        Ok(_) => Ok(()),
        Err(_) => spawn_item(item),
    }
}

fn windows(stream: &mut UnixStream, spec: &RestartMatchSpec) -> io::Result<Vec<Window>> {
    let response = wayfire::request(stream, "window-rules/list-views", json!({}))?;
    let views = response
        .as_array()
        .ok_or_else(|| io::Error::other("invalid Wayfire view list"))?;
    Ok(matching_windows(views, spec, |pid| {
        read_process(pid, spec.appimage_id.is_some())
            .is_some_and(|p| process_matches_spec(&p, spec))
    }))
}

fn connect() -> io::Result<UnixStream> {
    let path = wayfire::discover_socket().ok_or(io::ErrorKind::NotFound)?;
    wayfire::connect(&path, Duration::from_millis(200))
}

// A fresh, one-shot snapshot per opening. Nothing stays subscribed while
// Launcher is hidden and no title is written to the usage history.
fn toplevels(stream: &mut UnixStream) -> io::Result<Vec<serde_json::Value>> {
    let response = wayfire::request(stream, "window-rules/list-views", json!({}))?;
    let mut views: Vec<_> = response
        .as_array()
        .ok_or_else(|| io::Error::other("invalid Wayfire view list"))?
        .iter()
        .filter(|v| {
            v["mapped"] == true
                && v["type"] == "toplevel"
                && v["role"] == "toplevel"
                && v["focusable"] != false
        })
        .cloned()
        .collect();
    views.sort_by_key(|v| std::cmp::Reverse(v["last-focus-timestamp"].as_u64()));
    Ok(views)
}

pub fn open_windows() -> Vec<LauncherItem> {
    let Ok(views) = connect().and_then(|mut stream| toplevels(&mut stream)) else {
        return vec![];
    };
    views
        .iter()
        .filter_map(|view| {
            let id = view["id"].as_i64()?;
            let title = view["title"].as_str()?.trim();
            let app = view["app-id"].as_str().unwrap_or("Window");
            if title.is_empty() || title.contains('\0') || app.contains('\0') {
                return None;
            }
            Some(LauncherItem::result(
                format!("window:{id}"),
                ItemKind::Window,
                title,
                app,
                "focus-windows-symbolic",
                LaunchAction::FocusWindow { id },
            ))
        })
        .collect()
}

pub(super) fn switch_to(id: i64) -> Result<(), String> {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    thread::Builder::new()
        .name("kanso-switch-window".into())
        .spawn(move || {
            let result = (|| -> io::Result<()> {
                let mut stream = connect()?;
                let views = toplevels(&mut stream)?;
                let target = views
                    .iter()
                    .find(|v| v["id"] == id)
                    .ok_or(io::ErrorKind::NotFound)?;
                if GENERATION.load(Ordering::Relaxed) != generation {
                    return Ok(());
                }
                if target["minimized"] == true {
                    wayfire::request(
                        &mut stream,
                        "wm-actions/set-minimized",
                        json!({"id":id,"state":false}),
                    )?;
                }
                let reply =
                    wayfire::request(&mut stream, "window-rules/focus-view", json!({"id":id}))?;
                if reply["result"] != "ok" || reply.get("error").is_some() {
                    return Err(io::Error::other("Wayfire rejected focus"));
                }
                Ok(())
            })();
            if result.is_err() {
                notify_failure("Window", "Could not focus this window. It may have closed.")
            }
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn focus(stream: &mut UnixStream, spec: &RestartMatchSpec, window: Window) -> io::Result<()> {
    if window.minimized {
        wayfire::request(
            stream,
            "wm-actions/set-minimized",
            json!({"id":window.id,"state":false}),
        )?;
    }
    let reply = wayfire::request(stream, "window-rules/focus-view", json!({"id":window.id}))?;
    if reply["result"] != "ok" || reply.get("error").is_some() {
        return Err(io::Error::other("Wayfire rejected focus"));
    }
    // Wayfire acknowledges a focus request even when a plugin defers it.
    thread::sleep(Duration::from_millis(80));
    if windows(stream, spec)?.iter().any(|w| w.active) {
        Ok(())
    } else {
        Err(io::Error::other("focus was not confirmed"))
    }
}

fn snapshot(spec: &RestartMatchSpec) -> io::Result<(UnixStream, Vec<Window>)> {
    let mut stream = connect()?;
    let views = windows(&mut stream, spec)?;
    Ok((stream, views))
}

fn activate(item: &LauncherItem, generation: u64) {
    let hints = window_hints(item);
    let spec = &hints.identity;
    let current = || GENERATION.load(Ordering::Relaxed) == generation;
    let before = match snapshot(spec) {
        Ok((mut stream, views)) => {
            let Some(existing) = preferred(&views, &[]) else {
                let _ = spawn_item(item);
                return;
            };
            if hints.single && (!current() || focus(&mut stream, spec, existing).is_ok()) {
                return;
            }
            views
        }
        // Launch even if Wayfire is temporarily unavailable. A fresh lookup
        // after launch can still recover an unresponsive window.
        Err(_) => Vec::new(),
    };

    // Unknown applications get their usual Exec exactly once. Even a successful
    // exit may be a no-op, and a long-running helper may never map a window.
    let command = if hints.single || before.is_empty() {
        item
    } else {
        hints.new_window.as_ref().unwrap_or(item)
    };
    let spawned = spawn_item(command).is_ok();
    let result = finish(spec, &before, spawned, current);
    if let Err(err) = result {
        eprintln!("[kanso-launcher] window activation: {err}");
        if spawned && !before.is_empty() && current() {
            notify_failure(
                &item.title,
                "Could not bring the application to the foreground.",
            );
        }
    }
}

fn finish(
    spec: &RestartMatchSpec,
    before: &[Window],
    spawned: bool,
    current: impl Fn() -> bool,
) -> io::Result<()> {
    // Recheck after 80, 240 and 600 ms. Allow one final fresh lookup
    // if the selected window vanished or the compositor lost the request.
    let attempts: &[(u64, bool)] = if !spawned {
        &[(0, true), (120, true)]
    } else if before.is_empty() {
        &[(600, true), (120, true)]
    } else {
        &[(80, false), (160, false), (360, true), (120, true)]
    };
    let mut error = io::Error::other("application window disappeared");
    for &(delay, allow_existing) in attempts {
        thread::sleep(Duration::from_millis(delay));
        if !current() {
            return Ok(());
        }
        let (mut stream, views) = match snapshot(spec) {
            Ok(snapshot) => snapshot,
            Err(err) => {
                error = err;
                continue;
            }
        };
        let Some(target) = preferred(&views, before) else {
            continue;
        };
        if target.active || !current() {
            return Ok(());
        }
        let new = !before.iter().any(|old| old.id == target.id);
        if new || allow_existing {
            match focus(&mut stream, spec, target) {
                Ok(()) => return Ok(()),
                Err(err) => error = err,
            }
        }
    }
    Err(error)
}

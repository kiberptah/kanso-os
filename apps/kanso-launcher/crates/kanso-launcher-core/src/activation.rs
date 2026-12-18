//! Decide which Wayfire window can satisfy a launcher activation.
use crate::restart::{view_matches_spec, RestartMatchSpec};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub id: i64,
    pub minimized: bool,
    pub active: bool,
    last_focus: u64,
}

/// Only consider windows that can actually take focus. A process without a
/// mapped window (including a tray app) must still receive its launch command.
pub fn matching_windows(
    views: &[Value],
    spec: &RestartMatchSpec,
    mut matches_pid: impl FnMut(u32) -> bool,
) -> Vec<Window> {
    views
        .iter()
        .filter_map(|v| {
            if v["type"] != "toplevel"
                || v["role"] != "toplevel"
                || v["mapped"] != true
                || v["focusable"] == false
            {
                return None;
            }
            let id = v["id"].as_i64()?;
            let app_id = v["app-id"].as_str().unwrap_or_default();
            if !view_matches_spec(app_id, spec)
                && !v["pid"]
                    .as_u64()
                    .and_then(|pid| u32::try_from(pid).ok())
                    .is_some_and(&mut matches_pid)
            {
                return None;
            }
            let minimized = v["minimized"] == true;
            Some(Window {
                id,
                minimized,
                active: !minimized && v["activated"] == true,
                last_focus: v["last-focus-timestamp"].as_u64().unwrap_or_default(),
            })
        })
        .collect()
}

/// Prefer the app's new window even if an older one was active when the
/// launcher closed. Only consider IDs still present in the latest snapshot.
pub fn preferred(current: &[Window], before: &[Window]) -> Option<Window> {
    current.iter().copied().max_by_key(|w| {
        (
            !before.iter().any(|old| old.id == w.id),
            w.active,
            w.last_focus,
            w.id,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters_shell_surfaces_unrelated_windows_and_hidden_instances() {
        let spec = RestartMatchSpec {
            app_ids: vec!["editor".into()],
            ..Default::default()
        };
        let base = json!({"id": 1, "type":"toplevel", "role":"toplevel", "mapped":true, "app-id":"Editor.desktop"});
        let mut views = vec![base.clone()];
        for (key, val) in [
            ("type", json!("unmanaged")),
            ("role", json!("desktop-environment")),
            ("mapped", json!(false)),
            ("focusable", json!(false)),
            ("app-id", json!("editor-beta")),
        ] {
            let mut other = base.clone();
            other[key] = val;
            views.push(other);
        }
        views.push(
            json!({"id": 2, "type":"toplevel", "role":"toplevel", "mapped":true,
            "app-id":"other", "pid":42, "minimized":true, "activated":true}),
        );
        let windows = matching_windows(&views, &spec, |pid| pid == 42);
        assert_eq!(windows.len(), 2);
        assert!(windows[1].minimized && !windows[1].active);
    }

    #[test]
    fn prefers_new_then_active_then_most_recent_and_never_a_stale_id() {
        let a = Window {
            id: 1,
            active: true,
            minimized: false,
            last_focus: 1,
        };
        let b = Window {
            id: 2,
            active: false,
            last_focus: 8,
            ..a
        };
        let c = Window {
            id: 3,
            last_focus: 2,
            ..b
        };
        assert_eq!(preferred(&[a, b], &[]), Some(a));
        assert_eq!(preferred(&[b, c], &[a, b, c]), Some(b));
        assert_eq!(preferred(&[a, b, c], &[a, b]), Some(c));
        assert_eq!(preferred(&[], &[a, b]), None);
    }
}

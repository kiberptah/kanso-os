//! Exact toplevel identity is retained for the lifetime of a capture.
use anyhow::{ensure, Result};
use kanso_wayfire_ipc as wf;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{process::Command, time::Duration};

#[derive(Debug, Clone, Deserialize)]
pub struct Window {
    pub id: String,
    pub app_id: String,
    pub title: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Output {
    pub name: String,
}
#[derive(Default, Debug, Clone, Deserialize)]
pub struct Sources {
    pub windows: Vec<Window>,
    pub outputs: Vec<Output>,
    #[serde(skip)]
    pub streams: Vec<(u32, String)>,
    #[serde(skip)]
    pub selected: Selection,
}
#[derive(Default, Debug, Clone)]
pub struct Selection {
    pub window: Option<Window>,
    pub display: Option<String>,
    pub stream: Option<u32>,
}

pub(crate) fn query(method: &str) -> Option<Value> {
    wf::call(
        &wf::discover_socket()?,
        method,
        json!({}),
        Duration::from_millis(300),
    )
    .ok()
}
fn stream_list() -> Vec<(u32, String)> {
    let Ok(data) = Command::new("pactl")
        .args(["-f", "json", "list", "sink-inputs"])
        .output()
    else {
        return vec![];
    };
    let entries: Vec<Value> = serde_json::from_slice(&data.stdout).unwrap_or_default();
    entries
        .iter()
        .filter_map(|v| {
            let i = u32::try_from(v["index"].as_u64()?).ok()?;
            let name = v["properties"]["application.name"].as_str()?;
            Some((i, name.into()))
        })
        .collect()
}
impl Sources {
    pub fn load() -> Result<Self> {
        // Snapshot the foreground before slower discovery calls. A Media
        // layer can already have keyboard focus, so select only toplevels.
        let views = query("window-rules/list-views");
        let listing = Command::new("kanso-media-capture").arg("list").output()?;
        ensure!(
            listing.status.success(),
            "Cannot enumerate Wayland capture sources"
        );
        let mut data: Self = serde_json::from_slice(&listing.stdout)?;
        data.streams = stream_list();
        if let Some(output) = query("window-rules/get-focused-output") {
            let info = output.get("info").unwrap_or(&output);
            data.selected.display = data
                .outputs
                .iter()
                .find(|o| info["name"] == o.name)
                .map(|o| o.name.clone());
        }
        if data.outputs.len() == 1 {
            data.selected.display = Some(data.outputs[0].name.clone())
        }
        if let Some(views) = views {
            if let Some(list) = views.as_array() {
                if let Some(active) = list
                    .iter()
                    .filter(|v| {
                        v["role"] == "toplevel" && v["mapped"] != false && v["minimized"] != true
                    })
                    .max_by_key(|v| {
                        (
                            v["activated"] == true,
                            v["last-focus-timestamp"].as_u64().unwrap_or_default(),
                        )
                    })
                {
                    data.selected.window = data.identify(active);
                    if let Some(window) = &data.selected.window {
                        data.selected.stream = data.match_stream(window);
                    }
                }
            }
        }
        Ok(data)
    }
    pub fn match_stream(&self, window: &Window) -> Option<u32> {
        let mut matched = self
            .streams
            .iter()
            .filter(|(_, name)| name.eq_ignore_ascii_case(&window.app_id));
        let (id, _) = matched.next()?;
        matched.next().is_none().then_some(*id)
    }
    fn identify(&self, v: &Value) -> Option<Window> {
        let mut matches = self
            .windows
            .iter()
            .filter(|w| v["app-id"] == w.app_id && v["title"] == w.title);
        let first = matches.next()?;
        matches.next().is_none().then(|| first.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicates_need_explicit_selection() {
        let w = Window {
            id: "a".into(),
            title: "Draft".into(),
            app_id: "write".into(),
        };
        let mut data = Sources {
            windows: vec![w.clone()],
            ..Default::default()
        };
        let focus = json!({"app-id":"write","title":"Draft"});
        assert_eq!(data.identify(&focus).unwrap().id, "a");
        data.windows.push(Window {
            id: "b".into(),
            ..w
        });
        assert!(data.identify(&focus).is_none());
    }
}

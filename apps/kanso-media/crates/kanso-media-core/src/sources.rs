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
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    pub name: String,
}
#[derive(Default, Debug, Clone, Deserialize)]
pub struct Sources {
    #[serde(default)]
    clean_output: bool,
    #[serde(default)]
    clean_overlay: bool,
    pub windows: Vec<Window>,
    pub outputs: Vec<Output>,
    #[serde(skip)]
    pub streams: Vec<(u32, String)>,
    #[serde(skip)]
    pub selected: Selection,
}
#[derive(Default, Debug, Clone)]
pub struct Selection {
    pub(crate) clean_output: bool,
    pub clean_overlay: bool,
    pub window: Option<Window>,
    pub display: Option<String>,
    pub stream: Option<u32>,
    // Exact window handle and Pulse sink input, in priority order.
    pub monitors: Vec<(String, u32)>,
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
        .filter(|v| v["corked"] != true)
        .filter_map(|v| {
            let i = u32::try_from(v["index"].as_u64()?).ok()?;
            let name = v["properties"]["application.name"].as_str()?;
            Some((i, name.into()))
        })
        .collect()
}
impl Sources {
    pub fn focus_key() -> Option<Value> {
        let v = query("window-rules/get-focused-view")?;
        Some(v.get("info").unwrap_or(&v)["id"].clone())
    }
    pub fn foreground() -> Result<Selection> {
        Ok(Self::discover(false)?.selected)
    }
    pub fn load() -> Result<Self> {
        Self::discover(true)
    }
    fn discover(audio: bool) -> Result<Self> {
        // Snapshot the foreground before slower discovery calls. A Media
        // layer can already have keyboard focus, so select only toplevels.
        let views = query("window-rules/list-views");
        let listing = Command::new("kanso-media-capture").arg("list").output()?;
        ensure!(
            listing.status.success(),
            "Cannot enumerate Wayland capture sources"
        );
        let mut data: Self = serde_json::from_slice(&listing.stdout)?;
        data.selected.clean_output = data.clean_output;
        data.selected.clean_overlay = data.clean_overlay;
        if audio {
            data.streams = stream_list();
        }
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
        data.selected.monitors = data.monitors();
        Ok(data)
    }
    fn monitors(&self) -> Vec<(String, u32)> {
        let mut windows = self.windows.iter().collect::<Vec<_>>();
        windows.sort_by_key(|w| Some(&w.id) != self.selected.window.as_ref().map(|v| &v.id));
        windows
            .into_iter()
            .filter_map(|w| self.match_stream(w).map(|id| (w.id.clone(), id)))
            .take(4)
            .collect()
    }
    pub fn match_stream(&self, window: &Window) -> Option<u32> {
        if window.app_id.is_empty()
            || self
                .windows
                .iter()
                .filter(|w| w.app_id.eq_ignore_ascii_case(&window.app_id))
                .count()
                != 1
        {
            return None;
        }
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
    fn monitor_budget_prioritizes_focus_and_rejects_ambiguous_audio() {
        let mut data = Sources::default();
        for i in 0..20 {
            let name = format!("game{i}");
            data.windows.push(Window {
                id: i.to_string(),
                app_id: name.clone(),
                title: name.clone(),
            });
            data.streams.push((i, name));
        }
        data.selected.window = Some(data.windows[19].clone());
        assert_eq!(data.monitors().len(), 4);
        assert_eq!(data.monitors()[0].1, 19);
        data.streams.push((20, "GAME19".into()));
        assert_eq!(data.match_stream(&data.windows[19]), None);
        data.windows.push(data.windows[0].clone());
        assert_eq!(data.match_stream(&data.windows[0]), None);
    }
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

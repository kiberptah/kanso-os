use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl WindowGeometry {
    pub fn aspect_ratio(self) -> f64 {
        if self.width > 1.0 && self.height > 1.0 {
            self.width / self.height
        } else {
            16.0 / 10.0
        }
    }

    pub fn center(self) -> (f64, f64) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowEntry {
    pub id: i64,
    pub app_id: String,
    pub title: String,
    pub output_id: i64,
    pub output_name: String,
    pub geometry: WindowGeometry,
    pub last_focus_timestamp: u64,
    pub activated: bool,
    pub minimized: bool,
    pub sticky: bool,
    pub fullscreen: bool,
    pub wset_index: i64,
    #[serde(default)]
    pub icon_name: Option<String>,
}

impl WindowEntry {
    pub fn display_title(&self) -> &str {
        let trimmed = self.title.trim();
        if !trimmed.is_empty() && trimmed != "nil" {
            trimmed
        } else if !self.app_id.trim().is_empty() && self.app_id != "nil" {
            self.app_id.trim()
        } else {
            "Window"
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepDirection {
    Next,
    Prev,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SwitcherSession {
    pub windows: Vec<WindowEntry>,
    pub selected: usize,
    pub hold_mode: bool,
}

impl SwitcherSession {
    /// Open a new switcher session given MRU-ordered windows (`windows[0]` is most recent).
    /// Returns `None` if there are no switchable windows.
    pub fn open(
        windows: Vec<WindowEntry>,
        direction: StepDirection,
        hold_mode: bool,
    ) -> Option<Self> {
        if windows.is_empty() {
            return None;
        }
        let selected = match (windows.len(), direction) {
            (1, _) => 0,
            (_, StepDirection::Next) => 1,
            (n, StepDirection::Prev) => n - 1,
        };
        Some(Self {
            windows,
            selected,
            hold_mode,
        })
    }

    /// Open interactively (selecting index 0 if 1 window, or index 1 if multiple windows).
    pub fn open_interactive(windows: Vec<WindowEntry>) -> Option<Self> {
        Self::open(windows, StepDirection::Next, false)
    }

    pub fn step(&mut self, direction: StepDirection) -> usize {
        let len = self.windows.len();
        if len <= 1 {
            self.selected = 0;
            return 0;
        }
        self.selected = match direction {
            StepDirection::Next => (self.selected + 1) % len,
            StepDirection::Prev => (self.selected + len - 1) % len,
        };
        self.selected
    }

    pub fn index_of(&self, view_id: i64) -> Option<usize> {
        self.windows.iter().position(|w| w.id == view_id)
    }

    pub fn select(&mut self, index: usize) -> Option<&WindowEntry> {
        if index < self.windows.len() {
            self.selected = index;
            Some(&self.windows[index])
        } else {
            None
        }
    }

    pub fn select_by_id(&mut self, view_id: i64) -> Option<&WindowEntry> {
        let idx = self.index_of(view_id)?;
        self.select(idx)
    }

    pub fn remove_at(&mut self, index: usize) -> Option<WindowEntry> {
        if index >= self.windows.len() {
            return None;
        }
        let removed = self.windows.remove(index);
        if self.windows.is_empty() {
            self.selected = 0;
        } else if index < self.selected {
            self.selected -= 1;
        } else if self.selected >= self.windows.len() {
            self.selected = self.windows.len() - 1;
        }
        Some(removed)
    }

    pub fn remove_by_id(&mut self, view_id: i64) -> Option<WindowEntry> {
        let idx = self.index_of(view_id)?;
        self.remove_at(idx)
    }

    pub fn select_first(&mut self) -> usize {
        self.selected = 0;
        0
    }

    pub fn select_last(&mut self) -> usize {
        self.selected = self.windows.len().saturating_sub(1);
        self.selected
    }

    pub fn selected_window(&self) -> Option<&WindowEntry> {
        self.windows.get(self.selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_window(id: i64, title: &str) -> WindowEntry {
        WindowEntry {
            id,
            app_id: format!("app-{id}"),
            title: title.to_string(),
            output_id: 1,
            output_name: "HDMI-A-1".to_string(),
            geometry: WindowGeometry {
                x: 0.0,
                y: 0.0,
                width: 1280.0,
                height: 720.0,
            },
            last_focus_timestamp: id as u64,
            activated: id == 1,
            minimized: false,
            sticky: false,
            fullscreen: false,
            wset_index: 1,
            icon_name: None,
        }
    }

    #[test]
    fn empty_windows_returns_none() {
        assert!(SwitcherSession::open(vec![], StepDirection::Next, true).is_none());
    }

    #[test]
    fn single_window_stays_on_zero() {
        let mut s =
            SwitcherSession::open(vec![sample_window(1, "Solo")], StepDirection::Next, true)
                .unwrap();
        assert_eq!(s.selected, 0);
        assert_eq!(s.step(StepDirection::Next), 0);
        assert_eq!(s.step(StepDirection::Prev), 0);
    }

    #[test]
    fn next_starts_at_previous_mru_and_wraps() {
        let wins = vec![
            sample_window(1, "Active"),
            sample_window(2, "Second"),
            sample_window(3, "Third"),
        ];
        let mut s = SwitcherSession::open(wins, StepDirection::Next, true).unwrap();
        assert_eq!(s.selected, 1);
        assert_eq!(s.selected_window().unwrap().id, 2);
        assert_eq!(s.step(StepDirection::Next), 2);
        assert_eq!(s.step(StepDirection::Next), 0);
        assert_eq!(s.step(StepDirection::Prev), 2);
    }

    #[test]
    fn prev_starts_at_last_window() {
        let wins = vec![
            sample_window(1, "Active"),
            sample_window(2, "Second"),
            sample_window(3, "Third"),
        ];
        let s = SwitcherSession::open(wins, StepDirection::Prev, true).unwrap();
        assert_eq!(s.selected, 2);
        assert_eq!(s.selected_window().unwrap().id, 3);
    }

    #[test]
    fn remove_by_id_keeps_selection_stable_and_handles_empty() {
        let wins = vec![
            sample_window(10, "A"),
            sample_window(20, "B"),
            sample_window(30, "C"),
            sample_window(40, "D"),
        ];
        let mut s = SwitcherSession::open(wins, StepDirection::Next, true).unwrap();
        // Selected is index 1 (id=20). Move to index 2 (id=30).
        s.step(StepDirection::Next);
        assert_eq!(s.selected, 2);
        assert_eq!(s.selected_window().unwrap().id, 30);

        // Removing window before selection decrements selected index to keep id=30 selected.
        assert_eq!(s.remove_by_id(10).unwrap().id, 10);
        assert_eq!(s.selected, 1);
        assert_eq!(s.selected_window().unwrap().id, 30);

        // Removing window after selection keeps id=30 at index 1.
        assert_eq!(s.remove_by_id(40).unwrap().id, 40);
        assert_eq!(s.selected, 1);
        assert_eq!(s.selected_window().unwrap().id, 30);

        // Removing the selected last window clamps selection to the remaining window (id=20).
        assert_eq!(s.remove_by_id(30).unwrap().id, 30);
        assert_eq!(s.selected, 0);
        assert_eq!(s.selected_window().unwrap().id, 20);

        // Removing non-existent id is a no-op.
        assert!(s.remove_by_id(999).is_none());
        assert_eq!(s.windows.len(), 1);

        // Removing the sole remaining window leaves an empty session with selected=0.
        assert_eq!(s.remove_by_id(20).unwrap().id, 20);
        assert!(s.windows.is_empty());
        assert_eq!(s.selected, 0);
        assert!(s.selected_window().is_none());
    }

    #[test]
    fn remove_selected_middle_window_advances_to_next_entry() {
        let wins = vec![
            sample_window(1, "First"),
            sample_window(2, "Second"),
            sample_window(3, "Third"),
        ];
        let mut s = SwitcherSession::open(wins, StepDirection::Next, true).unwrap();
        assert_eq!(s.selected_window().unwrap().id, 2);

        assert_eq!(s.remove_by_id(2).unwrap().id, 2);
        assert_eq!(s.selected, 1);
        assert_eq!(s.selected_window().unwrap().id, 3);
        assert_eq!(s.select_by_id(1).unwrap().id, 1);
        assert_eq!(s.selected, 0);
    }
}

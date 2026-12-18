use crate::fonts::load_font_config;
use crate::fs_util::write_or_plan;
use crate::paths::KansoPaths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskbarEdge {
    Bottom,
    Top,
    Left,
    Right,
}

impl TaskbarEdge {
    pub const ALL: &'static [TaskbarEdge] = &[
        TaskbarEdge::Bottom,
        TaskbarEdge::Top,
        TaskbarEdge::Left,
        TaskbarEdge::Right,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskbarEdge::Bottom => "bottom",
            TaskbarEdge::Top => "top",
            TaskbarEdge::Left => "left",
            TaskbarEdge::Right => "right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskbarEdge::Bottom => "Bottom",
            TaskbarEdge::Top => "Top",
            TaskbarEdge::Left => "Left",
            TaskbarEdge::Right => "Right",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "bottom" => Some(TaskbarEdge::Bottom),
            "top" => Some(TaskbarEdge::Top),
            "left" => Some(TaskbarEdge::Left),
            "right" => Some(TaskbarEdge::Right),
            _ => None,
        }
    }

    pub fn is_vertical(self) -> bool {
        matches!(self, TaskbarEdge::Left | TaskbarEdge::Right)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskbarLayer {
    Top,
    Bottom,
    Overlay,
}

impl TaskbarLayer {
    pub const ALL: &'static [TaskbarLayer] = &[
        TaskbarLayer::Top,
        TaskbarLayer::Bottom,
        TaskbarLayer::Overlay,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskbarLayer::Top => "top",
            TaskbarLayer::Bottom => "bottom",
            TaskbarLayer::Overlay => "overlay",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskbarLayer::Top => "Top (Default)",
            TaskbarLayer::Bottom => "Bottom",
            TaskbarLayer::Overlay => "Overlay",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "top" => Some(TaskbarLayer::Top),
            "bottom" => Some(TaskbarLayer::Bottom),
            "overlay" => Some(TaskbarLayer::Overlay),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskbarMonitorMode {
    AllMonitors,
    PrimaryOnly,
}

impl TaskbarMonitorMode {
    pub const ALL: &'static [TaskbarMonitorMode] = &[
        TaskbarMonitorMode::AllMonitors,
        TaskbarMonitorMode::PrimaryOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TaskbarMonitorMode::AllMonitors => "All Monitors",
            TaskbarMonitorMode::PrimaryOnly => "Primary Monitor Only",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TaskbarOverflowMode {
    #[default]
    Tray,
    Apps,
}

impl TaskbarOverflowMode {
    pub const ALL: &'static [TaskbarOverflowMode] =
        &[TaskbarOverflowMode::Tray, TaskbarOverflowMode::Apps];

    pub fn as_str(self) -> &'static str {
        match self {
            TaskbarOverflowMode::Tray => "tray",
            TaskbarOverflowMode::Apps => "apps",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskbarOverflowMode::Tray => "Tray icons",
            TaskbarOverflowMode::Apps => "Taskbar apps",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "tray" | "tray-icons" | "tray_icons" => Some(TaskbarOverflowMode::Tray),
            "apps" | "taskbar-apps" | "taskbar_apps" | "windows" => Some(TaskbarOverflowMode::Apps),
            _ => None,
        }
    }
}

pub const TASKBAR_MIN_THICKNESS_PX: i32 = 28;
pub const TASKBAR_MAX_THICKNESS_PX: i32 = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClockDateSeparator {
    Slash,
    Dot,
    Hyphen,
    Space,
}

impl ClockDateSeparator {
    pub const ALL: &'static [ClockDateSeparator] = &[
        ClockDateSeparator::Slash,
        ClockDateSeparator::Dot,
        ClockDateSeparator::Hyphen,
        ClockDateSeparator::Space,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ClockDateSeparator::Slash => "slash",
            ClockDateSeparator::Dot => "dot",
            ClockDateSeparator::Hyphen => "hyphen",
            ClockDateSeparator::Space => "space",
        }
    }

    pub fn as_char(self) -> char {
        match self {
            ClockDateSeparator::Slash => '/',
            ClockDateSeparator::Dot => '.',
            ClockDateSeparator::Hyphen => '-',
            ClockDateSeparator::Space => ' ',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ClockDateSeparator::Slash => "Slash (/)",
            ClockDateSeparator::Dot => "Period (.)",
            ClockDateSeparator::Hyphen => "Hyphen (-)",
            ClockDateSeparator::Space => "Space (␣)",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "slash" | "/" => Some(ClockDateSeparator::Slash),
            "dot" | "period" | "." => Some(ClockDateSeparator::Dot),
            "hyphen" | "dash" | "-" => Some(ClockDateSeparator::Hyphen),
            "space" | " " => Some(ClockDateSeparator::Space),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClockDateFormat {
    Us,
    Uk,
    Iso,
    ShortDay,
    Compact,
    DayMonth,
    MonthDay,
}

impl ClockDateFormat {
    pub const ALL: &'static [ClockDateFormat] = &[
        ClockDateFormat::Us,
        ClockDateFormat::Uk,
        ClockDateFormat::Iso,
        ClockDateFormat::ShortDay,
        ClockDateFormat::Compact,
        ClockDateFormat::DayMonth,
        ClockDateFormat::MonthDay,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ClockDateFormat::Us => "us",
            ClockDateFormat::Uk => "uk",
            ClockDateFormat::Iso => "iso",
            ClockDateFormat::ShortDay => "short_day",
            ClockDateFormat::Compact => "compact",
            ClockDateFormat::DayMonth => "day_month",
            ClockDateFormat::MonthDay => "month_day",
        }
    }

    pub fn uses_separator(self) -> bool {
        !matches!(self, ClockDateFormat::DayMonth | ClockDateFormat::MonthDay)
    }

    pub fn label(self, sep: ClockDateSeparator) -> String {
        let s = sep.as_char();
        match self {
            ClockDateFormat::Us => format!("M{s}d{s}yyyy"),
            ClockDateFormat::Uk => format!("dd{s}MM{s}yyyy"),
            ClockDateFormat::Iso => format!("yyyy{s}MM{s}dd"),
            ClockDateFormat::ShortDay => format!("ddd dd{s}MM{s}yy"),
            ClockDateFormat::Compact => format!("dd{s}MM{s}yy"),
            ClockDateFormat::DayMonth => "ddd, MMM d".to_string(),
            ClockDateFormat::MonthDay => "MMM d".to_string(),
        }
    }

    pub fn strftime_pattern(self, sep: ClockDateSeparator, split_weekday: bool) -> String {
        let s = sep.as_char();
        match self {
            ClockDateFormat::Us => format!("%-m{s}%-d{s}%Y"),
            ClockDateFormat::Uk => format!("%d{s}%m{s}%Y"),
            ClockDateFormat::Iso => format!("%Y{s}%m{s}%d"),
            ClockDateFormat::ShortDay => {
                if split_weekday {
                    format!("%a\\n%d{s}%m{s}%y")
                } else {
                    format!("%a %d{s}%m{s}%y")
                }
            }
            ClockDateFormat::Compact => format!("%d{s}%m{s}%y"),
            ClockDateFormat::DayMonth => {
                if split_weekday {
                    "%a\\n%b %-d".to_string()
                } else {
                    "%a, %b %-d".to_string()
                }
            }
            ClockDateFormat::MonthDay => "%b %-d".to_string(),
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "us" => Some(ClockDateFormat::Us),
            "uk" => Some(ClockDateFormat::Uk),
            "iso" => Some(ClockDateFormat::Iso),
            "short_day" | "shortday" => Some(ClockDateFormat::ShortDay),
            "compact" => Some(ClockDateFormat::Compact),
            "day_month" | "daymonth" => Some(ClockDateFormat::DayMonth),
            "month_day" | "monthday" => Some(ClockDateFormat::MonthDay),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskbarConfig {
    // Position & geometry
    pub edge: TaskbarEdge,
    pub locked: bool,
    pub overflow_mode: TaskbarOverflowMode,
    pub thickness_px: i32,
    pub size_percent: i32,
    pub margin_px: i32,
    pub monitor_mode: TaskbarMonitorMode,
    pub layer: TaskbarLayer,
    pub auto_hide_ms: i32,

    // Window list (taskbar widget)
    pub show_labels: bool,
    pub show_tooltips: bool,
    pub preview_width_px: i32,
    pub app_spacing_px: i32,
    pub group_windows: bool,
    pub filter_workspace: bool,

    // Modules & quick actions
    pub show_start_button: bool,
    pub show_workspace_switcher: bool,
    pub workspace_scroll_wrap: bool,
    pub show_tray: bool,
    pub show_audio_button: bool,
    pub show_keyboard_layout: bool,
    pub show_notifications_button: bool,
    pub show_clock: bool,
    pub show_show_desktop: bool,

    // Clock & typography
    pub clock_24h: bool,
    pub clock_show_seconds: bool,
    pub clock_show_date: bool,
    pub clock_date_format: ClockDateFormat,
    pub clock_date_separator: ClockDateSeparator,
    pub clock_fit_taskbar: bool,
    pub clock_fit_independent: bool,
    pub clock_two_line: bool,
    pub clock_time_first: bool,
    pub week_starts_on_sunday: bool,
    pub font_size_px: i32,
    pub font_family: String,
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            edge: TaskbarEdge::Bottom,
            locked: true,
            overflow_mode: TaskbarOverflowMode::Tray,
            thickness_px: 53,
            size_percent: 100,
            margin_px: 0,
            monitor_mode: TaskbarMonitorMode::AllMonitors,
            layer: TaskbarLayer::Top,
            auto_hide_ms: 0,

            show_labels: false,
            show_tooltips: true,
            preview_width_px: 200,
            app_spacing_px: 2,
            group_windows: true,
            filter_workspace: true,

            show_start_button: true,
            show_workspace_switcher: true,
            workspace_scroll_wrap: false,
            show_tray: true,
            show_audio_button: true,
            show_keyboard_layout: true,
            show_notifications_button: true,
            show_clock: true,
            show_show_desktop: true,

            clock_24h: true,
            clock_show_seconds: false,
            clock_show_date: true,
            clock_date_format: ClockDateFormat::DayMonth,
            clock_date_separator: ClockDateSeparator::Dot,
            clock_fit_taskbar: true,
            clock_fit_independent: true,
            clock_two_line: false,
            clock_time_first: false,
            week_starts_on_sunday: false,
            font_size_px: 16,
            font_family: "Google Sans".to_string(),
        }
    }
}

impl TaskbarConfig {
    pub fn time_format_str(&self) -> String {
        let vertical = self.edge.is_vertical();
        let split_weekday = vertical && !self.clock_two_line;
        let time_part = if self.clock_24h {
            if self.clock_show_seconds {
                "%H:%M:%S".to_string()
            } else {
                "%H:%M".to_string()
            }
        } else {
            let ampm_sep = if vertical && !self.clock_two_line {
                "\\n"
            } else {
                " "
            };
            if self.clock_show_seconds {
                format!("%I:%M:%S{ampm_sep}%p")
            } else {
                format!("%I:%M{ampm_sep}%p")
            }
        };
        if !self.clock_show_date {
            return time_part;
        }
        let date_part = self
            .clock_date_format
            .strftime_pattern(self.clock_date_separator, split_weekday);
        let sep = if vertical || self.clock_two_line {
            "\\n"
        } else {
            "  "
        };
        if self.clock_time_first {
            format!("{time_part}{sep}{date_part}")
        } else {
            format!("{date_part}{sep}{time_part}")
        }
    }

    pub fn tooltip_format_str(&self) -> &'static str {
        if self.clock_24h {
            "%A, %d %B %Y — %H:%M"
        } else {
            "%A, %d %B %Y — %I:%M %p"
        }
    }

    /// Returns the number of lines in the first clock group (time or date) when
    /// independent time/date auto-sizing splits `label#clock` on vertical taskbars,
    /// or `0` when uniform sizing applies.
    pub fn clock_fit_split_lines(&self) -> u32 {
        if !self.clock_fit_taskbar || !self.clock_fit_independent || !self.clock_show_date {
            return 0;
        }
        if !self.edge.is_vertical() {
            return 0;
        }
        let split_weekday = !self.clock_two_line;
        let time_lines = if !self.clock_24h && !self.clock_two_line {
            2
        } else {
            1
        };
        let date_lines = if split_weekday
            && matches!(
                self.clock_date_format,
                ClockDateFormat::ShortDay | ClockDateFormat::DayMonth
            ) {
            2
        } else {
            1
        };
        if self.clock_time_first {
            time_lines
        } else {
            date_lines
        }
    }
}

/// Loads `TaskbarConfig` by parsing `~/.config/sfwbar/sfwbar.config` (falling back to Kanso defaults).
pub fn load_taskbar_config(paths: &KansoPaths) -> TaskbarConfig {
    let mut cfg = TaskbarConfig::default();
    let ui_font = load_font_config(paths).ui_family;
    if !ui_font.trim().is_empty() {
        cfg.font_family = ui_font;
    }

    let Ok(raw) = fs::read_to_string(paths.sfwbar_config()) else {
        return cfg;
    };
    parse_sfwbar_config(&raw, &cfg.font_family)
}

/// Pure parser for Kanso OS `sfwbar.config` (`#Api2` format).
pub fn parse_sfwbar_config(raw: &str, fallback_font: &str) -> TaskbarConfig {
    let mut cfg = TaskbarConfig {
        font_family: fallback_font.to_string(),
        ..TaskbarConfig::default()
    };

    let (body, css) = match raw.split_once("#CSS") {
        Some((b, c)) => (b, c),
        None => (raw, ""),
    };

    // Detect presence of optional module blocks inside the bar config
    cfg.show_start_button = body.contains("style = \"start_btn\"");
    cfg.show_workspace_switcher = body.contains("widget \"workspaces.widget\"");
    cfg.show_tray = body.lines().any(|l| l.trim().starts_with("tray {"));
    cfg.show_audio_button = body.contains("class = \"audio_btn\"")
        || body.contains("Exec(\"kanso-volume")
        || body.contains("Exec(\"kanso-settings --page sound\")")
        || body.contains("Exec(\"pavucontrol\")");
    cfg.show_keyboard_layout = body.contains("widget \"language.widget\"");
    cfg.show_notifications_button = body.contains("class = \"notifications_btn\"")
        || body.contains("Exec(\"kanso-notifications")
        || body.contains("Exec(\"swaync-client -t\")");
    cfg.show_clock = body.contains("widget \"clock.widget\"");
    cfg.show_show_desktop = body.contains("widget \"showdesktop.widget\"");
    cfg.monitor_mode = if body
        .lines()
        .any(|l| l.trim().starts_with("mirror") && l.contains('*'))
    {
        TaskbarMonitorMode::AllMonitors
    } else {
        TaskbarMonitorMode::PrimaryOnly
    };

    let mut in_taskbar = false;
    let mut in_clock = false;
    let mut explicit_preview_width: Option<i32> = None;
    let mut explicit_app_spacing: Option<i32> = None;
    let mut explicit_date_format: Option<ClockDateFormat> = None;
    let mut explicit_date_separator: Option<ClockDateSeparator> = None;
    let mut explicit_clock_fit_taskbar: Option<bool> = None;
    let mut explicit_clock_fit_independent: Option<bool> = None;
    let mut explicit_clock_two_line: Option<bool> = None;
    let mut explicit_clock_time_first: Option<bool> = None;
    let mut explicit_workspace_scroll_wrap: Option<bool> = None;

    for line in body.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("# kanso_workspace_scroll_wrap =") {
            if let Some(b) = parse_bool(rest) {
                explicit_workspace_scroll_wrap = Some(b);
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_preview_width =") {
            if let Ok(px) = rest.trim().parse::<i32>() {
                explicit_preview_width = Some(px.clamp(120, 480));
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_app_spacing =") {
            if let Ok(px) = rest.trim().parse::<i32>() {
                explicit_app_spacing = Some(px.clamp(0, 10));
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_clock_date_format =") {
            if let Some(fmt) = ClockDateFormat::parse(rest) {
                explicit_date_format = Some(fmt);
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_clock_date_separator =") {
            if let Some(sep) = ClockDateSeparator::parse(rest) {
                explicit_date_separator = Some(sep);
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_clock_fit_taskbar =") {
            if let Some(b) = parse_bool(rest) {
                explicit_clock_fit_taskbar = Some(b);
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_clock_fit_independent =") {
            if let Some(b) = parse_bool(rest) {
                explicit_clock_fit_independent = Some(b);
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_clock_two_line =") {
            if let Some(b) = parse_bool(rest) {
                explicit_clock_two_line = Some(b);
            }
            continue;
        }
        if let Some(rest) = t.strip_prefix("# kanso_clock_time_first =") {
            if let Some(b) = parse_bool(rest) {
                explicit_clock_time_first = Some(b);
            }
            continue;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with("taskbar {") {
            in_taskbar = true;
            // In sfwbar, omitting `group` or `filter` inside `taskbar { ... }` disables them.
            cfg.group_windows = false;
            cfg.filter_workspace = false;
            continue;
        }
        if t.starts_with("widget \"clock.widget\"") {
            in_clock = true;
            continue;
        }
        if t == "}" {
            in_taskbar = false;
            in_clock = false;
            continue;
        }

        if let Some(rest) = t.strip_prefix("Set ThicknessHint") {
            if let Some(val) = rest.split_once('=').map(|(_, v)| v.trim()) {
                if let Some(px) = parse_px_i32(val) {
                    cfg.thickness_px = px.clamp(TASKBAR_MIN_THICKNESS_PX, TASKBAR_MAX_THICKNESS_PX);
                }
            }
            continue;
        }

        let Some((k_raw, v_raw)) = t.split_once('=') else {
            continue;
        };
        let key = k_raw.trim();
        let val = v_raw.trim().trim_end_matches(';').trim();

        if in_taskbar {
            match key {
                "labels" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_labels = b;
                    }
                }
                "tooltips" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_tooltips = b;
                    }
                }
                "group" => {
                    cfg.group_windows = matches!(
                        val.trim().trim_matches('"').to_ascii_lowercase().as_str(),
                        "popup" | "true" | "1" | "yes"
                    );
                }
                "filter" => {
                    cfg.filter_workspace = val.trim_matches('"').eq_ignore_ascii_case("workspace");
                }
                _ => {}
            }
        } else if in_clock {
            match key {
                "disable" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_clock = !b;
                    }
                }
                "time_format" => {
                    let fmt = val.trim_matches('"');
                    cfg.clock_24h = !fmt.contains("%I") && !fmt.contains("%p");
                    cfg.clock_show_seconds = fmt.contains("%S");
                    cfg.clock_show_date = fmt.contains("%a")
                        || fmt.contains("%b")
                        || fmt.contains("%d")
                        || fmt.contains("%m")
                        || fmt.contains("%Y")
                        || fmt.contains("%y");
                    if explicit_date_format.is_none() || explicit_date_separator.is_none() {
                        let (inferred_fmt, inferred_sep) = infer_date_format_from_strftime(fmt);
                        if explicit_date_format.is_none() {
                            if let Some(df) = inferred_fmt {
                                cfg.clock_date_format = df;
                            }
                        }
                        if explicit_date_separator.is_none() {
                            if let Some(ds) = inferred_sep {
                                cfg.clock_date_separator = ds;
                            }
                        }
                    }
                }
                "week_starts_on_sunday" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.week_starts_on_sunday = b;
                    }
                }
                _ => {}
            }
        } else {
            match key {
                "edge" => {
                    if let Some(e) = TaskbarEdge::parse(val) {
                        cfg.edge = e;
                    }
                }
                "locked" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.locked = b;
                    }
                }
                "overflow" => {
                    if let Some(mode) = TaskbarOverflowMode::parse(val) {
                        cfg.overflow_mode = mode;
                    }
                }
                "layer" => {
                    if let Some(l) = TaskbarLayer::parse(val) {
                        cfg.layer = l;
                    }
                }
                "size" => {
                    let clean = val.trim_matches('"').trim_end_matches('%').trim();
                    if let Ok(pct) = clean.parse::<i32>() {
                        cfg.size_percent = pct.clamp(30, 100);
                    }
                }
                "margin" => {
                    if let Some(px) = parse_px_i32(val) {
                        cfg.margin_px = px.clamp(0, 24);
                    }
                }
                "sensor" => {
                    if let Ok(ms) = val.trim_matches('"').parse::<i32>() {
                        cfg.auto_hide_ms = ms.clamp(0, 5000);
                    }
                }
                _ => {}
            }
        }
    }

    // Parse CSS properties (font-family, font-size, app spacing, preview size, clock fit-size)
    let mut in_label_css = false;
    let mut in_clock_css = false;
    let mut in_taskbar_grid_css = false;
    let mut in_preview_thumb_css = false;
    for line in css.lines() {
        let t = line.trim();
        if t.starts_with("label {") || t == "label{" {
            in_label_css = true;
            continue;
        }
        if t.starts_with("label#clock {") || t == "label#clock{" {
            in_clock_css = true;
            continue;
        }
        if t == "grid#taskbar {" || t == "grid#taskbar{" {
            in_taskbar_grid_css = true;
            continue;
        }
        if t.starts_with("#taskbar_preview_thumb") || t.starts_with("box#taskbar_preview_thumb") {
            in_preview_thumb_css = true;
            continue;
        }
        if t == "}" {
            in_label_css = false;
            in_clock_css = false;
            in_taskbar_grid_css = false;
            in_preview_thumb_css = false;
            continue;
        }
        if in_label_css {
            if let Some(rest) = t.strip_prefix("font-family:") {
                if let Some(first) = rest.split(',').next() {
                    let fam = first.trim().trim_end_matches(';').trim_matches('"').trim();
                    if !fam.is_empty() {
                        cfg.font_family = fam.to_string();
                    }
                }
            } else if let Some(rest) = t.strip_prefix("font-size:") {
                if let Some(px) = parse_font_size_to_10pt_px(rest) {
                    cfg.font_size_px = px.clamp(10, 18);
                }
            }
        } else if in_clock_css {
            if let Some(rest) = t.strip_prefix("-GtkWidget-fit-size:") {
                if let Some(b) = parse_bool(rest.trim().trim_end_matches(';')) {
                    cfg.clock_fit_taskbar = b;
                }
            } else if let Some(rest) = t.strip_prefix("-GtkWidget-fit-size-split:") {
                if let Ok(lines) = rest.trim().trim_end_matches(';').trim().parse::<u32>() {
                    cfg.clock_fit_independent = lines > 0;
                }
            }
        } else if in_taskbar_grid_css {
            if let Some(rest) = t
                .strip_prefix("-GtkWidget-column-spacing:")
                .or_else(|| t.strip_prefix("-GtkWidget-row-spacing:"))
            {
                if let Some(px) = parse_px_i32(rest) {
                    cfg.app_spacing_px = px.clamp(0, 10);
                }
            }
        } else if in_preview_thumb_css {
            if let Some(rest) = t.strip_prefix("min-width:") {
                if let Some(px) = parse_px_i32(rest) {
                    cfg.preview_width_px = px.clamp(120, 480);
                }
            }
        }
    }

    if let Some(px) = explicit_preview_width {
        cfg.preview_width_px = px;
    }
    if let Some(px) = explicit_app_spacing {
        cfg.app_spacing_px = px;
    }
    if let Some(df) = explicit_date_format {
        cfg.clock_date_format = df;
    }
    if let Some(ds) = explicit_date_separator {
        cfg.clock_date_separator = ds;
    }
    if let Some(fit) = explicit_clock_fit_taskbar {
        cfg.clock_fit_taskbar = fit;
    }
    if let Some(fit_indep) = explicit_clock_fit_independent {
        cfg.clock_fit_independent = fit_indep;
    }
    if let Some(two_line) = explicit_clock_two_line {
        cfg.clock_two_line = two_line;
    }
    if let Some(time_first) = explicit_clock_time_first {
        cfg.clock_time_first = time_first;
    }
    if let Some(wrap) = explicit_workspace_scroll_wrap {
        cfg.workspace_scroll_wrap = wrap;
    }

    cfg
}

fn infer_date_format_from_strftime(
    fmt: &str,
) -> (Option<ClockDateFormat>, Option<ClockDateSeparator>) {
    if fmt.contains("%b") {
        let df = if fmt.contains("%a") {
            ClockDateFormat::DayMonth
        } else {
            ClockDateFormat::MonthDay
        };
        return (Some(df), None);
    }
    for &sep in ClockDateSeparator::ALL {
        let s = sep.as_char();
        if fmt.contains(&format!("%-m{s}%-d{s}%Y")) {
            return (Some(ClockDateFormat::Us), Some(sep));
        }
        if fmt.contains(&format!("%d{s}%m{s}%Y")) {
            return (Some(ClockDateFormat::Uk), Some(sep));
        }
        if fmt.contains(&format!("%Y{s}%m{s}%d")) {
            return (Some(ClockDateFormat::Iso), Some(sep));
        }
        if fmt.contains(&format!("%d{s}%m{s}%y")) {
            let df = if fmt.contains("%a") {
                ClockDateFormat::ShortDay
            } else {
                ClockDateFormat::Compact
            };
            return (Some(df), Some(sep));
        }
    }
    (None, None)
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

fn parse_px_i32(raw: &str) -> Option<i32> {
    let clean = raw
        .trim()
        .trim_end_matches(';')
        .trim()
        .trim_matches('"')
        .trim_end_matches("px")
        .trim();
    clean.parse::<i32>().ok()
}

/// Converts a reference CSS pixel size (measured at 10pt / 96 DPI, where 1rem = 40/3 px)
/// into a clean relative `rem` string so sfwbar text scales dynamically with system font size.
pub fn format_rem_from_10pt_px(px: i32) -> String {
    let rem = (px as f64) * 0.075;
    let raw = format!("{rem:.3}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}rem")
}

/// Parses an sfwbar CSS `font-size` declaration (`1.2rem` or legacy `16px`) back into its
/// equivalent pixel size at the 10pt reference point.
fn parse_font_size_to_10pt_px(raw: &str) -> Option<i32> {
    let clean = raw
        .trim()
        .trim_end_matches(';')
        .trim()
        .trim_matches('"')
        .trim();
    if let Some(rem_str) = clean.strip_suffix("rem") {
        let rem = rem_str.trim().parse::<f64>().ok()?;
        return Some((rem / 0.075).round() as i32);
    }
    parse_px_i32(clean)
}

/// Renders a complete, clean sfwbar 1.0 `#Api2` configuration file from `TaskbarConfig`.
pub fn render_sfwbar_config(cfg: &TaskbarConfig) -> String {
    let thickness = cfg
        .thickness_px
        .clamp(TASKBAR_MIN_THICKNESS_PX, TASKBAR_MAX_THICKNESS_PX);
    let size_pct = cfg.size_percent.clamp(30, 100);
    let margin = cfg.margin_px.clamp(0, 24);
    let auto_hide = cfg.auto_hide_ms.clamp(0, 5000);
    let font_size = cfg.font_size_px.clamp(10, 18);
    let preview_w = cfg.preview_width_px.clamp(120, 480);
    let preview_h = ((preview_w as f64) * 0.58).round() as i32;
    let app_spacing = cfg.app_spacing_px.clamp(0, 10);
    let font_family = if cfg.font_family.trim().is_empty() {
        "Google Sans"
    } else {
        cfg.font_family.trim()
    };

    let vertical = cfg.edge.is_vertical();
    let exclusive_zone = if auto_hide > 0 { "0" } else { "auto" };

    let mut out = String::new();
    out.push_str("#Api2\n");
    out.push_str("# Kanso OS — Classic Windows-Style Stacking Taskbar (sfwbar 1.0 #Api2)\n");
    out.push_str("# Visual colors, typography, and extruded surface styling are inherited from\n");
    out.push_str(
        "# ~/.config/kanso/{tokens,typography,extruded}.css so Dark/Light and extruded seams stay atomic.\n",
    );
    out.push_str(&format!("# kanso_preview_width = {preview_w}\n"));
    out.push_str(&format!("# kanso_app_spacing = {app_spacing}\n"));
    out.push_str(&format!(
        "# kanso_workspace_scroll_wrap = {}\n",
        cfg.workspace_scroll_wrap
    ));
    out.push_str(&format!(
        "# kanso_clock_date_format = {}\n",
        cfg.clock_date_format.as_str()
    ));
    out.push_str(&format!(
        "# kanso_clock_date_separator = {}\n",
        cfg.clock_date_separator.as_str()
    ));
    out.push_str(&format!(
        "# kanso_clock_fit_taskbar = {}\n",
        cfg.clock_fit_taskbar
    ));
    out.push_str(&format!(
        "# kanso_clock_fit_independent = {}\n",
        cfg.clock_fit_independent
    ));
    out.push_str(&format!(
        "# kanso_clock_two_line = {}\n",
        cfg.clock_two_line
    ));
    out.push_str(&format!(
        "# kanso_clock_time_first = {}\n\n",
        cfg.clock_time_first
    ));
    out.push_str("Set ImagePath = \"icons/misc\"\n");
    out.push_str(&format!("Set ThicknessHint = \"{thickness}px\"\n\n"));
    if cfg.show_audio_button {
        out.push_str("module(\"pulsectl\")\n");
    }
    out.push_str("include \"winops.widget\"\n\n");

    let flow_dir = if vertical { "bottom" } else { "right" };
    out.push_str("bar {\n");
    out.push_str(&format!("  edge = \"{}\"\n", cfg.edge.as_str()));
    out.push_str(&format!("  layer = \"{}\"\n", cfg.layer.as_str()));
    out.push_str(&format!("  locked = {}\n", cfg.locked));
    out.push_str(&format!(
        "  overflow = \"{}\"\n",
        cfg.overflow_mode.as_str()
    ));
    out.push_str(&format!(
        "  css = \"* {{ -GtkWidget-direction: {flow_dir}; }}\"\n"
    ));
    if cfg.monitor_mode == TaskbarMonitorMode::AllMonitors {
        out.push_str("  mirror = \"*\"\n");
    }
    if size_pct < 100 {
        out.push_str(&format!("  size = \"{size_pct}%\"\n"));
        if vertical {
            out.push_str("  valign = \"center\"\n");
        } else {
            out.push_str("  halign = \"center\"\n");
        }
    }
    if margin > 0 {
        // sfwbar parses bar.margin via g_value_get_int, so it must be an unquoted integer
        out.push_str(&format!("  margin = {margin}\n"));
    }
    out.push_str(&format!("  exclusive_zone = \"{exclusive_zone}\"\n"));
    if auto_hide > 0 {
        out.push_str(&format!("  sensor = {auto_hide}\n"));
        out.push_str("  sensor_delay = 150\n");
        out.push_str("  transition = 180\n");
    }

    if cfg.show_start_button {
        out.push_str("\n  # Start / App Launcher button\n");
        out.push_str("  button {\n");
        out.push_str("    style = \"start_btn\"\n");
        out.push_str("    value = \"view-app-grid-symbolic\"\n");
        out.push_str("    action[LeftClick] = Exec(\"kanso-launcher toggle\")\n");
        out.push_str("  }\n");
    }

    if cfg.show_workspace_switcher {
        out.push_str(
            "\n  # Workspace switcher (scroll to switch, click for schematic grid menu)\n",
        );
        out.push_str("  widget \"workspaces.widget\"\n");
    }

    out.push_str("\n  # Classic stacking window taskbar\n");
    out.push_str("  taskbar {\n");
    out.push_str("    style = \"taskbar\"\n");
    if vertical {
        out.push_str("    cols = 1\n");
        out.push_str(
            "    css = \"* { -GtkWidget-direction: bottom; -GtkWidget-vexpand: false; }\"\n",
        );
    } else {
        out.push_str("    rows = 1\n");
        out.push_str("    css = \"* { -GtkWidget-direction: right; }\"\n");
    }
    out.push_str(&format!("    tooltips = {}\n", cfg.show_tooltips));
    out.push_str("    icons = true\n");
    out.push_str(&format!(
        "    labels = {}\n",
        if vertical { false } else { cfg.show_labels }
    ));
    out.push_str("    sort = false\n");
    if cfg.group_windows {
        out.push_str("    group = popup\n");
        out.push_str("    group.style = \"taskbar_group\"\n");
        out.push_str("    group.cols = 1\n");
        out.push_str("    group.icons = true\n");
        out.push_str("    group.labels = true\n");
    }
    if cfg.filter_workspace {
        out.push_str("    filter = workspace\n");
    }
    out.push_str("    action[RightClick] = TaskbarMenu()\n");
    out.push_str("    action[Drag] = Focus()\n");
    out.push_str("  }\n");

    let expand_prop = if vertical {
        "-GtkWidget-vexpand: true;"
    } else {
        "-GtkWidget-hexpand: true;"
    };
    out.push_str("\n  # Flexible spacer pushing tray & clock to the end\n");
    out.push_str("  label {\n");
    out.push_str(&format!("    css = \"* {{ {expand_prop} }}\"\n"));
    out.push_str("  }\n");

    if cfg.show_tray {
        out.push_str("\n  tray {\n");
        out.push_str("    style = \"tray\"\n");
        if vertical {
            out.push_str("    cols = 1\n");
            out.push_str("    sort = false\n");
            out.push_str(
                "    css = \"* { -GtkWidget-direction: bottom; -GtkWidget-vexpand: false; }\"\n",
            );
        } else {
            out.push_str("    rows = 1\n");
            out.push_str("    sort = false\n");
            out.push_str("    css = \"* { -GtkWidget-direction: right; }\"\n");
        }
        out.push_str("  }\n");
    }

    if cfg.show_audio_button {
        out.push_str("\n  # Audio volume control (scroll ±5%, middle-click mute, left-click popup, right-click context menu)\n");
        out.push_str("  button {\n");
        out.push_str("    style = \"tray_btn\"\n");
        out.push_str("    class = \"audio_btn\"\n");
        out.push_str("    value = If(!Ident(Volume) | Volume(\"sink-count\") = 0, \"audio-volume-high-symbolic\", If(Volume(\"sink-mute\") | Volume(\"sink-volume\") < 0.5, \"audio-volume-muted-symbolic\", If(Volume(\"sink-volume\") <= 33.5, \"audio-volume-low-symbolic\", If(Volume(\"sink-volume\") <= 66.5, \"audio-volume-medium-symbolic\", \"audio-volume-high-symbolic\"))))\n");
        out.push_str("    trigger = \"volume\"\n");
        out.push_str("    action[LeftClick] = Exec(\"kanso-volume toggle\")\n");
        out.push_str("    action[MiddleClick] = VolumeCtl(\"sink-mute toggle\")\n");
        out.push_str("    action[ScrollUp] = VolumeCtl(\"sink-volume-clamped +5\")\n");
        out.push_str("    action[ScrollDown] = VolumeCtl(\"sink-volume-clamped -5\")\n");
        out.push_str("  }\n");
    }

    if cfg.show_keyboard_layout {
        out.push_str("\n  # Active keyboard layout indicator\n");
        out.push_str("  widget \"language.widget\"\n");
    }

    if cfg.show_clock {
        out.push_str("\n  widget \"clock.widget\" {\n");
        out.push_str("    disable = false\n");
        out.push_str(&format!(
            "    time_format = \"{}\"\n",
            cfg.time_format_str()
        ));
        out.push_str(&format!(
            "    tooltip_format = \"{}\"\n",
            cfg.tooltip_format_str()
        ));
        out.push_str(&format!(
            "    week_starts_on_sunday = {}\n",
            cfg.week_starts_on_sunday
        ));
        out.push_str("  }\n");
    }

    if cfg.show_notifications_button {
        out.push_str("\n  # Notification Center toggle\n");
        out.push_str("  button {\n");
        out.push_str("    style = \"tray_btn\"\n");
        out.push_str("    class = \"notifications_btn\"\n");
        out.push_str("    value = \"kanso-notifications-symbolic\"\n");
        out.push_str("    tooltip = \"Notifications (Super+N)\"\n");
        out.push_str("    action[LeftClick] = Exec(\"kanso-notifications toggle\")\n");
        out.push_str("    action[MiddleClick] = Exec(\"kanso-notifications dnd toggle\")\n");
        out.push_str("  }\n");
    }

    if cfg.show_show_desktop {
        out.push_str("\n  # Show Desktop corner widget (built into sfwbar)\n");
        out.push_str("  widget \"showdesktop.widget\"\n");
    }

    out.push_str("}\n\n#CSS\n");
    out.push_str(
        "/* @kanso_* color tokens are inherited cleanly from the active Kanso GTK3 theme */\n\n",
    );

    let floating = margin > 0 || size_pct < 100;
    let border_rule = match cfg.edge {
        TaskbarEdge::Bottom => "border-top: 1px solid @kanso_shell_outline;",
        TaskbarEdge::Top => "border-bottom: 1px solid @kanso_shell_outline;",
        TaskbarEdge::Left => "border-right: 1px solid @kanso_shell_outline;",
        TaskbarEdge::Right => "border-left: 1px solid @kanso_shell_outline;",
    };
    let ebox_margin_rule = if floating {
        "margin: 1px;"
    } else {
        match cfg.edge {
            TaskbarEdge::Bottom => "margin-top: 1px;",
            TaskbarEdge::Top => "margin-bottom: 1px;",
            TaskbarEdge::Left => "margin-right: 1px;",
            TaskbarEdge::Right => "margin-left: 1px;",
        }
    };
    let thickness_rule = if vertical {
        format!("min-width: {thickness}px;")
    } else {
        format!("min-height: {thickness}px;")
    };
    let radius_rule = if floating {
        "\n  border-radius: 10px;\n  border: 1px solid @kanso_shell_outline;"
    } else {
        ""
    };
    let icon_px = (thickness - 16).clamp(14, 48);
    let tray_icon_px = ((icon_px * 2 + 1) / 3).max(1);
    let notif_icon_px = ((icon_px * 9 + 5) / 10).max(tray_icon_px);
    let compact_pad = if thickness < 34 { 2 } else { 4 };
    let start_axis_pad = compact_pad + 1;
    let icons_only = vertical || !cfg.show_labels;
    let (indicator_shadow, running_bg_pos) = match cfg.edge {
        TaskbarEdge::Bottom => ("inset 0 -2px 0", "center bottom"),
        TaskbarEdge::Top => ("inset 0 2px 0", "center top"),
        TaskbarEdge::Left => ("inset 2px 0 0", "left center"),
        TaskbarEdge::Right => ("inset -2px 0 0", "right center"),
    };
    let (item_hexpand, item_vexpand) = if vertical {
        ("true", "false")
    } else {
        ("false", "true")
    };

    out.push_str(&format!(
        "window {{\n  -GtkWidget-direction: {};\n  background-color: @kanso_bg_bar;\n  {thickness_rule}\n  {border_rule}{radius_rule}\n  color: @kanso_fg;\n}}\n\n",
        cfg.edge.as_str()
    ));
    out.push_str(&format!("grid#ebox {{\n  {ebox_margin_rule}\n}}\n\n"));
    out.push_str(
        "grid#ebox revealer,\ngrid#ebox revealer > box {\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: true;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n}\n\n",
    );
    out.push_str(&format!(
        "grid#layout,\ngrid#taskbar,\ngrid#tray {{\n  -GtkWidget-direction: {flow_dir};\n  -GtkWidget-row-homogeneous: false;\n  -GtkWidget-column-homogeneous: false;\n}}\n\n"
    ));
    let spacing_prop = if vertical {
        "-GtkWidget-row-spacing"
    } else {
        "-GtkWidget-column-spacing"
    };
    out.push_str(&format!(
        "grid#taskbar {{\n  {spacing_prop}: {app_spacing}px;\n}}\n\n"
    ));
    let font_size_rem = format_rem_from_10pt_px(font_size);
    let cal_clock_rem = format_rem_from_10pt_px(font_size * 2);
    out.push_str(&format!(
        "label {{\n  font-family: \"{font_family}\", sans-serif;\n  font-size: {font_size_rem};\n  color: @kanso_fg;\n}}\n\n"
    ));
    let clock_fit_val = if cfg.clock_fit_taskbar {
        "true"
    } else {
        "false"
    };
    let clock_fit_split = cfg.clock_fit_split_lines();
    let clock_fit_split_rule = if clock_fit_split > 0 {
        format!("  -GtkWidget-fit-size-split: {clock_fit_split};\n")
    } else {
        String::new()
    };
    if vertical {
        out.push_str(&format!(
            "label#clock {{\n  -GtkWidget-align: 0.5;\n  -GtkWidget-justify: center;\n  -GtkWidget-fit-size: {clock_fit_val};\n{clock_fit_split_rule}  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: false;\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: 4px 2px;\n  margin: 1px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    } else {
        out.push_str(&format!(
            "label#clock {{\n  -GtkWidget-align: 0.5;\n  -GtkWidget-justify: center;\n  -GtkWidget-fit-size: {clock_fit_val};\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: 2px 8px;\n  margin: 1px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    }
    out.push_str(&format!(
        "label#clock:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "label#clock.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "label#clock.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "label#clock:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    if vertical {
        out.push_str(
            "label#language {\n  -GtkWidget-align: 0.5;\n  -GtkWidget-justify: center;\n  -GtkWidget-fit-size: true;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: false;\n  font-weight: 500;\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: 4px 2px;\n  margin: 1px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}\n\n",
        );
    } else {
        out.push_str(
            "label#language {\n  -GtkWidget-align: 0.5;\n  -GtkWidget-justify: center;\n  -GtkWidget-fit-size: true;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;\n  font-weight: 500;\n  min-width: 24px;\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: 2px 6px;\n  margin: 1px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}\n\n",
        );
    }
    out.push_str(&format!(
        "label#language:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "label#language.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "label#language.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "label#language:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str("label#hidden {\n  -GtkWidget-visible: false;\n}\n\n");
    out.push_str("grid#cal_popup_grid {\n  padding: 10px;\n}\n\n");
    out.push_str(
        "grid#cal_popup_grid:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n}\n\n",
    );
    out.push_str(&format!(
        "grid#cal_popup_grid label#cal_clock {{\n  font-size: {cal_clock_rem};\n}}\n\n"
    ));
    out.push_str(
        "button,\nbutton image {\n  min-width: 0px;\n  min-height: 0px;\n  outline-style: none;\n  box-shadow: none;\n  background-image: none;\n  border-image: none;\n}\n\n",
    );
    let ws_half_icon_px = ((icon_px + 1) / 2).max(10);
    let ws_half_axis_pad = (start_axis_pad / 2).max(1);
    out.push_str(&format!(
        "button#start_btn image,\nbutton#taskbar_item image,\nbutton#taskbar_popup image {{\n  min-width: {icon_px}px;\n  min-height: {icon_px}px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}}\n\n"
    ));
    if vertical {
        out.push_str(&format!(
            "button#workspace_btn image {{\n  min-width: {icon_px}px;\n  min-height: {ws_half_icon_px}px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}}\n\n"
        ));
    } else {
        out.push_str(&format!(
            "button#workspace_btn image {{\n  min-width: {ws_half_icon_px}px;\n  min-height: {icon_px}px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}}\n\n"
        ));
    }
    out.push_str(
        "button#taskbar_item grid,\nbutton#taskbar_popup grid {\n  min-width: 0px;\n  min-height: 0px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}\n\n",
    );
    out.push_str(&format!(
        "button#start_btn {{\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {item_hexpand};\n  -GtkWidget-vexpand: {item_vexpand};\n"
    ));
    if vertical {
        out.push_str(&format!(
            "  padding: {start_axis_pad}px {compact_pad}px;\n  margin: 2px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    } else {
        out.push_str(&format!(
            "  padding: {compact_pad}px {start_axis_pad}px;\n  margin: 1px 2px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    }
    out.push_str(&format!(
        "button#start_btn:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#start_btn.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#start_btn.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#start_btn:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));

    out.push_str(&format!(
        "button#workspace_btn {{\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {item_hexpand};\n  -GtkWidget-vexpand: {item_vexpand};\n"
    ));
    if vertical {
        out.push_str(&format!(
            "  padding: {ws_half_axis_pad}px {compact_pad}px;\n  margin: 2px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    } else {
        out.push_str(&format!(
            "  padding: {compact_pad}px {ws_half_axis_pad}px;\n  margin: 1px 2px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    }
    out.push_str(&format!(
        "button#workspace_btn:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#workspace_btn.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#workspace_btn.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#workspace_btn:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));

    if vertical {
        out.push_str(&format!(
            "grid#taskbar button,\nbutton#taskbar_item,\nbutton#taskbar_popup {{\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: {compact_pad}px;\n  margin: 0px 1px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: false;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    } else {
        let hpad = if icons_only { compact_pad } else { 10 };
        out.push_str(&format!(
            "grid#taskbar button,\nbutton#taskbar_item,\nbutton#taskbar_popup {{\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: {compact_pad}px {hpad}px;\n  margin: 1px 0px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
        ));
    }
    out.push_str(&format!(
        "button#taskbar_item.running,\nbutton#taskbar_popup.running {{\n  background-image: linear-gradient(@kanso_bar_indicator, @kanso_bar_indicator);\n  background-repeat: no-repeat;\n  background-position: {running_bg_pos};\n  background-size: 3px 3px;\n}}\n\n"
    ));
    out.push_str(&format!(
        "grid#taskbar button:hover,\nbutton#taskbar_item:hover,\nbutton#taskbar_popup:hover {{\n  background-color: @kanso_subtle_hover;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "grid#taskbar button.focused,\nbutton#taskbar_item.focused,\nbutton#taskbar_item.active,\nbutton#taskbar_popup.focused,\nbutton#taskbar_popup.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "grid#taskbar button.focused:hover,\nbutton#taskbar_item.focused:hover,\nbutton#taskbar_item.active:hover,\nbutton#taskbar_popup.focused:hover,\nbutton#taskbar_popup.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "grid#taskbar button:active,\nbutton#taskbar_item:active,\nbutton#taskbar_popup:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "grid#taskbar button.urgent,\nbutton#taskbar_item.urgent,\nbutton#taskbar_popup.urgent {{\n  background-color: @kanso_urgent_subtle;\n  border-color: @kanso_urgent_edge;\n  box-shadow: {indicator_shadow} @kanso_urgent;\n}}\n\n"
    ));
    out.push_str(
        "grid#taskbar button.urgent label,\nbutton#taskbar_item.urgent label,\nbutton#taskbar_popup.urgent label {\n  color: @kanso_urgent;\n}\n\n",
    );

    // System tray & widgets: match taskbar app icon hover/selection pills, sized to each item's width
    out.push_str(&format!(
        "button#tray_item,\nbutton#tray_active,\nbutton#tray_passive,\nbutton#tray_attention {{\n  background-color: transparent;\n  background-image: none;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  box-shadow: none;\n  outline-style: none;\n  min-width: 0px;\n  min-height: 0px;\n  padding: {compact_pad}px;\n  margin: 1px 1px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {item_hexpand};\n  -GtkWidget-vexpand: {item_vexpand};\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_item:hover,\nbutton#tray_attention:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_item.active,\nbutton#tray_attention.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_item.active:hover,\nbutton#tray_attention.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_item:active,\nbutton#tray_attention:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(
        "button#tray_item.passive,\nbutton#tray_passive {\n  -GtkWidget-visible: false;\n}\n\n",
    );
    out.push_str(
        "button#tray_item grid,\nbutton#tray_active grid,\nbutton#tray_attention grid {\n  min-width: 0px;\n  min-height: 0px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}\n\n",
    );
    out.push_str(&format!(
        "button#tray_item image,\nbutton#tray_active image,\nbutton#tray_attention image {{\n  min-width: {tray_icon_px}px;\n  min-height: {tray_icon_px}px;\n  padding: 0px;\n  margin: 0px;\n  -ScaleImage-symbolic: false;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn {{\n  background-color: transparent;\n  background-image: none;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  min-width: 0px;\n  min-height: 0px;\n  padding: {compact_pad}px;\n  margin: 1px 1px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {item_hexpand};\n  -GtkWidget-vexpand: {item_vexpand};\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn.active:hover {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border_hi;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn image {{\n  min-width: {tray_icon_px}px;\n  min-height: {tray_icon_px}px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#tray_btn.notifications_btn image {{\n  min-width: {notif_icon_px}px;\n  min-height: {notif_icon_px}px;\n}}\n\n"
    ));

    // Live graphical hover window previews & hover tooltips
    out.push_str(
        "window#taskbar_preview,\nwindow#taskbar_popup {\n  background-color: transparent;\n  background-image: none;\n  border: none;\n  border-radius: 0px;\n  box-shadow: none;\n  margin: 0px;\n  padding: 0px;\n  min-width: 0px;\n  min-height: 0px;\n}\n\n",
    );
    out.push_str("box#taskbar_preview_box {\n  padding: 4px;\n}\n\n");
    out.push_str(
        "box#taskbar_preview_box:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n}\n\n",
    );
    out.push_str(
        "box#taskbar_preview_card {\n  background-color: transparent;\n  border: none;\n  border-radius: 0px;\n  padding: 0px;\n}\n\n",
    );
    out.push_str("box#taskbar_preview_card.minimized {\n  opacity: 0.85;\n}\n\n");
    out.push_str("box#taskbar_preview_header {\n  padding: 0px 0px 0px 8px;\n}\n\n");
    out.push_str(
        "#taskbar_preview_icon {\n  min-width: 16px;\n  min-height: 16px;\n  -GtkWidget-valign: center;\n}\n\n",
    );
    out.push_str(&format!(
        "#taskbar_preview_thumb {{\n  min-width: {preview_w}px;\n  min-height: {preview_h}px;\n  margin: 0px 6px 6px 6px;\n}}\n\n"
    ));
    out.push_str(
        "label#taskbar_preview_title {\n  font-size: 0.9rem;\n  font-weight: 500;\n  color: @kanso_fg;\n  -GtkWidget-valign: center;\n}\n\n",
    );
    out.push_str(
        "button#taskbar_preview_close {\n  background-color: transparent;\n  border: none;\n  border-radius: 0px 8px 0px 0px;\n  padding: 0px 2px 0px 0px;\n  margin: 0px;\n  min-width: 40px;\n  min-height: 30px;\n  color: @kanso_fg;\n  -GtkWidget-valign: fill;\n  transition: background-color 120ms ease-out, color 120ms ease-out;\n}\n\n",
    );
    out.push_str(
        "button#taskbar_preview_close:hover {\n  background-color: @kanso_close_hover;\n  color: @kanso_close_fg;\n}\n\n",
    );
    out.push_str(
        "button#taskbar_preview_close:active {\n  background-color: @kanso_close_pressed;\n  color: @kanso_close_fg;\n}\n\n",
    );
    out.push_str(
        "grid#taskbar_group {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n  padding: 4px;\n  -GtkWidget-direction: bottom;\n}\n\n",
    );
    out.push_str(
        "grid#taskbar_group button#taskbar_item {\n  border-radius: 8px;\n  min-width: 190px;\n  min-height: 30px;\n  padding: 6px 10px;\n  margin: 2px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: center;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: false;\n}\n\n",
    );
    out.push_str(
        "grid#taskbar_group button#taskbar_item:focus {\n  box-shadow: inset 3px 0 0 @kanso_focus_ring;\n}\n\n",
    );
    out.push_str(
        "grid#taskbar_group button#taskbar_item grid {\n  -GtkWidget-halign: start;\n}\n\n",
    );
    out.push_str(
        "grid#taskbar_group button#taskbar_item image {\n  min-width: 18px;\n  min-height: 18px;\n  margin-right: 8px;\n}\n\n",
    );
    out.push_str(
        "tooltip {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "window#bar_tooltip {\n  background-color: transparent;\n  background-image: none;\n  border: none;\n  box-shadow: none;\n  min-width: 0px;\n  min-height: 0px;\n}\n\n",
    );
    out.push_str("box#bar_tooltip {\n  padding: 5px 10px;\n}\n\n");
    out.push_str(
        "box#bar_tooltip:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n}\n\n",
    );
    out.push_str("label#bar_tooltip {\n  font-size: 0.9rem;\n  color: @kanso_fg;\n}\n\n");
    out.push_str(
        "window#volume_osd {\n  background-color: transparent;\n  background-image: none;\n  border: none;\n  box-shadow: none;\n  min-width: 0px;\n  min-height: 0px;\n}\n\n",
    );
    out.push_str("box#volume_osd {\n  padding: 0px;\n}\n\n");
    out.push_str(
        "label#volume_osd {\n  font-weight: 600;\n  color: @kanso_fg;\n  -GtkWidget-align: 0.5;\n}\n\n",
    );
    out.push_str("label#volume_osd.muted {\n  color: @kanso_fg_muted;\n}\n\n");
    out.push_str(
        "window.popup,\nwindow#taskbar_menu,\nwindow.popup decoration,\nwindow#taskbar_menu decoration {\n  background-color: transparent;\n  background-image: none;\n  border: none;\n  border-radius: 0px;\n  box-shadow: none;\n  margin: 0px;\n  padding: 0px;\n  min-width: 0px;\n  min-height: 0px;\n}\n\n",
    );
    out.push_str("menu#taskbar_menu {\n  padding: 6px;\n}\n\n");
    out.push_str(
        "menu#taskbar_menu:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n}\n\n",
    );
    out.push_str("menu.kanso-extruded {\n  padding: 6px;\n}\n\n");
    out.push_str(
        "menu.kanso-extruded menuitem,\nmenu#taskbar_menu menuitem {\n  border-radius: 8px;\n  min-height: 34px;\n  padding: 0px 10px;\n  margin: 1px 0px;\n  color: @kanso_fg;\n  transition: background-color 120ms ease-out;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem:hover,\nmenu#taskbar_menu menuitem:hover {\n  background-color: @kanso_hover;\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem:active,\nmenu#taskbar_menu menuitem:active {\n  background-color: @kanso_pressed;\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem label,\nmenu#taskbar_menu menuitem label {\n  font-size: 1.0rem;\n  padding-left: 0px;\n  color: @kanso_fg;\n  -GtkWidget-align: 0.0;\n  -GtkWidget-halign: fill;\n  -GtkWidget-hexpand: true;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem:hover label,\nmenu#taskbar_menu menuitem:hover label {\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem:disabled,\nmenu.kanso-extruded menuitem:disabled label,\nmenu#taskbar_menu menuitem:disabled,\nmenu#taskbar_menu menuitem:disabled label,\nmenu#taskbar_menu.kanso-extruded menuitem:disabled label {\n  color: @kanso_fg_disabled;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem:disabled:hover,\nmenu#taskbar_menu menuitem:disabled:hover {\n  background-color: transparent;\n}\n\n",
    );
    out.push_str(
        "menu#taskbar_menu menuitem#taskbar_menu_window.focused label {\n  font-weight: 600;\n}\n\n",
    );
    out.push_str(
        "menu#taskbar_menu menuitem#taskbar_menu_window.minimized label {\n  color: @kanso_fg_muted;\n}\n\n",
    );
    out.push_str(
        "menu#taskbar_menu menuitem#taskbar_menu_window.minimized:hover label {\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded separator,\nmenu#taskbar_menu separator {\n  background-color: @kanso_border;\n  min-height: 1px;\n  margin: 4px 8px;\n}\n\n",
    );
    out.push_str(
        "menu#taskbar_menu #taskbar_menu_icon,\nmenu#taskbar_menu #taskbar_menu_action_icon {\n  min-width: 16px;\n  min-height: 16px;\n  -GtkWidget-valign: center;\n  -ScaleImage-symbolic: false;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem arrow,\nmenu#taskbar_menu menuitem arrow {\n  color: @kanso_fg_muted;\n  min-width: 12px;\n  min-height: 12px;\n  margin-left: 8px;\n}\n\n",
    );
    out.push_str(
        "menu.kanso-extruded menuitem:hover arrow,\nmenu#taskbar_menu menuitem:hover arrow {\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "menu.workspace-menu menuitem#workspace_canvas_item,\nmenu.workspace-menu menuitem#workspace_canvas_item:hover,\nmenu.workspace-menu menuitem#workspace_canvas_item:selected {\n  background-color: transparent;\n  background-image: none;\n  border: none;\n  box-shadow: none;\n  padding: 0px;\n  margin: 0px;\n}\n\n",
    );
    out.push_str("box#workspace_menu_header {\n  padding: 4px 8px 2px 8px;\n}\n\n");
    out.push_str(
        "label#workspace_menu_title {\n  font-size: 0.9rem;\n  font-weight: 600;\n  color: @kanso_fg;\n}\n\n",
    );
    out.push_str(
        "label#workspace_menu_meta {\n  font-size: 0.825rem;\n  font-weight: 500;\n  color: @kanso_fg_muted;\n}\n\n",
    );
    out.push_str(
        "window#bar_drop_preview {\n  background-color: transparent;\n  border: none;\n}\n\n",
    );
    out.push_str(
        "box#bar_drop_preview {\n  background-color: @kanso_active;\n  border: 2px solid @kanso_accent;\n  border-radius: 8px;\n}\n\n",
    );

    // Show Desktop narrow end-of-taskbar button with pixel-aligned 1px vertical (or horizontal) line
    let mut show_desktop_line = ((thickness * 42) / 100).clamp(12, 32);
    if show_desktop_line % 2 != thickness % 2 {
        if show_desktop_line < 32 {
            show_desktop_line += 1;
        } else {
            show_desktop_line -= 1;
        }
    }
    let (
        sd_min_w,
        sd_min_h,
        sd_radius,
        sd_bg_size,
        sd_hexpand,
        sd_vexpand,
        sd_rest_border,
        sd_hover_border,
    ) = if vertical {
        (
            0,
            13,
            if floating { "0px 0px 9px 9px" } else { "0px" },
            format!("{show_desktop_line}px 1px"),
            "true",
            "false",
            "border-top: 1px solid @kanso_subtle_border;",
            "border-top-color: @kanso_border;",
        )
    } else {
        (
            13,
            0,
            if floating { "0px 9px 9px 0px" } else { "0px" },
            format!("1px {show_desktop_line}px"),
            "false",
            "true",
            "border-left: 1px solid @kanso_subtle_border;",
            "border-left-color: @kanso_border;",
        )
    };
    out.push_str(&format!(
        "button#showdesktop,\nbutton#showdesktop:focus {{\n  min-width: {sd_min_w}px;\n  min-height: {sd_min_h}px;\n  padding: 0px;\n  margin: 0px;\n  border: none;\n  {sd_rest_border}\n  border-radius: {sd_radius};\n  box-shadow: none;\n  outline-style: none;\n  background-color: transparent;\n  background-image: linear-gradient(@kanso_bar_indicator, @kanso_bar_indicator);\n  background-repeat: no-repeat;\n  background-position: center center;\n  background-size: {sd_bg_size};\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {sd_hexpand};\n  -GtkWidget-vexpand: {sd_vexpand};\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#showdesktop:hover {{\n  background-color: @kanso_subtle_hover;\n  {sd_hover_border}\n  box-shadow: {indicator_shadow} @kanso_border_hi;\n  background-image: linear-gradient(@kanso_fg, @kanso_fg);\n  background-repeat: no-repeat;\n  background-position: center center;\n  background-size: {sd_bg_size};\n}}\n\n"
    ));
    out.push_str(&format!(
        "button#showdesktop:active {{\n  background-color: @kanso_pressed;\n  {sd_hover_border}\n  box-shadow: {indicator_shadow} @kanso_bar_indicator;\n  background-image: linear-gradient(@kanso_fg, @kanso_fg);\n  background-repeat: no-repeat;\n  background-position: center center;\n  background-size: {sd_bg_size};\n}}\n\n"
    ));
    out.push_str(
        "button#showdesktop image {\n  -GtkWidget-visible: false;\n  min-width: 0px;\n  min-height: 0px;\n  padding: 0px;\n  margin: 0px;\n}\n",
    );
    out
}

/// Writes `~/.config/sfwbar/sfwbar.config` atomically and restarts `sfwbar` on a live session.
pub fn apply_taskbar_config(
    paths: &KansoPaths,
    cfg: &TaskbarConfig,
    dry_run: bool,
) -> io::Result<Vec<String>> {
    apply_taskbar_config_with_restart(paths, cfg, dry_run, true)
}

/// Writes `~/.config/sfwbar/sfwbar.config` atomically, optionally restarting `sfwbar` on a live session.
pub fn apply_taskbar_config_with_restart(
    paths: &KansoPaths,
    cfg: &TaskbarConfig,
    dry_run: bool,
    restart: bool,
) -> io::Result<Vec<String>> {
    let mut actions = Vec::new();
    let rendered = render_sfwbar_config(cfg);
    let write_action = write_or_plan(&paths.sfwbar_config(), &rendered, dry_run)?;
    let changed = write_action.starts_with("[UPDATED]");
    actions.push(write_action);

    if !restart {
        return Ok(actions);
    }

    if dry_run {
        actions.push("[DRY-RUN] restart sfwbar (env -u WAYFIRE_SOCKET sfwbar)".to_string());
        actions.push("[DRY-RUN] exec kanso-launcher reload".to_string());
        actions.push("[DRY-RUN] exec kanso-calendar reload".to_string());
    } else if paths.is_live_home() && changed {
        restart_sfwbar()?;
        actions.push("[RESTARTED] sfwbar".to_string());
        let _ = Command::new("kanso-launcher").arg("reload").status();
        let _ = Command::new("kanso-calendar").arg("reload").status();
    }

    Ok(actions)
}

const SFWBAR_SYSTEMD_UNIT: &str = "kanso-sfwbar.service";

fn stop_stray_sfwbar_processes() {
    let _ = Command::new("pkill").args(["-x", "sfwbar"]).status();

    // Wait for existing sfwbar processes to exit cleanly (up to 1s)
    for attempt in 0..40 {
        let alive = Command::new("pgrep")
            .args(["-x", "sfwbar"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            break;
        }
        if attempt == 30 {
            let _ = Command::new("pkill").args(["-9", "-x", "sfwbar"]).status();
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// Cleanly restarts the running `sfwbar` instance with `WAYFIRE_SOCKET` unset.
///
/// Prefers the supervised `kanso-sfwbar.service` systemd user unit (which sets
/// `UnsetEnvironment=WAYFIRE_SOCKET`, `KillMode=process`, and `Restart=on-failure`)
/// and falls back to a detached `systemd-run --user` transient unit (or `setsid -f`)
/// so rapid reloads never race, leave `<defunct>` zombies, or trap `sfwbar` inside
/// a caller's transient scope.
pub fn restart_sfwbar() -> io::Result<()> {
    if crate::systemd_user::user_unit_exists(SFWBAR_SYSTEMD_UNIT) {
        if !crate::systemd_user::user_unit_active(SFWBAR_SYSTEMD_UNIT) {
            // Clean up any legacy non-unit sfwbar process before handing control to systemd.
            stop_stray_sfwbar_processes();
        }
        if crate::systemd_user::restart_user_unit_resetting_limit(SFWBAR_SYSTEMD_UNIT) {
            return Ok(());
        }
    }

    stop_stray_sfwbar_processes();

    // Fallback: detached systemd user transient unit with KillMode=process so sfwbar
    // is reparented cleanly with zero zombies, survives closing kanso-settings,
    // and never kills apps launched from the taskbar (e.g. Thunar, kanso-launcher apps)
    // when sfwbar is restarted.
    let systemd_ok = Command::new("systemd-run")
        .args([
            "--user",
            "--collect",
            "--no-block",
            "--property=KillMode=process",
            "/usr/bin/env",
            "-u",
            "WAYFIRE_SOCKET",
            "/usr/bin/sfwbar",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if systemd_ok {
        return Ok(());
    }

    // Fallback: setsid -f double-forks and exits cleanly so no zombie remains
    let setsid_ok = Command::new("setsid")
        .args(["-f", "/usr/bin/env", "-u", "WAYFIRE_SOCKET", "sfwbar"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if setsid_ok {
        return Ok(());
    }

    Command::new("sfwbar")
        .env_remove("WAYFIRE_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_tmp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("kanso-taskbar-test-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip_default_and_custom_sfwbar_config() {
        let def = TaskbarConfig::default();
        assert!(def.locked);
        assert!(def.group_windows);
        assert_eq!(def.app_spacing_px, 2);
        let rendered_def = render_sfwbar_config(&def);
        assert!(rendered_def.starts_with("#Api2\n"));
        assert!(!rendered_def.contains("# kanso_button_min_width"));
        assert!(rendered_def.contains("# kanso_app_spacing = 2"));
        assert!(rendered_def.contains("grid#taskbar {\n  -GtkWidget-column-spacing: 2px;\n}"));
        assert!(rendered_def.contains("edge = \"bottom\""));
        assert!(rendered_def.contains("locked = true"));
        assert!(rendered_def.contains("exclusive_zone = \"auto\""));
        assert!(rendered_def.contains("mirror = \"*\""));
        assert!(rendered_def.contains("icons = true"));
        assert!(rendered_def.contains("sort = false"));
        assert!(rendered_def.contains("group = popup"));
        assert!(rendered_def.contains("action[RightClick] = TaskbarMenu()"));
        assert!(rendered_def.contains("window.popup,"));
        assert!(rendered_def.contains("menu#taskbar_menu:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;"));
        assert!(rendered_def.contains("menu#taskbar_menu menuitem arrow {"));
        assert!(rendered_def.contains("box#bar_drop_preview {"));
        assert!(rendered_def.contains("window#bar_tooltip {"));
        assert!(rendered_def.contains("box#bar_tooltip {\n  padding: 5px 10px;\n}"));
        assert!(rendered_def.contains("box#bar_tooltip:not(.kanso-extruded) {"));
        assert!(rendered_def.contains("label#bar_tooltip {"));
        assert!(rendered_def.contains("-GtkWidget-align: 0.0;"));
        assert!(rendered_def.contains("grid#ebox {\n  margin-top: 1px;\n}"));
        assert!(rendered_def.contains("grid#ebox revealer,\ngrid#ebox revealer > box {"));
        assert!(rendered_def.contains("background-size: 3px 3px;"));
        assert!(rendered_def.contains(
            "border-radius: 8px;\n  padding: 4px 4px;\n  margin: 1px 0px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;"
        ));
        assert!(!rendered_def.contains("sensor ="));
        assert!(!rendered_def.contains("Exec(\"thunar\")"));
        assert!(!rendered_def.contains("Exec(\"kanso-theme-toggle\")"));
        assert!(!rendered_def.contains("quick_btn"));

        let parsed_def = parse_sfwbar_config(&rendered_def, "Google Sans");
        assert_eq!(parsed_def, def);

        let custom = TaskbarConfig {
            edge: TaskbarEdge::Top,
            locked: false,
            overflow_mode: TaskbarOverflowMode::Apps,
            thickness_px: 72,
            size_percent: 85,
            margin_px: 8,
            monitor_mode: TaskbarMonitorMode::PrimaryOnly,
            layer: TaskbarLayer::Overlay,
            auto_hide_ms: 800,
            show_labels: false,
            show_tooltips: true,
            preview_width_px: 300,
            app_spacing_px: 6,
            group_windows: false,
            filter_workspace: true,
            show_start_button: true,
            show_workspace_switcher: true,
            workspace_scroll_wrap: false,
            show_tray: true,
            show_audio_button: false,
            show_keyboard_layout: false,
            show_notifications_button: true,
            show_clock: true,
            show_show_desktop: false,
            clock_24h: false,
            clock_show_seconds: true,
            clock_show_date: true,
            clock_date_format: ClockDateFormat::ShortDay,
            clock_date_separator: ClockDateSeparator::Dot,
            clock_fit_taskbar: false,
            clock_fit_independent: false,
            clock_two_line: true,
            clock_time_first: true,
            week_starts_on_sunday: true,
            font_size_px: 14,
            font_family: "Geist".to_string(),
        };
        let rendered_custom = render_sfwbar_config(&custom);
        assert!(rendered_custom.contains("edge = \"top\""));
        assert!(rendered_custom.contains("locked = false"));
        assert!(rendered_custom.contains("size = \"85%\""));
        assert!(rendered_custom.contains("halign = \"center\""));
        assert!(rendered_custom.contains("margin = 8\n"));
        assert!(rendered_custom.contains("min-height: 72px;"));
        assert!(!rendered_custom.contains("# kanso_button_min_width"));
        assert!(rendered_custom.contains("icons = true"));
        assert!(rendered_custom.contains("sort = false"));
        assert!(rendered_custom.contains("grid#ebox {\n  margin: 1px;\n}"));
        assert!(rendered_custom.contains(
            "border-radius: 8px;\n  padding: 4px 4px;\n  margin: 1px 0px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;"
        ));
        assert!(rendered_custom.contains("style = \"tray_btn\""));
        assert!(rendered_custom.contains("button#tray_item image"));
        assert!(rendered_custom.contains("button#tray_btn image"));
        assert!(rendered_custom.contains("window#taskbar_preview"));
        assert!(rendered_custom.contains("box#taskbar_preview_card"));
        assert!(rendered_custom.contains("# kanso_preview_width = 300"));
        assert!(rendered_custom.contains("# kanso_app_spacing = 6"));
        assert!(rendered_custom.contains("grid#taskbar {\n  -GtkWidget-column-spacing: 6px;\n}"));
        assert!(rendered_custom.contains(
            "#taskbar_preview_thumb {\n  min-width: 300px;\n  min-height: 174px;\n  margin: 0px 6px 6px 6px;\n}"
        ));
        assert!(rendered_custom.contains("border-radius: 0px 8px 0px 0px;"));
        assert!(rendered_custom.contains("min-width: 40px;\n  min-height: 30px;"));
        assert!(rendered_custom.contains("background-color: @kanso_close_hover;"));
        assert!(rendered_custom.contains("min-width: 32px;"));
        assert!(!rendered_custom.contains("# kanso_tray_icon_size"));
        assert!(rendered_custom.contains("background-color: transparent;"));
        assert!(rendered_custom.contains("sensor = 800"));
        assert!(rendered_custom.contains("exclusive_zone = \"0\""));
        assert!(!rendered_custom.contains("group = popup"));
        assert!(rendered_custom.contains("filter = workspace"));
        assert!(rendered_custom.contains("time_format = \"%I:%M:%S %p\\n%a %d.%m.%y\""));
        assert!(rendered_custom.contains("-GtkWidget-fit-size: false;"));
        assert!(!rendered_custom.contains("mirror = \"*\""));

        let parsed_custom = parse_sfwbar_config(&rendered_custom, "Plus Jakarta Sans");
        assert_eq!(parsed_custom, custom);

        // Legacy configs with icons=false, sort=true, button_min_width, or removed bar modules normalize cleanly
        let legacy = "#Api2\n# kanso_button_min_width = 140\nbar {\n  button {\n    style = \"quick_btn\"\n    action[LeftClick] = Exec(\"thunar\")\n  }\n  button {\n    style = \"tray_btn\"\n    action[LeftClick] = Exec(\"kanso-theme-toggle\")\n  }\n  taskbar {\n    icons = false\n    labels = true\n    sort = true\n  }\n}\n";
        let parsed_legacy = parse_sfwbar_config(legacy, "Plus Jakarta Sans");
        assert!(parsed_legacy.locked);
        assert!(!parsed_legacy.group_windows);
        assert!(!parsed_legacy.filter_workspace);
        let normalized = render_sfwbar_config(&parsed_legacy);
        assert!(normalized.contains("icons = true"));
        assert!(normalized.contains("sort = false"));
        assert!(normalized.contains("min-width: 0px;"));
        assert!(!normalized.contains("# kanso_button_min_width"));
        assert!(!normalized.contains("Exec(\"thunar\")"));
        assert!(!normalized.contains("Exec(\"kanso-theme-toggle\")"));
        assert!(!normalized.contains("quick_btn"));

        // Explicit round-trip with Current Workspace Only disabled
        let all_ws = TaskbarConfig {
            filter_workspace: false,
            ..TaskbarConfig::default()
        };
        let rendered_all_ws = render_sfwbar_config(&all_ws);
        assert!(!rendered_all_ws.contains("filter = workspace"));
        let parsed_all_ws = parse_sfwbar_config(&rendered_all_ws, "Google Sans");
        assert!(!parsed_all_ws.filter_workspace);
        assert_eq!(parsed_all_ws, all_ws);
    }

    #[test]
    fn vertical_edge_uses_single_column_layout_and_vexpand_spacer() {
        let cfg = TaskbarConfig {
            edge: TaskbarEdge::Left,
            clock_show_date: true,
            app_spacing_px: 4,
            ..TaskbarConfig::default()
        };
        let rendered = render_sfwbar_config(&cfg);
        assert!(rendered.contains("edge = \"left\""));
        assert!(rendered.contains("-GtkWidget-direction: left;"));
        assert!(rendered.contains("-GtkWidget-direction: bottom;"));
        assert!(rendered.contains("grid#taskbar {\n  -GtkWidget-row-spacing: 4px;\n}"));
        assert!(rendered.contains("cols = 1"));
        assert!(rendered.contains("-GtkWidget-vexpand: true;"));
        assert!(rendered.contains("border-right: 1px solid @kanso_shell_outline;"));
        assert!(rendered.contains("time_format = \"%a\\n%b %-d\\n%H:%M\""));
        assert!(rendered.contains(
            "label#clock {\n  -GtkWidget-align: 0.5;\n  -GtkWidget-justify: center;\n  -GtkWidget-fit-size: true;\n  -GtkWidget-fit-size-split: 2;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: false;\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: 4px 2px;\n  margin: 1px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}"
        ));
        assert!(rendered.contains("min-height: 0px;"));
        assert!(rendered.contains("grid#ebox {\n  margin-right: 1px;\n}"));
        assert!(rendered.contains(
            "border-radius: 8px;\n  padding: 4px;\n  margin: 0px 1px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: false;"
        ));
        assert!(rendered.contains("min-width: 25px;"));

        let parsed = parse_sfwbar_config(&rendered, "Google Sans");
        assert_eq!(parsed.edge, TaskbarEdge::Left);
        assert_eq!(parsed.app_spacing_px, 4);
        assert!(parsed.clock_show_date);

        // Zero spacing roundtrips cleanly without falling back to default 2px
        let zero_gap = TaskbarConfig {
            app_spacing_px: 0,
            ..TaskbarConfig::default()
        };
        let rendered_zero = render_sfwbar_config(&zero_gap);
        assert!(rendered_zero.contains("# kanso_app_spacing = 0"));
        assert!(rendered_zero.contains("grid#taskbar {\n  -GtkWidget-column-spacing: 0px;\n}"));
        let parsed_zero = parse_sfwbar_config(&rendered_zero, "Plus Jakarta Sans");
        assert_eq!(parsed_zero.app_spacing_px, 0);

        // Icon-only horizontal bar keeps natural taskbar height (no min-height on grid#ebox)
        // and leaves min-width at 0px so sfwbar matches button width to actual height dynamically.
        let tall_icons = TaskbarConfig {
            thickness_px: 64,
            show_labels: false,
            ..TaskbarConfig::default()
        };
        let rendered_tall = render_sfwbar_config(&tall_icons);
        assert!(rendered_tall.contains("grid#ebox {\n  margin-top: 1px;\n}"));
        assert!(rendered_tall.contains(
            "border-radius: 8px;\n  padding: 4px 4px;\n  margin: 1px 0px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;"
        ));

        // Labeled horizontal bar also leaves min-width at 0px so button width follows title length.
        let labeled = TaskbarConfig {
            show_labels: true,
            ..TaskbarConfig::default()
        };
        let rendered_labeled = render_sfwbar_config(&labeled);
        assert!(rendered_labeled.contains(
            "border-radius: 8px;\n  padding: 4px 10px;\n  margin: 1px 0px;\n  min-width: 0px;\n  min-height: 0px;"
        ));
    }

    #[test]
    fn dry_run_makes_zero_mutations_and_apply_writes_file() {
        let tmp = unique_tmp_dir("apply");
        let paths = KansoPaths::new(&tmp, "/");
        let cfg = TaskbarConfig {
            edge: TaskbarEdge::Top,
            thickness_px: 42,
            ..TaskbarConfig::default()
        };

        let plan = apply_taskbar_config(&paths, &cfg, true).unwrap();
        assert!(plan.iter().any(|a| a.starts_with("[DRY-RUN] write")));
        assert!(plan.iter().any(|a| a.starts_with("[DRY-RUN] restart")));
        assert!(!paths.sfwbar_config().exists());

        let plan_no_restart = apply_taskbar_config_with_restart(&paths, &cfg, true, false).unwrap();
        assert!(plan_no_restart
            .iter()
            .any(|a| a.starts_with("[DRY-RUN] write")));
        assert!(!plan_no_restart
            .iter()
            .any(|a| a.starts_with("[DRY-RUN] restart")));

        let applied = apply_taskbar_config(&paths, &cfg, false).unwrap();
        assert!(applied.iter().any(|a| a.starts_with("[UPDATED]")));
        assert!(paths.sfwbar_config().is_file());

        let reloaded = load_taskbar_config(&paths);
        assert_eq!(reloaded.edge, TaskbarEdge::Top);
        assert_eq!(reloaded.thickness_px, 42);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn show_desktop_sliver_fits_end_across_orientations_and_floating_modes() {
        // Docked horizontal default (53px -> 23px odd line)
        let docked_h = render_sfwbar_config(&TaskbarConfig::default());
        assert!(!docked_h.contains("button#show_desktop"));
        assert!(docked_h.contains(
            "label#clock {\n  -GtkWidget-align: 0.5;\n  -GtkWidget-justify: center;\n  -GtkWidget-fit-size: true;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  padding: 2px 8px;\n  margin: 1px 1px;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;\n}"
        ));
        assert!(docked_h.contains("button#showdesktop,\nbutton#showdesktop:focus {"));
        assert!(docked_h.contains("  min-width: 13px;\n  min-height: 0px;\n  padding: 0px;\n  margin: 0px;\n  border: none;\n  border-left: 1px solid @kanso_subtle_border;\n  border-radius: 0px;\n  box-shadow: none;"));
        assert!(docked_h.contains("  background-size: 1px 23px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: false;\n  -GtkWidget-vexpand: true;\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;"));
        assert!(docked_h.contains("button#showdesktop:hover {\n  background-color: @kanso_subtle_hover;\n  border-left-color: @kanso_border;\n  box-shadow: inset 0 -2px 0 @kanso_border_hi;"));
        assert!(docked_h.contains("button#showdesktop:active {\n  background-color: @kanso_pressed;\n  border-left-color: @kanso_border;\n  box-shadow: inset 0 -2px 0 @kanso_bar_indicator;"));
        assert!(docked_h.contains("button#showdesktop image {\n  -GtkWidget-visible: false;"));

        // Floating horizontal with even thickness (38px -> 16px even line, 9px right corner radius)
        let floating_h = render_sfwbar_config(&TaskbarConfig {
            thickness_px: 38,
            margin_px: 8,
            ..TaskbarConfig::default()
        });
        assert!(floating_h.contains("  border-radius: 0px 9px 9px 0px;"));
        assert!(floating_h.contains("  background-size: 1px 16px;"));

        // Docked vertical (left edge, 53px -> 23px horizontal line)
        let docked_v = render_sfwbar_config(&TaskbarConfig {
            edge: TaskbarEdge::Left,
            ..TaskbarConfig::default()
        });
        assert!(docked_v.contains("  min-width: 0px;\n  min-height: 13px;\n  padding: 0px;\n  margin: 0px;\n  border: none;\n  border-top: 1px solid @kanso_subtle_border;\n  border-radius: 0px;\n  box-shadow: none;"));
        assert!(docked_v.contains("  background-size: 23px 1px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: true;\n  -GtkWidget-vexpand: false;"));
        assert!(docked_v.contains("button#showdesktop:hover {\n  background-color: @kanso_subtle_hover;\n  border-top-color: @kanso_border;\n  box-shadow: inset 2px 0 0 @kanso_border_hi;"));

        // Floating vertical (right edge, 53px -> 23px horizontal line, 9px bottom corner radius)
        let floating_v = render_sfwbar_config(&TaskbarConfig {
            edge: TaskbarEdge::Right,
            thickness_px: 53,
            size_percent: 90,
            ..TaskbarConfig::default()
        });
        assert!(floating_v.contains("  border-radius: 0px 0px 9px 9px;"));
        assert!(floating_v.contains("  background-size: 23px 1px;"));
    }

    #[test]
    fn tray_icons_and_widgets_match_app_icon_hover_and_selection_highlights() {
        let edges = [
            (TaskbarEdge::Bottom, "inset 0 -2px 0", "false", "true"),
            (TaskbarEdge::Top, "inset 0 2px 0", "false", "true"),
            (TaskbarEdge::Left, "inset 2px 0 0", "true", "false"),
            (TaskbarEdge::Right, "inset -2px 0 0", "true", "false"),
        ];

        for (edge, shadow, hexpand, vexpand) in edges {
            let rendered = render_sfwbar_config(&TaskbarConfig {
                edge,
                ..TaskbarConfig::default()
            });

            // Tray has explicit style so grid#tray rules apply; notifications button carries class hook
            assert!(rendered.contains("  tray {\n    style = \"tray\""));
            assert!(rendered.contains("    class = \"notifications_btn\""));

            // Hover & selection highlight blocks match app icons with edge-aligned inset indicator
            let hover_body = format!(
                "  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {shadow} @kanso_border_hi;\n}}"
            );
            let active_body = format!(
                "  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {shadow} @kanso_bar_indicator;\n}}"
            );
            let pressed_body = format!(
                "  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {shadow} @kanso_bar_indicator;\n}}"
            );

            assert!(rendered.contains(&format!("button#start_btn:hover {{\n{hover_body}")));
            assert!(rendered.contains(&format!("button#start_btn.active {{\n{active_body}")));
            assert!(rendered.contains(&format!("button#start_btn:active {{\n{pressed_body}")));
            assert!(rendered.contains(&format!(
                "button#tray_item:hover,\nbutton#tray_attention:hover {{\n{hover_body}"
            )));
            assert!(rendered.contains(&format!(
                "button#tray_item.active,\nbutton#tray_attention.active {{\n{active_body}"
            )));
            assert!(rendered.contains(&format!(
                "button#tray_item:active,\nbutton#tray_attention:active {{\n{pressed_body}"
            )));
            assert!(rendered.contains(&format!("button#tray_btn:hover {{\n{hover_body}")));
            assert!(rendered.contains(&format!("button#tray_btn.active {{\n{active_body}")));
            assert!(rendered.contains(&format!("button#tray_btn:active {{\n{pressed_body}")));
            assert!(rendered.contains(&format!("label#clock:hover {{\n{hover_body}")));
            assert!(rendered.contains(&format!("label#clock.active {{\n{active_body}")));
            assert!(rendered.contains(&format!("label#clock:active {{\n{pressed_body}")));
            assert!(rendered.contains(&format!("label#language:hover {{\n{hover_body}")));
            assert!(rendered.contains(&format!("label#language.active {{\n{active_body}")));
            assert!(rendered.contains(&format!("label#language:active {{\n{pressed_body}")));
            assert!(rendered.contains("label#hidden {\n  -GtkWidget-visible: false;\n}"));

            // Tray icons and tray buttons fill the bar thickness while sizing naturally to their width/height
            let expand_rules = format!(
                "  min-width: 0px;\n  min-height: 0px;\n  padding: 4px;\n  margin: 1px 1px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {hexpand};\n  -GtkWidget-vexpand: {vexpand};\n  transition: background-color 120ms ease-out, border-color 120ms ease-out;"
            );
            assert!(rendered.contains(&format!(
                "button#tray_item,\nbutton#tray_active,\nbutton#tray_passive,\nbutton#tray_attention {{\n  background-color: transparent;\n  background-image: none;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  box-shadow: none;\n  outline-style: none;\n{expand_rules}\n}}"
            )));
            assert!(rendered.contains(&format!(
                "button#tray_btn {{\n  background-color: transparent;\n  background-image: none;\n  border: 1px solid transparent;\n  border-radius: 8px;\n{expand_rules}\n}}"
            )));
            assert!(rendered.contains(
                "button#tray_item grid,\nbutton#tray_active grid,\nbutton#tray_attention grid {\n  min-width: 0px;\n  min-height: 0px;\n  padding: 0px;\n  margin: 0px;\n  -GtkWidget-halign: center;\n  -GtkWidget-valign: center;\n}"
            ));

            // Keyboard layout appears after audio and before clock; notifications after clock and before showdesktop
            assert!(rendered.contains("module(\"pulsectl\")"));
            assert!(rendered.contains("class = \"audio_btn\""));
            let audio_block = rendered
                .split("class = \"audio_btn\"")
                .nth(1)
                .and_then(|rest| rest.split("\n  }").next())
                .expect("audio button block");
            assert!(
                !audio_block.contains("tooltip ="),
                "audio button should not define a hover tooltip: {audio_block}"
            );
            assert!(rendered.contains("action[LeftClick] = Exec(\"kanso-volume toggle\")"));
            assert!(
                !audio_block.contains("action[RightClick]"),
                "audio button right-click should be handled by sfwbar's docked context menu: {audio_block}"
            );
            assert!(rendered.contains("action[MiddleClick] = VolumeCtl(\"sink-mute toggle\")"));
            assert!(rendered.contains("action[ScrollUp] = VolumeCtl(\"sink-volume-clamped +5\")"));
            assert!(rendered.contains("action[ScrollDown] = VolumeCtl(\"sink-volume-clamped -5\")"));
            assert!(rendered.contains("window#volume_osd {"));
            assert!(rendered.contains("box#volume_osd {\n  padding: 0px;\n}"));
            assert!(!rendered.contains("box#volume_osd.edge-bottom"));
            assert!(rendered.contains("label#volume_osd {"));
            let audio_idx = rendered
                .find("class = \"audio_btn\"")
                .expect("audio button present");
            let lang_idx = rendered
                .find("widget \"language.widget\"")
                .expect("language widget present");
            let clock_idx = rendered
                .find("widget \"clock.widget\"")
                .expect("clock widget present");
            let notif_idx = rendered
                .find("class = \"notifications_btn\"")
                .expect("notifications button present");
            let showdesktop_idx = rendered
                .find("widget \"showdesktop.widget\"")
                .expect("showdesktop widget present");
            assert!(
                audio_idx < lang_idx && lang_idx < clock_idx,
                "keyboard layout widget must be placed after audio and before clock"
            );
            assert!(
                clock_idx < notif_idx && notif_idx < showdesktop_idx,
                "notifications widget must be placed after clock and before showdesktop"
            );
            assert!(rendered.contains("    value = \"kanso-notifications-symbolic\""));
            assert!(rendered.contains(
                "button#tray_btn.notifications_btn image {\n  min-width: 33px;\n  min-height: 33px;\n}"
            ));
        }
    }

    #[test]
    fn dynamic_rem_font_sizes_roundtrip_and_parse_legacy_px() {
        let def = render_sfwbar_config(&TaskbarConfig::default());
        assert!(def.contains("font-size: 1.2rem;"));
        assert!(def.contains("grid#cal_popup_grid label#cal_clock {\n  font-size: 2.4rem;\n}"));
        assert!(def.contains("label#taskbar_preview_title {\n  font-size: 0.9rem;"));
        assert!(def.contains("label#bar_tooltip {\n  font-size: 0.9rem;"));

        for px in 10..=18 {
            let cfg = TaskbarConfig {
                font_size_px: px,
                ..TaskbarConfig::default()
            };
            let rendered = render_sfwbar_config(&cfg);
            let parsed = parse_sfwbar_config(&rendered, "Google Sans");
            assert_eq!(parsed.font_size_px, px);
        }

        // Legacy fixed-px configs parse cleanly and upgrade to rem on next render
        let legacy = "#Api2\nbar {}\n#CSS\nlabel {\n  font-family: \"Inter\", sans-serif;\n  font-size: 14px;\n  color: @kanso_fg;\n}\n";
        let parsed = parse_sfwbar_config(legacy, "Google Sans");
        assert_eq!(parsed.font_size_px, 14);
        assert_eq!(parsed.font_family, "Inter");
        let upgraded = render_sfwbar_config(&parsed);
        assert!(upgraded.contains("font-size: 1.05rem;"));
        assert!(upgraded.contains("grid#cal_popup_grid label#cal_clock {\n  font-size: 2.1rem;\n}"));
    }

    #[test]
    fn clock_date_format_and_separator_presets_roundtrip() {
        let def = TaskbarConfig::default();
        assert_eq!(def.clock_date_format, ClockDateFormat::DayMonth);
        assert_eq!(def.clock_date_separator, ClockDateSeparator::Dot);
        assert!(def.clock_fit_taskbar);
        assert!(!def.clock_two_line);
        assert!(!def.clock_time_first);
        assert_eq!(def.time_format_str(), "%a, %b %-d  %H:%M");

        let time_first_def = TaskbarConfig {
            clock_time_first: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(time_first_def.time_format_str(), "%H:%M  %a, %b %-d");
        let parsed_tf = parse_sfwbar_config(&render_sfwbar_config(&time_first_def), "Google Sans");
        assert!(parsed_tf.clock_time_first);

        let cases = [
            (
                ClockDateFormat::Us,
                ClockDateSeparator::Slash,
                "%-m/%-d/%Y  %H:%M",
                "%-m/%-d/%Y\\n%H:%M",
                "%H:%M\\n%-m/%-d/%Y",
            ),
            (
                ClockDateFormat::Uk,
                ClockDateSeparator::Dot,
                "%d.%m.%Y  %H:%M",
                "%d.%m.%Y\\n%H:%M",
                "%H:%M\\n%d.%m.%Y",
            ),
            (
                ClockDateFormat::Iso,
                ClockDateSeparator::Hyphen,
                "%Y-%m-%d  %H:%M",
                "%Y-%m-%d\\n%H:%M",
                "%H:%M\\n%Y-%m-%d",
            ),
            (
                ClockDateFormat::ShortDay,
                ClockDateSeparator::Space,
                "%a %d %m %y  %H:%M",
                "%a\\n%d %m %y\\n%H:%M",
                "%H:%M\\n%a %d %m %y",
            ),
            (
                ClockDateFormat::Compact,
                ClockDateSeparator::Slash,
                "%d/%m/%y  %H:%M",
                "%d/%m/%y\\n%H:%M",
                "%H:%M\\n%d/%m/%y",
            ),
            (
                ClockDateFormat::DayMonth,
                ClockDateSeparator::Hyphen,
                "%a, %b %-d  %H:%M",
                "%a\\n%b %-d\\n%H:%M",
                "%H:%M\\n%a, %b %-d",
            ),
            (
                ClockDateFormat::MonthDay,
                ClockDateSeparator::Dot,
                "%b %-d  %H:%M",
                "%b %-d\\n%H:%M",
                "%H:%M\\n%b %-d",
            ),
        ];

        for (df, sep, expected_h, expected_v, expected_2line_tf) in cases {
            let h_cfg = TaskbarConfig {
                edge: TaskbarEdge::Bottom,
                clock_date_format: df,
                clock_date_separator: sep,
                clock_two_line: false,
                clock_time_first: false,
                ..TaskbarConfig::default()
            };
            assert_eq!(h_cfg.time_format_str(), expected_h);
            let rendered_h = render_sfwbar_config(&h_cfg);
            let parsed_h = parse_sfwbar_config(&rendered_h, "Google Sans");
            assert_eq!(parsed_h.clock_date_format, df);
            assert_eq!(parsed_h.clock_date_separator, sep);
            assert!(!parsed_h.clock_two_line);
            assert!(!parsed_h.clock_time_first);
            assert!(parsed_h.clock_fit_taskbar);

            let v_cfg = TaskbarConfig {
                edge: TaskbarEdge::Left,
                clock_date_format: df,
                clock_date_separator: sep,
                clock_two_line: false,
                clock_time_first: false,
                ..TaskbarConfig::default()
            };
            assert_eq!(v_cfg.time_format_str(), expected_v);
            let rendered_v = render_sfwbar_config(&v_cfg);
            let parsed_v = parse_sfwbar_config(&rendered_v, "Google Sans");
            assert_eq!(parsed_v.clock_date_format, df);
            assert_eq!(parsed_v.clock_date_separator, sep);

            // Two-line + time-before-date mode (both horizontal & vertical keep 2 lines)
            let h2_cfg = TaskbarConfig {
                edge: TaskbarEdge::Bottom,
                clock_date_format: df,
                clock_date_separator: sep,
                clock_two_line: true,
                clock_time_first: true,
                clock_fit_taskbar: false,
                ..TaskbarConfig::default()
            };
            assert_eq!(h2_cfg.time_format_str(), expected_2line_tf);
            let rendered_h2 = render_sfwbar_config(&h2_cfg);
            let parsed_h2 = parse_sfwbar_config(&rendered_h2, "Google Sans");
            assert!(parsed_h2.clock_two_line);
            assert!(parsed_h2.clock_time_first);
            assert!(!parsed_h2.clock_fit_taskbar);

            let v2_cfg = TaskbarConfig {
                edge: TaskbarEdge::Right,
                clock_date_format: df,
                clock_date_separator: sep,
                clock_two_line: true,
                clock_time_first: true,
                ..TaskbarConfig::default()
            };
            assert_eq!(v2_cfg.time_format_str(), expected_2line_tf);
            let rendered_v2 = render_sfwbar_config(&v2_cfg);
            let parsed_v2 = parse_sfwbar_config(&rendered_v2, "Google Sans");
            assert!(parsed_v2.clock_two_line);
            assert!(parsed_v2.clock_time_first);
            assert!(parsed_v2.clock_fit_taskbar);
        }

        // DayMonth and MonthDay do not use separator; all other presets do
        assert!(!ClockDateFormat::DayMonth.uses_separator());
        assert!(!ClockDateFormat::MonthDay.uses_separator());
        assert!(ClockDateFormat::ShortDay.uses_separator());
        assert_eq!(
            ClockDateFormat::MonthDay.label(ClockDateSeparator::Slash),
            "MMM d"
        );
        assert_eq!(
            ClockDateFormat::ShortDay.label(ClockDateSeparator::Dot),
            "ddd dd.MM.yy"
        );
        assert_eq!(
            ClockDateFormat::DayMonth.label(ClockDateSeparator::Slash),
            "ddd, MMM d"
        );
    }

    #[test]
    fn start_button_omits_hover_tooltip() {
        let rendered = render_sfwbar_config(&TaskbarConfig::default());
        let start_idx = rendered
            .find("style = \"start_btn\"")
            .expect("start_btn block should be rendered");
        let block_end = rendered[start_idx..]
            .find('}')
            .expect("start_btn block should close");
        let start_block = &rendered[start_idx..start_idx + block_end];
        assert!(
            !start_block.contains("tooltip"),
            "start_btn should not define a hover tooltip: {start_block}"
        );
    }

    #[test]
    fn clock_fit_independent_splits_time_and_date_on_vertical_bars() {
        let def = TaskbarConfig::default();
        assert!(def.clock_fit_independent);
        assert_eq!(def.clock_fit_split_lines(), 0);
        let rendered_def = render_sfwbar_config(&def);
        assert!(rendered_def.contains("# kanso_clock_fit_independent = true\n"));
        assert!(!rendered_def.contains("-GtkWidget-fit-size-split:"));

        let v_disabled = TaskbarConfig {
            edge: TaskbarEdge::Right,
            clock_fit_independent: false,
            ..TaskbarConfig::default()
        };
        assert_eq!(v_disabled.clock_fit_split_lines(), 0);
        let rendered_v_dis = render_sfwbar_config(&v_disabled);
        assert!(rendered_v_dis.contains("# kanso_clock_fit_independent = false\n"));
        assert!(!rendered_v_dis.contains("-GtkWidget-fit-size-split:"));
        assert_eq!(
            parse_sfwbar_config(&rendered_v_dis, "Google Sans"),
            v_disabled
        );

        // Vertical two-line (time before date & date before time) splits at line 1
        let v_two_line = TaskbarConfig {
            edge: TaskbarEdge::Right,
            clock_date_format: ClockDateFormat::Compact,
            clock_two_line: true,
            clock_time_first: true,
            clock_fit_taskbar: true,
            clock_fit_independent: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(v_two_line.clock_fit_split_lines(), 1);
        let rendered_v2 = render_sfwbar_config(&v_two_line);
        assert!(rendered_v2.contains("# kanso_clock_fit_independent = true\n"));
        assert!(
            rendered_v2.contains("  -GtkWidget-fit-size: true;\n  -GtkWidget-fit-size-split: 1;\n")
        );
        assert_eq!(parse_sfwbar_config(&rendered_v2, "Google Sans"), v_two_line);

        // Vertical 3-line DayMonth (two_line=false): date group is 2 lines, time group is 1 line
        let v_day_month_date_first = TaskbarConfig {
            edge: TaskbarEdge::Left,
            clock_date_format: ClockDateFormat::DayMonth,
            clock_two_line: false,
            clock_time_first: false,
            clock_fit_independent: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(v_day_month_date_first.clock_fit_split_lines(), 2);
        let rendered_vdm = render_sfwbar_config(&v_day_month_date_first);
        assert!(rendered_vdm.contains("  -GtkWidget-fit-size-split: 2;\n"));
        assert_eq!(
            parse_sfwbar_config(&rendered_vdm, "Google Sans"),
            v_day_month_date_first
        );

        let v_day_month_time_first = TaskbarConfig {
            clock_time_first: true,
            ..v_day_month_date_first.clone()
        };
        assert_eq!(v_day_month_time_first.clock_fit_split_lines(), 1);

        // Vertical 12-hour mode (two_line=false) splits 2-line time (%I:%M\n%p) from date
        let v_12h_time_first = TaskbarConfig {
            edge: TaskbarEdge::Right,
            clock_24h: false,
            clock_date_format: ClockDateFormat::Compact,
            clock_two_line: false,
            clock_time_first: true,
            clock_fit_independent: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(v_12h_time_first.clock_fit_split_lines(), 2);
        let v_12h_date_first = TaskbarConfig {
            clock_time_first: false,
            ..v_12h_time_first.clone()
        };
        assert_eq!(v_12h_date_first.clock_fit_split_lines(), 1);

        // Horizontal bar, disabled fit-size, or hidden date emits split=0 while preserving the toggle
        let h_indep = TaskbarConfig {
            edge: TaskbarEdge::Bottom,
            clock_fit_independent: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(h_indep.clock_fit_split_lines(), 0);
        let rendered_h = render_sfwbar_config(&h_indep);
        assert!(rendered_h.contains("# kanso_clock_fit_independent = true\n"));
        assert!(!rendered_h.contains("-GtkWidget-fit-size-split:"));
        assert_eq!(parse_sfwbar_config(&rendered_h, "Google Sans"), h_indep);

        let no_fit = TaskbarConfig {
            edge: TaskbarEdge::Right,
            clock_fit_taskbar: false,
            clock_fit_independent: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(no_fit.clock_fit_split_lines(), 0);

        let no_date = TaskbarConfig {
            edge: TaskbarEdge::Right,
            clock_show_date: false,
            clock_fit_independent: true,
            ..TaskbarConfig::default()
        };
        assert_eq!(no_date.clock_fit_split_lines(), 0);

        // Hand-edited CSS with -GtkWidget-fit-size-split without header comment parses as enabled
        let css_only = "#Api2\nbar {\n  edge = \"right\"\n}\n#CSS\nlabel#clock {\n  -GtkWidget-fit-size: true;\n  -GtkWidget-fit-size-split: 1;\n}\n";
        let parsed_css_only = parse_sfwbar_config(css_only, "Google Sans");
        assert!(parsed_css_only.clock_fit_independent);
    }

    #[test]
    fn tray_emits_sort_false_for_drag_reorder_horizontal_and_vertical() {
        let horiz = render_sfwbar_config(&TaskbarConfig::default());
        assert!(horiz.contains("  tray {\n    style = \"tray\"\n    rows = 1\n    sort = false\n"));

        let vert_cfg = TaskbarConfig {
            edge: TaskbarEdge::Right,
            ..TaskbarConfig::default()
        };
        let vert = render_sfwbar_config(&vert_cfg);
        assert!(vert.contains("  tray {\n    style = \"tray\"\n    cols = 1\n    sort = false\n"));
        assert_eq!(parse_sfwbar_config(&vert, "Google Sans"), vert_cfg);
    }

    #[test]
    fn extruded_bar_surfaces_delegate_shell_styling_to_extruded_css() {
        let rendered = render_sfwbar_config(&TaskbarConfig::default());

        // Floating submenus and detached popups keep popover fallback via :not(.kanso-extruded)
        assert!(rendered.contains(
            "menu#taskbar_menu:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;\n  border: 1px solid @kanso_shell_outline;\n  border-radius: 10px;\n  box-shadow: inset 0 2px 0 @kanso_top_bevel;\n}"
        ));
        assert!(rendered.contains("menu.kanso-extruded {\n  padding: 6px;\n}"));
        assert!(rendered.contains("menu.kanso-extruded menuitem,"));
        assert!(rendered.contains(
            "box#taskbar_preview_box:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;"
        ));
        assert!(rendered.contains(
            "grid#cal_popup_grid:not(.kanso-extruded) {\n  background-color: @kanso_bg_popover;"
        ));

        // Legacy per-widget duplicated .bar-docked / .edge-* shell rules must not reappear
        assert!(!rendered.contains(".bar-docked"));
        assert!(!rendered.contains("box#volume_osd.edge-bottom"));

        // Window preview shells remain transparent and cards delegate hover/focused highlight to the extruded surface
        assert!(rendered.contains(
            "window#taskbar_preview,\nwindow#taskbar_popup {\n  background-color: transparent;\n  background-image: none;\n  border: none;\n  border-radius: 0px;\n  box-shadow: none;\n  margin: 0px;\n  padding: 0px;\n  min-width: 0px;\n  min-height: 0px;\n}"
        ));
        assert!(rendered.contains(
            "box#taskbar_preview_card {\n  background-color: transparent;\n  border: none;\n  border-radius: 0px;\n  padding: 0px;\n}"
        ));
        assert!(!rendered.contains("box#taskbar_preview_card.hover"));
        assert!(!rendered.contains("box#taskbar_preview_card.focused"));
    }

    #[test]
    fn workspace_switcher_widget_placement_roundtrip_and_css_parity() {
        let edges = [
            (TaskbarEdge::Bottom, "inset 0 -2px 0", "false", "true"),
            (TaskbarEdge::Top, "inset 0 2px 0", "false", "true"),
            (TaskbarEdge::Left, "inset 2px 0 0", "true", "false"),
            (TaskbarEdge::Right, "inset -2px 0 0", "true", "false"),
        ];

        for (edge, shadow, hexpand, vexpand) in edges {
            let cfg = TaskbarConfig {
                edge,
                ..TaskbarConfig::default()
            };
            let rendered = render_sfwbar_config(&cfg);
            assert!(cfg.show_workspace_switcher);

            let start_idx = rendered
                .find("style = \"start_btn\"")
                .expect("start_btn present");
            let ws_idx = rendered
                .find("widget \"workspaces.widget\"")
                .expect("workspaces.widget present");
            let tb_idx = rendered.find("  taskbar {").expect("taskbar block present");
            assert!(
                start_idx < ws_idx && ws_idx < tb_idx,
                "workspaces.widget must sit right next to start_btn before taskbar on {edge:?}"
            );

            assert!(rendered.contains(&format!(
                "button#workspace_btn {{\n  background-color: transparent;\n  border: 1px solid transparent;\n  border-radius: 8px;\n  min-width: 0px;\n  min-height: 0px;\n  -GtkWidget-halign: fill;\n  -GtkWidget-valign: fill;\n  -GtkWidget-hexpand: {hexpand};\n  -GtkWidget-vexpand: {vexpand};"
            )));
            assert!(rendered.contains(&format!(
                "button#workspace_btn:hover {{\n  background-color: @kanso_subtle_hover;\n  background-image: none;\n  border-color: @kanso_subtle_border;\n  box-shadow: {shadow} @kanso_border_hi;\n}}"
            )));
            assert!(rendered.contains(&format!(
                "button#workspace_btn.active {{\n  background-color: @kanso_hover;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {shadow} @kanso_bar_indicator;\n}}"
            )));
            assert!(rendered.contains(&format!(
                "button#workspace_btn:active {{\n  background-color: @kanso_pressed;\n  background-image: none;\n  border-color: @kanso_border;\n  box-shadow: {shadow} @kanso_bar_indicator;\n}}"
            )));
            if matches!(edge, TaskbarEdge::Left | TaskbarEdge::Right) {
                assert!(rendered.contains(
                    "button#workspace_btn image {\n  min-width: 37px;\n  min-height: 19px;"
                ));
                assert!(rendered.contains("  padding: 2px 4px;\n  margin: 2px 1px;"));
            } else {
                assert!(rendered.contains(
                    "button#workspace_btn image {\n  min-width: 19px;\n  min-height: 37px;"
                ));
                assert!(rendered.contains("  padding: 4px 2px;\n  margin: 1px 2px;"));
            }
            assert!(rendered.contains("menu.workspace-menu menuitem#workspace_canvas_item,"));

            let parsed = parse_sfwbar_config(&rendered, "Google Sans");
            assert_eq!(parsed, cfg);
        }

        let hidden = TaskbarConfig {
            show_workspace_switcher: false,
            workspace_scroll_wrap: true,
            ..TaskbarConfig::default()
        };
        let rendered_hidden = render_sfwbar_config(&hidden);
        assert!(!rendered_hidden.contains("widget \"workspaces.widget\""));
        assert!(rendered_hidden.contains("# kanso_workspace_scroll_wrap = true"));
        let parsed_hidden = parse_sfwbar_config(&rendered_hidden, "Google Sans");
        assert!(!parsed_hidden.show_workspace_switcher);
        assert!(parsed_hidden.workspace_scroll_wrap);
        assert!(!TaskbarConfig::default().workspace_scroll_wrap);
    }

    #[test]
    fn overflow_mode_defaults_to_tray_and_roundtrips() {
        assert_eq!(
            TaskbarConfig::default().overflow_mode,
            TaskbarOverflowMode::Tray
        );
        let rendered_default = render_sfwbar_config(&TaskbarConfig::default());
        assert!(rendered_default.contains("  overflow = \"tray\"\n"));
        assert_eq!(
            parse_sfwbar_config(&rendered_default, "Google Sans").overflow_mode,
            TaskbarOverflowMode::Tray
        );

        let apps_cfg = TaskbarConfig {
            overflow_mode: TaskbarOverflowMode::Apps,
            ..TaskbarConfig::default()
        };
        let rendered_apps = render_sfwbar_config(&apps_cfg);
        assert!(rendered_apps.contains("  overflow = \"apps\"\n"));
        assert_eq!(parse_sfwbar_config(&rendered_apps, "Google Sans"), apps_cfg);

        // Legacy configs omitting `overflow = ...` default cleanly to Tray.
        let legacy = rendered_default.replace("  overflow = \"tray\"\n", "");
        assert_eq!(
            parse_sfwbar_config(&legacy, "Google Sans").overflow_mode,
            TaskbarOverflowMode::Tray
        );
    }
}

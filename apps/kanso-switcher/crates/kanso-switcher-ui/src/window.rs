//! Resident daemon host for `kanso-switcher`.
//!
//! Owns the Unix IPC socket listener, shared Wayland `wl_keyboard` / live-capture
//! registry callbacks, live Kanso Acrylic CSS theme reloading, and hot-swappable
//! UI backends (`VerticalSwitcher` by default, or classic `HorizontalSwitcher`
//! via `~/.config/kanso/switcher.json` / `kanso-switcher layout horizontal`).

use crate::capture;
use crate::horizontal::HorizontalSwitcher;
use crate::style::create_provider;
use crate::ui_common::IconCache;
use crate::vertical::VerticalSwitcher;
use gtk::gio::prelude::{FileExt, FileMonitorExt};
use gtk::gio::{Cancellable, File as GioFile, FileMonitor, FileMonitorEvent, FileMonitorFlags};
use gtk::glib;
use gtk::prelude::IconThemeExt;
use gtk::IconTheme;
use kanso_switcher_core::config::{
    load_switcher_config, SwitcherConfig, SwitcherLayoutMode, WorkspaceFilter,
};
use kanso_switcher_core::icon::{fingerprint_app_dirs, DesktopIconIndex};
use kanso_switcher_core::input::{
    decide_open_input_mode, probe_evdev_input, EvdevKeyboardMonitor, FallbackKeyAction,
    OpenInputMode,
};
use kanso_switcher_core::ipc::{IpcRequest, IpcResponse};
use kanso_switcher_core::model::{StepDirection, SwitcherSession};
use kanso_switcher_core::paths::{
    fingerprint_theme_files, read_theme_mode, KansoSwitcherPaths, ThemeMode,
};
use kanso_switcher_core::wayfire::{
    parse_command_binding_event, parse_overview_plugin_event, switcher_bindings_use_tab,
    OverviewPlugin, WayfireIpcClient,
};
use kanso_wayfire_ipc::{watch, State as WayfireState, Update as WayfireUpdate};
use serde_json::json;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Coalesces bursts of filesystem events (e.g., `pacman -S` or `kanso-theme-toggle`)
/// into a single background refresh while keeping the Alt+Tab open hot-path disk-free.
const MONITOR_REFRESH_DEBOUNCE: Duration = Duration::from_millis(150);
const OVERVIEW_EVENTS: &[&str] = &["plugin-activation-state-changed"];

#[derive(Debug, Clone, Copy, Default)]
struct WatchFlags {
    config: bool,
    style: bool,
    apps: bool,
}

enum ActiveUi {
    Horizontal(Rc<RefCell<HorizontalSwitcher>>),
    Vertical(Rc<RefCell<VerticalSwitcher>>),
}

impl ActiveUi {
    fn create(
        mode: SwitcherLayoutMode,
        paths: KansoSwitcherPaths,
        wf_ipc: Rc<RefCell<WayfireIpcClient>>,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
    ) -> Self {
        match mode {
            SwitcherLayoutMode::Horizontal => {
                Self::Horizontal(HorizontalSwitcher::new(paths, wf_ipc, config, theme_mode))
            }
            SwitcherLayoutMode::Vertical => {
                Self::Vertical(VerticalSwitcher::new(paths, wf_ipc, config, theme_mode))
            }
        }
    }

    fn mode(&self) -> SwitcherLayoutMode {
        match self {
            Self::Horizontal(_) => SwitcherLayoutMode::Horizontal,
            Self::Vertical(_) => SwitcherLayoutMode::Vertical,
        }
    }

    fn is_visible(&self) -> bool {
        match self {
            Self::Horizontal(ui) => ui.borrow().is_visible(),
            Self::Vertical(ui) => ui.borrow().is_visible(),
        }
    }

    fn is_hold_mode(&self) -> bool {
        match self {
            Self::Horizontal(ui) => ui.borrow().is_hold_mode(),
            Self::Vertical(ui) => ui.borrow().is_hold_mode(),
        }
    }

    fn status_counts(&self) -> (Option<usize>, Option<usize>) {
        match self {
            Self::Horizontal(ui) => ui.borrow().status_counts(),
            Self::Vertical(ui) => ui.borrow().status_counts(),
        }
    }

    fn step_active(&self, direction: StepDirection, hold_mode: bool) -> (usize, usize) {
        match self {
            Self::Horizontal(ui) => ui.borrow_mut().step_active(direction, hold_mode),
            Self::Vertical(ui) => ui.borrow_mut().step_active(direction, hold_mode),
        }
    }

    fn apply_reload(&self, config: SwitcherConfig, theme_mode: ThemeMode) {
        match self {
            Self::Horizontal(ui) => ui.borrow_mut().apply_reload(config, theme_mode),
            Self::Vertical(ui) => ui.borrow_mut().apply_reload(config, theme_mode),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present_session(
        &self,
        session: SwitcherSession,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
        icon_index: &DesktopIconIndex,
        icon_cache: &mut IconCache,
        monitor_width: i32,
        monitor_height: i32,
        drag_passthrough: bool,
    ) {
        match self {
            Self::Horizontal(ui) => HorizontalSwitcher::present_session(
                ui,
                session,
                config,
                theme_mode,
                icon_index,
                icon_cache,
                monitor_width,
                drag_passthrough,
            ),
            Self::Vertical(ui) => VerticalSwitcher::present_session(
                ui,
                session,
                config,
                theme_mode,
                icon_index,
                icon_cache,
                monitor_width,
                monitor_height,
                drag_passthrough,
            ),
        }
    }

    fn handle_fallback_key(&self, action: FallbackKeyAction) {
        match self {
            Self::Horizontal(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.handle_fallback_key(action);
                }
            }
            Self::Vertical(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.handle_fallback_key(action);
                }
            }
        }
    }

    fn on_frame_ready(&self, view_id: i64) {
        match self {
            Self::Horizontal(ui) => {
                if let Ok(state) = ui.try_borrow() {
                    state.on_frame_ready(view_id);
                }
            }
            Self::Vertical(ui) => {
                if let Ok(state) = ui.try_borrow() {
                    state.on_frame_ready(view_id);
                }
            }
        }
    }

    fn on_kb_enter(&self, alt_held: bool) {
        match self {
            Self::Horizontal(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.on_kb_enter(alt_held);
                }
            }
            Self::Vertical(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.on_kb_enter(alt_held);
                }
            }
        }
    }

    fn on_alt_released(&self) {
        match self {
            Self::Horizontal(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.on_alt_released();
                }
            }
            Self::Vertical(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.on_alt_released();
                }
            }
        }
    }

    fn handle_backdrop_scroll(
        &self,
        dx: f64,
        dy: f64,
        discrete_x: i32,
        discrete_y: i32,
        is_stop: bool,
    ) {
        match self {
            Self::Horizontal(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.handle_backdrop_scroll(dx, dy, discrete_x, discrete_y, is_stop);
                }
            }
            Self::Vertical(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.handle_backdrop_scroll(dx, dy, discrete_x, discrete_y, is_stop);
                }
            }
        }
    }

    fn cancel_and_hide(&self) {
        match self {
            Self::Horizontal(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.cancel_and_hide();
                }
            }
            Self::Vertical(ui) => {
                if let Ok(mut state) = ui.try_borrow_mut() {
                    state.cancel_and_hide();
                }
            }
        }
    }

    fn destroy(&self) {
        match self {
            Self::Horizontal(ui) => ui.borrow_mut().destroy(),
            Self::Vertical(ui) => ui.borrow_mut().destroy(),
        }
    }
}

struct ActiveEvdevWatch {
    id: u64,
    stopped: bool,
    monitor: EvdevKeyboardMonitor,
    fd_sources: Vec<(RawFd, glib::SourceId)>,
    watchdog: Option<glib::SourceId>,
}

impl ActiveEvdevWatch {
    fn remove_all_sources(&mut self) {
        self.stopped = true;
        for (_, src) in self.fd_sources.drain(..) {
            src.remove();
        }
        if let Some(src) = self.watchdog.take() {
            src.remove();
        }
    }
}

struct DaemonHost {
    self_weak: Weak<RefCell<Self>>,
    paths: KansoSwitcherPaths,
    wf_ipc: Rc<RefCell<WayfireIpcClient>>,
    config: SwitcherConfig,
    icon_index: DesktopIconIndex,
    icon_cache: IconCache,
    config_fingerprint: u64,
    apps_fingerprint: u64,
    theme_fingerprint: u64,
    theme_mode: ThemeMode,
    provider: kanso_ui::foundation::LiveStyle,
    active_ui: ActiveUi,
    monitors: Vec<FileMonitor>,
    monitored_dirs: HashSet<PathBuf>,
    pending_config_refresh: bool,
    pending_style_refresh: bool,
    pending_apps_refresh: bool,
    force_reindex_on_refresh: bool,
    refresh_debounce_source: Option<glib::SourceId>,
    kb_focused: bool,
    watch_seq: u64,
    evdev_watch: Option<ActiveEvdevWatch>,
    kb_enter_fallback_timer: Option<glib::SourceId>,
    wayfire_state: WayfireState,
    active_overviews: HashSet<(Option<i64>, OverviewPlugin)>,
    command_binding_next: Option<u64>,
    command_binding_prev: Option<u64>,
}

impl DaemonHost {
    fn new(paths: KansoSwitcherPaths) -> Rc<RefCell<Self>> {
        let config = load_switcher_config(&paths);
        let app_dirs = paths.application_dirs();
        let config_fingerprint = paths.fingerprint_config_file();
        let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        let theme_fingerprint = fingerprint_theme_files(&paths);
        let icon_index = DesktopIconIndex::build(&app_dirs);
        let icon_cache = IconCache::new();
        let theme_mode = read_theme_mode(&paths);
        let provider = create_provider(&paths);
        let wf_ipc = Rc::new(RefCell::new(WayfireIpcClient::new()));
        wf_ipc.borrow_mut().warm_connect(&paths);
        let active_ui = ActiveUi::create(
            config.layout_mode,
            paths.clone(),
            Rc::clone(&wf_ipc),
            config.clone(),
            theme_mode,
        );

        let host = Rc::new(RefCell::new(Self {
            self_weak: Weak::new(),
            paths,
            wf_ipc,
            config,
            icon_index,
            icon_cache,
            config_fingerprint,
            apps_fingerprint,
            theme_fingerprint,
            theme_mode,
            provider,
            active_ui,
            monitors: Vec::new(),
            monitored_dirs: HashSet::new(),
            pending_config_refresh: false,
            pending_style_refresh: false,
            pending_apps_refresh: false,
            force_reindex_on_refresh: false,
            refresh_debounce_source: None,
            kb_focused: false,
            watch_seq: 0,
            evdev_watch: None,
            kb_enter_fallback_timer: None,
            wayfire_state: WayfireState::Connecting,
            active_overviews: HashSet::new(),
            command_binding_next: None,
            command_binding_prev: None,
        }));
        host.borrow_mut().self_weak = Rc::downgrade(&host);
        Self::attach_missing_monitors(&host);

        if let Some(icon_theme) = IconTheme::default() {
            let weak = Rc::downgrade(&host);
            icon_theme.connect_changed(move |_| {
                if let Some(h) = weak.upgrade() {
                    if let Ok(mut state) = h.try_borrow_mut() {
                        state.icon_cache.clear();
                        capture::refresh_app_ids();
                    }
                }
            });
        }

        host
    }

    /// Attaches inotify-backed `gio::FileMonitor` watchers to every existing config,
    /// theme, and `.desktop` directory so live changes refresh in the background
    /// instead of blocking the `Alt+Tab` hot path.
    fn attach_missing_monitors(host: &Rc<RefCell<Self>>) {
        let dirs_to_watch: BTreeMap<PathBuf, WatchFlags> = {
            let state = host.borrow();
            let mut map: BTreeMap<PathBuf, WatchFlags> = BTreeMap::new();
            for dir in state.paths.watched_config_dirs() {
                map.entry(dir).or_default().config = true;
            }
            for dir in state.paths.watched_style_dirs() {
                map.entry(dir).or_default().style = true;
            }
            for dir in state.paths.application_dirs() {
                map.entry(dir).or_default().apps = true;
            }
            map
        };

        let mut new_monitors = Vec::new();
        for (dir, flags) in dirs_to_watch {
            if !dir.is_dir() {
                continue;
            }
            if host.borrow().monitored_dirs.contains(&dir) {
                continue;
            }

            let file = GioFile::for_path(&dir);
            let Ok(monitor) = file.monitor_directory(FileMonitorFlags::NONE, Cancellable::NONE)
            else {
                continue;
            };

            let host_weak = Rc::downgrade(host);
            monitor.connect_changed(move |_, _, _, event| {
                if !is_relevant_monitor_event(event) {
                    return;
                }
                if let Some(h) = host_weak.upgrade() {
                    if let Ok(mut state) = h.try_borrow_mut() {
                        state.pending_config_refresh |= flags.config;
                        state.pending_style_refresh |= flags.style;
                        if flags.apps {
                            state.pending_apps_refresh = true;
                            state.force_reindex_on_refresh = true;
                        }
                        state.schedule_debounced_refresh();
                    }
                }
            });

            new_monitors.push((dir, monitor));
        }

        if !new_monitors.is_empty() {
            let mut state = host.borrow_mut();
            for (dir, monitor) in new_monitors {
                state.monitored_dirs.insert(dir);
                state.monitors.push(monitor);
            }
        }
    }

    fn cancel_debounced_refresh(&mut self) {
        if let Some(src) = self.refresh_debounce_source.take() {
            src.remove();
        }
    }

    fn schedule_debounced_refresh(&mut self) {
        if self.refresh_debounce_source.is_some() {
            return;
        }
        let weak = self.self_weak.clone();
        self.refresh_debounce_source = Some(glib::timeout_add_local_once(
            MONITOR_REFRESH_DEBOUNCE,
            move || {
                if let Some(h) = weak.upgrade() {
                    if let Ok(mut state) = h.try_borrow_mut() {
                        state.refresh_debounce_source = None;
                        state.sync_from_disk(false);
                    }
                    Self::attach_missing_monitors(&h);
                }
            },
        ));
    }

    fn flush_pending_refreshes(&mut self) {
        if !self.pending_config_refresh && !self.pending_style_refresh && !self.pending_apps_refresh
        {
            return;
        }
        self.cancel_debounced_refresh();
        self.sync_from_disk(false);
    }

    fn sync_from_disk(&mut self, force: bool) {
        let check_config = force || self.pending_config_refresh;
        let check_style = force || self.pending_style_refresh;
        let check_apps = force || self.pending_apps_refresh;
        let force_reindex = force || self.force_reindex_on_refresh;

        self.pending_config_refresh = false;
        self.pending_style_refresh = false;
        self.pending_apps_refresh = false;
        self.force_reindex_on_refresh = false;

        let mut ui_needs_reload = false;
        let mut reindexed = false;

        if check_config {
            let current_cfg_fp = self.paths.fingerprint_config_file();
            if force || current_cfg_fp != self.config_fingerprint {
                self.config_fingerprint = current_cfg_fp;
                self.config = load_switcher_config(&self.paths);
                ui_needs_reload = true;
            }
        }

        if check_style {
            let current_mode = read_theme_mode(&self.paths);
            let current_theme_fp = fingerprint_theme_files(&self.paths);
            if force
                || current_mode != self.theme_mode
                || current_theme_fp != self.theme_fingerprint
            {
                self.theme_mode = current_mode;
                self.theme_fingerprint = current_theme_fp;
                self.provider.reload();
                self.icon_cache.clear();
                ui_needs_reload = true;
            }
        }

        if check_apps {
            let app_dirs = self.paths.application_dirs();
            let fp = fingerprint_app_dirs(&app_dirs);
            if force_reindex || fp != self.apps_fingerprint {
                self.apps_fingerprint = fp;
                self.icon_index = DesktopIconIndex::build(&app_dirs);
                self.icon_cache.clear();
                reindexed = true;
            }
        }

        if self.active_ui.mode() != self.config.layout_mode {
            self.ensure_layout_mode();
        } else if ui_needs_reload {
            self.active_ui
                .apply_reload(self.config.clone(), self.theme_mode);
        }
        if ui_needs_reload || reindexed {
            capture::refresh_app_ids();
        }
    }

    fn stop_input_watchers(&mut self) {
        if let Some(timer) = self.kb_enter_fallback_timer.take() {
            timer.remove();
        }
        if let Some(mut watch) = self.evdev_watch.take() {
            watch.remove_all_sources();
        }
    }

    fn stop_evdev_watch_if_id(&mut self, expected_id: u64) {
        if self.evdev_watch.as_ref().map(|w| w.id) == Some(expected_id) {
            if let Some(mut watch) = self.evdev_watch.take() {
                watch.remove_all_sources();
            }
        }
    }

    fn schedule_deferred_evdev_stop(&self, watch_id: u64) {
        let weak = self.self_weak.clone();
        glib::idle_add_local_once(move || {
            if let Some(host) = weak.upgrade() {
                if let Ok(mut state) = host.try_borrow_mut() {
                    state.stop_evdev_watch_if_id(watch_id);
                }
            }
        });
    }

    fn arm_kb_enter_fallback_timer(&mut self) {
        if let Some(timer) = self.kb_enter_fallback_timer.take() {
            timer.remove();
        }
        let weak = self.self_weak.clone();
        let timer = glib::timeout_add_local_once(Duration::from_millis(60), move || {
            if let Some(host) = weak.upgrade() {
                if let Ok(mut state) = host.try_borrow_mut() {
                    state.kb_enter_fallback_timer = None;
                    if state.active_ui.is_visible() && !state.kb_focused {
                        state.start_evdev_watch();
                    }
                }
            }
        });
        self.kb_enter_fallback_timer = Some(timer);
    }

    fn start_evdev_watch(&mut self) {
        self.stop_input_watchers();
        if !self.active_ui.is_visible() || self.kb_focused {
            return;
        }

        let monitor = EvdevKeyboardMonitor::open();
        if monitor.is_empty() {
            return;
        }

        // Close any sub-millisecond race where Alt was released right before evdev open.
        if self.active_ui.is_hold_mode() && monitor.is_alt_held() == Some(false) {
            self.active_ui.on_alt_released();
            return;
        }

        self.watch_seq = self.watch_seq.wrapping_add(1);
        let watch_id = self.watch_seq;
        let raw_fds = monitor.raw_fds();

        let mut fd_sources = Vec::with_capacity(raw_fds.len());
        for fd in raw_fds {
            let weak = self.self_weak.clone();
            let src = glib::source::unix_fd_add_local(
                fd,
                glib::IOCondition::IN | glib::IOCondition::ERR | glib::IOCondition::HUP,
                move |_, cond| {
                    let Some(host) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let Ok(mut state) = host.try_borrow_mut() else {
                        return glib::ControlFlow::Continue;
                    };
                    let should_stop_all = match state.evdev_watch.as_ref() {
                        Some(w) if w.id == watch_id && !w.stopped => {
                            !state.active_ui.is_visible() || state.kb_focused
                        }
                        _ => return glib::ControlFlow::Break,
                    };
                    if should_stop_all {
                        if let Some(ref mut w) = state.evdev_watch {
                            w.fd_sources.retain(|(f, _)| *f != fd);
                            w.stopped = true;
                        }
                        state.schedule_deferred_evdev_stop(watch_id);
                        return glib::ControlFlow::Break;
                    }
                    if cond.intersects(glib::IOCondition::ERR | glib::IOCondition::HUP) {
                        if let Some(ref mut w) = state.evdev_watch {
                            w.fd_sources.retain(|(f, _)| *f != fd);
                        }
                        return glib::ControlFlow::Break;
                    }

                    let actions = state
                        .evdev_watch
                        .as_ref()
                        .map(|w| w.monitor.drain_events(Some(fd)))
                        .unwrap_or_default();
                    for action in actions {
                        state.active_ui.handle_fallback_key(action);
                        if !state.active_ui.is_visible() {
                            break;
                        }
                    }

                    if !state.active_ui.is_visible() || state.kb_focused {
                        if let Some(ref mut w) = state.evdev_watch {
                            if w.id == watch_id {
                                w.fd_sources.retain(|(f, _)| *f != fd);
                                w.stopped = true;
                            }
                        }
                        state.schedule_deferred_evdev_stop(watch_id);
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                },
            );
            fd_sources.push((fd, src));
        }

        let weak_wd = self.self_weak.clone();
        let watchdog = glib::timeout_add_local(Duration::from_millis(20), move || {
            let Some(host) = weak_wd.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let Ok(mut state) = host.try_borrow_mut() else {
                return glib::ControlFlow::Continue;
            };
            let valid = matches!(
                state.evdev_watch.as_ref(),
                Some(w) if w.id == watch_id && !w.stopped
            );
            if !valid {
                return glib::ControlFlow::Break;
            }
            if !state.active_ui.is_visible() || state.kb_focused {
                if let Some(ref mut w) = state.evdev_watch {
                    w.watchdog = None;
                    w.stopped = true;
                }
                state.schedule_deferred_evdev_stop(watch_id);
                return glib::ControlFlow::Break;
            }
            if state.active_ui.is_hold_mode() {
                let alt_held = state
                    .evdev_watch
                    .as_ref()
                    .and_then(|w| w.monitor.is_alt_held());
                if alt_held == Some(false) {
                    state.active_ui.on_alt_released();
                    if !state.active_ui.is_visible() {
                        if let Some(ref mut w) = state.evdev_watch {
                            if w.id == watch_id {
                                w.watchdog = None;
                                w.stopped = true;
                            }
                        }
                        state.schedule_deferred_evdev_stop(watch_id);
                        return glib::ControlFlow::Break;
                    }
                }
            }
            glib::ControlFlow::Continue
        });

        self.evdev_watch = Some(ActiveEvdevWatch {
            id: watch_id,
            stopped: false,
            monitor,
            fd_sources,
            watchdog: Some(watchdog),
        });
    }

    fn handle_kb_enter(&mut self, alt_held: bool) {
        self.stop_input_watchers();
        self.kb_focused = true;
        self.active_ui.on_kb_enter(alt_held);
        if !self.active_ui.is_visible() {
            self.kb_focused = false;
        }
    }

    fn handle_alt_released(&mut self) {
        self.active_ui.on_alt_released();
        if !self.active_ui.is_visible() {
            self.stop_input_watchers();
            self.kb_focused = false;
        }
    }

    fn handle_hide(&mut self) {
        self.stop_input_watchers();
        self.kb_focused = false;
        self.active_ui.cancel_and_hide();
    }

    fn cancel_active_overviews_before_open(&mut self) {
        let targets: Vec<(Option<i64>, OverviewPlugin)> = if !self.active_overviews.is_empty() {
            self.active_overviews.drain().collect()
        } else if !self.paths.has_home_override() && self.wayfire_state != WayfireState::Ready {
            vec![(None, OverviewPlugin::Scale), (None, OverviewPlugin::Expo)]
        } else {
            return;
        };

        for (output_id, plugin) in targets {
            let _ = self
                .wf_ipc
                .borrow_mut()
                .cancel_overview(&self.paths, plugin, output_id);
        }
    }

    fn ensure_layout_mode(&mut self) {
        if self.active_ui.mode() != self.config.layout_mode {
            self.stop_input_watchers();
            self.kb_focused = false;
            self.active_ui.destroy();
            self.active_ui = ActiveUi::create(
                self.config.layout_mode,
                self.paths.clone(),
                Rc::clone(&self.wf_ipc),
                self.config.clone(),
                self.theme_mode,
            );
        }
    }

    fn reload(&mut self) {
        self.cancel_debounced_refresh();
        self.sync_from_disk(true);
    }

    fn handle_open_or_step(
        &mut self,
        direction: StepDirection,
        hold_mode: bool,
        all_workspaces_override: Option<bool>,
    ) -> IpcResponse {
        if self.active_ui.is_visible() {
            let (count, sel) = self.active_ui.step_active(direction, hold_mode);
            if !self.kb_focused && hold_mode {
                let alt_held = self
                    .evdev_watch
                    .as_ref()
                    .and_then(|w| w.monitor.is_alt_held());
                if alt_held == Some(false) {
                    self.active_ui.on_alt_released();
                    if !self.active_ui.is_visible() {
                        self.stop_input_watchers();
                        self.kb_focused = false;
                    }
                }
            }
            return IpcResponse {
                ok: true,
                visible: self.active_ui.is_visible(),
                window_count: Some(count),
                selected_index: Some(sel),
                layout_mode: Some(self.active_ui.mode().as_str().to_string()),
                wayfire_state: None,
                message: None,
            };
        }

        self.stop_input_watchers();
        self.kb_focused = false;

        // Zero disk I/O in the common case where inotify monitors flagged no pending changes.
        self.flush_pending_refreshes();

        // Cancel any active scale/expo overview before querying views and mapping the overlay
        // (covers direct CLI/IPC invocations in addition to Wayfire [command] cancellation).
        self.cancel_active_overviews_before_open();

        let filter = match all_workspaces_override {
            Some(true) => WorkspaceFilter::All,
            Some(false) => WorkspaceFilter::Current,
            None => self.config.workspace_filter,
        };
        let include_minimized = self.config.include_minimized;

        let query_res =
            self.wf_ipc
                .borrow_mut()
                .query_windows(&self.paths, filter, include_minimized);
        let (focused_output, windows) = match query_res {
            Ok(pair) => pair,
            Err(err) => return IpcResponse::err(err),
        };

        if windows.is_empty() {
            return IpcResponse {
                ok: true,
                visible: false,
                window_count: Some(0),
                selected_index: None,
                layout_mode: Some(self.active_ui.mode().as_str().to_string()),
                wayfire_state: None,
                message: None,
            };
        }

        let monitor_width = focused_output
            .as_ref()
            .map(|o| o.width.round() as i32)
            .filter(|&w| w > 0)
            .unwrap_or(1920);
        let monitor_height = focused_output
            .as_ref()
            .map(|o| o.height.round() as i32)
            .filter(|&h| h > 0)
            .unwrap_or(1080);

        let Some(session) = SwitcherSession::open(windows, direction, hold_mode) else {
            return IpcResponse::ok(false);
        };

        let count = session.windows.len();
        let selected = session.selected;

        let probe = probe_evdev_input();
        match decide_open_input_mode(hold_mode, probe) {
            OpenInputMode::ImmediateCommitDuringDrag => {
                if let Some(target) = session.selected_window() {
                    if let Err(err) = self.wf_ipc.borrow_mut().activate_window(
                        &self.paths,
                        target.id,
                        target.minimized,
                    ) {
                        eprintln!("[kanso-switcher] {err}");
                    }
                }
                return IpcResponse {
                    ok: true,
                    visible: false,
                    window_count: Some(count),
                    selected_index: Some(selected),
                    layout_mode: Some(self.active_ui.mode().as_str().to_string()),
                    wayfire_state: None,
                    message: None,
                };
            }
            OpenInputMode::DragPassthrough => {
                self.active_ui.present_session(
                    session,
                    self.config.clone(),
                    self.theme_mode,
                    &self.icon_index,
                    &mut self.icon_cache,
                    monitor_width,
                    monitor_height,
                    true,
                );
                self.start_evdev_watch();
            }
            OpenInputMode::Normal => {
                self.active_ui.present_session(
                    session,
                    self.config.clone(),
                    self.theme_mode,
                    &self.icon_index,
                    &mut self.icon_cache,
                    monitor_width,
                    monitor_height,
                    false,
                );
                self.arm_kb_enter_fallback_timer();
            }
        }

        IpcResponse {
            ok: true,
            visible: self.active_ui.is_visible(),
            window_count: Some(count),
            selected_index: Some(selected),
            layout_mode: Some(self.active_ui.mode().as_str().to_string()),
            wayfire_state: None,
            message: None,
        }
    }
}

#[derive(Debug, Clone)]
struct WatcherSnapshot {
    allow_inhibit: bool,
    command_binding_next: Option<u64>,
    command_binding_next_matched: bool,
    command_binding_prev: Option<u64>,
}

fn start_wayfire_watcher(host: &Rc<RefCell<DaemonHost>>) -> glib::JoinHandle<()> {
    // Overview plugin activations are transient; an acknowledged watch starts clean
    // and cancels the switcher immediately whenever scale or expo activates.
    // On the same connection, query configured bindings (for shortcuts-inhibit safety)
    // and claim zero-fork config-binding IPC handover when the compositor supports it.
    let watcher = watch(OVERVIEW_EVENTS, |snapshot| {
        let allow_inhibit = snapshot
            .query(
                "wayfire/get-config-option",
                json!({"option": "command/bindings"}),
            )
            .map(|reply| switcher_bindings_use_tab(&reply))
            .unwrap_or(true);
        let next_reply = snapshot
            .query(
                "command/register-binding",
                json!({"config-binding": "switcher_next", "cancel-overview": true}),
            )
            .ok();
        let command_binding_next = next_reply
            .as_ref()
            .and_then(|reply| reply.get("binding-id").and_then(|v| v.as_u64()));
        let command_binding_next_matched = next_reply
            .as_ref()
            .and_then(|reply| reply.get("matched").and_then(|v| v.as_bool()))
            .unwrap_or(command_binding_next.is_some());
        let command_binding_prev = snapshot
            .query(
                "command/register-binding",
                json!({"config-binding": "switcher_prev", "cancel-overview": true}),
            )
            .ok()
            .and_then(|reply| reply.get("binding-id").and_then(|v| v.as_u64()));
        Ok(WatcherSnapshot {
            allow_inhibit,
            command_binding_next,
            command_binding_next_matched,
            command_binding_prev,
        })
    });
    let weak = Rc::downgrade(host);
    glib::MainContext::default().spawn_local(async move {
        while let Some(update) = watcher.recv().await {
            let Some(host) = weak.upgrade() else { return };
            let mut state = host.borrow_mut();
            match update {
                WayfireUpdate::State(phase) => {
                    state.wayfire_state = phase;
                    if phase == WayfireState::Disconnected {
                        state.active_overviews.clear();
                        state.command_binding_next = None;
                        state.command_binding_prev = None;
                        if state.active_ui.is_visible() {
                            state.handle_hide();
                        }
                    }
                }
                WayfireUpdate::Ready(snap) => {
                    state.active_overviews.clear();
                    state.wayfire_state = WayfireState::Ready;
                    state.command_binding_next = snap.command_binding_next;
                    state.command_binding_prev = snap.command_binding_prev;
                    // When Wayfire delivers switcher_next directly over IPC,
                    // shortcuts-inhibit is unnecessary and global keys stay active.
                    let use_inhibit = snap.allow_inhibit && !snap.command_binding_next_matched;
                    capture::set_shortcuts_inhibit_enabled(use_inhibit);
                }
                WayfireUpdate::Event(event) => {
                    if let Some(binding_id) = parse_command_binding_event(&event) {
                        if state.command_binding_next == Some(binding_id) {
                            let _ = state.handle_open_or_step(StepDirection::Next, true, None);
                            continue;
                        }
                        if state.command_binding_prev == Some(binding_id) {
                            let _ = state.handle_open_or_step(StepDirection::Prev, true, None);
                            continue;
                        }
                    }
                    if let Some(ov) = parse_overview_plugin_event(&event) {
                        if ov.activated {
                            state.active_overviews.insert((ov.output_id, ov.plugin));
                            if state.active_ui.is_visible() {
                                state.handle_hide();
                            }
                        } else {
                            state.active_overviews.retain(|(out, plugin)| {
                                !(*plugin == ov.plugin
                                    && (*out == ov.output_id || ov.output_id.is_none()))
                            });
                        }
                    }
                }
            }
        }
    })
}

/* ---------------- C -> Rust Wayland callbacks ---------------- */

struct CallbackCtx {
    host: Weak<RefCell<DaemonHost>>,
}

extern "C" fn on_wl_kb_enter(alt_held: c_int, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.host.clone();
    let held = alt_held != 0;
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(mut state) = d.try_borrow_mut() {
                state.handle_kb_enter(held);
            }
        }
    });
}

extern "C" fn on_wl_alt_release(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.host.clone();
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(mut state) = d.try_borrow_mut() {
                state.handle_alt_released();
            }
        }
    });
}

// Resolve icons when the compositor announces an app. Never decode an image
// inside a Wayland callback, which can also run during a GTK roundtrip.
extern "C" fn on_wl_app_id(app_id: *const c_char, user_data: *mut c_void) {
    if app_id.is_null() || user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.host.clone();
    let app_id = unsafe { CStr::from_ptr(app_id) }
        .to_string_lossy()
        .into_owned();
    glib::idle_add_local_once(move || {
        let Some(host) = weak.upgrade() else { return };
        let Ok(mut state) = host.try_borrow_mut() else {
            return;
        };
        let DaemonHost {
            icon_cache,
            icon_index,
            config,
            ..
        } = &mut *state;
        icon_cache.warm(&app_id, icon_index, config);
    });
}

extern "C" fn on_wl_frame_ready(view_id: i64, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.host.clone();
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(state) = d.try_borrow() {
                state.active_ui.on_frame_ready(view_id);
            }
        }
    });
}

extern "C" fn on_wl_backdrop_click(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.host.clone();
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(mut state) = d.try_borrow_mut() {
                state.handle_hide();
            }
        }
    });
}

extern "C" fn on_wl_backdrop_scroll(
    dx: f64,
    dy: f64,
    discrete_x: c_int,
    discrete_y: c_int,
    is_stop: c_int,
    user_data: *mut c_void,
) {
    if user_data.is_null() {
        return;
    }
    let ctx = unsafe { &*(user_data as *const CallbackCtx) };
    let weak = ctx.host.clone();
    glib::idle_add_local_once(move || {
        if let Some(d) = weak.upgrade() {
            if let Ok(state) = d.try_borrow() {
                state.active_ui.handle_backdrop_scroll(
                    dx,
                    dy,
                    discrete_x,
                    discrete_y,
                    is_stop != 0,
                );
            }
        }
    });
}

/* ---------------- Resident Daemon Entry Point ---------------- */

struct IncomingIpc {
    req: IpcRequest,
    reply_tx: mpsc::Sender<IpcResponse>,
}

pub fn run_daemon(paths: KansoSwitcherPaths, show_on_start: bool) -> Result<(), String> {
    let sock_path = paths.socket_path();

    // If another daemon is already healthy on this socket, exit cleanly (or show it).
    if kanso_switcher_core::ipc::send_request(&sock_path, &IpcRequest::Status).is_ok() {
        if show_on_start {
            let _ = kanso_switcher_core::ipc::send_request(
                &sock_path,
                &IpcRequest::Show {
                    all_workspaces: None,
                },
            );
        }
        return Ok(());
    }

    let (_socket_guard, listener) = kanso_ipc::bind(&sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))?;

    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let has_home_override = paths.has_home_override();
    let host = DaemonHost::new(paths);
    let mut wayfire_watcher = if has_home_override {
        None
    } else {
        Some(start_wayfire_watcher(&host))
    };

    // Initialize shared Wayland registry (wl_keyboard + ext-image-copy-capture-v1).
    let cb_ctx = Box::into_raw(Box::new(CallbackCtx {
        host: Rc::downgrade(&host),
    }));
    let _wl_ok = capture::init(
        on_wl_kb_enter,
        on_wl_alt_release,
        on_wl_frame_ready,
        on_wl_app_id,
        on_wl_backdrop_click,
        on_wl_backdrop_scroll,
        cb_ctx as *mut c_void,
    );

    let (mut wake_rx, mut wake_tx) =
        UnixStream::pair().map_err(|e| format!("failed to create IPC wake socket pair: {e}"))?;
    wake_rx
        .set_nonblocking(true)
        .map_err(|e| format!("failed to configure IPC wake receiver: {e}"))?;
    wake_tx
        .set_nonblocking(true)
        .map_err(|e| format!("failed to configure IPC wake sender: {e}"))?;

    let (ipc_tx, ipc_rx) = mpsc::channel::<IncomingIpc>();

    // Event-driven IPC dispatch on the GTK main loop (zero polling latency).
    let d_ipc = Rc::clone(&host);
    let wake_fd = wake_rx.as_raw_fd();
    glib::source::unix_fd_add_local(
        wake_fd,
        glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR,
        move |_, cond| {
            let mut drain_buf = [0u8; 64];
            loop {
                match wake_rx.read(&mut drain_buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => continue,
                }
            }

            let mut need_monitor_check = false;
            while let Ok(msg) = ipc_rx.try_recv() {
                if matches!(msg.req, IpcRequest::Reload) {
                    need_monitor_check = true;
                }
                let resp =
                    match msg.req {
                        IpcRequest::Next { all_workspaces } => d_ipc
                            .borrow_mut()
                            .handle_open_or_step(StepDirection::Next, true, all_workspaces),
                        IpcRequest::Prev { all_workspaces } => d_ipc
                            .borrow_mut()
                            .handle_open_or_step(StepDirection::Prev, true, all_workspaces),
                        IpcRequest::Show { all_workspaces } => d_ipc
                            .borrow_mut()
                            .handle_open_or_step(StepDirection::Next, false, all_workspaces),
                        IpcRequest::Hide => {
                            d_ipc.borrow_mut().handle_hide();
                            IpcResponse::ok(false)
                        }
                        IpcRequest::Reload => {
                            let mut h = d_ipc.borrow_mut();
                            h.reload();
                            IpcResponse {
                                ok: true,
                                visible: h.active_ui.is_visible(),
                                window_count: None,
                                selected_index: None,
                                layout_mode: Some(h.active_ui.mode().as_str().to_string()),
                                wayfire_state: None,
                                message: None,
                            }
                        }
                        IpcRequest::Status => {
                            let h = d_ipc.borrow();
                            let (window_count, selected_index) = h.active_ui.status_counts();
                            IpcResponse {
                                ok: true,
                                visible: h.active_ui.is_visible(),
                                window_count,
                                selected_index,
                                layout_mode: Some(h.active_ui.mode().as_str().to_string()),
                                wayfire_state: Some(h.wayfire_state.as_str().to_string()),
                                message: None,
                            }
                        }
                        IpcRequest::Quit => {
                            {
                                let mut h = d_ipc.borrow_mut();
                                h.cancel_debounced_refresh();
                                h.handle_hide();
                            }
                            let _ = msg.reply_tx.send(IpcResponse::ok(false));
                            gtk::main_quit();
                            return glib::ControlFlow::Break;
                        }
                    };
                let _ = msg.reply_tx.send(resp);
            }
            if need_monitor_check {
                DaemonHost::attach_missing_monitors(&d_ipc);
            }

            if cond.intersects(glib::IOCondition::HUP | glib::IOCondition::ERR) {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        },
    );

    thread::spawn(move || {
        for stream_res in listener.incoming() {
            let Ok(mut stream) = stream_res else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(1000)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(1000)));

            let mut line = String::new();
            let read_ok = {
                let mut reader = BufReader::new(&stream);
                reader.read_line(&mut line).is_ok()
            };
            if !read_ok || line.trim().is_empty() {
                continue;
            }

            let req = match serde_json::from_str::<IpcRequest>(line.trim()) {
                Ok(r) => r,
                Err(err) => {
                    let resp = IpcResponse::err(format!("invalid request: {err}"));
                    if let Ok(mut raw) = serde_json::to_string(&resp) {
                        raw.push('\n');
                        let _ = stream.write_all(raw.as_bytes());
                    }
                    continue;
                }
            };

            let is_quit = matches!(req, IpcRequest::Quit);
            let (reply_tx, reply_rx) = mpsc::channel();
            if ipc_tx.send(IncomingIpc { req, reply_tx }).is_err() {
                break;
            }
            let _ = wake_tx.write(&[1u8]);

            let resp = reply_rx
                .recv_timeout(Duration::from_millis(1500))
                .unwrap_or_else(|_| IpcResponse::err("daemon main loop timed out"));
            if let Ok(mut raw) = serde_json::to_string(&resp) {
                raw.push('\n');
                let _ = stream.write_all(raw.as_bytes());
                let _ = stream.flush();
            }

            if is_quit {
                break;
            }
        }
    });

    if show_on_start {
        let d_show = Rc::clone(&host);
        glib::idle_add_local_once(move || {
            let _ = d_show
                .borrow_mut()
                .handle_open_or_step(StepDirection::Next, false, None);
        });
    }

    gtk::main();

    if let Some(handle) = wayfire_watcher.take() {
        handle.abort();
    }
    capture::shutdown();
    unsafe {
        drop(Box::from_raw(cb_ctx));
    }
    Ok(())
}

fn is_relevant_monitor_event(event: FileMonitorEvent) -> bool {
    matches!(
        event,
        FileMonitorEvent::Changed
            | FileMonitorEvent::ChangesDoneHint
            | FileMonitorEvent::Created
            | FileMonitorEvent::Deleted
            | FileMonitorEvent::Moved
            | FileMonitorEvent::MovedIn
            | FileMonitorEvent::MovedOut
            | FileMonitorEvent::Renamed
    )
}

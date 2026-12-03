//! Resident daemon host for `kanso-switcher`.
//!
//! Owns the Unix IPC socket listener, shared Wayland `wl_keyboard` / live-capture
//! registry callbacks, live Kanso Acrylic CSS theme reloading, and hot-swappable
//! UI backends (`VerticalSwitcher` by default, or classic `HorizontalSwitcher`
//! via `~/.config/kanso/switcher.json` / `kanso-switcher layout horizontal`).

use crate::capture;
use crate::horizontal::HorizontalSwitcher;
use crate::style::{create_provider, reload_provider};
use crate::vertical::VerticalSwitcher;
use gtk::glib;
use gtk::CssProvider;
use kanso_switcher_core::config::{
    load_switcher_config, SwitcherConfig, SwitcherLayoutMode, WorkspaceFilter,
};
use kanso_switcher_core::icon::{fingerprint_app_dirs, DesktopIconIndex};
use kanso_switcher_core::ipc::{IpcRequest, IpcResponse};
use kanso_switcher_core::model::{StepDirection, SwitcherSession};
use kanso_switcher_core::paths::{
    fingerprint_theme_files, read_theme_mode, KansoSwitcherPaths, ThemeMode,
};
use kanso_switcher_core::wayfire::WayfireIpc;
use std::cell::RefCell;
use std::ffi::{c_int, c_void};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

enum ActiveUi {
    Horizontal(Rc<RefCell<HorizontalSwitcher>>),
    Vertical(Rc<RefCell<VerticalSwitcher>>),
}

impl ActiveUi {
    fn create(
        mode: SwitcherLayoutMode,
        paths: KansoSwitcherPaths,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
    ) -> Self {
        match mode {
            SwitcherLayoutMode::Horizontal => {
                Self::Horizontal(HorizontalSwitcher::new(paths, config, theme_mode))
            }
            SwitcherLayoutMode::Vertical => {
                Self::Vertical(VerticalSwitcher::new(paths, config, theme_mode))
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

    fn present_session(
        &self,
        session: SwitcherSession,
        config: SwitcherConfig,
        theme_mode: ThemeMode,
        icon_index: &DesktopIconIndex,
        monitor_width: i32,
        monitor_height: i32,
    ) {
        match self {
            Self::Horizontal(ui) => HorizontalSwitcher::present_session(
                ui,
                session,
                config,
                theme_mode,
                icon_index,
                monitor_width,
            ),
            Self::Vertical(ui) => VerticalSwitcher::present_session(
                ui,
                session,
                config,
                theme_mode,
                icon_index,
                monitor_width,
                monitor_height,
            ),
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

struct DaemonHost {
    paths: KansoSwitcherPaths,
    config: SwitcherConfig,
    icon_index: DesktopIconIndex,
    apps_fingerprint: u64,
    theme_fingerprint: u64,
    theme_mode: ThemeMode,
    provider: CssProvider,
    active_ui: ActiveUi,
}

impl DaemonHost {
    fn new(paths: KansoSwitcherPaths) -> Rc<RefCell<Self>> {
        let config = load_switcher_config(&paths);
        let app_dirs = paths.application_dirs();
        let apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        let theme_fingerprint = fingerprint_theme_files(&paths);
        let icon_index = DesktopIconIndex::build(&app_dirs);
        let theme_mode = read_theme_mode(&paths);
        let provider = create_provider(&paths);
        let active_ui = ActiveUi::create(
            config.layout_mode,
            paths.clone(),
            config.clone(),
            theme_mode,
        );

        Rc::new(RefCell::new(Self {
            paths,
            config,
            icon_index,
            apps_fingerprint,
            theme_fingerprint,
            theme_mode,
            provider,
            active_ui,
        }))
    }

    fn ensure_layout_mode(&mut self) {
        if self.active_ui.mode() != self.config.layout_mode {
            self.active_ui.destroy();
            self.active_ui = ActiveUi::create(
                self.config.layout_mode,
                self.paths.clone(),
                self.config.clone(),
                self.theme_mode,
            );
        }
    }

    fn reload(&mut self) {
        self.config = load_switcher_config(&self.paths);
        self.theme_mode = read_theme_mode(&self.paths);
        self.theme_fingerprint = fingerprint_theme_files(&self.paths);
        reload_provider(&self.provider, &self.paths);

        let app_dirs = self.paths.application_dirs();
        self.apps_fingerprint = fingerprint_app_dirs(&app_dirs);
        self.icon_index = DesktopIconIndex::build(&app_dirs);

        if self.active_ui.mode() != self.config.layout_mode {
            self.ensure_layout_mode();
        } else {
            self.active_ui
                .apply_reload(self.config.clone(), self.theme_mode);
        }
    }

    fn refresh_if_stale(&mut self) {
        let current_mode = read_theme_mode(&self.paths);
        let current_theme_fp = fingerprint_theme_files(&self.paths);
        if current_mode != self.theme_mode || current_theme_fp != self.theme_fingerprint {
            self.theme_mode = current_mode;
            self.theme_fingerprint = current_theme_fp;
            reload_provider(&self.provider, &self.paths);
        }

        let app_dirs = self.paths.application_dirs();
        let fp = fingerprint_app_dirs(&app_dirs);
        if fp != self.apps_fingerprint {
            self.apps_fingerprint = fp;
            self.icon_index = DesktopIconIndex::build(&app_dirs);
        }
    }

    fn handle_open_or_step(
        &mut self,
        direction: StepDirection,
        hold_mode: bool,
        all_workspaces_override: Option<bool>,
    ) -> IpcResponse {
        if self.active_ui.is_visible() {
            let (count, sel) = self.active_ui.step_active(direction, hold_mode);
            return IpcResponse {
                ok: true,
                visible: true,
                window_count: Some(count),
                selected_index: Some(sel),
                layout_mode: Some(self.active_ui.mode().as_str().to_string()),
                message: None,
            };
        }

        self.config = load_switcher_config(&self.paths);
        self.refresh_if_stale();
        self.ensure_layout_mode();

        let filter = match all_workspaces_override {
            Some(true) => WorkspaceFilter::All,
            Some(false) => WorkspaceFilter::Current,
            None => self.config.workspace_filter,
        };
        let include_minimized = self.config.include_minimized;
        let Some(sock_path) = self.paths.wayfire_socket() else {
            return IpcResponse::err("Wayfire IPC socket not found");
        };

        let query_res = WayfireIpc::connect(&sock_path)
            .and_then(|mut ipc| ipc.query_windows(filter, include_minimized));
        let (focused_output, mut windows) = match query_res {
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

        for win in &mut windows {
            win.icon_name = self.icon_index.resolve_icon(&win.app_id);
        }

        let Some(session) = SwitcherSession::open(windows, direction, hold_mode) else {
            return IpcResponse::ok(false);
        };

        let count = session.windows.len();
        let selected = session.selected;

        self.active_ui.present_session(
            session,
            self.config.clone(),
            self.theme_mode,
            &self.icon_index,
            monitor_width,
            monitor_height,
        );

        IpcResponse {
            ok: true,
            visible: true,
            window_count: Some(count),
            selected_index: Some(selected),
            layout_mode: Some(self.active_ui.mode().as_str().to_string()),
            message: None,
        }
    }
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
            if let Ok(state) = d.try_borrow() {
                state.active_ui.on_kb_enter(held);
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
            if let Ok(state) = d.try_borrow() {
                state.active_ui.on_alt_released();
            }
        }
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

/* ---------------- Resident Daemon Entry Point ---------------- */

struct IncomingIpc {
    req: IpcRequest,
    reply_tx: mpsc::Sender<IpcResponse>,
}

pub fn run_daemon(paths: KansoSwitcherPaths, show_on_start: bool) -> Result<(), String> {
    gtk::init().map_err(|e| format!("failed to initialize GTK3: {e}"))?;

    let sock_path = paths.socket_path();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
    }

    // If another daemon is already healthy on this socket, exit cleanly.
    if kanso_switcher_core::ipc::send_request(&sock_path, &IpcRequest::Status).is_ok() {
        return Ok(());
    }
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }

    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("failed to bind IPC socket {}: {e}", sock_path.display()))?;
    let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));

    let host = DaemonHost::new(paths);

    // Initialize shared Wayland registry (wl_keyboard + ext-image-copy-capture-v1).
    let cb_ctx = Box::into_raw(Box::new(CallbackCtx {
        host: Rc::downgrade(&host),
    }));
    let _wl_ok = capture::init(
        on_wl_kb_enter,
        on_wl_alt_release,
        on_wl_frame_ready,
        cb_ctx as *mut c_void,
    );

    let (ipc_tx, ipc_rx) = mpsc::channel::<IncomingIpc>();
    let sock_for_cleanup = sock_path.clone();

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

    // Poll IPC channel on GTK main loop with low-latency tick (10ms).
    let d_ipc = Rc::clone(&host);
    glib::timeout_add_local(Duration::from_millis(10), move || {
        while let Ok(msg) = ipc_rx.try_recv() {
            let resp = match msg.req {
                IpcRequest::Next { all_workspaces } => d_ipc.borrow_mut().handle_open_or_step(
                    StepDirection::Next,
                    true,
                    all_workspaces,
                ),
                IpcRequest::Prev { all_workspaces } => d_ipc.borrow_mut().handle_open_or_step(
                    StepDirection::Prev,
                    true,
                    all_workspaces,
                ),
                IpcRequest::Show { all_workspaces } => d_ipc.borrow_mut().handle_open_or_step(
                    StepDirection::Next,
                    false,
                    all_workspaces,
                ),
                IpcRequest::Hide => {
                    d_ipc.borrow().active_ui.cancel_and_hide();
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
                        message: None,
                    }
                }
                IpcRequest::Quit => {
                    d_ipc.borrow().active_ui.cancel_and_hide();
                    let _ = msg.reply_tx.send(IpcResponse::ok(false));
                    gtk::main_quit();
                    return glib::ControlFlow::Break;
                }
            };
            let _ = msg.reply_tx.send(resp);
        }
        glib::ControlFlow::Continue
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

    capture::shutdown();
    unsafe {
        drop(Box::from_raw(cb_ctx));
    }
    let _ = fs::remove_file(&sock_for_cleanup);
    Ok(())
}

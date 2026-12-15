use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use crate::style::create_provider;
use gtk::cairo::{Operator, RectangleInt, Region};
use gtk::gdk::keys::{constants as keys, Key};
use gtk::gdk::{Display, EventMask, ModifierType, Monitor};
use gtk::glib::{self, ControlFlow, IOCondition};
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, IconSize, Image, Label, Orientation, Separator, Window,
    WindowType,
};
use kanso_ui as ui;
use kanso_window_menu_core::ipc::{DaemonRequest, DaemonResponse, DaemonStatus};
use kanso_window_menu_core::model::{
    build_menu_items, compute_resolved_menu_placement, MenuItemSpec, MenuSurfaceMode, Rect,
    ResolvedMenuPlacement, WindowMenuAction, WindowMenuTarget,
};
use kanso_window_menu_core::paths::KansoWindowMenuPaths;
use kanso_window_menu_core::wayfire::{
    encode_frame, execute_window_action, parse_wayfire_message, watch_events_request, FrameDecoder,
    WayfireEvent,
};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

const MENU_NAMESPACE: &str = "kanso-window-menu";
const BACKDROP_NAMESPACE: &str = "kanso-window-menu-backdrop";
const RECONNECT_FAST_SECS: u64 = 1;
const RECONNECT_UNSUPPORTED_SECS: u64 = 10;

struct MenuRow {
    button: Button,
    icon: Image,
    label: Label,
    separator: Option<Separator>,
    action: WindowMenuAction,
    sensitive: bool,
    danger: bool,
}

struct DaemonState {
    paths: KansoWindowMenuPaths,
    provider: kanso_ui::foundation::LiveStyle,
    backdrop: Window,
    window: Window,
    frame: GtkBox,
    rows: Vec<MenuRow>,
    visible: bool,
    target: Option<WindowMenuTarget>,
    selected_idx: Option<usize>,
    last_menu_rect: Option<Rect>,
    last_output_size: (i32, i32),
    wayfire_socket: Option<PathBuf>,
    wayfire_stream: Option<UnixStream>,
    wayfire_watch_source: Option<glib::SourceId>,
    wayfire_reconnect_source: Option<glib::SourceId>,
    wayfire_decoder: FrameDecoder,
    wayfire_event_supported: bool,
    unsupported_logged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKeyCommand {
    Dismiss,
    Move(bool),
    SelectEdge(bool),
    Activate,
}

fn classify_menu_key(key: Key, mods: ModifierType) -> Option<MenuKeyCommand> {
    if key == keys::Escape {
        return Some(MenuKeyCommand::Dismiss);
    }
    if key == keys::Tab || key == keys::KP_Tab {
        return Some(MenuKeyCommand::Move(
            !mods.contains(ModifierType::SHIFT_MASK),
        ));
    }
    if key == keys::Down || key == keys::KP_Down {
        return Some(MenuKeyCommand::Move(true));
    }
    if key == keys::Up || key == keys::KP_Up || key == keys::ISO_Left_Tab {
        return Some(MenuKeyCommand::Move(false));
    }
    if key == keys::Home || key == keys::KP_Home {
        return Some(MenuKeyCommand::SelectEdge(true));
    }
    if key == keys::End || key == keys::KP_End {
        return Some(MenuKeyCommand::SelectEdge(false));
    }
    if key == keys::Return || key == keys::KP_Enter || key == keys::space || key == keys::KP_Space {
        return Some(MenuKeyCommand::Activate);
    }
    None
}

impl DaemonState {
    fn set_selected_idx(&mut self, next: Option<usize>) {
        if let Some(prev) = self.selected_idx {
            if let Some(row) = self.rows.get(prev) {
                row.button.style_context().remove_class("kb-selected");
                ui::focus::set_side_mark_active(&row.button, false);
            }
        }
        let next = next.filter(|&i| self.rows.get(i).is_some_and(|r| r.sensitive));
        self.selected_idx = next;
        if let Some(idx) = next {
            if let Some(row) = self.rows.get(idx) {
                row.button.style_context().add_class("kb-selected");
                ui::focus::set_side_mark_active(&row.button, true);
            }
        }
    }

    fn move_selection(&mut self, forward: bool) {
        let sensitive_indices: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| row.sensitive.then_some(idx))
            .collect();
        if sensitive_indices.is_empty() {
            return;
        }
        let next = match self.selected_idx {
            None => {
                if forward {
                    sensitive_indices[0]
                } else {
                    *sensitive_indices.last().unwrap()
                }
            }
            Some(cur) => {
                let pos = sensitive_indices
                    .iter()
                    .position(|&i| i == cur)
                    .unwrap_or(0);
                if forward {
                    sensitive_indices[(pos + 1) % sensitive_indices.len()]
                } else {
                    sensitive_indices[(pos + sensitive_indices.len() - 1) % sensitive_indices.len()]
                }
            }
        };
        self.set_selected_idx(Some(next));
    }

    fn select_edge(&mut self, first: bool) {
        let next = if first {
            self.rows.iter().position(|r| r.sensitive)
        } else {
            self.rows.iter().rposition(|r| r.sensitive)
        };
        self.set_selected_idx(next);
    }

    fn sync_rows_for_target(&mut self, target: &WindowMenuTarget) {
        let specs = build_menu_items(target);
        for (row, spec) in self.rows.iter_mut().zip(specs.iter()) {
            row.action = spec.action;
            row.sensitive = spec.sensitive;
            row.danger = spec.danger;
            row.label.set_text(&spec.label);
            row.icon
                .set_from_icon_name(Some(&spec.icon_name), IconSize::Button);
            row.button.set_sensitive(spec.sensitive);
            set_css_class(&row.button, "ku-destructive", spec.danger);
            set_css_class(&row.button, "kanso-wmenu-item-danger", spec.danger);
            if let Some(accessible) = row.button.accessible() {
                accessible.set_name(&spec.label);
            }
            if let Some(ref sep) = row.separator {
                sep.set_visible(spec.separator_before);
            }
        }
        self.set_selected_idx(None);
    }

    fn apply_surface_placement(
        &mut self,
        placement: ResolvedMenuPlacement,
        menu_w: i32,
        menu_h: i32,
    ) {
        let extruded = placement.mode == MenuSurfaceMode::ExtrudedFromHeader;
        set_css_class(&self.frame, "kanso-extruded", true);
        set_css_class(&self.frame, "host-window", extruded);
        set_css_class(&self.frame, "seam-top", extruded);
        set_css_class(&self.frame, "flush-left", extruded && placement.flush_left);
        set_css_class(
            &self.frame,
            "flush-right",
            extruded && placement.flush_right,
        );
        set_css_class(&self.frame, "floating", !extruded);

        if layer_shell::is_supported() {
            layer_shell::set_margin(&self.window, Edge::Left, placement.x);
            layer_shell::set_margin(&self.window, Edge::Top, placement.y);
        }

        self.last_menu_rect = Some(Rect::new(placement.x, placement.y, menu_w, menu_h));
    }

    fn prepare_show(&mut self, target: WindowMenuTarget) -> (Window, Window, i32, i32) {
        self.sync_rows_for_target(&target);

        let monitor = resolve_target_monitor(target.output_name.as_deref(), target.output_geometry);
        let (out_w, out_h) = monitor
            .as_ref()
            .map(|m| {
                let g = m.geometry();
                (g.width().max(1), g.height().max(1))
            })
            .unwrap_or((
                target.output_geometry.width.max(1),
                target.output_geometry.height.max(1),
            ));

        // Apply surface mode classes before measuring preferred_size so border/padding are exact.
        let initial_extruded = target.kanso_header.is_some();
        set_css_class(&self.frame, "kanso-extruded", true);
        set_css_class(&self.frame, "host-window", initial_extruded);
        set_css_class(&self.frame, "seam-top", initial_extruded);
        set_css_class(&self.frame, "flush-left", false);
        set_css_class(&self.frame, "flush-right", false);
        set_css_class(&self.frame, "floating", !initial_extruded);

        // Measure natural size before placing so seam clamping & edge-flipping are exact on frame 1.
        let (_, nat) = self.window.preferred_size();
        let menu_w = nat.width.max(188);
        let menu_h = nat.height.max(120);
        let placement = compute_resolved_menu_placement(&target, menu_w, menu_h, out_w, out_h);

        let layer_supported = layer_shell::is_supported();
        if layer_supported {
            layer_shell::set_monitor(&self.backdrop, monitor.as_ref());
            layer_shell::set_monitor(&self.window, monitor.as_ref());
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::Exclusive);
        }

        self.apply_surface_placement(placement, menu_w, menu_h);
        self.last_output_size = (out_w, out_h);
        self.target = Some(target);
        self.visible = true;

        (self.backdrop.clone(), self.window.clone(), out_w, out_h)
    }

    fn update_backdrop_cutout(&self, out_w: i32, out_h: i32) {
        let Some(gdk_win) = self.backdrop.window() else {
            return;
        };
        let full = Region::create_rectangle(&RectangleInt::new(0, 0, out_w.max(1), out_h.max(1)));
        if let Some(r) = self.last_menu_rect {
            let _ = full.subtract_rectangle(&RectangleInt::new(
                r.x.max(0),
                r.y.max(0),
                r.width.max(1),
                r.height.max(1),
            ));
        }
        gdk_win.input_shape_combine_region(&full, 0, 0);
        if self.backdrop.is_mapped() {
            self.backdrop.queue_draw();
        }
    }

    fn prepare_hide(&mut self) -> Option<(Window, Window)> {
        if !self.visible {
            return None;
        }
        self.visible = false;
        self.target = None;
        self.last_menu_rect = None;
        self.set_selected_idx(None);
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }
        Some((self.window.clone(), self.backdrop.clone()))
    }

    fn reload_styles(&mut self) {
        self.provider.reload();
        if self.visible {
            self.window.queue_draw();
        }
    }

    fn status(&self) -> DaemonStatus {
        DaemonStatus {
            visible: self.visible,
            wayfire_connected: self.wayfire_stream.is_some(),
            wayfire_event_supported: self.wayfire_event_supported,
            target_view_id: self.target.as_ref().map(|t| t.view_id),
        }
    }

    fn disconnect_wayfire(&mut self) {
        if let Some(src) = self.wayfire_watch_source.take() {
            src.remove();
        }
        self.wayfire_stream = None;
        self.wayfire_decoder.clear();
    }
}

fn show_for_target(state: &Rc<RefCell<DaemonState>>, target: WindowMenuTarget) {
    let (backdrop, window, out_w, out_h) = {
        let mut s = state.borrow_mut();
        s.prepare_show(target)
    };
    backdrop.show_all();
    window.show_all();
    window.present();
    if let Ok(s) = state.try_borrow() {
        if s.visible {
            s.update_backdrop_cutout(out_w, out_h);
        }
    }
}

fn hide_menu(state: &Rc<RefCell<DaemonState>>) {
    let windows = {
        let Ok(mut s) = state.try_borrow_mut() else {
            return;
        };
        s.prepare_hide()
    };
    if let Some((window, backdrop)) = windows {
        window.hide();
        backdrop.hide();
    }
}

fn dispatch_key_press(
    state_rc: &Rc<RefCell<DaemonState>>,
    key: Key,
    mods: ModifierType,
) -> glib::Propagation {
    let Some(cmd) = classify_menu_key(key, mods) else {
        return glib::Propagation::Proceed;
    };
    match cmd {
        MenuKeyCommand::Dismiss => {
            hide_menu(state_rc);
            glib::Propagation::Stop
        }
        MenuKeyCommand::Move(forward) => {
            if let Ok(mut s) = state_rc.try_borrow_mut() {
                s.move_selection(forward);
            }
            glib::Propagation::Stop
        }
        MenuKeyCommand::SelectEdge(first) => {
            if let Ok(mut s) = state_rc.try_borrow_mut() {
                s.select_edge(first);
            }
            glib::Propagation::Stop
        }
        MenuKeyCommand::Activate => {
            let action = state_rc.try_borrow().ok().and_then(|s| {
                s.selected_idx
                    .and_then(|i| s.rows.get(i))
                    .filter(|r| r.sensitive)
                    .map(|r| r.action)
            });
            if let Some(act) = action {
                trigger_action(state_rc, act);
            }
            glib::Propagation::Stop
        }
    }
}

fn trigger_action(state: &Rc<RefCell<DaemonState>>, action: WindowMenuAction) {
    let (target, sock) = {
        let s = state.borrow();
        let sock = s
            .wayfire_socket
            .clone()
            .or_else(|| s.paths.discover_wayfire_socket());
        (s.target.clone(), sock)
    };
    hide_menu(state);

    let Some(target) = target else {
        return;
    };
    if let Some(sock_path) = sock {
        if let Err(err) = execute_window_action(&sock_path, &target, action) {
            eprintln!("kanso-window-menu-daemon: action {action:?} failed: {err}");
        }
    } else {
        eprintln!("kanso-window-menu-daemon: Wayfire IPC socket not found");
    }
}

fn set_css_class(widget: &impl WidgetExt, class: &str, enabled: bool) {
    let ctx = widget.style_context();
    if enabled {
        ctx.add_class(class);
    } else {
        ctx.remove_class(class);
    }
}

fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

fn resolve_target_monitor(output_name: Option<&str>, output_geometry: Rect) -> Option<Monitor> {
    let display = Display::default()?;
    let n = display.n_monitors();

    if let Some(name) = output_name {
        for i in 0..n {
            if let Some(mon) = display.monitor(i) {
                if mon.model().is_some_and(|m| m.as_str() == name) {
                    return Some(mon);
                }
            }
        }
    }

    for i in 0..n {
        if let Some(mon) = display.monitor(i) {
            let g = mon.geometry();
            if g.x() == output_geometry.x
                && g.y() == output_geometry.y
                && g.width() == output_geometry.width
                && g.height() == output_geometry.height
            {
                return Some(mon);
            }
        }
    }

    display.primary_monitor().or_else(|| display.monitor(0))
}

fn schedule_wayfire_reconnect(state: &Rc<RefCell<DaemonState>>, delay_secs: u64) {
    let mut s = state.borrow_mut();
    if s.wayfire_reconnect_source.is_some() {
        return;
    }
    let state_weak = Rc::downgrade(state);
    s.wayfire_reconnect_source = Some(glib::timeout_add_seconds_local_once(
        delay_secs as u32,
        move || {
            if let Some(state_rc) = state_weak.upgrade() {
                state_rc.borrow_mut().wayfire_reconnect_source = None;
                connect_wayfire_watcher(&state_rc);
            }
        },
    ));
}

fn connect_wayfire_watcher(state: &Rc<RefCell<DaemonState>>) {
    let sock_path = {
        let mut s = state.borrow_mut();
        s.disconnect_wayfire();
        let found = s.paths.discover_wayfire_socket();
        s.wayfire_socket = found.clone();
        found
    };

    let Some(sock_path) = sock_path else {
        schedule_wayfire_reconnect(state, RECONNECT_FAST_SECS);
        return;
    };

    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        schedule_wayfire_reconnect(state, RECONNECT_FAST_SECS);
        return;
    };

    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let Ok(watch_frame) = encode_frame(&watch_events_request()) else {
        schedule_wayfire_reconnect(state, RECONNECT_FAST_SECS);
        return;
    };
    if stream.write_all(&watch_frame).is_err() {
        schedule_wayfire_reconnect(state, RECONNECT_FAST_SECS);
        return;
    }
    if stream.set_nonblocking(true).is_err() {
        schedule_wayfire_reconnect(state, RECONNECT_FAST_SECS);
        return;
    }

    let raw_fd = stream.as_raw_fd();
    let state_weak = Rc::downgrade(state);
    let source_id = glib::unix_fd_add_local(
        raw_fd,
        IOCondition::IN | IOCondition::HUP | IOCondition::ERR,
        move |_, cond| {
            let Some(state_rc) = state_weak.upgrade() else {
                return ControlFlow::Break;
            };

            let mut reconnect_delay: Option<u64> = None;
            let mut pending_show: Option<WindowMenuTarget> = None;
            let mut pending_hide_view: Option<u64> = None;
            {
                let mut s = state_rc.borrow_mut();
                if cond.intersects(IOCondition::HUP | IOCondition::ERR) {
                    s.wayfire_watch_source = None;
                    s.wayfire_stream = None;
                    s.wayfire_decoder.clear();
                    reconnect_delay = Some(RECONNECT_FAST_SECS);
                } else {
                    let mut buf = [0u8; 4096];
                    let mut eof = false;
                    loop {
                        let read_res = match s.wayfire_stream.as_mut() {
                            Some(st) => st.read(&mut buf),
                            None => {
                                eof = true;
                                break;
                            }
                        };
                        match read_res {
                            Ok(0) => {
                                eof = true;
                                break;
                            }
                            Ok(n) => s.wayfire_decoder.push(&buf[..n]),
                            Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                            Err(_) => {
                                eof = true;
                                break;
                            }
                        }
                    }

                    let mut events = Vec::new();
                    loop {
                        match s.wayfire_decoder.pop_message() {
                            Ok(Some(msg)) => events.push(parse_wayfire_message(&msg)),
                            Ok(None) => break,
                            Err(err) => {
                                eprintln!("kanso-window-menu-daemon: IPC decode error: {err}");
                                eof = true;
                                break;
                            }
                        }
                    }

                    for ev in events {
                        match ev {
                            WayfireEvent::Ack => {
                                s.wayfire_event_supported = true;
                                s.unsupported_logged = false;
                            }
                            WayfireEvent::Error(err) => {
                                s.wayfire_event_supported = false;
                                if !s.unsupported_logged {
                                    eprintln!(
                                        "kanso-window-menu-daemon: Wayfire watch rejected ({err}); retrying periodically until Wayfire session reloads"
                                    );
                                    s.unsupported_logged = true;
                                }
                                eof = true;
                                reconnect_delay = Some(RECONNECT_UNSUPPORTED_SECS);
                            }
                            WayfireEvent::ShowWindowMenu(target) => {
                                pending_show = Some(target);
                                pending_hide_view = None;
                            }
                            WayfireEvent::ViewUnmapped { view_id } => {
                                if pending_show.as_ref().is_some_and(|t| t.view_id == view_id) {
                                    pending_show = None;
                                }
                                if s.visible
                                    && s.target.as_ref().is_some_and(|t| t.view_id == view_id)
                                {
                                    pending_hide_view = Some(view_id);
                                }
                            }
                            WayfireEvent::Other => {}
                        }
                    }

                    if eof {
                        s.wayfire_watch_source = None;
                        s.wayfire_stream = None;
                        s.wayfire_decoder.clear();
                        if reconnect_delay.is_none() {
                            reconnect_delay = Some(RECONNECT_FAST_SECS);
                        }
                    }
                }
            }

            if let Some(target) = pending_show {
                show_for_target(&state_rc, target);
            } else if pending_hide_view.is_some() {
                hide_menu(&state_rc);
            }

            if let Some(delay) = reconnect_delay {
                schedule_wayfire_reconnect(&state_rc, delay);
                return ControlFlow::Break;
            }
            ControlFlow::Continue
        },
    );

    let mut s = state.borrow_mut();
    s.wayfire_stream = Some(stream);
    s.wayfire_watch_source = Some(source_id);
}

fn handle_control_client(stream: UnixStream, state: &Rc<RefCell<DaemonState>>) -> bool {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    if reader.read_line(&mut line).is_err() {
        return false;
    }
    let mut stream = reader.into_inner();

    let (resp, should_quit) = match serde_json::from_str::<DaemonRequest>(&line) {
        Ok(DaemonRequest::Hide) => {
            hide_menu(state);
            (DaemonResponse::ok(None), false)
        }
        Ok(DaemonRequest::Reload) => {
            state.borrow_mut().reload_styles();
            (DaemonResponse::ok(None), false)
        }
        Ok(DaemonRequest::Status) => {
            let status = state.borrow().status();
            (DaemonResponse::with_status(status), false)
        }
        Ok(DaemonRequest::Quit) => {
            hide_menu(state);
            (DaemonResponse::ok(Some("stopping".into())), true)
        }
        Ok(DaemonRequest::Show { target }) => {
            show_for_target(state, target);
            (DaemonResponse::ok(None), false)
        }
        Err(e) => (DaemonResponse::err(format!("invalid request: {e}")), false),
    };

    if let Ok(mut out) = serde_json::to_string(&resp) {
        out.push('\n');
        let _ = stream.write_all(out.as_bytes());
    }

    should_quit
}

fn build_menu_rows(frame: &GtkBox) -> Vec<MenuRow> {
    let default_target = WindowMenuTarget {
        view_id: 0,
        title: String::new(),
        app_id: String::new(),
        tiled_edges: 0,
        fullscreen: false,
        minimized: false,
        can_resize: true,
        output_name: None,
        output_geometry: Rect::new(0, 0, 1920, 1080),
        workarea: Rect::new(0, 0, 1920, 1027),
        anchor_x: 0,
        anchor_y: 0,
        kanso_header: None,
    };
    let specs: Vec<MenuItemSpec> = build_menu_items(&default_target);
    let mut rows = Vec::with_capacity(specs.len());

    for spec in specs {
        let separator = if spec.separator_before {
            let sep = Separator::new(Orientation::Horizontal);
            sep.style_context().add_class("kanso-wmenu-sep");
            frame.pack_start(&sep, false, false, 0);
            Some(sep)
        } else {
            None
        };

        let button = ui::styled(Button::new(), "ku-choice ku-compact kanso-wmenu-item");
        ui::focus::side_mark(&button);
        button.set_can_focus(false);
        button.set_focus_on_click(false);
        if spec.danger {
            button.style_context().add_class("ku-destructive");
            button.style_context().add_class("kanso-wmenu-item-danger");
        }
        if let Some(accessible) = button.accessible() {
            accessible.set_name(&spec.label);
        }

        let inner = GtkBox::new(Orientation::Horizontal, ui::GAP);
        let icon = ui::icon(&spec.icon_name);
        icon.set_pixel_size(16);
        icon.set_valign(Align::Center);
        icon.style_context().add_class("kanso-wmenu-item-icon");

        let label = ui::body(&spec.label);
        label.set_halign(Align::Start);
        label.set_hexpand(true);

        inner.pack_start(&icon, false, false, 0);
        inner.pack_start(&label, true, true, 0);
        button.add(&inner);
        frame.pack_start(&button, false, false, 0);

        rows.push(MenuRow {
            button,
            icon,
            label,
            separator,
            action: spec.action,
            sensitive: spec.sensitive,
            danger: spec.danger,
        });
    }

    rows
}

fn build_daemon_state(paths: KansoWindowMenuPaths) -> Rc<RefCell<DaemonState>> {
    let provider = create_provider(&paths);
    let layer_supported = layer_shell::is_supported();

    // Transparent full-output click-outside backdrop (dismisses on button press, never release)
    let backdrop = Window::new(WindowType::Toplevel);
    backdrop.set_title(BACKDROP_NAMESPACE);
    backdrop.set_decorated(false);
    backdrop.set_resizable(false);
    backdrop.set_skip_taskbar_hint(true);
    backdrop.set_skip_pager_hint(true);
    backdrop.set_accept_focus(false);
    backdrop.set_app_paintable(true);
    backdrop.style_context().add_class("kanso-wmenu-backdrop");
    apply_rgba_visual(&backdrop);
    backdrop.add_events(EventMask::BUTTON_PRESS_MASK);
    backdrop.connect_draw(|_, cr| {
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        glib::Propagation::Stop
    });

    if layer_supported {
        layer_shell::init_for_window(&backdrop);
        layer_shell::set_namespace(&backdrop, BACKDROP_NAMESPACE);
        layer_shell::set_layer(&backdrop, Layer::Overlay);
        layer_shell::set_exclusive_zone(&backdrop, -1);
        layer_shell::set_keyboard_mode(&backdrop, KeyboardMode::None);
        layer_shell::set_anchor(&backdrop, Edge::Left, true);
        layer_shell::set_anchor(&backdrop, Edge::Right, true);
        layer_shell::set_anchor(&backdrop, Edge::Top, true);
        layer_shell::set_anchor(&backdrop, Edge::Bottom, true);
    }

    // Floating Acrylic context menu surface
    let window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&window);
    window.set_title("Kanso Window Menu");
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_app_paintable(true);
    window.style_context().add_class("kanso-wmenu-window");
    window.style_context().add_class("kanso-extruded-shell");
    apply_rgba_visual(&window);
    window.add_events(EventMask::KEY_PRESS_MASK | EventMask::FOCUS_CHANGE_MASK);
    window.connect_draw(|_, cr| {
        cr.save().ok();
        cr.set_operator(Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();
        glib::Propagation::Proceed
    });

    if layer_supported {
        layer_shell::init_for_window(&window);
        layer_shell::set_namespace(&window, MENU_NAMESPACE);
        layer_shell::set_layer(&window, Layer::Overlay);
        layer_shell::set_exclusive_zone(&window, -1);
        layer_shell::set_keyboard_mode(&window, KeyboardMode::None);
        layer_shell::set_anchor(&window, Edge::Left, true);
        layer_shell::set_anchor(&window, Edge::Top, true);
        layer_shell::set_anchor(&window, Edge::Right, false);
        layer_shell::set_anchor(&window, Edge::Bottom, false);
    }

    let frame = GtkBox::new(Orientation::Vertical, 2);
    frame.style_context().add_class("kanso-wmenu-frame");
    frame.style_context().add_class("kanso-extruded");
    frame.style_context().add_class("floating");
    let rows = build_menu_rows(&frame);
    frame.show_all();
    window.add(&frame);

    let state = Rc::new(RefCell::new(DaemonState {
        paths,
        provider,
        backdrop: backdrop.clone(),
        window: window.clone(),
        frame,
        rows,
        visible: false,
        target: None,
        selected_idx: None,
        last_menu_rect: None,
        last_output_size: (1920, 1080),
        wayfire_socket: None,
        wayfire_stream: None,
        wayfire_watch_source: None,
        wayfire_reconnect_source: None,
        wayfire_decoder: FrameDecoder::new(),
        wayfire_event_supported: false,
        unsupported_logged: false,
    }));

    // A pointer entering a row takes over from keyboard selection.
    let row_count = state.borrow().rows.len();
    for idx in 0..row_count {
        let btn = state.borrow().rows[idx].button.clone();
        {
            let state_rc = state.clone();
            btn.connect_clicked(move |_| {
                let action = state_rc
                    .try_borrow()
                    .ok()
                    .and_then(|s| s.rows.get(idx).map(|r| r.action));
                if let Some(act) = action {
                    trigger_action(&state_rc, act);
                }
            });
        }
        {
            let state_rc = state.clone();
            btn.connect_enter_notify_event(move |_, _| {
                if let Ok(mut s) = state_rc.try_borrow_mut() {
                    s.set_selected_idx(None);
                }
                glib::Propagation::Proceed
            });
        }
    }

    // Outside click dismisses immediately (button-press only so CSD press-to-open works smoothly)
    {
        let state_rc = state.clone();
        backdrop.connect_button_press_event(move |_, _| {
            hide_menu(&state_rc);
            glib::Propagation::Stop
        });
    }

    // Recompute cutout if backdrop resizes/maps
    {
        let state_rc = state.clone();
        backdrop.connect_size_allocate(move |_, alloc| {
            if let Ok(s) = state_rc.try_borrow() {
                if s.visible {
                    s.update_backdrop_cutout(alloc.width(), alloc.height());
                }
            }
        });
    }

    // Keep placement & backdrop cutout synced with the menu window's real allocated dimensions
    {
        let state_rc = state.clone();
        window.connect_size_allocate(move |_, alloc| {
            if let Ok(mut s) = state_rc.try_borrow_mut() {
                if !s.visible {
                    return;
                }
                let w = alloc.width().max(1);
                let h = alloc.height().max(1);
                let changed = s
                    .last_menu_rect
                    .is_some_and(|r| r.width != w || r.height != h);
                if changed {
                    if let Some(target) = s.target.clone() {
                        let (out_w, out_h) = s.last_output_size;
                        let placement =
                            compute_resolved_menu_placement(&target, w, h, out_w, out_h);
                        s.apply_surface_placement(placement, w, h);
                    } else if let Some(ref mut r) = s.last_menu_rect {
                        r.width = w;
                        r.height = h;
                    }
                    let bw = s.backdrop.allocated_width().max(1);
                    let bh = s.backdrop.allocated_height().max(1);
                    s.update_backdrop_cutout(bw, bh);
                }
            }
        });
    }

    // Dismiss when another overlay steals keyboard focus
    {
        let state_rc = state.clone();
        window.connect_focus_out_event(move |_, _| {
            let should_hide = state_rc.try_borrow().is_ok_and(|s| s.visible);
            if should_hide {
                hide_menu(&state_rc);
            }
            glib::Propagation::Proceed
        });
    }

    // Keyboard navigation and Escape dismiss
    {
        let state_rc = state.clone();
        window.connect_key_press_event(move |_, ev| {
            dispatch_key_press(&state_rc, ev.keyval(), ev.state())
        });
    }

    state
}

pub fn run_daemon(paths: KansoWindowMenuPaths) -> Result<(), String> {
    let (_socket_guard, listener) = kanso_ipc::bind_nonblocking(&paths.socket_path())
        .map_err(|e| format!("bind IPC socket: {e}"))?;
    gtk::init().map_err(|e| format!("GTK3 initialization failed: {e}"))?;

    let state = build_daemon_state(paths);

    // Control socket watcher
    let control_fd = listener.as_raw_fd();
    let state_ctrl = state.clone();
    glib::unix_fd_add_local(control_fd, IOCondition::IN, move |_, _| {
        let mut quit = false;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if handle_control_client(stream, &state_ctrl) {
                        quit = true;
                        break;
                    }
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
        if quit {
            gtk::main_quit();
            ControlFlow::Break
        } else {
            ControlFlow::Continue
        }
    });

    // Connect Wayfire IPC event watcher
    connect_wayfire_watcher(&state);

    gtk::main();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_window_menu_core::model::TILED_EDGES_ALL;

    fn sample_target(tiled_edges: u32, fullscreen: bool, can_resize: bool) -> WindowMenuTarget {
        WindowMenuTarget {
            view_id: 7,
            title: "Editor".into(),
            app_id: "foot".into(),
            tiled_edges,
            fullscreen,
            minimized: false,
            can_resize,
            output_name: None,
            output_geometry: Rect::new(0, 0, 1920, 1080),
            workarea: Rect::new(0, 0, 1920, 1027),
            anchor_x: 320,
            anchor_y: 40,
            kanso_header: None,
        }
    }

    fn cleanup_state(state: &Rc<RefCell<DaemonState>>) {
        hide_menu(state);
        let (window, backdrop) = {
            let s = state.borrow();
            (s.window.clone(), s.backdrop.clone())
        };
        unsafe {
            window.destroy();
            backdrop.destroy();
        }
    }

    #[test]
    fn key_classifier_handles_shift_tab_and_keypad_keys() {
        assert_eq!(
            classify_menu_key(keys::Tab, ModifierType::empty()),
            Some(MenuKeyCommand::Move(true))
        );
        assert_eq!(
            classify_menu_key(keys::Tab, ModifierType::SHIFT_MASK),
            Some(MenuKeyCommand::Move(false))
        );
        assert_eq!(
            classify_menu_key(keys::KP_Tab, ModifierType::empty()),
            Some(MenuKeyCommand::Move(true))
        );
        assert_eq!(
            classify_menu_key(keys::KP_Tab, ModifierType::SHIFT_MASK),
            Some(MenuKeyCommand::Move(false))
        );
        assert_eq!(
            classify_menu_key(keys::ISO_Left_Tab, ModifierType::SHIFT_MASK),
            Some(MenuKeyCommand::Move(false))
        );
        assert_eq!(
            classify_menu_key(keys::KP_Down, ModifierType::empty()),
            Some(MenuKeyCommand::Move(true))
        );
        assert_eq!(
            classify_menu_key(keys::KP_Up, ModifierType::empty()),
            Some(MenuKeyCommand::Move(false))
        );
        assert_eq!(
            classify_menu_key(keys::KP_Home, ModifierType::empty()),
            Some(MenuKeyCommand::SelectEdge(true))
        );
        assert_eq!(
            classify_menu_key(keys::KP_End, ModifierType::empty()),
            Some(MenuKeyCommand::SelectEdge(false))
        );
        assert_eq!(
            classify_menu_key(keys::Escape, ModifierType::empty()),
            Some(MenuKeyCommand::Dismiss)
        );
        assert_eq!(
            classify_menu_key(keys::KP_Space, ModifierType::empty()),
            Some(MenuKeyCommand::Activate)
        );
    }

    fn assert_shared_choice_rows_and_layout(state: &Rc<RefCell<DaemonState>>) {
        let s = state.borrow();
        assert_eq!(s.rows.len(), 4);
        let pad = s.frame.style_context().padding(gtk::StateFlags::NORMAL);
        assert!(
            pad.left >= 12 && pad.right >= 12,
            "frame needs >=12px horizontal padding for focus::side_mark, got L={} R={}",
            pad.left,
            pad.right
        );

        for row in &s.rows {
            let style = row.button.style_context();
            assert!(style.has_class("ku-choice") && style.has_class("ku-pointer"));
            assert!(style.has_class("ku-compact"));
            assert!(style.has_class("ku-side-mark"));
            assert_eq!(style.has_class("ku-destructive"), row.danger);
            assert_eq!(style.has_class("kanso-wmenu-item-danger"), row.danger);
            assert!(!row.button.can_focus());
            assert!(row.label.style_context().has_class("kanso-body"));

            let (_, nat_h) = row.button.preferred_height();
            assert!(
                nat_h >= 30,
                "compact menu row {} height {} < 30px",
                row.label.text(),
                nat_h
            );
            let a11y = row
                .button
                .accessible()
                .and_then(|a| a.accessible_name())
                .map(|g| g.to_string());
            assert_eq!(a11y.as_deref(), Some(row.label.text().as_str()));
        }
    }

    fn assert_keyboard_nav_hover_a11y_and_dismiss(state: &Rc<RefCell<DaemonState>>) {
        // Maximized target updates Maximize -> Restore label & accessible name.
        show_for_target(state, sample_target(TILED_EDGES_ALL, false, true));
        {
            let s = state.borrow();
            assert!(s.visible);
            assert_eq!(s.rows[0].label.text(), "Restore");
            assert_eq!(
                s.rows[0]
                    .button
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Restore")
            );
        }

        // Non-resizable target disables Maximize (0) and Comfort Size (1).
        show_for_target(state, sample_target(0, false, false));
        {
            let s = state.borrow();
            assert_eq!(s.rows[0].label.text(), "Maximize");
            assert_eq!(
                s.rows[0]
                    .button
                    .accessible()
                    .and_then(|a| a.accessible_name())
                    .as_deref(),
                Some("Maximize")
            );
            assert!(!s.rows[0].button.is_sensitive());
            assert!(!s.rows[1].button.is_sensitive());
            assert!(s.rows[2].button.is_sensitive());
            assert!(s.rows[3].button.is_sensitive());
        }

        // Down skips disabled rows 0 and 1, landing directly on Minimize (2).
        assert_eq!(
            dispatch_key_press(state, keys::Down, ModifierType::empty()),
            glib::Propagation::Stop
        );
        {
            let s = state.borrow();
            assert_eq!(s.selected_idx, Some(2));
            assert!(s.rows[2].button.style_context().has_class("kb-selected"));
            assert!(s.rows[2]
                .button
                .style_context()
                .has_class("ku-side-mark-active"));
            assert!(!s.rows[0]
                .button
                .style_context()
                .has_class("ku-side-mark-active"));
            assert!(!s.rows[3]
                .button
                .style_context()
                .has_class("ku-side-mark-active"));
        }

        // Tab advances to Close (3) keeping destructive styling and activating side_mark.
        assert_eq!(
            dispatch_key_press(state, keys::Tab, ModifierType::empty()),
            glib::Propagation::Stop
        );
        {
            let s = state.borrow();
            assert_eq!(s.selected_idx, Some(3));
            let close_ctx = s.rows[3].button.style_context();
            assert!(close_ctx.has_class("ku-destructive"));
            assert!(close_ctx.has_class("kanso-wmenu-item-danger"));
            assert!(close_ctx.has_class("kb-selected"));
            assert!(close_ctx.has_class("ku-side-mark-active"));
            assert!(!s.rows[2]
                .button
                .style_context()
                .has_class("ku-side-mark-active"));
        }

        // Shift+Tab moves backward to Minimize (2).
        assert_eq!(
            dispatch_key_press(state, keys::Tab, ModifierType::SHIFT_MASK),
            glib::Propagation::Stop
        );
        assert_eq!(state.borrow().selected_idx, Some(2));

        // Pointer entering a row clears keyboard selection and side_mark.
        let target_btn = state.borrow().rows[2].button.clone();
        let enter_ev = gtk::gdk::Event::new(gtk::gdk::EventType::EnterNotify);
        let _ = target_btn.emit_by_name::<bool>("enter-notify-event", &[&enter_ev]);
        {
            let s = state.borrow();
            assert_eq!(s.selected_idx, None);
            for row in &s.rows {
                assert!(!row.button.style_context().has_class("kb-selected"));
                assert!(!row.button.style_context().has_class("ku-side-mark-active"));
            }
        }

        // KP_End selects Close (3), then Escape dismisses and clears selection.
        assert_eq!(
            dispatch_key_press(state, keys::KP_End, ModifierType::empty()),
            glib::Propagation::Stop
        );
        assert_eq!(state.borrow().selected_idx, Some(3));
        assert_eq!(
            dispatch_key_press(state, keys::Escape, ModifierType::empty()),
            glib::Propagation::Stop
        );
        {
            let s = state.borrow();
            assert!(!s.visible);
            assert_eq!(s.selected_idx, None);
            assert!(!s.rows[3]
                .button
                .style_context()
                .has_class("ku-side-mark-active"));
        }

        // Focus-out dismisses the menu when visible.
        show_for_target(state, sample_target(0, false, true));
        assert!(state.borrow().visible);
        let win = state.borrow().window.clone();
        let focus_ev = gtk::gdk::Event::new(gtk::gdk::EventType::FocusChange);
        let _ = win.emit_by_name::<bool>("focus-out-event", &[&focus_ev]);
        assert!(!state.borrow().visible);
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn menu_uses_flat_choices_with_one_window_keyboard_handler() {
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let state = build_daemon_state(KansoWindowMenuPaths::resolve());
        assert_shared_choice_rows_and_layout(&state);
        assert_keyboard_nav_hover_a11y_and_dismiss(&state);
        cleanup_state(&state);
    }
}

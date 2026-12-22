use crate::glint::{self, GlintOptions};
use crate::pages::{
    appearance, bluetooth, displays, fonts, input, language, launcher, notifications,
    scroll_to_widget, sound, storage, taskbar, time, updates, utility, workspaces, BuiltPage,
    KansoClamp, MAIN_WINDOW_TITLE, MAX_PAGE_CONTENT_WIDTH, PAGE_HORIZONTAL_MARGIN,
};
use crate::style;
use gtk::gdk::{self, ModifierType};
use gtk::gio::{ApplicationFlags, ApplicationHoldGuard};
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, Box as GtkBox, CssProvider, ListBox, ListBoxRow, Orientation,
    PolicyType, ScrolledWindow, Stack, StackTransitionType,
};
use kanso_settings_core::acrylic::{
    compute_centered_full_height_geometry, present_and_position_process_view, present_process_view,
    query_focused_output_workarea_and_insets, refocus_process_view_if_active,
    InitialWindowGeometry, OutputWorkarea,
};
use kanso_settings_core::instance::{
    acquire_or_notify, parse_page_target, serve_single_connection, ActivateRequest,
    ActivateResponse, InstanceAcquisition, InstanceAction,
};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::tools::UTILITY_CATEGORIES;
use kanso_settings_core::updates::{parse_mirrorlist_snapshot_date, parse_os_pretty_name};
use kanso_ui as ui;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct LaunchOptions {
    /// When true, closing the window hides it in memory for instant re-opening.
    pub daemon_mode: bool,
    /// A hidden resident daemon starts without a request.
    pub initial: Option<ActivateRequest>,
}

struct MainWindowHandle {
    paths: KansoPaths,
    css_provider: Rc<CssProvider>,
    window: ApplicationWindow,
    nav_scroll: ScrolledWindow,
    nav_list: ListBox,
    stack: Stack,
    page_rows: HashMap<String, ListBoxRow>,
    pages: Rc<RefCell<HashMap<String, BuiltPage>>>,
    dirty_pages: Rc<RefCell<HashSet<String>>>,
    active_page: Rc<RefCell<String>>,
    visible: Rc<Cell<bool>>,
    suppress_row_select: Rc<Cell<bool>>,
    nav_generation: Rc<Cell<u64>>,
    visible_shared: Arc<AtomicBool>,
    active_page_shared: Arc<Mutex<String>>,
}

impl MainWindowHandle {
    fn bump_nav_generation(&self) -> u64 {
        let next = self.nav_generation.get().wrapping_add(1);
        self.nav_generation.set(next);
        next
    }
    fn resolve_page_target(&self, page: &str) -> (String, Option<String>) {
        let (canonical, anchor) = parse_page_target(page);
        if self.page_rows.contains_key(&canonical) {
            (canonical, anchor)
        } else {
            ("appearance".to_string(), None)
        }
    }

    fn resolve_page_id(&self, page: &str) -> String {
        self.resolve_page_target(page).0
    }

    fn ensure_page_built(&self, page_id: &str) -> bool {
        if self.pages.borrow().contains_key(page_id) {
            return true;
        }
        let Some(built) = build_page_by_id(page_id, &self.paths, &self.css_provider) else {
            return false;
        };
        built.root.show_all();
        self.stack.add_named(&built.root, page_id);
        self.pages.borrow_mut().insert(page_id.to_string(), built);
        true
    }

    fn refresh_if_dirty(&self, page_id: &str) {
        if self.dirty_pages.borrow_mut().remove(page_id) {
            let reload_fn = self
                .pages
                .borrow()
                .get(page_id)
                .and_then(|p| p.reload.clone());
            if let Some(f) = reload_fn {
                f();
            }
        }
    }

    fn reset_undo_for_page(&self, page_id: &str) {
        let undo = self
            .pages
            .borrow()
            .get(page_id)
            .and_then(|p| p.undo.clone());
        if let Some(u) = undo {
            u.reset();
        }
    }

    fn flush_all_pages(&self) {
        let undos: Vec<_> = self
            .pages
            .borrow()
            .values()
            .filter_map(|p| p.undo.clone())
            .collect();
        for u in undos {
            u.reset();
        }
    }

    fn mark_all_built_pages_dirty(&self) {
        let keys: Vec<String> = self.pages.borrow().keys().cloned().collect();
        let mut dirty = self.dirty_pages.borrow_mut();
        for k in keys {
            dirty.insert(k);
        }
    }

    fn select_page(&self, page: &str, reset_scroll: bool) {
        let target = self.resolve_page_id(page);
        if !self.ensure_page_built(&target) {
            return;
        }

        let prev_id = self.active_page.borrow().clone();
        if prev_id != target {
            self.bump_nav_generation();
            glint::cancel_all();
            self.reset_undo_for_page(&prev_id);
            if self.dirty_pages.borrow().contains(&target) {
                self.refresh_if_dirty(&target);
            } else {
                self.reset_undo_for_page(&target);
            }
            *self.active_page.borrow_mut() = target.clone();
            if let Ok(mut shared) = self.active_page_shared.lock() {
                *shared = target.clone();
            }
        } else {
            self.refresh_if_dirty(&target);
        }

        if reset_scroll {
            if let Some(page) = self.pages.borrow().get(&target) {
                page.scroller.vadjustment().set_value(0.0);
            }
        }

        if let Some(row) = self.page_rows.get(&target) {
            self.suppress_row_select.set(true);
            self.nav_list.select_row(Some(row));
            self.suppress_row_select.set(false);
            ensure_widget_visible(&self.nav_scroll, row);
        }
        self.stack.set_visible_child_name(&target);
    }

    fn show_and_present(&self, request: ActivateRequest) {
        // Refresh @kanso_* tokens in case Dark/Light mode or accent changed while hidden.
        style::reload_provider(&self.css_provider, &self.paths);

        let was_visible = self.visible.get();
        let (target, anchor_id) = match request.page.as_deref() {
            Some(p) => self.resolve_page_target(p),
            None if !was_visible => ("appearance".to_string(), None),
            None => (self.active_page.borrow().clone(), None),
        };

        self.select_page(&target, false);

        let anchor_focus = anchor_id.as_deref().and_then(|aid| {
            self.pages.borrow().get(&target).and_then(|p| {
                p.anchors
                    .get(aid)
                    .map(|widget| (p.scroller.clone(), widget.clone()))
            })
        });

        // Reset scroll to the top when reopening from hidden state without a valid anchor.
        if !was_visible && anchor_focus.is_none() {
            if let Some(page) = self.pages.borrow().get(&target) {
                page.scroller.vadjustment().set_value(0.0);
            }
        }

        let nav_gen = self.bump_nav_generation();
        glint::cancel_all();

        if !was_visible {
            let target_geom = resolve_initial_window_geometry(&self.paths, &self.window);
            self.window.unmaximize();
            self.window.unfullscreen();
            self.window
                .set_default_size(target_geom.client_width, target_geom.client_height);
            self.window
                .resize(target_geom.client_width, target_geom.client_height);

            self.visible.set(true);
            self.visible_shared.store(true, Ordering::SeqCst);
            self.window.show();
            if let Some(row) = self.nav_list.selected_row() {
                row.grab_focus();
                ensure_widget_visible(&self.nav_scroll, &row);
            }
            self.window.present();
            let visible_check = self.visible.clone();
            let pid = std::process::id();
            glib::timeout_add_local_once(Duration::from_millis(40), move || {
                if !visible_check.get() {
                    return;
                }
                let applied =
                    present_and_position_process_view(pid, MAIN_WINDOW_TITLE, Some(target_geom))
                        .unwrap_or(false);
                if !applied {
                    let visible_retry = visible_check.clone();
                    glib::timeout_add_local_once(Duration::from_millis(90), move || {
                        if visible_retry.get() {
                            let _ = present_and_position_process_view(
                                pid,
                                MAIN_WINDOW_TITLE,
                                Some(target_geom),
                            );
                        }
                    });
                }
            });
        } else {
            self.window.deiconify();
            self.window.present();
            let _ = present_process_view(std::process::id(), MAIN_WINDOW_TITLE);
        }

        if let Some((scroller, target_widget)) = anchor_focus {
            if let Some(details) = target_widget.downcast_ref::<gtk::Expander>() {
                details.set_expanded(true);
            }
            let _ = scroll_to_widget(&scroller, &target_widget);
            if target == "sound" {
                // Initial device and stream snapshots change the height above
                // the anchor. Follow allocations only during the opening glint.
                let nav = self.nav_generation.clone();
                let scroll = scroller.downgrade();
                let id = target_widget.connect_size_allocate(move |widget, _| {
                    if nav.get() == nav_gen {
                        if let Some(scroll) = scroll.upgrade() {
                            scroll_to_widget(&scroll, widget);
                        }
                    }
                });
                let widget = target_widget.clone();
                glib::timeout_add_local_once(Duration::from_millis(450), move || {
                    widget.disconnect(id)
                });
            }

            // Re-apply scroll once GTK finishes mapping/allocating lazily-built pages;
            // generation-guarded so subsequent navigation or window hide never gets overwritten.
            let sw_retry = scroller.clone();
            let w_retry = target_widget.clone();
            let gen_check = self.nav_generation.clone();
            let vis_check = self.visible.clone();
            let settle_ms = if was_visible { 40 } else { 65 };
            glib::timeout_add_local_once(Duration::from_millis(settle_ms), move || {
                if gen_check.get() != nav_gen || !vis_check.get() {
                    return;
                }
                if !scroll_to_widget(&sw_retry, &w_retry) {
                    let sw_final = sw_retry.clone();
                    let w_final = w_retry.clone();
                    let gen_final = gen_check.clone();
                    let vis_final = vis_check.clone();
                    glib::timeout_add_local_once(Duration::from_millis(75), move || {
                        if gen_final.get() == nav_gen && vis_final.get() {
                            let _ = scroll_to_widget(&sw_final, &w_final);
                        }
                    });
                }
            });

            if let Some(image) = request.wallpaper {
                // The strip reveals and highlights the decoded thumbnail itself.
                if let Some(group) = target_widget.action_group("wallpaper") {
                    group.activate_action("set", Some(&image.to_variant()));
                }
            } else {
                glint::trigger_with_options(
                    &target_widget,
                    GlintOptions::default().with_delay_ms(if was_visible { 110 } else { 220 }),
                );
            }
        }
    }

    fn hide_window(&self) {
        self.bump_nav_generation();
        glint::cancel_all();
        self.flush_all_pages();
        self.mark_all_built_pages_dirty();
        self.visible.set(false);
        self.visible_shared.store(false, Ordering::SeqCst);
        self.window.hide();
    }

    fn reload_live(&self) {
        style::reload_provider(&self.css_provider, &self.paths);
        self.mark_all_built_pages_dirty();
        if self.visible.get() {
            let cur = self.active_page.borrow().clone();
            self.refresh_if_dirty(&cur);
        }
    }
}

struct UiActivationState {
    app: Application,
    hold_guard: Rc<RefCell<Option<ApplicationHoldGuard>>>,
    active_window: Rc<RefCell<Option<Rc<MainWindowHandle>>>>,
    pending: Rc<RefCell<Option<ActivateRequest>>>,
    shutting_down: Arc<AtomicBool>,
}

thread_local! {
    static ACTIVE_UI_STATE: RefCell<Option<UiActivationState>> = const { RefCell::new(None) };
}

/// Navigates the active Kanso Settings window to `<page>` or `<page>#<anchor>` with optional glint.
pub fn navigate_to_page(target: &str) {
    ACTIVE_UI_STATE.with(|slot| {
        if let Some(state) = slot.borrow().as_ref() {
            if let Some(handle) = state.active_window.borrow().as_ref() {
                handle.show_and_present(ActivateRequest::show(Some(target.to_string())));
            }
        }
    });
}

/// Marks a cached page as needing a fresh config reload the next time it is opened.
pub fn mark_page_dirty(page_id: &str) {
    let page_id = page_id.to_string();
    ACTIVE_UI_STATE.with(|slot| {
        if let Some(state) = slot.borrow().as_ref() {
            if let Some(handle) = state.active_window.borrow().as_ref() {
                if handle.pages.borrow().contains_key(&page_id) {
                    handle.dirty_pages.borrow_mut().insert(page_id);
                }
            }
        }
    });
}

pub fn launch_gui(paths: KansoPaths, opts: LaunchOptions) -> ExitCode {
    kanso_ui::file_picker::enable_portal();
    let existing_req = opts.initial.clone().unwrap_or_else(ActivateRequest::status);
    let mut guard = match acquire_or_notify(&paths, existing_req) {
        Ok(InstanceAcquisition::Primary(guard)) => Some(guard),
        Ok(InstanceAcquisition::ActivatedExisting) => return ExitCode::SUCCESS,
        Ok(InstanceAcquisition::AlreadyRunningUnresponsive { existing_pid }) => {
            if opts.initial.is_some() {
                if let Some(pid) = existing_pid {
                    if present_process_view(pid, MAIN_WINDOW_TITLE).unwrap_or(false) {
                        return ExitCode::SUCCESS;
                    }
                    eprintln!(
                        "kanso-settings is already running (pid {pid}) and did not respond to activation"
                    );
                } else {
                    eprintln!(
                        "kanso-settings is already running and did not respond to activation"
                    );
                }
            }
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("kanso-settings: single-instance lock unavailable ({err}); continuing");
            None
        }
    };

    let app = Application::new(Some("org.kansoos.Settings"), ApplicationFlags::NON_UNIQUE);
    let hold_guard: Rc<RefCell<Option<ApplicationHoldGuard>>> = Rc::new(RefCell::new(None));
    let active_window: Rc<RefCell<Option<Rc<MainWindowHandle>>>> = Rc::new(RefCell::new(None));
    let pending = Rc::new(RefCell::new(opts.initial));
    let shutting_down = Arc::new(AtomicBool::new(false));
    let visible_shared = Arc::new(AtomicBool::new(false));
    let active_page_shared = Arc::new(Mutex::new("appearance".to_string()));

    ACTIVE_UI_STATE.with(|slot| {
        *slot.borrow_mut() = Some(UiActivationState {
            app: app.clone(),
            hold_guard: Rc::clone(&hold_guard),
            active_window: Rc::clone(&active_window),
            pending: Rc::clone(&pending),
            shutting_down: Arc::clone(&shutting_down),
        });
    });

    if let Some(listener) = guard.as_mut().and_then(|g| g.take_listener()) {
        let shutting_down_thread = Arc::clone(&shutting_down);
        let visible_thread = Arc::clone(&visible_shared);
        let active_page_thread = Arc::clone(&active_page_shared);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if shutting_down_thread.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                let shutting_down_req = Arc::clone(&shutting_down_thread);
                let visible_req = Arc::clone(&visible_thread);
                let active_page_req = Arc::clone(&active_page_thread);
                let mut should_exit_loop = false;
                let _ = serve_single_connection(stream, |req| {
                    if shutting_down_req.load(Ordering::SeqCst) {
                        return ActivateResponse::err("kanso-settings is shutting down");
                    }
                    match req.action {
                        InstanceAction::Status => {
                            let vis = visible_req.load(Ordering::SeqCst);
                            let page = active_page_req.lock().ok().map(|s| s.clone());
                            ActivateResponse::ok_status(vis, page)
                        }
                        InstanceAction::Reload => {
                            // Fire-and-forget on the GTK main loop so invoking `kanso-settings reload`
                            // from external tools (or kanso-theme-toggle) can never deadlock.
                            glib::MainContext::default().invoke(|| {
                                ACTIVE_UI_STATE.with(|slot| {
                                    if let Some(state) = slot.borrow().as_ref() {
                                        if let Some(handle) = state.active_window.borrow().as_ref()
                                        {
                                            handle.reload_live();
                                        }
                                    }
                                });
                            });
                            ActivateResponse::ok()
                        }
                        InstanceAction::Quit => {
                            should_exit_loop = true;
                            shutting_down_req.store(true, Ordering::SeqCst);
                            glib::MainContext::default().invoke(|| {
                                ACTIVE_UI_STATE.with(|slot| {
                                    if let Some(state) = slot.borrow().as_ref() {
                                        let handle = state.active_window.borrow().clone();
                                        if let Some(handle) = handle {
                                            handle.flush_all_pages();
                                            handle.window.hide();
                                            handle.window.close();
                                        }
                                        state.hold_guard.borrow_mut().take();
                                        state.app.quit();
                                    }
                                });
                            });
                            ActivateResponse::ok()
                        }
                        InstanceAction::Hide => {
                            let (reply_tx, reply_rx) = mpsc::channel();
                            glib::MainContext::default().invoke(move || {
                                let resp = ACTIVE_UI_STATE.with(|slot| {
                                    let borrow = slot.borrow();
                                    let Some(state) = borrow.as_ref() else {
                                        return ActivateResponse::err(
                                            "kanso-settings UI loop closed",
                                        );
                                    };
                                    if let Some(handle) = state.active_window.borrow().as_ref() {
                                        handle.hide_window();
                                    } else {
                                        state.pending.borrow_mut().take();
                                    }
                                    ActivateResponse::ok_status(false, None)
                                });
                                let _ = reply_tx.send(resp);
                            });
                            reply_rx
                                .recv_timeout(Duration::from_secs(2))
                                .unwrap_or_else(|_| {
                                    ActivateResponse::err("timed out hiding window")
                                })
                        }
                        InstanceAction::Show => {
                            let (reply_tx, reply_rx) = mpsc::channel();
                            glib::MainContext::default().invoke(move || {
                                let resp = ACTIVE_UI_STATE.with(|slot| {
                                    let borrow = slot.borrow();
                                    let Some(state) = borrow.as_ref() else {
                                        return ActivateResponse::err(
                                            "kanso-settings UI loop closed",
                                        );
                                    };
                                    if state.shutting_down.load(Ordering::SeqCst) {
                                        return ActivateResponse::err(
                                            "kanso-settings is shutting down",
                                        );
                                    }
                                    let handle = state.active_window.borrow().clone();
                                    if let Some(handle) = handle {
                                        handle.show_and_present(req);
                                        let cur = handle.active_page.borrow().clone();
                                        ActivateResponse::ok_status(true, Some(cur))
                                    } else {
                                        *state.pending.borrow_mut() = Some(req);
                                        ActivateResponse::ok()
                                    }
                                });
                                let _ = reply_tx.send(resp);
                            });
                            reply_rx
                                .recv_timeout(Duration::from_secs(2))
                                .unwrap_or_else(|_| {
                                    ActivateResponse::err("timed out activating existing window")
                                })
                        }
                    }
                });
                if should_exit_loop {
                    break;
                }
            }
        });
    }

    {
        let active_window = Rc::clone(&active_window);
        let hold_guard = Rc::clone(&hold_guard);
        let pending = Rc::clone(&pending);
        let shutting_down = Arc::clone(&shutting_down);
        let visible_shared = Arc::clone(&visible_shared);
        let active_page_shared = Arc::clone(&active_page_shared);
        let daemon_mode = opts.daemon_mode;
        app.connect_activate(move |app| {
            if let Some(existing) = active_window.borrow().as_ref() {
                let request = pending
                    .borrow_mut()
                    .take()
                    .unwrap_or_else(|| ActivateRequest::show(None));
                existing.show_and_present(request);
                return;
            }

            if daemon_mode && hold_guard.borrow().is_none() {
                *hold_guard.borrow_mut() = Some(app.hold());
            }

            let handle = Rc::new(build_main_window(
                app,
                paths.clone(),
                Arc::clone(&visible_shared),
                Arc::clone(&active_page_shared),
            ));

            {
                let handle_close = Rc::clone(&handle);
                let active_window_destroy = Rc::clone(&active_window);
                let shutting_down_destroy = Arc::clone(&shutting_down);
                handle.window.connect_delete_event(move |_, _| {
                    if daemon_mode && !shutting_down_destroy.load(Ordering::SeqCst) {
                        handle_close.hide_window();
                        glib::Propagation::Stop
                    } else {
                        handle_close.flush_all_pages();
                        glib::Propagation::Proceed
                    }
                });

                let shutting_down_d = Arc::clone(&shutting_down);
                handle.window.connect_destroy(move |_| {
                    shutting_down_d.store(true, Ordering::SeqCst);
                    *active_window_destroy.borrow_mut() = None;
                });
            }

            let initial = pending.borrow_mut().take();

            *active_window.borrow_mut() = Some(Rc::clone(&handle));

            if let Some(request) = initial {
                handle.show_and_present(request);
            } else {
                // Hidden resident daemon: pre-build ONLY the lightweight default "appearance"
                // page on idle so the very first click on Settings opens in <10 ms while heavy
                // pages (fonts, updates, utility probes) remain unbuilt until visited.
                let handle_idle = Rc::clone(&handle);
                glib::idle_add_local_once(move || {
                    if !handle_idle.visible.get() {
                        handle_idle.ensure_page_built("appearance");
                        handle_idle.select_page("appearance", true);
                    }
                });
            }
        });
    }

    {
        let shutting_down = Arc::clone(&shutting_down);
        let active_window = Rc::clone(&active_window);
        app.connect_shutdown(move |_| {
            shutting_down.store(true, Ordering::SeqCst);
            if let Some(handle) = active_window.borrow().as_ref() {
                handle.flush_all_pages();
            }
        });
    }

    // Pass only argv[0] to GTK so our clap CLI flags (--page, --home, daemon) aren't rejected by Gio.
    let status = app.run_with_args::<&str>(&["kanso-settings"]);
    shutting_down.store(true, Ordering::SeqCst);
    hold_guard.borrow_mut().take();
    ACTIVE_UI_STATE.with(|slot| {
        slot.borrow_mut().take();
    });
    drop(guard);
    if status.value() == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn build_page_by_id(
    page_id: &str,
    paths: &KansoPaths,
    css_provider: &Rc<CssProvider>,
) -> Option<BuiltPage> {
    match page_id {
        "appearance" => Some(appearance::build_appearance_page(
            paths.clone(),
            css_provider.clone(),
        )),
        "fonts" => Some(fonts::build_fonts_page(paths.clone())),
        "taskbar" => Some(taskbar::build_taskbar_page(paths.clone())),
        "launcher" => Some(launcher::build_launcher_page(paths)),
        "workspaces" => Some(workspaces::build_workspaces_page(paths.clone())),
        "notifications" => Some(notifications::build_notifications_page(paths.clone())),
        "displays" => Some(displays::build_displays_page(paths.clone())),
        "input" => Some(input::build_input_page(paths.clone())),
        "bluetooth" => Some(bluetooth::build_bluetooth_page()),
        "sound" => Some(sound::build_sound_page(paths.clone())),
        "storage" => Some(storage::build_storage_page(paths.clone())),
        "language" => Some(language::build_language_page(paths.clone())),
        "time" => Some(time::build_time_page(paths.clone())),
        "updates" => Some(updates::build_updates_page(paths.clone())),
        other => UTILITY_CATEGORIES
            .iter()
            .find(|cat| cat.id == other)
            .map(utility::build_utility_page),
    }
}

const NAV_PANE_WIDTH: i32 = 256;
const DEFAULT_WINDOW_WIDTH: i32 =
    NAV_PANE_WIDTH + MAX_PAGE_CONTENT_WIDTH + 2 * PAGE_HORIZONTAL_MARGIN;
const FALLBACK_WINDOW_HEIGHT: i32 = 720;
const MIN_WINDOW_WIDTH: i32 = 820;
const MIN_WINDOW_HEIGHT: i32 = 560;

fn fallback_gdk_workarea(window: &ApplicationWindow) -> Option<OutputWorkarea> {
    let display = gdk::Display::default()?;
    let monitor = window
        .window()
        .and_then(|gdk_win| display.monitor_at_window(&gdk_win))
        .or_else(|| display.primary_monitor())
        .or_else(|| display.monitor(0))?;
    let wa = monitor.workarea();
    if wa.width() > 0 && wa.height() > 0 {
        Some(OutputWorkarea {
            output_id: None,
            x: wa.x(),
            y: wa.y(),
            width: wa.width(),
            height: wa.height(),
        })
    } else {
        None
    }
}

fn resolve_initial_window_geometry(
    paths: &KansoPaths,
    window: &ApplicationWindow,
) -> InitialWindowGeometry {
    let (ipc_workarea, insets) = query_focused_output_workarea_and_insets(paths);
    let workarea = ipc_workarea
        .or_else(|| fallback_gdk_workarea(window))
        .unwrap_or(OutputWorkarea {
            output_id: None,
            x: 0,
            y: 0,
            width: DEFAULT_WINDOW_WIDTH,
            height: FALLBACK_WINDOW_HEIGHT + insets.title_height + insets.border_size * 2,
        });
    compute_centered_full_height_geometry(
        workarea,
        insets,
        DEFAULT_WINDOW_WIDTH,
        MIN_WINDOW_WIDTH,
        MIN_WINDOW_HEIGHT,
    )
}

fn build_main_window(
    app: &Application,
    paths: KansoPaths,
    visible_shared: Arc<AtomicBool>,
    active_page_shared: Arc<Mutex<String>>,
) -> MainWindowHandle {
    let css_provider = Rc::new(style::create_provider(&paths));

    let window = ApplicationWindow::new(app);
    window.set_title(MAIN_WINDOW_TITLE);
    ui::foundation::bind_window(&window);
    window.set_default_size(DEFAULT_WINDOW_WIDTH, FALLBACK_WINDOW_HEIGHT);
    window.set_size_request(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
    window.set_icon_name(Some("preferences-desktop-tweaks"));
    window.style_context().add_class("kanso-settings-window");

    // Root two-pane layout: left category list + right main settings space, wrapped in a
    // top-level KansoClamp(DEFAULT_WINDOW_WIDTH) so when maximized or widened the sidebar and
    // content pane stay centered side-by-side instead of drifting apart to screen edges.
    let root = GtkBox::new(Orientation::Horizontal, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.style_context().add_class("kanso-main-shell");

    // ── Left Navigation Pane ────────────────────────────────────────────────
    let nav_pane = ui::sidebar(NAV_PANE_WIDTH);
    nav_pane.set_hexpand(false);
    nav_pane.set_vexpand(true);
    let brand = ui::styled(ui::row(), "ku-brand");
    let icon = ui::styled(ui::icon("preferences-system-symbolic"), "settings-symbol");
    icon.set_pixel_size(28);
    brand.add(&icon);
    let brand_box = ui::column(2);
    let brand_title = ui::label(MAIN_WINDOW_TITLE, "kanso-subtitle");
    brand_title.set_line_wrap(true);
    brand_title.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);

    let os_name = fs::read_to_string(paths.os_release())
        .ok()
        .and_then(|s| parse_os_pretty_name(&s))
        .unwrap_or_else(|| "Kanso OS".to_string());
    let snap = fs::read_to_string(paths.kanso_mirrorlist())
        .ok()
        .and_then(|s| parse_mirrorlist_snapshot_date(&s));
    let sub_text = match snap {
        Some(d) => format!("{os_name} • {d}"),
        None => os_name.clone(),
    };
    let brand_sub = ui::label(&os_name, "kanso-caption ku-muted");
    brand_sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    brand_sub.set_max_width_chars(16);
    brand_sub.set_tooltip_text(Some(&sub_text));
    brand_box.add(&brand_title);
    brand_box.add(&brand_sub);
    brand.pack_start(&brand_box, true, true, 0);
    nav_pane.add(&brand);

    let nav_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    nav_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    nav_scroll.set_overlay_scrolling(false);
    nav_scroll.set_vexpand(true);
    ui::attach_scrollbars(&nav_scroll);

    let nav_list = ui::choice_list();
    nav_scroll.add(&nav_list);
    nav_pane.pack_start(&nav_scroll, true, true, 0);

    // ── Right Main Content Space (Lazy GtkStack) ────────────────────────────
    let stack = Stack::new();
    stack.set_homogeneous(false);
    stack.set_vhomogeneous(false);
    stack.set_hhomogeneous(false);
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(140);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let mut page_rows: HashMap<String, ListBoxRow> = HashMap::new();
    let mut row_to_page: HashMap<i32, String> = HashMap::new();

    let mut groups = Vec::new();
    let mut add = |id: &str, text: &str, symbol: &str| {
        let row = ui::category::row(symbol, text);
        nav_list.add(&row);
        row_to_page.insert(row.index(), id.to_owned());
        page_rows.insert(id.to_owned(), row);
    };
    groups.push((nav_list.children().len() as i32, "Personalization"));
    add(
        "appearance",
        "Appearance",
        "preferences-desktop-appearance-symbolic",
    );
    add("fonts", "Fonts", "preferences-desktop-font-symbolic");
    add(
        "taskbar",
        "Taskbar",
        "preferences-desktop-multitasking-symbolic",
    );
    add("launcher", "Launcher Search", "system-search-symbolic");
    add("workspaces", "Workspaces", "view-grid-symbolic");
    add(
        "notifications",
        "Notifications",
        "preferences-system-notifications-symbolic",
    );
    groups.push((nav_list.children().len() as i32, "Hardware & desktop"));
    add("displays", "Displays", "video-display-symbolic");
    add("input", "Input", "input-mouse-symbolic");
    add("sound", "Sound", "audio-volume-high-symbolic");
    add("bluetooth", "Bluetooth", "bluetooth-active-symbolic");
    add("storage", "Storage & Drives", "drive-harddisk-usb-symbolic");
    groups.push((nav_list.children().len() as i32, "Tools"));
    for cat in UTILITY_CATEGORIES {
        add(cat.id, cat.title, cat.icon_name);
    }
    groups.push((nav_list.children().len() as i32, "System"));
    add(
        "language",
        "Language & Region",
        "preferences-desktop-locale-symbolic",
    );
    add("time", "Time & Date", "preferences-system-time-symbolic");
    add(
        "updates",
        "System Updates",
        "software-update-available-symbolic",
    );
    ui::sidebar_headers(&nav_list, groups);

    let pages: Rc<RefCell<HashMap<String, BuiltPage>>> = Rc::new(RefCell::new(HashMap::new()));
    let dirty_pages: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
    let active_page = Rc::new(RefCell::new("appearance".to_string()));
    let visible = Rc::new(Cell::new(false));
    let suppress_row_select = Rc::new(Cell::new(false));
    let nav_generation = Rc::new(Cell::new(0u64));

    // Wire left category selection -> lazily build + refresh + switch right main content stack.
    {
        let paths = paths.clone();
        let css_provider = css_provider.clone();
        let stack = stack.clone();
        let pages = pages.clone();
        let dirty_pages = dirty_pages.clone();
        let active_page = active_page.clone();
        let suppress_row_select = suppress_row_select.clone();
        let nav_generation = nav_generation.clone();
        let active_page_shared = Arc::clone(&active_page_shared);
        nav_list.connect_row_selected(move |_, maybe_row| {
            if suppress_row_select.get() {
                return;
            }
            if let Some(row) = maybe_row {
                if let Some(page_id) = row_to_page.get(&row.index()) {
                    if !pages.borrow().contains_key(page_id) {
                        if let Some(built) = build_page_by_id(page_id, &paths, &css_provider) {
                            built.root.show_all();
                            stack.add_named(&built.root, page_id);
                            pages.borrow_mut().insert(page_id.clone(), built);
                        } else {
                            return;
                        }
                    }

                    let prev_id = active_page.borrow().clone();
                    if prev_id != *page_id {
                        nav_generation.set(nav_generation.get().wrapping_add(1));
                        glint::cancel_all();
                        let prev_undo = pages.borrow().get(&prev_id).and_then(|p| p.undo.clone());
                        if let Some(u) = prev_undo {
                            u.reset();
                        }
                        if dirty_pages.borrow_mut().remove(page_id) {
                            let reload = pages.borrow().get(page_id).and_then(|p| p.reload.clone());
                            if let Some(f) = reload {
                                f();
                            }
                        } else {
                            let next_undo =
                                pages.borrow().get(page_id).and_then(|p| p.undo.clone());
                            if let Some(u) = next_undo {
                                u.reset();
                            }
                        }
                        *active_page.borrow_mut() = page_id.clone();
                        if let Ok(mut shared) = active_page_shared.lock() {
                            *shared = page_id.clone();
                        }
                    } else if dirty_pages.borrow_mut().remove(page_id) {
                        let reload = pages.borrow().get(page_id).and_then(|p| p.reload.clone());
                        if let Some(f) = reload {
                            f();
                        }
                    }

                    stack.set_visible_child_name(page_id);
                }
            }
        });
    }

    // The page viewport detaches GTK's default focus scrolling to avoid
    // jumps after mouse clicks and popups. Reveal keyboard targets explicitly.
    {
        let pages = Rc::downgrade(&pages);
        let active_page = Rc::downgrade(&active_page);
        window.connect_set_focus(move |win, focused| {
            if !win.gets_focus_visible() {
                return;
            }
            let (Some(pages), Some(active), Some(widget)) =
                (pages.upgrade(), active_page.upgrade(), focused)
            else {
                return;
            };
            let pages = pages.borrow();
            if let Some(page) = pages.get(&*active.borrow()) {
                if widget.is_ancestor(&page.scroller) {
                    ensure_widget_visible(&page.scroller, widget);
                }
            };
        });
    }

    // Let GTK handle editing keys and popups. Enter or Right moves from
    // the sidebar into the open page, as does Tab. Escape returns to its selected row.
    {
        let stack = stack.downgrade();
        let nav = nav_list.downgrade();
        window.connect_key_press_event(move |win, event| {
            use gdk::keys::constants as key;
            let (Some(nav), Some(stack), Some(focused)) =
                (nav.upgrade(), stack.upgrade(), win.focused_widget())
            else {
                return glib::Propagation::Proceed;
            };
            if !(event.state() & gtk::accelerator_get_default_mod_mask()).is_empty()
                || gtk::grab_get_current().is_some()
                || focused.style_context().has_class("kanso-recording")
            {
                return glib::Propagation::Proceed;
            }
            let forward = if nav.direction() == gtk::TextDirection::Rtl {
                key::Left
            } else {
                key::Right
            };
            if focused.is_ancestor(&nav)
                && (event.keyval() == forward
                    || matches!(
                        event.keyval(),
                        key::Return | key::KP_Enter | key::Tab | key::KP_Tab
                    ))
            {
                if let Some(page) = stack.visible_child() {
                    page.child_focus(gtk::DirectionType::TabForward);
                }
                return glib::Propagation::Stop;
            }
            if event.keyval() == key::Escape
                && focused.is_ancestor(&stack)
                && !focused.is::<gtk::Entry>()
                && !focused.is::<gtk::TextView>()
            {
                if let Some(row) = nav.selected_row() {
                    row.grab_focus();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // Window-level keyboard handling:
    // 1. Page Up / Page Down ALWAYS scroll only the active page (never focused sliders).
    // 2. Ctrl+Z (Undo) and Ctrl+Shift+Z / Ctrl+Y (Redo) act strictly on the active page.
    {
        let pages = pages.clone();
        let active_page = active_page.clone();
        window.connect_key_press_event(move |win, event| {
            // Do not hijack keys while a custom shortcut recorder button is actively capturing.
            if let Some(focused) = win.focused_widget() {
                if focused.style_context().has_class("kanso-recording") {
                    return glib::Propagation::Proceed;
                }
            }

            let mask = ModifierType::CONTROL_MASK
                | ModifierType::SHIFT_MASK
                | ModifierType::MOD1_MASK
                | ModifierType::SUPER_MASK;
            let mods = event.state() & mask;
            let raw_key = event.keyval();

            // Page Up / Page Down -> always scroll the page, never a selected slider
            let is_page_up = raw_key == gdk::keys::constants::Page_Up
                || raw_key == gdk::keys::constants::KP_Page_Up;
            let is_page_down = raw_key == gdk::keys::constants::Page_Down
                || raw_key == gdk::keys::constants::KP_Page_Down;
            if (is_page_up || is_page_down)
                && !mods.contains(ModifierType::CONTROL_MASK)
                && !mods.contains(ModifierType::MOD1_MASK)
                && !mods.contains(ModifierType::SUPER_MASK)
            {
                let page_id = active_page.borrow().clone();
                let scroller = pages.borrow().get(&page_id).map(|p| p.scroller.clone());
                if let Some(scroller) = scroller {
                    let vadj = scroller.vadjustment();
                    let step = (vadj.page_size() * 0.85).max(120.0);
                    let max_val = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                    let next = if is_page_up {
                        (vadj.value() - step).clamp(vadj.lower(), max_val)
                    } else {
                        (vadj.value() + step).clamp(vadj.lower(), max_val)
                    };
                    vadj.set_value(next);
                }
                return glib::Propagation::Stop;
            }

            let Some(action) = classify_undo_shortcut(raw_key, event.hardware_keycode(), mods)
            else {
                return glib::Propagation::Proceed;
            };

            let page_id = active_page.borrow().clone();
            let handle = pages.borrow().get(&page_id).and_then(|p| p.undo.clone());
            let Some(handle) = handle else {
                return glib::Propagation::Proceed;
            };

            match action {
                UndoShortcut::Undo => {
                    handle.undo();
                }
                UndoShortcut::Redo => {
                    handle.redo();
                }
            }
            glib::Propagation::Stop
        });
    }

    // Self-heal Wayland keyboard focus if Wayfire temporarily drops wl_keyboard during a live
    // pixdecor/font reload or popover close while Kanso Settings is still the active window.
    {
        let visible_focus = visible.clone();
        window.connect_focus_out_event(move |win, _| {
            if !visible_focus.get() {
                return glib::Propagation::Proceed;
            }
            let win = win.clone();
            let visible_check = visible_focus.clone();
            let pid = std::process::id();
            glib::timeout_add_local_once(Duration::from_millis(60), move || {
                if visible_check.get()
                    && win.is_active()
                    && !win.has_toplevel_focus()
                    && gtk::grab_get_current().is_none()
                {
                    let _ = refocus_process_view_if_active(pid, MAIN_WINDOW_TITLE);
                }
            });
            glib::Propagation::Proceed
        });
    }

    // A wide brand or category at larger type sizes should wrap within the
    // sidebar instead of borrowing space from every page in the stack.
    let nav_clamp = KansoClamp::new(NAV_PANE_WIDTH);
    nav_clamp.set_hexpand(false);
    nav_clamp.add(&nav_pane);
    root.pack_start(&nav_clamp, false, false, 0);
    root.pack_start(&stack, true, true, 0);

    let root_clamp = KansoClamp::new(DEFAULT_WINDOW_WIDTH);
    root_clamp.set_vexpand(true);
    root_clamp.add(&root);
    {
        let root_ref = root.clone();
        let was_clamped = Cell::new(false);
        root_clamp.connect_size_allocate(move |_, alloc| {
            let clamped = alloc.width() > DEFAULT_WINDOW_WIDTH;
            if clamped != was_clamped.get() {
                was_clamped.set(clamped);
                let ctx = root_ref.style_context();
                if clamped {
                    ctx.add_class("kanso-main-shell-clamped");
                } else {
                    ctx.remove_class("kanso-main-shell-clamped");
                }
            }
        });
    }

    // Allow wheel scrolling in the empty left/right Acrylic gutters of a widened/maximized window
    // to scroll the active settings page seamlessly.
    window.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
    {
        let root_ref = root.clone();
        let pages = pages.clone();
        let active_page = active_page.clone();
        window.connect_scroll_event(move |_, event| {
            let (px, _) = event.position();
            let ra = root_ref.allocation();
            if px >= ra.x() as f64 && px < (ra.x() + ra.width()) as f64 {
                return glib::Propagation::Proceed;
            }
            let page_id = active_page.borrow().clone();
            let Some(scroller) = pages.borrow().get(&page_id).map(|p| p.scroller.clone()) else {
                return glib::Propagation::Proceed;
            };
            let vadj = scroller.vadjustment();
            let step = vadj.step_increment().max(48.0);
            let delta = match event.direction() {
                gdk::ScrollDirection::Up => -step,
                gdk::ScrollDirection::Down => step,
                gdk::ScrollDirection::Smooth => event.delta().1 * step,
                _ => return glib::Propagation::Proceed,
            };
            if delta.abs() <= f64::EPSILON {
                return glib::Propagation::Proceed;
            }
            let max_val = (vadj.upper() - vadj.page_size()).max(vadj.lower());
            vadj.set_value((vadj.value() + delta).clamp(vadj.lower(), max_val));
            glib::Propagation::Stop
        });
    }

    // Show child widgets inside `root_clamp` without mapping the toplevel window yet so hidden
    // daemon startup produces zero flash and zero taskbar entry until `show_and_present()`.
    let host = gtk::Overlay::new();
    host.add(&root_clamp);
    host.show_all();
    window.add(&host);

    MainWindowHandle {
        paths,
        css_provider,
        window,
        nav_scroll,
        nav_list,
        stack,
        page_rows,
        pages,
        dirty_pages,
        active_page,
        visible,
        suppress_row_select,
        nav_generation,
        visible_shared,
        active_page_shared,
    }
}

fn ensure_widget_visible(scroller: &ScrolledWindow, row: &impl IsA<gtk::Widget>) {
    let Some(scroll_child) = scroller.child() else {
        return;
    };
    let content = match scroll_child.clone().downcast::<gtk::Viewport>() {
        Ok(vp) => vp.child().unwrap_or(scroll_child),
        Err(_) => scroll_child,
    };
    let Some((_, y_i32)) = row.translate_coordinates(&content, 0, 0) else {
        return;
    };
    let adj = scroller.vadjustment();
    let page_size = adj.page_size();
    let upper = adj.upper();
    if page_size <= 1.0 || upper <= page_size {
        return;
    }
    let y = y_i32 as f64;
    // An expanded disclosure can be taller than the viewport. Only its
    // heading receives focus and should be revealed.
    let h = if row.is::<gtk::Expander>() {
        32.
    } else {
        (row.allocated_height() as f64).max(32.)
    };
    let cur = adj.value();
    let max_val = (upper - page_size).max(0.0);
    if y < cur {
        adj.set_value((y - 6.0).clamp(0.0, max_val));
    } else if y + h > cur + page_size {
        adj.set_value((y + h - page_size + 6.0).clamp(0.0, max_val));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UndoShortcut {
    Undo,
    Redo,
}

/// Classifies `Ctrl+Z` (Undo) and `Ctrl+Shift+Z` / `Ctrl+Y` (Redo), supporting both
/// keyval matching and evdev XKB hardware keycodes (`Z` = 52, `Y` = 29) so shortcuts work
/// consistently across CapsLock states and non-Latin keyboard layouts.
fn classify_undo_shortcut(
    raw_key: gdk::keys::Key,
    hardware_keycode: u16,
    mods: ModifierType,
) -> Option<UndoShortcut> {
    if !mods.contains(ModifierType::CONTROL_MASK)
        || mods.contains(ModifierType::MOD1_MASK)
        || mods.contains(ModifierType::SUPER_MASK)
    {
        return None;
    }

    let shift = mods.contains(ModifierType::SHIFT_MASK);
    let key = raw_key.to_lower();
    let is_ascii_letter = raw_key
        .to_unicode()
        .is_some_and(|c| c.is_ascii_alphabetic());
    let is_z = key == gdk::keys::constants::z
        || raw_key == gdk::keys::constants::Z
        || (!is_ascii_letter && hardware_keycode == 52);
    let is_y = key == gdk::keys::constants::y
        || raw_key == gdk::keys::constants::Y
        || (!is_ascii_letter && hardware_keycode == 29);

    if is_z && !shift {
        Some(UndoShortcut::Undo)
    } else if (is_z && shift) || (is_y && !shift) {
        Some(UndoShortcut::Redo)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_undo_and_redo_shortcuts_including_ctrl_shift_z_and_ctrl_y() {
        let ctrl = ModifierType::CONTROL_MASK;
        let ctrl_shift = ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK;

        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::z, 52, ctrl),
            Some(UndoShortcut::Undo)
        );
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::Z, 52, ctrl_shift),
            Some(UndoShortcut::Redo)
        );
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::z, 52, ctrl_shift),
            Some(UndoShortcut::Redo)
        );
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::y, 29, ctrl),
            Some(UndoShortcut::Redo)
        );
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::Y, 29, ctrl),
            Some(UndoShortcut::Redo)
        );
        // Non-Latin layout fallback via XKB hardware keycodes (52 = Z, 29 = Y)
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::Cyrillic_ya, 52, ctrl_shift),
            Some(UndoShortcut::Redo)
        );
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::Cyrillic_en, 29, ctrl),
            Some(UndoShortcut::Redo)
        );
        // Alt/Super combos must not trigger undo/redo
        assert_eq!(
            classify_undo_shortcut(gdk::keys::constants::z, 52, ctrl | ModifierType::MOD1_MASK),
            None
        );
    }

    fn count_class(widget: &gtk::Widget, class: &str) -> usize {
        let count = usize::from(widget.style_context().has_class(class));
        if let Some(container) = widget.downcast_ref::<gtk::Container>() {
            return count
                + container
                    .children()
                    .iter()
                    .map(|w| count_class(w, class))
                    .sum::<usize>();
        }
        count
    }
    fn assert_quiet_page(page_id: &str, page: &BuiltPage) {
        let root = &page.root;
        assert_eq!(count_class(root, "ku-settings"), 1, "{page_id}");
        assert_eq!(count_class(root, "kanso-page-title"), 1, "{page_id}");
        assert_eq!(count_class(root, "kanso-card"), 0, "{page_id}");
        assert!(page.scroller.style_context().has_class("ku-scroll"));
        assert!(!page.anchors.is_empty(), "{page_id}");
        for (id, anchor) in &page.anchors {
            assert!(anchor.is_ancestor(&page.scroller), "missing {page_id}#{id}");
        }
        if page_id != "sound" {
            assert!(count_class(root, "ku-section") > 0, "{page_id}");
        }
        let required: &[&str] = match page_id {
            "appearance" => &[
                "ku-segmented",
                "ku-switch",
                "ku-scale",
                "ku-entry",
                "ku-dropdown",
                "kanso-wallpaper-preview",
                "kanso-wallpaper-tile",
            ],
            "input" | "language" => &["ku-extruded", "ku-dropdown", "ku-switch"],
            "taskbar" => &["ku-scale", "ku-dropdown", "ku-switch"],
            "launcher" => &["ku-entry", "ku-dropdown", "ku-switch", "ku-button"],
            "workspaces" => &["ku-segmented", "ku-scale", "ku-dropdown", "ku-switch"],
            "notifications" => &["ku-scale", "ku-dropdown", "ku-switch"],
            "fonts" => &["ku-entry", "ku-dropdown"],
            "time" => &["ku-hero", "ku-switch", "ku-dropdown"],
            "updates" => &["ku-progress"],
            "storage" => &["ku-switch"],
            _ => &["ku-button"],
        };
        for class in required {
            assert!(count_class(root, class) > 0, "{page_id} needs {class}");
        }
    }

    fn assert_live_sound_controls(page: &BuiltPage) {
        for anchor in ["output", "input", "apps", "routing", "hardware", "advanced"] {
            assert!(
                page.anchors[anchor].is_ancestor(&page.scroller),
                "missing sound#{anchor}"
            );
        }
        let details = page.anchors["advanced"]
            .downcast_ref::<gtk::Expander>()
            .unwrap();
        assert!(!details.is_expanded());
        details.set_expanded(true);
        // The layout test keeps the toplevel hidden. Check both the child's
        // own visibility and its participation in the expanded layout.
        let child = details.child().unwrap();
        assert!(child.get_visible() && child.is_child_visible());

        assert_eq!(count_class(&page.root, "ku-hero"), 2);
        assert!(count_class(&page.root, "ku-scale") >= 4);
        assert!(count_class(&page.root, "ku-switch") >= 4);
        assert!(count_class(&page.root, "ku-dropdown") >= 2);

        // Updating the available devices or the active device from PulseAudio
        // must not write a second routing change back to the server.
        let menu = ui::Dropdown::new(&[], "");
        let changes = Rc::new(RefCell::new(Vec::new()));
        let recorder = changes.clone();
        menu.connect_selected(move |index, name| {
            recorder.borrow_mut().push((index, name.to_owned()));
        });
        menu.set_options(&["USB".into(), "Headset".into()], "Headset");
        assert_eq!(menu.button.active(), Some(1));
        // The current custom preset or a disconnected device may have no
        // option. Repeated refreshes must preserve both labels and indexes.
        menu.set_label_quiet("Custom");
        assert_eq!(menu.button.active_text().as_deref(), Some("Custom"));
        menu.set_label_quiet("Custom");
        menu.set_label_quiet("Disconnected");
        assert_eq!(menu.button.active_text().as_deref(), Some("Disconnected"));
        assert_eq!(menu.button.model().unwrap().iter_n_children(None), 3);
        menu.set_label_quiet("USB");
        assert_eq!(menu.button.active(), Some(0));
        assert_eq!(menu.button.model().unwrap().iter_n_children(None), 2);
        menu.set_options(&["HDMI".into(), "USB".into()], "USB");
        assert!(changes.borrow().is_empty());
        menu.button.set_active(Some(0));
        assert_eq!(*changes.borrow(), [(0, "HDMI".to_owned())]);
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn wallpaper_request_reveals_only_the_imported_image_and_supports_undo() {
        use kanso_settings_core::acrylic::read_current_wallpaper;
        use kanso_settings_core::wallpaper::{
            encode_png_rgb, read_wallpaper_fit, WallpaperFit, WallpaperLibrary,
        };
        use std::time::Instant;

        fn wait_for(condition: impl Fn() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !condition() {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for wallpaper UI"
                );
                glib::MainContext::default().iteration(false);
                thread::sleep(Duration::from_millis(2));
            }
        }
        fn glints(widget: &gtk::Widget) -> Vec<gtk::Widget> {
            let mut found = Vec::new();
            if glint::is_active(widget) {
                found.push(widget.clone());
            }
            if let Some(container) = widget.downcast_ref::<gtk::Container>() {
                for child in container.children() {
                    found.extend(glints(&child));
                }
            }
            found
        }

        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(true);
        let app = Application::new(
            Some("org.kansoos.Settings.WallpaperTest"),
            ApplicationFlags::NON_UNIQUE,
        );
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        let root = std::env::temp_dir().join(format!("wallpaper-{}", std::process::id()));
        let paths = KansoPaths::new(root.join("home"), root.join("sys"));
        fs::create_dir_all(paths.kanso_dir()).unwrap();
        fs::create_dir_all(paths.hyprlock_conf().parent().unwrap()).unwrap();
        let png = encode_png_rgb(2, 2, &[100; 12]);
        let old = root.join("old.png");
        let image = root.join("L'été #1 (日).PNG");
        for path in [&old, &image] {
            fs::write(path, &png).unwrap();
        }
        fs::write(paths.hyprlock_conf(), format!("path = {}\n", old.display())).unwrap();
        fs::write(paths.appearance_ini(), "[wallpaper]\nfit = fit\n").unwrap();
        let mut library = WallpaperLibrary::load(&paths);
        for i in 0..8 {
            let path = root.join(format!("photo-{i}.png"));
            fs::write(&path, &png).unwrap();
            library.remember(&paths, &path);
        }
        library.save(&paths, false).unwrap();

        let handle = build_main_window(
            &app,
            paths.clone(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new("appearance".into())),
        );
        handle.show_and_present(ActivateRequest::show(None));
        let page = &handle.pages.borrow()["appearance"];
        let section = &page.anchors["wallpaper"];
        let undo = page.undo.clone().unwrap();
        let strip = page.anchors["wallpaper-presets"]
            .clone()
            .downcast::<GtkBox>()
            .unwrap()
            .children()[0]
            .clone()
            .downcast::<gtk::Overlay>()
            .unwrap()
            .child()
            .unwrap()
            .downcast::<ScrolledWindow>()
            .unwrap();
        let adj = strip.hadjustment();
        wait_for(|| adj.upper() > adj.page_size() && adj.page_size() > 1.0);
        adj.set_value(adj.upper());
        handle.show_and_present(ActivateRequest::set_wallpaper(image.clone()));
        wait_for(|| !glints(section).is_empty() && adj.value() < 1.0);
        let highlights = glints(section);
        assert_eq!(highlights.len(), 1);
        let canvas = &highlights[0];
        assert!(canvas.is::<gtk::DrawingArea>());
        let button = canvas.parent().unwrap();
        assert!(button.style_context().has_class("ku-current"));
        assert!(button.tooltip_text().unwrap().contains("L'été"));
        assert_eq!(read_current_wallpaper(&paths), image);
        assert_eq!(read_wallpaper_fit(&paths), WallpaperFit::Fit);
        wait_for(|| glints(section).is_empty());
        handle.show_and_present(ActivateRequest::set_wallpaper(image.clone()));
        wait_for(|| glint::is_active(canvas));
        assert_eq!(
            WallpaperLibrary::load(&paths)
                .custom
                .iter()
                .filter(|p| **p == image)
                .count(),
            1
        );
        assert!(undo.undo());
        assert_eq!(read_current_wallpaper(&paths), old);
        assert!(undo.redo());
        assert_eq!(read_current_wallpaper(&paths), image);
        assert_eq!(fs::read(&image).unwrap(), png);

        let broken = root.join("broken.png");
        fs::write(&broken, b"not an image").unwrap();
        handle.show_and_present(ActivateRequest::set_wallpaper(broken.clone()));
        wait_for(|| count_class(&page.root, "kanso-status-warn") > 0);
        assert_eq!(read_current_wallpaper(&paths), image);
        assert!(!WallpaperLibrary::load(&paths).custom.contains(&broken));
        gtk::Settings::default()
            .unwrap()
            .set_gtk_enable_animations(false);
        handle.show_and_present(ActivateRequest::set_wallpaper(old.clone()));
        wait_for(|| read_current_wallpaper(&paths) == old);
        assert!(glints(section).is_empty());
        handle.hide_window();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_settings_page_forces_window_minimum_size_above_baseline() {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            return;
        }
        kanso_ui::foundation::assert_isolated_session();
        gtk::init().unwrap();

        let app = Application::new(
            Some("org.kansoos.Settings.LayoutTest"),
            ApplicationFlags::NON_UNIQUE,
        );
        app.register(gtk::gio::Cancellable::NONE).unwrap();
        let paths = KansoPaths::from_env();
        let visible_shared = Arc::new(AtomicBool::new(false));
        let active_page_shared = Arc::new(Mutex::new("appearance".to_string()));
        let handle = build_main_window(&app, paths, visible_shared, active_page_shared);

        let mut page_ids: Vec<String> = vec![
            "appearance".into(),
            "fonts".into(),
            "taskbar".into(),
            "launcher".into(),
            "workspaces".into(),
            "notifications".into(),
            "displays".into(),
            "input".into(),
            "sound".into(),
            "bluetooth".into(),
            "storage".into(),
            "language".into(),
            "time".into(),
            "updates".into(),
        ];
        for cat in UTILITY_CATEGORIES {
            page_ids.push(cat.id.to_string());
        }

        assert!(!handle.page_rows.contains_key("wallpaper"));
        assert_eq!(
            handle.resolve_page_target("wallpaper"),
            ("appearance".to_string(), Some("wallpaper".to_string()))
        );
        let appearance_row = &handle.page_rows["appearance"];
        let appearance_row_label = appearance_row
            .child()
            .and_downcast::<GtkBox>()
            .unwrap()
            .children()
            .into_iter()
            .find_map(|child| child.downcast::<gtk::Label>().ok())
            .unwrap();
        assert_eq!(appearance_row_label.text().as_str(), "Appearance");

        assert_eq!(handle.nav_list.children().len(), page_ids.len());
        for row in handle.page_rows.values() {
            assert!(row.style_context().has_class("ku-side-mark"));
            let line = row.child().and_downcast::<GtkBox>().unwrap();
            let name = line
                .children()
                .into_iter()
                .find_map(|child| child.downcast::<gtk::Label>().ok())
                .unwrap();
            assert!(name.style_context().has_class("kanso-subtitle"));
            assert!(name.is_line_wrap());
        }
        let headings: Vec<_> = (0..page_ids.len() as i32)
            .filter_map(|index| {
                handle
                    .nav_list
                    .row_at_index(index)?
                    .header()?
                    .downcast::<gtk::Label>()
                    .ok()
            })
            .map(|header| {
                assert!(header.style_context().has_class("kanso-body-medium"));
                assert!(header.style_context().has_class("ku-muted"));
                assert!(header.is_line_wrap() && !header.can_focus());
                header.text().to_string()
            })
            .collect();
        assert_eq!(
            headings,
            ["Personalization", "Hardware & desktop", "Tools", "System"]
        );

        let nav_min_w = handle
            .nav_scroll
            .parent()
            .map_or(NAV_PANE_WIDTH, |p| p.preferred_width().0);
        let content_budget_w = MIN_WINDOW_WIDTH - nav_min_w;

        let mut violations = Vec::new();
        for page_id in &page_ids {
            assert!(
                handle.ensure_page_built(page_id),
                "failed to build {page_id}"
            );
            handle.select_page(page_id, true);
            assert_eq!(
                handle.nav_list.selected_row().as_ref(),
                handle.page_rows.get(page_id)
            );
            assert_quiet_page(page_id, &handle.pages.borrow()[page_id]);
            if page_id == "appearance" {
                let appearance_page = &handle.pages.borrow()[page_id];
                for anchor in [
                    "theme",
                    "wallpaper",
                    "wallpaper-presets",
                    "wallpaper-custom",
                    "acrylic",
                    "borders",
                    "outline",
                    "shell-outline",
                    "bevel",
                    "rules",
                ] {
                    assert!(
                        appearance_page.anchors[anchor].is_ancestor(&appearance_page.scroller),
                        "missing appearance#{anchor}"
                    );
                }
                appearance::assert_wallpaper_undo_and_theme_sync();
            }
            if page_id == "launcher" {
                let search_page = &handle.pages.borrow()[page_id];
                for anchor in ["sources", "shortcuts", "web", "ai", "translation"] {
                    assert!(
                        search_page.anchors[anchor].is_ancestor(&search_page.scroller),
                        "missing launcher#{anchor}"
                    );
                }
            }
            if page_id == "notifications" {
                let notif_page = &handle.pages.borrow()[page_id];
                for anchor in ["toasts", "screenshots", "dnd", "history"] {
                    assert!(
                        notif_page.anchors[anchor].is_ancestor(&notif_page.scroller),
                        "missing notifications#{anchor}"
                    );
                }
            }
            if page_id == "sound" {
                assert_live_sound_controls(&handle.pages.borrow()[page_id]);
            }
            let (win_min_w, _) = handle.window.preferred_width();
            let (win_min_h, _) = handle.window.preferred_height();
            let content_min_w = handle
                .pages
                .borrow()
                .get(page_id)
                .and_then(|p| p.scroller.child())
                .map(|c| c.preferred_width().0)
                .unwrap_or(0);
            if win_min_w > MIN_WINDOW_WIDTH
                || win_min_h > MIN_WINDOW_HEIGHT
                || content_min_w > content_budget_w
            {
                violations.push(format!(
                    "{page_id}: win_min=({win_min_w}, {win_min_h}) content_min_w={content_min_w} exceeds window ({MIN_WINDOW_WIDTH}, {MIN_WINDOW_HEIGHT}) / content budget {content_budget_w}"
                ));
            }

            // Every page MUST share the exact same KansoClamp max width so column width never
            // dynamically changes when switching between pages.
            let clamp_max_w = handle
                .pages
                .borrow()
                .get(page_id)
                .and_then(|p| p.scroller.child())
                .and_then(|c| c.downcast::<gtk::Viewport>().ok())
                .and_then(|vp| vp.child())
                .and_then(|c| c.downcast::<KansoClamp>().ok())
                .map(|clamp| clamp.max_width());
            assert_eq!(
                clamp_max_w,
                Some(MAX_PAGE_CONTENT_WIDTH),
                "{page_id}: page must use uniform KansoClamp({MAX_PAGE_CONTENT_WIDTH})"
            );
        }

        assert!(
            violations.is_empty(),
            "Pages forced window minimum size above {MIN_WINDOW_WIDTH}x{MIN_WINDOW_HEIGHT}:\n{}",
            violations.join("\n")
        );

        // Verify the top-level shell clamp keeps the left sidebar and right content column
        // centered side-by-side at DEFAULT_WINDOW_WIDTH on maximized/wide allocations instead of
        // letting either column drift to the screen edge.
        let top_clamp = handle
            .window
            .child()
            .and_downcast::<gtk::Overlay>()
            .expect("the modal backdrop must cover both panes")
            .child()
            .and_then(|c| c.downcast::<KansoClamp>().ok())
            .expect("main window child must be top-level KansoClamp");
        assert_eq!(top_clamp.max_width(), DEFAULT_WINDOW_WIDTH);
        let shell_box = top_clamp
            .child()
            .and_then(|c| c.downcast::<GtkBox>().ok())
            .expect("top-level KansoClamp child must be main two-pane GtkBox");
        let nav_widget = handle
            .nav_scroll
            .parent()
            .expect("nav_scroll must have nav_pane parent");

        top_clamp.size_allocate(&gtk::Allocation::new(0, 0, 1866, 1080));
        let shell_wide = shell_box.allocation();
        let nav_wide = nav_widget.allocation();
        let stack_wide = handle.stack.allocation();
        let expected_x = (1866 - DEFAULT_WINDOW_WIDTH) / 2;
        assert_eq!(shell_wide.width(), DEFAULT_WINDOW_WIDTH);
        assert_eq!(shell_wide.x(), expected_x);
        assert_eq!(nav_wide.x(), expected_x);
        assert_eq!(nav_wide.width(), NAV_PANE_WIDTH);
        assert_eq!(
            stack_wide.x(),
            nav_wide.x() + nav_wide.width(),
            "right column must stay directly adjacent to left sidebar"
        );
        assert_eq!(
            stack_wide.width(),
            DEFAULT_WINDOW_WIDTH - NAV_PANE_WIDTH,
            "right column must not stretch to the window edge when maximized"
        );
        assert!(shell_box
            .style_context()
            .has_class("kanso-main-shell-clamped"));

        top_clamp.size_allocate(&gtk::Allocation::new(
            0,
            0,
            MIN_WINDOW_WIDTH,
            MIN_WINDOW_HEIGHT,
        ));
        let shell_narrow = shell_box.allocation();
        assert_eq!(shell_narrow.x(), 0);
        assert_eq!(shell_narrow.width(), MIN_WINDOW_WIDTH);
        assert!(!shell_box
            .style_context()
            .has_class("kanso-main-shell-clamped"));

        // Verify KansoClamp centers at MAX_PAGE_CONTENT_WIDTH on wide allocations and shrinks cleanly below it.
        let clamp_probe = KansoClamp::new(MAX_PAGE_CONTENT_WIDTH);
        let probe_child = GtkBox::new(Orientation::Vertical, 0);
        let wide_lbl = gtk::Label::new(Some(&"Settings description word ".repeat(60)));
        wide_lbl.set_line_wrap(true);
        probe_child.pack_start(&wide_lbl, false, false, 0);
        clamp_probe.add(&probe_child);
        clamp_probe.show_all();

        let (clamp_min_w, clamp_nat_w) = clamp_probe.preferred_width();
        assert!(clamp_min_w < MAX_PAGE_CONTENT_WIDTH);
        assert_eq!(clamp_nat_w, MAX_PAGE_CONTENT_WIDTH);

        clamp_probe.size_allocate(&gtk::Allocation::new(24, 0, 1562, 800));
        let wide_alloc = probe_child.allocation();
        assert_eq!(wide_alloc.width(), MAX_PAGE_CONTENT_WIDTH);
        assert_eq!(wide_alloc.x(), 24 + (1562 - MAX_PAGE_CONTENT_WIDTH) / 2);

        clamp_probe.size_allocate(&gtk::Allocation::new(24, 0, 516, 800));
        let narrow_alloc = probe_child.allocation();
        assert_eq!(narrow_alloc.width(), 516);
        assert_eq!(narrow_alloc.x(), 24);

        crate::pages::tests::assert_make_setting_row_highlights_label_for_pack_start_controls();
        crate::pages::tests::assert_editable_sliders_align_with_inline_units();
        crate::pages::color_picker::assert_picker_edits();
        crate::style::tests::assert_static_scrollbars_on_hover_and_drag();
    }
}

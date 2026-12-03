use crate::pages::{
    appearance, fonts, input, taskbar, updates, utility, wallpaper, PageUndoHandle,
    MAIN_WINDOW_TITLE,
};
use crate::style;
use gtk::gdk::{self, ModifierType};
use gtk::gio::ApplicationFlags;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, IconSize, Image, Label, ListBox,
    ListBoxRow, Orientation, PolicyType, ScrolledWindow, SelectionMode, Separator, Stack,
    StackTransitionType,
};
use kanso_settings_core::acrylic::{present_process_view, refocus_process_view_if_active};
use kanso_settings_core::instance::{
    acquire_or_activate, normalize_page_arg, serve_single_connection, ActivateResponse,
    InstanceAcquisition,
};
use kanso_settings_core::paths::KansoPaths;
use kanso_settings_core::tools::UTILITY_CATEGORIES;
use kanso_settings_core::updates::{parse_mirrorlist_snapshot_date, parse_os_pretty_name};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

struct MainWindowHandle {
    window: ApplicationWindow,
    nav_list: ListBox,
    stack: Stack,
    page_rows: HashMap<String, ListBoxRow>,
}

impl MainWindowHandle {
    fn select_page(&self, page: &str) {
        if let Some(row) = self.page_rows.get(page) {
            self.nav_list.select_row(Some(row));
            self.stack.set_visible_child_name(page);
        }
    }

    fn present_and_focus(&self) {
        self.window.deiconify();
        self.window.present();
        let _ = present_process_view(std::process::id(), MAIN_WINDOW_TITLE);
    }
}

struct UiActivationState {
    active_window: Rc<RefCell<Option<MainWindowHandle>>>,
    pending_page: Rc<RefCell<Option<String>>>,
    shutting_down: Arc<AtomicBool>,
}

thread_local! {
    static ACTIVE_UI_STATE: RefCell<Option<UiActivationState>> = const { RefCell::new(None) };
}

pub fn launch_gui(paths: KansoPaths, requested_page: Option<String>) -> ExitCode {
    let requested_page = normalize_page_arg(requested_page);

    let mut guard = match acquire_or_activate(&paths, requested_page.clone()) {
        Ok(InstanceAcquisition::Primary(guard)) => Some(guard),
        Ok(InstanceAcquisition::ActivatedExisting) => return ExitCode::SUCCESS,
        Ok(InstanceAcquisition::AlreadyRunningUnresponsive { existing_pid }) => {
            if let Some(pid) = existing_pid {
                if present_process_view(pid, MAIN_WINDOW_TITLE).unwrap_or(false) {
                    return ExitCode::SUCCESS;
                }
                eprintln!(
                    "kanso-settings is already running (pid {pid}) and did not respond to activation"
                );
            } else {
                eprintln!("kanso-settings is already running and did not respond to activation");
            }
            return ExitCode::FAILURE;
        }
        Err(err) => {
            eprintln!("kanso-settings: single-instance lock unavailable ({err}); continuing");
            None
        }
    };

    let app = Application::new(Some("org.kansoos.Settings"), ApplicationFlags::NON_UNIQUE);
    let active_window: Rc<RefCell<Option<MainWindowHandle>>> = Rc::new(RefCell::new(None));
    let pending_page: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(requested_page));
    let shutting_down = Arc::new(AtomicBool::new(false));

    ACTIVE_UI_STATE.with(|slot| {
        *slot.borrow_mut() = Some(UiActivationState {
            active_window: Rc::clone(&active_window),
            pending_page: Rc::clone(&pending_page),
            shutting_down: Arc::clone(&shutting_down),
        });
    });

    if let Some(listener) = guard.as_mut().and_then(|g| g.take_listener()) {
        let shutting_down_thread = Arc::clone(&shutting_down);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if shutting_down_thread.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else {
                    continue;
                };
                let shutting_down_req = Arc::clone(&shutting_down_thread);
                let _ = serve_single_connection(stream, move |req| {
                    if shutting_down_req.load(Ordering::SeqCst) {
                        return ActivateResponse {
                            ok: false,
                            message: Some("kanso-settings is shutting down".to_string()),
                        };
                    }
                    let (reply_tx, reply_rx) = mpsc::channel();
                    glib::MainContext::default().invoke(move || {
                        let resp = ACTIVE_UI_STATE.with(|slot| {
                            let borrow = slot.borrow();
                            let Some(state) = borrow.as_ref() else {
                                return ActivateResponse {
                                    ok: false,
                                    message: Some("kanso-settings UI loop closed".to_string()),
                                };
                            };
                            if state.shutting_down.load(Ordering::SeqCst) {
                                return ActivateResponse {
                                    ok: false,
                                    message: Some("kanso-settings is shutting down".to_string()),
                                };
                            }
                            if let Some(handle) = state.active_window.borrow().as_ref() {
                                if let Some(page) = req.page.as_deref() {
                                    handle.select_page(page);
                                }
                                handle.present_and_focus();
                            } else if let Some(page) = req.page {
                                *state.pending_page.borrow_mut() = Some(page);
                            }
                            ActivateResponse {
                                ok: true,
                                message: None,
                            }
                        });
                        let _ = reply_tx.send(resp);
                    });
                    reply_rx
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap_or_else(|_| ActivateResponse {
                            ok: false,
                            message: Some("timed out activating existing window".to_string()),
                        })
                });
            }
        });
    }

    {
        let active_window = Rc::clone(&active_window);
        let pending_page = Rc::clone(&pending_page);
        let shutting_down = Arc::clone(&shutting_down);
        app.connect_activate(move |app| {
            if let Some(existing) = active_window.borrow().as_ref() {
                if let Some(page) = pending_page.borrow_mut().take() {
                    existing.select_page(&page);
                }
                existing.present_and_focus();
                return;
            }

            let initial = pending_page
                .borrow_mut()
                .take()
                .unwrap_or_else(|| "appearance".to_string());
            let handle = build_main_window(app, paths.clone(), &initial);

            let active_window_destroy = Rc::clone(&active_window);
            let shutting_down_destroy = Arc::clone(&shutting_down);
            handle.window.connect_destroy(move |_| {
                shutting_down_destroy.store(true, Ordering::SeqCst);
                *active_window_destroy.borrow_mut() = None;
            });

            *active_window.borrow_mut() = Some(handle);
        });
    }

    {
        let shutting_down = Arc::clone(&shutting_down);
        app.connect_shutdown(move |_| {
            shutting_down.store(true, Ordering::SeqCst);
        });
    }

    // Pass only argv[0] to GTK so our clap CLI flags (--page, --home) aren't rejected by Gio.
    let status = app.run_with_args::<&str>(&["kanso-settings"]);
    shutting_down.store(true, Ordering::SeqCst);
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

fn build_main_window(app: &Application, paths: KansoPaths, initial_page: &str) -> MainWindowHandle {
    let css_provider = Rc::new(style::create_provider(&paths));

    let window = ApplicationWindow::new(app);
    window.set_title(MAIN_WINDOW_TITLE);
    window.set_default_size(1080, 740);
    window.set_size_request(820, 560);
    window.set_icon_name(Some("preferences-system"));
    window.style_context().add_class("kanso-settings-window");

    // Root two-pane layout: left category list + right main settings space
    let root = GtkBox::new(Orientation::Horizontal, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);

    // ── Left Navigation Pane ────────────────────────────────────────────────
    let nav_pane = GtkBox::new(Orientation::Vertical, 8);
    nav_pane.set_width_request(255);
    nav_pane.set_hexpand(false);
    nav_pane.set_vexpand(true);
    nav_pane.style_context().add_class("kanso-nav-pane");

    let brand_box = GtkBox::new(Orientation::Vertical, 2);
    brand_box.set_margin_start(10);
    brand_box.set_margin_end(8);
    brand_box.set_margin_top(4);
    brand_box.set_margin_bottom(6);

    let brand_title = Label::new(Some("Kanso Settings"));
    brand_title.set_halign(Align::Start);
    brand_title.style_context().add_class("kanso-brand-title");

    let os_name = fs::read_to_string(paths.os_release())
        .ok()
        .and_then(|s| parse_os_pretty_name(&s))
        .unwrap_or_else(|| "Kanso OS".to_string());
    let snap = fs::read_to_string(paths.kanso_mirrorlist())
        .ok()
        .and_then(|s| parse_mirrorlist_snapshot_date(&s));
    let sub_text = match snap {
        Some(d) => format!("{os_name} • {d}"),
        None => os_name,
    };
    let brand_sub = Label::new(Some(&sub_text));
    brand_sub.set_halign(Align::Start);
    brand_sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    brand_sub.style_context().add_class("kanso-brand-subtitle");

    brand_box.pack_start(&brand_title, false, false, 0);
    brand_box.pack_start(&brand_sub, false, false, 0);
    nav_pane.pack_start(&brand_box, false, false, 0);

    let nav_sep = Separator::new(Orientation::Horizontal);
    nav_pane.pack_start(&nav_sep, false, false, 2);

    let nav_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    nav_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    nav_scroll.set_vexpand(true);

    let nav_list = ListBox::new();
    nav_list.set_selection_mode(SelectionMode::Single);
    nav_list.style_context().add_class("kanso-nav-list");
    nav_scroll.add(&nav_list);
    nav_pane.pack_start(&nav_scroll, true, true, 0);

    // ── Right Main Content Space (GtkStack) ─────────────────────────────────
    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(140);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let mut page_rows: HashMap<String, ListBoxRow> = HashMap::new();
    let mut row_to_page: HashMap<i32, String> = HashMap::new();
    let mut undo_handles: HashMap<String, PageUndoHandle> = HashMap::new();
    let mut page_scrollers: HashMap<String, ScrolledWindow> = HashMap::new();

    // Section 1: Personalization
    add_section_header(&nav_list, "PERSONALIZATION");
    let (appearance_page, appearance_scroll, appearance_undo) =
        appearance::build_appearance_page(paths.clone(), css_provider.clone());
    stack.add_named(&appearance_page, "appearance");
    undo_handles.insert("appearance".to_string(), appearance_undo);
    page_scrollers.insert("appearance".to_string(), appearance_scroll);
    add_category_row(
        &nav_list,
        "appearance",
        "Appearance & Acrylic",
        "preferences-desktop-appearance-symbolic",
        &mut page_rows,
        &mut row_to_page,
    );

    let wallpaper_page = wallpaper::build_wallpaper_page(paths.clone());
    stack.add_named(&wallpaper_page, "wallpaper");
    page_scrollers.insert("wallpaper".to_string(), wallpaper_page);
    add_category_row(
        &nav_list,
        "wallpaper",
        "Wallpaper",
        "preferences-desktop-wallpaper-symbolic",
        &mut page_rows,
        &mut row_to_page,
    );

    let (fonts_page, fonts_scroll, fonts_undo) = fonts::build_fonts_page(paths.clone());
    stack.add_named(&fonts_page, "fonts");
    undo_handles.insert("fonts".to_string(), fonts_undo);
    page_scrollers.insert("fonts".to_string(), fonts_scroll);
    add_category_row(
        &nav_list,
        "fonts",
        "Fonts",
        "preferences-desktop-font-symbolic",
        &mut page_rows,
        &mut row_to_page,
    );

    let (taskbar_page, taskbar_scroll, taskbar_undo) = taskbar::build_taskbar_page(paths.clone());
    stack.add_named(&taskbar_page, "taskbar");
    undo_handles.insert("taskbar".to_string(), taskbar_undo);
    page_scrollers.insert("taskbar".to_string(), taskbar_scroll);
    add_category_row(
        &nav_list,
        "taskbar",
        "Taskbar",
        "preferences-desktop-multitasking-symbolic",
        &mut page_rows,
        &mut row_to_page,
    );

    // Section 2: Hardware & Desktop
    add_section_header(&nav_list, "HARDWARE & DESKTOP");
    let (input_page, input_scroll, input_undo) = input::build_input_page(paths.clone());
    stack.add_named(&input_page, "input");
    undo_handles.insert("input".to_string(), input_undo);
    page_scrollers.insert("input".to_string(), input_scroll);
    add_category_row(
        &nav_list,
        "input",
        "Input",
        "input-mouse-symbolic",
        &mut page_rows,
        &mut row_to_page,
    );
    for cat in UTILITY_CATEGORIES {
        let page_widget = utility::build_utility_page(cat);
        stack.add_named(&page_widget, cat.id);
        page_scrollers.insert(cat.id.to_string(), page_widget);
        add_category_row(
            &nav_list,
            cat.id,
            cat.title,
            cat.icon_name,
            &mut page_rows,
            &mut row_to_page,
        );
    }

    // Section 3: System (at bottom)
    add_section_header(&nav_list, "SYSTEM");
    let updates_page = updates::build_updates_page(paths.clone());
    stack.add_named(&updates_page, "updates");
    page_scrollers.insert("updates".to_string(), updates_page);
    add_category_row(
        &nav_list,
        "updates",
        "System Updates",
        "software-update-available-symbolic",
        &mut page_rows,
        &mut row_to_page,
    );

    let undo_handles = Rc::new(undo_handles);
    let page_scrollers = Rc::new(page_scrollers);
    let start_id = if page_rows.contains_key(initial_page) {
        initial_page.to_string()
    } else {
        "appearance".to_string()
    };
    let active_page = Rc::new(RefCell::new(start_id.clone()));

    // Wire left category selection -> right main content stack.
    // Undo/Redo history applies strictly to the currently opened menu and resets on menu switch / reopen.
    {
        let stack = stack.clone();
        let undo_handles = undo_handles.clone();
        let active_page = active_page.clone();
        nav_list.connect_row_selected(move |_, maybe_row| {
            if let Some(row) = maybe_row {
                if let Some(page_id) = row_to_page.get(&row.index()) {
                    let prev_id = active_page.borrow().clone();
                    if prev_id != *page_id {
                        if let Some(prev_undo) = undo_handles.get(&prev_id) {
                            prev_undo.reset();
                        }
                        if let Some(next_undo) = undo_handles.get(page_id) {
                            next_undo.reset();
                        }
                        *active_page.borrow_mut() = page_id.clone();
                    }
                    stack.set_visible_child_name(page_id);
                }
            }
        });
    }

    // Window-level keyboard handling:
    // 1. Page Up / Page Down ALWAYS scroll only the active page (never focused sliders).
    // 2. Ctrl+Z (Undo) and Ctrl+Shift+Z / Ctrl+Y (Redo) act strictly on the active page.
    {
        let undo_handles = undo_handles.clone();
        let page_scrollers = page_scrollers.clone();
        let active_page = active_page.clone();
        window.connect_key_press_event(move |_, event| {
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
                if let Some(scroller) = page_scrollers.get(&page_id) {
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
            let Some(handle) = undo_handles.get(&page_id) else {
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
        window.connect_focus_out_event(|win, _| {
            let win = win.clone();
            let pid = std::process::id();
            glib::timeout_add_local_once(Duration::from_millis(60), move || {
                if win.is_active() && !win.has_toplevel_focus() && gtk::grab_get_current().is_none()
                {
                    let _ = refocus_process_view_if_active(pid, MAIN_WINDOW_TITLE);
                }
            });
            glib::Propagation::Proceed
        });
    }

    // Select initial page (defaulting to "appearance")
    if let Some(row) = page_rows.get(&start_id) {
        nav_list.select_row(Some(row));
        stack.set_visible_child_name(&start_id);
    }

    root.pack_start(&nav_pane, false, false, 0);
    root.pack_start(&stack, true, true, 0);

    window.add(&root);
    window.show_all();

    MainWindowHandle {
        window,
        nav_list,
        stack,
        page_rows,
    }
}

fn add_section_header(list: &ListBox, title: &str) {
    let row = ListBoxRow::new();
    row.set_selectable(false);
    row.set_activatable(false);
    row.style_context().add_class("kanso-nav-header-row");

    let lbl = Label::new(Some(title));
    lbl.set_halign(Align::Start);
    lbl.style_context().add_class("kanso-nav-section");
    row.add(&lbl);
    list.add(&row);
}

fn add_category_row(
    list: &ListBox,
    id: &str,
    label: &str,
    icon_name: &str,
    page_rows: &mut HashMap<String, ListBoxRow>,
    row_to_page: &mut HashMap<i32, String>,
) {
    let row = ListBoxRow::new();
    let hbox = GtkBox::new(Orientation::Horizontal, 10);

    let icon = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    icon.set_pixel_size(16);
    let lbl = Label::new(Some(label));
    lbl.set_halign(Align::Start);
    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    lbl.style_context().add_class("title-4");

    hbox.pack_start(&icon, false, false, 0);
    hbox.pack_start(&lbl, true, true, 0);
    row.add(&hbox);
    list.add(&row);

    let idx = row.index();
    page_rows.insert(id.to_string(), row);
    row_to_page.insert(idx, id.to_string());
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
}

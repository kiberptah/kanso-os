pub mod appearance;
pub mod bluetooth;
pub mod color_picker;
pub mod displays;
pub mod fonts;
pub mod input;
pub mod language;
pub mod sound;
pub mod sound_routing;
pub mod storage;
pub mod taskbar;
pub mod time;
pub mod time_section;
pub mod updates;
pub mod utility;
pub mod wallpaper;
pub mod workspaces;

use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;
use gtk::{
    Align, Box as GtkBox, Button, CheckButton, ComboBox, Container, DrawingArea, Entry, EventBox,
    IconSize, Image, Label, ListBox, ListBoxRow, Menu, MenuButton, MenuItem, Orientation,
    PolicyType, Popover, Range, Scale, ScrollType, ScrolledWindow, SearchEntry, SelectionMode,
    Separator, StateFlags, Switch, TextView, ToggleButton, Viewport, Widget, Window as GtkWindow,
    WindowType,
};
use kanso_settings_core::acrylic::refocus_process_view_if_active;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

pub const MAIN_WINDOW_TITLE: &str = "Kanso Settings";

/// Re-asserts Wayfire keyboard focus on the Kanso Settings window shortly after a live
/// config reload (`wayfire.ini` `[pixdecor]` / `gsettings`) or popover close, ONLY if
/// Wayfire still considers Kanso Settings the active toplevel (`activated == true`).
pub fn schedule_refocus_own_window() {
    let pid = std::process::id();
    for delay_ms in [80u64, 260u64] {
        glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
            if gtk::grab_get_current().is_none() {
                let _ = refocus_process_view_if_active(pid, MAIN_WINDOW_TITLE);
            }
        });
    }
}

/// Prevents mouse wheel events from changing values on Scales, SpinButtons, or ComboBoxes,
/// allowing the scroll event to bubble cleanly to the enclosing `ScrolledWindow`.
pub fn disable_scroll_wheel<W: WidgetExt>(widget: &W) {
    widget.connect_scroll_event(|w, _| {
        w.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Proceed
    });
}

/// Walks up the widget tree to locate the enclosing `ScrolledWindow`, if any.
pub fn find_ancestor_scrolled_window<W: IsA<Widget>>(widget: &W) -> Option<ScrolledWindow> {
    let mut cur = widget.parent();
    while let Some(w) = cur {
        if let Ok(sw) = w.clone().downcast::<ScrolledWindow>() {
            return Some(sw);
        }
        cur = w.parent();
    }
    None
}

/// Preserves the enclosing page's `ScrolledWindow` vertical scroll position across
/// `Popover` open/close cycles so GTK3 focus transfers never jump the page to the top.
pub(crate) fn preserve_page_scroll_across_popover(button: &MenuButton, popover: &Popover) {
    let saved_scroll: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
    {
        let saved_scroll = saved_scroll.clone();
        button.connect_toggled(move |btn| {
            if btn.is_active() {
                let pos = find_ancestor_scrolled_window(btn).map(|sw| sw.vadjustment().value());
                saved_scroll.set(pos);
            }
        });
    }
    {
        let button = button.clone();
        popover.connect_closed(move |_| {
            let Some(pos) = saved_scroll.get() else {
                return;
            };
            if let Some(sw) = find_ancestor_scrolled_window(&button) {
                sw.vadjustment().set_value(pos);
                let sw_idle = sw.clone();
                let btn_idle = button.clone();
                glib::idle_add_local_once(move || {
                    btn_idle.grab_focus();
                    sw_idle.vadjustment().set_value(pos);
                    schedule_refocus_own_window();
                });
            }
        });
    }
}

/// Callback interface exposed by editable pages so the main window can dispatch
/// `Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` strictly to the active menu and reset
/// history whenever the menu is switched or reopened.
#[derive(Clone)]
pub struct PageUndoHandle {
    undo_fn: Rc<dyn Fn() -> bool>,
    redo_fn: Rc<dyn Fn() -> bool>,
    reset_fn: Rc<dyn Fn()>,
}

impl PageUndoHandle {
    pub fn new<U, R, X>(undo_fn: U, redo_fn: R, reset_fn: X) -> Self
    where
        U: Fn() -> bool + 'static,
        R: Fn() -> bool + 'static,
        X: Fn() + 'static,
    {
        Self {
            undo_fn: Rc::new(undo_fn),
            redo_fn: Rc::new(redo_fn),
            reset_fn: Rc::new(reset_fn),
        }
    }

    pub fn undo(&self) -> bool {
        (self.undo_fn)()
    }

    pub fn redo(&self) -> bool {
        (self.redo_fn)()
    }

    pub fn reset(&self) {
        (self.reset_fn)();
    }
}

/// Unified page handle returned by every lazy page builder in `kanso-settings`.
pub struct BuiltPage {
    pub root: Widget,
    pub scroller: ScrolledWindow,
    pub undo: Option<PageUndoHandle>,
    pub reload: Option<Rc<dyn Fn()>>,
    /// Named highlightable/scrollable UI targets (cards or rows) within this page,
    /// addressable via `--page <page>#<anchor>` (e.g. `taskbar#clock`).
    pub anchors: HashMap<String, Widget>,
}

impl BuiltPage {
    /// Registers a scrollable/highlightable anchor widget on this page.
    pub fn with_anchor<W: IsA<Widget>>(mut self, id: impl Into<String>, widget: &W) -> Self {
        self.anchors
            .insert(id.into(), widget.upcast_ref::<Widget>().clone());
        self
    }
}

/// Scrolls `scroller` so `target` sits comfortably in view, returning `true` when layout
/// coordinates were ready and applied.
pub fn scroll_to_widget(scroller: &ScrolledWindow, target: &Widget) -> bool {
    let Some(scroll_child) = scroller.child() else {
        return false;
    };
    let content: Widget = match scroll_child.clone().downcast::<Viewport>() {
        Ok(vp) => vp.child().unwrap_or(scroll_child),
        Err(_) => scroll_child,
    };

    let Some((_, y_i32)) = target.translate_coordinates(&content, 0, 0) else {
        return false;
    };

    let adj = scroller.vadjustment();
    let page_size = adj.page_size();
    let upper = adj.upper();
    if page_size <= 1.0 || upper <= 1.0 {
        return false;
    }

    let target_y = y_i32 as f64;
    let target_h = target.allocated_height() as f64;
    let max_val = (upper - page_size).max(0.0);

    let desired = if target_h > 0.0 && target_h < page_size {
        // Place the target comfortably slightly above vertical center (38% down the viewport).
        (target_y - (page_size - target_h) * 0.38).clamp(0.0, max_val)
    } else {
        // Target is taller than viewport: align its top with a small breathing margin.
        (target_y - 16.0).clamp(0.0, max_val)
    };
    adj.set_value(desired);
    true
}

/// Compact Undo / Redo icon buttons and live status label fixed at the bottom of an editable page.
#[derive(Clone)]
pub struct UndoFooter {
    pub undo_btn: Button,
    pub redo_btn: Button,
    pub status_lbl: Label,
}

impl UndoFooter {
    pub fn update_sensitivity(&self, can_undo: bool, can_redo: bool) {
        self.undo_btn.set_sensitive(can_undo);
        self.redo_btn.set_sensitive(can_redo);
    }

    pub fn set_status_ok(&self, text: &str) {
        self.status_lbl
            .style_context()
            .remove_class("kanso-status-warn");
        self.status_lbl.style_context().add_class("kanso-status-ok");
        self.status_lbl.set_text(text);
    }

    pub fn set_status_warn(&self, text: &str) {
        self.status_lbl
            .style_context()
            .remove_class("kanso-status-ok");
        self.status_lbl
            .style_context()
            .add_class("kanso-status-warn");
        self.status_lbl.set_text(text);
    }
}

/// Computes `widget`'s bounding rectangle in `toplevel.window()` coordinates so
/// `gdk::Window::move_to_rect` anchors Wayland `xdg_popup` surfaces accurately even
/// inside scrolled `Viewport`s and CSD windows.
pub(crate) fn widget_rect_in_toplevel_window<W: WidgetExt>(
    widget: &W,
    toplevel: &GtkWindow,
) -> Option<gdk::Rectangle> {
    let alloc = widget.allocation();
    let (mut x, mut y) = if widget.has_window() {
        (0.0, 0.0)
    } else {
        (alloc.x() as f64, alloc.y() as f64)
    };
    let top_gdk = toplevel.window()?;
    let mut cur = widget.window()?;
    while cur != top_gdk {
        let (px, py) = cur.coords_to_parent(x, y);
        x = px;
        y = py;
        cur = cur.parent()?;
    }
    Some(gdk::Rectangle::new(
        x.round() as i32,
        y.round() as i32,
        alloc.width(),
        alloc.height(),
    ))
}

pub(crate) fn set_dropdown_arrow_open(arrow: &Image, open: bool) {
    let icon_name = if open {
        "pan-up-symbolic"
    } else {
        "pan-down-symbolic"
    };
    arrow.set_from_icon_name(Some(icon_name), IconSize::Menu);
    arrow.set_pixel_size(14);
}

type DropdownCallback = Rc<dyn Fn(usize, &str)>;

/// Acrylic `GtkMenu`-backed dropdown button (`xdg_popup` surface) matching Kanso OS
/// windows and context menus, right-aligned to the trigger button with a dynamic up/down
/// arrow indicator and scroll-position preservation.
#[derive(Clone)]
pub struct DropdownButton {
    pub button: ToggleButton,
    label: Label,
    menu: Menu,
    options: Rc<RefCell<Vec<String>>>,
    selected_label: Rc<RefCell<String>>,
    callbacks: Rc<RefCell<Vec<DropdownCallback>>>,
    min_menu_width: Rc<Cell<i32>>,
}

impl DropdownButton {
    pub fn new(options: &[&str], initial_label: &str) -> Self {
        let opts: Vec<String> = options.iter().map(|s| (*s).to_string()).collect();
        let options_rc = Rc::new(RefCell::new(opts));
        let selected_label = Rc::new(RefCell::new(initial_label.to_string()));
        let callbacks: Rc<RefCell<Vec<DropdownCallback>>> = Rc::new(RefCell::new(Vec::new()));
        let min_menu_width = Rc::new(Cell::new(165));

        let button = ToggleButton::new();
        button.set_width_request(155);
        button.set_hexpand(false);
        button.set_halign(Align::End);
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_box = GtkBox::new(Orientation::Horizontal, 8);
        let label = Label::new(Some(initial_label));
        label.set_halign(Align::Start);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let arrow = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
        arrow.set_pixel_size(14);
        btn_box.pack_start(&label, true, true, 0);
        btn_box.pack_end(&arrow, false, false, 0);
        button.add(&btn_box);

        let menu = Menu::new();
        menu.set_reserve_toggle_size(false);
        menu.set_size_request(min_menu_width.get(), -1);
        menu.set_property("rect-anchor-dy", 4i32);
        menu.style_context().add_class("kanso-dropdown-menu");

        rebuild_dropdown_menu_items(
            &menu,
            &options_rc.borrow(),
            initial_label,
            &label,
            &selected_label,
            &callbacks,
        );

        let saved_scroll: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let toggling_guard = Rc::new(Cell::new(false));
        {
            let saved_scroll = saved_scroll.clone();
            let toggling_guard = toggling_guard.clone();
            let arrow = arrow.clone();
            let menu = menu.clone();
            let min_menu_width = min_menu_width.clone();
            button.connect_toggled(move |btn| {
                if toggling_guard.get() {
                    return;
                }
                let open = btn.is_active();
                set_dropdown_arrow_open(&arrow, open);
                if open {
                    let pos = find_ancestor_scrolled_window(btn).map(|sw| sw.vadjustment().value());
                    saved_scroll.set(pos);
                    let target_w = btn.allocated_width().max(min_menu_width.get());
                    menu.set_size_request(target_w, -1);
                    menu.popup_at_widget(
                        btn,
                        gdk::Gravity::SouthEast,
                        gdk::Gravity::NorthEast,
                        None,
                    );
                } else {
                    menu.popdown();
                }
            });
        }
        {
            let saved_scroll = saved_scroll.clone();
            let toggling_guard = toggling_guard.clone();
            let button = button.clone();
            let arrow = arrow.clone();
            menu.connect_deactivate(move |_| {
                set_dropdown_arrow_open(&arrow, false);
                if button.is_active() {
                    toggling_guard.set(true);
                    button.set_active(false);
                    toggling_guard.set(false);
                }
                let Some(pos) = saved_scroll.take() else {
                    schedule_refocus_own_window();
                    return;
                };
                if let Some(sw) = find_ancestor_scrolled_window(&button) {
                    sw.vadjustment().set_value(pos);
                    let sw_idle = sw.clone();
                    let btn_idle = button.clone();
                    glib::idle_add_local_once(move || {
                        btn_idle.grab_focus();
                        sw_idle.vadjustment().set_value(pos);
                        schedule_refocus_own_window();
                    });
                } else {
                    schedule_refocus_own_window();
                }
            });
        }

        Self {
            button,
            label,
            menu,
            options: options_rc,
            selected_label,
            callbacks,
            min_menu_width,
        }
    }

    pub fn set_width(&self, width: i32) {
        self.button.set_width_request(width);
        let menu_w = width.max(165);
        self.min_menu_width.set(menu_w);
        self.menu.set_size_request(menu_w, -1);
    }

    pub fn set_options(&self, new_options: &[String], selected_label: &str) {
        *self.options.borrow_mut() = new_options.to_vec();
        *self.selected_label.borrow_mut() = selected_label.to_string();
        self.label.set_text(selected_label);
        rebuild_dropdown_menu_items(
            &self.menu,
            new_options,
            selected_label,
            &self.label,
            &self.selected_label,
            &self.callbacks,
        );
    }

    pub fn set_label_quiet(&self, text: &str) {
        *self.selected_label.borrow_mut() = text.to_string();
        self.label.set_text(text);
        sync_dropdown_menu_selection(&self.menu, &self.options.borrow(), text);
    }

    pub fn connect_selected<F>(&self, on_select: F)
    where
        F: Fn(usize, &str) + 'static,
    {
        self.callbacks.borrow_mut().push(Rc::new(on_select));
    }
}

fn sync_dropdown_menu_selection(menu: &Menu, options: &[String], selected_label: &str) {
    for (idx, child) in menu.children().into_iter().enumerate() {
        let ctx = child.style_context();
        let is_selected = options
            .get(idx)
            .map(|opt| opt.eq_ignore_ascii_case(selected_label))
            .unwrap_or(false);
        if is_selected {
            ctx.add_class("kanso-dropdown-item-selected");
        } else {
            ctx.remove_class("kanso-dropdown-item-selected");
        }
    }
}

fn rebuild_dropdown_menu_items(
    menu: &Menu,
    options: &[String],
    selected_label: &str,
    button_label: &Label,
    selected_state: &Rc<RefCell<String>>,
    callbacks: &Rc<RefCell<Vec<DropdownCallback>>>,
) {
    for child in menu.children() {
        menu.remove(&child);
    }
    let options_snapshot: Vec<String> = options.to_vec();
    for (idx, opt) in options.iter().enumerate() {
        let item = MenuItem::new();
        item.style_context().add_class("kanso-dropdown-item");
        if opt.eq_ignore_ascii_case(selected_label) {
            item.style_context()
                .add_class("kanso-dropdown-item-selected");
        }
        let item_lbl = Label::new(Some(opt));
        item_lbl.set_halign(Align::Start);
        item_lbl.set_xalign(0.0);
        item_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        item.add(&item_lbl);

        let menu_ref = menu.clone();
        let options_for_sync = options_snapshot.clone();
        let opt_text = opt.clone();
        let button_label = button_label.clone();
        let selected_state = selected_state.clone();
        let callbacks = callbacks.clone();
        item.connect_activate(move |_| {
            *selected_state.borrow_mut() = opt_text.clone();
            button_label.set_text(&opt_text);
            sync_dropdown_menu_selection(&menu_ref, &options_for_sync, &opt_text);
            let cbs: Vec<DropdownCallback> = callbacks.borrow().iter().cloned().collect();
            for cb in cbs {
                cb(idx, &opt_text);
            }
        });

        item.show_all();
        menu.append(&item);
    }
}

/// Searchable Acrylic `xdg_popup`-backed font selector that replaces `GtkComboBoxText`.
///
/// Renders in a real Wayland `xdg_popup` surface so Wayfire applies the same Acrylic Kawase
/// blur shader as windows and context menus, flips its right-side arrow upward while open,
/// always anchors cleanly at row 0, and preserves the enclosing page's scroll offset.
#[derive(Clone)]
pub struct FontPickerButton {
    pub button: ToggleButton,
    label: Label,
    list_box: ListBox,
    selected: Rc<RefCell<String>>,
    items: Rc<RefCell<Vec<String>>>,
    rows_dirty: Rc<Cell<bool>>,
}

impl FontPickerButton {
    pub fn new(fonts: &[String], initial: &str) -> Self {
        let (all_items, initial_selected) = normalize_font_items(fonts, initial);
        let items = Rc::new(RefCell::new(all_items));
        let selected = Rc::new(RefCell::new(initial_selected.clone()));
        let rows_dirty = Rc::new(Cell::new(true));

        let button = ToggleButton::new();
        button.set_width_request(200);
        button.set_hexpand(false);
        button.set_halign(Align::End);
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_content = GtkBox::new(Orientation::Horizontal, 8);
        let label = Label::new(Some(&initial_selected));
        label.set_halign(Align::Start);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let arrow = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
        arrow.set_pixel_size(14);
        btn_content.pack_start(&label, true, true, 0);
        btn_content.pack_end(&arrow, false, false, 0);
        button.add(&btn_content);

        let popup = GtkWindow::new(WindowType::Popup);
        popup.set_type_hint(gdk::WindowTypeHint::PopupMenu);
        popup.set_decorated(false);
        popup.set_resizable(false);
        popup.set_skip_taskbar_hint(true);
        popup.set_skip_pager_hint(true);
        popup.set_app_paintable(true);
        if let Some(visual) = WidgetExt::screen(&popup).and_then(|s| s.rgba_visual()) {
            popup.set_visual(Some(&visual));
        }
        popup.style_context().add_class("popup");
        popup
            .style_context()
            .add_class("kanso-dropdown-popup-window");

        let pop_box = GtkBox::new(Orientation::Vertical, 6);
        pop_box.style_context().add_class("kanso-dropdown-surface");
        pop_box.set_width_request(255);

        let search = SearchEntry::new();
        search.set_placeholder_text(Some("Search fonts..."));
        search.style_context().add_class("kanso-font-search");
        pop_box.pack_start(&search, false, false, 0);

        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(260);
        scroll.style_context().add_class("kanso-font-scroll");

        let list_box = ListBox::new();
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(true);
        list_box.style_context().add_class("kanso-font-list");

        scroll.add(&list_box);
        pop_box.pack_start(&scroll, true, true, 0);
        pop_box.show_all();
        popup.add(&pop_box);

        let saved_scroll: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let toggling_guard = Rc::new(Cell::new(false));

        let close_popup: Rc<dyn Fn()> = {
            let popup = popup.clone();
            let button = button.clone();
            let arrow = arrow.clone();
            let saved_scroll = saved_scroll.clone();
            let toggling_guard = toggling_guard.clone();
            Rc::new(move || {
                if let Some(display) = gdk::Display::default() {
                    if let Some(seat) = display.default_seat() {
                        seat.ungrab();
                    }
                }
                popup.grab_remove();
                popup.hide();
                set_dropdown_arrow_open(&arrow, false);
                if button.is_active() {
                    toggling_guard.set(true);
                    button.set_active(false);
                    toggling_guard.set(false);
                }
                if let Some(pos) = saved_scroll.take() {
                    if let Some(sw) = find_ancestor_scrolled_window(&button) {
                        sw.vadjustment().set_value(pos);
                        let sw_idle = sw.clone();
                        let btn_idle = button.clone();
                        glib::idle_add_local_once(move || {
                            btn_idle.grab_focus();
                            sw_idle.vadjustment().set_value(pos);
                            schedule_refocus_own_window();
                        });
                        return;
                    }
                }
                schedule_refocus_own_window();
            })
        };

        // Live case-insensitive search filtering
        let filter_query = Rc::new(RefCell::new(String::new()));
        {
            let filter_query = filter_query.clone();
            let items = items.clone();
            list_box.set_filter_func(Some(Box::new(move |row| {
                let q = filter_query.borrow();
                if q.is_empty() {
                    return true;
                }
                let idx = row.index();
                if idx >= 0 {
                    let list = items.borrow();
                    if let Some(name) = list.get(idx as usize) {
                        return name.to_ascii_lowercase().contains(q.as_str());
                    }
                }
                true
            })));
        }
        {
            let filter_query = filter_query.clone();
            let list_box = list_box.clone();
            search.connect_search_changed(move |entry| {
                *filter_query.borrow_mut() = entry.text().trim().to_ascii_lowercase();
                list_box.invalidate_filter();
            });
        }

        // Row selection updates button text and closes popup cleanly
        {
            let items = items.clone();
            let selected = selected.clone();
            let label = label.clone();
            let close_popup = close_popup.clone();
            list_box.connect_row_activated(move |_, row| {
                let idx = row.index();
                if idx >= 0 {
                    let chosen = items.borrow().get(idx as usize).cloned();
                    if let Some(name) = chosen {
                        *selected.borrow_mut() = name.clone();
                        label.set_text(&name);
                    }
                }
                close_popup();
            });
        }

        // Dismiss on Escape key
        {
            let close_popup = close_popup.clone();
            popup.connect_key_press_event(move |_, ev| {
                if ev.keyval() == gdk::keys::constants::Escape {
                    close_popup();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Dismiss on click outside the popup frame
        {
            let close_popup = close_popup.clone();
            popup.connect_button_press_event(move |win, ev| {
                let (mut px, mut py) = ev.position();
                let alloc = win.allocation();
                let inside_win = ev
                    .window()
                    .and_then(|ev_win| {
                        win.window().map(|popup_win| {
                            let mut cur = ev_win;
                            while cur != popup_win {
                                let (nx, ny) = cur.coords_to_parent(px, py);
                                px = nx;
                                py = ny;
                                match cur.parent() {
                                    Some(parent) => cur = parent,
                                    None => return false,
                                }
                            }
                            true
                        })
                    })
                    .unwrap_or(false);
                let in_bounds = inside_win
                    && px >= 0.0
                    && py >= 0.0
                    && px <= alloc.width() as f64
                    && py <= alloc.height() as f64;
                if !in_bounds {
                    close_popup();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Dismiss if Wayland compositor cancels the grab (e.g. window switch / Super key)
        {
            let close_popup = close_popup.clone();
            popup.connect_grab_broken_event(move |_, _| {
                close_popup();
                glib::Propagation::Proceed
            });
        }

        // Lazily populate rows on open, anchor xdg_popup below button, grab seat & focus search
        {
            let popup = popup.clone();
            let pop_box = pop_box.clone();
            let arrow = arrow.clone();
            let search = search.clone();
            let scroll = scroll.clone();
            let list_box = list_box.clone();
            let items = items.clone();
            let selected = selected.clone();
            let rows_dirty = rows_dirty.clone();
            let saved_scroll = saved_scroll.clone();
            let toggling_guard = toggling_guard.clone();
            let close_popup = close_popup.clone();
            button.connect_toggled(move |btn| {
                if toggling_guard.get() {
                    return;
                }
                if !btn.is_active() {
                    close_popup();
                    return;
                }

                set_dropdown_arrow_open(&arrow, true);
                let pos = find_ancestor_scrolled_window(btn).map(|sw| sw.vadjustment().value());
                saved_scroll.set(pos);

                let cur = selected.borrow().clone();
                if rows_dirty.replace(false) {
                    rebuild_font_list_rows(&list_box, &items.borrow(), &cur);
                }
                search.set_text("");
                let idx_pos = items
                    .borrow()
                    .iter()
                    .position(|f| f.eq_ignore_ascii_case(&cur));
                if let Some(pos) = idx_pos {
                    if let Some(row) = list_box.row_at_index(pos as i32) {
                        list_box.select_row(Some(&row));
                    }
                    if pos < 5 {
                        scroll.vadjustment().set_value(0.0);
                    }
                } else {
                    scroll.vadjustment().set_value(0.0);
                }

                let target_w = btn.allocated_width().max(255);
                pop_box.set_width_request(target_w);

                if let Some(toplevel) = btn.toplevel().and_then(|w| w.downcast::<GtkWindow>().ok())
                {
                    popup.set_transient_for(Some(&toplevel));
                    popup.realize();
                    if let (Some(popup_gdk), Some(rect)) = (
                        popup.window(),
                        widget_rect_in_toplevel_window(btn, &toplevel),
                    ) {
                        popup_gdk.move_to_rect(
                            &rect,
                            gdk::Gravity::SouthEast,
                            gdk::Gravity::NorthEast,
                            gdk::AnchorHints::FLIP_Y
                                | gdk::AnchorHints::SLIDE_X
                                | gdk::AnchorHints::RESIZE_Y,
                            0,
                            4,
                        );
                    }
                }

                popup.show();
                popup.grab_add();
                if let (Some(popup_gdk), Some(seat)) = (
                    popup.window(),
                    gdk::Display::default().and_then(|d| d.default_seat()),
                ) {
                    let _ = seat.grab(
                        &popup_gdk,
                        gdk::SeatCapabilities::ALL_POINTING | gdk::SeatCapabilities::KEYBOARD,
                        true,
                        None,
                        None,
                        None,
                    );
                }
                search.grab_focus();
            });
        }

        Self {
            button,
            label,
            list_box,
            selected,
            items,
            rows_dirty,
        }
    }

    /// Replaces the available font list (e.g. once background `fc-list` discovery finishes).
    /// Rows are rebuilt immediately only if the popover is already open; otherwise lazily on open.
    pub fn set_items(&self, fonts: &[String]) {
        let cur = self.selected.borrow().clone();
        let (all_items, _) = normalize_font_items(fonts, &cur);
        *self.items.borrow_mut() = all_items;
        if self.button.is_active() {
            self.rows_dirty.set(false);
            rebuild_font_list_rows(&self.list_box, &self.items.borrow(), &cur);
        } else {
            self.rows_dirty.set(true);
        }
    }

    pub fn selected(&self) -> String {
        self.selected.borrow().clone()
    }

    pub fn set_selected_quiet(&self, family: &str) {
        let trimmed = family.trim();
        if trimmed.is_empty() {
            return;
        }
        *self.selected.borrow_mut() = trimmed.to_string();
        self.label.set_text(trimmed);
        let pos = self
            .items
            .borrow()
            .iter()
            .position(|f| f.eq_ignore_ascii_case(trimmed));
        if let Some(pos) = pos {
            if !self.rows_dirty.get() {
                if let Some(row) = self.list_box.row_at_index(pos as i32) {
                    self.list_box.select_row(Some(&row));
                }
            }
        }
    }
}

fn normalize_font_items(fonts: &[String], initial: &str) -> (Vec<String>, String) {
    let mut all_items: Vec<String> = fonts.to_vec();
    let trimmed_initial = initial.trim();
    let initial_selected = if !trimmed_initial.is_empty() {
        if let Some(existing) = all_items
            .iter()
            .find(|f| f.eq_ignore_ascii_case(trimmed_initial))
        {
            existing.clone()
        } else {
            all_items.insert(0, trimmed_initial.to_string());
            trimmed_initial.to_string()
        }
    } else {
        all_items.first().cloned().unwrap_or_default()
    };
    (all_items, initial_selected)
}

fn rebuild_font_list_rows(list_box: &ListBox, items: &[String], selected_name: &str) {
    for child in list_box.children() {
        list_box.remove(&child);
    }
    let mut initial_row: Option<ListBoxRow> = None;
    for fam in items {
        let row = ListBoxRow::new();
        let row_lbl = Label::new(Some(fam));
        row_lbl.set_halign(Align::Start);
        row_lbl.set_xalign(0.0);
        row_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.add(&row_lbl);
        list_box.add(&row);
        if fam.eq_ignore_ascii_case(selected_name) {
            initial_row = Some(row);
        }
    }
    list_box.show_all();
    if let Some(row) = initial_row {
        list_box.select_row(Some(&row));
    }
}

/// Uniform width for all `EditableSlider` horizontal scale tracks so every slider
/// starts and ends on the exact same vertical column across every card and page.
pub const SLIDER_TRACK_WIDTH: i32 = 196;

/// Uniform outer width for all `EditableSlider` value fields (with or without an
/// inline auto-rendered unit suffix such as `%`, `x`, `px`, `ms`, `/s`).
pub const SLIDER_VALUE_FIELD_WIDTH: i32 = 88;

/// A fixed-width numeric input field that auto-renders an optional non-editable unit
/// suffix (`%`, `x`, `px`, `ms`, `/s`, `°`, …) *inside* the field frame on the right.
///
/// Because the outer frame always has the exact same fixed width regardless of whether
/// a unit is present or how wide it is, sibling sliders and value fields stay strictly
/// aligned down every card and page.
#[derive(Clone)]
pub struct NumericValueField {
    pub root: EventBox,
    #[cfg_attr(not(test), allow(dead_code))]
    pub frame: GtkBox,
    pub entry: Entry,
    #[cfg_attr(not(test), allow(dead_code))]
    pub unit_label: Option<Label>,
}

impl NumericValueField {
    pub fn new(unit: Option<&str>, width_px: i32) -> Self {
        let root = EventBox::new();
        root.set_visible_window(false);
        root.set_above_child(false);
        root.set_hexpand(false);
        root.set_valign(Align::Center);
        root.add_events(
            gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::ENTER_NOTIFY_MASK
                | gdk::EventMask::LEAVE_NOTIFY_MASK,
        );
        root.style_context().add_class("kanso-value-field-root");
        disable_scroll_wheel(&root);

        let frame = GtkBox::new(Orientation::Horizontal, 3);
        frame.set_width_request(width_px);
        frame.set_hexpand(false);
        frame.set_valign(Align::Center);
        frame.style_context().add_class("kanso-value-field");

        let entry = Entry::new();
        entry.set_has_frame(false);
        entry.set_width_chars(1);
        entry.set_max_width_chars(1);
        entry.set_alignment(1.0);
        entry.set_hexpand(true);
        entry.set_valign(Align::Center);
        entry.style_context().add_class("kanso-caption-strong");
        entry.style_context().add_class("kanso-monospace");
        entry.style_context().add_class("kanso-value-field-entry");
        disable_scroll_wheel(&entry);

        frame.pack_start(&entry, true, true, 0);

        let unit_label = unit.map(str::trim).filter(|u| !u.is_empty()).map(|u| {
            let lbl = Label::new(Some(u));
            lbl.set_selectable(false);
            lbl.set_can_focus(false);
            lbl.set_halign(Align::End);
            lbl.set_valign(Align::Center);
            lbl.style_context().add_class("kanso-caption");
            lbl.style_context().add_class("kanso-monospace");
            lbl.style_context().add_class("kanso-value-unit");
            frame.pack_end(&lbl, false, false, 0);
            lbl
        });

        root.add(&frame);

        // Mirror focus ring onto the outer frame box whenever the inner entry is focused.
        {
            let frame_ref = frame.clone();
            entry.connect_has_focus_notify(move |e| {
                let ctx = frame_ref.style_context();
                if e.has_focus() {
                    ctx.add_class("kanso-value-field-focused");
                } else {
                    ctx.remove_class("kanso-value-field-focused");
                }
            });
        }

        // Mirror disabled appearance onto the outer frame + inline unit suffix.
        {
            let frame_ref = frame.clone();
            let unit_ref = unit_label.clone();
            entry.connect_sensitive_notify(move |e| {
                let sensitive = e.is_sensitive();
                let ctx = frame_ref.style_context();
                if sensitive {
                    ctx.remove_class("kanso-value-field-disabled");
                } else {
                    ctx.add_class("kanso-value-field-disabled");
                }
                if let Some(lbl) = &unit_ref {
                    lbl.set_sensitive(sensitive);
                }
            });
        }

        // Clicking on the non-editable unit suffix or inner padding focuses the numeric entry.
        {
            let entry_ref = entry.clone();
            root.connect_button_press_event(move |_, ev| {
                if ev.button() == 1 && entry_ref.is_sensitive() {
                    if !entry_ref.has_focus() {
                        entry_ref.grab_focus();
                    }
                    entry_ref.set_position(-1);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        Self {
            root,
            frame,
            entry,
            unit_label,
        }
    }
}

/// Half-width (in logical pixels along the trough) within which dragging a slider
/// snaps onto its default value marker.
pub const SLIDER_DETENT_ENTER_PX: f64 = 4.5;

/// Half-width (in logical pixels along the trough) the pointer must pull past the
/// default value marker to break free once snapped, creating a subtle tactile detent.
pub const SLIDER_DETENT_EXIT_PX: f64 = 7.0;

/// Minimum hit radius (in logical pixels) around the circular slider handle center
/// for right-click-to-default interaction (covers the 20px handle with a 2px margin).
pub const SLIDER_HANDLE_HIT_RADIUS_PX: f64 = 12.0;

/// Returns `true` when `(px, py)` in `GtkScale` widget coordinates lands on the
/// slider's circular handle.
pub fn point_hits_slider_handle(
    px: f64,
    py: f64,
    handle_cx: f64,
    handle_cy: f64,
    slider_span_px: f64,
) -> bool {
    let radius = (slider_span_px * 0.5 + 2.0).max(SLIDER_HANDLE_HIT_RADIUS_PX);
    let dx = px - handle_cx;
    let dy = py - handle_cy;
    dx * dx + dy * dy <= radius * radius
}

/// Computes the exact horizontal X coordinate of a slider's default-value vertical tick
/// inside `GtkScale` widget coordinates (`range_rect.x .. range_rect.x + range_rect.width`).
pub fn default_tick_x(
    range_x: f64,
    range_w: f64,
    min: f64,
    max: f64,
    default_val: f64,
) -> Option<f64> {
    let span = max - min;
    if !span.is_finite() || span <= 0.0 || !range_w.is_finite() || range_w <= 0.0 {
        return None;
    }
    let t = ((default_val.clamp(min, max) - min) / span).clamp(0.0, 1.0);
    Some(range_x + t * range_w)
}

/// Applies subtle magnetic detent hysteresis around `default_val` for pointer drags and
/// trough clicks, returning `(effective_value, is_snapped)`.
pub fn apply_slider_detent(
    raw_val: f64,
    min: f64,
    max: f64,
    default_val: f64,
    track_px: f64,
    currently_snapped: bool,
) -> (f64, bool) {
    let span = max - min;
    let clamped_raw = raw_val.clamp(min, max);
    if !span.is_finite() || span <= 0.0 || !track_px.is_finite() || track_px <= 1.0 {
        return (clamped_raw, false);
    }
    let clamped_def = default_val.clamp(min, max);
    let dist_px = ((clamped_raw - clamped_def).abs() / span) * track_px;
    let threshold_px = if currently_snapped {
        SLIDER_DETENT_EXIT_PX
    } else {
        SLIDER_DETENT_ENTER_PX
    };
    if dist_px <= threshold_px {
        (clamped_def, true)
    } else {
        (clamped_raw, false)
    }
}

fn slider_value_matches_default(val: f64, default_val: f64, min: f64, max: f64) -> bool {
    let eps = ((max - min).abs() * 1e-4).max(1e-6);
    (val - default_val).abs() <= eps
}

type SliderCommitHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// A paired `GtkScale` + directly editable `NumericValueField` (with optional inline
/// non-editable unit suffix) whose slider ignores scroll-wheel and PageUp/PageDown
/// events, optionally renders a subtle vertical default-value tick with a gentle
/// magnetic detent, and stays synced with typed values.
#[derive(Clone)]
pub struct EditableSlider {
    pub title_label: Label,
    pub scale: Scale,
    pub entry: Entry,
    #[cfg_attr(not(test), allow(dead_code))]
    pub value_field: NumericValueField,
    pub min: f64,
    pub max: f64,
    pub display_scale: f64,
    pub decimals: usize,
    internal_sync: Rc<Cell<bool>>,
    committed_val: Rc<Cell<f64>>,
    default_val: Rc<Cell<Option<f64>>>,
    detent_snapped: Rc<Cell<bool>>,
    commit_hook: SliderCommitHook,
}

impl EditableSlider {
    #[allow(clippy::too_many_arguments)]
    pub fn add_row(
        card: &GtkBox,
        title: &str,
        description: &str,
        min: f64,
        max: f64,
        step: f64,
        initial: f64,
        display_scale: f64,
        decimals: usize,
        unit: Option<&str>,
    ) -> Self {
        let quiet = card.style_context().has_class("ku-settings");
        let (row, ctrl, title_label) = if quiet {
            quiet_setting_row_with_label(title, description)
        } else {
            make_setting_row_with_label(title, description)
        };

        let scale = if quiet {
            kanso_ui::range(min, max, step, title)
        } else {
            Scale::with_range(Orientation::Horizontal, min, max, step)
        };
        scale.set_draw_value(false);
        scale.set_width_request(SLIDER_TRACK_WIDTH);
        scale.set_hexpand(false);
        scale.set_valign(Align::Center);
        let clamped = initial.clamp(min, max);
        scale.set_value(clamped);
        disable_scroll_wheel(&scale);

        let default_val: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let detent_snapped: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let commit_hook: SliderCommitHook = Rc::new(RefCell::new(None));

        // Draw a subtle vertical default-value tick behind the trough and handle.
        {
            let default_val = Rc::clone(&default_val);
            scale.connect_draw(move |sc, cr| {
                if let Some(def) = default_val.get() {
                    let rr = sc.range_rect();
                    if let Some(tx) =
                        default_tick_x(rr.x() as f64, rr.width() as f64, min, max, def)
                    {
                        let alloc = sc.allocation();
                        let cy = rr.y() as f64 + rr.height() as f64 * 0.5;
                        let half_h = (alloc.height() as f64 * 0.5 - 5.0).clamp(8.0, 12.0);
                        let at_default = slider_value_matches_default(sc.value(), def, min, max);
                        let fg = sc.style_context().color(StateFlags::NORMAL);
                        let mut alpha = if at_default { 0.44 } else { 0.30 };
                        if !sc.is_sensitive() {
                            alpha *= 0.45;
                        }
                        let x = tx.round() + 0.5;
                        let y0 = (cy - half_h).round();
                        let y1 = (cy + half_h).round();

                        let _ = cr.save();
                        cr.set_line_width(1.0);
                        cr.set_line_cap(cairo::LineCap::Round);
                        cr.set_source_rgba(fg.red(), fg.green(), fg.blue(), alpha);
                        cr.move_to(x, y0);
                        cr.line_to(x, y1);
                        let _ = cr.stroke();
                        let _ = cr.restore();
                    }
                }
                glib::Propagation::Proceed
            });
        }

        // Right-clicking directly on the slider handle resets to its default value;
        // left-clicking initializes whether the drag started already parked on the detent.
        {
            let default_val = Rc::clone(&default_val);
            let detent_snapped = Rc::clone(&detent_snapped);
            let commit_hook = Rc::clone(&commit_hook);
            scale.connect_button_press_event(move |sc, ev| {
                if ev.button() == 3 && sc.is_sensitive() {
                    if let Some(def) = default_val.get() {
                        let rr = sc.range_rect();
                        let (s0, s1) = sc.slider_range();
                        let slider_span = (s1 - s0).max(0) as f64;
                        let handle_cx = if s1 > s0 {
                            (s0 + s1) as f64 * 0.5
                        } else if let Some(cx) =
                            default_tick_x(rr.x() as f64, rr.width() as f64, min, max, sc.value())
                        {
                            cx
                        } else {
                            return glib::Propagation::Proceed;
                        };
                        let handle_cy = rr.y() as f64 + rr.height() as f64 * 0.5;
                        let (px, py) = ev.position();
                        if point_hits_slider_handle(px, py, handle_cx, handle_cy, slider_span) {
                            if ev.event_type() == gdk::EventType::ButtonPress {
                                detent_snapped.set(true);
                                if (sc.value() - def).abs() > 1e-12 {
                                    sc.set_value(def);
                                }
                                if let Some(commit) = commit_hook.borrow().as_ref().cloned() {
                                    commit();
                                }
                            }
                            return glib::Propagation::Stop;
                        }
                    }
                    return glib::Propagation::Proceed;
                }
                let on_default = default_val
                    .get()
                    .is_some_and(|def| slider_value_matches_default(sc.value(), def, min, max));
                detent_snapped.set(on_default);
                glib::Propagation::Proceed
            });
        }
        {
            let detent_snapped = Rc::clone(&detent_snapped);
            scale.connect_button_release_event(move |_, _| {
                detent_snapped.set(false);
                glib::Propagation::Proceed
            });
        }

        // Apply subtle magnetic detent around the default value during pointer drag/click
        // (leaving keyboard arrows and direct numeric entry completely free).
        {
            let default_val = Rc::clone(&default_val);
            let detent_snapped = Rc::clone(&detent_snapped);
            scale.connect_change_value(move |sc, scroll, raw_val| {
                if scroll != ScrollType::Jump {
                    detent_snapped.set(false);
                    return glib::Propagation::Proceed;
                }
                let Some(def) = default_val.get() else {
                    return glib::Propagation::Proceed;
                };
                let rr_w = sc.range_rect().width() as f64;
                let track_px = if rr_w > 1.0 {
                    rr_w
                } else {
                    (sc.allocated_width() as f64 - 24.0).max(1.0)
                };
                let (snapped_val, now_snapped) =
                    apply_slider_detent(raw_val, min, max, def, track_px, detent_snapped.get());
                detent_snapped.set(now_snapped);
                if now_snapped {
                    if (sc.value() - snapped_val).abs() > 1e-12 {
                        sc.set_value(snapped_val);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }

        // Prevent PageUp/PageDown on focused sliders from changing values;
        // the window-level handler scrolls the page instead.
        scale.connect_key_press_event(|_, ev| {
            let k = ev.keyval();
            if k == gdk::keys::constants::Page_Up
                || k == gdk::keys::constants::Page_Down
                || k == gdk::keys::constants::KP_Page_Up
                || k == gdk::keys::constants::KP_Page_Down
            {
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });

        let value_field = NumericValueField::new(unit, SLIDER_VALUE_FIELD_WIDTH);
        let entry = value_field.entry.clone();

        let slider = Self {
            title_label,
            scale: scale.clone(),
            entry: entry.clone(),
            value_field: value_field.clone(),
            min,
            max,
            display_scale,
            decimals,
            internal_sync: Rc::new(Cell::new(false)),
            committed_val: Rc::new(Cell::new(clamped)),
            default_val,
            detent_snapped,
            commit_hook,
        };
        entry.set_text(&slider.format_display(clamped));

        ctrl.pack_start(&scale, false, false, 0);
        ctrl.pack_start(&value_field.root, false, false, 0);
        card.pack_start(&row, false, false, 0);
        slider
    }

    pub fn with_default(self, default: f64) -> Self {
        self.set_default_value(Some(default));
        self
    }

    pub fn set_title(&self, title: &str) {
        self.title_label.set_text(title);
    }

    pub fn set_default_value(&self, default: Option<f64>) {
        let clamped = default.map(|d| d.clamp(self.min, self.max));
        self.default_val.set(clamped);
        self.detent_snapped.set(false);
        self.scale.queue_draw();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn default_value(&self) -> Option<f64> {
        self.default_val.get()
    }

    /// Resets the slider to its configured default value (if any), updating the
    /// numeric readout and firing any registered `connect_changed` / `connect_committed`
    /// callback.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset_to_default(&self) -> bool {
        let Some(def) = self.default_val.get() else {
            return false;
        };
        self.detent_snapped.set(true);
        if (self.scale.value() - def).abs() > 1e-12 {
            self.scale.set_value(def);
        }
        if let Some(commit) = self.commit_hook.borrow().as_ref().cloned() {
            commit();
        }
        true
    }

    pub fn format_display(&self, internal_val: f64) -> String {
        format_numeric_value(internal_val, self.display_scale, self.decimals)
    }

    pub fn parse_display(&self, raw: &str) -> Option<f64> {
        parse_numeric_input(raw, self.min, self.max, self.display_scale)
    }

    pub fn set_value_quiet(&self, internal_val: f64) {
        let clamped = internal_val.clamp(self.min, self.max);
        self.internal_sync.set(true);
        self.scale.set_value(clamped);
        self.entry.set_text(&self.format_display(clamped));
        self.committed_val.set(clamped);
        self.internal_sync.set(false);
    }

    /// Invokes `on_commit` only once the user finishes adjusting the slider:
    /// on mouse button release after dragging/clicking the scale, on keyboard
    /// key release after nudging the scale, or on Enter / focus-out in the text
    /// entry. While dragging, the numeric readout still updates smoothly in real time.
    pub fn connect_committed<F>(&self, on_commit: F)
    where
        F: Fn(f64) + 'static,
    {
        let on_commit = Rc::new(on_commit);

        // Keep numeric entry live while dragging without invoking `on_commit`
        {
            let this = self.clone();
            self.scale.connect_value_changed(move |scale| {
                let v = scale.value().clamp(this.min, this.max);
                if this.internal_sync.get() {
                    return;
                }
                this.internal_sync.set(true);
                this.entry.set_text(&this.format_display(v));
                this.internal_sync.set(false);
            });
        }

        let maybe_commit_scale: Rc<dyn Fn()> = {
            let this = self.clone();
            let on_commit = on_commit.clone();
            Rc::new(move || {
                if this.internal_sync.get() {
                    return;
                }
                let v = this.scale.value().clamp(this.min, this.max);
                if (v - this.committed_val.get()).abs() > 1e-9 {
                    this.committed_val.set(v);
                    on_commit(v);
                }
            })
        };
        *self.commit_hook.borrow_mut() = Some(Rc::clone(&maybe_commit_scale));

        // Mouse release on scale: defer to idle so GTK finishes trough-click value updates first
        {
            let commit = maybe_commit_scale.clone();
            self.scale.connect_button_release_event(move |_, _| {
                let commit = commit.clone();
                glib::idle_add_local_once(move || commit());
                glib::Propagation::Proceed
            });
        }

        // Keyboard adjustment on focused scale: commit when arrow/home/end key is released
        {
            let commit = maybe_commit_scale;
            self.scale.connect_key_release_event(move |_, _| {
                commit();
                glib::Propagation::Proceed
            });
        }

        // Direct text entry commit (Enter or focus-out)
        let commit_entry = {
            let this = self.clone();
            let on_commit = on_commit.clone();
            Rc::new(move |entry: &Entry| {
                if this.internal_sync.get() {
                    return;
                }
                let raw = entry.text();
                match this.parse_display(&raw) {
                    Some(parsed) => {
                        this.internal_sync.set(true);
                        this.scale.set_value(parsed);
                        entry.set_text(&this.format_display(parsed));
                        this.internal_sync.set(false);
                        if (parsed - this.committed_val.get()).abs() > 1e-9 {
                            this.committed_val.set(parsed);
                            on_commit(parsed);
                        }
                    }
                    None => {
                        let current = this.scale.value();
                        this.internal_sync.set(true);
                        entry.set_text(&this.format_display(current));
                        this.internal_sync.set(false);
                    }
                }
            })
        };

        {
            let commit = commit_entry.clone();
            self.entry.connect_activate(move |e| commit(e));
        }
        {
            let commit = commit_entry;
            self.entry.connect_focus_out_event(move |e, _| {
                commit(e);
                glib::Propagation::Proceed
            });
        }
    }

    pub fn connect_changed<F>(&self, on_change: F)
    where
        F: Fn(f64) + 'static,
    {
        let on_change = Rc::new(on_change);

        // Slider drag -> update text entry + notify caller
        {
            let this = self.clone();
            let on_change = on_change.clone();
            self.scale.connect_value_changed(move |scale| {
                let v = scale.value().clamp(this.min, this.max);
                if this.internal_sync.get() {
                    return;
                }
                this.internal_sync.set(true);
                this.entry.set_text(&this.format_display(v));
                this.internal_sync.set(false);
                on_change(v);
            });
        }

        // Helper to commit typed text from the entry (Enter or focus-out)
        let commit_entry = {
            let this = self.clone();
            let on_change = on_change.clone();
            Rc::new(move |entry: &Entry| {
                if this.internal_sync.get() {
                    return;
                }
                let raw = entry.text();
                match this.parse_display(&raw) {
                    Some(parsed) => {
                        let prev = this.scale.value();
                        this.internal_sync.set(true);
                        this.scale.set_value(parsed);
                        entry.set_text(&this.format_display(parsed));
                        this.internal_sync.set(false);
                        if (parsed - prev).abs() > 1e-9 {
                            on_change(parsed);
                        }
                    }
                    None => {
                        let current = this.scale.value();
                        this.internal_sync.set(true);
                        entry.set_text(&this.format_display(current));
                        this.internal_sync.set(false);
                    }
                }
            })
        };

        {
            let commit = commit_entry.clone();
            self.entry.connect_activate(move |e| commit(e));
        }
        {
            let commit = commit_entry;
            self.entry.connect_focus_out_event(move |e, _| {
                commit(e);
                glib::Propagation::Proceed
            });
        }
    }
}

pub fn format_numeric_value(internal_val: f64, display_scale: f64, decimals: usize) -> String {
    let shown = internal_val * display_scale;
    if decimals == 0 {
        format!("{}", shown.round() as i64)
    } else {
        format!("{:.*}", decimals, shown)
    }
}

pub fn parse_numeric_input(raw: &str, min: f64, max: f64, display_scale: f64) -> Option<f64> {
    let mut s = raw.trim();
    for suffix in ["px", "ms", "/s", "%", "x", "X", "°"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim();
            break;
        }
    }
    let parsed: f64 = s.parse().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    Some((parsed / display_scale).clamp(min, max))
}

/// Uniform maximum inner content column width shared by every `kanso-settings` page
/// and undo footer so label-to-control eye distance stays compact on wide/maximized windows
/// and never dynamically changes across pages.
pub const MAX_PAGE_CONTENT_WIDTH: i32 = 640;

/// Horizontal breathing margin around the clamped content column inside the scrollable pane
/// (matching the `24px` horizontal padding of `.kanso-undo-footer` for exact edge alignment).
pub const PAGE_HORIZONTAL_MARGIN: i32 = 24;

/// Computes the child allocation width for [`KansoClamp`]: shrinks responsively below
/// `max_width`, stops growing once `available_width` reaches `max_width`, and respects
/// `min_child_width` whenever the available space can accommodate it.
pub fn clamp_allocation_width(available_width: i32, min_child_width: i32, max_width: i32) -> i32 {
    if available_width <= 0 {
        return 0;
    }
    let cap = max_width.max(1);
    let clamped = available_width.min(cap);
    if min_child_width <= available_width {
        clamped.max(min_child_width.max(0))
    } else {
        available_width
    }
}

mod kanso_clamp {
    use super::clamp_allocation_width;
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{Allocation, Bin, SizeRequestMode};
    use std::cell::Cell;

    #[derive(Default)]
    pub struct KansoClampInner {
        pub(super) max_width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for KansoClampInner {
        const NAME: &'static str = "KansoSettingsClamp";
        type Type = super::KansoClamp;
        type ParentType = Bin;
    }

    impl ObjectImpl for KansoClampInner {}

    impl WidgetImpl for KansoClampInner {
        fn request_mode(&self) -> SizeRequestMode {
            SizeRequestMode::HeightForWidth
        }

        fn preferred_width(&self) -> (i32, i32) {
            let Some(child) = self.obj().child().filter(|c| c.get_visible()) else {
                return (0, 0);
            };
            let (min_w, nat_w) = child.preferred_width();
            let max_w = self.max_width.get().max(1);
            let nat = nat_w.min(max_w).max(min_w);
            (min_w, nat)
        }

        fn preferred_width_for_height(&self, _height: i32) -> (i32, i32) {
            self.preferred_width()
        }

        fn preferred_height(&self) -> (i32, i32) {
            let Some(child) = self.obj().child().filter(|c| c.get_visible()) else {
                return (0, 0);
            };
            child.preferred_height()
        }

        fn preferred_height_for_width(&self, width: i32) -> (i32, i32) {
            let Some(child) = self.obj().child().filter(|c| c.get_visible()) else {
                return (0, 0);
            };
            let (min_w, _) = child.preferred_width();
            let clamped_w = clamp_allocation_width(width, min_w, self.max_width.get());
            child.preferred_height_for_width(clamped_w)
        }

        fn size_allocate(&self, allocation: &Allocation) {
            let obj = self.obj();
            obj.set_allocation(allocation);

            let mut clip = *allocation;
            if let Some(child) = obj.child().filter(|c| c.get_visible()) {
                let (min_w, _) = child.preferred_width();
                let child_w =
                    clamp_allocation_width(allocation.width(), min_w, self.max_width.get());
                let offset_x = (allocation.width() - child_w).max(0) / 2;
                let child_alloc = Allocation::new(
                    allocation.x() + offset_x,
                    allocation.y(),
                    child_w,
                    allocation.height(),
                );
                child.size_allocate(&child_alloc);
                clip = clip.union(&child.clip());
            }
            obj.set_clip(&clip);
        }
    }

    impl ContainerImpl for KansoClampInner {}
    impl BinImpl for KansoClampInner {}
}

glib::wrapper! {
    /// Responsive GTK3 width-clamping container (pure GTK3 `Bin`, zero `libadwaita` dependency)
    /// that shrinks below `max_width` and horizontally centers its child at `max_width` once
    /// the allocated width exceeds it.
    pub struct KansoClamp(ObjectSubclass<kanso_clamp::KansoClampInner>)
        @extends gtk::Bin, gtk::Container, gtk::Widget,
        @implements gtk::Buildable;
}

impl KansoClamp {
    pub fn new(max_width: i32) -> Self {
        let clamp: Self = glib::Object::new();
        clamp.imp().max_width.set(max_width.max(1));
        clamp.set_hexpand(true);
        clamp.set_halign(Align::Fill);
        clamp
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn max_width(&self) -> i32 {
        self.imp().max_width.get()
    }
}

/// Creates a scrollable right-hand settings page container with a title, subtitle, and uniformly
/// clamped content column (`MAX_PAGE_CONTENT_WIDTH`).
pub fn make_page_scaffold(title: &str, subtitle: &str) -> (ScrolledWindow, GtkBox) {
    let scrolled = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scrolled.set_policy(PolicyType::Automatic, PolicyType::Automatic);
    scrolled.set_propagate_natural_width(false);
    scrolled.set_hexpand(true);
    scrolled.set_vexpand(true);
    scrolled.style_context().add_class("kanso-content-pane");

    let clamp = KansoClamp::new(MAX_PAGE_CONTENT_WIDTH);
    clamp.set_margin_start(PAGE_HORIZONTAL_MARGIN);
    clamp.set_margin_end(PAGE_HORIZONTAL_MARGIN);
    clamp.set_vexpand(true);

    let outer = GtkBox::new(Orientation::Vertical, 16);
    outer.set_margin_top(24);
    outer.set_margin_bottom(28);
    outer.set_hexpand(true);

    let header = GtkBox::new(Orientation::Vertical, 4);
    let title_lbl = Label::new(Some(title));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_line_wrap(true);
    title_lbl.style_context().add_class("kanso-page-title");
    header.pack_start(&title_lbl, false, false, 0);

    if !subtitle.trim().is_empty() {
        let sub_lbl = Label::new(Some(subtitle));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_line_wrap(true);
        sub_lbl.set_xalign(0.0);
        sub_lbl.style_context().add_class("kanso-caption");
        sub_lbl.style_context().add_class("kanso-page-subtitle");
        header.pack_start(&sub_lbl, false, false, 0);
    }
    if !title.is_empty() || !subtitle.is_empty() {
        outer.pack_start(&header, false, false, 4);
    }

    clamp.add(&outer);
    scrolled.add(&clamp);
    // Detach GTK3's automatic focus-yank scroll adjustment on the viewport using a disconnected
    // dummy adjustment so closing popovers or focusing controls never jumps the page to the top.
    if let Some(child) = scrolled.child() {
        if let Ok(vp) = child.downcast::<Viewport>() {
            let detached = gtk::Adjustment::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            vp.set_focus_vadjustment(&detached);
        }
    }
    (scrolled, outer)
}

/// Creates a scrollable page paired with a slim, always-visible fixed bottom bar
/// housing compact Undo/Redo icon buttons and live status text.
pub fn make_page_scaffold_with_undo(
    title: &str,
    subtitle: &str,
    initial_status: &str,
) -> (GtkBox, ScrolledWindow, GtkBox, UndoFooter) {
    let container = GtkBox::new(Orientation::Vertical, 0);
    container.set_hexpand(true);
    container.set_vexpand(true);

    let (scrolled, body) = make_page_scaffold(title, subtitle);

    let footer_bar = GtkBox::new(Orientation::Horizontal, 0);
    footer_bar.set_hexpand(true);
    footer_bar.style_context().add_class("kanso-undo-footer");

    let footer_clamp = KansoClamp::new(MAX_PAGE_CONTENT_WIDTH);
    let footer_inner = GtkBox::new(Orientation::Horizontal, 8);
    footer_inner.set_hexpand(true);

    let status_lbl = Label::new(Some(initial_status));
    status_lbl.set_halign(Align::Start);
    status_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status_lbl.style_context().add_class("kanso-caption");
    status_lbl.style_context().add_class("kanso-status-ok");

    let btn_box = GtkBox::new(Orientation::Horizontal, 4);
    btn_box.set_valign(Align::Center);

    let undo_btn = kanso_ui::icon_button("edit-undo-symbolic", "Undo (Ctrl+Z)");
    let redo_btn = kanso_ui::icon_button("edit-redo-symbolic", "Redo (Ctrl+Shift+Z / Ctrl+Y)");
    for button in [&undo_btn, &redo_btn] {
        button.set_sensitive(false);
        button.set_focus_on_click(false);
    }

    btn_box.pack_start(&undo_btn, false, false, 0);
    btn_box.pack_start(&redo_btn, false, false, 0);

    footer_inner.pack_start(&status_lbl, true, true, 0);
    footer_inner.pack_end(&btn_box, false, false, 0);
    footer_clamp.add(&footer_inner);
    footer_bar.pack_start(&footer_clamp, true, true, 0);

    container.pack_start(&scrolled, true, true, 0);
    container.pack_end(&footer_bar, false, false, 0);

    let footer = UndoFooter {
        undo_btn,
        redo_btn,
        status_lbl,
    };
    (container, scrolled, body, footer)
}

/// Creates a rounded Acrylic card with a bold section title.
pub fn make_card(title: &str, subtitle: Option<&str>) -> GtkBox {
    let card = GtkBox::new(Orientation::Vertical, 12);
    card.style_context().add_class("kanso-card");

    let heading = Label::new(Some(title));
    heading.set_halign(Align::Start);
    heading.set_xalign(0.0);
    heading.set_line_wrap(true);
    heading.style_context().add_class("kanso-subheading");
    heading.style_context().add_class("kanso-card-title");
    card.pack_start(&heading, false, false, 0);

    if let Some(sub) = subtitle {
        if !sub.trim().is_empty() {
            let sub_lbl = Label::new(Some(sub));
            sub_lbl.set_halign(Align::Start);
            sub_lbl.set_line_wrap(true);
            sub_lbl.set_xalign(0.0);
            sub_lbl.style_context().add_class("kanso-caption");
            sub_lbl.style_context().add_class("kanso-muted");
            card.pack_start(&sub_lbl, false, false, 0);
        }
    }

    card
}

/// Inserts a subtle horizontal separator between related groups inside a card.
pub fn add_card_separator(card: &GtkBox) {
    let sep = Separator::new(Orientation::Horizontal);
    sep.style_context().add_class("kanso-card-sep");
    card.pack_start(&sep, false, false, 2);
}

/// CSS class toggled on a setting's label while any of its associated interactive controls
/// is hovered, pressed/dragged, open (dropdown/popover/recorder), or focused for text editing.
pub const SETTING_TITLE_ACTIVE_CLASS: &str = "kanso-setting-title-active";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ControlInteractState {
    hovered: bool,
    pressed: bool,
    focused_editable: bool,
    popup_or_toggle_open: bool,
    gtk_prelight_or_active: bool,
}

impl ControlInteractState {
    fn is_highlighted(self, sensitive: bool) -> bool {
        sensitive
            && (self.hovered
                || self.pressed
                || self.focused_editable
                || self.popup_or_toggle_open
                || self.gtk_prelight_or_active)
    }

    fn clear_transient(&mut self) {
        self.hovered = false;
        self.pressed = false;
        self.gtk_prelight_or_active = false;
    }

    fn clear_all(&mut self) {
        self.clear_transient();
        self.focused_editable = false;
        self.popup_or_toggle_open = false;
    }
}

#[derive(Default)]
struct HighlightGroupState {
    next_id: u64,
    active_widgets: HashMap<u64, bool>,
    attached_ptrs: HashSet<usize>,
}

struct HighlightGroup {
    label: glib::WeakRef<Label>,
    state: RefCell<HighlightGroupState>,
}

impl HighlightGroup {
    fn new(label: &Label) -> Rc<Self> {
        Rc::new(Self {
            label: label.downgrade(),
            state: RefCell::new(HighlightGroupState::default()),
        })
    }

    fn claim_widget_ptr(&self, ptr: usize) -> bool {
        self.state.borrow_mut().attached_ptrs.insert(ptr)
    }

    fn release_widget_ptr(&self, ptr: usize) {
        self.state.borrow_mut().attached_ptrs.remove(&ptr);
    }

    fn alloc_slot(&self) -> u64 {
        let mut st = self.state.borrow_mut();
        st.next_id = st.next_id.wrapping_add(1);
        let id = st.next_id;
        st.active_widgets.insert(id, false);
        id
    }

    fn set_slot_active(&self, id: u64, active: bool) {
        let any_active = {
            let mut st = self.state.borrow_mut();
            if let Some(entry) = st.active_widgets.get_mut(&id) {
                *entry = active;
            }
            st.active_widgets.values().any(|&v| v)
        };
        self.apply_label_class(any_active);
    }

    fn remove_slot(&self, id: u64, ptr: usize) {
        let any_active = {
            let mut st = self.state.borrow_mut();
            st.active_widgets.remove(&id);
            st.attached_ptrs.remove(&ptr);
            st.active_widgets.values().any(|&v| v)
        };
        self.apply_label_class(any_active);
    }

    fn apply_label_class(&self, active: bool) {
        if let Some(lbl) = self.label.upgrade() {
            let ctx = lbl.style_context();
            if active {
                ctx.add_class(SETTING_TITLE_ACTIVE_CLASS);
            } else {
                ctx.remove_class(SETTING_TITLE_ACTIVE_CLASS);
            }
        }
    }
}

fn is_interactive_setting_control(widget: &Widget) -> bool {
    widget.is::<Switch>()
        || widget.is::<Range>()
        || widget.is::<Entry>()
        || widget.is::<Button>()
        || widget.is::<ComboBox>()
        || widget.is::<TextView>()
        || (widget.is::<DrawingArea>()
            && widget
                .events()
                .intersects(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::ENTER_NOTIFY_MASK))
}

fn attach_highlight_widget_tree(group: &Rc<HighlightGroup>, widget: &Widget) {
    if is_interactive_setting_control(widget) {
        attach_highlight_control(group, widget);
        return;
    }

    if widget.is::<EventBox>() && widget.style_context().has_class("kanso-value-field-root") {
        attach_highlight_control(group, widget);
        if let Some(container) = widget.downcast_ref::<Container>() {
            for child in container.children() {
                attach_highlight_widget_tree(group, &child);
            }
        }
        return;
    }

    if let Some(container) = widget.downcast_ref::<Container>() {
        let ptr = widget.as_ptr() as usize;
        if !group.claim_widget_ptr(ptr) {
            return;
        }
        let scan_children: Rc<dyn Fn(&Container)> = {
            let group = Rc::clone(group);
            Rc::new(move |c: &Container| {
                for child in c.children() {
                    attach_highlight_widget_tree(&group, &child);
                }
            })
        };
        scan_children(container);

        // `GtkBox::pack_start` / `pack_end` and `Grid::attach` do NOT emit `GtkContainer::add`
        // in GTK3, so also scan on `show`, `realize`, `map`, and `size-allocate` (deduped in O(1)
        // per child via `claim_widget_ptr`).
        {
            let group = Rc::clone(group);
            container.connect_add(move |_, child| {
                attach_highlight_widget_tree(&group, child);
            });
        }
        {
            let scan = Rc::clone(&scan_children);
            widget.connect_show(move |w| {
                if let Some(c) = w.downcast_ref::<Container>() {
                    scan(c);
                }
            });
        }
        {
            let scan = Rc::clone(&scan_children);
            widget.connect_realize(move |w| {
                if let Some(c) = w.downcast_ref::<Container>() {
                    scan(c);
                }
            });
        }
        {
            let scan = Rc::clone(&scan_children);
            widget.connect_map(move |w| {
                if let Some(c) = w.downcast_ref::<Container>() {
                    scan(c);
                }
            });
        }
        {
            let scan = Rc::clone(&scan_children);
            widget.connect_size_allocate(move |w, _| {
                if let Some(c) = w.downcast_ref::<Container>() {
                    scan(c);
                }
            });
        }
        {
            let group = Rc::clone(group);
            widget.connect_destroy(move |_| {
                group.release_widget_ptr(ptr);
            });
        }
    }
}

fn attach_highlight_control(group: &Rc<HighlightGroup>, widget: &Widget) {
    let ptr = widget.as_ptr() as usize;
    if !group.claim_widget_ptr(ptr) {
        return;
    }

    widget.add_events(
        gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK,
    );

    let slot_id = group.alloc_slot();
    let is_editable = widget.is::<Entry>() || widget.is::<TextView>();
    let is_popup_toggle = widget.is::<ToggleButton>() && !widget.is::<CheckButton>();

    let init_flags = widget.state_flags();
    let init_state = ControlInteractState {
        hovered: false,
        pressed: false,
        focused_editable: is_editable && widget.has_focus(),
        popup_or_toggle_open: if is_popup_toggle {
            widget
                .downcast_ref::<ToggleButton>()
                .is_some_and(ToggleButtonExt::is_active)
        } else if let Some(cb) = widget.downcast_ref::<ComboBox>() {
            cb.is_popup_shown()
        } else {
            false
        },
        gtk_prelight_or_active: init_flags.contains(StateFlags::PRELIGHT)
            || init_flags.contains(StateFlags::ACTIVE),
    };
    let ctrl_state = Rc::new(Cell::new(init_state));

    let sync_state: Rc<dyn Fn(&Widget)> = {
        let group = Rc::clone(group);
        let ctrl_state = Rc::clone(&ctrl_state);
        Rc::new(move |w: &Widget| {
            let active = ctrl_state.get().is_highlighted(w.is_sensitive());
            group.set_slot_active(slot_id, active);
        })
    };
    sync_state(widget);

    // Hover tracking (enter / leave, preserving hover across internal Entry/SpinButton subwindows)
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_enter_notify_event(move |w, _| {
            let mut st = ctrl_state.get();
            st.hovered = true;
            ctrl_state.set(st);
            sync(w);
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_leave_notify_event(move |w, ev| {
            if ev.detail() == gdk::NotifyType::Inferior && ev.mode() == gdk::CrossingMode::Normal {
                return glib::Propagation::Proceed;
            }
            let mut st = ctrl_state.get();
            st.hovered = false;
            ctrl_state.set(st);
            sync(w);
            glib::Propagation::Proceed
        });
    }

    // Click / press / drag tracking
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_button_press_event(move |w, _| {
            let mut st = ctrl_state.get();
            st.pressed = true;
            ctrl_state.set(st);
            sync(w);
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_button_release_event(move |w, _| {
            let mut st = ctrl_state.get();
            st.pressed = false;
            ctrl_state.set(st);
            sync(w);
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_grab_broken_event(move |w, _| {
            let mut st = ctrl_state.get();
            st.pressed = false;
            ctrl_state.set(st);
            sync(w);
            glib::Propagation::Proceed
        });
    }
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_grab_notify(move |w, was_grabbed| {
            if !was_grabbed {
                let mut st = ctrl_state.get();
                st.clear_transient();
                ctrl_state.set(st);
                sync(w);
            }
        });
    }

    // GTK PRELIGHT / ACTIVE state flags
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_state_flags_changed(move |w, _| {
            let flags = w.state_flags();
            let mut st = ctrl_state.get();
            st.gtk_prelight_or_active =
                flags.contains(StateFlags::PRELIGHT) || flags.contains(StateFlags::ACTIVE);
            ctrl_state.set(st);
            sync(w);
        });
    }

    // Sensitivity changes (insensitive controls never highlight)
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_sensitive_notify(move |w| {
            if !w.is_sensitive() {
                let mut st = ctrl_state.get();
                st.clear_all();
                ctrl_state.set(st);
            }
            sync(w);
        });
    }

    // Value fields (Entry / SpinButton / SearchEntry / TextView): stay highlighted while focused
    if is_editable {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_has_focus_notify(move |w| {
            let mut st = ctrl_state.get();
            st.focused_editable = w.has_focus();
            ctrl_state.set(st);
            sync(w);
        });
    }

    // Dropdown / Popover / Shortcut-recorder ToggleButtons & MenuButtons: stay highlighted while open
    if is_popup_toggle {
        if let Some(tb) = widget.downcast_ref::<ToggleButton>() {
            let ctrl_state = Rc::clone(&ctrl_state);
            let sync = Rc::clone(&sync_state);
            tb.connect_toggled(move |btn| {
                let mut st = ctrl_state.get();
                st.popup_or_toggle_open = btn.is_active();
                if !btn.is_active() {
                    st.pressed = false;
                }
                ctrl_state.set(st);
                sync(btn.upcast_ref());
            });
        }
    } else if let Some(cb) = widget.downcast_ref::<ComboBox>() {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        cb.connect_popup_shown_notify(move |combo| {
            let mut st = ctrl_state.get();
            st.popup_or_toggle_open = combo.is_popup_shown();
            ctrl_state.set(st);
            sync(combo.upcast_ref());
        });
    }

    // Clear stale highlight when widget is hidden, page-switched, or destroyed
    {
        let ctrl_state = Rc::clone(&ctrl_state);
        let sync = Rc::clone(&sync_state);
        widget.connect_unmap(move |w| {
            let mut st = ctrl_state.get();
            st.clear_all();
            ctrl_state.set(st);
            sync(w);
        });
    }
    {
        let group = Rc::clone(group);
        widget.connect_destroy(move |_| {
            group.remove_slot(slot_id, ptr);
        });
    }
}

/// Highlights `label` with the system accent color (`@kanso_accent`) whenever any interactive
/// control inside `interactive_root` (including controls packed later or dynamically rebuilt)
/// is hovered, clicked/dragged, open (dropdown/popover), or focused for value entry.
pub fn bind_setting_label_highlight<W: IsA<Widget>>(label: &Label, interactive_root: &W) {
    bind_setting_label_highlights(label, &[interactive_root.upcast_ref()]);
}

/// Highlights `label` with the system accent color (`@kanso_accent`) across multiple control
/// widgets or containers sharing a single coordinated highlight state.
pub fn bind_setting_label_highlights(label: &Label, interactive_roots: &[&Widget]) {
    let group = HighlightGroup::new(label);
    for root in interactive_roots {
        attach_highlight_widget_tree(&group, root);
    }
}

/// Creates a clean horizontal key/description + control row inside a card.
/// Omits the description label completely when `description` is empty.
///
/// Automatically binds accent-color label highlighting (`bind_setting_label_highlight`) to the
/// returned control container (`right`) so any toggle, slider, value field, dropdown, button,
/// or picker packed into it highlights the setting title on hover/click/focus — including for
/// all future settings added via this helper.
pub fn make_setting_row(title: &str, description: &str) -> (GtkBox, GtkBox) {
    let (row, right, _) = make_setting_row_with_label(title, description);
    (row, right)
}

pub fn quiet_setting_row(title: &str, description: &str) -> (GtkBox, GtkBox) {
    let (row, ctrl, _) = quiet_setting_row_with_label(title, description);
    (row, ctrl)
}

fn quiet_setting_row_with_label(title: &str, description: &str) -> (GtkBox, GtkBox, Label) {
    let (row, name) =
        kanso_ui::settings::setting_row(title, (!description.is_empty()).then_some(description));
    name.style_context().add_class("kanso-setting-title");
    let controls = GtkBox::new(Orientation::Horizontal, 8);
    controls.set_valign(Align::Center);
    controls.set_halign(Align::End);
    bind_setting_label_highlight(&name, &controls);
    let name_weak = name.downgrade();
    controls.connect_show(move |group| {
        let Some(name) = name_weak.upgrade() else {
            return;
        };
        for child in group.children() {
            if child.is::<Switch>() || child.is::<ComboBox>() || child.is::<Entry>() {
                child.set_valign(Align::Center);
                if let Some(a) = child.accessible() {
                    a.set_name(&name.text());
                }
            }
        }
    });
    row.add(&controls);
    (row, controls, name)
}

pub fn make_setting_row_with_label(title: &str, description: &str) -> (GtkBox, GtkBox, Label) {
    let row = GtkBox::new(Orientation::Horizontal, 16);
    row.set_hexpand(true);

    let left = GtkBox::new(Orientation::Vertical, 2);
    left.set_hexpand(true);
    left.set_valign(Align::Center);

    let title_lbl = Label::new(Some(title));
    title_lbl.set_halign(Align::Start);
    title_lbl.set_xalign(0.0);
    title_lbl.set_line_wrap(true);
    title_lbl.style_context().add_class("kanso-body-strong");
    title_lbl.style_context().add_class("kanso-setting-title");
    left.pack_start(&title_lbl, false, false, 0);

    if !description.trim().is_empty() {
        let desc_lbl = Label::new(Some(description));
        desc_lbl.set_halign(Align::Start);
        desc_lbl.set_line_wrap(true);
        desc_lbl.set_xalign(0.0);
        desc_lbl.style_context().add_class("kanso-caption");
        desc_lbl.style_context().add_class("kanso-muted");
        left.pack_start(&desc_lbl, false, false, 0);
    }

    let right = GtkBox::new(Orientation::Horizontal, 8);
    right.set_valign(Align::Center);
    right.set_halign(Align::End);
    right.set_hexpand(false);
    // Keep Switches at their natural height even when paired with taller sibling controls
    // (such as a Preview button) inside the same horizontal control container.
    // `GtkBox::pack_start` / `pack_end` do not emit `GtkContainer::add`, so also normalize
    // children on `show`, `realize`, and `map`.
    let center_switch_child = |child: &Widget| {
        if child.is::<Switch>() && child.valign() == Align::Fill {
            child.set_valign(Align::Center);
        }
    };
    right.connect_add(move |_, child| {
        center_switch_child(child);
    });
    right.connect_show(move |b| {
        for child in b.children() {
            center_switch_child(&child);
        }
    });
    right.connect_realize(move |b| {
        for child in b.children() {
            center_switch_child(&child);
        }
    });
    right.connect_map(move |b| {
        for child in b.children() {
            center_switch_child(&child);
        }
    });

    bind_setting_label_highlight(&title_lbl, &right);

    row.pack_start(&left, true, true, 0);
    row.pack_end(&right, false, false, 0);
    (row, right, title_lbl)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn clamp_allocation_width_shrinks_below_cap_and_freezes_above_cap() {
        assert_eq!(clamp_allocation_width(0, 200, 640), 0);
        assert_eq!(clamp_allocation_width(516, 400, 640), 516);
        assert_eq!(clamp_allocation_width(640, 400, 640), 640);
        assert_eq!(clamp_allocation_width(1562, 400, 640), 640);
        // Never exceeds available width when available < child minimum
        assert_eq!(clamp_allocation_width(300, 420, 640), 300);
    }

    #[test]
    fn parses_typed_values_with_units_clamping_and_percentages() {
        assert!((parse_numeric_input("-0.35", -1.0, 1.0, 1.0).unwrap() - (-0.35)).abs() < 1e-9);
        assert!((parse_numeric_input("1.5x", 0.1, 5.0, 1.0).unwrap() - 1.5).abs() < 1e-9);
        assert!((parse_numeric_input("14 px", 0.0, 24.0, 1.0).unwrap() - 14.0).abs() < 1e-9);
        assert!((parse_numeric_input("82%", 0.35, 1.00, 100.0).unwrap() - 0.82).abs() < 1e-9);
        assert!((parse_numeric_input("180°", 0.0, 360.0, 1.0).unwrap() - 180.0).abs() < 1e-9);
        assert!((parse_numeric_input("200", 0.35, 1.00, 100.0).unwrap() - 1.00).abs() < 1e-9);
        assert!(parse_numeric_input("not-a-number", 0.0, 1.0, 1.0).is_none());
    }

    #[test]
    fn default_tick_x_maps_range_and_clamps() {
        assert!((default_tick_x(12.0, 172.0, 0.0, 1.0, 0.0).unwrap() - 12.0).abs() < 1e-9);
        assert!((default_tick_x(12.0, 172.0, 0.0, 1.0, 0.5).unwrap() - 98.0).abs() < 1e-9);
        assert!((default_tick_x(12.0, 172.0, 0.0, 1.0, 1.0).unwrap() - 184.0).abs() < 1e-9);
        // Out-of-bounds default clamps cleanly to range edges.
        assert!((default_tick_x(12.0, 172.0, 0.4, 1.0, 2.0).unwrap() - 184.0).abs() < 1e-9);
        assert!(default_tick_x(12.0, 0.0, 0.0, 1.0, 0.5).is_none());
        assert!(default_tick_x(12.0, 172.0, 1.0, 1.0, 1.0).is_none());
    }

    #[test]
    fn slider_detent_snaps_on_enter_and_holds_until_exit_threshold() {
        // 172px trough over [0.0, 1.0], default at 0.50 (98px).
        let track_px = 172.0;

        // 1. Far from default (6px away > ENTER 4.5px) when unsnapped -> free movement.
        let far = 0.50 - (6.0 / track_px);
        let (v, snapped) = apply_slider_detent(far, 0.0, 1.0, 0.50, track_px, false);
        assert!(!snapped);
        assert!((v - far).abs() < 1e-9);

        // 2. Within ENTER (3.0px <= 4.5px) -> snaps onto exact default.
        let near = 0.50 - (3.0 / track_px);
        let (v, snapped) = apply_slider_detent(near, 0.0, 1.0, 0.50, track_px, false);
        assert!(snapped);
        assert!((v - 0.50).abs() < 1e-9);

        // 3. Once snapped, pulling 5.8px past default (between ENTER 4.5px and EXIT 7.0px)
        // stays stuck on default.
        let mid_pull = 0.50 + (5.8 / track_px);
        let (v, snapped) = apply_slider_detent(mid_pull, 0.0, 1.0, 0.50, track_px, true);
        assert!(snapped);
        assert!((v - 0.50).abs() < 1e-9);

        // 4. Pulling 8.0px past default (> EXIT 7.0px) breaks free smoothly.
        let break_free = 0.50 + (8.0 / track_px);
        let (v, snapped) = apply_slider_detent(break_free, 0.0, 1.0, 0.50, track_px, true);
        assert!(!snapped);
        assert!((v - break_free).abs() < 1e-9);

        // 5. Edge default (1.00 on [0.40, 1.00]) holds until pulled past EXIT.
        let edge_hold = 1.00 - (5.0 / track_px) * 0.60;
        let (v, snapped) = apply_slider_detent(edge_hold, 0.40, 1.00, 1.00, track_px, true);
        assert!(snapped);
        assert!((v - 1.00).abs() < 1e-9);
    }

    #[test]
    fn handle_hit_test_matches_circular_thumb_and_rejects_empty_trough() {
        // Handle centered at (98, 17) with adw-gtk-theme 2px layout span -> 12px hit radius.
        assert!(point_hits_slider_handle(98.0, 17.0, 98.0, 17.0, 2.0));
        assert!(point_hits_slider_handle(106.0, 23.0, 98.0, 17.0, 2.0)); // dist = 10px <= 12px
        assert!(!point_hits_slider_handle(118.0, 17.0, 98.0, 17.0, 2.0)); // 20px away on trough
        assert!(!point_hits_slider_handle(98.0, 32.0, 98.0, 17.0, 2.0)); // 15px vertically off

        // Wider theme slider span (24px) expands radius to 14px.
        assert!(point_hits_slider_handle(111.0, 17.0, 98.0, 17.0, 24.0));
        assert!(!point_hits_slider_handle(113.0, 17.0, 98.0, 17.0, 24.0));
    }

    #[test]
    fn setting_label_highlight_state_tracks_hover_press_focus_popup_and_sensitivity() {
        let mut st = ControlInteractState::default();
        assert!(!st.is_highlighted(true));

        st.hovered = true;
        assert!(st.is_highlighted(true));
        assert!(!st.is_highlighted(false));

        st.hovered = false;
        st.pressed = true;
        assert!(st.is_highlighted(true));

        st.clear_transient();
        assert!(!st.is_highlighted(true));

        st.focused_editable = true;
        assert!(st.is_highlighted(true));
        st.clear_transient();
        assert!(st.is_highlighted(true));

        st.clear_all();
        assert!(!st.is_highlighted(true));

        st.popup_or_toggle_open = true;
        assert!(st.is_highlighted(true));
        st.clear_transient();
        assert!(st.is_highlighted(true));
        assert!(!st.is_highlighted(false));

        st.clear_all();
        assert!(!st.is_highlighted(true));
    }

    /// Invoked from the single GTK main-thread test in `window::tests` because GTK3
    /// cannot be initialized concurrently across parallel Rust test threads.
    pub(crate) fn assert_make_setting_row_highlights_label_for_pack_start_controls() {
        let (row, ctrl) = make_setting_row("Sample Setting", "Description");
        let left = row
            .children()
            .into_iter()
            .next()
            .unwrap()
            .downcast::<GtkBox>()
            .unwrap();
        let title_lbl = left
            .children()
            .into_iter()
            .next()
            .unwrap()
            .downcast::<Label>()
            .unwrap();

        let sw = Switch::new();
        let scale = Scale::with_range(Orientation::Horizontal, 0.0, 100.0, 1.0);
        let entry = Entry::new();
        let toggle = ToggleButton::with_label("Dropdown");
        ctrl.pack_start(&sw, false, false, 0);
        ctrl.pack_start(&scale, false, false, 0);
        ctrl.pack_start(&entry, false, false, 0);
        ctrl.pack_start(&toggle, false, false, 0);

        row.show_all();

        // Switches paired with taller controls (e.g. buttons/entries) must stay vertically
        // centered at their natural height instead of stretching to fill the control box.
        assert_eq!(sw.valign(), Align::Center);
        assert!(!title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));

        // Switch hover (PRELIGHT) highlights title; clearing removes highlight.
        sw.set_state_flags(StateFlags::PRELIGHT, false);
        assert!(title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));
        sw.unset_state_flags(StateFlags::PRELIGHT);
        assert!(!title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));

        // Scale press/hover highlights title.
        scale.set_state_flags(StateFlags::ACTIVE, false);
        assert!(title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));
        scale.unset_state_flags(StateFlags::ACTIVE);
        assert!(!title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));

        // Entry hover highlights title.
        entry.set_state_flags(StateFlags::PRELIGHT, false);
        assert!(title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));
        entry.unset_state_flags(StateFlags::PRELIGHT);
        assert!(!title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));

        // Dropdown ToggleButton open highlights title; closing removes highlight.
        toggle.set_active(true);
        assert!(title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));
        toggle.set_active(false);
        assert!(!title_lbl
            .style_context()
            .has_class(SETTING_TITLE_ACTIVE_CLASS));
    }

    /// Invoked from the single GTK main-thread test in `window::tests` to verify that
    /// every `EditableSlider` aligns its track and inline-unit value field identically
    /// across unitless and unit-bearing rows regardless of title/description length.
    pub(crate) fn assert_editable_sliders_align_with_inline_units() {
        let card = make_card("Alignment Probe", None);
        let pct = EditableSlider::add_row(
            &card,
            "Unfocused Window Opacity",
            "",
            0.40,
            1.00,
            0.01,
            1.00,
            100.0,
            0,
            Some("%"),
        );
        let unitless = EditableSlider::add_row(
            &card,
            "Blur Iterations",
            "Number of Kawase passes (0 disables blur; higher = more GPU work & wider repaints).",
            0.0,
            6.0,
            1.0,
            3.0,
            1.0,
            0,
            None,
        );
        let mult = EditableSlider::add_row(
            &card,
            "Blur Degrade Factor",
            "Internal blur downsampling (higher = faster GPU performance; noise stays crisp 1:1).",
            1.0,
            6.0,
            1.0,
            3.0,
            1.0,
            0,
            Some("x"),
        );
        let ms = EditableSlider::add_row(
            &card,
            "Auto-Hide Delay",
            "Delay before hiding when pointer leaves (0 ms keeps taskbar always visible).",
            0.0,
            5000.0,
            100.0,
            5000.0,
            1.0,
            0,
            Some("ms"),
        );
        let rate = EditableSlider::add_row(
            &card,
            "Key Repeat Rate",
            "Characters per second once repeating starts.",
            10.0,
            100.0,
            5.0,
            40.0,
            1.0,
            0,
            Some("/s"),
        );

        // Verify units live strictly inside the value field frame and are non-editable.
        assert_eq!(pct.entry.text().as_str(), "100");
        assert_eq!(unitless.entry.text().as_str(), "3");
        assert_eq!(mult.entry.text().as_str(), "3");
        assert_eq!(ms.entry.text().as_str(), "5000");
        assert_eq!(rate.entry.text().as_str(), "40");

        assert!(unitless.value_field.unit_label.is_none());
        for (slider, expected_unit) in [(&pct, "%"), (&mult, "x"), (&ms, "ms"), (&rate, "/s")] {
            let lbl = slider
                .value_field
                .unit_label
                .as_ref()
                .expect("unit label should exist inside value field");
            assert_eq!(lbl.text().as_str(), expected_unit);
            assert!(!lbl.is_selectable());
            assert!(!lbl.can_focus());
            assert_eq!(
                lbl.parent().as_ref().map(|p| p.as_ptr()),
                Some(slider.value_field.frame.upcast_ref::<Widget>().as_ptr()),
                "unit label must be packed inside the value field frame, not outside it"
            );
        }

        // Allocate the card at both standard (640px) and narrow (520px) widths and verify
        // every slider track and every value box aligns to the exact same x and width.
        card.show_all();
        let sliders = [&pct, &unitless, &mult, &ms, &rate];
        for card_w in [MAX_PAGE_CONTENT_WIDTH, 520] {
            let (_min_h, nat_h) = card.preferred_height_for_width(card_w);
            card.size_allocate(&gtk::Allocation::new(0, 0, card_w, nat_h.max(400)));

            let ref_scale = sliders[0].scale.allocation();
            let ref_frame = sliders[0].value_field.frame.allocation();
            assert_eq!(ref_scale.width(), SLIDER_TRACK_WIDTH);
            assert_eq!(ref_frame.width(), SLIDER_VALUE_FIELD_WIDTH);

            for s in &sliders[1..] {
                let sc = s.scale.allocation();
                let fr = s.value_field.frame.allocation();
                assert_eq!(
                    (sc.x(), sc.width()),
                    (ref_scale.x(), ref_scale.width()),
                    "slider tracks must align identically across rows at width {card_w}"
                );
                assert_eq!(
                    (fr.x(), fr.width()),
                    (ref_frame.x(), ref_frame.width()),
                    "value fields must align identically across rows at width {card_w}"
                );
            }
        }

        // Sensitivity on entry mirrors onto the outer value field frame and inline unit label.
        pct.entry.set_sensitive(false);
        assert!(pct
            .value_field
            .frame
            .style_context()
            .has_class("kanso-value-field-disabled"));
        assert!(!pct.value_field.unit_label.as_ref().unwrap().is_sensitive());
        pct.entry.set_sensitive(true);
        assert!(!pct
            .value_field
            .frame
            .style_context()
            .has_class("kanso-value-field-disabled"));
        assert!(pct.value_field.unit_label.as_ref().unwrap().is_sensitive());

        // Default value marker clamps to [min, max] and never overrides programmatic values.
        assert_eq!(pct.default_value(), None);
        assert!(!pct.reset_to_default());
        pct.set_default_value(Some(0.80));
        assert_eq!(pct.default_value(), Some(0.80));
        pct.set_value_quiet(0.79);
        assert!((pct.scale.value() - 0.79).abs() < 1e-9);

        // Resetting to default updates scale, readout, and invokes commit callback exactly once.
        let commits: Rc<RefCell<Vec<f64>>> = Rc::new(RefCell::new(Vec::new()));
        {
            let commits = Rc::clone(&commits);
            pct.connect_committed(move |v| commits.borrow_mut().push(v));
        }
        assert!(pct.reset_to_default());
        assert!((pct.scale.value() - 0.80).abs() < 1e-9);
        assert_eq!(pct.entry.text().as_str(), "80");
        assert_eq!(commits.borrow().len(), 1);
        assert!((commits.borrow()[0] - 0.80).abs() < 1e-9);
        // Repeating reset while already on default does not emit duplicate commits.
        assert!(pct.reset_to_default());
        assert_eq!(commits.borrow().len(), 1);

        pct.set_default_value(Some(2.0));
        assert_eq!(pct.default_value(), Some(1.00));
    }
}

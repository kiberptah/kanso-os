pub mod appearance;
pub mod color_picker;
pub mod displays;
pub mod fonts;
pub mod input;
pub mod taskbar;
pub mod updates;
pub mod utility;
pub mod wallpaper;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, Entry, IconSize, Image, Label, ListBox, ListBoxRow, MenuButton,
    Orientation, PolicyType, Popover, PopoverConstraint, PositionType, Scale, ScrolledWindow,
    SearchEntry, SelectionMode, Separator, Viewport, Widget,
};
use kanso_settings_core::acrylic::refocus_process_view_if_active;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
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

/// Compact popover dropdown button with zero dead space and scroll-position preservation.
#[derive(Clone)]
pub struct DropdownButton {
    pub button: MenuButton,
    label: Label,
    list_box: ListBox,
    popover: Popover,
    pop_box: GtkBox,
    scroll: ScrolledWindow,
    options: Rc<RefCell<Vec<String>>>,
}

impl DropdownButton {
    pub fn new(options: &[&str], initial_label: &str) -> Self {
        let opts: Vec<String> = options.iter().map(|s| (*s).to_string()).collect();
        let options_rc = Rc::new(RefCell::new(opts));

        let button = MenuButton::new();
        button.set_width_request(155);
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_box = GtkBox::new(Orientation::Horizontal, 8);
        let label = Label::new(Some(initial_label));
        label.set_halign(Align::Start);
        label.set_hexpand(true);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let arrow = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
        arrow.set_pixel_size(14);
        btn_box.pack_start(&label, true, true, 0);
        btn_box.pack_end(&arrow, false, false, 0);
        button.add(&btn_box);

        let popover = Popover::new(Some(&button));
        popover.set_position(PositionType::Bottom);
        popover.set_constrain_to(PopoverConstraint::Window);
        popover.style_context().add_class("kanso-font-popover");

        let pop_box = GtkBox::new(Orientation::Vertical, 2);
        pop_box.set_margin_top(6);
        pop_box.set_margin_bottom(6);
        pop_box.set_margin_start(6);
        pop_box.set_margin_end(6);
        pop_box.set_width_request(165);

        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(280);

        let list_box = ListBox::new();
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(true);
        list_box.style_context().add_class("kanso-font-list");

        let mut initial_row: Option<ListBoxRow> = None;
        for opt in options_rc.borrow().iter() {
            let row = ListBoxRow::new();
            let row_lbl = Label::new(Some(opt));
            row_lbl.set_halign(Align::Start);
            row_lbl.set_xalign(0.0);
            row.add(&row_lbl);
            list_box.add(&row);
            if opt.eq_ignore_ascii_case(initial_label) {
                initial_row = Some(row);
            }
        }
        if let Some(r) = initial_row {
            list_box.select_row(Some(&r));
        }

        scroll.add(&list_box);
        pop_box.pack_start(&scroll, true, true, 0);
        pop_box.show_all();
        popover.add(&pop_box);
        button.set_popover(Some(&popover));

        preserve_page_scroll_across_popover(&button, &popover);

        Self {
            button,
            label,
            list_box,
            popover,
            pop_box,
            scroll,
            options: options_rc,
        }
    }

    pub fn set_width(&self, width: i32) {
        self.button.set_width_request(width);
        self.pop_box.set_width_request((width + 16).max(165));
    }

    pub fn set_options(&self, new_options: &[String], selected_label: &str) {
        *self.options.borrow_mut() = new_options.to_vec();
        for child in self.list_box.children() {
            self.list_box.remove(&child);
        }
        let mut selected_row: Option<ListBoxRow> = None;
        for opt in new_options {
            let row = ListBoxRow::new();
            let row_lbl = Label::new(Some(opt));
            row_lbl.set_halign(Align::Start);
            row_lbl.set_xalign(0.0);
            row.add(&row_lbl);
            row.show_all();
            self.list_box.add(&row);
            if opt.eq_ignore_ascii_case(selected_label) {
                selected_row = Some(row);
            }
        }
        self.label.set_text(selected_label);
        if let Some(r) = selected_row {
            self.list_box.select_row(Some(&r));
        } else {
            self.list_box.unselect_all();
        }
        self.scroll.vadjustment().set_value(0.0);
    }

    pub fn set_label_quiet(&self, text: &str) {
        self.label.set_text(text);
        if let Some(pos) = self
            .options
            .borrow()
            .iter()
            .position(|o| o.eq_ignore_ascii_case(text))
        {
            if let Some(row) = self.list_box.row_at_index(pos as i32) {
                self.list_box.select_row(Some(&row));
            }
        } else {
            self.list_box.unselect_all();
        }
    }

    pub fn connect_selected<F>(&self, on_select: F)
    where
        F: Fn(usize, &str) + 'static,
    {
        let options = self.options.clone();
        let label = self.label.clone();
        let popover = self.popover.clone();
        self.list_box.connect_row_activated(move |_, row| {
            let idx = row.index();
            if idx >= 0 {
                let maybe_opt = options.borrow().get(idx as usize).cloned();
                if let Some(opt) = maybe_opt {
                    label.set_text(&opt);
                    popover.popdown();
                    on_select(idx as usize, &opt);
                }
            }
        });
    }
}

/// Searchable popover-based font selector that replaces `GtkComboBoxText`.
///
/// Always anchors cleanly at row 0 with zero dead space above the first entries and
/// preserves the enclosing page's scroll offset when closing.
#[derive(Clone)]
pub struct FontPickerButton {
    pub button: MenuButton,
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

        let button = MenuButton::new();
        button.set_width_request(230);
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_content = GtkBox::new(Orientation::Horizontal, 8);
        let label = Label::new(Some(&initial_selected));
        label.set_halign(Align::Start);
        label.set_hexpand(true);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let arrow = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
        arrow.set_pixel_size(14);
        btn_content.pack_start(&label, true, true, 0);
        btn_content.pack_end(&arrow, false, false, 0);
        button.add(&btn_content);

        let popover = Popover::new(Some(&button));
        popover.set_position(PositionType::Bottom);
        popover.set_constrain_to(PopoverConstraint::Window);
        popover.style_context().add_class("kanso-font-popover");

        let pop_box = GtkBox::new(Orientation::Vertical, 6);
        pop_box.set_margin_top(8);
        pop_box.set_margin_bottom(8);
        pop_box.set_margin_start(8);
        pop_box.set_margin_end(8);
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
        popover.add(&pop_box);
        button.set_popover(Some(&popover));

        preserve_page_scroll_across_popover(&button, &popover);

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

        // Row selection updates button text and closes popover cleanly
        {
            let items = items.clone();
            let selected = selected.clone();
            let label = label.clone();
            let popover = popover.clone();
            list_box.connect_row_activated(move |_, row| {
                let idx = row.index();
                if idx >= 0 {
                    let chosen = items.borrow().get(idx as usize).cloned();
                    if let Some(name) = chosen {
                        *selected.borrow_mut() = name.clone();
                        label.set_text(&name);
                    }
                }
                popover.popdown();
            });
        }

        // Lazily populate rows on popover open, clear search, and anchor cleanly at row 0
        {
            let search = search.clone();
            let scroll = scroll.clone();
            let list_box = list_box.clone();
            let items = items.clone();
            let selected = selected.clone();
            let rows_dirty = rows_dirty.clone();
            button.connect_toggled(move |btn| {
                if btn.is_active() {
                    let cur = selected.borrow().clone();
                    if rows_dirty.replace(false) {
                        rebuild_font_list_rows(&list_box, &items.borrow(), &cur);
                    }
                    search.set_text("");
                    let pos = items
                        .borrow()
                        .iter()
                        .position(|f| f.eq_ignore_ascii_case(&cur));
                    if let Some(pos) = pos {
                        if let Some(row) = list_box.row_at_index(pos as i32) {
                            list_box.select_row(Some(&row));
                        }
                        if pos < 5 {
                            scroll.vadjustment().set_value(0.0);
                        }
                    } else {
                        scroll.vadjustment().set_value(0.0);
                    }
                }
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

/// A paired `GtkScale` + directly editable `GtkEntry` (+ optional unit suffix) whose
/// slider ignores scroll-wheel and PageUp/PageDown events and stays synced with typed values.
#[derive(Clone)]
pub struct EditableSlider {
    pub scale: Scale,
    pub entry: Entry,
    pub min: f64,
    pub max: f64,
    pub display_scale: f64,
    pub decimals: usize,
    internal_sync: Rc<Cell<bool>>,
    committed_val: Rc<Cell<f64>>,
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
        let (row, ctrl) = make_setting_row(title, description);

        let scale = Scale::with_range(Orientation::Horizontal, min, max, step);
        scale.set_draw_value(false);
        scale.set_width_request(195);
        let clamped = initial.clamp(min, max);
        scale.set_value(clamped);
        disable_scroll_wheel(&scale);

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

        let entry = Entry::new();
        entry.set_width_chars(6);
        entry.set_max_width_chars(8);
        entry.set_alignment(1.0);
        entry.style_context().add_class("kanso-caption-strong");
        entry.style_context().add_class("kanso-monospace");
        entry.style_context().add_class("kanso-value-entry");
        disable_scroll_wheel(&entry);

        let slider = Self {
            scale: scale.clone(),
            entry: entry.clone(),
            min,
            max,
            display_scale,
            decimals,
            internal_sync: Rc::new(Cell::new(false)),
            committed_val: Rc::new(Cell::new(clamped)),
        };
        entry.set_text(&slider.format_display(clamped));

        ctrl.pack_start(&scale, false, false, 0);
        ctrl.pack_start(&entry, false, false, 0);
        if let Some(u) = unit {
            let unit_lbl = Label::new(Some(u));
            unit_lbl.set_halign(Align::Start);
            unit_lbl.style_context().add_class("kanso-micro");
            unit_lbl.style_context().add_class("kanso-unit-label");
            ctrl.pack_start(&unit_lbl, false, false, 0);
        }
        card.pack_start(&row, false, false, 0);
        slider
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

        let maybe_commit_scale = {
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
    for suffix in ["px", "ms", "/s", "%", "x", "X"] {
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

/// Creates a scrollable right-hand settings page container with a title, subtitle, and content column.
pub fn make_page_scaffold(title: &str, subtitle: &str) -> (ScrolledWindow, GtkBox) {
    let scrolled = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scrolled.set_policy(PolicyType::Never, PolicyType::Automatic);
    scrolled.set_hexpand(true);
    scrolled.set_vexpand(true);
    scrolled.style_context().add_class("kanso-content-pane");

    let outer = GtkBox::new(Orientation::Vertical, 16);
    outer.set_margin_top(24);
    outer.set_margin_bottom(28);
    outer.set_margin_start(30);
    outer.set_margin_end(30);
    outer.set_hexpand(true);

    let header = GtkBox::new(Orientation::Vertical, 4);
    let title_lbl = Label::new(Some(title));
    title_lbl.set_halign(Align::Start);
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
    outer.pack_start(&header, false, false, 4);

    scrolled.add(&outer);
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

    let footer_bar = GtkBox::new(Orientation::Horizontal, 8);
    footer_bar.style_context().add_class("kanso-undo-footer");

    let status_lbl = Label::new(Some(initial_status));
    status_lbl.set_halign(Align::Start);
    status_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status_lbl.style_context().add_class("kanso-micro-strong");
    status_lbl.style_context().add_class("kanso-status-ok");

    let btn_box = GtkBox::new(Orientation::Horizontal, 4);
    btn_box.set_valign(Align::Center);

    let undo_btn = Button::new();
    let undo_img = Image::from_icon_name(Some("edit-undo-symbolic"), IconSize::Menu);
    undo_img.set_pixel_size(14);
    undo_btn.set_image(Some(&undo_img));
    undo_btn.set_tooltip_text(Some("Undo (Ctrl+Z)"));
    undo_btn.set_sensitive(false);
    undo_btn.set_can_focus(false);
    undo_btn.style_context().add_class("kanso-icon-btn-sm");

    let redo_btn = Button::new();
    let redo_img = Image::from_icon_name(Some("edit-redo-symbolic"), IconSize::Menu);
    redo_img.set_pixel_size(14);
    redo_btn.set_image(Some(&redo_img));
    redo_btn.set_tooltip_text(Some("Redo (Ctrl+Shift+Z / Ctrl+Y)"));
    redo_btn.set_sensitive(false);
    redo_btn.set_can_focus(false);
    redo_btn.style_context().add_class("kanso-icon-btn-sm");

    btn_box.pack_start(&undo_btn, false, false, 0);
    btn_box.pack_start(&redo_btn, false, false, 0);

    footer_bar.pack_start(&status_lbl, true, true, 0);
    footer_bar.pack_end(&btn_box, false, false, 0);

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

/// Creates a clean horizontal key/description + control row inside a card.
/// Omits the description label completely when `description` is empty.
pub fn make_setting_row(title: &str, description: &str) -> (GtkBox, GtkBox) {
    let row = GtkBox::new(Orientation::Horizontal, 16);
    row.set_hexpand(true);

    let left = GtkBox::new(Orientation::Vertical, 2);
    left.set_hexpand(true);
    left.set_valign(Align::Center);

    let title_lbl = Label::new(Some(title));
    title_lbl.set_halign(Align::Start);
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

    row.pack_start(&left, true, true, 0);
    row.pack_end(&right, false, false, 0);
    (row, right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typed_values_with_units_clamping_and_percentages() {
        assert!((parse_numeric_input("-0.35", -1.0, 1.0, 1.0).unwrap() - (-0.35)).abs() < 1e-9);
        assert!((parse_numeric_input("1.5x", 0.1, 5.0, 1.0).unwrap() - 1.5).abs() < 1e-9);
        assert!((parse_numeric_input("14 px", 0.0, 24.0, 1.0).unwrap() - 14.0).abs() < 1e-9);
        assert!((parse_numeric_input("82%", 0.35, 1.00, 100.0).unwrap() - 0.82).abs() < 1e-9);
        assert!((parse_numeric_input("200", 0.35, 1.00, 100.0).unwrap() - 1.00).abs() < 1e-9);
        assert!(parse_numeric_input("not-a-number", 0.0, 1.0, 1.0).is_none());
    }
}

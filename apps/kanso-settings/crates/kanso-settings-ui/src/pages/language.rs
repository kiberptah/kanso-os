use crate::pages::{
    add_card_separator, bind_setting_label_highlight, disable_scroll_wheel,
    find_ancestor_scrolled_window, make_card, make_page_scaffold_with_undo, make_setting_row,
    schedule_refocus_own_window, set_dropdown_arrow_open, widget_rect_in_toplevel_window,
    BuiltPage, DropdownButton, PageUndoHandle,
};
use gtk::cairo::Context;
use gtk::gdk::{self, ModifierType, RGBA};
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, Grid, IconSize, Image, Label, ListBox,
    ListBoxRow, Orientation, PolicyType, ScrolledWindow, SearchEntry, SelectionMode, Separator,
    Switch, ToggleButton, Window as GtkWindow, WindowType,
};
use kanso_settings_core::history::UndoStack;
use kanso_settings_core::language::{
    apply_language_config, compute_format_preview, curated_fallback_locales,
    curated_fallback_xkb_catalog, discover_generated_locales, discover_locales,
    discover_xkb_catalog, evdev_keycode_to_wayfire_key, find_wayfire_binding_conflict,
    find_xkb_switch_preset, format_wayfire_binding, format_wayfire_binding_keycaps,
    load_language_config, query_wayfire_keyboard_state, run_pkexec_apply_system_wide,
    run_pkexec_generate_locales, score_locale_search_match, score_xkb_search_match,
    set_wayfire_keyboard_layout, FormatPreview, KeyboardLayoutEntry, LanguageConfig,
    LayoutSwitchShortcut, LocaleInfo, MeasurementOverride, PaperOverride, RegionFormatPreset,
    XkbCatalog, MAX_XKB_LAYOUTS, XKB_SWITCH_PRESETS,
};
use kanso_settings_core::paths::KansoPaths;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::fs;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct FeaturedShortcutWidget {
    option: &'static str,
    button: Button,
    radio_dot: DrawingArea,
}

struct FormatPreviewWidgets {
    date_long: Label,
    date_short: Label,
    time_sample: Label,
    number_sample: Label,
    currency_sample: Label,
    measurement: Label,
    paper: Label,
    week_start: Label,
}

type LocalePickSlot = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;
type LayoutAddSlot = Rc<RefCell<Option<Rc<dyn Fn(KeyboardLayoutEntry)>>>>;
type SyncUiSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type CommitChangeFn = Rc<dyn Fn(LanguageConfig, &str, bool, bool)>;
type CommitChangeSlot = Rc<RefCell<Option<CommitChangeFn>>>;

fn row_item_index(row: &ListBoxRow) -> Option<usize> {
    row.widget_name()
        .as_str()
        .strip_prefix("item-")
        .and_then(|s| s.parse::<usize>().ok())
}

#[derive(Clone)]
struct LocalePickerButton {
    button: ToggleButton,
    list_box: ListBox,
    locales: Rc<RefCell<Vec<LocaleInfo>>>,
    rows_dirty: Rc<Cell<bool>>,
    on_pick: LocalePickSlot,
}

impl LocalePickerButton {
    fn new(
        initial_locales: &[LocaleInfo],
        button_text: &str,
        search_placeholder: &str,
        width: i32,
        is_add_button: bool,
    ) -> Self {
        let locales = Rc::new(RefCell::new(initial_locales.to_vec()));
        let rows_dirty = Rc::new(Cell::new(true));
        let on_pick: LocalePickSlot = Rc::new(RefCell::new(None));

        let button = ToggleButton::new();
        button.set_hexpand(false);
        button.set_halign(if is_add_button {
            Align::Start
        } else {
            Align::End
        });
        if width > 0 {
            button.set_width_request(width);
        }
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_box = GtkBox::new(Orientation::Horizontal, 6);
        if is_add_button {
            let add_icon = Image::from_icon_name(Some("list-add-symbolic"), IconSize::Menu);
            add_icon.set_pixel_size(14);
            btn_box.pack_start(&add_icon, false, false, 0);
        }
        let label = Label::new(Some(button_text));
        label.set_halign(Align::Start);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        btn_box.pack_start(&label, true, true, 0);

        let arrow = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
        arrow.set_pixel_size(14);
        if !is_add_button {
            btn_box.pack_end(&arrow, false, false, 0);
        }
        button.add(&btn_box);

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
        pop_box.set_width_request(340);

        let search = SearchEntry::new();
        search.set_placeholder_text(Some(search_placeholder));
        search.style_context().add_class("kanso-font-search");
        pop_box.pack_start(&search, false, false, 0);

        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_propagate_natural_height(false);
        scroll.set_size_request(-1, 260);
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

        let filter_query = Rc::new(RefCell::new(String::new()));
        {
            let filter_query = filter_query.clone();
            let locales = locales.clone();
            list_box.set_filter_func(Some(Box::new(move |row| {
                let q = filter_query.borrow();
                let Some(idx) = row_item_index(row) else {
                    return false;
                };
                let items = locales.borrow();
                let Some(info) = items.get(idx) else {
                    return false;
                };
                score_locale_search_match(&q, info).is_some()
            })));
        }
        {
            let filter_query = filter_query.clone();
            let locales = locales.clone();
            list_box.set_sort_func(Some(Box::new(move |a, b| {
                let q = filter_query.borrow();
                let items = locales.borrow();
                let ka = row_item_index(a)
                    .and_then(|i| items.get(i))
                    .and_then(|info| score_locale_search_match(&q, info));
                let kb = row_item_index(b)
                    .and_then(|i| items.get(i))
                    .and_then(|info| score_locale_search_match(&q, info));
                match (ka, kb) {
                    (Some(sa), Some(sb)) => match sa.cmp(&sb) {
                        std::cmp::Ordering::Less => -1,
                        std::cmp::Ordering::Greater => 1,
                        std::cmp::Ordering::Equal => 0,
                    },
                    (Some(_), None) => -1,
                    (None, Some(_)) => 1,
                    (None, None) => 0,
                }
            })));
        }
        {
            let filter_query = filter_query.clone();
            let list_box = list_box.clone();
            let scroll = scroll.clone();
            search.connect_search_changed(move |entry| {
                *filter_query.borrow_mut() = entry.text().trim().to_ascii_lowercase();
                list_box.invalidate_filter();
                list_box.invalidate_sort();
                scroll.vadjustment().set_value(0.0);
            });
        }

        {
            let locales = locales.clone();
            let on_pick = on_pick.clone();
            let close_popup = close_popup.clone();
            list_box.connect_row_activated(move |_, row| {
                let picked = row_item_index(row)
                    .and_then(|idx| locales.borrow().get(idx).map(|l| l.code.clone()));
                close_popup();
                if let Some(code) = picked {
                    let cb = on_pick.borrow().clone();
                    if let Some(f) = cb {
                        f(code);
                    }
                }
            });
        }

        wire_popup_dismiss(&popup, &close_popup);

        {
            let popup = popup.clone();
            let pop_box = pop_box.clone();
            let arrow = arrow.clone();
            let search = search.clone();
            let scroll = scroll.clone();
            let list_box = list_box.clone();
            let locales = locales.clone();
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
                saved_scroll
                    .set(find_ancestor_scrolled_window(btn).map(|sw| sw.vadjustment().value()));
                if rows_dirty.replace(false) {
                    rebuild_locale_picker_rows(&list_box, &locales.borrow());
                }
                search.set_text("");
                scroll.vadjustment().set_value(0.0);

                let target_w = btn.allocated_width().max(340);
                pop_box.set_width_request(target_w);

                let (rect_grav, menu_grav) = if is_add_button {
                    (gdk::Gravity::SouthWest, gdk::Gravity::NorthWest)
                } else {
                    (gdk::Gravity::SouthEast, gdk::Gravity::NorthEast)
                };
                open_acrylic_popup(btn, &popup, rect_grav, menu_grav, &search);
            });
        }

        Self {
            button,
            list_box,
            locales,
            rows_dirty,
            on_pick,
        }
    }

    fn set_locales(&self, items: &[LocaleInfo]) {
        *self.locales.borrow_mut() = items.to_vec();
        if self.button.is_active() {
            self.rows_dirty.set(false);
            rebuild_locale_picker_rows(&self.list_box, &self.locales.borrow());
        } else {
            self.rows_dirty.set(true);
        }
    }

    fn connect_picked<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_pick.borrow_mut() = Some(Rc::new(cb));
    }
}

fn region_format_dropdown_label(cfg: &LanguageConfig, loc_cat: &[LocaleInfo]) -> String {
    let eff = cfg.effective_formats_locale();
    if let Some(preset) = RegionFormatPreset::from_locale(eff) {
        return preset.label().to_string();
    }
    if cfg.formats_locale.is_none() {
        return loc_cat
            .iter()
            .find(|l| l.code == eff)
            .map(|l| l.display_name.clone())
            .unwrap_or_else(|| eff.to_string());
    }
    format!("Custom ({eff})")
}

fn rebuild_locale_picker_rows(list_box: &ListBox, items: &[LocaleInfo]) {
    for child in list_box.children() {
        list_box.remove(&child);
    }
    for (idx, info) in items.iter().enumerate() {
        let row = ListBoxRow::new();
        row.set_widget_name(&format!("item-{idx}"));
        let hbox = GtkBox::new(Orientation::Horizontal, 8);
        hbox.set_hexpand(true);

        let left = GtkBox::new(Orientation::Vertical, 1);
        left.set_hexpand(true);
        let name_lbl = Label::new(Some(&info.picker_label()));
        name_lbl.set_halign(Align::Start);
        name_lbl.set_xalign(0.0);
        name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_lbl.style_context().add_class("kanso-body");
        left.pack_start(&name_lbl, false, false, 0);

        let code_lbl = Label::new(Some(&info.code));
        code_lbl.set_halign(Align::Start);
        code_lbl.set_xalign(0.0);
        code_lbl.style_context().add_class("kanso-micro");
        code_lbl.style_context().add_class("kanso-monospace");
        code_lbl.style_context().add_class("kanso-muted");
        left.pack_start(&code_lbl, false, false, 0);
        hbox.pack_start(&left, true, true, 0);

        if info.is_generated {
            let ok_icon = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
            ok_icon.set_pixel_size(13);
            ok_icon.set_tooltip_text(Some("Generated and ready"));
            hbox.pack_end(&ok_icon, false, false, 0);
        }
        row.add(&hbox);
        list_box.add(&row);
    }
    list_box.show_all();
}

#[derive(Clone)]
struct LayoutSearchItem {
    entry: KeyboardLayoutEntry,
    layout_short: String,
    layout_desc: String,
    variant_desc: String,
    title: String,
    subtitle: String,
}

#[derive(Clone)]
struct LayoutAddPickerButton {
    button: ToggleButton,
    list_box: ListBox,
    catalog: Rc<RefCell<XkbCatalog>>,
    flat_items: Rc<RefCell<Vec<LayoutSearchItem>>>,
    rows_dirty: Rc<Cell<bool>>,
    on_add: LayoutAddSlot,
}

impl LayoutAddPickerButton {
    fn new(initial_catalog: &XkbCatalog) -> Self {
        let catalog = Rc::new(RefCell::new(initial_catalog.clone()));
        let flat_items = Rc::new(RefCell::new(build_flat_xkb_items(initial_catalog)));
        let selected_entry: Rc<RefCell<Option<KeyboardLayoutEntry>>> = Rc::new(RefCell::new(None));
        let variant_choices: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
        let rows_dirty = Rc::new(Cell::new(true));
        let on_add: LayoutAddSlot = Rc::new(RefCell::new(None));

        let button = ToggleButton::new();
        button.set_hexpand(false);
        button.set_halign(Align::Start);
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_box = GtkBox::new(Orientation::Horizontal, 6);
        let add_icon = Image::from_icon_name(Some("list-add-symbolic"), IconSize::Menu);
        add_icon.set_pixel_size(14);
        let btn_lbl = Label::new(Some("Add Keyboard Layout"));
        btn_box.pack_start(&add_icon, false, false, 0);
        btn_box.pack_start(&btn_lbl, false, false, 0);
        button.add(&btn_box);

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

        // Fixed-size two-pane Acrylic popup (Layouts | Variants):
        // never resizes on selection or search and uses zero nested menus, preventing
        // Wayland xdg_popup surface recreation or grab-broken dismissal.
        let pop_box = GtkBox::new(Orientation::Vertical, 8);
        pop_box.style_context().add_class("kanso-dropdown-surface");
        pop_box.set_size_request(540, 355);

        let search = SearchEntry::new();
        search.set_placeholder_text(Some(
            "Search language, layout, or variant (e.g. Russian, Ukrainian, Colemak)...",
        ));
        search.style_context().add_class("kanso-font-search");
        pop_box.pack_start(&search, false, false, 0);

        let panes = GtkBox::new(Orientation::Horizontal, 8);
        panes.set_hexpand(true);
        panes.set_vexpand(true);

        // Left pane: searchable ranked Layouts list
        let left_col = GtkBox::new(Orientation::Vertical, 4);
        left_col.set_size_request(280, -1);
        left_col.set_hexpand(true);
        left_col.set_vexpand(true);

        let left_hdr = Label::new(Some("LAYOUTS"));
        left_hdr.set_halign(Align::Start);
        left_hdr.set_margin_start(4);
        left_hdr.style_context().add_class("kanso-overline");
        left_hdr.style_context().add_class("kanso-muted");
        left_col.pack_start(&left_hdr, false, false, 0);

        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_propagate_natural_height(false);
        scroll.set_size_request(280, 235);
        scroll.set_vexpand(true);
        scroll.style_context().add_class("kanso-font-scroll");

        let list_box = ListBox::new();
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(false);
        list_box.style_context().add_class("kanso-font-list");
        scroll.add(&list_box);
        left_col.pack_start(&scroll, true, true, 0);

        let vsep = Separator::new(Orientation::Vertical);
        vsep.style_context().add_class("kanso-card-sep");

        // Right pane: inline Variants list for the selected layout
        let right_col = GtkBox::new(Orientation::Vertical, 4);
        right_col.set_size_request(225, -1);
        right_col.set_hexpand(false);
        right_col.set_vexpand(true);

        let right_hdr = Label::new(Some("VARIANTS"));
        right_hdr.set_halign(Align::Start);
        right_hdr.set_margin_start(4);
        right_hdr.style_context().add_class("kanso-overline");
        right_hdr.style_context().add_class("kanso-muted");
        right_col.pack_start(&right_hdr, false, false, 0);

        let var_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        var_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        var_scroll.set_propagate_natural_height(false);
        var_scroll.set_size_request(225, 235);
        var_scroll.set_vexpand(true);
        var_scroll.style_context().add_class("kanso-font-scroll");

        let variant_list = ListBox::new();
        variant_list.set_selection_mode(SelectionMode::Single);
        variant_list.set_activate_on_single_click(false);
        variant_list.style_context().add_class("kanso-font-list");
        var_scroll.add(&variant_list);
        right_col.pack_start(&var_scroll, true, true, 0);

        panes.pack_start(&left_col, true, true, 0);
        panes.pack_start(&vsep, false, false, 0);
        panes.pack_start(&right_col, false, false, 0);
        pop_box.pack_start(&panes, true, true, 0);

        let action_row = GtkBox::new(Orientation::Horizontal, 8);
        let selected_summary = Label::new(Some("Select a layout (double-click to add)"));
        selected_summary.set_halign(Align::Start);
        selected_summary.set_xalign(0.0);
        selected_summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        selected_summary.style_context().add_class("kanso-caption");
        selected_summary.style_context().add_class("kanso-muted");

        let add_confirm_btn = Button::with_label("Add Layout");
        add_confirm_btn
            .style_context()
            .add_class("kanso-btn-primary");
        add_confirm_btn.set_sensitive(false);
        action_row.pack_start(&selected_summary, true, true, 0);
        action_row.pack_end(&add_confirm_btn, false, false, 0);
        pop_box.pack_start(&action_row, false, false, 0);

        pop_box.show_all();
        popup.add(&pop_box);

        let saved_scroll: Rc<Cell<Option<f64>>> = Rc::new(Cell::new(None));
        let toggling_guard = Rc::new(Cell::new(false));
        let suppress_var_select = Rc::new(Cell::new(false));

        let close_popup: Rc<dyn Fn()> = {
            let popup = popup.clone();
            let button = button.clone();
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

        let update_summary: Rc<dyn Fn()> = {
            let selected_entry = selected_entry.clone();
            let catalog = catalog.clone();
            let selected_summary = selected_summary.clone();
            let add_confirm_btn = add_confirm_btn.clone();
            Rc::new(move || {
                if let Some(ref entry) = *selected_entry.borrow() {
                    let (_, title, spec) = catalog.borrow().describe_entry(entry);
                    selected_summary.set_text(&format!("{title}  [{spec}]"));
                    add_confirm_btn.set_sensitive(true);
                } else {
                    selected_summary.set_text("Select a layout (double-click to add)");
                    add_confirm_btn.set_sensitive(false);
                }
            })
        };

        let reset_variant_placeholder: Rc<dyn Fn()> = {
            let variant_list = variant_list.clone();
            let variant_choices = variant_choices.clone();
            Rc::new(move || {
                variant_choices.borrow_mut().clear();
                for child in variant_list.children() {
                    variant_list.remove(&child);
                }
                let row = ListBoxRow::new();
                row.set_selectable(false);
                row.set_activatable(false);
                let lbl = Label::new(Some("Select a layout to view variants"));
                lbl.set_halign(Align::Start);
                lbl.set_xalign(0.0);
                lbl.set_line_wrap(true);
                lbl.style_context().add_class("kanso-caption");
                lbl.style_context().add_class("kanso-muted");
                row.add(&lbl);
                variant_list.add(&row);
                variant_list.show_all();
            })
        };

        // Relevance-ranked search filtering & sorting
        let filter_query = Rc::new(RefCell::new(String::new()));
        {
            let filter_query = filter_query.clone();
            let flat_items = flat_items.clone();
            list_box.set_filter_func(Some(Box::new(move |row| {
                let q = filter_query.borrow();
                let Some(idx) = row_item_index(row) else {
                    return false;
                };
                let items = flat_items.borrow();
                let Some(item) = items.get(idx) else {
                    return false;
                };
                score_xkb_search_match(
                    &q,
                    &item.entry.layout,
                    &item.layout_short,
                    &item.layout_desc,
                    &item.entry.variant,
                    &item.variant_desc,
                )
                .is_some()
            })));
        }
        {
            let filter_query = filter_query.clone();
            let flat_items = flat_items.clone();
            list_box.set_sort_func(Some(Box::new(move |a, b| {
                let q = filter_query.borrow();
                let items = flat_items.borrow();
                let score_of = |r: &ListBoxRow| {
                    row_item_index(r).and_then(|i| items.get(i)).and_then(|it| {
                        score_xkb_search_match(
                            &q,
                            &it.entry.layout,
                            &it.layout_short,
                            &it.layout_desc,
                            &it.entry.variant,
                            &it.variant_desc,
                        )
                    })
                };
                match (score_of(a), score_of(b)) {
                    (Some(sa), Some(sb)) => match sa.cmp(&sb) {
                        std::cmp::Ordering::Less => -1,
                        std::cmp::Ordering::Greater => 1,
                        std::cmp::Ordering::Equal => 0,
                    },
                    (Some(_), None) => -1,
                    (None, Some(_)) => 1,
                    (None, None) => 0,
                }
            })));
        }
        {
            let filter_query = filter_query.clone();
            let list_box = list_box.clone();
            let scroll = scroll.clone();
            search.connect_search_changed(move |entry| {
                *filter_query.borrow_mut() = entry.text().trim().to_ascii_lowercase();
                list_box.invalidate_filter();
                list_box.invalidate_sort();
                scroll.vadjustment().set_value(0.0);
            });
        }

        // Selecting a layout row updates selected_entry and populates the right-hand Variants list
        {
            let flat_items = flat_items.clone();
            let catalog = catalog.clone();
            let selected_entry = selected_entry.clone();
            let variant_choices = variant_choices.clone();
            let variant_list = variant_list.clone();
            let var_scroll = var_scroll.clone();
            let suppress_var_select = suppress_var_select.clone();
            let update_summary = update_summary.clone();
            let reset_variant_placeholder = reset_variant_placeholder.clone();
            list_box.connect_row_selected(move |_, maybe_row| {
                let Some(row) = maybe_row else {
                    *selected_entry.borrow_mut() = None;
                    reset_variant_placeholder();
                    update_summary();
                    return;
                };
                let Some(idx) = row_item_index(row) else {
                    return;
                };
                let item = match flat_items.borrow().get(idx).cloned() {
                    Some(i) => i,
                    None => return,
                };
                *selected_entry.borrow_mut() = Some(item.entry.clone());

                let mut choices = vec![(String::new(), "Default".to_string())];
                if let Some(lay) = catalog.borrow().find_layout(&item.entry.layout) {
                    for v in &lay.variants {
                        choices.push((v.name.clone(), v.description.clone()));
                    }
                }
                let active_pos = choices
                    .iter()
                    .position(|(code, _)| code == &item.entry.variant)
                    .unwrap_or(0);

                suppress_var_select.set(true);
                for child in variant_list.children() {
                    variant_list.remove(&child);
                }
                let mut target_row: Option<ListBoxRow> = None;
                for (vidx, (vcode, vlabel)) in choices.iter().enumerate() {
                    let vrow = ListBoxRow::new();
                    vrow.set_widget_name(&format!("item-{vidx}"));
                    let vbox = GtkBox::new(Orientation::Vertical, 1);
                    let lbl = Label::new(Some(vlabel));
                    lbl.set_halign(Align::Start);
                    lbl.set_xalign(0.0);
                    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                    lbl.style_context().add_class("kanso-body");
                    vbox.pack_start(&lbl, false, false, 0);
                    if !vcode.is_empty() {
                        let code_lbl = Label::new(Some(vcode));
                        code_lbl.set_halign(Align::Start);
                        code_lbl.set_xalign(0.0);
                        code_lbl.style_context().add_class("kanso-micro");
                        code_lbl.style_context().add_class("kanso-monospace");
                        code_lbl.style_context().add_class("kanso-muted");
                        vbox.pack_start(&code_lbl, false, false, 0);
                    }
                    vrow.add(&vbox);
                    variant_list.add(&vrow);
                    if vidx == active_pos {
                        target_row = Some(vrow);
                    }
                }
                *variant_choices.borrow_mut() = choices;
                variant_list.show_all();
                if let Some(r) = target_row {
                    variant_list.select_row(Some(&r));
                }
                var_scroll.vadjustment().set_value(0.0);
                suppress_var_select.set(false);
                update_summary();
            });
        }

        // Selecting a variant row updates selected_entry.variant
        {
            let selected_entry = selected_entry.clone();
            let variant_choices = variant_choices.clone();
            let suppress_var_select = suppress_var_select.clone();
            let update_summary = update_summary.clone();
            variant_list.connect_row_selected(move |_, maybe_row| {
                if suppress_var_select.get() {
                    return;
                }
                let Some(row) = maybe_row else {
                    return;
                };
                if let Some(vidx) = row_item_index(row) {
                    if let Some((vcode, _)) = variant_choices.borrow().get(vidx) {
                        if let Some(ref mut entry) = *selected_entry.borrow_mut() {
                            entry.variant = vcode.clone();
                        }
                        update_summary();
                    }
                }
            });
        }

        let commit_add: Rc<dyn Fn()> = {
            let selected_entry = selected_entry.clone();
            let on_add = on_add.clone();
            let close_popup = close_popup.clone();
            Rc::new(move || {
                let entry = selected_entry.borrow().clone();
                close_popup();
                if let Some(e) = entry {
                    let cb = on_add.borrow().clone();
                    if let Some(f) = cb {
                        f(e);
                    }
                }
            })
        };

        {
            let commit_add = commit_add.clone();
            add_confirm_btn.connect_clicked(move |_| commit_add());
        }
        {
            let commit_add = commit_add.clone();
            let flat_items = flat_items.clone();
            let selected_entry = selected_entry.clone();
            list_box.connect_row_activated(move |_, row| {
                if let Some(idx) = row_item_index(row) {
                    if let Some(item) = flat_items.borrow().get(idx) {
                        *selected_entry.borrow_mut() = Some(item.entry.clone());
                        commit_add();
                    }
                }
            });
        }
        {
            let commit_add = commit_add.clone();
            let variant_choices = variant_choices.clone();
            let selected_entry = selected_entry.clone();
            variant_list.connect_row_activated(move |_, row| {
                if let Some(vidx) = row_item_index(row) {
                    if let Some((vcode, _)) = variant_choices.borrow().get(vidx) {
                        if let Some(ref mut entry) = *selected_entry.borrow_mut() {
                            entry.variant = vcode.clone();
                        }
                        commit_add();
                    }
                }
            });
        }

        wire_popup_dismiss(&popup, &close_popup);

        {
            let popup = popup.clone();
            let search = search.clone();
            let scroll = scroll.clone();
            let list_box = list_box.clone();
            let flat_items = flat_items.clone();
            let rows_dirty = rows_dirty.clone();
            let saved_scroll = saved_scroll.clone();
            let toggling_guard = toggling_guard.clone();
            let selected_entry = selected_entry.clone();
            let reset_variant_placeholder = reset_variant_placeholder.clone();
            let update_summary = update_summary.clone();
            let close_popup = close_popup.clone();
            button.connect_toggled(move |btn| {
                if toggling_guard.get() {
                    return;
                }
                if !btn.is_active() {
                    close_popup();
                    return;
                }
                saved_scroll
                    .set(find_ancestor_scrolled_window(btn).map(|sw| sw.vadjustment().value()));
                if rows_dirty.replace(false) {
                    rebuild_layout_picker_rows(&list_box, &flat_items.borrow());
                }
                search.set_text("");
                list_box.invalidate_filter();
                list_box.invalidate_sort();
                list_box.unselect_all();
                *selected_entry.borrow_mut() = None;
                reset_variant_placeholder();
                update_summary();
                scroll.vadjustment().set_value(0.0);

                open_acrylic_popup(
                    btn,
                    &popup,
                    gdk::Gravity::SouthWest,
                    gdk::Gravity::NorthWest,
                    &search,
                );
            });
        }

        Self {
            button,
            list_box,
            catalog,
            flat_items,
            rows_dirty,
            on_add,
        }
    }

    fn set_catalog(&self, new_cat: XkbCatalog) {
        let items = build_flat_xkb_items(&new_cat);
        *self.catalog.borrow_mut() = new_cat;
        *self.flat_items.borrow_mut() = items;
        if self.button.is_active() {
            self.rows_dirty.set(false);
            rebuild_layout_picker_rows(&self.list_box, &self.flat_items.borrow());
        } else {
            self.rows_dirty.set(true);
        }
    }

    fn connect_added<F: Fn(KeyboardLayoutEntry) + 'static>(&self, cb: F) {
        *self.on_add.borrow_mut() = Some(Rc::new(cb));
    }
}

fn build_flat_xkb_items(catalog: &XkbCatalog) -> Vec<LayoutSearchItem> {
    let mut items = Vec::new();
    for lay in &catalog.layouts {
        let base_entry = KeyboardLayoutEntry::new(&lay.name, "");
        items.push(LayoutSearchItem {
            layout_short: lay.short_description.clone(),
            layout_desc: lay.description.clone(),
            variant_desc: String::new(),
            title: lay.description.clone(),
            subtitle: lay.name.clone(),
            entry: base_entry,
        });
        for v in &lay.variants {
            let var_entry = KeyboardLayoutEntry::new(&lay.name, &v.name);
            let title = if v
                .description
                .to_ascii_lowercase()
                .starts_with(&lay.description.to_ascii_lowercase())
            {
                v.description.clone()
            } else {
                format!("{} — {}", lay.description, v.description)
            };
            items.push(LayoutSearchItem {
                layout_short: lay.short_description.clone(),
                layout_desc: lay.description.clone(),
                variant_desc: v.description.clone(),
                title,
                subtitle: format!("{} ({})", lay.name, v.name),
                entry: var_entry,
            });
        }
    }
    items
}

fn rebuild_layout_picker_rows(list_box: &ListBox, items: &[LayoutSearchItem]) {
    for child in list_box.children() {
        list_box.remove(&child);
    }
    for (idx, item) in items.iter().enumerate() {
        let row = ListBoxRow::new();
        row.set_widget_name(&format!("item-{idx}"));
        let hbox = GtkBox::new(Orientation::Horizontal, 10);
        hbox.set_hexpand(true);

        let badge = Label::new(Some(&item.entry.short_badge()));
        badge.set_valign(Align::Center);
        badge.style_context().add_class("kanso-micro-strong");
        badge.style_context().add_class("kanso-monospace");
        badge.style_context().add_class("kanso-lang-code-badge");
        hbox.pack_start(&badge, false, false, 0);

        let col = GtkBox::new(Orientation::Vertical, 1);
        col.set_hexpand(true);
        let title_lbl = Label::new(Some(&item.title));
        title_lbl.set_halign(Align::Start);
        title_lbl.set_xalign(0.0);
        title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title_lbl.style_context().add_class("kanso-body");
        col.pack_start(&title_lbl, false, false, 0);

        let sub_lbl = Label::new(Some(&item.subtitle));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.style_context().add_class("kanso-micro");
        sub_lbl.style_context().add_class("kanso-monospace");
        sub_lbl.style_context().add_class("kanso-muted");
        col.pack_start(&sub_lbl, false, false, 0);

        hbox.pack_start(&col, true, true, 0);
        row.add(&hbox);
        list_box.add(&row);
    }
    list_box.show_all();
}

fn wire_popup_dismiss(popup: &GtkWindow, close_popup: &Rc<dyn Fn()>) {
    {
        let close = close_popup.clone();
        popup.connect_key_press_event(move |_, ev| {
            if ev.keyval() == gdk::keys::constants::Escape {
                close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let close = close_popup.clone();
        popup.connect_button_press_event(move |win, ev| {
            let (mut px, mut py) = ev.position();
            let alloc = win.allocation();
            // Convert child GdkWindow coordinates (e.g. GtkViewport bin_window when scrolled)
            // back into popup toplevel coordinates before testing popup bounds.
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
                close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let close = close_popup.clone();
        popup.connect_grab_broken_event(move |_, _| {
            close();
            glib::Propagation::Proceed
        });
    }
}

fn open_acrylic_popup(
    btn: &ToggleButton,
    popup: &GtkWindow,
    rect_anchor: gdk::Gravity,
    menu_anchor: gdk::Gravity,
    search: &SearchEntry,
) {
    if let Some(toplevel) = btn.toplevel().and_then(|w| w.downcast::<GtkWindow>().ok()) {
        popup.set_transient_for(Some(&toplevel));
        popup.realize();
        if let (Some(popup_gdk), Some(rect)) = (
            popup.window(),
            widget_rect_in_toplevel_window(btn, &toplevel),
        ) {
            popup_gdk.move_to_rect(
                &rect,
                rect_anchor,
                menu_anchor,
                gdk::AnchorHints::FLIP_Y | gdk::AnchorHints::SLIDE_X,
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
}

pub fn build_language_page(paths: KansoPaths) -> BuiltPage {
    let (container, scrolled, body, footer) = make_page_scaffold_with_undo(
        "Language & Region",
        "Display language, regional date and number formats, keyboard layouts, and live language switching shortcut.",
        "Keyboard layouts and switching shortcuts apply immediately via Wayfire.",
    );

    let initial = load_language_config(&paths);
    let initial_generated = discover_generated_locales(&paths);
    let initial_locales = curated_fallback_locales(&initial_generated);
    let initial_xkb = curated_fallback_xkb_catalog();
    let initial_active_idx = query_wayfire_keyboard_state()
        .map(|s| s.layout_index)
        .unwrap_or(0);

    let state = Rc::new(RefCell::new(initial.clone()));
    let history = Rc::new(RefCell::new(UndoStack::new(initial.clone())));
    let suppress = Rc::new(Cell::new(false));
    let locales_catalog = Rc::new(RefCell::new(initial_locales.clone()));
    let generated_locales = Rc::new(RefCell::new(initial_generated));
    let xkb_catalog = Rc::new(RefCell::new(initial_xkb.clone()));
    let active_layout_idx = Rc::new(Cell::new(initial_active_idx));
    let locale_changed_this_session = Rc::new(Cell::new(false));

    let refresh_undo_buttons: Rc<dyn Fn()> = {
        let history = history.clone();
        let footer = footer.clone();
        Rc::new(move || {
            let h = history.borrow();
            footer.update_sensitivity(h.can_undo(), h.can_redo());
        })
    };

    // ── Card 1: Display Language ────────────────────────────────────────────
    let display_card = make_card(
        "Display Language",
        Some("Preferred languages for desktop applications and menus. The first language sets your primary locale; additional languages act as fallbacks."),
    );

    let preferred_list_box = GtkBox::new(Orientation::Vertical, 6);
    display_card.pack_start(&preferred_list_box, false, false, 0);

    let add_lang_picker = LocalePickerButton::new(
        &initial_locales,
        "Add Language",
        "Search language or locale (e.g. Deutsch, Українська, ja_JP)...",
        0,
        true,
    );
    let add_lang_row = GtkBox::new(Orientation::Horizontal, 8);
    add_lang_row.pack_start(&add_lang_picker.button, false, false, 0);
    display_card.pack_start(&add_lang_row, false, false, 2);

    // Inline banner shown only when active locale(s) are not yet generated in /etc/locale.gen
    let gen_banner = GtkBox::new(Orientation::Horizontal, 10);
    gen_banner.style_context().add_class("kanso-info-banner");
    gen_banner
        .style_context()
        .add_class("kanso-info-banner-warn");
    gen_banner.set_no_show_all(true);
    let gen_icon = Image::from_icon_name(Some("dialog-warning-symbolic"), IconSize::Menu);
    gen_icon.set_pixel_size(16);
    let gen_banner_lbl = Label::new(None);
    gen_banner_lbl.set_halign(Align::Start);
    gen_banner_lbl.set_xalign(0.0);
    gen_banner_lbl.set_line_wrap(true);
    gen_banner_lbl.style_context().add_class("kanso-caption");
    let gen_locale_btn = Button::with_label("Generate Locales…");
    gen_locale_btn
        .style_context()
        .add_class("kanso-btn-primary");
    gen_banner.pack_start(&gen_icon, false, false, 0);
    gen_banner.pack_start(&gen_banner_lbl, true, true, 0);
    gen_banner.pack_end(&gen_locale_btn, false, false, 0);
    gen_icon.show();
    gen_banner_lbl.show();
    gen_locale_btn.show();
    display_card.pack_start(&gen_banner, false, false, 2);

    // Subtle sign-out reminder banner shown after display/region locale mutations
    let relogin_banner = GtkBox::new(Orientation::Horizontal, 8);
    relogin_banner
        .style_context()
        .add_class("kanso-info-banner");
    relogin_banner.set_no_show_all(true);
    let info_icon = Image::from_icon_name(Some("dialog-information-symbolic"), IconSize::Menu);
    info_icon.set_pixel_size(15);
    let relogin_lbl = Label::new(Some(
        "Newly launched apps use the updated language immediately. Sign out and back in for already-running apps and desktop chrome.",
    ));
    relogin_lbl.set_halign(Align::Start);
    relogin_lbl.set_xalign(0.0);
    relogin_lbl.set_line_wrap(true);
    relogin_lbl.style_context().add_class("kanso-caption");
    relogin_lbl.style_context().add_class("kanso-muted");
    relogin_banner.pack_start(&info_icon, false, false, 0);
    relogin_banner.pack_start(&relogin_lbl, true, true, 0);
    info_icon.show();
    relogin_lbl.show();
    display_card.pack_start(&relogin_banner, false, false, 0);

    body.pack_start(&display_card, false, false, 0);

    // ── Card 2: Keyboard Layouts (Input Sources) ────────────────────────────
    let kb_card = make_card(
        "Keyboard Layouts",
        Some("Configure up to 4 simultaneous XKB keyboard input sources. Order sets your default login layout; click Use to switch immediately."),
    );

    let layouts_list_box = GtkBox::new(Orientation::Vertical, 6);
    kb_card.pack_start(&layouts_list_box, false, false, 0);

    let add_layout_row = GtkBox::new(Orientation::Horizontal, 10);
    let add_layout_picker = LayoutAddPickerButton::new(&initial_xkb);
    let layout_cap_lbl = Label::new(Some(""));
    layout_cap_lbl.set_halign(Align::Start);
    layout_cap_lbl.set_xalign(0.0);
    layout_cap_lbl.set_line_wrap(true);
    layout_cap_lbl.style_context().add_class("kanso-caption");
    layout_cap_lbl.style_context().add_class("kanso-muted");
    add_layout_row.pack_start(&add_layout_picker.button, false, false, 0);
    add_layout_row.pack_start(&layout_cap_lbl, true, true, 0);
    kb_card.pack_start(&add_layout_row, false, false, 2);

    add_card_separator(&kb_card);

    // Live Keyboard Layout Test Strip
    let test_row = GtkBox::new(Orientation::Horizontal, 10);
    let test_icon = Image::from_icon_name(Some("input-keyboard-symbolic"), IconSize::Menu);
    test_icon.set_pixel_size(16);
    let active_kb_badge = Label::new(Some("Active: US"));
    active_kb_badge.set_valign(Align::Center);
    active_kb_badge
        .style_context()
        .add_class("kanso-caption-strong");
    active_kb_badge
        .style_context()
        .add_class("kanso-value-badge");

    let test_entry = Entry::new();
    test_entry.set_hexpand(true);
    test_entry.set_placeholder_text(Some(
        "Type here to test your active layout or switching shortcut...",
    ));
    test_entry.style_context().add_class("kanso-test-entry");

    test_row.pack_start(&test_icon, false, false, 0);
    test_row.pack_start(&active_kb_badge, false, false, 0);
    test_row.pack_start(&test_entry, true, true, 0);
    kb_card.pack_start(&test_row, false, false, 2);

    body.pack_start(&kb_card, false, false, 0);

    // ── Card 3: Language Switching Shortcut ─────────────────────────────────
    let shortcut_card = make_card(
        "Language Switching Shortcut",
        Some("Select the shortcut to cycle between keyboard layouts. Saved directly in ~/.config/wayfire.ini so 100% of bindings stay inspectable in wcm."),
    );

    let featured_box = GtkBox::new(Orientation::Vertical, 6);
    let mut featured_widgets = Vec::new();
    for preset in XKB_SWITCH_PRESETS.iter().filter(|p| p.featured) {
        let btn = Button::new();
        btn.set_hexpand(true);
        btn.style_context().add_class("kanso-curve-option");

        let row = GtkBox::new(Orientation::Horizontal, 12);
        let radio_dot = DrawingArea::new();
        radio_dot.set_size_request(16, 16);
        radio_dot.set_valign(Align::Center);

        {
            let opt_code = preset.option;
            let state_draw = state.clone();
            radio_dot.connect_draw(move |da, cr| {
                let selected = matches!(
                    &state_draw.borrow().switch_shortcut,
                    LayoutSwitchShortcut::Xkb(s) if s == opt_code
                );
                draw_radio_dot(da, cr, selected);
                glib::Propagation::Proceed
            });
        }

        let keys_box = make_keycap_row(preset.keys);
        keys_box.set_valign(Align::Center);

        let desc_lbl = Label::new(Some(preset.description));
        desc_lbl.set_halign(Align::End);
        desc_lbl.set_valign(Align::Center);
        desc_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        desc_lbl.style_context().add_class("kanso-caption");
        desc_lbl.style_context().add_class("kanso-muted");

        row.pack_start(&radio_dot, false, false, 0);
        row.pack_start(&keys_box, false, false, 0);
        row.pack_end(&desc_lbl, true, true, 0);
        btn.add(&row);

        featured_box.pack_start(&btn, false, false, 0);
        featured_widgets.push(FeaturedShortcutWidget {
            option: preset.option,
            button: btn,
            radio_dot,
        });
    }
    shortcut_card.pack_start(&featured_box, false, false, 0);

    add_card_separator(&shortcut_card);

    // Secondary XKB shortcuts + Disabled dropdown
    let secondary_presets: Vec<&'static kanso_settings_core::language::XkbSwitchPreset> =
        XKB_SWITCH_PRESETS.iter().filter(|p| !p.featured).collect();
    let mut more_labels: Vec<&str> = vec!["Disabled (None)"];
    more_labels.extend(secondary_presets.iter().map(|p| p.label));
    let (more_row, more_ctrl) = make_setting_row(
        "Other Standard Shortcuts",
        "Additional native XKB layout toggles (e.g. Both Shifts, Alt+Space, Right Alt) or disable switching.",
    );
    let more_shortcut_dd = DropdownButton::new(&more_labels, "Choose shortcut…");
    more_shortcut_dd.set_width(245);
    more_ctrl.pack_start(&more_shortcut_dd.button, false, false, 0);
    shortcut_card.pack_start(&more_row, false, false, 0);

    add_card_separator(&shortcut_card);

    // Custom Wayfire shortcut recorder row
    let (custom_row, custom_ctrl) = make_setting_row(
        "Custom Shortcut",
        "Record any custom key combination (stored as a Wayfire [command] binding). Works on all layouts.",
    );
    let custom_caps_box = GtkBox::new(Orientation::Horizontal, 4);
    custom_caps_box.set_valign(Align::Center);
    let record_btn = ToggleButton::with_label("Record Shortcut…");
    record_btn.style_context().add_class("kanso-btn-secondary");
    record_btn.style_context().add_class("kanso-record-btn");
    let clear_custom_btn = Button::with_label("Clear");
    clear_custom_btn
        .style_context()
        .add_class("kanso-btn-secondary");
    clear_custom_btn.set_no_show_all(true);

    custom_ctrl.pack_start(&custom_caps_box, false, false, 0);
    custom_ctrl.pack_start(&record_btn, false, false, 0);
    custom_ctrl.pack_start(&clear_custom_btn, false, false, 0);
    shortcut_card.pack_start(&custom_row, false, false, 0);

    let conflict_lbl = Label::new(None);
    conflict_lbl.set_halign(Align::Start);
    conflict_lbl.set_xalign(0.0);
    conflict_lbl.set_line_wrap(true);
    conflict_lbl.style_context().add_class("kanso-caption");
    conflict_lbl.style_context().add_class("kanso-status-warn");
    conflict_lbl.set_no_show_all(true);
    shortcut_card.pack_start(&conflict_lbl, false, false, 0);

    add_card_separator(&shortcut_card);

    // Switch on Key Release toggle (ON by default) — ignores app combos like Ctrl+Shift+T
    let (release_row, release_ctrl) = make_setting_row(
        "Switch on Key Release (Ignore App Shortcuts)",
        "Wait until modifier keys are released before switching so app combos like Ctrl+Shift+T or Alt+Shift+Tab don't switch layouts. Applies to Ctrl+Shift, Alt+Shift, and Ctrl+Alt.",
    );
    let switch_on_release_sw = Switch::new();
    switch_on_release_sw.set_active(initial.switch_on_release);
    release_ctrl.pack_start(&switch_on_release_sw, false, false, 0);
    shortcut_card.pack_start(&release_row, false, false, 0);

    let release_mode_hint_lbl = Label::new(None);
    release_mode_hint_lbl.set_halign(Align::Start);
    release_mode_hint_lbl.set_xalign(0.0);
    release_mode_hint_lbl.set_line_wrap(true);
    release_mode_hint_lbl
        .style_context()
        .add_class("kanso-caption");
    release_mode_hint_lbl
        .style_context()
        .add_class("kanso-muted");
    shortcut_card.pack_start(&release_mode_hint_lbl, false, false, 0);

    body.pack_start(&shortcut_card, false, false, 0);

    // ── Card 4: Regional Formats ────────────────────────────────────────────
    let formats_card = make_card(
        "Regional Formats",
        Some("Control date, time, number, currency, measurement unit, and paper size conventions independently of your display language."),
    );

    let (same_row, same_ctrl) = make_setting_row(
        "Match Display Language",
        "Use regional formats matching your primary display language.",
    );
    let formats_same_sw = Switch::new();
    formats_same_sw.set_active(initial.formats_locale.is_none());
    same_ctrl.pack_start(&formats_same_sw, false, false, 0);
    formats_card.pack_start(&same_row, false, false, 0);

    let region_labels: Vec<&str> = RegionFormatPreset::ALL.iter().map(|p| p.label()).collect();
    let initial_region_label = region_format_dropdown_label(&initial, &initial_locales);
    let (region_row, region_ctrl) = make_setting_row(
        "Region Format",
        "Date, time, number, and currency format preset (supported across native & Flatpak apps).",
    );
    let region_dd = DropdownButton::new(&region_labels, &initial_region_label);
    region_dd.set_width(290);
    region_dd
        .button
        .set_sensitive(initial.formats_locale.is_some());
    region_ctrl.pack_start(&region_dd.button, false, false, 0);
    formats_card.pack_start(&region_row, false, false, 0);

    let meas_labels: Vec<&str> = MeasurementOverride::ALL.iter().map(|m| m.label()).collect();
    let (meas_row, meas_ctrl) = make_setting_row(
        "Measurement Units",
        "Override metric or imperial units independently of regional format.",
    );
    let meas_dd = DropdownButton::new(&meas_labels, initial.measurement_override.label());
    meas_dd.set_width(245);
    meas_ctrl.pack_start(&meas_dd.button, false, false, 0);
    formats_card.pack_start(&meas_row, false, false, 0);

    let paper_labels: Vec<&str> = PaperOverride::ALL.iter().map(|p| p.label()).collect();
    let (paper_row, paper_ctrl) = make_setting_row(
        "Default Paper Size",
        "Override A4 or US Letter paper format for printing and documents.",
    );
    let paper_dd = DropdownButton::new(&paper_labels, initial.paper_override.label());
    paper_dd.set_width(245);
    paper_ctrl.pack_start(&paper_dd.button, false, false, 0);
    formats_card.pack_start(&paper_row, false, false, 0);

    // Live Format Preview Box
    let preview_box = GtkBox::new(Orientation::Vertical, 6);
    preview_box.style_context().add_class("kanso-preview-box");
    let preview_hdr = Label::new(Some("FORMAT PREVIEW"));
    preview_hdr.set_halign(Align::Start);
    preview_hdr.style_context().add_class("kanso-overline");
    preview_hdr.style_context().add_class("kanso-muted");
    preview_box.pack_start(&preview_hdr, false, false, 0);

    let preview_grid = Grid::new();
    preview_grid.set_column_spacing(22);
    preview_grid.set_row_spacing(4);
    preview_grid.set_hexpand(true);

    let preview_widgets = Rc::new(FormatPreviewWidgets {
        date_long: add_preview_cell(&preview_grid, 0, 0, "Date"),
        date_short: add_preview_cell(&preview_grid, 0, 1, "Short Date"),
        time_sample: add_preview_cell(&preview_grid, 0, 2, "Time"),
        number_sample: add_preview_cell(&preview_grid, 0, 3, "Numbers"),
        currency_sample: add_preview_cell(&preview_grid, 2, 0, "Currency"),
        measurement: add_preview_cell(&preview_grid, 2, 1, "Units"),
        paper: add_preview_cell(&preview_grid, 2, 2, "Paper"),
        week_start: add_preview_cell(&preview_grid, 2, 3, "Week Starts"),
    });
    preview_box.pack_start(&preview_grid, false, false, 0);
    formats_card.pack_start(&preview_box, false, false, 2);

    add_card_separator(&formats_card);

    // System-wide & Reset row
    let (sys_row, sys_ctrl) = make_setting_row(
        "Login Screen & System Defaults",
        "Apply display language, regional formats, and keyboard layout to /etc/locale.conf, TTY console, and greetd login screen.",
    );
    let reset_btn = Button::with_label("Reset Defaults");
    reset_btn.style_context().add_class("kanso-btn-secondary");
    let apply_sys_btn = Button::with_label("Apply System-Wide…");
    apply_sys_btn
        .style_context()
        .add_class("kanso-btn-secondary");
    sys_ctrl.pack_start(&reset_btn, false, false, 0);
    sys_ctrl.pack_start(&apply_sys_btn, false, false, 0);
    formats_card.pack_start(&sys_row, false, false, 0);

    body.pack_start(&formats_card, false, false, 0);

    let featured_widgets = Rc::new(featured_widgets);
    let secondary_presets = Rc::new(secondary_presets);

    // ── Unified UI Sync + Apply Engine ──────────────────────────────────────
    let sync_ui_slot: SyncUiSlot = Rc::new(RefCell::new(None));
    let commit_change_slot: CommitChangeSlot = Rc::new(RefCell::new(None));

    let sync_ui: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let suppress = suppress.clone();
        let locales_catalog = locales_catalog.clone();
        let generated_locales = generated_locales.clone();
        let xkb_catalog = xkb_catalog.clone();
        let active_layout_idx = active_layout_idx.clone();
        let locale_changed_this_session = locale_changed_this_session.clone();
        let preferred_list_box = preferred_list_box.clone();
        let gen_banner = gen_banner.clone();
        let gen_banner_lbl = gen_banner_lbl.clone();
        let relogin_banner = relogin_banner.clone();
        let layouts_list_box = layouts_list_box.clone();
        let add_layout_picker = add_layout_picker.clone();
        let layout_cap_lbl = layout_cap_lbl.clone();
        let active_kb_badge = active_kb_badge.clone();
        let featured_widgets = featured_widgets.clone();
        let secondary_presets = secondary_presets.clone();
        let more_shortcut_dd = more_shortcut_dd.clone();
        let custom_caps_box = custom_caps_box.clone();
        let clear_custom_btn = clear_custom_btn.clone();
        let conflict_lbl = conflict_lbl.clone();
        let switch_on_release_sw = switch_on_release_sw.clone();
        let release_mode_hint_lbl = release_mode_hint_lbl.clone();
        let formats_same_sw = formats_same_sw.clone();
        let region_dd = region_dd.clone();
        let meas_dd = meas_dd.clone();
        let paper_dd = paper_dd.clone();
        let preview_widgets = preview_widgets.clone();
        let sync_ui_slot = sync_ui_slot.clone();
        let commit_change_slot = commit_change_slot.clone();
        let footer = footer.clone();

        Rc::new(move || {
            let cfg = state.borrow().clone();
            let loc_cat = locales_catalog.borrow();
            let gen_set = generated_locales.borrow();
            let xkb_cat = xkb_catalog.borrow();

            suppress.set(true);

            // 1. Rebuild Preferred Display Languages list
            for child in preferred_list_box.children() {
                preferred_list_box.remove(&child);
            }
            let lang_count = cfg.preferred_languages.len();
            for (idx, code) in cfg.preferred_languages.iter().enumerate() {
                let row = GtkBox::new(Orientation::Horizontal, 10);
                row.style_context().add_class("kanso-lang-row");
                if idx == 0 {
                    row.style_context().add_class("kanso-lang-row-active");
                }

                let left = GtkBox::new(Orientation::Vertical, 2);
                left.set_hexpand(true);

                let title_line = GtkBox::new(Orientation::Horizontal, 8);
                let display_name = loc_cat
                    .iter()
                    .find(|l| l.code == *code)
                    .map(LocaleInfo::picker_label)
                    .unwrap_or_else(|| code.clone());
                let name_lbl = Label::new(Some(&display_name));
                name_lbl.set_halign(Align::Start);
                name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                name_lbl.style_context().add_class("kanso-body-strong");
                title_line.pack_start(&name_lbl, false, false, 0);

                if idx == 0 {
                    let pri = Label::new(Some("Primary"));
                    pri.set_valign(Align::Center);
                    pri.style_context().add_class("kanso-micro-strong");
                    pri.style_context().add_class("kanso-badge-accent");
                    title_line.pack_start(&pri, false, false, 0);
                }
                if !kanso_settings_core::language::is_locale_in_generated_set(code, &gen_set) {
                    let warn = Label::new(Some("Not generated"));
                    warn.set_valign(Align::Center);
                    warn.style_context().add_class("kanso-micro-strong");
                    warn.style_context().add_class("kanso-badge-warn");
                    title_line.pack_start(&warn, false, false, 0);
                }

                let sub_lbl = Label::new(Some(code));
                sub_lbl.set_halign(Align::Start);
                sub_lbl.style_context().add_class("kanso-micro");
                sub_lbl.style_context().add_class("kanso-monospace");
                sub_lbl.style_context().add_class("kanso-muted");

                left.pack_start(&title_line, false, false, 0);
                left.pack_start(&sub_lbl, false, false, 0);
                row.pack_start(&left, true, true, 0);

                let controls = GtkBox::new(Orientation::Horizontal, 4);
                controls.set_valign(Align::Center);
                bind_setting_label_highlight(&name_lbl, &controls);

                if lang_count > 1 {
                    let up_btn = make_small_icon_btn("go-up-symbolic", "Move up");
                    up_btn.set_sensitive(idx > 0);
                    {
                        let state = state.clone();
                        let commit_slot = commit_change_slot.clone();
                        up_btn.connect_clicked(move |_| {
                            let mut next = state.borrow().clone();
                            if next.move_preferred_language(idx, idx.saturating_sub(1)) {
                                if let Some(f) = commit_slot.borrow().as_ref() {
                                    f(next, "Updated preferred language order.", true, true);
                                }
                            }
                        });
                    }

                    let down_btn = make_small_icon_btn("go-down-symbolic", "Move down");
                    down_btn.set_sensitive(idx + 1 < lang_count);
                    {
                        let state = state.clone();
                        let commit_slot = commit_change_slot.clone();
                        down_btn.connect_clicked(move |_| {
                            let mut next = state.borrow().clone();
                            if next.move_preferred_language(idx, idx + 1) {
                                if let Some(f) = commit_slot.borrow().as_ref() {
                                    f(next, "Updated preferred language order.", true, true);
                                }
                            }
                        });
                    }

                    let del_btn = make_small_icon_btn("list-remove-symbolic", "Remove language");
                    {
                        let state = state.clone();
                        let commit_slot = commit_change_slot.clone();
                        del_btn.connect_clicked(move |_| {
                            let mut next = state.borrow().clone();
                            if next.remove_preferred_language(idx) {
                                if let Some(f) = commit_slot.borrow().as_ref() {
                                    f(next, "Removed language from preferred list.", true, true);
                                }
                            }
                        });
                    }

                    controls.pack_start(&up_btn, false, false, 0);
                    controls.pack_start(&down_btn, false, false, 0);
                    controls.pack_start(&del_btn, false, false, 0);
                }

                row.pack_end(&controls, false, false, 0);
                preferred_list_box.pack_start(&row, false, false, 0);
            }
            preferred_list_box.show_all();

            // Ungenerated locale banner
            let missing = cfg.missing_generated_locales(&gen_set);
            if missing.is_empty() {
                gen_banner.hide();
            } else {
                let list_str = missing.join(", ");
                gen_banner_lbl.set_text(&format!(
                    "Locale {} is not generated yet. Generate it so apps render translations and regional formats accurately.",
                    list_str
                ));
                gen_banner.show();
            }

            if locale_changed_this_session.get() {
                relogin_banner.show();
            } else {
                relogin_banner.hide();
            }

            // 2. Rebuild Keyboard Layouts list
            for child in layouts_list_box.children() {
                layouts_list_box.remove(&child);
            }
            let kb_count = cfg.keyboard_layouts.len();
            let cur_active = active_layout_idx.get().min(kb_count.saturating_sub(1));
            for (idx, entry) in cfg.keyboard_layouts.iter().enumerate() {
                let is_active = idx == cur_active;
                let (badge_txt, title_txt, spec_txt) = xkb_cat.describe_entry(entry);

                let row = GtkBox::new(Orientation::Horizontal, 10);
                row.style_context().add_class("kanso-lang-row");
                if is_active {
                    row.style_context().add_class("kanso-lang-row-active");
                }

                let badge = Label::new(Some(&badge_txt));
                badge.set_valign(Align::Center);
                badge.style_context().add_class("kanso-caption-strong");
                badge.style_context().add_class("kanso-monospace");
                badge.style_context().add_class("kanso-lang-code-badge");
                if is_active {
                    badge.style_context().add_class("kanso-lang-code-active");
                }
                row.pack_start(&badge, false, false, 0);

                let left = GtkBox::new(Orientation::Vertical, 1);
                left.set_hexpand(true);

                let title_line = GtkBox::new(Orientation::Horizontal, 8);
                let title_lbl = Label::new(Some(&title_txt));
                title_lbl.set_halign(Align::Start);
                title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                title_lbl.style_context().add_class("kanso-body-strong");
                title_line.pack_start(&title_lbl, false, false, 0);

                if is_active {
                    let active_pill = Label::new(Some("Active"));
                    active_pill.set_valign(Align::Center);
                    active_pill.style_context().add_class("kanso-micro-strong");
                    active_pill.style_context().add_class("kanso-badge-accent");
                    title_line.pack_start(&active_pill, false, false, 0);
                }

                let sub_lbl = Label::new(Some(&spec_txt));
                sub_lbl.set_halign(Align::Start);
                sub_lbl.style_context().add_class("kanso-micro");
                sub_lbl.style_context().add_class("kanso-monospace");
                sub_lbl.style_context().add_class("kanso-muted");

                left.pack_start(&title_line, false, false, 0);
                left.pack_start(&sub_lbl, false, false, 0);
                row.pack_start(&left, true, true, 0);

                let controls = GtkBox::new(Orientation::Horizontal, 4);
                controls.set_valign(Align::Center);
                bind_setting_label_highlight(&title_lbl, &controls);

                if kb_count > 1 && !is_active {
                    let use_btn = Button::with_label("Use");
                    use_btn.style_context().add_class("kanso-btn-secondary");
                    use_btn.set_tooltip_text(Some("Switch active keyboard layout now"));
                    let active_idx_ref = active_layout_idx.clone();
                    let footer_ref = footer.clone();
                    let title_for_status = title_txt.clone();
                    let sync_slot_ref = sync_ui_slot.clone();
                    use_btn.connect_clicked(move |_| match set_wayfire_keyboard_layout(idx) {
                        Ok(()) => {
                            active_idx_ref.set(idx);
                            footer_ref.set_status_ok(&format!(
                                "Switched active keyboard layout to {title_for_status}."
                            ));
                            if let Some(f) = sync_slot_ref.borrow().as_ref() {
                                f();
                            }
                        }
                        Err(err) => {
                            footer_ref.set_status_warn(&format!(
                                "Could not switch keyboard layout via Wayfire IPC: {err}"
                            ));
                        }
                    });
                    controls.pack_start(&use_btn, false, false, 0);
                }

                if kb_count > 1 {
                    let up_btn = make_small_icon_btn("go-up-symbolic", "Move up");
                    up_btn.set_sensitive(idx > 0);
                    {
                        let state = state.clone();
                        let commit_slot = commit_change_slot.clone();
                        up_btn.connect_clicked(move |_| {
                            let mut next = state.borrow().clone();
                            if next.move_keyboard_layout(idx, idx.saturating_sub(1)) {
                                if let Some(f) = commit_slot.borrow().as_ref() {
                                    f(next, "Reordered keyboard layouts.", true, false);
                                }
                            }
                        });
                    }

                    let down_btn = make_small_icon_btn("go-down-symbolic", "Move down");
                    down_btn.set_sensitive(idx + 1 < kb_count);
                    {
                        let state = state.clone();
                        let commit_slot = commit_change_slot.clone();
                        down_btn.connect_clicked(move |_| {
                            let mut next = state.borrow().clone();
                            if next.move_keyboard_layout(idx, idx + 1) {
                                if let Some(f) = commit_slot.borrow().as_ref() {
                                    f(next, "Reordered keyboard layouts.", true, false);
                                }
                            }
                        });
                    }

                    let del_btn = make_small_icon_btn("list-remove-symbolic", "Remove layout");
                    {
                        let state = state.clone();
                        let commit_slot = commit_change_slot.clone();
                        del_btn.connect_clicked(move |_| {
                            let mut next = state.borrow().clone();
                            if next.remove_keyboard_layout(idx) {
                                if let Some(f) = commit_slot.borrow().as_ref() {
                                    f(next, "Removed keyboard layout.", true, false);
                                }
                            }
                        });
                    }

                    controls.pack_start(&up_btn, false, false, 0);
                    controls.pack_start(&down_btn, false, false, 0);
                    controls.pack_start(&del_btn, false, false, 0);
                }

                row.pack_end(&controls, false, false, 0);
                layouts_list_box.pack_start(&row, false, false, 0);
            }
            layouts_list_box.show_all();

            let at_limit = kb_count >= MAX_XKB_LAYOUTS;
            add_layout_picker.button.set_sensitive(!at_limit);
            layout_cap_lbl.set_text(if at_limit {
                "Maximum 4 simultaneous XKB layouts reached."
            } else {
                ""
            });

            if let Some(active_entry) = cfg.keyboard_layouts.get(cur_active) {
                let (badge, title, _) = xkb_cat.describe_entry(active_entry);
                active_kb_badge.set_text(&format!("Active: {badge} · {title}"));
            }

            // 3. Sync Language Switching Shortcut controls
            for fw in featured_widgets.iter() {
                let is_sel = matches!(
                    &cfg.switch_shortcut,
                    LayoutSwitchShortcut::Xkb(opt) if opt == fw.option
                );
                let ctx = fw.button.style_context();
                if is_sel {
                    ctx.add_class("kanso-curve-option-active");
                } else {
                    ctx.remove_class("kanso-curve-option-active");
                }
                fw.radio_dot.queue_draw();
            }

            let dd_label = match &cfg.switch_shortcut {
                LayoutSwitchShortcut::None => "Disabled (None)".to_string(),
                LayoutSwitchShortcut::Xkb(opt) => {
                    if let Some(p) = secondary_presets.iter().find(|p| p.option == opt) {
                        p.label.to_string()
                    } else if find_xkb_switch_preset(opt).is_some() {
                        "More shortcuts…".to_string()
                    } else {
                        opt.clone()
                    }
                }
                LayoutSwitchShortcut::Custom(_) => "More shortcuts…".to_string(),
            };
            more_shortcut_dd.set_label_quiet(&dd_label);

            for child in custom_caps_box.children() {
                custom_caps_box.remove(&child);
            }
            match &cfg.switch_shortcut {
                LayoutSwitchShortcut::Custom(binding) if !binding.trim().is_empty() => {
                    let caps = format_wayfire_binding_keycaps(binding);
                    let cap_refs: Vec<&str> = caps.iter().map(String::as_str).collect();
                    let caps_row = make_keycap_row(&cap_refs);
                    custom_caps_box.pack_start(&caps_row, false, false, 0);
                    custom_caps_box.show_all();
                    clear_custom_btn.show();

                    let wf_text = fs::read_to_string(paths.wayfire_ini()).unwrap_or_default();
                    if let Some(conflict) = find_wayfire_binding_conflict(&wf_text, binding) {
                        conflict_lbl.set_text(&format!(
                            "Warning: this shortcut is also bound to `{conflict}` in wayfire.ini."
                        ));
                        conflict_lbl.show();
                    } else {
                        conflict_lbl.hide();
                    }
                }
                _ => {
                    let none_lbl = Label::new(Some("Not set"));
                    none_lbl.style_context().add_class("kanso-caption");
                    none_lbl.style_context().add_class("kanso-muted");
                    custom_caps_box.pack_start(&none_lbl, false, false, 0);
                    custom_caps_box.show_all();
                    clear_custom_btn.hide();

                    if let Some(rel_binding) = cfg
                        .switch_shortcut
                        .active_release_binding(cfg.switch_on_release)
                    {
                        let wf_text = fs::read_to_string(paths.wayfire_ini()).unwrap_or_default();
                        if let Some(conflict) = find_wayfire_binding_conflict(&wf_text, rel_binding)
                        {
                            conflict_lbl.set_text(&format!(
                                "Warning: `{rel_binding}` is also bound to `{conflict}` in wayfire.ini."
                            ));
                            conflict_lbl.show();
                        } else {
                            conflict_lbl.hide();
                        }
                    } else {
                        conflict_lbl.hide();
                    }
                }
            }

            switch_on_release_sw.set_active(cfg.switch_on_release);
            let release_hint = if cfg.switch_shortcut.supports_release_only() {
                if cfg.switch_on_release {
                    "Active — tapping alone switches on release; app combos like Ctrl+Shift+T, Ctrl+Shift+Click, or Alt+Shift+Tab are ignored."
                } else {
                    "Off — switching triggers immediately on key press via XKB."
                }
            } else if cfg.switch_shortcut.is_key_based_xkb() {
                "Not needed for key-based shortcuts — active automatically when Ctrl+Shift, Alt+Shift, or Ctrl+Alt is selected."
            } else if matches!(cfg.switch_shortcut, LayoutSwitchShortcut::Xkb(_)) {
                "This side-specific XKB toggle fires on press; choose Ctrl+Shift, Alt+Shift, or Ctrl+Alt for release-only switching."
            } else {
                "Applies automatically when Ctrl+Shift, Alt+Shift, or Ctrl+Alt is selected."
            };
            release_mode_hint_lbl.set_text(release_hint);

            // 4. Sync Regional Formats controls & live preview
            let same_as_display = cfg.formats_locale.is_none();
            formats_same_sw.set_active(same_as_display);
            if same_as_display && region_dd.button.is_active() {
                region_dd.button.set_active(false);
            }
            region_dd.button.set_sensitive(!same_as_display);
            region_dd.button.set_tooltip_text(if same_as_display {
                Some("Turn off \"Match Display Language\" to choose an independent region format.")
            } else {
                None
            });

            let eff_fmt = cfg.effective_formats_locale();
            let region_label = region_format_dropdown_label(&cfg, &loc_cat);
            region_dd.set_label_quiet(&region_label);

            meas_dd.set_label_quiet(cfg.measurement_override.label());
            paper_dd.set_label_quiet(cfg.paper_override.label());

            let preview = compute_format_preview(
                &paths,
                eff_fmt,
                cfg.measurement_override,
                cfg.paper_override,
            );
            apply_format_preview(&preview_widgets, &preview);

            suppress.set(false);
        })
    };
    *sync_ui_slot.borrow_mut() = Some(sync_ui.clone());

    let commit_change: CommitChangeFn = {
        let paths = paths.clone();
        let state = state.clone();
        let history = history.clone();
        let locale_changed_this_session = locale_changed_this_session.clone();
        let sync_ui = sync_ui.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        let footer = footer.clone();
        Rc::new(
            move |next: LanguageConfig, msg: &str, record_hist: bool, is_locale_change: bool| {
                match apply_language_config(&paths, &next, false) {
                    Ok(_) => {
                        *state.borrow_mut() = next.clone();
                        if is_locale_change {
                            locale_changed_this_session.set(true);
                        }
                        if record_hist {
                            history.borrow_mut().record(next);
                        }
                        sync_ui();
                        refresh_undo_buttons();
                        schedule_refocus_own_window();
                        footer.set_status_ok(msg);
                    }
                    Err(err) => {
                        footer
                            .set_status_warn(&format!("Failed to apply language settings: {err}"));
                    }
                }
            },
        )
    };
    *commit_change_slot.borrow_mut() = Some(commit_change.clone());

    // Initial render
    sync_ui();

    // Background discovery of full glibc locales (~340) and full XKB catalog (~99 layouts)
    let refresh_catalogs: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let locales_catalog = locales_catalog.clone();
        let generated_locales = generated_locales.clone();
        let xkb_catalog = xkb_catalog.clone();
        let add_lang_picker = add_lang_picker.clone();
        let add_layout_picker = add_layout_picker.clone();
        let sync_ui = sync_ui.clone();
        Rc::new(move || {
            let paths_bg = paths.clone();
            let (tx, rx) = mpsc::channel::<(BTreeSet<String>, Vec<LocaleInfo>, XkbCatalog)>();
            thread::spawn(move || {
                let gen = discover_generated_locales(&paths_bg);
                let locs = discover_locales(&paths_bg);
                let xkb = discover_xkb_catalog(&paths_bg);
                let _ = tx.send((gen, locs, xkb));
            });

            let locales_catalog = locales_catalog.clone();
            let generated_locales = generated_locales.clone();
            let xkb_catalog = xkb_catalog.clone();
            let add_lang_picker = add_lang_picker.clone();
            let add_layout_picker = add_layout_picker.clone();
            let sync_ui = sync_ui.clone();
            glib::timeout_add_local(Duration::from_millis(20), move || match rx.try_recv() {
                Ok((gen, locs, xkb)) => {
                    *generated_locales.borrow_mut() = gen;
                    add_lang_picker.set_locales(&locs);
                    *locales_catalog.borrow_mut() = locs;
                    add_layout_picker.set_catalog(xkb.clone());
                    *xkb_catalog.borrow_mut() = xkb;
                    sync_ui();
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            });
        })
    };
    refresh_catalogs();

    // ── Wire Interactions ───────────────────────────────────────────────────
    // 1. Add Preferred Display Language
    {
        let state = state.clone();
        let commit_change = commit_change.clone();
        add_lang_picker.connect_picked(move |code| {
            let mut next = state.borrow().clone();
            if next.add_preferred_language(code.clone()) {
                commit_change(
                    next,
                    &format!("Added {code} to preferred display languages."),
                    true,
                    true,
                );
            }
        });
    }

    // 2. Generate missing locales via pkexec
    {
        let state = state.clone();
        let generated_locales = generated_locales.clone();
        let gen_locale_btn = gen_locale_btn.clone();
        let footer = footer.clone();
        let refresh_catalogs = refresh_catalogs.clone();
        gen_locale_btn.connect_clicked(move |btn| {
            let missing = state
                .borrow()
                .missing_generated_locales(&generated_locales.borrow());
            if missing.is_empty() {
                return;
            }
            btn.set_sensitive(false);
            btn.set_label("Generating…");
            footer.set_status_ok(&format!(
                "Requesting admin permission to generate {}…",
                missing.join(", ")
            ));

            let (tx, rx) = mpsc::channel::<io_result_string>();
            thread::spawn(move || {
                let _ = tx.send(run_pkexec_generate_locales(&missing));
            });

            let btn_ui = btn.clone();
            let footer_ui = footer.clone();
            let refresh_ui = refresh_catalogs.clone();
            glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
                Ok(Ok(_)) => {
                    btn_ui.set_sensitive(true);
                    btn_ui.set_label("Generate Locales…");
                    footer_ui.set_status_ok("Generated selected system locales successfully.");
                    refresh_ui();
                    glib::ControlFlow::Break
                }
                Ok(Err(err)) => {
                    btn_ui.set_sensitive(true);
                    btn_ui.set_label("Generate Locales…");
                    footer_ui.set_status_warn(&format!("Locale generation: {err}"));
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    btn_ui.set_sensitive(true);
                    btn_ui.set_label("Generate Locales…");
                    glib::ControlFlow::Break
                }
            });
        });
    }

    // 3. Add Keyboard Layout
    {
        let state = state.clone();
        let commit_change = commit_change.clone();
        add_layout_picker.connect_added(move |entry| {
            let mut next = state.borrow().clone();
            let prev_shortcut = next.switch_shortcut.clone();
            if next.add_keyboard_layout(entry.clone()) {
                let msg = if prev_shortcut == LayoutSwitchShortcut::None
                    && next.switch_shortcut != LayoutSwitchShortcut::None
                {
                    format!(
                        "Added layout '{}' and enabled {} switching shortcut.",
                        entry.spec_string(),
                        next.switch_shortcut.display_label()
                    )
                } else {
                    format!("Added keyboard layout '{}'.", entry.spec_string())
                };
                commit_change(next, &msg, true, false);
            }
        });
    }

    // 4. Featured Language Switching Shortcut cards
    for fw in featured_widgets.iter() {
        let opt = fw.option;
        let label = find_xkb_switch_preset(opt).map(|p| p.label).unwrap_or(opt);
        let state = state.clone();
        let commit_change = commit_change.clone();
        let record_btn = record_btn.clone();
        fw.button.connect_clicked(move |_| {
            if record_btn.is_active() {
                record_btn.set_active(false);
            }
            let target = LayoutSwitchShortcut::Xkb(opt.to_string());
            if state.borrow().switch_shortcut == target {
                return;
            }
            let mut next = state.borrow().clone();
            next.switch_shortcut = target;
            commit_change(
                next,
                &format!("Language switching shortcut set to {label}."),
                true,
                false,
            );
        });
    }

    // 5. Other Standard Shortcuts dropdown
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let secondary_presets = secondary_presets.clone();
        let commit_change = commit_change.clone();
        let record_btn = record_btn.clone();
        more_shortcut_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if record_btn.is_active() {
                record_btn.set_active(false);
            }
            let (shortcut, msg) = if idx == 0 {
                (
                    LayoutSwitchShortcut::None,
                    "Disabled keyboard layout switching shortcut.".to_string(),
                )
            } else if let Some(preset) = secondary_presets.get(idx - 1) {
                (
                    LayoutSwitchShortcut::Xkb(preset.option.to_string()),
                    format!("Language switching shortcut set to {}.", preset.label),
                )
            } else {
                return;
            };
            let mut next = state.borrow().clone();
            if next.switch_shortcut == shortcut {
                return;
            }
            next.switch_shortcut = shortcut;
            commit_change(next, &msg, true, false);
        });
    }

    // 6. Custom Shortcut Recorder (uses hardware evdev keycode so non-Latin layouts record accurately!)
    {
        let footer = footer.clone();
        record_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                btn.set_label("Press keys… (Esc to cancel)");
                btn.style_context().add_class("kanso-recording");
                btn.grab_focus();
                footer.set_status_ok(
                    "Press your desired shortcut (e.g. Super+`, Ctrl+Alt+Space) or Esc to cancel.",
                );
            } else {
                btn.set_label("Record Shortcut…");
                btn.style_context().remove_class("kanso-recording");
            }
        });
    }
    {
        let state = state.clone();
        let commit_change = commit_change.clone();
        let footer = footer.clone();
        record_btn.connect_key_press_event(move |btn, ev| {
            if !btn.is_active() {
                return glib::Propagation::Proceed;
            }
            let kv = ev.keyval();
            if kv == gdk::keys::constants::Escape {
                btn.set_active(false);
                footer.set_status_ok("Cancelled shortcut recording.");
                return glib::Propagation::Stop;
            }
            // Ignore bare modifier keys while user holds them to compose a chord
            if is_modifier_keyval(kv) {
                return glib::Propagation::Stop;
            }

            let hw = ev.hardware_keycode();
            let evdev_code = hw.saturating_sub(8);
            let Some(key_name) = evdev_keycode_to_wayfire_key(evdev_code) else {
                footer.set_status_warn(
                    "Unsupported key for Wayfire shortcut. Try a letter, Space, Tab, Grave (`), or Function key.",
                );
                return glib::Propagation::Stop;
            };

            let mods = ev.state();
            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let alt = mods.contains(ModifierType::MOD1_MASK);
            let shift = mods.contains(ModifierType::SHIFT_MASK);
            let super_mod = mods.contains(ModifierType::SUPER_MASK)
                || mods.contains(ModifierType::META_MASK)
                || mods.contains(ModifierType::MOD4_MASK);

            let is_dedicated_key = matches!(
                key_name,
                "KEY_CAPSLOCK"
                    | "KEY_SCROLLLOCK"
                    | "KEY_COMPOSE"
                    | "KEY_PAUSE"
                    | "KEY_F1"
                    | "KEY_F2"
                    | "KEY_F3"
                    | "KEY_F4"
                    | "KEY_F5"
                    | "KEY_F6"
                    | "KEY_F7"
                    | "KEY_F8"
                    | "KEY_F9"
                    | "KEY_F10"
                    | "KEY_F11"
                    | "KEY_F12"
                    | "KEY_F13"
                    | "KEY_F14"
                    | "KEY_F15"
                    | "KEY_F16"
                    | "KEY_F17"
                    | "KEY_F18"
                    | "KEY_F19"
                    | "KEY_F20"
            );
            if !ctrl && !alt && !super_mod && !is_dedicated_key {
                footer.set_status_warn(
                    "Include a modifier (Super, Ctrl, or Alt) so normal typing isn't intercepted.",
                );
                return glib::Propagation::Stop;
            }

            let binding = format_wayfire_binding(ctrl, alt, shift, super_mod, key_name);
            let pretty = format_wayfire_binding_keycaps(&binding).join(" + ");
            btn.set_active(false);

            let mut next = state.borrow().clone();
            next.switch_shortcut = LayoutSwitchShortcut::Custom(binding);
            commit_change(
                next,
                &format!("Custom language switching shortcut set to {pretty}."),
                true,
                false,
            );
            glib::Propagation::Stop
        });
    }
    {
        let record_btn = record_btn.clone();
        record_btn.connect_focus_out_event(|btn, _| {
            if btn.is_active() {
                btn.set_active(false);
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let commit_change = commit_change.clone();
        clear_custom_btn.connect_clicked(move |_| {
            let mut next = state.borrow().clone();
            next.switch_shortcut = LayoutSwitchShortcut::None;
            commit_change(
                next,
                "Cleared custom language switching shortcut.",
                true,
                false,
            );
        });
    }

    // 6b. Switch on Key Release (Ignore App Shortcuts) toggle
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let commit_change = commit_change.clone();
        switch_on_release_sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                let mut next = state.borrow().clone();
                if next.switch_on_release != active {
                    next.switch_on_release = active;
                    let msg = if active {
                        if next.switch_shortcut.supports_release_only() {
                            "Enabled switch on key release (app shortcuts like Ctrl+Shift+T are now ignored)."
                        } else {
                            "Enabled switch on key release for modifier-only shortcuts."
                        }
                    } else if next.switch_shortcut.supports_release_only() {
                        "Disabled switch on key release (switching now fires on press via XKB)."
                    } else {
                        "Disabled switch on key release for modifier-only shortcuts."
                    };
                    commit_change(next, msg, true, false);
                }
            }
            glib::Propagation::Proceed
        });
    }

    // 7. Regional Formats controls
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let commit_change = commit_change.clone();
        formats_same_sw.connect_state_set(move |_, active| {
            if !suppress.get() {
                let mut next = state.borrow().clone();
                if active {
                    next.formats_locale = None;
                } else {
                    let fallback = RegionFormatPreset::for_locale_fallback(next.primary_language());
                    next.formats_locale = Some(fallback.locale().to_string());
                }
                commit_change(
                    next,
                    if active {
                        "Regional formats now match your Display Language."
                    } else {
                        "Independent regional format unlocked — pick a format preset below."
                    },
                    true,
                    true,
                );
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let commit_change = commit_change.clone();
        region_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&preset) = RegionFormatPreset::ALL.get(idx) {
                let mut next = state.borrow().clone();
                next.formats_locale = Some(preset.locale().to_string());
                commit_change(
                    next,
                    &format!("Regional formats set to {}.", preset.label()),
                    true,
                    true,
                );
            }
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let commit_change = commit_change.clone();
        meas_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&mode) = MeasurementOverride::ALL.get(idx) {
                let mut next = state.borrow().clone();
                next.measurement_override = mode;
                commit_change(
                    next,
                    &format!("Measurement units set to {}.", mode.label()),
                    true,
                    true,
                );
            }
        });
    }
    {
        let state = state.clone();
        let suppress = suppress.clone();
        let commit_change = commit_change.clone();
        paper_dd.connect_selected(move |idx, _| {
            if suppress.get() {
                return;
            }
            if let Some(&mode) = PaperOverride::ALL.get(idx) {
                let mut next = state.borrow().clone();
                next.paper_override = mode;
                commit_change(
                    next,
                    &format!("Default paper size set to {}.", mode.label()),
                    true,
                    true,
                );
            }
        });
    }

    // 8. Apply System-Wide (login screen + /etc/locale.conf + TTY keymap) via pkexec
    {
        let state = state.clone();
        let footer = footer.clone();
        let refresh_catalogs = refresh_catalogs.clone();
        apply_sys_btn.connect_clicked(move |btn| {
            let cfg = state.borrow().clone();
            btn.set_sensitive(false);
            btn.set_label("Applying…");
            footer.set_status_ok(
                "Requesting admin permission to apply language & keyboard to system and login screen…",
            );

            let (tx, rx) = mpsc::channel::<io_result_string>();
            thread::spawn(move || {
                let _ = tx.send(run_pkexec_apply_system_wide(&cfg));
            });

            let btn_ui = btn.clone();
            let footer_ui = footer.clone();
            let refresh_ui = refresh_catalogs.clone();
            glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
                Ok(Ok(_)) => {
                    btn_ui.set_sensitive(true);
                    btn_ui.set_label("Apply System-Wide…");
                    footer_ui.set_status_ok(
                        "Applied language, regional formats, and keyboard layout system-wide (including login screen).",
                    );
                    refresh_ui();
                    glib::ControlFlow::Break
                }
                Ok(Err(err)) => {
                    btn_ui.set_sensitive(true);
                    btn_ui.set_label("Apply System-Wide…");
                    footer_ui.set_status_warn(&format!("System-wide apply: {err}"));
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    btn_ui.set_sensitive(true);
                    btn_ui.set_label("Apply System-Wide…");
                    glib::ControlFlow::Break
                }
            });
        });
    }

    // 9. Reset Defaults
    {
        let commit_change = commit_change.clone();
        reset_btn.connect_clicked(move |_| {
            commit_change(
                LanguageConfig::default(),
                "Reset Language & Region settings to Kanso defaults.",
                true,
                true,
            );
        });
    }

    // ── Live Wayfire Active Layout Poller (runs ONLY while page is mapped) ──
    {
        let poll_source: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let poll_start = poll_source.clone();
        let active_layout_idx = active_layout_idx.clone();
        let sync_ui = sync_ui.clone();
        container.connect_map(move |w| {
            if poll_start.borrow().is_some() {
                return;
            }
            let weak_w = w.downgrade();
            let active_idx = active_layout_idx.clone();
            let sync_ui = sync_ui.clone();
            let poll_slot = poll_start.clone();
            let id = glib::timeout_add_local(Duration::from_millis(280), move || {
                let Some(widget) = weak_w.upgrade() else {
                    *poll_slot.borrow_mut() = None;
                    return glib::ControlFlow::Break;
                };
                if !widget.is_mapped() {
                    *poll_slot.borrow_mut() = None;
                    return glib::ControlFlow::Break;
                }
                if let Some(kb) = query_wayfire_keyboard_state() {
                    if kb.layout_index != active_idx.get() {
                        active_idx.set(kb.layout_index);
                        sync_ui();
                    }
                }
                glib::ControlFlow::Continue
            });
            *poll_start.borrow_mut() = Some(id);
        });
        let poll_stop = poll_source.clone();
        container.connect_unmap(move |_| {
            if let Some(id) = poll_stop.borrow_mut().take() {
                id.remove();
            }
        });
    }

    // ── Undo / Redo / Reload ────────────────────────────────────────────────
    let do_undo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let commit_change = commit_change.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            let target = history.borrow_mut().undo();
            if let Some(cfg) = target {
                commit_change(cfg, "Undid last Language & Region change.", false, false);
                refresh_undo_buttons();
                true
            } else {
                refresh_undo_buttons();
                false
            }
        })
    };

    let do_redo: Rc<dyn Fn() -> bool> = {
        let history = history.clone();
        let commit_change = commit_change.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            let target = history.borrow_mut().redo();
            if let Some(cfg) = target {
                commit_change(cfg, "Redid Language & Region change.", false, false);
                refresh_undo_buttons();
                true
            } else {
                refresh_undo_buttons();
                false
            }
        })
    };

    let do_reset_history: Rc<dyn Fn()> = {
        let state = state.clone();
        let history = history.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        Rc::new(move || {
            history.borrow_mut().reset(state.borrow().clone());
            refresh_undo_buttons();
        })
    };

    {
        let do_undo = do_undo.clone();
        footer.undo_btn.connect_clicked(move |_| {
            do_undo();
        });
    }
    {
        let do_redo = do_redo.clone();
        footer.redo_btn.connect_clicked(move |_| {
            do_redo();
        });
    }

    let do_reload: Rc<dyn Fn()> = {
        let paths = paths.clone();
        let state = state.clone();
        let history = history.clone();
        let active_layout_idx = active_layout_idx.clone();
        let sync_ui = sync_ui.clone();
        let refresh_undo_buttons = refresh_undo_buttons.clone();
        let refresh_catalogs = refresh_catalogs.clone();
        Rc::new(move || {
            let reloaded = load_language_config(&paths);
            *state.borrow_mut() = reloaded.clone();
            if let Some(kb) = query_wayfire_keyboard_state() {
                active_layout_idx.set(kb.layout_index);
            }
            history.borrow_mut().reset(reloaded);
            sync_ui();
            refresh_undo_buttons();
            refresh_catalogs();
        })
    };

    let undo_handle = PageUndoHandle::new(
        move || do_undo(),
        move || do_redo(),
        move || do_reset_history(),
    );

    BuiltPage {
        root: container.upcast(),
        scroller: scrolled,
        undo: Some(undo_handle),
        reload: Some(do_reload),
        anchors: Default::default(),
    }
    .with_anchor("display", &display_card)
    .with_anchor("keyboard", &kb_card)
    .with_anchor("shortcut", &shortcut_card)
    .with_anchor("formats", &formats_card)
}

#[allow(non_camel_case_types)]
type io_result_string = std::io::Result<String>;

fn make_small_icon_btn(icon_name: &str, tooltip: &str) -> Button {
    let btn = Button::new();
    let img = Image::from_icon_name(Some(icon_name), IconSize::Menu);
    img.set_pixel_size(14);
    btn.set_image(Some(&img));
    btn.set_tooltip_text(Some(tooltip));
    btn.style_context().add_class("kanso-icon-btn-sm");
    btn
}

fn make_keycap_row(keys: &[&str]) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 5);
    for (idx, key) in keys.iter().enumerate() {
        if idx > 0 {
            let plus = Label::new(Some("+"));
            plus.style_context().add_class("kanso-micro-strong");
            plus.style_context().add_class("kanso-keycap-plus");
            row.pack_start(&plus, false, false, 0);
        }
        let cap = Label::new(Some(key));
        cap.style_context().add_class("kanso-caption-strong");
        cap.style_context().add_class("kanso-monospace");
        cap.style_context().add_class("kanso-keycap");
        row.pack_start(&cap, false, false, 0);
    }
    row
}

fn add_preview_cell(grid: &Grid, col: i32, row: i32, key: &str) -> Label {
    let k_lbl = Label::new(Some(&format!("{key}:")));
    k_lbl.set_halign(Align::Start);
    k_lbl.style_context().add_class("kanso-caption");
    k_lbl.style_context().add_class("kanso-muted");

    let v_lbl = Label::new(Some("—"));
    v_lbl.set_halign(Align::Start);
    v_lbl.set_hexpand(true);
    v_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    v_lbl.style_context().add_class("kanso-caption-strong");

    grid.attach(&k_lbl, col, row, 1, 1);
    grid.attach(&v_lbl, col + 1, row, 1, 1);
    v_lbl
}

fn apply_format_preview(w: &FormatPreviewWidgets, p: &FormatPreview) {
    w.date_long.set_text(&p.date_long);
    w.date_short.set_text(&p.date_short);
    w.time_sample.set_text(&p.time_sample);
    w.number_sample.set_text(&p.number_sample);
    w.currency_sample.set_text(&p.currency_sample);
    w.measurement.set_text(&p.measurement_label);
    w.paper.set_text(&p.paper_label);
    w.week_start.set_text(&p.first_weekday_label);
}

fn is_modifier_keyval(kv: gdk::keys::Key) -> bool {
    matches!(
        kv,
        gdk::keys::constants::Shift_L
            | gdk::keys::constants::Shift_R
            | gdk::keys::constants::Control_L
            | gdk::keys::constants::Control_R
            | gdk::keys::constants::Alt_L
            | gdk::keys::constants::Alt_R
            | gdk::keys::constants::Meta_L
            | gdk::keys::constants::Meta_R
            | gdk::keys::constants::Super_L
            | gdk::keys::constants::Super_R
            | gdk::keys::constants::Hyper_L
            | gdk::keys::constants::Hyper_R
            | gdk::keys::constants::ISO_Level3_Shift
            | gdk::keys::constants::ISO_Next_Group
            | gdk::keys::constants::ISO_Prev_Group
    )
}

fn lookup_theme_rgba(da: &DrawingArea, token: &str, fallback: (f64, f64, f64, f64)) -> RGBA {
    da.style_context()
        .lookup_color(token)
        .unwrap_or_else(|| RGBA::new(fallback.0, fallback.1, fallback.2, fallback.3))
}

fn draw_radio_dot(da: &DrawingArea, cr: &Context, selected: bool) {
    let a = da.allocation();
    let cx = a.width() as f64 / 2.0;
    let cy = a.height() as f64 / 2.0;
    let radius = (a.width().min(a.height()) as f64 / 2.0 - 1.5).max(3.0);

    let accent = lookup_theme_rgba(da, "kanso_accent", (0.23, 0.51, 0.96, 1.0));
    let accent_fg = lookup_theme_rgba(da, "kanso_accent_fg", (1.0, 1.0, 1.0, 1.0));
    let edge = lookup_theme_rgba(da, "kanso_control_edge", (0.62, 0.62, 0.62, 1.0));

    if selected {
        cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
        cr.set_source_rgba(accent.red(), accent.green(), accent.blue(), 1.0);
        let _ = cr.fill();

        cr.arc(cx, cy, radius * 0.42, 0.0, 2.0 * PI);
        cr.set_source_rgba(accent_fg.red(), accent_fg.green(), accent_fg.blue(), 1.0);
        let _ = cr.fill();
    } else {
        cr.arc(cx, cy, radius - 0.5, 0.0, 2.0 * PI);
        cr.set_source_rgba(edge.red(), edge.green(), edge.blue(), edge.alpha());
        cr.set_line_width(1.5);
        let _ = cr.stroke();
    }
}

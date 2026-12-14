use crate::pages::{
    bind_setting_label_highlight, bind_setting_label_highlights, disable_scroll_wheel,
    find_ancestor_scrolled_window, make_setting_row, schedule_refocus_own_window,
    set_dropdown_arrow_open, widget_rect_in_toplevel_window, UndoFooter,
};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Adjustment, Align, Box as GtkBox, Button, Grid, IconSize, Image, Label, ListBox, ListBoxRow,
    Orientation, PolicyType, Revealer, RevealerTransitionType, ScrolledWindow, SearchEntry,
    SelectionMode, SpinButton, ToggleButton, Window as GtkWindow, WindowType,
};
use kanso_settings_core::time::{
    curated_fallback_timezones, days_in_month, discover_timezones, format_time_for_offset,
    group_timezones_by_rule, now_unix_secs, query_system_time_status, score_timezone_search_match,
    set_system_local_rtc, set_system_manual_time, set_system_ntp, set_system_timezone,
    snapshot_for_timezone, sync_system_time_now, ManualDateTime, SystemTimeStatus, TimezoneEntry,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

type TzPickSlot = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;

#[derive(Clone)]
pub struct TimeSectionHandle {
    refresh_fn: Rc<dyn Fn()>,
    set_24h_fn: Rc<dyn Fn(bool)>,
}

impl TimeSectionHandle {
    pub fn refresh(&self) {
        (self.refresh_fn)();
    }

    pub fn set_clock_24h(&self, use_24h: bool) {
        (self.set_24h_fn)(use_24h);
    }
}

fn tz_row_index(row: &ListBoxRow) -> Option<usize> {
    row.widget_name()
        .as_str()
        .strip_prefix("tz-")
        .and_then(|s| s.parse::<usize>().ok())
}

#[derive(Clone)]
struct TimezonePickerButton {
    button: ToggleButton,
    label: Label,
    list_box: ListBox,
    entries: Rc<RefCell<Vec<TimezoneEntry>>>,
    active_tz: Rc<RefCell<String>>,
    use_24h: Rc<Cell<bool>>,
    on_pick: TzPickSlot,
}

impl TimezonePickerButton {
    fn new(initial_entries: Vec<TimezoneEntry>, initial_tz: &str, use_24h: Rc<Cell<bool>>) -> Self {
        let entries = Rc::new(RefCell::new(initial_entries));
        let active_tz = Rc::new(RefCell::new(initial_tz.to_string()));
        let on_pick: TzPickSlot = Rc::new(RefCell::new(None));

        let button = ToggleButton::new();
        button.set_hexpand(false);
        button.set_halign(Align::End);
        button.set_width_request(255);
        kanso_ui::set_action(&button, kanso_ui::Action::Secondary);
        button.style_context().add_class("kanso-font-btn");
        disable_scroll_wheel(&button);

        let btn_box = GtkBox::new(Orientation::Horizontal, 8);
        let initial_btn_text = entries
            .borrow()
            .iter()
            .find(|e| e.contains_id(initial_tz))
            .map(|e| e.button_label_for(initial_tz))
            .unwrap_or_else(|| initial_tz.to_string());
        let label = Label::new(Some(&initial_btn_text));
        label.set_halign(Align::Start);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        btn_box.pack_start(&label, true, true, 0);

        let arrow = Image::from_icon_name(Some("pan-down-symbolic"), IconSize::Menu);
        arrow.set_pixel_size(14);
        btn_box.pack_end(&arrow, false, false, 0);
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
        pop_box.set_width_request(435);

        let search = kanso_ui::styled(SearchEntry::new(), "ku-entry kanso-body");
        search.set_placeholder_text(Some("Search city, country, region, or UTC offset…"));
        pop_box.pack_start(&search, false, false, 0);

        let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
        scroll.set_overlay_scrolling(false);
        scroll.set_propagate_natural_height(false);
        scroll.set_size_request(-1, 290);
        scroll.style_context().add_class("kanso-font-scroll");
        kanso_ui::attach_scrollbars(&scroll);

        let list_box = ListBox::new();
        list_box.set_selection_mode(SelectionMode::Single);
        list_box.set_activate_on_single_click(true);
        list_box.style_context().add_class("ku-choices");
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
            let entries = entries.clone();
            list_box.set_filter_func(Some(Box::new(move |row| {
                let q = filter_query.borrow();
                let Some(idx) = tz_row_index(row) else {
                    return false;
                };
                let items = entries.borrow();
                let Some(tz) = items.get(idx) else {
                    return false;
                };
                score_timezone_search_match(&q, tz).is_some()
            })));
        }
        {
            let filter_query = filter_query.clone();
            let entries = entries.clone();
            list_box.set_sort_func(Some(Box::new(move |a, b| {
                let q = filter_query.borrow();
                let items = entries.borrow();
                let ka = tz_row_index(a)
                    .and_then(|i| items.get(i))
                    .and_then(|tz| score_timezone_search_match(&q, tz));
                let kb = tz_row_index(b)
                    .and_then(|i| items.get(i))
                    .and_then(|tz| score_timezone_search_match(&q, tz));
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
            let entries = entries.clone();
            let active_tz = active_tz.clone();
            let filter_query = filter_query.clone();
            let on_pick = on_pick.clone();
            let close_popup = close_popup.clone();
            list_box.connect_row_activated(move |_, row| {
                let q = filter_query.borrow().clone();
                let cur_tz = active_tz.borrow().clone();
                let picked = tz_row_index(row).and_then(|idx| {
                    entries.borrow().get(idx).map(|tz| {
                        if q.is_empty() && tz.contains_id(&cur_tz) {
                            cur_tz.clone()
                        } else {
                            tz.resolve_target_id(&q)
                        }
                    })
                });
                close_popup();
                if let Some(tz_id) = picked {
                    let cb = on_pick.borrow().clone();
                    if let Some(f) = cb {
                        f(tz_id);
                    }
                }
            });
        }

        wire_tz_popup_dismiss(&popup, &close_popup);

        {
            let popup = popup.clone();
            let pop_box = pop_box.clone();
            let arrow = arrow.clone();
            let search = search.clone();
            let scroll = scroll.clone();
            let list_box = list_box.clone();
            let entries = entries.clone();
            let active_tz = active_tz.clone();
            let use_24h = use_24h.clone();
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

                rebuild_timezone_picker_rows(
                    &list_box,
                    &entries.borrow(),
                    &active_tz.borrow(),
                    use_24h.get(),
                );
                search.set_text("");
                scroll.vadjustment().set_value(0.0);

                let target_w = btn.allocated_width().max(435);
                pop_box.set_width_request(target_w);

                open_tz_popup(btn, &popup, &search);
            });
        }

        Self {
            button,
            label,
            list_box,
            entries,
            active_tz,
            use_24h,
            on_pick,
        }
    }

    fn set_entries(&self, items: Vec<TimezoneEntry>) {
        *self.entries.borrow_mut() = items;
        self.sync_button_label();
        if self.button.is_active() {
            rebuild_timezone_picker_rows(
                &self.list_box,
                &self.entries.borrow(),
                &self.active_tz.borrow(),
                self.use_24h.get(),
            );
        }
    }

    fn set_active_tz(&self, tz_id: &str) {
        *self.active_tz.borrow_mut() = tz_id.to_string();
        self.sync_button_label();
    }

    fn sync_button_label(&self) {
        let tz_id = self.active_tz.borrow().clone();
        let text = self
            .entries
            .borrow()
            .iter()
            .find(|e| e.contains_id(&tz_id))
            .map(|e| e.button_label_for(&tz_id))
            .unwrap_or(tz_id);
        self.label.set_text(&text);
    }

    fn connect_picked<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_pick.borrow_mut() = Some(Rc::new(cb));
    }
}

fn rebuild_timezone_picker_rows(
    list_box: &ListBox,
    items: &[TimezoneEntry],
    active_tz: &str,
    use_24h: bool,
) {
    for child in list_box.children() {
        list_box.remove(&child);
    }
    let now = now_unix_secs();
    for (idx, tz) in items.iter().enumerate() {
        let row = ListBoxRow::new();
        kanso_ui::focus::side_mark(&row);
        row.set_widget_name(&format!("tz-{idx}"));

        let hbox = GtkBox::new(Orientation::Horizontal, 8);
        hbox.set_hexpand(true);

        let left = GtkBox::new(Orientation::Vertical, 1);
        left.set_hexpand(true);
        let title_lbl = Label::new(Some(&tz.picker_title()));
        title_lbl.set_halign(Align::Start);
        title_lbl.set_xalign(0.0);
        title_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title_lbl.style_context().add_class("kanso-body");
        left.pack_start(&title_lbl, false, false, 0);

        let sub_lbl = Label::new(Some(&tz.picker_subtitle()));
        sub_lbl.set_halign(Align::Start);
        sub_lbl.set_xalign(0.0);
        sub_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        sub_lbl.style_context().add_class("kanso-caption");
        sub_lbl.style_context().add_class("kanso-monospace");
        sub_lbl.style_context().add_class("kanso-muted");
        left.pack_start(&sub_lbl, false, false, 0);
        hbox.pack_start(&left, true, true, 0);

        let right = GtkBox::new(Orientation::Horizontal, 6);
        right.set_valign(Align::Center);
        let time_str = format_time_for_offset(now, tz.utc_offset_secs, use_24h);
        let time_pill = Label::new(Some(&time_str));
        time_pill.style_context().add_class("kanso-caption");
        time_pill.style_context().add_class("kanso-monospace");
        time_pill.style_context().add_class("kanso-tz-time-pill");
        right.pack_start(&time_pill, false, false, 0);

        if tz.contains_id(active_tz) {
            let ok_icon = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
            ok_icon.set_pixel_size(13);
            ok_icon.set_tooltip_text(Some("Current timezone"));
            right.pack_start(&ok_icon, false, false, 0);
        }

        hbox.pack_end(&right, false, false, 0);
        row.add(&hbox);
        list_box.add(&row);
    }
    list_box.show_all();
}

fn wire_tz_popup_dismiss(popup: &GtkWindow, close_popup: &Rc<dyn Fn()>) {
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

fn open_tz_popup(btn: &ToggleButton, popup: &GtkWindow, search: &SearchEntry) {
    if let Some(toplevel) = btn.toplevel().and_then(|w| w.downcast::<GtkWindow>().ok()) {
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

fn make_padded_spin(min: f64, max: f64, value: f64, width_chars: i32, pad_two: bool) -> SpinButton {
    let adj = Adjustment::new(value, min, max, 1.0, 5.0, 0.0);
    let spin = kanso_ui::styled(SpinButton::new(Some(&adj), 1.0, 0), "ku-entry kanso-body");
    spin.set_numeric(true);
    spin.set_wrap(true);
    spin.set_width_chars(width_chars);
    spin.set_max_width_chars(width_chars);
    spin.style_context().add_class("kanso-time-spin");
    spin.style_context().add_class("kanso-monospace");
    disable_scroll_wheel(&spin);
    if pad_two {
        spin.connect_output(|s| {
            let v = s.value_as_int();
            s.set_text(&format!("{v:02}"));
            glib::Propagation::Stop
        });
    }
    spin
}

/// Builds the modern System Date, Time, Timezone & NTP Sync section inside `clock_card`.
pub fn build_system_time_section(
    clock_card: &GtkBox,
    initial_clock_24h: bool,
    footer: UndoFooter,
) -> TimeSectionHandle {
    let use_24h = Rc::new(Cell::new(initial_clock_24h));
    let initial_status = query_system_time_status();
    let status_state = Rc::new(RefCell::new(initial_status.clone()));
    let busy = Rc::new(Cell::new(false));
    let suppress_switches = Rc::new(Cell::new(false));

    // ── Live Current Time & Sync Hero Banner ────────────────────────────────
    let hero_box = GtkBox::new(Orientation::Horizontal, 14);
    hero_box.set_hexpand(true);
    hero_box.style_context().add_class("ku-panel");
    hero_box.style_context().add_class("ku-hero");
    hero_box.style_context().add_class("kanso-time-hero");

    let hero_left = GtkBox::new(Orientation::Vertical, 2);
    hero_left.set_hexpand(true);
    hero_left.set_valign(Align::Center);

    let hero_clock_lbl = Label::new(None);
    hero_clock_lbl.set_halign(Align::Start);
    hero_clock_lbl.set_xalign(0.0);
    hero_clock_lbl
        .style_context()
        .add_class("kanso-time-hero-clock");

    let hero_date_lbl = Label::new(None);
    hero_date_lbl.set_halign(Align::Start);
    hero_date_lbl.set_xalign(0.0);
    hero_date_lbl.set_line_wrap(true);
    hero_date_lbl.style_context().add_class("kanso-body");

    let hero_meta_lbl = Label::new(None);
    hero_meta_lbl.set_halign(Align::Start);
    hero_meta_lbl.set_xalign(0.0);
    hero_meta_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    hero_meta_lbl.style_context().add_class("kanso-caption");
    hero_meta_lbl.style_context().add_class("kanso-muted");

    hero_left.pack_start(&hero_clock_lbl, false, false, 0);
    hero_left.pack_start(&hero_date_lbl, false, false, 0);
    hero_left.pack_start(&hero_meta_lbl, false, false, 2);
    hero_box.pack_start(&hero_left, true, true, 0);

    let hero_right = GtkBox::new(Orientation::Vertical, 8);
    hero_right.set_halign(Align::End);
    hero_right.set_valign(Align::Center);

    let sync_badge = Label::new(Some("NTP Synced"));
    sync_badge.set_halign(Align::End);
    sync_badge.style_context().add_class("kanso-caption");
    sync_badge.style_context().add_class("kanso-badge-accent");

    let sync_btn = Button::new();
    sync_btn.set_halign(Align::End);
    kanso_ui::set_action(&sync_btn, kanso_ui::Action::Secondary);
    let sync_btn_box = GtkBox::new(Orientation::Horizontal, 6);
    let sync_icon = Image::from_icon_name(Some("view-refresh-symbolic"), IconSize::Menu);
    sync_icon.set_pixel_size(14);
    let sync_btn_lbl = Label::new(Some("Sync Now"));
    sync_btn_box.pack_start(&sync_icon, false, false, 0);
    sync_btn_box.pack_start(&sync_btn_lbl, false, false, 0);
    sync_btn.add(&sync_btn_box);
    sync_btn.set_tooltip_text(Some(
        "Immediately synchronize the system clock with network time servers (systemd-timesyncd)",
    ));

    hero_right.pack_start(&sync_badge, false, false, 0);
    hero_right.pack_start(&sync_btn, false, false, 0);
    hero_box.pack_end(&hero_right, false, false, 0);
    clock_card.pack_start(&hero_box, false, false, 2);

    // ── Time Zone Row (Searchable Acrylic Picker) ───────────────────────────
    let (tz_row, tz_ctrl) = make_setting_row(
        "Time Zone",
        "System timezone for the taskbar clock, calendar, and all applications.",
    );
    let now0 = now_unix_secs();
    let initial_tz_list = group_timezones_by_rule(curated_fallback_timezones(now0), now0);
    let tz_picker =
        TimezonePickerButton::new(initial_tz_list, &initial_status.timezone, use_24h.clone());
    tz_ctrl.pack_start(&tz_picker.button, false, false, 0);
    clock_card.pack_start(&tz_row, false, false, 0);

    // ── Automatic Time Sync (NTP) Switch ────────────────────────────────────
    let (ntp_row, ntp_ctrl) = make_setting_row(
        "Automatic Time Sync (NTP)",
        "Keep date and time synced automatically over the network. Turn off to set time manually.",
    );
    let ntp_switch = kanso_ui::settings::toggle(initial_status.ntp_enabled);
    ntp_switch.set_sensitive(initial_status.can_ntp);
    ntp_ctrl.pack_start(&ntp_switch, false, false, 0);
    clock_card.pack_start(&ntp_row, false, false, 0);

    // ── Manual Date & Time Editor (Revealed cleanly when NTP is disabled) ───
    let manual_revealer = Revealer::new();
    manual_revealer.set_transition_type(RevealerTransitionType::SlideDown);
    manual_revealer.set_transition_duration(160);
    manual_revealer.set_reveal_child(!initial_status.ntp_enabled);

    let manual_box = GtkBox::new(Orientation::Vertical, 10);
    manual_box.style_context().add_class("kanso-preview-box");
    manual_box
        .style_context()
        .add_class("kanso-time-manual-box");

    let manual_hdr = GtkBox::new(Orientation::Horizontal, 8);
    let manual_title = Label::new(Some("Set Date & Time Manually"));
    manual_title.set_halign(Align::Start);
    manual_title.set_xalign(0.0);
    manual_title.set_line_wrap(true);
    manual_title
        .style_context()
        .add_class("kanso-setting-title");
    let fill_now_btn = kanso_ui::button("Fill Current", kanso_ui::Action::Secondary);
    fill_now_btn.set_tooltip_text(Some("Reset fields to the current system clock"));
    manual_hdr.pack_start(&manual_title, true, true, 0);
    manual_hdr.pack_end(&fill_now_btn, false, false, 0);
    manual_box.pack_start(&manual_hdr, false, false, 0);

    let initial_snap = snapshot_for_timezone(&initial_status.timezone);
    let dt0 = initial_snap.datetime;

    let controls_grid = Grid::new();
    controls_grid.set_column_spacing(10);
    controls_grid.set_row_spacing(8);
    controls_grid.set_hexpand(true);

    // Date inputs: YYYY - MM - DD
    let date_tag = Label::new(Some("Date"));
    date_tag.set_halign(Align::Start);
    date_tag.set_valign(Align::Center);
    date_tag.style_context().add_class("kanso-caption");
    date_tag.style_context().add_class("kanso-muted");

    let date_group = GtkBox::new(Orientation::Horizontal, 4);
    date_group.set_valign(Align::Center);

    let spin_year = make_padded_spin(1970.0, 2099.0, f64::from(dt0.year), 4, false);
    spin_year.set_wrap(false);
    let sep_d1 = Label::new(Some("-"));
    sep_d1.style_context().add_class("kanso-time-sep");
    let spin_month = make_padded_spin(1.0, 12.0, f64::from(dt0.month), 2, true);
    let sep_d2 = Label::new(Some("-"));
    sep_d2.style_context().add_class("kanso-time-sep");
    let max_d0 = days_in_month(dt0.year, dt0.month);
    let spin_day = make_padded_spin(1.0, f64::from(max_d0), f64::from(dt0.day), 2, true);

    date_group.pack_start(&spin_year, false, false, 0);
    date_group.pack_start(&sep_d1, false, false, 0);
    date_group.pack_start(&spin_month, false, false, 0);
    date_group.pack_start(&sep_d2, false, false, 0);
    date_group.pack_start(&spin_day, false, false, 0);

    // Time inputs: HH : MM : SS
    let time_tag = Label::new(Some("Time"));
    time_tag.set_halign(Align::Start);
    time_tag.set_valign(Align::Center);
    time_tag.style_context().add_class("kanso-caption");
    time_tag.style_context().add_class("kanso-muted");

    let time_group = GtkBox::new(Orientation::Horizontal, 4);
    time_group.set_valign(Align::Center);

    let spin_hour = make_padded_spin(0.0, 23.0, f64::from(dt0.hour), 2, true);
    let sep_t1 = Label::new(Some(":"));
    sep_t1.style_context().add_class("kanso-time-sep");
    let spin_min = make_padded_spin(0.0, 59.0, f64::from(dt0.minute), 2, true);
    let sep_t2 = Label::new(Some(":"));
    sep_t2.style_context().add_class("kanso-time-sep");
    let spin_sec = make_padded_spin(0.0, 59.0, f64::from(dt0.second), 2, true);

    time_group.pack_start(&spin_hour, false, false, 0);
    time_group.pack_start(&sep_t1, false, false, 0);
    time_group.pack_start(&spin_min, false, false, 0);
    time_group.pack_start(&sep_t2, false, false, 0);
    time_group.pack_start(&spin_sec, false, false, 0);

    controls_grid.attach(&date_tag, 0, 0, 1, 1);
    controls_grid.attach(&date_group, 1, 0, 1, 1);
    controls_grid.attach(&time_tag, 0, 1, 1, 1);
    controls_grid.attach(&time_group, 1, 1, 1, 1);
    bind_setting_label_highlight(&date_tag, &date_group);
    bind_setting_label_highlight(&time_tag, &time_group);

    let manual_action_row = GtkBox::new(Orientation::Horizontal, 8);
    let apply_manual_btn = kanso_ui::button("Apply Time", kanso_ui::Action::Primary);
    apply_manual_btn.set_valign(Align::Center);
    manual_action_row.pack_end(&apply_manual_btn, false, false, 0);
    bind_setting_label_highlights(
        &manual_title,
        &[fill_now_btn.upcast_ref(), apply_manual_btn.upcast_ref()],
    );

    manual_box.pack_start(&controls_grid, false, false, 0);
    manual_box.pack_start(&manual_action_row, false, false, 0);

    manual_revealer.add(&manual_box);
    clock_card.pack_start(&manual_revealer, false, false, 2);

    // ── Hardware Clock (RTC) in Local Time Switch ───────────────────────────
    let (rtc_row, rtc_ctrl) = make_setting_row(
        "Hardware Clock in Local Time",
        "Store local time in the motherboard RTC for Windows dual-boot compatibility (UTC recommended).",
    );
    let rtc_switch = kanso_ui::settings::toggle(initial_status.local_rtc);
    rtc_ctrl.pack_start(&rtc_switch, false, false, 0);
    clock_card.pack_start(&rtc_row, false, false, 0);

    // ── Helper closures ─────────────────────────────────────────────────────
    let clamp_day_bound: Rc<dyn Fn()> = {
        let spin_year = spin_year.clone();
        let spin_month = spin_month.clone();
        let spin_day = spin_day.clone();
        Rc::new(move || {
            let y = spin_year.value_as_int();
            let m = spin_month.value_as_int().clamp(1, 12) as u32;
            let max_d = f64::from(days_in_month(y, m));
            let adj = spin_day.adjustment();
            adj.set_upper(max_d);
            if spin_day.value() > max_d {
                spin_day.set_value(max_d);
            }
        })
    };
    {
        let clamp = clamp_day_bound.clone();
        spin_year.connect_value_changed(move |_| clamp());
    }
    {
        let clamp = clamp_day_bound.clone();
        spin_month.connect_value_changed(move |_| clamp());
    }

    let populate_manual_from_now: Rc<dyn Fn()> = {
        let status_state = status_state.clone();
        let spin_year = spin_year.clone();
        let spin_month = spin_month.clone();
        let spin_day = spin_day.clone();
        let spin_hour = spin_hour.clone();
        let spin_min = spin_min.clone();
        let spin_sec = spin_sec.clone();
        let clamp_day_bound = clamp_day_bound.clone();
        Rc::new(move || {
            let tz = status_state.borrow().timezone.clone();
            let dt = snapshot_for_timezone(&tz).datetime;
            spin_year.set_value(f64::from(dt.year));
            spin_month.set_value(f64::from(dt.month));
            clamp_day_bound();
            spin_day.set_value(f64::from(dt.day));
            spin_hour.set_value(f64::from(dt.hour));
            spin_min.set_value(f64::from(dt.minute));
            spin_sec.set_value(f64::from(dt.second));
        })
    };

    let render_hero_now: Rc<dyn Fn()> = {
        let status_state = status_state.clone();
        let use_24h = use_24h.clone();
        let hero_clock_lbl = hero_clock_lbl.clone();
        let hero_date_lbl = hero_date_lbl.clone();
        let hero_meta_lbl = hero_meta_lbl.clone();
        let sync_badge = sync_badge.clone();
        Rc::new(move || {
            let st = status_state.borrow().clone();
            let snap = snapshot_for_timezone(&st.timezone);
            hero_clock_lbl.set_text(&snap.format_time(use_24h.get(), true));
            hero_date_lbl.set_text(&snap.format_long_date());

            let tz_part =
                if snap.abbr.is_empty() || snap.abbr.starts_with('+') || snap.abbr.starts_with('-')
                {
                    format!("{} · {}", snap.utc_offset_label, st.timezone)
                } else {
                    format!(
                        "{} · {} ({})",
                        snap.utc_offset_label, st.timezone, snap.abbr
                    )
                };
            hero_meta_lbl.set_text(&format!("{tz_part}  •  {}", st.sync_summary_line()));

            let ctx = sync_badge.style_context();
            ctx.remove_class("kanso-badge-accent");
            ctx.remove_class("kanso-badge-neutral");
            ctx.remove_class("kanso-badge-warn");
            if !st.ntp_enabled {
                sync_badge.set_text("Manual");
                ctx.add_class("kanso-badge-warn");
            } else if st.ntp_synchronized {
                sync_badge.set_text("NTP Synced");
                ctx.add_class("kanso-badge-accent");
            } else {
                sync_badge.set_text("Syncing…");
                ctx.add_class("kanso-badge-neutral");
            }
        })
    };

    let set_busy: Rc<dyn Fn(bool)> = {
        let busy = busy.clone();
        let status_state = status_state.clone();
        let tz_picker = tz_picker.clone();
        let ntp_switch = ntp_switch.clone();
        let sync_btn = sync_btn.clone();
        let rtc_switch = rtc_switch.clone();
        let apply_manual_btn = apply_manual_btn.clone();
        let fill_now_btn = fill_now_btn.clone();
        Rc::new(move |is_busy: bool| {
            busy.set(is_busy);
            let can_ntp = status_state.borrow().can_ntp;
            tz_picker.button.set_sensitive(!is_busy);
            ntp_switch.set_sensitive(!is_busy && can_ntp);
            sync_btn.set_sensitive(!is_busy && can_ntp);
            rtc_switch.set_sensitive(!is_busy);
            apply_manual_btn.set_sensitive(!is_busy);
            fill_now_btn.set_sensitive(!is_busy);
        })
    };

    let apply_status_to_ui: Rc<dyn Fn(SystemTimeStatus)> = {
        let status_state = status_state.clone();
        let suppress_switches = suppress_switches.clone();
        let tz_picker = tz_picker.clone();
        let ntp_switch = ntp_switch.clone();
        let rtc_switch = rtc_switch.clone();
        let sync_btn = sync_btn.clone();
        let manual_revealer = manual_revealer.clone();
        let populate_manual_from_now = populate_manual_from_now.clone();
        let render_hero_now = render_hero_now.clone();
        let busy = busy.clone();
        Rc::new(move |next: SystemTimeStatus| {
            let prev_ntp = status_state.borrow().ntp_enabled;
            *status_state.borrow_mut() = next.clone();
            suppress_switches.set(true);
            tz_picker.set_active_tz(&next.timezone);
            ntp_switch.set_active(next.ntp_enabled);
            ntp_switch.set_sensitive(!busy.get() && next.can_ntp);
            sync_btn.set_sensitive(!busy.get() && next.can_ntp);
            rtc_switch.set_active(next.local_rtc);
            suppress_switches.set(false);

            let show_manual = !next.ntp_enabled;
            if show_manual && prev_ntp {
                populate_manual_from_now();
            }
            manual_revealer.set_reveal_child(show_manual);
            render_hero_now();
        })
    };

    let refresh_status_async: Rc<dyn Fn()> = {
        let apply_status_to_ui = apply_status_to_ui.clone();
        Rc::new(move || {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let st = query_system_time_status();
                let _ = tx.send(st);
            });
            let apply_status_to_ui = apply_status_to_ui.clone();
            glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
                Ok(st) => {
                    apply_status_to_ui(st);
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            });
        })
    };

    // Initial render
    render_hero_now();

    // Load complete zoneinfo catalog asynchronously (~3ms) so UI opens instantaneously
    {
        let tz_init = initial_status.timezone.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let list = discover_timezones(Some(&tz_init));
            let _ = tx.send(list);
        });
        let tz_picker_bg = tz_picker.clone();
        glib::timeout_add_local(Duration::from_millis(40), move || match rx.try_recv() {
            Ok(list) => {
                tz_picker_bg.set_entries(list);
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        });
    }

    // Live 1-second hero clock tick (no-op when window/page is hidden in daemon mode)
    {
        let hero_box_tick = hero_box.clone();
        let render_hero_tick = render_hero_now.clone();
        glib::timeout_add_local(Duration::from_secs(1), move || {
            if hero_box_tick.is_mapped() {
                render_hero_tick();
            }
            glib::ControlFlow::Continue
        });
    }

    // ── Wire Timezone Picker ────────────────────────────────────────────────
    {
        let set_busy = set_busy.clone();
        let apply_status_to_ui = apply_status_to_ui.clone();
        let populate_manual_from_now = populate_manual_from_now.clone();
        let status_state = status_state.clone();
        let footer = footer.clone();
        tz_picker.connect_picked(move |tz_id| {
            if status_state.borrow().timezone == tz_id {
                return;
            }
            set_busy(true);
            footer.set_status_ok(&format!("Setting time zone to {tz_id}…"));
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let res = set_system_timezone(&tz_id, false);
                let fresh = query_system_time_status();
                let _ = tx.send((res, fresh));
            });

            let set_busy = set_busy.clone();
            let apply_status_to_ui = apply_status_to_ui.clone();
            let populate_manual_from_now = populate_manual_from_now.clone();
            let footer = footer.clone();
            glib::timeout_add_local(Duration::from_millis(70), move || match rx.try_recv() {
                Ok((res, fresh)) => {
                    set_busy(false);
                    apply_status_to_ui(fresh);
                    populate_manual_from_now();
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => footer.set_status_ok(&msg),
                        Err(err) => {
                            footer.set_status_warn(&format!("Could not set time zone: {err}"))
                        }
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    set_busy(false);
                    glib::ControlFlow::Break
                }
            });
        });
    }

    // ── Wire Automatic Time Sync (NTP) Switch ───────────────────────────────
    {
        let suppress_switches = suppress_switches.clone();
        let set_busy = set_busy.clone();
        let apply_status_to_ui = apply_status_to_ui.clone();
        let refresh_status_async = refresh_status_async.clone();
        let populate_manual_from_now = populate_manual_from_now.clone();
        let footer = footer.clone();
        ntp_switch.connect_state_set(move |_, active| {
            if suppress_switches.get() {
                return glib::Propagation::Proceed;
            }
            set_busy(true);
            footer.set_status_ok(if active {
                "Enabling automatic network time sync…"
            } else {
                "Disabling automatic network time sync…"
            });

            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let res = set_system_ntp(active, false);
                let fresh = query_system_time_status();
                let _ = tx.send((res, fresh));
            });

            let set_busy = set_busy.clone();
            let apply_status_to_ui = apply_status_to_ui.clone();
            let refresh_status_async = refresh_status_async.clone();
            let populate_manual_from_now = populate_manual_from_now.clone();
            let footer = footer.clone();
            glib::timeout_add_local(Duration::from_millis(70), move || match rx.try_recv() {
                Ok((res, fresh)) => {
                    set_busy(false);
                    let manual_now = !fresh.ntp_enabled;
                    apply_status_to_ui(fresh);
                    if manual_now {
                        populate_manual_from_now();
                    }
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => {
                            footer.set_status_ok(&msg);
                            if active {
                                let refresh_later = refresh_status_async.clone();
                                glib::timeout_add_local_once(
                                    Duration::from_millis(1500),
                                    move || refresh_later(),
                                );
                            }
                        }
                        Err(err) => {
                            footer.set_status_warn(&format!("Could not update NTP sync: {err}"))
                        }
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    set_busy(false);
                    glib::ControlFlow::Break
                }
            });

            glib::Propagation::Proceed
        });
    }

    // ── Wire Sync Now Button ────────────────────────────────────────────────
    {
        let set_busy = set_busy.clone();
        let sync_btn_lbl = sync_btn_lbl.clone();
        let apply_status_to_ui = apply_status_to_ui.clone();
        let refresh_status_async = refresh_status_async.clone();
        let footer = footer.clone();
        sync_btn.connect_clicked(move |_| {
            set_busy(true);
            sync_btn_lbl.set_text("Syncing…");
            footer.set_status_ok("Synchronizing system clock with NTP servers…");

            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let res = sync_system_time_now(false);
                // Give systemd-timesyncd a brief moment to complete its initial NTP packet exchange
                if res.is_ok() {
                    thread::sleep(Duration::from_millis(650));
                }
                let fresh = query_system_time_status();
                let _ = tx.send((res, fresh));
            });

            let set_busy = set_busy.clone();
            let sync_btn_lbl = sync_btn_lbl.clone();
            let apply_status_to_ui = apply_status_to_ui.clone();
            let refresh_status_async = refresh_status_async.clone();
            let footer = footer.clone();
            glib::timeout_add_local(Duration::from_millis(70), move || match rx.try_recv() {
                Ok((res, fresh)) => {
                    set_busy(false);
                    sync_btn_lbl.set_text("Sync Now");
                    apply_status_to_ui(fresh);
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => {
                            footer.set_status_ok(&msg);
                            let refresh_later = refresh_status_async.clone();
                            glib::timeout_add_local_once(Duration::from_millis(1600), move || {
                                refresh_later()
                            });
                        }
                        Err(err) => footer.set_status_warn(&format!("NTP sync failed: {err}")),
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    set_busy(false);
                    sync_btn_lbl.set_text("Sync Now");
                    glib::ControlFlow::Break
                }
            });
        });
    }

    // ── Wire Manual Date & Time Controls ────────────────────────────────────
    {
        let populate = populate_manual_from_now.clone();
        fill_now_btn.connect_clicked(move |_| {
            populate();
        });
    }
    {
        let spin_year = spin_year.clone();
        let spin_month = spin_month.clone();
        let spin_day = spin_day.clone();
        let spin_hour = spin_hour.clone();
        let spin_min = spin_min.clone();
        let spin_sec = spin_sec.clone();
        let set_busy = set_busy.clone();
        let apply_status_to_ui = apply_status_to_ui.clone();
        let footer = footer.clone();
        apply_manual_btn.connect_clicked(move |_| {
            let dt = ManualDateTime {
                year: spin_year.value_as_int(),
                month: spin_month.value_as_int().clamp(1, 12) as u32,
                day: spin_day.value_as_int().clamp(1, 31) as u32,
                hour: spin_hour.value_as_int().clamp(0, 23) as u32,
                minute: spin_min.value_as_int().clamp(0, 59) as u32,
                second: spin_sec.value_as_int().clamp(0, 59) as u32,
            };
            if let Err(err) = dt.validate() {
                footer.set_status_warn(&format!("Invalid date or time: {err}"));
                return;
            }

            set_busy(true);
            footer.set_status_ok(&format!(
                "Applying system time {}…",
                dt.format_timedatectl()
            ));

            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let res = set_system_manual_time(dt, false);
                let fresh = query_system_time_status();
                let _ = tx.send((res, fresh));
            });

            let set_busy = set_busy.clone();
            let apply_status_to_ui = apply_status_to_ui.clone();
            let footer = footer.clone();
            glib::timeout_add_local(Duration::from_millis(70), move || match rx.try_recv() {
                Ok((res, fresh)) => {
                    set_busy(false);
                    apply_status_to_ui(fresh);
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => footer.set_status_ok(&msg),
                        Err(err) => {
                            footer.set_status_warn(&format!("Could not set system time: {err}"))
                        }
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    set_busy(false);
                    glib::ControlFlow::Break
                }
            });
        });
    }

    // ── Wire Hardware Clock (Local RTC) Switch ──────────────────────────────
    {
        let suppress_switches = suppress_switches.clone();
        let set_busy = set_busy.clone();
        let apply_status_to_ui = apply_status_to_ui.clone();
        let footer = footer.clone();
        rtc_switch.connect_state_set(move |_, active| {
            if suppress_switches.get() {
                return glib::Propagation::Proceed;
            }
            set_busy(true);
            footer.set_status_ok("Updating hardware clock (RTC) mode…");

            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let res = set_system_local_rtc(active, false);
                let fresh = query_system_time_status();
                let _ = tx.send((res, fresh));
            });

            let set_busy = set_busy.clone();
            let apply_status_to_ui = apply_status_to_ui.clone();
            let footer = footer.clone();
            glib::timeout_add_local(Duration::from_millis(70), move || match rx.try_recv() {
                Ok((res, fresh)) => {
                    set_busy(false);
                    apply_status_to_ui(fresh);
                    schedule_refocus_own_window();
                    match res {
                        Ok(msg) => footer.set_status_ok(&msg),
                        Err(err) => footer
                            .set_status_warn(&format!("Could not update hardware clock: {err}")),
                    }
                    glib::ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => {
                    set_busy(false);
                    glib::ControlFlow::Break
                }
            });

            glib::Propagation::Proceed
        });
    }

    let set_24h_fn: Rc<dyn Fn(bool)> = {
        let use_24h = use_24h.clone();
        let render_hero_now = render_hero_now.clone();
        Rc::new(move |val: bool| {
            use_24h.set(val);
            render_hero_now();
        })
    };

    TimeSectionHandle {
        refresh_fn: refresh_status_async,
        set_24h_fn,
    }
}

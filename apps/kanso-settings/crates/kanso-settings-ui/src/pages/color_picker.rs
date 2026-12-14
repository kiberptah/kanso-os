use crate::pages::{
    bind_setting_label_highlight, bind_setting_label_highlights, disable_scroll_wheel,
    preserve_page_scroll_across_popover, NumericValueField,
};
use gtk::cairo::{Context, LinearGradient, RadialGradient};
use gtk::gdk::EventMask;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, DrawingArea, Entry, Label, MenuButton, Orientation, Popover,
    PopoverConstraint, PositionType, ReliefStyle, Separator, Stack, StackTransitionType,
    StateFlags, Switch,
};
use kanso_settings_core::acrylic::{HsvColor, RgbaColor, ThemeMode};
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

pub const ACCENT_CIRCLE_SIZE: i32 = 26;
const CANVAS_W: i32 = 272;
const CANVAS_H: i32 = 156;
const SLIDER_PAD: f64 = 8.0;
const COLOR_CHANNEL_FIELD_WIDTH: i32 = 64;

type ColorCallback = Rc<dyn Fn(RgbaColor, bool)>;
type BoolCallback = Rc<dyn Fn(bool)>;

#[derive(Debug, Clone, Copy)]
struct PickerState {
    rgb: (u8, u8, u8),
    /// Hue in `0.0..=360.0` (kept unclamped at 360 while dragging so the right edge doesn't snap to 0).
    h: f64,
    /// Saturation `0.0..=1.0`.
    s: f64,
    /// Value / brightness `0.0..=1.0`.
    v: f64,
}

impl PickerState {
    fn from_rgba(color: RgbaColor) -> Self {
        let rgb = color.to_rgb_u8();
        let hsv = RgbaColor::from_rgb_u8(rgb.0, rgb.1, rgb.2).to_hsv();
        Self {
            rgb,
            h: hsv.h,
            s: hsv.s,
            v: hsv.v,
        }
    }

    fn set_rgb(&mut self, r: u8, g: u8, b: u8) {
        self.rgb = (r, g, b);
        let hsv = RgbaColor::from_rgb_u8(r, g, b).to_hsv();
        // Preserve current hue when moving to neutral gray/black/white so the hue slider doesn't jump
        if hsv.s > 1e-6 && hsv.v > 1e-6 {
            self.h = hsv.h;
        }
        self.s = hsv.s;
        self.v = hsv.v;
    }

    fn set_hsv(&mut self, h: f64, s: f64, v: f64) {
        self.h = h.clamp(0.0, 360.0);
        self.s = s.clamp(0.0, 1.0);
        self.v = v.clamp(0.0, 1.0);
        self.rgb = RgbaColor::from_hsv(self.h, self.s, self.v).to_rgb_u8();
    }

    fn rgba(self) -> RgbaColor {
        RgbaColor::from_rgb_u8(self.rgb.0, self.rgb.1, self.rgb.2)
    }

    fn hsv(self) -> HsvColor {
        HsvColor {
            h: self.h,
            s: self.s,
            v: self.v,
        }
    }

    fn hex(self) -> String {
        self.rgba().to_hex()
    }

    fn hex_upper(self) -> String {
        self.rgba().to_hex_upper()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkipEntry {
    None,
    Hex,
    R,
    G,
    B,
    H,
    S,
    V,
}

#[derive(Clone, Copy)]
enum ChannelKind {
    Hue,
    R,
    G,
    B,
    S,
    V,
}

struct PickerWidgets {
    trigger_swatch: DrawingArea,
    shade_label: Label,
    preview_swatch: DrawingArea,
    sv_canvas: DrawingArea,
    hue_bar: DrawingArea,
    hex_entry: Entry,
    r_bar: DrawingArea,
    g_bar: DrawingArea,
    b_bar: DrawingArea,
    h_bar: DrawingArea,
    s_bar: DrawingArea,
    v_bar: DrawingArea,
    r_entry: Entry,
    g_entry: Entry,
    b_entry: Entry,
    h_entry: Entry,
    s_entry: Entry,
    v_entry: Entry,
    same_for_both_switch: Switch,
    scope_sub_lbl: Label,
}

/// Full custom color selector popover triggered by a circular swatch blob (paired with an inline
/// shade readout label) supporting 2D SV + Hue canvas, exact RGB (0–255), exact HSV (H 0–360°,
/// S 0–100%, V 0–100%), direct Hex (`#RGB` / `#RRGGBB`) codes, and a Light/Dark sync toggle.
#[derive(Clone)]
pub struct ColorPickerButton {
    pub button: MenuButton,
    pub shade_label: Label,
    state: Rc<RefCell<PickerState>>,
    theme_mode: Rc<Cell<ThemeMode>>,
    same_for_both: Rc<Cell<bool>>,
    custom_active: Rc<Cell<bool>>,
    syncing: Rc<Cell<bool>>,
    widgets: Rc<PickerWidgets>,
    callback: Rc<RefCell<Option<ColorCallback>>>,
    same_for_both_cb: Rc<RefCell<Option<BoolCallback>>>,
}

impl ColorPickerButton {
    pub fn new(
        initial: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        custom_active: bool,
    ) -> Self {
        Self::build(
            initial,
            mode,
            Some(same_for_both),
            custom_active,
            false,
            "Custom accent color (RGB, HSV, Hex)",
        )
    }

    /// Creates a standalone solid circular swatch picker (always renders the selected color circle
    /// rather than an accent rainbow wheel) with the same RGB/HSV/Hex + Light/Dark scope popover.
    pub fn new_swatch(
        initial: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        tooltip: &str,
    ) -> Self {
        Self::build(initial, mode, Some(same_for_both), true, true, tooltip)
    }

    /// Tint belongs to the current material. Its alpha has its own slider.
    pub fn new_tint(initial: RgbaColor, mode: ThemeMode) -> Self {
        Self::build(initial, mode, None, true, true, "Acrylic tint color")
    }

    fn build(
        initial: RgbaColor,
        mode: ThemeMode,
        shared_scope: Option<bool>,
        custom_active: bool,
        solid_swatch: bool,
        tooltip: &str,
    ) -> Self {
        let same_for_both = shared_scope.unwrap_or(false);
        let state = Rc::new(RefCell::new(PickerState::from_rgba(initial)));
        let theme_mode = Rc::new(Cell::new(mode));
        let same_for_both_cell = Rc::new(Cell::new(same_for_both));
        let custom_active_cell = Rc::new(Cell::new(custom_active));
        let syncing = Rc::new(Cell::new(false));
        let callback: Rc<RefCell<Option<ColorCallback>>> = Rc::new(RefCell::new(None));
        let same_for_both_cb: Rc<RefCell<Option<BoolCallback>>> = Rc::new(RefCell::new(None));

        // ── Circular Custom Color Trigger (no rectangular button chrome) ────
        let button = kanso_ui::styled(MenuButton::new(), "kanso-accent-circle-btn");
        button.set_relief(ReliefStyle::None);
        button.set_valign(Align::Center);
        button.set_halign(Align::Center);
        button.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        if let Some(a) = button.accessible() {
            a.set_name(tooltip);
        }
        button.set_tooltip_text(Some(tooltip));
        disable_scroll_wheel(&button);

        let trigger_swatch = DrawingArea::new();
        trigger_swatch.set_size_request(ACCENT_CIRCLE_SIZE, ACCENT_CIRCLE_SIZE);
        trigger_swatch.set_valign(Align::Center);
        trigger_swatch.set_halign(Align::Center);
        {
            let state = state.clone();
            let theme_mode = theme_mode.clone();
            let custom_active_cell = custom_active_cell.clone();
            let btn_weak = button.downgrade();
            trigger_swatch.connect_draw(move |da, cr| {
                let a = da.allocation();
                let hovered = btn_weak.upgrade().is_some_and(|b| {
                    let flags = b.state_flags();
                    flags.contains(StateFlags::PRELIGHT)
                        || flags.contains(StateFlags::CHECKED)
                        || flags.contains(StateFlags::ACTIVE)
                });
                if solid_swatch {
                    draw_accent_circle(
                        cr,
                        a.width() as f64,
                        a.height() as f64,
                        state.borrow().rgba(),
                        theme_mode.get(),
                        false,
                        hovered,
                    );
                } else {
                    draw_custom_accent_circle(
                        cr,
                        a.width() as f64,
                        a.height() as f64,
                        state.borrow().rgba(),
                        theme_mode.get(),
                        custom_active_cell.get(),
                        hovered,
                    );
                }
                glib::Propagation::Proceed
            });
        }
        {
            let da = trigger_swatch.clone();
            button.connect_state_flags_changed(move |_, _| {
                da.queue_draw();
            });
        }
        button.add(&trigger_swatch);

        // ── Current Shade Label shown next to the custom color circle ───────
        let shade_label = Label::new(Some(&state.borrow().hex_upper()));
        shade_label
            .style_context()
            .add_class("kanso-caption-strong");
        shade_label.style_context().add_class("kanso-monospace");
        shade_label
            .style_context()
            .add_class("kanso-color-trigger-hex");
        shade_label.set_valign(Align::Center);
        shade_label.set_halign(Align::Start);
        shade_label.set_xalign(0.0);
        shade_label.set_width_chars(7);

        // ── Popover Container ───────────────────────────────────────────────
        let popover = Popover::new(Some(&button));
        popover.set_position(PositionType::Bottom);
        popover.set_constrain_to(PopoverConstraint::Window);
        popover.style_context().add_class("kanso-font-popover");
        popover.style_context().add_class("kanso-color-popover");

        let root = GtkBox::new(Orientation::Vertical, 10);
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);
        root.set_width_request(CANVAS_W);

        // 1. 2D Saturation × Value Canvas
        let sv_canvas = DrawingArea::new();
        sv_canvas.set_size_request(CANVAS_W, CANVAS_H);
        sv_canvas.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::BUTTON1_MOTION_MASK,
        );
        disable_scroll_wheel(&sv_canvas);
        {
            let state = state.clone();
            sv_canvas.connect_draw(move |da, cr| {
                let a = da.allocation();
                draw_sv_canvas(cr, a.width() as f64, a.height() as f64, *state.borrow());
                glib::Propagation::Proceed
            });
        }
        root.pack_start(&sv_canvas, false, false, 0);

        // 2. Full-Spectrum Hue Slider Bar
        let hue_bar = make_channel_bar(CANVAS_W, 18, state.clone(), ChannelKind::Hue);
        root.pack_start(&hue_bar, false, false, 0);

        // 3. Preview Swatch + Hex Input Row
        let hex_row = GtkBox::new(Orientation::Horizontal, 8);
        let preview_swatch = DrawingArea::new();
        preview_swatch.set_size_request(38, 28);
        preview_swatch.set_valign(Align::Center);
        {
            let state = state.clone();
            preview_swatch.connect_draw(move |da, cr| {
                let a = da.allocation();
                draw_swatch(
                    cr,
                    a.width() as f64,
                    a.height() as f64,
                    7.0,
                    state.borrow().rgba(),
                );
                glib::Propagation::Proceed
            });
        }

        let hex_lbl = Label::new(Some("Hex"));
        hex_lbl.style_context().add_class("kanso-caption");
        hex_lbl.style_context().add_class("kanso-muted");
        hex_lbl.set_valign(Align::Center);

        let hex_entry = kanso_ui::entry();
        hex_entry.set_text(&state.borrow().hex());
        hex_entry.set_max_length(9);
        hex_entry.set_placeholder_text(Some("#rrggbb"));
        if let Some(a) = hex_entry.accessible() {
            a.set_name("Hex color");
        }
        hex_entry.style_context().add_class("kanso-monospace");
        hex_entry.set_hexpand(true);

        hex_row.pack_start(&preview_swatch, false, false, 0);
        hex_row.pack_start(&hex_lbl, false, false, 0);
        hex_row.pack_start(&hex_entry, true, true, 0);
        bind_setting_label_highlight(&hex_lbl, &hex_entry);
        root.pack_start(&hex_row, false, false, 0);

        // 4. RGB / HSV Mode Switcher
        let mode_row = GtkBox::new(Orientation::Horizontal, 6);
        let rgb_mode_btn = super::choice_button("RGB");
        let hsv_mode_btn = super::choice_button("HSV");
        rgb_mode_btn.set_hexpand(true);
        hsv_mode_btn.set_hexpand(true);
        style_mode_toggle(&rgb_mode_btn, &hsv_mode_btn, true);
        mode_row.pack_start(&rgb_mode_btn, true, true, 0);
        mode_row.pack_start(&hsv_mode_btn, true, true, 0);
        root.pack_start(&mode_row, false, false, 0);

        // 5. RGB & HSV Channel Sliders + Numeric Inputs Stack
        let stack = Stack::new();
        stack.set_transition_type(StackTransitionType::None);
        stack.set_homogeneous(true);

        let rgb_page = GtkBox::new(Orientation::Vertical, 6);
        let (r_row, r_bar, r_entry) = make_channel_row("R", "", state.clone(), ChannelKind::R);
        let (g_row, g_bar, g_entry) = make_channel_row("G", "", state.clone(), ChannelKind::G);
        let (b_row, b_bar, b_entry) = make_channel_row("B", "", state.clone(), ChannelKind::B);
        rgb_page.pack_start(&r_row, false, false, 0);
        rgb_page.pack_start(&g_row, false, false, 0);
        rgb_page.pack_start(&b_row, false, false, 0);

        let hsv_page = GtkBox::new(Orientation::Vertical, 6);
        let (h_row, h_bar, h_entry) = make_channel_row("H", "°", state.clone(), ChannelKind::Hue);
        let (s_row, s_bar, s_entry) = make_channel_row("S", "%", state.clone(), ChannelKind::S);
        let (v_row, v_bar, v_entry) = make_channel_row("V", "%", state.clone(), ChannelKind::V);
        hsv_page.pack_start(&h_row, false, false, 0);
        hsv_page.pack_start(&s_row, false, false, 0);
        hsv_page.pack_start(&v_row, false, false, 0);

        stack.add_named(&rgb_page, "rgb");
        stack.add_named(&hsv_page, "hsv");
        stack.set_visible_child_name("rgb");
        root.pack_start(&stack, false, false, 0);

        // 6. Theme Scope Toggle ("Use for both Light & Dark")
        let scope_sep = Separator::new(Orientation::Horizontal);
        scope_sep.style_context().add_class("kanso-card-sep");

        let scope_row = GtkBox::new(Orientation::Horizontal, 10);
        let scope_text = GtkBox::new(Orientation::Vertical, 1);
        scope_text.set_hexpand(true);
        scope_text.set_valign(Align::Center);

        let scope_title = Label::new(Some("Use for both Light & Dark"));
        scope_title.set_halign(Align::Start);
        scope_title.set_xalign(0.0);
        scope_title
            .style_context()
            .add_class("kanso-caption-strong");
        scope_title
            .style_context()
            .add_class("kanso-color-scope-title");

        let scope_sub_lbl = Label::new(Some(scope_subtitle(mode, same_for_both)));
        scope_sub_lbl.set_halign(Align::Start);
        scope_sub_lbl.set_xalign(0.0);
        scope_sub_lbl.style_context().add_class("kanso-body");
        scope_sub_lbl
            .style_context()
            .add_class("kanso-color-scope-sub");

        scope_text.pack_start(&scope_title, false, false, 0);
        scope_text.pack_start(&scope_sub_lbl, false, false, 0);

        let same_for_both_switch = kanso_ui::settings::toggle(same_for_both);
        same_for_both_switch.set_valign(Align::Center);
        disable_scroll_wheel(&same_for_both_switch);
        bind_setting_label_highlight(&scope_title, &same_for_both_switch);

        scope_row.pack_start(&scope_text, true, true, 0);
        scope_row.pack_end(&same_for_both_switch, false, false, 0);
        if shared_scope.is_some() {
            root.pack_start(&scope_sep, false, false, 0);
            root.pack_start(&scope_row, false, false, 0);
        }

        {
            let stack = stack.clone();
            let rgb_b = rgb_mode_btn.clone();
            let hsv_b = hsv_mode_btn.clone();
            rgb_mode_btn.connect_clicked(move |_| {
                stack.set_visible_child_name("rgb");
                style_mode_toggle(&rgb_b, &hsv_b, true);
            });
        }
        {
            let stack = stack.clone();
            let rgb_b = rgb_mode_btn.clone();
            let hsv_b = hsv_mode_btn.clone();
            hsv_mode_btn.connect_clicked(move |_| {
                stack.set_visible_child_name("hsv");
                style_mode_toggle(&rgb_b, &hsv_b, false);
            });
        }

        root.show_all();
        popover.add(&root);
        button.set_popover(Some(&popover));
        preserve_page_scroll_across_popover(&button, &popover);

        let widgets = Rc::new(PickerWidgets {
            trigger_swatch,
            shade_label: shade_label.clone(),
            preview_swatch,
            sv_canvas,
            hue_bar,
            hex_entry,
            r_bar,
            g_bar,
            b_bar,
            h_bar,
            s_bar,
            v_bar,
            r_entry,
            g_entry,
            b_entry,
            h_entry,
            s_entry,
            v_entry,
            same_for_both_switch,
            scope_sub_lbl,
        });

        let picker = Self {
            button,
            shade_label,
            state,
            theme_mode,
            same_for_both: same_for_both_cell,
            custom_active: custom_active_cell,
            syncing,
            widgets,
            callback,
            same_for_both_cb,
        };
        picker.sync_ui(SkipEntry::None);
        picker.wire_interactions();
        picker
    }

    pub fn set_state_quiet(
        &self,
        color: RgbaColor,
        mode: ThemeMode,
        same_for_both: bool,
        custom_active: bool,
    ) {
        let (r, g, b) = color.to_rgb_u8();
        self.state.borrow_mut().set_rgb(r, g, b);
        self.theme_mode.set(mode);
        self.same_for_both.set(same_for_both);
        self.custom_active.set(custom_active);
        self.sync_ui(SkipEntry::None);
    }

    pub fn set_custom_active_quiet(&self, custom_active: bool) {
        self.custom_active.set(custom_active);
        self.widgets.trigger_swatch.queue_draw();
    }

    pub fn connect_changed<F>(&self, on_change: F)
    where
        F: Fn(RgbaColor, bool) + 'static,
    {
        *self.callback.borrow_mut() = Some(Rc::new(on_change));
    }

    pub fn connect_same_for_both_changed<F>(&self, on_toggle: F)
    where
        F: Fn(bool) + 'static,
    {
        *self.same_for_both_cb.borrow_mut() = Some(Rc::new(on_toggle));
    }

    fn emit_change(&self, commit: bool) {
        let color = self.state.borrow().rgba();
        let cb = self.callback.borrow().clone();
        if let Some(f) = cb {
            f(color, commit);
        }
    }

    fn sync_ui(&self, skip: SkipEntry) {
        self.syncing.set(true);
        let st = *self.state.borrow();
        let hex = st.hex();
        let hex_upper = st.hex_upper();
        let (r, g, b) = st.rgb;
        let h_deg = st.h.round().clamp(0.0, 360.0) as i32;
        let s_pct = (st.s * 100.0).round().clamp(0.0, 100.0) as i32;
        let v_pct = (st.v * 100.0).round().clamp(0.0, 100.0) as i32;

        let w = &self.widgets;
        w.shade_label.set_text(&hex_upper);
        w.trigger_swatch.queue_draw();
        w.preview_swatch.queue_draw();
        w.sv_canvas.queue_draw();
        w.hue_bar.queue_draw();
        w.r_bar.queue_draw();
        w.g_bar.queue_draw();
        w.b_bar.queue_draw();
        w.h_bar.queue_draw();
        w.s_bar.queue_draw();
        w.v_bar.queue_draw();

        let mode = self.theme_mode.get();
        let same = self.same_for_both.get();
        if w.same_for_both_switch.is_active() != same {
            w.same_for_both_switch.set_active(same);
        }
        w.scope_sub_lbl.set_text(scope_subtitle(mode, same));

        if skip != SkipEntry::Hex {
            w.hex_entry.set_text(&hex);
            w.hex_entry
                .style_context()
                .remove_class("kanso-hex-invalid");
        }
        if skip != SkipEntry::R {
            w.r_entry.set_text(&r.to_string());
        }
        if skip != SkipEntry::G {
            w.g_entry.set_text(&g.to_string());
        }
        if skip != SkipEntry::B {
            w.b_entry.set_text(&b.to_string());
        }
        if skip != SkipEntry::H {
            w.h_entry.set_text(&h_deg.to_string());
        }
        if skip != SkipEntry::S {
            w.s_entry.set_text(&s_pct.to_string());
        }
        if skip != SkipEntry::V {
            w.v_entry.set_text(&v_pct.to_string());
        }

        self.syncing.set(false);
    }

    fn wire_interactions(&self) {
        // 1. 2D Saturation × Value Canvas press / drag / release
        {
            let picker = self.clone();
            let dragging = Rc::new(Cell::new(false));
            let update_sv = Rc::new(move |da: &DrawingArea, x: f64, y: f64, commit: bool| {
                let a = da.allocation();
                let w = (a.width() as f64).max(1.0);
                let h = (a.height() as f64).max(1.0);
                let sat = (x / w).clamp(0.0, 1.0);
                let val = (1.0 - y / h).clamp(0.0, 1.0);
                {
                    let mut st = picker.state.borrow_mut();
                    let cur_h = st.h;
                    st.set_hsv(cur_h, sat, val);
                }
                picker.sync_ui(SkipEntry::None);
                picker.emit_change(commit);
            });

            {
                let dragging = dragging.clone();
                let update_sv = update_sv.clone();
                self.widgets
                    .sv_canvas
                    .connect_button_press_event(move |da, ev| {
                        if ev.button() == 1 {
                            dragging.set(true);
                            let (x, y) = ev.position();
                            update_sv(da, x, y, false);
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
            }
            {
                let dragging = dragging.clone();
                let update_sv = update_sv.clone();
                self.widgets
                    .sv_canvas
                    .connect_motion_notify_event(move |da, ev| {
                        if dragging.get() {
                            let (x, y) = ev.position();
                            update_sv(da, x, y, false);
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
            }
            {
                let dragging = dragging.clone();
                let update_sv = update_sv.clone();
                self.widgets
                    .sv_canvas
                    .connect_button_release_event(move |da, ev| {
                        if ev.button() == 1 && dragging.get() {
                            dragging.set(false);
                            let (x, y) = ev.position();
                            update_sv(da, x, y, true);
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    });
            }
        }

        // 2. Hue bar + RGB/HSV gradient slider bars
        self.wire_bar(&self.widgets.hue_bar, ChannelKind::Hue);
        self.wire_bar(&self.widgets.r_bar, ChannelKind::R);
        self.wire_bar(&self.widgets.g_bar, ChannelKind::G);
        self.wire_bar(&self.widgets.b_bar, ChannelKind::B);
        self.wire_bar(&self.widgets.h_bar, ChannelKind::Hue);
        self.wire_bar(&self.widgets.s_bar, ChannelKind::S);
        self.wire_bar(&self.widgets.v_bar, ChannelKind::V);

        // 3. Hex Entry (live 6-digit parsing + 3/6/8-digit commit on Enter/focus-out)
        {
            let picker = self.clone();
            self.widgets.hex_entry.connect_changed(move |entry| {
                if picker.syncing.get() {
                    return;
                }
                let raw = entry.text();
                let trimmed = raw.trim();
                let stripped = trimmed.strip_prefix('#').unwrap_or(trimmed);
                if stripped.len() == 6 {
                    if let Some(col) = RgbaColor::from_hex_str(trimmed) {
                        let (r, g, b) = col.to_rgb_u8();
                        picker.state.borrow_mut().set_rgb(r, g, b);
                        entry.style_context().remove_class("kanso-hex-invalid");
                        picker.sync_ui(SkipEntry::Hex);
                        picker.emit_change(false);
                        return;
                    }
                }
                if stripped.len() == 3 && RgbaColor::from_hex_str(trimmed).is_some() {
                    entry.style_context().remove_class("kanso-hex-invalid");
                } else {
                    entry.style_context().add_class("kanso-hex-invalid");
                }
            });
        }
        {
            let picker = self.clone();
            self.commit_edited_entry(&self.widgets.hex_entry, move |entry| {
                let raw = entry.text();
                if let Some(col) = RgbaColor::from_hex_str(&raw) {
                    let (r, g, b) = col.to_rgb_u8();
                    picker.state.borrow_mut().set_rgb(r, g, b);
                    picker.sync_ui(SkipEntry::None);
                    picker.emit_change(true);
                } else {
                    picker.sync_ui(SkipEntry::None);
                }
            });
        }

        // 4. Numeric RGB & HSV entries
        self.wire_channel_entry(&self.widgets.r_entry, ChannelKind::R, SkipEntry::R, 255);
        self.wire_channel_entry(&self.widgets.g_entry, ChannelKind::G, SkipEntry::G, 255);
        self.wire_channel_entry(&self.widgets.b_entry, ChannelKind::B, SkipEntry::B, 255);
        self.wire_channel_entry(&self.widgets.h_entry, ChannelKind::Hue, SkipEntry::H, 360);
        self.wire_channel_entry(&self.widgets.s_entry, ChannelKind::S, SkipEntry::S, 100);
        self.wire_channel_entry(&self.widgets.v_entry, ChannelKind::V, SkipEntry::V, 100);

        // 5. "Use for both Light & Dark" toggle inside popover
        {
            let picker = self.clone();
            self.widgets
                .same_for_both_switch
                .connect_active_notify(move |sw| {
                    if picker.syncing.get() {
                        return;
                    }
                    let same = sw.is_active();
                    picker.same_for_both.set(same);
                    picker
                        .widgets
                        .scope_sub_lbl
                        .set_text(scope_subtitle(picker.theme_mode.get(), same));
                    let cb = picker.same_for_both_cb.borrow().clone();
                    if let Some(f) = cb {
                        f(same);
                    }
                });
        }
    }

    fn wire_bar(&self, bar: &DrawingArea, kind: ChannelKind) {
        let picker = self.clone();
        let dragging = Rc::new(Cell::new(false));
        let apply_t = Rc::new(move |da: &DrawingArea, x: f64, commit: bool| {
            let w = (da.allocation().width() as f64).max(1.0);
            let span = (w - 2.0 * SLIDER_PAD).max(1.0);
            let t = ((x - SLIDER_PAD) / span).clamp(0.0, 1.0);
            {
                let mut st = picker.state.borrow_mut();
                match kind {
                    ChannelKind::Hue => {
                        let (s, v) = (st.s, st.v);
                        st.set_hsv(t * 360.0, s, v);
                    }
                    ChannelKind::R => {
                        let (_, g, b) = st.rgb;
                        st.set_rgb((t * 255.0).round() as u8, g, b);
                    }
                    ChannelKind::G => {
                        let (r, _, b) = st.rgb;
                        st.set_rgb(r, (t * 255.0).round() as u8, b);
                    }
                    ChannelKind::B => {
                        let (r, g, _) = st.rgb;
                        st.set_rgb(r, g, (t * 255.0).round() as u8);
                    }
                    ChannelKind::S => {
                        let (h, v) = (st.h, st.v);
                        st.set_hsv(h, t, v);
                    }
                    ChannelKind::V => {
                        let (h, s) = (st.h, st.s);
                        st.set_hsv(h, s, t);
                    }
                }
            }
            picker.sync_ui(SkipEntry::None);
            picker.emit_change(commit);
        });

        {
            let dragging = dragging.clone();
            let apply_t = apply_t.clone();
            bar.connect_button_press_event(move |da, ev| {
                if ev.button() == 1 {
                    dragging.set(true);
                    let (x, _) = ev.position();
                    apply_t(da, x, false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        {
            let dragging = dragging.clone();
            let apply_t = apply_t.clone();
            bar.connect_motion_notify_event(move |da, ev| {
                if dragging.get() {
                    let (x, _) = ev.position();
                    apply_t(da, x, false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        {
            let dragging = dragging.clone();
            let apply_t = apply_t.clone();
            bar.connect_button_release_event(move |da, ev| {
                if ev.button() == 1 && dragging.get() {
                    dragging.set(false);
                    let (x, _) = ev.position();
                    apply_t(da, x, true);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
    }

    fn wire_channel_entry(&self, entry: &Entry, kind: ChannelKind, skip: SkipEntry, max: i32) {
        let apply_val = {
            let picker = self.clone();
            Rc::new(move |val: i32, skip_self: SkipEntry, commit: bool| {
                let clamped = val.clamp(0, max);
                {
                    let mut st = picker.state.borrow_mut();
                    match kind {
                        ChannelKind::Hue => {
                            let (s, v) = (st.s, st.v);
                            st.set_hsv(clamped as f64, s, v);
                        }
                        ChannelKind::R => {
                            let (_, g, b) = st.rgb;
                            st.set_rgb(clamped as u8, g, b);
                        }
                        ChannelKind::G => {
                            let (r, _, b) = st.rgb;
                            st.set_rgb(r, clamped as u8, b);
                        }
                        ChannelKind::B => {
                            let (r, g, _) = st.rgb;
                            st.set_rgb(r, g, clamped as u8);
                        }
                        ChannelKind::S => {
                            let (h, v) = (st.h, st.v);
                            st.set_hsv(h, clamped as f64 / 100.0, v);
                        }
                        ChannelKind::V => {
                            let (h, s) = (st.h, st.s);
                            st.set_hsv(h, s, clamped as f64 / 100.0);
                        }
                    }
                }
                picker.sync_ui(skip_self);
                picker.emit_change(commit);
            })
        };

        {
            let picker = self.clone();
            let apply_val = apply_val.clone();
            entry.connect_changed(move |e| {
                if picker.syncing.get() {
                    return;
                }
                if let Some(v) = parse_channel_int(&e.text()) {
                    if (0..=max).contains(&v) {
                        apply_val(v, skip, false);
                    }
                }
            });
        }
        let picker = self.clone();
        self.commit_edited_entry(entry, move |e| {
            if let Some(v) = parse_channel_int(&e.text()) {
                apply_val(v, SkipEntry::None, true);
            } else {
                picker.sync_ui(SkipEntry::None);
            }
        });
    }

    // GTK focuses the hex entry when the popover opens. Dismissal, moving
    // focus or a programmatic refresh must not write an unchanged color.
    fn commit_edited_entry(&self, entry: &Entry, commit: impl Fn(&Entry) + 'static) {
        let dirty = Rc::new(Cell::new(false));
        let edited = dirty.clone();
        let syncing = self.syncing.clone();
        entry.connect_changed(move |_| edited.set(!syncing.get()));
        let finish = Rc::new(move |entry: &Entry| {
            if dirty.replace(false) {
                commit(entry);
            }
        });
        let activate = finish.clone();
        entry.connect_activate(move |entry| activate(entry));
        entry.connect_focus_out_event(move |entry, _| {
            finish(entry);
            glib::Propagation::Proceed
        });
    }
}

#[cfg(test)]
pub(crate) fn assert_picker_edits() {
    let color = RgbaColor::new(0.25, 0.5, 0.75, 1.);
    let picker = ColorPickerButton::new_tint(color, ThemeMode::Dark);
    let commits = Rc::new(Cell::new(0));
    let count = commits.clone();
    picker.connect_changed(move |_, commit| {
        if commit {
            count.set(count.get() + 1);
        }
    });
    let entry = &picker.widgets.hex_entry;
    entry.emit_activate();
    picker.widgets.r_entry.emit_activate();
    assert_eq!(commits.get(), 0);
    entry.set_text("#abc");
    entry.emit_activate();
    entry.emit_activate();
    assert_eq!(commits.get(), 1);
    picker.set_state_quiet(color, ThemeMode::Light, false, true);
    entry.emit_activate();
    assert_eq!(commits.get(), 1);
}

fn parse_channel_int(raw: &str) -> Option<i32> {
    let cleaned = raw
        .trim()
        .trim_end_matches('%')
        .trim_end_matches('°')
        .trim();
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<f64>().ok().map(|v| v.round() as i32)
}

fn style_mode_toggle(rgb_btn: &Button, hsv_btn: &Button, is_rgb: bool) {
    super::set_current(rgb_btn, is_rgb);
    super::set_current(hsv_btn, !is_rgb);
}

fn make_channel_bar(
    width: i32,
    height: i32,
    state: Rc<RefCell<PickerState>>,
    kind: ChannelKind,
) -> DrawingArea {
    let bar = DrawingArea::new();
    bar.set_size_request(width, height);
    bar.add_events(
        EventMask::BUTTON_PRESS_MASK
            | EventMask::BUTTON_RELEASE_MASK
            | EventMask::POINTER_MOTION_MASK
            | EventMask::BUTTON1_MOTION_MASK,
    );
    disable_scroll_wheel(&bar);
    bar.connect_draw(move |da, cr| {
        let a = da.allocation();
        draw_channel_bar(
            cr,
            a.width() as f64,
            a.height() as f64,
            *state.borrow(),
            kind,
        );
        glib::Propagation::Proceed
    });
    bar
}

fn make_channel_row(
    label: &str,
    unit: &str,
    state: Rc<RefCell<PickerState>>,
    kind: ChannelKind,
) -> (GtkBox, DrawingArea, Entry) {
    let row = GtkBox::new(Orientation::Horizontal, 6);

    let lbl = Label::new(Some(label));
    lbl.style_context().add_class("kanso-caption-heading");
    lbl.style_context().add_class("kanso-monospace");
    lbl.style_context().add_class("kanso-color-chan-label");
    lbl.set_width_chars(2);
    lbl.set_xalign(0.0);
    lbl.set_valign(Align::Center);

    let bar = make_channel_bar(168, 18, state, kind);
    bar.set_hexpand(true);
    bar.set_valign(Align::Center);

    let unit_opt = if unit.is_empty() { None } else { Some(unit) };
    let value_field = NumericValueField::new(unit_opt, COLOR_CHANNEL_FIELD_WIDTH);
    value_field.entry.set_max_length(4);

    row.pack_start(&lbl, false, false, 0);
    row.pack_start(&bar, true, true, 0);
    row.pack_start(&value_field.root, false, false, 0);
    bind_setting_label_highlights(&lbl, &[bar.upcast_ref(), value_field.root.upcast_ref()]);

    (row, bar, value_field.entry)
}

fn scope_subtitle(mode: ThemeMode, same_for_both: bool) -> &'static str {
    if same_for_both {
        "Synced across Light & Dark themes"
    } else {
        match mode {
            ThemeMode::Dark => "Editing Dark theme only",
            ThemeMode::Light => "Editing Light theme only",
        }
    }
}

fn circle_ring_rgb(mode: ThemeMode) -> (f64, f64, f64) {
    match mode {
        ThemeMode::Dark => (0.95, 0.95, 0.95),
        ThemeMode::Light => (0.10, 0.10, 0.10),
    }
}

fn circle_border_rgba(mode: ThemeMode) -> (f64, f64, f64, f64) {
    match mode {
        ThemeMode::Dark => (1.0, 1.0, 1.0, 0.24),
        ThemeMode::Light => (0.0, 0.0, 0.0, 0.20),
    }
}

/// Renders a crisp, circular accent blob with optional active selection ring or hover halo.
pub fn draw_accent_circle(
    cr: &Context,
    w: f64,
    h: f64,
    color: RgbaColor,
    mode: ThemeMode,
    selected: bool,
    hovered: bool,
) {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let half = w.min(h) * 0.5;
    let (rr, rg, rb) = circle_ring_rgb(mode);
    let (br, bg, bb, ba) = circle_border_rgba(mode);

    if selected {
        let r_inner = (half - 4.5).max(4.0);
        let r_ring = (half - 1.5).max(5.0);

        cr.arc(cx, cy, r_inner, 0.0, 2.0 * PI);
        cr.set_source_rgb(color.r, color.g, color.b);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(br, bg, bb, ba);
        cr.set_line_width(0.9);
        let _ = cr.stroke();

        cr.arc(cx, cy, r_ring, 0.0, 2.0 * PI);
        cr.set_source_rgba(rr, rg, rb, 0.92);
        cr.set_line_width(1.8);
        let _ = cr.stroke();
    } else {
        let r_base = (half - 3.0).max(5.0);
        if hovered {
            cr.arc(cx, cy, (half - 1.3).max(5.0), 0.0, 2.0 * PI);
            cr.set_source_rgba(rr, rg, rb, 0.42);
            cr.set_line_width(1.4);
            let _ = cr.stroke();
        }
        cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
        cr.set_source_rgb(color.r, color.g, color.b);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(br, bg, bb, ba);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
    }
}

/// Renders the circular custom color picker blob: shows the chosen custom color with an active
/// ring when a custom accent is active, or a smooth circular spectrum wheel when a built-in
/// preset is active.
pub fn draw_custom_accent_circle(
    cr: &Context,
    w: f64,
    h: f64,
    color: RgbaColor,
    mode: ThemeMode,
    custom_active: bool,
    hovered: bool,
) {
    if custom_active {
        draw_accent_circle(cr, w, h, color, mode, true, hovered);
        return;
    }

    let cx = w * 0.5;
    let cy = h * 0.5;
    let half = w.min(h) * 0.5;
    let r_base = (half - 3.0).max(5.0);
    let (rr, rg, rb) = circle_ring_rgb(mode);
    let (br, bg, bb, ba) = circle_border_rgba(mode);

    if hovered {
        cr.arc(cx, cy, (half - 1.3).max(5.0), 0.0, 2.0 * PI);
        cr.set_source_rgba(rr, rg, rb, 0.48);
        cr.set_line_width(1.4);
        let _ = cr.stroke();
    }

    let _ = cr.save();
    cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
    cr.clip();
    let steps = 72;
    let step_angle = 2.0 * PI / steps as f64;
    for i in 0..steps {
        let a0 = i as f64 * step_angle - PI * 0.5;
        let a1 = a0 + step_angle + 0.02;
        let hue = (i as f64 / steps as f64) * 360.0;
        let c = RgbaColor::from_hsv(hue, 0.85, 0.98);
        cr.move_to(cx, cy);
        cr.arc(cx, cy, r_base + 1.0, a0, a1);
        cr.close_path();
        cr.set_source_rgb(c.r, c.g, c.b);
        let _ = cr.fill();
    }
    let center = RadialGradient::new(cx, cy, 0.0, cx, cy, r_base * 0.55);
    center.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.50);
    center.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
    let _ = cr.set_source(&center);
    cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
    let _ = cr.fill();
    let _ = cr.restore();

    cr.arc(cx, cy, r_base, 0.0, 2.0 * PI);
    cr.set_source_rgba(br, bg, bb, ba);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

fn draw_rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI * 0.5);
    cr.arc(x + r, y + h - r, r, PI * 0.5, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

fn draw_swatch(cr: &Context, w: f64, h: f64, radius: f64, color: RgbaColor) {
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), radius);
    cr.set_source_rgb(color.r, color.g, color.b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.24);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

fn draw_sv_canvas(cr: &Context, w: f64, h: f64, st: PickerState) {
    let pure_hue = RgbaColor::from_hsv(st.h, 1.0, 1.0);
    let _ = cr.save();
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), 8.0);
    cr.clip();

    // Horizontal white -> pure hue gradient (exact S interpolation)
    let horiz = LinearGradient::new(0.0, 0.0, w, 0.0);
    horiz.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 1.0);
    horiz.add_color_stop_rgba(1.0, pure_hue.r, pure_hue.g, pure_hue.b, 1.0);
    let _ = cr.set_source(&horiz);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // Vertical transparent -> black gradient (exact V scaling)
    let vert = LinearGradient::new(0.0, 0.0, 0.0, h);
    vert.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
    vert.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
    let _ = cr.set_source(&vert);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // Subtle border
    draw_rounded_rect(cr, 0.5, 0.5, (w - 1.0).max(1.0), (h - 1.0).max(1.0), 8.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Active reticle indicator
    let cx = (st.s * w).clamp(6.0, (w - 6.0).max(6.0));
    let cy = ((1.0 - st.v) * h).clamp(6.0, (h - 6.0).max(6.0));
    let cur = st.rgba();
    cr.arc(cx, cy, 7.0, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.65);
    cr.set_line_width(2.0);
    let _ = cr.stroke();

    cr.arc(cx, cy, 5.5, 0.0, 2.0 * PI);
    cr.set_source_rgb(cur.r, cur.g, cur.b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    cr.set_line_width(1.8);
    let _ = cr.stroke();

    let _ = cr.restore();
}

fn draw_channel_bar(cr: &Context, w: f64, h: f64, st: PickerState, kind: ChannelKind) {
    let track_h = 10.0;
    let track_y = (h - track_h) * 0.5;
    let track_x = SLIDER_PAD;
    let track_w = (w - 2.0 * SLIDER_PAD).max(1.0);

    let grad = LinearGradient::new(track_x, 0.0, track_x + track_w, 0.0);
    let (t, thumb_col) = match kind {
        ChannelKind::Hue => {
            grad.add_color_stop_rgb(0.0 / 6.0, 1.0, 0.0, 0.0);
            grad.add_color_stop_rgb(1.0 / 6.0, 1.0, 1.0, 0.0);
            grad.add_color_stop_rgb(2.0 / 6.0, 0.0, 1.0, 0.0);
            grad.add_color_stop_rgb(3.0 / 6.0, 0.0, 1.0, 1.0);
            grad.add_color_stop_rgb(4.0 / 6.0, 0.0, 0.0, 1.0);
            grad.add_color_stop_rgb(5.0 / 6.0, 1.0, 0.0, 1.0);
            grad.add_color_stop_rgb(1.0, 1.0, 0.0, 0.0);
            (
                (st.h / 360.0).clamp(0.0, 1.0),
                RgbaColor::from_hsv(st.h, 1.0, 1.0),
            )
        }
        ChannelKind::R => {
            let (r, g, b) = st.rgb;
            let lo = RgbaColor::from_rgb_u8(0, g, b);
            let hi = RgbaColor::from_rgb_u8(255, g, b);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (r as f64 / 255.0, st.rgba())
        }
        ChannelKind::G => {
            let (r, g, b) = st.rgb;
            let lo = RgbaColor::from_rgb_u8(r, 0, b);
            let hi = RgbaColor::from_rgb_u8(r, 255, b);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (g as f64 / 255.0, st.rgba())
        }
        ChannelKind::B => {
            let (r, g, b) = st.rgb;
            let lo = RgbaColor::from_rgb_u8(r, g, 0);
            let hi = RgbaColor::from_rgb_u8(r, g, 255);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (b as f64 / 255.0, st.rgba())
        }
        ChannelKind::S => {
            let hsv = st.hsv();
            let lo = RgbaColor::from_hsv(hsv.h, 0.0, hsv.v);
            let hi = RgbaColor::from_hsv(hsv.h, 1.0, hsv.v);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (hsv.s.clamp(0.0, 1.0), st.rgba())
        }
        ChannelKind::V => {
            let hsv = st.hsv();
            let lo = RgbaColor::from_hsv(hsv.h, hsv.s, 0.0);
            let hi = RgbaColor::from_hsv(hsv.h, hsv.s, 1.0);
            grad.add_color_stop_rgb(0.0, lo.r, lo.g, lo.b);
            grad.add_color_stop_rgb(1.0, hi.r, hi.g, hi.b);
            (hsv.v.clamp(0.0, 1.0), st.rgba())
        }
    };

    // Track pill
    draw_rounded_rect(cr, track_x, track_y, track_w, track_h, track_h * 0.5);
    let _ = cr.set_source(&grad);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.18);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Thumb indicator
    let cx = track_x + t * track_w;
    let cy = h * 0.5;
    cr.arc(cx, cy, 7.0, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    cr.set_line_width(2.0);
    let _ = cr.stroke();

    cr.arc(cx, cy, 5.8, 0.0, 2.0 * PI);
    cr.set_source_rgb(thumb_col.r, thumb_col.g, thumb_col.b);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96);
    cr.set_line_width(1.8);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_state_preserves_hue_when_entering_neutral_gray() {
        let mut st = PickerState::from_rgba(RgbaColor::from_hex_str("#3584e4").unwrap());
        let orig_h = st.h;
        assert!(orig_h > 200.0 && orig_h < 220.0);
        st.set_rgb(128, 128, 128);
        assert!((st.h - orig_h).abs() < 1e-6);
        assert!((st.s - 0.0).abs() < 1e-6);
    }

    #[test]
    fn parses_channel_numbers_with_optional_units() {
        assert_eq!(parse_channel_int("255"), Some(255));
        assert_eq!(parse_channel_int(" 180° "), Some(180));
        assert_eq!(parse_channel_int("75%"), Some(75));
        assert_eq!(parse_channel_int(""), None);
        assert_eq!(parse_channel_int("abc"), None);
    }
}

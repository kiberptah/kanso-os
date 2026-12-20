use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::pulse::PulseClient;
use crate::style::{create_provider, reload_provider};
use gtk::cairo::{Operator, RectangleInt, Region};
use gtk::gdk::{Display, EventMask, EventScroll, Monitor, ScrollDirection};
use gtk::gio::{Cancellable, File, FileMonitor, FileMonitorFlags};
use gtk::glib;
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Adjustment, Align, Box as GtkBox, Button, EventBox, IconSize, IconTheme, Image, Label,
    Orientation, Overlay, PolicyType, PositionType, Scale, ScrolledWindow, Separator, Window,
    WindowType,
};
use kanso_ui as ui;
use kanso_volume_core::ipc::{IpcRequest, IpcResponse, MicMuteAction};
use kanso_volume_core::model::{
    apply_scroll_steps, max_volume_for, mic_icon_name, resolve_output_icon_name,
    resolve_output_target, visible_output_devices, volume_icon_name, AppStream, AudioSnapshot,
    OutputDevice, VolumeScrollAccumulator,
};
use kanso_volume_core::paths::{
    read_hide_split_parent_nodes, read_over_amplification, KansoVolumePaths,
};
use kanso_volume_core::taskbar::{
    load_taskbar_hints, load_widget_anchor_hint, resolve_aligned_anchor_geometry,
    resolve_anchor_geometry, AnchorGeometry, ExtrudedSurfaceState, SurfaceRect, TaskbarEdge,
    TaskbarHints, WidgetAnchorHint,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

const POPUP_WIDTH_PX: i32 = 356;
const APPS_MAX_HEIGHT_PX: i32 = 260;
const OUTPUTS_MAX_HEIGHT_PX: i32 = 504;
const RESIZE_ANIM_DURATION_MS: u32 = 180;
const OUTPUT_PAGE_STEP: isize = 5;
const ECHO_GUARD_DURATION: Duration = Duration::from_millis(160);

fn volume_scroll(class: &str, max_height: i32) -> ScrolledWindow {
    let scroll = ScrolledWindow::new(Adjustment::NONE, Adjustment::NONE);
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(max_height);
    scroll.set_can_focus(false);
    scroll.style_context().add_class(class);
    ui::style_scroll(&scroll);
    scroll
}

fn animations_enabled(window: &Window) -> bool {
    window
        .settings()
        .is_none_or(|s| s.is_gtk_enable_animations())
}

/// Returns true if GDK marked `ev` as an emulated legacy discrete scroll event
/// paired with a `ScrollDirection::Smooth` event from the same Wayland pointer frame.
fn is_emulated_scroll_event(ev: &EventScroll) -> bool {
    unsafe { gtk::gdk::ffi::gdk_event_get_pointer_emulated(ev.as_ptr()) != 0 }
}

fn app_mute_label(name: &str, muted: bool) -> String {
    if muted {
        format!("Unmute {name}")
    } else {
        format!("Mute {name}")
    }
}

fn apply_mute_button_state(button: &Button, muted: bool) {
    ui::set_action(
        button,
        if muted {
            ui::Action::Destructive
        } else {
            ui::Action::Quiet
        },
    );
    set_css_class(button, "muted", muted);
}

fn apply_muted_scale_state(scale: &Scale, muted: bool) {
    set_css_class(scale, "muted", muted);
    set_css_class(scale, "ku-muted", muted);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OutputDrawerPlacement {
    height: i32,
    anchor_top: bool,
    anchor_bottom: bool,
    margin_top: i32,
    margin_bottom: i32,
    opens_below: bool,
}

fn resolve_output_drawer_placement(
    anchor: &AnchorGeometry,
    win_h: i32,
    btn_y: i32,
    btn_h: i32,
    nat_h: i32,
    backdrop_h: i32,
) -> OutputDrawerPlacement {
    if anchor.anchor_bottom {
        let bottom_offset = (anchor.margin_bottom + (win_h - btn_y)).max(0);
        let screen_avail = if backdrop_h > 0 {
            (backdrop_h - bottom_offset - 8).max(60)
        } else {
            OUTPUTS_MAX_HEIGHT_PX + 24
        };
        let height = nat_h.clamp(1, screen_avail);
        OutputDrawerPlacement {
            height,
            anchor_top: false,
            anchor_bottom: true,
            margin_top: 0,
            margin_bottom: bottom_offset,
            opens_below: false,
        }
    } else {
        let top_offset = (anchor.margin_top + btn_y).max(0);
        let space_above = (top_offset - 8).max(0);
        let btn_bottom = (anchor.margin_top + btn_y + btn_h).max(0);
        let space_below = if backdrop_h > 0 {
            (backdrop_h - btn_bottom - 8).max(0)
        } else {
            OUTPUTS_MAX_HEIGHT_PX + 24
        };
        if space_above >= nat_h || space_above >= space_below {
            let height = nat_h.clamp(1, space_above.max(60));
            let margin_top = (top_offset - height).max(0);
            OutputDrawerPlacement {
                height,
                anchor_top: true,
                anchor_bottom: false,
                margin_top,
                margin_bottom: 0,
                opens_below: false,
            }
        } else {
            let height = nat_h.clamp(1, space_below.max(60));
            OutputDrawerPlacement {
                height,
                anchor_top: true,
                anchor_bottom: false,
                margin_top: btn_bottom,
                margin_bottom: 0,
                opens_below: true,
            }
        }
    }
}

fn set_apps_height(scroll: &ScrolledWindow, height: i32) {
    // GTK validates each bound independently, including during animation.
    if height > scroll.max_content_height() {
        scroll.set_max_content_height(height);
        scroll.set_min_content_height(height);
    } else {
        scroll.set_min_content_height(height);
        scroll.set_max_content_height(height);
    }
}

fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

struct AppRowWidgets {
    container: GtkBox,
    icon: Image,
    title_label: Label,
    subtitle_label: Label,
    pct_label: Label,
    mute_btn: Button,
    mute_icon: Image,
    scale: Scale,
    dragging: Rc<Cell<bool>>,
    last_user_write: Rc<Cell<Option<Instant>>>,
    programmatic: Rc<Cell<bool>>,
    current_muted: Rc<Cell<bool>>,
}

struct DaemonState {
    paths: KansoVolumePaths,
    taskbar_hints: TaskbarHints,
    anchor: AnchorGeometry,
    widget_hint: Option<WidgetAnchorHint>,
    last_popup_size: (i32, i32),
    last_published_state: Option<ExtrudedSurfaceState>,
    provider: kanso_ui::foundation::LiveStyle,
    backdrop: Window,
    window: Window,
    frame: GtkBox,
    extrude_anim: Rc<ExtrudeAnimator>,
    self_weak: Weak<RefCell<DaemonState>>,
    apps_scroll: ScrolledWindow,
    scroll_inner: GtkBox,
    apps_box: GtkBox,
    empty_box: GtkBox,
    empty_label: Label,
    apps_height_anim_id: Option<gtk::TickCallbackId>,
    output_btn: Button,
    output_device_icon: Image,
    master_device_label: Label,
    output_chevron: Image,
    output_readonly: GtkBox,
    readonly_device_icon: Image,
    readonly_device_label: Label,
    output_scrim: EventBox,
    output_window: Window,
    output_surface: GtkBox,
    output_extrude_anim: Rc<ExtrudeAnimator>,
    output_list_box: GtkBox,
    output_expanded: bool,
    output_opens_below: bool,
    output_cursor: Option<usize>,
    output_scroll: ScrolledWindow,
    visible_outputs: Vec<OutputDevice>,
    mic_mute_btn: Button,
    mic_mute_icon: Image,
    mixer_btn: Button,
    master_mute_btn: Button,
    master_mute_icon: Image,
    #[cfg(test)]
    master_scroll_area: EventBox,
    master_scale: Scale,
    master_pct_label: Label,
    master_dragging: Rc<Cell<bool>>,
    master_last_write: Rc<Cell<Option<Instant>>>,
    master_programmatic: Rc<Cell<bool>>,
    master_muted_cell: Rc<Cell<bool>>,
    master_max_vol_cell: Rc<Cell<u32>>,
    master_scroll_accum: Rc<RefCell<VolumeScrollAccumulator>>,
    over_amplification: bool,
    hide_split_parent_nodes: bool,
    app_rows: HashMap<u32, AppRowWidgets>,
    app_order: Vec<u32>,
    snapshot: AudioSnapshot,
    pulse: Option<Rc<PulseClient>>,
    visible: bool,
    last_output: Option<String>,
    last_backdrop_input_shape: Option<(i32, i32, SurfaceRect)>,
    reload_timer: Option<glib::SourceId>,
    _monitors: Vec<FileMonitor>,
    #[cfg(test)]
    last_selected_output: Option<String>,
}

impl DaemonState {
    fn apply_snapshot(&mut self, snap: AudioSnapshot) {
        self.snapshot = snap.clone();
        self.sync_master_ui(&snap);
        self.sync_outputs_ui(&snap);
        self.sync_mic_ui(&snap);
        self.sync_apps_ui(&snap);
        if self.visible {
            self.update_backdrop_input_region(false);
        }
    }

    fn apply_over_amplification(&mut self, enabled: bool) {
        let max_vol = max_volume_for(enabled);
        let changed =
            self.over_amplification != enabled || self.master_max_vol_cell.get() != max_vol;
        self.over_amplification = enabled;
        self.master_max_vol_cell.set(max_vol);

        if changed {
            self.master_programmatic.set(true);
            self.master_scale.adjustment().set_upper(f64::from(max_vol));
            self.master_scale.clear_marks();
            if enabled {
                self.master_scale
                    .add_mark(100.0, PositionType::Bottom, None);
            }
            let clamped = if self.snapshot.connected {
                self.snapshot.master.volume_percent.min(max_vol)
            } else {
                (self.master_scale.value().round().max(0.0) as u32).min(max_vol)
            };
            self.master_scale.set_value(f64::from(clamped));
            self.master_programmatic.set(false);
            self.master_pct_label.set_text(&format!("{clamped}%"));
        }
    }

    fn widget_is_focused(&self, widget: &impl IsA<gtk::Widget>) -> bool {
        let widget = widget.upcast_ref::<gtk::Widget>();
        widget.is_focus()
            || widget.has_focus()
            || self.window.focused_widget().as_ref() == Some(widget)
    }

    fn recover_focus(&self, hiding: &impl IsA<gtk::Widget>) {
        let hiding_widget = hiding.upcast_ref::<gtk::Widget>();
        if !self.widget_is_focused(hiding) {
            return;
        }
        let focus_visible = self.window.gets_focus_visible();
        let hiding_mic = hiding_widget == self.mic_mute_btn.upcast_ref::<gtk::Widget>();
        let master_usable = hiding_widget != self.master_mute_btn.upcast_ref::<gtk::Widget>()
            && self.master_mute_btn.is_visible()
            && self.master_mute_btn.is_sensitive();
        let target: &gtk::Widget = if hiding_mic {
            if self.mixer_btn.is_visible() && self.mixer_btn.is_sensitive() {
                self.mixer_btn.upcast_ref()
            } else if master_usable {
                self.master_mute_btn.upcast_ref()
            } else {
                return;
            }
        } else if master_usable {
            self.master_mute_btn.upcast_ref()
        } else if self.mixer_btn.is_visible() && self.mixer_btn.is_sensitive() {
            self.mixer_btn.upcast_ref()
        } else {
            return;
        };
        target.grab_focus();
        self.window.set_focus_visible(focus_visible);
    }

    fn request_default_sink(&mut self, sink_name: &str) {
        if let Some(ref client) = self.pulse {
            client.set_default_sink(sink_name);
        }
        #[cfg(test)]
        {
            self.last_selected_output = Some(sink_name.to_string());
        }
    }

    fn update_output_chevron(&self) {
        let icon = match (self.output_expanded, self.output_opens_below) {
            (false, false) => "pan-up-symbolic",
            (true, false) => "pan-down-symbolic",
            (false, true) => "pan-down-symbolic",
            (true, true) => "pan-up-symbolic",
        };
        self.output_chevron
            .set_from_icon_name(Some(icon), IconSize::Button);
    }

    fn apply_output_drawer_seam(&self, opens_below: bool) {
        set_css_class(&self.output_surface, "seam-bottom", !opens_below);
        set_css_class(&self.output_surface, "seam-top", opens_below);
        set_css_class(
            &self.output_btn,
            "below",
            self.output_expanded && opens_below,
        );
    }

    fn sync_preferences(&mut self) {
        let over_amp = read_over_amplification(&self.paths);
        let hide_parents = read_hide_split_parent_nodes(&self.paths);
        self.apply_over_amplification(over_amp);
        if self.hide_split_parent_nodes != hide_parents {
            self.hide_split_parent_nodes = hide_parents;
            let snap = self.snapshot.clone();
            self.sync_outputs_ui(&snap);
        }
    }

    fn apply_output_drawer_placement(
        &mut self,
        btn_x: i32,
        btn_w: i32,
        win_w: i32,
        placement: OutputDrawerPlacement,
    ) {
        self.output_opens_below = placement.opens_below;
        self.apply_output_drawer_seam(placement.opens_below);
        self.update_output_chevron();

        self.output_window.set_size_request(btn_w, placement.height);
        self.output_window.resize(btn_w, placement.height);

        if layer_shell::is_supported() {
            layer_shell::set_layer(
                &self.output_window,
                layer_shell::surface_layer_to_layer(self.anchor.layer),
            );
            layer_shell::set_anchor(&self.output_window, Edge::Top, placement.anchor_top);
            layer_shell::set_anchor(&self.output_window, Edge::Bottom, placement.anchor_bottom);
            layer_shell::set_margin(&self.output_window, Edge::Top, placement.margin_top);
            layer_shell::set_margin(&self.output_window, Edge::Bottom, placement.margin_bottom);

            if self.anchor.anchor_left {
                let m_left = (self.anchor.margin_left + btn_x).max(0);
                layer_shell::set_anchor(&self.output_window, Edge::Left, true);
                layer_shell::set_anchor(&self.output_window, Edge::Right, false);
                layer_shell::set_margin(&self.output_window, Edge::Left, m_left);
                layer_shell::set_margin(&self.output_window, Edge::Right, 0);
            } else {
                let right_inset = (win_w - (btn_x + btn_w)).max(0);
                let m_right = (self.anchor.margin_right + right_inset).max(0);
                layer_shell::set_anchor(&self.output_window, Edge::Left, false);
                layer_shell::set_anchor(&self.output_window, Edge::Right, true);
                layer_shell::set_margin(&self.output_window, Edge::Left, 0);
                layer_shell::set_margin(&self.output_window, Edge::Right, m_right);
            }
        }
    }

    fn reposition_output_window(&mut self) -> Option<(i32, i32)> {
        let (btn_x, btn_y) = self.output_btn.translate_coordinates(&self.window, 0, 0)?;
        let btn_w = self.output_btn.allocated_width().max(1);
        let btn_h = self.output_btn.allocated_height().max(1);
        let win_w = self.window.allocated_width().max(POPUP_WIDTH_PX);
        let win_h = self.window.allocated_height().max(1);

        self.output_surface.set_size_request(btn_w, -1);
        let (_, nat_h) = self.output_surface.preferred_height_for_width(btn_w);

        let backdrop_h = self.backdrop.allocated_height();
        let placement =
            resolve_output_drawer_placement(&self.anchor, win_h, btn_y, btn_h, nat_h, backdrop_h);
        self.apply_output_drawer_placement(btn_x, btn_w, win_w, placement);

        Some((btn_w, placement.height))
    }

    fn clear_output_cursor(&mut self) {
        self.output_cursor = None;
        for row in self.output_list_box.children() {
            ui::focus::set_side_mark_active(&row, false);
            set_css_class(&row, "output-cursor", false);
        }
    }

    fn set_output_cursor(&mut self, index: Option<usize>) {
        let rows = self.output_list_box.children();
        let Some(idx) = index.filter(|&i| i < rows.len()) else {
            self.clear_output_cursor();
            return;
        };
        self.output_cursor = Some(idx);
        self.window.set_focus_visible(true);
        for (i, row) in rows.iter().enumerate() {
            let active = i == idx;
            ui::focus::set_side_mark_active(row, active);
            set_css_class(row, "output-cursor", active);
        }
        let row = &rows[idx];
        let row_h = row.allocated_height().max(row.preferred_height().1);
        if let Some((_, y)) = row.translate_coordinates(&self.output_list_box, 0, 0) {
            self.output_scroll
                .vadjustment()
                .clamp_page(f64::from(y), f64::from(y + row_h));
        } else {
            let rect = row.allocation();
            if rect.height() > 0 {
                self.output_scroll
                    .vadjustment()
                    .clamp_page(f64::from(rect.y()), f64::from(rect.y() + rect.height()));
            }
        }
    }

    fn collapse_output_immediately(&mut self) {
        self.output_expanded = false;
        self.output_opens_below = false;
        self.clear_output_cursor();
        self.output_extrude_anim.cancel();
        self.output_window.hide();
        self.output_scrim.hide();
        self.apply_output_drawer_seam(false);
        set_css_class(&self.output_btn, "expanded", false);
        set_css_class(&self.output_btn, "below", false);
        self.update_output_chevron();
    }

    fn set_output_expanded(&mut self, expanded: bool, keyboard: bool) {
        let can_expand = self.snapshot.connected && self.visible_outputs.len() > 1;
        let next = expanded && can_expand;
        let was_closing = self.output_extrude_anim.is_closing();
        let was_visible = self.output_window.is_visible();
        self.output_expanded = next;

        if next {
            set_css_class(&self.output_btn, "expanded", true);
            self.output_scrim.show();
            self.reposition_output_window();
            let seam = if self.output_opens_below {
                ExtrudeSeam::Top
            } else {
                ExtrudeSeam::Bottom
            };
            if keyboard {
                let initial = self
                    .visible_outputs
                    .iter()
                    .position(|dev| dev.is_default)
                    .or(Some(0));
                self.set_output_cursor(initial);
            } else {
                self.clear_output_cursor();
            }
            self.update_output_chevron();
            if !was_visible || was_closing {
                self.output_extrude_anim.open(seam);
            }
            self.output_window.show();
        } else {
            let seam = if self.output_opens_below {
                ExtrudeSeam::Top
            } else {
                ExtrudeSeam::Bottom
            };
            self.clear_output_cursor();
            self.output_opens_below = false;
            self.update_output_chevron();
            if animations_enabled(&self.window)
                && self.output_window.is_visible()
                && self.output_window.is_mapped()
                && self.visible
            {
                let weak = self.self_weak.clone();
                self.output_extrude_anim.close(seam, move |opened| {
                    if !opened {
                        if let Some(rc) = weak.upgrade() {
                            if let Ok(st) = rc.try_borrow() {
                                if !st.output_expanded {
                                    st.output_window.hide();
                                    st.output_scrim.hide();
                                    st.apply_output_drawer_seam(false);
                                    set_css_class(&st.output_btn, "expanded", false);
                                    set_css_class(&st.output_btn, "below", false);
                                }
                            }
                        }
                    }
                });
            } else {
                self.output_extrude_anim.cancel();
                self.output_window.hide();
                self.output_scrim.hide();
                self.apply_output_drawer_seam(false);
                set_css_class(&self.output_btn, "expanded", false);
                set_css_class(&self.output_btn, "below", false);
            }
        }
    }

    // The drawer is a non-focusable layer surface. Keep keyboard focus in
    // the main popup and browse outputs without changing the active sink.
    fn step_output_cursor(&mut self, delta: isize) {
        let len = self.output_list_box.children().len();
        if len == 0 {
            return;
        }
        let current = self
            .output_cursor
            .or_else(|| self.visible_outputs.iter().position(|dev| dev.is_default));
        let next = match current {
            Some(i) => (i as isize + delta).clamp(0, (len - 1) as isize) as usize,
            None if delta >= 0 => 0,
            None => len - 1,
        };
        self.set_output_cursor(Some(next));
    }

    fn jump_output_cursor(&mut self, to_end: bool) {
        let len = self.output_list_box.children().len();
        if len == 0 {
            return;
        }
        let next = if to_end { len - 1 } else { 0 };
        self.set_output_cursor(Some(next));
    }

    fn activate_output_cursor(&mut self) {
        if let Some(sink_name) = self
            .output_cursor
            .and_then(|i| self.visible_outputs.get(i))
            .map(|dev| dev.name.clone())
        {
            self.request_default_sink(&sink_name);
        }
        self.set_output_expanded(false, false);
    }

    fn select_output_and_collapse(&mut self, sink_name: &str) {
        self.request_default_sink(sink_name);
        self.set_output_expanded(false, false);
    }

    fn handle_output_drawer_key(&mut self, keyval: gtk::gdk::keys::Key) -> glib::Propagation {
        use gtk::gdk::keys::constants as key;
        match keyval {
            key::Up | key::KP_Up => self.step_output_cursor(-1),
            key::Down | key::KP_Down => self.step_output_cursor(1),
            key::Home | key::KP_Home => self.jump_output_cursor(false),
            key::End | key::KP_End => self.jump_output_cursor(true),
            key::Page_Up | key::KP_Page_Up => self.step_output_cursor(-OUTPUT_PAGE_STEP),
            key::Page_Down | key::KP_Page_Down => self.step_output_cursor(OUTPUT_PAGE_STEP),
            key::Left | key::Right | key::KP_Left | key::KP_Right => {}
            key::Return | key::KP_Enter | key::space | key::KP_Space => {
                self.activate_output_cursor();
            }
            key::Escape => self.set_output_expanded(false, false),
            key::Tab | key::ISO_Left_Tab | key::KP_Tab => {
                self.set_output_expanded(false, false);
            }
            key::Shift_L
            | key::Shift_R
            | key::Control_L
            | key::Control_R
            | key::Alt_L
            | key::Alt_R
            | key::Super_L
            | key::Super_R
            | key::Meta_L
            | key::Meta_R => return glib::Propagation::Proceed,
            _ => {}
        }
        glib::Propagation::Stop
    }

    fn sync_master_ui(&self, snap: &AudioSnapshot) {
        let master = &snap.master;
        let desc = if !snap.connected {
            "Audio server unavailable"
        } else if master.description.trim().is_empty() {
            "Output Device"
        } else {
            master.description.as_str()
        };
        self.master_device_label.set_text(desc);
        self.readonly_device_label.set_text(desc);
        self.output_btn.set_tooltip_text(Some(desc));
        self.output_readonly.set_tooltip_text(Some(desc));
        if let Some(a) = self.output_btn.accessible() {
            a.set_name(&format!("Output device, {desc}"));
        }

        if !snap.connected {
            let had_focus = self.widget_is_focused(&self.master_mute_btn)
                || self.widget_is_focused(&self.master_scale);
            let focus_visible = self.window.gets_focus_visible();
            self.master_mute_btn.set_sensitive(false);
            self.master_scale.set_sensitive(false);
            if had_focus && self.mixer_btn.is_visible() && self.mixer_btn.is_sensitive() {
                self.mixer_btn.grab_focus();
                self.window.set_focus_visible(focus_visible);
            }
            return;
        }

        self.master_mute_btn.set_sensitive(true);
        self.master_scale.set_sensitive(true);

        let active_icon = snap
            .outputs
            .iter()
            .find(|o| o.is_default)
            .map(|o| o.icon_name.as_str())
            .unwrap_or_else(|| {
                resolve_output_icon_name(None, None, &master.sink_name, &master.description)
            });
        self.output_device_icon
            .set_from_icon_name(Some(active_icon), IconSize::Button);
        self.readonly_device_icon
            .set_from_icon_name(Some(active_icon), IconSize::Button);

        self.master_muted_cell.set(master.muted);
        let icon = volume_icon_name(master.volume_percent, master.muted);
        self.master_mute_icon
            .set_from_icon_name(Some(icon), IconSize::Button);
        apply_mute_button_state(&self.master_mute_btn, master.muted);
        apply_muted_scale_state(&self.master_scale, master.muted);
        let mute_label = if master.muted {
            "Unmute output"
        } else {
            "Mute output"
        };
        self.master_mute_btn.set_tooltip_text(Some(mute_label));
        if let Some(a) = self.master_mute_btn.accessible() {
            a.set_name(mute_label);
        }

        let guard_active = self.master_dragging.get()
            || self
                .master_last_write
                .get()
                .is_some_and(|t| t.elapsed() < ECHO_GUARD_DURATION);
        if !guard_active {
            let max_vol = self.master_max_vol_cell.get();
            let displayed = master.volume_percent.min(max_vol);
            self.master_programmatic.set(true);
            self.master_scale.set_value(f64::from(displayed));
            self.master_programmatic.set(false);
            self.master_pct_label
                .set_text(&format!("{}%", master.volume_percent));
        }
    }

    fn sync_outputs_ui(&mut self, snap: &AudioSnapshot) {
        let visible = if snap.connected {
            visible_output_devices(&snap.outputs, self.hide_split_parent_nodes)
        } else {
            Vec::new()
        };
        let expandable = snap.connected && visible.len() > 1;
        if expandable {
            self.output_readonly.hide();
            self.output_btn.show();
            self.output_btn.set_can_focus(true);
            self.output_btn.set_sensitive(true);
            self.output_chevron.show();
        } else {
            self.recover_focus(&self.output_btn);
            if self.output_expanded {
                self.set_output_expanded(false, false);
            }
            self.output_btn.hide();
            self.output_readonly.show();
            self.output_chevron.hide();
        }
        if self.visible_outputs == visible {
            return;
        }

        self.output_cursor = None;
        self.visible_outputs = visible;

        for child in self.output_list_box.children() {
            self.output_list_box.remove(&child);
        }

        let state_weak = self.self_weak.clone();
        for dev in &self.visible_outputs {
            let row_btn = ui::styled(Button::new(), "ku-choice kanso-volume-output-row");
            ui::focus::side_mark(&row_btn);
            row_btn.set_relief(gtk::ReliefStyle::None);
            row_btn.set_focus_on_click(false);
            row_btn.set_tooltip_text(Some(&dev.description));
            if let Some(a) = row_btn.accessible() {
                a.set_name(&dev.description);
                if dev.is_default {
                    a.set_description("Active output device");
                }
            }
            if dev.is_default {
                row_btn.style_context().add_class("ku-current");
            }

            let row_box = GtkBox::new(Orientation::Horizontal, ui::GAP);
            let dev_icon = ui::icon(&dev.icon_name);
            dev_icon.set_valign(Align::Center);

            let name_label = Label::new(Some(&dev.description));
            name_label.set_halign(Align::Start);
            name_label.set_xalign(0.0);
            name_label.set_hexpand(true);
            name_label.set_ellipsize(EllipsizeMode::End);
            name_label.style_context().add_class("kanso-body-lg");

            row_box.pack_start(&dev_icon, false, false, 0);
            row_box.pack_start(&name_label, true, true, 0);

            if dev.is_default {
                let check = ui::icon("object-select-symbolic");
                check.set_valign(Align::Center);
                row_box.pack_end(&check, false, false, 0);
            }

            row_btn.add(&row_box);

            let sink_name = dev.name.clone();
            let weak = state_weak.clone();
            row_btn.connect_clicked(move |_| {
                if let Some(rc) = weak.upgrade() {
                    rc.borrow_mut().select_output_and_collapse(&sink_name);
                }
            });

            self.output_list_box.pack_start(&row_btn, false, false, 0);
        }
        self.output_list_box.show_all();
        if self.output_expanded && self.output_window.is_visible() {
            self.reposition_output_window();
        }
    }

    fn sync_mic_ui(&self, snap: &AudioSnapshot) {
        let mic = &snap.default_mic;
        if !snap.connected || !mic.available {
            self.recover_focus(&self.mic_mute_btn);
            self.mic_mute_btn.hide();
            return;
        }
        self.mic_mute_btn.show();
        self.mic_mute_icon
            .set_from_icon_name(Some(mic_icon_name(mic.muted)), IconSize::Button);
        apply_mute_button_state(&self.mic_mute_btn, mic.muted);
        let mic_label = if mic.muted {
            "Unmute microphone"
        } else {
            "Mute microphone"
        };
        self.mic_mute_btn.set_tooltip_text(Some(mic_label));
        if let Some(a) = self.mic_mute_btn.accessible() {
            a.set_name(mic_label);
            a.set_description(mic.description.trim());
        }
    }

    fn sync_apps_ui(&mut self, snap: &AudioSnapshot) {
        let from_scroll_h = if self.visible && self.window.is_mapped() {
            self.apps_scroll.allocated_height()
        } else {
            0
        };
        self.empty_label.set_text(if snap.connected {
            "No applications playing audio"
        } else {
            "Audio server unavailable"
        });
        let new_order: Vec<u32> = snap.apps.iter().map(|a| a.index).collect();

        // Remove streams that are no longer active
        let stale: Vec<u32> = self
            .app_rows
            .keys()
            .copied()
            .filter(|id| !new_order.contains(id))
            .collect();
        for id in stale {
            if let Some(row) = self.app_rows.remove(&id) {
                self.recover_focus(&row.mute_btn);
                self.recover_focus(&row.scale);
                self.apps_box.remove(&row.container);
            }
        }

        // Create missing rows or update existing ones in-place
        let pulse = self.pulse.clone();
        for app in &snap.apps {
            if !self.app_rows.contains_key(&app.index) {
                let row = build_app_row(app, pulse.clone());
                self.apps_box.pack_start(&row.container, false, false, 0);
                row.container.show_all();
                self.app_rows.insert(app.index, row);
            }
            if let Some(row) = self.app_rows.get(&app.index) {
                update_app_row(row, app);
            }
        }

        // Reconcile visual order only when stream ordering changes
        if self.app_order != new_order {
            for (pos, id) in new_order.iter().enumerate() {
                if let Some(row) = self.app_rows.get(id) {
                    self.apps_box.reorder_child(&row.container, pos as i32);
                }
            }
            self.app_order = new_order;
        }

        if snap.apps.is_empty() {
            self.empty_box.show();
            self.apps_box.hide();
        } else {
            self.empty_box.hide();
            self.apps_box.show();
        }

        if from_scroll_h > 1 {
            self.animate_apps_scroll_height(from_scroll_h);
        }
    }

    fn stop_apps_height_anim(&mut self) {
        if let Some(id) = self.apps_height_anim_id.take() {
            id.remove();
        }
        self.apps_scroll.set_min_content_height(-1);
        self.apps_scroll.set_max_content_height(APPS_MAX_HEIGHT_PX);
    }

    fn animate_apps_scroll_height(&mut self, from_scroll_h: i32) {
        self.stop_apps_height_anim();
        if !animations_enabled(&self.window) {
            return;
        }
        let target_h = self
            .scroll_inner
            .preferred_height()
            .1
            .clamp(1, APPS_MAX_HEIGHT_PX);
        if (target_h - from_scroll_h).abs() <= 1 {
            return;
        }

        let init_h = from_scroll_h.clamp(1, APPS_MAX_HEIGHT_PX);
        set_apps_height(&self.apps_scroll, init_h);

        let scroll = self.apps_scroll.clone();
        let duration_us = f64::from(RESIZE_ANIM_DURATION_MS) * 1000.0;
        let start_us_cell = Cell::new(None::<i64>);
        let last_h_cell = Cell::new(init_h);
        let tick_id = self.window.add_tick_callback(move |_, clock| {
            let now_us = clock.frame_time();
            let start_us = match start_us_cell.get() {
                Some(v) => v,
                None => {
                    start_us_cell.set(Some(now_us));
                    now_us
                }
            };
            let elapsed_us = (now_us - start_us).max(0) as f64;
            let t = (elapsed_us / duration_us).clamp(0.0, 1.0);
            let ease = ease_out_cubic(t);
            let cur_h = (f64::from(init_h) + f64::from(target_h - init_h) * ease)
                .round()
                .clamp(1.0, f64::from(APPS_MAX_HEIGHT_PX)) as i32;
            if cur_h != last_h_cell.replace(cur_h) {
                set_apps_height(&scroll, cur_h);
            }
            if t >= 1.0 {
                scroll.set_min_content_height(-1);
                scroll.set_max_content_height(APPS_MAX_HEIGHT_PX);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        self.apps_height_anim_id = Some(tick_id);
    }

    fn publish_popup_state(&mut self, visible: bool, size_override: Option<(i32, i32)>) {
        let extruded = visible && self.anchor.is_extruded();
        let (start, end) = if extruded {
            let (w, h) = size_override.unwrap_or_else(|| self.current_popup_size());
            let fallback_axis = match self.anchor.edge {
                TaskbarEdge::Bottom | TaskbarEdge::Top => self.backdrop.allocated_width(),
                TaskbarEdge::Left | TaskbarEdge::Right => self.backdrop.allocated_height(),
            };
            self.anchor
                .bar_gap_span(w, h, self.widget_hint.as_ref(), fallback_axis)
                .unwrap_or((0, 0))
        } else {
            (0, 0)
        };
        let state = ExtrudedSurfaceState {
            visible,
            extruded: extruded && end - start > 2,
            output: self
                .last_output
                .clone()
                .or_else(|| self.widget_hint.as_ref().and_then(|h| h.output.clone())),
            edge: self.anchor.edge,
            start,
            end,
        };
        if self.last_published_state.as_ref() == Some(&state) {
            return;
        }
        self.last_published_state = Some(state.clone());

        if let Ok(json_line) = serde_json::to_string(&state) {
            let path = self.paths.state_file_path();
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, format!("{json_line}\n")).is_ok() {
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                let _ = fs::rename(&tmp, &path);
            }
        }
    }

    fn current_popup_size(&self) -> (i32, i32) {
        let (_, nat) = self.window.preferred_size();
        if self.visible {
            let alloc_w = self.window.allocated_width();
            let alloc_h = self.window.allocated_height();
            let w = if alloc_w > 1 {
                alloc_w
            } else {
                nat.width.max(POPUP_WIDTH_PX)
            };
            let h = if alloc_h > 1 {
                alloc_h
            } else {
                nat.height.max(160)
            };
            (w.max(POPUP_WIDTH_PX), h.max(1))
        } else {
            (nat.width.max(POPUP_WIDTH_PX), nat.height.max(160))
        }
    }

    fn apply_aligned_anchor(&mut self, force_css: bool) {
        if force_css {
            self.taskbar_hints = load_taskbar_hints(&self.paths);
        }
        let (w, h) = self.current_popup_size();
        let new_anchor =
            resolve_aligned_anchor_geometry(&self.taskbar_hints, self.widget_hint.as_ref(), w, h);
        let frame_changed = new_anchor.edge != self.anchor.edge
            || new_anchor.corner_radii != self.anchor.corner_radii
            || new_anchor.border_widths != self.anchor.border_widths
            || new_anchor.bevel_side != self.anchor.bevel_side;
        if force_css || frame_changed {
            self.anchor = new_anchor;
            apply_extruded_classes(
                self.frame.upcast_ref(),
                &self.window,
                ExtrudeSeam::from(self.anchor.edge),
                self.anchor.is_extruded(),
                !self.anchor.is_extruded(),
            );
            reload_provider(&self.provider, &self.anchor);
            if layer_shell::is_supported() {
                layer_shell::set_layer(
                    &self.backdrop,
                    layer_shell::surface_layer_to_layer(self.anchor.layer),
                );
                layer_shell::set_layer(
                    &self.output_window,
                    layer_shell::surface_layer_to_layer(self.anchor.layer),
                );
                layer_shell::apply_anchor_geometry(&self.window, &self.anchor);
            }
            self.last_backdrop_input_shape = None;
        } else if new_anchor != self.anchor {
            self.anchor = new_anchor;
            if layer_shell::is_supported() {
                layer_shell::apply_anchor_geometry(&self.window, &self.anchor);
            }
            self.last_backdrop_input_shape = None;
        }
        self.last_popup_size = (w, h);
        if self.output_expanded && self.output_window.is_visible() {
            self.reposition_output_window();
        }
    }

    fn reload_theme_and_anchor(&mut self) {
        self.taskbar_hints = load_taskbar_hints(&self.paths);
        self.widget_hint = load_widget_anchor_hint(&self.paths);
        self.sync_preferences();
        self.apply_aligned_anchor(true);
        if self.visible {
            self.update_backdrop_input_region(true);
            self.publish_popup_state(true, None);
        }
    }

    fn update_backdrop_input_region(&mut self, force: bool) {
        let backdrop_w = self.backdrop.allocated_width();
        let backdrop_h = self.backdrop.allocated_height();
        let win_w = self.window.allocated_width().max(POPUP_WIDTH_PX);
        let win_h = self.window.allocated_height().max(1);
        let Some(cutout) = self
            .anchor
            .backdrop_cutout_rect(backdrop_w, backdrop_h, win_w, win_h)
        else {
            return;
        };

        let key = (backdrop_w, backdrop_h, cutout);
        if !force && self.last_backdrop_input_shape == Some(key) {
            return;
        }

        let region = Region::create_rectangle(&RectangleInt::new(0, 0, backdrop_w, backdrop_h));
        let _ = region.subtract_rectangle(&RectangleInt::new(
            cutout.x,
            cutout.y,
            cutout.width,
            cutout.height,
        ));
        self.backdrop.input_shape_combine_region(Some(&region));
        self.last_backdrop_input_shape = Some(key);
        if self.backdrop.is_mapped() {
            self.backdrop.queue_draw();
        }
    }

    fn show(&mut self, output: Option<&str>) {
        let was_closing = self.extrude_anim.is_closing();
        self.stop_apps_height_anim();
        self.master_scroll_accum.borrow_mut().reset();
        self.taskbar_hints = load_taskbar_hints(&self.paths);
        self.widget_hint = load_widget_anchor_hint(&self.paths);
        self.sync_preferences();
        self.collapse_output_immediately();

        if let Some(pulse) = &self.pulse {
            pulse.refresh();
        }

        if layer_shell::is_supported() {
            let effective_output = output
                .map(str::to_owned)
                .or_else(|| self.widget_hint.as_ref().and_then(|h| h.output.clone()));
            if effective_output != self.last_output {
                let monitor = effective_output.as_deref().and_then(find_monitor_by_name);
                layer_shell::set_monitor(&self.backdrop, monitor.as_ref());
                layer_shell::set_monitor(&self.window, monitor.as_ref());
                layer_shell::set_monitor(&self.output_window, monitor.as_ref());
                self.last_output = effective_output;
            }
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::OnDemand);
        }

        self.last_backdrop_input_shape = None;
        self.window.set_focus_visible(false);
        self.empty_label.set_text(if self.snapshot.connected {
            "No applications playing audio"
        } else {
            "Audio server unavailable"
        });
        if self.snapshot.apps.is_empty() {
            self.empty_box.show();
            self.apps_box.hide();
        } else {
            self.empty_box.hide();
            self.apps_box.show();
        }
        if self.snapshot.connected && self.visible_outputs.len() > 1 {
            self.output_readonly.hide();
            self.output_btn.show();
            self.output_chevron.show();
        } else {
            self.output_btn.hide();
            self.output_readonly.show();
            self.output_chevron.hide();
        }
        if !self.snapshot.connected || !self.snapshot.default_mic.available {
            self.mic_mute_btn.hide();
        } else {
            self.mic_mute_btn.show();
        }
        self.apply_aligned_anchor(false);
        let (target_w, target_h) = self.current_popup_size();
        self.window.resize(target_w, target_h);
        // Publish extruded outline-gap span BEFORE mapping so sfwbar opens its border gap
        // in lockstep with frame 1 (zero seam flicker on open).
        self.publish_popup_state(true, Some((target_w, target_h)));
        if !self.visible || was_closing {
            self.extrude_anim.open(ExtrudeSeam::from(self.anchor.edge));
        }
        self.backdrop.show();
        self.window.show();
        self.window.present();
        self.visible = true;
        self.update_backdrop_input_region(true);
    }

    fn focus_player(&self, player: &str, track: Option<&str>) {
        use kanso_volume_core::model::player_stream;
        if let Some(row) = player_stream(&self.snapshot.apps, player, track)
            .and_then(|index| self.app_rows.get(&index))
        {
            self.window.set_focus_visible(true);
            row.scale.grab_focus();
            let adjust = self.apps_scroll.vadjustment();
            adjust.clamp_page(
                f64::from(row.container.allocation().y()),
                f64::from(row.container.allocation().y() + row.container.allocated_height()),
            );
        }
    }

    fn finish_hide(&mut self) {
        self.extrude_anim.cancel();
        self.master_scroll_accum.borrow_mut().reset();
        self.collapse_output_immediately();
        self.publish_popup_state(false, None);
        self.window.hide();
        self.backdrop.hide();
        self.visible = false;
        self.last_backdrop_input_shape = None;
    }

    fn hide_immediately(&mut self) {
        self.stop_apps_height_anim();
        self.collapse_output_immediately();
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }
        self.finish_hide();
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.stop_apps_height_anim();
        self.collapse_output_immediately();
        if layer_shell::is_supported() {
            layer_shell::set_keyboard_mode(&self.window, KeyboardMode::None);
        }
        self.backdrop.hide();
        self.visible = false;
        self.last_backdrop_input_shape = None;

        if animations_enabled(&self.window) && self.window.is_visible() && self.window.is_mapped() {
            let weak = self.self_weak.clone();
            self.extrude_anim
                .close(ExtrudeSeam::from(self.anchor.edge), move |opened| {
                    if !opened {
                        if let Some(rc) = weak.upgrade() {
                            if let Ok(mut st) = rc.try_borrow_mut() {
                                if !st.visible {
                                    st.finish_hide();
                                }
                            }
                        }
                    }
                });
        } else {
            self.finish_hide();
        }
    }

    fn toggle(&mut self, output: Option<&str>) {
        if self.visible {
            self.hide();
        } else {
            self.show(output);
        }
    }

    fn status_response(&self, include_snapshot: bool) -> IpcResponse {
        IpcResponse {
            ok: true,
            visible: self.visible,
            master_volume: Some(self.snapshot.master.volume_percent),
            master_muted: Some(self.snapshot.master.muted),
            app_count: Some(self.snapshot.apps.len()),
            outputs: Some(self.snapshot.outputs.clone()),
            default_mic: Some(self.snapshot.default_mic.clone()),
            snapshot: if include_snapshot {
                Some(self.snapshot.clone())
            } else {
                None
            },
            message: None,
        }
    }

    fn error_response(&self, message: impl Into<String>) -> IpcResponse {
        IpcResponse {
            ok: false,
            visible: self.visible,
            master_volume: Some(self.snapshot.master.volume_percent),
            master_muted: Some(self.snapshot.master.muted),
            app_count: Some(self.snapshot.apps.len()),
            outputs: Some(self.snapshot.outputs.clone()),
            default_mic: Some(self.snapshot.default_mic.clone()),
            snapshot: None,
            message: Some(message.into()),
        }
    }

    fn handle_set_output(&mut self, target: &str) -> IpcResponse {
        if !self.snapshot.connected {
            return self.error_response("audio server not ready");
        }
        let Some(dev) = resolve_output_target(&self.snapshot.outputs, target).cloned() else {
            return self.error_response(format!("output device '{target}' not found"));
        };
        self.request_default_sink(&dev.name);
        self.set_output_expanded(false, false);
        let mut resp = self.status_response(false);
        resp.message = Some(format!("switched output to {}", dev.description));
        resp
    }

    fn handle_mic_mute(&mut self, action: MicMuteAction) -> IpcResponse {
        if !self.snapshot.connected {
            return self.error_response("audio server not ready");
        }
        let Some(mic_index) = self.snapshot.default_mic.index else {
            return self.error_response("no input microphone available");
        };
        if !self.snapshot.default_mic.available {
            return self.error_response("no input microphone available");
        }
        let next_muted = match action {
            MicMuteAction::On => true,
            MicMuteAction::Off => false,
            MicMuteAction::Toggle => !self.snapshot.default_mic.muted,
        };
        if let Some(ref pulse) = self.pulse {
            pulse.set_source_mute(mic_index, next_muted);
        }
        self.snapshot.default_mic.muted = next_muted;
        self.sync_mic_ui(&self.snapshot);
        let mut resp = self.status_response(false);
        resp.message = Some(if next_muted {
            "microphone muted".to_string()
        } else {
            "microphone unmuted".to_string()
        });
        resp
    }
}

fn set_css_class(widget: &impl IsA<gtk::Widget>, class_name: &str, active: bool) {
    let ctx = widget.style_context();
    if active {
        ctx.add_class(class_name);
    } else {
        ctx.remove_class(class_name);
    }
}

fn apply_rgba_visual(window: &Window) {
    if let Some(screen) = gtk::prelude::WidgetExt::screen(window) {
        if let Some(visual) = screen.rgba_visual() {
            window.set_visual(Some(&visual));
        }
    }
}

fn resolve_gtk_icon_name(preferred: Option<&str>) -> String {
    let theme = IconTheme::default();
    if let Some(name) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(ref t) = theme {
            if t.has_icon(name) {
                return name.to_string();
            }
        } else {
            return name.to_string();
        }
    }
    "applications-multimedia-symbolic".to_string()
}

fn build_app_row(app: &AppStream, pulse: Option<Rc<PulseClient>>) -> AppRowWidgets {
    let container = GtkBox::new(Orientation::Vertical, 4);
    container.style_context().add_class("kanso-volume-app-row");

    let header = GtkBox::new(Orientation::Horizontal, ui::GAP);
    let icon_name = resolve_gtk_icon_name(app.icon_name.as_deref());
    let icon = ui::icon(&icon_name);
    icon.set_valign(Align::Center);

    let title_box = GtkBox::new(Orientation::Vertical, 4);
    title_box.set_hexpand(true);
    title_box.set_valign(Align::Center);

    let title_label = Label::new(Some(&app.name));
    title_label.set_halign(Align::Start);
    title_label.set_xalign(0.0);
    title_label.set_ellipsize(EllipsizeMode::End);
    title_label.style_context().add_class("kanso-body-lg");

    let subtitle_label = Label::new(None);
    subtitle_label.set_halign(Align::Start);
    subtitle_label.set_xalign(0.0);
    subtitle_label.set_ellipsize(EllipsizeMode::End);
    subtitle_label.style_context().add_class("kanso-caption");
    subtitle_label.style_context().add_class("ku-muted");

    title_box.pack_start(&title_label, false, false, 0);
    title_box.pack_start(&subtitle_label, false, false, 0);

    let pct_label = Label::new(Some(&format!("{}%", app.volume_percent)));
    pct_label.set_halign(Align::End);
    pct_label.set_xalign(1.0);
    pct_label.set_width_chars(5);
    pct_label.set_valign(Align::Center);
    pct_label.style_context().add_class("kanso-body-medium");
    pct_label.style_context().add_class("ku-muted");

    header.pack_start(&icon, false, false, 0);
    header.pack_start(&title_box, true, true, 0);
    header.pack_end(&pct_label, false, false, 0);

    let controls = GtkBox::new(Orientation::Horizontal, 8);
    let mute_label = app_mute_label(&app.name, app.muted);
    let (mute_btn, mute_icon) =
        ui::icon_button_with_image(volume_icon_name(app.volume_percent, app.muted), &mute_label);
    mute_btn.set_focus_on_click(false);
    mute_btn.style_context().add_class("kanso-volume-mute-btn");
    apply_mute_button_state(&mute_btn, app.muted);

    let adj = Adjustment::new(f64::from(app.volume_percent), 0.0, 100.0, 1.0, 5.0, 0.0);
    let scale = Scale::new(Orientation::Horizontal, Some(&adj));
    ui::style_range(&scale, &format!("{} volume", app.name));
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_digits(0);
    scale.set_round_digits(0);
    scale.style_context().add_class("kanso-volume-slider");
    apply_muted_scale_state(&scale, app.muted);

    // Critical requirement: scrolling over a per-app slider must NOT move the slider;
    // stop GtkRange's default scroll-event handler and propagate the wheel event up
    // to the enclosing GtkScrolledWindow so the app list scrolls smoothly instead.
    scale.connect_scroll_event(|w, _| {
        w.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Proceed
    });

    controls.pack_start(&mute_btn, false, false, 0);
    controls.pack_start(&scale, true, true, 0);

    container.pack_start(&header, false, false, 0);
    container.pack_start(&controls, false, false, 0);

    let dragging = Rc::new(Cell::new(false));
    let last_user_write = Rc::new(Cell::new(None));
    let programmatic = Rc::new(Cell::new(false));
    let current_muted = Rc::new(Cell::new(app.muted));
    let stream_index = app.index;

    {
        let dragging = dragging.clone();
        scale.connect_button_press_event(move |_, _| {
            dragging.set(true);
            glib::Propagation::Proceed
        });
    }
    {
        let dragging = dragging.clone();
        let last_write = last_user_write.clone();
        scale.connect_button_release_event(move |_, _| {
            dragging.set(false);
            last_write.set(Some(Instant::now()));
            glib::Propagation::Proceed
        });
    }
    {
        let programmatic = programmatic.clone();
        let last_write = last_user_write.clone();
        let pct_label = pct_label.clone();
        let mute_icon = mute_icon.clone();
        let current_muted = current_muted.clone();
        let pulse = pulse.clone();
        scale.connect_value_changed(move |s| {
            let pct = s.value().round().clamp(0.0, 100.0) as u32;
            pct_label.set_text(&format!("{pct}%"));
            if programmatic.get() {
                return;
            }
            last_write.set(Some(Instant::now()));
            mute_icon.set_from_icon_name(
                Some(volume_icon_name(pct, current_muted.get())),
                IconSize::Button,
            );
            if let Some(ref pa) = pulse {
                pa.set_app_volume(stream_index, pct);
            }
        });
    }
    {
        let current_muted = current_muted.clone();
        let last_write = last_user_write.clone();
        mute_btn.connect_clicked(move |_| {
            let next = !current_muted.get();
            current_muted.set(next);
            last_write.set(Some(Instant::now()));
            if let Some(ref pa) = pulse {
                pa.set_app_mute(stream_index, next);
            }
        });
    }

    AppRowWidgets {
        container,
        icon,
        title_label,
        subtitle_label,
        pct_label,
        mute_btn,
        mute_icon,
        scale,
        dragging,
        last_user_write,
        programmatic,
        current_muted,
    }
}

fn update_app_row(row: &AppRowWidgets, app: &AppStream) {
    let icon_name = resolve_gtk_icon_name(app.icon_name.as_deref());
    row.icon
        .set_from_icon_name(Some(&icon_name), IconSize::Button);
    if row.title_label.text() != app.name {
        row.title_label.set_text(&app.name);
        if let Some(a) = row.scale.accessible() {
            a.set_name(&format!("{} volume", app.name));
        }
    }
    row.title_label.set_tooltip_text(Some(&app.name));
    let mute_label = app_mute_label(&app.name, app.muted);
    row.mute_btn.set_tooltip_text(Some(&mute_label));
    if let Some(a) = row.mute_btn.accessible() {
        a.set_name(&mute_label);
    }
    if let Some(ref sub) = app.media_name {
        row.subtitle_label.set_text(sub);
        row.subtitle_label.set_tooltip_text(Some(sub));
        row.subtitle_label.show();
    } else {
        row.subtitle_label.hide();
    }

    row.current_muted.set(app.muted);
    row.mute_icon.set_from_icon_name(
        Some(volume_icon_name(app.volume_percent, app.muted)),
        IconSize::Button,
    );
    apply_mute_button_state(&row.mute_btn, app.muted);
    apply_muted_scale_state(&row.scale, app.muted);

    let guard_active = row.dragging.get()
        || row
            .last_user_write
            .get()
            .is_some_and(|t| t.elapsed() < ECHO_GUARD_DURATION);
    if !guard_active {
        row.programmatic.set(true);
        row.scale.set_value(f64::from(app.volume_percent.min(100)));
        row.programmatic.set(false);
        row.pct_label
            .set_text(&format!("{}%", app.volume_percent.min(100)));
    }
}

fn find_monitor_by_name(name: &str) -> Option<Monitor> {
    let display = Display::default()?;
    let n = display.n_monitors();
    for i in 0..n {
        if let Some(mon) = display.monitor(i) {
            if mon.model().is_some_and(|m| m.as_str() == name) {
                return Some(mon);
            }
        }
    }
    None
}

fn spawn_sound_settings_detached() {
    let _ = Command::new("kanso-settings")
        .args(["--page", "sound"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn is_watched_config_file(name: &str) -> bool {
    matches!(
        name,
        "tokens.css"
            | "tokens-dark.css"
            | "tokens-light.css"
            | "typography.css"
            | "extruded.css"
            | "geometry.css"
            | "appearance.ini"
            | "theme-state"
            | "sound.ini"
            | "audio-routing.json"
            | "sfwbar.config"
            | "gtk.css"
            | "settings.ini"
    )
}

fn attach_config_monitors(state: &Rc<RefCell<DaemonState>>) -> Vec<FileMonitor> {
    let dirs = {
        let s = state.borrow();
        vec![
            s.paths.kanso_dir(),
            s.paths.sfwbar_dir(),
            s.paths.gtk3_dir(),
        ]
    };
    let mut monitors = Vec::new();
    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        let gfile = File::for_path(&dir);
        if let Ok(mon) = gfile.monitor_directory(FileMonitorFlags::WATCH_MOVES, Cancellable::NONE) {
            let state_weak = Rc::downgrade(state);
            mon.connect_changed(move |_, file, other, _| {
                let interesting = [Some(file), other].into_iter().flatten().any(|f| {
                    f.basename()
                        .and_then(|b| b.to_str().map(is_watched_config_file))
                        .unwrap_or(false)
                });
                if !interesting {
                    return;
                }
                if let Some(st_rc) = state_weak.upgrade() {
                    let mut st = st_rc.borrow_mut();
                    if let Some(id) = st.reload_timer.take() {
                        id.remove();
                    }
                    let weak_inner = Rc::downgrade(&st_rc);
                    st.reload_timer = Some(glib::timeout_add_local_once(
                        Duration::from_millis(120),
                        move || {
                            if let Some(rc) = weak_inner.upgrade() {
                                let mut s = rc.borrow_mut();
                                s.reload_timer = None;
                                s.reload_theme_and_anchor();
                            }
                        },
                    ));
                }
            });
            monitors.push(mon);
        }
    }
    monitors
}

fn build_daemon_state(paths: KansoVolumePaths, live: bool) -> Rc<RefCell<DaemonState>> {
    let hints = load_taskbar_hints(&paths);
    let anchor = resolve_anchor_geometry(&hints);
    let provider = create_provider(&paths, &anchor);
    let layer_supported = layer_shell::is_supported();
    let initial_over_amp = read_over_amplification(&paths);
    let initial_hide_parents = read_hide_split_parent_nodes(&paths);
    let initial_max_vol = max_volume_for(initial_over_amp);

    // Transparent full-desktop click-outside backdrop (exclusive_zone=0 keeps taskbar clickable)
    let backdrop = Window::new(WindowType::Toplevel);
    backdrop.set_title("kanso-volume-backdrop");
    backdrop.set_decorated(false);
    backdrop.set_resizable(false);
    backdrop.set_skip_taskbar_hint(true);
    backdrop.set_skip_pager_hint(true);
    backdrop.set_accept_focus(false);
    backdrop.set_app_paintable(true);
    backdrop.style_context().add_class("kanso-volume-backdrop");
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
        layer_shell::set_namespace(&backdrop, "kanso-volume-backdrop");
        layer_shell::set_layer(&backdrop, layer_shell::surface_layer_to_layer(anchor.layer));
        layer_shell::set_exclusive_zone(&backdrop, 0);
        layer_shell::set_keyboard_mode(&backdrop, KeyboardMode::None);
        layer_shell::set_anchor(&backdrop, Edge::Left, true);
        layer_shell::set_anchor(&backdrop, Edge::Right, true);
        layer_shell::set_anchor(&backdrop, Edge::Top, true);
        layer_shell::set_anchor(&backdrop, Edge::Bottom, true);
    }

    // Main volume popup window
    let window = Window::new(WindowType::Toplevel);
    ui::foundation::bind_window(&window);
    window.set_title("Kanso Volume");
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_app_paintable(true);
    window.set_size_request(POPUP_WIDTH_PX, -1);
    window.style_context().add_class("kanso-volume-window");
    apply_rgba_visual(&window);

    if layer_supported {
        layer_shell::init_for_window(&window);
        layer_shell::set_namespace(&window, "kanso-volume");
        layer_shell::apply_anchor_geometry(&window, &anchor);
        layer_shell::set_keyboard_mode(&window, KeyboardMode::None);
    }

    // Root Extruded Acrylic frame
    let frame = GtkBox::new(Orientation::Vertical, 0);
    frame.set_size_request(POPUP_WIDTH_PX, -1);
    frame.style_context().add_class("kanso-volume-frame");
    let extrude_anim = ExtrudeAnimator::attach(&window, &frame);
    apply_extruded_classes(
        frame.upcast_ref(),
        &window,
        ExtrudeSeam::from(anchor.edge),
        anchor.is_extruded(),
        !anchor.is_extruded(),
    );

    // Root overlay hosts the full popup content (apps list + divider + static bottom section)
    // so the audio output drawer can extrude directly from the output selector button
    // with exact matching X/width and zero layout shift.
    let root_overlay = Overlay::new();
    let content_box = GtkBox::new(Orientation::Vertical, 0);

    // 1. Top Section: Per-App Volumes (scrollable; scroll never moves sliders)
    let apps_header = Label::new(Some("Applications"));
    apps_header.set_halign(Align::Start);
    apps_header.set_xalign(0.0);
    apps_header.style_context().add_class("kanso-subtitle");
    apps_header
        .style_context()
        .add_class("kanso-volume-section-header");
    content_box.pack_start(&apps_header, false, false, 0);

    let scroll = volume_scroll("kanso-volume-scroll", APPS_MAX_HEIGHT_PX);

    let scroll_inner = GtkBox::new(Orientation::Vertical, 0);

    let empty_box = GtkBox::new(Orientation::Vertical, 4);
    empty_box.set_valign(Align::Center);
    empty_box
        .style_context()
        .add_class("kanso-volume-empty-box");
    let empty_label = Label::new(Some("Audio server unavailable"));
    empty_label.set_halign(Align::Center);
    empty_label.set_line_wrap(true);
    empty_label.set_justify(gtk::Justification::Center);
    empty_label.style_context().add_class("kanso-body");
    empty_label.style_context().add_class("ku-muted");
    empty_box.pack_start(&empty_label, false, false, 0);

    let apps_box = GtkBox::new(Orientation::Vertical, 8);
    apps_box.style_context().add_class("kanso-volume-apps-list");

    scroll_inner.pack_start(&empty_box, false, false, 0);
    scroll_inner.pack_start(&apps_box, false, false, 0);
    scroll.add(&scroll_inner);
    content_box.pack_start(&scroll, true, true, 0);

    // 2. Divider
    let divider = Separator::new(Orientation::Horizontal);
    divider.style_context().add_class("kanso-volume-divider");
    content_box.pack_start(&divider, false, false, 0);

    // 3. Bottom Section: Output Switcher + Mic Quick-Mute + Master Volume (pinned at bottom)
    let master_section = GtkBox::new(Orientation::Vertical, 6);
    master_section
        .style_context()
        .add_class("kanso-volume-master-section");

    let master_header = GtkBox::new(Orientation::Horizontal, 4);
    let output_slot = GtkBox::new(Orientation::Horizontal, 0);
    output_slot.set_hexpand(true);

    // Interactive Output Switcher button (shown only when >1 visible outputs exist)
    let output_btn = ui::action_button(Button::new(), ui::Action::Quiet);
    output_btn.set_relief(gtk::ReliefStyle::None);
    output_btn.set_focus_on_click(false);
    output_btn.set_hexpand(true);
    output_btn
        .style_context()
        .add_class("kanso-volume-output-btn");

    let output_btn_inner = GtkBox::new(Orientation::Horizontal, 8);
    let output_device_icon = ui::icon("audio-speakers-symbolic");
    output_device_icon.set_valign(Align::Center);
    output_device_icon.style_context().add_class("ku-muted");

    let master_device_label = Label::new(Some("Output Device"));
    master_device_label.set_halign(Align::Start);
    master_device_label.set_xalign(0.0);
    master_device_label.set_hexpand(true);
    master_device_label.set_ellipsize(EllipsizeMode::End);
    master_device_label
        .style_context()
        .add_class("kanso-body-lg");

    let output_chevron = ui::icon("pan-up-symbolic");
    output_chevron.set_valign(Align::Center);
    output_chevron.style_context().add_class("ku-muted");

    output_btn_inner.pack_start(&output_device_icon, false, false, 0);
    output_btn_inner.pack_start(&master_device_label, true, true, 0);
    output_btn_inner.pack_end(&output_chevron, false, false, 0);
    output_btn.add(&output_btn_inner);

    // Read-only device label (shown when <=1 visible output or audio server unavailable)
    let output_readonly = GtkBox::new(Orientation::Horizontal, 8);
    output_readonly.set_hexpand(true);
    output_readonly
        .style_context()
        .add_class("kanso-volume-output-readonly");
    let readonly_device_icon = ui::icon("audio-speakers-symbolic");
    readonly_device_icon.set_valign(Align::Center);
    readonly_device_icon.style_context().add_class("ku-muted");
    let readonly_device_label = Label::new(Some("Audio server unavailable"));
    readonly_device_label.set_halign(Align::Start);
    readonly_device_label.set_xalign(0.0);
    readonly_device_label.set_hexpand(true);
    readonly_device_label.set_ellipsize(EllipsizeMode::End);
    readonly_device_label
        .style_context()
        .add_class("kanso-body-lg");
    output_readonly.pack_start(&readonly_device_icon, false, false, 0);
    output_readonly.pack_start(&readonly_device_label, true, true, 0);

    output_slot.pack_start(&output_btn, true, true, 0);
    output_slot.pack_start(&output_readonly, true, true, 0);

    // Compact Mic Quick-Mute button beside Settings gear
    let (mic_mute_btn, mic_mute_icon) =
        ui::icon_button_with_image("microphone-sensitivity-high-symbolic", "Mute microphone");
    mic_mute_btn.set_focus_on_click(false);
    mic_mute_btn
        .style_context()
        .add_class("kanso-volume-mic-btn");

    let mixer_btn = ui::icon_button("preferences-system-symbolic", "Sound settings");
    mixer_btn.set_focus_on_click(false);

    master_header.pack_start(&output_slot, true, true, 0);
    master_header.pack_end(&mixer_btn, false, false, 0);
    master_header.pack_end(&mic_mute_btn, false, false, 0);

    let master_controls = GtkBox::new(Orientation::Horizontal, 8);
    let (master_mute_btn, master_mute_icon) =
        ui::icon_button_with_image("audio-volume-high-symbolic", "Mute output");
    master_mute_btn.set_focus_on_click(false);
    master_mute_btn.set_sensitive(false);
    master_mute_btn
        .style_context()
        .add_class("kanso-volume-mute-btn");

    let master_adj = Adjustment::new(0.0, 0.0, f64::from(initial_max_vol), 1.0, 5.0, 0.0);
    let master_scale = Scale::new(Orientation::Horizontal, Some(&master_adj));
    ui::style_range(&master_scale, "Output volume");
    master_scale.set_draw_value(false);
    master_scale.set_hexpand(true);
    master_scale.set_digits(0);
    master_scale.set_round_digits(0);
    master_scale.set_sensitive(false);
    master_scale.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);
    master_scale
        .style_context()
        .add_class("kanso-volume-slider");
    if initial_over_amp {
        master_scale.add_mark(100.0, PositionType::Bottom, None);
    }

    let master_pct_label = Label::new(Some("0%"));
    master_pct_label.set_halign(Align::End);
    master_pct_label.set_xalign(1.0);
    master_pct_label.set_width_chars(5);
    master_pct_label.set_valign(Align::Center);
    master_pct_label
        .style_context()
        .add_class("kanso-body-medium");
    master_pct_label.style_context().add_class("ku-muted");

    let master_scroll_area = EventBox::new();
    master_scroll_area.set_visible_window(false);
    master_scroll_area.set_above_child(false);
    master_scroll_area.set_hexpand(true);
    master_scroll_area.add_events(EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK);

    let master_slider_row = GtkBox::new(Orientation::Horizontal, 8);
    master_slider_row.pack_start(&master_scale, true, true, 0);
    master_slider_row.pack_end(&master_pct_label, false, false, 0);
    master_scroll_area.add(&master_slider_row);

    master_controls.pack_start(&master_mute_btn, false, false, 0);
    master_controls.pack_start(&master_scroll_area, true, true, 0);

    master_section.pack_start(&master_header, false, false, 0);
    master_section.pack_start(&master_controls, false, false, 0);
    content_box.pack_end(&master_section, false, false, 0);

    root_overlay.add(&content_box);

    // Transparent click-outside catcher while the output drawer is open
    let output_scrim = EventBox::new();
    output_scrim.set_visible_window(false);
    output_scrim.set_above_child(true);
    output_scrim.set_halign(Align::Fill);
    output_scrim.set_valign(Align::Fill);
    output_scrim.add_events(
        EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK | EventMask::SMOOTH_SCROLL_MASK,
    );
    root_overlay.add_overlay(&output_scrim);

    // Separate layer-shell surface for the opaque extruded audio output menu so it can
    // extrude directly from output_btn up to OUTPUTS_MAX_HEIGHT_PX even when the
    // playback sources section is short, without altering the main popup's layout or height.
    let output_window = Window::new(WindowType::Toplevel);
    output_window.set_title("Kanso Volume Outputs");
    output_window.set_decorated(false);
    output_window.set_resizable(false);
    output_window.set_skip_taskbar_hint(true);
    output_window.set_skip_pager_hint(true);
    output_window.set_accept_focus(false);
    output_window.set_app_paintable(true);
    output_window
        .style_context()
        .add_class("kanso-volume-output-window");
    output_window
        .style_context()
        .add_class("kanso-extruded-shell");
    apply_rgba_visual(&output_window);

    if layer_supported {
        layer_shell::init_for_window(&output_window);
        layer_shell::set_namespace(&output_window, "kanso-volume");
        layer_shell::set_layer(
            &output_window,
            layer_shell::surface_layer_to_layer(anchor.layer),
        );
        layer_shell::set_exclusive_zone(&output_window, 0);
        layer_shell::set_keyboard_mode(&output_window, KeyboardMode::None);
    }

    let output_surface = GtkBox::new(Orientation::Vertical, 0);
    output_surface.style_context().add_class("kanso-extruded");
    output_surface.style_context().add_class("seam-bottom");
    output_surface
        .style_context()
        .add_class("kanso-volume-output-drawer");

    let output_scroll = volume_scroll("kanso-volume-output-scroll", OUTPUTS_MAX_HEIGHT_PX);

    let output_list_box = GtkBox::new(Orientation::Vertical, 4);
    output_list_box
        .style_context()
        .add_class("kanso-volume-output-list");
    output_scroll.add(&output_list_box);
    output_surface.pack_start(&output_scroll, true, true, 0);
    output_window.add(&output_surface);
    output_surface.show_all();

    let output_extrude_anim = ExtrudeAnimator::attach(&output_window, &output_surface);

    frame.pack_start(&root_overlay, true, true, 0);

    window.add(&frame);
    frame.show_all();
    apps_box.set_no_show_all(true);
    empty_box.set_no_show_all(true);
    output_btn.set_no_show_all(true);
    output_readonly.set_no_show_all(true);
    output_chevron.set_no_show_all(true);
    mic_mute_btn.set_no_show_all(true);
    output_scrim.set_no_show_all(true);
    apps_box.hide();
    output_btn.hide();
    output_readonly.show();
    output_chevron.hide();
    mic_mute_btn.hide();
    output_scrim.hide();

    let master_dragging = Rc::new(Cell::new(false));
    let master_last_write = Rc::new(Cell::new(None));
    let master_programmatic = Rc::new(Cell::new(false));
    let master_muted_cell = Rc::new(Cell::new(false));
    let master_max_vol_cell = Rc::new(Cell::new(initial_max_vol));
    let master_scroll_accum = Rc::new(RefCell::new(VolumeScrollAccumulator::default()));

    let state = Rc::new(RefCell::new(DaemonState {
        paths: paths.clone(),
        taskbar_hints: hints,
        anchor,
        widget_hint: None,
        last_popup_size: (POPUP_WIDTH_PX, 160),
        last_published_state: None,
        provider,
        backdrop: backdrop.clone(),
        window: window.clone(),
        frame,
        extrude_anim,
        self_weak: Weak::new(),
        apps_scroll: scroll,
        scroll_inner,
        apps_box,
        empty_box,
        empty_label,
        apps_height_anim_id: None,
        output_btn: output_btn.clone(),
        output_device_icon,
        master_device_label,
        output_chevron,
        output_readonly,
        readonly_device_icon,
        readonly_device_label,
        output_scrim: output_scrim.clone(),
        output_window: output_window.clone(),
        output_surface,
        output_extrude_anim,
        output_list_box,
        output_expanded: false,
        output_opens_below: false,
        output_cursor: None,
        output_scroll,
        visible_outputs: Vec::new(),
        mic_mute_btn: mic_mute_btn.clone(),
        mic_mute_icon,
        mixer_btn: mixer_btn.clone(),
        master_mute_btn: master_mute_btn.clone(),
        master_mute_icon: master_mute_icon.clone(),
        #[cfg(test)]
        master_scroll_area: master_scroll_area.clone(),
        master_scale: master_scale.clone(),
        master_pct_label: master_pct_label.clone(),
        master_dragging: master_dragging.clone(),
        master_last_write: master_last_write.clone(),
        master_programmatic: master_programmatic.clone(),
        master_muted_cell: master_muted_cell.clone(),
        master_max_vol_cell: master_max_vol_cell.clone(),
        master_scroll_accum: master_scroll_accum.clone(),
        over_amplification: initial_over_amp,
        hide_split_parent_nodes: initial_hide_parents,
        app_rows: HashMap::new(),
        app_order: Vec::new(),
        snapshot: AudioSnapshot::default(),
        pulse: None,
        visible: false,
        last_output: None,
        last_backdrop_input_shape: None,
        reload_timer: None,
        _monitors: Vec::new(),
        #[cfg(test)]
        last_selected_output: None,
    }));

    state.borrow_mut().self_weak = Rc::downgrade(&state);

    if live {
        // Connect live PulseAudio / PipeWire-Pulse bridge on GLib main loop
        let pulse = {
            let state_weak = Rc::downgrade(&state);
            Rc::new(PulseClient::new(move |snap| {
                if let Some(rc) = state_weak.upgrade() {
                    rc.borrow_mut().apply_snapshot(snap);
                }
            }))
        };
        state.borrow_mut().pulse = Some(pulse);

        // Attach config/theme directory file monitors
        let monitors = attach_config_monitors(&state);
        state.borrow_mut()._monitors = monitors;
    }

    // Clicking the dimmed scrim behind the extruded output drawer collapses it
    {
        let state_ref = state.clone();
        output_scrim.connect_button_press_event(move |_, _| {
            state_ref.borrow_mut().set_output_expanded(false, false);
            glib::Propagation::Stop
        });
    }
    output_scrim.connect_scroll_event(|_, _| glib::Propagation::Stop);

    // Output switcher header click toggles extruded output drawer
    {
        let state_ref = state.clone();
        output_btn.connect_clicked(move |_| {
            let mut st = state_ref.borrow_mut();
            if st.snapshot.connected && st.visible_outputs.len() > 1 {
                let via_keyboard = st.window.gets_focus_visible()
                    || gtk::current_event().is_some_and(|e| {
                        matches!(
                            e.event_type(),
                            gtk::gdk::EventType::KeyPress | gtk::gdk::EventType::KeyRelease
                        )
                    });
                let next = !st.output_expanded;
                st.set_output_expanded(next, via_keyboard);
            }
        });
    }

    // Mic quick-mute button click
    {
        let state_ref = state.clone();
        mic_mute_btn.connect_clicked(move |_| {
            let mut st = state_ref.borrow_mut();
            let _ = st.handle_mic_mute(MicMuteAction::Toggle);
        });
    }

    // Master slider & mute wiring
    {
        let dragging = master_dragging.clone();
        let scroll_accum = master_scroll_accum.clone();
        master_scale.connect_button_press_event(move |_, _| {
            dragging.set(true);
            scroll_accum.borrow_mut().reset();
            glib::Propagation::Proceed
        });
    }
    // Stop GtkRange's default scroll-event handler (which maps wheel-up to lower values on
    // horizontal scales and double-steps Wayland emulated events) and let the wheel event
    // bubble into the single unified scroll area covering the slider through the percentage text.
    master_scale.connect_scroll_event(|w, _| {
        w.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Proceed
    });
    {
        let scale = master_scale.clone();
        let dragging = master_dragging.clone();
        let scroll_accum = master_scroll_accum.clone();
        let state_weak = Rc::downgrade(&state);
        master_scroll_area.connect_scroll_event(move |_, ev| {
            if !scale.is_sensitive() || dragging.get() {
                return glib::Propagation::Stop;
            }
            let (output_expanded, over_amp) = match state_weak.upgrade() {
                Some(rc) => {
                    let st = rc.borrow();
                    (st.output_expanded, st.over_amplification)
                }
                None => return glib::Propagation::Stop,
            };
            if output_expanded {
                return glib::Propagation::Stop;
            }

            let rtl = scale.direction() == gtk::TextDirection::Rtl || scale.is_inverted();
            let steps = {
                let mut acc = scroll_accum.borrow_mut();
                match ev.direction() {
                    ScrollDirection::Up => acc.push_discrete(1, is_emulated_scroll_event(ev)),
                    ScrollDirection::Down => acc.push_discrete(-1, is_emulated_scroll_event(ev)),
                    ScrollDirection::Right => {
                        let sign = if rtl { -1 } else { 1 };
                        acc.push_discrete(sign, is_emulated_scroll_event(ev))
                    }
                    ScrollDirection::Left => {
                        let sign = if rtl { 1 } else { -1 };
                        acc.push_discrete(sign, is_emulated_scroll_event(ev))
                    }
                    ScrollDirection::Smooth => {
                        let (dx, dy) = ev.delta();
                        acc.push_smooth(dx, dy, rtl, ev.is_scroll_stop_event())
                    }
                    _ => 0,
                }
            };

            if steps != 0 {
                let max_vol = max_volume_for(over_amp);
                let current = scale.value().round().clamp(0.0, f64::from(max_vol)) as u32;
                let next = apply_scroll_steps(current, steps, over_amp);
                if next != current {
                    scale.set_value(f64::from(next));
                }
            }
            glib::Propagation::Stop
        });
    }
    {
        let dragging = master_dragging.clone();
        let last_write = master_last_write.clone();
        master_scale.connect_button_release_event(move |_, _| {
            dragging.set(false);
            last_write.set(Some(Instant::now()));
            glib::Propagation::Proceed
        });
    }
    {
        let programmatic = master_programmatic.clone();
        let last_write = master_last_write.clone();
        let pct_label = master_pct_label.clone();
        let mute_icon = master_mute_icon.clone();
        let muted_cell = master_muted_cell.clone();
        let max_vol_cell = master_max_vol_cell.clone();
        let state_weak = Rc::downgrade(&state);
        master_scale.connect_value_changed(move |s| {
            let max_v = f64::from(max_vol_cell.get());
            let pct = s.value().round().clamp(0.0, max_v) as u32;
            pct_label.set_text(&format!("{pct}%"));
            if programmatic.get() {
                return;
            }
            last_write.set(Some(Instant::now()));
            mute_icon.set_from_icon_name(
                Some(volume_icon_name(pct, muted_cell.get())),
                IconSize::Button,
            );
            if let Some(pa) = state_weak
                .upgrade()
                .and_then(|rc| rc.borrow().pulse.clone())
            {
                pa.set_master_volume(pct);
            }
        });
    }
    {
        let muted_cell = master_muted_cell.clone();
        let last_write = master_last_write.clone();
        let state_weak = Rc::downgrade(&state);
        master_mute_btn.connect_clicked(move |_| {
            let next = !muted_cell.get();
            muted_cell.set(next);
            last_write.set(Some(Instant::now()));
            if let Some(pa) = state_weak
                .upgrade()
                .and_then(|rc| rc.borrow().pulse.clone())
            {
                pa.set_master_mute(next);
            }
        });
    }
    {
        let state_ref = state.clone();
        mixer_btn.connect_clicked(move |_| {
            state_ref.borrow_mut().hide();
            spawn_sound_settings_detached();
        });
    }

    // Backdrop click-outside dismissal + input-region cutout maintenance
    {
        let state_ref = state.clone();
        backdrop.connect_button_press_event(move |_, _| {
            state_ref.borrow_mut().hide();
            glib::Propagation::Stop
        });
    }
    {
        let state_ref = state.clone();
        backdrop.connect_size_allocate(move |_, _| {
            if let Ok(mut st) = state_ref.try_borrow_mut() {
                if st.visible {
                    st.update_backdrop_input_region(false);
                }
            }
        });
    }
    {
        let state_ref = state.clone();
        window.connect_size_allocate(move |_, alloc| {
            if let Ok(mut st) = state_ref.try_borrow_mut() {
                if st.visible {
                    let size = (alloc.width().max(POPUP_WIDTH_PX), alloc.height().max(1));
                    if size != st.last_popup_size {
                        st.apply_aligned_anchor(false);
                        st.publish_popup_state(true, Some(size));
                    }
                    st.update_backdrop_input_region(false);
                }
            }
        });
    }
    {
        let state_ref = state.clone();
        window.connect_key_press_event(move |_, ev| {
            use gtk::gdk::keys::constants as key;
            let mut st = state_ref.borrow_mut();
            if st.output_expanded {
                return st.handle_output_drawer_key(ev.keyval());
            }
            if ev.keyval() == key::Escape {
                st.hide();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    {
        let state_ref = state.clone();
        output_window.connect_key_press_event(move |_, ev| {
            let mut st = state_ref.borrow_mut();
            if st.output_expanded {
                return st.handle_output_drawer_key(ev.keyval());
            }
            glib::Propagation::Proceed
        });
    }

    state
}

pub fn run_daemon(paths: KansoVolumePaths, show_on_start: bool) -> Result<(), String> {
    let (_socket_guard, listener) = kanso_ipc::bind_nonblocking(&paths.socket_path())
        .map_err(|e| format!("bind IPC socket: {e}"))?;
    gtk::init().map_err(|e| format!("GTK3 initialization failed: {e}"))?;

    let state = build_daemon_state(paths, true);

    // Event-driven GLib FD watch on the Unix IPC socket (zero polling)
    let raw_fd = listener.as_raw_fd();
    let listener_holder = Rc::new(listener);
    {
        let state_ref = state.clone();
        let listener_ref = listener_holder.clone();
        glib::unix_fd_add_local(raw_fd, glib::IOCondition::IN, move |_, _| {
            loop {
                match listener_ref.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                        let mut line = String::new();
                        let read_ok = stream
                            .try_clone()
                            .ok()
                            .and_then(|s| BufReader::new(s).read_line(&mut line).ok())
                            .unwrap_or(0);
                        if read_ok == 0 {
                            continue;
                        }
                        let mut quit_after = false;
                        let resp = match serde_json::from_str::<IpcRequest>(line.trim()) {
                            Ok(IpcRequest::Toggle { output }) => {
                                let mut st = state_ref.borrow_mut();
                                st.toggle(output.as_deref());
                                st.status_response(false)
                            }
                            Ok(IpcRequest::Show {
                                output,
                                player,
                                track,
                            }) => {
                                let mut st = state_ref.borrow_mut();
                                st.show(output.as_deref());
                                if let Some(player) = player {
                                    st.focus_player(&player, track.as_deref());
                                }
                                st.status_response(false)
                            }
                            Ok(IpcRequest::Hide) => {
                                let mut st = state_ref.borrow_mut();
                                st.hide();
                                st.status_response(false)
                            }
                            Ok(IpcRequest::Reload) => {
                                let mut st = state_ref.borrow_mut();
                                st.reload_theme_and_anchor();
                                st.status_response(false)
                            }
                            Ok(IpcRequest::Status) => state_ref.borrow().status_response(false),
                            Ok(IpcRequest::List) => state_ref.borrow().status_response(true),
                            Ok(IpcRequest::SetOutput { target }) => {
                                state_ref.borrow_mut().handle_set_output(&target)
                            }
                            Ok(IpcRequest::MicMute { action }) => {
                                state_ref.borrow_mut().handle_mic_mute(action)
                            }
                            Ok(IpcRequest::Quit) => {
                                quit_after = true;
                                state_ref.borrow_mut().hide_immediately();
                                IpcResponse {
                                    ok: true,
                                    visible: false,
                                    master_volume: None,
                                    master_muted: None,
                                    app_count: None,
                                    outputs: None,
                                    default_mic: None,
                                    snapshot: None,
                                    message: Some("quitting".to_string()),
                                }
                            }
                            Err(err) => IpcResponse {
                                ok: false,
                                visible: state_ref.borrow().visible,
                                master_volume: None,
                                master_muted: None,
                                app_count: None,
                                outputs: None,
                                default_mic: None,
                                snapshot: None,
                                message: Some(format!("invalid IPC request: {err}")),
                            },
                        };
                        if let Ok(payload) = serde_json::to_string(&resp) {
                            let _ = writeln!(stream, "{payload}");
                            let _ = stream.flush();
                        }
                        if quit_after {
                            gtk::main_quit();
                            return glib::ControlFlow::Break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            glib::ControlFlow::Continue
        });
    }

    if show_on_start {
        let state_ref = state.clone();
        glib::idle_add_local_once(move || {
            state_ref.borrow_mut().show(None);
        });
    }

    gtk::main();

    // Clean shutdown
    state.borrow_mut().publish_popup_state(false, None);
    drop(listener_holder);
    state.borrow_mut().pulse = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gdk::{self, keys::constants as key, EventType, ModifierType};
    use gtk::glib::translate::{IntoGlib, ToGlibPtr};
    use kanso_volume_core::model::{DefaultMicState, MasterState};

    fn flush_events() {
        while gtk::events_pending() {
            gtk::main_iteration();
        }
    }

    fn run_on_gtk_thread<F: FnOnce() + Send + 'static>(f: F) {
        use std::sync::{mpsc, OnceLock};
        static TX: OnceLock<mpsc::Sender<Box<dyn FnOnce() + Send>>> = OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
            std::thread::Builder::new()
                .name("gtk-test-main".into())
                .spawn(move || {
                    gtk::init().unwrap();
                    for job in rx {
                        job();
                    }
                })
                .expect("spawn GTK test thread");
            tx
        });
        let (done_tx, done_rx) = mpsc::channel();
        tx.send(Box::new(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
            let _ = done_tx.send(res);
        }))
        .expect("send GTK test job");
        if let Err(payload) = done_rx.recv().expect("receive GTK test result") {
            std::panic::resume_unwind(payload);
        }
    }

    struct TestStateGuard(Rc<RefCell<DaemonState>>);

    impl TestStateGuard {
        fn new(paths: KansoVolumePaths) -> Self {
            Self(build_daemon_state(paths, false))
        }
    }

    impl Drop for TestStateGuard {
        fn drop(&mut self) {
            destroy_state(&self.0);
        }
    }

    fn destroy_state(state: &Rc<RefCell<DaemonState>>) {
        let (window, backdrop, output_window) = {
            let mut st = state.borrow_mut();
            st.hide_immediately();
            (
                st.window.clone(),
                st.backdrop.clone(),
                st.output_window.clone(),
            )
        };
        unsafe {
            output_window.destroy();
            window.destroy();
            backdrop.destroy();
        }
        flush_events();
    }

    fn make_output(index: u32, name: &str, desc: &str, is_default: bool) -> OutputDevice {
        OutputDevice {
            index,
            name: name.to_string(),
            description: desc.to_string(),
            icon_name: "audio-speakers-symbolic".to_string(),
            is_default,
            channels: 2,
            kanso_managed: false,
            kanso_parent_node: String::new(),
            kanso_parent_channels: String::new(),
        }
    }

    fn make_app(index: u32, name: &str, volume_percent: u32, muted: bool) -> AppStream {
        AppStream {
            index,
            name: name.to_string(),
            media_name: Some("Playing media".to_string()),
            icon_name: None,
            binary: None,
            volume_percent,
            muted,
            corked: false,
        }
    }

    fn send_key(window: &Window, keyval: gdk::keys::Key) {
        let target = window.window().expect("window must be realized");
        let keyboard = target.display().default_seat().and_then(|s| s.keyboard());
        let keymap = gdk::Keymap::for_display(&target.display());
        let mut event = gdk::Event::new(EventType::KeyPress);
        event.set_device(keyboard.as_ref());
        let k = event.downcast_mut::<gdk::EventKey>().unwrap().as_mut();
        k.window = target.to_glib_full();
        k.keyval = *keyval;
        if let Some(km) = keymap {
            if let Some(entry) = km.entries_for_keyval(*keyval).first() {
                k.hardware_keycode = entry.keycode() as u16;
            }
        }
        k.state = ModifierType::empty().bits();
        gtk::main_do_event(&mut event);
        flush_events();
    }

    #[test]
    fn resolve_output_drawer_placement_handles_bottom_and_top_edges() {
        let bottom_anchor = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Bottom,
            margin_px: 0,
            ..TaskbarHints::default()
        });
        let bottom = resolve_output_drawer_placement(&bottom_anchor, 220, 120, 36, 180, 1027);
        assert!(!bottom.opens_below);
        assert!(bottom.anchor_bottom && !bottom.anchor_top);
        assert_eq!(bottom.height, 180);
        assert_eq!(bottom.margin_bottom, 100);

        let top_anchor = resolve_anchor_geometry(&TaskbarHints {
            edge: TaskbarEdge::Top,
            margin_px: 0,
            ..TaskbarHints::default()
        });
        // Short popup near top edge: insufficient room above, opens downward below output_btn
        let top_below = resolve_output_drawer_placement(&top_anchor, 180, 80, 36, 180, 1027);
        assert!(top_below.opens_below);
        assert!(top_below.anchor_top && !top_below.anchor_bottom);
        assert_eq!(top_below.margin_top, 116);
        assert_eq!(top_below.height, 180);

        // Tall popup near top edge: ample space above fits the full drawer
        let top_above = resolve_output_drawer_placement(&top_anchor, 420, 320, 36, 120, 1027);
        assert!(!top_above.opens_below);
        assert!(top_above.anchor_top && !top_above.anchor_bottom);
        assert_eq!(top_above.margin_top, 200);
        assert_eq!(top_above.height, 120);

        assert!(is_watched_config_file("appearance.ini"));
        assert!(is_watched_config_file("geometry.css"));
    }

    #[test]
    fn mixer_rows_keep_state_and_resize_in_both_directions() {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            return;
        }
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let paths = KansoVolumePaths::new(None);
            let anchor = resolve_anchor_geometry(&TaskbarHints::default());
            let _provider = create_provider(&paths, &anchor);
            let scroll = volume_scroll("kanso-volume-scroll", APPS_MAX_HEIGHT_PX);
            let outputs = volume_scroll("kanso-volume-output-scroll", OUTPUTS_MAX_HEIGHT_PX);
            assert!(!scroll.can_focus());
            assert!(!outputs.can_focus());
            for (view, margin) in [(&scroll, 4), (&outputs, 0)] {
                assert!(!view.is_overlay_scrolling());
                assert!(view.style_context().has_class("ku-scroll"));
                let bar = view.vscrollbar().unwrap();
                assert!(bar.style_context().has_class("ku-scrollbar-drag"));
                for state in [
                    gtk::StateFlags::NORMAL,
                    gtk::StateFlags::PRELIGHT,
                    gtk::StateFlags::ACTIVE,
                ] {
                    bar.set_state_flags(state, true);
                    assert_eq!(bar.preferred_width().0, 14 + margin);
                }
            }
            for height in [60, 120, APPS_MAX_HEIGHT_PX, 100, 60] {
                set_apps_height(&scroll, height);
                assert_eq!(scroll.min_content_height(), height);
                assert_eq!(scroll.max_content_height(), height);
            }
            let mut app = AppStream {
                index: 1,
                name: "Music".into(),
                media_name: None,
                icon_name: None,
                binary: None,
                volume_percent: 36,
                muted: false,
                corked: false,
            };
            let row = build_app_row(&app, None);
            assert!(row.scale.style_context().has_class("ku-scale"));
            assert!(row.mute_btn.style_context().has_class("ku-icon"));
            assert!(row.mute_btn.style_context().has_class("ku-quiet"));
            assert!(!row.scale.style_context().has_class("ku-muted"));
            app.volume_percent = 62;
            app.muted = true;
            row.dragging.set(true);
            update_app_row(&row, &app);
            assert_eq!(row.scale.value(), 36.);
            assert!(row.mute_btn.style_context().has_class("muted"));
            assert!(row.mute_btn.style_context().has_class("ku-destructive"));
            assert!(row.scale.style_context().has_class("ku-muted"));
            row.dragging.set(false);
            update_app_row(&row, &app);
            assert_eq!(row.scale.value(), 62.);
            assert_eq!(row.pct_label.text(), "62%");
            assert!(row.last_user_write.get().is_none());
        });
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn output_drawer_keyboard_navigation_no_leakage_and_escape_enter() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;
            let outputs = vec![
                make_output(1, "sink.0", "Studio Monitors", true),
                make_output(2, "sink.1", "USB Headphones", false),
                make_output(3, "sink.2", "HDMI Display", false),
                make_output(4, "sink.3", "Bluetooth Speaker", false),
            ];
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Studio Monitors".into(),
                    volume_percent: 50,
                    muted: false,
                },
                outputs,
                default_mic: DefaultMicState::default(),
                apps: Vec::new(),
            });
            state.borrow_mut().show(None);
            flush_events();

            let (window, output_btn, master_scale) = {
                let st = state.borrow();
                (
                    st.window.clone(),
                    st.output_btn.clone(),
                    st.master_scale.clone(),
                )
            };

            // Opening via keyboard sets cursor on the active device and reveals focus cues.
            window.set_focus_visible(true);
            output_btn.grab_focus();
            output_btn.clicked();
            flush_events();

            {
                let st = state.borrow();
                assert!(st.output_expanded);
                assert_eq!(st.output_cursor, Some(0));
                assert!(st.window.gets_focus_visible());
                let rows = st.output_list_box.children();
                assert_eq!(rows.len(), 4);
                assert!(rows[0].style_context().has_class("ku-side-mark-active"));
                assert!(rows[0].style_context().has_class("ku-current"));
                assert!(!rows[1].style_context().has_class("ku-side-mark-active"));
                assert_eq!(
                    rows[0]
                        .accessible()
                        .and_then(|a| a.description())
                        .as_deref(),
                    Some("Active output device")
                );
                // Verify >=10px gutter inside viewport so the -7.5px side mark paints unclipped.
                if let Some((x, _)) = rows[0].translate_coordinates(&st.output_scroll, 0, 0) {
                    assert!(
                        x >= 10,
                        "expected >=10px leading gutter inside viewport, got {x}"
                    );
                }
            }

            // Focus master_scale behind the scrim and ensure navigation/volume keys never leak.
            master_scale.grab_focus();
            flush_events();
            for (k, expected_cursor) in [
                (key::Left, Some(0)),
                (key::Right, Some(0)),
                (key::KP_Left, Some(0)),
                (key::KP_Right, Some(0)),
                (key::Down, Some(1)),
                (key::KP_Down, Some(2)),
                (key::End, Some(3)),
                (key::KP_Home, Some(0)),
                (key::Page_Down, Some(3)),
                (key::KP_Page_Up, Some(0)),
                (key::KP_End, Some(3)),
                (key::Home, Some(0)),
                (key::KP_Page_Down, Some(3)),
                (key::Page_Up, Some(0)),
                (key::Down, Some(1)),
                (key::KP_Up, Some(0)),
                (key::Up, Some(0)),
            ] {
                send_key(&window, k);
                assert_eq!(
                    state.borrow().output_cursor,
                    expected_cursor,
                    "unexpected cursor after key {k:?}"
                );
                assert_eq!(
                    master_scale.value(),
                    50.0,
                    "key {k:?} leaked through output drawer to master_scale"
                );
            }

            // Escape closes the drawer without selecting or hiding the main popup.
            send_key(&window, key::Down);
            assert_eq!(state.borrow().output_cursor, Some(1));
            send_key(&window, key::Escape);
            assert!(!state.borrow().output_expanded);
            assert!(state.borrow().visible);
            assert_eq!(state.borrow().last_selected_output, None);

            // Reopen via keyboard, move to sink.2 and confirm with Return.
            window.set_focus_visible(true);
            output_btn.clicked();
            flush_events();
            send_key(&window, key::Down);
            send_key(&window, key::Down);
            send_key(&window, key::Return);
            assert!(!state.borrow().output_expanded);
            assert_eq!(
                state.borrow().last_selected_output.as_deref(),
                Some("sink.2")
            );

            // KP_Space confirms current cursor and KP_Tab closes without leaking to master_scale.
            window.set_focus_visible(true);
            output_btn.clicked();
            flush_events();
            master_scale.grab_focus();
            send_key(&window, key::Down);
            send_key(&window, key::KP_Space);
            assert!(!state.borrow().output_expanded);
            assert_eq!(
                state.borrow().last_selected_output.as_deref(),
                Some("sink.1")
            );
            assert_eq!(master_scale.value(), 50.0);

            window.set_focus_visible(true);
            output_btn.clicked();
            flush_events();
            master_scale.grab_focus();
            send_key(&window, key::KP_Tab);
            assert!(!state.borrow().output_expanded);
            assert_eq!(master_scale.value(), 50.0);

            // Top taskbar with short space above flips the drawer downward (.seam-top + .below).
            state.borrow_mut().set_output_expanded(true, false);
            flush_events();
            {
                let mut st = state.borrow_mut();
                st.anchor = resolve_anchor_geometry(&TaskbarHints {
                    edge: TaskbarEdge::Top,
                    margin_px: 0,
                    ..TaskbarHints::default()
                });
                let placement = resolve_output_drawer_placement(&st.anchor, 180, 80, 36, 180, 1027);
                st.apply_output_drawer_placement(12, 250, POPUP_WIDTH_PX, placement);
                assert!(st.output_opens_below);
                assert!(st.output_surface.style_context().has_class("seam-top"));
                assert!(!st.output_surface.style_context().has_class("seam-bottom"));
                assert!(st.output_btn.style_context().has_class("expanded"));
                assert!(st.output_btn.style_context().has_class("below"));
                assert_eq!(
                    st.output_chevron.icon_name().as_deref(),
                    Some("pan-up-symbolic")
                );
            }
        });
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn single_output_readonly_header_multi_output_button_and_focus_recovery() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;

            // Single output shows read-only GtkBox header and hides output_btn.
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Built-in Speakers".into(),
                    volume_percent: 40,
                    muted: false,
                },
                outputs: vec![make_output(1, "sink.0", "Built-in Speakers", true)],
                default_mic: DefaultMicState {
                    index: Some(10),
                    name: "mic.0".into(),
                    description: "Built-in Mic".into(),
                    muted: false,
                    available: true,
                },
                apps: Vec::new(),
            });
            state.borrow_mut().show(None);
            flush_events();
            {
                let st = state.borrow();
                assert!(!st.apps_scroll.can_focus());
                assert!(!st.window.gets_focus_visible());
                assert!(st.output_readonly.is_visible());
                assert!(!st.output_btn.is_visible());
                assert_eq!(st.readonly_device_label.text(), "Built-in Speakers");
            }

            // Multiple outputs switches to interactive output_btn with stable height when expanded.
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Built-in Speakers".into(),
                    volume_percent: 40,
                    muted: false,
                },
                outputs: vec![
                    make_output(1, "sink.0", "Built-in Speakers", true),
                    make_output(2, "sink.1", "USB Headphones", false),
                ],
                default_mic: DefaultMicState {
                    index: Some(10),
                    name: "mic.0".into(),
                    description: "Built-in Mic".into(),
                    muted: false,
                    available: true,
                },
                apps: Vec::new(),
            });
            flush_events();
            {
                let st = state.borrow();
                assert!(st.output_btn.is_visible());
                assert!(st.output_btn.is_sensitive());
                assert!(st.output_btn.can_focus());
                assert!(!st.output_readonly.is_visible());
                let collapsed_h = st.output_btn.preferred_height().1;
                set_css_class(&st.output_btn, "expanded", true);
                let expanded_h = st.output_btn.preferred_height().1;
                set_css_class(&st.output_btn, "expanded", false);
                assert_eq!(collapsed_h, expanded_h);
            }

            // Focus output_btn, then drop back to 1 output -> focus recovers to master_mute_btn.
            {
                let st = state.borrow();
                st.output_btn.grab_focus();
                st.window.set_focus_visible(true);
                assert!(st.output_btn.is_focus());
            }
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Built-in Speakers".into(),
                    volume_percent: 40,
                    muted: false,
                },
                outputs: vec![make_output(1, "sink.0", "Built-in Speakers", true)],
                default_mic: DefaultMicState {
                    index: Some(10),
                    name: "mic.0".into(),
                    description: "Built-in Mic".into(),
                    muted: false,
                    available: true,
                },
                apps: Vec::new(),
            });
            flush_events();
            {
                let st = state.borrow();
                assert!(!st.output_btn.is_visible());
                assert!(st.master_mute_btn.is_focus());
                assert!(st.window.gets_focus_visible());
            }

            // Focus mic_mute_btn, then remove mic -> focus recovers to mixer_btn.
            {
                let st = state.borrow();
                st.mic_mute_btn.grab_focus();
                st.window.set_focus_visible(true);
                assert!(st.mic_mute_btn.is_focus());
            }
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Built-in Speakers".into(),
                    volume_percent: 40,
                    muted: false,
                },
                outputs: vec![make_output(1, "sink.0", "Built-in Speakers", true)],
                default_mic: DefaultMicState::default(),
                apps: Vec::new(),
            });
            flush_events();
            {
                let st = state.borrow();
                assert!(!st.mic_mute_btn.is_visible());
                assert!(st.mixer_btn.is_focus());
                assert!(st.window.gets_focus_visible());
            }

            // Re-showing clears stale focus_visible state.
            state.borrow_mut().show(None);
            flush_events();
            assert!(!state.borrow().window.gets_focus_visible());
        });
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn mute_buttons_use_shared_actions_and_dynamic_tooltips_and_a11y() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;

            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Speakers".into(),
                    volume_percent: 60,
                    muted: false,
                },
                outputs: vec![make_output(1, "sink.0", "Speakers", true)],
                default_mic: DefaultMicState {
                    index: Some(10),
                    name: "mic.0".into(),
                    description: "USB Mic".into(),
                    muted: false,
                    available: true,
                },
                apps: vec![make_app(7, "Firefox", 75, false)],
            });
            {
                let st = state.borrow();
                assert!(st.master_mute_btn.style_context().has_class("ku-quiet"));
                assert!(!st
                    .master_mute_btn
                    .style_context()
                    .has_class("ku-destructive"));
                assert!(!st.master_scale.style_context().has_class("ku-muted"));
                assert_eq!(
                    st.master_mute_btn.tooltip_text().as_deref(),
                    Some("Mute output")
                );
                assert_eq!(
                    st.master_mute_btn
                        .accessible()
                        .and_then(|a| a.accessible_name())
                        .as_deref(),
                    Some("Mute output")
                );

                assert!(st.mic_mute_btn.style_context().has_class("ku-quiet"));
                assert_eq!(
                    st.mic_mute_btn.tooltip_text().as_deref(),
                    Some("Mute microphone")
                );
                assert_eq!(
                    st.mic_mute_btn
                        .accessible()
                        .and_then(|a| a.accessible_name())
                        .as_deref(),
                    Some("Mute microphone")
                );

                let row = st.app_rows.get(&7).expect("Firefox row");
                assert!(row.mute_btn.style_context().has_class("ku-quiet"));
                assert!(!row.scale.style_context().has_class("ku-muted"));
                assert_eq!(row.mute_btn.tooltip_text().as_deref(), Some("Mute Firefox"));
                assert_eq!(
                    row.mute_btn
                        .accessible()
                        .and_then(|a| a.accessible_name())
                        .as_deref(),
                    Some("Mute Firefox")
                );
            }

            // Mute all three -> Action::Destructive + ku-muted on scales + "Unmute ..." tooltips/a11y.
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Speakers".into(),
                    volume_percent: 60,
                    muted: true,
                },
                outputs: vec![make_output(1, "sink.0", "Speakers", true)],
                default_mic: DefaultMicState {
                    index: Some(10),
                    name: "mic.0".into(),
                    description: "USB Mic".into(),
                    muted: true,
                    available: true,
                },
                apps: vec![make_app(7, "Firefox", 75, true)],
            });
            {
                let st = state.borrow();
                assert!(st
                    .master_mute_btn
                    .style_context()
                    .has_class("ku-destructive"));
                assert!(!st.master_mute_btn.style_context().has_class("ku-quiet"));
                assert!(st.master_mute_btn.style_context().has_class("muted"));
                assert!(st.master_scale.style_context().has_class("ku-muted"));
                assert_eq!(
                    st.master_mute_btn.tooltip_text().as_deref(),
                    Some("Unmute output")
                );
                assert_eq!(
                    st.master_mute_btn
                        .accessible()
                        .and_then(|a| a.accessible_name())
                        .as_deref(),
                    Some("Unmute output")
                );

                assert!(st.mic_mute_btn.style_context().has_class("ku-destructive"));
                assert!(!st.mic_mute_btn.style_context().has_class("ku-quiet"));
                assert_eq!(
                    st.mic_mute_btn.tooltip_text().as_deref(),
                    Some("Unmute microphone")
                );
                assert_eq!(
                    st.mic_mute_btn
                        .accessible()
                        .and_then(|a| a.accessible_name())
                        .as_deref(),
                    Some("Unmute microphone")
                );

                let row = st.app_rows.get(&7).expect("Firefox row");
                assert!(row.mute_btn.style_context().has_class("ku-destructive"));
                assert!(!row.mute_btn.style_context().has_class("ku-quiet"));
                assert!(row.scale.style_context().has_class("ku-muted"));
                assert_eq!(
                    row.mute_btn.tooltip_text().as_deref(),
                    Some("Unmute Firefox")
                );
                assert_eq!(
                    row.mute_btn
                        .accessible()
                        .and_then(|a| a.accessible_name())
                        .as_deref(),
                    Some("Unmute Firefox")
                );
            }
        });
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn per_app_slider_wheel_scroll_leaves_volume_unchanged() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Speakers".into(),
                    volume_percent: 55,
                    muted: false,
                },
                outputs: vec![make_output(1, "sink.0", "Speakers", true)],
                default_mic: DefaultMicState::default(),
                apps: vec![make_app(11, "Spotify", 45, false)],
            });
            state.borrow_mut().show(None);
            flush_events();

            let (scale, pct_label, win) = {
                let st = state.borrow();
                let row = st.app_rows.get(&11).expect("Spotify row");
                (row.scale.clone(), row.pct_label.clone(), st.window.clone())
            };
            let target = scale
                .window()
                .or_else(|| win.window())
                .expect("realized window");
            let pointer = target.display().default_seat().and_then(|s| s.pointer());
            for dir in [
                ScrollDirection::Up,
                ScrollDirection::Down,
                ScrollDirection::Smooth,
            ] {
                let mut event = gdk::Event::new(EventType::Scroll);
                event.set_device(pointer.as_ref());
                let s = event.downcast_mut::<gdk::EventScroll>().unwrap().as_mut();
                s.window = target.to_glib_full();
                s.direction = dir.into_glib();
                s.delta_y = -1.0;
                scale.event(&event);
                flush_events();
                assert_eq!(
                    scale.value(),
                    45.0,
                    "wheel {dir:?} must not alter app scale"
                );
                assert_eq!(pct_label.text(), "45%");
            }
            state.borrow().focus_player("spotify", None);
            flush_events();
            assert!(scale.is_focus());
            assert!(win.gets_focus_visible());
            assert_eq!(scale.value(), 45.0);
            assert_eq!(state.borrow().master_scale.value(), 55.0);
        });
    }

    fn send_scroll(
        widget: &impl IsA<gtk::Widget>,
        win: &Window,
        dir: ScrollDirection,
        dx: f64,
        dy: f64,
        is_stop: bool,
    ) {
        let target = widget
            .window()
            .or_else(|| win.window())
            .expect("realized window");
        let pointer = target.display().default_seat().and_then(|s| s.pointer());
        let mut event = gdk::Event::new(EventType::Scroll);
        event.set_device(pointer.as_ref());
        let s = event.downcast_mut::<gdk::EventScroll>().unwrap().as_mut();
        s.window = target.to_glib_full();
        s.direction = dir.into_glib();
        s.delta_x = dx;
        s.delta_y = dy;
        s.is_stop = u32::from(is_stop);
        gtk::propagate_event(widget, &mut event);
        flush_events();
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn master_slider_wheel_scroll_adjusts_volume_and_respects_guards() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;
            state.borrow_mut().apply_over_amplification(false);
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Speakers".into(),
                    volume_percent: 65,
                    muted: false,
                },
                outputs: vec![
                    make_output(1, "sink.0", "Speakers", true),
                    make_output(2, "sink.1", "Headphones", false),
                ],
                default_mic: DefaultMicState::default(),
                apps: Vec::new(),
            });
            state.borrow_mut().show(None);
            flush_events();

            let (scroll_area, scale, pct_label, mute_btn, mute_icon, win, last_write, dragging) = {
                let st = state.borrow();
                (
                    st.master_scroll_area.clone(),
                    st.master_scale.clone(),
                    st.master_pct_label.clone(),
                    st.master_mute_btn.clone(),
                    st.master_mute_icon.clone(),
                    st.window.clone(),
                    st.master_last_write.clone(),
                    st.master_dragging.clone(),
                )
            };
            assert_eq!(scale.value(), 65.0);
            assert_eq!(pct_label.text(), "65%");
            assert_eq!(
                mute_icon.icon_name().as_deref(),
                Some("audio-volume-medium-symbolic")
            );
            assert!(last_write.get().is_none());

            // A single continuous EventBox wraps both the slider and the percentage readout
            // (including the gap and vertical band around the percentage text), leaving the
            // mute button outside.
            assert!(!scroll_area.is_above_child());
            assert!(!scroll_area.is_visible_window());
            let area_alloc = scroll_area.allocation();
            let scale_alloc = scale.allocation();
            let pct_alloc = pct_label.allocation();
            assert!(
                area_alloc.x() <= scale_alloc.x()
                    && area_alloc.x() + area_alloc.width() >= pct_alloc.x() + pct_alloc.width(),
                "unified scroll area {area_alloc:?} must continuously span slider {scale_alloc:?} through percent {pct_alloc:?}"
            );
            assert!(
                area_alloc.y() <= pct_alloc.y()
                    && area_alloc.y() + area_alloc.height() >= pct_alloc.y() + pct_alloc.height(),
                "unified scroll area {area_alloc:?} must cover full height around percent {pct_alloc:?}"
            );

            // Discrete Up / Down step by ±5%, update label/icon/echo-guard, and keep keyboard focus hidden.
            send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            assert_eq!(scale.value(), 70.0);
            assert_eq!(pct_label.text(), "70%");
            assert_eq!(
                mute_icon.icon_name().as_deref(),
                Some("audio-volume-high-symbolic")
            );
            assert!(last_write.get().is_some());
            assert!(!win.gets_focus_visible());

            // Scrolling over the percentage readout or the extended scroll area adjusts the same slider.
            send_scroll(&pct_label, &win, ScrollDirection::Down, 0.0, 0.0, false);
            assert_eq!(scale.value(), 65.0);
            assert_eq!(pct_label.text(), "65%");

            send_scroll(
                &scroll_area,
                &win,
                ScrollDirection::Smooth,
                0.0,
                -1.5,
                false,
            );
            assert_eq!(scale.value(), 70.0);
            assert_eq!(pct_label.text(), "70%");

            send_scroll(&pct_label, &win, ScrollDirection::Smooth, 0.0, 1.5, false);
            assert_eq!(scale.value(), 65.0);
            assert_eq!(pct_label.text(), "65%");

            // Scrolling over the mute button stays outside the slider scroll region.
            send_scroll(&mute_btn, &win, ScrollDirection::Up, 0.0, 0.0, false);
            assert_eq!(scale.value(), 65.0);

            // Horizontal Left / Right follows slider direction in LTR and mirrors in RTL.
            scale.set_direction(gtk::TextDirection::Ltr);
            send_scroll(&scale, &win, ScrollDirection::Right, 0.0, 0.0, false);
            assert_eq!(scale.value(), 70.0);
            send_scroll(&scale, &win, ScrollDirection::Left, 0.0, 0.0, false);
            assert_eq!(scale.value(), 65.0);

            scale.set_direction(gtk::TextDirection::Rtl);
            send_scroll(&scale, &win, ScrollDirection::Left, 0.0, 0.0, false);
            assert_eq!(scale.value(), 70.0);
            send_scroll(&scale, &win, ScrollDirection::Right, 0.0, 0.0, false);
            assert_eq!(scale.value(), 65.0);
            scale.set_direction(gtk::TextDirection::Ltr);

            // Wayland smooth wheel detents (±1.5) step by exactly ±5% without cumulative drift.
            for expected in [70.0, 75.0, 80.0] {
                send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -1.5, false);
                assert_eq!(scale.value(), expected);
            }
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, 1.5, false);
            assert_eq!(scale.value(), 75.0);

            // Fractional smooth deltas accumulate across events and clear on scroll stop.
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -0.4, false);
            assert_eq!(scale.value(), 75.0);
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -0.4, false);
            assert_eq!(scale.value(), 75.0);
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -0.4, false);
            assert_eq!(scale.value(), 80.0);
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, 0.0, true);
            // Residual 0.2 was cleared by scroll stop, so -0.85 stays below 1.0.
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -0.85, false);
            assert_eq!(scale.value(), 80.0);
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, 0.0, true);

            // Clamps at 100% when over-amplification is disabled, and allows up to 150% when enabled.
            for _ in 0..6 {
                send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            }
            assert_eq!(scale.value(), 100.0);
            assert_eq!(pct_label.text(), "100%");

            {
                let mut st = state.borrow_mut();
                st.snapshot.master.volume_percent = 100;
                st.apply_over_amplification(true);
            }
            send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            assert_eq!(scale.value(), 105.0);
            assert_eq!(pct_label.text(), "105%");
            for _ in 0..12 {
                send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            }
            assert_eq!(scale.value(), 150.0);
            assert_eq!(pct_label.text(), "150%");

            // Clamps cleanly at 0% and updates icon to muted-symbolic.
            state.borrow_mut().apply_over_amplification(false);
            scale.set_value(5.0);
            flush_events();
            send_scroll(&scale, &win, ScrollDirection::Down, 0.0, 0.0, false);
            assert_eq!(scale.value(), 0.0);
            assert_eq!(pct_label.text(), "0%");
            assert_eq!(
                mute_icon.icon_name().as_deref(),
                Some("audio-volume-muted-symbolic")
            );
            send_scroll(&scale, &win, ScrollDirection::Down, 0.0, 0.0, false);
            assert_eq!(scale.value(), 0.0);

            // Scrolling is ignored while the output drawer is open or during an active drag.
            scale.set_value(50.0);
            flush_events();
            state.borrow_mut().set_output_expanded(true, false);
            flush_events();
            send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -1.5, false);
            send_scroll(&pct_label, &win, ScrollDirection::Up, 0.0, 0.0, false);
            assert_eq!(scale.value(), 50.0);
            state.borrow_mut().set_output_expanded(false, false);
            flush_events();

            dragging.set(true);
            send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            assert_eq!(scale.value(), 50.0);
            dragging.set(false);

            // Disconnected audio server leaves displayed volume untouched on scroll.
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: false,
                ..AudioSnapshot::default()
            });
            flush_events();
            assert!(!scale.is_sensitive());
            send_scroll(&scale, &win, ScrollDirection::Up, 0.0, 0.0, false);
            send_scroll(&scale, &win, ScrollDirection::Smooth, 0.0, -1.5, false);
            send_scroll(&pct_label, &win, ScrollDirection::Up, 0.0, 0.0, false);
            assert_eq!(scale.value(), 50.0);
            assert_eq!(pct_label.text(), "50%");
        });
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn disconnected_audio_server_disables_master_controls_without_discarding_values() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Studio 26c".into(),
                    volume_percent: 68,
                    muted: false,
                },
                outputs: vec![
                    make_output(1, "sink.0", "Studio 26c", true),
                    make_output(2, "sink.1", "Headphones", false),
                ],
                default_mic: DefaultMicState::default(),
                apps: vec![make_app(1, "Firefox", 70, false)],
            });
            state.borrow_mut().show(None);
            flush_events();

            {
                let st = state.borrow();
                assert!(st.master_scale.is_sensitive());
                assert!(st.master_mute_btn.is_sensitive());
                assert_eq!(st.master_scale.value(), 68.0);
                assert_eq!(st.master_pct_label.text(), "68%");
                st.master_scale.grab_focus();
                assert!(st.master_scale.is_focus());
            }

            // Disconnecting disables master controls, keeps displayed values, updates empty state, and recovers focus.
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: false,
                ..AudioSnapshot::default()
            });
            flush_events();
            {
                let st = state.borrow();
                assert!(!st.master_scale.is_sensitive());
                assert!(!st.master_mute_btn.is_sensitive());
                assert_eq!(st.master_scale.value(), 68.0);
                assert_eq!(st.master_pct_label.text(), "68%");
                assert_eq!(st.empty_label.text(), "Audio server unavailable");
                assert_eq!(st.readonly_device_label.text(), "Audio server unavailable");
                assert!(!st.output_btn.is_visible());
                assert!(st.output_readonly.is_visible());
                assert!(st.mixer_btn.is_focus());
            }

            // Reconnecting with no active streams restores interactivity and standard empty copy.
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Studio 26c".into(),
                    volume_percent: 72,
                    muted: false,
                },
                outputs: vec![make_output(1, "sink.0", "Studio 26c", true)],
                default_mic: DefaultMicState::default(),
                apps: Vec::new(),
            });
            flush_events();
            {
                let st = state.borrow();
                assert!(st.master_scale.is_sensitive());
                assert!(st.master_mute_btn.is_sensitive());
                assert_eq!(st.master_scale.value(), 72.0);
                assert_eq!(st.master_pct_label.text(), "72%");
                assert_eq!(st.empty_label.text(), "No applications playing audio");
            }
        });
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn reduced_motion_snaps_extrude_and_apps_height_immediately() {
        kanso_ui::foundation::assert_isolated_session();
        run_on_gtk_thread(|| {
            struct AnimGuard {
                settings: gtk::Settings,
                prev: bool,
            }
            impl Drop for AnimGuard {
                fn drop(&mut self) {
                    self.settings.set_gtk_enable_animations(self.prev);
                }
            }
            let settings = gtk::Settings::default().expect("GTK settings");
            let _anim_guard = AnimGuard {
                prev: settings.is_gtk_enable_animations(),
                settings: settings.clone(),
            };
            settings.set_gtk_enable_animations(false);

            let guard = TestStateGuard::new(KansoVolumePaths::new(None));
            let state = &guard.0;
            state.borrow_mut().apply_snapshot(AudioSnapshot {
                connected: true,
                master: MasterState {
                    sink_index: Some(1),
                    sink_name: "sink.0".into(),
                    description: "Speakers".into(),
                    volume_percent: 50,
                    muted: false,
                },
                outputs: vec![
                    make_output(1, "sink.0", "Speakers", true),
                    make_output(2, "sink.1", "Headphones", false),
                ],
                default_mic: DefaultMicState::default(),
                apps: vec![
                    make_app(1, "Firefox", 80, false),
                    make_app(2, "Spotify", 60, false),
                ],
            });
            state.borrow_mut().show(None);
            flush_events();

            // ExtrudeAnimator::open and close snap immediately without timers or tick callbacks.
            {
                let st = state.borrow();
                assert_eq!(st.extrude_anim.progress(), 1.0);
                assert!(!st.extrude_anim.is_animating());

                let closed_cb = Rc::new(Cell::new(None::<bool>));
                let closed_cb_ref = closed_cb.clone();
                st.extrude_anim.close(ExtrudeSeam::Bottom, move |opened| {
                    closed_cb_ref.set(Some(opened));
                });
                assert_eq!(st.extrude_anim.progress(), 0.0);
                assert!(!st.extrude_anim.is_animating());
                assert_eq!(closed_cb.get(), Some(false));

                st.extrude_anim.open(ExtrudeSeam::Bottom);
                assert_eq!(st.extrude_anim.progress(), 1.0);
                assert!(!st.extrude_anim.is_animating());
            }

            // animate_apps_scroll_height snaps immediately with no tick callback.
            {
                let mut st = state.borrow_mut();
                st.animate_apps_scroll_height(40);
                assert!(st.apps_height_anim_id.is_none());
                assert_eq!(st.apps_scroll.min_content_height(), -1);
                assert_eq!(st.apps_scroll.max_content_height(), APPS_MAX_HEIGHT_PX);
            }

            // Output drawer open/close and main hide complete synchronously without panicking.
            state.borrow_mut().set_output_expanded(true, false);
            flush_events();
            assert!(state.borrow().output_expanded);
            assert_eq!(state.borrow().output_extrude_anim.progress(), 1.0);
            assert!(!state.borrow().output_extrude_anim.is_animating());

            state.borrow_mut().set_output_expanded(false, false);
            assert!(!state.borrow().output_expanded);
            assert!(!state.borrow().output_window.is_visible());

            state.borrow_mut().hide();
            assert!(!state.borrow().visible);
            assert!(!state.borrow().window.is_visible());
        });
    }
}

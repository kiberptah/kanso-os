use crate::extrude::{apply_extruded_classes, ExtrudeAnimator, ExtrudeSeam};
use crate::layer_shell::{self, Edge, KeyboardMode};
use crate::pulse::PulseClient;
use crate::style::{create_provider, reload_provider};
use gtk::cairo::{Operator, RectangleInt, Region};
use gtk::gdk::{Display, EventMask, Monitor};
use gtk::gio::{Cancellable, File, FileMonitor, FileMonitorFlags};
use gtk::glib;
use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{
    Adjustment, Align, Box as GtkBox, Button, CssProvider, EventBox, IconSize, IconTheme, Image,
    Label, Orientation, Overlay, PolicyType, PositionType, Scale, ScrolledWindow, Separator,
    Window, WindowType,
};
use kanso_ui as ui;
use kanso_volume_core::ipc::{IpcRequest, IpcResponse, MicMuteAction};
use kanso_volume_core::model::{
    max_volume_for, mic_icon_name, resolve_output_icon_name, resolve_output_target,
    visible_output_devices, volume_icon_name, AppStream, AudioSnapshot, OutputDevice,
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
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

const POPUP_WIDTH_PX: i32 = 356;
const APPS_MAX_HEIGHT_PX: i32 = 260;
const OUTPUTS_MAX_HEIGHT_PX: i32 = 504;
const RESIZE_ANIM_DURATION_MS: u32 = 180;
const ECHO_GUARD_DURATION: Duration = Duration::from_millis(160);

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
    provider: CssProvider,
    backdrop: Window,
    window: Window,
    frame: GtkBox,
    extrude_anim: Rc<ExtrudeAnimator>,
    self_weak: Weak<RefCell<DaemonState>>,
    apps_scroll: ScrolledWindow,
    scroll_inner: GtkBox,
    apps_box: GtkBox,
    empty_box: GtkBox,
    apps_height_anim_id: Option<gtk::TickCallbackId>,
    output_btn: Button,
    output_device_icon: Image,
    master_device_label: Label,
    output_chevron: Image,
    output_scrim: EventBox,
    output_window: Window,
    output_surface: GtkBox,
    output_extrude_anim: Rc<ExtrudeAnimator>,
    output_list_box: GtkBox,
    output_expanded: bool,
    output_cursor: Option<usize>,
    output_scroll: ScrolledWindow,
    visible_outputs: Vec<OutputDevice>,
    mic_mute_btn: Button,
    mic_mute_icon: Image,
    master_mute_btn: Button,
    master_mute_icon: Image,
    master_scale: Scale,
    master_pct_label: Label,
    master_dragging: Rc<Cell<bool>>,
    master_last_write: Rc<Cell<Option<Instant>>>,
    master_programmatic: Rc<Cell<bool>>,
    master_muted_cell: Rc<Cell<bool>>,
    master_max_vol_cell: Rc<Cell<u32>>,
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
            set_css_class(&self.master_scale, "over-amp", enabled);
            let clamped = self.snapshot.master.volume_percent.min(max_vol);
            self.master_scale.set_value(f64::from(clamped));
            self.master_programmatic.set(false);
            self.master_pct_label.set_text(&format!("{clamped}%"));
        }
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

    fn reposition_output_window(&mut self) -> Option<(i32, i32)> {
        let (btn_x, btn_y) = self.output_btn.translate_coordinates(&self.window, 0, 0)?;
        let btn_w = self.output_btn.allocated_width().max(1);
        let win_w = self.window.allocated_width().max(POPUP_WIDTH_PX);
        let win_h = self.window.allocated_height().max(1);

        self.output_surface.set_size_request(btn_w, -1);
        let (_, nat_h) = self.output_surface.preferred_height_for_width(btn_w);

        let backdrop_h = self.backdrop.allocated_height();
        let (drawer_h, anchor_top, anchor_bottom, margin_top, margin_bottom) =
            if self.anchor.anchor_bottom {
                let bottom_offset = (self.anchor.margin_bottom + (win_h - btn_y)).max(0);
                let screen_avail = if backdrop_h > 0 {
                    (backdrop_h - bottom_offset - 8).max(60)
                } else {
                    OUTPUTS_MAX_HEIGHT_PX + 24
                };
                let h = nat_h.clamp(1, screen_avail);
                (h, false, true, 0, bottom_offset)
            } else {
                let top_offset = (self.anchor.margin_top + btn_y).max(0);
                let screen_avail = (top_offset - 8).max(60);
                let h = nat_h.clamp(1, screen_avail);
                let m_top = (top_offset - h).max(0);
                (h, true, false, m_top, 0)
            };

        self.output_window.set_size_request(btn_w, drawer_h);
        self.output_window.resize(btn_w, drawer_h);

        if layer_shell::is_supported() {
            layer_shell::set_layer(
                &self.output_window,
                layer_shell::surface_layer_to_layer(self.anchor.layer),
            );
            layer_shell::set_anchor(&self.output_window, Edge::Top, anchor_top);
            layer_shell::set_anchor(&self.output_window, Edge::Bottom, anchor_bottom);
            layer_shell::set_margin(&self.output_window, Edge::Top, margin_top);
            layer_shell::set_margin(&self.output_window, Edge::Bottom, margin_bottom);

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

        Some((btn_w, drawer_h))
    }

    fn collapse_output_immediately(&mut self) {
        self.output_expanded = false;
        self.output_extrude_anim.cancel();
        self.output_window.hide();
        self.output_scrim.hide();
        self.output_chevron
            .set_from_icon_name(Some("pan-up-symbolic"), IconSize::Menu);
        set_css_class(&self.output_btn, "expanded", false);
    }

    fn set_output_expanded(&mut self, expanded: bool) {
        let can_expand = self.visible_outputs.len() > 1;
        let next = expanded && can_expand;
        let was_closing = self.output_extrude_anim.is_closing();
        let was_visible = self.output_window.is_visible();
        self.output_expanded = next;
        if next {
            self.output_cursor = None;
            for row in self.output_list_box.children() {
                row.style_context().remove_class("output-cursor");
            }
        }
        self.output_chevron.set_from_icon_name(
            Some(if next {
                "pan-down-symbolic"
            } else {
                "pan-up-symbolic"
            }),
            IconSize::Menu,
        );

        if next {
            set_css_class(&self.output_btn, "expanded", true);
            self.output_scrim.show();
            self.reposition_output_window();
            if !was_visible || was_closing {
                self.output_extrude_anim.open(ExtrudeSeam::Bottom);
            }
            self.output_window.show();
        } else if self.output_window.is_visible() && self.output_window.is_mapped() && self.visible
        {
            let weak = self.self_weak.clone();
            self.output_extrude_anim
                .close(ExtrudeSeam::Bottom, move |opened| {
                    if !opened {
                        if let Some(rc) = weak.upgrade() {
                            let st = rc.borrow();
                            if !st.output_expanded {
                                st.output_window.hide();
                                st.output_scrim.hide();
                                set_css_class(&st.output_btn, "expanded", false);
                            }
                        }
                    }
                });
        } else {
            self.output_extrude_anim.cancel();
            self.output_window.hide();
            self.output_scrim.hide();
            set_css_class(&self.output_btn, "expanded", false);
        }
    }

    // The drawer is a non-focusable layer surface. Keep keyboard focus in
    // the main popup and browse outputs without changing the active sink.
    fn browse_outputs(&mut self, down: bool) {
        let rows = self.output_list_box.children();
        if rows.is_empty() {
            return;
        }
        let current = self
            .output_cursor
            .or_else(|| self.visible_outputs.iter().position(|dev| dev.is_default));
        let next = match (current, down) {
            (Some(i), true) => (i + 1).min(rows.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
            (None, true) => 0,
            (None, false) => rows.len() - 1,
        };
        self.output_cursor = Some(next);
        for (i, row) in rows.iter().enumerate() {
            set_css_class(row, "output-cursor", i == next);
        }
        let rect = rows[next].allocation();
        self.output_scroll
            .vadjustment()
            .clamp_page(f64::from(rect.y()), f64::from(rect.y() + rect.height()));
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
        self.output_btn.set_tooltip_text(Some(desc));
        if let Some(a) = self.output_btn.accessible() {
            a.set_name(&format!("Output device, {desc}"));
        }

        let active_icon = snap
            .outputs
            .iter()
            .find(|o| o.is_default)
            .map(|o| o.icon_name.as_str())
            .unwrap_or_else(|| {
                resolve_output_icon_name(None, None, &master.sink_name, &master.description)
            });
        self.output_device_icon
            .set_from_icon_name(Some(active_icon), IconSize::Menu);

        self.master_muted_cell.set(master.muted);
        let icon = volume_icon_name(master.volume_percent, master.muted);
        self.master_mute_icon
            .set_from_icon_name(Some(icon), IconSize::Menu);
        set_css_class(&self.master_mute_btn, "muted", master.muted);
        set_css_class(&self.master_scale, "muted", master.muted);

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
        let visible = visible_output_devices(&snap.outputs, self.hide_split_parent_nodes);
        if self.visible_outputs == visible {
            return;
        }
        let expandable = visible.len() > 1;
        self.output_btn.set_can_focus(expandable);
        self.output_btn.set_sensitive(expandable);
        if expandable {
            self.output_chevron.show();
        } else {
            self.output_chevron.hide();
            if self.output_expanded {
                self.set_output_expanded(false);
            }
        }

        self.output_cursor = None;
        self.visible_outputs = visible;

        for child in self.output_list_box.children() {
            self.output_list_box.remove(&child);
        }

        let pulse = self.pulse.clone();
        let state_weak = self.self_weak.clone();
        for dev in &self.visible_outputs {
            let row_btn = ui::styled(Button::new(), "ku-choice kanso-volume-output-row");
            row_btn.set_relief(gtk::ReliefStyle::None);
            row_btn.set_focus_on_click(false);
            row_btn.set_tooltip_text(Some(&dev.description));
            if let Some(a) = row_btn.accessible() {
                a.set_name(&dev.description);
            }
            if dev.is_default {
                row_btn.style_context().add_class("ku-current");
            }

            let row_box = GtkBox::new(Orientation::Horizontal, 8);
            let dev_icon = Image::from_icon_name(Some(&dev.icon_name), IconSize::Menu);
            dev_icon.set_pixel_size(15);
            dev_icon.set_valign(Align::Center);

            let name_label = Label::new(Some(&dev.description));
            name_label.set_halign(Align::Start);
            name_label.set_xalign(0.0);
            name_label.set_hexpand(true);
            name_label.set_ellipsize(EllipsizeMode::End);
            name_label.style_context().add_class("kanso-body");

            row_box.pack_start(&dev_icon, false, false, 0);
            row_box.pack_start(&name_label, true, true, 0);

            if dev.is_default {
                let check = Image::from_icon_name(Some("object-select-symbolic"), IconSize::Menu);
                check.set_pixel_size(14);
                check.set_valign(Align::Center);
                row_box.pack_end(&check, false, false, 0);
            }

            row_btn.add(&row_box);

            let sink_name = dev.name.clone();
            let pa = pulse.clone();
            let weak = state_weak.clone();
            row_btn.connect_clicked(move |_| {
                if let Some(ref client) = pa {
                    client.set_default_sink(&sink_name);
                }
                if let Some(rc) = weak.upgrade() {
                    rc.borrow_mut().set_output_expanded(false);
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
            self.mic_mute_btn.hide();
            return;
        }
        self.mic_mute_btn.show();
        self.mic_mute_icon
            .set_from_icon_name(Some(mic_icon_name(mic.muted)), IconSize::Menu);
        set_css_class(&self.mic_mute_btn, "muted", mic.muted);
        let state_text = if mic.muted {
            "muted — click to unmute"
        } else {
            "active — click to mute"
        };
        let label = if mic.description.trim().is_empty() {
            "Microphone"
        } else {
            mic.description.as_str()
        };
        self.mic_mute_btn
            .set_tooltip_text(Some(&format!("{label} ({state_text})")));
    }

    fn sync_apps_ui(&mut self, snap: &AudioSnapshot) {
        let from_scroll_h = if self.visible && self.window.is_mapped() {
            self.apps_scroll.allocated_height()
        } else {
            0
        };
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
            reload_provider(&self.provider, &self.paths, &self.anchor);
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
        if self.snapshot.apps.is_empty() {
            self.empty_box.show();
            self.apps_box.hide();
        } else {
            self.empty_box.hide();
            self.apps_box.show();
        }
        if self.visible_outputs.len() <= 1 {
            self.output_chevron.hide();
        } else {
            self.output_chevron.show();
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

    fn finish_hide(&mut self) {
        self.extrude_anim.cancel();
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

        if self.window.is_visible() && self.window.is_mapped() {
            let weak = self.self_weak.clone();
            self.extrude_anim
                .close(ExtrudeSeam::from(self.anchor.edge), move |opened| {
                    if !opened {
                        if let Some(rc) = weak.upgrade() {
                            let mut st = rc.borrow_mut();
                            if !st.visible {
                                st.finish_hide();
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
        if let Some(ref pulse) = self.pulse {
            pulse.set_default_sink(&dev.name);
        }
        self.set_output_expanded(false);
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

    let header = GtkBox::new(Orientation::Horizontal, 8);
    let icon_name = resolve_gtk_icon_name(app.icon_name.as_deref());
    let icon = Image::from_icon_name(Some(&icon_name), IconSize::Menu);
    icon.set_pixel_size(18);
    icon.set_valign(Align::Center);

    let title_box = GtkBox::new(Orientation::Vertical, 1);
    title_box.set_hexpand(true);
    title_box.set_valign(Align::Center);

    let title_label = Label::new(Some(&app.name));
    title_label.set_halign(Align::Start);
    title_label.set_xalign(0.0);
    title_label.set_ellipsize(EllipsizeMode::End);
    title_label.style_context().add_class("kanso-body-lg");
    title_label
        .style_context()
        .add_class("kanso-volume-app-title");

    let subtitle_label = Label::new(None);
    subtitle_label.set_halign(Align::Start);
    subtitle_label.set_xalign(0.0);
    subtitle_label.set_ellipsize(EllipsizeMode::End);
    subtitle_label.style_context().add_class("kanso-caption");
    subtitle_label
        .style_context()
        .add_class("kanso-volume-muted-label");

    title_box.pack_start(&title_label, false, false, 0);
    title_box.pack_start(&subtitle_label, false, false, 0);

    let pct_label = Label::new(Some(&format!("{}%", app.volume_percent)));
    pct_label.set_halign(Align::End);
    pct_label.set_xalign(1.0);
    pct_label.set_width_chars(4);
    pct_label.set_valign(Align::Center);
    pct_label.style_context().add_class("kanso-body-medium");
    pct_label.style_context().add_class("kanso-volume-pct");

    header.pack_start(&icon, false, false, 0);
    header.pack_start(&title_box, true, true, 0);
    header.pack_end(&pct_label, false, false, 0);

    let controls = GtkBox::new(Orientation::Horizontal, 8);
    let (mute_btn, mute_icon) = ui::icon_button_with_image(
        volume_icon_name(app.volume_percent, app.muted),
        "Toggle application mute",
    );
    mute_btn.set_focus_on_click(false);
    mute_btn.style_context().add_class("kanso-volume-mute-btn");

    let adj = Adjustment::new(f64::from(app.volume_percent), 0.0, 100.0, 1.0, 5.0, 0.0);
    let scale = Scale::new(Orientation::Horizontal, Some(&adj));
    ui::style_range(&scale, &format!("{} volume", app.name));
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_digits(0);
    scale.set_round_digits(0);
    scale.style_context().add_class("kanso-volume-slider");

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
                IconSize::Menu,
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
        .set_from_icon_name(Some(&icon_name), IconSize::Menu);
    if row.title_label.text() != app.name {
        row.title_label.set_text(&app.name);
        if let Some(a) = row.scale.accessible() {
            a.set_name(&format!("{} volume", app.name));
        }
    }
    row.title_label.set_tooltip_text(Some(&app.name));
    if let Some(a) = row.mute_btn.accessible() {
        a.set_name(&format!(
            "{} {}",
            if app.muted { "Unmute" } else { "Mute" },
            app.name
        ));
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
        IconSize::Menu,
    );
    set_css_class(&row.mute_btn, "muted", app.muted);
    set_css_class(&row.scale, "muted", app.muted);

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

fn bind_ipc_socket(paths: &KansoVolumePaths) -> Result<UnixListener, String> {
    let sock_path = paths.socket_path();
    if let Some(parent) = sock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create socket parent dir {}: {e}", parent.display()))?;
    }
    if sock_path.exists() {
        let _ = fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)
        .map_err(|e| format!("bind IPC socket {}: {e}", sock_path.display()))?;
    let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set socket nonblocking: {e}"))?;
    Ok(listener)
}

fn spawn_sound_settings_detached() {
    let _ = Command::new("kanso-settings")
        .args(["--page", "sound"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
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
        if let Ok(mon) = gfile.monitor_directory(FileMonitorFlags::NONE, Cancellable::NONE) {
            let state_weak = Rc::downgrade(state);
            mon.connect_changed(move |_, file, _, _| {
                let Some(name) = file.basename().and_then(|b| b.to_str().map(str::to_owned)) else {
                    return;
                };
                let interesting = matches!(
                    name.as_str(),
                    "tokens.css"
                        | "tokens-dark.css"
                        | "tokens-light.css"
                        | "typography.css"
                        | "extruded.css"
                        | "theme-state"
                        | "sound.ini"
                        | "audio-routing.json"
                        | "sfwbar.config"
                        | "gtk.css"
                        | "settings.ini"
                );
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

pub fn run_daemon(paths: KansoVolumePaths, show_on_start: bool) -> Result<(), String> {
    gtk::init().map_err(|e| format!("GTK3 initialization failed: {e}"))?;

    let listener = bind_ipc_socket(&paths)?;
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
    let pointer = ui::focus::configure_focus(&window);
    window.connect_destroy(move |_| pointer.reset());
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
    // so the audio output drawer can extrude directly upwards from the output selector button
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

    let scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(APPS_MAX_HEIGHT_PX);
    scroll.set_overlay_scrolling(false);
    scroll.style_context().add_class("kanso-volume-scroll");
    scroll.style_context().add_class("ku-scroll");
    kanso_ui::attach_scrollbars(&scroll);

    let scroll_inner = GtkBox::new(Orientation::Vertical, 0);

    let empty_box = GtkBox::new(Orientation::Vertical, 4);
    empty_box.set_valign(Align::Center);
    empty_box
        .style_context()
        .add_class("kanso-volume-empty-box");
    let empty_label = Label::new(Some("No applications playing audio"));
    empty_label.set_halign(Align::Center);
    empty_label.style_context().add_class("kanso-body");
    empty_label
        .style_context()
        .add_class("kanso-volume-empty-label");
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

    // Compact Output Switcher row button (active output icon + ellipsized name + chevron)
    let output_btn = ui::action_button(Button::new(), ui::Action::Quiet);
    output_btn.set_relief(gtk::ReliefStyle::None);
    output_btn.set_focus_on_click(false);
    output_btn.set_can_focus(false);
    output_btn.set_sensitive(false);
    output_btn.set_hexpand(true);
    output_btn
        .style_context()
        .add_class("kanso-volume-output-btn");

    let output_btn_inner = GtkBox::new(Orientation::Horizontal, 6);
    let output_device_icon = Image::from_icon_name(Some("audio-speakers-symbolic"), IconSize::Menu);
    output_device_icon.set_pixel_size(15);
    output_device_icon.set_valign(Align::Center);
    output_device_icon
        .style_context()
        .add_class("kanso-volume-output-icon");

    let master_device_label = Label::new(Some("Output Device"));
    master_device_label.set_halign(Align::Start);
    master_device_label.set_xalign(0.0);
    master_device_label.set_hexpand(true);
    master_device_label.set_ellipsize(EllipsizeMode::End);
    master_device_label
        .style_context()
        .add_class("kanso-body-lg");
    master_device_label
        .style_context()
        .add_class("kanso-volume-device-label");

    let output_chevron = Image::from_icon_name(Some("pan-up-symbolic"), IconSize::Menu);
    output_chevron.set_pixel_size(14);
    output_chevron.set_valign(Align::Center);
    output_chevron
        .style_context()
        .add_class("kanso-volume-chevron");

    output_btn_inner.pack_start(&output_device_icon, false, false, 0);
    output_btn_inner.pack_start(&master_device_label, true, true, 0);
    output_btn_inner.pack_end(&output_chevron, false, false, 0);
    output_btn.add(&output_btn_inner);

    // Compact Mic Quick-Mute button beside Settings gear
    let (mic_mute_btn, mic_mute_icon) = ui::icon_button_with_image(
        "microphone-sensitivity-high-symbolic",
        "Toggle microphone mute",
    );
    mic_mute_btn.set_focus_on_click(false);
    mic_mute_btn
        .style_context()
        .add_class("kanso-volume-mic-btn");

    let mixer_btn = ui::icon_button("preferences-system-symbolic", "Sound settings");
    mixer_btn.set_focus_on_click(false);

    master_header.pack_start(&output_btn, true, true, 0);
    master_header.pack_end(&mixer_btn, false, false, 0);
    master_header.pack_end(&mic_mute_btn, false, false, 0);

    let master_controls = GtkBox::new(Orientation::Horizontal, 8);
    let (master_mute_btn, master_mute_icon) =
        ui::icon_button_with_image("audio-volume-high-symbolic", "Toggle output mute");
    master_mute_btn.set_focus_on_click(false);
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
    master_scale
        .style_context()
        .add_class("kanso-volume-slider");
    if initial_over_amp {
        master_scale.add_mark(100.0, PositionType::Bottom, None);
        master_scale.style_context().add_class("over-amp");
    }

    // Disable mouse wheel on Master slider as well for consistent popup behavior.
    master_scale.connect_scroll_event(|w, _| {
        w.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Stop
    });

    let master_pct_label = Label::new(Some("0%"));
    master_pct_label.set_halign(Align::End);
    master_pct_label.set_xalign(1.0);
    master_pct_label.set_width_chars(4);
    master_pct_label.set_valign(Align::Center);
    master_pct_label
        .style_context()
        .add_class("kanso-body-medium");
    master_pct_label
        .style_context()
        .add_class("kanso-volume-pct");

    master_controls.pack_start(&master_mute_btn, false, false, 0);
    master_controls.pack_start(&master_scale, true, true, 0);
    master_controls.pack_end(&master_pct_label, false, false, 0);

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
    output_scrim.add_events(EventMask::BUTTON_PRESS_MASK | EventMask::SCROLL_MASK);
    root_overlay.add_overlay(&output_scrim);

    // Separate layer-shell surface for the opaque extruded audio output menu so it can
    // extrude upwards directly from output_btn up to OUTPUTS_MAX_HEIGHT_PX even when the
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

    let output_scroll = ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    output_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    output_scroll.set_propagate_natural_height(true);
    output_scroll.set_max_content_height(OUTPUTS_MAX_HEIGHT_PX);
    output_scroll.set_overlay_scrolling(false);
    output_scroll
        .style_context()
        .add_class("kanso-volume-output-scroll");
    kanso_ui::attach_scrollbars(&output_scroll);

    let output_list_box = GtkBox::new(Orientation::Vertical, 3);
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
    output_chevron.set_no_show_all(true);
    mic_mute_btn.set_no_show_all(true);
    output_scrim.set_no_show_all(true);
    apps_box.hide();
    output_chevron.hide();
    mic_mute_btn.hide();
    output_scrim.hide();

    let master_dragging = Rc::new(Cell::new(false));
    let master_last_write = Rc::new(Cell::new(None));
    let master_programmatic = Rc::new(Cell::new(false));
    let master_muted_cell = Rc::new(Cell::new(false));
    let master_max_vol_cell = Rc::new(Cell::new(initial_max_vol));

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
        apps_height_anim_id: None,
        output_btn: output_btn.clone(),
        output_device_icon,
        master_device_label,
        output_chevron,
        output_scrim: output_scrim.clone(),
        output_window: output_window.clone(),
        output_surface,
        output_extrude_anim,
        output_list_box,
        output_expanded: false,
        output_cursor: None,
        output_scroll,
        visible_outputs: Vec::new(),
        mic_mute_btn: mic_mute_btn.clone(),
        mic_mute_icon,
        master_mute_btn: master_mute_btn.clone(),
        master_mute_icon: master_mute_icon.clone(),
        master_scale: master_scale.clone(),
        master_pct_label: master_pct_label.clone(),
        master_dragging: master_dragging.clone(),
        master_last_write: master_last_write.clone(),
        master_programmatic: master_programmatic.clone(),
        master_muted_cell: master_muted_cell.clone(),
        master_max_vol_cell: master_max_vol_cell.clone(),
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
    }));

    state.borrow_mut().self_weak = Rc::downgrade(&state);

    // Connect live PulseAudio / PipeWire-Pulse bridge on GLib main loop
    let pulse = {
        let state_weak = Rc::downgrade(&state);
        Rc::new(PulseClient::new(move |snap| {
            if let Some(rc) = state_weak.upgrade() {
                rc.borrow_mut().apply_snapshot(snap);
            }
        }))
    };
    state.borrow_mut().pulse = Some(pulse.clone());

    // Attach config/theme directory file monitors
    let monitors = attach_config_monitors(&state);
    state.borrow_mut()._monitors = monitors;

    // Clicking the dimmed scrim behind the extruded output drawer collapses it
    {
        let state_ref = state.clone();
        output_scrim.connect_button_press_event(move |_, _| {
            state_ref.borrow_mut().set_output_expanded(false);
            glib::Propagation::Stop
        });
    }
    output_scrim.connect_scroll_event(|_, _| glib::Propagation::Stop);

    // Output switcher header click toggles upward-extruding output drawer
    {
        let state_ref = state.clone();
        output_btn.connect_clicked(move |_| {
            let mut st = state_ref.borrow_mut();
            if st.visible_outputs.len() > 1 {
                let next = !st.output_expanded;
                st.set_output_expanded(next);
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
        master_scale.connect_button_press_event(move |_, _| {
            dragging.set(true);
            glib::Propagation::Proceed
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
        let pa = pulse.clone();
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
                IconSize::Menu,
            );
            pa.set_master_volume(pct);
        });
    }
    {
        let muted_cell = master_muted_cell.clone();
        let last_write = master_last_write.clone();
        let pa = pulse.clone();
        master_mute_btn.connect_clicked(move |_| {
            let next = !muted_cell.get();
            muted_cell.set(next);
            last_write.set(Some(Instant::now()));
            pa.set_master_mute(next);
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
                match ev.keyval() {
                    key::Up | key::Down => st.browse_outputs(ev.keyval() == key::Down),
                    key::Return | key::KP_Enter | key::space => {
                        if let Some(dev) = st.output_cursor.and_then(|i| st.visible_outputs.get(i))
                        {
                            if let Some(client) = &st.pulse {
                                client.set_default_sink(&dev.name);
                            }
                        }
                        st.set_output_expanded(false);
                    }
                    key::Escape => st.set_output_expanded(false),
                    key::Tab | key::ISO_Left_Tab => {
                        st.set_output_expanded(false);
                        return glib::Propagation::Proceed;
                    }
                    _ => return glib::Propagation::Proceed,
                }
                return glib::Propagation::Stop;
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
            if ev.keyval() == gtk::gdk::keys::constants::Escape {
                state_ref.borrow_mut().set_output_expanded(false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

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
                            Ok(IpcRequest::Show { output }) => {
                                let mut st = state_ref.borrow_mut();
                                st.show(output.as_deref());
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
    let _ = fs::remove_file(paths.socket_path());
    drop(listener_holder);
    state.borrow_mut().pulse = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_rows_keep_state_and_resize_in_both_directions() {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            return;
        }
        gtk::init().unwrap();
        let scroll = ScrolledWindow::new(Adjustment::NONE, Adjustment::NONE);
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
        app.volume_percent = 62;
        app.muted = true;
        row.dragging.set(true);
        update_app_row(&row, &app);
        assert_eq!(row.scale.value(), 36.);
        assert!(row.mute_btn.style_context().has_class("muted"));
        row.dragging.set(false);
        update_app_row(&row, &app);
        assert_eq!(row.scale.value(), 62.);
        assert_eq!(row.pct_label.text(), "62%");
        assert!(row.last_user_write.get().is_none());
    }
}

//! Floating blinking red recording indicator on the Wayland overlay layer.
//! Appears while a capture-safe manual recording is active and the main Media panel is closed.
use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use gtk::{glib, prelude::*, Orientation};
use kanso_ui::{self as ui, Action};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

const BLINK_INTERVAL: Duration = Duration::from_millis(550);
const EDGE_MARGIN: i32 = 16;

struct Inner {
    window: gtk::Window,
    edges: [gtk::Window; 4],
    dot: gtk::DrawingArea,
    status: gtk::Label,
    timer_label: gtk::Label,
    pause_btn: gtk::Button,
    pause_icon: gtk::Image,
    lit: Cell<bool>,
    paused: Cell<bool>,
    blink_timer: RefCell<Option<glib::SourceId>>,
}

pub struct Indicator {
    inner: Rc<Inner>,
}

fn format_elapsed(seconds: u64) -> String {
    let hours = seconds / 3600;
    let mins = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

fn placement(
    [x, y, w, h]: [i32; 4],
    (width, height): (i32, i32),
    (cw, ch): (i32, i32),
) -> (i32, i32) {
    const GAP: i32 = 8;
    let left = (x + (w - cw) / 2).clamp(0, (width - cw).max(0));
    let below = y + h + GAP;
    let above = y - GAP - ch;
    // If neither side fits, use the edge with more room.
    let top = if below + ch <= height {
        below
    } else if above >= 0 || y >= height - y - h {
        above
    } else {
        below
    };
    (left, top.clamp(0, (height - ch).max(0)))
}

// Keep the interior free of surfaces so Wayfire never blurs the selection.
// Use the same capture-excluded layer namespace as the recording controls.
fn recording_layer() -> gtk::Window {
    let window = ui::styled(
        gtk::Window::new(gtk::WindowType::Toplevel),
        "kanso-extruded-shell",
    );
    window.set_title("Kanso Media Recording");
    window.set_decorated(false);
    window.set_resizable(false);
    window.set_skip_taskbar_hint(true);
    window.set_skip_pager_hint(true);
    window.set_accept_focus(false);
    if let Some(visual) = WidgetExt::screen(&window).and_then(|s| s.rgba_visual()) {
        window.set_visual(Some(&visual));
    }
    if layer_shell::is_supported() {
        layer_shell::init_for_window(&window);
        layer_shell::set_namespace(&window, "kanso-media-recording");
        layer_shell::set_layer(&window, Layer::Overlay);
        layer_shell::set_keyboard_mode(&window, KeyboardMode::None);
        layer_shell::set_anchor(&window, Edge::Top, true);
    }

    window
}

fn outline([x, y, w, h]: [i32; 4], (width, height): (i32, i32)) -> [[i32; 4]; 4] {
    const LINE: i32 = 2;
    let left = (x - LINE).max(0);
    let top = (y - LINE).max(0);
    let right = (x + w + LINE).min(width);
    let bottom = (y + h + LINE).min(height);
    [
        [left, top, right - left, LINE],
        [left, bottom - LINE, right - left, LINE],
        [left, top, LINE, bottom - top],
        [right - LINE, top, LINE, bottom - top],
    ]
}

impl Inner {
    fn position(&self, region: Option<[i32; 4]>) {
        let window = &self.window;
        let target = region.and_then(|[x, y, w, h]| {
            let monitor = window.display().monitor_at_point(x + w / 2, y + h / 2)?;
            let screen = monitor.geometry();
            let child = window.child()?;
            child.show_all();
            let (_, size) = child.preferred_size();
            let rect = [x - screen.x(), y - screen.y(), w, h];
            let output = (screen.width(), screen.height());
            for (edge, [x, y, w, h]) in self.edges.iter().zip(outline(rect, output)) {
                layer_shell::set_monitor(edge, Some(&monitor));
                layer_shell::set_margin(edge, Edge::Left, x);
                layer_shell::set_margin(edge, Edge::Top, y);
                edge.set_size_request(w, h);
            }
            let (left, top) = placement(rect, output, (size.width, size.height));
            Some((monitor, left, top))
        });
        // Region coordinates refer to the entire output, including reserved panel space.
        layer_shell::set_monitor(window, target.as_ref().map(|t| &t.0));
        layer_shell::set_exclusive_zone(window, if target.is_some() { -1 } else { 0 });
        layer_shell::set_anchor(window, Edge::Right, target.is_none());
        layer_shell::set_anchor(window, Edge::Left, target.is_some());
        let (left, top, right) =
            target.map_or((0, EDGE_MARGIN, EDGE_MARGIN), |(_, x, y)| (x, y, 0));
        layer_shell::set_margin(window, Edge::Left, left);
        layer_shell::set_margin(window, Edge::Right, right);
        layer_shell::set_margin(window, Edge::Top, top);
    }

    fn stop_blink(&self) {
        if let Some(id) = self.blink_timer.take() {
            id.remove();
        }
    }

    fn start_blink(self: &Rc<Self>) {
        if self.blink_timer.borrow().is_some() {
            return;
        }
        self.lit.set(true);
        self.dot.queue_draw();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(BLINK_INTERVAL, move || {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if !inner.window.is_visible() || inner.paused.get() {
                inner.blink_timer.take();
                return glib::ControlFlow::Break;
            }
            inner.lit.set(!inner.lit.get());
            inner.dot.queue_draw();
            glib::ControlFlow::Continue
        });
        self.blink_timer.replace(Some(id));
    }

    fn update(
        self: &Rc<Self>,
        recording: Option<(u64, bool)>,
        suppressed: bool,
        region: Option<[i32; 4]>,
    ) {
        let Some((secs, paused)) = recording.filter(|_| !suppressed) else {
            self.stop_blink();
            for edge in &self.edges {
                edge.hide();
            }
            if self.window.is_visible() {
                self.window.hide();
            }
            return;
        };

        self.paused.set(paused);
        self.status.set_text(if paused { "PAUSED" } else { "REC" });
        self.timer_label.set_text(&format_elapsed(secs));

        let (icon_name, hint) = if paused {
            ("media-playback-start-symbolic", "Resume recording")
        } else {
            ("media-playback-pause-symbolic", "Pause recording")
        };
        self.pause_icon
            .set_from_icon_name(Some(icon_name), gtk::IconSize::Button);
        self.pause_btn.set_tooltip_text(Some(hint));
        if let Some(accessible) = self.pause_btn.accessible() {
            accessible.set_name(hint);
        }

        if layer_shell::is_supported() && !self.window.is_visible() {
            self.position(region);
            self.window.show_all();
        }

        let show_frame = self.window.is_visible() && region.is_some() && !paused;
        for edge in &self.edges {
            if show_frame && !edge.is_visible() {
                edge.show_all();
            } else if !show_frame {
                edge.hide();
            }
        }

        if paused {
            self.stop_blink();
            self.lit.set(false);
            self.dot.queue_draw();
        } else {
            self.start_blink();
        }
    }
}

impl Indicator {
    pub fn new(on_pause: impl Fn() + 'static, on_stop: impl Fn() + 'static) -> Self {
        let window = recording_layer();
        let edges = std::array::from_fn(|_| {
            let edge = recording_layer();
            if layer_shell::is_supported() {
                layer_shell::set_anchor(&edge, Edge::Left, true);
                layer_shell::set_exclusive_zone(&edge, -1);
            }
            edge.connect_realize(|w| {
                w.input_shape_combine_region(Some(&gtk::cairo::Region::create()))
            });
            edge.add(&ui::styled(ui::column(0), "media-recording-edge"));
            edge
        });

        let dot = gtk::DrawingArea::new();
        dot.set_size_request(14, 14);
        dot.set_valign(gtk::Align::Center);

        let status = ui::label("REC", "kanso-caption media-urgent-text");
        status.set_width_chars(6);
        status.set_xalign(0.0);

        let timer_label = ui::label("00:00", "kanso-caption kanso-monospace media-urgent-text");
        timer_label.set_width_chars(5);
        timer_label.set_xalign(0.0);

        let (pause_btn, pause_icon) =
            ui::icon_button_with_image("media-playback-pause-symbolic", "Pause recording");
        pause_btn.style_context().add_class("ku-compact");
        pause_btn.connect_clicked(move |_| on_pause());

        let stop_btn = ui::icon_button("media-playback-stop-symbolic", "Stop recording");
        ui::set_action(&stop_btn, Action::Destructive);
        stop_btn.style_context().add_class("ku-compact");
        stop_btn.connect_clicked(move |_| on_stop());

        let row = gtk::Box::new(Orientation::Horizontal, 8);
        row.set_valign(gtk::Align::Center);
        row.add(&dot);
        row.add(&status);
        row.add(&timer_label);
        row.add(&pause_btn);
        row.add(&stop_btn);

        let frame = ui::styled(ui::column(0), "kanso-extruded floating media-rec-hud");
        frame.add(&row);
        window.add(&frame);

        let inner = Rc::new(Inner {
            window,
            edges,
            dot,
            status,
            timer_label,
            pause_btn,
            pause_icon,
            lit: Cell::new(true),
            paused: Cell::new(false),
            blink_timer: RefCell::new(None),
        });

        let weak = Rc::downgrade(&inner);
        inner.dot.connect_draw(move |widget, cr| {
            let Some(state) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let alloc = widget.allocation();
            let cx = f64::from(alloc.width()) / 2.0;
            let cy = f64::from(alloc.height()) / 2.0;
            let style = widget.style_context();
            let red = style
                .lookup_color("kanso_urgent")
                .unwrap_or_else(|| gtk::gdk::RGBA::new(0.95, 0.25, 0.25, 1.0));
            let (core_alpha, glow_alpha) = if state.paused.get() {
                (0.45, 0.0)
            } else if state.lit.get() {
                (1.0, 0.28)
            } else {
                (0.18, 0.0)
            };
            if glow_alpha > 0.0 {
                cr.arc(cx, cy, 6.5, 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(red.red(), red.green(), red.blue(), glow_alpha);
                let _ = cr.fill();
            }
            cr.arc(cx, cy, 4.2, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(red.red(), red.green(), red.blue(), core_alpha);
            let _ = cr.fill();
            glib::Propagation::Proceed
        });

        Self { inner }
    }

    pub fn update(
        &self,
        recording: Option<(u64, bool)>,
        suppressed: bool,
        region: Option<[i32; 4]>,
    ) {
        self.inner.update(recording, suppressed, region);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_wraps_the_crop_and_stays_visible_at_display_edges() {
        assert_eq!(
            outline([20, 30, 100, 50], (200, 100)),
            [
                [18, 28, 104, 2],
                [18, 80, 104, 2],
                [18, 28, 2, 54],
                [120, 28, 2, 54]
            ]
        );
        assert_eq!(
            outline([0, 0, 200, 100], (200, 100)),
            [
                [0, 0, 200, 2],
                [0, 98, 200, 2],
                [0, 0, 2, 100],
                [198, 0, 2, 100]
            ]
        );
    }

    #[test]
    fn controls_prefer_below_and_stay_on_screen() {
        let place = |r| placement(r, (800, 600), (200, 40));
        assert_eq!(place([100, 100, 300, 150]), (150, 258));
        assert_eq!(place([100, 450, 300, 150]), (150, 402));
        assert_eq!(place([0, 0, 50, 600]), (0, 0));
        assert_eq!(place([750, 100, 50, 100]), (600, 208));
    }

    #[test]
    fn elapsed_formats_minutes_and_hours() {
        assert_eq!(format_elapsed(0), "00:00");
        assert_eq!(format_elapsed(9), "00:09");
        assert_eq!(format_elapsed(65), "01:05");
        assert_eq!(format_elapsed(3661), "1:01:01");
    }
}

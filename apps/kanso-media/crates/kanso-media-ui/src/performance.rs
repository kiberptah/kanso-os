//! A click-through layer surface. Keep pin preference independent of temporary
//! capture suppression. Sampling stops when neither surface is mapped.
use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use gtk::{gio, glib, prelude::*};
use kanso_media_core::metrics::{self, Cpu, Sample};
use kanso_ui as ui;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

thread_local! {
    static PIN:RefCell<Weak<Performance>> = const {RefCell::new(Weak::new())};
    static SUPPRESSED:Cell<bool> = const {Cell::new(false)};
}

pub fn suppress(hidden: bool) {
    SUPPRESSED.set(hidden);
    if let Some(perf) = PIN.with_borrow(Weak::upgrade) {
        perf.sync_visibility();
    }
}

struct Performance {
    detail: gtk::Label,
    values: [gtk::Label; 7],
    bars: [(Rc<Cell<Option<u8>>>, gtk::DrawingArea); 3],
    overlay: [gtk::Label; 7],
    window: gtk::Window,
    pin: ui::Toggle,
    timer: RefCell<Option<glib::SourceId>>,
    cpu: Cell<Option<Cpu>>,
    pending: Cell<bool>,
}

fn values(sample: &Sample, previous: Option<Cpu>) -> ([String; 7], [Option<u8>; 3]) {
    let percent = |n: Option<u8>| n.map_or_else(|| "—".to_string(), |v| format!("{v}%"));
    let cpu_pct = sample
        .cpu
        .zip(previous)
        .and_then(|(now, old)| now.usage(old));
    let cpu = percent(cpu_pct);
    let ram = percent(sample.ram);
    let load = percent(sample.gpu.busy);
    let temperature = |n: Option<i32>| n.map_or_else(|| "—".to_owned(), |v| format!("{v}°C"));
    let cpu_temp = temperature(sample.cpu_temperature);
    let temp = temperature(sample.gpu.temperature);
    let (fps, latency) = sample.app.map_or_else(
        || ("— FPS".into(), "— ms".into()),
        |r| (format!("{:.0} FPS", r.fps), format!("{:.1} ms", r.ms)),
    );
    (
        [fps, latency, cpu, cpu_temp, load, temp, ram],
        [cpu_pct, sample.gpu.busy, sample.ram],
    )
}

fn fps_class(fps: Option<f64>, millihertz: i32) -> &'static str {
    let Some(rate) = fps.filter(|_| millihertz > 0) else {
        return "fps-unknown";
    };
    let ratio = rate * 1000. / f64::from(millihertz);
    if ratio >= 0.95 {
        "fps-target"
    } else if ratio >= 0.60 {
        "fps-middle"
    } else {
        "fps-low"
    }
}

impl Performance {
    fn sync_visibility(&self) {
        if SUPPRESSED.get() && self.pin.is_active() {
            self.pin
                .button()
                .set_tooltip_text(Some("Hidden during capture"));
        } else {
            self.pin
                .button()
                .set_tooltip_text(Some("Show performance in the top left corner"));
        }
        if self.pin.is_active() && !SUPPRESSED.get() && layer_shell::is_supported() {
            if !self.window.is_visible() {
                self.window.show_all()
            }
        } else if self.window.is_visible() {
            self.window.hide()
        }
    }

    fn refresh(self: &Rc<Self>) {
        if self.pending.replace(true) {
            return;
        }
        let perf = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let sample = gio::spawn_blocking(metrics::sample)
                .await
                .unwrap_or_default();
            perf.pending.set(false);
            let (data, pcts) = values(&sample, perf.cpu.replace(sample.cpu));
            for (label, value) in perf.values.iter().zip(&data) {
                label.set_text(value);
            }
            for ((cell, bar), pct) in perf.bars.iter().zip(pcts) {
                cell.set(pct);
                bar.queue_draw();
            }
            for (label, value) in perf.overlay.iter().zip(&data) {
                label.set_text(value);
            }
            let fps = &perf.overlay[0];
            let refresh = fps
                .window()
                .and_then(|w| fps.display().monitor_at_window(&w))
                .map_or(0, |m| m.refresh_rate());
            let style = fps.style_context();
            for class in ["fps-target", "fps-middle", "fps-low", "fps-unknown"] {
                style.remove_class(class);
            }
            style.add_class(fps_class(sample.app.map(|r| r.fps), refresh));
        });
    }

    fn watch(self: &Rc<Self>, label: &gtk::Label) {
        let weak = Rc::downgrade(self);
        label.connect_map(move |widget| {
            if widget
                .toplevel()
                .is_some_and(|w| w.is::<gtk::OffscreenWindow>())
            {
                return;
            }
            let Some(perf) = weak.upgrade() else { return };
            if perf.timer.borrow().is_some() {
                return;
            }
            perf.refresh();
            let weak = Rc::downgrade(&perf);
            perf.timer.replace(Some(glib::timeout_add_local(
                Duration::from_secs(1),
                move || {
                    let Some(perf) = weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    if !perf.detail.is_mapped() && !perf.overlay[0].is_mapped() {
                        perf.timer.take();
                        perf.cpu.set(None);
                        return glib::ControlFlow::Break;
                    }
                    perf.refresh();
                    glib::ControlFlow::Continue
                },
            )));
        });
    }
}

fn overlay(labels: &[gtk::Label; 7]) -> gtk::Window {
    let window = ui::styled(
        gtk::Window::new(gtk::WindowType::Toplevel),
        "kanso-extruded-shell",
    );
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
        layer_shell::set_namespace(&window, "kanso-media-performance");
        layer_shell::set_layer(&window, Layer::Overlay);
        layer_shell::set_keyboard_mode(&window, KeyboardMode::None);
        layer_shell::set_exclusive_zone(&window, 0);
        layer_shell::set_anchor(&window, Edge::Top, true);
        layer_shell::set_anchor(&window, Edge::Left, true);
    }
    window.connect_realize(|w| w.input_shape_combine_region(Some(&gtk::cairo::Region::create())));
    let frame = ui::styled(ui::column(0), "kanso-extruded floating media-hud");
    let grid = gtk::Grid::new();
    grid.set_column_spacing(12);
    grid.set_row_spacing(6);
    for (i, (col, row, width)) in [
        (0, 0, 8),
        (1, 0, 8),
        (5, 0, 4),
        (6, 0, 5),
        (1, 1, 4),
        (2, 1, 5),
        (5, 1, 4),
    ]
    .into_iter()
    .enumerate()
    {
        labels[i].set_width_chars(width);
        labels[i].set_xalign(if i == 0 { 0.5 } else { 1. });
        grid.attach(&labels[i], col, row, if i == 1 { 2 } else { 1 }, 1);
    }
    for (name, col, row) in [("RAM", 4, 1), ("CPU", 4, 0), ("GPU", 0, 1)] {
        grid.attach(&ui::label(name, "kanso-body-medium"), col, row, 1, 1);
    }
    grid.attach(&gtk::Separator::new(gtk::Orientation::Vertical), 3, 0, 1, 2);
    frame.add(&grid);
    window.add(&frame);
    window
}

fn meter() -> (Rc<Cell<Option<u8>>>, gtk::DrawingArea) {
    let pct = Rc::new(Cell::new(None::<u8>));
    let area = gtk::DrawingArea::new();
    area.set_size_request(-1, 4);
    let value = pct.clone();
    area.connect_draw(move |widget, cr| {
        let alloc = widget.allocation();
        let w = f64::from(alloc.width());
        let h = f64::from(alloc.height()).max(4.0);
        let r = h / 2.0;
        let style = widget.style_context();
        let track = style
            .lookup_color("kanso_bg_recessed")
            .unwrap_or_else(|| gtk::gdk::RGBA::new(0.5, 0.5, 0.5, 0.2));
        let fill = style
            .lookup_color("kanso_accent")
            .unwrap_or_else(|| gtk::gdk::RGBA::new(0.9, 0.9, 0.9, 0.85));
        let rounded = |x: f64, width: f64| {
            let rad = r.min(width / 2.0);
            cr.new_sub_path();
            cr.arc(x + width - rad, rad, rad, -std::f64::consts::FRAC_PI_2, 0.0);
            cr.arc(
                x + width - rad,
                h - rad,
                rad,
                0.0,
                std::f64::consts::FRAC_PI_2,
            );
            cr.arc(
                x + rad,
                h - rad,
                rad,
                std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI,
            );
            cr.arc(
                x + rad,
                rad,
                rad,
                std::f64::consts::PI,
                3.0 * std::f64::consts::FRAC_PI_2,
            );
            cr.close_path();
        };
        rounded(0.0, w);
        cr.set_source_rgba(track.red(), track.green(), track.blue(), track.alpha());
        let _ = cr.fill();
        if let Some(p) = value.get() {
            let frac = (f64::from(p.min(100)) / 100.0).clamp(0.0, 1.0);
            let fw = (w * frac).max(if p > 0 { h } else { 0.0 });
            if fw > 0.0 {
                rounded(0.0, fw);
                cr.set_source_rgba(fill.red(), fill.green(), fill.blue(), fill.alpha());
                let _ = cr.fill();
            }
        }
        glib::Propagation::Proceed
    });
    (pct, area)
}

pub fn panel(pinned: bool, save_pin: impl Fn(bool) + 'static) -> gtk::Box {
    let container = ui::column(16);
    container.set_width_request(268);
    let row = ui::row();
    row.pack_start(&ui::label("Performance", "kanso-subtitle"), true, true, 0);
    let pin = ui::Toggle::new("Pin widget", pinned).compact();
    pin.button().set_sensitive(layer_shell::is_supported());
    if let Some(a) = pin.button().accessible() {
        a.set_name("Pin performance widget")
    }
    row.add(pin.widget());
    container.add(&row);
    let (initial, _) = values(&Sample::default(), None);
    let grid = gtk::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_row_homogeneous(true);
    grid.set_column_spacing(16);
    grid.set_row_spacing(6);
    grid.set_vexpand(true);
    let names = [
        "Frame rate",
        "Frame time",
        "CPU usage",
        "CPU temp",
        "GPU usage",
        "GPU temp",
        "RAM usage",
    ];
    let bars = [meter(), meter(), meter()];
    let values = std::array::from_fn(|i| {
        let cell = ui::column(4);
        cell.add(&ui::label(names[i], "kanso-caption ku-muted"));
        let label = ui::label(&initial[i], "kanso-heading kanso-monospace");
        cell.add(&label);
        let bar_idx = match i {
            2 => Some(0),
            4 => Some(1),
            6 => Some(2),
            _ => None,
        };
        if let Some(idx) = bar_idx {
            bars[idx].1.set_margin_top(4);
            cell.add(&bars[idx].1);
        }
        let (col, row, span) = match i {
            6 => (0, 2, 2), // RAM directly below CPU
            4 | 5 => ((i % 2) as i32, 3, 1),
            _ => ((i % 2) as i32, (i / 2) as i32, 1),
        };
        grid.attach(&cell, col, row, span, 1);
        label
    });
    container.pack_start(&grid, true, true, 0);
    let note = ui::label(
        "Frame rate follows the active app. A dash means no reading is available.",
        "kanso-caption ku-muted",
    );
    note.set_line_wrap(true);
    note.set_max_width_chars(32);
    container.add(&note);
    let detail = values[0].clone();
    let pinned = initial.map(|text| ui::label(&text, "kanso-body-medium kanso-monospace"));
    let perf = Rc::new(Performance {
        window: overlay(&pinned),
        overlay: pinned,
        detail,
        values,
        bars,
        pin,
        timer: RefCell::new(None),
        cpu: Cell::default(),
        pending: Cell::default(),
    });
    perf.watch(&perf.detail);
    perf.watch(&perf.overlay[0]);
    perf.pin.connect_toggled(save_pin);
    perf.pin
        .connect_toggled(glib::clone!(@weak perf => move |_| perf.sync_visibility()));
    PIN.with_borrow_mut(|p| *p = Rc::downgrade(&perf));
    perf.sync_visibility();
    container.connect_destroy(move |_| perf.window.close());
    container
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_is_explicit_and_missing_metrics_are_not_zero() {
        assert_eq!(values(&Sample::default(), None).0[0], "— FPS");
        let sample = Sample {
            cpu_temperature: Some(63),
            app: Some(metrics::Timing { fps: 120., ms: 8.3 }),
            ..Default::default()
        };
        let data = values(&sample, None).0;
        assert_eq!(data[0], "120 FPS");
        assert_eq!(data[3], "63°C");
        assert_eq!(fps_class(Some(59.94), 60000), "fps-target");
        assert_eq!(fps_class(Some(60.), 90000), "fps-middle");
        assert_eq!(fps_class(Some(60.), 144000), "fps-low");
        assert_eq!(fps_class(Some(60.), 0), "fps-unknown");
        assert_eq!(fps_class(None, 60000), "fps-unknown");
        assert_eq!(values(&Sample::default(), None).0[3], "—");
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn pin_restores_after_suppression_and_reparenting() {
        ui::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let owner = gtk::Window::new(gtk::WindowType::Toplevel);
        let _style = ui::foundation::initialize(&owner, "");
        let column = ui::column(8);
        let perf = panel(false, |_| {});
        let sound = crate::sound::panel(false);
        owner.add(&column);
        column.add(&sound);
        column.add(&perf);
        owner.show_all();
        let p = PIN.with_borrow(Weak::upgrade).unwrap();
        let hud = p.overlay[2]
            .parent()
            .unwrap()
            .downcast::<gtk::Grid>()
            .unwrap();
        assert_eq!(hud.child_at(5, 0), Some(p.overlay[2].clone().upcast()));
        assert_eq!(hud.child_at(5, 1), Some(p.overlay[6].clone().upcast()));
        let grid = p.values[2]
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .downcast::<gtk::Grid>()
            .unwrap();
        assert_eq!(grid.child_at(0, 1), p.values[2].parent());
        assert_eq!(grid.child_at(0, 2), p.values[6].parent());
        assert!(sound.is_mapped());
        assert!(p.detail.is_mapped());
        assert!(!p.window.is_visible());
        assert!(!p.window.accepts_focus());
        p.pin.set_active(true);
        assert_eq!(p.window.is_visible(), layer_shell::is_supported());
        owner.hide();
        column.remove(&perf);
        column.remove(&sound);
        assert!(!p.detail.is_mapped());
        assert!(!sound.is_mapped());
        suppress(true);
        assert!(p.pin.is_active());
        assert!(!p.window.is_visible());
        column.add(&sound);
        column.add(&perf);
        owner.show_all();
        suppress(false);
        assert_eq!(p.window.is_visible(), layer_shell::is_supported());
        assert!(p.detail.is_mapped());
        p.pin.set_active(false);
        assert!(!p.window.is_visible());
        owner.close();
    }
}

//! Inline date picker for Specialized inputs.
use gtk::{
    gdk::{keys::constants as key, ModifierType},
    glib::{self, DateTime},
    prelude::*,
};
use kanso_studio_core::calendar::{Month, DAYS};
use kanso_ui::*;
use std::{cell::RefCell, rc::Rc};

// Center actual glyphs. Font ascenders and descenders are not symmetric,
// and a leading 1 can have a very different side bearing from an 8.
fn centered(text: &str, role: &str) -> gtk::Label {
    let caption = label(text, role);
    caption.set_xalign(0.5);
    caption.connect_draw(|label, cr| {
        let Some(layout) = label.layout() else {
            return glib::Propagation::Proceed;
        };
        let (ink, _) = layout.pixel_extents();
        let x = (label.allocated_width() - ink.width()) / 2 - ink.x();
        let y = (label.allocated_height() - ink.height()) / 2 - ink.y();
        gtk::render_layout(&label.style_context(), cr, x.into(), y.into(), &layout);
        glib::Propagation::Stop
    });
    caption
}

fn arrow(delta: i32, title: &str) -> gtk::Button {
    let b = styled(gtk::Button::new(), "ku-button ku-quiet date-arrow");
    let glyph = gtk::DrawingArea::new();
    glyph.set_size_request(18, 18);
    glyph.connect_draw(move |area, cr| {
        let c = area.style_context().color(area.state_flags());
        let forward = (delta > 0) != (area.direction() == gtk::TextDirection::Rtl);
        cr.translate(
            f64::from(area.allocated_width()) / 2.,
            f64::from(area.allocated_height()) / 2.,
        );
        let scale = f64::from(area.allocated_height()) / 36.;
        cr.scale(scale, scale);
        if !forward {
            cr.scale(-1., 1.);
        }
        cr.set_source_rgba(c.red(), c.green(), c.blue(), c.alpha());
        cr.set_line_width(1.8);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let chevron = |x: f64| {
            cr.move_to(x - 2., -4.);
            cr.line_to(x + 2., 0.);
            cr.line_to(x - 2., 4.);
        };
        if delta.abs() == 12 {
            chevron(-2.75);
            chevron(2.75);
        } else {
            chevron(0.);
        }
        let _ = cr.stroke();
        glib::Propagation::Proceed
    });
    b.add(&glyph);
    b.set_tooltip_text(Some(title));
    if let Some(a) = b.accessible() {
        a.set_name(title);
    }
    b
}

struct Picker {
    month: RefCell<Month>,
    caption: gtk::Label,
    readout: gtk::Label,
    days: Vec<gtk::Button>,
}

impl Picker {
    fn select(&self, value: Option<DateTime>, focus: bool) {
        let Some(value) = value else { return };
        self.month.borrow_mut().selected = value;
        self.refresh();
        if focus {
            self.days[self.month.borrow().selected_index()].grab_focus();
        }
    }

    fn refresh(&self) {
        let month = self.month.borrow();
        let selected = &month.selected;
        self.caption.set_text(&selected.format("%OB %Y").unwrap());
        self.readout.set_text(&selected.format("%Y-%m-%d").unwrap());
        let now = DateTime::now_local().unwrap();
        for (i, b) in self.days.iter().enumerate() {
            let Some(day) = month.cell(i) else {
                b.hide();
                continue;
            };
            b.show();
            let chosen = i == month.selected_index();
            b.set_can_focus(chosen);
            let today = day.ymd() == now.ymd();
            let style = b.style_context();
            for (class, active) in [
                ("chosen", chosen),
                ("outside", day.month() != selected.month()),
                ("today", today),
            ] {
                if active {
                    style.add_class(class);
                } else {
                    style.remove_class(class);
                }
            }
            let number = b.child().and_downcast::<gtk::Label>().unwrap();
            number.set_text(&day.day_of_month().to_string());
            if let Some(a) = b.accessible() {
                a.set_name(&day.format("%A, %B %e, %Y").unwrap());
                a.set_description(match (chosen, today) {
                    (true, true) => "Today, selected",
                    (true, false) => "Selected",
                    (false, true) => "Today",
                    _ => "",
                });
            }
        }
    }
}

pub fn picker(readout: gtk::Label) -> gtk::Grid {
    let grid = styled(gtk::Grid::new(), "date-picker");
    if let Some(a) = grid.accessible() {
        a.set_name("Session date");
    }
    grid.set_column_homogeneous(true);
    grid.set_row_spacing(4);
    let month = Month::today();
    let caption = centered("", "kanso-subtitle date-caption");
    grid.attach(&caption, 2, 0, 3, 1);

    let mut arrows = vec![];
    for (col, step, title) in [
        (0, -12, "Previous year"),
        (1, -1, "Previous month"),
        (5, 1, "Next month"),
        (6, 12, "Next year"),
    ] {
        let b = arrow(step, title);
        b.set_halign(gtk::Align::Center);
        grid.attach(&b, col, 0, 1, 1);
        arrows.push((b, step));
    }
    for i in 0..7 {
        let date = month.cell(i).unwrap();
        let day = centered(
            &date.format("%a").unwrap(),
            "kanso-caption-strong date-weekday",
        );
        grid.attach(&day, i as i32, 1, 1, 1);
    }
    let mut days = Vec::new();
    for i in 0..DAYS as i32 {
        let b = styled(gtk::Button::new(), "ku-button ku-quiet date-day");
        b.set_focus_on_click(false);
        b.set_halign(gtk::Align::Center);
        b.add(&centered("", "kanso-body-lg"));
        grid.attach(&b, i % 7, 2 + i / 7, 1, 1);
        days.push(b);
    }
    let picker = Rc::new(Picker {
        month: RefCell::new(month),
        caption,
        readout,
        days,
    });
    for (b, delta) in arrows {
        let p = picker.clone();
        b.connect_clicked(move |_| {
            let next = p.month.borrow().selected.add_months(delta).ok();
            p.select(next, false);
        });
    }
    for (i, b) in picker.days.iter().enumerate() {
        let weak = Rc::downgrade(&picker);
        b.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                let next = p.month.borrow().cell(i);
                p.select(next, true);
            }
        });
        let weak = Rc::downgrade(&picker);
        b.connect_key_press_event(move |b, event| {
            let Some(p) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let direction = if b.direction() == gtk::TextDirection::Rtl {
                -1
            } else {
                1
            };
            let mods = event.state() & gtk::accelerator_get_default_mod_mask();
            if !(mods - ModifierType::CONTROL_MASK).is_empty() {
                return glib::Propagation::Proceed;
            }
            let ctrl = mods.contains(ModifierType::CONTROL_MASK);
            let d = p.month.borrow().selected.clone();
            let next = match event.keyval() {
                key::Left | key::KP_Left if ctrl => d.add_months(-direction),
                key::Right | key::KP_Right if ctrl => d.add_months(direction),
                key::Up | key::KP_Up if ctrl => d.add_months(-12),
                key::Down | key::KP_Down if ctrl => d.add_months(12),
                key::Left | key::KP_Left => d.add_days(-direction),
                key::Right | key::KP_Right => d.add_days(direction),
                key::Up | key::KP_Up => d.add_days(-7),
                key::Down | key::KP_Down => d.add_days(7),
                key::Page_Up | key::KP_Page_Up => d.add_months(if ctrl { -12 } else { -1 }),
                key::Page_Down | key::KP_Page_Down => d.add_months(if ctrl { 12 } else { 1 }),
                key::Home | key::KP_Home => Ok(Month::today().selected),
                _ => return glib::Propagation::Proceed,
            };
            p.select(next.ok(), true);
            glib::Propagation::Stop
        });
    }
    picker.refresh();
    grid.connect_map(move |_| picker.refresh());
    grid
}

#[cfg(test)]
pub fn verify(root: &gtk::Widget) {
    use crate::find;
    let grid = find::<gtk::Grid>(root)
        .into_iter()
        .find(|g| g.style_context().has_class("date-picker"))
        .unwrap();
    let at = |x, y| grid.child_at(x, y).and_downcast::<gtk::Button>().unwrap();
    let buttons = find::<gtk::Button>(root);
    let tip = |s: &str| {
        buttons
            .iter()
            .find(|b| b.tooltip_text().as_deref() == Some(s))
            .unwrap()
    };
    let now = DateTime::now_local().unwrap();
    for _ in 0..(2028 - now.year()).abs() {
        tip(if now.year() > 2028 {
            "Previous year"
        } else {
            "Next year"
        })
        .emit_clicked();
    }
    for _ in 0..(2 - now.month()).abs() {
        tip(if now.month() > 2 {
            "Previous month"
        } else {
            "Next month"
        })
        .emit_clicked();
    }
    let leap = buttons
        .iter()
        .find(|b| {
            b.style_context().has_class("date-day")
                && !b.style_context().has_class("outside")
                && b.child().and_downcast::<gtk::Label>().unwrap().text() == "29"
        })
        .unwrap();
    leap.emit_clicked();
    let has_date = |s: &str| find::<gtk::Label>(root).iter().any(|l| l.text() == s);
    assert!(has_date("2028-02-29"));
    assert!(leap.style_context().has_class("chosen"));
    let win = grid
        .toplevel()
        .and_downcast::<gtk::OffscreenWindow>()
        .unwrap();
    win.check_resize();
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
    let side = leap.allocated_width();
    assert!(side >= 30);
    let center = |w: &gtk::Widget| w.allocation().x() * 2 + w.allocated_width();
    for x in 0..7 {
        let heading = grid.child_at(x, 1).unwrap();
        if matches!(x, 0 | 1 | 5 | 6) {
            assert!((center(&heading) - center(&grid.child_at(x, 0).unwrap())).abs() <= 1);
        }
        for y in 2..=7 {
            let day = at(x, y);
            assert_eq!(
                (day.allocated_width(), day.allocated_height()),
                (side, side)
            );
            assert!((center(&heading) - center(day.upcast_ref())).abs() <= 1);
            assert_eq!(day.allocation().y(), at(0, y).allocation().y());
            assert_eq!(day.can_focus(), day == *leap);
            verify_center(&day);
        }
    }
    verify_hover(&grid, &at(3, 4));
    assert!(has_date("2028-02-29"));
    assert!(leap.style_context().has_class("chosen"));
    tip("Next year").emit_clicked();
    assert!(has_date("2029-02-28"));
    tip("Previous month").emit_clicked();
    assert!(has_date("2029-01-28"));
    let outside = at(6, 7);
    assert!(outside.style_context().has_class("outside"));
    outside.emit_clicked();
    assert!(find::<gtk::Label>(root)
        .iter()
        .any(|l| l.text().starts_with("2029-02-")));
}

#[cfg(test)]
fn render(widget: &gtk::Widget) -> Vec<u8> {
    use gtk::cairo::{Context, Format, ImageSurface};
    let mut surface = ImageSurface::create(
        Format::ARgb32,
        widget.allocated_width(),
        widget.allocated_height(),
    )
    .unwrap();
    widget.draw(&Context::new(&surface).unwrap());
    let pixels = surface.data().unwrap().to_vec();
    pixels
}

// Measure the actual numeral, including single digits and narrow leading ones.
#[cfg(test)]
fn verify_center(day: &gtk::Button) {
    let label = day.child().unwrap();
    let (x, y) = label.translate_coordinates(day, 0, 0).unwrap();
    let ink = render(&label);
    let width = label.allocated_width();
    let pixels = ink
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, p)| p[3] > 40)
        .map(|(i, _)| i as i32);
    let centered = |coords: Vec<i32>, size: i32| {
        let mid = coords.iter().min().unwrap() + coords.iter().max().unwrap() + 1;
        assert!(
            (mid - size).abs() <= 3,
            "off-center numeral: {mid}/2 in {size}px"
        );
    };
    centered(
        pixels.clone().map(|i| x + i % width).collect(),
        day.allocated_width(),
    );
    centered(
        pixels.map(|i| y + i / width).collect(),
        day.allocated_height(),
    );
}

#[cfg(test)]
fn verify_hover(grid: &gtk::Grid, target: &gtk::Button) {
    use gtk::{gdk, glib::translate::ToGlibPtr};
    let window = target.event_window().unwrap();
    let crossing = |kind| {
        let mut event = gdk::Event::new(kind);
        let device = window.display().default_seat().unwrap().pointer();
        event.set_device(device.as_ref());
        let e = event.downcast_mut::<gdk::EventCrossing>().unwrap().as_mut();
        e.window = window.to_glib_full();
        e.x = f64::from(window.width()) / 2.;
        e.y = f64::from(window.height()) / 2.;
        gtk::main_do_event(&mut event);
    };
    let before = render(grid.upcast_ref());
    crossing(gdk::EventType::EnterNotify);
    assert!(window.cursor().is_some());
    let after = render(grid.upcast_ref());
    let (left, top) = target.translate_coordinates(grid, 0, 0).unwrap();
    let w = grid.allocated_width();
    let side = target.allocated_width();
    let changed: Vec<_> = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(i, _)| (i as i32 % w - left, i as i32 / w - top))
        .collect();
    assert!(changed
        .iter()
        .all(|(x, y)| (0..side).contains(x) && (0..side).contains(y)));
    for edge in [0, side - 1] {
        assert!(
            changed.contains(&(side / 2, edge)) && changed.contains(&(edge, side / 2)),
            "incomplete hover fill"
        );
        for corner in [0, side - 1] {
            assert!(
                !changed.contains(&(edge, corner)),
                "square corner on date highlight"
            );
        }
    }
    crossing(gdk::EventType::LeaveNotify);
    assert!(window.cursor().is_none());
    assert!(
        before == render(grid.upcast_ref()),
        "hover remained after leaving the calendar"
    );
}

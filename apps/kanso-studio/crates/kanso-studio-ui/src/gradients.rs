//! Local experiments only. GTK still handles hit testing, focus and selection.
use gtk::cairo::{Context, LinearGradient};
use gtk::prelude::*;
use gtk::{glib::Propagation, Box, ListBox, RadioButton, StateFlags};
use kanso_studio_core::gradients::{extent, Finish, DIRECTIONAL, FEATHERED};
use kanso_ui::*;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone)]
pub struct Lab {
    finish: Rc<Cell<Finish>>,
    reach: gtk::Scale,
    enabled: gtk::Switch,
}

impl Lab {
    pub fn new() -> Self {
        let reach = slider(50., "Fade length");
        reach.set_width_request(220);
        reach.set_hexpand(false);
        Self {
            finish: Rc::new(Cell::new(Finish::default())),
            reach,
            enabled: styled(gtk::Switch::new(), "ku-switch"),
        }
    }

    fn draw(
        &self,
        widget: &impl IsA<gtk::Widget>,
        cr: &Context,
        finish: Finish,
        content: f64,
        selected: bool,
    ) {
        let w = f64::from(widget.allocated_width());
        let h = f64::from(widget.allocated_height());
        let span = extent(w, content, 56. + 2.4 * self.reach.value());
        let hover = widget.state_flags().contains(StateFlags::PRELIGHT);
        let token = match (selected, hover) {
            (true, true) => "kanso_accent_hover",
            (true, false) => "kanso_active",
            (false, true) => "kanso_hover",
            _ => return,
        };
        let Some(color) = widget.style_context().lookup_color(token) else {
            return;
        };
        if cr.save().is_err() {
            return;
        }
        if widget.direction() == gtk::TextDirection::Rtl {
            cr.translate(w, 0.);
            cr.scale(-1., 1.);
        }
        let r = finish.radius(h);
        if r > 0. {
            use std::f64::consts::{FRAC_PI_2, PI};
            cr.new_path();
            cr.arc(r, r, r, PI, PI + FRAC_PI_2);
            cr.line_to(w, 0.);
            cr.line_to(w, h);
            cr.arc(r, h - r, r, FRAC_PI_2, PI);
            cr.close_path();
            cr.clip();
        }
        let fill = LinearGradient::new(0., 0., span, 0.);
        for n in 0..=48 {
            let t = f64::from(n) / 48.;
            fill.add_color_stop_rgba(
                t,
                color.red(),
                color.green(),
                color.blue(),
                color.alpha() * finish.opacity(t * span, span),
            );
        }
        let _ = cr.set_source(&fill);
        let softness = finish.softness();
        if softness > 0. {
            let mask = LinearGradient::new(0., 0., 0., h);
            for n in 0..=32 {
                let y = f64::from(n) / 32.;
                let t = (y.min(1. - y) / softness).min(1.);
                mask.add_color_stop_rgba(y, 0., 0., 0., t * t * (3. - 2. * t));
            }
            let _ = cr.mask(&mask);
        } else {
            let _ = cr.paint();
        }
        let _ = cr.restore();
    }

    pub fn attach(&self, list: &ListBox, always: bool) {
        if always {
            list.style_context().add_class("gradient-list");
        } else {
            let context = list.style_context();
            self.enabled.connect_active_notify(move |s| {
                if s.is_active() {
                    context.add_class("gradient-list");
                } else {
                    context.remove_class("gradient-list");
                }
            });
        }
        for item in list.children() {
            let row = item.downcast::<gtk::ListBoxRow>().unwrap();
            let lab = self.clone();
            row.connect_draw(move |row, cr| {
                if always || lab.enabled.is_active() {
                    let content = row.child().map_or(0., |c| f64::from(c.preferred_width().1));
                    lab.draw(row, cr, lab.finish.get(), content + 24., row.is_selected());
                }
                Propagation::Proceed
            });
        }
    }

    pub fn page(&self, devices: &[(&str, &str)]) -> Box {
        let page = column(SECTION);
        let pair = row();
        pair.set_homogeneous(true);
        pair.set_spacing(32);
        let mut group = None;
        let current = label(Finish::default().name(), "kanso-heading");
        for (title, options) in [
            ("A   Directional", DIRECTIONAL),
            ("B   Feathered", FEATHERED),
        ] {
            let col = section(title);
            for option in options {
                let b = styled(RadioButton::new(), "gradient-sample ku-button");
                b.set_mode(false);
                b.join_group(group.as_ref());
                group = Some(b.clone());
                let line = row();
                line.add(&icon("audio-headphones-symbolic"));
                line.add(&body(option.name()));
                line.add(&styled(icon("object-select-symbolic"), "gradient-check"));
                b.add(&line);
                b.set_active(option == self.finish.get());
                if let Some(a) = b.accessible() {
                    a.set_name(option.name());
                }
                let lab = self.clone();
                b.connect_draw(move |b, cr| {
                    lab.draw(b, cr, option, 160., true);
                    Propagation::Proceed
                });
                let finish = self.finish.clone();
                let caption = current.clone();
                b.connect_toggled(move |b| {
                    if b.is_active() {
                        finish.set(option);
                        caption.set_text(option.name());
                        if let Some(window) = b.toplevel() {
                            window.queue_draw();
                        }
                    }
                });
                col.add(&b);
            }
            pair.add(&col);
        }
        page.add(&pair);
        let preview = column(GAP);
        let head = row();
        head.pack_start(&current, true, true, 0);
        head.add(&setting("Fade length", &self.reach));
        self.reach.connect_value_changed(|s| {
            if let Some(window) = s.toplevel() {
                window.queue_draw();
            }
        });
        preview.add(&head);
        let list = choices(devices, 0);
        self.attach(&list, true);
        preview.add(&list);
        page.add(&preview);
        page.add(&setting("Preview in the sidebar and Sound", &self.enabled));
        page
    }
}

#[cfg(test)]
pub fn verify_interactions() {
    let lab = Lab::new();
    let items = [("audio-headphones-symbolic", "Headphones")];
    let other = choices(&items, 0);
    lab.attach(&other, false);
    let page = lab.page(&items);
    let samples = page.children()[0].clone().downcast::<Box>().unwrap();
    let mut count = 0;
    for column in samples.children() {
        for child in column.downcast::<Box>().unwrap().children() {
            if let Ok(button) = child.downcast::<RadioButton>() {
                button.set_active(true);
                assert_eq!(
                    button.accessible().unwrap().accessible_name().as_deref(),
                    Some(lab.finish.get().name())
                );
                count += 1;
            }
        }
    }
    assert_eq!(count, 6);
    for enabled in [false, true, false] {
        lab.enabled.set_active(enabled);
        assert_eq!(other.style_context().has_class("gradient-list"), enabled);
        assert!(other.selected_row().is_some());
    }
}

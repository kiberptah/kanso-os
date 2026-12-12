//! Local experiments only. GTK still handles hit testing, focus and selection.
use gtk::cairo::{Context, Extend, Format, ImageSurface, LinearGradient, SurfacePattern};
use gtk::prelude::*;
use gtk::{glib::Propagation, Box, ListBox, RadioButton, StateFlags};
use kanso_studio_core::gradients::{Finish, BANDS, DIRECTIONAL, FEATHERED, SHAPES};
use kanso_studio_core::Mode;
use kanso_ui::*;
use std::cell::Cell;
use std::rc::Rc;

/// Pad the final column to repeat a band's center or extend the transparent
/// end of a shaped mask. No clip seam or second blend at the icon.
fn paint_feather(
    cr: &Context,
    anchor: f64,
    height: f64,
    span: f64,
    finish: Finish,
    fullness: f64,
) -> Result<(), gtk::cairo::Error> {
    let center = height * 0.5;
    let radius = anchor.min(center);
    let scale = cr.target().device_scale().0;
    let length = (span - anchor).max(radius);
    let width = (finish.mask_width(anchor, span) * scale).ceil() as i32 + 1;
    let rows = (height * scale).ceil() as i32;
    let stride = Format::A8.stride_for_width(width as u32)?;
    let mut pixels = vec![0u8; (rows * stride) as usize];
    for y in 0..rows {
        let dy = (f64::from(y) + 0.5) / scale - center;
        for x in 0..width {
            let dx = (f64::from(x) + 0.5) / scale - anchor;
            pixels[(y * stride + x) as usize] =
                (255. * finish.mask(dx, dy, radius, length, fullness)).round() as u8;
        }
    }
    let surface = ImageSurface::create_for_data(pixels, Format::A8, width, rows, stride)?;
    surface.set_device_scale(scale, scale);
    let mask = SurfacePattern::create(surface);
    mask.set_extend(Extend::Pad);
    cr.mask(&mask)
}

// Both sample buttons and choice rows begin with an icon inside a horizontal box.
fn icon_center(widget: &gtk::Bin) -> f64 {
    let position = widget
        .child()
        .and_then(|line| line.downcast::<Box>().ok())
        .and_then(|line| line.children().into_iter().next())
        .and_then(|icon| icon.translate_coordinates(widget, icon.allocated_width() / 2, 0));
    let Some((x, _)) = position else {
        return 20.; // Standard row inset plus half a 16 px icon.
    };
    let x = if widget.direction() == gtk::TextDirection::Rtl {
        widget.allocated_width() - x
    } else {
        x
    };
    f64::from(x.max(1))
}

#[derive(Clone)]
pub struct Lab {
    finish: Rc<Cell<Finish>>,
    mode: Rc<Cell<Mode>>,
    reach: gtk::Scale,
    fullness: gtk::Scale,
    enabled: gtk::Switch,
}

impl Lab {
    pub fn new(mode: Rc<Cell<Mode>>) -> Self {
        let reach = slider(50., "Fade length");
        let fullness = slider(50., "Fullness");
        for scale in [&reach, &fullness] {
            scale.set_width_request(144);
            scale.set_hexpand(false);
            scale.connect_value_changed(|s| {
                if let Some(window) = s.toplevel() {
                    window.queue_draw();
                }
            });
        }
        Self {
            finish: Rc::new(Cell::new(Finish::default())),
            mode,
            reach,
            fullness,
            enabled: styled(gtk::Switch::new(), "ku-switch"),
        }
    }

    fn draw(&self, widget: &gtk::Bin, cr: &Context, finish: Finish, content: f64, selected: bool) {
        let w = f64::from(widget.allocated_width());
        let h = f64::from(widget.allocated_height());
        let span = finish.span(w, content, self.reach.value());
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
        let alpha = if finish.has_cap() && selected {
            let base = match self.mode.get() {
                Mode::Light => 0.36,
                Mode::Dark => 0.30,
            };
            if hover {
                base + 0.04
            } else {
                base
            }
        } else {
            color.alpha()
        };
        let fill = LinearGradient::new(0., 0., span, 0.);
        for n in 0..=48 {
            let t = f64::from(n) / 48.;
            let opacity = finish.fade(t * span, span);
            fill.add_color_stop_rgba(t, color.red(), color.green(), color.blue(), alpha * opacity);
        }
        let _ = cr.set_source(&fill);
        let softness = finish.softness();
        if finish.has_cap() {
            let _ = paint_feather(
                cr,
                icon_center(widget),
                h,
                span,
                finish,
                self.fullness.value(),
            );
        } else if softness > 0. {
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

    pub fn toggle(&self) -> Box {
        let control = setting("Row gradients", &self.enabled);
        control.set_tooltip_text(Some("Preview the chosen gradient in all Studio lists"));
        control.set_margin_end(12);
        control
    }

    pub fn choices(&self, items: &[(&str, &str)], initial: usize) -> ListBox {
        let list = choices(items, initial);
        self.attach(&list, false);
        list
    }

    pub fn attach(&self, list: &ListBox, always: bool) {
        if always || self.enabled.is_active() {
            list.style_context().add_class("gradient-list");
        }
        if !always {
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
                    lab.draw(
                        row.upcast_ref(),
                        cr,
                        lab.finish.get(),
                        content + 24.,
                        row.is_selected(),
                    );
                }
                Propagation::Proceed
            });
        }
    }

    fn samples(
        &self,
        columns: [(&str, &[Finish]); 2],
        group: &mut Option<RadioButton>,
        current: &gtk::Label,
    ) -> Box {
        let pair = row();
        pair.set_homogeneous(true);
        pair.set_spacing(32);
        for (title, options) in columns {
            let col = section(title);
            for &option in options {
                let b = styled(RadioButton::new(), "gradient-sample ku-button");
                b.set_mode(false);
                b.join_group(group.as_ref());
                *group = Some(b.clone());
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
                    lab.draw(b.upcast_ref(), cr, option, 160., true);
                    Propagation::Proceed
                });
                let finish = self.finish.clone();
                let caption = current.clone();
                let fullness = self.fullness.clone();
                b.connect_toggled(move |b| {
                    if b.is_active() {
                        finish.set(option);
                        fullness.set_sensitive(option.has_cap());
                        caption.set_text(option.name());
                        if let Some(window) = b.toplevel() {
                            let style = window.style_context();
                            if option.has_cap() {
                                style.add_class("mist");
                            } else {
                                style.remove_class("mist");
                            }
                            window.queue_draw();
                        }
                    }
                });
                col.add(&b);
            }
            pair.add(&col);
        }
        pair
    }

    pub fn page(&self, devices: &[(&str, &str)]) -> Box {
        let page = column(SECTION);
        let mut group = None;
        let current = label(self.finish.get().name(), "kanso-heading");
        page.add(&self.samples(
            [("Feathered bands", &BANDS), ("Shaped fades", &SHAPES)],
            &mut group,
            &current,
        ));
        let preview = column(GAP);
        let head = row();
        head.pack_start(&current, true, true, 0);
        head.add(&setting("Fade length", &self.reach));
        head.add(&setting("Fullness", &self.fullness));
        let reset = icon_button("edit-undo-symbolic", "Reset fade length and fullness");
        let reach = self.reach.clone();
        let fullness = self.fullness.clone();
        reset.connect_clicked(move |_| {
            reach.set_value(50.);
            fullness.set_value(50.);
        });
        head.add(&reset);
        preview.add(&head);
        let list = choices(devices, 0);
        self.attach(&list, true);
        preview.add(&list);
        page.add(&preview);
        let earlier = gtk::Expander::new(Some("Earlier studies"));
        earlier.add(&self.samples(
            [
                ("Directional", &DIRECTIONAL),
                ("Feathered", &FEATHERED[..2]),
            ],
            &mut group,
            &current,
        ));
        page.add(&earlier);
        page
    }
}

#[test]
fn mist_cap_meets_the_body_at_the_icon_at_both_scales() {
    for scale in [1, 2] {
        let mut surface = ImageSurface::create(Format::A8, 160 * scale, 42 * scale).unwrap();
        surface.set_device_scale(scale.into(), scale.into());
        {
            let cr = Context::new(&surface).unwrap();
            cr.set_source_rgb(1., 1., 1.);
            paint_feather(&cr, 20., 42., 160., Finish::Mist, 50.).unwrap();
        }
        let stride = surface.stride();
        let pixels = surface.data().unwrap();
        let sample = |x: i32, y: i32| pixels[((y * stride + x) * scale) as usize];
        assert_eq!(sample(0, 0), 0);
        assert!(sample(20, 21) > 250);
        // Same radial distance at the leading end and along the top.
        assert_eq!(sample(10, 21), sample(20, 11));
        for y in 0..42 {
            assert_eq!(sample(20, y), sample(150, y));
        }
    }
}

#[cfg(test)]
pub fn verify_interactions() {
    let lab = Lab::new(Rc::new(Cell::new(Mode::Light)));
    let items = [("audio-headphones-symbolic", "Headphones")];
    let other = lab.choices(&items, 0);
    assert!(!lab.enabled.is_active());
    let page = lab.page(&items);
    let samples = page.children()[0].clone().downcast::<Box>().unwrap();
    assert_eq!(lab.finish.get(), Finish::Mist);
    let mut primary = vec![];
    for column in samples.children() {
        for child in column.downcast::<Box>().unwrap().children() {
            if let Ok(button) = child.downcast::<RadioButton>() {
                button.set_active(true);
                assert_eq!(
                    button.accessible().unwrap().accessible_name().as_deref(),
                    Some(lab.finish.get().name())
                );
                assert!(lab.fullness.is_sensitive());
                primary.push(lab.finish.get());
            }
        }
    }
    assert_eq!(primary, BANDS.into_iter().chain(SHAPES).collect::<Vec<_>>());

    fn find<T: IsA<gtk::Widget>>(root: &impl IsA<gtk::Container>) -> Vec<T> {
        let mut found = vec![];
        for child in root.children() {
            if let Ok(widget) = child.clone().downcast::<T>() {
                found.push(widget);
            } else if let Ok(container) = child.downcast::<gtk::Container>() {
                found.extend(find(&container));
            }
        }
        found
    }

    let samples = find::<RadioButton>(&page);
    assert_eq!(samples.len(), 11);
    for option in DIRECTIONAL.into_iter().chain(FEATHERED) {
        let button = samples
            .iter()
            .find(|b| b.accessible().unwrap().accessible_name().as_deref() == Some(option.name()))
            .unwrap();
        button.set_active(true);
        assert_eq!(lab.finish.get(), option);
        assert_eq!(lab.fullness.is_sensitive(), option.has_cap());
        assert_eq!(samples.iter().filter(|b| b.is_active()).count(), 1);
    }
    let demo = find::<ListBox>(&page).pop().unwrap();
    let editor = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
    let gallery = column(0);
    for id in ["sound", "compare", "inputs", "selection", "lab"] {
        gallery.add(&crate::pages::build(id, &editor, &lab));
    }
    let lists = find::<ListBox>(&gallery);
    assert_eq!(lists.len(), 6);
    let selected: Vec<_> = lists
        .iter()
        .map(|list| list.selected_row().unwrap())
        .collect();
    for enabled in [false, true, false] {
        lab.enabled.set_active(enabled);
        assert_eq!(other.style_context().has_class("gradient-list"), enabled);
        assert!(other.selected_row().is_some());
        assert!(demo.style_context().has_class("gradient-list"));
        for (list, row) in lists.iter().zip(&selected) {
            assert_eq!(list.style_context().has_class("gradient-list"), enabled);
            assert_eq!(list.selected_row().as_ref(), Some(row));
        }
    }
}

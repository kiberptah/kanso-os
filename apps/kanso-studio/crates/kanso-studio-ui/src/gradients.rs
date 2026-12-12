//! Local experiments only. GTK still handles hit testing, focus and selection.
use gtk::cairo::{Context, Extend, Format, ImageSurface, LinearGradient, SurfacePattern};
use gtk::prelude::*;
use gtk::{glib::Propagation, Box, ListBox, RadioButton};
use kanso_studio_core::gradients::{Finish, DIRECTIONAL, FEATHERED, FULL_STUDIES};
use kanso_ui::*;
use std::cell::Cell;
use std::rc::Rc;

const REFERENCE: [Finish; 3] = [Finish::Mist, Finish::Full, Finish::Wide];
const EARLIER: [Finish; 4] = [Finish::Fine, Finish::Taper, Finish::Halo, Finish::Pill];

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
    let extra = (finish.overhang(radius) * scale).ceil() / scale;
    let width = ((finish.mask_width(anchor, span) + extra) * scale).ceil() as i32 + 1;
    let rows = (height * scale).ceil() as i32;
    let stride = Format::A8.stride_for_width(width as u32)?;
    let mut pixels = vec![0u8; (rows * stride) as usize];
    for y in 0..rows {
        let dy = (f64::from(y) + 0.5) / scale - center;
        for x in 0..width {
            let dx = (f64::from(x) + 0.5) / scale - anchor - extra;
            pixels[(y * stride + x) as usize] =
                (255. * finish.mask(dx, dy, radius, length, fullness)).round() as u8;
        }
    }
    let surface = ImageSurface::create_for_data(pixels, Format::A8, width, rows, stride)?;
    surface.set_device_scale(scale, scale);
    let mask = SurfacePattern::create(surface);
    mask.set_extend(Extend::Pad);
    // Pad only toward the tail. The first column can have nonzero alpha.
    cr.rectangle(-extra, 0., span + extra, height);
    cr.clip();
    // The source is already anchored to the row. Move only the mask.
    cr.translate(-extra, 0.);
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

// Read the interpolated GTK color, including intermediate frames on exit.
// The border has zero width so GTK never paints a rectangular fill.
fn gradient_color(widget: &gtk::Bin) -> gtk::gdk::RGBA {
    let style = widget.style_context();
    style
        .style_property_for_state("border-top-color", style.state())
        .get()
        .expect("GTK border color is an RGBA")
}

fn fade(finish: Finish, span: f64, color: gtk::gdk::RGBA) -> LinearGradient {
    let fill = LinearGradient::new(0., 0., span, 0.);
    for n in 0..=48 {
        let t = f64::from(n) / 48.;
        let opacity = finish.fade(t * span, span);
        fill.add_color_stop_rgba(
            t,
            color.red(),
            color.green(),
            color.blue(),
            color.alpha() * opacity,
        );
    }
    fill
}

#[derive(Clone, Copy)]
enum MenuFinish {
    Roomy,
    Compact,
    Mist,
    Edge,
}

impl MenuFinish {
    fn draw(self, item: &gtk::MenuItem, cr: &Context) -> Result<(), gtk::cairo::Error> {
        let color = gradient_color(item.upcast_ref());
        if color.alpha() == 0. {
            return Ok(());
        }
        let width = f64::from(item.allocated_width());
        let height = f64::from(item.allocated_height());
        if item.direction() == gtk::TextDirection::Rtl {
            cr.translate(width, 0.);
            cr.scale(-1., 1.);
        }
        // Keep the 36px hit area even for the tighter band. The checkmark
        // is 16px wide and inset 9px from the leading edge.
        let (finish, inset, span) = match self {
            Self::Roomy => (Finish::Roomy, 0., width),
            Self::Compact => (Finish::Roomy, 4., width * 0.78),
            Self::Mist => (Finish::Mist, 0., width),
            Self::Edge => {
                let glow = LinearGradient::new(0., 0., width, 0.);
                for (offset, opacity) in
                    [(0., 2.), (0.012, 2.), (0.018, 0.8), (0.5, 0.22), (1., 0.)]
                {
                    glow.add_color_stop_rgba(
                        offset,
                        color.red(),
                        color.green(),
                        color.blue(),
                        color.alpha() * opacity,
                    );
                }
                cr.set_source(&glow)?;
                cr.rectangle(0., 4., width, height - 8.);
                return cr.fill();
            }
        };
        cr.set_source(fade(finish, span, color))?;
        cr.translate(0., inset);
        // GTK clips menu children at the row boundary. Leave room for
        // Roomy's overhang so the fade reaches zero before that edge.
        let band = height - 2. * inset;
        let radius = band * 0.5;
        let anchor = (radius + finish.overhang(radius)).max(17.);
        paint_feather(cr, anchor, band, span, finish, 50.)
    }
}

#[derive(Clone)]
pub struct Lab {
    finish: Rc<Cell<Finish>>,
    reach: gtk::Scale,
    fullness: gtk::Scale,
    enabled: gtk::Switch,
}

impl Lab {
    pub fn new() -> Self {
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
            reach,
            fullness,
            enabled: styled(gtk::Switch::new(), "ku-switch"),
        }
    }

    fn draw(&self, widget: &gtk::Bin, cr: &Context, finish: Finish, content: f64) {
        let color = gradient_color(widget);
        let alpha = color.alpha();
        if alpha == 0. {
            return;
        }
        let w = f64::from(widget.allocated_width());
        let h = f64::from(widget.allocated_height());
        let span = finish.span(w, content, self.reach.value());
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
        let _ = cr.set_source(fade(finish, span, color));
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
        control.set_tooltip_text(Some(
            "Preview the chosen list gradient and Compact Roomy dropdowns",
        ));
        control.set_margin_end(12);
        control
    }

    fn bind_gradient(&self, widget: &impl IsA<gtk::Widget>, class: &'static str, always: bool) {
        if always || self.enabled.is_active() {
            widget.style_context().add_class(class);
        }
        if !always {
            let context = widget.style_context();
            self.enabled.connect_active_notify(move |s| {
                if s.is_active() {
                    context.add_class(class);
                } else {
                    context.remove_class(class);
                }
            });
        }
    }

    pub fn dropdown(&self, options: &[&str]) -> gtk::ComboBoxText {
        self.menu_sample(options, None)
    }

    fn menu_sample(&self, options: &[&str], sample: Option<MenuFinish>) -> gtk::ComboBoxText {
        let combo = menu(options);
        for popup in gtk::Menu::for_attach_widget(&combo) {
            let Ok(popup) = popup.downcast::<gtk::Menu>() else {
                continue;
            };
            self.bind_gradient(&popup, "gradient-menu", sample.is_some());
            let finish = sample.unwrap_or(MenuFinish::Compact);
            for item in popup.children() {
                let Ok(item) = item.downcast::<gtk::MenuItem>() else {
                    continue;
                };
                item.connect_draw(move |item, cr| {
                    if item
                        .parent()
                        .is_some_and(|p| p.style_context().has_class("gradient-menu"))
                        && cr.save().is_ok()
                    {
                        let _ = finish.draw(item, cr);
                        let _ = cr.restore();
                    }
                    Propagation::Proceed
                });
            }
        }
        combo
    }

    fn dropdown_samples(&self) -> Box {
        let samples = row();
        samples.set_homogeneous(true);
        for (name, finish) in [
            ("A   Roomy", MenuFinish::Roomy),
            ("B   Compact Roomy", MenuFinish::Compact),
            ("C   Mist", MenuFinish::Mist),
            ("D   Edge glow", MenuFinish::Edge),
        ] {
            let field = column(8);
            field.add(&label(name, "kanso-body-medium"));
            let combo = self.menu_sample(&["Stereo", "Mono", "Surround"], Some(finish));
            if let Some(accessible) = combo.accessible() {
                accessible.set_name(name);
            }
            field.add(&combo);
            samples.add(&field);
        }
        samples
    }

    pub fn choices(&self, items: &[(&str, &str)], initial: usize) -> ListBox {
        let list = choices(items, initial);
        self.attach(&list, false);
        list
    }

    pub fn attach(&self, list: &ListBox, always: bool) {
        self.bind_gradient(list, "gradient-list", always);
        for item in list.children() {
            let row = item.downcast::<gtk::ListBoxRow>().unwrap();
            let lab = self.clone();
            row.connect_draw(move |row, cr| {
                if always || lab.enabled.is_active() {
                    let content = row.child().map_or(0., |c| f64::from(c.preferred_width().1));
                    lab.draw(row.upcast_ref(), cr, lab.finish.get(), content + 24.);
                }
                Propagation::Proceed
            });
            crate::focus::side_mark(&row);
        }
    }

    fn samples(
        &self,
        columns: [(&str, &[Finish]); 2],
        group: &mut Option<RadioButton>,
        current: &gtk::Label,
        icons: &mut Vec<gtk::Image>,
    ) -> Box {
        let pair = row();
        pair.set_homogeneous(true);
        pair.set_spacing(32);
        for (title, options) in columns {
            let col = section(title);
            for &option in options {
                let b = styled(RadioButton::new(), "gradient-sample ku-button");
                if option.has_cap() {
                    b.style_context().add_class("mist");
                }
                b.set_mode(false);
                b.join_group(group.as_ref());
                *group = Some(b.clone());
                let line = row();
                let symbol = icon("audio-headphones-symbolic");
                line.add(&symbol);
                icons.push(symbol);
                line.add(&body(option.name()));
                line.add(&styled(icon("object-select-symbolic"), "gradient-check"));
                b.add(&line);
                b.set_active(option == self.finish.get());
                if let Some(a) = b.accessible() {
                    a.set_name(option.name());
                }
                let lab = self.clone();
                b.connect_draw(move |b, cr| {
                    lab.draw(b.upcast_ref(), cr, option, 160.);
                    Propagation::Proceed
                });
                crate::focus::side_mark(&b);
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
        let mut icons = Vec::new();
        let current = label(self.finish.get().name(), "kanso-heading");
        page.add(&self.samples(
            [
                ("Spread", &REFERENCE),
                ("Around the icon", &FULL_STUDIES[1..]),
            ],
            &mut group,
            &current,
            &mut icons,
        ));
        page.add(&self.dropdown_samples());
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
        crate::focus::side_mark(&earlier);
        let previous = [DIRECTIONAL.as_slice(), &FEATHERED[..2]].concat();
        earlier.add(&self.samples(
            [
                ("Original gradients", &previous),
                ("Other shapes", &EARLIER),
            ],
            &mut group,
            &current,
            &mut icons,
        ));
        page.add(&earlier);
        list.set_tooltip_text(Some(
            "Select a device to compare its icon across all shapes",
        ));
        let symbols = devices
            .iter()
            .map(|(name, _)| name.to_string())
            .collect::<Vec<_>>();
        list.connect_row_selected(move |_, selected| {
            if let Some(row) = selected {
                let name = &symbols[row.index() as usize];
                for symbol in &icons {
                    symbol.set_from_icon_name(Some(name), gtk::IconSize::Button);
                }
            }
        });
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

#[test]
fn full_variants_extend_into_the_gutter_at_both_scales() {
    for scale in [1, 2] {
        for finish in FULL_STUDIES {
            let mut surface = ImageSurface::create(Format::A8, 120 * scale, 42 * scale).unwrap();
            surface.set_device_scale(scale.into(), scale.into());
            {
                let cr = Context::new(&surface).unwrap();
                cr.translate(10., 0.);
                cr.set_source_rgb(1., 1., 1.);
                paint_feather(&cr, 20., 42., 110., finish, 50.).unwrap();
            }
            let stride = surface.stride();
            let pixels = surface.data().unwrap();
            let sample = |x: i32| pixels[((21 * stride + x) * scale) as usize];
            assert!(sample(0) < 3);
            assert!(sample(9) > 0);
            assert_eq!(sample(30), 255);
            assert_eq!(sample(60), sample(100));
        }
    }
}

#[cfg(test)]
pub fn verify_states(selected_alpha: f64) {
    use gtk::StateFlags;
    let lab = Lab::new();
    let items = [
        ("audio-headphones-symbolic", "Headphones"),
        ("audio-speakers-symbolic", "Speakers"),
    ];
    let list = lab.choices(&items, 0);
    // Keep the window unmapped so GTK resolves the endpoint of each transition.
    let window = styled(gtk::OffscreenWindow::new(), "studio mist");
    window.add(&list);
    let selected = list.selected_row().unwrap();
    let other = list.row_at_index(1).unwrap();
    let paint = |r: &gtk::ListBoxRow| gradient_color(r.upcast_ref());
    let token = |name| other.style_context().lookup_color(name).unwrap();
    lab.enabled.set_active(true);
    assert_eq!(paint(&other).alpha(), 0.);
    other.set_state_flags(StateFlags::PRELIGHT, false);
    assert_eq!(paint(&other), token("kanso_hover"));
    other.set_state_flags(StateFlags::ACTIVE, false);
    assert_eq!(paint(&other), token("kanso_pressed"));
    other.unset_state_flags(StateFlags::ACTIVE);
    assert_eq!(paint(&other), token("kanso_hover"));
    other.unset_state_flags(StateFlags::PRELIGHT);
    assert_eq!(paint(&other).alpha(), 0.);

    assert!((paint(&selected).alpha() - selected_alpha).abs() < 1e-6);
    selected.set_state_flags(StateFlags::PRELIGHT, false);
    let hover = paint(&selected);
    assert!((hover.alpha() - selected_alpha - 0.04).abs() < 1e-6);
    selected.set_state_flags(StateFlags::ACTIVE, false);
    assert!(paint(&selected).alpha() > hover.alpha());
    selected.unset_state_flags(StateFlags::ACTIVE);
    assert_eq!(paint(&selected), hover);
    list.select_row(Some(&other));
    assert_eq!(paint(&selected), token("kanso_hover"));
    lab.enabled.set_active(false);
    assert_eq!(paint(&other).alpha(), 0.);
    assert_eq!(list.selected_row().unwrap(), other);
}

#[cfg(test)]
pub fn verify_interactions() {
    let lab = Lab::new();
    let items = [
        ("audio-headphones-symbolic", "Headphones"),
        ("video-display-symbolic", "Display"),
    ];
    let other = lab.choices(&items, 0);
    assert!(!lab.enabled.is_active());
    let page = lab.page(&items);
    let samples = page.children()[0].clone().downcast::<Box>().unwrap();
    assert_eq!(lab.finish.get(), Finish::Roomy);
    let initial = find::<RadioButton>(&page)
        .into_iter()
        .find(|b| b.is_active())
        .unwrap();
    assert_eq!(
        initial.accessible().unwrap().accessible_name().as_deref(),
        Some(Finish::Roomy.name())
    );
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
    assert_eq!(
        primary,
        [Finish::Mist, Finish::Full]
            .into_iter()
            .chain(FULL_STUDIES)
            .collect::<Vec<_>>()
    );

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
    assert_eq!(samples.len(), 15);
    for option in DIRECTIONAL.into_iter().chain(FEATHERED).chain(EARLIER) {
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
    demo.select_row(demo.row_at_index(1).as_ref());
    for sample in &samples {
        let icons = find::<gtk::Image>(sample);
        assert_eq!(icons[0].icon_name().as_deref(), Some(items[1].0));
    }
    let editor = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
    let gallery = column(0);
    for id in ["sound", "compare", "inputs", "selection", "lab"] {
        gallery.add(&crate::pages::build(id, &editor, &lab));
    }
    let samples = find::<gtk::ComboBoxText>(&page);
    assert_eq!(samples.len(), 4);
    let is_gradient = |combo: &gtk::ComboBoxText| {
        gtk::Menu::for_attach_widget(combo)[0]
            .style_context()
            .has_class("gradient-menu")
    };
    samples[1].set_active(Some(2));
    assert_eq!(samples[0].active(), Some(0));
    let profile = find::<gtk::ComboBoxText>(&gallery).remove(0);
    profile.set_active(Some(1));
    let lists = find::<ListBox>(&gallery);
    assert_eq!(lists.len(), 6);
    let selected: Vec<_> = lists
        .iter()
        .map(|list| list.selected_row().unwrap())
        .collect();
    for enabled in [false, true, false] {
        lab.enabled.set_active(enabled);
        assert!(samples.iter().all(is_gradient));
        assert_eq!(samples[1].active(), Some(2));
        assert_eq!(is_gradient(&profile), enabled);
        assert_eq!(profile.active(), Some(1));
        assert_eq!(other.style_context().has_class("gradient-list"), enabled);
        assert!(other.selected_row().is_some());
        assert!(demo.style_context().has_class("gradient-list"));
        for (list, row) in lists.iter().zip(&selected) {
            assert_eq!(list.style_context().has_class("gradient-list"), enabled);
            assert_eq!(list.selected_row().as_ref(), Some(row));
        }
    }
}

/// Spread the few available dark-theme brightness steps across pixels instead
/// of letting each step draw a line the entire width of the sidebar.
fn sidebar_mask(width: i32, scale: i32, dark: bool) -> Result<SurfacePattern, gtk::cairo::Error> {
    // Light has more intermediate shades, so it needs less dithering.
    let spread = if dark { 12. } else { 3. };
    let rows = 104 * scale;
    let stride = Format::A8.stride_for_width(width as u32)?;
    let mut pixels = vec![0; (rows * stride) as usize];
    let mut seed = 1u32;
    for y in 0..rows {
        for x in 0..width {
            // Fixed noise keeps the transition still during redraws.
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let jitter = f64::from(seed) / f64::from(u32::MAX) - 0.5;
            let position = (f64::from(y) + 0.5) / f64::from(scale);
            let t = ((position + jitter * spread - 26.) / 70.).clamp(0., 1.);
            pixels[(y * stride + x) as usize] = (255. * t * t * (3. - 2. * t)).round() as u8;
        }
    }
    let surface = ImageSurface::create_for_data(pixels, Format::A8, width, rows, stride)?;
    surface.set_device_scale(scale.into(), scale.into());
    let mask = SurfacePattern::create(surface);
    mask.set_extend(Extend::Pad);
    Ok(mask)
}

pub fn sidebar_fade(sidebar: &Box) {
    let cache = std::cell::RefCell::new(None);
    sidebar.connect_draw(move |widget, cr| {
        let scale = widget.scale_factor();
        let Some(color) = widget.style_context().lookup_color("kanso_bg_elevated") else {
            return Propagation::Proceed;
        };
        let dark = color.green() < 0.5;
        let key = (widget.allocated_width() * scale, scale, dark);
        let mut cached = cache.borrow_mut();
        if cached.as_ref().map(|(old, _)| *old) != Some(key) {
            *cached = sidebar_mask(key.0, scale, dark)
                .ok()
                .map(|mask| (key, mask));
        }
        if let Some((_, mask)) = cached.as_ref() {
            cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
            let _ = cr.mask(mask);
        }
        Propagation::Proceed
    });
}

#[test]
fn sidebar_fade_has_clear_top_and_solid_tail() {
    for scale in [1, 2] {
        for dark in [true, false] {
            let mask = sidebar_mask(64, scale, dark).unwrap();
            let mut surface = ImageSurface::create(Format::A8, 64, 130 * scale).unwrap();
            let cr = Context::new(&surface).unwrap();
            cr.scale(scale.into(), scale.into());
            cr.mask(&mask).unwrap();
            drop(cr);
            let pixels = surface.data().unwrap();
            let row = |y: usize| y * scale as usize * 64;
            assert!(pixels[..row(20)].iter().all(|&a| a == 0));
            assert!(pixels[row(103)..].iter().all(|&a| a == 255));
            let mid = &pixels[row(61)..row(61) + 64];
            assert!(mid.iter().any(|a| *a != mid[0]));
        }
    }
}

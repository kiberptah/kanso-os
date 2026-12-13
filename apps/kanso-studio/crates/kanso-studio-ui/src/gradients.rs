//! Local experiments only. GTK still handles hit testing, focus and selection.
use crate::settings;
use gtk::cairo::{Context, Extend, Format, ImageSurface, LinearGradient, SurfacePattern};
use gtk::prelude::*;
use gtk::{glib::Propagation, Box, ListBox, RadioButton};
#[cfg(test)]
use kanso_studio_core::gradients::FULL_STUDIES;
use kanso_studio_core::gradients::{Finish, DIRECTIONAL, FEATHERED};
use kanso_ui::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const EARLIER: [Finish; 7] = [
    Finish::Fine,
    Finish::Taper,
    Finish::Halo,
    Finish::Pill,
    Finish::Wide,
    Finish::Offset,
    Finish::Cushion,
];

#[derive(Clone, Copy, PartialEq)]
struct MaskShape {
    anchor: f64,
    height: f64,
    span: f64,
    finish: Finish,
    fullness: f64,
    scale: f64,
}

// Each draw handler owns one mask. GTK animates the source color every
// frame, while the much costlier coverage calculation normally stays fixed.
#[derive(Clone, Default)]
struct Feather(RefCell<Option<(MaskShape, SurfacePattern)>>);

impl Feather {
    fn paint(
        &self,
        cr: &Context,
        anchor: f64,
        height: f64,
        span: f64,
        finish: Finish,
        fullness: f64,
    ) -> Result<(), gtk::cairo::Error> {
        let scale = cr.target().device_scale().0;
        let shape = MaskShape {
            anchor,
            height,
            span,
            finish,
            fullness,
            scale,
        };
        let extra = (finish.overhang(anchor.min(height / 2.)) * scale).ceil() / scale;
        let mut last = self.0.borrow_mut();
        let mask = match last.as_ref() {
            Some((key, mask)) if *key == shape => mask,
            _ => &last.insert((shape, shape.rasterize(extra)?)).1,
        };
        // Pad only toward the tail. The first column can have nonzero alpha.
        cr.rectangle(-extra, 0., span + extra, height);
        cr.clip();
        // The source is already anchored to the row. Move only the mask.
        cr.translate(-extra, 0.);
        cr.mask(mask)
    }
}

impl MaskShape {
    fn rasterize(self, extra: f64) -> Result<SurfacePattern, gtk::cairo::Error> {
        let Self {
            anchor,
            height,
            span,
            finish,
            fullness,
            scale,
        } = self;
        let center = height * 0.5;
        let radius = anchor.min(center);
        // Give two-line rows the same vertical coverage without widening the icon cap.
        let vertical = if finish == Finish::Roomy {
            radius / center
        } else {
            1.
        };
        let length = (span - anchor).max(radius);
        let width = ((finish.mask_width(anchor, span) + extra) * scale).ceil() as i32 + 1;
        let rows = (height * scale).ceil() as i32;
        let stride = Format::A8.stride_for_width(width as u32)?;
        let mut pixels = vec![0u8; (rows * stride) as usize];
        for y in 0..rows {
            let dy = ((f64::from(y) + 0.5) / scale - center) * vertical;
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
        Ok(mask)
    }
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
    fn draw(self, item: &gtk::MenuItem, cr: &Context, lab: &Lab) -> Result<(), gtk::cairo::Error> {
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
            Self::Roomy => (
                Finish::Roomy,
                0.,
                Finish::Roomy.span(width, 100., lab.reach.value()),
            ),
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
        lab.feather
            .paint(cr, anchor, band, span, finish, lab.fullness.value())
    }
}

#[derive(Clone)]
struct Lab {
    feather: Feather,
    finish: Rc<Cell<Finish>>,
    reach: gtk::Scale,
    fullness: gtk::Scale,
    enabled: Option<gtk::Switch>,
}

impl Lab {
    fn new(finish: Finish, enabled: Option<&gtk::Switch>) -> Self {
        let reach = slider(50., "Fade length");
        let fullness = slider(50., "Fullness");
        for scale in [&reach, &fullness] {
            scale.style_context().add_class("gradient-adjustment");
            scale.set_hexpand(false);
            scale.connect_value_changed(|s| {
                if let Some(window) = s.toplevel() {
                    window.queue_draw();
                }
            });
        }
        Self {
            feather: Feather::default(),
            finish: Rc::new(Cell::new(finish)),
            reach,
            fullness,
            enabled: enabled.cloned(),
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
            let _ = self.feather.paint(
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

    fn bind_gradient(&self, widget: &impl IsA<gtk::Widget>, class: &'static str) {
        let context = widget.style_context();
        context.add_class(class);
        let Some(toggle) = &self.enabled else { return };
        toggle.connect_active_notify(move |s| {
            if s.is_active() {
                context.add_class(class);
            } else {
                context.remove_class(class);
            }
        });
    }

    fn menu_sample(&self, options: &[&str], finish: MenuFinish) -> gtk::ComboBoxText {
        let combo = menu(options);
        for popup in gtk::Menu::for_attach_widget(&combo) {
            let Ok(popup) = popup.downcast::<gtk::Menu>() else {
                continue;
            };
            self.bind_gradient(&popup, "gradient-menu");
            for item in popup.children() {
                let Ok(item) = item.downcast::<gtk::MenuItem>() else {
                    continue;
                };
                let lab = self.clone();
                item.connect_draw(move |item, cr| {
                    if item
                        .parent()
                        .is_some_and(|p| p.style_context().has_class("gradient-menu"))
                        && cr.save().is_ok()
                    {
                        let _ = finish.draw(item, cr, &lab);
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
            ("B   Compact Roomy", MenuFinish::Compact),
            ("C   Mist", MenuFinish::Mist),
            ("D   Edge glow", MenuFinish::Edge),
        ] {
            let field = column(8);
            field.add(&label(name, "kanso-body-medium"));
            let combo = self.menu_sample(&["Stereo", "Mono", "Surround"], finish);
            if let Some(accessible) = combo.accessible() {
                accessible.set_name(name);
            }
            field.add(&combo);
            samples.add(&field);
        }
        samples
    }

    fn attach(&self, list: &ListBox) {
        self.bind_gradient(list, "gradient-list");
        if self.finish.get().has_cap() {
            list.style_context().add_class("mist");
        }
        for item in list.children() {
            let row = item.downcast::<gtk::ListBoxRow>().unwrap();
            let lab = self.clone();
            row.connect_draw(move |row, cr| {
                if lab.enabled.as_ref().is_none_or(gtk::Switch::is_active) {
                    let content = row.child().map_or(0., |c| f64::from(c.preferred_width().1));
                    lab.draw(row.upcast_ref(), cr, lab.finish.get(), content + 24.);
                }
                Propagation::Proceed
            });
            crate::focus::side_mark(&row);
        }
    }

    fn samples(&self, preview: &ListBox, current: &gtk::Label, icons: &mut Vec<gtk::Image>) -> Box {
        let pair = row();
        pair.set_homogeneous(true);
        pair.set_spacing(32);
        let mut group = None;
        let first = [DIRECTIONAL.as_slice(), &FEATHERED, &[Finish::Full]].concat();
        for (title, options) in [
            ("Edges and fades", first.as_slice()),
            ("Bands and caps", &EARLIER),
        ] {
            let col = section(title);
            for &option in options {
                let b = styled(RadioButton::new(), "gradient-sample ku-button");
                if option.has_cap() {
                    b.style_context().add_class("mist");
                }
                b.set_mode(false);
                b.join_group(group.as_ref());
                group = Some(b.clone());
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
                let preview = preview.clone();
                b.connect_toggled(move |b| {
                    if b.is_active() {
                        finish.set(option);
                        fullness.set_sensitive(option.has_cap());
                        caption.set_text(option.name());
                        let style = preview.style_context();
                        if option.has_cap() {
                            style.add_class("mist");
                        } else {
                            style.remove_class("mist");
                        }
                        preview.queue_draw();
                    }
                });
                col.add(&b);
            }
            pair.add(&col);
        }
        pair
    }

    fn adjustments(&self) -> Box {
        let head = row();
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
        head
    }

    fn earlier(&self, devices: &[(&str, &str)]) -> gtk::Expander {
        let earlier = gtk::Expander::new(None);
        earlier.set_label_widget(Some(&label("Earlier studies", "kanso-body-lg")));
        crate::focus::side_mark(&earlier);
        let archive = column(SECTION);
        archive.set_margin_top(16);
        let mut icons = Vec::new();
        let current = label(self.finish.get().name(), "kanso-heading");
        let list = choices(devices, 0);
        self.attach(&list);
        archive.add(&self.samples(&list, &current, &mut icons));
        let preview = column(8);
        let head = row();
        head.pack_start(&current, true, true, 0);
        head.add(&self.adjustments());
        preview.add(&head);
        preview.add(&list);
        archive.add(&preview);
        archive.add(&self.dropdown_samples());
        earlier.add(&archive);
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
        earlier
    }

    fn showcase(devices: &[(&str, &str)]) -> Box {
        let enabled = settings::toggle(true);
        let lab = Self::new(Finish::Roomy, Some(&enabled));
        let page = column(SECTION);
        let controls = row();
        let toggle = setting("Roomy highlights", &enabled);
        toggle.set_tooltip_text(Some("Compare Roomy with flat highlights on this page"));
        controls.add(&toggle);
        let adjustments = lab.adjustments();
        enabled
            .bind_property("active", &adjustments, "sensitive")
            .sync_create()
            .build();
        controls.pack_end(&adjustments, false, false, 0);
        page.add(&controls);

        let places = choices(
            &[
                ("user-home-symbolic", "Home"),
                ("folder-documents-symbolic", "Documents"),
                ("folder-download-symbolic", "Downloads"),
                ("folder-pictures-symbolic", "Pictures"),
            ],
            1,
        );
        let output = styled(ListBox::new(), "ku-choices");
        output.set_selection_mode(gtk::SelectionMode::Browse);
        for (&(symbol, name), detail) in devices.iter().zip(["Bluetooth", "Built-in audio", "HDMI"])
        {
            let line = row();
            line.add(&icon(symbol));
            let text = column(3);
            text.add(&label(name, "kanso-body-lg"));
            text.add(&supporting(detail));
            text.set_valign(gtk::Align::Center);
            line.add(&text);
            line.set_height_request(50);
            output.add(&line);
        }
        output.select_row(output.row_at_index(0).as_ref());

        let files = styled(ListBox::new(), "ku-choices");
        files.set_selection_mode(gtk::SelectionMode::Browse);
        for (symbol, name, size) in [
            ("image-x-generic-symbolic", "Coast.jpg", "4.2 MB"),
            ("text-x-generic-symbolic", "Field notes.txt", "12 KB"),
            ("audio-x-generic-symbolic", "Waves.flac", "18 MB"),
        ] {
            let line = row();
            line.add(&icon(symbol));
            line.add(&body(name));
            line.pack_end(&supporting(size), false, false, 0);
            files.add(&line);
        }
        files.select_row(files.row_at_index(2).as_ref());
        for list in [&places, &output, &files] {
            lab.attach(list);
        }
        let menus = column(6);
        for (name, options) in [
            ("Profile", ["Stereo", "Mono", "Surround"]),
            ("Power mode", ["Balanced", "Power saver", "Performance"]),
            ("Text size", ["Default", "Large", "Extra large"]),
        ] {
            let menu = lab.menu_sample(&options, MenuFinish::Roomy);
            menu.style_context().add_class("gradient-dropdown");
            menus.add(&settings::preference(name, &menu));
        }
        for (left, right) in [
            (
                settings::group("Sidebar", &places),
                settings::group("Audio output", &output),
            ),
            (
                settings::group("Recent files", &files),
                settings::group("Dropdowns", &menus),
            ),
        ] {
            let pair = row();
            pair.set_homogeneous(true);
            pair.set_spacing(SECTION);
            for group in [left, right] {
                pair.add(&styled(group, "ku-panel gradient-example"));
            }
            page.add(&pair);
        }
        page
    }
}

pub fn page(devices: &[(&str, &str)]) -> Box {
    let page = Lab::showcase(devices);
    page.add(&Lab::new(Finish::Mist, None).earlier(devices));
    page
}

#[test]
fn mask_survives_color_changes_and_tracks_geometry() {
    let feather = Feather::default();
    let surface = ImageSurface::create(Format::A8, 320, 84).unwrap();
    let paint = |alpha, fullness| {
        let cr = Context::new(&surface).unwrap();
        cr.set_source_rgba(1., 1., 1., alpha);
        feather
            .paint(&cr, 20., 42., 160., Finish::Roomy, fullness)
            .unwrap();
        feather.0.borrow().as_ref().unwrap().1.clone()
    };
    let normal = paint(0.3, 50.);
    assert_eq!(normal.to_raw_none(), paint(0.5, 50.).to_raw_none());
    let changed = paint(0.5, 75.);
    assert_ne!(normal.to_raw_none(), changed.to_raw_none());
    surface.set_device_scale(2., 2.);
    assert_ne!(changed.to_raw_none(), paint(0.5, 75.).to_raw_none());
}

#[test]
fn mist_cap_meets_the_body_at_the_icon_at_both_scales() {
    for scale in [1, 2] {
        let mut surface = ImageSurface::create(Format::A8, 160 * scale, 42 * scale).unwrap();
        surface.set_device_scale(scale.into(), scale.into());
        {
            let cr = Context::new(&surface).unwrap();
            cr.set_source_rgb(1., 1., 1.);
            Feather::default()
                .paint(&cr, 20., 42., 160., Finish::Mist, 50.)
                .unwrap();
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
fn roomy_covers_both_lines_without_widening_the_cap() {
    for scale in [1, 2] {
        let mut surface = ImageSurface::create(Format::A8, 120 * scale, 56 * scale).unwrap();
        surface.set_device_scale(scale.into(), scale.into());
        {
            let cr = Context::new(&surface).unwrap();
            cr.translate(10., 0.);
            cr.set_source_rgb(1., 1., 1.);
            Feather::default()
                .paint(&cr, 20., 56., 110., Finish::Roomy, 50.)
                .unwrap();
        }
        let stride = surface.stride();
        let pixels = surface.data().unwrap();
        let sample = |x: i32, y: i32| pixels[((y * stride + x) * scale) as usize];
        assert_eq!(sample(0, 28), 0);
        assert!(sample(30, 0) < 4);
        assert!(sample(30, 12) > 160);
        assert!(sample(30, 43) > 160);
        assert!(sample(30, 55) < 4);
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
                Feather::default()
                    .paint(&cr, 20., 42., 110., finish, 50.)
                    .unwrap();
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
    let enabled = settings::toggle(true);
    let lab = Lab::new(Finish::Roomy, Some(&enabled));
    let items = [
        ("audio-headphones-symbolic", "Headphones"),
        ("audio-speakers-symbolic", "Speakers"),
    ];
    let list = choices(&items, 0);
    lab.attach(&list);
    // Keep the window unmapped so GTK resolves the endpoint of each transition.
    let window = styled(gtk::OffscreenWindow::new(), "studio");
    window.add(&list);
    let selected = list.selected_row().unwrap();
    let other = list.row_at_index(1).unwrap();
    let paint = |r: &gtk::ListBoxRow| gradient_color(r.upcast_ref());
    let token = |name| other.style_context().lookup_color(name).unwrap();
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
    enabled.set_active(false);
    assert_eq!(paint(&other).alpha(), 0.);
    assert_eq!(list.selected_row().unwrap(), other);
}

#[cfg(test)]
pub fn verify_interactions() {
    use crate::find;
    let items = [
        ("audio-headphones-symbolic", "Headphones"),
        ("video-display-symbolic", "Display"),
    ];
    let page = page(&items);
    let earlier = find::<gtk::Expander>(page.upcast_ref()).pop().unwrap();
    assert!(!earlier.is_expanded());
    let toggle = find::<gtk::Switch>(page.upcast_ref()).pop().unwrap();
    assert!(toggle.is_active());
    let mut examples = find::<ListBox>(page.upcast_ref());
    let demo = examples.pop().unwrap();
    assert_eq!(examples.len(), 3);
    let sliders = find::<gtk::Scale>(page.upcast_ref());
    assert_eq!(sliders.len(), 4);
    sliders[0].set_value(80.);
    sliders[1].set_value(65.);
    assert_eq!(sliders[2].value(), 50.);
    assert_eq!(sliders[3].value(), 50.);
    let reset = find::<gtk::Button>(page.upcast_ref())
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == Some("Reset fade length and fullness"))
        .unwrap();
    reset.emit_clicked();
    assert_eq!(sliders[0].value(), 50.);
    assert_eq!(sliders[1].value(), 50.);

    earlier.set_expanded(true);
    let samples = find::<RadioButton>(earlier.upcast_ref());
    assert_eq!(samples.len(), 14);
    for option in DIRECTIONAL
        .into_iter()
        .chain(FEATHERED)
        .chain([Finish::Full])
        .chain(EARLIER)
    {
        assert_ne!(option, Finish::Roomy);
        let button = samples
            .iter()
            .find(|b| b.accessible().unwrap().accessible_name().as_deref() == Some(option.name()))
            .unwrap();
        button.set_active(true);
        assert!(find::<gtk::Label>(earlier.upcast_ref())
            .iter()
            .any(|l| l.style_context().has_class("kanso-heading") && l.text() == option.name()));
        assert_eq!(demo.style_context().has_class("mist"), option.has_cap());
        assert_eq!(sliders[3].is_sensitive(), option.has_cap());
        assert!(sliders[1].is_sensitive());
        assert!(examples.iter().all(|l| l.style_context().has_class("mist")));
        assert_eq!(samples.iter().filter(|b| b.is_active()).count(), 1);
    }
    demo.select_row(demo.row_at_index(1).as_ref());
    for sample in &samples {
        let icons = find::<gtk::Image>(sample.upcast_ref());
        assert_eq!(icons[0].icon_name().as_deref(), Some(items[1].0));
    }
    let editor = gtk::TextBuffer::new(None::<&gtk::TextTagTable>);
    let gallery = column(0);
    for id in ["sound", "compare", "inputs", "selection", "lab"] {
        gallery.add(&crate::pages::build(id, &editor));
    }
    let menus = find::<gtk::ComboBoxText>(page.upcast_ref());
    assert_eq!(menus.len(), 6);
    let is_gradient = |combo: &gtk::ComboBoxText| {
        gtk::Menu::for_attach_widget(combo)[0]
            .style_context()
            .has_class("gradient-menu")
    };
    menus[1].set_active(Some(2));
    menus[4].set_active(Some(1));
    let profile = find::<gtk::ComboBoxText>(gallery.upcast_ref()).remove(0);
    profile.set_active(Some(1));
    let lists = find::<ListBox>(gallery.upcast_ref());
    assert_eq!(lists.len(), 6);
    let selected: Vec<_> = lists
        .iter()
        .chain(&examples)
        .map(|list| list.selected_row().unwrap())
        .collect();
    for enabled in [true, false, true] {
        toggle.set_active(enabled);
        assert_eq!(sliders[0].is_sensitive(), enabled);
        assert!(menus[..3].iter().all(|menu| is_gradient(menu) == enabled));
        assert!(menus[3..].iter().all(is_gradient));
        assert_eq!(menus[0].active(), Some(0));
        assert_eq!(menus[1].active(), Some(2));
        assert_eq!(menus[4].active(), Some(1));
        assert!(!is_gradient(&profile));
        assert_eq!(profile.active(), Some(1));
        assert!(demo.style_context().has_class("gradient-list"));
        for (list, row) in lists.iter().chain(&examples).zip(&selected) {
            assert_eq!(
                list.style_context().has_class("gradient-list"),
                enabled && examples.contains(list)
            );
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

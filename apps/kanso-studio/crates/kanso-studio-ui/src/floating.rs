//! Local file-preview actions for comparing the elevation of GTK surfaces.
use gtk::{gdk, glib, prelude::*};
use kanso_ui::*;

fn elevation(widget: &impl IsA<gtk::Widget>, strong: &gtk::Switch) {
    let style = widget.style_context();
    style.add_class("float-sample");
    if strong.is_active() {
        style.add_class("high");
    }
    strong.connect_active_notify(move |s| {
        if s.is_active() {
            style.add_class("high");
        } else {
            style.remove_class("high");
        }
    });
}

// Wayfire clips acrylic to rectangular popup geometry. Shadow alpha in the
// transparent corners would therefore produce four square patches of blur.
fn soften_corners(cr: &gtk::cairo::Context, frame: gtk::Allocation) {
    use gtk::cairo::{LinearGradient, Operator};
    const R: f64 = 14.; // menu.float-sample radius
    for (x, sx) in [(frame.x(), 1.), (frame.x() + frame.width(), -1.)] {
        for (y, sy) in [(frame.y(), 1.), (frame.y() + frame.height(), -1.)] {
            let _ = cr.save();
            cr.translate(x.into(), y.into());
            cr.scale(sx, sy);
            // Keep the glass and its rim intact. Feather only the cast shadow.
            let (left, top, _, _) = cr.clip_extents().unwrap();
            let right = frame.width() as f64 / 2.;
            let bottom = frame.height() as f64 / 2.;
            cr.move_to(left, top);
            cr.line_to(right, top);
            cr.line_to(right, 0.);
            cr.arc_negative(R, R, R, -std::f64::consts::FRAC_PI_2, -std::f64::consts::PI);
            cr.line_to(0., bottom);
            cr.line_to(left, bottom);
            cr.clip();
            let mask = LinearGradient::new(-R, -R, R, R);
            mask.add_color_stop_rgba(0., 0., 0., 0., 1.);
            mask.add_color_stop_rgba(0.5, 0., 0., 0., 0.8);
            mask.add_color_stop_rgba(1., 0., 0., 0., 0.);
            cr.set_operator(Operator::DestOut);
            cr.set_source_rgba(0., 0., 0., 1.);
            let _ = cr.mask(&mask);
            let _ = cr.restore();
        }
    }
}

fn menu_surface(strong: &gtk::Switch) -> gtk::Menu {
    let menu = gtk::Menu::new();
    menu.set_reserve_toggle_size(false);
    menu.set_width_request(200);
    elevation(&menu, strong);
    if let Some(window) = menu.toplevel() {
        elevation(&window, strong);
        let weak = menu.downgrade();
        window.connect_local("draw", true, move |args| {
            if let Some(menu) = weak.upgrade() {
                soften_corners(&args[1].get().unwrap(), menu.allocation());
            }
            Some(false.to_value())
        });
    }
    menu
}

fn actions(strong: &gtk::Switch, status: &gtk::Label) -> gtk::Menu {
    let menu = menu_surface(strong);
    let albums = menu_surface(strong);
    let item = |name: &str, message: &str| {
        let action = gtk::MenuItem::with_label(name);
        let status = status.clone();
        let message = message.to_owned();
        action.connect_activate(move |_| status.set_text(&message));
        action
    };
    menu.append(&item("Add to favorites", "Coast.jpg added to favorites"));
    let add = gtk::MenuItem::with_label("Add to album");
    for name in ["Travel", "Landscapes", "Wallpapers"] {
        albums.append(&item(name, &format!("Coast.jpg added to {name}")));
    }
    albums.show_all();
    add.set_submenu(Some(&albums));
    menu.append(&add);
    menu.append(&gtk::SeparatorMenuItem::new());
    menu.append(&item("Set as wallpaper", "Wallpaper preview selected"));
    menu.append(&item("Reset preview", "Preview reset"));
    menu.show_all();
    menu
}

fn open_below(menu: &gtk::Menu, button: &gtk::Button) {
    menu.set_rect_anchor_dy(4);
    let rtl = button.direction() == gtk::TextDirection::Rtl;
    menu.popup_at_widget(
        button,
        if rtl {
            gdk::Gravity::SouthWest
        } else {
            gdk::Gravity::SouthEast
        },
        if rtl {
            gdk::Gravity::NorthWest
        } else {
            gdk::Gravity::NorthEast
        },
        gtk::current_event().as_ref(),
    );
}

pub fn page() -> gtk::Box {
    let page = column(SECTION);
    let strong = crate::settings::toggle(false);
    page.add(&crate::settings::preference("Strong elevation", &strong));

    let scene = styled(column(0), "coast-scene");
    scene.set_height_request(352);
    let toolbar = styled(row(), "coast-toolbar");
    toolbar.add(&icon("image-x-generic-symbolic"));
    toolbar.pack_start(&label("Coast.jpg", "kanso-subtitle"), true, true, 0);
    let details = button("Details", Action::Secondary);
    toolbar.add(&details);
    let more = icon_button("view-more-horizontal-symbolic", "More actions");
    toolbar.add(&more);
    scene.add(&toolbar);
    let coast = coastline();
    coast.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
    scene.pack_start(&coast, true, true, 0);
    page.add(&scene);
    let status = supporting("Preview only. No files or settings are changed.");
    page.add(&supporting("Hover over the three dots for a tooltip. Open Details for a popover, or right-click the image and explore Add to album."));
    page.add(&status);

    let tip = gtk::Window::new(gtk::WindowType::Popup);
    tip.set_type_hint(gdk::WindowTypeHint::Tooltip);
    if let Some(visual) = gdk::Screen::default().and_then(|s| s.rgba_visual()) {
        tip.set_visual(Some(&visual));
    }
    tip.style_context().add_class("tip-window");
    tip.connect_realize(|tip| {
        if let Some(window) = tip.window() {
            window.set_shadow_width(20, 20, 14, 26);
        }
    });
    let bubble = styled(column(0), "float-tip");
    elevation(&bubble, &strong);
    bubble.add(&body("More actions"));
    tip.add(&bubble);
    bubble.show_all();
    more.set_tooltip_window(Some(&tip));
    more.connect_destroy(move |_| tip.close());

    // A native popup gives Wayfire an independent blur surface and shadow
    // margins. GtkPopover is a subsurface of the unblurred application content.
    let pop = menu_surface(&strong);
    let card = styled(gtk::MenuItem::new(), "details-card");
    card.set_sensitive(false);
    if let Some(a) = card.accessible() {
        a.set_role(gtk::atk::Role::Panel);
        a.set_name("Photo details");
    }
    let info = styled(column(12), "studio-sample");
    info.set_width_request(240);
    info.add(&label("Coast.jpg", "kanso-subtitle"));
    for (name, value) in [
        ("Format", "JPEG"),
        ("Dimensions", "3840 × 2160"),
        ("Size", "4.2 MB"),
    ] {
        let line = row();
        line.pack_start(&supporting(name), true, true, 0);
        line.add(&body(value));
        info.add(&line);
    }
    card.add(&info);
    pop.append(&card);
    pop.show_all();
    details.connect_clicked(move |b| open_below(&pop, b));

    let menu = actions(&strong, &status);
    let context = menu.clone();
    coast.connect_button_press_event(move |_, e| {
        if e.triggers_context_menu() {
            // The same menu also opens from the toolbar.
            context.set_rect_anchor_dy(0);
            context.popup_at_pointer(gtk::current_event().as_ref());
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    more.connect_clicked(move |b| open_below(&menu, b));
    page
}

pub(super) fn coastline() -> gtk::DrawingArea {
    let coast = gtk::DrawingArea::new();
    coast.connect_draw(|area, cr| draw_coast(area, cr, 0.72));
    coast
}

pub(super) fn draw_coast(
    area: &impl IsA<gtk::Widget>,
    cr: &gtk::cairo::Context,
    sun: f64,
) -> glib::Propagation {
    let w = f64::from(area.allocated_width());
    let h = f64::from(area.allocated_height());
    cr.arc(w * sun, h * 0.36, 34., 0., std::f64::consts::TAU);
    cr.set_source_rgba(1., 0.91, 0.72, 0.86);
    let _ = cr.fill();
    // Keep the sea and headlands inside the preview's rounded corners.
    cr.move_to(0., 0.);
    cr.line_to(w, 0.);
    cr.arc(w - 16., h - 16., 16., 0., std::f64::consts::FRAC_PI_2);
    cr.arc(
        16.,
        h - 16.,
        16.,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.clip();
    cr.scale(w, h);
    cr.rectangle(0., 0.57, 1., 0.43);
    cr.set_source_rgba(0.10, 0.29, 0.39, 0.55);
    let _ = cr.fill();
    for i in 0..15 {
        let t = f64::from(i);
        let width = 0.013 + 0.032 * (t * 1.7).cos().abs();
        cr.rectangle(
            sun - width + 0.008 * t.sin(),
            0.58 + t * 0.023,
            width * 2.,
            0.004,
        );
        cr.set_source_rgba(1., 0.83, 0.66, 0.6 - t * 0.032);
        let _ = cr.fill();
    }
    for (start, reach, base, opacity) in [
        (0.24, 0.58, 0.63, 0.48),
        (0.37, 0.43, 0.76, 0.65),
        (0.54, 0.33, 1., 0.88),
    ] {
        cr.move_to(0., start);
        cr.curve_to(
            reach * 0.32,
            start - 0.09,
            reach * 0.6,
            base - 0.14,
            reach,
            base,
        );
        cr.line_to(0., base);
        cr.set_source_rgba(0.06, 0.15, 0.21, opacity);
        let _ = cr.fill();
    }
    glib::Propagation::Proceed
}

#[cfg(test)]
pub fn verify_surfaces() {
    let gallery = page();
    let strong = crate::find::<gtk::Switch>(gallery.upcast_ref())
        .pop()
        .unwrap();
    assert!(!strong.is_active());
    let status = body("");
    let menu = actions(&strong, &status);
    let submenu = menu.children()[1]
        .downcast_ref::<gtk::MenuItem>()
        .unwrap()
        .submenu()
        .unwrap()
        .downcast::<gtk::Menu>()
        .unwrap();
    for high in [false, true, false, true] {
        strong.set_active(high);
        for popup in [&menu, &submenu] {
            assert_eq!(popup.style_context().has_class("high"), high);
            assert_eq!(
                popup.toplevel().unwrap().style_context().has_class("high"),
                high
            );
        }
    }
    submenu.children()[0]
        .downcast_ref::<gtk::MenuItem>()
        .unwrap()
        .activate();
    assert_eq!(status.text(), "Coast.jpg added to Travel");
}

#[test]
fn shadow_mask_preserves_face_and_softens_all_four_corners() {
    use gtk::cairo::{Context, Format, ImageSurface};
    let mut surface = ImageSurface::create(Format::A8, 120, 100).unwrap();
    let cr = Context::new(&surface).unwrap();
    cr.set_source_rgba(0., 0., 0., 1.);
    cr.paint().unwrap();
    soften_corners(&cr, gtk::Allocation::new(10, 10, 100, 80));
    drop(cr);
    let data = surface.data().unwrap();
    for y in [10, 89] {
        for x in [10, 109] {
            assert!(data[y * 120 + x] < 80);
        }
        assert_eq!(data[y * 120 + 60], 255);
    }
    assert_eq!(data[16 * 120 + 16], 255);
    assert_eq!(data[95 * 120 + 60], 255);
}

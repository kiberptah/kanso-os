//! The drawer edits one ordered stack at a time. Comparisons live only on the
//! canvas, so neither a save nor a recovery snapshot can persist a bypass.
use crate::*;
use filters::{Filter, Kind};
use gdk::{DragAction, EventType, ModifierType};

fn filter_menu(a: &Rc<App>, global: bool) -> gtk::MenuButton {
    use Kind::*;
    let categories: &[(&str, &[Kind])] = &[
        (
            "Light & Tone",
            &[
                Brightness, Contrast, Exposure, Highlights, Shadows, Curves, Levels,
            ],
        ),
        (
            "Color",
            &[Hue, Saturation, Temperature, Tint, BlackWhite, Invert],
        ),
        ("Blur", &[GaussianBlur, MotionBlur]),
        ("Detail", &[Sharpen, Denoise]),
        ("Effects", &[Vignette, Sepia, Pixelate, Posterize]),
    ];
    let menu = ku::context_menu();
    menu.set_halign(gtk::Align::End);
    for &(name, kinds) in categories {
        let category = gtk::MenuItem::with_label(name);
        let submenu = ku::context_menu();
        for &kind in kinds {
            let weak = Rc::downgrade(a);
            ku::append_command(&submenu, kind.label(), move || {
                if let Some(a) = weak.upgrade() {
                    change(&a, global, &format!("Add {}", kind.label()), |stack| {
                        stack.push(Filter::new(kind))
                    });
                }
            });
        }
        category.set_submenu(Some(&submenu));
        menu.append(&category);
    }
    menu.show_all();
    let button = ku::action_button(gtk::MenuButton::new(), Action::Secondary);
    button.style_context().add_class("paint-add-filter");
    let caption = row(8);
    caption.add(&ku::icon("list-add-symbolic"));
    let label = ku::label("Add filter", "kanso-body-medium");
    label.set_xalign(0.);
    caption.pack_start(&label, true, true, 0);
    caption.add(&ku::icon("pan-down-symbolic"));
    button.add(&caption);
    if let Some(accessible) = button.accessible() {
        accessible.set_name("Add filter");
    }
    button.set_popup(Some(&menu));
    button
}

pub fn rebuild(a: &Rc<App>) {
    let global = a.filter_scope.active() == 1;
    let s = a.state.borrow();
    let filters = if global {
        &s.doc.filters
    } else {
        &s.layer().filters
    };
    let editable = global || s.editable();
    let target = if global {
        "After all layers"
    } else {
        &s.layer().name
    };
    let header = row(4);
    let target = short(target, 16);
    target.style_context().add_class("kanso-body-medium");
    header.pack_start(&target, true, true, 0);
    let before = ku::Toggle::with_icon("view-reveal-symbolic", "Before", false).compact();
    before.button().set_tooltip_text(Some(
        "Preview without these filters. Saves and exports keep all enabled filters.",
    ));
    before.button().set_sensitive(!filters.is_empty());
    let weak = Rc::downgrade(a);
    before.connect_toggled(move |active| {
        if let Some(a) = weak.upgrade() {
            canvas::compare(&a, active.then_some(global))
        }
    });
    before.button().connect_unmap(|b| b.set_active(false));
    header.add(before.widget());
    a.side.add(&header);

    let menu = filter_menu(a, global);
    menu.set_sensitive(editable && filters.len() < 256);
    a.side.add(&menu);
    if !editable {
        a.side.add(&ku::supporting(
            "Show and unlock this layer to edit filters.",
        ));
    } else if filters.is_empty() {
        a.side.add(&ku::supporting(
            "Add a filter to preview it here. Your source stays editable.",
        ));
    }

    for (i, filter) in filters.iter().enumerate() {
        let slot = Slot { global, i };
        let body = ku::column(4);
        let actions = row(4);
        actions.set_homogeneous(true);
        for (icon_name, title, delta) in [
            ("go-up-symbolic", "Move filter up", -1),
            ("go-down-symbolic", "Move filter down", 1),
        ] {
            let dest = i.checked_add_signed(delta).filter(|n| *n < filters.len());
            let b = icon(a, icon_name, title, move |a| {
                if let Some(dest) = dest {
                    reorder(a, global, i, dest)
                }
            });
            b.set_sensitive(dest.is_some());
            actions.add(&b);
        }
        let duplicate = icon(a, "edit-copy-symbolic", "Duplicate filter", move |a| {
            change(a, global, "Duplicate filter", |stack| {
                if let Some(copy) = stack.get(i).cloned() {
                    stack.insert(i + 1, copy)
                }
            })
        });
        duplicate.set_sensitive(filters.len() < 256);
        actions.add(&duplicate);
        actions.add(&icon(
            a,
            "edit-delete-symbolic",
            "Remove filter",
            move |a| {
                change(a, global, "Remove filter", |stack| {
                    if i < stack.len() {
                        stack.remove(i);
                    }
                })
            },
        ));

        let controls = ku::column(4);
        for param in Parameter::for_filter(filter) {
            parameter(a, &controls, slot, filter, param, &before);
        }
        controls.set_sensitive(filter.enabled);
        body.add(&controls);
        let title = filter.kind.label();
        for action in actions.children() {
            action.style_context().add_class("ku-compact");
        }
        body.add(&actions);
        let item = gtk::Expander::new(None);
        ku::focus::side_mark(&item);
        let label = short(title, 24);
        label.style_context().add_class("kanso-body-medium");
        item.set_label_widget(Some(&label));
        item.set_expanded(i + 1 == filters.len());
        item.set_tooltip_text(Some("Drag the heading to change filter order"));
        let check = ku::checkbox("");
        check.set_halign(gtk::Align::Start);
        check.set_valign(gtk::Align::Center);
        check.set_tooltip_text(Some("Enable or bypass filter"));
        if let Some(access) = check.accessible() {
            access.set_name(&format!("Enable {title}"))
        }
        check.set_active(filter.enabled);
        let app = Rc::downgrade(a);
        let compare = before.clone();
        check.connect_toggled(move |check| {
            let Some(a) = app.upgrade() else { return };
            let enabled = check.is_active();
            if slot.update(&a, |f| f.enabled = enabled) {
                compare.set_active(false);
                controls.set_sensitive(enabled);
                canvas::invalidate(&a);
                remember(
                    &a,
                    if enabled {
                        "Enable filter"
                    } else {
                        "Bypass filter"
                    },
                )
            }
        });
        // The header has its own row so sliders get the full card width.
        let group = ku::styled(ku::column(0), "paint-filter");
        group.set_sensitive(editable);
        let heading = row(4);
        heading.add(&check);
        heading.pack_start(&item, true, true, 0);
        group.add(&heading);
        let reveal = gtk::Revealer::new();
        reveal.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        reveal.set_transition_duration(150);
        body.set_margin_top(6);
        reveal.add(&body);
        item.bind_property("expanded", &reveal, "reveal-child")
            .sync_create()
            .build();
        group.add(&reveal);
        drag(a, &item, &group, slot);
        a.side.add(&group);
    }
}

fn remember(a: &Rc<App>, label: &str) {
    record(a, label);
    titles(a);
}

fn target(s: &mut State, global: bool) -> Option<&mut Vec<Filter>> {
    if global {
        Some(&mut s.doc.filters)
    } else if s.editable() {
        Some(&mut s.layer_mut().filters)
    } else {
        None
    }
}

fn change(a: &Rc<App>, global: bool, label: &str, f: impl FnOnce(&mut Vec<Filter>)) {
    {
        let mut state = a.state.borrow_mut();
        let Some(stack) = target(&mut state, global) else {
            return;
        };
        f(stack);
    }
    commit(a, label)
}

fn reorder(a: &Rc<App>, global: bool, from: usize, to: usize) {
    if from == to {
        return;
    }
    change(a, global, "Reorder filters", |stack| {
        if from < stack.len() && to < stack.len() {
            let item = stack.remove(from);
            stack.insert(to, item);
        }
    })
}

#[derive(Clone, Copy)]
struct Slot {
    global: bool,
    i: usize,
}

impl Slot {
    fn update(self, a: &Rc<App>, f: impl FnOnce(&mut Filter)) -> bool {
        let mut state = a.state.borrow_mut();
        let Some(filter) = target(&mut state, self.global).and_then(|s| s.get_mut(self.i)) else {
            return false;
        };
        f(filter);
        true
    }
}

fn drag(a: &Rc<App>, item: &gtk::Expander, group: &gtk::Box, slot: Slot) {
    let target = [gtk::TargetEntry::new(
        "application/x-kanso-paint-filter",
        gtk::TargetFlags::SAME_APP,
        0,
    )];
    item.drag_source_set(ModifierType::BUTTON1_MASK, &target, DragAction::MOVE);
    group.drag_dest_set(gtk::DestDefaults::ALL, &target, DragAction::MOVE);
    item.connect_drag_data_get(move |_, _, data, _, _| {
        data.set(&data.target(), 8, &slot.i.to_le_bytes());
    });
    let app = Rc::downgrade(a);
    group.connect_drag_data_received(move |_, _, _, _, data, _, _| {
        if let (Some(a), Ok(bytes)) = (app.upgrade(), data.data().try_into()) {
            reorder(&a, slot.global, usize::from_le_bytes(bytes), slot.i)
        }
    });
}

#[derive(Clone, Copy)]
enum Parameter {
    Strength,
    Amount,
    Low,
    High,
    Angle,
}

impl Parameter {
    fn for_filter(f: &Filter) -> Vec<Self> {
        let mut fields = vec![Self::Strength];
        let (min, max) = f.kind.range();
        if min < max {
            fields.push(Self::Amount);
        }
        match f.kind {
            Kind::MotionBlur => fields.push(Self::Angle),
            Kind::Levels | Kind::Curves => fields.extend([Self::Low, Self::High]),
            _ => {}
        }
        fields
    }
    fn bounds(self, f: &Filter) -> (&'static str, f64, f64, f64, f64) {
        match self {
            Self::Strength => ("Strength (%)", 0., 100., 1., f.strength * 100.),
            Self::Amount => {
                let (lo, hi) = f.kind.range();
                let label = match f.kind {
                    Kind::Levels => "Gamma",
                    Kind::Curves => "S-curve",
                    Kind::MotionBlur | Kind::GaussianBlur => "Radius (px)",
                    Kind::Pixelate => "Block (px)",
                    Kind::Posterize => "Levels",
                    _ => "Amount",
                };
                (label, lo, hi, f.kind.step(), f.amount)
            }
            Self::Low => (
                if f.kind == Kind::Levels {
                    "Black point"
                } else {
                    "Shadows"
                },
                0.,
                255.,
                1.,
                f.points[0] as f64,
            ),
            Self::High => (
                if f.kind == Kind::Levels {
                    "White point"
                } else {
                    "Highlights"
                },
                0.,
                255.,
                1.,
                f.points[1] as f64,
            ),
            Self::Angle => ("Angle (°)", -90., 90., 1., f.angle),
        }
    }
    fn set(self, f: &mut Filter, value: f64) {
        match self {
            Self::Strength => f.strength = value / 100.,
            Self::Amount => f.amount = value,
            Self::Angle => f.angle = value,
            Self::Low => {
                f.points[0] = if f.kind == Kind::Levels {
                    (value as u8).min(f.points[1] - 1)
                } else {
                    value as u8
                }
            }
            Self::High => {
                f.points[1] = if f.kind == Kind::Levels {
                    (value as u8).max(f.points[0] + 1)
                } else {
                    value as u8
                }
            }
        }
    }
}

fn parameter(
    a: &Rc<App>,
    body: &gtk::Box,
    slot: Slot,
    filter: &Filter,
    param: Parameter,
    before: &ku::Toggle,
) {
    let (label, min, max, step, initial) = param.bounds(filter);
    let scale = ku::range(min, max, step, label);
    scale.set_value(initial);
    scale.set_round_digits(if step < 1. { 2 } else { 0 });
    let line = row(4);
    let entry = number(label, initial, min, max);
    entry.set_adjustment(&scale.adjustment());
    entry.set_digits(if step < 1. { 2 } else { 0 });
    let caption = ku::body(label);
    caption.set_xalign(0.);
    caption.set_line_wrap(true);
    line.pack_start(&caption, true, true, 0);
    line.add(&entry);
    body.add(&line);
    body.add(&scale);
    scale.connect_scroll_event(|w, _| {
        w.stop_signal_emission_by_name("scroll-event");
        glib::Propagation::Proceed
    });

    // GtkRange changes the value many times during pointer capture. Preview
    // each update, but record only the release or an interrupted grab. Keyboard
    // steps and direct numeric changes each get their own history entry.
    let drag = Rc::new(Cell::new(false));
    let current = drag.clone();
    scale.connect_event(move |_, e| {
        if matches!(
            e.event_type(),
            EventType::ButtonPress | EventType::TouchBegin
        ) {
            current.set(true);
        }
        glib::Propagation::Proceed
    });
    let app = Rc::downgrade(a);
    let name = format!("Adjust {}", filter.kind.label());
    let gesture_name = name.clone();
    let current = drag.clone();
    scale.connect_event_after(move |_, event| {
        if matches!(
            event.event_type(),
            EventType::ButtonRelease
                | EventType::TouchEnd
                | EventType::TouchCancel
                | EventType::GrabBroken
        ) && current.replace(false)
        {
            if let Some(a) = app.upgrade() {
                remember(&a, &gesture_name)
            }
        }
    });
    let app = Rc::downgrade(a);
    let compare = before.clone();
    scale.connect_value_changed(move |scale| {
        let Some(a) = app.upgrade() else { return };
        let mut actual = scale.value();
        if !slot.update(&a, |f| {
            param.set(f, actual);
            actual = param.bounds(f).4;
        }) {
            return;
        }
        if (actual - scale.value()).abs() > 1e-6 {
            scale.set_value(actual);
            return;
        }
        compare.set_active(false);
        canvas::invalidate(&a);
        if !drag.get() {
            remember(&a, &name)
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widgets<T: IsA<gtk::Widget>>(root: &gtk::Container) -> Vec<T> {
        let mut found = vec![];
        for item in root.children() {
            if let Ok(w) = item.clone().downcast::<T>() {
                found.push(w);
            }
            if let Ok(children) = item.downcast::<gtk::Container>() {
                found.extend(widgets::<T>(&children));
            }
        }
        found
    }

    #[test]
    #[ignore = "requires an isolated GTK display"]
    fn stack_controls_preserve_history_and_original() {
        ku::foundation::assert_isolated_session();
        gtk::init().unwrap();
        let doc = Document::from_image(image::RgbaImage::from_pixel(
            24,
            10,
            image::Rgba([11, 22, 33, 255]),
        ));
        let (a, _style) = workspace(doc, None);
        sidebar::show(&a, 1);
        let drawer = a.side.upcast_ref::<gtk::Container>();
        let menu = || widgets::<gtk::MenuButton>(drawer).remove(0);
        let commands = || {
            let root = menu().popup().unwrap();
            assert_eq!(root.children().len(), 5);
            assert!(root.style_context().has_class("ku-context-menu"));
            let mut commands = vec![];
            for item in root.children() {
                let category = item.downcast::<gtk::MenuItem>().unwrap();
                let submenu = category.submenu().unwrap().downcast::<gtk::Menu>().unwrap();
                assert!(submenu.style_context().has_class("ku-context-menu"));
                assert!((2..=7).contains(&submenu.children().len()));
                for command in submenu.children() {
                    commands.push(command.downcast::<gtk::MenuItem>().unwrap());
                }
            }
            commands
        };
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let button = menu();
        let popup = button.popup().unwrap();
        button.set_active(true);
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        assert!(popup.is_mapped());
        assert!(popup.allocated_height() < a.window.allocated_height() / 2);
        let first = popup.children()[0]
            .clone()
            .downcast::<gtk::MenuItem>()
            .unwrap();
        first.emit_by_name::<()>("activate-item", &[]);
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let submenu = first.submenu().unwrap();
        assert!(submenu.is_mapped());
        assert!(submenu.allocated_height() < a.window.allocated_height() / 2);
        popup.popdown();
        assert_eq!(a.tabs.borrow()[0].history.cursor, 0);
        let items = commands();
        assert_eq!(items.len(), Kind::ALL.len());
        for kind in Kind::ALL {
            assert!(items
                .iter()
                .any(|item| item.label().as_deref() == Some(kind.label())));
        }
        let select = |kind: Kind| {
            let item = commands()
                .into_iter()
                .find(|item| item.label().as_deref() == Some(kind.label()))
                .unwrap();
            item.emit_activate();
        };
        let steps = || a.tabs.borrow()[0].history.cursor;
        select(Kind::Invert);
        assert_eq!(steps(), 1);
        let original = a.state.borrow().doc.clone();
        let before = widgets::<gtk::ToggleButton>(drawer)
            .into_iter()
            .find(|b| {
                b.tooltip_text()
                    .is_some_and(|t| t.contains("Preview without"))
            })
            .unwrap();
        before.set_active(true);
        assert_eq!(steps(), 1);
        assert_eq!(original, a.state.borrow().doc);
        assert_eq!(
            try_render(&original).unwrap()[(1, 1)].0,
            [244, 233, 222, 255]
        );
        let strength = widgets::<gtk::Scale>(drawer).remove(0);
        strength.set_value(30.);
        assert!(!before.is_active());
        assert_eq!(steps(), 2);
        assert_eq!(a.state.borrow().layer().filters[0].strength, 0.3);
        let enabled = widgets::<gtk::CheckButton>(drawer)
            .into_iter()
            .find(|b| {
                b.tooltip_text()
                    .is_some_and(|t| t.contains("bypass filter"))
            })
            .unwrap();
        enabled.set_active(false);
        assert_eq!(steps(), 3);
        assert_eq!(
            try_render(&a.state.borrow().doc).unwrap()[(1, 1)].0,
            [11, 22, 33, 255]
        );
        undo(&a, -1);
        assert!(a.state.borrow().layer().filters[0].enabled);
        select(Kind::Levels);
        reorder(&a, false, 1, 0);
        assert_eq!(a.state.borrow().layer().filters[0].kind, Kind::Levels);
        a.state.borrow_mut().layer_mut().locked = true;
        sidebar::rebuild(&a);
        assert!(!menu().is_sensitive());
        a.filter_scope.select(1);
        assert!(menu().is_sensitive());
        select(Kind::BlackWhite);
        assert_eq!(a.state.borrow().doc.filters.len(), 1);
        assert_eq!(a.state.borrow().layer().filters.len(), 2);
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let strength = widgets::<gtk::Scale>(drawer).remove(0);
        let gesture = |event| {
            use glib::translate::ToGlibPtr;
            let win = strength.window().unwrap();
            let mut ev = gdk::Event::new(event);
            ev.set_device(win.display().default_seat().unwrap().pointer().as_ref());
            let b = ev.downcast_mut::<gdk::EventButton>().unwrap().as_mut();
            b.window = win.to_glib_full();
            b.x = 10.;
            b.y = 8.;
            b.button = 1;
            strength.event(&ev);
        };
        let start = steps();
        gesture(EventType::ButtonPress);
        strength.set_value(12.);
        strength.set_value(42.);
        assert_eq!(steps(), start);
        gesture(EventType::ButtonRelease);
        assert_eq!(steps(), start + 1);
        undo(&a, -1);
        assert_eq!(a.state.borrow().doc.filters[0].strength, 1.);
        a.window.hide();
    }
}

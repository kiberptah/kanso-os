use crate::*;
type SidebarAction = (&'static str, &'static str, fn(&Rc<App>));
pub const ACTIONS: &[SidebarAction] = &[
    ("list-add-symbolic", "New layer", new_layer),
    (
        "edit-copy-symbolic",
        "Duplicate layer or objects",
        duplicate,
    ),
    ("go-up-symbolic", "Raise", |a| order(a, true)),
    ("go-down-symbolic", "Lower", |a| order(a, false)),
    ("edit-delete-symbolic", "Remove layer or object", remove),
];
const BLENDS: [Blend; 7] = [
    Blend::Normal,
    Blend::Multiply,
    Blend::Screen,
    Blend::Overlay,
    Blend::Darken,
    Blend::Lighten,
    Blend::Difference,
];
pub fn rebuild(a: &Rc<App>) {
    clear(&a.side);
    a.filter_scope.widget().set_visible(a.pane.active() == 1);
    a.layer_actions.set_visible(a.pane.active() == 0);
    match a.pane.active() {
        2 => history(a),
        1 => effects::rebuild(a),
        _ => layers(a),
    }
    a.side.show_all()
}
pub fn show(a: &Rc<App>, i: usize) {
    a.sidebar.show();
    a.pane.set_active_quiet(i);
    rebuild(a)
}
fn history(a: &Rc<App>) {
    let tabs = a.tabs.borrow();
    let h = &tabs[a.current.get()].history;
    a.side.add(&ku::supporting(
        "Select a step to return to it. Editing after undo replaces later steps.",
    ));
    for (i, step) in h.entries.iter().enumerate().rev() {
        let b = button(a, "", Action::Quiet, move |a| jump(a, i));
        let line = row(8);
        let mut parts = format!("{:02}", i + 1);
        if i == h.cursor {
            parts = "✓".into()
        }
        let number = ku::label(&parts, "kanso-caption");
        number.set_width_chars(3);
        number.set_xalign(0.5);
        line.add(&number);
        line.pack_start(&short(&step.name, 21), true, true, 0);
        b.add(&line);
        if i > h.cursor {
            line.set_opacity(0.55)
        }
        let wrap = row(0);
        wrap.pack_start(&b, true, true, 0);
        select_class(&wrap, i == h.cursor);
        a.side.add(&wrap)
    }
}
pub fn new_layer(a: &Rc<App>) {
    a.collapsed.borrow_mut().clear();
    edit(a, "Add layer", |s| {
        s.push_layer(Layer::new(&format!("Layer {}", s.doc.layers.len() + 1)))
    });
    show(a, 0)
}
pub fn duplicate(a: &Rc<App>) {
    edit(a, "Duplicate", State::duplicate)
}
pub fn remove(a: &Rc<App>) {
    edit(a, "Remove", remove_target)
}
pub fn remove_target(s: &mut State) {
    if !s.selected.is_empty() {
        s.remove_selected()
    } else if !s.layer().locked && !s.layer().objects.iter().any(|o| o.locked) {
        s.doc.layers.remove(s.layer);
        if s.doc.layers.is_empty() {
            s.doc.layers.push(Layer::new("Layer 1"))
        }
        s.select_layer(s.layer.min(s.doc.layers.len() - 1));
    }
}
pub fn rename(a: &Rc<App>) {
    let name = {
        let s = a.state.borrow();
        s.object()
            .map_or_else(|| s.layer().name.clone(), |o| o.name.clone())
    };
    if let Some(v) = prompt(a, "Rename", &name) {
        edit(a, "Rename", |s| {
            if let Some(o) = s.object_mut() {
                o.name = v
            } else {
                s.layer_mut().name = v
            }
        })
    }
}
fn order(a: &Rc<App>, up: bool) {
    edit(a, "Reorder", |s| {
        let d = if up { 1 } else { -1 };
        if s.selected.is_empty() && !s.layer().locked {
            if let Some(next) = s
                .layer
                .checked_add_signed(d)
                .filter(|i| *i < s.doc.layers.len())
            {
                s.doc.layers.swap(s.layer, next);
                a.collapsed.borrow_mut().clear();
                s.select_layer(next);
            }
        } else if s.target_unlocked() {
            s.selected.sort_unstable();
            if up {
                s.selected.reverse()
            }
            for i in s.selected.clone() {
                if let Some(j) = i
                    .checked_add_signed(d)
                    .filter(|j| *j < s.layer().objects.len() && !s.selected.contains(j))
                {
                    s.layer_mut().objects.swap(i, j);
                    if let Some(at) = s.selected.iter_mut().find(|at| **at == i) {
                        *at = j
                    }
                }
            }
        }
    })
}
pub fn rasterize_target(a: &Rc<App>, copy: bool) {
    let mut s = a.state.borrow_mut();
    if !s.target_unlocked() {
        return;
    }
    if s.selected.is_empty() {
        if s.layer().objects.iter().any(|o| o.locked) {
            return;
        }
        let mut layer = s.layer().clone();
        let image = match try_render_layer(&layer, s.doc.width, s.doc.height) {
            Ok(p) => p,
            Err(e) => {
                drop(s);
                error(a, &e.to_string());
                return;
            }
        };
        layer.opacity = 1.;
        layer.objects = vec![Object::pixels(image)];
        layer.filters.clear();
        if copy {
            s.layer_mut().visible = false;
            layer.name.push_str(" copy");
            s.push_layer(layer)
        } else {
            *s.layer_mut() = layer
        }
    } else {
        let mut converted = vec![];
        for i in &s.selected {
            match try_rasterize(&s.layer().objects[*i]) {
                Ok(o) => converted.push((*i, o)),
                Err(e) => {
                    drop(s);
                    error(a, &e.to_string());
                    return;
                }
            }
        }
        if copy {
            converted.sort_by_key(|p| p.0);
            s.selected.clear();
            for (offset, (i, o)) in converted.into_iter().enumerate() {
                let at = offset + i;
                s.layer_mut().objects[at].visible = false;
                s.layer_mut().objects.insert(at + 1, o);
                s.selected.push(at + 1)
            }
        } else {
            for (i, o) in converted {
                s.layer_mut().objects[i] = o
            }
        }
    }
    drop(s);
    commit(a, if copy { "Rasterize copy" } else { "Rasterize" })
}
pub fn merge(a: &Rc<App>) {
    let result = a.state.borrow_mut().merge_down();
    match result {
        Ok(()) => commit(a, "Merge down"),
        Err(message) => error(a, &message),
    }
}
pub const LAYER_CMDS: &[Command] = &[
    command("Rename…", "", rename),
    command("Group objects", "Ctrl+G", |a| {
        edit(a, "Group", |s| s.group(false))
    })
    .when(|a| {
        let s = a.state.borrow();
        s.selected.len() > 1 && s.target_unlocked()
    }),
    command("Ungroup", "Ctrl+Shift+G", |a| {
        edit(a, "Ungroup", |s| s.group(true))
    })
    .when(|a| {
        let s = a.state.borrow();
        s.target_unlocked()
            && s.selected
                .iter()
                .any(|i| s.layer().objects[*i].group.is_some())
    }),
    command("Edit text…", "", |a| edit_text(a, 0., 0., 0., true)).when(|a| {
        let s = a.state.borrow();
        s.selected.len() == 1
            && s.target_unlocked()
            && s.object()
                .is_some_and(|o| matches!(o.kind, Content::Text { .. }))
    }),
    command("Rasterize a copy", "", |a| rasterize_target(a, true)).when(can_rasterize),
    command("Rasterize", "", |a| rasterize_target(a, false)).when(can_rasterize),
    command("Merge down", "", merge).when(|a| {
        let s = a.state.borrow();
        s.layer > 0
            && s.doc.layers[s.layer - 1..=s.layer]
                .iter()
                .all(|l| l.visible && !l.locked && !l.objects.iter().any(|o| o.locked))
    }),
    command("Move to new layer", "", |a| {
        edit(a, "Move to new layer", |s| {
            if !s.selected.is_empty() && s.target_unlocked() {
                let items = s.selection_objects();
                s.remove_selected();
                s.push_layer(Layer::new("Objects"));
                s.layer_mut().objects = items
            }
        })
    })
    .when(|a| {
        let s = a.state.borrow();
        !s.selected.is_empty() && s.target_unlocked()
    }),
];
fn can_rasterize(a: &App) -> bool {
    let s = a.state.borrow();
    s.target_unlocked() && (!s.selected.is_empty() || !s.layer().objects.iter().any(|o| o.locked))
}

fn layers(a: &Rc<App>) {
    let state = a.state.borrow();
    for (item, cmd) in a.layer_menu.children().iter().zip(LAYER_CMDS) {
        item.set_sensitive((cmd.enabled)(a));
    }
    let layer = state.layer();
    let can_order = |delta| {
        if state.selected.is_empty() {
            !layer.locked
                && state
                    .layer
                    .checked_add_signed(delta)
                    .is_some_and(|i| i < state.doc.layers.len())
        } else {
            state.target_unlocked()
                && state.selected.iter().any(|i| {
                    i.checked_add_signed(delta)
                        .is_some_and(|j| j < layer.objects.len() && !state.selected.contains(&j))
                })
        }
    };
    let can_remove = if state.selected.is_empty() {
        !layer.locked && !layer.objects.iter().any(|o| o.locked)
    } else {
        state.target_unlocked()
    };
    let enabled = [
        true,
        state.selected.is_empty() || state.target_unlocked(),
        can_order(1),
        can_order(-1),
        can_remove,
    ];
    for (button, enabled) in a.layer_actions.children().iter().zip(enabled) {
        button.set_sensitive(enabled);
    }
    let line = row(6);
    let name = choice(
        a,
        &[
            "Normal",
            "Multiply",
            "Screen",
            "Overlay",
            "Darken",
            "Lighten",
            "Difference",
        ],
        BLENDS.iter().position(|b| *b == layer.blend).unwrap_or(0),
        |a, i| edit(a, "Layer blend", |s| s.layer_mut().blend = BLENDS[i]),
    );
    line.pack_start(&name, true, true, 0);
    let opacity = number("Layer opacity (%)", layer.opacity * 100., 0., 100.);
    let app = a.clone();
    opacity.connect_value_changed(move |n| {
        app.state.borrow_mut().layer_mut().opacity = n.value() / 100.;
        record(&app, "Layer opacity");
        titles(&app);
        canvas::invalidate(&app)
    });
    line.add(&opacity);
    line.add(&ku::body("%"));
    line.set_sensitive(!layer.locked);
    a.side.add(&line);
    let count = state.doc.filters.len();
    if count > 0 {
        let unit = if count == 1 { "filter" } else { "filters" };
        a.side.add(&button(
            a,
            &format!("Whole image · {count} {unit}"),
            Action::Secondary,
            |a| {
                a.filter_scope.set_active_quiet(1);
                show(a, 1)
            },
        ));
    }
    for (li, l) in state.doc.layers.iter().enumerate().rev() {
        item(a, &state, li, None, &l.name, l.visible, l.locked);
        if !a.collapsed.borrow().contains(&li) {
            for (i, o) in l.objects.iter().enumerate().rev() {
                item(a, &state, li, Some(i), &o.name, o.visible, o.locked)
            }
        }
    }
}
fn select(a: &Rc<App>, li: usize, index: Option<usize>, m: gdk::ModifierType) {
    let mut s = a.state.borrow_mut();
    if s.layer != li || index.is_none() {
        s.select_layer(li)
    }
    if let Some(i) = index {
        if m.contains(gdk::ModifierType::CONTROL_MASK) {
            if s.selected.contains(&i) {
                s.selected.retain(|n| *n != i)
            } else {
                s.selected.push(i)
            }
        } else if m.contains(gdk::ModifierType::SHIFT_MASK) {
            let j = s.selected.last().copied().unwrap_or(i);
            s.selected = (i.min(j)..=i.max(j)).collect()
        } else {
            s.selected = vec![i]
        }
        a.options.borrow_mut().tool = Tool::Move;
    }
    drop(s);
    a.filter_scope.set_active_quiet(0);
    refresh(a);
    a.canvas.grab_focus()
}

fn row_menu(
    a: &Rc<App>,
    button: &gtk::Button,
    li: usize,
    index: Option<usize>,
    press: Option<&gdk::EventButton>,
) -> bool {
    // Selecting a target rebuilds the rows. Anchor to the persistent window
    // while the invoking button still has valid coordinates.
    let (x, y) = press.map_or((0, button.allocated_height()), |event| {
        let (x, y) = event.position();
        (x as i32, y as i32)
    });
    let Some((x, y)) = button.translate_coordinates(&a.window, x, y) else {
        return false;
    };
    let Some(window) = a.window.window() else {
        return false;
    };
    // Shift in Shift+F10 is part of the shortcut, not a range selection.
    let keep_selection = {
        let s = a.state.borrow();
        s.layer == li && index.is_some_and(|i| s.selected.contains(&i))
    };
    if !keep_selection {
        select(a, li, index, gdk::ModifierType::empty());
    }
    a.layer_menu.popup_at_rect(
        &window,
        &gdk::Rectangle::new(x, y, 1, 1),
        gdk::Gravity::NorthWest,
        gdk::Gravity::NorthWest,
        gtk::current_event().as_ref(),
    );
    if press.is_none() {
        a.layer_menu.select_first(true);
    }
    true
}

fn item(
    a: &Rc<App>,
    s: &State,
    li: usize,
    index: Option<usize>,
    name: &str,
    visible: bool,
    locked: bool,
) {
    let line = row(0);
    let l = &s.doc.layers[li];
    let current =
        s.layer == li && index.map_or_else(|| s.selected.is_empty(), |i| s.selected.contains(&i));
    select_class(&line, current);
    let b = button(a, "", Action::Quiet, move |a| {
        select(
            a,
            li,
            index,
            gtk::current_event_state().unwrap_or_else(gdk::ModifierType::empty),
        )
    });
    let title = row(6);
    if let Some(i) = index {
        line.set_margin_start(20);
        let symbol = match l.objects[i].kind {
            Content::Pixels(_) => "image-x-generic-symbolic",
            Content::Text { .. } => "tool-text-symbolic",
            Content::Shape { .. } => "tool-rectangle-symbolic",
        };
        if let Some(id) = l.objects[i].group {
            title.add(&ku::label(&format!("G{id}"), "kanso-caption ku-muted"))
        }
        title.add(&ku::icon(symbol))
    } else {
        let collapsed = a.collapsed.borrow().contains(&li);
        line.add(&icon(
            a,
            if collapsed {
                "pan-end-symbolic"
            } else {
                "pan-down-symbolic"
            },
            "Show or hide objects",
            move |a| {
                let mut set = a.collapsed.borrow_mut();
                if !set.remove(&li) {
                    set.insert(li);
                }
                drop(set);
                rebuild(a)
            },
        ));
    }
    let label = short(name, 24);
    if index.is_none() {
        label.style_context().add_class("kanso-body-medium")
    }
    title.pack_start(&label, true, true, 0);
    b.add(&title);
    line.pack_start(&b, true, true, 0);
    if index.is_none() && !l.filters.is_empty() {
        line.add(&icon(
            a,
            "view-filter-symbolic",
            "Edit layer filters",
            move |a| {
                select(a, li, None, gdk::ModifierType::empty());
                show(a, 1)
            },
        ))
    }
    line.add(&icon(
        a,
        if locked {
            "feather-lock-symbolic"
        } else {
            "feather-unlock-symbolic"
        },
        if locked { "Unlock" } else { "Lock" },
        move |a| {
            edit(a, "Toggle lock", |s| {
                let l = &mut s.doc.layers[li];
                if let Some(i) = index {
                    if !l.locked {
                        l.objects[i].locked = !locked
                    }
                } else {
                    l.locked = !locked
                }
            })
        },
    ));
    line.add(&icon(
        a,
        if visible {
            "view-reveal-symbolic"
        } else {
            "view-conceal-symbolic"
        },
        if visible { "Hide" } else { "Show" },
        move |a| {
            edit(a, "Toggle visibility", |s| {
                let l = &mut s.doc.layers[li];
                if let Some(i) = index {
                    l.objects[i].visible = !visible
                } else {
                    l.visible = !visible
                }
            })
        },
    ));
    let app = a.clone();
    b.connect_popup_menu(move |button| row_menu(&app, button, li, index, None));
    let app = a.clone();
    b.connect_button_press_event(move |button, e| {
        if e.triggers_context_menu() {
            return row_menu(&app, button, li, index, Some(e)).into();
        }
        if e.event_type() == gdk::EventType::DoubleButtonPress {
            select(&app, li, index, e.state());
            rename(&app);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    drag(a, &b, li, index);
    a.side.add(&line)
}
fn drag(a: &Rc<App>, b: &gtk::Button, li: usize, i: Option<usize>) {
    let targets = [gtk::TargetEntry::new(
        "application/x-kanso-paint-row",
        gtk::TargetFlags::SAME_APP,
        1,
    )];
    b.drag_source_set(
        gdk::ModifierType::BUTTON1_MASK,
        &targets,
        gdk::DragAction::MOVE,
    );
    b.drag_dest_set(gtk::DestDefaults::ALL, &targets, gdk::DragAction::MOVE);
    let app = a.clone();
    b.connect_drag_begin(move |_, _| app.drag.set(Some((li, i))));
    b.connect_drag_data_get(|_, _, d, _, _| {
        d.set(&d.target(), 8, b"item");
    });
    let app = a.clone();
    b.connect_drag_data_received(move |w, _, _, y, _, _, _| {
        if let Some((from, idx)) = app.drag.take() {
            let above = y < w.allocated_height() / 2;
            edit(&app, "Reorder", |s| {
                if let Some(src) = idx {
                    if s.layer != from || !s.selected.contains(&src) {
                        s.select_layer(from);
                        s.selected = vec![src]
                    }
                    s.move_objects(li, i.map_or(usize::MAX, |dest| dest + usize::from(above)));
                } else {
                    s.drop_layer(from, li, above);
                    app.collapsed.borrow_mut().clear();
                }
            })
        }
    });
}

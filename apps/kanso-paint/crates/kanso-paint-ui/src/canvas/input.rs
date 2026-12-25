use super::*;

fn operation(o: &Options, modifiers: Mask) -> Combine {
    if modifiers.contains(Mask::CONTROL_MASK | Mask::MOD1_MASK) {
        Combine::Intersect
    } else if modifiers.contains(Mask::CONTROL_MASK) {
        Combine::Add
    } else if modifiers.contains(Mask::MOD1_MASK) {
        Combine::Subtract
    } else {
        match o.combine {
            1 => Combine::Add,
            2 => Combine::Subtract,
            3 => Combine::Intersect,
            4 => Combine::Xor,
            _ => Combine::Replace,
        }
    }
}
fn handle(s: &State, p: Point, scale: f64) -> Option<Handle> {
    let obj = tools::selection_frame(s)?;
    tools::handles(&obj, scale)
        .into_iter()
        .rev()
        .map(|(kind, at)| (kind, tools::distance(at, p) * scale))
        .filter(|(_, d)| *d < 8.)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(kind, _)| kind)
}

pub(super) fn cursor(a: &Rc<App>) {
    let Some(win) = a.canvas.window() else { return };
    let f = frame(a);
    let mut v = a.view.borrow_mut();
    let tool = a.options.borrow().tool;
    let name = if v.panning.is_some() {
        "grabbing"
    } else if v.space || tool == Tool::Pan {
        "grab"
    } else {
        match tool {
            Tool::Move | Tool::Select
                if tool == Tool::Move || a.state.borrow().selection.is_some() =>
            {
                match v
                    .pointer
                    .and_then(|p| handle(&a.state.borrow(), f.image(p), f.scale))
                {
                    Some(Handle::Corner(0 | 2)) => "nwse-resize",
                    Some(Handle::Corner(_)) => "nesw-resize",
                    Some(Handle::Edge(0 | 2)) => "ns-resize",
                    Some(Handle::Edge(_)) => "ew-resize",
                    Some(_) => "crosshair",
                    None if v.drag.is_some() => "move",
                    None => "default",
                }
            }
            Tool::Text => "text",
            Tool::Zoom => "zoom-in",
            _ => "crosshair",
        }
    };
    if v.cursor == Some(name) {
        return;
    }
    v.cursor = Some(name);
    win.set_cursor(gdk::Cursor::from_name(&win.display(), name).as_ref());
}

fn targeting(a: &Rc<App>, s: &mut State, p: Point, mods: Mask, f: Frame) -> Option<Operation> {
    let add = mods.contains(Mask::SHIFT_MASK);
    let copy = mods.contains(Mask::CONTROL_MASK);
    let handle = handle(s, p, f.scale);
    if s.selection.as_ref().is_some_and(|m| {
        handle.is_some() || (p.0 >= 0. && p.1 >= 0. && m.contains(p.0 as u32, p.1 as u32))
    }) {
        if !lift_region(a, s, copy) {
            return None;
        }
    } else if handle.is_none() {
        let Some((li, i)) = tools::hit(s, p, 4. / f.scale) else {
            return Some(Operation::Marquee);
        };
        if s.layer != li {
            s.select_layer(li)
        }
        let dragging = s.canvas_select(i, add);
        a.state.replace(s.clone());
        if !dragging {
            refresh(a);
            return None;
        }
        if copy {
            s.duplicate();
            tools::nudge(s, -10., -10.);
        }
    }
    Some(Operation::Transform {
        base: s.clone(),
        handle,
    })
}

pub(super) fn press(a: &Rc<App>, e: &gdk::EventButton) {
    let screen = e.position();
    let f = frame(a);
    let p = f.image(screen);
    let button = e.button();
    let mods = e.state();
    let mut opts = a.options.borrow().clone();
    let mut s = a.state.borrow().clone();
    let twice = e.event_type() == gdk::EventType::DoubleButtonPress;

    if twice {
        if matches!(opts.tool, Tool::Move | Tool::Text) {
            if let Some((li, i)) = tools::hit(&s, p, 3. / f.scale) {
                if matches!(s.doc.layers[li].objects[i].kind, Content::Text { .. }) {
                    cancel(a);
                    s.layer = li;
                    s.selected = vec![i];
                    a.state.replace(s);
                    refresh(a);
                    edit_text(a, p.0, p.1, 0., true)
                }
            }
        }
        return;
    }
    if e.event_type() != gdk::EventType::ButtonPress
        || a.view.borrow().drag.is_some()
        || a.view.borrow().panning.is_some()
    {
        return;
    }
    if button == 2 || a.view.borrow().space || opts.tool == Tool::Pan {
        let mut v = a.view.borrow_mut();
        v.panning = Some((screen, v.pan, button));
        drop(v);
        cursor(a);
        return;
    }
    if !matches!(button, 1 | 3) {
        return;
    }
    if button == 3 {
        std::mem::swap(&mut opts.color, &mut opts.secondary)
    }
    let (w, h) = (s.doc.width, s.doc.height);
    let inside = p.0 >= 0. && p.1 >= 0. && p.0 < w as f64 && p.1 < h as f64;
    if !inside
        && !matches!(
            opts.tool,
            Tool::Select | Tool::Crop | Tool::Move | Tool::Zoom | Tool::Shape | Tool::Line
        )
    {
        a.status.set_text("Start inside the image");
        return;
    }
    if !s.editable()
        && !matches!(
            opts.tool,
            Tool::Select | Tool::Crop | Tool::Wand | Tool::Picker | Tool::Move | Tool::Zoom
        )
    {
        a.status.set_text("Choose an unlocked, visible layer");
        return;
    }
    let mut changed = false;
    if opts.tool == Tool::Select
        && s.selection.is_some()
        && operation(&opts, mods) == Combine::Replace
        && handle(&s, p, f.scale).is_some()
    {
        opts.tool = Tool::Move;
    }
    let (op, label) = match opts.tool {
        Tool::Pan => unreachable!(),
        Tool::Zoom => {
            zoom_at(a, if button == 3 { 0.8 } else { 1.25 }, screen);
            return;
        }
        Tool::Picker => {
            let sample = tools::sample(&s, opts.merged || mods.contains(Mask::CONTROL_MASK));
            let color = sample[(p.0 as u32, p.1 as u32)].0;
            if button == 3 {
                a.options.borrow_mut().secondary = color;
                refresh(a)
            } else {
                pick(a, color)
            }
            return;
        }
        Tool::Wand | Tool::Fill => {
            let sample = tools::sample(&s, opts.merged);
            let mask = Selection::flood(
                &sample,
                p.0 as u32,
                p.1 as u32,
                opts.tolerance,
                !opts.contiguous || mods.contains(Mask::SHIFT_MASK),
            );
            if opts.tool == Tool::Wand {
                let result = mask.combine(s.selection.as_ref(), operation(&opts, mods));
                s.selection = result.bounds().map(|_| result);
                a.state.replace(s);
                commit(a, "Magic wand")
            } else if tools::begin_paint(&mut s, false) && tools::fill(&mut s, &mask, opts.color) {
                a.state.replace(s);
                commit(a, "Fill")
            }
            return;
        }
        Tool::Select | Tool::Crop => {
            let crop = opts.tool == Tool::Crop;
            if crop {
                opts.region = 0
            }
            (
                Operation::Select {
                    path: vec![p],
                    combine: if crop {
                        Combine::Replace
                    } else {
                        operation(&opts, mods)
                    },
                },
                if crop { "Crop region" } else { "Select region" },
            )
        }
        Tool::Gradient => (Operation::Gradient, "Gradient"),
        Tool::Text => {
            if let Some((li, i)) = tools::hit(&s, p, 3. / f.scale) {
                if matches!(s.doc.layers[li].objects[i].kind, Content::Text { .. }) {
                    s.layer = li;
                    s.selected = vec![i];
                    a.state.replace(s);
                    refresh(a);
                    edit_text(a, p.0, p.1, 0., true);
                    return;
                }
            }
            (Operation::Text, "Text")
        }
        Tool::Move => {
            let Some(op) = targeting(a, &mut s, p, mods, f) else {
                return;
            };
            (
                op,
                if mods.contains(Mask::CONTROL_MASK) {
                    "Duplicate and move"
                } else {
                    "Transform"
                },
            )
        }
        Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Clone => {
            let erase = opts.tool == Tool::Eraser;
            let clone = if opts.tool == Tool::Clone {
                let mut v = a.view.borrow_mut();
                if mods.contains(Mask::CONTROL_MASK) {
                    v.clone_source = Some((p, tools::sample(&s, opts.merged).into()));
                    v.clone_offset = None;
                    a.status.set_text("Source set · Drag to clone");
                    a.canvas.queue_draw();
                    return;
                }
                let Some((src, pixels)) = v.clone_source.clone() else {
                    a.status.set_text("Ctrl-click to sample the source");
                    return;
                };
                let offset = *v.clone_offset.get_or_insert((src.0 - p.0, src.1 - p.1));
                Some((pixels, offset))
            } else {
                None
            };
            let brush = Brush {
                color: opts.color,
                size: opts.size,
                hardness: opts.hardness,
                opacity: opts.opacity,
                erase,
                pencil: opts.tool == Tool::Pencil,
                clone,
            };
            let pressure = e.axis(gdk::AxisUse::Pressure).unwrap_or(1.);
            let Some((stroke, painted)) = brush.start(&mut s, p, pressure, opts.smoothing) else {
                a.status
                    .set_text("Select an unlocked pixel object to erase");
                return;
            };
            changed = painted;
            let label = match opts.tool {
                Tool::Pencil => "Pencil",
                Tool::Eraser => "Erase",
                Tool::Clone => "Clone",
                _ => "Brush stroke",
            };
            (Operation::Stroke(stroke), label)
        }
        Tool::Line | Tool::Shape => {
            let line = opts.tool == Tool::Line;
            let shape = if line { opts.line } else { opts.shape };
            let fill = (!line && opts.fill).then_some(opts.color);
            let stroke = (line || opts.stroke || !opts.fill).then_some(if !line && opts.fill {
                opts.secondary
            } else {
                opts.color
            });
            let kind = Content::Shape {
                shape,
                fill,
                stroke,
                width: opts.size,
                radius: opts.radius,
                points: vec![],
            };
            let mut obj = Object::new(&format!("{shape:?}"), kind, p.0, p.1, 1., 1.);
            obj.color = opts.color;
            s.push_object(obj);
            (
                Operation::Shape,
                if line { "Draw line" } else { "Draw shape" },
            )
        }
    };
    let mut v = a.view.borrow_mut();
    v.pointer = Some(screen);
    v.drag = Some(Draft {
        s,
        start: p,
        at: p,
        button,
        opts,
        op,
        label,
        changed,
        guides: [None, None],
    });
    if changed {
        v.cache = None
    }
    drop(v);
    a.canvas.queue_draw()
}

fn advance(
    d: &mut Draft,
    mut p: Point,
    mods: Mask,
    scale: f64,
    pressure: f64,
    finish: bool,
) -> bool {
    let shift = mods.contains(Mask::SHIFT_MASK);
    let delta = (p.0 - d.start.0, p.1 - d.start.1);
    let moving = tools::distance(p, d.start) * scale >= 2.;
    let mut redraw = false;
    match &mut d.op {
        Operation::Stroke(stroke) => {
            redraw = stroke.advance(&mut d.s, p, (!finish).then_some(pressure));
        }
        Operation::Transform { base, handle } => {
            if moving || d.changed {
                if let Some(h) = handle {
                    tools::adjust_selection(&mut d.s, base, *h, p, shift);
                } else {
                    let delta = if d.opts.snap && !mods.contains(Mask::MOD1_MASK) {
                        let (delta, guides) = tools::snap(base, delta, 5. / scale);
                        d.guides = guides;
                        delta
                    } else {
                        d.guides = [None, None];
                        delta
                    };
                    d.s = base.clone();
                    tools::nudge(&mut d.s, delta.0, delta.1);
                }
                redraw = true;
            }
        }
        Operation::Shape => {
            if moving || d.changed {
                tools::geometry(d.s.object_mut().unwrap(), d.start, p, shift);
                redraw = true;
            }
        }
        Operation::Select { path, .. } => {
            if d.opts.region == 2 {
                if tools::distance(d.at, p) > 0.01 {
                    path.push(p)
                }
            } else if shift {
                let r = delta.0.abs().max(delta.1.abs());
                p = (
                    d.start.0 + r.copysign(delta.0),
                    d.start.1 + r.copysign(delta.1),
                )
            }
        }
        Operation::Gradient => redraw = moving || d.changed,
        _ => {}
    }
    d.at = p;
    d.changed |= redraw;
    redraw
}

pub(super) fn motion(a: &Rc<App>, e: &gdk::EventMotion) {
    let screen = e.position();
    let f = frame(a);
    let p = f.image(screen);
    let mut v = a.view.borrow_mut();
    v.pointer = Some(screen);
    if let Some((start, pan, _)) = v.panning {
        v.pan = (pan.0 + screen.0 - start.0, pan.1 + screen.1 - start.1);
    } else if let Some(d) = &mut v.drag {
        if advance(
            d,
            p,
            e.state(),
            f.scale,
            e.axis(gdk::AxisUse::Pressure).unwrap_or(1.),
            false,
        ) {
            v.cache = None
        }
    }
    let hint = if let Some(d) = &v.drag {
        if matches!(
            d.op,
            Operation::Select { .. } | Operation::Shape | Operation::Marquee | Operation::Text
        ) {
            format!(
                "{:.0} × {:.0} px",
                (d.at.0 - d.start.0).abs(),
                (d.at.1 - d.start.1).abs()
            )
        } else {
            d.label.to_owned()
        }
    } else {
        format!("x {:.0}   y {:.0} px", p.0.floor(), p.1.floor())
    };
    drop(v);
    a.status.set_text(&hint);
    cursor(a);
    a.canvas.queue_draw();
}

pub(super) fn release(a: &Rc<App>, e: &gdk::EventButton) {
    let f = frame(a);
    let mut v = a.view.borrow_mut();
    if v.panning.is_some_and(|(_, _, button)| button == e.button()) {
        v.panning = None;
        drop(v);
        cursor(a);
        return;
    }
    if v.drag.as_ref().is_none_or(|d| d.button != e.button()) {
        return;
    }
    let mut d = v.drag.take().unwrap();
    v.cache = None;
    drop(v);
    advance(&mut d, f.image(e.position()), e.state(), f.scale, 1., true);
    let (start, end) = (d.start, d.at);
    match d.op {
        Operation::Select { path, combine } => {
            let (w, h) = (d.s.doc.width, d.s.doc.height);
            let sel = if d.opts.region == 2 {
                Selection::lasso(w, h, &path)
            } else {
                Selection::area(w, h, start, end, d.opts.region == 1)
            };
            let sel = sel.combine(d.s.selection.as_ref(), combine);
            d.s.selection = sel.bounds().map(|_| sel);
            d.changed = true;
        }
        Operation::Marquee => {
            tools::marquee(&mut d.s, start, end, e.state().contains(Mask::SHIFT_MASK));
            a.state.replace(d.s.clone());
        }
        Operation::Gradient => {
            d.changed = tools::begin_paint(&mut d.s, false)
                && tools::gradient(
                    &mut d.s,
                    start,
                    end,
                    [d.opts.color, d.opts.secondary],
                    d.opts.radial,
                )
        }
        Operation::Text => {
            let width = (end.0 - start.0).abs();
            let (x, y, w) = if width * f.scale < 6. {
                (start.0, start.1, 0.)
            } else {
                (start.0.min(end.0), start.1.min(end.1), width)
            };
            edit_text(a, x, y, w, false);
            a.canvas.queue_draw();
            return;
        }
        _ => {}
    }
    if d.changed {
        if d.opts.tool == Tool::Move && a.options.borrow().tool == Tool::Select {
            a.options.borrow_mut().tool = Tool::Move;
        }
        a.state.replace(d.s);
        commit(a, d.label);
        if d.opts.tool == Tool::Crop {
            a.status.set_text("Enter to crop • Esc to cancel")
        }
    } else {
        refresh(a)
    }
    cursor(a);
}

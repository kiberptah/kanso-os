use crate::*;

pub const TOOLS: &[(Tool, char, &str, &str)] = &[
    (Tool::Move, 'v', "edit-select", "Move and transform"),
    (Tool::Select, 's', "edit-select-all", "Select region"),
    (Tool::Wand, 'w', "tool-magic", "Magic wand"),
    (Tool::Crop, 'c', "image-crop", "Crop"),
    (Tool::Brush, 'b', "draw-brush", "Brush"),
    (Tool::Pencil, 'p', "tool-pencil", "Pencil"),
    (Tool::Eraser, 'e', "tool-eraser", "Eraser"),
    (Tool::Fill, 'f', "tool-paint", "Bucket fill"),
    (Tool::Gradient, 'g', "color-gradient", "Gradient"),
    (Tool::Picker, 'i', "color-select", "Eyedropper"),
    (Tool::Clone, 'k', "edit-clone", "Clone stamp"),
    (Tool::Text, 't', "tool-text", "Text"),
    (Tool::Shape, 'u', "tool-rectangle", "Shape"),
    (Tool::Line, 'l', "tool-line", "Line and arrow"),
    (Tool::Pan, 'h', "object-move", "Pan"),
    (Tool::Zoom, 'z', "zoom", "Zoom"),
];
const SHAPES: [Shape; 5] = [
    Shape::Rectangle,
    Shape::Ellipse,
    Shape::Triangle,
    Shape::Polygon,
    Shape::Star,
];
const LINES: [Shape; 3] = [Shape::Line, Shape::Arrow, Shape::Curve];

pub fn set_tool(a: &Rc<App>, tool: Tool) {
    canvas::cancel(a);
    a.options.borrow_mut().tool = tool;
    refresh(a);
    a.canvas.grab_focus()
}
pub fn pick(a: &Rc<App>, color: Color) {
    set_color(a, color, colors::secondary(a))
}
pub fn preview_color(a: &Rc<App>, color: Color, secondary: bool) {
    let mut o = a.options.borrow_mut();
    if secondary {
        o.secondary = color
    } else {
        o.color = color
    }
    if o.tool == Tool::Move {
        let mut s = a.state.borrow_mut();
        if s.target_unlocked() {
            for i in s.selected.clone() {
                let obj = &mut s.layer_mut().objects[i];
                match &mut obj.kind {
                    Content::Text { .. } if !secondary => obj.color = color,
                    Content::Shape { fill, stroke, .. } => {
                        if secondary || fill.is_none() {
                            *stroke = Some(color)
                        } else {
                            *fill = Some(color)
                        }
                    }
                    _ => (),
                }
            }
        }
    }
    drop(o);
    canvas::invalidate(a)
}
pub fn set_color(a: &Rc<App>, color: Color, secondary: bool) {
    preview_color(a, color, secondary);
    colors::record(a, color);
    commit(a, "Change color");
}

fn tool_family(tool: Tool) -> &'static str {
    match tool {
        Tool::Move | Tool::Select | Tool::Wand | Tool::Crop => "paint-selection",
        Tool::Brush | Tool::Pencil | Tool::Eraser => "paint-drawing",
        Tool::Fill | Tool::Gradient | Tool::Picker | Tool::Clone => "paint-color",
        Tool::Text | Tool::Shape | Tool::Line => "paint-objects",
        Tool::Pan | Tool::Zoom => "paint-navigation",
    }
}

// Papirus only supplies fixed-color artwork for these two tools. Use the
// image's live foreground and GTK's logical coordinates at every scale.
fn paint_symbol(tool: Tool, image: &gtk::Widget, cr: &gtk::cairo::Context) -> glib::Propagation {
    let fg = image.style_context().color(image.state_flags());
    let (r, g, b, a) = (fg.red(), fg.green(), fg.blue(), fg.alpha());
    let size = image.allocated_width().min(image.allocated_height()) as f64;
    cr.translate(
        (image.allocated_width() as f64 - size) * 0.5,
        (image.allocated_height() as f64 - size) * 0.5,
    );
    cr.scale(size / 16., size / 16.);
    cr.set_source_rgba(r, g, b, a);
    if tool == Tool::Gradient {
        let ramp = gtk::cairo::LinearGradient::new(1., 0., 15., 0.);
        ramp.add_color_stop_rgba(0., r, g, b, a);
        ramp.add_color_stop_rgba(1., r, g, b, 0.);
        cr.rectangle(1.5, 2.5, 13., 11.);
        cr.set_line_width(1.);
        let _ = cr.stroke_preserve();
        let _ = cr.set_source(&ramp);
    } else {
        cr.arc(8., 4., 3., 0., std::f64::consts::TAU);
        cr.rectangle(6.5, 5., 3., 5.);
        cr.rectangle(2., 9., 12., 3.);
        cr.rectangle(1., 13., 14., 2.);
    }
    let _ = cr.fill();
    glib::Propagation::Stop
}

// Keep related controls together. A FlowBox sizes each column according to
// its widest child, including controls on subsequent rows.
pub fn fit_strip(bar: &gtk::FlowBox, available: i32) {
    let widths: Vec<_> = bar
        .children()
        .iter()
        .map(|w| w.preferred_width().1)
        .collect();
    let columns = (1..=widths.len())
        .rev()
        .find(|&n| {
            let cells = (0..n)
                .map(|i| widths.iter().skip(i).step_by(n).max().unwrap())
                .sum::<i32>();
            cells
                + (n as i32 - 1) * bar.column_spacing() as i32
                + bar.margin_start()
                + bar.margin_end()
                <= available
        })
        .unwrap_or(1) as u32;
    if columns != bar.min_children_per_line() || columns != bar.max_children_per_line() {
        bar.set_min_children_per_line(columns);
        bar.set_max_children_per_line(columns);
    }
}

pub fn rebuild(a: &Rc<App>) {
    let tool = a.options.borrow().tool;
    if a.rail.children().is_empty() {
        let mut previous = None;
        for &(item, key, name, title) in TOOLS {
            let b = icon(
                a,
                &format!("{name}-symbolic"),
                &format!("{title} ({})", key.to_ascii_uppercase()),
                move |a| set_tool(a, item),
            );
            b.set_valign(gtk::Align::Center);
            b.style_context().add_class("ku-compact");
            if matches!(item, Tool::Gradient | Tool::Clone) {
                if let Some(image) = b.image() {
                    image.connect_draw(move |w, cr| paint_symbol(item, w, cr));
                }
            }
            let family = tool_family(item);
            b.style_context().add_class(family);
            if previous.is_some_and(|prev| prev != family) {
                b.set_margin_top(6)
            }
            previous = Some(family);
            a.rail.add(&b);
        }
        a.rail.show_all()
    }
    for ((item, ..), widget) in TOOLS.iter().zip(a.rail.children()) {
        select_class(&widget, tool == *item);
    }
    let bar = &a.controls;
    clear(bar);
    if tool == Tool::Move {
        let state = a.state.borrow();
        if let Some(obj) = state.object().filter(|_| state.selected.len() == 1) {
            let mut o = a.options.borrow_mut();
            match &obj.kind {
                Content::Text { .. } => o.color = obj.color,
                Content::Shape { fill, stroke, .. } => {
                    if let Some(c) = fill.or(*stroke) {
                        o.color = c
                    }
                    if let Some(c) = stroke {
                        o.secondary = *c
                    }
                }
                _ => (),
            }
        }
    }
    let opts = a.options.borrow().clone();
    let title = TOOLS.iter().find(|e| e.0 == tool).unwrap().3;
    let heading = ku::label(title, "kanso-body-medium");
    heading.set_height_request(38);
    bar.add(&heading);
    let size = || {
        bar.add(&field(a, "Size (px)", opts.size, 1., 2048., |a, v| {
            a.options.borrow_mut().size = v
        }))
    };
    let merged = || {
        bar.add(&toggle(a, "All layers", opts.merged, |a, v| {
            a.options.borrow_mut().merged = v
        }))
    };
    let combine = || {
        bar.add(&choice(
            a,
            &["Replace", "Add", "Subtract", "Intersect", "XOR"],
            opts.combine,
            |a, i| a.options.borrow_mut().combine = i,
        ))
    };
    match tool {
        Tool::Brush | Tool::Pencil | Tool::Clone | Tool::Eraser => {
            size();
            bar.add(&field(
                a,
                "Opacity (%)",
                opts.opacity * 100.,
                1.,
                100.,
                |a, v| a.options.borrow_mut().opacity = v / 100.,
            ));
            if tool != Tool::Pencil {
                let advanced = ku::button("More…", Action::Secondary);
                let weak = Rc::downgrade(a);
                advanced.connect_clicked(move |button| {
                    let Some(a) = weak.upgrade() else { return };
                    let a = &a;
                    let opts = a.options.borrow().clone();
                    let extra = ku::column(ku::GAP);
                    extra.set_border_width(12);
                    extra.add(&field(
                        a,
                        "Hardness (%)",
                        opts.hardness * 100.,
                        0.,
                        100.,
                        |a, v| a.options.borrow_mut().hardness = v / 100.,
                    ));
                    extra.add(&field(
                        a,
                        "Smoothing (%)",
                        opts.smoothing * 100.,
                        0.,
                        100.,
                        |a, v| a.options.borrow_mut().smoothing = v / 100.,
                    ));
                    show_panel(button, &extra);
                });
                bar.add(&advanced);
            }
            if tool == Tool::Clone {
                merged()
            }
        }
        Tool::Shape | Tool::Line => {
            if tool == Tool::Shape {
                let idx = SHAPES.iter().position(|s| *s == opts.shape).unwrap_or(0);
                bar.add(&choice(
                    a,
                    &["Rectangle", "Ellipse", "Triangle", "Polygon", "Star"],
                    idx,
                    |a, i| a.options.borrow_mut().shape = SHAPES[i],
                ));
                bar.add(&choice(
                    a,
                    &["Fill", "Outline", "Both"],
                    if opts.fill {
                        if opts.stroke {
                            2
                        } else {
                            0
                        }
                    } else {
                        1
                    },
                    |a, i| {
                        let mut o = a.options.borrow_mut();
                        o.fill = i != 1;
                        o.stroke = i != 0
                    },
                ));
                bar.add(&field(a, "Radius (px)", opts.radius, 0., 4096., |a, v| {
                    a.options.borrow_mut().radius = v
                }));
            } else {
                let idx = LINES.iter().position(|s| *s == opts.line).unwrap_or(0);
                bar.add(&choice(a, &["Line", "Arrow", "Curve"], idx, |a, i| {
                    a.options.borrow_mut().line = LINES[i]
                }));
            }
            size();
        }
        Tool::Select => {
            bar.add(&choice(
                a,
                &["Rectangle", "Ellipse", "Lasso"],
                opts.region,
                |a, i| a.options.borrow_mut().region = i,
            ));
            combine();
            bar.add(&button(a, "Deselect", Action::Secondary, deselect));
            bar.add(&button(
                a,
                "Move pixels",
                Action::Secondary,
                canvas::begin_transform,
            ));
        }
        Tool::Wand | Tool::Fill => {
            if tool == Tool::Wand {
                combine()
            }
            bar.add(&field(
                a,
                "Tolerance",
                opts.tolerance as f64,
                0.,
                255.,
                |a, v| a.options.borrow_mut().tolerance = v as u8,
            ));
            bar.add(&toggle(a, "Contiguous", opts.contiguous, |a, v| {
                a.options.borrow_mut().contiguous = v
            }));
            merged()
        }
        Tool::Gradient => bar.add(&choice(
            a,
            &["Linear", "Radial"],
            usize::from(opts.radial),
            |a, i| a.options.borrow_mut().radial = i == 1,
        )),
        Tool::Picker => merged(),
        Tool::Crop => {
            bar.add(&button(
                a,
                "Apply crop",
                Action::Primary,
                canvas::apply_crop,
            ));
            bar.add(&button(a, "Cancel", Action::Quiet, deselect));
        }
        Tool::Text => bar.add(&ku::body("Click or drag a box")),
        Tool::Move => object_bar(a),
        Tool::Zoom | Tool::Pan => {
            bar.add(&button(a, "Fit", Action::Secondary, canvas::fit));
            bar.add(&button(a, "100%", Action::Secondary, |a| {
                canvas::zoom(a, 0.)
            }));
        }
    }
    for child in bar.children() {
        child.set_can_focus(false);
        // Allow stacked number fields to align their right edges.
        let field = child
            .downcast_ref::<gtk::FlowBoxChild>()
            .and_then(|c| c.child())
            .is_some_and(|w| w.is::<gtk::Box>() && !w.style_context().has_class("ku-toggle"));
        if !field {
            child.set_halign(gtk::Align::Start);
        }
        child.set_valign(gtk::Align::Center);
    }
    bar.show_all();
    fit_strip(bar, a.canvas.allocated_width().max(270));
    a.status.set_text(match tool {
        Tool::Move => "Shift-click to select several  ·  Ctrl-drag to copy",
        Tool::Clone => "Ctrl-click to sample, then drag to clone",
        Tool::Crop => "Drag a region and press Enter",
        Tool::Shape | Tool::Line => "Shift constrains geometry",
        Tool::Brush | Tool::Eraser | Tool::Pencil => "Scroll over Size or use [ and ]",
        _ => "Space + drag to pan  ·  Ctrl + scroll to zoom",
    });
}
fn object_bar(a: &Rc<App>) {
    let bar = &a.controls;
    let s = a.state.borrow();
    bar.add(&toggle(a, "Snap", a.options.borrow().snap, |a, v| {
        a.options.borrow_mut().snap = v
    }));
    if !s.target_unlocked() {
        bar.add(&ku::body("Locked or hidden"));
        return;
    }
    if s.selected.len() > 1 {
        let grouped = s.object().is_some_and(|o| {
            o.group.is_some()
                && s.selected
                    .iter()
                    .all(|i| s.layer().objects[*i].group == o.group)
        });
        let action = if grouped { "Ungroup" } else { "Group" };
        bar.add(&button(a, action, Action::Secondary, move |a| {
            edit(a, action, |s| s.group(grouped))
        }));

        bar.add(&button(a, "Align left", Action::Secondary, |a| align(a, 0)));
        bar.add(&button(a, "Center", Action::Secondary, |a| align(a, 1)));
        bar.add(&button(a, "Align top", Action::Secondary, |a| align(a, 2)));
    }
    if s.selected.len() != 1 {
        return;
    }
    let Some(obj) = s.object() else { return };
    match &obj.kind {
        Content::Text { .. } => bar.add(&button(a, "Edit text", Action::Secondary, |a| {
            edit_text(a, 0., 0., 0., true)
        })),
        Content::Shape {
            width,
            radius,
            fill,
            stroke,
            shape,
            ..
        } => {
            if !LINES.contains(shape) {
                let idx = SHAPES.iter().position(|s| s == shape).unwrap_or(0);
                bar.add(&choice(
                    a,
                    &["Rectangle", "Ellipse", "Triangle", "Polygon", "Star"],
                    idx,
                    |a, i| {
                        edit(a, "Change shape", |s| {
                            if let Content::Shape { shape, .. } = &mut s.object_mut().unwrap().kind
                            {
                                *shape = SHAPES[i]
                            }
                        })
                    },
                ));
                let mode = if fill.is_none() {
                    1
                } else if stroke.is_some() {
                    2
                } else {
                    0
                };
                bar.add(&choice(a, &["Fill", "Outline", "Both"], mode, |a, i| {
                    let o = a.options.borrow().clone();
                    edit(a, "Fill and outline", |s| {
                        if let Content::Shape { fill, stroke, .. } =
                            &mut s.object_mut().unwrap().kind
                        {
                            *fill = (i != 1).then(|| fill.unwrap_or(o.color));
                            *stroke = (i != 0).then(|| stroke.unwrap_or(o.secondary))
                        }
                    })
                }));
            }
            bar.add(&object_field(a, "Size (px)", *width, 1., 2048., |o, v| {
                if let Content::Shape { width, .. } = &mut o.kind {
                    *width = v
                }
            }));
            if *shape == Shape::Rectangle {
                bar.add(&object_field(
                    a,
                    "Radius (px)",
                    *radius,
                    0.,
                    4096.,
                    |o, v| {
                        if let Content::Shape { radius, .. } = &mut o.kind {
                            *radius = v
                        }
                    },
                ))
            }
        }
        _ => (),
    }
    bar.add(&button(a, "Transform…", Action::Secondary, transform));
}
fn object_field(
    a: &Rc<App>,
    name: &'static str,
    v: f64,
    min: f64,
    max: f64,
    change: fn(&mut Object, f64),
) -> gtk::Box {
    field(a, name, v, min, max, move |a, v| {
        if let Some(obj) = a.state.borrow_mut().object_mut() {
            change(obj, v)
        }
        canvas::invalidate(a);
        record(a, name);
        titles(a);
        if a.pane.active() == 2 {
            sidebar::rebuild(a)
        }
    })
}
fn align(a: &Rc<App>, mode: u8) {
    edit(a, "Align objects", |s| {
        let items = s.selection_objects();
        if items.is_empty() {
            return;
        }
        let first = &items[0];
        let target = match mode {
            0 => first.x,
            1 => first.x + first.w / 2.,
            _ => first.y,
        };
        for i in s.selected.clone() {
            let o = &mut s.layer_mut().objects[i];
            match mode {
                0 => o.x = target,
                1 => o.x = target - o.w / 2.,
                _ => o.y = target,
            }
        }
    })
}
fn transform(a: &Rc<App>) {
    let Some(o) = a.state.borrow().object().cloned() else {
        return;
    };
    let body = ku::column(8);
    let sizes = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
    let fields = [
        ("X", o.x, -65536.),
        ("Y", o.y, -65536.),
        ("Width", o.w, 1.),
        ("Height", o.h, 1.),
        ("Angle (°)", o.angle, -360.),
    ]
    .map(|(label, v, min)| {
        let n = number(
            label,
            v,
            min,
            if label == "Angle (°)" { 360. } else { 65536. },
        );
        n.set_digits(2);
        sizes.add_widget(&n);
        body.add(&ku::setting(label, &n));
        n
    });
    if modal(
        a,
        "Transform object",
        &body,
        ("Apply", Action::Primary),
        None,
    ) == 1
    {
        edit(a, "Transform", |s| {
            if let Some(o) = s.object_mut() {
                [o.x, o.y, o.w, o.h, o.angle] = fields.map(|n| n.value())
            }
        })
    }
}
pub fn edit_text(a: &Rc<App>, x: f64, y: f64, width: f64, existing: bool) {
    if !a.state.borrow().editable() {
        return;
    }
    let mut obj = if existing {
        let Some(o) = a.state.borrow().object().cloned() else {
            return;
        };
        if o.locked {
            return;
        }
        o
    } else {
        let mut o = Object::new(
            "Text",
            Content::Text {
                text: String::new(),
                font: "Google Sans".into(),
                size: 32.,
                bold: false,
                italic: false,
                align: 0,
                wrap: Some(width > 1.),
            },
            x,
            y,
            width,
            40.,
        );
        o.color = a.options.borrow().color;
        o
    };
    let Content::Text {
        text,
        font,
        size,
        bold,
        italic,
        align,
        wrap: wrapped,
    } = &obj.kind
    else {
        return;
    };
    let body = ku::column(ku::GAP);
    let view = ku::styled(gtk::TextView::new(), "ku-editor kanso-body");
    view.set_left_margin(12);
    view.set_right_margin(12);
    view.set_top_margin(8);
    view.set_bottom_margin(8);
    if let Some(access) = view.accessible() {
        access.set_name("Text");
    }
    view.style_context().add_class("paint-text");
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_size_request(400, 110);
    let buf = view.buffer().unwrap();
    buf.set_text(text);
    buf.select_range(&buf.end_iter(), &buf.start_iter());
    let text_scroll = scroll(&view, false);
    // Fit whole lines at the live UI text size, including the top inset.
    let scroll = text_scroll.downgrade();
    view.connect_style_updated(move |view| {
        if let Some(scroll) = scroll.upgrade() {
            let line = view.create_pango_layout(Some("Ag")).pixel_size().1;
            scroll.set_min_content_height(8 + 6 * line);
        }
    });
    body.add(&text_scroll);
    view.connect_map(|v| v.grab_focus());
    let fontlist = view
        .pango_context()
        .list_families()
        .into_iter()
        .map(|f| f.name().to_string())
        .collect::<Vec<_>>();
    let mut fonts = fontlist.iter().map(String::as_str).collect::<Vec<_>>();
    fonts.sort();
    let family = ku::Dropdown::new(&fonts, font);
    family.set_width(220);
    let px = number("Font size (px)", *size, 1., 4096.);
    let line = row(8);
    family.button.set_halign(gtk::Align::Fill);
    line.pack_start(&family.button, true, true, 0);
    line.add(&ku::body("Size (px)"));
    line.add(&px);
    body.add(&line);
    let b = ku::Toggle::new("Bold", *bold);
    let it = ku::Toggle::new("Italic", *italic);
    let alignment = ku::segmented(&["Left", "Center", "Right"], *align);
    let line = row(8);
    line.add(b.widget());
    line.add(it.widget());
    line.pack_start(alignment.widget(), true, true, 0);
    body.add(&line);
    let wrap = ku::checkbox("Wrap at box width");
    wrap.set_active(wrapped.unwrap_or_else(|| {
        // Before the wrap flag, free labels had two extra pixels of width.
        let (natural, _) = text_size(text, font, *size, *bold, *italic);
        (obj.w - natural - 2.).abs() > 0.01
    }));
    if obj.w > 1. {
        body.add(&wrap)
    }
    if modal(
        a,
        if existing { "Edit text" } else { "Add text" },
        &body,
        ("Apply", Action::Primary),
        None,
    ) != 1
    {
        return;
    }
    let text = buf
        .text(&buf.start_iter(), &buf.end_iter(), true)
        .unwrap_or_default()
        .to_string();
    if text.trim().is_empty() {
        return;
    }
    let font = family
        .button
        .active_text()
        .map(|s| s.to_string())
        .unwrap_or_else(|| font.clone());
    let (size, bold, italic, align) = (
        px.value(),
        b.is_active(),
        it.is_active(),
        alignment.active(),
    );
    let (w, h) = wrapped_text_size(
        &text,
        &font,
        size,
        bold,
        italic,
        if wrap.is_active() { obj.w } else { 0. },
    );
    obj.w = w + if wrap.is_active() { 0. } else { 2. };
    obj.h = h + 1.;
    let label = |text: &str| {
        text.lines()
            .next()
            .unwrap_or("Text")
            .chars()
            .take(48)
            .collect::<String>()
    };
    if let Content::Text { text: old, .. } = &obj.kind {
        if !existing || obj.name == label(old) {
            obj.name = label(&text);
        }
    }
    obj.kind = Content::Text {
        text,
        font,
        size,
        bold,
        italic,
        align,
        wrap: Some(wrap.is_active()),
    };
    a.options.borrow_mut().tool = Tool::Move;
    edit(a, if existing { "Edit text" } else { "Add text" }, |s| {
        if existing {
            *s.object_mut().unwrap() = obj
        } else {
            s.push_object(obj)
        }
    })
}

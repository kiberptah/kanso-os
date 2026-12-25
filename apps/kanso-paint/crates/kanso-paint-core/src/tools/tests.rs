use super::*;
use crate::{render, Document, History};
use image::{Rgba, RgbaImage};

fn shape(shape: Shape) -> Object {
    Object::new(
        "Shape",
        Content::Shape {
            shape,
            fill: Some([240, 0, 0, 255]),
            stroke: None,
            width: 4.,
            radius: 0.,
            points: vec![],
        },
        0.,
        0.,
        20.,
        20.,
    )
}

fn brush() -> Brush {
    Brush {
        color: [1, 2, 3, 255],
        size: 1.,
        hardness: 1.,
        opacity: 1.,
        erase: false,
        pencil: true,
        clone: None,
    }
}

#[test]
fn resize_keeps_anchor_and_reverse_arrow_direction() {
    let mut arrow = shape(Shape::Arrow);
    geometry(&mut arrow, (43., 8.), (2., 14.), false);
    let Content::Shape { points, .. } = &arrow.kind else {
        panic!()
    };
    assert_eq!(world(&arrow, points[0]), (43., 8.));
    assert_eq!(world(&arrow, points[1]), (2., 14.));
    arrow.angle = 73.;
    let mut scaled = arrow.clone();
    let target = world(&arrow, (2., 2.));
    resize(&mut scaled, &arrow, 2, target, true);
    assert!(distance(corners(&scaled)[0], corners(&arrow)[0]) < 1e-6);
    assert!(distance(corners(&scaled)[2], target) < 1e-6);
    assert!((scaled.w - arrow.w * 2.).abs() < 1e-6);
}

#[test]
fn selecting_and_moving_respects_locks_and_object_order() {
    let mut s = State::new(Document::new(100, 100));
    s.push_object(shape(Shape::Rectangle));
    s.push_object(shape(Shape::Ellipse));
    assert_eq!(hit(&s, (10., 10.), 0.), Some((0, 1)));
    s.object_mut().unwrap().locked = true;
    assert_eq!(hit(&s, (10., 10.), 0.), Some((0, 0)));
    marquee(&mut s, (-3., -4.), (33., 30.), false);
    assert_eq!(s.selected, [0]);
    let (delta, guides) = snap(&s, (41., 80.1), 3.);
    assert_eq!(guides, [Some(50.), Some(100.)]);
    assert_eq!(delta, (40., 80.));
    assert!(nudge(&mut s, delta.0, delta.1));
    assert_eq!(s.layer().objects[1].x, 0.);
    s.layer_mut().locked = true;
    assert!(!nudge(&mut s, 2., 3.));
    assert!(!begin_paint(&mut s, false));
}

#[test]
fn pixel_region_geometry_and_boolean_ops() {
    let a = Selection::area(20, 20, (-5., 2.), (6., 11.), false);
    assert_eq!(a.bounds(), Some((0, 2, 7, 10)));
    let mut lines = vec![];
    a.outline(|x, y| lines.push((x, y)));
    assert_eq!(lines.len(), 4);
    let b = Selection::lasso(20, 20, &[(5., 3.), (15., 3.), (5., 13.)]);
    assert!(b.contains(6, 4) && !b.contains(11, 10));
    let inside = b.clone().combine(Some(&a), Combine::Intersect);
    assert!(inside.contains(5, 4) && !inside.contains(2, 4));
    assert!(b
        .clone()
        .combine(Some(&a), Combine::Subtract)
        .contains(2, 4));
    assert!(!b.clone().combine(Some(&a), Combine::Xor).contains(5, 4));
    assert!(b.combine(Some(&a), Combine::Add).contains(9, 4));
    assert_eq!(a, a.inverted().inverted());
    let ellipse = Selection::area(20, 20, (8., 8.), (16., 16.), true);
    assert!(ellipse.contains(11, 12) && !ellipse.contains(8, 8));
}

#[test]
fn wand_handles_islands_and_alpha() {
    let mut source = RgbaImage::from_pixel(7, 8, Rgba([240, 220, 180, 255]));
    for y in 0..8 {
        source[(3, y)] = Rgba([40, 200, 170, 255]);
    }
    source[(0, 0)] = Rgba([230, 220, 180, 255]);
    let local = Selection::flood(&source, 1, 1, 10, false);
    assert!(local.contains(0, 0) && !local.contains(5, 1));
    assert!(!Selection::flood(&source, 1, 1, 9, false).contains(0, 0));
    let all = Selection::flood(&source, 1, 1, 10, true);
    assert!(all.contains(5, 1) && !all.contains(3, 1));
    source[(0, 0)] = Rgba([255, 255, 255, 0]);
    source[(1, 0)] = Rgba([0, 0, 0, 0]);
    assert!(Selection::flood(&source, 0, 0, 0, false).contains(1, 0));
    let mut s = State::new(Document::from_image(source));
    s.selection = Some(Selection::area(7, 8, (0., 0.), (6., 4.), false));
    assert!(fill(&mut s, &all, [15; 4]));
    let out = render(&s.doc);
    assert_eq!(out[(5, 6)], Rgba([240, 220, 180, 255]));
    assert_ne!(out[(5, 4)], out[(5, 6)]);
}

#[test]
fn stroke_adds_one_reversible_item_above_a_shape() {
    let mut s = State::new(Document::new(90, 35));
    let original = shape(Shape::Rectangle);
    s.push_object(original.clone());
    let mut hist = History::new(s.clone(), "New");
    assert!(!begin_paint(&mut s, true));
    assert!(begin_paint(&mut s, false));
    let brush = brush();
    for (x, end) in [(1., 25.), (25., 76.)] {
        assert!(brush.stroke(&mut s, (x, 3.), (end, 3.), 1.))
    }
    hist.record(&s, "Brush");
    assert_eq!(s.layer().objects[0], original);
    assert_eq!(s.layer().objects.len(), 2);
    let image = render(&s.doc);
    for x in 1..=76 {
        assert_eq!(image[(x, 3)].0, brush.color)
    }
    assert!(begin_paint(&mut s, true));
    assert!(Brush {
        erase: true,
        ..brush
    }
    .stroke(&mut s, (44., 3.), (44., 3.), 1.));
    assert_eq!(render(&s.doc)[(44, 3)][3], 0);
    assert_eq!(render(&hist.current().state.doc), image);
    assert_eq!(hist.jump(0).unwrap().layer().objects, [original]);
}

#[test]
fn clone_and_gradient_preserve_unselected_pixels() {
    let mut s = State::new(Document::from_image(RgbaImage::new(16, 16)));
    s.selection = Some(Selection::area(16, 16, (4., 0.), (9., 15.), false));
    assert!(gradient(
        &mut s,
        (4.5, 0.5),
        (9.5, 0.5),
        [[50, 10, 30, 255], [255; 4]],
        false
    ));
    let source = sample(&s, true);
    assert_eq!(source[(4, 2)].0, [50, 10, 30, 255]);
    assert_eq!(source[(9, 2)].0, [255; 4]);
    assert_eq!(source[(3, 2)].0, [0; 4]);
    s.selection = None;
    let stamp = Brush {
        clone: Some((source.into(), (3., 0.))),
        ..brush()
    };
    assert!(stamp.stroke(&mut s, (1., 2.), (1., 2.), 1.));
    assert_eq!(render(&s.doc)[(1, 2)].0, [50, 10, 30, 255]);
}

#[test]
fn lift_and_crop_retain_source_and_restore_edits() {
    let original = RgbaImage::from_pixel(32, 30, Rgba([10, 20, 30, 255]));
    let mut s = State::new(Document::from_image(original.clone()));
    s.selection = Some(Selection::area(32, 30, (0., 0.), (9., 7.), false));
    assert_eq!(copy_pixels(&s, false).unwrap().image.dimensions(), (10, 8));
    assert!(lift(&mut s, false));
    assert_eq!(render(&s.doc), original);
    assert!(nudge(&mut s, 11., 0.));
    assert_eq!(render(&s.doc)[(0, 0)].0, [0; 4]);
    assert!(crop(&mut s, 8, 10, 16, 16));
    assert_eq!(s.layer().objects[0].x, -8.);
    assert_eq!(s.layer().objects[0].w, 32.);
    assert_eq!(s.layer().objects[1].x, 3.);
    assert!(!crop(&mut s, 8, 0, 9, 15));
}

#[test]
fn multiple_items_rotate_together_without_rasterization() {
    let mut s = State::new(Document::new(128, 128));
    s.push_object(shape(Shape::Ellipse));
    let mut other = shape(Shape::Rectangle);
    other.x += 40.;
    s.push_object(other);
    s.selected = vec![0, 1];
    let mut result = s.clone();
    adjust_selection(&mut result, &s, Handle::Rotate, (55., 10.), true);
    assert!(distance(center(&result.layer().objects[0]), (30., -10.)) < 1e-6);
    assert!(distance(center(&result.layer().objects[1]), (30., 30.)) < 1e-6);
    assert_eq!(result.layer().objects[0].angle, 90.);
    assert_eq!(result.layer().objects[1].kind, s.layer().objects[1].kind);
}

#[test]
fn pixel_pencil_diagonal_has_no_antialias_fringe() {
    let mut s = State::new(Document::new(16, 16));
    assert!(begin_paint(&mut s, false));
    assert!(brush().stroke(&mut s, (1., 1.), (11., 11.), 1.));
    for (x, y, p) in render(&s.doc).enumerate_pixels() {
        let expected = if x == y && (1..=11).contains(&x) {
            255
        } else {
            0
        };
        assert_eq!(p[3], expected);
    }
}

#[test]
fn sparse_brush_motion_rounds_turns_and_reaches_both_endpoints() {
    let mut s = State::new(Document::new(56, 60));
    let brush = Brush {
        pencil: false,
        size: 2.,
        ..brush()
    };
    let (mut path, _) = brush.start(&mut s, (5.5, 10.5), 0.5, 1.).unwrap();
    path.advance(&mut s, (45.5, 10.5), Some(0.5));
    path.advance(&mut s, (45.5, 50.5), Some(0.5));
    path.advance(&mut s, (45.5, 50.5), None);
    let img = render(&s.doc);
    assert_eq!(img[(5, 10)][3], 128);
    assert_eq!(img[(45, 50)][3], 128);
    assert!(img[(40, 15)][3] > 0);
    assert_eq!(img[(45, 10)][3], 0);
    let mut covered = [false; 116];
    for (x, y, px) in img.enumerate_pixels() {
        assert!(px[3] <= 128);
        covered[(x + y) as usize] |= px[3] > 0;
    }
    assert!(covered[15..=95].iter().all(|painted| *painted));
}

#[test]
fn pencil_and_unsmoothed_brush_follow_raw_turns() {
    for pencil in [true, false] {
        let mut s = State::new(Document::new(40, 40));
        let brush = Brush { pencil, ..brush() };
        let smoothing = if pencil { 1. } else { 0. };
        let (mut path, _) = brush.start(&mut s, (5.5, 5.5), 1., smoothing).unwrap();
        path.advance(&mut s, (35.5, 5.5), Some(1.));
        path.advance(&mut s, (35.5, 35.5), None);
        for (x, y, px) in render(&s.doc).enumerate_pixels() {
            let painted = (y == 5 && (5..=35).contains(&x)) || (x == 35 && (5..=35).contains(&y));
            assert_eq!(px[3], if painted { 255 } else { 0 });
        }
    }
}

#[test]
fn translucency_is_independent_of_sample_frequency() {
    for erase in [true, false] {
        let draw = |step| {
            let mut s = State::new(Document::from_image(RgbaImage::from_pixel(
                70,
                14,
                Rgba([255; 4]),
            )));
            let brush = Brush {
                pencil: false,
                size: 6.,
                opacity: 0.5,
                erase,
                ..brush()
            };
            let (mut path, _) = brush.start(&mut s, (5.5, 6.5), 1., 0.25).unwrap();
            for x in (5..=65).step_by(step) {
                path.advance(&mut s, (x as f64 + 0.5, 6.5), Some(1.));
            }
            path.advance(&mut s, (65.5, 6.5), None);
            render(&s.doc)
        };
        let sparse = draw(30);
        assert_eq!(sparse, draw(1));
        assert_ne!(sparse[(25, 6)], Rgba([255; 4]));
    }
}

#[test]
fn scaled_lift_covers_document_pixels_without_disturbing_siblings() {
    let mut s = State::new(Document::from_image(RgbaImage::from_pixel(
        2,
        2,
        Rgba([30, 60, 90, 255]),
    )));
    s.resize(10, 10, true);
    s.layer_mut()
        .objects
        .push(Object::pixels(RgbaImage::from_pixel(1, 1, Rgba([255; 4]))));
    s.selected = vec![0];
    s.selection = Some(Selection::area(10, 10, (0., 0.), (6., 7.), false));
    let before = render(&s.doc);
    assert!(lift(&mut s, false));
    let Content::Pixels(image) = &s.object().unwrap().kind else {
        panic!()
    };
    assert!(image.pixels().all(|p| p.0 == [30, 60, 90, 255]));
    assert_eq!(render(&s.doc), before);
    assert_eq!(s.layer().objects[2].w, 1.);
    assert_eq!(s.layer().objects[0].w, 10.);
}

#[test]
fn edge_handles_resize_only_one_axis_about_the_rotated_opposite_edge() {
    let mut original = shape(Shape::Rectangle);
    original.angle = 37.;
    for (i, (x, y)) in MIDPOINTS.into_iter().enumerate() {
        let mut obj = original.clone();
        let anchor = MIDPOINTS[(i + 2) % 4];
        let point = world(
            &original,
            (
                if x == 0.5 { 0.1 } else { 2. * x - 0.5 },
                if y == 0.5 { 0.9 } else { 2. * y - 0.5 },
            ),
        );
        assert!(handles(&original, 1.).contains(&(Handle::Edge(i), world(&original, (x, y)))));
        adjust(&mut obj, &original, Handle::Edge(i), point, false);
        assert!(distance(world(&obj, anchor), world(&original, anchor)) < 1e-6);
        let expected = if i % 2 == 0 { (20., 30.) } else { (30., 20.) };
        assert!(distance((obj.w, obj.h), expected) < 1e-6);
    }
}

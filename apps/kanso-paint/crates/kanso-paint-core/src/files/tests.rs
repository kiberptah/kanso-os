use super::*;
use crate::{
    filters::{Filter, Kind},
    Layer, Object, Shape,
};
use image::Rgba;
use tempfile::tempdir;

fn sample() -> Document {
    Document::from_image(RgbaImage::from_pixel(9, 8, Rgba([100, 200, 133, 55])))
}

fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut result = (data.len() as u32).to_be_bytes().to_vec();
    result.extend(tag);
    result.extend(data);
    let mut crc = flate2::Crc::new();
    crc.update(&result[4..]);
    result.extend(crc.sum().to_be_bytes());
    result
}

#[test]
fn direct_save_accepts_standard_srgb_and_rejects_embedded_metadata() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("source.PNG");
    save(&sample(), &path, WriteMode::New).unwrap();
    assert!(direct_png(&path));
    let mut png = fs::read(&path).unwrap();
    // Insert immediately after IHDR and immediately before IEND.
    png.splice(33..33, chunk(b"sRGB", &[0]));
    png.splice(33..33, chunk(b"gAMA", &45_455u32.to_be_bytes()));
    fs::write(&path, &png).unwrap();
    assert_eq!(load(&path).unwrap(), sample());
    assert!(direct_png(&path));
    for (tag, data, offset) in [
        (b"eXIf", b"II*\x00\x08\x00\x00\x00".as_slice(), 33),
        (b"iCCP", b"Profile\0\0", 33),
        (b"pHYs", &[0; 9], 33),
        (b"gAMA", &100_000u32.to_be_bytes(), 33),
        (b"tEXt", b"Author\0Painter", png.len() - 12),
    ] {
        let mut tagged = png.clone();
        tagged.splice(offset..offset, chunk(tag, data));
        fs::write(&path, tagged).unwrap();
        assert!(!direct_png(&path), "{tag:?}");
    }
}

#[test]
fn direct_save_rejects_high_precision_and_unreadable_sources() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("source.png");
    assert!(!direct_png(&path));
    PngEncoder::new(File::create(&path).unwrap())
        .write_image(&[0; 8], 1, 1, image::ExtendedColorType::Rgba16)
        .unwrap();
    assert!(flat(&load(&path).unwrap()));
    assert!(!direct_png(&path));
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&[1; 3], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    fs::write(&path, &png).unwrap();
    assert!(direct_png(&path));
    fs::write(&path, &png[..png.len() - 12]).unwrap();
    assert!(!direct_png(&path));
    png[32] ^= 1;
    fs::write(&path, &png).unwrap();
    assert!(!direct_png(&path));
}

#[test]
fn editable_round_trip_preserves_pixels_geometry_and_filter_order() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("Notes.kpaint");
    let mut doc = sample();
    let mut layer = Layer::new("Labels");
    layer.opacity = 0.55;
    layer.objects.push(Object::new(
        "Title",
        Content::Text {
            text: "Coastline\n海".into(),
            font: "Sans".into(),
            size: 31.,
            bold: true,
            italic: false,
            align: 2,
            wrap: None,
        },
        -12.,
        30.,
        123.,
        19.,
    ));
    layer.objects.push(Object::new(
        "Arrow",
        Content::Shape {
            shape: Shape::Arrow,
            fill: Some([1, 2, 3, 4]),
            stroke: None,
            width: 5.,
            radius: 2.,
            points: vec![(4., 5.), (12., 16.)],
        },
        1.,
        3.,
        19.,
        2.,
    ));
    layer.objects.push(Object::pixels(RgbaImage::new(2, 4)));
    layer.objects[2].w = 23.;
    layer.objects[2].angle = 37.51203548432129;
    layer.filters.push(Filter::new(Kind::Contrast));
    doc.layers.push(layer);
    doc.filters.push(Filter::new(Kind::GaussianBlur));
    doc.filters.push(Filter::new(Kind::Sepia));
    save(&doc, &input, WriteMode::New).unwrap();
    assert_eq!(load(&input).unwrap(), doc);
    let mut data = fs::read(&input).unwrap();
    data.pop();
    fs::write(&input, &data).unwrap();
    assert!(load(&input).is_err());
    data[7] = 100;
    fs::write(&input, data).unwrap();
    assert!(load(&input).unwrap_err().contains("version"));
}

#[test]
fn protects_projects_and_saves_flat_png_and_webp_losslessly() {
    let dir = tempdir().unwrap();
    let png = dir.path().join("Flat.png");
    let webp = dir.path().join("Image.webp");
    let mut doc = sample();
    save(&doc, &png, WriteMode::InPlace).unwrap();
    assert_eq!(doc, load(&png).unwrap());
    save(&doc, &webp, WriteMode::New).unwrap();
    assert_eq!(doc, load(&webp).unwrap());
    doc.layers[0].filters.push(Filter::new(Kind::BlackWhite));
    doc.layers[0].filters[0].enabled = false;
    assert!(save(&doc, &png, WriteMode::InPlace).is_err());
    assert_eq!(sample(), load(&png).unwrap());
    doc.layers[0].filters.clear();
    doc.layers[0].objects[0].x = -1.;
    assert!(!flat(&doc));
    doc.layers[0].objects[0].x = 0.;
    assert!(flat(&doc));
    doc.layers.push(Layer::new("Ink"));
    assert!(!flat(&doc));
}

#[test]
fn flat_png_preserves_custom_names_and_groups_by_requiring_a_project() {
    let mut doc = sample();
    doc.layers[0].name = "Base photo".into();
    assert!(!flat(&doc));
    doc.layers[0].name = "Layer 1".into();
    doc.layers[0].objects[0].name = "Retouched".into();
    assert!(!flat(&doc));
    doc.layers[0].objects[0].name = "Paint".into();
    assert!(flat(&doc));
    doc.layers[0].objects[0].group = Some(1);
    assert!(!flat(&doc));
}

#[test]
fn validate_project_counts_serialized_objects_and_shared_pixels() {
    let mut doc = Document::new(512, 512);
    doc.layers = vec![Layer::new("Layer"); 512];
    validate_project(&doc).unwrap();
    doc.layers.push(Layer::new("Extra"));
    assert!(validate_project(&doc).is_err());
    doc.layers.truncate(1);
    let pixel = Object::pixels(RgbaImage::new(1, 1));
    doc.layers[0].objects = vec![pixel.clone(); 16384];
    validate_project(&doc).unwrap();
    doc.layers[0].objects.push(pixel);
    assert!(validate_project(&doc).is_err());
    let image = Object::pixels(RgbaImage::new(512, 512));
    doc.layers[0].objects = vec![image.clone(); 1024];
    validate_project(&doc).unwrap();
    doc.layers[0].objects.push(image);
    assert!(validate_project(&doc).unwrap_err().contains("1 GiB"));
}

#[test]
fn validate_project_measures_large_metadata_exactly() {
    let mut doc = sample();
    doc.layers[0].name = "a".repeat(3 * 1024 * 1024);
    validate_project(&doc).unwrap();
    doc.layers[0].name = "a".repeat(16 * 1024 * 1024);
    assert!(validate_project(&doc).unwrap_err().contains("16 MiB"));
}

#[test]
fn jpeg_matte_is_white() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.jpg");
    save(
        &Document::from_image(RgbaImage::new(10, 10)),
        &path,
        WriteMode::New,
    )
    .unwrap();
    let doc = load(&path).unwrap();
    let Content::Pixels(frame) = &doc.layers[0].objects[0].kind else {
        panic!()
    };
    assert_eq!(frame.get_pixel(3, 3).0, [255; 4]);
}

#[test]
fn bad_sizes_and_corrupt_metadata_never_replace_existing_content() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("One.kpaint");
    let doc = sample();
    save(&doc, &src, WriteMode::New).unwrap();
    let mut invalid = doc.clone();
    invalid.width = MAX_DIM + 1;
    assert!(save(&invalid, &src, WriteMode::InPlace).is_err());
    invalid = doc.clone();
    invalid.layers.clear();
    assert!(save(&invalid, &src, WriteMode::InPlace).is_err());
    assert_eq!(doc, load(&src).unwrap());
}

#[test]
fn offers_numbered_names_even_for_broken_links_and_retries_races() {
    let dir = tempdir().unwrap();
    let one = dir.path().join("Copy.png");
    let two = dir.path().join("Copy 2.png");
    fs::write(&one, b"old").unwrap();
    std::os::unix::fs::symlink("missing", &two).unwrap();
    let proposed = numbered(&one).unwrap();
    assert_eq!(proposed, dir.path().join("Copy 3.png"));
    fs::write(&proposed, b"race").unwrap();
    let saved = save(&sample(), &one, WriteMode::New).unwrap();
    assert_eq!(saved, dir.path().join("Copy 4.png"));
    assert_eq!(fs::read(&one).unwrap(), b"old");
    assert_eq!(fs::read(&proposed).unwrap(), b"race");
    assert!(two.is_symlink());
}

#[test]
fn cancelled_encoder_and_failed_trash_preserve_destination_and_clean_staging() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("Photo.png");
    fs::write(&path, b"original").unwrap();
    let result = publish(
        &path,
        WriteMode::Replace,
        |_| Err("cancelled".into()),
        |_| panic!(),
    );
    assert!(result.is_err());
    let result = publish(
        &path,
        WriteMode::Replace,
        |w| Ok(w.write_all(b"new")?),
        |_| Err("no Trash".into()),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn late_edits_and_new_destinations_survive_staged_publication() {
    for mode in [WriteMode::InPlace, WriteMode::Replace] {
        for existing in [false, true] {
            let dir = tempdir().unwrap();
            let path = dir.path().join("Photo.png");
            if existing {
                fs::write(&path, b"original").unwrap();
            }
            let result = publish(
                &path,
                mode,
                |writer| {
                    writer.write_all(b"ours")?;
                    fs::write(&path, b"other editor")?;
                    Ok(())
                },
                |_| panic!("must not trash a changed file"),
            );
            assert!(result.unwrap_err().to_string().contains("changed"));
            assert_eq!(fs::read(&path).unwrap(), b"other editor");
            assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        }
    }
}

#[test]
fn late_destination_removal_and_symlinks_do_not_allow_in_place_publication() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("Photo.kpaint");
    let away = dir.path().join("Moved.kpaint");
    fs::write(&path, b"original").unwrap();
    assert!(stamp(&path).is_some());
    let result = publish(
        &path,
        WriteMode::InPlace,
        |writer| {
            writer.write_all(b"ours")?;
            fs::rename(&path, &away)?;
            Ok(())
        },
        |_| panic!(),
    );
    assert!(result.is_err());
    assert!(!path.exists());
    std::os::unix::fs::symlink(&away, &path).unwrap();
    assert!(stamp(&path).is_none());
    assert!(save(&sample(), &path, WriteMode::InPlace).is_err());
    assert!(path.is_symlink());
    assert_eq!(fs::read(away).unwrap(), b"original");
}

#[test]
fn confirmed_replace_retains_recoverable_original_and_refuses_folders() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("Photo.png");
    let trash = dir.path().join("Trash");
    fs::create_dir(&trash).unwrap();
    fs::write(&path, b"original").unwrap();
    let old = trash.join("Photo.png");
    let saved = publish(
        &path,
        WriteMode::Replace,
        |w| Ok(w.write_all(b"new")?),
        |p| fs::rename(p, &old).map_err(|e| e.to_string()),
    )
    .unwrap();
    assert_eq!(fs::read(&saved).unwrap(), b"new");
    assert_eq!(fs::read(&old).unwrap(), b"original");
    assert!(publish(&trash, WriteMode::Replace, |_| Ok(()), |_| panic!()).is_err());
}

#[test]
#[ignore = "requires scripts/run-isolated-session.py and a private Trash"]
fn gio_replace_and_trash_failure() {
    let runtime = PathBuf::from(std::env::var_os("KANSO_ISOLATED_SESSION").unwrap());
    assert_eq!(
        Some(runtime.clone().into_os_string()),
        std::env::var_os("XDG_RUNTIME_DIR")
    );
    let root = runtime.parent().unwrap();
    assert!(root.starts_with("/tmp"));
    let data = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
    assert_eq!(data, root.join("data"));
    let original = root.join("home/Image.png");
    fs::write(&original, b"original").unwrap();
    save(&sample(), &original, WriteMode::Replace).unwrap();
    assert_eq!(load(&original).unwrap(), sample());
    let trash = data.join("Trash");
    assert_eq!(
        fs::read(trash.join("files/Image.png")).unwrap(),
        b"original"
    );
    assert!(fs::read_to_string(trash.join("info/Image.png.trashinfo"))
        .unwrap()
        .contains("Path="));
    fs::rename(&trash, data.join("offline")).unwrap();
    fs::write(&trash, b"unavailable").unwrap();
    let result = save(&Document::new(20, 20), &original, WriteMode::Replace);
    assert!(result.is_err());
    assert_eq!(load(&original).unwrap(), sample());
}

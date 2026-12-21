//! KPAINT v1: eight-byte signature, then one checksummed gzip member.
//! A little-endian u32 JSON byte count and UTF-8 scene metadata precede
//! the pixel objects in layer/object order. Each bitmap stores its source
//! width and height as LE u32 followed by straight RGBA8 rows.

use super::{dimensions, FileResult};
use crate::{filters::Filter, Content, Document};
use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use image::RgbaImage;
use std::io::{BufRead, Read, Write};

const MAGIC: &[u8; 8] = b"KPAINT\0\x01";
const MAX_JSON: usize = 16 * 1024 * 1024;
const MAX_BITMAP_BYTES: u64 = 1024 * 1024 * 1024;

fn check_filters(filters: &[Filter]) -> FileResult<()> {
    if filters.len() > 256 || filters.iter().any(|f| !f.is_valid()) {
        return Err("Invalid or oversized filter stack.".into());
    }
    Ok(())
}

fn check_scene(doc: &Document) -> FileResult<usize> {
    dimensions(doc.width, doc.height)?;
    if doc.layers.is_empty()
        || doc.layers.len() > 512
        || doc.layers.iter().map(|l| l.objects.len()).sum::<usize>() > 16384
    {
        return Err("Projects require 1–512 layers and at most 16,384 objects.".into());
    }
    check_filters(&doc.filters)?;
    // Conservative bounds for the v1 JSON keys, punctuation and numbers.
    // A byte of string content may need six bytes as a JSON escape.
    let mut max_bytes = 128 + 256 * doc.filters.len();
    for layer in &doc.layers {
        check_filters(&layer.filters)?;
        max_bytes += 256 + 256 * layer.filters.len() + 6 * layer.name.len();
        if !(0.0..=1.0).contains(&layer.opacity) || layer.name.contains('\0') {
            return Err("Invalid layer properties.".into());
        }
        for obj in &layer.objects {
            max_bytes += 768 + 6 * obj.name.len();
            // Avoid passing pathological input into Cairo/Pango or GTK.
            let valid = |n: f64| n.abs() <= 1_000_000.;
            if obj.name.contains('\0')
                || ![obj.x, obj.y, obj.w, obj.h, obj.angle]
                    .into_iter()
                    .all(valid)
                || obj.w <= 0.
                || obj.h <= 0.
            {
                return Err("Invalid object dimensions or position.".into());
            }
            match &obj.kind {
                Content::Text {
                    text,
                    font,
                    size,
                    align,
                    ..
                } => {
                    max_bytes += 6 * (text.len() + font.len());
                    if *align > 2
                        || text.contains('\0')
                        || font.contains('\0')
                        || !(0.01..=16384.).contains(size)
                    {
                        return Err("Invalid text properties.".into());
                    }
                }
                Content::Shape {
                    points,
                    width,
                    radius,
                    ..
                } => {
                    max_bytes += 64 * points.len();
                    if !valid(*width)
                        || !valid(*radius)
                        || *width < 0.
                        || *radius < 0.
                        || points.iter().any(|&(x, y)| !valid(x) || !valid(y))
                    {
                        return Err("Invalid shape geometry.".into());
                    }
                }
                Content::Pixels(_) => {}
            }
        }
    }
    Ok(max_bytes)
}

fn bitmap_size(w: u32, h: u32, budget: &mut u64) -> FileResult<usize> {
    dimensions(w, h)?;
    let len = u64::from(w) * u64::from(h) * 4;
    *budget = budget
        .checked_sub(len)
        .ok_or("Project exceeds 1 GiB of pixel content.")?;
    Ok(len as usize)
}

fn encode_metadata(doc: &Document) -> FileResult<Vec<u8>> {
    let metadata = serde_json::to_vec(doc)?;
    if metadata.len() > MAX_JSON {
        return Err("Project metadata exceeds 16 MiB.".into());
    }
    Ok(metadata)
}

pub(super) fn validate(doc: &Document) -> FileResult<()> {
    let max_bytes = check_scene(doc)?;
    // Shared bitmaps still require a separate copy for each occurrence on disk.
    let mut budget = MAX_BITMAP_BYTES;
    for obj in doc.layers.iter().flat_map(|l| &l.objects) {
        if let Content::Pixels(image) = &obj.kind {
            bitmap_size(image.width(), image.height(), &mut budget)?;
        }
    }
    // Ordinary edits only inspect the scene and dimensions. Near the metadata
    // limit, measure the exact encoding so large valid scenes remain editable.
    if max_bytes > MAX_JSON {
        encode_metadata(doc)?;
    }
    Ok(())
}

pub(super) fn write(doc: &Document, mut writer: impl Write) -> FileResult<()> {
    check_scene(doc)?;
    let metadata = encode_metadata(doc)?;
    writer.write_all(MAGIC)?;
    let mut compressed = GzEncoder::new(writer, Compression::fast());
    compressed.write_all(&(metadata.len() as u32).to_le_bytes())?;
    compressed.write_all(&metadata)?;
    let mut budget = MAX_BITMAP_BYTES;
    for obj in doc.layers.iter().flat_map(|l| &l.objects) {
        if let Content::Pixels(image) = &obj.kind {
            let (w, h) = image.dimensions();
            let len = bitmap_size(w, h, &mut budget)?;
            compressed.write_all(&w.to_le_bytes())?;
            compressed.write_all(&h.to_le_bytes())?;
            compressed.write_all(&image.as_raw()[..len])?;
        }
    }
    compressed.finish()?;
    Ok(())
}

fn read_u32(reader: &mut impl Read) -> FileResult<u32> {
    let mut word = [0; 4];
    reader.read_exact(&mut word)?;
    Ok(u32::from_le_bytes(word))
}

pub(super) fn read(mut reader: impl BufRead) -> FileResult<Document> {
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    if &header != MAGIC {
        return Err("Unrecognized Kanso Paint file or unsupported project version.".into());
    }
    let mut data = GzDecoder::new(reader);
    let size = read_u32(&mut data)? as usize;
    if size > MAX_JSON {
        return Err("Project metadata exceeds 16 MiB.".into());
    }
    let mut metadata = vec![0; size];
    data.read_exact(&mut metadata)?;
    let mut doc: Document = serde_json::from_slice(&metadata)?;
    check_scene(&doc)?;
    let mut budget = MAX_BITMAP_BYTES;
    for obj in doc.layers.iter_mut().flat_map(|l| &mut l.objects) {
        if let Content::Pixels(pixel) = &mut obj.kind {
            let (w, h) = (read_u32(&mut data)?, read_u32(&mut data)?);
            let mut bytes = vec![0; bitmap_size(w, h, &mut budget)?];
            data.read_exact(&mut bytes)?;
            *pixel = RgbaImage::from_raw(w, h, bytes)
                .ok_or("Invalid pixel buffer.")?
                .into();
        }
    }
    // Reading to the member boundary checks gzip's CRC and detects truncation.
    if data.read(&mut [0])? != 0 || !data.into_inner().fill_buf()?.is_empty() {
        return Err("Unexpected extra content in project.".into());
    }
    Ok(doc)
}

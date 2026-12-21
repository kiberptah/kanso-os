//! Document I/O and staged publication. A raster export is independent of
//! the active project. Only a directly representable PNG can be updated in place.

mod project;

use crate::{try_render, Blend, Content, Document, MAX_DIM, MAX_PIXELS};
use image::codecs::{
    jpeg::{JpegDecoder, JpegEncoder},
    png::{PngDecoder, PngEncoder},
    webp::{WebPDecoder, WebPEncoder},
};
use image::{DynamicImage, ImageDecoder, ImageEncoder, Limits, Rgb, RgbImage, RgbaImage};
use std::{
    borrow::Cow,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

type FileResult<T> = Result<T, Box<dyn std::error::Error>>;
const MAX_RASTER_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteMode {
    /// The active document, or an application-owned settings/recovery file.
    InPlace,
    /// Claim a fresh name atomically. An existing file is never replaced.
    New,
    /// Only after the user has explicitly confirmed this destination.
    Replace,
}

/// Identity and revision of a regular file. Include change time so restoring
/// the previous modification time after an edit doesn't hide the conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    len: u64,
}

impl From<&fs::Metadata> for Stamp {
    fn from(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
            len: m.len(),
        }
    }
}

fn destination_metadata(path: &Path) -> FileResult<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(Some(meta)),
        Ok(_) => Err("Choose a regular file or save as new.".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    destination_metadata(path).ok()?.as_ref().map(Stamp::from)
}

/// Reject an edit that could not be saved to a project or recovery file.
pub fn validate_project(doc: &Document) -> Result<(), String> {
    project::validate(doc).map_err(|e| e.to_string())
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn dimensions(w: u32, h: u32) -> FileResult<()> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!("Invalid image size {w} × {h}. Use at most {MAX_DIM} px per side and {MAX_PIXELS} pixels.").into());
    }
    Ok(())
}

/// A live object, transform, hidden content or filter requires a project,
/// even if the visible composite happens to match the source pixels.
pub fn flat(doc: &Document) -> bool {
    let [layer] = doc.layers.as_slice() else {
        return false;
    };
    if !doc.filters.is_empty()
        || !layer.filters.is_empty()
        || layer.name != "Layer 1"
        || layer.locked
        || !layer.visible
        || layer.blend != Blend::Normal
        || layer.opacity != 1.
    {
        return false;
    }
    match layer.objects.as_slice() {
        [] => true,
        [obj] => {
            obj.visible
                && !obj.locked
                && obj.group.is_none()
                && matches!(obj.name.as_str(), "Pixels" | "Paint")
                && obj.angle == 0.
                && obj.x == 0.
                && obj.y == 0.
                && obj.w == f64::from(doc.width)
                && obj.h == f64::from(doc.height)
                && matches!(&obj.kind, Content::Pixels(image) if image.dimensions() == (doc.width,doc.height))
        }
        _ => false,
    }
}

/// Check a loaded PNG before offering to update it in place. Our RGBA8
/// encoder cannot preserve higher precision or embedded metadata. Inspect
/// chunks through IEND because text and other metadata can follow the pixels.
pub fn direct_png(path: &Path) -> bool {
    extension(path) == "png" && check_png(path).unwrap_or(false)
}

fn check_png(path: &Path) -> FileResult<bool> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_RASTER_BYTES {
        return Ok(false);
    }
    let mut reader = BufReader::new(File::open(path)?.take(MAX_RASTER_BYTES + 1));
    let mut signature = [0; 8];
    reader.read_exact(&mut signature)?;
    if &signature != b"\x89PNG\r\n\x1a\n" {
        return Ok(false);
    }
    let mut header = false;
    let mut pixels = false;
    let mut buffer = [0; 8192];
    loop {
        let mut word = [0; 4];
        let mut tag = [0; 4];
        reader.read_exact(&mut word)?;
        reader.read_exact(&mut tag)?;
        let len = u32::from_be_bytes(word) as usize;
        if !header && &tag != b"IHDR" {
            return Ok(false);
        }
        // Bound memory independently of the file's declared chunk lengths.
        let mut crc = flate2::Crc::new();
        crc.update(&tag);
        let mut left = len;
        while left > 0 {
            let n = left.min(buffer.len());
            reader.read_exact(&mut buffer[..n])?;
            crc.update(&buffer[..n]);
            left -= n;
        }
        reader.read_exact(&mut word)?;
        if crc.sum() != u32::from_be_bytes(word) {
            return Ok(false);
        }
        match (&tag, len) {
            (b"IHDR", 13) if !header => {
                dimensions(
                    u32::from_be_bytes(buffer[..4].try_into()?),
                    u32::from_be_bytes(buffer[4..8].try_into()?),
                )?;
                if !matches!(
                    (buffer[8], buffer[9]),
                    (1 | 2 | 4 | 8, 0 | 3) | (8, 2 | 4 | 6)
                ) || buffer[10..12] != [0, 0]
                    || buffer[12] > 1
                {
                    return Ok(false);
                }
                header = true;
            }
            (b"IDAT", _) => pixels |= len != 0,
            (b"IEND", 0) => return Ok(pixels && reader.read(&mut word)? == 0),
            (b"PLTE", 3..=768) if !pixels && len.is_multiple_of(3) => {}
            (b"tRNS", 1..=256) if !pixels => {}
            // Standard sRGB declarations have the same interpretation as our output.
            (b"sRGB", 1) if !pixels && buffer[0] <= 3 => {}
            (b"gAMA", 4) if !pixels && buffer[..4] == 45_455u32.to_be_bytes() => {}
            (b"cHRM", 32)
                if !pixels
                    && [
                        31_270u32, 32_900, 64_000, 33_000, 30_000, 60_000, 15_000, 6_000,
                    ]
                    .into_iter()
                    .flat_map(u32::to_be_bytes)
                    .eq(buffer[..32].iter().copied()) => {}
            _ => return Ok(false),
        }
    }
}

pub fn load(path: &Path) -> Result<Document, String> {
    let before = stamp(path);
    let doc = decode(path).map_err(|e| format!("Could not open “{}”. {e}", path.display()))?;
    if stamp(path) != before {
        return Err(format!(
            "“{}” changed while opening. Open it again.",
            path.display()
        ));
    }
    Ok(doc)
}

fn decode(path: &Path) -> FileResult<Document> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err("Choose a regular file.".into());
    }
    let reader = BufReader::new(file);
    let ext = extension(path);
    if ext == "kpaint" {
        return project::read(reader);
    }
    if meta.len() > MAX_RASTER_BYTES {
        return Err("Raster file exceeds 512 MiB.".into());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIM);
    limits.max_image_height = Some(MAX_DIM);
    let mut decoder: Box<dyn ImageDecoder> = match ext.as_str() {
        "png" => {
            let png = PngDecoder::with_limits(reader, limits.clone())?;
            if png.is_apng()? {
                return Err("Animated PNG images are unsupported. Open a still frame.".into());
            }
            Box::new(png)
        }
        "jpg" | "jpeg" => Box::new(JpegDecoder::new(reader)?),
        "webp" => {
            let webp = WebPDecoder::new(reader)?;
            if webp.has_animation() {
                return Err("Animated WebP images are unsupported. Open a still frame.".into());
            }
            Box::new(webp)
        }
        _ => return Err("Choose a Kanso Paint project, PNG, JPEG or WebP file.".into()),
    };
    let (w, h) = decoder.dimensions();
    dimensions(w, h)?;
    decoder.set_limits(limits)?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(Document::from_image(image.into_rgba8()))
}

pub fn save(doc: &Document, path: &Path, mode: WriteMode) -> Result<PathBuf, String> {
    stage(path, mode, |writer| {
        dimensions(doc.width, doc.height)?;
        let ext = extension(path);
        if ext == "kpaint" {
            return project::write(doc, writer);
        }
        if mode == WriteMode::InPlace && (ext != "png" || !flat(doc)) {
            return Err("Save an editable .kpaint project or export a flattened copy.".into());
        }
        // Skip Cairo's premultiplied-alpha round trip for unmodified pixels.
        let image = match doc
            .layers
            .first()
            .and_then(|layer| layer.objects.first())
            .map(|obj| &obj.kind)
        {
            Some(Content::Pixels(rgba)) if flat(doc) => Cow::Borrowed(rgba.as_ref()),
            _ => Cow::Owned(try_render(doc)?),
        };
        encode_raster(writer, &ext, &image)
    })
}

fn encode_raster(out: &mut impl Write, ext: &str, img: &RgbaImage) -> FileResult<()> {
    let (w, h) = img.dimensions();
    match ext {
        "png" => PngEncoder::new(out).write_image(img, w, h, image::ExtendedColorType::Rgba8)?,
        "webp" => WebPEncoder::new_lossless(out).write_image(
            img,
            w,
            h,
            image::ExtendedColorType::Rgba8,
        )?,
        "jpg" | "jpeg" => {
            // JPEG has no alpha channel. Composite onto an opaque white matte.
            let rgb = RgbImage::from_fn(w, h, |x, y| {
                let [r, g, b, a] = img.get_pixel(x, y).0;
                Rgb([r, g, b]
                    .map(|c| 255 - (((255 - u16::from(c)) * u16::from(a) + 127) / 255) as u8))
            });
            JpegEncoder::new_with_quality(out, 92).encode_image(&rgb)?;
        }
        _ => return Err("Choose a .kpaint, .png, .jpeg, .jpg or .webp extension.".into()),
    }
    Ok(())
}

pub fn write_settings(path: &Path, data: &[u8]) -> Result<(), String> {
    fs::create_dir_all(folder(path))
        .map_err(|e| format!("Could not create settings folder. {e}"))?;
    stage(path, WriteMode::InPlace, |writer| {
        Ok(writer.write_all(data)?)
    })
    .map(|_| ())
}

fn folder(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Name shown in a conflict prompt. A racing writer cannot claim the
/// same name at publication time because Kanso Files retries atomically.
pub fn numbered(path: &Path) -> Result<PathBuf, String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Choose a valid filename.")?;
    let (base, start) = stem
        .rsplit_once(' ')
        .and_then(|(base, n)| {
            if base.trim().is_empty()
                || n.starts_with('0')
                || n.len() > 3
                || !n.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            Some((base, n.parse::<u32>().ok()?))
        })
        .unwrap_or((stem, 1));
    for n in start + 1..=start + 10000 {
        let mut name = std::ffi::OsString::from(format!("{base} {n}"));
        if let Some(ext) = path.extension() {
            name.push(".");
            name.push(ext)
        }
        let candidate = path.with_file_name(name);
        match candidate.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
    }
    Err("No available numbered name.".into())
}

fn stage(
    path: &Path,
    mode: WriteMode,
    encode: impl FnOnce(&mut BufWriter<&File>) -> FileResult<()>,
) -> Result<PathBuf, String> {
    publish(path, mode, encode, kanso_files::move_to_trash)
        .map_err(|e| format!("Could not save “{}”. {e}", path.display()))
}

fn publish(
    path: &Path,
    mode: WriteMode,
    encode: impl FnOnce(&mut BufWriter<&File>) -> FileResult<()>,
    trash: impl FnOnce(&Path) -> Result<(), String>,
) -> FileResult<PathBuf> {
    let original = if mode == WriteMode::New {
        None
    } else {
        destination_metadata(path)?
    };
    let temp = NamedTempFile::new_in(folder(path))?;
    let mut writer = BufWriter::new(temp.as_file());
    encode(&mut writer)?;
    writer.flush()?;
    drop(writer);
    temp.as_file().sync_all()?;

    // A second editor may have saved while we encoded a large image. Verify
    // again before publishing or sending a confirmed replacement to Trash.
    if mode != WriteMode::New {
        if let (WriteMode::InPlace, Some(meta)) = (mode, &original) {
            temp.as_file().set_permissions(meta.permissions())?;
        }
        let current = destination_metadata(path)?;
        if current.as_ref().map(Stamp::from) != original.as_ref().map(Stamp::from) {
            return Err("The destination changed during saving. Retry or use Save As.".into());
        }
        if mode == WriteMode::Replace && original.is_some() {
            trash(path)?;
        }
    }
    if mode == WriteMode::InPlace {
        if original.is_some() {
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        Ok(path.to_owned())
    } else {
        Ok(kanso_files::move_to_new_name(temp.path(), path)?)
    }
}

/// Save a user-exported palette through the same conflict path as an image.
pub(crate) fn write_palette(path: &Path, data: &[u8], mode: WriteMode) -> Result<PathBuf, String> {
    if mode == WriteMode::InPlace {
        return Err("Choose a new name or confirm replacement.".into());
    }
    stage(path, mode, |writer| Ok(writer.write_all(data)?))
}

#[cfg(test)]
mod tests;

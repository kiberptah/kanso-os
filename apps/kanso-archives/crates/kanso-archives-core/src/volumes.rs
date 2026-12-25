//! Read numbered parts as one seekable file. Keep just the current file open.
//! A conventional split ZIP has a final .zip and disk-relative offsets, so
//! libarchive reads it sequentially instead of seeking to those offsets.
use super::*;
use std::io::{Seek, SeekFrom};

const MAX_PARTS: usize = 10000;

fn numbered(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    (3..=5).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_digit())
        && matches!(extension(&path.with_extension("")), Some("7z" | "zip"))
}
pub fn first(path: &Path) -> PathBuf {
    if numbered(path) {
        return path.with_extension("001");
    }
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        if ext.len() >= 3
            && matches!(ext.as_bytes()[0], b'z' | b'Z')
            && ext.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        {
            return path.with_extension(if ext.starts_with('Z') { "ZIP" } else { "zip" });
        }
    }
    rar::first(path).unwrap_or_else(|| path.to_owned())
}
pub fn logical(path: &Path) -> PathBuf {
    if numbered(path) {
        path.with_extension("")
    } else {
        path.to_owned()
    }
}
pub fn is_split(path: &Path) -> bool {
    numbered(path)
        || (extension(path) == Some("zip")
            && ["z01", "Z01"]
                .iter()
                .any(|s| path.with_extension(s).symlink_metadata().is_ok()))
}

pub struct Volumes {
    parts: Vec<(u64, PathBuf)>,
    length: u64,
    position: u64,
    current: Option<(usize, File)>,
}
impl Volumes {
    pub fn open(path: &Path) -> Result<Self> {
        let numeric = numbered(path);
        let upper = path.with_extension("Z01").symlink_metadata().is_ok();
        let mut parts = vec![];
        let mut length = 0u64;
        for i in 1..=MAX_PARTS + 1 {
            let part = if numeric {
                path.with_extension(format!("{i:03}"))
            } else {
                path.with_extension(format!("{}{i:02}", if upper { 'Z' } else { 'z' }))
            };
            let (part, last) = match part.symlink_metadata() {
                Ok(_) => (part, false),
                Err(e) if e.kind() == io::ErrorKind::NotFound && numeric => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (path.to_owned(), true),
                Err(e) => return Err(e.into()),
            };
            ensure!(i <= MAX_PARTS, "Too many archive parts");
            let meta = part.symlink_metadata()?;
            ensure!(
                meta.is_file() && meta.len() > 0,
                "Missing or invalid volume {}",
                part.display()
            );
            parts.push((length, part));
            length = length
                .checked_add(meta.len())
                .context("Archive too large")?;
            if last {
                break;
            }
        }
        ensure!(!parts.is_empty(), "Missing first volume {}", path.display());
        Ok(Self {
            parts,
            length,
            position: 0,
            current: None,
        })
    }
    pub fn zip_count(&mut self, numbered: bool) -> Result<Option<usize>> {
        let len = self.length.min(65535 + 22) as usize;
        self.seek(SeekFrom::End(-(len as i64)))?;
        let mut tail = vec![0; len];
        self.read_exact(&mut tail)?;
        self.rewind()?;
        let end = tail
            .windows(22)
            .enumerate()
            .rev()
            .find(|(i, b)| {
                b.starts_with(b"PK\x05\x06")
                    && *i + 22 + u16::from_le_bytes([b[20], b[21]]) as usize == len
            })
            .context("Missing final ZIP volume or damaged directory")?
            .1;
        let disks = usize::from(u16::from_le_bytes([end[4], end[5]])) + 1;
        ensure!(
            disks == if numbered { 1 } else { self.parts.len() },
            "Incomplete ZIP volume set"
        );
        let entries = u16::from_le_bytes([end[10], end[11]]);
        Ok((entries != u16::MAX).then_some(entries as usize))
    }
}
impl Seek for Volumes {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}
impl Read for Volumes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.length || buf.is_empty() {
            return Ok(0);
        }
        let index = self
            .parts
            .partition_point(|(base, _)| *base <= self.position)
            - 1;
        let (base, path) = &self.parts[index];
        if self.current.as_ref().is_none_or(|(n, _)| *n != index) {
            self.current = Some((index, input_file(path).map_err(io::Error::other)?));
        }
        let end = self.parts.get(index + 1).map_or(self.length, |part| part.0);
        let count = buf.len().min((end - self.position) as usize);
        let n = self
            .current
            .as_ref()
            .unwrap()
            .1
            .read_at(&mut buf[..count], self.position - base)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.position += n as u64;
        Ok(n)
    }
}

/// Seekable output lets 7z backpatch its header without a second full copy.
pub struct Writer {
    folder: PathBuf,
    name: String,
    bytes: u64,
    position: u64,
    length: u64,
    current: Option<(u64, File)>,
    count: u64,
}
impl Writer {
    pub fn new(stage: &Path, dest: &Path, bytes: u64) -> Result<Self> {
        ensure!(bytes > 0, "Choose a positive part size");
        let name = dest
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid filename")?
            .to_owned();
        let folder = stage.join("parts");
        fs::create_dir(&folder)?;
        Ok(Self {
            folder,
            name,
            bytes,
            position: 0,
            length: 0,
            current: None,
            count: 0,
        })
    }
    pub fn publish(mut self, dest: &Path, job: &Job) -> Result<PathBuf> {
        self.flush()?;
        job.check()?;
        ensure!(self.count > 0, "No parts written");
        let result = kanso_files::move_to_new_name(
            &self.folder,
            &dest.with_file_name(format!("{}.parts", self.name)),
        )?;
        Ok(result.join(format!("{}.001", self.name)))
    }
}
impl Seek for Writer {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}
impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let index = self.position / self.bytes;
        if index >= MAX_PARTS as u64 {
            return Err(io::Error::other("Select a larger volume size"));
        }
        if self.current.as_ref().is_none_or(|(i, _)| *i != index) {
            self.flush()?;
            let part = |i| self.folder.join(format!("{}.{:03}", self.name, i + 1));
            while self.count < index {
                let f = File::create_new(part(self.count))?;
                f.set_len(self.bytes)?;
                f.sync_all()?;
                self.count += 1;
            }
            let file = if self.count == index {
                self.count += 1;
                File::create_new(part(index))?
            } else {
                OpenOptions::new().write(true).open(part(index))?
            };
            self.current = Some((index, file));
        }
        let offset = self.position % self.bytes;
        let len = buf.len().min((self.bytes - offset) as usize);
        let n = self
            .current
            .as_ref()
            .unwrap()
            .1
            .write_at(&buf[..len], offset)?;
        self.position += n as u64;
        self.length = self.length.max(self.position);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some((_, file)) = &self.current {
            file.sync_all()?
        }
        Ok(())
    }
}
pub fn packed_size(path: &Path) -> Result<u64> {
    if is_split(path) {
        return Ok(Volumes::open(path)?.length);
    }
    Ok(input_file(path)?.metadata()?.len())
}

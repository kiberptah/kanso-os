//! Local volumes only. Read kernel mount information without mounting anything.
use std::{
    collections::HashSet,
    ffi::OsString,
    io,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone)]
pub struct Volume {
    pub path: PathBuf,
    pub used: u64,
    pub available: u64,
    pub capacity: u64,
}
impl Volume {
    pub fn name(&self) -> String {
        if self.path == Path::new("/") {
            "System drive".into()
        } else {
            self.path.display().to_string()
        }
    }
}

pub fn usage(path: &Path) -> io::Result<Volume> {
    let s = rustix::fs::statvfs(path)?;
    Ok(Volume {
        path: path.into(),
        used: s.f_blocks.saturating_sub(s.f_bfree) * s.f_frsize,
        available: s.f_bavail * s.f_frsize,
        capacity: s.f_blocks * s.f_frsize,
    })
}
pub struct Mount {
    pub path: PathBuf,
    pub device: String,
    pub disk: bool,
    pub btrfs: bool,
}
fn parse(bytes: &[u8]) -> Vec<Mount> {
    bytes
        .split(|b| *b == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|b| *b == b' ');
            let device = String::from_utf8_lossy(fields.nth(2)?).into_owned();
            let mut raw = fields.nth(1)?;
            let mut path = Vec::new();
            while let Some((&c, tail)) = raw.split_first() {
                if c == b'\\'
                    && tail.len() >= 3
                    && tail[..3].iter().all(|b| matches!(b, b'0'..=b'7'))
                {
                    path.push(u8::from_str_radix(std::str::from_utf8(&tail[..3]).ok()?, 8).ok()?);
                    raw = &tail[3..];
                } else {
                    path.push(c);
                    raw = tail;
                }
            }
            fields.find(|v| *v == b"-")?;
            let fs = fields.next()?;
            let source = fields.next()?;
            let disk = source.starts_with(b"/dev/")
                && !source.starts_with(b"/dev/loop")
                && !source.starts_with(b"/dev/ram");
            Some(Mount {
                path: OsString::from_vec(path).into(),
                device,
                disk,
                btrfs: fs == b"btrfs",
            })
        })
        .collect()
}
pub fn mounts() -> io::Result<Vec<Mount>> {
    Ok(parse(&std::fs::read("/proc/self/mountinfo")?))
}
fn roots(mut mounts: Vec<Mount>) -> Vec<PathBuf> {
    mounts.sort_by_key(|m| m.path.components().count());
    let mut seen = HashSet::new();
    mounts
        .into_iter()
        .filter(|m| (m.path == Path::new("/") || m.disk) && seen.insert(m.device.clone()))
        .map(|m| m.path)
        .collect()
}
pub fn volumes() -> io::Result<Vec<Volume>> {
    Ok(roots(mounts()?)
        .iter()
        .filter_map(|p| usage(p).ok())
        .collect())
}
#[test]
fn one_row_per_disk() {
    let v = parse(
        br"1 0 0:3 /@ / rw - btrfs /dev/sdb rw
2 1 0:3 /@home /home rw - btrfs /dev/sdb rw
3 1 8:2 / /mnt/My\040Disk rw - ext4 /dev/sda rw
4 1 0:1 / /proc rw - proc proc rw",
    );
    assert_eq!(
        roots(v),
        [PathBuf::from("/"), PathBuf::from("/mnt/My Disk")]
    );
    let v = usage(Path::new("/")).unwrap();
    assert!(v.used <= v.capacity && v.available <= v.capacity);
}

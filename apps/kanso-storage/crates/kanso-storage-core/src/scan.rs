use super::Index;
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags},
};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

// Device, inode and change time distinguish replacements between scan and action.
pub(super) type FileId = [u64; 3];
fn identity(st: &fs::Stat) -> FileId {
    [
        st.st_dev,
        st.st_ino,
        (st.st_ctime as u64)
            .wrapping_mul(1_000_000_000)
            .wrapping_add(st.st_ctime_nsec),
    ]
}

#[derive(Clone, Copy)]
pub enum Removal {
    Trash,
    Permanent,
}

impl Index {
    pub fn remove_file(&self, id: usize, action: Removal) -> Result<(), String> {
        let expected = self
            .nodes
            .get(id)
            .and_then(|n| n.identity)
            .ok_or("Select a file")?;
        let path = self.path(id);
        let st = fs::statat(fs::CWD, &path, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|e| format!("Cannot check file: {e}"))?;
        if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile || identity(&st) != expected
        {
            return Err("File changed since the scan. Rescan and try again.".into());
        }
        match action {
            Removal::Trash => kanso_files::move_to_trash(&path),
            Removal::Permanent => {
                std::fs::remove_file(path).map_err(|e| format!("Cannot delete file: {e}"))
            }
        }
    }
}

type Emit<'a> = dyn FnMut(usize, &OsStr, u64, Option<FileId>) -> io::Result<()> + 'a;
struct Walker<'a> {
    emit: &'a mut Emit<'a>,
    next: usize,
    skipped: u64,
    allowed: HashSet<PathBuf>,
    links: HashSet<(u64, u64)>,
}
fn flags() -> OFlags {
    OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW
}
impl Walker<'_> {
    fn visit(
        &mut self,
        fd: OwnedFd,
        path: &mut PathBuf,
        parent: usize,
        depth: usize,
    ) -> io::Result<()> {
        let mut dir = Dir::read_from(&fd)?;
        // Announce sibling folders before a large first subtree delays them.
        // Only defer a bounded number of descriptors at the scan root.
        let mut pending = Vec::new();
        while let Some(item) = dir.read() {
            let Ok(item) = item else {
                self.skipped += 1;
                break;
            };
            let name = item.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            let label = OsStr::from_bytes(name.to_bytes());
            let Ok(st) = fs::statat(&fd, name, AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT)
            else {
                self.skipped += 1;
                continue;
            };
            match FileType::from_raw_mode(st.st_mode) {
                FileType::RegularFile => {
                    if st.st_nlink > 1 && !self.links.insert((st.st_dev, st.st_ino)) {
                        continue;
                    }
                    (self.emit)(
                        parent,
                        label,
                        st.st_blocks.max(0) as u64 * 512,
                        Some(identity(&st)),
                    )?;
                    self.next += 1;
                }
                FileType::Directory => {
                    if depth >= 192 {
                        self.skipped += 1;
                        continue;
                    }
                    path.push(label);
                    let resolve = if self.allowed.contains(path) {
                        ResolveFlags::NO_SYMLINKS
                    } else {
                        ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS
                    };
                    match fs::openat2(&fd, name, flags(), Mode::empty(), resolve) {
                        Ok(child) => {
                            let id = self.next;
                            (self.emit)(parent, label, 0, None)?;
                            self.next += 1;
                            if depth == 0 && pending.len() < 64 {
                                pending.push((child, label.to_owned(), id));
                            } else {
                                self.visit(child, path, id, depth + 1)?;
                            }
                        }
                        Err(rustix::io::Errno::XDEV) => (),
                        Err(_) => self.skipped += 1,
                    }
                    path.pop();
                }
                _ => (),
            }
        }
        for (child, name, id) in pending {
            path.push(name);
            self.visit(child, path, id, depth + 1)?;
            path.pop();
        }
        Ok(())
    }
}

fn walk(path: &Path, emit: &mut Emit<'_>) -> io::Result<u64> {
    let mut root = path.canonicalize()?;
    let mounts = kanso_drives::mounts()?;
    let mut allowed = HashSet::new();
    if let Some(base) = mounts
        .iter()
        .filter(|m| root.starts_with(&m.path))
        .max_by_key(|m| m.path.components().count())
    {
        if base.btrfs {
            for m in &mounts {
                if m.device == base.device
                    && matches!(
                        m.path.to_str(),
                        Some("/home" | "/var/log" | "/var/cache/pacman/pkg")
                    )
                {
                    allowed.insert(m.path.clone());
                }
            }
        }
    }
    let fd = fs::openat2(
        fs::CWD,
        &root,
        flags(),
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    let mut walker = Walker {
        emit,
        next: 1,
        skipped: 0,
        allowed,
        links: HashSet::new(),
    };
    walker.visit(fd, &mut root, 0, 0)?;
    Ok(walker.skipped)
}
pub struct Progress<'a> {
    pub entries: usize,
    pub folder: Option<(usize, &'a OsStr)>,
}
impl Index {
    fn report(&self, progress: &mut impl FnMut(Progress<'_>) -> io::Result<()>) -> io::Result<()> {
        let entries = self.nodes.len();
        let node = &self.nodes[entries - 1];
        if node.kind.is_none() || entries.is_multiple_of(1024) {
            progress(Progress {
                entries,
                folder: node.kind.is_none().then_some((node.parent, &node.name)),
            })?;
        }
        Ok(())
    }
}
pub fn scan(
    path: &Path,
    mut progress: impl FnMut(Progress<'_>) -> io::Result<()>,
) -> io::Result<Index> {
    let mut index = Index::default();
    index.push(0, path.as_os_str().into(), 0, None);
    index.skipped = walk(path, &mut |p, n, b, f| {
        index.push(p, n.into(), b, f);
        index.report(&mut progress)?;
        Ok(())
    })?;
    Ok(index.finish())
}

// Fixed-width parent, allocated bytes, kind and optional file identity, followed by a length-prefixed
// raw filename. A zero length terminates the stream with the skipped count.
pub fn write_scan(path: &Path, mut out: impl Write) -> io::Result<()> {
    let skipped = walk(path, &mut |p, n, b, f| {
        out.write_all(&(n.len() as u16).to_le_bytes())?;
        out.write_all(&(p as u64).to_le_bytes())?;
        out.write_all(&b.to_le_bytes())?;
        out.write_all(&[f.is_some() as u8])?;
        if let Some(fields) = f {
            for value in fields {
                out.write_all(&value.to_le_bytes())?;
            }
        }
        out.write_all(n.as_bytes())
    })?;
    out.write_all(&[0, 0])?;
    out.write_all(&skipped.to_le_bytes())?;
    out.flush()
}
pub fn read_scan(
    path: &Path,
    mut input: impl Read,
    mut progress: impl FnMut(Progress<'_>) -> io::Result<()>,
) -> io::Result<Index> {
    let mut index = Index::default();
    index.push(0, path.as_os_str().into(), 0, None);
    loop {
        let mut len = [0; 2];
        input.read_exact(&mut len)?;
        let len = u16::from_le_bytes(len) as usize;
        let mut field = [0; 8];
        input.read_exact(&mut field)?;
        let parent = u64::from_le_bytes(field);
        if len == 0 {
            index.skipped = parent;
            return Ok(index.finish());
        }
        input.read_exact(&mut field)?;
        let mut flag = [0];
        input.read_exact(&mut flag)?;
        let file = if flag[0] == 1 {
            let mut fields = [0; 3];
            for value in &mut fields {
                let mut bytes = [0; 8];
                input.read_exact(&mut bytes)?;
                *value = u64::from_le_bytes(bytes);
            }
            Some(fields)
        } else {
            None
        };
        let mut name = vec![0; len];
        input.read_exact(&mut name)?;
        if parent >= index.nodes.len() as u64
            || name.contains(&b'/')
            || name.contains(&0)
            || matches!(name.as_slice(), b".." | b".")
        {
            return Err(io::Error::other("Invalid scanner output"));
        }
        index.push(
            parent as usize,
            OsString::from_vec(name),
            u64::from_le_bytes(field),
            file,
        );
        index.report(&mut progress)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, MetadataExt},
    };
    #[test]
    fn reject_non_files_and_stale_results() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("original");
        fs::write(&path, "old").unwrap();
        let index = scan(temp.path(), |_| Ok(())).unwrap();
        fs::rename(&path, temp.path().join("saved")).unwrap();
        fs::write(&path, "new").unwrap();
        for id in [0, 1, index.types, usize::MAX] {
            assert!(index.remove_file(id, Removal::Permanent).is_err());
        }
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_file(&path).unwrap();
        symlink("saved", &path).unwrap();
        assert!(index.remove_file(1, Removal::Trash).is_err());
        assert!(path.is_symlink());
    }

    #[test]
    fn scan_and_stream_agree() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        fs::create_dir(path.join("inner")).unwrap();
        let file = path.join("inner/test.png");
        fs::write(&file, vec![1; 16384]).unwrap();
        fs::hard_link(&file, path.join("alias.png")).unwrap();
        fs::File::create(path.join("sparse"))
            .unwrap()
            .set_len(1 << 30)
            .unwrap();
        symlink(path, path.join("cycle")).unwrap();
        let mut buf = Vec::new();
        write_scan(path, &mut buf).unwrap();
        assert!(read_scan(path, &buf[..buf.len() - 1], |_| Ok(())).is_err());
        for idx in [
            scan(path, |_| Ok(())).unwrap(),
            read_scan(path, &buf[..], |_| Ok(())).unwrap(),
        ] {
            assert_eq!(idx.files, 2);
            assert_eq!(idx.nodes[0].bytes, file.metadata().unwrap().blocks() * 512);
            assert_eq!(idx.nodes[idx.types].bytes, idx.nodes[0].bytes);
            for root in [0, idx.types] {
                for (id, _) in idx.layout(root, 500., 500.) {
                    assert!(idx.path(id).is_file());
                }
            }
        }
    }
    #[test]
    fn large_folder_and_cancel() {
        let temp = tempfile::tempdir().unwrap();
        for i in 0..1100 {
            fs::write(temp.path().join(i.to_string()), [1]).unwrap();
        }
        assert!(scan(temp.path(), |_| Err(io::Error::other("stop"))).is_err());
        let idx = scan(temp.path(), |_| Ok(())).unwrap();
        assert_eq!(idx.files, 1100);
        for (i, n) in idx.nodes.iter().enumerate() {
            assert!(n.children.len() <= 512);
            if n.kind.is_some() {
                assert!(idx.path(i).is_file());
            }
        }
    }
}

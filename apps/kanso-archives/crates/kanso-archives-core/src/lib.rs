//! Archive operations shared by the desktop and display-free CLI.
pub mod listing;
mod native;
mod rar;
mod volumes;
use anyhow::{bail, ensure, Context, Result};
use sevenz_rust2::{
    encoder_options::{AesEncoderOptions, Lzma2Options},
    ArchiveEntry, ArchiveReader, ArchiveWriter, Password,
};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub use volumes::first as first_volume;

pub const FORMATS: &[&str] = &[
    "zip", "7z", "tar", "tar.gz", "tar.xz", "tar.zst", "tar.bz2", "gz", "xz", "zst", "bz2",
];
const MAX_ENTRIES: usize = 200_000;
const MAX_NAMES: usize = 32 << 20;

#[derive(Clone, Debug)]
pub struct Item {
    block: Option<usize>,
    pub path: PathBuf,
    pub dir: bool,
    pub blocked: bool,
    pub size: Option<u64>,
    pub packed: Option<u64>,
    pub modified: i64,
    pub encrypted: bool,
    pub executable: bool,
}
#[derive(Clone)]
pub struct Options {
    pub volume_size: Option<u64>,
    pub replace: Option<Replacement>,
    pub password: String,
    pub level: u32,
    pub selected: Vec<PathBuf>,
    pub flatten: bool,
    pub separate: bool,
    pub named_folder: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            volume_size: None,
            replace: None,
            password: String::new(),
            level: 5,
            selected: vec![],
            flatten: false,
            separate: true,
            named_folder: false,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    SaveAsNew,
    Skip,
    Replace,
}
type Resolve = Box<dyn Fn(&Path, bool) -> Result<(Conflict, bool)> + Send>;
type Progress = Box<dyn Fn(&str, u64, u64) + Send>;
pub struct Job {
    pub limit: u64,
    pub cancel: Arc<AtomicBool>,
    pub progress: Progress,
    pub paused: Arc<AtomicBool>,
    pub resolve: Option<Resolve>,
    apply_all: Option<Conflict>,
    pub skipped: usize,
    done: u64,
    total: u64,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            limit: u64::MAX,
            cancel: Default::default(),
            paused: Default::default(),
            resolve: None,
            apply_all: None,
            skipped: 0,
            progress: Box::new(|_, _, _| {}),
            done: 0,
            total: 0,
        }
    }
}
impl Job {
    pub fn check(&self) -> Result<()> {
        while self.paused.load(Ordering::Relaxed) && !self.cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(40));
        }
        ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled");
        Ok(())
    }
    fn tick(&mut self, name: &str, n: u64) -> Result<()> {
        self.check()?;
        self.done = self.done.checked_add(n).context("Size overflow")?;
        (self.progress)(name, self.done, self.total);
        Ok(())
    }
}
fn extension(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_lowercase();
    FORMATS
        .iter()
        .copied()
        .find(|f| name.ends_with(&format!(".{f}")))
}
pub fn unique_archives(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    paths
        .iter()
        .map(|path| first_volume(path))
        .filter(|path| seen.insert(path.clone()))
        .collect()
}
pub fn stem(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let base = extension(path)
        .map(|f| &name[..name.len() - f.len() - 1])
        .unwrap_or_else(|| path.file_stem().and_then(|n| n.to_str()).unwrap_or(""));
    let base = if rar::first(path).is_some() {
        base.rsplit_once('.')
            .filter(|(_, suffix)| {
                suffix
                    .to_ascii_lowercase()
                    .strip_prefix("part")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .map_or(base, |(name, _)| name)
    } else {
        base
    };
    if matches!(base, "" | "." | "..") {
        "Archive".into()
    } else {
        base.into()
    }
}

fn relative(path: &Path) -> Result<PathBuf> {
    let s = path
        .to_str()
        .context("Only UTF-8 filenames are supported")?;
    ensure!(
        s.len() < 4096
            && !s.contains(['\\', '\0'])
            && !s.as_bytes().get(1).is_some_and(|c| *c == b':'),
        "Unsafe path {s:?}"
    );
    let mut clean = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => bail!("Unsafe path {s:?}"),
        }
    }
    ensure!(clean.components().count() <= 128, "Excessive folder depth");
    Ok(clean)
}
fn input_file(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("Cannot open {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "Expected an ordinary file");
    Ok(file)
}
fn visit(
    path: &Path,
    pw: &str,
    list: bool,
    required: Option<&HashSet<PathBuf>>,
    mut action: impl FnMut(Item, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let file = input_file(path)?;
    let mut signature = [0; 6];
    file.read_at(&mut signature, 0)?;
    let mut count = 0;
    let mut names = 0;

    let consume = |mut item: Item, data: &mut dyn Read| -> Result<()> {
        count += 1;
        names += item.path.as_os_str().len();
        ensure!(
            count <= MAX_ENTRIES && names <= MAX_NAMES,
            "Archive contains too many entries or long names"
        );
        item.path = relative(&item.path)?;
        if item.path.as_os_str().is_empty() {
            ensure!(item.dir, "Missing filename");
            return Ok(());
        }
        action(item, data)
    };
    if volumes::is_split(path) {
        let mut parts = volumes::Volumes::open(path)?;
        if extension(&volumes::logical(path)) == Some("zip") {
            let expected = parts.zip_count(extension(path) != Some("zip"))?;
            native::visit_split(parts, pw, consume)?;
            ensure!(
                expected.is_none_or(|n| n == count),
                "Incomplete split ZIP archive"
            );
            return Ok(());
        }
        return seven(parts, pw, list, required, consume);
    }
    if signature != *b"7z\xbc\xaf'\x1c" {
        return native::visit(file, path, pw, consume);
    }
    seven(file, pw, list, required, consume)
}
fn seven(
    file: impl Read + io::Seek,
    pw: &str,
    list: bool,
    required: Option<&HashSet<PathBuf>>,
    mut consume: impl FnMut(Item, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let mut reader = ArchiveReader::new_with_memory_limit(file, Password::from(pw), 256 * 1024)?;
    reader.set_thread_count(1);
    let convert = |e: &ArchiveEntry, encrypted, block| Item {
        block,
        path: e.name.as_str().into(),
        dir: e.is_directory,
        blocked: e.is_anti_item || e.windows_attributes & 0x400 != 0,
        modified: if e.has_last_modified_date {
            SystemTime::from(e.last_modified_date)
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64
        } else {
            0
        },
        size: Some(e.size),
        packed: (e.compressed_size > 0).then_some(e.compressed_size),
        encrypted,
        executable: e.windows_attributes & (0o100 << 16) != 0,
    };
    if list {
        for (i, e) in reader.archive().files.iter().enumerate() {
            consume(
                convert(
                    e,
                    reader.archive().is_file_encrypted(i),
                    reader.archive().stream_map.file_block_index[i],
                ),
                &mut io::empty(),
            )?;
        }
    } else {
        use sevenz_rust2::EntryDecision;
        reader.for_each_entries_with_decision(|e, r| {
            if let Some(names) = required {
                let path = relative(Path::new(&e.name))
                    .map_err(|e| sevenz_rust2::Error::Other(format!("{e:#}").into()))?;
                if !names.contains(&path) {
                    return Ok(EntryDecision::SkipBlock);
                }
            }
            consume(convert(e, false, None), r)
                .map_err(|e| sevenz_rust2::Error::Other(format!("{e:#}").into()))?;
            Ok(EntryDecision::Continue)
        })?;
    }
    Ok(())
}

pub fn contents(path: &Path, pw: &str, job: &Job) -> Result<Vec<Item>> {
    Ok(inspect(path, pw, job)?.0)
}
/// None means that headers or file data require a password.
pub fn probe(path: &Path, job: &Job) -> Result<Option<(Vec<Item>, u64)>> {
    match inspect(path, "", job) {
        Ok((items, _)) if items.iter().any(|i| i.encrypted) => Ok(None),
        Ok(listing) => Ok(Some(listing)),
        Err(err)
            if matches!(
                err.downcast_ref::<sevenz_rust2::Error>(),
                Some(sevenz_rust2::Error::PasswordRequired)
            ) || matches!(
                err.downcast_ref::<unrar_rs::RarError>(),
                Some(unrar_rs::RarError::EncryptedArchive | unrar_rs::RarError::InvalidPassword)
            ) =>
        {
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Visible filenames alone do not prove that encrypted data can be read.
/// Verify one small member through the normal bounded decoder, without output.
pub fn unlock(path: &Path, pw: &str, job: &mut Job) -> Result<(Vec<Item>, u64)> {
    ensure!(!pw.is_empty(), "Enter the archive password.");
    let listing = inspect(path, pw, job)?;
    if let Some(item) = listing
        .0
        .iter()
        .filter(|i| i.encrypted && !i.dir)
        .min_by_key(|i| (i.size == Some(0), i.size.unwrap_or(u64::MAX)))
    {
        unpack(
            path,
            None,
            &Options {
                password: pw.into(),
                selected: vec![item.path.clone()],
                ..Default::default()
            },
            job,
        )?;
    }
    Ok(listing)
}

pub fn inspect(path: &Path, pw: &str, job: &Job) -> Result<(Vec<Item>, u64)> {
    let first = first_volume(path);
    let path = first.as_path();
    if rar::first(path).is_some() {
        let (_, items, packed) = rar::open(path, pw, job)?;
        return Ok((items, packed));
    }
    let mut items = vec![];
    visit(path, pw, true, None, |item, _| {
        job.check()?;
        items.push(item);
        Ok(())
    })?;
    // libarchive exposes decompressed sizes. Consult the ZIP directory for
    // per-file packed sizes, matching by name because header order may differ.
    if extension(path) == Some("zip") && !volumes::is_split(path) {
        let mut archive =
            zip::ZipArchive::new(input_file(path)?).context("Invalid ZIP directory")?;
        let mut sizes = std::collections::HashMap::new();
        for index in 0..archive.len() {
            job.check()?;
            let entry = archive.by_index_raw(index)?;
            sizes.insert(entry.name()?.into_owned(), entry.compressed_size());
        }
        for item in &mut items {
            item.packed = sizes.get(item.path.to_str().unwrap()).copied();
        }
    }
    Ok((items, volumes::packed_size(path)?))
}
// Include implicit parent directories. A solid block must be decoded through
// its last selected file, while independent blocks can be skipped entirely.
fn selection(
    items: &[Item],
    options: &Options,
    solid: bool,
) -> Result<(HashSet<PathBuf>, HashSet<PathBuf>)> {
    if options.selected.is_empty() {
        return Ok(Default::default());
    }
    let mut pending = HashSet::new();
    for member in &options.selected {
        let name = relative(member)?;
        ensure!(!name.as_os_str().is_empty(), "Missing selection");
        pending.insert(name);
    }
    let requested = pending.clone();
    let mut wanted = HashSet::new();
    let mut required = HashSet::new();
    let mut blocks = HashSet::new();
    for item in items.iter().rev() {
        let mut include = false;
        for ancestor in item.path.ancestors() {
            if requested.contains(ancestor) {
                pending.remove(ancestor);
                include = true;
            }
        }
        if include {
            wanted.insert(item.path.clone());
            if let Some(block) = item.block {
                blocks.insert(block);
            }
        }
        if include || solid || item.block.is_some_and(|b| blocks.contains(&b)) {
            required.insert(item.path.clone());
        }
    }
    if let Some(missing) = pending.iter().next() {
        bail!("Member no longer exists: {}", missing.display());
    }
    Ok((wanted, required))
}
// Only write inside a private, empty staging tree. Never create a link or
// reuse an existing file. Even an unselected solid 7z stream must be drained.
struct Output<'a> {
    item: &'a Item,
    job: &'a mut Job,
    file: Option<File>,
    written: u64,
}
impl<'a> Output<'a> {
    fn start(
        item: &'a Item,
        root: Option<&Path>,
        options: &Options,
        job: &'a mut Job,
    ) -> Result<Self> {
        let name = item.path.display();
        job.tick(&item.path.to_string_lossy(), 0)?;
        let mut file = None;
        if let Some(root) = root {
            ensure!(
                !item.blocked,
                "Cannot extract links or special files ({name})"
            );
            let dest = if options.flatten {
                root.join(item.path.file_name().context("Missing name")?)
            } else {
                root.join(&item.path)
            };
            if item.dir {
                if !options.flatten {
                    fs::create_dir_all(dest)?;
                }
            } else {
                fs::create_dir_all(dest.parent().unwrap())?;
                file =
                    Some(File::create_new(&dest).with_context(|| {
                        format!("Cannot create {name}. Check for duplicate names")
                    })?);
            }
        }
        Ok(Self {
            item,
            job,
            file,
            written: 0,
        })
    }
    fn finish(self) -> Result<()> {
        let item = self.item;
        ensure!(
            item.dir || item.blocked || item.size.is_none_or(|n| n == self.written),
            "Incomplete file {}",
            item.path.display()
        );
        if let Some(f) = self.file {
            if item.executable {
                f.set_permissions(Permissions::from_mode(0o700))?;
            }
            if item.modified > 0 {
                if let Some(t) = UNIX_EPOCH.checked_add(Duration::from_secs(item.modified as u64)) {
                    f.set_modified(t)?;
                }
            }
        }
        Ok(())
    }
}
impl Write for Output<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len() as u64;
        if n > self.job.limit.saturating_sub(self.job.done) {
            return Err(io::Error::other(
                "Extraction limit reached. Increase the decode limit to continue.",
            ));
        }
        self.job
            .tick(&self.item.path.to_string_lossy(), n)
            .map_err(io::Error::other)?;
        if let Some(file) = &mut self.file {
            file.write_all(data)?;
        }
        self.written += n;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
pub struct InsufficientSpace {
    pub needed: u64,
    pub available: u64,
}

impl std::fmt::Display for InsufficientSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Not enough space. Need {} bytes, {} available.",
            self.needed, self.available
        )
    }
}
impl std::error::Error for InsufficientSpace {}

/// Lower bound from declared output sizes. Unknown sizes contribute zero.
/// A selected folder includes its descendants, even for implicit directories.
pub fn predicted_size(items: &[Item], selected: &[PathBuf]) -> u64 {
    let selected: HashSet<&Path> = selected.iter().map(PathBuf::as_path).collect();
    items
        .iter()
        .filter(|item| !item.dir && !item.blocked)
        .filter(|item| selected.is_empty() || item.path.ancestors().any(|p| selected.contains(p)))
        .filter_map(|item| item.size)
        .fold(0, u64::saturating_add)
}

pub fn check_space(root: &Path, needed: u64) -> Result<()> {
    let stats = rustix::fs::statvfs(root)?;
    let free = stats.f_bavail.saturating_mul(stats.f_frsize);
    ensure!(
        needed <= free,
        InsufficientSpace {
            needed,
            available: free
        }
    );
    Ok(())
}

fn unpack(path: &Path, root: Option<&Path>, options: &Options, job: &mut Job) -> Result<()> {
    let first = first_volume(path);
    let path = first.as_path();
    let (rar, items) = if rar::first(path).is_some() {
        let (archive, items, _) = rar::open(path, &options.password, job)?;
        (Some(archive), items)
    } else {
        (None, contents(path, &options.password, job)?)
    };
    let all = options.selected.is_empty();
    let (wanted, required) =
        selection(&items, options, rar.as_ref().is_some_and(|a| a.is_solid()))?;
    job.done = 0;
    job.total = items
        .iter()
        .filter(|i| all || required.contains(&i.path))
        .try_fold(0u64, |sum, i| sum.checked_add(i.size.unwrap_or(0)))
        .context("Archive size overflow")?;
    ensure!(
        job.total <= job.limit,
        "Archive needs {:.2} GB. Raise the decode limit (currently {:.2} GB).",
        job.total as f64 / 1e9,
        job.limit as f64 / 1e9
    );
    if let Some(root) = root {
        let needed: u64 = items
            .iter()
            .filter(|i| all || wanted.contains(&i.path))
            .filter_map(|i| i.size)
            .sum();
        check_space(root, needed)?;
    }
    if let Some(mut archive) = rar {
        for (index, item) in items.iter().enumerate() {
            job.check()?;
            if !all && !required.contains(&item.path) {
                continue;
            }
            let mut output = Output::start(
                item,
                root.filter(|_| all || wanted.contains(&item.path)),
                options,
                job,
            )?;
            if item.blocked {
                // Verify link data without materializing a link on disk.
                archive.read_link_target(index, 65536)?;
            } else if !item.dir {
                archive
                    .by_index(index)?
                    .copy_to(&mut output)
                    .with_context(|| format!("Cannot read {}", item.path.display()))?;
            }
            output.finish()?;
        }
        return Ok(());
    }
    let mut buf = vec![0; 65536];
    let mut remaining = wanted.clone();
    visit(
        path,
        &options.password,
        false,
        (!all).then_some(&required),
        |item, r| {
            job.check()?;
            if !all && !required.contains(&item.path) {
                return Ok(());
            }
            remaining.remove(&item.path);
            let mut output = Output::start(
                &item,
                root.filter(|_| all || wanted.contains(&item.path)),
                options,
                job,
            )?;
            if !item.dir {
                loop {
                    let n = r
                        .read(&mut buf)
                        .with_context(|| format!("Cannot read {}", item.path.display()))?;
                    if n == 0 {
                        break;
                    }
                    output.write_all(&buf[..n])?;
                }
            }
            output.finish()
        },
    )?;
    ensure!(remaining.is_empty(), "Archive changed during extraction");
    Ok(())
}
pub fn test(path: &Path, password: &str, job: &mut Job) -> Result<()> {
    unpack(
        path,
        None,
        &Options {
            password: password.into(),
            ..Default::default()
        },
        job,
    )
}
fn private_dir(parent: &Path) -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(".kanso-archives-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

/// Match Kanso Files' counters while keeping compound TAR extensions intact.
pub fn suggested_path(dest: &Path) -> Result<PathBuf> {
    let ext = extension(dest).context("Unknown archive format")?;
    numbered_path(dest, &stem(dest), &format!(".{ext}"))
}
pub fn suggested_extraction(dest: &Path) -> Result<PathBuf> {
    let stem = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Invalid filename")?;
    let ext = dest
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    numbered_path(dest, stem, &ext)
}
fn numbered_path(dest: &Path, name: &str, suffix: &str) -> Result<PathBuf> {
    let parent = dest.parent().context("Missing output folder")?;
    let (base, start) = name
        .rsplit_once(' ')
        .filter(|(base, n)| {
            !base.trim().is_empty()
                && !n.starts_with('0')
                && n.len() <= 3
                && n.bytes().all(|b| b.is_ascii_digit())
        })
        .and_then(|(base, n)| n.parse::<u32>().ok().map(|n| (base, n)))
        .unwrap_or((name, 1));
    for number in start + 1..=start + 10000 {
        let candidate = parent.join(format!("{base} {number}{suffix}"));
        if !candidate
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            continue;
        }
        return Ok(candidate);
    }
    bail!("No available numbered filename")
}
fn children(path: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(path)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}
pub fn extract(path: &Path, dest: &Path, options: &Options, job: &mut Job) -> Result<Vec<PathBuf>> {
    let base = volumes::logical(&first_volume(path));
    let stage = private_dir(dest)?;
    let tree = stage.path().join("contents");
    fs::create_dir(&tree)?;
    unpack(path, Some(&tree), options, job)?;
    let files = children(&tree)?;
    ensure!(!files.is_empty(), "Nothing to extract");
    job.check()?;
    let mut outputs = vec![];
    let name = stem(&base);
    let wrap = options.separate
        && (files.len() != 1
            || !files[0].is_dir()
            || (options.named_folder && files[0].file_name().unwrap() != name.as_str()));
    let placements = if wrap {
        vec![(tree, dest.join(name))]
    } else {
        files
            .into_iter()
            .map(|f| {
                let target = dest.join(f.file_name().unwrap());
                (f, target)
            })
            .collect()
    };
    for (source, target) in placements {
        let result = publish(&source, &target, path, job).with_context(|| {
            format!(
                "Could not publish {}. {} items already extracted",
                target.display(),
                outputs.len()
            )
        })?;
        outputs.extend(result);
    }
    Ok(outputs)
}

fn publish(source: &Path, target: &Path, archive: &Path, job: &mut Job) -> Result<Option<PathBuf>> {
    job.check()?;
    if let Some(resolve) = job
        .resolve
        .as_ref()
        .filter(|_| target.symlink_metadata().is_ok())
    {
        let identity = Replacement::capture(target).ok().filter(|id| {
            source.is_file()
                && archive
                    .metadata()
                    .is_ok_and(|m| (m.dev(), m.ino()) != (id.1, id.2))
        });
        let can_replace = identity.is_some();
        let decision = match job.apply_all {
            Some(c) => c,
            None => {
                let (choice, all) = resolve(target, can_replace)?;
                if all && choice != Conflict::Replace {
                    job.apply_all = Some(choice)
                }
                choice
            }
        };
        job.check()?;
        match decision {
            Conflict::Skip => {
                job.skipped += 1;
                return Ok(None);
            }
            Conflict::SaveAsNew => (),
            Conflict::Replace => {
                ensure!(
                    identity.context("Only regular files can be replaced")?
                        == Replacement::capture(target)?,
                    "The existing file changed. Try again."
                );
                kanso_files::move_to_trash(target).map_err(anyhow::Error::msg)?;
            }
        }
    }
    Ok(Some(kanso_files::move_to_new_name(source, target)?))
}

struct Source {
    path: PathBuf,
    name: String,
    dir: bool,
    size: u64,
    mode: u32,
    modified: i64,
}
struct Meter<'a> {
    file: File,
    source: &'a Source,
    job: &'a mut Job,
    read: u64,
}
impl Read for Meter<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.read += n as u64;
        if self.read > self.source.size
            || (n == 0 && !buf.is_empty() && self.read != self.source.size)
        {
            return Err(io::Error::other("Input size changed"));
        }
        self.job
            .tick(&self.source.name, n as u64)
            .map_err(io::Error::other)?;
        Ok(n)
    }
}
impl Source {
    fn open<'a>(&'a self, job: &'a mut Job) -> Result<Option<Meter<'a>>> {
        job.tick(&self.name, 0)?;
        if self.dir {
            return Ok(None);
        }
        Ok(Some(Meter {
            file: input_file(&self.path)?,
            source: self,
            job,
            read: 0,
        }))
    }
}
fn collect<'a>(
    paths: impl Iterator<Item = (&'a PathBuf, &'a Path)>,
    job: &mut Job,
) -> Result<Vec<Source>> {
    let mut sources = vec![];
    let mut seen = HashSet::new();
    let mut names = 0;
    job.done = 0;
    job.total = 0;
    for (path, prefix) in paths {
        let base = path
            .parent()
            .context("Select files or folders below the root")?;
        for entry in walkdir::WalkDir::new(path)
            .follow_root_links(false)
            .sort_by_file_name()
        {
            job.check()?;
            let e = entry?;
            let meta = e.metadata()?;
            let name = relative(&prefix.join(e.path().strip_prefix(base)?))?
                .into_os_string()
                .into_string()
                .unwrap();
            ensure!(
                !name.is_empty() && (meta.is_file() || meta.is_dir()),
                "Unsupported link or special file {name}"
            );
            ensure!(seen.insert(name.clone()), "Duplicate name {name}");
            let size = if meta.is_dir() { 0 } else { meta.len() };
            names += name.len();
            job.total = job.total.checked_add(size).context("Input size overflow")?;
            ensure!(
                sources.len() < MAX_ENTRIES && names <= MAX_NAMES,
                "Selection exceeds archive limits"
            );
            sources.push(Source {
                path: e.into_path(),
                name,
                dir: meta.is_dir(),
                size,
                modified: meta.mtime(),
                mode: meta.mode(),
            });
        }
    }
    ensure!(!sources.is_empty(), "Select at least one file or folder");
    Ok(sources)
}
pub fn estimate(paths: &[PathBuf], job: &mut Job) -> Result<(usize, u64)> {
    let files = collect(paths.iter().map(|p| (p, Path::new(""))), job)?;
    Ok((files.len(), job.total))
}

fn write_seven(
    file: impl Write + io::Seek,
    sources: &[Source],
    options: &Options,
    job: &mut Job,
) -> Result<()> {
    let mut writer = ArchiveWriter::new(file)?;
    let mut methods = vec![];
    if !options.password.is_empty() {
        methods.push(AesEncoderOptions::new(Password::from(options.password.as_str())).into());
        writer.set_encrypt_header(true);
    }
    methods.push(Lzma2Options::from_level(options.level).into());
    writer.set_content_methods(methods);
    for s in sources {
        let entry = ArchiveEntry::from_path(&s.path, s.name.clone());
        writer.push_archive_entry(entry, s.open(job)?)?;
    }
    writer.finish()?;
    Ok(())
}

#[derive(Clone, PartialEq)]
pub struct Replacement(PathBuf, u64, u64, i64, i64);
impl Replacement {
    pub fn capture(path: &Path) -> Result<Self> {
        let meta = path.symlink_metadata()?;
        ensure!(meta.is_file(), "Only ordinary files can be replaced");
        Ok(Self(
            path.to_owned(),
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
        ))
    }
}
pub fn create(paths: &[PathBuf], dest: &Path, options: &Options, job: &mut Job) -> Result<PathBuf> {
    create_from(paths.iter().map(|p| (p, Path::new(""))), dest, options, job)
}
fn create_from<'a>(
    paths: impl Iterator<Item = (&'a PathBuf, &'a Path)>,
    dest: &Path,
    options: &Options,
    job: &mut Job,
) -> Result<PathBuf> {
    let format = extension(dest).context("Choose a supported filename extension")?;
    ensure!(
        options.password.is_empty() || matches!(format, "zip" | "7z"),
        "Encryption requires ZIP or 7z"
    );
    ensure!(
        (1..=9).contains(&options.level),
        "Invalid compression level"
    );
    if options.volume_size.is_some() {
        ensure!(
            options.replace.is_none() && matches!(format, "zip" | "7z"),
            "Split output requires a new ZIP or 7z archive"
        );
    }
    let sources = collect(paths, job)?;
    if matches!(format, "gz" | "xz" | "bz2" | "zst") {
        ensure!(
            sources.len() == 1 && !sources[0].dir,
            "This format needs one file"
        );
    }
    let stage = private_dir(dest.parent().context("Missing parent folder")?)?;
    let path = stage.path().join(format!("archive.{format}"));
    if let Some(bytes) = options.volume_size {
        let mut writer = volumes::Writer::new(stage.path(), dest, bytes)?;
        if format == "7z" {
            write_seven(&mut writer, &sources, options, job)?;
        } else {
            native::write(&mut writer, &sources, format, options, job)?;
        }
        return writer.publish(dest, job);
    }
    let mut f = File::create_new(&path)?;
    if format == "7z" {
        write_seven(&f, &sources, options, job)?;
    } else {
        native::write(&mut f, &sources, format, options, job)?;
    }
    f.sync_all()?;
    job.check()?;
    if let Some(confirmed) = &options.replace {
        // A replacement must be readable before moving the original to Trash.
        test(&path, &options.password, job)?;
        job.check()?;
        for source in &sources {
            job.check()?;
            let m = source.path.symlink_metadata()?;
            ensure!(
                (m.dev(), m.ino()) != (confirmed.1, confirmed.2),
                "Cannot replace an input file"
            );
        }
        ensure!(
            *confirmed == Replacement::capture(dest)?,
            "The existing file changed. Try again."
        );
        kanso_files::move_to_trash(dest).map_err(anyhow::Error::msg)?;
    }
    let target = if dest.symlink_metadata().is_ok() {
        suggested_path(dest)?
    } else {
        dest.to_owned()
    };
    Ok(kanso_files::move_to_new_name(&path, &target)?)
}

/// Build a revision beside the original. Omissions only affect the new copy.
pub fn revise(
    path: &Path,
    add: &[PathBuf],
    omit: &[PathBuf],
    password: &str,
    job: &mut Job,
) -> Result<PathBuf> {
    edit(path, add, omit, password, None, job)
}
pub fn editable(path: &Path) -> bool {
    !volumes::is_split(path)
        && extension(path).is_some_and(|f| matches!(f, "zip" | "7z") || f.starts_with("tar"))
}
pub fn edit(
    path: &Path,
    add: &[PathBuf],
    omit: &[PathBuf],
    password: &str,
    replace: Option<Replacement>,
    job: &mut Job,
) -> Result<PathBuf> {
    change(
        path,
        &Change {
            add: add.to_vec(),
            omit: omit.to_vec(),
            ..Default::default()
        },
        password,
        replace,
        job,
    )
}
#[derive(Clone, Default)]
pub struct Change {
    pub folder: PathBuf,
    pub add: Vec<PathBuf>,
    pub omit: Vec<PathBuf>,
    pub rename: Option<PathBuf>,
    pub name: Option<String>,
}
pub fn change(
    path: &Path,
    change: &Change,
    password: &str,
    replace: Option<Replacement>,
    job: &mut Job,
) -> Result<PathBuf> {
    let Change {
        folder,
        add,
        omit,
        rename,
        name,
    } = change;
    ensure!(editable(path), "Read-only archive type");
    ensure!(
        !add.is_empty() || !omit.is_empty() || name.is_some(),
        "Choose at least one change"
    );
    let parent = path.parent().context("Missing parent folder")?;
    let stage = private_dir(parent)?;
    let options = Options {
        replace,
        password: password.into(),
        ..Default::default()
    };
    unpack(path, Some(stage.path()), &options, job)?;
    for p in omit {
        if omit.iter().any(|other| other != p && p.starts_with(other)) {
            continue;
        }
        let member = relative(p)?;
        ensure!(!member.as_os_str().is_empty(), "Missing member name");
        let tmp = stage.path().join(member);
        if tmp.is_dir() {
            fs::remove_dir_all(tmp)?;
        } else {
            fs::remove_file(tmp)?;
        }
    }
    let folder = relative(folder)?;
    let current = stage.path().join(&folder);
    ensure!(current.is_dir(), "Folder no longer exists");
    if let Some(name) = name {
        ensure!(
            !name.trim().is_empty() && !name.contains('/') && !matches!(name.as_str(), "." | ".."),
            "Enter a single file or folder name"
        );
        let target = current.join(relative(Path::new(name))?);
        ensure!(!target.try_exists()?, "That name is already in use");
        if let Some(source) = rename {
            let source = relative(source)?;
            ensure!(
                source.parent() == Some(folder.as_path()),
                "Select a file or folder in this folder"
            );
            fs::rename(stage.path().join(source), target)?;
        } else {
            fs::create_dir(target)?
        }
    }
    let paths = children(stage.path())?;
    let target = if options.replace.is_some() {
        path.to_owned()
    } else {
        suggested_path(path)?
    };
    let inputs = paths
        .iter()
        .map(|p| (p, Path::new("")))
        .chain(add.iter().map(|p| (p, folder.as_path())));
    create_from(inputs, &target, &options, job)
}

/// Keep drag exports private until the file manager has copied the URIs.
/// Hand out the selected members themselves, without their ancestor folders.
pub struct Export {
    _directory: tempfile::TempDir,
    pub paths: Vec<PathBuf>,
}
pub fn export(
    path: &Path,
    selected: Vec<PathBuf>,
    password: String,
    job: &mut Job,
) -> Result<Export> {
    ensure!(!selected.is_empty(), "Select files to drag");
    let stage = private_dir(&std::env::temp_dir())?;
    let opts = Options {
        password,
        selected,
        ..Default::default()
    };
    unpack(path, Some(stage.path()), &opts, job)?;
    job.check()?;
    let mut paths = Vec::new();
    for member in &opts.selected {
        let name = relative(member)?;
        ensure!(!name.as_os_str().is_empty(), "Missing selection");
        let file = stage.path().join(name);
        ensure!(file.exists(), "Selected file no longer exists");
        if !opts
            .selected
            .iter()
            .any(|other| other != member && member.starts_with(other))
        {
            paths.push(file)
        }
    }
    Ok(Export {
        _directory: stage,
        paths,
    })
}

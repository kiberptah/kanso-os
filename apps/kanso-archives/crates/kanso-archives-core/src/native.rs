//! Streaming libarchive adapter. No disk writer, path lookup or external filters.
//! Handles and borrowed entry pointers stay on the worker that owns the file.
use super::*;
use std::{
    ffi::{c_char, c_void, CStr, CString},
    os::fd::AsRawFd,
    ptr,
};

type Handle = *mut c_void;
type Text = *const c_char;
#[link(name = "archive")]
extern "C" {
    fn archive_error_string(a: Handle) -> Text;
    fn archive_read_new() -> Handle;
    fn archive_read_support_format_tar(a: Handle) -> i32;
    fn archive_read_support_format_zip(a: Handle) -> i32;
    fn archive_read_support_format_iso9660(a: Handle) -> i32;
    fn archive_read_support_format_rar(a: Handle) -> i32;
    fn archive_read_support_format_rar5(a: Handle) -> i32;
    fn archive_read_support_format_raw(a: Handle) -> i32;
    fn archive_read_support_filter_gzip(a: Handle) -> i32;
    fn archive_read_support_filter_bzip2(a: Handle) -> i32;
    fn archive_read_support_filter_xz(a: Handle) -> i32;
    fn archive_read_support_filter_zstd(a: Handle) -> i32;
    fn archive_read_add_passphrase(a: Handle, password: Text) -> i32;
    fn archive_read_open(
        a: Handle,
        client: Handle,
        open: Option<unsafe extern "C" fn(Handle, Handle) -> i32>,
        read: unsafe extern "C" fn(Handle, Handle, *mut Handle) -> isize,
        close: Option<unsafe extern "C" fn(Handle, Handle) -> i32>,
    ) -> i32;
    fn archive_read_open_fd(a: Handle, fd: i32, block: usize) -> i32;
    fn archive_read_next_header(a: Handle, e: *mut Handle) -> i32;
    fn archive_read_data(a: Handle, data: *mut u8, n: usize) -> isize;
    fn archive_read_free(a: Handle) -> i32;
    fn archive_format(a: Handle) -> i32;
    fn archive_filter_code(a: Handle, n: i32) -> i32;
    fn archive_entry_pathname(e: Handle) -> Text;
    fn archive_entry_filetype(e: Handle) -> u32;
    fn archive_entry_hardlink(e: Handle) -> Text;
    fn archive_entry_symlink(e: Handle) -> Text;
    fn archive_entry_size(e: Handle) -> i64;
    fn archive_entry_size_is_set(e: Handle) -> i32;
    fn archive_entry_mtime(e: Handle) -> i64;
    fn archive_entry_perm(e: Handle) -> u32;
    fn archive_entry_is_encrypted(e: Handle) -> i32;
    fn archive_write_new() -> Handle;
    fn archive_write_set_format_by_name(a: Handle, name: Text) -> i32;
    fn archive_write_add_filter_by_name(a: Handle, name: Text) -> i32;
    fn archive_write_set_options(a: Handle, opt: Text) -> i32;
    fn archive_write_set_passphrase(a: Handle, password: Text) -> i32;
    fn archive_write_open(
        a: Handle,
        data: Handle,
        open: Option<unsafe extern "C" fn(Handle, Handle) -> i32>,
        write: unsafe extern "C" fn(Handle, Handle, *const u8, usize) -> isize,
        close: Option<unsafe extern "C" fn(Handle, Handle) -> i32>,
    ) -> i32;
    fn archive_write_set_bytes_per_block(a: Handle, n: i32) -> i32;
    fn archive_entry_new() -> Handle;
    fn archive_entry_free(e: Handle);
    fn archive_entry_copy_pathname(e: Handle, name: Text);
    fn archive_entry_set_mode(e: Handle, mode: u32);
    fn archive_entry_set_size(e: Handle, n: i64);
    fn archive_entry_set_mtime(e: Handle, t: i64, ns: i64);
    fn archive_write_header(a: Handle, e: Handle) -> i32;
    fn archive_write_data(a: Handle, data: *const u8, n: usize) -> isize;
    fn archive_write_close(a: Handle) -> i32;
    fn archive_write_free(a: Handle) -> i32;
}

// Rust CLI processes start in the C locale. libarchive consults LC_CTYPE
// even for UTF-8 paths. Change only this worker and restore on every exit.
struct Locale(libc::locale_t, libc::locale_t);
impl Locale {
    fn enter() -> Result<Self> {
        unsafe {
            let current =
                libc::newlocale(libc::LC_CTYPE_MASK, c"C.UTF-8".as_ptr(), ptr::null_mut());
            ensure!(!current.is_null(), "UTF-8 locale unavailable");
            let prior = libc::uselocale(current);
            if prior.is_null() {
                libc::freelocale(current);
                bail!("Cannot enable UTF-8")
            }
            Ok(Self(prior, current))
        }
    }
}
impl Drop for Locale {
    fn drop(&mut self) {
        unsafe {
            libc::uselocale(self.0);
            libc::freelocale(self.1);
        }
    }
}
struct Archive(Handle, unsafe extern "C" fn(Handle) -> i32);
impl Drop for Archive {
    fn drop(&mut self) {
        unsafe {
            (self.1)(self.0);
        }
    }
}
impl Archive {
    fn check(&self, rc: i32) -> Result<()> {
        if rc != 0 {
            let msg = unsafe { archive_error_string(self.0) };
            ensure!(!msg.is_null(), "Archive operation failed ({rc})");
            bail!("{}", unsafe { CStr::from_ptr(msg) }.to_string_lossy())
        }
        Ok(())
    }
}
impl Read for Archive {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = unsafe { archive_read_data(self.0, b.as_mut_ptr(), b.len()) };
        if n < 0 {
            self.check(-1).map_err(io::Error::other)?;
        }
        Ok(n as usize)
    }
}

struct Split {
    reader: volumes::Volumes,
    buffer: Vec<u8>,
}
// libarchive borrows this buffer only until its next callback. The Split
// lives in the caller, beyond the last archive_read_free in read_archive.
unsafe extern "C" fn read_part(_: Handle, client: Handle, buffer: *mut Handle) -> isize {
    let split = &mut *client.cast::<Split>();
    *buffer = split.buffer.as_mut_ptr().cast();
    split
        .reader
        .read(&mut split.buffer)
        .map_or(-1, |n| n as isize)
}
pub(super) fn visit_split(
    reader: volumes::Volumes,
    password: &str,
    visitor: impl FnMut(Item, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let mut split = Split {
        reader,
        buffer: vec![0; 65536],
    };
    read_archive(
        None,
        Some(&mut split),
        Path::new("split.zip"),
        password,
        visitor,
    )
}
pub(super) fn visit(
    file: File,
    path: &Path,
    password: &str,
    visitor: impl FnMut(Item, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    read_archive(Some(file), None, path, password, visitor)
}
// Some ZIP writers omit the UTF-8 flag even for UTF-8 names. Only fall
// back to ZIP's original code page when the returned bytes require it.
fn entry_path(name: &CStr, format: i32) -> Result<PathBuf> {
    const ARCHIVE_FORMAT_ZIP: i32 = 0x50000;
    const CP437_HIGH: [char; 128] = [
        'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ',
        'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú',
        'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡',
        '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴', '┬', '├', '─', '┼', '╞', '╟',
        '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘',
        '┌', '█', '▄', '▌', '▐', '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ',
        '∞', 'φ', 'ε', '∩', '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²',
        '■', '\u{a0}',
    ];
    match name.to_str() {
        Ok(path) => Ok(path.into()),
        Err(_) if format == ARCHIVE_FORMAT_ZIP => {
            let path: String = name
                .to_bytes()
                .iter()
                .map(|&byte| match byte {
                    0..=127 => char::from(byte),
                    _ => CP437_HIGH[usize::from(byte - 128)],
                })
                .collect();
            Ok(path.into())
        }
        Err(error) => Err(error).context("Unsupported filename encoding"),
    }
}

fn read_archive(
    file: Option<File>,
    split: Option<&mut Split>,
    path: &Path,
    password: &str,
    mut visitor: impl FnMut(Item, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let _locale = Locale::enter()?;
    let pw = CString::new(password)?;
    // libarchive owns each header until next_header. Copy all fields before
    // advancing and keep the file descriptor alive through archive_read_free.
    unsafe {
        let a = archive_read_new();
        ensure!(!a.is_null(), "Cannot allocate archive reader");
        let mut reader = Archive(a, archive_read_free);
        for enable in [
            archive_read_support_format_tar,
            archive_read_support_format_zip,
            archive_read_support_format_iso9660,
            archive_read_support_format_rar,
            archive_read_support_format_rar5,
            archive_read_support_filter_gzip,
            archive_read_support_filter_bzip2,
            archive_read_support_filter_xz,
            archive_read_support_filter_zstd,
        ] {
            reader.check(enable(a))?;
        }
        if matches!(extension(path), Some("gz" | "bz2" | "xz" | "zst")) {
            reader.check(archive_read_support_format_raw(a))?;
        }
        if !password.is_empty() {
            reader.check(archive_read_add_passphrase(a, pw.as_ptr()))?;
        }
        if let Some(split) = split {
            reader.check(archive_read_open(
                a,
                ptr::from_mut(split).cast(),
                None,
                read_part,
                None,
            ))?;
        } else {
            reader.check(archive_read_open_fd(
                a,
                file.as_ref().unwrap().as_raw_fd(),
                65536,
            ))?;
        }
        loop {
            let mut e = ptr::null_mut();
            let rc = archive_read_next_header(a, &mut e);
            if rc == 1 {
                break;
            }
            reader.check(rc)?;
            let name = if archive_format(a) == 0x90000 {
                ensure!(archive_filter_code(a, 0) != 0, "Expected compressed data");
                path.file_stem()
                    .context("Missing filename")?
                    .to_owned()
                    .into()
            } else {
                let p = archive_entry_pathname(e);
                ensure!(!p.is_null(), "Missing archive entry name");
                entry_path(CStr::from_ptr(p), archive_format(a))?
            };
            let kind = archive_entry_filetype(e);
            let item = Item {
                block: None,
                path: name,
                dir: kind == libc::S_IFDIR,
                blocked: !matches!(kind, libc::S_IFDIR | libc::S_IFREG)
                    || !archive_entry_hardlink(e).is_null()
                    || !archive_entry_symlink(e).is_null(),
                size: if archive_entry_size_is_set(e) != 0 {
                    Some(archive_entry_size(e).try_into()?)
                } else {
                    None
                },
                modified: archive_entry_mtime(e),
                executable: archive_entry_perm(e) & 0o100 != 0,
                encrypted: archive_entry_is_encrypted(e) != 0,
                packed: None,
            };
            visitor(item, &mut reader)?;
        }
    }
    Ok(())
}

struct Sink<'a> {
    file: &'a mut dyn Write,
    error: Option<io::Error>,
}
// libarchive borrows this sink synchronously until the archive is freed.
unsafe extern "C" fn send(_: Handle, data: Handle, buf: *const u8, len: usize) -> isize {
    if len == 0 {
        return 0;
    }
    let sink = &mut *data.cast::<Sink>();
    if sink.error.is_some() {
        return -1;
    }
    match sink.file.write_all(std::slice::from_raw_parts(buf, len)) {
        Ok(()) => len as isize,
        Err(e) => {
            sink.error = Some(e);
            -1
        }
    }
}
pub(super) fn write(
    file: &mut dyn Write,
    sources: &[Source],
    format: &str,
    options: &Options,
    job: &mut Job,
) -> Result<()> {
    let mut sink = Sink { file, error: None };
    let result = encode(&mut sink, sources, format, options, job);
    if let Some(e) = sink.error {
        return Err(e.into());
    }
    result
}
fn encode(
    sink: &mut Sink,
    sources: &[Source],
    format: &str,
    options: &Options,
    job: &mut Job,
) -> Result<()> {
    let filter = match format.split('.').next_back().unwrap() {
        "gz" => Some(c"gzip"),
        "xz" => Some(c"xz"),
        "zst" => Some(c"zstd"),
        "bz2" => Some(c"bzip2"),
        _ => None,
    };
    let encoding = match format {
        "zip" => c"zip",
        f if f.starts_with("tar") => c"paxr",
        _ => c"raw",
    };
    let _locale = Locale::enter()?;
    let pw = CString::new(options.password.as_str())?;
    let level = CString::new(format!("compression-level={}", options.level))?;
    let mut buf = vec![0; 65536];
    // The format and filter names above are constants. The caller owns the
    // sink. Each header is copied by archive_write_header.
    unsafe {
        let a = archive_write_new();
        ensure!(!a.is_null(), "Cannot allocate archive writer");
        let writer = Archive(a, archive_write_free);
        writer.check(archive_write_set_format_by_name(a, encoding.as_ptr()))?;
        if let Some(f) = filter {
            writer.check(archive_write_add_filter_by_name(a, f.as_ptr()))?;
        }
        if format != "tar" {
            writer.check(archive_write_set_options(a, level.as_ptr()))?;
        }
        if !options.password.is_empty() {
            writer.check(archive_write_set_passphrase(a, pw.as_ptr()))?;
            writer.check(archive_write_set_options(
                a,
                c"zip:encryption=aes256".as_ptr(),
            ))?;
        }
        writer.check(archive_write_set_bytes_per_block(a, 0))?;
        writer.check(archive_write_open(
            a,
            (sink as *mut Sink).cast(),
            None,
            send,
            None,
        ))?;
        for s in sources {
            let mut input = s.open(job)?;
            let name = CString::new(s.name.as_str())?;
            let e = archive_entry_new();
            ensure!(!e.is_null(), "Cannot allocate header");
            archive_entry_copy_pathname(e, name.as_ptr());
            archive_entry_set_mode(
                e,
                if s.dir {
                    libc::S_IFDIR | 0o755
                } else {
                    libc::S_IFREG | s.mode & 0o755
                },
            );
            archive_entry_set_size(e, s.size as i64);
            archive_entry_set_mtime(e, s.modified, 0);
            let rc = archive_write_header(a, e);
            archive_entry_free(e);
            writer.check(rc)?;
            if let Some(r) = input.as_mut() {
                loop {
                    let n = r.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    let done = archive_write_data(a, buf.as_ptr(), n);
                    if done < 0 {
                        writer.check(-1)?;
                    }
                    ensure!(done == n as isize, "Short archive write");
                }
            }
        }
        writer.check(archive_write_close(a))?;
    }
    Ok(())
}

//! Safe in-process `.flatpak` single-file bundle inspection via `libflatpak` (`FlatpakBundleRef`).
//!
//! Never executes or installs any byte of the bundle; reads only the embedded GVariant header
//! (`ref`, `metadata`, `appstream`, `icon-128`/`icon-64`, `origin`, `installed-size`, `runtime-repo`).

use crate::format::{detect_image_format, LoadedIcon, FLATPAK_BUNDLE_MAGIC};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;
use std::process::{Command, Stdio};

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

extern "C" {
    fn g_file_new_for_path(path: *const c_char) -> *mut c_void;
    fn g_object_unref(object: *mut c_void);
    fn g_free(mem: *mut c_void);
    fn g_error_free(error: *mut GError);
    fn g_bytes_get_data(bytes: *mut c_void, size: *mut usize) -> *const u8;
    fn g_bytes_unref(bytes: *mut c_void);

    fn flatpak_bundle_ref_new(file: *mut c_void, error: *mut *mut GError) -> *mut c_void;
    fn flatpak_ref_get_name(self_ref: *mut c_void) -> *const c_char;
    fn flatpak_ref_get_arch(self_ref: *mut c_void) -> *const c_char;
    fn flatpak_ref_get_branch(self_ref: *mut c_void) -> *const c_char;
    fn flatpak_ref_get_kind(self_ref: *mut c_void) -> c_int;
    fn flatpak_bundle_ref_get_metadata(self_ref: *mut c_void) -> *mut c_void;
    fn flatpak_bundle_ref_get_appstream(self_ref: *mut c_void) -> *mut c_void;
    fn flatpak_bundle_ref_get_icon(self_ref: *mut c_void, size: c_int) -> *mut c_void;
    fn flatpak_bundle_ref_get_origin(self_ref: *mut c_void) -> *mut c_char;
    fn flatpak_bundle_ref_get_installed_size(self_ref: *mut c_void) -> u64;
    fn flatpak_bundle_ref_get_runtime_repo_url(self_ref: *mut c_void) -> *mut c_char;
}

#[derive(Debug, Clone, Default)]
pub struct AppStreamXmlInfo {
    pub name: Option<String>,
    pub summary: Option<String>,
    pub developer_name: Option<String>,
    pub version: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BundleInspection {
    pub app_id: String,
    pub arch: String,
    pub branch: String,
    pub is_runtime: bool,
    pub origin: Option<String>,
    pub installed_size_bytes: u64,
    pub runtime_repo_url: Option<String>,
    pub metadata_ini: Option<String>,
    pub appstream: AppStreamXmlInfo,
    pub icon: Option<LoadedIcon>,
}

/// Checks whether a file starts with the Flatpak single-file bundle magic header.
pub fn has_flatpak_bundle_magic(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 12];
    f.read_exact(&mut buf).is_ok() && &buf == FLATPAK_BUNDLE_MAGIC
}

const MAX_APPSTREAM_XML_BYTES: usize = 4 * 1024 * 1024;

struct BundleRefGuard(*mut c_void);

impl Drop for BundleRefGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                g_object_unref(self.0);
            }
        }
    }
}

fn open_flatpak_bundle_ref(path: &Path) -> Result<BundleRefGuard, String> {
    if !path.is_file() {
        return Err(format!("Flatpak bundle not found: {}", path.display()));
    }
    let path_str = path.to_string_lossy();
    let c_path = CString::new(path_str.as_ref())
        .map_err(|_| format!("Bundle path contains interior NUL byte: {}", path.display()))?;

    unsafe {
        let gfile = g_file_new_for_path(c_path.as_ptr());
        if gfile.is_null() {
            return Err(format!("Failed to create GFile for {}", path.display()));
        }

        let mut err: *mut GError = std::ptr::null_mut();
        let bundle = flatpak_bundle_ref_new(gfile, &mut err);
        g_object_unref(gfile);

        if bundle.is_null() {
            let msg = if !err.is_null() {
                let s = if !(*err).message.is_null() {
                    CStr::from_ptr((*err).message)
                        .to_string_lossy()
                        .into_owned()
                } else {
                    "Unknown libflatpak error".to_string()
                };
                g_error_free(err);
                s
            } else {
                "Invalid or unreadable Flatpak bundle".to_string()
            };
            return Err(format!("Cannot inspect Flatpak bundle: {msg}"));
        }

        Ok(BundleRefGuard(bundle))
    }
}

/// Safely inspects a `.flatpak` single-file bundle using `libflatpak`.
pub fn inspect_bundle(path: &Path) -> Result<BundleInspection, String> {
    let bundle = open_flatpak_bundle_ref(path)?;

    unsafe {
        let app_id = borrowed_cstr(flatpak_ref_get_name(bundle.0)).unwrap_or_default();
        let arch = borrowed_cstr(flatpak_ref_get_arch(bundle.0)).unwrap_or_default();
        let branch =
            borrowed_cstr(flatpak_ref_get_branch(bundle.0)).unwrap_or_else(|| "stable".to_string());
        let is_runtime = flatpak_ref_get_kind(bundle.0) == 1;
        let origin = owned_cstr(flatpak_bundle_ref_get_origin(bundle.0));
        let installed_size_bytes = flatpak_bundle_ref_get_installed_size(bundle.0);
        let runtime_repo_url = owned_cstr(flatpak_bundle_ref_get_runtime_repo_url(bundle.0));

        let metadata_ini = read_gbytes(flatpak_bundle_ref_get_metadata(bundle.0))
            .and_then(|b| String::from_utf8(b).ok());

        let appstream = read_gbytes(flatpak_bundle_ref_get_appstream(bundle.0))
            .and_then(|raw| decompress_maybe_gzip(&raw))
            .map(|xml| parse_appstream_xml(&xml))
            .unwrap_or_default();

        let icon = extract_bundle_icon(bundle.0);

        if app_id.is_empty() {
            return Err(
                "Flatpak bundle header did not contain a valid application ID.".to_string(),
            );
        }

        Ok(BundleInspection {
            app_id,
            arch,
            branch,
            is_runtime,
            origin,
            installed_size_bytes,
            runtime_repo_url,
            metadata_ini,
            appstream,
            icon,
        })
    }
}

/// Fast path for `tumbler` thumbnailing: extracts only the embedded PNG icon from a `.flatpak` bundle.
pub fn extract_bundle_icon_only(path: &Path) -> Result<Option<LoadedIcon>, String> {
    let bundle = open_flatpak_bundle_ref(path)?;
    Ok(unsafe { extract_bundle_icon(bundle.0) })
}

unsafe fn borrowed_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = CStr::from_ptr(ptr).to_string_lossy().trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

unsafe fn owned_cstr(ptr: *mut c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let s = CStr::from_ptr(ptr).to_string_lossy().trim().to_string();
    g_free(ptr.cast::<c_void>());
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

unsafe fn read_gbytes(bytes: *mut c_void) -> Option<Vec<u8>> {
    if bytes.is_null() {
        return None;
    }
    let mut len: usize = 0;
    let ptr = g_bytes_get_data(bytes, &mut len);
    let out = if ptr.is_null() || len == 0 {
        None
    } else {
        Some(std::slice::from_raw_parts(ptr, len).to_vec())
    };
    g_bytes_unref(bytes);
    out
}

unsafe fn extract_bundle_icon(bundle: *mut c_void) -> Option<LoadedIcon> {
    for size in [128, 64] {
        if let Some(bytes) = read_gbytes(flatpak_bundle_ref_get_icon(bundle, size)) {
            if let Some(format) = detect_image_format(&bytes) {
                return Some(LoadedIcon {
                    bytes,
                    format,
                    source: format!("bundle:icon-{size}"),
                });
            }
        }
    }
    None
}

/// Decompresses gzip-encoded AppStream XML (or returns raw UTF-8 XML directly if uncompressed).
pub fn decompress_maybe_gzip(raw: &[u8]) -> Option<String> {
    if raw.len() >= 2 && raw[0] == 0x1F && raw[1] == 0x8B {
        let mut child = Command::new("gzip")
            .arg("-dc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;

        let mut buf = Vec::new();
        let read_res = std::thread::scope(|s| {
            s.spawn(move || {
                let _ = stdin.write_all(raw);
            });
            let res = stdout
                .take((MAX_APPSTREAM_XML_BYTES + 1) as u64)
                .read_to_end(&mut buf);
            if res.is_err() || buf.len() > MAX_APPSTREAM_XML_BYTES {
                let _ = child.kill();
            }
            res
        });

        let status = child.wait().ok()?;
        if read_res.is_err() || buf.len() > MAX_APPSTREAM_XML_BYTES || !status.success() {
            return None;
        }
        String::from_utf8(buf).ok()
    } else if raw.len() > MAX_APPSTREAM_XML_BYTES {
        None
    } else {
        String::from_utf8(raw.to_vec()).ok()
    }
}

/// Lightweight extractor for `<name>`, `<summary>`, `<developer_name>` / `<developer><name>`,
/// `<project_license>`, `<url type="homepage">`, and latest `<release version="...">` in AppStream XML.
pub fn parse_appstream_xml(xml: &str) -> AppStreamXmlInfo {
    let mut info = AppStreamXmlInfo {
        name: extract_xml_tag_text(xml, "name"),
        summary: extract_xml_tag_text(xml, "summary"),
        developer_name: extract_xml_tag_text(xml, "developer_name").or_else(|| {
            extract_xml_tag_block(xml, "developer")
                .and_then(|blk| extract_xml_tag_text(&blk, "name"))
        }),
        version: extract_latest_release_version(xml),
        license: extract_xml_tag_text(xml, "project_license"),
        homepage: extract_xml_url_homepage(xml),
    };
    // Avoid picking up `<developer><name>` as the main app `<name>` if it somehow matched first.
    if info.name.is_some() && info.name == info.developer_name {
        info.developer_name = None;
    }
    info
}

fn extract_xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)?;
    let decoded = decode_xml_entities(xml[start..start + end].trim());
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

fn extract_xml_tag_block(xml: &str, tag: &str) -> Option<String> {
    let open_prefix = format!("<{tag}");
    let close = format!("</{tag}>");
    let start_pos = xml.find(&open_prefix)?;
    let open_end = xml[start_pos..].find('>')? + start_pos + 1;
    let end_pos = xml[open_end..].find(&close)? + open_end;
    Some(xml[open_end..end_pos].to_string())
}

fn extract_xml_url_homepage(xml: &str) -> Option<String> {
    for needle in [r#"<url type="homepage">"#, r#"<url type='homepage'>"#] {
        if let Some(idx) = xml.find(needle) {
            let start = idx + needle.len();
            if let Some(end) = xml[start..].find("</url>") {
                let val = decode_xml_entities(xml[start..start + end].trim());
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn extract_latest_release_version(xml: &str) -> Option<String> {
    let mut cursor = xml;
    while let Some(idx) = cursor.find("<release ") {
        let rest = &cursor[idx + 9..];
        let tag_end = rest.find('>')?;
        let attrs = &rest[..tag_end];
        if let Some(v) = extract_xml_attr(attrs, "version") {
            return Some(v);
        }
        cursor = &rest[tag_end + 1..];
    }
    None
}

fn extract_xml_attr(attrs: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{key}={quote}");
        if let Some(idx) = attrs.find(&pat) {
            let rest = &attrs[idx + pat.len()..];
            if let Some(end) = rest.find(quote) {
                let val = decode_xml_entities(rest[..end].trim());
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn decode_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn parses_appstream_xml_fields() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application">
  <id>org.example.Demo</id>
  <name>Demo &amp; Notes</name>
  <summary>Fast minimalist notes</summary>
  <developer_name>Kanso Labs</developer_name>
  <project_license>MIT</project_license>
  <url type="homepage">https://example.org/demo</url>
  <releases>
    <release version="2.4.1" date="2026-10-01"/>
  </releases>
</component>"#;
        let info = parse_appstream_xml(xml);
        assert_eq!(info.name.as_deref(), Some("Demo & Notes"));
        assert_eq!(info.summary.as_deref(), Some("Fast minimalist notes"));
        assert_eq!(info.developer_name.as_deref(), Some("Kanso Labs"));
        assert_eq!(info.version.as_deref(), Some("2.4.1"));
        assert_eq!(info.license.as_deref(), Some("MIT"));
        assert_eq!(info.homepage.as_deref(), Some("https://example.org/demo"));
    }

    #[test]
    fn inspects_real_built_flatpak_bundle_with_icon_and_metadata() {
        // Requires ostree + flatpak CLI on Arch Linux; builds a real minimal .flatpak bundle in tempdir.
        if Command::new("ostree").arg("--version").output().is_err()
            || Command::new("flatpak").arg("--version").output().is_err()
        {
            return;
        }

        let tmp = TempDir::new().expect("tempdir");
        let repo = tmp.path().join("repo");
        let tree = tmp.path().join("tree");
        let appinfo_icons = tree.join("files/share/app-info/icons/flatpak/128x128");
        let appinfo_xmls = tree.join("files/share/app-info/xmls");
        fs::create_dir_all(&appinfo_icons).unwrap();
        fs::create_dir_all(&appinfo_xmls).unwrap();
        fs::create_dir_all(tree.join("files/bin")).unwrap();

        fs::write(
            tree.join("metadata"),
            "[Application]\nname=org.kanso.TestBundle\nruntime=org.freedesktop.Platform/x86_64/24.08\ncommand=hello\n\n[Context]\nshared=network;\nsockets=wayland;\n",
        )
        .unwrap();
        fs::write(tree.join("files/bin/hello"), "#!/bin/sh\necho hi\n").unwrap();

        // Valid 1x1 PNG icon in AppStream icon location consumed by `flatpak build-bundle`
        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        fs::write(appinfo_icons.join("org.kanso.TestBundle.png"), tiny_png).unwrap();

        let appstream_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<components version="0.8">
  <component type="desktop">
    <id>org.kanso.TestBundle.desktop</id>
    <name>Test Bundle App</name>
    <summary>Minimalist offline bundle</summary>
    <releases><release version="1.2.3"/></releases>
  </component>
</components>"#;
        let xml_gz_out = Command::new("gzip")
            .arg("-c")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                if let Some(mut sin) = c.stdin.take() {
                    sin.write_all(appstream_xml.as_bytes())?;
                }
                c.wait_with_output()
            })
            .unwrap();
        assert!(xml_gz_out.status.success());
        fs::write(
            appinfo_xmls.join("org.kanso.TestBundle.xml.gz"),
            &xml_gz_out.stdout,
        )
        .unwrap();

        assert!(Command::new("ostree")
            .args(["init", "--mode=archive-z2", "--repo"])
            .arg(&repo)
            .status()
            .unwrap()
            .success());

        let ref_name = format!("app/org.kanso.TestBundle/{}/stable", std::env::consts::ARCH);
        assert!(Command::new("ostree")
            .args(["commit", "--repo"])
            .arg(&repo)
            .args(["--branch", &ref_name])
            .arg(&tree)
            .status()
            .unwrap()
            .success());

        let bundle_path = tmp.path().join("test-app.flatpak");
        assert!(Command::new("flatpak")
            .arg("build-bundle")
            .arg(&repo)
            .arg(&bundle_path)
            .args(["org.kanso.TestBundle", "stable"])
            .status()
            .unwrap()
            .success());

        assert!(has_flatpak_bundle_magic(&bundle_path));
        let inspected = inspect_bundle(&bundle_path).expect("inspect real bundle");
        assert_eq!(inspected.app_id, "org.kanso.TestBundle");
        assert_eq!(inspected.branch, "stable");
        assert!(!inspected.is_runtime);
        assert!(inspected
            .metadata_ini
            .as_deref()
            .is_some_and(|m| m.contains("shared=network;")));
        assert_eq!(inspected.appstream.name.as_deref(), Some("Test Bundle App"));
        assert_eq!(inspected.appstream.version.as_deref(), Some("1.2.3"));
        assert!(inspected.icon.is_some());

        let icon_only = extract_bundle_icon_only(&bundle_path).expect("icon-only fast path");
        assert!(icon_only.is_some());
    }

    #[test]
    fn decompress_maybe_gzip_handles_over_64k_compressed_and_rejects_oversized() {
        // Generate incompressible pseudo-random ASCII > 64 KiB compressed (yet < 4 MiB uncompressed)
        // so both stdin and stdout pipes exceed the 64 KiB kernel pipe buffer simultaneously.
        let mut payload = String::with_capacity(140_000);
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..140_000 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            let ch = (b'a' + ((state >> 32) % 26) as u8) as char;
            payload.push(ch);
        }

        let gz_large = Command::new("gzip")
            .arg("-c")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                let mut sin = c.stdin.take().unwrap();
                let body = payload.as_bytes();
                std::thread::scope(|s| {
                    s.spawn(move || {
                        let _ = sin.write_all(body);
                    });
                    c.wait_with_output()
                })
            })
            .unwrap();
        assert!(gz_large.status.success());
        assert!(
            gz_large.stdout.len() > 65_536,
            "compressed fixture must exceed 64 KiB pipe buffer (got {})",
            gz_large.stdout.len()
        );
        let decoded = decompress_maybe_gzip(&gz_large.stdout).expect("must decompress >64 KiB");
        assert_eq!(decoded, payload);

        // Oversized uncompressed output (4 MiB + 1 KiB) must be rejected without OOM.
        let bomb_raw = vec![b'A'; MAX_APPSTREAM_XML_BYTES + 1024];
        let gz_bomb = Command::new("gzip")
            .arg("-c")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                let mut sin = c.stdin.take().unwrap();
                std::thread::scope(|s| {
                    s.spawn(move || {
                        let _ = sin.write_all(&bomb_raw);
                    });
                    c.wait_with_output()
                })
            })
            .unwrap();
        assert!(gz_bomb.status.success());
        assert!(decompress_maybe_gzip(&gz_bomb.stdout).is_none());
    }
}

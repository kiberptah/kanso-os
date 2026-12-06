//! Headless `tumbler` thumbnail renderer for AppImage files.
//!
//! Uses `gdk-pixbuf` directly (requires no `WAYLAND_DISPLAY` / `DISPLAY` and never calls `gtk::init`).

use gtk::gdk_pixbuf::Pixbuf;
use kanso_appimage_core::inspect::extract_appimage_icon;
use std::fs;
use std::io::Write;
use std::path::Path;
use tempfile::Builder;

/// Extracts the embedded icon from `input` AppImage and writes a scaled PNG thumbnail to `output`.
pub fn render_appimage_thumbnail(input: &Path, output: &Path, size_px: i32) -> Result<(), String> {
    let size = size_px.clamp(16, 1024);
    let icon = extract_appimage_icon(input)?;

    let mut tmp = Builder::new()
        .prefix("kanso-appimage-thumb-")
        .suffix(&format!(".{}", icon.format.extension()))
        .tempfile()
        .map_err(|e| format!("failed to create temporary icon file: {e}"))?;
    tmp.write_all(&icon.bytes)
        .map_err(|e| format!("failed to write temporary icon bytes: {e}"))?;
    tmp.flush()
        .map_err(|e| format!("failed to flush temporary icon bytes: {e}"))?;

    let pixbuf = Pixbuf::from_file_at_scale(tmp.path(), size, size, true)
        .map_err(|e| format!("gdk-pixbuf failed to decode embedded icon: {e}"))?;

    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create thumbnail directory '{}': {e}",
                parent.display()
            )
        })?;
    }

    pixbuf
        .savev(output, "png", &[])
        .map_err(|e| format!("failed to save PNG thumbnail '{}': {e}", output.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanso_appimage_core::inspect::binary_on_path;
    use std::fs::File;
    use std::process::Command;
    use tempfile::TempDir;

    #[test]
    fn renders_png_thumbnail_headlessly_from_type2_appimage() {
        if !binary_on_path("mksquashfs") || !binary_on_path("unsquashfs") {
            return;
        }
        let tmp = TempDir::new().unwrap();
        let appdir = tmp.path().join("AppDir");
        fs::create_dir_all(&appdir).unwrap();

        let svg_icon = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#3584e4"/><circle cx="32" cy="32" r="14" fill="#ffffff"/></svg>"##;
        fs::write(appdir.join("sample.svg"), svg_icon.as_bytes()).unwrap();
        std::os::unix::fs::symlink("sample.svg", appdir.join(".DirIcon")).unwrap();
        fs::write(
            appdir.join("sample.desktop"),
            "[Desktop Entry]\nType=Application\nName=Sample\nExec=sample\nIcon=sample\n",
        )
        .unwrap();

        let sqfs = tmp.path().join("payload.sqfs");
        let st = Command::new("mksquashfs")
            .arg(&appdir)
            .arg(&sqfs)
            .arg("-quiet")
            .arg("-noappend")
            .status()
            .unwrap();
        assert!(st.success());

        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[6] = 1;
        elf[8..11].copy_from_slice(&[0x41, 0x49, 0x02]);
        elf[40..48].copy_from_slice(&64u64.to_le_bytes());
        elf[58..60].copy_from_slice(&64u16.to_le_bytes());

        let appimage = tmp.path().join("Sample.AppImage");
        let mut f = File::create(&appimage).unwrap();
        f.write_all(&elf).unwrap();
        f.write_all(&fs::read(&sqfs).unwrap()).unwrap();
        f.flush().unwrap();

        let out_png = tmp.path().join("thumb.png");
        render_appimage_thumbnail(&appimage, &out_png, 128).unwrap();
        let bytes = fs::read(&out_png).unwrap();
        assert!(bytes.len() > 32);
        assert_eq!(
            &bytes[..8],
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
        );
    }
}

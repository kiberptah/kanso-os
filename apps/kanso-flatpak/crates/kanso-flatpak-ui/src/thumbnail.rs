//! Headless `tumbler` thumbnail renderer for `.flatpak` single-file bundles.
//!
//! Uses `gdk-pixbuf` directly (requires no `WAYLAND_DISPLAY` / `DISPLAY` and never calls `gtk::init`).

use gtk::gdk_pixbuf::Pixbuf;
use kanso_flatpak_core::bundle::extract_bundle_icon_only;
use std::fs;
use std::io::Write;
use std::path::Path;
use tempfile::Builder;

/// Extracts the embedded icon from a `.flatpak` bundle and writes a scaled PNG thumbnail to `output`.
pub fn render_flatpak_thumbnail(input: &Path, output: &Path, size_px: i32) -> Result<(), String> {
    let size = size_px.clamp(16, 1024);
    let icon = extract_bundle_icon_only(input)?
        .ok_or_else(|| format!("Flatpak bundle '{}' has no embedded icon.", input.display()))?;

    let mut tmp = Builder::new()
        .prefix("kanso-flatpak-thumb-")
        .suffix(&format!(".{}", icon.format.extension()))
        .tempfile()
        .map_err(|e| format!("failed to create temporary icon file: {e}"))?;
    tmp.write_all(&icon.bytes)
        .map_err(|e| format!("failed to write temporary icon bytes: {e}"))?;
    tmp.flush()
        .map_err(|e| format!("failed to flush temporary icon bytes: {e}"))?;

    let pixbuf = Pixbuf::from_file_at_scale(tmp.path(), size, size, true)
        .map_err(|e| format!("gdk-pixbuf failed to decode embedded bundle icon: {e}"))?;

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
    use std::process::Command;
    use tempfile::TempDir;

    #[test]
    fn renders_png_thumbnail_headlessly_from_flatpak_bundle() {
        if Command::new("ostree").arg("--version").output().is_err()
            || Command::new("flatpak").arg("--version").output().is_err()
        {
            return;
        }
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        let tree = tmp.path().join("tree");
        let icon_dir = tree.join("files/share/app-info/icons/flatpak/128x128");
        let xml_dir = tree.join("files/share/app-info/xmls");
        fs::create_dir_all(&icon_dir).unwrap();
        fs::create_dir_all(&xml_dir).unwrap();
        fs::create_dir_all(tree.join("files/bin")).unwrap();

        fs::write(
            tree.join("metadata"),
            "[Application]\nname=org.kanso.ThumbDemo\nruntime=org.freedesktop.Platform/x86_64/24.08\ncommand=demo\n",
        )
        .unwrap();
        fs::write(tree.join("files/bin/demo"), "#!/bin/sh\necho ok\n").unwrap();

        let xml_gz = Command::new("gzip")
            .arg("-c")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut c| {
                if let Some(mut sin) = c.stdin.take() {
                    sin.write_all(
                        br#"<components><component type="desktop"><id>org.kanso.ThumbDemo.desktop</id><name>ThumbDemo</name></component></components>"#,
                    )?;
                }
                c.wait_with_output()
            })
            .unwrap();
        assert!(xml_gz.status.success());
        fs::write(xml_dir.join("org.kanso.ThumbDemo.xml.gz"), &xml_gz.stdout).unwrap();

        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        fs::write(icon_dir.join("org.kanso.ThumbDemo.png"), tiny_png).unwrap();

        assert!(Command::new("ostree")
            .args(["init", "--mode=archive-z2", "--repo"])
            .arg(&repo)
            .status()
            .unwrap()
            .success());
        let ref_name = format!("app/org.kanso.ThumbDemo/{}/stable", std::env::consts::ARCH);
        assert!(Command::new("ostree")
            .args(["commit", "--repo"])
            .arg(&repo)
            .args(["--branch", &ref_name])
            .arg(&tree)
            .status()
            .unwrap()
            .success());

        let bundle = tmp.path().join("demo.flatpak");
        assert!(Command::new("flatpak")
            .arg("build-bundle")
            .arg(&repo)
            .arg(&bundle)
            .args(["org.kanso.ThumbDemo", "stable"])
            .status()
            .unwrap()
            .success());

        let out_png = tmp.path().join("thumb.png");
        render_flatpak_thumbnail(&bundle, &out_png, 128).unwrap();
        let bytes = fs::read(&out_png).unwrap();
        assert!(bytes.len() > 32);
        assert_eq!(
            &bytes[..8],
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
        );
    }
}

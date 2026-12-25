//! Keep exported documents alive while this archive window is open.
use crate::{engine, window::*};
use gtk::{gdk, gio, prelude::*};
use std::{
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn document(path: &Path) -> anyhow::Result<String> {
    let file = std::fs::File::open(path)?;
    let mut header = Vec::new();
    let mode = file.metadata()?.permissions().mode();
    file.take(8192).read_to_end(&mut header)?;
    let (kind, _) = gio::content_type_guess(Some(path), &header);
    let supported = [
        "image/",
        "audio/",
        "video/",
        "application/vnd.openxmlformats-officedocument.",
        "application/vnd.oasis.opendocument.",
    ]
    .iter()
    .any(|prefix| kind.starts_with(prefix))
        || matches!(
            kind.as_str(),
            "application/pdf"
                | "text/plain"
                | "text/csv"
                | "application/rtf"
                | "application/msword"
                | "application/vnd.ms-excel"
                | "application/vnd.ms-powerpoint"
                | "application/epub+zip"
        );
    anyhow::ensure!(
        supported && mode & 0o111 == 0 && !header.starts_with(b"#!") && !header.starts_with(b"\x7fELF"),
        "Only non-executable documents and media can be opened. Use Extract Selected to save this file."
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o400))?;
    Ok(kind.into())
}

pub fn open(app: &App, path: PathBuf, member: PathBuf, pw: String) {
    app.run(
        "Opening temporary copy…",
        move |job| {
            let export = engine::export(&path, vec![member], pw, job)?;
            let kind = document(&export.paths[0])?;
            Ok((export, kind))
        },
        |app, (export, kind)| {
            let Some(viewer) = gio::AppInfo::default_for_type(&kind, false) else {
                app.message(
                    "No viewer is installed for this file type. Extract it to open it elsewhere.",
                );
                return;
            };
            let file = gio::File::for_path(&export.paths[0]);
            if let Err(err) = viewer.launch(&[file], None::<&gio::AppLaunchContext>) {
                app.message(&format!("Unable to open document. {err}"));
                return;
            }
            app.exports.borrow_mut().push(export);
            app.message("Temporary copy • Use Save As to keep changes before closing Archives.");
        },
    )
}
pub fn copy(app: &App, path: PathBuf, selected: Vec<PathBuf>, pw: String) {
    if selected.is_empty() {
        app.message("Select files or folders to copy.");
        return;
    }
    app.run(
        "Preparing files…",
        move |j| engine::export(&path, selected, pw, j),
        |a, export| {
            let uris = export
                .paths
                .iter()
                .map(|p| gio::File::for_path(p).uri())
                .collect::<Vec<_>>();
            let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
            if clipboard.set_with_data(
                &[
                    gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::empty(), 0),
                    // Thunar uses this additional target to distinguish copy from cut.
                    gtk::TargetEntry::new(
                        "x-special/gnome-copied-files",
                        gtk::TargetFlags::empty(),
                        1,
                    ),
                ],
                move |_, data, target| {
                    let names = uris.iter().map(|s| s.as_str()).collect::<Vec<_>>();
                    if target == 0 {
                        data.set_uris(&names);
                    } else {
                        let copy = format!("copy\n{}", names.join("\n"));
                        data.set(&data.target(), 8, copy.as_bytes());
                    }
                },
            ) {
                a.exports.borrow_mut().push(export);
                a.message("Copied • Keep this window open until the transfer finishes.");
            } else {
                a.message("Could not copy files to the clipboard.")
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewer_types() {
        let t = tempfile::tempdir().unwrap();
        for (name, data, ok) in [
            ("note.txt", "hi", true),
            ("launch.desktop", "[Desktop Entry]", false),
            ("run.txt", "#!/bin/sh", false),
            ("run.sh", "#!/bin/sh", false),
            ("a.pdf", "%PDF-1.5", true),
            ("binary.txt", "\x7fELF", false),
        ] {
            let file = t.path().join(name);
            std::fs::write(&file, data).unwrap();
            assert_eq!(document(&file).is_ok(), ok, "{name}");
        }
    }
}

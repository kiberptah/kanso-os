//! Explicit in-place saves of an application's own desktop entry.

use std::ffi::CString;
use std::fs::{File, Metadata};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use tempfile::NamedTempFile;

/// Opening the editor must not create files or request elevated access.
pub fn check_editable(path: &Path) -> Result<(), String> {
    editable_source(path).map(|_| ())
}

fn editable_source(path: &Path) -> Result<(&Path, Metadata), String> {
    let parent = path.parent().ok_or("Missing desktop file folder.")?;
    let meta = path.symlink_metadata().map_err(file_error)?;
    if !meta.is_file()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
    {
        return Err("Only regular desktop files can be edited directly.".into());
    }
    // SAFETY: geteuid has no preconditions.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err("This desktop file belongs to another user.".into());
    }
    if meta.mode() & 0o200 == 0 || !writable(path) || !writable(parent) {
        return Err("This desktop file or its folder is read-only.".into());
    }
    Ok((parent, meta))
}

fn writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_encoded_bytes()).is_ok_and(|path| {
        // SAFETY: path is a live, NUL-terminated string.
        unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
    })
}

fn file_error(error: io::Error) -> String {
    format!("Could not edit the desktop file. {error}")
}

fn check_revision(original: &Metadata, current: Metadata) -> Result<(), String> {
    let stamp = |m: &Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    if stamp(original) != stamp(&current) {
        return Err("The desktop file changed. Reopen the editor and try again.".into());
    }
    Ok(())
}

/// Preserve the rest of the current file, including action groups and translations.
pub fn save(path: &Path, name: &str, description: &str, icon: &str) -> Result<(), String> {
    let (parent, original) = editable_source(path)?;
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(file_error)?;
    check_revision(&original, file.metadata().map_err(file_error)?)?;
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(file_error)?;
    let edited = edit_fields(&text, name, description, icon)?;

    // Stage the whole document next to the original so write failures never
    // leave a truncated entry. Check for concurrent edits before publishing.
    let mut staged = NamedTempFile::new_in(parent).map_err(file_error)?;
    staged.write_all(edited.as_bytes()).map_err(file_error)?;
    staged
        .as_file()
        .set_permissions(original.permissions())
        .map_err(file_error)?;
    staged.as_file().sync_all().map_err(file_error)?;
    check_revision(&original, path.symlink_metadata().map_err(file_error)?)?;
    staged.persist(path).map_err(|e| file_error(e.error))?;
    Ok(())
}

/// Managed shortcut files use a stable launcher ID so a move never requires
/// rewriting Exec or interpreting an executable path as desktop-file syntax.
pub(crate) fn sync_shortcut(
    path: &Path,
    id: &str,
    before: Option<&crate::entries::Shortcut>,
    after: Option<&crate::entries::Shortcut>,
) -> Result<(), String> {
    let render = |shortcut: &crate::entries::Shortcut| {
        let details = shortcut
            .published
            .as_ref()
            .ok_or("Missing published details.")?;
        let suffix = if shortcut.mime_types.is_empty() {
            String::new()
        } else {
            for mime in &shortcut.mime_types {
                crate::entries::validate_mime(mime)?;
            }
            format!(" %F\nMimeType={};", shortcut.mime_types.join(";"))
        };
        let entry = format!("[Desktop Entry]\nType=Application\nX-Kanso-Shortcut=true\nExec=kanso-launcher launch -- {id}{suffix}\n");
        edit_fields(&entry, &details.name, &details.description, &details.icon)
    };
    let parent = path.parent().ok_or("Missing applications folder.")?;
    let original = match path.symlink_metadata() {
        Ok(_) => {
            let expected = before.ok_or("A file already exists at the shortcut location.")?;
            let (_, meta) = editable_source(path)?;
            let expected = render(expected)?;
            if meta.len() != expected.len() as u64
                || std::fs::read(path).map_err(file_error)? != expected.as_bytes()
            {
                return Err(format!(
                    "The desktop file was customized. Move it first to keep it. {}",
                    path.display()
                ));
            }
            Some(meta)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(file_error(err)),
    };
    if let Some(details) = after {
        std::fs::create_dir_all(parent).map_err(file_error)?;
        let mut staged = NamedTempFile::new_in(parent).map_err(file_error)?;
        staged
            .write_all(render(details)?.as_bytes())
            .map_err(file_error)?;
        staged.as_file().sync_all().map_err(file_error)?;
        if let Some(meta) = original {
            staged
                .as_file()
                .set_permissions(meta.permissions())
                .map_err(file_error)?;
            check_revision(&meta, path.symlink_metadata().map_err(file_error)?)?;
            staged.persist(path).map_err(|e| file_error(e.error))?;
        } else {
            staged
                .persist_noclobber(path)
                .map_err(|e| file_error(e.error))?;
        }
    } else if let Some(meta) = original {
        // Only byte-identical generated metadata belongs to the launcher.
        check_revision(&meta, path.symlink_metadata().map_err(file_error)?)?;
        std::fs::remove_file(path).map_err(file_error)?;
    }
    Ok(())
}

fn edit_fields(text: &str, name: &str, description: &str, icon: &str) -> Result<String, String> {
    if name.trim().is_empty() {
        return Err("Enter an app name.".into());
    }
    let fields = [("Name", name), ("Comment", description), ("Icon", icon)];
    if fields.iter().any(|(_, value)| value.contains('\0')) {
        return Err("App details cannot contain a null character.".into());
    }
    let mut output = String::with_capacity(text.len());
    let mut in_entry = false;
    let mut seen_entry = false;
    let mut application = false;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            output.push_str(raw);
            if !in_entry {
                continue;
            }
            if seen_entry {
                return Err("This file contains more than one desktop entry.".into());
            }
            seen_entry = true;
            let end = if raw.ends_with("\r\n") { "\r\n" } else { "\n" };
            for (key, value) in fields {
                let value = value.trim();
                if value.is_empty() {
                    continue;
                }
                let escaped = value
                    .replace('\\', "\\\\")
                    .replace('\n', "\\n")
                    .replace('\r', "\\r")
                    .replace('\t', "\\t");
                output.push_str(&format!("{key}={escaped}{end}"));
            }
            continue;
        }
        if in_entry {
            if let Some((key, value)) = line.split_once('=') {
                match key.trim() {
                    "Name" | "Comment" | "Icon" => continue,
                    "Type" => application = value.trim() == "Application",
                    _ => {}
                }
            }
        }
        output.push_str(raw);
    }
    if !application {
        return Err("The desktop file no longer describes an application.".into());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::discover_desktop_apps;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=Original\nExec=example %u\n";

    #[test]
    fn edits_only_the_base_fields_and_round_trips_literal_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.desktop");
        let untouched = "# Keep\nName[de]=Beispiel\nComment[de]=Text\nActions=New;\n\n[Desktop Action New]\nName=New\nIcon=other\nExec=example --new";
        fs::write(&path, format!("{ENTRY}Icon=old\n{untouched}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        let description = "First line\nExec=replacement\r\n[Other]\nName=No";
        save(&path, r"A\new app", description, "/icons/my app.svg").unwrap();
        let app = discover_desktop_apps(&[dir.path().into()]).pop().unwrap();
        assert_eq!(app.name, r"A\new app");
        assert_eq!(app.comment.as_deref(), Some(description));
        assert_eq!(app.icon.as_deref(), Some("/icons/my app.svg"));
        assert_eq!(app.exec, "example %u");
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o750);
        save(&path, "Final", "", "").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("[Desktop Entry]\nName=Final\nType=Application\nExec=example %u\n{untouched}")
        );
    }

    #[test]
    fn refuses_unsafe_destinations_or_invalid_input_without_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.desktop");
        fs::write(&path, ENTRY).unwrap();
        let link = dir.path().join("link.desktop");
        symlink(&path, &link).unwrap();
        assert!(save(&link, "Other", "", "").is_err());
        assert!(link.is_symlink());
        assert!(save(&path, " ", "", "").is_err());
        assert!(save(&path, "Other", "a\0b", "").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(save(&path, "Other", "", "").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), ENTRY);
        assert!(edit_fields("[Desktop Entry]\nType=Link\n", "Other", "", "").is_err());
    }
}

//! Explicit imports only. Never index Desktop or execute the dropped file.
use super::*;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;

#[derive(Debug, PartialEq)]
pub enum Candidate {
    Desktop,
    AppImage,
    Executable,
}

pub fn classify(path: &Path) -> Result<Candidate, &'static str> {
    let invalid = "Choose one local application, desktop file or AppImage.";
    if !path.is_absolute() || path.to_str().is_none_or(|s| s.contains(char::is_control)) {
        return Err(invalid);
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if ext.eq_ignore_ascii_case("desktop") || ext.eq_ignore_ascii_case("appimage") {
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(invalid);
        }
        return Ok(if ext.eq_ignore_ascii_case("desktop") {
            Candidate::Desktop
        } else {
            Candidate::AppImage
        });
    }
    crate::entries::validate_executable(path)?;
    Ok(Candidate::Executable)
}

pub struct Import {
    pub app: DesktopApp,
    entry: String,
}

impl Import {
    pub fn read(path: &Path) -> Result<Self, &'static str> {
        let invalid = "Choose a visible application with a name and launch command.";
        if classify(path)? != Candidate::Desktop {
            return Err(invalid);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| invalid)?;
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return Err(invalid);
        }
        let mut raw = String::new();
        file.take(262145)
            .read_to_string(&mut raw)
            .map_err(|_| invalid)?;
        if raw.len() > 262144 || raw.contains('\0') {
            return Err(invalid);
        }
        let ParsedEntry::App(app) = parse_desktop_file("", path, &raw, &current_desktops()) else {
            return Err(invalid);
        };
        let fields = section_values(&raw, "Desktop Entry").ok_or(invalid)?;
        // Rebuild a single application. Do not import actions, DBus activation,
        // uninstall identities, localized overrides or implicit MIME claims.
        let mut entry = String::from("[Desktop Entry]\nType=Application\n");
        for key in [
            "Name",
            "Exec",
            "Icon",
            "Comment",
            "GenericName",
            "Categories",
            "Keywords",
            "Path",
            "Terminal",
            "TryExec",
            "StartupWMClass",
        ] {
            if let Some(value) = fields.get(key) {
                if unescape_desktop_string(value).chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                }) {
                    return Err(invalid);
                }
                entry.push_str(&format!("{key}={value}\n"));
            }
        }
        parse_exec_command(
            &app.exec,
            &app.name,
            app.icon.as_deref(),
            path,
            app.terminal,
        )
        .ok_or(invalid)?;
        Ok(Self { app: *app, entry })
    }

    pub fn save(&self, dir: &Path, installed: &[DesktopApp]) -> Result<(), &'static str> {
        if Self::read(&self.app.desktop_path)?.entry != self.entry {
            return Err("The shortcut changed. Review it again.");
        }
        fn identity(app: &DesktopApp) -> (&str, Option<&str>, bool) {
            (&app.exec, app.working_dir.as_deref(), app.terminal)
        }
        let key = identity(&self.app);
        if installed.iter().any(|other| identity(other) == key) {
            return Err("This application is already in Launcher.");
        }
        let mut hash = DefaultHasher::new();
        key.hash(&mut hash);
        let dest = dir.join(format!("kanso-import-{:016x}.desktop", hash.finish()));
        let failed = "Could not save this shortcut in your applications folder.";
        fs::create_dir_all(dir).map_err(|_| failed)?;
        let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|_| failed)?;
        staged
            .write_all(self.entry.as_bytes())
            .map_err(|_| failed)?;
        staged.persist_noclobber(dest).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                "A shortcut already exists for this command."
            } else {
                failed
            }
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_preserves_steam_command_and_never_overwrites() {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join("Art.Desktop");
        let dir = home.path().join("applications");
        let raw="[Desktop Entry]\nType=Application\nName=Art\nExec=steam steam://rungameid/431730\nIcon=steam\nCategories=Game;\nX-Kanso-AppImage-Id=other\nMimeType=text/plain;\nActions=Remove;\n[Desktop Action Remove]\nExec=false\n";
        fs::write(&source, raw).unwrap();
        let review = Import::read(&source).unwrap();
        fs::write(&source, raw.replace("steam ", "other ")).unwrap();
        assert!(review.save(&dir, &[]).is_err());
        assert!(!dir.exists());
        fs::write(&source, raw).unwrap();
        review.save(&dir, &[]).unwrap();
        let apps = discover_desktop_apps(std::slice::from_ref(&dir));
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].exec, "steam steam://rungameid/431730");
        assert_eq!(apps[0].icon.as_deref(), Some("steam"));
        assert!(apps[0].appimage_id.is_none());
        assert!(!fs::read_to_string(&apps[0].desktop_path)
            .unwrap()
            .contains("MimeType"));
        assert!(review.save(&dir, &apps).is_err());
        assert!(review.save(&dir, &[]).is_err());
        assert_eq!(fs::read_to_string(source).unwrap(), raw);
    }

    #[test]
    fn reject_hidden_non_apps_and_symlinks() {
        let home = tempfile::tempdir().unwrap();
        let source = home.path().join("file.desktop");
        for key in [
            "Type=Link",
            "Type=Application\nNoDisplay=true",
            "Type=Application\nHidden=true",
            "Type=Application\nX-Kanso-Shortcut=true",
        ] {
            fs::write(
                &source,
                format!("[Desktop Entry]\n{key}\nName=Tool\nExec=true\n"),
            )
            .unwrap();
            assert!(Import::read(&source).is_err());
        }
        let link = home.path().join("copy.AppImage");
        std::os::unix::fs::symlink(source, &link).unwrap();
        assert!(classify(&link).is_err());
    }
}

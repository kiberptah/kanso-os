//! Presentation overrides and private executable shortcuts. Neither supplies
//! command text to the .desktop parser or changes the identity of an app.
use crate::category::{CategoryId, StandardCategory};
use crate::config::{save_launcher_config, LauncherConfig};
use crate::desktop::DesktopApp;
use crate::display::DisplayMode;
use crate::model::{ItemKind, LaunchAction, LauncherItem};
use crate::paths::KansoLauncherPaths;
use crate::pinned::unpin_app;
use crate::provider::LauncherIndex;
use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub name: String,
    pub description: String,
    pub icon: String,
}

impl Details {
    pub fn from_app(app: &DesktopApp) -> Self {
        Self {
            name: app.name.clone(),
            description: app
                .comment
                .as_ref()
                .or(app.generic_name.as_ref())
                .filter(|s| !s.eq_ignore_ascii_case(&app.name))
                .cloned()
                .unwrap_or_default(),
            icon: app.icon.clone().unwrap_or_default(),
        }
    }

    fn from_path(path: &Path) -> Self {
        Self {
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Enter a name for the app.".into());
        }
        if [&self.name, &self.description, &self.icon]
            .iter()
            .any(|s| s.contains(char::is_control))
        {
            return Err("Use a single line for each field.".into());
        }
        Ok(())
    }
}

/// An absent field follows future package updates. Empty values explicitly
/// clear the icon or description, including a GenericName fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
}

impl AppOverride {
    fn between(base: &Details, details: &Details) -> Self {
        Self {
            name: (base.name != details.name).then(|| details.name.clone()),
            description: (base.description != details.description)
                .then(|| details.description.clone()),
            icon: (base.icon != details.icon).then(|| details.icon.clone()),
        }
    }

    pub(crate) fn apply(&self, item: &mut LauncherItem) {
        if let Some(name) = self.name.as_ref().filter(|name| !name.trim().is_empty()) {
            item.keywords
                .push(std::mem::replace(&mut item.title, name.clone()));
        }
        if let Some(description) = &self.description {
            item.subtitle = (!description.is_empty()).then(|| description.clone());
        }
        if let Some(icon) = &self.icon {
            item.icon = (!icon.is_empty()).then(|| icon.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub path: PathBuf,
    added_epoch_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<Details>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mime_types: Vec<String>,
}

pub fn shortcut_desktop_path(paths: &KansoLauncherPaths, id: &str) -> Result<PathBuf, String> {
    let key = id
        .strip_prefix("executable:")
        .filter(|key| !key.is_empty() && key.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("Invalid shortcut ID.")?;
    Ok(paths
        .data_home()
        .join("applications")
        .join(format!("kanso-shortcut-{key}.desktop")))
}

fn publish(
    paths: &KansoLauncherPaths,
    cfg: &LauncherConfig,
    updated: &LauncherConfig,
    id: &str,
) -> Result<(), String> {
    let path = shortcut_desktop_path(paths, id)?;
    let previous = cfg.shortcuts.get(id).filter(|s| s.published.is_some());
    let next = updated.shortcuts.get(id).filter(|s| s.published.is_some());
    let existed = path.try_exists().map_err(|e| e.to_string())?;
    crate::desktop_edit::sync_shortcut(&path, id, previous, next)?;
    if updated != cfg {
        if let Err(err) = save_launcher_config(paths, updated) {
            let restore = previous.filter(|_| existed);
            if let Err(rollback) = crate::desktop_edit::sync_shortcut(&path, id, next, restore) {
                return Err(format!(
                    "Could not save shortcut ({err}) or restore desktop file ({rollback})."
                ));
            }
            return Err(format!("Could not save shortcut: {err}"));
        }
    }
    Ok(())
}

impl Shortcut {
    pub(crate) fn item(&self, id: &str, xwayland: bool) -> Option<LauncherItem> {
        // Keep missing targets editable so the user can locate or remove them.
        // Never reinterpret the path as shell or Exec syntax.
        if !id.starts_with("executable:") || id.ends_with(".desktop") || !self.path.is_absolute() {
            return None;
        }
        let argv = vec![self.path.to_str()?.to_owned()];
        let action = LaunchAction::ExecCommand {
            display: DisplayMode::for_command(&argv, false, false, xwayland),
            argv,
            working_dir: None,
        };
        let mut item = LauncherItem::result(
            id,
            ItemKind::Application,
            Details::from_path(&self.path).name,
            "",
            "",
            action,
        );
        item.subtitle = None;
        item.icon = None;
        if let Some(details) = &self.published {
            AppOverride::between(&Details::from_path(&self.path), details).apply(&mut item);
        }
        item.categories
            .push(CategoryId::Standard(StandardCategory::Other));
        item.added_epoch_secs = self.added_epoch_secs;
        Some(item)
    }
}

pub fn validate_mime(mime: &str) -> Result<(), &'static str> {
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    match mime.split_once('/') {
        Some((kind, sub)) if valid(kind) && valid(sub) && kind != "x-scheme-handler" => Ok(()),
        _ => Err("Enter file types like image/png, separated by commas."),
    }
}

pub fn validate_executable(path: &Path) -> Result<(), &'static str> {
    let text = path.to_str().ok_or("Choose a file with a UTF-8 path.")?;
    if !path.is_absolute()
        || text.contains(char::is_control)
        || text.to_ascii_lowercase().ends_with(".desktop")
        || !path.is_file()
    {
        return Err("Choose one local executable file.");
    }
    let name = CString::new(text).map_err(|_| "Invalid file path.")?;
    // SAFETY: name is a valid, NUL-terminated path for the duration of access().
    if unsafe { libc::access(name.as_ptr(), libc::X_OK) } != 0 {
        return Err("This file is not marked as executable.");
    }
    Ok(())
}

pub fn check_new_executable(cfg: &LauncherConfig, path: &Path) -> Result<(), &'static str> {
    validate_executable(path)?;
    if cfg.shortcuts.values().any(|s| s.path == path) {
        return Err("This file already has a launcher shortcut.");
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub enum Source {
    Desktop {
        id: String,
        path: PathBuf,
    },
    Shortcut {
        id: String,
        path: PathBuf,
        original: PathBuf,
    },
    Add(PathBuf),
}

impl Source {
    pub fn existing(item: &LauncherItem, cfg: &LauncherConfig) -> Option<Self> {
        let id = item.id.clone();
        Some(if let Some(path) = &item.desktop_path {
            Self::Desktop {
                id,
                path: path.clone(),
            }
        } else {
            let path = cfg.shortcuts.get(&id)?.path.clone();
            Self::Shortcut {
                id,
                original: path.clone(),
                path,
            }
        })
    }

    pub fn defaults(&self, index: &LauncherIndex, cfg: &LauncherConfig) -> Result<Details, String> {
        match self {
            Self::Desktop { id, path } => index
                .apps
                .iter()
                .find(|a| a.desktop_id == *id && a.desktop_path == *path)
                .map(Details::from_app)
                .ok_or_else(|| "This desktop entry has changed. Reopen the editor.".into()),
            Self::Shortcut { id, path, .. } => Ok(cfg
                .shortcuts
                .get(id)
                .and_then(|s| s.published.clone())
                .unwrap_or_else(|| Details::from_path(path))),
            Self::Add(path) => Ok(Details::from_path(path)),
        }
    }

    pub fn save(
        &self,
        paths: &KansoLauncherPaths,
        cfg: &LauncherConfig,
        index: &LauncherIndex,
        details: &Details,
        edit_file: bool,
    ) -> Result<(), String> {
        self.save_with_types(paths, cfg, index, details, edit_file, None)
            .map(|_| ())
    }

    /// Return the stable ID on success. Omitting types preserves existing associations.
    pub fn save_with_types(
        &self,
        paths: &KansoLauncherPaths,
        cfg: &LauncherConfig,
        index: &LauncherIndex,
        details: &Details,
        edit_file: bool,
        publish_types: Option<Vec<String>>,
    ) -> Result<String, String> {
        details.validate()?;
        let mut base = self.defaults(index, cfg)?;
        let mut updated = cfg.clone();
        let id = match self {
            Self::Desktop { id, path } => {
                if edit_file {
                    crate::desktop_edit::save(
                        path,
                        &details.name,
                        &details.description,
                        &details.icon,
                    )?;
                    // Recompute the fallback after saving, e.g. when an empty
                    // Comment would otherwise expose a GenericName.
                    base = details.clone();
                    if base.description.is_empty() {
                        base.description = index
                            .apps
                            .iter()
                            .find(|a| a.desktop_id == *id)
                            .and_then(|a| a.generic_name.clone())
                            .unwrap_or_default();
                    }
                }
                id.clone()
            }
            Self::Shortcut { id, path, original } => {
                let shortcut = updated
                    .shortcuts
                    .get_mut(id)
                    .filter(|s| s.path == *original)
                    .ok_or("This shortcut has changed. Reopen the editor.")?;
                if path != original {
                    check_new_executable(cfg, path)?;
                    shortcut.path.clone_from(path);
                }
                id.clone()
            }
            Self::Add(path) => {
                check_new_executable(cfg, path)?;
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                let id = format!("executable:{:x}", now.as_nanos());
                updated.shortcuts.insert(
                    id.clone(),
                    Shortcut {
                        path: path.clone(),
                        added_epoch_secs: now.as_secs(),
                        published: None,
                        mime_types: Vec::new(),
                    },
                );
                id
            }
        };
        if edit_file && !matches!(self, Self::Desktop { .. }) {
            let shortcut = updated.shortcuts.get_mut(&id).ok_or("Missing shortcut.")?;
            shortcut.published = Some(details.clone());
            if let Some(types) = publish_types {
                for mime in &types {
                    validate_mime(mime)?;
                }
                shortcut.mime_types = types;
            }
            updated.app_overrides.remove(&id);
            publish(paths, cfg, &updated, &id)?;
            return Ok(id);
        }
        let changes = AppOverride::between(&base, details);
        if changes == AppOverride::default() {
            updated.app_overrides.remove(&id);
        } else {
            updated.app_overrides.insert(id.clone(), changes);
        }
        if &updated != cfg {
            save_launcher_config(paths, &updated).map_err(|err| {
                if edit_file {
                    format!("Desktop file saved. Could not update launcher preferences: {err}")
                } else {
                    format!("Could not save launcher preferences: {err}")
                }
            })?;
        }
        Ok(id)
    }

    pub fn remove(&self, paths: &KansoLauncherPaths, cfg: &LauncherConfig) -> Result<(), String> {
        let Self::Shortcut { id, original, .. } = self else {
            return Err("Only launcher shortcuts can be removed.".into());
        };
        let mut updated = cfg.clone();
        if !updated
            .shortcuts
            .remove(id)
            .is_some_and(|s| s.path == *original)
        {
            return Err("This shortcut has changed. Reopen the editor.".into());
        }
        unpin_app(&mut updated, id);
        updated.xwayland_apps.remove(id);
        updated.app_overrides.remove(id);
        if cfg.shortcuts[id].published.is_some() {
            return publish(paths, cfg, &updated, id);
        }
        save_launcher_config(paths, &updated)
            .map_err(|err| format!("Could not remove shortcut: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_launcher_config;
    use crate::desktop::resolve_desktop_action;
    use crate::pinned::{pin_app, resolve_installed_pins, PinnedBoardMetrics};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn overrides_follow_exact_id_across_reloads_without_changing_commands() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let dirs = paths.application_dirs();
        fs::create_dir_all(&dirs[0]).unwrap();
        let path = dirs[0].join("app.desktop");
        let raw = "[Desktop Entry]\nType=Application\nName=Zephyr\nGenericName=Browser\nExec=example %c %i\nIcon=original\nActions=new-window;\n[Desktop Action new-window]\nExec=example --new %i %c\n";
        fs::write(&path, raw).unwrap();
        fs::write(dirs[0].join("App.desktop"), raw).unwrap();
        let mut cfg = LauncherConfig::default();
        let index = LauncherIndex::build(&dirs, &cfg);
        let app = index.items.iter().find(|i| i.id == "app.desktop").unwrap();
        let source = Source::existing(app, &cfg).unwrap();
        let original = source.defaults(&index, &cfg).unwrap();
        let details = Details {
            name: "Atlas".into(),
            icon: "custom".into(),
            description: String::new(),
        };
        source.save(&paths, &cfg, &index, &details, false).unwrap();
        cfg = load_launcher_config(&paths);
        let updated = LauncherIndex::build(&dirs, &cfg);
        let renamed = &updated.items[0];
        assert_eq!(renamed.title, "Atlas");
        assert_eq!(renamed.subtitle, None);
        assert_eq!(renamed.icon.as_deref(), Some("custom"));
        assert_eq!(updated.items[1].title, "Zephyr");
        assert_eq!(updated.search("atlas")[0].id, app.id);
        assert_eq!(updated.search("zephyr").len(), 2);
        assert_eq!(app.action, renamed.action);
        assert_eq!(
            resolve_desktop_action(renamed, "new-window")
                .unwrap()
                .action,
            resolve_desktop_action(app, "new-window").unwrap().action
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);

        source
            .save(&paths, &cfg, &updated, &original, false)
            .unwrap();
        cfg = load_launcher_config(&paths);
        assert!(cfg.app_overrides.is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);

        let mut changed = original.clone();
        changed.name = "Only name".into();
        source.save(&paths, &cfg, &index, &changed, false).unwrap();
        cfg = load_launcher_config(&paths);
        fs::write(&path, raw.replace("Icon=original", "Icon=new-package-icon")).unwrap();
        let updated = LauncherIndex::build(&dirs, &cfg);
        assert_eq!(updated.items[0].icon.as_deref(), Some("new-package-icon"));
        source.save(&paths, &cfg, &updated, &details, true).unwrap();
        let saved = LauncherIndex::build(&dirs, &load_launcher_config(&paths));
        assert_eq!(saved.items[0].subtitle, None);
        assert_eq!(saved.items[0].title, "Atlas");
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("Name=Atlas\nIcon=custom\n"));
    }

    #[test]
    fn shortcuts_validate_again_on_confirm_and_keep_literal_paths_and_pins() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let file = home.path().join("L'été $HOME; %U 日");
        let source = Source::Add(file.clone());
        let mut cfg = LauncherConfig::default();
        let index = LauncherIndex::build(&paths.application_dirs(), &cfg);
        let details = Details {
            name: "Test shortcut".into(),
            description: "Search phrase".into(),
            icon: "test-icon".into(),
        };
        for invalid in [
            home.path(),
            Path::new("local"),
            &file,
            Path::new("/dev/null"),
        ] {
            assert!(validate_executable(invalid).is_err());
        }
        fs::write(&file, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        let desktop = home.path().join("test.DESKTOP");
        fs::hard_link(&file, &desktop).unwrap();
        assert!(validate_executable(&desktop).is_err());
        validate_executable(&file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(source.save(&paths, &cfg, &index, &details, false).is_err());
        assert!(!paths.launcher_config().exists());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        source.save(&paths, &cfg, &index, &details, false).unwrap();
        assert!(!paths.application_dirs()[0].exists());
        cfg = load_launcher_config(&paths);
        let index = LauncherIndex::build(&paths.application_dirs(), &cfg);
        assert_eq!(index.items.len(), 1);
        let item = &index.items[0];
        assert_eq!(item.title, details.name);
        assert!(item.desktop_path.is_none());
        assert!(
            matches!(&item.action, LaunchAction::ExecCommand{argv,..} if argv == &[file.to_str().unwrap()])
        );
        assert_eq!(index.search("phrase")[0].id, item.id);
        assert_eq!(index.categorized_apps_sections()[0].items[0], *item);
        assert!(source.save(&paths, &cfg, &index, &details, false).is_err());
        let metrics = PinnedBoardMetrics::for_launcher(&cfg);
        assert!(pin_app(&mut cfg, &item.id, metrics));
        assert_eq!(resolve_installed_pins(&cfg.pinned_items, &index).len(), 1);
        cfg.xwayland_apps.insert(item.id.clone());
        Source::existing(item, &cfg)
            .unwrap()
            .remove(&paths, &cfg)
            .unwrap();
        cfg = load_launcher_config(&paths);
        assert!(cfg.shortcuts.is_empty() && cfg.pinned_items.is_empty());
        assert!(cfg.xwayland_apps.is_empty() && cfg.app_overrides.is_empty());
        assert!(file.is_file());
    }

    #[test]
    fn file_support_is_opt_in_and_upgrades_old_shortcuts_in_place() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let binary = home.path().join("Paint %F");
        fs::copy("/usr/bin/true", &binary).unwrap();
        let source = Source::Add(binary);
        let cfg = LauncherConfig::default();
        let index = LauncherIndex::build(&paths.application_dirs(), &cfg);
        let details = source.defaults(&index, &cfg).unwrap();
        source.save(&paths, &cfg, &index, &details, true).unwrap();
        let cfg = load_launcher_config(&paths);
        let id = cfg.shortcuts.keys().next().unwrap();
        let desktop = shortcut_desktop_path(&paths, id).unwrap();
        let original = fs::read_to_string(&desktop).unwrap();
        assert!(original.contains(&format!("launch -- {id}\n")));
        let index = LauncherIndex::build(&paths.application_dirs(), &cfg);
        let source = Source::existing(&index.items[0], &cfg).unwrap();
        for bad in [
            "image/png;foo",
            "image/png\nExec=bad",
            "image/*",
            "x-scheme-handler/http",
            "/png",
        ] {
            assert!(source
                .save_with_types(&paths, &cfg, &index, &details, true, Some(vec![bad.into()]))
                .is_err());
            assert_eq!(fs::read_to_string(&desktop).unwrap(), original);
        }
        let types = vec!["image/png".to_owned(), "image/svg+xml".to_owned()];
        assert_eq!(
            &source
                .save_with_types(&paths, &cfg, &index, &details, true, Some(types.clone()))
                .unwrap(),
            id
        );
        let cfg = load_launcher_config(&paths);
        assert_eq!(cfg.shortcuts.len(), 1);
        assert_eq!(cfg.shortcuts[id].mime_types, types);
        assert!(fs::read_to_string(&desktop).unwrap().contains(&format!(
            "launch -- {id} %F\nMimeType=image/png;image/svg+xml;\n"
        )));
        source
            .save_with_types(&paths, &cfg, &index, &details, true, Some(vec![]))
            .unwrap();
        assert_eq!(fs::read_to_string(desktop).unwrap(), original);
    }

    #[test]
    fn optional_desktop_file_tracks_the_same_shortcut_and_protects_external_changes() {
        let home = tempfile::tempdir().unwrap();
        let paths = KansoLauncherPaths::new(Some(home.path().into()));
        let binary = home.path().join("App %U $HOME");
        fs::copy("/usr/bin/true", &binary).unwrap();
        let details = Details {
            name: "Published".into(),
            description: "App".into(),
            icon: "folder".into(),
        };
        let cfg = LauncherConfig::default();
        let index = LauncherIndex::build(&paths.application_dirs(), &cfg);
        Source::Add(binary.clone())
            .save(&paths, &cfg, &index, &details, true)
            .unwrap();
        let mut cfg = load_launcher_config(&paths);
        let id = cfg.shortcuts.keys().next().unwrap().clone();
        assert!(shortcut_desktop_path(&paths, "executable:../bad").is_err());
        let desktop = shortcut_desktop_path(&paths, &id).unwrap();
        let raw = fs::read_to_string(&desktop).unwrap();
        assert!(raw.contains(&format!("Exec=kanso-launcher launch -- {id}")));
        assert!(!raw.contains("$HOME"));
        let mut tracker = crate::relocation::ShortcutTracker::default();
        tracker.refresh(&paths, &mut cfg);
        fs::rename(&binary, home.path().join("Moved")).unwrap();
        assert!(tracker.refresh(&paths, &mut cfg));
        let index = LauncherIndex::build(&paths.application_dirs(), &cfg);
        assert_eq!(index.items.len(), 1);
        let source = Source::existing(&index.items[0], &cfg).unwrap();
        assert_eq!(source.defaults(&index, &cfg).unwrap(), details);
        let edited = Details {
            name: "Edited".into(),
            ..details
        };
        source.save(&paths, &cfg, &index, &edited, false).unwrap();
        assert_eq!(fs::read_to_string(&desktop).unwrap(), raw);
        let cfg = load_launcher_config(&paths);
        source.save(&paths, &cfg, &index, &edited, true).unwrap();
        let cfg = load_launcher_config(&paths);
        assert!(cfg.app_overrides.is_empty());
        let saved = fs::read_to_string(&desktop).unwrap();
        assert!(saved.contains("Name=Edited"));
        let customized = format!("{saved}Terminal=true\n");
        fs::write(&desktop, &customized).unwrap();
        assert!(source.save(&paths, &cfg, &index, &edited, true).is_err());
        assert!(source.remove(&paths, &cfg).is_err());
        assert_eq!(fs::read_to_string(&desktop).unwrap(), customized);
        fs::write(&desktop, &saved).unwrap();
        source.remove(&paths, &cfg).unwrap();
        assert!(!desktop.exists());
        assert!(home.path().join("Moved").exists());
    }
}

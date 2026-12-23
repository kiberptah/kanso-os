//! Read-only preview inputs. No GTK, session bus or audio dependency.
pub mod calendar;
pub mod content;
pub mod feedback;
pub mod gradients;
pub mod specialized;
pub mod storage;
pub mod windows;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Dark,
    Light,
}

impl Mode {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];
    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

pub struct Sources {
    pub base: PathBuf,
    pub user: PathBuf,
    pub extra: Option<PathBuf>,
}

fn read(path: &Path, optional: bool) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(contents),
        Err(e) if optional && e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{} — {e}", path.display())),
    }
}

impl Sources {
    pub fn initial_mode(&self) -> Mode {
        match fs::read_to_string(self.user.join("theme-state")) {
            Ok(mode) if mode.trim() == "light" => Mode::Light,
            _ => Mode::Dark,
        }
    }

    pub fn theme(&self, mode: Mode) -> Result<String, String> {
        let tokens = format!("tokens-{}.css", mode.name());
        let mut css = read(&self.base.join(&tokens), false)?;
        css.push('\n');
        css.push_str(&read(&self.user.join(&tokens), true)?);
        for name in ["typography.css", "extruded.css", "geometry.css"] {
            css.push('\n');
            let local = read(&self.user.join(name), true)?;
            if local.trim().is_empty() {
                css.push_str(&read(&self.base.join(name), false)?);
            } else {
                css.push_str(&local);
            }
        }
        Ok(css)
    }

    pub fn extra_css(&self) -> Result<String, String> {
        self.extra
            .as_ref()
            .map_or_else(|| Ok(String::new()), |p| read(p, false))
    }
}

/// Check the contract even on build machines without an active display.
/// GTK remains authoritative for CSS syntax when loading the preview.
pub fn check(theme: &str, components: &str) -> Result<(), String> {
    for class in [".kanso-body", ".kanso-page-title", ".kanso-extruded"] {
        if !theme.contains(class) {
            return Err(format!("Missing shared rule {class}"));
        }
    }
    let defined: std::collections::HashSet<_> = theme
        .lines()
        .filter_map(|line| line.trim().strip_prefix("@define-color "))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    for token in components.split('@').skip(1) {
        let role = token
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap();
        let palette =
            role.starts_with("kanso_") || matches!(role, "window_bg_color" | "popover_bg_color");
        if palette && !defined.contains(role) {
            return Err(format!("Missing color @{role}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_palettes_cover_the_gallery() {
        let base = std::env::var_os("KANSO_STUDIO_TEST_THEME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../configs/skel/.config/kanso")
            });
        let s = Sources {
            user: base.join("missing-user"),
            base,
            extra: None,
        };
        let css = concat!(
            include_str!("../../../../kanso-ui/src/components.css"),
            include_str!("../../../../kanso-ui/src/components-dark.css"),
            include_str!("../../kanso-studio-ui/src/studio.css")
        );
        for mode in Mode::ALL {
            let theme = s.theme(mode).unwrap();
            check(&theme, css).unwrap();
            assert!(check(&theme, "@kanso_misspelled;").is_err());
            for name in ["window_bg_color", "popover_bg_color"] {
                let incomplete = theme.replace(name, "missing");
                assert!(check(&incomplete, css).unwrap_err().contains(name));
            }
        }
    }

    #[test]
    fn partial_user_palette_wins_and_missing_experiment_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("base");
        fs::create_dir(&base).unwrap();
        let s = Sources {
            base,
            user: root.path().into(),
            extra: Some(root.path().join("missing.css")),
        };
        assert_eq!(s.initial_mode(), Mode::Dark);
        assert!(s.theme(Mode::Dark).is_err());
        fs::write(s.user.join("theme-state"), "light\n").unwrap();
        assert_eq!(s.initial_mode(), Mode::Light);
        for name in [
            "tokens-light.css",
            "typography.css",
            "extruded.css",
            "geometry.css",
        ] {
            fs::write(s.base.join(name), name).unwrap();
        }
        fs::write(s.user.join("tokens-light.css"), "override").unwrap();
        assert!(s
            .theme(Mode::Light)
            .unwrap()
            .starts_with("tokens-light.css\noverride\n"));
        assert!(s.extra_css().unwrap_err().contains("missing.css"));
    }
}

//! INI parsers for `.flatpakref`, `.flatpakrepo`, and Flatpak metadata/permissions files.

use crate::format::{is_valid_app_id, is_valid_remote_name, slugify_remote_name};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub type IniSections = BTreeMap<String, BTreeMap<String, String>>;

/// Parses an INI/keyfile document into `section -> (key -> value)`.
pub fn parse_ini(raw: &str) -> IniSections {
    let mut sections: IniSections = BTreeMap::new();
    let mut current: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
            let name = trimmed[1..trimmed.len() - 1].trim().to_string();
            sections.entry(name.clone()).or_default();
            current = Some(name);
            continue;
        }
        if let (Some(sec), Some((k, v))) = (current.as_ref(), trimmed.split_once('=')) {
            let key = k.trim();
            if !key.is_empty() {
                sections
                    .entry(sec.clone())
                    .or_default()
                    .insert(key.to_string(), v.trim().to_string());
            }
        }
    }

    sections
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakRefDescriptor {
    pub app_id: String,
    pub branch: String,
    pub title: Option<String>,
    pub comment: Option<String>,
    pub description: Option<String>,
    pub url: String,
    pub suggest_remote_name: Option<String>,
    pub runtime_repo: Option<String>,
    pub icon_url: Option<String>,
    pub homepage: Option<String>,
    pub is_runtime: bool,
    pub has_gpg_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakRepoDescriptor {
    pub suggested_name: String,
    pub title: String,
    pub url: String,
    pub homepage: Option<String>,
    pub comment: Option<String>,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub default_branch: Option<String>,
    pub has_gpg_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DescriptorFile {
    Ref(FlatpakRefDescriptor),
    Repo(FlatpakRepoDescriptor),
}

/// Parses a `.flatpakref` or `.flatpakrepo` INI text into a strongly typed descriptor.
pub fn parse_descriptor(raw: &str, source_hint: Option<&Path>) -> Result<DescriptorFile, String> {
    let sections = parse_ini(raw);
    if let Some(sec) = sections.get("Flatpak Ref") {
        return Ok(DescriptorFile::Ref(parse_ref_section(sec)?));
    }
    if let Some(sec) = sections.get("Flatpak Repo") {
        return Ok(DescriptorFile::Repo(parse_repo_section(sec, source_hint)?));
    }
    Err("File is neither a valid [Flatpak Ref] nor [Flatpak Repo] descriptor.".to_string())
}

pub fn parse_flatpakref(raw: &str) -> Result<FlatpakRefDescriptor, String> {
    let sections = parse_ini(raw);
    let sec = sections
        .get("Flatpak Ref")
        .ok_or_else(|| "Missing [Flatpak Ref] section in .flatpakref file.".to_string())?;
    parse_ref_section(sec)
}

pub fn parse_flatpakrepo(
    raw: &str,
    source_hint: Option<&Path>,
) -> Result<FlatpakRepoDescriptor, String> {
    let sections = parse_ini(raw);
    let sec = sections
        .get("Flatpak Repo")
        .ok_or_else(|| "Missing [Flatpak Repo] section in .flatpakrepo file.".to_string())?;
    parse_repo_section(sec, source_hint)
}

fn non_empty(sec: &BTreeMap<String, String>, key: &str) -> Option<String> {
    sec.get(key)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn parse_ref_section(sec: &BTreeMap<String, String>) -> Result<FlatpakRefDescriptor, String> {
    let app_id = non_empty(sec, "Name")
        .ok_or_else(|| "Missing required 'Name=' in [Flatpak Ref].".to_string())?;
    if !is_valid_app_id(&app_id) {
        return Err(format!(
            "Invalid application ID in [Flatpak Ref]: '{app_id}'"
        ));
    }

    let url = non_empty(sec, "Url")
        .ok_or_else(|| "Missing required 'Url=' in [Flatpak Ref].".to_string())?;
    let branch = non_empty(sec, "Branch").unwrap_or_else(|| "stable".to_string());
    let suggest_remote_name =
        non_empty(sec, "SuggestRemoteName").filter(|r| is_valid_remote_name(r));
    let is_runtime = non_empty(sec, "IsRuntime")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false);
    let has_gpg_key = non_empty(sec, "GPGKey").is_some();

    Ok(FlatpakRefDescriptor {
        app_id,
        branch,
        title: non_empty(sec, "Title"),
        comment: non_empty(sec, "Comment"),
        description: non_empty(sec, "Description"),
        url,
        suggest_remote_name,
        runtime_repo: non_empty(sec, "RuntimeRepo"),
        icon_url: non_empty(sec, "Icon"),
        homepage: non_empty(sec, "Homepage"),
        is_runtime,
        has_gpg_key,
    })
}

fn parse_repo_section(
    sec: &BTreeMap<String, String>,
    source_hint: Option<&Path>,
) -> Result<FlatpakRepoDescriptor, String> {
    let url = non_empty(sec, "Url")
        .ok_or_else(|| "Missing required 'Url=' in [Flatpak Repo].".to_string())?;
    let title = non_empty(sec, "Title").unwrap_or_else(|| url.clone());

    let suggested_name = source_hint
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(slugify_remote_name)
        .filter(|n| is_valid_remote_name(n) && n != "custom-remote")
        .unwrap_or_else(|| slugify_remote_name(&title));

    Ok(FlatpakRepoDescriptor {
        suggested_name,
        title,
        url,
        homepage: non_empty(sec, "Homepage"),
        comment: non_empty(sec, "Comment"),
        description: non_empty(sec, "Description"),
        icon_url: non_empty(sec, "Icon"),
        default_branch: non_empty(sec, "DefaultBranch"),
        has_gpg_key: non_empty(sec, "GPGKey").is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_flathub_flatpakref() {
        let sample = r#"
[Flatpak Ref]
Name=com.discordapp.Discord
Branch=stable
Title=com.discordapp.Discord from flathub
IsRuntime=false
Url=https://dl.flathub.org/repo/
SuggestRemoteName=flathub
GPGKey=mQINBFlD2sABEA==
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
"#;
        let parsed = parse_flatpakref(sample).expect("parse flatpakref");
        assert_eq!(parsed.app_id, "com.discordapp.Discord");
        assert_eq!(parsed.branch, "stable");
        assert_eq!(parsed.suggest_remote_name.as_deref(), Some("flathub"));
        assert!(!parsed.is_runtime);
        assert!(parsed.has_gpg_key);
    }

    #[test]
    fn parses_flatpakrepo_and_infers_name() {
        let sample = r#"
[Flatpak Repo]
Title=Flathub Beta
Url=https://dl.flathub.org/beta-repo/
Homepage=https://flathub.org/
Comment=Beta builds from Flathub
Icon=https://dl.flathub.org/repo/logo.svg
GPGKey=mQINBFlD2sABEA==
"#;
        let parsed = parse_flatpakrepo(sample, Some(Path::new("/tmp/flathub-beta.flatpakrepo")))
            .expect("parse flatpakrepo");
        assert_eq!(parsed.suggested_name, "flathub-beta");
        assert_eq!(parsed.title, "Flathub Beta");
        assert!(parsed.has_gpg_key);
    }

    #[test]
    fn rejects_invalid_descriptor() {
        assert!(parse_descriptor("<html>not ini</html>", None).is_err());
        assert!(parse_flatpakref("[Flatpak Ref]\nName=../bad\nUrl=https://example.org\n").is_err());
    }
}

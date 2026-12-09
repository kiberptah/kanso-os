//! Unified target resolution, safe pre-install inspection, and install/uninstall execution.
//!
//! Handles `.flatpakref`, `.flatpak` bundles, `.flatpakrepo`, `flatpak+https://`, `appstream://`,
//! `file://`, and bare reverse-DNS application IDs through one consistent pipeline.

use crate::bundle::{has_flatpak_bundle_magic, inspect_bundle};
use crate::flathub::{
    fetch_flathub_app_info, fetch_https_descriptor, fetch_https_icon, FlathubVerification,
};
use crate::format::{
    detect_image_format, format_bytes, is_flathub_url, is_valid_app_id, parse_appstream_uri,
    parse_file_uri, parse_flatpak_https_uri, pretty_name_from_app_id, LoadedIcon,
};
use crate::ini::{parse_descriptor, DescriptorFile, FlatpakRefDescriptor, FlatpakRepoDescriptor};
use crate::manager::{
    default_install_scope, ensure_flathub_remote_for_scope,
    ensure_flatpak_preset_languages_for_scope, find_installed_app, find_matching_remote,
    list_remotes, query_remote_info, run_flatpak_with_pty, CancelHandle, InstallScope,
    InstalledApp, ProgressUpdate,
};
use crate::paths::KansoFlatpakPaths;
use crate::permissions::{analyze_permissions_ini, SandboxSummary};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    FlatpakRefFile,
    FlatpakBundleFile,
    FlatpakRepoFile,
    FlatpakHttpsRef,
    FlatpakHttpsRepo,
    AppStreamLink,
    RemoteAppId,
}

impl TargetKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::FlatpakRefFile => "Flatpak Ref",
            Self::FlatpakBundleFile => "Flatpak Bundle",
            Self::FlatpakRepoFile => "Flatpak Repository",
            Self::FlatpakHttpsRef => "Flathub / Flatpak Link",
            Self::FlatpakHttpsRepo => "Flatpak Repository Link",
            Self::AppStreamLink => "AppStream Link",
            Self::RemoteAppId => "Flatpak App",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InspectOptions {
    pub offline: bool,
}

/// How the underlying `flatpak` transaction should install an `InspectedApp`.
#[derive(Debug, Clone)]
pub enum AppInstallSource {
    /// Local `.flatpakref` file (either user-supplied or persisted temp file from `flatpak+https://`).
    RefFile(PathBuf),
    /// Local `.flatpak` single-file bundle.
    BundleFile(PathBuf),
    /// Configured remote + app ID + branch (e.g., `appstream://com.discordapp.Discord`).
    RemoteRef {
        remote: String,
        app_id: String,
        branch: Option<String>,
    },
}

#[derive(Debug)]
pub struct InspectedApp {
    pub kind: TargetKind,
    pub raw_input: String,
    pub source_label: String,
    pub app_id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub branch: String,
    pub summary: Option<String>,
    pub developer_name: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub remote_name: String,
    pub remote_url: Option<String>,
    pub remote_configured: bool,
    pub verification: Option<FlathubVerification>,
    pub download_size: Option<String>,
    pub installed_size: Option<String>,
    pub bundle_file_size_bytes: Option<u64>,
    pub runtime: Option<String>,
    pub is_runtime: bool,
    pub has_gpg_key: bool,
    pub sandbox: SandboxSummary,
    pub existing_install: Option<InstalledApp>,
    pub preferred_scope: InstallScope,
    pub icon: Option<LoadedIcon>,
    pub install_source: AppInstallSource,
    /// Keeps any downloaded `flatpak+https://` temporary descriptor alive until install completes.
    #[doc(hidden)]
    pub temp_guard: Option<NamedTempFile>,
}

#[derive(Debug)]
pub struct InspectedRepo {
    pub kind: TargetKind,
    pub raw_input: String,
    pub source_label: String,
    pub remote_name: String,
    pub title: String,
    pub url: String,
    pub homepage: Option<String>,
    pub comment: Option<String>,
    pub description: Option<String>,
    pub default_branch: Option<String>,
    pub has_gpg_key: bool,
    pub configured_scopes: Vec<InstallScope>,
    pub preferred_scope: InstallScope,
    pub icon: Option<LoadedIcon>,
    pub repo_file_path: PathBuf,
    #[doc(hidden)]
    pub temp_guard: Option<NamedTempFile>,
}

#[derive(Debug)]
pub enum InspectedTarget {
    App(Box<InspectedApp>),
    Repo(Box<InspectedRepo>),
}

/// Serializable summary for `kanso-flatpak inspect --json`.
#[derive(Debug, Serialize)]
#[serde(tag = "target_type", rename_all = "snake_case")]
pub enum InspectedTargetJson<'a> {
    App {
        kind: TargetKind,
        raw_input: &'a str,
        app_id: &'a str,
        display_name: &'a str,
        version: Option<&'a str>,
        branch: &'a str,
        summary: Option<&'a str>,
        developer_name: Option<&'a str>,
        license: Option<&'a str>,
        homepage: Option<&'a str>,
        remote_name: &'a str,
        remote_url: Option<&'a str>,
        remote_configured: bool,
        verification: Option<&'a FlathubVerification>,
        download_size: Option<&'a str>,
        installed_size: Option<&'a str>,
        bundle_file_size_bytes: Option<u64>,
        runtime: Option<&'a str>,
        has_gpg_key: bool,
        sandbox: &'a SandboxSummary,
        existing_install: Option<&'a InstalledApp>,
        preferred_scope: InstallScope,
        has_icon: bool,
        icon_source: Option<&'a str>,
    },
    Repo {
        kind: TargetKind,
        raw_input: &'a str,
        remote_name: &'a str,
        title: &'a str,
        url: &'a str,
        homepage: Option<&'a str>,
        comment: Option<&'a str>,
        description: Option<&'a str>,
        default_branch: Option<&'a str>,
        has_gpg_key: bool,
        configured_scopes: &'a [InstallScope],
        preferred_scope: InstallScope,
        has_icon: bool,
    },
}

impl InspectedTarget {
    pub fn to_json_view(&self) -> InspectedTargetJson<'_> {
        match self {
            Self::App(app) => InspectedTargetJson::App {
                kind: app.kind,
                raw_input: &app.raw_input,
                app_id: &app.app_id,
                display_name: &app.display_name,
                version: app.version.as_deref(),
                branch: &app.branch,
                summary: app.summary.as_deref(),
                developer_name: app.developer_name.as_deref(),
                license: app.license.as_deref(),
                homepage: app.homepage.as_deref(),
                remote_name: &app.remote_name,
                remote_url: app.remote_url.as_deref(),
                remote_configured: app.remote_configured,
                verification: app.verification.as_ref(),
                download_size: app.download_size.as_deref(),
                installed_size: app.installed_size.as_deref(),
                bundle_file_size_bytes: app.bundle_file_size_bytes,
                runtime: app.runtime.as_deref(),
                has_gpg_key: app.has_gpg_key,
                sandbox: &app.sandbox,
                existing_install: app.existing_install.as_ref(),
                preferred_scope: app.preferred_scope,
                has_icon: app.icon.is_some(),
                icon_source: app.icon.as_ref().map(|i| i.source.as_str()),
            },
            Self::Repo(repo) => InspectedTargetJson::Repo {
                kind: repo.kind,
                raw_input: &repo.raw_input,
                remote_name: &repo.remote_name,
                title: &repo.title,
                url: &repo.url,
                homepage: repo.homepage.as_deref(),
                comment: repo.comment.as_deref(),
                description: repo.description.as_deref(),
                default_branch: repo.default_branch.as_deref(),
                has_gpg_key: repo.has_gpg_key,
                configured_scopes: &repo.configured_scopes,
                preferred_scope: repo.preferred_scope,
                has_icon: repo.icon.is_some(),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct InitialHint {
    pub title: String,
    pub subtitle: String,
    pub meta_subtle: String,
    pub app_id: Option<String>,
    pub is_repo: bool,
    pub icon: Option<LoadedIcon>,
}

/// Computes an immediate (<1ms, zero-network) display hint from a raw file path or URI
/// so the unified installer window shows the app's name and cached icon on frame 1 while inspecting.
pub fn initial_hint_for_input(paths: &KansoFlatpakPaths, raw_input: &str) -> InitialHint {
    let trimmed = raw_input.trim();
    let lower = trimmed.to_ascii_lowercase();

    if lower.starts_with("appstream:") {
        if let Ok(app_id) = parse_appstream_uri(trimmed) {
            let icon = load_local_icon(paths, Some("flathub"), &app_id);
            return InitialHint {
                title: pretty_name_from_app_id(&app_id),
                subtitle: "Looking up app details…".to_string(),
                meta_subtle: format!("{app_id}  ·  AppStream Link"),
                app_id: Some(app_id),
                is_repo: false,
                icon,
            };
        }
    }

    if lower.starts_with("flatpak+") {
        if let Ok(https_url) = parse_flatpak_https_uri(trimmed) {
            let is_flathub = is_flathub_url(&https_url);
            let file_part = https_url
                .rsplit('/')
                .next()
                .and_then(|s| s.split(['?', '#']).next())
                .unwrap_or("");
            let is_repo = file_part.to_ascii_lowercase().ends_with(".flatpakrepo");
            let stem = file_part
                .strip_suffix(".flatpakref")
                .or_else(|| file_part.strip_suffix(".flatpakrepo"))
                .or_else(|| file_part.strip_suffix(".flatpak"))
                .unwrap_or(file_part);

            if is_repo {
                let title = prettify_stem(stem);
                return InitialHint {
                    title,
                    subtitle: if is_flathub {
                        "Fetching repository from Flathub…".to_string()
                    } else {
                        "Fetching repository details…".to_string()
                    },
                    meta_subtle: file_part.to_string(),
                    app_id: None,
                    is_repo: true,
                    icon: None,
                };
            }

            let app_id = is_valid_app_id(stem).then(|| stem.to_string());
            let title = app_id
                .as_deref()
                .map(pretty_name_from_app_id)
                .unwrap_or_else(|| prettify_stem(stem));
            let icon = app_id
                .as_deref()
                .and_then(|id| load_local_icon(paths, is_flathub.then_some("flathub"), id));
            return InitialHint {
                title,
                subtitle: if is_flathub {
                    "Fetching details from Flathub…".to_string()
                } else {
                    "Fetching app details…".to_string()
                },
                meta_subtle: if is_flathub {
                    format!("{file_part}  ·  Flathub")
                } else {
                    file_part.to_string()
                },
                app_id,
                is_repo: false,
                icon,
            };
        }
    }

    let local_path = if lower.starts_with("file://") {
        parse_file_uri(trimmed).unwrap_or_else(|| PathBuf::from(trimmed))
    } else {
        PathBuf::from(trimmed)
    };
    let file_name = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(trimmed);
    let file_lower = file_name.to_ascii_lowercase();
    let is_repo = file_lower.ends_with(".flatpakrepo");
    let stem = file_name
        .strip_suffix(".flatpakref")
        .or_else(|| file_name.strip_suffix(".flatpakrepo"))
        .or_else(|| file_name.strip_suffix(".flatpak"))
        .unwrap_or(file_name);

    let app_id = (!is_repo && is_valid_app_id(stem)).then(|| stem.to_string());
    let title = app_id
        .as_deref()
        .map(pretty_name_from_app_id)
        .unwrap_or_else(|| prettify_stem(stem));
    let icon = app_id
        .as_deref()
        .and_then(|id| load_local_icon(paths, Some("flathub"), id));
    let subtitle = if is_repo {
        "Inspecting Flatpak repository…".to_string()
    } else if file_lower.ends_with(".flatpak") {
        "Inspecting Flatpak bundle…".to_string()
    } else {
        "Inspecting Flatpak…".to_string()
    };

    InitialHint {
        title,
        subtitle,
        meta_subtle: file_name.to_string(),
        app_id,
        is_repo,
        icon,
    }
}

fn prettify_stem(stem: &str) -> String {
    let cleaned = stem.trim().replace(['_', '-'], " ");
    let mut words = Vec::new();
    for w in cleaned.split_whitespace() {
        let mut chars = w.chars();
        match chars.next() {
            Some(first) if first.is_ascii_lowercase() => {
                words.push(format!("{}{}", first.to_ascii_uppercase(), chars.as_str()));
            }
            Some(_) => words.push(w.to_string()),
            None => {}
        }
    }
    if words.is_empty() {
        "Flatpak".to_string()
    } else {
        words.join(" ")
    }
}

/// Inspects any supported Flatpak file, URI (`flatpak+https://`, `appstream://`, `file://`),
/// or reverse-DNS application ID safely without installing or executing anything.
pub fn inspect_target(
    paths: &KansoFlatpakPaths,
    raw_input: &str,
    opts: InspectOptions,
) -> Result<InspectedTarget, String> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Err("No Flatpak file or link provided.".to_string());
    }

    let lower = trimmed.to_ascii_lowercase();

    // 1. `flatpak+https://...` (or blocked `flatpak+http://...`)
    if lower.starts_with("flatpak+") {
        let https_url = parse_flatpak_https_uri(trimmed)?;
        if opts.offline {
            return Err("Cannot resolve flatpak+https:// link in --offline mode.".to_string());
        }
        let body = fetch_https_descriptor(&https_url)?;
        let url_filename = https_url
            .rsplit('/')
            .next()
            .and_then(|s| s.split(['?', '#']).next())
            .filter(|s| !s.is_empty());
        let hint_path = url_filename.map(PathBuf::from);
        let descriptor = parse_descriptor(&body, hint_path.as_deref())?;

        // Persist validated descriptor to a temp file so `flatpak install --from` / `remote-add --from` can consume it cleanly.
        let suffix = match descriptor {
            DescriptorFile::Ref(_) => ".flatpakref",
            DescriptorFile::Repo(_) => ".flatpakrepo",
        };
        let mut tmp = tempfile::Builder::new()
            .prefix("kanso-flatpak-")
            .suffix(suffix)
            .tempfile()
            .map_err(|e| format!("Failed to create temporary descriptor file: {e}"))?;
        tmp.write_all(body.as_bytes())
            .and_then(|_| tmp.flush())
            .map_err(|e| format!("Failed writing temporary descriptor: {e}"))?;
        let tmp_path = tmp.path().to_path_buf();

        return match descriptor {
            DescriptorFile::Ref(ref_desc) => inspect_ref_descriptor(
                paths,
                TargetKind::FlatpakHttpsRef,
                trimmed,
                url_filename.unwrap_or(&https_url),
                ref_desc,
                tmp_path,
                Some(tmp),
                opts,
            ),
            DescriptorFile::Repo(repo_desc) => inspect_repo_descriptor(
                TargetKind::FlatpakHttpsRepo,
                trimmed,
                url_filename.unwrap_or(&https_url),
                repo_desc,
                tmp_path,
                Some(tmp),
                opts,
            ),
        };
    }

    // 2. `appstream://...` or `appstream:...`
    if lower.starts_with("appstream:") {
        let app_id = parse_appstream_uri(trimmed)?;
        return match inspect_remote_app_id(paths, TargetKind::AppStreamLink, trimmed, &app_id, opts)
        {
            Ok(res) => Ok(res),
            Err(err) => {
                // Legacy AppStream component IDs sometimes append `.desktop` (e.g. `com.foo.Bar.desktop`).
                // Retry once without the trailing `.desktop` if that still forms a valid reverse-DNS ID.
                if let Some(stripped) = app_id.strip_suffix(".desktop") {
                    if stripped.split('.').count() >= 3 && is_valid_app_id(stripped) {
                        if let Ok(res) = inspect_remote_app_id(
                            paths,
                            TargetKind::AppStreamLink,
                            trimmed,
                            stripped,
                            opts,
                        ) {
                            return Ok(res);
                        }
                    }
                }
                Err(err)
            }
        };
    }

    // 3. `file://...` URI -> local path
    let local_path = if lower.starts_with("file://") {
        parse_file_uri(trimmed).ok_or_else(|| format!("Malformed file:// URI: '{trimmed}'"))?
    } else {
        PathBuf::from(trimmed)
    };

    // 4. Existing local file (`.flatpak`, `.flatpakref`, `.flatpakrepo`)
    if local_path.is_file() {
        return inspect_local_file(paths, trimmed, &local_path, opts);
    }

    // 5. Fallback: bare reverse-DNS application ID (e.g. CLI `kanso-flatpak inspect com.discordapp.Discord`)
    if is_valid_app_id(trimmed) {
        return inspect_remote_app_id(paths, TargetKind::RemoteAppId, trimmed, trimmed, opts);
    }

    Err(format!("Flatpak file or link not found: '{trimmed}'"))
}

fn inspect_local_file(
    paths: &KansoFlatpakPaths,
    raw_input: &str,
    path: &Path,
    opts: InspectOptions,
) -> Result<InspectedTarget, String> {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("flatpak")
        .to_string();

    // Detect single-file `.flatpak` bundle by magic bytes first (works even if renamed)
    if has_flatpak_bundle_magic(path) {
        return inspect_bundle_file(paths, raw_input, path, &file_name);
    }

    let meta = fs::metadata(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if meta.len() > 2 * 1024 * 1024 {
        return Err(format!(
            "File '{}' ({}) is not a valid Flatpak bundle or descriptor.",
            file_name,
            format_bytes(meta.len())
        ));
    }

    let text = fs::read_to_string(path).map_err(|_| {
        format!("File '{file_name}' is not a valid Flatpak bundle (.flatpak) or text descriptor (.flatpakref/.flatpakrepo).")
    })?;

    match parse_descriptor(&text, Some(path))? {
        DescriptorFile::Ref(ref_desc) => inspect_ref_descriptor(
            paths,
            TargetKind::FlatpakRefFile,
            raw_input,
            &file_name,
            ref_desc,
            path.to_path_buf(),
            None,
            opts,
        ),
        DescriptorFile::Repo(repo_desc) => inspect_repo_descriptor(
            TargetKind::FlatpakRepoFile,
            raw_input,
            &file_name,
            repo_desc,
            path.to_path_buf(),
            None,
            opts,
        ),
    }
}

fn inspect_bundle_file(
    paths: &KansoFlatpakPaths,
    raw_input: &str,
    path: &Path,
    file_name: &str,
) -> Result<InspectedTarget, String> {
    let file_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let bundle = inspect_bundle(path)?;
    let existing = find_installed_app(&bundle.app_id, None);
    let preferred_scope = existing
        .as_ref()
        .map(|e| e.scope)
        .unwrap_or_else(default_install_scope);

    let sandbox = bundle
        .metadata_ini
        .as_deref()
        .map(analyze_permissions_ini)
        .unwrap_or_default();

    let runtime = bundle.metadata_ini.as_deref().and_then(|ini| {
        crate::ini::parse_ini(ini)
            .get("Application")
            .and_then(|sec| sec.get("runtime"))
            .cloned()
    });

    let display_name = bundle
        .appstream
        .name
        .clone()
        .or_else(|| existing.as_ref().map(|e| e.name.clone()))
        .unwrap_or_else(|| pretty_name_from_app_id(&bundle.app_id));

    let installed_size = if bundle.installed_size_bytes > 0 {
        Some(format_bytes(bundle.installed_size_bytes))
    } else {
        None
    };

    let icon = bundle
        .icon
        .or_else(|| load_local_icon(paths, None, &bundle.app_id));
    let remote_name = bundle
        .origin
        .clone()
        .unwrap_or_else(|| "Local Bundle".to_string());

    Ok(InspectedTarget::App(Box::new(InspectedApp {
        kind: TargetKind::FlatpakBundleFile,
        raw_input: raw_input.to_string(),
        source_label: file_name.to_string(),
        app_id: bundle.app_id,
        display_name,
        version: bundle.appstream.version,
        branch: bundle.branch,
        summary: bundle.appstream.summary,
        developer_name: bundle.appstream.developer_name,
        license: bundle.appstream.license,
        homepage: bundle.appstream.homepage,
        remote_name,
        remote_url: bundle.runtime_repo_url,
        remote_configured: true,
        verification: None,
        download_size: Some(format_bytes(file_size)),
        installed_size,
        bundle_file_size_bytes: Some(file_size),
        runtime,
        is_runtime: bundle.is_runtime,
        has_gpg_key: false,
        sandbox,
        existing_install: existing,
        preferred_scope,
        icon,
        install_source: AppInstallSource::BundleFile(path.to_path_buf()),
        temp_guard: None,
    })))
}

#[allow(clippy::too_many_arguments)]
fn inspect_ref_descriptor(
    paths: &KansoFlatpakPaths,
    kind: TargetKind,
    raw_input: &str,
    source_label: &str,
    desc: FlatpakRefDescriptor,
    ref_file_path: PathBuf,
    temp_guard: Option<NamedTempFile>,
    opts: InspectOptions,
) -> Result<InspectedTarget, String> {
    let remotes = list_remotes();
    let matched_remote = find_matching_remote(
        &remotes,
        Some(&desc.url),
        desc.suggest_remote_name.as_deref(),
    );
    let existing = find_installed_app(&desc.app_id, None);
    let preferred_scope = existing
        .as_ref()
        .map(|e| e.scope)
        .unwrap_or_else(default_install_scope);

    let remote_name = matched_remote
        .as_ref()
        .map(|r| r.name.clone())
        .or_else(|| desc.suggest_remote_name.clone())
        .unwrap_or_else(|| {
            if is_flathub_url(&desc.url) {
                "flathub".to_string()
            } else {
                "remote".to_string()
            }
        });
    let remote_configured = matched_remote.is_some();

    // Query `flatpak remote-info` if remote is already configured (gives exact Download/Installed size + sandbox permissions)
    let remote_info = if !opts.offline {
        matched_remote
            .as_ref()
            .and_then(|r| query_remote_info(&r.name, &desc.app_id, Some(&desc.branch), r.scope))
    } else {
        None
    };

    // Enrich with Flathub API v2 when remote is Flathub (gives crisp display name, summary, version, verified badge, 128px icon)
    let flathub_info = if !opts.offline && is_flathub_url(&desc.url) {
        fetch_flathub_app_info(&desc.app_id)
    } else {
        None
    };

    let clean_ref_title = desc.title.as_deref().and_then(|t| {
        let lower = t.to_ascii_lowercase();
        let raw_id_lower = desc.app_id.to_ascii_lowercase();
        if lower == raw_id_lower || lower.starts_with(&format!("{raw_id_lower} from ")) {
            None
        } else {
            Some(t.to_string())
        }
    });

    let display_name = flathub_info
        .as_ref()
        .and_then(|f| f.name.clone())
        .or(clean_ref_title)
        .or_else(|| existing.as_ref().map(|e| e.name.clone()))
        .unwrap_or_else(|| pretty_name_from_app_id(&desc.app_id));

    let summary = flathub_info
        .as_ref()
        .and_then(|f| f.summary.clone())
        .or(desc.comment)
        .or(desc.description)
        .or_else(|| existing.as_ref().and_then(|e| e.comment.clone()));

    let version = flathub_info
        .as_ref()
        .and_then(|f| f.version.clone())
        .or_else(|| remote_info.as_ref().and_then(|r| r.version.clone()));

    let developer_name = flathub_info.as_ref().and_then(|f| f.developer_name.clone());
    let license = flathub_info.as_ref().and_then(|f| f.license.clone());
    let homepage = desc
        .homepage
        .or_else(|| flathub_info.as_ref().and_then(|f| f.homepage.clone()));
    let verification = flathub_info.as_ref().and_then(|f| f.verification.clone());

    let icon = load_local_icon(paths, Some(&remote_name), &desc.app_id).or_else(|| {
        if opts.offline {
            return None;
        }
        let icon_url = flathub_info
            .as_ref()
            .and_then(|f| f.icon_url.as_deref())
            .or(desc.icon_url.as_deref())?;
        fetch_https_icon(icon_url)
    });

    let (download_size, installed_size, runtime, sandbox) = match remote_info {
        Some(ri) => (ri.download_size, ri.installed_size, ri.runtime, ri.sandbox),
        None => (None, None, None, SandboxSummary::default()),
    };

    Ok(InspectedTarget::App(Box::new(InspectedApp {
        kind,
        raw_input: raw_input.to_string(),
        source_label: source_label.to_string(),
        app_id: desc.app_id,
        display_name,
        version,
        branch: desc.branch,
        summary,
        developer_name,
        license,
        homepage,
        remote_name,
        remote_url: Some(desc.url),
        remote_configured,
        verification,
        download_size,
        installed_size,
        bundle_file_size_bytes: None,
        runtime,
        is_runtime: desc.is_runtime,
        has_gpg_key: desc.has_gpg_key,
        sandbox,
        existing_install: existing,
        preferred_scope,
        icon,
        install_source: AppInstallSource::RefFile(ref_file_path),
        temp_guard,
    })))
}

fn inspect_repo_descriptor(
    kind: TargetKind,
    raw_input: &str,
    source_label: &str,
    desc: FlatpakRepoDescriptor,
    repo_file_path: PathBuf,
    temp_guard: Option<NamedTempFile>,
    opts: InspectOptions,
) -> Result<InspectedTarget, String> {
    let remotes = list_remotes();
    let target_url = crate::format::normalize_repo_url(&desc.url);
    let mut configured_scopes = Vec::new();
    for r in &remotes {
        if !r.disabled
            && (crate::format::normalize_repo_url(&r.url) == target_url
                || r.name.eq_ignore_ascii_case(&desc.suggested_name))
            && !configured_scopes.contains(&r.scope)
        {
            configured_scopes.push(r.scope);
        }
    }

    let icon = if !opts.offline {
        desc.icon_url.as_deref().and_then(fetch_https_icon)
    } else {
        None
    };

    Ok(InspectedTarget::Repo(Box::new(InspectedRepo {
        kind,
        raw_input: raw_input.to_string(),
        source_label: source_label.to_string(),
        remote_name: desc.suggested_name,
        title: desc.title,
        url: desc.url,
        homepage: desc.homepage,
        comment: desc.comment,
        description: desc.description,
        default_branch: desc.default_branch,
        has_gpg_key: desc.has_gpg_key,
        configured_scopes,
        preferred_scope: default_install_scope(),
        icon,
        repo_file_path,
        temp_guard,
    })))
}

fn inspect_remote_app_id(
    paths: &KansoFlatpakPaths,
    kind: TargetKind,
    raw_input: &str,
    app_id: &str,
    opts: InspectOptions,
) -> Result<InspectedTarget, String> {
    let remotes = list_remotes();
    let existing = find_installed_app(app_id, None);
    let preferred_scope = existing
        .as_ref()
        .map(|e| e.scope)
        .unwrap_or_else(default_install_scope);

    // Order candidate remotes: existing origin first, then flathub, then all other enabled remotes
    let mut candidates: Vec<_> = remotes.iter().filter(|r| !r.disabled).cloned().collect();
    candidates.sort_by_key(|r| {
        if existing.as_ref().is_some_and(|e| e.origin == r.name) {
            0
        } else if r.name == "flathub" {
            1
        } else {
            2
        }
    });

    let mut chosen_remote = candidates
        .iter()
        .find(|r| r.name == "flathub")
        .or_else(|| candidates.first())
        .cloned();

    let mut remote_info = None;
    if !opts.offline {
        for cand in &candidates {
            if let Some(ri) = query_remote_info(&cand.name, app_id, None, cand.scope) {
                chosen_remote = Some(cand.clone());
                remote_info = Some(ri);
                break;
            }
        }
    }

    let remote_name = chosen_remote
        .as_ref()
        .map(|r| r.name.clone())
        .unwrap_or_else(|| "flathub".to_string());
    let remote_url = chosen_remote.as_ref().map(|r| r.url.clone());
    let is_flathub = remote_name == "flathub" || remote_url.as_deref().is_some_and(is_flathub_url);

    let flathub_info = if !opts.offline && is_flathub {
        fetch_flathub_app_info(app_id)
    } else {
        None
    };

    if !opts.offline && remote_info.is_none() && flathub_info.is_none() && existing.is_none() {
        return Err(format!(
            "Application '{app_id}' was not found on any configured Flatpak remote."
        ));
    }

    let display_name = flathub_info
        .as_ref()
        .and_then(|f| f.name.clone())
        .or_else(|| existing.as_ref().map(|e| e.name.clone()))
        .unwrap_or_else(|| pretty_name_from_app_id(app_id));

    let summary = flathub_info
        .as_ref()
        .and_then(|f| f.summary.clone())
        .or_else(|| existing.as_ref().and_then(|e| e.comment.clone()));

    let version = flathub_info
        .as_ref()
        .and_then(|f| f.version.clone())
        .or_else(|| remote_info.as_ref().and_then(|r| r.version.clone()))
        .or_else(|| existing.as_ref().and_then(|e| e.version.clone()));

    let branch = remote_info
        .as_ref()
        .and_then(|r| r.branch.clone())
        .or_else(|| existing.as_ref().map(|e| e.branch.clone()))
        .unwrap_or_else(|| "stable".to_string());

    let icon = load_local_icon(paths, Some(&remote_name), app_id).or_else(|| {
        if opts.offline {
            return None;
        }
        let url = flathub_info.as_ref()?.icon_url.as_deref()?;
        fetch_https_icon(url)
    });

    let (download_size, installed_size, runtime, sandbox) = match remote_info {
        Some(ri) => (ri.download_size, ri.installed_size, ri.runtime, ri.sandbox),
        None => (None, None, None, SandboxSummary::default()),
    };

    Ok(InspectedTarget::App(Box::new(InspectedApp {
        kind,
        raw_input: raw_input.to_string(),
        source_label: format!("{remote_name} · {app_id}"),
        app_id: app_id.to_string(),
        display_name,
        version,
        branch: branch.clone(),
        summary,
        developer_name: flathub_info.as_ref().and_then(|f| f.developer_name.clone()),
        license: flathub_info.as_ref().and_then(|f| f.license.clone()),
        homepage: flathub_info.as_ref().and_then(|f| f.homepage.clone()),
        remote_name: remote_name.clone(),
        remote_url,
        remote_configured: chosen_remote.is_some(),
        verification: flathub_info.as_ref().and_then(|f| f.verification.clone()),
        download_size,
        installed_size,
        bundle_file_size_bytes: None,
        runtime,
        is_runtime: false,
        has_gpg_key: is_flathub,
        sandbox,
        existing_install: existing,
        preferred_scope,
        icon,
        install_source: AppInstallSource::RemoteRef {
            remote: remote_name,
            app_id: app_id.to_string(),
            branch: Some(branch),
        },
        temp_guard: None,
    })))
}

fn load_local_icon(
    paths: &KansoFlatpakPaths,
    remote: Option<&str>,
    app_id: &str,
) -> Option<LoadedIcon> {
    if let Some(path) = paths.find_exported_icon(app_id) {
        if let Ok(bytes) = fs::read(&path) {
            if let Some(format) = detect_image_format(&bytes) {
                return Some(LoadedIcon {
                    bytes,
                    format,
                    source: path.to_string_lossy().into_owned(),
                });
            }
        }
    }
    if let Some(rem) = remote {
        if let Some(path) = paths.find_cached_appstream_icon(rem, app_id) {
            if let Ok(bytes) = fs::read(&path) {
                if let Some(format) = detect_image_format(&bytes) {
                    return Some(LoadedIcon {
                        bytes,
                        format,
                        source: path.to_string_lossy().into_owned(),
                    });
                }
            }
        }
    }
    None
}

/// Builds the exact `flatpak` CLI argument vector for installing/updating/reinstalling
/// an inspected Flatpak target or adding a Flatpak repository.
pub fn build_install_args(
    target: &InspectedTarget,
    scope: InstallScope,
    reinstall: bool,
) -> Vec<String> {
    match target {
        InspectedTarget::App(app) => {
            let mut args = vec![
                "install".to_string(),
                scope.cli_flag().to_string(),
                "--assumeyes".to_string(),
            ];
            let existing_in_scope = app.existing_install.as_ref().filter(|e| e.scope == scope);

            match &app.install_source {
                AppInstallSource::RefFile(path) => {
                    // `flatpak install --from <.flatpakref>` rejects already-installed apps even
                    // with `--or-update` or `--reinstall` on Flatpak 1.18+. When the app is already
                    // installed in the target scope from a known origin, target the remote directly.
                    if let Some(ex) = existing_in_scope.filter(|e| !e.origin.is_empty()) {
                        args.push(if reinstall {
                            "--reinstall".to_string()
                        } else {
                            "--or-update".to_string()
                        });
                        args.push(ex.origin.clone());
                        if !app.branch.is_empty() {
                            args.push(format!("{}//{}", app.app_id, app.branch));
                        } else {
                            args.push(app.app_id.clone());
                        }
                    } else {
                        args.push(if reinstall {
                            "--reinstall".to_string()
                        } else {
                            "--or-update".to_string()
                        });
                        args.push("--from".to_string());
                        args.push(path.to_string_lossy().into_owned());
                    }
                }
                AppInstallSource::BundleFile(path) => {
                    // `flatpak install --or-update --bundle` fails when the same commit is already
                    // installed, whereas `--reinstall --bundle` cleanly handles both upgrades and
                    // same-version reinstalls.
                    if reinstall || existing_in_scope.is_some() {
                        args.push("--reinstall".to_string());
                    } else {
                        args.push("--or-update".to_string());
                    }
                    args.push("--bundle".to_string());
                    args.push(path.to_string_lossy().into_owned());
                }
                AppInstallSource::RemoteRef {
                    remote,
                    app_id,
                    branch,
                } => {
                    args.push(if reinstall {
                        "--reinstall".to_string()
                    } else {
                        "--or-update".to_string()
                    });
                    args.push(remote.clone());
                    match branch.as_deref().filter(|b| !b.is_empty()) {
                        Some(b) => args.push(format!("{app_id}//{b}")),
                        None => args.push(app_id.clone()),
                    }
                }
            }
            args
        }
        InspectedTarget::Repo(repo) => vec![
            "remote-add".to_string(),
            scope.cli_flag().to_string(),
            "--if-not-exists".to_string(),
            "--from".to_string(),
            repo.remote_name.clone(),
            repo.repo_file_path.to_string_lossy().into_owned(),
        ],
    }
}

/// Executes installation of an inspected Flatpak app or addition of a Flatpak repository.
pub fn execute_install<F>(
    target: &InspectedTarget,
    scope: InstallScope,
    reinstall: bool,
    cancel: &CancelHandle,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(ProgressUpdate),
{
    if let InspectedTarget::App(app) = target {
        // Ensure Flathub remote exists in the target scope (e.g., if user checked `--user`
        // when Flathub is only configured system-wide, or vice versa).
        if app.remote_name == "flathub" || app.remote_url.as_deref().is_some_and(is_flathub_url) {
            let _ = ensure_flathub_remote_for_scope(scope);
        }
        // Ensure Kanso's curated regional format runtime languages (e.g. `de` alongside default `en`)
        // are enabled in this Flatpak scope before fetching runtime `.Locale` extensions.
        let _ = ensure_flatpak_preset_languages_for_scope(scope);
    }

    let args = build_install_args(target, scope, reinstall);
    run_flatpak_with_pty(&args, cancel, &mut on_progress)
}

/// Uninstalls an installed Flatpak application (and optionally removes `~/.var/app/<id>`).
pub fn execute_uninstall<F>(
    app_id: &str,
    scope: InstallScope,
    delete_data: bool,
    cancel: &CancelHandle,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(ProgressUpdate),
{
    let mut args = vec![
        "uninstall".to_string(),
        scope.cli_flag().to_string(),
        "--assumeyes".to_string(),
    ];
    if delete_data {
        args.push("--delete-data".to_string());
    }
    args.push(app_id.to_string());

    run_flatpak_with_pty(&args, cancel, &mut on_progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn inspects_local_flatpakref_and_flatpakrepo_offline() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoFlatpakPaths::from_home(tmp.path().to_path_buf());

        let ref_file = tmp.path().join("com.discordapp.Discord.flatpakref");
        fs::write(
            &ref_file,
            "[Flatpak Ref]\nName=com.discordapp.Discord\nBranch=stable\nTitle=com.discordapp.Discord from flathub\nUrl=https://dl.flathub.org/repo/\nSuggestRemoteName=flathub\nGPGKey=AAAA\n",
        )
        .unwrap();

        let inspected = inspect_target(
            &paths,
            ref_file.to_str().unwrap(),
            InspectOptions { offline: true },
        )
        .expect("inspect flatpakref");
        match inspected {
            InspectedTarget::App(app) => {
                assert_eq!(app.kind, TargetKind::FlatpakRefFile);
                assert_eq!(app.app_id, "com.discordapp.Discord");
                // Raw `<id> from flathub` title should be prettified offline!
                assert_eq!(app.display_name, "Discord");
                assert_eq!(app.branch, "stable");
                assert!(app.has_gpg_key);
            }
            _ => panic!("expected App target"),
        }

        let repo_file = tmp.path().join("flathub-beta.flatpakrepo");
        fs::write(
            &repo_file,
            "[Flatpak Repo]\nTitle=Flathub Beta\nUrl=https://dl.flathub.org/beta-repo/\nComment=Beta apps\nGPGKey=BBBB\n",
        )
        .unwrap();

        let repo_inspected = inspect_target(
            &paths,
            &format!("file://{}", repo_file.display()),
            InspectOptions { offline: true },
        )
        .expect("inspect flatpakrepo via file://");
        match repo_inspected {
            InspectedTarget::Repo(repo) => {
                assert_eq!(repo.kind, TargetKind::FlatpakRepoFile);
                assert_eq!(repo.remote_name, "flathub-beta");
                assert_eq!(repo.title, "Flathub Beta");
                assert!(repo.has_gpg_key);
            }
            _ => panic!("expected Repo target"),
        }
    }

    #[test]
    fn computes_instant_initial_hints_for_links_and_files() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoFlatpakPaths::from_home(tmp.path().to_path_buf());

        let flathub_link = initial_hint_for_input(
            &paths,
            "flatpak+https://dl.flathub.org/repo/appstream/com.discordapp.Discord.flatpakref",
        );
        assert_eq!(flathub_link.title, "Discord");
        assert_eq!(
            flathub_link.app_id.as_deref(),
            Some("com.discordapp.Discord")
        );
        assert!(!flathub_link.is_repo);

        let repo_file = initial_hint_for_input(&paths, "/tmp/flathub-beta.flatpakrepo");
        assert_eq!(repo_file.title, "Flathub Beta");
        assert!(repo_file.is_repo);
    }

    #[test]
    fn rejects_insecure_flatpak_http_links() {
        let tmp = TempDir::new().unwrap();
        let paths = KansoFlatpakPaths::from_home(tmp.path().to_path_buf());
        let err = inspect_target(
            &paths,
            "flatpak+http://dl.flathub.org/repo/appstream/com.discordapp.Discord.flatpakref",
            InspectOptions { offline: true },
        )
        .unwrap_err();
        assert!(err.contains("flatpak+http://"));
    }

    #[test]
    fn builds_correct_flatpak_cli_args_for_fresh_update_and_reinstall_cases() {
        let make_app = |source: AppInstallSource, existing: Option<InstalledApp>| {
            InspectedTarget::App(Box::new(InspectedApp {
                kind: TargetKind::FlatpakRefFile,
                raw_input: "test".to_string(),
                source_label: "test".to_string(),
                app_id: "com.discordapp.Discord".to_string(),
                display_name: "Discord".to_string(),
                version: Some("1.0".to_string()),
                branch: "stable".to_string(),
                summary: None,
                developer_name: None,
                license: None,
                homepage: None,
                remote_name: "flathub".to_string(),
                remote_url: Some("https://dl.flathub.org/repo/".to_string()),
                remote_configured: true,
                verification: None,
                download_size: None,
                installed_size: None,
                bundle_file_size_bytes: None,
                runtime: None,
                is_runtime: false,
                has_gpg_key: true,
                sandbox: SandboxSummary::default(),
                existing_install: existing,
                preferred_scope: InstallScope::System,
                icon: None,
                install_source: source,
                temp_guard: None,
            }))
        };

        let installed_sys = InstalledApp {
            app_id: "com.discordapp.Discord".to_string(),
            name: "Discord".to_string(),
            version: Some("1.0".to_string()),
            branch: "stable".to_string(),
            origin: "flathub".to_string(),
            scope: InstallScope::System,
            installed_size: None,
            comment: None,
            runtime: None,
        };

        // 1. Fresh .flatpakref -> uses --from
        let fresh_ref = make_app(
            AppInstallSource::RefFile(PathBuf::from("/tmp/discord.flatpakref")),
            None,
        );
        assert_eq!(
            build_install_args(&fresh_ref, InstallScope::System, false),
            vec![
                "install",
                "--system",
                "--assumeyes",
                "--or-update",
                "--from",
                "/tmp/discord.flatpakref"
            ]
        );

        // 2. Already-installed .flatpakref in same scope -> targets origin directly (not --from!)
        let existing_ref = make_app(
            AppInstallSource::RefFile(PathBuf::from("/tmp/discord.flatpakref")),
            Some(installed_sys.clone()),
        );
        assert_eq!(
            build_install_args(&existing_ref, InstallScope::System, false),
            vec![
                "install",
                "--system",
                "--assumeyes",
                "--or-update",
                "flathub",
                "com.discordapp.Discord//stable"
            ]
        );
        assert_eq!(
            build_install_args(&existing_ref, InstallScope::System, true),
            vec![
                "install",
                "--system",
                "--assumeyes",
                "--reinstall",
                "flathub",
                "com.discordapp.Discord//stable"
            ]
        );

        // 3. Fresh .flatpak bundle -> --or-update --bundle; already-installed -> --reinstall --bundle
        let fresh_bundle = make_app(
            AppInstallSource::BundleFile(PathBuf::from("/tmp/app.flatpak")),
            None,
        );
        assert_eq!(
            build_install_args(&fresh_bundle, InstallScope::User, false),
            vec![
                "install",
                "--user",
                "--assumeyes",
                "--or-update",
                "--bundle",
                "/tmp/app.flatpak"
            ]
        );
        let existing_bundle = make_app(
            AppInstallSource::BundleFile(PathBuf::from("/tmp/app.flatpak")),
            Some(installed_sys),
        );
        assert_eq!(
            build_install_args(&existing_bundle, InstallScope::System, false),
            vec![
                "install",
                "--system",
                "--assumeyes",
                "--reinstall",
                "--bundle",
                "/tmp/app.flatpak"
            ]
        );
    }
}

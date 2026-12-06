//! Bounded, HTTPS-only fetcher for `flatpak+https://` descriptors, Flathub API v2 metadata, and icons.

use crate::format::{detect_image_format, extract_https_host, LoadedIcon};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::Command;

const MAX_DESCRIPTOR_BYTES: usize = 1024 * 1024; // 1 MiB
const MAX_API_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const MAX_ICON_BYTES: usize = 2 * 1024 * 1024; // 2 MiB

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlathubVerification {
    pub verified: bool,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FlathubAppInfo {
    pub name: Option<String>,
    pub summary: Option<String>,
    pub developer_name: Option<String>,
    pub version: Option<String>,
    pub license: Option<String>,
    pub icon_url: Option<String>,
    pub homepage: Option<String>,
    pub verification: Option<FlathubVerification>,
}

/// Downloads a `.flatpakref` or `.flatpakrepo` descriptor over strict HTTPS (`curl`).
pub fn fetch_https_descriptor(https_url: &str) -> Result<String, String> {
    let bytes = curl_https_bytes(https_url, MAX_DESCRIPTOR_BYTES, 20)?;
    String::from_utf8(bytes)
        .map_err(|_| format!("Downloaded descriptor from {https_url} is not valid UTF-8 text."))
}

/// Fetches optional rich metadata from Flathub API v2 (`https://flathub.org/api/v2/appstream/<id>`).
pub fn fetch_flathub_app_info(app_id: &str) -> Option<FlathubAppInfo> {
    let url = format!("https://flathub.org/api/v2/appstream/{app_id}");
    let bytes = curl_https_bytes(&url, MAX_API_BYTES, 8).ok()?;
    parse_flathub_appstream_json(&bytes)
}

/// Downloads a verified image icon over strict HTTPS (`<= 2 MiB`).
pub fn fetch_https_icon(https_url: &str) -> Option<LoadedIcon> {
    let bytes = curl_https_bytes(https_url, MAX_ICON_BYTES, 8).ok()?;
    let format = detect_image_format(&bytes)?;
    Some(LoadedIcon {
        bytes,
        format,
        source: https_url.to_string(),
    })
}

/// Parses Flathub API v2 `/api/v2/appstream/<id>` JSON payload cleanly.
pub fn parse_flathub_appstream_json(raw: &[u8]) -> Option<FlathubAppInfo> {
    let val: Value = serde_json::from_slice(raw).ok()?;
    let obj = val.as_object()?;

    let str_field = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };

    let version = obj
        .get("releases")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|r| r.get("version"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let homepage = obj
        .get("urls")
        .and_then(Value::as_object)
        .and_then(|u| u.get("homepage"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let verification = obj
        .get("metadata")
        .and_then(Value::as_object)
        .and_then(|meta| {
            let verified = meta
                .get("flathub::verification::verified")
                .and_then(|v| {
                    v.as_bool()
                        .or_else(|| v.as_str().map(|s| s.eq_ignore_ascii_case("true")))
                })
                .unwrap_or(false);
            if !verified {
                return None;
            }
            let method = meta
                .get("flathub::verification::method")
                .and_then(Value::as_str)
                .unwrap_or("");
            let label = match method {
                "website" => meta
                    .get("flathub::verification::website")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|site| format!("Verified · {site}"))
                    .unwrap_or_else(|| "Verified on Flathub".to_string()),
                "login_provider" => {
                    let prov = meta
                        .get("flathub::verification::login_provider")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let login = meta
                        .get("flathub::verification::login_name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !prov.is_empty() && !login.is_empty() {
                        format!("Verified · {prov}/{login}")
                    } else {
                        "Verified on Flathub".to_string()
                    }
                }
                _ => "Verified on Flathub".to_string(),
            };
            Some(FlathubVerification {
                verified: true,
                label,
            })
        });

    let license = str_field("project_license").map(|raw_lic| {
        if raw_lic.starts_with("LicenseRef-proprietary") {
            "Proprietary".to_string()
        } else {
            raw_lic
        }
    });

    Some(FlathubAppInfo {
        name: str_field("name"),
        summary: str_field("summary"),
        developer_name: str_field("developer_name"),
        version,
        license,
        icon_url: str_field("icon"),
        homepage,
        verification,
    })
}

fn curl_https_bytes(
    https_url: &str,
    max_bytes: usize,
    timeout_secs: u64,
) -> Result<Vec<u8>, String> {
    if extract_https_host(https_url).is_none() {
        return Err(format!("Refusing non-HTTPS or invalid URL: '{https_url}'"));
    }

    let output = Command::new("curl")
        .args([
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "6",
            "--max-time",
            &timeout_secs.to_string(),
            "--max-filesize",
            &max_bytes.to_string(),
            "--user-agent",
            "kanso-flatpak/0.1 (Kanso OS)",
            "--",
            https_url,
        ])
        .output()
        .map_err(|e| format!("Failed to invoke curl: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("HTTPS request failed for {https_url}")
        } else {
            format!("HTTPS download failed: {stderr}")
        });
    }

    if output.stdout.len() > max_bytes {
        return Err(format!(
            "Downloaded payload exceeded maximum allowed size ({max_bytes} bytes)."
        ));
    }

    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flathub_api_v2_json_including_verification() {
        let sample = br#"{
          "id": "com.discordapp.Discord",
          "name": "Discord",
          "summary": "Talk, play, hang out",
          "icon": "https://dl.flathub.org/media/com/discordapp/Discord/icons/128x128/com.discordapp.Discord.png",
          "developer_name": "Discord Inc.",
          "project_license": "LicenseRef-proprietary=https://discord.com/terms",
          "metadata": {
            "flathub::verification::verified": true,
            "flathub::verification::method": "website",
            "flathub::verification::website": "discordapp.com"
          },
          "releases": [
            { "version": "1.0.172" }
          ]
        }"#;
        let parsed = parse_flathub_appstream_json(sample).expect("parse json");
        assert_eq!(parsed.name.as_deref(), Some("Discord"));
        assert_eq!(parsed.summary.as_deref(), Some("Talk, play, hang out"));
        assert_eq!(parsed.developer_name.as_deref(), Some("Discord Inc."));
        assert_eq!(parsed.version.as_deref(), Some("1.0.172"));
        assert_eq!(parsed.license.as_deref(), Some("Proprietary"));
        assert_eq!(
            parsed.verification.as_ref().map(|v| v.label.as_str()),
            Some("Verified · discordapp.com")
        );
    }

    #[test]
    fn refuses_http_urls_before_calling_curl() {
        assert!(fetch_https_descriptor("http://dl.flathub.org/a.flatpakref").is_err());
    }
}

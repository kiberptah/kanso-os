//! Zero-dependency POSIX TZif (v1/v2/v3) reader backed directly by Arch Linux's
//! `/usr/share/zoneinfo` (`tzdata`). Thread-safe (never mutates process `TZ`).

use crate::calendar::{format_utc_offset, CivilDate, LocalDateTime};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const ZONEINFO_ROOT: &str = "/usr/share/zoneinfo";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneClock {
    pub iana: String,
    pub city: String,
    pub abbrev: String,
    pub utc_offset_secs: i32,
    pub hour: u8,
    pub minute: u8,
    pub date: CivilDate,
    pub day_delta: i64,
}

impl ZoneClock {
    pub fn format_hm(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn format_day_shift(&self) -> String {
        if self.day_delta > 0 {
            format!("+{}d", self.day_delta)
        } else if self.day_delta < 0 {
            format!("{}d", self.day_delta)
        } else {
            String::new()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneCatalogEntry {
    pub iana: String,
    pub city: String,
    pub region: String,
    pub search_blob: String,
}

pub fn friendly_city_name(iana: &str) -> String {
    if iana == "UTC" || iana == "Etc/UTC" {
        return "UTC".to_string();
    }
    iana.rsplit('/').next().unwrap_or(iana).replace('_', " ")
}

/// Curated priority ordering for common world cities so search starts with useful matches,
/// followed by every IANA zone discovered in `/usr/share/zoneinfo`.
const FEATURED_ZONES: &[&str] = &[
    "Europe/London",
    "America/New_York",
    "Asia/Tokyo",
    "Europe/Berlin",
    "Europe/Paris",
    "America/Los_Angeles",
    "America/Chicago",
    "America/Toronto",
    "Asia/Dubai",
    "Asia/Seoul",
    "Asia/Singapore",
    "Australia/Sydney",
    "Asia/Kolkata",
    "America/Sao_Paulo",
    "Europe/Kyiv",
    "Europe/Warsaw",
    "Europe/Zurich",
    "UTC",
];

pub fn load_zone_catalog() -> Vec<ZoneCatalogEntry> {
    load_zone_catalog_from(Path::new(ZONEINFO_ROOT))
}

pub fn load_zone_catalog_from(root: &Path) -> Vec<ZoneCatalogEntry> {
    let mut discovered: Vec<String> = Vec::new();
    let allowed_roots = [
        "Africa",
        "America",
        "Antarctica",
        "Arctic",
        "Asia",
        "Atlantic",
        "Australia",
        "Europe",
        "Indian",
        "Pacific",
    ];

    for dir_name in allowed_roots {
        let dir_path = root.join(dir_name);
        collect_zone_files(&dir_path, dir_name, &mut discovered);
    }
    if root.join("UTC").is_file() {
        discovered.push("UTC".to_string());
    }
    discovered.sort();
    discovered.dedup();

    // Put featured zones first (when present), then the rest alphabetically.
    let mut ordered: Vec<String> = Vec::with_capacity(discovered.len());
    for &feat in FEATURED_ZONES {
        if discovered
            .binary_search_by(|z| z.as_str().cmp(feat))
            .is_ok()
        {
            ordered.push(feat.to_string());
        }
    }
    for z in discovered {
        if !ordered.iter().any(|existing| existing == &z) {
            ordered.push(z);
        }
    }

    ordered
        .into_iter()
        .map(|iana| {
            let city = friendly_city_name(&iana);
            let region = iana.split('/').next().unwrap_or("").replace('_', " ");
            let search_blob = format!("{} {} {}", city, region, iana).to_ascii_lowercase();
            ZoneCatalogEntry {
                iana,
                city,
                region,
                search_blob,
            }
        })
        .collect()
}

fn collect_zone_files(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let full = format!("{prefix}/{name_str}");
        if path.is_dir() {
            collect_zone_files(&path, &full, out);
        } else if path.is_file() {
            out.push(full);
        }
    }
}

pub fn search_zones<'a>(
    catalog: &'a [ZoneCatalogEntry],
    query: &str,
    excluded: &[String],
    limit: usize,
) -> Vec<&'a ZoneCatalogEntry> {
    let q = query.trim().to_ascii_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();

    let mut matches: Vec<(u8, &'a ZoneCatalogEntry)> = catalog
        .iter()
        .filter(|entry| !excluded.iter().any(|ex| ex == &entry.iana))
        .filter_map(|entry| {
            if terms.is_empty() {
                return Some((2, entry));
            }
            if !terms.iter().all(|t| entry.search_blob.contains(t)) {
                return None;
            }
            let city_lc = entry.city.to_ascii_lowercase();
            let rank = if city_lc.starts_with(&q) {
                0
            } else if city_lc.contains(&q) {
                1
            } else {
                2
            };
            Some((rank, entry))
        })
        .collect();

    matches.sort_by_key(|(rank, _)| *rank);
    matches.into_iter().take(limit).map(|(_, e)| e).collect()
}

pub fn resolve_zone_now(iana: &str) -> Option<ZoneClock> {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let local = LocalDateTime::from_unix(unix);
    resolve_zone_at_unix(iana, unix, local.date, Path::new(ZONEINFO_ROOT))
}

pub fn resolve_zone_at_unix(
    iana: &str,
    unix_secs: i64,
    local_date: CivilDate,
    zoneinfo_root: &Path,
) -> Option<ZoneClock> {
    if iana.contains("..") || iana.starts_with('/') {
        return None;
    }
    let path: PathBuf = zoneinfo_root.join(iana);
    let data = fs::read(&path).ok()?;
    let (offset_secs, abbrev) = parse_tzif_offset(&data, unix_secs)?;

    let shifted = unix_secs + i64::from(offset_secs);
    let days = shifted.div_euclid(86_400);
    let rem = shifted.rem_euclid(86_400);
    let date = CivilDate::from_days_since_epoch(days);
    let hour = (rem / 3600) as u8;
    let minute = ((rem % 3600) / 60) as u8;
    let day_delta = date.days_since_epoch() - local_date.days_since_epoch();

    let abbrev_clean = if abbrev.is_empty() || abbrev.starts_with('+') || abbrev.starts_with('-') {
        format_utc_offset(offset_secs)
    } else {
        abbrev
    };

    Some(ZoneClock {
        iana: iana.to_string(),
        city: friendly_city_name(iana),
        abbrev: abbrev_clean,
        utc_offset_secs: offset_secs,
        hour,
        minute,
        date,
        day_delta,
    })
}

/// Parses a POSIX TZif (v1/v2/v3) binary blob and returns `(utc_offset_seconds, abbrev)`
/// for `unix_secs`. Prefers the 64-bit v2/v3 section when present.
pub fn parse_tzif_offset(bytes: &[u8], unix_secs: i64) -> Option<(i32, String)> {
    if bytes.len() < 44 || &bytes[0..4] != b"TZif" {
        return None;
    }
    let version = bytes[4];
    let v1_len = tzif_block_size(bytes, 0, false)?;

    let (block_off, is_64) = if (version == b'2' || version == b'3') && bytes.len() >= v1_len + 44 {
        (v1_len, true)
    } else {
        (0, false)
    };

    parse_tzif_block(bytes, block_off, is_64, unix_secs)
}

fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = b.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(slice))
}

fn read_i32(b: &[u8], off: usize) -> Option<i32> {
    let slice: [u8; 4] = b.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(slice))
}

fn read_i64(b: &[u8], off: usize) -> Option<i64> {
    let slice: [u8; 8] = b.get(off..off + 8)?.try_into().ok()?;
    Some(i64::from_be_bytes(slice))
}

fn tzif_block_size(bytes: &[u8], off: usize, is_64: bool) -> Option<usize> {
    if bytes.get(off..off + 4)? != b"TZif" {
        return None;
    }
    let isutcnt = read_u32(bytes, off + 20)? as usize;
    let isstdcnt = read_u32(bytes, off + 24)? as usize;
    let leapcnt = read_u32(bytes, off + 28)? as usize;
    let timecnt = read_u32(bytes, off + 32)? as usize;
    let typecnt = read_u32(bytes, off + 36)? as usize;
    let charcnt = read_u32(bytes, off + 40)? as usize;

    let time_sz = if is_64 { 8 } else { 4 };
    let leap_sz = if is_64 { 12 } else { 8 };

    Some(
        44 + timecnt * time_sz
            + timecnt
            + typecnt * 6
            + charcnt
            + leapcnt * leap_sz
            + isstdcnt
            + isutcnt,
    )
}

fn parse_tzif_block(
    bytes: &[u8],
    off: usize,
    is_64: bool,
    unix_secs: i64,
) -> Option<(i32, String)> {
    if bytes.get(off..off + 4)? != b"TZif" {
        return None;
    }
    let timecnt = read_u32(bytes, off + 32)? as usize;
    let typecnt = read_u32(bytes, off + 36)? as usize;
    let charcnt = read_u32(bytes, off + 40)? as usize;
    if typecnt == 0 {
        return None;
    }

    let time_sz = if is_64 { 8 } else { 4 };
    let times_off = off + 44;
    let indices_off = times_off + timecnt * time_sz;
    let ttinfos_off = indices_off + timecnt;
    let chars_off = ttinfos_off + typecnt * 6;
    let chars_end = chars_off + charcnt;
    if chars_end > bytes.len() {
        return None;
    }

    // Find the last transition <= unix_secs.
    let mut chosen_type: usize = 0;
    if timecnt > 0 {
        let mut found = None;
        for idx in 0..timecnt {
            let t = if is_64 {
                read_i64(bytes, times_off + idx * 8)?
            } else {
                i64::from(read_i32(bytes, times_off + idx * 4)?)
            };
            if t <= unix_secs {
                found = Some(idx);
            } else {
                break;
            }
        }
        if let Some(ti) = found {
            chosen_type = usize::from(*bytes.get(indices_off + ti)?);
        }
    }

    if chosen_type >= typecnt {
        chosen_type = 0;
    }

    let tt_off = ttinfos_off + chosen_type * 6;
    let utoff = read_i32(bytes, tt_off)?;
    let abbr_idx = usize::from(*bytes.get(tt_off + 5)?);
    let abbrev = if abbr_idx < charcnt {
        let slice = &bytes[chars_off + abbr_idx..chars_end];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        String::from_utf8_lossy(&slice[..end]).to_string()
    } else {
        String::new()
    };

    Some((utoff, abbrev))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_real_system_tzdata_zones_when_present() {
        let root = Path::new(ZONEINFO_ROOT);
        if !root.join("UTC").is_file() {
            return;
        }
        // 2026-12-10 15:00:00 UTC (winter: London GMT +0, NYC EST -5, Tokyo JST +9)
        let unix = 1_796_914_800i64;
        let local_date = CivilDate::new(2026, 12, 10).unwrap();

        let utc = resolve_zone_at_unix("UTC", unix, local_date, root).unwrap();
        assert_eq!((utc.hour, utc.minute, utc.utc_offset_secs), (15, 0, 0));

        if root.join("America/New_York").is_file() {
            let ny = resolve_zone_at_unix("America/New_York", unix, local_date, root).unwrap();
            assert_eq!((ny.hour, ny.minute, ny.utc_offset_secs), (10, 0, -18_000));
            assert_eq!(ny.day_delta, 0);
        }

        if root.join("Asia/Tokyo").is_file() {
            let tyo = resolve_zone_at_unix("Asia/Tokyo", unix, local_date, root).unwrap();
            assert_eq!((tyo.hour, tyo.minute, tyo.utc_offset_secs), (0, 0, 32_400));
            assert_eq!(tyo.day_delta, 1);
            assert_eq!(tyo.format_day_shift(), "+1d");
        }
    }

    #[test]
    fn catalog_search_excludes_existing_and_ranks_prefix_matches() {
        let catalog = load_zone_catalog();
        if catalog.is_empty() {
            return;
        }
        let excluded = vec!["Europe/London".to_string()];
        let hits = search_zones(&catalog, "tok", &excluded, 5);
        assert!(hits.iter().any(|e| e.iana == "Asia/Tokyo"));
        let lon_hits = search_zones(&catalog, "london", &excluded, 5);
        assert!(lon_hits.iter().all(|e| e.iana != "Europe/London"));
    }
}

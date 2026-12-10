//! Zero-dependency POSIX TZif (v1/v2/v3) reader backed directly by Arch Linux's
//! `/usr/share/zoneinfo` (`tzdata`). Thread-safe (never mutates process `TZ`).

use crate::calendar::{
    civil_from_days, days_from_civil, days_in_month, format_utc_offset, is_leap_year, CivilDate,
    LocalDateTime,
};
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

    pub fn format_hm_mode(&self, use_24h: bool) -> String {
        if use_24h {
            self.format_hm()
        } else {
            let h12 = match self.hour % 12 {
                0 => 12,
                h => h,
            };
            let mer = if self.hour >= 12 { "PM" } else { "AM" };
            format!("{h12}:{:02} {mer}", self.minute)
        }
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

    let time_sz: usize = if is_64 { 8 } else { 4 };
    let leap_sz: usize = if is_64 { 12 } else { 8 };

    let mut total: usize = 44;
    total = total.checked_add(timecnt.checked_mul(time_sz)?)?;
    total = total.checked_add(timecnt)?;
    total = total.checked_add(typecnt.checked_mul(6)?)?;
    total = total.checked_add(charcnt)?;
    total = total.checked_add(leapcnt.checked_mul(leap_sz)?)?;
    total = total.checked_add(isstdcnt)?;
    total = total.checked_add(isutcnt)?;
    Some(total)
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

    let time_sz: usize = if is_64 { 8 } else { 4 };
    let times_off = off.checked_add(44)?;
    let indices_off = times_off.checked_add(timecnt.checked_mul(time_sz)?)?;
    let ttinfos_off = indices_off.checked_add(timecnt)?;
    let chars_off = ttinfos_off.checked_add(typecnt.checked_mul(6)?)?;
    let chars_end = chars_off.checked_add(charcnt)?;
    if chars_end > bytes.len() {
        return None;
    }

    // Check RFC 8536 POSIX TZ footer for timestamps at or after the last explicit
    // transition (or when timecnt == 0, including slim TZif files and post-2037 dates).
    let last_trans = if timecnt > 0 {
        let last_idx = timecnt - 1;
        let t = if is_64 {
            read_i64(bytes, times_off + last_idx * 8)?
        } else {
            i64::from(read_i32(bytes, times_off + last_idx * 4)?)
        };
        Some(t)
    } else {
        None
    };

    if is_64 && last_trans.is_none_or(|lt| unix_secs >= lt) {
        if let Some(block_len) = tzif_block_size(bytes, off, true) {
            if let Some(tail) = off.checked_add(block_len).and_then(|s| bytes.get(s..)) {
                if let Ok(raw_footer) = std::str::from_utf8(tail) {
                    let footer = raw_footer.trim();
                    if !footer.is_empty() {
                        if let Some(res) = eval_posix_tz(footer, unix_secs) {
                            return Some(res);
                        }
                    }
                }
            }
        }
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

#[derive(Debug, Clone, Copy)]
enum PosixDateRule {
    /// `Mm.n.d` (month 1..=12, week 1..=5 where 5 = last, weekday 0=Sun..6=Sat).
    MonthWeekDay {
        month: u8,
        week: u8,
        weekday_sun0: u8,
    },
    /// `Jn` (1..=365, never counts Feb 29).
    JulianNoLeap(u16),
    /// `n` (0..=365, counts Feb 29 in leap years).
    JulianZeroBased(u16),
}

#[derive(Debug, Clone, Copy)]
struct PosixTransitionRule {
    date: PosixDateRule,
    time_secs: i64,
}

fn parse_posix_abbrev(input: &str) -> Option<(String, &str)> {
    if let Some(rest) = input.strip_prefix('<') {
        let end = rest.find('>')?;
        let abbrev = &rest[..end];
        if abbrev.is_empty() {
            return None;
        }
        Some((abbrev.to_string(), &rest[end + 1..]))
    } else {
        let end = input
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(input.len());
        if end == 0 {
            return None;
        }
        Some((input[..end].to_string(), &input[end..]))
    }
}

/// Parses a signed POSIX duration `[+-]H[:MM[:SS]]` in seconds.
fn parse_posix_hms(input: &str) -> Option<(i64, &str)> {
    let (neg, rest) = if let Some(r) = input.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = input.strip_prefix('+') {
        (false, r)
    } else {
        (false, input)
    };
    let h_end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if h_end == 0 {
        return None;
    }
    let hours: i64 = rest[..h_end].parse().ok()?;
    let mut rem = &rest[h_end..];
    let mut mins: i64 = 0;
    let mut secs: i64 = 0;
    if let Some(after_colon) = rem.strip_prefix(':') {
        let m_end = after_colon
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_colon.len());
        if m_end == 0 {
            return None;
        }
        mins = after_colon[..m_end].parse().ok()?;
        rem = &after_colon[m_end..];
        if let Some(after_colon2) = rem.strip_prefix(':') {
            let s_end = after_colon2
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(after_colon2.len());
            if s_end == 0 {
                return None;
            }
            secs = after_colon2[..s_end].parse().ok()?;
            rem = &after_colon2[s_end..];
        }
    }
    let mag = hours.checked_mul(3600)? + mins.checked_mul(60)? + secs;
    Some((if neg { -mag } else { mag }, rem))
}

fn parse_posix_rule(input: &str) -> Option<PosixTransitionRule> {
    let (date_str, time_str) = match input.split_once('/') {
        Some((d, t)) => (d, Some(t)),
        None => (input, None),
    };
    let date = if let Some(m_spec) = date_str.strip_prefix('M') {
        let mut parts = m_spec.split('.');
        let month: u8 = parts.next()?.parse().ok()?;
        let week: u8 = parts.next()?.parse().ok()?;
        let weekday_sun0: u8 = parts.next()?.parse().ok()?;
        if parts.next().is_some()
            || !(1..=12).contains(&month)
            || !(1..=5).contains(&week)
            || weekday_sun0 > 6
        {
            return None;
        }
        PosixDateRule::MonthWeekDay {
            month,
            week,
            weekday_sun0,
        }
    } else if let Some(j_spec) = date_str.strip_prefix('J') {
        let day: u16 = j_spec.parse().ok()?;
        if !(1..=365).contains(&day) {
            return None;
        }
        PosixDateRule::JulianNoLeap(day)
    } else {
        let day: u16 = date_str.parse().ok()?;
        if day > 365 {
            return None;
        }
        PosixDateRule::JulianZeroBased(day)
    };

    let time_secs = match time_str {
        Some(ts) => {
            let (secs, leftover) = parse_posix_hms(ts)?;
            if !leftover.is_empty() {
                return None;
            }
            secs
        }
        None => 2 * 3600,
    };

    Some(PosixTransitionRule { date, time_secs })
}

fn rule_local_unix_secs(year: i32, rule: PosixTransitionRule) -> i64 {
    let day_since_epoch = match rule.date {
        PosixDateRule::MonthWeekDay {
            month,
            week,
            weekday_sun0,
        } => {
            let first = CivilDate {
                year,
                month,
                day: 1,
            };
            let first_wd = i32::from(first.weekday_sun0());
            let delta = (i32::from(weekday_sun0) - first_wd).rem_euclid(7);
            let mut day = 1 + delta + (i32::from(week) - 1) * 7;
            let max_d = i32::from(days_in_month(year, month));
            while day > max_d {
                day -= 7;
            }
            days_from_civil(year, month, day as u8)
        }
        PosixDateRule::JulianNoLeap(n) => {
            let jan1 = days_from_civil(year, 1, 1);
            let leap_adj = if n > 59 && is_leap_year(year) { 1 } else { 0 };
            jan1 + i64::from(n - 1) + leap_adj
        }
        PosixDateRule::JulianZeroBased(n) => days_from_civil(year, 1, 1) + i64::from(n),
    };
    day_since_epoch * 86_400 + rule.time_secs
}

/// Evaluates an RFC 8536 / POSIX TZ string (e.g. `EST5EDT,M3.2.0,M11.1.0` or `JST-9`)
/// at `unix_secs` and returns `(utc_offset_seconds, abbrev)`.
pub fn eval_posix_tz(tz: &str, unix_secs: i64) -> Option<(i32, String)> {
    let (std_abbrev, rest) = parse_posix_abbrev(tz)?;
    let (std_posix_secs, rest) = parse_posix_hms(rest)?;
    // POSIX TZ sign is inverted relative to UTC (`EST5` = UTC-5, `CET-1` = UTC+1).
    let std_utc_off = (-std_posix_secs) as i32;

    if rest.is_empty() {
        return Some((std_utc_off, std_abbrev));
    }

    let (dst_abbrev, rest) = parse_posix_abbrev(rest)?;
    let (dst_utc_off, rest) = if rest.is_empty() || rest.starts_with(',') {
        (std_utc_off + 3600, rest)
    } else {
        let (dst_posix_secs, rem) = parse_posix_hms(rest)?;
        ((-dst_posix_secs) as i32, rem)
    };

    let Some(rules_str) = rest.strip_prefix(',') else {
        return Some((std_utc_off, std_abbrev));
    };
    let (start_str, end_str) = rules_str.split_once(',')?;
    let start_rule = parse_posix_rule(start_str)?;
    let end_rule = parse_posix_rule(end_str)?;

    let (year, _, _) = civil_from_days((unix_secs + i64::from(std_utc_off)).div_euclid(86_400));
    let start_utc = rule_local_unix_secs(year, start_rule) - i64::from(std_utc_off);
    let end_utc = rule_local_unix_secs(year, end_rule) - i64::from(dst_utc_off);

    let in_dst = if start_utc <= end_utc {
        unix_secs >= start_utc && unix_secs < end_utc
    } else {
        // Southern hemisphere: DST spans across the Jan 1 boundary.
        unix_secs >= start_utc || unix_secs < end_utc
    };

    if in_dst {
        Some((dst_utc_off, dst_abbrev))
    } else {
        Some((std_utc_off, std_abbrev))
    }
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

    #[test]
    fn evaluates_posix_tz_footer_for_northern_southern_and_fixed_zones() {
        // 2040-07-10 12:00:00 UTC (northern summer DST, southern winter standard)
        let jul_2040 = days_from_civil(2040, 7, 10) * 86_400 + 12 * 3600;
        // 2040-12-10 12:00:00 UTC (northern winter standard, southern summer DST)
        let dec_2040 = days_from_civil(2040, 12, 10) * 86_400 + 12 * 3600;

        assert_eq!(
            eval_posix_tz("EST5EDT,M3.2.0,M11.1.0", jul_2040),
            Some((-14_400, "EDT".into()))
        );
        assert_eq!(
            eval_posix_tz("EST5EDT,M3.2.0,M11.1.0", dec_2040),
            Some((-18_000, "EST".into()))
        );
        assert_eq!(
            eval_posix_tz("GMT0BST,M3.5.0/1,M10.5.0", jul_2040),
            Some((3_600, "BST".into()))
        );
        assert_eq!(
            eval_posix_tz("AEST-10AEDT,M10.1.0,M4.1.0/3", jul_2040),
            Some((36_000, "AEST".into()))
        );
        assert_eq!(
            eval_posix_tz("AEST-10AEDT,M10.1.0,M4.1.0/3", dec_2040),
            Some((39_600, "AEDT".into()))
        );
        assert_eq!(
            eval_posix_tz("<+03>-3", jul_2040),
            Some((10_800, "+03".into()))
        );
        assert_eq!(
            eval_posix_tz("IST-5:30", jul_2040),
            Some((19_800, "IST".into()))
        );

        let root = Path::new(ZONEINFO_ROOT);
        if root.join("America/New_York").is_file() {
            let local = CivilDate::new(2040, 7, 10).unwrap();
            let ny = resolve_zone_at_unix("America/New_York", jul_2040, local, root).unwrap();
            assert_eq!((ny.hour, ny.minute, ny.utc_offset_secs), (8, 0, -14_400));
            assert_eq!(ny.abbrev, "EDT");
        }
        if root.join("Australia/Sydney").is_file() {
            let local = CivilDate::new(2040, 12, 10).unwrap();
            let syd = resolve_zone_at_unix("Australia/Sydney", dec_2040, local, root).unwrap();
            assert_eq!((syd.hour, syd.minute, syd.utc_offset_secs), (23, 0, 39_600));
            assert_eq!(syd.abbrev, "AEDT");
        }
    }
}

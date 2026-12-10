use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const ZONEINFO_DIR: &str = "/usr/share/zoneinfo";
const ZONE1970_TAB: &str = "/usr/share/zoneinfo/zone1970.tab";
const ISO3166_TAB: &str = "/usr/share/zoneinfo/iso3166.tab";

const WEEKDAY_LONG: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const MONTH_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemTimeStatus {
    pub timezone: String,
    pub ntp_enabled: bool,
    pub ntp_synchronized: bool,
    pub can_ntp: bool,
    pub local_rtc: bool,
    pub timesync_server_name: Option<String>,
    pub timesync_server_address: Option<String>,
    pub timesync_offset: Option<String>,
    pub timesync_poll_interval: Option<String>,
    pub timesync_last_sync: Option<String>,
}

impl Default for SystemTimeStatus {
    fn default() -> Self {
        Self {
            timezone: "UTC".to_string(),
            ntp_enabled: true,
            ntp_synchronized: false,
            can_ntp: true,
            local_rtc: false,
            timesync_server_name: None,
            timesync_server_address: None,
            timesync_offset: None,
            timesync_poll_interval: None,
            timesync_last_sync: None,
        }
    }
}

impl SystemTimeStatus {
    pub fn sync_summary_line(&self) -> String {
        if !self.ntp_enabled {
            return "Automatic network sync is disabled (manual clock)".to_string();
        }
        let mut parts = Vec::new();
        if let Some(ref srv) = self.timesync_server_name {
            if !srv.is_empty() {
                parts.push(srv.clone());
            }
        } else if let Some(ref addr) = self.timesync_server_address {
            if !addr.is_empty() {
                parts.push(addr.clone());
            }
        }
        if let Some(ref off) = self.timesync_offset {
            if !off.is_empty() {
                parts.push(format!("offset {off}"));
            }
        }
        if let Some(ref poll) = self.timesync_poll_interval {
            if !poll.is_empty() {
                parts.push(format!("poll {poll}"));
            }
        }
        if parts.is_empty() {
            if self.ntp_synchronized {
                "Synchronized with network time server".to_string()
            } else {
                "Waiting for NTP synchronization…".to_string()
            }
        } else {
            parts.join(" · ")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimezoneEntry {
    pub id: String,
    pub region: String,
    pub city: String,
    pub country_codes: Vec<String>,
    pub country_names: Vec<String>,
    pub comment: String,
    pub utc_offset_secs: i32,
    pub utc_offset_label: String,
    pub abbr: String,
    #[serde(default)]
    pub observes_dst: bool,
    #[serde(default)]
    pub member_ids: Vec<String>,
    #[serde(default)]
    pub member_cities: Vec<String>,
}

impl TimezoneEntry {
    pub fn contains_id(&self, tz_id: &str) -> bool {
        self.id == tz_id || self.member_ids.iter().any(|m| m == tz_id)
    }

    /// Returns the best IANA timezone ID to apply when this grouped entry is chosen.
    /// If the user's active search query matches a specific member city/ID in this group,
    /// preserves that exact IANA zone; otherwise returns the group's canonical representative.
    pub fn resolve_target_id(&self, query_lower: &str) -> String {
        let q = query_lower.trim();
        if !q.is_empty() && self.member_ids.len() > 1 {
            let mut best: Option<(u8, &str)> = None;
            for (idx, mid) in self.member_ids.iter().enumerate() {
                let mid_l = mid.to_ascii_lowercase();
                let city_l = self
                    .member_cities
                    .get(idx)
                    .map(|c| c.to_ascii_lowercase())
                    .unwrap_or_else(|| split_tz_region_city(mid).1.to_ascii_lowercase());
                let rank = if city_l == q || mid_l == q {
                    Some(0)
                } else if city_l.starts_with(q) || mid_l.starts_with(q) {
                    Some(1)
                } else if city_l.contains(q) || mid_l.contains(q) {
                    Some(2)
                } else {
                    None
                };
                if let Some(r) = rank {
                    if best.is_none_or(|(br, _)| r < br) {
                        best = Some((r, mid.as_str()));
                    }
                }
            }
            if let Some((_, matched_id)) = best {
                return matched_id.to_string();
            }
        }
        self.id.clone()
    }

    pub fn button_label(&self) -> String {
        self.button_label_for(&self.id)
    }

    pub fn button_label_for(&self, active_tz: &str) -> String {
        if self.id == "UTC" || active_tz == "UTC" || active_tz == "Etc/UTC" {
            return format!("{} · Coordinated Universal Time", self.utc_offset_label);
        }
        let city = if let Some(pos) = self.member_ids.iter().position(|m| m == active_tz) {
            self.member_cities
                .get(pos)
                .cloned()
                .unwrap_or_else(|| split_tz_region_city(active_tz).1)
        } else {
            self.city.clone()
        };
        format!("{} · {city}", self.utc_offset_label)
    }

    pub fn picker_title(&self) -> String {
        if self.id == "UTC" {
            return format!("{} · Coordinated Universal Time", self.utc_offset_label);
        }
        if self.member_cities.len() > 1 {
            let shown: Vec<&str> = self
                .member_cities
                .iter()
                .take(4)
                .map(String::as_str)
                .collect();
            return format!("{} · {}", self.utc_offset_label, shown.join(", "));
        }
        if let Some(primary_country) = self
            .country_names
            .first()
            .filter(|c| !c.eq_ignore_ascii_case(&self.city))
        {
            if self.comment.is_empty() {
                format!(
                    "{} · {}, {}",
                    self.utc_offset_label, self.city, primary_country
                )
            } else {
                format!(
                    "{} · {}, {} — {}",
                    self.utc_offset_label, self.city, primary_country, self.comment
                )
            }
        } else if !self.comment.is_empty() {
            format!(
                "{} · {} — {}",
                self.utc_offset_label, self.city, self.comment
            )
        } else {
            format!("{} · {}", self.utc_offset_label, self.city)
        }
    }

    pub fn picker_subtitle(&self) -> String {
        if self.id == "UTC" {
            return "No DST · UTC".to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        parts.push(if self.observes_dst {
            "DST".to_string()
        } else {
            "No DST".to_string()
        });
        if !self.abbr.is_empty()
            && !self.abbr.starts_with('+')
            && !self.abbr.starts_with('-')
            && self.abbr != "UTC"
        {
            parts.push(self.abbr.clone());
        }
        if self.member_cities.len() > 4 {
            parts.push(format!(
                "{} (+{} more)",
                self.id,
                self.member_cities.len() - 4
            ));
        } else {
            parts.push(self.id.clone());
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl ManualDateTime {
    pub fn validate(&self) -> io::Result<()> {
        if !(1970..=2099).contains(&self.year) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("year {} out of range (1970..=2099)", self.year),
            ));
        }
        if !(1..=12).contains(&self.month) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("month {} out of range (1..=12)", self.month),
            ));
        }
        let max_day = days_in_month(self.year, self.month);
        if self.day < 1 || self.day > max_day {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "day {} out of range for {:04}-{:02} (1..={max_day})",
                    self.day, self.year, self.month
                ),
            ));
        }
        if self.hour > 23 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("hour {} out of range (0..=23)", self.hour),
            ));
        }
        if self.minute > 59 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("minute {} out of range (0..=59)", self.minute),
            ));
        }
        if self.second > 59 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("second {} out of range (0..=59)", self.second),
            ));
        }
        Ok(())
    }

    pub fn format_timedatectl(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// Parses `"YYYY-MM-DD HH:MM:SS"` or `"YYYY-MM-DD HH:MM"` (also accepting `'T'` separator).
    pub fn parse(raw: &str) -> io::Result<Self> {
        let trimmed = raw.trim();
        let (date_part, time_part) = trimmed
            .split_once(' ')
            .or_else(|| trimmed.split_once('T'))
            .or_else(|| trimmed.split_once('t'))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected 'YYYY-MM-DD HH:MM:SS' or 'YYYY-MM-DD HH:MM'",
                )
            })?;

        let d_parts: Vec<&str> = date_part.trim().split('-').collect();
        if d_parts.len() != 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid date part (expected YYYY-MM-DD)",
            ));
        }
        let year: i32 = d_parts[0]
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid year"))?;
        let month: u32 = d_parts[1]
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid month"))?;
        let day: u32 = d_parts[2]
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid day"))?;

        let t_parts: Vec<&str> = time_part.trim().split(':').collect();
        if t_parts.len() != 2 && t_parts.len() != 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid time part (expected HH:MM or HH:MM:SS)",
            ));
        }
        let hour: u32 = t_parts[0]
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid hour"))?;
        let minute: u32 = t_parts[1]
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid minute"))?;
        let second: u32 = if t_parts.len() == 3 {
            t_parts[2]
                .parse()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid second"))?
        } else {
            0
        };

        let dt = Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        };
        dt.validate()?;
        Ok(dt)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalClockSnapshot {
    pub datetime: ManualDateTime,
    /// 0 = Sunday .. 6 = Saturday
    pub weekday: u32,
    pub utc_offset_secs: i32,
    pub utc_offset_label: String,
    pub abbr: String,
}

impl LocalClockSnapshot {
    pub fn format_time(&self, use_24h: bool, show_seconds: bool) -> String {
        if use_24h {
            if show_seconds {
                format!(
                    "{:02}:{:02}:{:02}",
                    self.datetime.hour, self.datetime.minute, self.datetime.second
                )
            } else {
                format!("{:02}:{:02}", self.datetime.hour, self.datetime.minute)
            }
        } else {
            let (hour12, suffix) = match self.datetime.hour {
                0 => (12, "AM"),
                1..=11 => (self.datetime.hour, "AM"),
                12 => (12, "PM"),
                h => (h - 12, "PM"),
            };
            if show_seconds {
                format!(
                    "{hour12}:{:02}:{:02} {suffix}",
                    self.datetime.minute, self.datetime.second
                )
            } else {
                format!("{hour12}:{:02} {suffix}", self.datetime.minute)
            }
        }
    }

    pub fn format_long_date(&self) -> String {
        let wd = WEEKDAY_LONG
            .get(self.weekday as usize)
            .copied()
            .unwrap_or("Monday");
        let mon = MONTH_LONG
            .get(self.datetime.month.saturating_sub(1) as usize)
            .copied()
            .unwrap_or("January");
        format!("{wd}, {mon} {}, {}", self.datetime.day, self.datetime.year)
    }
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

pub fn format_utc_offset(offset_secs: i32) -> String {
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    if mins == 0 {
        format!("UTC {sign}{hours}")
    } else {
        format!("UTC {sign}{hours}:{mins:02}")
    }
}

fn format_padded_utc_offset_lower(offset_secs: i32) -> String {
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    format!("utc{sign}{hours:02}:{mins:02}")
}

/// Converts a Unix timestamp + fixed UTC offset into a civil date/time + weekday (`0 = Sunday`).
pub fn civil_from_unix_with_offset(unix_secs: i64, offset_secs: i32) -> (ManualDateTime, u32) {
    let local_secs = unix_secs.saturating_add(i64::from(offset_secs));
    let days = local_secs.div_euclid(86_400);
    let secs_of_day = local_secs.rem_euclid(86_400) as u32;
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    // 1970-01-01 was Thursday (4)
    let weekday = (days + 4).rem_euclid(7) as u32;

    // Howard Hinnant's civil-from-days algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(month <= 2)) as i32;

    (
        ManualDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        },
        weekday,
    )
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Computes a live `LocalClockSnapshot` for `timezone` at the current wall-clock instant.
pub fn snapshot_for_timezone(timezone: &str) -> LocalClockSnapshot {
    snapshot_for_timezone_at(timezone, now_unix_secs())
}

pub fn snapshot_for_timezone_at(timezone: &str, unix_secs: i64) -> LocalClockSnapshot {
    let (offset_secs, abbr) =
        resolve_timezone_offset_at(timezone, unix_secs).unwrap_or_else(|| (0, "UTC".to_string()));
    let (datetime, weekday) = civil_from_unix_with_offset(unix_secs, offset_secs);
    LocalClockSnapshot {
        datetime,
        weekday,
        utc_offset_secs: offset_secs,
        utc_offset_label: format_utc_offset(offset_secs),
        abbr,
    }
}

/// Formats the current time in a given UTC offset (e.g., for timezone picker rows).
pub fn format_time_for_offset(unix_secs: i64, offset_secs: i32, use_24h: bool) -> String {
    let (dt, _) = civil_from_unix_with_offset(unix_secs, offset_secs);
    if use_24h {
        format!("{:02}:{:02}", dt.hour, dt.minute)
    } else {
        let (h12, suffix) = match dt.hour {
            0 => (12, "AM"),
            1..=11 => (dt.hour, "AM"),
            12 => (12, "PM"),
            h => (h - 12, "PM"),
        };
        format!("{h12}:{:02} {suffix}", dt.minute)
    }
}

/// Parsed TZif runtime state + upcoming transition rule signature for DST-safe grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TzifRuleInfo {
    pub utc_offset_secs: i32,
    pub abbr: String,
    /// Upcoming offset-changing transitions `(unix_secs, new_utoff_secs)` over `[now, now + 3yr]`.
    pub future_transitions: Vec<(i64, i32)>,
}

const RULE_HORIZON_SECS: i64 = 3 * 365 * 86_400;

/// Resolves `(utc_offset_secs, abbr)` for an IANA timezone ID at `unix_secs` by reading
/// `/usr/share/zoneinfo/<timezone>` directly (pure, thread-safe, zero env mutation).
pub fn resolve_timezone_offset_at(timezone: &str, unix_secs: i64) -> Option<(i32, String)> {
    let info = resolve_timezone_rule_at(timezone, unix_secs)?;
    Some((info.utc_offset_secs, info.abbr))
}

/// Resolves current offset, abbreviation, and upcoming DST transition signature for `timezone`.
pub fn resolve_timezone_rule_at(timezone: &str, unix_secs: i64) -> Option<TzifRuleInfo> {
    if timezone == "UTC" || timezone == "Etc/UTC" || timezone == "GMT" {
        return Some(TzifRuleInfo {
            utc_offset_secs: 0,
            abbr: "UTC".to_string(),
            future_transitions: Vec::new(),
        });
    }
    if !is_safe_timezone_syntax(timezone) {
        return None;
    }
    let path = Path::new(ZONEINFO_DIR).join(timezone);
    let data = fs::read(path).ok()?;
    parse_tzif_rule_at(&data, unix_secs)
}

/// Pure RFC 8536 TZif v1/v2/v3 parser returning `(utoff_secs, abbr)` at `unix_secs`.
pub fn parse_tzif_offset_at(data: &[u8], unix_secs: i64) -> Option<(i32, String)> {
    let info = parse_tzif_rule_at(data, unix_secs)?;
    Some((info.utc_offset_secs, info.abbr))
}

/// Pure RFC 8536 TZif v1/v2/v3 parser returning current offset, abbreviation, and
/// offset-changing transitions within `[unix_secs, unix_secs + 3 years]`.
pub fn parse_tzif_rule_at(data: &[u8], unix_secs: i64) -> Option<TzifRuleInfo> {
    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let v1_isut = read_be_u32(data, 20)? as usize;
    let v1_isstd = read_be_u32(data, 24)? as usize;
    let v1_leap = read_be_u32(data, 28)? as usize;
    let v1_time = read_be_u32(data, 32)? as usize;
    let v1_type = read_be_u32(data, 36)? as usize;
    let v1_char = read_be_u32(data, 40)? as usize;

    let (block_start, is_64bit, timecnt, typecnt, charcnt) =
        if matches!(version, b'2' | b'3' | b'4') {
            let v1_payload = v1_time
                .checked_mul(5)?
                .checked_add(v1_type.checked_mul(6)?)?
                .checked_add(v1_char)?
                .checked_add(v1_leap.checked_mul(8)?)?
                .checked_add(v1_isstd)?
                .checked_add(v1_isut)?;
            let h2 = 44usize.checked_add(v1_payload)?;
            if data.len() < h2.checked_add(44)? || &data[h2..h2 + 4] != b"TZif" {
                return None;
            }
            let v2_time = read_be_u32(data, h2 + 32)? as usize;
            let v2_type = read_be_u32(data, h2 + 36)? as usize;
            let v2_char = read_be_u32(data, h2 + 40)? as usize;
            (h2 + 44, true, v2_time, v2_type, v2_char)
        } else {
            (44, false, v1_time, v1_type, v1_char)
        };

    if typecnt == 0 {
        return None;
    }

    let trans_elem_size = if is_64bit { 8usize } else { 4usize };
    let trans_bytes = timecnt.checked_mul(trans_elem_size)?;
    let idx_start = block_start.checked_add(trans_bytes)?;
    let ttinfo_start = idx_start.checked_add(timecnt)?;
    let chars_start = ttinfo_start.checked_add(typecnt.checked_mul(6)?)?;
    let chars_end = chars_start.checked_add(charcnt)?;
    if data.len() < chars_end {
        return None;
    }

    let mut transitions = Vec::with_capacity(timecnt);
    for i in 0..timecnt {
        let off = block_start + i * trans_elem_size;
        let t = if is_64bit {
            read_be_i64(data, off)?
        } else {
            i64::from(read_be_i32(data, off)?)
        };
        transitions.push(t);
    }

    let type_idx = if transitions.is_empty() || unix_secs < transitions[0] {
        // Use first standard (non-DST) ttinfo, falling back to index 0
        (0..typecnt)
            .find(|&i| data[ttinfo_start + i * 6 + 4] == 0)
            .unwrap_or(0)
    } else {
        let pos = transitions
            .partition_point(|&t| t <= unix_secs)
            .saturating_sub(1);
        let raw_idx = data[idx_start + pos] as usize;
        if raw_idx < typecnt {
            raw_idx
        } else {
            0
        }
    };

    let tt_off = ttinfo_start + type_idx * 6;
    let utoff = read_be_i32(data, tt_off)?;
    let desig_idx = data[tt_off + 5] as usize;
    let abbr = if desig_idx < charcnt {
        let slice = &data[chars_start + desig_idx..chars_end];
        let nul = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        String::from_utf8_lossy(&slice[..nul]).trim().to_string()
    } else {
        String::new()
    };

    // Collect offset-changing transitions in (unix_secs, unix_secs + 3yr]
    let horizon = unix_secs.saturating_add(RULE_HORIZON_SECS);
    let mut future_transitions = Vec::new();
    let mut prev_off = utoff;
    let start_pos = transitions.partition_point(|&t| t <= unix_secs);
    for (i, &t) in transitions.iter().enumerate().skip(start_pos) {
        if t > horizon {
            break;
        }
        let raw_idx = data[idx_start + i] as usize;
        if raw_idx < typecnt {
            if let Some(next_off) = read_be_i32(data, ttinfo_start + raw_idx * 6) {
                if next_off != prev_off {
                    future_transitions.push((t, next_off));
                    prev_off = next_off;
                }
            }
        }
    }

    Some(TzifRuleInfo {
        utc_offset_secs: utoff,
        abbr,
        future_transitions,
    })
}

fn read_be_u32(data: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

fn read_be_i32(data: &[u8], off: usize) -> Option<i32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(bytes))
}

fn read_be_i64(data: &[u8], off: usize) -> Option<i64> {
    let bytes: [u8; 8] = data.get(off..off + 8)?.try_into().ok()?;
    Some(i64::from_be_bytes(bytes))
}

// ── Parsers for `timedatectl` & `zoneinfo` ────────────────────────────────────

pub fn parse_timedatectl_show(raw: &str) -> SystemTimeStatus {
    let mut status = SystemTimeStatus::default();
    for line in raw.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let val = v.trim();
        match k.trim() {
            "Timezone" => {
                if !val.is_empty() {
                    status.timezone = val.to_string();
                }
            }
            "NTP" => status.ntp_enabled = parse_systemd_bool(val),
            "NTPSynchronized" => status.ntp_synchronized = parse_systemd_bool(val),
            "CanNTP" => status.can_ntp = parse_systemd_bool(val),
            "LocalRTC" => status.local_rtc = parse_systemd_bool(val),
            _ => {}
        }
    }
    status
}

pub fn merge_timesync_show(status: &mut SystemTimeStatus, raw: &str) {
    for line in raw.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let val = v.trim();
        match k.trim() {
            "ServerName" if !val.is_empty() => {
                status.timesync_server_name = Some(val.to_string());
            }
            "ServerAddress" if !val.is_empty() => {
                status.timesync_server_address = Some(val.to_string());
            }
            "PollIntervalUSec" if !val.is_empty() => {
                status.timesync_poll_interval = Some(val.to_string());
            }
            "NTPMessage" => {
                if let Some(ts) = extract_brace_field(val, "ReceiveTimestamp") {
                    if !ts.is_empty() && ts != "n/a" {
                        status.timesync_last_sync = Some(ts);
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn merge_timesync_status(status: &mut SystemTimeStatus, raw: &str) {
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Offset:") {
            let v = rest.trim();
            if !v.is_empty() {
                status.timesync_offset = Some(v.to_string());
            }
        }
    }
}

fn extract_brace_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let start = raw.find(&needle)? + needle.len();
    let rest = &raw[start..];
    let end = rest
        .find(',')
        .or_else(|| rest.find('}'))
        .unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

fn parse_systemd_bool(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "yes" | "true" | "1" | "on"
    )
}

pub fn parse_iso3166_tab(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.split('\t');
        let Some(code) = cols.next() else {
            continue;
        };
        let Some(name) = cols.next() else {
            continue;
        };
        let c = code.trim().to_ascii_uppercase();
        let n = name.trim().to_string();
        if !c.is_empty() && !n.is_empty() {
            map.insert(c, n);
        }
    }
    map
}

pub fn humanize_tz_segment(seg: &str) -> String {
    seg.replace('_', " ")
}

pub fn split_tz_region_city(id: &str) -> (String, String) {
    if id == "UTC" || id == "Etc/UTC" {
        return ("Universal".to_string(), "UTC".to_string());
    }
    if let Some((region, rest)) = id.split_once('/') {
        let city = rest
            .rsplit('/')
            .next()
            .map(humanize_tz_segment)
            .unwrap_or_else(|| humanize_tz_segment(rest));
        (humanize_tz_segment(region), city)
    } else {
        ("Other".to_string(), humanize_tz_segment(id))
    }
}

pub fn parse_zone1970_tab(
    raw: &str,
    countries: &HashMap<String, String>,
    unix_secs: i64,
) -> Vec<TimezoneEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let codes: Vec<String> = cols[0]
            .split(',')
            .map(|c| c.trim().to_ascii_uppercase())
            .filter(|c| !c.is_empty())
            .collect();
        let id = cols[2].trim().to_string();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let comment = cols
            .get(3)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let country_names: Vec<String> = codes
            .iter()
            .filter_map(|code| countries.get(code).cloned())
            .collect();
        let (region, city) = split_tz_region_city(&id);
        let rule = resolve_timezone_rule_at(&id, unix_secs).unwrap_or(TzifRuleInfo {
            utc_offset_secs: 0,
            abbr: String::new(),
            future_transitions: Vec::new(),
        });

        out.push(TimezoneEntry {
            id: id.clone(),
            region,
            city: city.clone(),
            country_codes: codes,
            country_names,
            comment,
            utc_offset_secs: rule.utc_offset_secs,
            utc_offset_label: format_utc_offset(rule.utc_offset_secs),
            abbr: rule.abbr,
            observes_dst: !rule.future_transitions.is_empty(),
            member_ids: vec![id],
            member_cities: vec![city],
        });
    }

    out
}

pub fn make_timezone_entry_for_id(
    id: &str,
    countries: &HashMap<String, String>,
    unix_secs: i64,
) -> TimezoneEntry {
    if id == "UTC" || id == "Etc/UTC" {
        return TimezoneEntry {
            id: id.to_string(),
            region: "Universal".to_string(),
            city: "UTC".to_string(),
            country_codes: Vec::new(),
            country_names: Vec::new(),
            comment: "Coordinated Universal Time".to_string(),
            utc_offset_secs: 0,
            utc_offset_label: format_utc_offset(0),
            abbr: "UTC".to_string(),
            observes_dst: false,
            member_ids: vec![id.to_string()],
            member_cities: vec!["UTC".to_string()],
        };
    }
    let _ = countries;
    let (region, city) = split_tz_region_city(id);
    let rule = resolve_timezone_rule_at(id, unix_secs).unwrap_or(TzifRuleInfo {
        utc_offset_secs: 0,
        abbr: String::new(),
        future_transitions: Vec::new(),
    });
    TimezoneEntry {
        id: id.to_string(),
        region,
        city: city.clone(),
        country_codes: Vec::new(),
        country_names: Vec::new(),
        comment: String::new(),
        utc_offset_secs: rule.utc_offset_secs,
        utc_offset_label: format_utc_offset(rule.utc_offset_secs),
        abbr: rule.abbr,
        observes_dst: !rule.future_transitions.is_empty(),
        member_ids: vec![id.to_string()],
        member_cities: vec![city],
    }
}

/// Curated priority order of major world cities so grouped Windows-style timezone rows
/// surface recognizable cities first (e.g. `New York, Toronto, Detroit` instead of `Iqaluit`).
const PROMINENT_TIMEZONE_IDS: &[&str] = &[
    "UTC",
    "Pacific/Honolulu",
    "America/Anchorage",
    "America/Los_Angeles",
    "America/Vancouver",
    "America/Tijuana",
    "America/Phoenix",
    "America/Denver",
    "America/Edmonton",
    "America/Chicago",
    "America/Mexico_City",
    "America/Winnipeg",
    "America/Regina",
    "America/New_York",
    "America/Toronto",
    "America/Detroit",
    "America/Bogota",
    "America/Lima",
    "America/Havana",
    "America/Halifax",
    "America/Caracas",
    "America/La_Paz",
    "America/Santiago",
    "America/St_Johns",
    "America/Sao_Paulo",
    "America/Argentina/Buenos_Aires",
    "America/Montevideo",
    "Atlantic/Azores",
    "Atlantic/Cape_Verde",
    "Atlantic/Reykjavik",
    "Europe/London",
    "Europe/Dublin",
    "Europe/Lisbon",
    "Africa/Casablanca",
    "Africa/Abidjan",
    "Europe/Berlin",
    "Europe/Paris",
    "Europe/Rome",
    "Europe/Madrid",
    "Europe/Warsaw",
    "Europe/Amsterdam",
    "Europe/Vienna",
    "Europe/Brussels",
    "Europe/Prague",
    "Europe/Zurich",
    "Europe/Stockholm",
    "Europe/Budapest",
    "Europe/Belgrade",
    "Africa/Lagos",
    "Africa/Algiers",
    "Africa/Tunis",
    "Europe/Kyiv",
    "Europe/Helsinki",
    "Europe/Athens",
    "Europe/Bucharest",
    "Europe/Sofia",
    "Europe/Riga",
    "Europe/Tallinn",
    "Europe/Vilnius",
    "Africa/Cairo",
    "Asia/Jerusalem",
    "Asia/Beirut",
    "Africa/Johannesburg",
    "Africa/Maputo",
    "Europe/Kaliningrad",
    "Europe/Moscow",
    "Europe/Istanbul",
    "Europe/Minsk",
    "Asia/Riyadh",
    "Asia/Baghdad",
    "Africa/Nairobi",
    "Asia/Qatar",
    "Asia/Amman",
    "Asia/Tehran",
    "Asia/Dubai",
    "Asia/Baku",
    "Asia/Tbilisi",
    "Asia/Yerevan",
    "Asia/Kabul",
    "Asia/Karachi",
    "Asia/Tashkent",
    "Asia/Almaty",
    "Asia/Yekaterinburg",
    "Asia/Kolkata",
    "Asia/Colombo",
    "Asia/Kathmandu",
    "Asia/Dhaka",
    "Asia/Bishkek",
    "Asia/Omsk",
    "Asia/Yangon",
    "Asia/Bangkok",
    "Asia/Jakarta",
    "Asia/Ho_Chi_Minh",
    "Asia/Novosibirsk",
    "Asia/Shanghai",
    "Asia/Singapore",
    "Asia/Hong_Kong",
    "Asia/Taipei",
    "Asia/Manila",
    "Australia/Perth",
    "Asia/Tokyo",
    "Asia/Seoul",
    "Australia/Adelaide",
    "Australia/Darwin",
    "Australia/Sydney",
    "Australia/Melbourne",
    "Australia/Brisbane",
    "Asia/Vladivostok",
    "Pacific/Guam",
    "Pacific/Auckland",
    "Pacific/Fiji",
];

fn prominent_timezone_rank(id: &str) -> usize {
    PROMINENT_TIMEZONE_IDS
        .iter()
        .position(|&p| p == id)
        .unwrap_or(usize::MAX)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum TimezoneRuleKey {
    Utc,
    Rule(i32, Vec<(i64, i32)>),
}

/// Groups raw IANA entries into Windows-style entries sharing the exact same current UTC offset
/// AND upcoming DST transition schedule, preventing duplicate rows without breaking DST.
pub fn group_timezones_by_rule(
    raw_entries: Vec<TimezoneEntry>,
    unix_secs: i64,
) -> Vec<TimezoneEntry> {
    let mut buckets: HashMap<TimezoneRuleKey, Vec<TimezoneEntry>> = HashMap::new();

    for entry in raw_entries {
        let key = if entry.id == "UTC" || entry.id == "Etc/UTC" {
            TimezoneRuleKey::Utc
        } else {
            let rule = resolve_timezone_rule_at(&entry.id, unix_secs).unwrap_or(TzifRuleInfo {
                utc_offset_secs: entry.utc_offset_secs,
                abbr: entry.abbr.clone(),
                future_transitions: Vec::new(),
            });
            TimezoneRuleKey::Rule(rule.utc_offset_secs, rule.future_transitions)
        };
        buckets.entry(key).or_default().push(entry);
    }

    let mut grouped = Vec::with_capacity(buckets.len());
    for (key, mut members) in buckets {
        members.sort_by(|a, b| {
            prominent_timezone_rank(&a.id)
                .cmp(&prominent_timezone_rank(&b.id))
                .then_with(|| a.city.cmp(&b.city))
                .then_with(|| a.id.cmp(&b.id))
        });

        let Some(primary) = members.first().cloned() else {
            continue;
        };

        let observes_dst = match &key {
            TimezoneRuleKey::Utc => false,
            TimezoneRuleKey::Rule(_, trans) => !trans.is_empty(),
        };

        let mut member_ids = Vec::with_capacity(members.len());
        let mut member_cities = Vec::with_capacity(members.len());
        let mut seen_cities = HashSet::new();
        let mut country_codes = Vec::new();
        let mut seen_codes = HashSet::new();
        let mut country_names = Vec::new();
        let mut seen_countries = HashSet::new();

        for m in &members {
            member_ids.push(m.id.clone());
            if seen_cities.insert(m.city.clone()) {
                member_cities.push(m.city.clone());
            }
            for c in &m.country_codes {
                if seen_codes.insert(c.clone()) {
                    country_codes.push(c.clone());
                }
            }
            for cn in &m.country_names {
                if seen_countries.insert(cn.clone()) {
                    country_names.push(cn.clone());
                }
            }
        }

        let comment = if members.len() == 1 {
            primary.comment
        } else {
            String::new()
        };

        grouped.push(TimezoneEntry {
            id: primary.id,
            region: primary.region,
            city: primary.city,
            country_codes,
            country_names,
            comment,
            utc_offset_secs: primary.utc_offset_secs,
            utc_offset_label: format_utc_offset(primary.utc_offset_secs),
            abbr: primary.abbr,
            observes_dst,
            member_ids,
            member_cities,
        });
    }

    grouped.sort_by(|a, b| {
        a.utc_offset_secs
            .cmp(&b.utc_offset_secs)
            .then_with(|| (a.id != "UTC").cmp(&(b.id != "UTC")))
            .then_with(|| a.observes_dst.cmp(&b.observes_dst))
            .then_with(|| prominent_timezone_rank(&a.id).cmp(&prominent_timezone_rank(&b.id)))
            .then_with(|| a.city.cmp(&b.city))
            .then_with(|| a.id.cmp(&b.id))
    });
    grouped
}

/// Discovers civil IANA timezones from `/usr/share/zoneinfo/zone1970.tab`, enriches them
/// with ISO-3166 country names and live TZif offsets/DST rules, and groups zones that share
/// identical offset + DST transition schedules into Windows-style deduplicated rows.
pub fn discover_timezones(active_tz: Option<&str>) -> Vec<TimezoneEntry> {
    let unix_secs = now_unix_secs();
    let countries = fs::read_to_string(ISO3166_TAB)
        .map(|raw| parse_iso3166_tab(&raw))
        .unwrap_or_default();

    let mut entries = fs::read_to_string(ZONE1970_TAB)
        .map(|raw| parse_zone1970_tab(&raw, &countries, unix_secs))
        .unwrap_or_else(|_| curated_fallback_timezones(unix_secs));

    if !entries.iter().any(|e| e.id == "UTC") {
        entries.push(make_timezone_entry_for_id("UTC", &countries, unix_secs));
    }
    if let Some(active) = active_tz {
        let trimmed = active.trim();
        if !trimmed.is_empty() && !entries.iter().any(|e| e.id == trimmed) {
            entries.push(make_timezone_entry_for_id(trimmed, &countries, unix_secs));
        }
    }

    group_timezones_by_rule(entries, unix_secs)
}

pub fn curated_fallback_timezones(unix_secs: i64) -> Vec<TimezoneEntry> {
    let presets: &[(&str, &str, &str)] = &[
        ("UTC", "", "Coordinated Universal Time"),
        ("Pacific/Honolulu", "United States", "Hawaii"),
        ("America/Los_Angeles", "United States", "Pacific"),
        ("America/Denver", "United States", "Mountain"),
        ("America/Chicago", "United States", "Central"),
        ("America/New_York", "United States", "Eastern"),
        ("America/Toronto", "Canada", "Eastern"),
        ("America/Sao_Paulo", "Brazil", ""),
        ("Europe/London", "United Kingdom", ""),
        ("Europe/Paris", "France", ""),
        ("Europe/Berlin", "Germany", ""),
        ("Europe/Warsaw", "Poland", ""),
        ("Europe/Kyiv", "Ukraine", ""),
        ("Europe/Athens", "Greece", ""),
        ("Asia/Dubai", "United Arab Emirates", ""),
        ("Asia/Kolkata", "India", ""),
        ("Asia/Bangkok", "Thailand", ""),
        ("Asia/Singapore", "Singapore", ""),
        ("Asia/Tokyo", "Japan", ""),
        ("Asia/Seoul", "South Korea", ""),
        ("Australia/Sydney", "Australia", ""),
        ("Pacific/Auckland", "New Zealand", ""),
    ];

    presets
        .iter()
        .map(|&(id, country, comment)| {
            let (region, city) = split_tz_region_city(id);
            let rule = resolve_timezone_rule_at(id, unix_secs).unwrap_or(TzifRuleInfo {
                utc_offset_secs: 0,
                abbr: String::new(),
                future_transitions: Vec::new(),
            });
            TimezoneEntry {
                id: id.to_string(),
                region,
                city: city.clone(),
                country_codes: Vec::new(),
                country_names: if country.is_empty() {
                    Vec::new()
                } else {
                    vec![country.to_string()]
                },
                comment: comment.to_string(),
                utc_offset_secs: rule.utc_offset_secs,
                utc_offset_label: format_utc_offset(rule.utc_offset_secs),
                abbr: rule.abbr,
                observes_dst: !rule.future_transitions.is_empty(),
                member_ids: vec![id.to_string()],
                member_cities: vec![city],
            }
        })
        .collect()
}

/// Scores a timezone against a lowercase search query. Lower score = better match.
/// Returns `None` if any whitespace-separated token fails to match.
pub fn score_timezone_search_match(query_lower: &str, tz: &TimezoneEntry) -> Option<(u8, i32)> {
    let q = query_lower.trim();
    if q.is_empty() {
        return Some((10, tz.utc_offset_secs));
    }

    let city_l = tz.city.to_ascii_lowercase();
    let id_l = tz.id.to_ascii_lowercase();
    let region_l = tz.region.to_ascii_lowercase();
    let comment_l = tz.comment.to_ascii_lowercase();
    let abbr_l = tz.abbr.to_ascii_lowercase();
    let offset_l = tz.utc_offset_label.to_ascii_lowercase();
    let offset_short = format_short_utc_offset(tz.utc_offset_secs);
    let offset_padded = format_padded_utc_offset_lower(tz.utc_offset_secs);
    let member_cities_l: Vec<String> = tz
        .member_cities
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let member_ids_l: Vec<String> = tz
        .member_ids
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let countries_l: Vec<String> = tz
        .country_names
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let codes_l: Vec<String> = tz
        .country_codes
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let mut best_rank: u8 = 9;
    for tok in q.split_whitespace() {
        let tok_rank = if city_l == tok
            || id_l == tok
            || abbr_l == tok
            || member_cities_l.iter().any(|c| c == tok)
            || member_ids_l.iter().any(|m| m == tok)
        {
            0
        } else if city_l.starts_with(tok) || member_cities_l.iter().any(|c| c.starts_with(tok)) {
            1
        } else if countries_l.iter().any(|c| c.starts_with(tok)) || codes_l.iter().any(|c| c == tok)
        {
            2
        } else if id_l.starts_with(tok)
            || member_ids_l.iter().any(|m| m.starts_with(tok))
            || offset_l == tok
            || offset_short == tok
            || offset_padded == tok
            || offset_l.contains(tok)
            || offset_short.contains(tok)
            || offset_padded.contains(tok)
        {
            3
        } else if city_l.contains(tok)
            || id_l.contains(tok)
            || member_cities_l.iter().any(|c| c.contains(tok))
            || member_ids_l.iter().any(|m| m.contains(tok))
            || abbr_l.starts_with(tok)
        {
            4
        } else if countries_l.iter().any(|c| c.contains(tok))
            || region_l.contains(tok)
            || comment_l.contains(tok)
            || (tok == "dst" && tz.observes_dst)
        {
            5
        } else {
            return None;
        };
        best_rank = best_rank.min(tok_rank);
    }

    Some((best_rank, tz.utc_offset_secs))
}

fn format_short_utc_offset(offset_secs: i32) -> String {
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let h = abs / 3600;
    let m = (abs % 3600) / 60;
    if m == 0 {
        format!("utc{sign}{h}")
    } else {
        format!("utc{sign}{h}:{m:02}")
    }
}

// ── Live System Queries & Mutations (`timedatectl` / `systemd-timesyncd`) ────

pub fn query_system_time_status() -> SystemTimeStatus {
    let mut status = Command::new("timedatectl")
        .arg("show")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_timedatectl_show(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(fallback_time_status_from_etc);

    if let Ok(out) = Command::new("timedatectl").arg("show-timesync").output() {
        if out.status.success() {
            merge_timesync_show(&mut status, &String::from_utf8_lossy(&out.stdout));
        }
    }
    if let Ok(out) = Command::new("timedatectl").arg("timesync-status").output() {
        if out.status.success() {
            merge_timesync_status(&mut status, &String::from_utf8_lossy(&out.stdout));
        }
    }

    status
}

fn fallback_time_status_from_etc() -> SystemTimeStatus {
    let mut status = SystemTimeStatus::default();
    if let Ok(target) = fs::read_link("/etc/localtime") {
        let s = target.to_string_lossy();
        if let Some((_, tz)) = s.split_once("zoneinfo/") {
            if !tz.is_empty() {
                status.timezone = tz.to_string();
            }
        }
    }
    status
}

pub fn is_safe_timezone_syntax(tz: &str) -> bool {
    let t = tz.trim();
    if t.is_empty() || t.len() > 128 || t.starts_with('/') || t.ends_with('/') || t.contains("..") {
        return false;
    }
    t.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
}

pub fn validate_timezone_id(tz: &str, check_zoneinfo: bool) -> io::Result<String> {
    let trimmed = tz.trim();
    if !is_safe_timezone_syntax(trimmed) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid timezone identifier: '{tz}'"),
        ));
    }
    if check_zoneinfo {
        let path = Path::new(ZONEINFO_DIR).join(trimmed);
        if !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("timezone '{trimmed}' not found in {ZONEINFO_DIR}"),
            ));
        }
    }
    Ok(trimmed.to_string())
}

pub fn set_system_timezone(tz: &str, dry_run: bool) -> io::Result<String> {
    let valid = validate_timezone_id(tz, !dry_run || Path::new(ZONEINFO_DIR).is_dir())?;
    if dry_run {
        return Ok(format!("[dry-run] timedatectl set-timezone {valid}"));
    }
    run_timedatectl(&["set-timezone", &valid])?;
    // Refresh glibc timezone cache in this process and restart sfwbar so the taskbar clock updates.
    extern "C" {
        fn tzset();
    }
    // SAFETY: `tzset()` is standard POSIX libc and TZ env var is not being mutated concurrently.
    unsafe {
        tzset();
    }
    let _ = crate::taskbar::restart_sfwbar();
    let _ = Command::new("kanso-calendar").arg("reload").status();
    Ok(format!("Time zone set to {valid}."))
}

pub fn set_system_ntp(enabled: bool, dry_run: bool) -> io::Result<String> {
    let flag = if enabled { "true" } else { "false" };
    if dry_run {
        return Ok(format!("[dry-run] timedatectl set-ntp {flag}"));
    }
    run_timedatectl(&["set-ntp", flag])?;
    if enabled {
        Ok("Automatic network time sync enabled.".to_string())
    } else {
        Ok("Automatic network time sync disabled — manual clock unlocked.".to_string())
    }
}

pub fn sync_system_time_now(dry_run: bool) -> io::Result<String> {
    if dry_run {
        return Ok(
            "[dry-run] timedatectl set-ntp true && systemctl restart systemd-timesyncd.service"
                .to_string(),
        );
    }
    let status = query_system_time_status();
    if !status.ntp_enabled {
        run_timedatectl(&["set-ntp", "true"])?;
    }
    run_systemctl(&["restart", "systemd-timesyncd.service"])?;
    Ok("Triggered immediate NTP time synchronization.".to_string())
}

pub fn set_system_manual_time(dt: ManualDateTime, dry_run: bool) -> io::Result<String> {
    dt.validate()?;
    let formatted = dt.format_timedatectl();
    if dry_run {
        return Ok(format!("[dry-run] timedatectl set-time \"{formatted}\""));
    }
    run_timedatectl(&["set-time", &formatted])?;
    let _ = crate::taskbar::restart_sfwbar();
    let _ = Command::new("kanso-calendar").arg("reload").status();
    Ok(format!("System date & time set to {formatted}."))
}

pub fn set_system_local_rtc(local_rtc: bool, dry_run: bool) -> io::Result<String> {
    let flag = if local_rtc { "1" } else { "0" };
    if dry_run {
        return Ok(format!("[dry-run] timedatectl set-local-rtc {flag}"));
    }
    run_timedatectl(&["set-local-rtc", flag])?;
    if local_rtc {
        Ok("Hardware clock (RTC) set to local time.".to_string())
    } else {
        Ok("Hardware clock (RTC) set to UTC (recommended).".to_string())
    }
}

fn run_timedatectl(args: &[&str]) -> io::Result<()> {
    let out = Command::new("timedatectl").args(args).output()?;
    classify_systemd_output("timedatectl", out)
}

fn run_systemctl(args: &[&str]) -> io::Result<()> {
    let out = Command::new("systemctl").args(args).output()?;
    classify_systemd_output("systemctl", out)
}

fn classify_systemd_output(tool: &str, out: std::process::Output) -> io::Result<()> {
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("access denied")
        || lower.contains("not authorized")
        || lower.contains("authentication")
        || lower.contains("dismissed")
        || lower.contains("polkit")
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Authentication cancelled or not authorized.",
        ));
    }
    if stderr.is_empty() {
        Err(io::Error::other(format!(
            "{tool} failed with status {}",
            out.status.code().unwrap_or(1)
        )))
    } else {
        Err(io::Error::other(stderr))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timedatectl_show_and_timesync() {
        let raw = "\
Timezone=America/New_York
LocalRTC=no
CanNTP=yes
NTP=yes
NTPSynchronized=yes
TimeUSec=Mon 2026-12-07 11:07:21 EST
";
        let mut status = parse_timedatectl_show(raw);
        assert_eq!(status.timezone, "America/New_York");
        assert!(!status.local_rtc);
        assert!(status.can_ntp);
        assert!(status.ntp_enabled);
        assert!(status.ntp_synchronized);

        let ts_show = "\
ServerName=2.arch.pool.ntp.org
ServerAddress=176.9.157.155
PollIntervalUSec=34min 8s
NTPMessage={ Leap=0, Version=4, ReceiveTimestamp=Mon 2026-12-07 11:06:01 EST, PacketCount=42 }
";
        merge_timesync_show(&mut status, ts_show);
        assert_eq!(
            status.timesync_server_name.as_deref(),
            Some("2.arch.pool.ntp.org")
        );
        assert_eq!(
            status.timesync_server_address.as_deref(),
            Some("176.9.157.155")
        );
        assert_eq!(status.timesync_poll_interval.as_deref(), Some("34min 8s"));
        assert_eq!(
            status.timesync_last_sync.as_deref(),
            Some("Mon 2026-12-07 11:06:01 EST")
        );

        merge_timesync_status(
            &mut status,
            "       Offset: +10.423ms\n        Delay: 235ms\n",
        );
        assert_eq!(status.timesync_offset.as_deref(), Some("+10.423ms"));
        assert!(status.sync_summary_line().contains("2.arch.pool.ntp.org"));
        assert!(status.sync_summary_line().contains("offset +10.423ms"));
    }

    #[test]
    fn civil_date_conversion_handles_epoch_and_leap_years() {
        let (epoch, wd) = civil_from_unix_with_offset(0, 0);
        assert_eq!(epoch.year, 1970);
        assert_eq!(epoch.month, 1);
        assert_eq!(epoch.day, 1);
        assert_eq!(epoch.hour, 0);
        assert_eq!(epoch.minute, 0);
        assert_eq!(epoch.second, 0);
        assert_eq!(wd, 4); // Thursday

        // 2024-02-29 23:59:59 UTC = 1709251199
        let (leap, wd_leap) = civil_from_unix_with_offset(1_709_251_199, 0);
        assert_eq!(leap.year, 2024);
        assert_eq!(leap.month, 2);
        assert_eq!(leap.day, 29);
        assert_eq!(leap.hour, 23);
        assert_eq!(leap.minute, 59);
        assert_eq!(leap.second, 59);
        assert_eq!(wd_leap, 4); // Thursday

        // With +05:30 offset from 2024-02-29 23:59:59 UTC -> 2024-03-01 05:29:59 Friday
        let (ist, wd_ist) = civil_from_unix_with_offset(1_709_251_199, 5 * 3600 + 30 * 60);
        assert_eq!(ist.year, 2024);
        assert_eq!(ist.month, 3);
        assert_eq!(ist.day, 1);
        assert_eq!(ist.hour, 5);
        assert_eq!(ist.minute, 29);
        assert_eq!(ist.second, 59);
        assert_eq!(wd_ist, 5);
    }

    #[test]
    fn manual_datetime_parse_and_validation() {
        let dt = ManualDateTime::parse("2026-12-07 14:35:09").unwrap();
        assert_eq!(dt.format_timedatectl(), "2026-12-07 14:35:09");

        let dt_short = ManualDateTime::parse("2026-02-28 08:05").unwrap();
        assert_eq!(dt_short.format_timedatectl(), "2026-02-28 08:05:00");

        // 2026 is not a leap year
        assert!(ManualDateTime::parse("2026-02-29 12:00:00").is_err());
        // 2028 is a leap year
        assert!(ManualDateTime::parse("2028-02-29 12:00:00").is_ok());
        assert!(ManualDateTime::parse("2026-13-01 00:00:00").is_err());
        assert!(ManualDateTime::parse("2026-01-01 24:00:00").is_err());
    }

    #[test]
    fn tzif_parser_resolves_system_zoneinfo_files() {
        if !Path::new(ZONEINFO_DIR).is_dir() {
            return;
        }
        // Winter timestamp: 2026-12-07 12:00:00 UTC
        let winter_ts = 1_796_644_800;
        let (ny_off, ny_abbr) = resolve_timezone_offset_at("America/New_York", winter_ts).unwrap();
        assert_eq!(ny_off, -5 * 3600);
        assert_eq!(ny_abbr, "EST");

        // Summer timestamp: 2026-07-07 12:00:00 UTC
        let summer_ts = 1_783_425_600;
        let (ny_s_off, ny_s_abbr) =
            resolve_timezone_offset_at("America/New_York", summer_ts).unwrap();
        assert_eq!(ny_s_off, -4 * 3600);
        assert_eq!(ny_s_abbr, "EDT");

        let (tok_off, tok_abbr) = resolve_timezone_offset_at("Asia/Tokyo", winter_ts).unwrap();
        assert_eq!(tok_off, 9 * 3600);
        assert_eq!(tok_abbr, "JST");

        let (kol_off, kol_abbr) = resolve_timezone_offset_at("Asia/Kolkata", winter_ts).unwrap();
        assert_eq!(kol_off, 5 * 3600 + 30 * 60);
        assert_eq!(kol_abbr, "IST");
    }

    #[test]
    fn parses_iso3166_and_zone1970_and_scores_search() {
        let countries = parse_iso3166_tab("US\tUnited States\nUA\tUkraine\nJP\tJapan\n");
        let zones = parse_zone1970_tab(
            "US\t+404251-0740023\tAmerica/New_York\tEastern (most areas)\n\
             UA\t+5026+03031\tEurope/Kyiv\tmost of Ukraine\n\
             JP\t+353916+1394441\tAsia/Tokyo\n",
            &countries,
            1_796_644_800,
        );
        assert_eq!(zones.len(), 3);
        assert_eq!(zones[0].city, "New York");
        assert_eq!(zones[0].country_names, vec!["United States"]);
        assert!(score_timezone_search_match("new york", &zones[0]).is_some());
        assert!(score_timezone_search_match("ukraine", &zones[1]).is_some());
        assert!(score_timezone_search_match("kyiv", &zones[1]).is_some());
        assert!(score_timezone_search_match("jp", &zones[2]).is_some());
        assert!(score_timezone_search_match("mars", &zones[0]).is_none());
    }

    #[test]
    fn validates_timezone_identifiers_and_dry_runs() {
        assert!(validate_timezone_id("../etc/passwd", false).is_err());
        assert!(validate_timezone_id("/America/New_York", false).is_err());
        assert!(validate_timezone_id("America/New_York", false).is_ok());

        let msg = set_system_timezone("UTC", true).unwrap();
        assert!(msg.contains("timedatectl set-timezone UTC"));
        let ntp = set_system_ntp(true, true).unwrap();
        assert!(ntp.contains("timedatectl set-ntp true"));
        let sync = sync_system_time_now(true).unwrap();
        assert!(sync.contains("systemd-timesyncd.service"));
        let dt = ManualDateTime::parse("2026-12-07 10:30:00").unwrap();
        let man = set_system_manual_time(dt, true).unwrap();
        assert!(man.contains("2026-12-07 10:30:00"));
        let rtc = set_system_local_rtc(false, true).unwrap();
        assert!(rtc.contains("set-local-rtc 0"));
    }

    #[test]
    fn formats_compact_utc_offsets_and_places_offset_first() {
        assert_eq!(format_utc_offset(0), "UTC +0");
        assert_eq!(format_utc_offset(3 * 3600), "UTC +3");
        assert_eq!(format_utc_offset(-5 * 3600), "UTC -5");
        assert_eq!(format_utc_offset(12 * 3600), "UTC +12");
        assert_eq!(format_utc_offset(5 * 3600 + 30 * 60), "UTC +5:30");
        assert_eq!(format_utc_offset(-3 * 3600 - 30 * 60), "UTC -3:30");
        assert_eq!(format_utc_offset(5 * 3600 + 45 * 60), "UTC +5:45");

        let utc = make_timezone_entry_for_id("UTC", &HashMap::new(), 1_796_644_800);
        assert_eq!(utc.picker_title(), "UTC +0 · Coordinated Universal Time");
        assert_eq!(utc.button_label(), "UTC +0 · Coordinated Universal Time");

        let grouped = TimezoneEntry {
            id: "Europe/Kyiv".to_string(),
            region: "Europe".to_string(),
            city: "Kyiv".to_string(),
            country_codes: vec!["UA".to_string(), "FI".to_string()],
            country_names: vec!["Ukraine".to_string(), "Finland".to_string()],
            comment: String::new(),
            utc_offset_secs: 2 * 3600,
            utc_offset_label: format_utc_offset(2 * 3600),
            abbr: "EET".to_string(),
            observes_dst: true,
            member_ids: vec![
                "Europe/Kyiv".to_string(),
                "Europe/Helsinki".to_string(),
                "Europe/Athens".to_string(),
            ],
            member_cities: vec![
                "Kyiv".to_string(),
                "Helsinki".to_string(),
                "Athens".to_string(),
            ],
        };
        assert_eq!(grouped.picker_title(), "UTC +2 · Kyiv, Helsinki, Athens");
        assert_eq!(grouped.button_label(), "UTC +2 · Kyiv");
        assert_eq!(
            grouped.button_label_for("Europe/Helsinki"),
            "UTC +2 · Helsinki"
        );
        assert!(grouped.contains_id("Europe/Helsinki"));
        assert_eq!(grouped.resolve_target_id("helsinki"), "Europe/Helsinki");
        assert_eq!(grouped.resolve_target_id(""), "Europe/Kyiv");
        assert!(score_timezone_search_match("utc +2", &grouped).is_some());
        assert!(score_timezone_search_match("utc+2", &grouped).is_some());
        assert!(score_timezone_search_match("+02:00", &grouped).is_some());
        assert!(score_timezone_search_match("helsinki", &grouped).is_some());
    }

    #[test]
    fn groups_by_transition_rule_without_merging_distinct_dst_schedules() {
        if !Path::new(ZONEINFO_DIR).is_dir() {
            return;
        }
        let winter_ts = 1_796_644_800; // 2026-12-07 12:00:00 UTC
        let countries = fs::read_to_string(ISO3166_TAB)
            .map(|r| parse_iso3166_tab(&r))
            .unwrap_or_default();
        let raw_ids = [
            "UTC",
            "Europe/Kyiv",
            "Europe/Helsinki",
            "Europe/Sofia",
            "Africa/Cairo",
            "Asia/Jerusalem",
            "Africa/Maputo",
            "America/Denver",
            "America/Phoenix",
            "Europe/Moscow",
            "Europe/Istanbul",
        ];
        let raw: Vec<TimezoneEntry> = raw_ids
            .iter()
            .map(|id| make_timezone_entry_for_id(id, &countries, winter_ts))
            .collect();
        let grouped = group_timezones_by_rule(raw, winter_ts);

        // Kyiv, Helsinki, Sofia share identical EU EET/EEST transitions -> 1 group
        let eu_eet = grouped
            .iter()
            .find(|g| g.contains_id("Europe/Kyiv"))
            .expect("EU EET group present");
        assert!(eu_eet.contains_id("Europe/Helsinki"));
        assert!(eu_eet.contains_id("Europe/Sofia"));
        assert!(eu_eet.observes_dst);
        assert!(eu_eet.picker_title().starts_with("UTC +2 · "));

        // Cairo, Jerusalem, and Maputo (no DST) must stay separate from Kyiv
        assert!(!eu_eet.contains_id("Africa/Cairo"));
        assert!(!eu_eet.contains_id("Asia/Jerusalem"));
        assert!(!eu_eet.contains_id("Africa/Maputo"));

        // Denver (DST) and Phoenix (no DST) share UTC -7 in winter but must not merge
        let denver = grouped
            .iter()
            .find(|g| g.contains_id("America/Denver"))
            .expect("Denver present");
        let phoenix = grouped
            .iter()
            .find(|g| g.contains_id("America/Phoenix"))
            .expect("Phoenix present");
        assert!(denver.observes_dst);
        assert!(!phoenix.observes_dst);
        assert!(!denver.contains_id("America/Phoenix"));

        // Moscow and Istanbul share permanent UTC +3 -> merged into one non-DST group
        let msk = grouped
            .iter()
            .find(|g| g.contains_id("Europe/Moscow"))
            .expect("Moscow present");
        assert!(msk.contains_id("Europe/Istanbul"));
        assert!(!msk.observes_dst);
        assert!(msk.picker_title().starts_with("UTC +3 · "));
    }
}

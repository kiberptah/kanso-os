use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::fmt;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MONTH_NAMES: [&str; 12] = [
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

pub const MONTH_SHORT_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub const WEEKDAY_NAMES_MON: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

pub const WEEKDAY_SHORT_MON: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
pub const WEEKDAY_SHORT_SUN: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CivilDate {
    pub year: i32,
    /// 1..=12
    pub month: u8,
    /// 1..=31
    pub day: u8,
}

impl CivilDate {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=12).contains(&month) {
            return None;
        }
        let max_d = days_in_month(year, month);
        if day < 1 || day > max_d {
            return None;
        }
        Some(Self { year, month, day })
    }

    pub fn key(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn parse_key(raw: &str) -> Option<Self> {
        let mut parts = raw.trim().split('-');
        let y: i32 = parts.next()?.parse().ok()?;
        let m: u8 = parts.next()?.parse().ok()?;
        let d: u8 = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Self::new(y, m, d)
    }

    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    pub fn from_days_since_epoch(z: i64) -> Self {
        let (year, month, day) = civil_from_days(z);
        Self { year, month, day }
    }

    pub fn add_days(self, delta: i64) -> Self {
        Self::from_days_since_epoch(self.days_since_epoch() + delta)
    }

    /// 0 = Monday .. 6 = Sunday.
    pub fn weekday_mon0(self) -> u8 {
        // 1970-01-01 was Thursday (mon0 = 3).
        (self.days_since_epoch() + 3).rem_euclid(7) as u8
    }

    /// 0 = Sunday .. 6 = Saturday.
    pub fn weekday_sun0(self) -> u8 {
        (self.weekday_mon0() + 1) % 7
    }

    pub fn is_weekend(self) -> bool {
        let wd = self.weekday_mon0();
        wd == 5 || wd == 6
    }

    pub fn weekday_name(self) -> &'static str {
        WEEKDAY_NAMES_MON[self.weekday_mon0() as usize]
    }

    pub fn month_name(self) -> &'static str {
        MONTH_NAMES[(self.month.saturating_sub(1) as usize).min(11)]
    }

    pub fn month_short(self) -> &'static str {
        MONTH_SHORT_NAMES[(self.month.saturating_sub(1) as usize).min(11)]
    }

    /// ISO-8601 week number (1..=53).
    pub fn iso_week(self) -> u8 {
        // Thursday of the same ISO week determines the ISO week-year.
        let wd = i64::from(self.weekday_mon0()); // 0=Mon..6=Sun
        let thu = self.add_days(3 - wd);
        let jan1 = CivilDate {
            year: thu.year,
            month: 1,
            day: 1,
        };
        let doy = thu.days_since_epoch() - jan1.days_since_epoch(); // 0-based
        ((doy / 7) + 1) as u8
    }

    pub fn format_long_subtitle(self) -> String {
        format!(
            "{}, {} {}",
            self.weekday_name(),
            self.month_short(),
            self.day
        )
    }

    pub fn format_short(self) -> String {
        format!("{} {}", self.month_short(), self.day)
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub date: CivilDate,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub utc_offset_secs: i32,
}

/// Refreshes glibc's cached local timezone from `/etc/localtime` so live timezone
/// changes via `timedatectl set-timezone` take effect immediately without restarting.
pub fn refresh_local_timezone() {
    extern "C" {
        fn tzset();
    }
    // SAFETY: `tzset()` is standard POSIX libc and `TZ` is not mutated concurrently.
    unsafe {
        tzset();
    }
}

impl LocalDateTime {
    pub fn now() -> Self {
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self::from_unix(unix)
    }

    pub fn from_unix(unix_secs: i64) -> Self {
        let t = unix_secs as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let res = unsafe { libc::localtime_r(&t, &mut tm) };
        if res.is_null() {
            let days = unix_secs.div_euclid(86_400);
            let rem = unix_secs.rem_euclid(86_400);
            return Self {
                date: CivilDate::from_days_since_epoch(days),
                hour: (rem / 3600) as u8,
                minute: ((rem % 3600) / 60) as u8,
                second: (rem % 60) as u8,
                utc_offset_secs: 0,
            };
        }
        Self {
            date: CivilDate {
                year: tm.tm_year + 1900,
                month: (tm.tm_mon + 1).clamp(1, 12) as u8,
                day: tm.tm_mday.clamp(1, 31) as u8,
            },
            hour: tm.tm_hour.clamp(0, 23) as u8,
            minute: tm.tm_min.clamp(0, 59) as u8,
            second: tm.tm_sec.clamp(0, 59) as u8,
            utc_offset_secs: tm.tm_gmtoff as i32,
        }
    }

    pub fn format_hm(self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn format_hm_mode(self, use_24h: bool) -> (String, Option<&'static str>) {
        if use_24h {
            (self.format_hm(), None)
        } else {
            let h12 = match self.hour % 12 {
                0 => 12,
                h => h,
            };
            let meridiem = if self.hour >= 12 { "PM" } else { "AM" };
            (format!("{h12}:{:02}", self.minute), Some(meridiem))
        }
    }

    pub fn format_sec(self) -> String {
        format!(":{:02}", self.second)
    }

    pub fn format_utc_offset(self) -> String {
        format_utc_offset(self.utc_offset_secs)
    }
}

pub fn format_utc_offset(offset_secs: i32) -> String {
    let sign = if offset_secs >= 0 { '+' } else { '-' };
    let abs = offset_secs.unsigned_abs();
    let h = abs / 3600;
    let m = (abs % 3600) / 60;
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

pub fn days_in_month(year: i32, month: u8) -> u8 {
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

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
pub fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Howard Hinnant's days-to-civil algorithm (from days since 1970-01-01).
pub fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m as u8, d as u8)
}

pub fn step_month(year: i32, month: u8, delta: i32) -> (i32, u8) {
    let total = (year * 12) + (i32::from(month) - 1) + delta;
    let ny = total.div_euclid(12);
    let nm = total.rem_euclid(12) as u8 + 1;
    (ny, nm)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarCell {
    pub date: CivilDate,
    pub in_current_month: bool,
}

/// Builds the fixed 42-cell (6-week) calendar grid for `(year, month)`.
pub fn build_month_grid(year: i32, month: u8, week_starts_on_sunday: bool) -> [CalendarCell; 42] {
    let first = CivilDate {
        year,
        month,
        day: 1,
    };
    let leading = if week_starts_on_sunday {
        i64::from(first.weekday_sun0())
    } else {
        i64::from(first.weekday_mon0())
    };
    let start_day = first.days_since_epoch() - leading;
    let mut cells = [CalendarCell {
        date: first,
        in_current_month: true,
    }; 42];
    for (idx, slot) in cells.iter_mut().enumerate() {
        let d = CivilDate::from_days_since_epoch(start_day + idx as i64);
        *slot = CalendarCell {
            date: d,
            in_current_month: d.year == year && d.month == month,
        };
    }
    cells
}

/// Returns the ISO-8601 week number for a 7-cell calendar grid row.
///
/// Uses the Thursday cell of the row (`col 3` in Monday-first grids, `col 4` in
/// Sunday-first grids) so Sunday-first weeks are not off-by-one from the Mon–Sat
/// ISO week that makes up 6 of the 7 cells in the row.
pub fn row_iso_week(row_cells: &[CalendarCell], week_starts_on_sunday: bool) -> u8 {
    let thu_idx = if week_starts_on_sunday { 4 } else { 3 };
    row_cells
        .get(thu_idx)
        .or_else(|| row_cells.first())
        .map_or(1, |c| c.date.iso_week())
}

/// Resolves the user's Display Language locale (`LC_ALL` -> `LC_MESSAGES` -> `LANG`),
/// intentionally ignoring `LC_TIME` so Regional Formats (e.g. `de_DE.UTF-8` for 24h /
/// DD.MM.YYYY / Monday-first) never override the UI's display language.
pub fn display_locale_name() -> Option<String> {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Localized month and weekday display names resolved from the user's Display Language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarLocaleNames {
    pub months: [String; 12],
    pub months_short: [String; 12],
    pub weekdays_mon: [String; 7],
    pub weekdays_short_mon: [String; 7],
}

impl Default for CalendarLocaleNames {
    fn default() -> Self {
        Self::english()
    }
}

impl CalendarLocaleNames {
    pub fn english() -> Self {
        Self {
            months: MONTH_NAMES.map(str::to_string),
            months_short: MONTH_SHORT_NAMES.map(str::to_string),
            weekdays_mon: WEEKDAY_NAMES_MON.map(str::to_string),
            weekdays_short_mon: WEEKDAY_SHORT_MON.map(str::to_string),
        }
    }

    pub fn from_env() -> Self {
        Self::for_locale(display_locale_name().as_deref())
    }

    /// Loads month and weekday names for `locale` using POSIX `nl_langinfo_l`,
    /// falling back cleanly to English if `locale` is English/C/POSIX or unavailable.
    pub fn for_locale(locale: Option<&str>) -> Self {
        let Some(raw) = locale.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::english();
        };
        let lower = raw.to_ascii_lowercase();
        if lower == "c"
            || lower == "posix"
            || lower.starts_with("c.")
            || lower == "en"
            || lower.starts_with("en_")
            || lower.starts_with("en-")
        {
            return Self::english();
        }
        let Ok(c_loc) = CString::new(raw) else {
            return Self::english();
        };

        // SAFETY: `c_loc` is a valid NUL-terminated C string; `newlocale` returns
        // a valid locale handle or NULL, and we always free non-null handles.
        let loc = unsafe { libc::newlocale(libc::LC_TIME_MASK, c_loc.as_ptr(), ptr::null_mut()) };
        if loc.is_null() {
            return Self::english();
        }

        let query = |item: libc::nl_item, fallback: &str| -> String {
            // SAFETY: `loc` is a valid non-null `locale_t` returned by `newlocale`.
            let ptr = unsafe { libc::nl_langinfo_l(item, loc) };
            if ptr.is_null() {
                return fallback.to_string();
            }
            // SAFETY: `nl_langinfo_l` returns a NUL-terminated string valid for `loc`'s lifetime.
            let raw_s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
            let cleaned = raw_s.trim().trim_end_matches('.');
            if cleaned.is_empty() {
                fallback.to_string()
            } else {
                title_case_first(cleaned)
            }
        };

        const MON_ITEMS: [libc::nl_item; 12] = [
            libc::MON_1,
            libc::MON_2,
            libc::MON_3,
            libc::MON_4,
            libc::MON_5,
            libc::MON_6,
            libc::MON_7,
            libc::MON_8,
            libc::MON_9,
            libc::MON_10,
            libc::MON_11,
            libc::MON_12,
        ];
        const ABMON_ITEMS: [libc::nl_item; 12] = [
            libc::ABMON_1,
            libc::ABMON_2,
            libc::ABMON_3,
            libc::ABMON_4,
            libc::ABMON_5,
            libc::ABMON_6,
            libc::ABMON_7,
            libc::ABMON_8,
            libc::ABMON_9,
            libc::ABMON_10,
            libc::ABMON_11,
            libc::ABMON_12,
        ];
        // POSIX DAY_1 is Sunday, DAY_2 is Monday .. DAY_7 is Saturday.
        const DAY_ITEMS_MON: [libc::nl_item; 7] = [
            libc::DAY_2,
            libc::DAY_3,
            libc::DAY_4,
            libc::DAY_5,
            libc::DAY_6,
            libc::DAY_7,
            libc::DAY_1,
        ];
        const ABDAY_ITEMS_MON: [libc::nl_item; 7] = [
            libc::ABDAY_2,
            libc::ABDAY_3,
            libc::ABDAY_4,
            libc::ABDAY_5,
            libc::ABDAY_6,
            libc::ABDAY_7,
            libc::ABDAY_1,
        ];

        let months = std::array::from_fn(|i| query(MON_ITEMS[i], MONTH_NAMES[i]));
        let months_short = std::array::from_fn(|i| query(ABMON_ITEMS[i], MONTH_SHORT_NAMES[i]));
        let weekdays_mon = std::array::from_fn(|i| query(DAY_ITEMS_MON[i], WEEKDAY_NAMES_MON[i]));
        let weekdays_short_mon = std::array::from_fn(|i| {
            let s = query(ABDAY_ITEMS_MON[i], WEEKDAY_SHORT_MON[i]);
            s.chars().take(3).collect()
        });

        // SAFETY: `loc` is non-null and no longer referenced after this point.
        unsafe { libc::freelocale(loc) };

        Self {
            months,
            months_short,
            weekdays_mon,
            weekdays_short_mon,
        }
    }

    pub fn month_name(&self, month_1_to_12: u8) -> &str {
        &self.months[(month_1_to_12.saturating_sub(1) as usize).min(11)]
    }

    pub fn month_short(&self, month_1_to_12: u8) -> &str {
        &self.months_short[(month_1_to_12.saturating_sub(1) as usize).min(11)]
    }

    pub fn weekday_name_mon0(&self, mon0: u8) -> &str {
        &self.weekdays_mon[(mon0 as usize).min(6)]
    }

    pub fn weekday_headers(&self, week_starts_on_sunday: bool) -> [&str; 7] {
        if week_starts_on_sunday {
            [
                &self.weekdays_short_mon[6],
                &self.weekdays_short_mon[0],
                &self.weekdays_short_mon[1],
                &self.weekdays_short_mon[2],
                &self.weekdays_short_mon[3],
                &self.weekdays_short_mon[4],
                &self.weekdays_short_mon[5],
            ]
        } else {
            [
                &self.weekdays_short_mon[0],
                &self.weekdays_short_mon[1],
                &self.weekdays_short_mon[2],
                &self.weekdays_short_mon[3],
                &self.weekdays_short_mon[4],
                &self.weekdays_short_mon[5],
                &self.weekdays_short_mon[6],
            ]
        }
    }

    pub fn format_long_subtitle(&self, date: CivilDate) -> String {
        format!(
            "{}, {} {}",
            self.weekday_name_mon0(date.weekday_mon0()),
            self.month_short(date.month),
            date.day
        )
    }

    pub fn format_short(&self, date: CivilDate) -> String {
        format!("{} {}", self.month_short(date.month), date.day)
    }
}

fn title_case_first(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(s.len());
    for c in first.to_uppercase() {
        out.push(c);
    }
    out.push_str(chars.as_str());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_names_default_english_and_honor_explicit_display_locale() {
        let en = CalendarLocaleNames::for_locale(Some("en_US.UTF-8"));
        assert_eq!(en.month_name(12), "December");
        assert_eq!(
            en.weekday_headers(false),
            ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
        );
        assert_eq!(en.weekday_headers(true)[0], "Su");

        let fallback = CalendarLocaleNames::for_locale(Some("xx_INVALID.UTF-8"));
        assert_eq!(fallback, en);

        // If de_DE.UTF-8 is compiled on this host, verify localized names resolve cleanly.
        let de = CalendarLocaleNames::for_locale(Some("de_DE.UTF-8"));
        if de.month_name(12) != "December" {
            assert_eq!(de.month_name(12), "Dezember");
            assert_eq!(de.weekday_name_mon0(3), "Donnerstag");
        }
    }

    #[test]
    fn civil_roundtrip_and_leap_years() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(1900));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);

        for days in [-5000, 0, 19_000, 20_797, 25_000] {
            let d = CivilDate::from_days_since_epoch(days);
            assert_eq!(d.days_since_epoch(), days);
        }
    }

    #[test]
    fn verifies_dec_10_2026_weekday_and_iso_week() {
        let d = CivilDate::new(2026, 12, 10).unwrap();
        assert_eq!(d.weekday_name(), "Thursday");
        assert_eq!(d.iso_week(), 50);
        assert!(!d.is_weekend());

        let sat = CivilDate::new(2026, 12, 12).unwrap();
        assert!(sat.is_weekend());
    }

    #[test]
    fn builds_42_cell_month_grid_correctly() {
        // Dec 2026 starts on Tuesday -> Monday-first has 1 leading day (Nov 30).
        let grid = build_month_grid(2026, 12, false);
        assert_eq!(grid[0].date, CivilDate::new(2026, 11, 30).unwrap());
        assert!(!grid[0].in_current_month);
        assert_eq!(grid[1].date, CivilDate::new(2026, 12, 1).unwrap());
        assert!(grid[1].in_current_month);
        assert_eq!(grid[31].date, CivilDate::new(2026, 12, 31).unwrap());
        assert_eq!(grid[32].date, CivilDate::new(2027, 1, 1).unwrap());
        assert!(!grid[32].in_current_month);
        assert_eq!(row_iso_week(&grid[0..7], false), 49);
        assert_eq!(row_iso_week(&grid[7..14], false), 50);

        // Sunday-first has 2 leading days (Nov 29, Nov 30), and row 0 still represents ISO W49
        // (Mon Nov 30..Sat Dec 5) rather than Sun Nov 29's W48.
        let sun_grid = build_month_grid(2026, 12, true);
        assert_eq!(sun_grid[0].date, CivilDate::new(2026, 11, 29).unwrap());
        assert_eq!(sun_grid[2].date, CivilDate::new(2026, 12, 1).unwrap());
        assert_eq!(row_iso_week(&sun_grid[0..7], true), 49);
        assert_eq!(row_iso_week(&sun_grid[7..14], true), 50);
    }

    #[test]
    fn steps_months_across_year_boundaries() {
        assert_eq!(step_month(2026, 12, 1), (2027, 1));
        assert_eq!(step_month(2026, 1, -1), (2025, 12));
        assert_eq!(step_month(2026, 6, -18), (2024, 12));
    }
}

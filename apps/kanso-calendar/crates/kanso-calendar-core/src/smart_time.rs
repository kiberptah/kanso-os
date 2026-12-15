/// Result of catching a valid 24-hour time token (`h:mm` or `hh:mm`) in user text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaughtTime {
    /// Exact matched slice (e.g. `"9:30"` or `"17:45"`).
    pub token: String,
    /// Hour in `0..=23`.
    pub hour: u8,
    /// Minute in `0..=59`.
    pub minute: u8,
    /// Byte offset start within the input string (for Pango attribute spans).
    pub byte_start: usize,
    /// Byte offset end (exclusive) within the input string.
    pub byte_end: usize,
}

fn is_left_boundary(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    prev.is_ascii_whitespace() || matches!(prev, b'(' | b'[' | b'{' | b',' | b';' | b'@')
}

fn is_right_boundary(bytes: &[u8], idx: usize) -> bool {
    if idx >= bytes.len() {
        return true;
    }
    let next = bytes[idx];
    next.is_ascii_whitespace()
        || matches!(
            next,
            b'.' | b',' | b';' | b'!' | b'?' | b')' | b']' | b'}' | b'-'
        )
}

/// Scans `text` for the first valid 24-hour time token (`h:mm` or `hh:mm`, `0:00`..`23:59`)
/// bounded by whitespace or punctuation. Works at any position in the string.
pub fn find_time_in_text(text: &str) -> Option<CaughtTime> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b':' && i >= 1 && i + 2 < len {
            let m1 = bytes[i + 1];
            let m2 = bytes[i + 2];
            if m1.is_ascii_digit() && m2.is_ascii_digit() {
                let minute = (m1 - b'0') * 10 + (m2 - b'0');
                let end = i + 3;
                // Must have a valid right boundary (reject e.g. `12:34:56` or `12:345` or `12:30pm`? Wait: check boundary).
                if minute <= 59 && is_right_boundary(bytes, end) {
                    // Check 2-digit hour first, then 1-digit hour.
                    let two_digit = if i >= 2
                        && bytes[i - 2].is_ascii_digit()
                        && bytes[i - 1].is_ascii_digit()
                        && is_left_boundary(bytes, i - 2)
                    {
                        let h = (bytes[i - 2] - b'0') * 10 + (bytes[i - 1] - b'0');
                        (h <= 23).then_some((i - 2, h))
                    } else {
                        None
                    };

                    let one_digit = if two_digit.is_none()
                        && bytes[i - 1].is_ascii_digit()
                        && is_left_boundary(bytes, i - 1)
                    {
                        Some((i - 1, bytes[i - 1] - b'0'))
                    } else {
                        None
                    };

                    if let Some((start, hour)) = two_digit.or(one_digit) {
                        return Some(CaughtTime {
                            token: text[start..end].to_string(),
                            hour,
                            minute,
                            byte_start: start,
                            byte_end: end,
                        });
                    }
                }
            }
        }
        i += 1;
    }

    None
}

/// Removes the caught time token from `raw` and normalizes whitespace & surrounding
/// empty wrappers/punctuation to produce a clean scheduled event title.
pub fn strip_time_from_title(raw: &str, caught: &CaughtTime) -> String {
    let mut before = raw.get(..caught.byte_start).unwrap_or("");
    let mut after = raw.get(caught.byte_end..).unwrap_or("");

    // Strip matching empty brackets that solely wrapped the time token, e.g. `(17:00) Sync`.
    let before_trim = before.trim_end();
    let after_trim = after.trim_start();
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
        if let (Some(b_rest), Some(a_rest)) = (
            before_trim.strip_suffix(open),
            after_trim.strip_prefix(close),
        ) {
            before = b_rest;
            after = a_rest;
            break;
        }
    }

    // Strip a standalone leading `@` or preposition `at` immediately preceding the time token
    // (e.g. `Sync @17:00` -> `Sync`, `Call Alex at 9:30 tomorrow` -> `Call Alex tomorrow`).
    if let Some(b_rest) = before.strip_suffix('@') {
        if b_rest.is_empty() || b_rest.ends_with(char::is_whitespace) {
            before = b_rest;
        }
    } else {
        let trimmed_b = before.trim_end();
        if trimmed_b.len() >= 2 && trimmed_b[trimmed_b.len() - 2..].eq_ignore_ascii_case("at") {
            let prefix = &trimmed_b[..trimmed_b.len() - 2];
            if prefix.is_empty() || prefix.ends_with(char::is_whitespace) {
                before = prefix;
            }
        }
    }

    let b = before.split_whitespace().collect::<Vec<_>>().join(" ");
    let a = after.split_whitespace().collect::<Vec<_>>().join(" ");

    let cleaned = match (b.is_empty(), a.is_empty()) {
        (true, true) => String::new(),
        (true, false) => a
            .trim_start_matches([',', ';', ':', '-'])
            .trim()
            .to_string(),
        (false, true) => b.trim_end_matches([',', ';']).trim().to_string(),
        (false, false) => {
            if a.starts_with(['.', ',', ';', '!', '?']) {
                format!("{b}{a}")
            } else {
                format!("{b} {a}")
            }
        }
    };

    if cleaned.is_empty() {
        "Scheduled item".to_string()
    } else {
        cleaned
    }
}

pub fn format_hm(hour: u8, minute: u8) -> String {
    format!("{:02}:{:02}", hour.min(23), minute.min(59))
}

/// Returns the nearest next whole hour `(hour, 0)` after `(now_hour, now_minute)`
/// (e.g. `17:21 -> (18, 0)`, `23:45 -> (0, 0)`).
pub fn next_full_hour(now_hour: u8, _now_minute: u8) -> (u8, u8) {
    (((now_hour % 24) + 1) % 24, 0)
}

pub fn format_hm_mode(hour: u8, minute: u8, use_24h: bool) -> String {
    let h = hour.min(23);
    let m = minute.min(59);
    if use_24h {
        format!("{h:02}:{m:02}")
    } else {
        let h12 = match h % 12 {
            0 => 12,
            v => v,
        };
        let mer = if h >= 12 { "PM" } else { "AM" };
        format!("{h12}:{m:02} {mer}")
    }
}

pub fn format_duration_short(duration_minutes: u16) -> String {
    if duration_minutes == 0 {
        String::new()
    } else if duration_minutes.is_multiple_of(60) {
        format!("{}h", duration_minutes / 60)
    } else if duration_minutes > 60 {
        format!("{}h {}m", duration_minutes / 60, duration_minutes % 60)
    } else {
        format!("{duration_minutes}m")
    }
}

/// Adjusts event duration (in minutes, clamped to `0..=480`) in ergonomic scroll increments:
/// 5-minute steps below 30m, 15-minute steps from 30m to 2h, and 30-minute steps above 2h.
pub fn step_duration_minutes(current_min: u16, delta: i32) -> u16 {
    const MAX_DURATION_MIN: u16 = 480;
    let mut cur = current_min.min(MAX_DURATION_MIN);
    let steps = delta.unsigned_abs();
    if delta > 0 {
        for _ in 0..steps {
            cur = if cur < 30 {
                ((cur / 5) + 1) * 5
            } else if cur < 120 {
                ((cur / 15) + 1) * 15
            } else {
                (((cur / 30) + 1) * 30).min(MAX_DURATION_MIN)
            };
        }
    } else if delta < 0 {
        for _ in 0..steps {
            cur = if cur == 0 {
                0
            } else if cur <= 30 {
                ((cur - 1) / 5) * 5
            } else if cur <= 120 {
                ((cur - 1) / 15) * 15
            } else {
                ((cur - 1) / 30) * 30
            };
        }
    }
    cur.min(MAX_DURATION_MIN)
}

pub fn format_time_range(hour: u8, minute: u8, duration_minutes: u16) -> String {
    format_time_range_mode(hour, minute, duration_minutes, true)
}

pub fn format_time_range_mode(
    hour: u8,
    minute: u8,
    duration_minutes: u16,
    use_24h: bool,
) -> String {
    let start = format_hm_mode(hour, minute, use_24h);
    if duration_minutes == 0 {
        return start;
    }
    let end_total = (u32::from(hour) * 60 + u32::from(minute) + u32::from(duration_minutes)) % 1440;
    let end = format_hm_mode((end_total / 60) as u8, (end_total % 60) as u8, use_24h);
    format!("{start} – {end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_24h_time_at_start_middle_and_end() {
        let a = find_time_in_text("17:00 Team sync").unwrap();
        assert_eq!((a.hour, a.minute, a.byte_start, a.byte_end), (17, 0, 0, 5));
        assert_eq!(strip_time_from_title("17:00 Team sync", &a), "Team sync");

        let b = find_time_in_text("Call Alex at 9:30 tomorrow").unwrap();
        assert_eq!((b.hour, b.minute, b.token.as_str()), (9, 30, "9:30"));
        assert_eq!(
            strip_time_from_title("Call Alex at 9:30 tomorrow", &b),
            "Call Alex tomorrow"
        );
        let b2 = find_time_in_text("Team chat 17:00").unwrap();
        assert_eq!(strip_time_from_title("Team chat 17:00", &b2), "Team chat");

        let c = find_time_in_text("Evening run 23:59.").unwrap();
        assert_eq!((c.hour, c.minute, c.token.as_str()), (23, 59, "23:59"));
        assert_eq!(
            strip_time_from_title("Evening run 23:59.", &c),
            "Evening run."
        );

        let d = find_time_in_text("0:05 Midnight check").unwrap();
        assert_eq!((d.hour, d.minute, d.token.as_str()), (0, 5, "0:05"));

        let e = find_time_in_text("(17:00) Standup").unwrap();
        assert_eq!((e.hour, e.minute, e.token.as_str()), (17, 0, "17:00"));
        assert_eq!(strip_time_from_title("(17:00) Standup", &e), "Standup");

        let f = find_time_in_text("Dentist @14:15").unwrap();
        assert_eq!((f.hour, f.minute, f.token.as_str()), (14, 15, "14:15"));
        assert_eq!(strip_time_from_title("Dentist @14:15", &f), "Dentist");

        let g = find_time_in_text("17:00, Sync").unwrap();
        assert_eq!(strip_time_from_title("17:00, Sync", &g), "Sync");
    }

    #[test]
    fn rejects_out_of_range_and_non_time_tokens() {
        assert!(find_time_in_text("24:00 nope").is_none());
        assert!(find_time_in_text("12:60 nope").is_none());
        assert!(find_time_in_text("99:10 nope").is_none());
        assert!(find_time_in_text("http://12:30/test").is_none());
        assert!(find_time_in_text("ratio 16:9 screen").is_none());
        assert!(find_time_in_text("12:34:56 timestamp").is_none());
        assert!(find_time_in_text("Buy coffee").is_none());
    }

    #[test]
    fn formats_ranges_and_durations() {
        assert_eq!(format_time_range(10, 0, 0), "10:00");
        assert_eq!(format_time_range(10, 0, 30), "10:00 – 10:30");
        assert_eq!(format_time_range(23, 30, 60), "23:30 – 00:30");
        assert_eq!(
            format_time_range_mode(17, 0, 30, false),
            "5:00 PM – 5:30 PM"
        );
        assert_eq!(format_hm_mode(0, 5, false), "12:05 AM");
        assert_eq!(format_duration_short(15), "15m");
        assert_eq!(format_duration_short(60), "1h");
        assert_eq!(format_duration_short(120), "2h");

        assert_eq!(step_duration_minutes(0, 1), 5);
        assert_eq!(step_duration_minutes(25, 1), 30);
        assert_eq!(step_duration_minutes(30, 1), 45);
        assert_eq!(step_duration_minutes(120, 1), 150);
        assert_eq!(step_duration_minutes(150, -1), 120);
        assert_eq!(step_duration_minutes(45, -1), 30);
        assert_eq!(step_duration_minutes(5, -1), 0);
        assert_eq!(step_duration_minutes(0, -1), 0);
        assert_eq!(step_duration_minutes(7, 1), 10);
        assert_eq!(step_duration_minutes(7, -1), 5);
        assert_eq!(next_full_hour(17, 21), (18, 0));
        assert_eq!(next_full_hour(17, 0), (18, 0));
        assert_eq!(next_full_hour(23, 59), (0, 0));
    }
}

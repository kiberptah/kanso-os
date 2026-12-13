//! Six complete weeks around a selected civil date. UTC keeps local daylight
//! saving changes out of day arithmetic. Weekdays use GLib's Monday = 1.
use glib::DateTime;
use std::{process::Command, sync::OnceLock};

pub const DAYS: usize = 6 * 7;

// glibc numbers weekdays relative to the LC_TIME epoch. Sunday is the
// default in the C locale, while some locales use a Monday epoch.
fn week_start(info: &str) -> Option<i32> {
    let mut lines = info.lines();
    let first = lines
        .next()?
        .parse::<i32>()
        .ok()
        .filter(|n| (1..=7).contains(n))?;
    match lines.next()? {
        "19971130" => Some(if first == 1 { 7 } else { first - 1 }),
        "19971201" => Some(first),
        _ => None,
    }
}

pub struct Month {
    pub selected: DateTime,
    week_start: i32,
}

impl Month {
    pub fn today() -> Self {
        static FIRST: OnceLock<i32> = OnceLock::new();
        let first = FIRST.get_or_init(|| {
            Command::new("/usr/bin/locale")
                .args(["first_weekday", "week-1stday"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| week_start(std::str::from_utf8(&o.stdout).ok()?))
                .unwrap_or(7)
        });
        Self::new(&DateTime::now_local().unwrap(), *first)
    }

    fn new(date: &DateTime, week_start: i32) -> Self {
        let selected =
            DateTime::from_utc(date.year(), date.month(), date.day_of_month(), 0, 0, 0.).unwrap();
        Self {
            selected,
            week_start,
        }
    }

    pub fn selected_index(&self) -> usize {
        let day = self.selected.day_of_month() - 1;
        let offset = (self.selected.day_of_week() - day - self.week_start).rem_euclid(7);
        (day + offset) as usize
    }

    pub fn cell(&self, index: usize) -> Option<DateTime> {
        self.selected
            .add_days(index as i32 - self.selected_index() as i32)
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_offsets_are_relative_to_the_epoch() {
        assert_eq!(week_start("1\n19971130\n"), Some(7));
        assert_eq!(week_start("2\n19971130\n"), Some(1));
        assert_eq!(week_start("1\n19971201\n"), Some(1));
        assert_eq!(week_start("0\n19971130\n"), None);
    }

    #[test]
    fn headings_and_days_share_the_same_columns() {
        for first in 1..=7 {
            for month in 1..=12 {
                let initial = DateTime::from_utc(2026, month, 1, 0, 0, 0.).unwrap();
                let grid = Month::new(&initial, first);
                assert!(grid.selected_index() < 7);
                assert_eq!(grid.cell(grid.selected_index()).unwrap(), initial);
                for i in 0..DAYS {
                    assert_eq!(
                        grid.cell(i).unwrap().day_of_week(),
                        (first - 1 + i as i32) % 7 + 1
                    );
                }
            }
        }
    }

    #[test]
    fn leap_days_and_sixth_weeks() {
        let leap = DateTime::from_utc(2028, 2, 29, 0, 0, 0.).unwrap();
        let grid = Month::new(&leap, 7);
        assert_eq!(grid.cell(grid.selected_index() + 1).unwrap().month(), 3);
        assert_eq!(leap.add_months(12).unwrap().day_of_month(), 28);
        let last = Month::new(&DateTime::from_utc(2026, 8, 31, 0, 0, 0.).unwrap(), 7);
        assert_eq!(last.selected_index(), 36);
        assert_eq!(last.cell(41).unwrap().day_of_month(), 5);
    }
}

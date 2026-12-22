//! Small, offline answers. A query must parse completely before it becomes a result.

use color::{parse_color, Hsl, Srgb};
use jiff::{tz::TimeZone, Timestamp};
use std::{fs, sync::OnceLock};

/// No bare numbers or partial expressions in ordinary launcher results.
pub fn calculate(query: &str) -> Option<String> {
    let query = query.trim();
    if query.len() > 512
        || !matches!(
            query.chars().next()?,
            '0'..='9' | '.' | '(' | '+' | '-' | '−'
        )
    {
        return None;
    }
    let query = query
        .to_ascii_lowercase()
        .replace('×', "*")
        .replace('÷', "/")
        .replace('−', "-");
    if query.split_whitespace().any(|s| matches!(s, "to" | "in")) {
        return convert(&query);
    }
    let mut parser = Expression {
        rest: &query,
        has_operation: false,
    };
    let value = parser.parse(0, 0)?;
    (parser.rest.is_empty() && parser.has_operation).then(|| decimal(value))
}

fn decimal(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if value.fract() == 0.0 && value.abs() < 1e21 {
        return value.to_string();
    }
    if !(1e-6..1e15).contains(&value.abs()) {
        let scientific = format!("{value:.12e}");
        let (digits, power) = scientific.split_once('e').unwrap();
        return format!(
            "{}e{power}",
            digits.trim_end_matches('0').trim_end_matches('.')
        );
    }
    format!("{value:.10}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

struct Expression<'a> {
    rest: &'a str,
    has_operation: bool,
}

impl Expression<'_> {
    fn number(&mut self) -> Option<f64> {
        let digits = self
            .rest
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        let tail = match digits.strip_prefix('e') {
            Some(exp) => exp
                .trim_start_matches(['+', '-'])
                .trim_start_matches(|c: char| c.is_ascii_digit()),
            None => digits,
        };
        let value: f64 = self.rest[..self.rest.len() - tail.len()].parse().ok()?;
        self.rest = tail;
        value.is_finite().then_some(value)
    }

    // Precedence climbing. Bound recursion from parentheses, signs and right-associative powers.
    fn parse(&mut self, min_precedence: u8, depth: u8) -> Option<f64> {
        if depth > 32 {
            return None;
        }
        self.rest = self.rest.trim_start();
        let mut lhs = match self.rest.as_bytes().first()? {
            b'(' => {
                self.rest = &self.rest[1..];
                let inner = self.parse(0, depth + 1)?;
                self.rest = self.rest.strip_prefix(')')?;
                inner
            }
            sign @ (b'+' | b'-') => {
                self.rest = &self.rest[1..];
                self.parse(3, depth + 1)? * if *sign == b'-' { -1.0 } else { 1.0 }
            }
            _ => self.number()?,
        };
        loop {
            self.rest = self.rest.trim_start();
            // A trailing percentage belongs to its operand, even in 100 / 25%.
            // With a following number, e.g. 8 % 3, it is a remainder instead.
            if let Some(after) = self.rest.strip_prefix('%').map(str::trim_start) {
                if after.is_empty() || after.starts_with([')', '+', '-', '*', '/', '^']) {
                    self.has_operation = true;
                    self.rest = after;
                    lhs /= 100.0;
                    continue;
                }
            }
            let (op, precedence) = match self.rest.as_bytes().first().copied() {
                Some(c @ (b'+' | b'-')) => (c, 1),
                Some(c @ (b'*' | b'/' | b'%')) => (c, 2),
                Some(b'^') => (b'^', 3),
                _ => break,
            };
            if precedence < min_precedence {
                break;
            }
            self.has_operation = true;
            self.rest = self.rest[1..].trim_start();
            let percent_of = op == b'%'
                && self
                    .rest
                    .strip_prefix("of")
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace));
            if percent_of {
                self.rest = &self.rest[2..];
            }
            let rhs = self.parse(precedence + u8::from(op != b'^'), depth + 1)?;
            lhs = match op {
                b'+' => lhs + rhs,
                b'-' => lhs - rhs,
                b'*' => lhs * rhs,
                b'/' => lhs / rhs,
                b'%' if percent_of => lhs / 100.0 * rhs,
                b'%' => lhs % rhs,
                b'^' => lhs.powf(rhs),
                _ => unreachable!(),
            };
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }
}

fn convert(query: &str) -> Option<String> {
    let words: Vec<_> = query.split_whitespace().collect();
    let (number, source, target) = match words.as_slice() {
        [input, "to" | "in", target @ ("dec" | "hex" | "oct" | "bin")] => {
            let value = if let Some(hex) = input.strip_prefix("0x") {
                u128::from_str_radix(hex, 16).ok()?
            } else if let Some(octal) = input.strip_prefix("0o") {
                u128::from_str_radix(octal, 8).ok()?
            } else if let Some(binary) = input.strip_prefix("0b") {
                u128::from_str_radix(binary, 2).ok()?
            } else {
                input.parse::<u128>().ok()?
            };
            return Some(match *target {
                "hex" => format!("{value:#x}"),
                "oct" => format!("{value:#o}"),
                "bin" => format!("{value:#b}"),
                _ => value.to_string(),
            });
        }
        [input, "to" | "in", target] => {
            let (number, source) =
                input.split_at(input.find(|c: char| c.is_ascii_alphabetic() || c == '°')?);
            (number, source, *target)
        }
        [number, source, "to" | "in", target] => (*number, *source, *target),
        _ => return None,
    };
    let value: f64 = number.parse().ok()?;
    let (from, scale, zero, _) = unit(source)?;
    let (to, divisor, offset, symbol) = unit(target)?;
    if from != to {
        return None;
    }
    let result = (value - zero) * scale / divisor + offset;
    result
        .is_finite()
        .then(|| format!("{} {symbol}", decimal(result)))
}

/// Dimension, scale, reading at the reference zero, and display symbol.
fn unit(name: &str) -> Option<(&'static str, f64, f64, &'static str)> {
    Some(match name {
        "mm" => ("length", 0.001, 0., "mm"),
        "cm" => ("length", 0.01, 0., "cm"),
        "m" => ("length", 1., 0., "m"),
        "km" => ("length", 1000., 0., "km"),
        "in" | "inch" | "inches" => ("length", 0.0254, 0., "in"),
        "ft" | "foot" | "feet" => ("length", 0.3048, 0., "ft"),
        "yd" => ("length", 0.9144, 0., "yd"),
        "mi" | "mile" | "miles" => ("length", 1609.344, 0., "mi"),
        "g" => ("mass", 1., 0., "g"),
        "kg" => ("mass", 1000., 0., "kg"),
        "oz" => ("mass", 28.349523125, 0., "oz"),
        "lb" | "lbs" => ("mass", 453.59237, 0., "lb"),
        "c" | "°c" | "celsius" => ("temperature", 1., 0., "°C"),
        "f" | "°f" | "fahrenheit" => ("temperature", 5. / 9., 32., "°F"),
        "k" | "kelvin" => ("temperature", 1., 273.15, "K"),
        "ms" => ("time", 0.001, 0., "ms"),
        "s" | "sec" | "second" | "seconds" => ("time", 1., 0., "s"),
        "min" | "minute" | "minutes" => ("time", 60., 0., "min"),
        "h" | "hr" | "hour" | "hours" => ("time", 3600., 0., "h"),
        "d" | "day" | "days" => ("time", 86400., 0., "d"),
        "km/h" | "kph" => ("speed", 1., 0., "km/h"),
        "mph" => ("speed", 1.609344, 0., "mph"),
        "m/s" => ("speed", 3.6, 0., "m/s"),
        "b" | "bytes" => ("bytes", 1., 0., "B"),
        "kb" => ("bytes", 1e3, 0., "kB"),
        "mb" => ("bytes", 1e6, 0., "MB"),
        "gb" => ("bytes", 1e9, 0., "GB"),
        "tb" => ("bytes", 1e12, 0., "TB"),
        "kib" => ("bytes", 1024., 0., "KiB"),
        "mib" => ("bytes", 1024_f64.powi(2), 0., "MiB"),
        "gib" => ("bytes", 1024_f64.powi(3), 0., "GiB"),
        "tib" => ("bytes", 1024_f64.powi(4), 0., "TiB"),
        _ => return None,
    })
}

/// Accept CSS color literals but keep names such as "blue" available for app search.
pub fn color(query: &str) -> Option<Vec<String>> {
    let query = query.trim();
    if query.len() > 128 || !query.is_ascii() {
        return None;
    }
    let query = query.to_ascii_lowercase();
    if !["#", "rgb(", "rgba(", "hsl(", "hsla("]
        .iter()
        .any(|p| query.starts_with(p))
    {
        return None;
    }
    let rgb = parse_color(&query).ok()?.to_alpha_color::<Srgb>();
    let rgba = rgb.to_rgba8();
    let [r, g, b, _] = rgba.to_u8_array();
    let [h, s, l, a] = rgb.convert::<Hsl>().components;
    if ![h, s, l, a].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (suffix, alpha) = if rgba.a == 255 {
        ("", String::new())
    } else {
        ("a", format!(", {a:.3}"))
    };
    Some(vec![
        format!("{rgba:x}"),
        format!("rgb{suffix}({r}, {g}, {b}{alpha})"),
        format!("hsl{suffix}({h:.2}, {s:.2}%, {l:.2}%{alpha})"),
    ])
}

/// Look up only system-listed IANA cities. Never use the typed string as a path
/// or mutate the process timezone, which would affect the rest of the desktop.
pub fn city_time(city: &str) -> Option<String> {
    city_time_at(city, Timestamp::now())
}

fn city_time_at(city: &str, now: Timestamp) -> Option<String> {
    static ZONES: OnceLock<String> = OnceLock::new();
    let city = city.trim();
    if city.is_empty() || city.len() > 100 {
        return None;
    }
    let city = city.replace(' ', "_");
    let (zone, label) = if city.eq_ignore_ascii_case("utc") || city.eq_ignore_ascii_case("gmt") {
        (TimeZone::UTC, "UTC".to_owned())
    } else {
        let zones = ZONES
            .get_or_init(|| fs::read_to_string("/usr/share/zoneinfo/zone.tab").unwrap_or_default());
        let (id, name) = zones
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split('\t').nth(2))
            .find_map(|id| {
                let (_, name) = id.rsplit_once('/')?;
                (id.eq_ignore_ascii_case(&city) || name.eq_ignore_ascii_case(&city))
                    .then_some((id, name))
            })?;
        let bytes = fs::read(format!("/usr/share/zoneinfo/{id}")).ok()?;
        (TimeZone::tzif(id, &bytes).ok()?, name.replace('_', " "))
    };
    let local = now.to_zoned(zone);
    Some(format!(
        "{:02}:{:02} · {label}",
        local.hour(),
        local.minute()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_and_precedence() {
        for (query, answer) in [
            ("128 * 1024", "131072"),
            ("2*(14+3.5)", "35"),
            ("15% of 340", "51"),
            ("25%", "0.25"),
            ("100/25%", "400"),
            ("15% * 340", "51"),
            ("8 % 3", "2"),
            ("9+5×2−6÷3", "17"),
            ("0.1 + 0.2", "0.3"),
            ("-2^2", "-4"),
            ("2^-2", "0.25"),
            ("2^3^2", "512"),
            ("2^50", "1125899906842624"),
            ("1e-15 * 20", "2e-14"),
        ] {
            assert_eq!(calculate(query).as_deref(), Some(answer), "{query}");
        }
    }

    #[test]
    fn conversions_require_matching_dimensions() {
        for (query, answer) in [
            ("72f to c", "22.2222222222 °C"),
            ("32°F to celsius", "0 °C"),
            ("-40 C to °F", "-40 °F"),
            ("5 km to mi", "3.1068559612 mi"),
            ("1.5h in min", "90 min"),
            ("4gb to mb", "4000 MB"),
            ("4 GiB to MiB", "4096 MiB"),
            ("0xff to dec", "255"),
            ("255 to hex", "0xff"),
            ("0b101 to oct", "0o5"),
        ] {
            assert_eq!(calculate(query).as_deref(), Some(answer), "{query}");
        }
        assert_eq!(calculate("45 kg to c"), None);
    }

    #[test]
    fn ordinary_search_incomplete_and_unbounded_input_stay_quiet() {
        for query in [
            "",
            "42",
            "-42",
            "(42)",
            "1password",
            "1+2foo",
            "15% of",
            "1e308*10",
            "1e999",
            "1/0",
            "0/0",
            "1/(1/0)",
            "3+",
            "((42)",
            "5 ** 2",
            "4..1+2",
            "2/京",
            "2+１",
            "０+3",
            "°C to F",
            "0x to dec",
            "2 to hex; pwd",
            &"(".repeat(256),
            &"-".repeat(512),
            &"2^".repeat(250),
            &"1+".repeat(30000),
        ] {
            assert_eq!(calculate(query), None, "{query}");
        }
    }

    #[test]
    fn explicit_color_literals_only() {
        let answers = color("#3b82f6").unwrap();
        assert_eq!(answers[0], "#3b82f6");
        assert_eq!(answers[1], "rgb(59, 130, 246)");
        assert_eq!(color(&answers[2]).unwrap()[0], answers[0]);
        assert_eq!(color("hsl(120, 100%, 50%)").unwrap()[0], "#00ff00");
        assert_eq!(color("rgb(255 0 0 / 50%)").unwrap()[0], "#ff000080");
        assert_eq!(color("#aaa").unwrap()[0], "#aaaaaa");
        for invalid in [
            "red",
            "firebrick",
            "#",
            "#fffz",
            "#🇯🇵",
            "#ff00ff trailing",
            "rgb(2, 3",
        ] {
            assert_eq!(color(invalid), None);
        }
    }

    #[test]
    fn city_matches_use_zoneinfo_and_observe_daylight_saving() {
        let winter = Timestamp::UNIX_EPOCH;
        assert_eq!(city_time_at("utc", winter).as_deref(), Some("00:00 · UTC"));
        assert_eq!(city_time_at("../etc", winter), None);
        assert_eq!(city_time_at("typo", winter), None);
        if !std::path::Path::new("/usr/share/zoneinfo/zone.tab").exists() {
            return;
        }
        let summer = Timestamp::from_second(181 * 86_400).unwrap();
        assert_eq!(
            city_time_at("tokyo", winter).as_deref(),
            Some("09:00 · Tokyo")
        );
        assert_eq!(
            city_time_at("New York", winter).as_deref(),
            Some("19:00 · New York")
        );
        assert_eq!(
            city_time_at("America/New_York", summer).as_deref(),
            Some("20:00 · New York")
        );
    }
}

//! Proleptic Gregorian dates as days since 1970-01-01 (spec 03 §5).

use crate::error::{Code, Error, Result};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Date(pub i32);

pub fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        _ => 28,
    }
}

impl Date {
    /// Civil date to day number (Howard Hinnant's algorithm).
    pub fn from_ymd(y: i32, m: u32, d: u32) -> Result<Date> {
        if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
            return Err(Error::new(Code::Parse, format!("not a valid date: {y:04}-{m:02}-{d:02}")));
        }
        let y2 = if m <= 2 { y - 1 } else { y } as i64;
        let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
        let yoe = y2 - era * 400;
        let mp = (m as i64 + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Ok(Date((era * 146097 + doe - 719468) as i32))
    }

    pub fn ymd(&self) -> (i32, u32, u32) {
        let z = self.0 as i64 + 719468;
        let era = if z >= 0 { z } else { z - 146096 } / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
    }

    pub fn year(&self) -> i32 {
        self.ymd().0
    }
    pub fn month(&self) -> u32 {
        self.ymd().1
    }
    pub fn day(&self) -> u32 {
        self.ymd().2
    }

    /// ISO weekday: Monday = 1 ... Sunday = 7.
    pub fn weekday(&self) -> u32 {
        // 1970-01-01 was a Thursday (4).
        ((self.0 as i64 + 3).rem_euclid(7) + 1) as u32
    }

    pub fn add_days(&self, n: i32) -> Date {
        Date(self.0 + n)
    }

    /// Add calendar months, clamping the day to the month's length.
    pub fn add_months(&self, n: i32) -> Date {
        let (y, m, d) = self.ymd();
        let total = y * 12 + (m as i32 - 1) + n;
        let ny = total.div_euclid(12);
        let nm = (total.rem_euclid(12) + 1) as u32;
        let nd = d.min(days_in_month(ny, nm));
        Date::from_ymd(ny, nm, nd).expect("clamped date is valid")
    }

    pub fn first_of_month(&self) -> Date {
        let (y, m, _) = self.ymd();
        Date::from_ymd(y, m, 1).expect("valid")
    }

    pub fn end_of_month(&self) -> Date {
        let (y, m, _) = self.ymd();
        Date::from_ymd(y, m, days_in_month(y, m)).expect("valid")
    }

    pub fn days_until(&self, o: &Date) -> i32 {
        o.0 - self.0
    }

    pub fn parse(s: &str) -> Result<Date> {
        let bad = || Error::new(Code::Parse, format!("not an ISO date: {s:?}"));
        let p: Vec<&str> = s.trim().split('-').collect();
        if p.len() != 3 || p[0].len() != 4 || p[1].len() != 2 || p[2].len() != 2 {
            return Err(bad());
        }
        let y = p[0].parse().map_err(|_| bad())?;
        let m = p[1].parse().map_err(|_| bad())?;
        let d = p[2].parse().map_err(|_| bad())?;
        Date::from_ymd(y, m, d)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.ymd();
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

/// The latest instant ftern accepts, 9999-12-31T23:59:59.999999Z, in microseconds since the
/// epoch. Used as "no cutoff" for recorded-time reads.
pub const MAX_TIMESTAMP_US: i64 = 253_402_300_799_999_999;

/// Parse a UTC instant (spec 03 `timestamp`) to microseconds since 1970-01-01T00:00:00Z.
///
/// Accepted forms: `YYYY-MM-DD` (midnight), and `YYYY-MM-DD[T| ]HH:MM[:SS[.ffffff]]` followed
/// by nothing, `Z`, or a `±HH:MM` offset. More than six fraction digits are refused rather
/// than rounded, so the instant is always exact.
pub fn parse_timestamp_us(s: &str) -> Result<i64> {
    let t = s.trim();
    let bad = || Error::new(Code::Parse, format!("not an ISO timestamp: {s:?}")).fix("Use 2026-11-21T10:00:00Z (UTC) or 2026-11-21.");
    if t.len() < 10 || !t.is_char_boundary(10) {
        return Err(bad());
    }
    let day = Date::parse(&t[..10]).map_err(|_| bad())?;
    let mut us = day.0 as i64 * 86_400_000_000;
    let rest = &t[10..];
    if rest.is_empty() {
        return Ok(us);
    }
    let rest = rest
        .strip_prefix('T')
        .or_else(|| rest.strip_prefix('t'))
        .or_else(|| rest.strip_prefix(' '))
        .ok_or_else(bad)?;
    // Split the clock from the zone designator.
    let (clock, zone) = match rest.find(['Z', 'z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let two = |x: &str, max: i64| -> Result<i64> {
        if x.len() != 2 || !x.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        let v: i64 = x.parse().map_err(|_| bad())?;
        if v > max { Err(bad()) } else { Ok(v) }
    };
    let (hms, frac) = match clock.split_once('.') {
        Some((a, f)) => (a, Some(f)),
        None => (clock, None),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return Err(bad());
    }
    let h = two(parts[0], 23)?;
    let m = two(parts[1], 59)?;
    let sec = if parts.len() == 3 { two(parts[2], 59)? } else { 0 };
    if frac.is_some() && parts.len() != 3 {
        return Err(bad());
    }
    let micros = match frac {
        None => 0,
        Some(f) if !f.is_empty() && f.len() <= 6 && f.bytes().all(|b| b.is_ascii_digit()) => {
            let mut padded = f.to_string();
            while padded.len() < 6 {
                padded.push('0');
            }
            padded.parse::<i64>().map_err(|_| bad())?
        }
        Some(_) => return Err(bad()),
    };
    us += ((h * 60 + m) * 60 + sec) * 1_000_000 + micros;
    match zone {
        "" | "Z" | "z" => {}
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let (oh, om) = z[1..].split_once(':').ok_or_else(bad)?;
            let off = (two(oh, 23)? * 60 + two(om, 59)?) * 60_000_000;
            // Local time = UTC + offset, so UTC = local − offset.
            us -= sign * off;
        }
    }
    if !(0..=MAX_TIMESTAMP_US).contains(&us) {
        return Err(bad());
    }
    Ok(us)
}

/// Format microseconds since the epoch as `YYYY-MM-DDTHH:MM:SS.ffffffZ`.
pub fn format_timestamp_us(us: i64) -> String {
    let day = us.div_euclid(86_400_000_000);
    let rem = us.rem_euclid(86_400_000_000);
    let (h, m, s, f) = (rem / 3_600_000_000, rem / 60_000_000 % 60, rem / 1_000_000 % 60, rem % 1_000_000);
    format!("{}T{h:02}:{m:02}:{s:02}.{f:06}Z", Date(day as i32))
}

/// Weekday names accepted in calendar declarations.
pub fn parse_weekday(s: &str) -> Option<u32> {
    Some(match s.to_ascii_lowercase().as_str() {
        "monday" | "mon" => 1,
        "tuesday" | "tue" => 2,
        "wednesday" | "wed" => 3,
        "thursday" | "thu" => 4,
        "friday" | "fri" => 5,
        "saturday" | "sat" => 6,
        "sunday" | "sun" => 7,
        _ => return None,
    })
}

pub fn parse_month(s: &str) -> Option<u32> {
    let l = s.to_ascii_lowercase();
    let names = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    if let Some(i) = names.iter().position(|n| l.starts_with(n)) {
        return Some(i as u32 + 1);
    }
    l.parse().ok().filter(|m| (1..=12).contains(m))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_weekday() {
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2026, 11, 21), (1900, 3, 1), (2400, 12, 31)] {
            let dt = Date::from_ymd(y, m, d).unwrap();
            assert_eq!(dt.ymd(), (y, m, d));
        }
        assert_eq!(Date::from_ymd(1970, 1, 1).unwrap().0, 0);
        assert_eq!(Date::parse("2026-11-21").unwrap().weekday(), 6); // Saturday
        assert!(Date::parse("2025-02-29").is_err());
        assert_eq!(Date::parse("2026-01-31").unwrap().add_months(1).to_string(), "2026-02-28");
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_timestamp_us("1970-01-01").unwrap(), 0);
        assert_eq!(parse_timestamp_us("1970-01-01T00:00:01Z").unwrap(), 1_000_000);
        assert_eq!(parse_timestamp_us("1970-01-01 00:00:00.5").unwrap(), 500_000);
        assert_eq!(parse_timestamp_us("1970-01-01T01:00:00+01:00").unwrap(), 0);
        assert_eq!(parse_timestamp_us("1970-01-01T00:00:00-00:30").unwrap(), 1_800_000_000);
        let t = parse_timestamp_us("2026-11-21T10:00:00.123456Z").unwrap();
        assert_eq!(format_timestamp_us(t), "2026-11-21T10:00:00.123456Z");
        assert_eq!(parse_timestamp_us(&format_timestamp_us(t)).unwrap(), t);
        assert_eq!(format_timestamp_us(MAX_TIMESTAMP_US), "9999-12-31T23:59:59.999999Z");
        for bad in [
            "",
            "2026-11-21T",
            "2026-11-21T25:00",
            "2026-11-21T10:00:00.1234567",
            "2026-13-01",
            "2026-11-21T10:00.5",
            "yesterday",
            "2026-11-21T10:00:00+0100",
        ] {
            assert!(parse_timestamp_us(bad).is_err(), "{bad}");
        }
    }
}

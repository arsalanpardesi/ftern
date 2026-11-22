//! Day-count conventions (spec 05 §8.3, 09 §8).

use crate::date::{Date, is_leap};
use crate::dec::Dec;
use crate::error::{Code, Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DayCount {
    Act365,
    Act360,
    ActAct,
    Thirty360,
    ThirtyE360,
}

impl DayCount {
    pub fn parse(s: &str) -> Option<DayCount> {
        Some(match s.replace(' ', "").to_ascii_uppercase().as_str() {
            "ACT/365" | "ACT365" | "ACT/365F" => DayCount::Act365,
            "ACT/360" | "ACT360" => DayCount::Act360,
            "ACT/ACT" | "ACTACT" => DayCount::ActAct,
            "30/360" | "30/360US" | "30360" => DayCount::Thirty360,
            "30E/360" | "30E360" => DayCount::ThirtyE360,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            DayCount::Act365 => "ACT/365",
            DayCount::Act360 => "ACT/360",
            DayCount::ActAct => "ACT/ACT",
            DayCount::Thirty360 => "30/360",
            DayCount::ThirtyE360 => "30E/360",
        }
    }
}

fn d360(y1: i32, m1: u32, d1: u32, y2: i32, m2: u32, d2: u32) -> i64 {
    360 * (y2 - y1) as i64 + 30 * (m2 as i64 - m1 as i64) + (d2 as i64 - d1 as i64)
}

/// Year fraction between `start` (inclusive) and `end` (exclusive).
pub fn yearfrac(start: Date, end: Date, basis: DayCount) -> Result<Dec> {
    if end < start {
        return Err(Error::new(Code::Domain, "yearfrac: end is before start"));
    }
    let days = Dec::from_i64(start.days_until(&end) as i64);
    match basis {
        DayCount::Act365 => days.div(&Dec::from_i64(365)),
        DayCount::Act360 => days.div(&Dec::from_i64(360)),
        DayCount::ActAct => {
            // ISDA: split by calendar year, each part over that year's length.
            let mut total = Dec::ZERO;
            let mut cur = start;
            while cur < end {
                let y = cur.year();
                let next_year = Date::from_ymd(y + 1, 1, 1)?;
                let stop = if next_year < end { next_year } else { end };
                let len = if is_leap(y) { 366 } else { 365 };
                let part = Dec::from_i64(cur.days_until(&stop) as i64).div(&Dec::from_i64(len))?;
                total = total.add(&part)?;
                cur = stop;
            }
            Ok(total)
        }
        DayCount::Thirty360 => {
            let (y1, m1, mut d1) = start.ymd();
            let (y2, m2, mut d2) = end.ymd();
            if d1 == 31 {
                d1 = 30;
            }
            if d2 == 31 && d1 >= 30 {
                d2 = 30;
            }
            Dec::from_i64(d360(y1, m1, d1, y2, m2, d2)).div(&Dec::from_i64(360))
        }
        DayCount::ThirtyE360 => {
            let (y1, m1, d1) = start.ymd();
            let (y2, m2, d2) = end.ymd();
            Dec::from_i64(d360(y1, m1, d1.min(30), y2, m2, d2.min(30))).div(&Dec::from_i64(360))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dt(s: &str) -> Date {
        Date::parse(s).unwrap()
    }
    #[test]
    fn conventions() {
        let a = dt("2026-01-01");
        let b = dt("2026-02-01");
        assert_eq!(yearfrac(a, b, DayCount::Act365).unwrap().to_string(), "0.084931506849315068");
        assert_eq!(yearfrac(a, b, DayCount::Thirty360).unwrap(), Dec::parse("0.083333333333333333").unwrap());
        assert_eq!(yearfrac(dt("2024-01-01"), dt("2025-01-01"), DayCount::ActAct).unwrap(), Dec::ONE);
    }
}

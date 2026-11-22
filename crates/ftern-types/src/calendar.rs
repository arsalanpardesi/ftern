//! Fiscal calendars (spec 04 §2). Leaf periods are half-open `[start, end)` and tile the span.

use crate::date::Date;
use crate::error::{Code, Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Period {
    /// Stable key: `2026-03` (monthly), `FY26-03` (week-based), `W2026-01-05` (weekly), ISO date (daily).
    pub key: String,
    /// Fiscal label, for example `FY26-03`.
    pub label: String,
    pub start: Date,
    pub end: Date,
    /// Fiscal year, named by the calendar year in which it ends.
    pub fiscal_year: i32,
    pub fiscal_quarter: u8,
    pub fiscal_half: u8,
    /// Position within the fiscal year, 1-based.
    pub fiscal_period: u16,
    pub idx: u32,
}

impl Period {
    pub fn days(&self) -> i32 {
        self.start.days_until(&self.end)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YearEnd {
    /// Last `weekday` of `month`.
    Last { weekday: u32, month: u32 },
    /// `weekday` nearest to the last day of `month`.
    Nearest { weekday: u32, month: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scheme {
    Monthly {
        start: Date,
        end: Date,
        fiscal_year_start: u32,
    },
    /// 13-week quarters with a 4-4-5 / 4-5-4 / 5-4-4 pattern, 364-day years.
    Weeks {
        start: Date,
        years: u32,
        pattern: [u8; 3],
    },
    /// 52/53-week years ending by `year_end`; the extra week goes to the last period.
    FiftyTwoFiftyThree {
        year_end: YearEnd,
        first_fy: i32,
        last_fy: i32,
        pattern: [u8; 3],
    },
    Weekly {
        start: Date,
        end: Date,
        week_ends: u32,
    },
    Daily {
        start: Date,
        end: Date,
    },
}

#[derive(Clone, Debug)]
pub struct Calendar {
    pub name: String,
    pub scheme: Scheme,
    pub periods: Vec<Period>,
}

fn fy_label(fy: i32) -> String {
    format!("FY{:02}", fy.rem_euclid(100))
}

fn year_end_date(rule: &YearEnd, year: i32) -> Result<Date> {
    match rule {
        YearEnd::Last { weekday, month } => {
            let mut d = Date::from_ymd(year, *month, 1)?.end_of_month();
            while d.weekday() != *weekday {
                d = d.add_days(-1);
            }
            Ok(d)
        }
        YearEnd::Nearest { weekday, month } => {
            let eom = Date::from_ymd(year, *month, 1)?.end_of_month();
            let mut best = eom;
            for off in -3..=3 {
                let d = eom.add_days(off);
                if d.weekday() == *weekday {
                    best = d;
                }
            }
            Ok(best)
        }
    }
}

impl Calendar {
    pub fn new(name: &str, scheme: Scheme) -> Result<Calendar> {
        let mut periods = Vec::new();
        let push = |periods: &mut Vec<Period>, key: String, label: String, start: Date, end: Date, fy: i32, fp: u16, per_year: u16| {
            let q = ((fp as u32 - 1) * 4 / per_year as u32 + 1) as u8;
            let h = if q <= 2 { 1 } else { 2 };
            let idx = periods.len() as u32;
            periods.push(Period {
                key,
                label,
                start,
                end,
                fiscal_year: fy,
                fiscal_quarter: q,
                fiscal_half: h,
                fiscal_period: fp,
                idx,
            });
        };
        match &scheme {
            Scheme::Monthly { start, end, fiscal_year_start } => {
                if start.day() != 1 || end.day() != 1 || end <= start {
                    return Err(Error::new(
                        Code::Parse,
                        "monthly calendar start and end must be first days of months, start < end",
                    ));
                }
                let fys = *fiscal_year_start;
                if !(1..=12).contains(&fys) {
                    return Err(Error::new(Code::Parse, "fiscal_year_start must be a month 1..12"));
                }
                let mut cur = *start;
                while cur < *end {
                    let (y, m, _) = cur.ymd();
                    let fy = if fys == 1 {
                        y
                    } else if m >= fys {
                        y + 1
                    } else {
                        y
                    };
                    let fp = ((m + 12 - fys) % 12 + 1) as u16;
                    let next = cur.add_months(1);
                    push(
                        &mut periods,
                        format!("{y:04}-{m:02}"),
                        format!("{}-{:02}", fy_label(fy), fp),
                        cur,
                        next,
                        fy,
                        fp,
                        12,
                    );
                    cur = next;
                }
            }
            Scheme::Weeks { start, years, pattern } => {
                let mut cur = *start;
                for _ in 0..*years {
                    let fy = cur.add_days(363).year();
                    let mut fp = 0u16;
                    for _q in 0..4 {
                        for w in pattern {
                            fp += 1;
                            let next = cur.add_days(7 * *w as i32);
                            let label = format!("{}-{:02}", fy_label(fy), fp);
                            push(&mut periods, label.clone(), label, cur, next, fy, fp, 12);
                            cur = next;
                        }
                    }
                }
            }
            Scheme::FiftyTwoFiftyThree {
                year_end,
                first_fy,
                last_fy,
                pattern,
            } => {
                for fy in *first_fy..=*last_fy {
                    let end_incl = year_end_date(year_end, fy)?;
                    let start = year_end_date(year_end, fy - 1)?.add_days(1);
                    let weeks = start.days_until(&end_incl.add_days(1)) / 7;
                    if weeks != 52 && weeks != 53 {
                        return Err(Error::new(Code::Internal, format!("52/53 rule produced {weeks} weeks for FY{fy}")));
                    }
                    let mut cur = start;
                    let mut fp = 0u16;
                    for _q in 0..4 {
                        for w in pattern {
                            fp += 1;
                            let mut len = *w as i32;
                            if fp == 12 && weeks == 53 {
                                len += 1;
                            }
                            let next = cur.add_days(7 * len);
                            let label = format!("{}-{:02}", fy_label(fy), fp);
                            push(&mut periods, label.clone(), label, cur, next, fy, fp, 12);
                            cur = next;
                        }
                    }
                }
            }
            Scheme::Weekly { start, end, week_ends } => {
                if start.add_days(-1).weekday() != *week_ends {
                    return Err(Error::new(Code::Parse, "weekly calendar must start the day after a week end"));
                }
                let mut cur = *start;
                let mut n = 0u16;
                while cur < *end {
                    let next = cur.add_days(7);
                    let fy = next.add_days(-1).year();
                    n = if periods.last().map(|p: &Period| p.fiscal_year) == Some(fy) {
                        n + 1
                    } else {
                        1
                    };
                    push(&mut periods, format!("W{cur}"), format!("{}-W{:02}", fy_label(fy), n), cur, next, fy, n, 53);
                    cur = next;
                }
            }
            Scheme::Daily { start, end } => {
                let mut cur = *start;
                while cur < *end {
                    let (y, m, _) = cur.ymd();
                    push(&mut periods, cur.to_string(), cur.to_string(), cur, cur.add_days(1), y, m as u16, 12);
                    cur = cur.add_days(1);
                }
            }
        }
        if periods.is_empty() {
            return Err(Error::new(Code::Parse, format!("calendar {name} has no periods")));
        }
        Ok(Calendar {
            name: name.to_string(),
            scheme,
            periods,
        })
    }

    /// Index of the leaf containing `d`.
    pub fn period_of(&self, d: Date) -> Option<usize> {
        let i = self.periods.partition_point(|p| p.end <= d);
        (i < self.periods.len() && self.periods[i].start <= d).then_some(i)
    }

    pub fn by_key(&self, key: &str) -> Option<usize> {
        self.periods.iter().position(|p| p.key == key || p.label == key)
    }

    /// Resolve a time member literal to a contiguous index range `[a, b)`.
    /// Accepts a leaf key or label, `FY26`, `FY2026`, `FY26.Q2`, `FY26.H1`.
    pub fn resolve(&self, lit: &str) -> Option<(usize, usize)> {
        if let Some(i) = self.by_key(lit) {
            return Some((i, i + 1));
        }
        let (fy_part, sub) = match lit.split_once('.') {
            Some((a, b)) => (a, Some(b)),
            None => (lit, None),
        };
        let digits = fy_part.strip_prefix("FY")?;
        let mut fy: i32 = digits.parse().ok()?;
        if digits.len() == 2 {
            fy += 2000;
        }
        let pick = |p: &Period| -> bool {
            if p.fiscal_year != fy {
                return false;
            }
            match sub {
                None => true,
                Some(s) if s.starts_with('Q') => s[1..].parse::<u8>().ok() == Some(p.fiscal_quarter),
                Some(s) if s.starts_with('H') => s[1..].parse::<u8>().ok() == Some(p.fiscal_half),
                _ => false,
            }
        };
        let idx: Vec<usize> = self.periods.iter().enumerate().filter(|(_, p)| pick(p)).map(|(i, _)| i).collect();
        let (a, b) = (*idx.first()?, *idx.last()? + 1);
        (b - a == idx.len()).then_some((a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn dt(s: &str) -> Date {
        Date::parse(s).unwrap()
    }

    #[test]
    fn monthly_feb_start() {
        let c = Calendar::new(
            "F",
            Scheme::Monthly {
                start: dt("2025-02-01"),
                end: dt("2026-02-01"),
                fiscal_year_start: 2,
            },
        )
        .unwrap();
        assert_eq!(c.periods.len(), 12);
        assert_eq!(c.periods[0].key, "2025-02");
        assert_eq!(c.periods[0].label, "FY26-01");
        assert_eq!(c.periods[11].label, "FY26-12");
        assert_eq!(c.periods[2].fiscal_quarter, 1);
        assert_eq!(c.periods[3].fiscal_quarter, 2);
        assert_eq!(c.resolve("FY26"), Some((0, 12)));
        assert_eq!(c.resolve("FY26.Q2"), Some((3, 6)));
        assert_eq!(c.resolve("FY26.H2"), Some((6, 12)));
        assert_eq!(c.resolve("2025-06"), Some((4, 5)));
        assert_eq!(c.period_of(dt("2025-03-31")), Some(1));
        assert_eq!(c.period_of(dt("2026-02-01")), None);
    }

    #[test]
    fn weeks_445_tile_364_days() {
        let c = Calendar::new(
            "R",
            Scheme::Weeks {
                start: dt("2025-02-02"),
                years: 2,
                pattern: [4, 4, 5],
            },
        )
        .unwrap();
        assert_eq!(c.periods.len(), 24);
        assert_eq!(c.periods[11].end.days_until(&c.periods[12].start), 0);
        assert_eq!(c.periods[0].start.days_until(&c.periods[11].end), 364);
        assert_eq!(c.periods[2].days(), 35);
    }

    #[test]
    fn fifty_two_fifty_three() {
        // Year ends on the last Saturday of January.
        let c = Calendar::new(
            "R",
            Scheme::FiftyTwoFiftyThree {
                year_end: YearEnd::Last { weekday: 6, month: 1 },
                first_fy: 2024,
                last_fy: 2026,
                pattern: [4, 4, 5],
            },
        )
        .unwrap();
        let fy24: i32 = c.periods.iter().filter(|p| p.fiscal_year == 2024).map(|p| p.days()).sum();
        assert!(fy24 == 364 || fy24 == 371);
        for w in c.periods.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
    }
}

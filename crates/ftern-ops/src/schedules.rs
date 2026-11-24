//! `schedule_v1` (spec 08 §8): proposed entries from prepaid, reversing-accrual and
//! depreciation schedules. Each generated schedule sums exactly to its total, or the operator
//! errors. Deferred revenue is `recognize_revenue_v1` (spec 08 §9).

use crate::common::{LineageRow, RunResult, SVal, Status, money};
use crate::ledger::{Entry, EntryType, Ledger, Line, straight_line};
use ftern_types::{Code, Date, Dec, Error, Result, Rounding, distribute};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleKind {
    Prepaid,
    AccrualReversing,
    Depreciation,
}

impl ScheduleKind {
    pub fn parse(s: &str) -> Result<ScheduleKind> {
        Ok(match s {
            "prepaid" => ScheduleKind::Prepaid,
            "accrual_reversing" => ScheduleKind::AccrualReversing,
            "depreciation" => ScheduleKind::Depreciation,
            "deferred_revenue" => {
                return Err(Error::new(Code::Type, "deferred revenue schedules run through recognize_revenue_v1")
                    .fix("Call recognize_revenue_v1 with the revenue_schedule rows (spec 08 §9)."));
            }
            x => {
                return Err(Error::new(Code::Type, format!("unknown schedule kind {x}")).fix("Use prepaid, accrual_reversing or depreciation."));
            }
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            ScheduleKind::Prepaid => "prepaid",
            ScheduleKind::AccrualReversing => "accrual_reversing",
            ScheduleKind::Depreciation => "depreciation",
        }
    }
}

/// One schedule row. Which fields are required depends on the kind:
/// - prepaid: `amount`, `start`, `end` (exclusive), `debit_account` (expense) and
///   `credit_account` (the prepaid asset);
/// - accrual_reversing: `amount`, `period` (the accrual period), `debit_account` (expense)
///   and `credit_account` (the accrued liability);
/// - depreciation: `amount` (cost), `start` (in service), `life_periods`, optional `salvage`,
///   `declining` and `half_month`, `debit_account` (depreciation expense) and
///   `credit_account` (accumulated depreciation).
#[derive(Clone, Debug, Default)]
pub struct ScheduleItem {
    pub id: String,
    pub amount: Dec,
    pub ccy: String,
    pub start: Option<Date>,
    pub end: Option<Date>,
    pub period: Option<String>,
    pub debit_account: String,
    pub credit_account: String,
    pub salvage: Dec,
    pub life_periods: Option<i64>,
    pub declining: bool,
    /// Mid-month convention: an asset in service after the 15th starts depreciating in the
    /// next leaf. Without it (full-month), it starts in the leaf of its in-service date.
    pub half_month: bool,
}

fn marker(kind: &str, id: &str, period: &str) -> String {
    format!("schedule:{kind}:{id}:{period}")
}

fn sum(xs: &[Dec]) -> Result<Dec> {
    xs.iter().try_fold(Dec::ZERO, |a, b| a.add(b))
}

impl Ledger {
    fn posted(&self, m: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.description == m && e.version.is_none())
    }

    /// Proposed entries for one leaf `period` of the given schedules (spec 08 §8).
    pub fn schedule(&self, kind: ScheduleKind, items: &[ScheduleItem], book: &str, entity: &str, period: &str) -> Result<RunResult> {
        let pi = self.period_idx(period)?;
        let cal = self.cal()?;
        let p = &cal.periods[pi];
        let mut r = RunResult::new("schedule", &["schedule", "amount", "to_date", "total"])
            .arg("kind", kind.as_str())
            .arg("period", period);
        let mut skipped = vec![];
        let mut unposted = vec![];
        let mut ids = std::collections::BTreeSet::new();
        for it in items {
            if !ids.insert(it.id.as_str()) {
                return Err(Error::new(Code::Grain, format!("schedule id {} appears twice", it.id)));
            }
            let minor = ftern_types::currency::iso_minor(&it.ccy)
                .ok_or_else(|| Error::new(Code::Currency, format!("schedule {}: unknown currency {}", it.id, it.ccy)))?;
            if it.amount.is_negative() {
                return Err(Error::new(Code::Domain, format!("schedule {}: amount must not be negative", it.id)));
            }
            let m = marker(kind.as_str(), &it.id, period);
            // (amount this period, amount to date, schedule total, entry type, lines)
            let (amt, to_date, total, ty, lines): (Dec, Dec, Dec, EntryType, Vec<Line>) = match kind {
                ScheduleKind::Prepaid => {
                    let (Some(start), Some(end)) = (it.start, it.end) else {
                        return Err(Error::new(Code::Domain, format!("prepaid schedule {} needs start and end dates", it.id)));
                    };
                    let parts = straight_line(cal, &it.amount, start, end, minor)?;
                    let values: Vec<Dec> = parts.iter().map(|x| x.1).collect();
                    if sum(&values)? != it.amount {
                        return Err(Error::new(Code::Identity, format!("prepaid schedule {} does not sum to its amount", it.id)));
                    }
                    let amt = parts.iter().find(|x| x.0 == pi).map(|x| x.1).unwrap_or(Dec::ZERO);
                    let to_date = sum(&parts.iter().filter(|x| x.0 <= pi).map(|x| x.1).collect::<Vec<_>>())?;
                    let lines = vec![Line::dr(&it.debit_account, amt), Line::cr(&it.credit_account, amt)];
                    (amt, to_date, it.amount, EntryType::Accrual, lines)
                }
                ScheduleKind::AccrualReversing => {
                    let ap = it
                        .period
                        .as_deref()
                        .ok_or_else(|| Error::new(Code::Domain, format!("accrual {} needs its accrual period", it.id)))?;
                    let ai = self.period_idx(ap)?;
                    let amount = it.amount.rescale(minor.max(it.amount.scale()), Rounding::HalfEven)?;
                    if amount != it.amount {
                        return Err(Error::new(Code::Domain, format!("accrual {}: amount has more decimals than {}", it.id, it.ccy)));
                    }
                    if ai == pi {
                        let lines = vec![Line::dr(&it.debit_account, amount), Line::cr(&it.credit_account, amount)];
                        (amount, amount, amount, EntryType::Accrual, lines)
                    } else if ai + 1 == pi {
                        // The reversal reverses the posted accrual, so the pair nets to zero.
                        let Some(orig) = self.posted(&marker(kind.as_str(), &it.id, ap)) else {
                            unposted.push(it.id.clone());
                            continue;
                        };
                        if self.posted(&m).is_some() {
                            skipped.push(it.id.clone());
                            continue;
                        }
                        let mut rev = self.reversal_of(&orig.id, Some(period))?;
                        rev.date = p.start;
                        rev.description = m.clone();
                        r.row(vec![
                            it.id.as_str().into(),
                            money(amount.neg(), &it.ccy),
                            money(Dec::ZERO, &it.ccy),
                            money(amount, &it.ccy),
                        ]);
                        r.lineage
                            .push(LineageRow::operand(&it.debit_account, "schedule", &it.id, amount.neg(), &it.ccy));
                        r.proposed.push(rev);
                        continue;
                    } else {
                        continue;
                    }
                }
                ScheduleKind::Depreciation => {
                    let start = it
                        .start
                        .ok_or_else(|| Error::new(Code::Domain, format!("asset {} needs an in-service start date", it.id)))?;
                    let n = it
                        .life_periods
                        .filter(|n| *n >= 1)
                        .ok_or_else(|| Error::new(Code::Domain, format!("asset {} needs life_periods of at least 1", it.id)))?;
                    if it.salvage.is_negative() || it.salvage > it.amount {
                        return Err(Error::new(Code::Domain, format!("asset {}: salvage must be between 0 and cost", it.id)));
                    }
                    let mut s = cal
                        .period_of(start)
                        .ok_or_else(|| Error::new(Code::Domain, format!("asset {}: {start} is outside the calendar", it.id)))?;
                    if it.half_month && start.day() > 15 {
                        s += 1;
                    }
                    let scale = minor.max(it.amount.scale()).max(it.salvage.scale());
                    let cost = it.amount.rescale(scale, Rounding::HalfEven)?;
                    let sched: Vec<Dec> = if it.declining {
                        (0..n)
                            .map(|k| ftern_engine::finance::depreciation(&cost, &it.salvage, n, k, true))
                            .collect::<Result<_>>()?
                    } else {
                        distribute(&cost.sub(&it.salvage)?, &vec![Dec::ONE; n as usize], scale)?
                    };
                    let total = cost.sub(&it.salvage)?;
                    if sum(&sched)? != total {
                        return Err(Error::new(Code::Identity, format!("depreciation of {} does not sum to cost − salvage", it.id)));
                    }
                    let k = pi as i64 - s as i64;
                    let amt = if (0..n).contains(&k) { sched[k as usize] } else { Dec::ZERO };
                    let done = (k + 1).clamp(0, n) as usize;
                    let to_date = sum(&sched[..done])?;
                    let lines = vec![Line::dr(&it.debit_account, amt), Line::cr(&it.credit_account, amt)];
                    (amt, to_date, total, EntryType::Adjustment, lines)
                }
            };
            if amt.is_zero() {
                continue;
            }
            if self.posted(&m).is_some() {
                skipped.push(it.id.clone());
                continue;
            }
            let mut e = Entry::new(book, entity, period, ty, p.end.add_days(-1), &it.ccy, lines);
            e.description = m;
            r.proposed.push(e);
            r.row(vec![it.id.as_str().into(), money(amt, &it.ccy), money(to_date, &it.ccy), money(total, &it.ccy)]);
            r.lineage.push(LineageRow::operand(&it.debit_account, "schedule", &it.id, amt, &it.ccy));
        }
        r.set("entries", SVal::Int(r.proposed.len() as i64));
        r.set("skipped", SVal::Text(skipped.join(",")));
        if !unposted.is_empty() {
            r.warnings.push(format!("no posted accrual to reverse for: {}", unposted.join(", ")));
            r.set("unposted_accruals", SVal::Text(unposted.join(",")));
        }
        r.status = Status::Ok;
        Ok(r)
    }
}

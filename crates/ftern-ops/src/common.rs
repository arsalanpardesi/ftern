//! Operator results, summaries and lineage (spec 13 §1, §2).

use ftern_types::{Dec, Error, Result};
use std::collections::BTreeMap;
use std::fmt;

/// A value in an operator result, with canonical text (spec 03 §8).
#[derive(Clone, Debug, PartialEq)]
pub enum SVal {
    Null,
    Text(String),
    Num(Dec),
    Money(Dec, String),
    Int(i64),
    Bool(bool),
}

impl fmt::Display for SVal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SVal::Null => Ok(()),
            SVal::Text(s) => f.write_str(s),
            SVal::Num(d) => write!(f, "{d}"),
            SVal::Money(d, c) => write!(f, "{d} {c}"),
            SVal::Int(i) => write!(f, "{i}"),
            SVal::Bool(b) => write!(f, "{b}"),
        }
    }
}

impl From<&str> for SVal {
    fn from(s: &str) -> SVal {
        SVal::Text(s.to_string())
    }
}
impl From<String> for SVal {
    fn from(s: String) -> SVal {
        SVal::Text(s)
    }
}
impl From<bool> for SVal {
    fn from(b: bool) -> SVal {
        SVal::Bool(b)
    }
}
impl From<i64> for SVal {
    fn from(i: i64) -> SVal {
        SVal::Int(i)
    }
}

pub fn money(d: Dec, c: &str) -> SVal {
    SVal::Money(d, c.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    WithinMateriality,
    Break,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::WithinMateriality => "within_materiality",
            Status::Break => "break",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineageRow {
    pub output_key: String,
    pub source_kind: String,
    pub source_key: String,
    pub contribution: Option<(Dec, String)>,
    pub role: String,
    pub note: Option<String>,
}

impl LineageRow {
    pub fn operand(output_key: &str, kind: &str, key: &str, amount: Dec, ccy: &str) -> LineageRow {
        LineageRow {
            output_key: output_key.into(),
            source_kind: kind.into(),
            source_key: key.into(),
            contribution: Some((amount, ccy.into())),
            role: "operand".into(),
            note: None,
        }
    }
}

/// The result of one operator run.
#[derive(Clone, Debug)]
pub struct RunResult {
    pub rule: String,
    pub rule_version: String,
    pub args: BTreeMap<String, String>,
    pub identity_ok: bool,
    pub status: Status,
    pub summary: BTreeMap<String, SVal>,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<SVal>>,
    pub lineage: Vec<LineageRow>,
    pub proposed: Vec<crate::ledger::Entry>,
    pub confidence_min: Option<Dec>,
    pub warnings: Vec<String>,
}

impl RunResult {
    pub fn new(rule: &str, columns: &[&str]) -> RunResult {
        RunResult {
            rule: rule.into(),
            rule_version: "v1".into(),
            args: BTreeMap::new(),
            identity_ok: true,
            status: Status::Ok,
            summary: BTreeMap::new(),
            columns: columns.iter().map(|s| s.to_string()).collect(),
            rows: vec![],
            lineage: vec![],
            proposed: vec![],
            confidence_min: None,
            warnings: vec![],
        }
    }
    pub fn arg(mut self, k: &str, v: impl ToString) -> RunResult {
        self.args.insert(k.into(), v.to_string());
        self
    }
    pub fn set(&mut self, k: &str, v: impl Into<SVal>) {
        self.summary.insert(k.into(), v.into());
    }
    pub fn row(&mut self, r: Vec<SVal>) {
        self.rows.push(r);
    }
}

pub fn sum(ds: impl IntoIterator<Item = Dec>) -> Result<Dec> {
    let mut acc = Dec::ZERO;
    for d in ds {
        acc = acc.add(&d)?;
    }
    Ok(acc)
}

/// An identity failure (spec 01 §3.1): never a plug.
pub fn identity(rule: &str, what: &str, left: &Dec, right: &Dec) -> Error {
    Error::new(
        ftern_types::Code::Identity,
        format!(
            "{rule}: {what} does not hold ({left} vs {right}, difference {})",
            left.sub(right).map(|d| d.to_string()).unwrap_or_default()
        ),
    )
}

/// Check additive lineage reproduces each output (spec 13 §2) within one minor unit.
pub fn lineage_reproduces(rows: &[LineageRow], outputs: &BTreeMap<String, Dec>, unit: &Dec) -> bool {
    let mut sums: BTreeMap<&str, Dec> = BTreeMap::new();
    for r in rows {
        if let Some((d, _)) = &r.contribution {
            let e = sums.entry(&r.output_key).or_insert(Dec::ZERO);
            *e = e.add(d).unwrap_or(*e);
        }
    }
    outputs.iter().all(|(k, v)| {
        sums.get(k.as_str())
            .map(|s| s.sub(v).map(|x| x.abs() <= *unit).unwrap_or(false))
            .unwrap_or(v.is_zero())
    })
}

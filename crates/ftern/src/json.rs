//! JSON conversions for values, results and arguments (spec 15 §3: amounts are canonical
//! strings; agents never see a float for money).

use ftern_engine::{QueryResult, Val};
use ftern_lang::types::{Ccy, VT};
use ftern_ops::{RunResult, SVal};
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Map, Value as J, json};
use std::collections::BTreeMap;

/// An integer argument (`limit`, `offset`, `depth`, `if_seq`, …): a JSON integer, or a
/// string of decimal digits, which is how the Python binding sends integers so that large
/// ones stay exact. `Ok(None)` when absent or null; `FTERN_TYPE` when present but not an
/// integer, so a bad value is never silently replaced by a default.
pub fn int_arg(a: &J, key: &str) -> Result<Option<i64>> {
    match a.get(key) {
        None | Some(J::Null) => Ok(None),
        Some(J::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| Error::new(Code::Type, format!("argument `{key}` must be an integer, got {n}"))),
        Some(J::String(t)) => t
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| Error::new(Code::Type, format!("argument `{key}` must be an integer, got {t:?}"))),
        Some(other) => Err(Error::new(Code::Type, format!("argument `{key}` must be an integer, got {other}"))),
    }
}

/// As [`int_arg`], for arguments that cannot be negative.
pub fn uint_arg(a: &J, key: &str) -> Result<Option<u64>> {
    match int_arg(a, key)? {
        None => Ok(None),
        Some(i) => u64::try_from(i)
            .map(Some)
            .map_err(|_| Error::new(Code::Type, format!("argument `{key}` must not be negative, got {i}"))),
    }
}

pub fn sval_json(v: &SVal) -> J {
    match v {
        SVal::Null => J::Null,
        SVal::Text(s) => J::String(s.clone()),
        SVal::Num(d) => J::String(d.to_string()),
        SVal::Money(d, c) => J::String(format!("{d} {c}")),
        SVal::Int(i) => json!(i),
        SVal::Bool(b) => J::Bool(*b),
    }
}

/// Canonical text of a value of a given type (spec 03 §8).
pub fn val_text(v: &Val, vt: &VT, ccy_here: Option<&str>) -> J {
    match v {
        Val::Bool(b) => J::Bool(*b),
        other => ftern_engine::value_text(other, vt, ccy_here).map(J::String).unwrap_or(J::Null),
    }
}

pub fn run_json(r: &RunResult, run_id: &str, page_rows: usize) -> J {
    let mut summary = Map::new();
    summary.insert("rule".into(), J::String(format!("{}_{}", r.rule, r.rule_version)));
    summary.insert("run_id".into(), J::String(run_id.into()));
    summary.insert("identity_ok".into(), J::Bool(r.identity_ok));
    summary.insert("status".into(), J::String(r.status.as_str().into()));
    for (k, v) in &r.summary {
        summary.insert(k.clone(), sval_json(v));
    }
    if let Some(c) = &r.confidence_min {
        summary.insert("confidence_min".into(), J::String(c.to_string()));
    }
    let rows: Vec<J> = r.rows.iter().take(page_rows).map(|row| J::Array(row.iter().map(sval_json).collect())).collect();
    let mut detail = Map::new();
    detail.insert("handle".into(), J::String(format!("det_{run_id}")));
    detail.insert("rows".into(), json!(r.rows.len()));
    detail.insert("columns".into(), json!(r.columns));
    detail.insert("first_page".into(), J::Array(rows));
    let mut out = Map::new();
    out.insert("summary".into(), J::Object(summary));
    out.insert("detail".into(), J::Object(detail));
    if !r.proposed.is_empty() {
        out.insert("proposed_entries".into(), J::Array(r.proposed.iter().map(entry_json).collect()));
    }
    if !r.warnings.is_empty() {
        out.insert("warnings".into(), json!(r.warnings));
    }
    J::Object(out)
}

pub fn entry_json(e: &ftern_ops::Entry) -> J {
    json!({
        "id": e.id, "book": e.book, "entity": e.entity, "period": e.period, "type": e.entry_type.as_str(),
        "date": e.date.to_string(), "currency": e.txn_ccy, "description": e.description,
        "lines": e.lines.iter().map(|l| json!({
            "account": l.account,
            "debit": l.debit.to_string(), "credit": l.credit.to_string(),
            "counterparty": l.counterparty, "dims": l.dims,
        })).collect::<Vec<_>>(),
    })
}

pub fn query_json(q: &QueryResult, page_rows: usize, engine: &ftern_engine::Engine) -> J {
    let rows: Vec<J> = q
        .rows
        .iter()
        .take(page_rows)
        .map(|r| {
            let mut m = Map::new();
            m.insert("version".into(), J::String(r.version.clone()));
            for (d, k) in q.dims.iter().zip(&r.keys) {
                m.insert(d.clone(), J::String(k.clone()));
            }
            for ((name, v), ty) in q.exprs.iter().zip(&r.vals).zip(&q.types) {
                let here = match &ty.vt {
                    VT::Num {
                        ccy: Some(Ccy::Dep(dn, attr)), ..
                    } => engine.data.dim_id(dn).and_then(|d| match r.ctx.get(d) {
                        Some(ftern_engine::Bind::Leaf(i)) => engine.member_attr(d, *i, attr).ok().map(|v| engine.display_val(&v)),
                        _ => None,
                    }),
                    _ => None,
                };
                m.insert(name.clone(), val_text(v, &ty.vt, here.as_deref()));
            }
            J::Object(m)
        })
        .collect();
    json!({"rows": q.rows.len(), "columns": q.dims.iter().chain(q.exprs.iter()).collect::<Vec<_>>(), "first_page": rows})
}

// ---------- argument parsing ----------

pub fn s<'a>(a: &'a J, k: &str) -> Result<&'a str> {
    a.get(k)
        .and_then(|v| v.as_str())
        .ok_or_else(|| Error::new(Code::Type, format!("argument `{k}` is required (string)")))
}
pub fn so<'a>(a: &'a J, k: &str) -> Option<&'a str> {
    a.get(k).and_then(|v| v.as_str())
}
pub fn b(a: &J, k: &str) -> bool {
    a.get(k).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// A decimal from a JSON string or integer. Floats are refused (spec 03 §1: use strings).
pub fn dec_of(v: &J, what: &str) -> Result<Dec> {
    match v {
        J::String(x) => {
            let num = x.split_whitespace().next().unwrap_or("");
            Dec::parse(num)
        }
        J::Number(n) if n.is_i64() => Ok(Dec::from_i64(n.as_i64().unwrap_or(0))),
        J::Number(n) => Dec::parse(&n.to_string()).map_err(|_| Error::new(Code::Type, format!("{what}: send decimals as strings"))),
        _ => Err(Error::new(Code::Type, format!("{what} must be a decimal string"))),
    }
}
pub fn d(a: &J, k: &str) -> Result<Dec> {
    dec_of(a.get(k).ok_or_else(|| Error::new(Code::Type, format!("argument `{k}` is required")))?, k)
}
pub fn d_opt(a: &J, k: &str) -> Result<Option<Dec>> {
    match a.get(k) {
        None | Some(J::Null) => Ok(None),
        Some(v) => dec_of(v, k).map(Some),
    }
}
pub fn date(a: &J, k: &str) -> Result<Date> {
    Date::parse(s(a, k)?)
}
pub fn map_ss(a: &J, k: &str) -> BTreeMap<String, String> {
    a.get(k)
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        match v {
                            J::String(s) => s.clone(),
                            o => o.to_string(),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod int_arg_tests {
    use super::*;

    #[test]
    fn integers_as_numbers_or_digit_strings() {
        let a = json!({"n": 7, "s": "1000", "neg": "-3", "null": null, "bad": "12x", "frac": 1.5, "list": [1]});
        assert_eq!(int_arg(&a, "n").unwrap(), Some(7));
        assert_eq!(int_arg(&a, "s").unwrap(), Some(1000));
        assert_eq!(int_arg(&a, "neg").unwrap(), Some(-3));
        assert_eq!(int_arg(&a, "null").unwrap(), None);
        assert_eq!(int_arg(&a, "absent").unwrap(), None);
        for k in ["bad", "frac", "list"] {
            assert_eq!(int_arg(&a, k).unwrap_err().code, Code::Type, "{k}");
        }
        assert_eq!(uint_arg(&a, "s").unwrap(), Some(1000));
        assert_eq!(uint_arg(&a, "neg").unwrap_err().code, Code::Type);
    }
}

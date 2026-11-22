//! Remeasurement and translation (spec 11 §4, §5).

use crate::common::*;
use crate::ledger::*;
use ftern_engine::fx::RateStore;
use ftern_types::{Code, Date, Dec, Error, Result, Rounding};
use std::collections::BTreeMap;

const WORK_SCALE: u8 = 8;

/// fx_remeasure_v1: monetary balances held in foreign currencies are remeasured to the
/// functional currency at the closing rate; the difference goes to `fx_gain_loss`.
pub fn remeasure(l: &Ledger, rates: &RateStore, book: &str, entity: &str, period: &str) -> Result<RunResult> {
    let pi = l.period_idx(period)?;
    let cal = l.cal()?;
    let p = &cal.periods[pi];
    let func = l
        .entities
        .get(entity)
        .ok_or_else(|| Error::new(Code::Account, format!("unknown entity {entity}")))?
        .currency
        .clone();
    let gl = l.need_tag(book, "fx_gain_loss", "fx_remeasure_v1")?[0].key.clone();
    let minor = ftern_types::currency::iso_minor(&func).unwrap_or(2);
    let on = p.end.add_days(-1);
    // (account, txn ccy) -> (txn net, functional net)
    let mut pos: BTreeMap<(String, String), (Dec, Dec)> = BTreeMap::new();
    let mut carried: BTreeMap<String, Dec> = BTreeMap::new();
    for e in l.select(book, Some(entity), 0, pi, None, None) {
        for ln in &e.lines {
            let a = l.account(book, &ln.account)?;
            if !(a.ty.is_bs() && a.monetary) {
                continue;
            }
            let net = ln.net()?;
            let fnet = ln.fnet()?.unwrap_or(net);
            let c = carried.entry(ln.account.clone()).or_insert(Dec::ZERO);
            *c = c.add(&fnet)?;
            if e.entry_type == EntryType::Remeasurement {
                continue;
            }
            let k = (ln.account.clone(), e.txn_ccy.clone());
            let x = pos.entry(k).or_insert((Dec::ZERO, Dec::ZERO));
            x.0 = x.0.add(&net)?;
            x.1 = x.1.add(&fnet)?;
        }
    }
    let mut r = RunResult::new("fx_remeasure", &["account", "currency", "balance", "rate", "required", "carried", "adjustment"]).arg("period", period);
    let mut lines = vec![];
    let mut total = Dec::ZERO;
    let mut ids = vec![];
    let mut required_by_acct: BTreeMap<String, Dec> = BTreeMap::new();
    for ((acct, c), (txn, f)) in &pos {
        let req = if *c == func {
            *f
        } else {
            let lk = rates.lookup(c, &func, "closing", on)?;
            ids.extend(lk.rate_ids.clone());
            let req = txn.mul(&lk.price)?.round(minor, Rounding::HalfEven)?;
            r.row(vec![
                acct.as_str().into(),
                c.as_str().into(),
                money(*txn, c),
                SVal::Num(lk.price),
                money(req, &func),
                money(*f, &func),
                SVal::Null,
            ]);
            req
        };
        let e = required_by_acct.entry(acct.clone()).or_insert(Dec::ZERO);
        *e = e.add(&req)?;
    }
    for (acct, req) in &required_by_acct {
        let carried = carried.get(acct).copied().unwrap_or(Dec::ZERO);
        let adj = req.sub(&carried)?;
        if !adj.is_zero() {
            lines.push(Line::signed(acct, adj));
            lines.push(Line::signed(&gl, adj.neg()));
            total = total.add(&adj)?;
            r.lineage.push(LineageRow::operand("fx_gain_loss", "journal_line", acct, adj, &func));
        }
    }
    r.set("gain_loss", money(total, &func));
    ids.sort();
    ids.dedup();
    r.set("rate_ids", SVal::Text(ids.join(",")));
    if !lines.is_empty() {
        let mut e = Entry::new(book, entity, period, EntryType::Remeasurement, on, &func, merge_lines(lines)?);
        e.description = format!("remeasurement {period}");
        r.proposed.push(e);
    }
    Ok(r)
}

/// A translated trial balance at a period end (current-rate method).
#[derive(Clone, Debug, Default)]
pub struct Translated {
    /// account -> translated net (debit positive), unrounded at the working scale
    pub accounts: BTreeMap<String, Dec>,
    /// account -> functional net (debit positive)
    pub functional: BTreeMap<String, Dec>,
    pub cta: Dec,
    pub net_assets_func: Dec,
    pub ytd_income_translated: Dec,
    pub rate_ids: Vec<String>,
    pub closing_rate: Dec,
}

fn rate(rates: &RateStore, from: &str, to: &str, ty: &str, on: Date, ids: &mut Vec<String>) -> Result<Dec> {
    let lk = rates
        .lookup(from, to, ty, on)
        .or_else(|e| if ty == "historical" { rates.lookup(from, to, "spot", on) } else { Err(e) })?;
    ids.extend(lk.rate_ids);
    Ok(lk.price)
}

fn is_special_equity(a: &Account) -> bool {
    a.tags.contains("retained_earnings") || a.tags.contains("current_year_earnings") || a.tags.contains("cta")
}

/// Translate an entity's book to `to` at the end of period `pi`.
pub fn translate_tb(l: &Ledger, rates: &RateStore, book: &str, entity: &str, pi: usize, to: &str) -> Result<Translated> {
    let cal = l.cal()?;
    let func = l
        .entities
        .get(entity)
        .ok_or_else(|| Error::new(Code::Account, format!("unknown entity {entity}")))?
        .currency
        .clone();
    let p = &cal.periods[pi];
    let fy_start = cal.periods.iter().position(|x| x.fiscal_year == p.fiscal_year).unwrap_or(0);
    let mut ids = vec![];
    let closing = rate(rates, &func, to, "closing", p.end.add_days(-1), &mut ids)?;
    let mut t = Translated {
        closing_rate: closing,
        ..Default::default()
    };
    let mut avg_cache: BTreeMap<usize, Dec> = BTreeMap::new();
    let mut avg = |i: usize, ids: &mut Vec<String>| -> Result<Dec> {
        if let Some(x) = avg_cache.get(&i) {
            return Ok(*x);
        }
        let q = &cal.periods[i];
        let r = rate(rates, &func, to, "average", q.start, ids)?;
        avg_cache.insert(i, r);
        Ok(r)
    };
    let re = l.need_tag(book, "retained_earnings", "fx_translate_v1")?[0].key.clone();
    let cta = l.need_tag(book, "cta", "fx_translate_v1")?[0].key.clone();
    for e in l.select(book, Some(entity), 0, pi, None, None) {
        if e.entry_type == EntryType::Close {
            continue;
        }
        let ei = cal.by_key(&e.period).expect("period");
        for ln in &e.lines {
            let a = l.account(book, &ln.account)?;
            let f = ln.fnet()?.unwrap_or(ln.net()?);
            let fx = t.functional.entry(ln.account.clone()).or_insert(Dec::ZERO);
            *fx = fx.add(&f)?;
            if a.ty.is_is() {
                let tr = f.mul(&avg(ei, &mut ids)?)?.round(WORK_SCALE, Rounding::HalfEven)?;
                if ei >= fy_start {
                    let x = t.accounts.entry(ln.account.clone()).or_insert(Dec::ZERO);
                    *x = x.add(&tr)?;
                    t.ytd_income_translated = t.ytd_income_translated.sub(&tr)?;
                } else {
                    // Prior years' income lives in translated retained earnings.
                    let x = t.accounts.entry(re.clone()).or_insert(Dec::ZERO);
                    *x = x.add(&tr)?;
                }
            } else if (a.ty == AccountType::Equity || a.ty == AccountType::ContraEquity) && !(a.tags.contains("cta")) {
                let tr = f
                    .mul(&rate(rates, &func, to, "historical", e.date, &mut ids)?)?
                    .round(WORK_SCALE, Rounding::HalfEven)?;
                let x = t.accounts.entry(ln.account.clone()).or_insert(Dec::ZERO);
                *x = x.add(&tr)?;
            }
        }
    }
    // Close entries move functional P&L into equity; include their functional effect.
    for e in l.select(book, Some(entity), 0, pi, None, None) {
        if e.entry_type != EntryType::Close {
            continue;
        }
        for ln in &e.lines {
            let f = ln.fnet()?.unwrap_or(ln.net()?);
            let fx = t.functional.entry(ln.account.clone()).or_insert(Dec::ZERO);
            *fx = fx.add(&f)?;
        }
    }
    for (k, f) in &t.functional {
        let a = l.account(book, k)?;
        if a.ty.is_bs() && a.ty != AccountType::Equity && a.ty != AccountType::ContraEquity {
            t.accounts.insert(k.clone(), f.mul(&closing)?.round(WORK_SCALE, Rounding::HalfEven)?);
            t.net_assets_func = t.net_assets_func.add(f)?;
        }
    }
    // Special equity accounts (CYE) are carried through IS translation; drop their
    // functional-only close effects from the translated side.
    for (k, _) in t.functional.clone() {
        let a = l.account(book, &k)?;
        if is_special_equity(a) && a.key != re && !t.accounts.contains_key(&k) {
            t.accounts.insert(k.clone(), Dec::ZERO);
        }
    }
    let total = sum(t.accounts.values().copied())?;
    t.cta = total.neg();
    *t.accounts.entry(cta).or_insert(Dec::ZERO) = t.cta;
    ids.sort();
    ids.dedup();
    t.rate_ids = ids;
    Ok(t)
}

/// fx_translate_v1: the translated trial balance with CTA as the balancing figure, checked
/// against CTA computed by the movement formula (spec 11 §5).
pub fn translate(l: &Ledger, rates: &RateStore, book: &str, entity: &str, period: &str, to: &str) -> Result<RunResult> {
    let pi = l.period_idx(period)?;
    let cur = translate_tb(l, rates, book, entity, pi, to)?;
    let minor = ftern_types::currency::iso_minor(to).unwrap_or(2);
    let mut r = RunResult::new("fx_translate", &["account", "functional", "translated"])
        .arg("period", period)
        .arg("to", to);
    for (k, v) in &cur.accounts {
        r.row(vec![
            k.as_str().into(),
            cur.functional.get(k).map(|f| SVal::Num(*f)).unwrap_or(SVal::Null),
            money(v.round(minor, Rounding::HalfEven)?, to),
        ]);
    }
    // Movement check: CTA_t − CTA_{t−1} = NA_t·c_t − NA_{t−1}·c_{t−1} − NI_t·avg_t − equity_t·hist.
    if pi > 0 {
        let prev = translate_tb(l, rates, book, entity, pi - 1, to)?;
        let plug_move = cur.cta.sub(&prev.cta)?;
        let na_t = cur.net_assets_func.mul(&cur.closing_rate)?;
        let na_p = prev.net_assets_func.mul(&prev.closing_rate)?;
        // translated equity movements this period (debit positive) excluding CTA
        let mut eq_move = Dec::ZERO;
        let mut ni_move = Dec::ZERO;
        let keys: std::collections::BTreeSet<&String> = cur.accounts.keys().chain(prev.accounts.keys()).collect();
        for k in keys {
            let a = l.account(book, k)?;
            if a.tags.contains("cta") {
                continue;
            }
            let d = cur
                .accounts
                .get(k)
                .copied()
                .unwrap_or(Dec::ZERO)
                .sub(&prev.accounts.get(k).copied().unwrap_or(Dec::ZERO))?;
            if a.ty.is_is() {
                ni_move = ni_move.add(&d)?;
            } else if a.ty == AccountType::Equity || a.ty == AccountType::ContraEquity {
                eq_move = eq_move.add(&d)?;
            }
        }
        // Equity (credit positive) = NA. CTA (debit-positive plug) moves by −(ΔNA·c − Δeq − ΔNI).
        let formula = na_t.sub(&na_p)?.add(&eq_move)?.add(&ni_move)?.neg();
        let unit = Dec::new(1, minor)?;
        if formula.sub(&plug_move)?.abs() > unit {
            return Err(identity(
                "fx_translate_v1",
                "CTA movement by balancing = CTA movement by formula",
                &plug_move,
                &formula,
            ));
        }
        r.set("cta_movement", money(plug_move.neg().round(minor, Rounding::HalfEven)?, to));
    }
    r.set("cta", money(cur.cta.neg().round(minor, Rounding::HalfEven)?, to));
    r.set("closing_rate", SVal::Num(cur.closing_rate));
    r.set("rate_ids", SVal::Text(cur.rate_ids.join(",")));
    Ok(r)
}

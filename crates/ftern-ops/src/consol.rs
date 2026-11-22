//! Ownership and consolidation (spec 12).

use crate::common::*;
use crate::fxops::translate_tb;
use crate::ledger::*;
use ftern_engine::Settings;
use ftern_engine::fx::RateStore;
use ftern_types::{Code, Date, Dec, Error, Result, Rounding};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct OwnershipEdge {
    pub parent: String,
    pub child: String,
    pub economic: Dec,
    pub voting: Dec,
    pub control: bool,
    pub method_override: Option<String>,
    pub valid_from: Date,
    pub valid_to: Date,
}

#[derive(Clone, Debug)]
pub struct Acquisition {
    pub entity: String,
    /// Subsidiary equity at acquisition, in the group currency.
    pub equity_at_acquisition: Dec,
    /// Goodwill recorded from the purchase price allocation (never computed here).
    pub goodwill: Dec,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    pub entity: String,
    pub method: String,
    pub economic: Dec,
    pub voting: Dec,
}

/// Resolve methods and effective ownership at a date (spec 12 §1, §2).
pub fn resolve_scope(edges: &[OwnershipEdge], group: &str, at: Date, s: &Settings) -> Result<Vec<Scope>> {
    let live: Vec<&OwnershipEdge> = edges.iter().filter(|e| e.valid_from <= at && at < e.valid_to).collect();
    for (i, a) in live.iter().enumerate() {
        for b in &live[i + 1..] {
            if a.parent == b.parent && a.child == b.child {
                return Err(Error::new(
                    Code::Overlap,
                    format!("two ownership edges {} → {} are valid on {at}", a.parent, a.child),
                ));
            }
        }
    }
    // Cycle detection.
    fn dfs<'a>(n: &'a str, live: &[&'a OwnershipEdge], path: &mut Vec<&'a str>, done: &mut BTreeSet<&'a str>) -> Result<()> {
        if let Some(p) = path.iter().position(|x| *x == n) {
            let cyc: Vec<&str> = path[p..].iter().copied().chain(std::iter::once(n)).collect();
            return Err(Error::new(Code::Cycle, format!("ownership cycle: {}", cyc.join(" → "))));
        }
        if done.contains(n) {
            return Ok(());
        }
        path.push(n);
        for e in live.iter().filter(|e| e.parent == n) {
            dfs(&e.child, live, path, done)?;
        }
        path.pop();
        done.insert(n);
        Ok(())
    }
    let mut done = BTreeSet::new();
    dfs(group, &live, &mut vec![], &mut done)?;
    // Effective economic ownership: Σ over paths of Π ratios.
    let mut econ: BTreeMap<String, Dec> = BTreeMap::new();
    let mut stack: Vec<(String, Dec)> = vec![(group.to_string(), Dec::ONE)];
    while let Some((n, r)) = stack.pop() {
        for e in live.iter().filter(|e| e.parent == n) {
            let x = r.mul(&e.economic)?;
            let c = econ.entry(e.child.clone()).or_insert(Dec::ZERO);
            *c = c.add(&x)?;
            stack.push((e.child.clone(), x));
        }
    }
    // Control: votes held by the group and its controlled entities, in topological order.
    let ctrl_min = s.values.get("control_voting_min").and_then(|v| v.num().copied()).unwrap_or(Dec::parse("0.5")?);
    let infl_min = s
        .values
        .get("influence_voting_min")
        .and_then(|v| v.num().copied())
        .unwrap_or(Dec::parse("0.2")?);
    let mut controlled: BTreeSet<String> = BTreeSet::from([group.to_string()]);
    let mut out = vec![Scope {
        entity: group.into(),
        method: "full".into(),
        economic: Dec::ONE,
        voting: Dec::ONE,
    }];
    let mut pending: BTreeSet<String> = econ.keys().cloned().collect();
    let mut progress = true;
    let mut votes_of: BTreeMap<String, Dec> = BTreeMap::new();
    while progress {
        progress = false;
        for c in pending.clone() {
            let parents: Vec<&&OwnershipEdge> = live.iter().filter(|e| e.child == c).collect();
            if parents.iter().any(|e| !controlled.contains(&e.parent) && pending.contains(&e.parent)) {
                continue;
            }
            let mut votes = Dec::ZERO;
            let mut flag = false;
            let mut over = None;
            for e in &parents {
                if controlled.contains(&e.parent) {
                    votes = votes.add(&e.voting)?;
                    flag |= e.control;
                    if e.method_override.is_some() {
                        over = e.method_override.clone();
                    }
                }
            }
            let method = match over {
                Some(m) => m,
                None if flag || votes > ctrl_min => "full".into(),
                None if votes >= infl_min => "equity".into(),
                None => "excluded".into(),
            };
            if method == "full" {
                controlled.insert(c.clone());
            }
            votes_of.insert(c.clone(), votes);
            out.push(Scope {
                entity: c.clone(),
                method,
                economic: econ[&c],
                voting: votes,
            });
            pending.remove(&c);
            progress = true;
        }
    }
    out.sort_by(|a, b| a.entity.cmp(&b.entity));
    Ok(out)
}

const IC_PAIRS: &[(&str, &str)] = &[
    ("ic_receivable", "ic_payable"),
    ("ic_loan_asset", "ic_loan_liability"),
    ("ic_revenue", "ic_expense"),
    ("ic_dividend_income", "dividends"),
];

/// Balances by (account, counterparty) in group currency, functional nets translated with the
/// entity's translation ratio per account.
fn ic_balances(l: &Ledger, book: &str, entity: &str, pi: usize, ratio: &BTreeMap<String, Dec>) -> Result<BTreeMap<(String, String), Dec>> {
    let mut out: BTreeMap<(String, String), Dec> = BTreeMap::new();
    for e in l.select(book, Some(entity), 0, pi, None, None) {
        if e.entry_type == EntryType::Close {
            continue;
        }
        for ln in &e.lines {
            let Some(cp) = &ln.counterparty else { continue };
            let f = ln.fnet()?.unwrap_or(ln.net()?);
            let r = ratio.get(&ln.account).copied().unwrap_or(Dec::ONE);
            let x = out.entry((ln.account.clone(), cp.clone())).or_insert(Dec::ZERO);
            *x = x.add(&f.mul(&r)?)?;
        }
    }
    Ok(out)
}

/// consolidate_v1 (spec 12 §3). `books` maps entity → its local book. Flat (direct)
/// consolidation: every entity is translated directly to the group currency and enters at
/// its effective ownership.
#[allow(clippy::too_many_arguments)]
pub fn consolidate(
    l: &Ledger,
    rates: &RateStore,
    books: &BTreeMap<String, String>,
    group: &str,
    period: &str,
    ccy: &str,
    edges: &[OwnershipEdge],
    acquisitions: &[Acquisition],
    s: &Settings,
) -> Result<RunResult> {
    let pi = l.period_idx(period)?;
    let cal = l.cal()?;
    let at = cal.periods[pi].end.add_days(-1);
    let scope = resolve_scope(edges, group, at, s)?;
    let minor = ftern_types::currency::iso_minor(ccy).unwrap_or(2);
    let unit = Dec::new(1, minor)?;
    let mut consolidated: BTreeMap<String, Dec> = BTreeMap::new();
    let mut r = RunResult::new("consolidate", &["account", "amount"]).arg("group", group).arg("period", period);
    let mut cta_total = Dec::ZERO;
    let mut ic: BTreeMap<String, BTreeMap<(String, String), Dec>> = BTreeMap::new();
    let mut nci_equity = Dec::ZERO;
    let mut nci_income = Dec::ZERO;
    let mut equity_pickups = vec![];
    let ref_book = books
        .get(group)
        .ok_or_else(|| Error::new(Code::Account, format!("no book for group parent {group}")))?
        .clone();
    let tag_acct = |tag: &str| -> Result<String> { Ok(l.need_tag(&ref_book, tag, "consolidate_v1")?[0].key.clone()) };
    for sc in &scope {
        r.set(&format!("method_{}", sc.entity), SVal::Text(sc.method.clone()));
        if sc.method == "excluded" {
            continue;
        }
        let book = books
            .get(&sc.entity)
            .ok_or_else(|| Error::new(Code::Account, format!("no book for entity {}", sc.entity)))?;
        let t = translate_tb(l, rates, book, &sc.entity, pi, ccy)?;
        if sc.method == "equity" {
            let fy_start = cal.periods.iter().position(|x| x.fiscal_year == cal.periods[pi].fiscal_year).unwrap_or(0);
            let ni = l.net_income(book, Some(&sc.entity), pi, pi)?;
            let rate = rates.lookup(&l.entities[&sc.entity].currency, ccy, "average", cal.periods[pi].start)?.price;
            let pickup = ni.mul(&rate)?.mul(&sc.economic)?.round(minor, s.rounding)?;
            let _ = fy_start;
            equity_pickups.push((sc.entity.clone(), pickup));
            continue;
        }
        let share = if sc.method == "proportionate" { sc.economic } else { Dec::ONE };
        let mut ratio: BTreeMap<String, Dec> = BTreeMap::new();
        for (k, v) in &t.accounts {
            let x = consolidated.entry(k.clone()).or_insert(Dec::ZERO);
            *x = x.add(&v.mul(&share)?)?;
            if let Some(f) = t.functional.get(k)
                && !f.is_zero()
            {
                ratio.insert(k.clone(), v.div(f)?);
            }
        }
        cta_total = cta_total.add(&t.cta.mul(&share)?)?;
        ic.insert(sc.entity.clone(), ic_balances(l, book, &sc.entity, pi, &ratio)?);
        // NCI for full subsidiaries owned below 100%.
        if sc.method == "full" && sc.economic < Dec::ONE && sc.entity != group {
            let minority = Dec::ONE.sub(&sc.economic)?;
            let mut eq = Dec::ZERO;
            for (k, v) in &t.accounts {
                let a = l.account(book, k)?;
                if a.ty == AccountType::Equity || a.ty == AccountType::ContraEquity || a.ty.is_is() {
                    eq = eq.add(v)?;
                }
            }
            nci_equity = nci_equity.add(&eq.mul(&minority)?)?;
            nci_income = nci_income.sub(&t.ytd_income_translated.neg().mul(&minority)?)?;
        }
    }
    // Intercompany elimination.
    let mut breaks = vec![];
    let entities: Vec<String> = ic.keys().cloned().collect();
    let plug = s.flag("ic_plug");
    let mut elim_total = Dec::ZERO;
    for (t1, t2) in IC_PAIRS {
        for a in &entities {
            for b in &entities {
                if a >= b {
                    continue;
                }
                for (x_ent, y_ent) in [(a, b), (b, a)] {
                    let side = |ent: &String, cp: &String, tag: &str| -> Result<(Vec<String>, Dec)> {
                        let book = &books[ent];
                        let accts: Vec<String> = l.tagged(book, tag).iter().map(|x| x.key.clone()).collect();
                        let mut v = Dec::ZERO;
                        for k in &accts {
                            v = v.add(&ic[ent].get(&(k.clone(), cp.clone())).copied().unwrap_or(Dec::ZERO))?;
                        }
                        Ok((accts, v))
                    };
                    let cpx = l.entities[y_ent].counterparty_code.clone().unwrap_or(y_ent.clone());
                    let cpy = l.entities[x_ent].counterparty_code.clone().unwrap_or(x_ent.clone());
                    let (ax, vx) = side(x_ent, &cpx, t1)?; // debit-positive (asset/expense side positive)
                    let (ay, vy) = side(y_ent, &cpy, t2)?;
                    let px = vx;
                    let py = vy.neg();
                    if px.is_zero() && py.is_zero() {
                        continue;
                    }
                    let m = if px.abs() < py.abs() { px } else { py };
                    // Eliminate m on both sides.
                    if let Some(k) = ax.first() {
                        let e = consolidated.entry(k.clone()).or_insert(Dec::ZERO);
                        *e = e.sub(&m)?;
                    }
                    if let Some(k) = ay.first() {
                        let e = consolidated.entry(k.clone()).or_insert(Dec::ZERO);
                        *e = e.add(&m)?;
                    }
                    elim_total = elim_total.add(&m.abs())?;
                    let diff = px.sub(&py)?;
                    if !diff.is_zero() {
                        let st = if s.immaterial(&diff, &px)? { "within_materiality" } else { "break" };
                        breaks.push(format!("{t1}/{t2} {x_ent}↔{y_ent}: {} ({st})", diff.round(minor, Rounding::HalfEven)?));
                        if plug {
                            let icd = tag_acct("ic_difference")?;
                            if let Some(k) = ax.first() {
                                let e = consolidated.entry(k.clone()).or_insert(Dec::ZERO);
                                *e = e.sub(&diff)?;
                            }
                            let e = consolidated.entry(icd).or_insert(Dec::ZERO);
                            *e = e.add(&diff)?;
                            r.lineage.push(LineageRow {
                                output_key: "ic_difference".into(),
                                source_kind: "elimination".into(),
                                source_key: format!("{x_ent}/{y_ent}"),
                                contribution: Some((diff, ccy.into())),
                                role: "plug".into(),
                                note: Some("plugged".into()),
                            });
                        } else if st == "break" {
                            r.status = Status::Break;
                        } else if r.status == Status::Ok {
                            r.status = Status::WithinMateriality;
                        }
                    }
                }
            }
        }
    }
    // Investment elimination against equity at acquisition and recorded goodwill.
    for acq in acquisitions {
        let Some(sc) = scope.iter().find(|x| x.entity == acq.entity && x.method == "full") else {
            continue;
        };
        let pbook = &books[group];
        let inv_accts: Vec<String> = l.tagged(pbook, "ic_investment").iter().map(|x| x.key.clone()).collect();
        let cp = l.entities[&acq.entity].counterparty_code.clone().unwrap_or(acq.entity.clone());
        let mut inv = Dec::ZERO;
        for k in &inv_accts {
            inv = inv.add(&ic.get(group).and_then(|m| m.get(&(k.clone(), cp.clone()))).copied().unwrap_or(Dec::ZERO))?;
        }
        let share = acq.equity_at_acquisition.mul(&sc.economic)?;
        let residual = inv.sub(&share)?.sub(&acq.goodwill)?;
        if let Some(k) = inv_accts.first() {
            let e = consolidated.entry(k.clone()).or_insert(Dec::ZERO);
            *e = e.sub(&inv)?;
        }
        let gw = tag_acct("goodwill")?;
        let e = consolidated.entry(gw).or_insert(Dec::ZERO);
        *e = e.add(&acq.goodwill)?;
        let eq_acct = l
            .tagged(&books[&acq.entity], "ic_equity")
            .first()
            .map(|a| a.key.clone())
            .ok_or_else(|| Error::new(Code::Tag, format!("{} needs an account tagged ic_equity", acq.entity)))?;
        let e = consolidated.entry(eq_acct).or_insert(Dec::ZERO);
        *e = e.add(&share)?;
        if !residual.is_zero() {
            let e = consolidated.entry(inv_accts.first().cloned().unwrap_or_default()).or_insert(Dec::ZERO);
            *e = e.add(&residual)?;
            let st = if s.immaterial(&residual, &inv)? { "within_materiality" } else { "break" };
            breaks.push(format!(
                "investment {}: residual {} ({st})",
                acq.entity,
                residual.round(minor, Rounding::HalfEven)?
            ));
            if st == "break" {
                r.status = Status::Break;
            }
        }
    }
    // NCI reclass: minority share of subsidiary equity becomes NCI.
    if !nci_equity.is_zero() {
        let nci = tag_acct("nci_equity")?;
        let e = consolidated.entry(nci).or_insert(Dec::ZERO);
        *e = e.add(&nci_equity)?;
        let re = tag_acct("retained_earnings")?;
        let e = consolidated.entry(re).or_insert(Dec::ZERO);
        *e = e.sub(&nci_equity)?;
    }
    let total = sum(consolidated.values().copied())?;
    if total.abs() > unit {
        return Err(identity("consolidate_v1", "the consolidated trial balance balances", &total, &Dec::ZERO));
    }
    for (k, v) in &consolidated {
        let v = v.round(minor, Rounding::HalfEven)?;
        if !v.is_zero() {
            r.row(vec![k.as_str().into(), money(v, ccy)]);
        }
    }
    r.identity_ok = true;
    r.set("entities", SVal::Int(scope.len() as i64));
    r.set("cta", money(cta_total.neg().round(minor, Rounding::HalfEven)?, ccy));
    r.set("nci_equity", money(nci_equity.neg().round(minor, Rounding::HalfEven)?, ccy));
    r.set("nci_income", money(nci_income.round(minor, Rounding::HalfEven)?, ccy));
    r.set("eliminations", money(elim_total.round(minor, Rounding::HalfEven)?, ccy));
    r.set("ic_breaks", SVal::Text(breaks.join("; ")));
    for (ent, p) in equity_pickups {
        r.set(&format!("equity_pickup_{ent}"), money(p, ccy));
        let pbook = &books[group];
        let inv = l
            .tagged(pbook, "ic_investment")
            .first()
            .map(|a| a.key.clone())
            .ok_or_else(|| Error::new(Code::Tag, "equity method needs an account tagged ic_investment"))?;
        let inc = l.need_tag(pbook, "equity_method_income", "consolidate_v1")?[0].key.clone();
        let already = l
            .select(pbook, Some(group), pi, pi, None, None)
            .any(|e| e.lines.iter().any(|x| x.account == inc && x.counterparty.as_deref() == Some(&ent)));
        if already {
            return Err(Error::new(
                Code::Identity,
                format!("an equity-method pickup for {ent} is already posted in {period}"),
            ));
        }
        if !p.is_zero() {
            let mut lines = vec![Line::signed(&inv, p), Line::signed(&inc, p.neg())];
            for x in &mut lines {
                x.counterparty = Some(ent.clone());
            }
            let mut e = Entry::new(pbook, group, period, EntryType::Adjustment, at, ccy, lines);
            e.description = format!("equity method pickup {ent}");
            r.proposed.push(e);
        }
    }
    Ok(r)
}

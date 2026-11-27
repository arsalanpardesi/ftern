//! Statements, cash flow, three-statement plan postings and the cash forecast (spec 10).

use crate::common::*;
use crate::ledger::*;
use ftern_engine::{Engine, Val};
use ftern_lang::ast::{BinOp, CallLit, Expr, ExprKind, Lit, StatementDecl, StatementLine};
use ftern_types::{Code, Dec, Error, Result, Rounding};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub types: Vec<AccountType>,
    pub tags: Vec<String>,
    pub cf_class: Vec<String>,
    pub keys: Vec<String>,
}

impl Selection {
    fn from_call(c: &CallLit) -> Result<Selection> {
        let mut s = Selection::default();
        let list = |l: &Lit| -> Vec<String> {
            match l {
                Lit::List(v) => v
                    .iter()
                    .filter_map(|x| match x {
                        Lit::Ident(s) | Lit::Str(s) => Some(s.clone()),
                        Lit::Num(d) => Some(d.to_string()),
                        _ => None,
                    })
                    .collect(),
                Lit::Ident(s) | Lit::Str(s) => vec![s.clone()],
                Lit::Num(d) => vec![d.to_string()],
                _ => vec![],
            }
        };
        for (k, v) in &c.named {
            match k.as_str() {
                "type" => {
                    for t in list(v) {
                        s.types
                            .push(AccountType::parse(&t).ok_or_else(|| Error::new(Code::Statement, format!("unknown account type {t}")))?);
                    }
                }
                "tag" => s.tags = list(v),
                "cf_class" => s.cf_class = list(v),
                "keys" | "key" => s.keys = list(v),
                other => return Err(Error::new(Code::Statement, format!("accounts() has no filter `{other}`"))),
            }
        }
        Ok(s)
    }
    fn matches(&self, a: &Account) -> bool {
        (self.types.is_empty() || self.types.contains(&a.ty))
            && (self.tags.is_empty() || self.tags.iter().any(|t| a.tags.contains(t)))
            && (self.cf_class.is_empty() || a.cf_class.as_ref().is_some_and(|c| self.cf_class.contains(c)))
            && (self.keys.is_empty() || self.keys.contains(&a.key))
            && !(self.types.is_empty() && self.tags.is_empty() && self.cf_class.is_empty() && self.keys.is_empty())
    }
}

#[derive(Clone, Debug)]
pub enum LineDef {
    Accounts(Selection, Option<Selection>),
    Subtotal(Expr),
    /// A ratio line and its declared display format (`format percent`), if any.
    Metric(Expr, Option<String>),
    Measure(String),
}

#[derive(Clone, Debug)]
pub struct StatementDef {
    pub name: String,
    pub kind: String,
    pub lines: Vec<(String, LineDef)>,
}

impl StatementDef {
    pub fn from_decl(d: &StatementDecl) -> Result<StatementDef> {
        let mut lines = vec![];
        for l in &d.lines {
            lines.push(match l {
                StatementLine::Accounts { name, select, except, .. } => (
                    name.clone(),
                    LineDef::Accounts(Selection::from_call(select)?, except.as_ref().map(Selection::from_call).transpose()?),
                ),
                StatementLine::Subtotal { name, expr, .. } => (name.clone(), LineDef::Subtotal(expr.clone())),
                StatementLine::Metric { name, expr, format, .. } => (name.clone(), LineDef::Metric(expr.clone(), format.clone())),
                StatementLine::Measure { name, expr, .. } => match &*expr.kind {
                    ExprKind::Ref(m) => (name.clone(), LineDef::Measure(m.clone())),
                    _ => (name.clone(), LineDef::Subtotal(expr.clone())),
                },
            });
        }
        Ok(StatementDef {
            name: d.name.clone(),
            kind: d.kind.clone(),
            lines,
        })
    }

    /// The `fpa_v1` default statements when a model declares none.
    pub fn default_income() -> StatementDef {
        let p = |s: &str| ftern_lang::parse_expr_str(s).expect("valid");
        use AccountType::*;
        StatementDef {
            name: "IncomeStatement".into(),
            kind: "income".into(),
            lines: vec![
                (
                    "Revenue".into(),
                    LineDef::Accounts(
                        Selection {
                            types: vec![Revenue, ContraRevenue],
                            ..Default::default()
                        },
                        None,
                    ),
                ),
                (
                    "Expenses".into(),
                    LineDef::Accounts(
                        Selection {
                            types: vec![Expense, ContraExpense],
                            ..Default::default()
                        },
                        None,
                    ),
                ),
                ("NetIncome".into(), LineDef::Subtotal(p("Revenue - Expenses"))),
            ],
        }
    }
    pub fn default_balance() -> StatementDef {
        let p = |s: &str| ftern_lang::parse_expr_str(s).expect("valid");
        use AccountType::*;
        StatementDef {
            name: "BalanceSheet".into(),
            kind: "balance".into(),
            lines: vec![
                (
                    "Assets".into(),
                    LineDef::Accounts(
                        Selection {
                            types: vec![Asset, ContraAsset],
                            ..Default::default()
                        },
                        None,
                    ),
                ),
                (
                    "Liabilities".into(),
                    LineDef::Accounts(
                        Selection {
                            types: vec![Liability, ContraLiability],
                            ..Default::default()
                        },
                        None,
                    ),
                ),
                (
                    "Equity".into(),
                    LineDef::Accounts(
                        Selection {
                            types: vec![Equity, ContraEquity],
                            ..Default::default()
                        },
                        None,
                    ),
                ),
                ("LiabilitiesAndEquity".into(), LineDef::Subtotal(p("Liabilities + Equity"))),
            ],
        }
    }
}

fn eval_lines(e: &Expr, vals: &BTreeMap<String, Dec>) -> Result<Option<Dec>> {
    Ok(match &*e.kind {
        ExprKind::Num(d) | ExprKind::Percent(d) | ExprKind::Money(d, _, _) => Some(*d),
        ExprKind::Ref(n) => Some(
            *vals
                .get(n)
                .ok_or_else(|| Error::new(Code::Statement, format!("statement line {n} is not defined before it is used")))?,
        ),
        ExprKind::Neg(x) => eval_lines(x, vals)?.map(|d| d.neg()),
        ExprKind::Bin(op, a, b) => {
            let (Some(x), Some(y)) = (eval_lines(a, vals)?, eval_lines(b, vals)?) else {
                return Ok(None);
            };
            match op {
                BinOp::Add => Some(x.add(&y)?),
                BinOp::Sub => Some(x.sub(&y)?),
                BinOp::Mul => Some(x.mul(&y)?),
                BinOp::Div if y.is_zero() => None,
                BinOp::Div => Some(x.div(&y)?),
                _ => return Err(Error::new(Code::Statement, "statement subtotals use + - * / only")),
            }
        }
        _ => return Err(Error::new(Code::Statement, "statement subtotals use line names, numbers and + - * /")),
    })
}

/// Which entries a statement reads.
#[derive(Clone, Copy, Debug)]
pub struct Scope<'a> {
    pub book: &'a str,
    pub entity: Option<&'a str>,
    pub as_recorded: Option<u64>,
    pub plan: Option<(&'a str, usize)>,
}

/// Compute statement lines from account presentation amounts. Every account of the
/// statement's kind must land in exactly one account line (spec 10 §1).
fn compute(
    def: &StatementDef,
    l: &Ledger,
    sc: &Scope,
    pres: &BTreeMap<String, Dec>,
    measure: &mut dyn FnMut(&str) -> Result<Option<Dec>>,
) -> Result<Vec<(String, Option<Dec>, bool)>> {
    let want_is = def.kind == "income";
    let accts: Vec<&Account> = l
        .accounts
        .values()
        .filter(|a| a.book == sc.book && if want_is { a.ty.is_is() } else { a.ty.is_bs() })
        .collect();
    let mut owner: BTreeMap<String, String> = BTreeMap::new();
    let mut vals: BTreeMap<String, Dec> = BTreeMap::new();
    let mut out = vec![];
    for (name, ld) in &def.lines {
        match ld {
            LineDef::Accounts(sel, except) => {
                let mut v = Dec::ZERO;
                for a in &accts {
                    if sel.matches(a) && !except.as_ref().is_some_and(|x| x.matches(a)) {
                        if let Some(prev) = owner.insert(a.key.clone(), name.clone()) {
                            return Err(Error::new(
                                Code::Statement,
                                format!("account {} is in both {prev} and {name} of {}", a.key, def.name),
                            ));
                        }
                        let p = pres.get(&a.key).copied().unwrap_or(Dec::ZERO);
                        v = if a.ty.is_contra() { v.sub(&p)? } else { v.add(&p)? };
                    }
                }
                vals.insert(name.clone(), v);
                out.push((name.clone(), Some(v), false));
            }
            LineDef::Subtotal(e) => {
                let v = eval_lines(e, &vals)?;
                if let Some(x) = v {
                    vals.insert(name.clone(), x);
                }
                out.push((name.clone(), v, true));
            }
            LineDef::Metric(e, _) => out.push((name.clone(), eval_lines(e, &vals)?, true)),
            LineDef::Measure(m) => {
                let v = measure(m)?;
                if let Some(x) = v {
                    vals.insert(name.clone(), x);
                }
                out.push((name.clone(), v, false));
            }
        }
    }
    let missing: Vec<String> = accts
        .iter()
        .filter(|a| !owner.contains_key(&a.key) && a.ty.postable())
        .map(|a| a.key.clone())
        .collect();
    if !missing.is_empty() && def.lines.iter().any(|(_, d)| matches!(d, LineDef::Accounts(..))) {
        return Err(Error::new(Code::Statement, format!("{} account(s) are not in any line of {}", missing.len(), def.name)).cells(missing));
    }
    // Present every amount line at the statement's widest scale, so an empty line reads
    // "0.00 USD" beside "108000.00 USD" rather than "0 USD". This only appends zeros: it
    // never rounds. Ratio (`metric`) lines are plain numbers with their own scale.
    let is_metric = |n: &str| def.lines.iter().any(|(m, d)| m == n && matches!(d, LineDef::Metric(..)));
    let scale = out
        .iter()
        .filter(|(n, _, _)| !is_metric(n))
        .filter_map(|(_, v, _)| v.map(|d| d.scale()))
        .max()
        .unwrap_or(0);
    for (n, v, _) in out.iter_mut() {
        if let Some(d) = v
            && !is_metric(n)
            && d.scale() < scale
        {
            *d = d.rescale(scale, Rounding::Down)?;
        }
    }
    Ok(out)
}

/// A line's value: an amount in the book currency, except a `metric` line (a ratio such as a
/// margin), which is a plain number.
/// Push cash-flow lines `(name, amount, subtotal)` as statement rows, with the same columns
/// and presentation scale as the other statements (10 §2): all amounts at the widest scale
/// among them (appending zeros only).
fn push_amount_lines(r: &mut RunResult, lines: Vec<(&str, Dec, bool)>, ccy: &str) -> Result<()> {
    let scale = lines.iter().map(|(_, d, _)| d.scale()).max().unwrap_or(0);
    for (name, d, sub) in lines {
        let d = if d.scale() < scale { d.rescale(scale, Rounding::Down)? } else { d };
        r.row(vec![name.into(), money(d, ccy), SVal::Bool(sub), SVal::Text("amount".into())]);
    }
    Ok(())
}

/// How a line is meant to be shown: `amount` for a line in the book currency; for a `metric`
/// line its declared format (`percent`), or `number` when it declares none. A presentation
/// layer formats by this column, never by the line's name.
fn line_format(def: &StatementDef, name: &str) -> SVal {
    match def.lines.iter().find(|(n, _)| n == name).map(|(_, d)| d) {
        Some(LineDef::Metric(_, Some(f))) => SVal::Text(f.clone()),
        Some(LineDef::Metric(_, None)) => SVal::Text("number".into()),
        _ => SVal::Text("amount".into()),
    }
}

fn line_value(def: &StatementDef, name: &str, v: Option<Dec>, ccy: &str) -> SVal {
    let metric = def.lines.iter().any(|(n, d)| n == name && matches!(d, LineDef::Metric(..)));
    match v {
        None => SVal::Null,
        Some(d) if metric => SVal::Num(d),
        Some(d) => money(d, ccy),
    }
}

fn presentation(l: &Ledger, sc: &Scope, from: usize, to: usize, exclude: &[EntryType]) -> Result<BTreeMap<String, Dec>> {
    let bal = l.balances(sc.book, sc.entity, from, to, sc.as_recorded, CcyMode::Functional, exclude, sc.plan)?;
    let mut out = BTreeMap::new();
    for (k, b) in bal {
        let a = l.account(sc.book, &k)?;
        out.insert(k, a.presentation(&b.debit, &b.credit)?);
    }
    Ok(out)
}

fn ccy(l: &Ledger, book: &str) -> String {
    l.books.get(book).map(|b| b.currency.clone()).unwrap_or_default()
}

/// income_statement_v1 (spec 10 §2): excludes close entries; net income is a line.
pub fn income_statement(
    l: &Ledger,
    def: &StatementDef,
    sc: &Scope,
    from: usize,
    to: usize,
    measure: &mut dyn FnMut(&str) -> Result<Option<Dec>>,
) -> Result<RunResult> {
    let c = ccy(l, sc.book);
    let pres = presentation(l, sc, from, to, &[EntryType::Close])?;
    let lines = compute(def, l, sc, &pres, measure)?;
    let mut r = RunResult::new("income_statement", &["line", "amount", "subtotal", "format"]);
    for (n, v, s) in &lines {
        r.row(vec![n.as_str().into(), line_value(def, n, *v, &c), SVal::Bool(*s), line_format(def, n)]);
    }
    for (k, v) in &pres {
        r.lineage.push(LineageRow::operand(k, "journal_line", &format!("{}/{k}", sc.book), *v, &c));
    }
    // Identity: the statement's NetIncome line equals ledger net income.
    let bal = l.balances(sc.book, sc.entity, from, to, sc.as_recorded, CcyMode::Functional, &[EntryType::Close], sc.plan)?;
    let mut ni = Dec::ZERO;
    for (k, b) in &bal {
        if l.account(sc.book, k)?.ty.is_is() {
            ni = ni.add(&b.credit.sub(&b.debit)?)?;
        }
    }
    if let Some((_, Some(v), _)) = lines.iter().find(|(n, _, _)| n.eq_ignore_ascii_case("NetIncome") || n == "net_income") {
        r.identity_ok = *v == ni;
        if !r.identity_ok {
            return Err(identity("income_statement_v1", "NetIncome line = ledger net income", v, &ni));
        }
    }
    r.set("net_income", money(ni, &c));
    Ok(r)
}

/// balance_sheet_v1 (spec 10 §2): assets = liabilities + equity (with unclosed earnings);
/// current-year earnings tie to year-to-date net income.
pub fn balance_sheet(l: &Ledger, def: &StatementDef, sc: &Scope, at: usize, measure: &mut dyn FnMut(&str) -> Result<Option<Dec>>) -> Result<RunResult> {
    let c = ccy(l, sc.book);
    let pres = presentation(l, sc, 0, at, &[])?;
    let (mut a, mut li, mut eq, mut unclosed) = (Dec::ZERO, Dec::ZERO, Dec::ZERO, Dec::ZERO);
    for (k, p) in &pres {
        let acct = l.account(sc.book, k)?;
        let s = if acct.ty.is_contra() { p.neg() } else { *p };
        use AccountType::*;
        match acct.ty {
            Asset | ContraAsset => a = a.add(&s)?,
            Liability | ContraLiability => li = li.add(&s)?,
            Equity | ContraEquity => eq = eq.add(&s)?,
            Revenue | ContraRevenue | Expense | ContraExpense => {
                // presentation of IS accounts: credit-positive net income contribution
                let ni = if acct.ty.debit_normal() { p.neg() } else { *p };
                unclosed = unclosed.add(&ni)?;
            }
            _ => {}
        }
    }
    // Equity includes current-year earnings (spec 10 §2). Income-statement accounts not yet
    // closed are presented on the account tagged current_year_earnings, so every line and
    // subtotal over equity includes them and the statement ties on its face. Without that
    // tag they are a line of their own. The identity and tie-out below read `pres`, the
    // ledger as posted, so nothing is counted twice.
    let cye_acct = l.tagged(sc.book, "current_year_earnings").first().map(|a| a.key.clone());
    let mut presented = pres.clone();
    if let Some(k) = &cye_acct {
        let v = presented.get(k).copied().unwrap_or(Dec::ZERO).add(&unclosed)?;
        presented.insert(k.clone(), v);
    }
    let lines = compute(def, l, sc, &presented, measure)?;
    let mut r = RunResult::new("balance_sheet", &["line", "amount", "subtotal", "format"]);
    for (n, v, s) in &lines {
        r.row(vec![n.as_str().into(), line_value(def, n, *v, &c), SVal::Bool(*s), line_format(def, n)]);
    }
    if cye_acct.is_none() {
        r.row(vec![
            "UnclosedEarnings".into(),
            money(unclosed, &c),
            SVal::Bool(false),
            SVal::Text("amount".into()),
        ]);
    }
    let rhs = li.add(&eq)?.add(&unclosed)?;
    r.set("assets", money(a, &c));
    r.set("liabilities", money(li, &c));
    r.set("equity", money(eq.add(&unclosed)?, &c));
    if a != rhs {
        return Err(identity("balance_sheet_v1", "assets = liabilities + equity", &a, &rhs));
    }
    // Current-year earnings tie-out.
    if let Some(cye) = l.tagged(sc.book, "current_year_earnings").first() {
        let cal = l.cal()?;
        let fy = cal.periods[at].fiscal_year;
        let fy_start = cal.periods.iter().position(|p| p.fiscal_year == fy).unwrap_or(0);
        let ytd = {
            let bal = l.balances(
                sc.book,
                sc.entity,
                fy_start,
                at,
                sc.as_recorded,
                CcyMode::Functional,
                &[EntryType::Close],
                sc.plan,
            )?;
            let mut ni = Dec::ZERO;
            for (k, b) in &bal {
                if l.account(sc.book, k)?.ty.is_is() {
                    ni = ni.add(&b.credit.sub(&b.debit)?)?;
                }
            }
            ni
        };
        let cye_bal = pres.get(&cye.key).copied().unwrap_or(Dec::ZERO);
        let shown = cye_bal.add(&unclosed)?;
        // If `at` is fiscal year end and a year-end close entry has already rolled CYE into
        // retained_earnings in period `at`, include that closed net income in the identity check.
        let fy_end = cal.periods.get(at + 1).is_none_or(|n| n.fiscal_year != fy);
        let mut closed_to_re = Dec::ZERO;
        if fy_end && let Some(re) = l.tagged(sc.book, "retained_earnings").first() {
            let at_key = &cal.periods[at].key;
            for e in &l.entries {
                if e.book != sc.book || e.entry_type != EntryType::Close || e.period != *at_key {
                    continue;
                }
                if let Some(ent) = sc.entity
                    && e.entity != ent
                {
                    continue;
                }
                if let Some(rec) = sc.as_recorded
                    && e.posted_seq > rec
                {
                    continue;
                }
                if e.lines.iter().any(|ln| ln.account == re.key) {
                    for ln in &e.lines {
                        if l.account(sc.book, &ln.account)?.ty.is_is() {
                            closed_to_re = closed_to_re.add(&ln.debit.sub(&ln.credit)?)?;
                        }
                    }
                }
            }
        }
        let accounted = shown.add(&closed_to_re)?;
        if accounted != ytd {
            return Err(
                identity("balance_sheet_v1", "current-year earnings = year-to-date net income", &accounted, &ytd)
                    .fix("A prior fiscal year has not been closed: run close_period_v1 for its last period."),
            );
        }
        r.set("current_year_earnings", money(shown, &c));
    }
    Ok(r)
}

fn cash_accounts<'a>(l: &'a Ledger, book: &str) -> Vec<&'a Account> {
    l.accounts
        .values()
        .filter(|a| a.book == book && a.cf_class.as_deref() == Some("cash"))
        .collect()
}

/// cash_flow_indirect_v1 (spec 10 §2). A miss returns `status: break` with the unexplained
/// amount as a line; it never plugs cash.
pub fn cash_flow_indirect(l: &Ledger, sc: &Scope, from: usize, to: usize, strict: bool) -> Result<RunResult> {
    let c = ccy(l, sc.book);
    let cash = cash_accounts(l, sc.book);
    if cash.is_empty() {
        return Err(Error::new(Code::Tag, "cash flow needs accounts with cf_class cash"));
    }
    let bal = l.balances(sc.book, sc.entity, from, to, sc.as_recorded, CcyMode::Functional, &[EntryType::Close], sc.plan)?;
    let mut ni = Dec::ZERO;
    let mut classes: BTreeMap<String, Dec> = BTreeMap::new();
    let mut dcash = Dec::ZERO;
    let mut r = RunResult::new("cash_flow_indirect", &["line", "amount", "subtotal", "format"]);
    for (k, b) in &bal {
        let a = l.account(sc.book, k)?;
        if a.ty.is_is() {
            ni = ni.add(&b.credit.sub(&b.debit)?)?;
        } else if a.ty.is_bs() {
            match a.cf_class.as_deref() {
                Some("cash") => dcash = dcash.add(&b.debit.sub(&b.credit)?)?,
                Some(cl) => {
                    let e = classes.entry(cl.to_string()).or_insert(Dec::ZERO);
                    *e = e.add(&b.credit.sub(&b.debit)?)?;
                }
                None => {
                    if !b.debit.sub(&b.credit)?.is_zero() {
                        return Err(Error::new(Code::Tag, format!("account {k} has movement but no cf_class")));
                    }
                }
            }
        }
    }
    let get = |k: &str| classes.get(k).copied().unwrap_or(Dec::ZERO);
    let cfo = ni.add(&get("non_cash"))?.add(&get("operating"))?;
    // Model load admits only these cf_classes (spec 04 §3), so every movement lands on a
    // named line. Anything else would show as the identity break below, never as a bucket.
    let total = cfo.add(&get("investing"))?.add(&get("financing"))?;
    let unexplained = dcash.sub(&total)?;
    let mut lines = vec![
        ("NetIncome", ni, false),
        ("NonCashAdjustments", get("non_cash"), false),
        ("WorkingCapital", get("operating"), false),
        ("CashFromOperations", cfo, true),
        ("CashFromInvesting", get("investing"), false),
        ("CashFromFinancing", get("financing"), false),
        ("NetChangeInCash", total, true),
    ];
    if !unexplained.is_zero() {
        // A break is shown, never plugged (10 §2).
        lines.push(("Unexplained", unexplained, false));
    }
    push_amount_lines(&mut r, lines, &c)?;
    if !unexplained.is_zero() {
        r.status = Status::Break;
        r.identity_ok = false;
        if strict {
            return Err(identity(
                "cash_flow_indirect_v1",
                "net change in cash = movement in cash accounts",
                &total,
                &dcash,
            ));
        }
    }
    r.set("net_change_in_cash", money(total, &c));
    r.set("cash_movement", money(dcash, &c));
    Ok(r)
}

/// cash_flow_direct_v1 (spec 10 §3): each cash entry's movement is attributed to its
/// non-cash lines by their offset amounts (exact: they sum to the cash movement).
pub fn cash_flow_direct(l: &Ledger, sc: &Scope, from: usize, to: usize) -> Result<RunResult> {
    let c = ccy(l, sc.book);
    let cash: BTreeSet<String> = cash_accounts(l, sc.book).into_iter().map(|a| a.key.clone()).collect();
    if cash.is_empty() {
        return Err(Error::new(Code::Tag, "cash flow needs accounts with cf_class cash"));
    }
    let mut groups: BTreeMap<String, Dec> = BTreeMap::new();
    let mut dcash = Dec::ZERO;
    let mut r = RunResult::new("cash_flow_direct", &["line", "amount", "subtotal", "format"]);
    for e in l.select(sc.book, sc.entity, from, to, sc.as_recorded, sc.plan) {
        if e.entry_type == EntryType::Close || !e.lines.iter().any(|x| cash.contains(&x.account)) {
            continue;
        }
        for ln in &e.lines {
            let net = ln.fdebit.unwrap_or(ln.debit).sub(&ln.fcredit.unwrap_or(ln.credit))?;
            if cash.contains(&ln.account) {
                dcash = dcash.add(&net)?;
                continue;
            }
            let a = l.account(sc.book, &ln.account)?;
            let key = a
                .cf_code
                .clone()
                .or_else(|| a.cf_class.clone())
                .or_else(|| a.ty.is_is().then(|| "operating".to_string()))
                .ok_or_else(|| Error::new(Code::Tag, format!("account {} has no cf_code or cf_class", ln.account)))?;
            let g = groups.entry(key.clone()).or_insert(Dec::ZERO);
            *g = g.add(&net.neg())?;
            r.lineage
                .push(LineageRow::operand(&key, "journal_line", &format!("{}:{}", e.id, ln.account), net.neg(), &c));
        }
    }
    let total = sum(groups.values().copied())?;
    let mut lines: Vec<(&str, Dec, bool)> = groups.iter().map(|(k, v)| (k.as_str(), *v, false)).collect();
    lines.push(("NetChangeInCash", total, true));
    push_amount_lines(&mut r, lines, &c)?;
    if total != dcash {
        return Err(identity("cash_flow_direct_v1", "direct cash flow = change in cash", &total, &dcash));
    }
    r.set("net_change_in_cash", money(total, &c));
    Ok(r)
}

/// cash_forecast_v1 (spec 10 §6): opening + receipts − disbursements = closing, per period.
pub fn cash_forecast(l: &Ledger, sc: &Scope, from: usize, to: usize, minimum_cash: Option<Dec>) -> Result<RunResult> {
    let c = ccy(l, sc.book);
    let cash: Vec<String> = cash_accounts(l, sc.book).into_iter().map(|a| a.key.clone()).collect();
    let cal = l.cal()?.clone();
    let balance_at = |i: Option<usize>| -> Result<Dec> {
        let Some(i) = i else { return Ok(Dec::ZERO) };
        let b = l.balances(sc.book, sc.entity, 0, i, sc.as_recorded, CcyMode::Functional, &[], sc.plan)?;
        let mut s = Dec::ZERO;
        for k in &cash {
            if let Some(x) = b.get(k) {
                s = s.add(&x.debit.sub(&x.credit)?)?;
            }
        }
        Ok(s)
    };
    let mut r = RunResult::new("cash_forecast", &["period", "opening", "receipts", "disbursements", "closing"]);
    let mut opening = balance_at(from.checked_sub(1))?;
    let first_opening = opening;
    let mut min_cash: Option<(Dec, String)> = None;
    let mut first_below: Option<String> = None;
    for i in from..=to {
        let d = cash_flow_direct(l, sc, i, i)?;
        let (mut rec, mut dis) = (Dec::ZERO, Dec::ZERO);
        for row in &d.rows {
            if let (SVal::Text(k), SVal::Money(v, _)) = (&row[0], &row[1]) {
                if k == "NetChangeInCash" {
                    continue;
                }
                if v.is_negative() { dis = dis.sub(v)? } else { rec = rec.add(v)? }
            }
        }
        let closing = opening.add(&rec)?.sub(&dis)?;
        let actual_closing = balance_at(Some(i))?;
        if closing != actual_closing {
            r.status = Status::Break;
            r.identity_ok = false;
            r.warnings
                .push(format!("{}: bridge {closing} vs cash accounts {actual_closing}", cal.periods[i].key));
        }
        let key = cal.periods[i].key.clone();
        if min_cash.as_ref().is_none_or(|(m, _)| closing < *m) {
            min_cash = Some((closing, key.clone()));
        }
        if let Some(m) = &minimum_cash
            && closing < *m
            && first_below.is_none()
        {
            first_below = Some(key.clone());
        }
        r.row(vec![key.into(), money(opening, &c), money(rec, &c), money(dis, &c), money(closing, &c)]);
        opening = closing;
    }
    r.set("opening", money(first_opening, &c));
    r.set("closing", money(opening, &c));
    if let Some((m, p)) = min_cash {
        r.set("minimum_cash", money(m, &c));
        r.set("minimum_cash_period", p);
    }
    r.set("first_period_below_minimum", first_below.map(SVal::Text).unwrap_or(SVal::Null));
    Ok(r)
}

/// Resolve an account reference in a `post` declaration.
fn resolve_account(l: &Ledger, book: &str, v: &Val, engine: &Engine) -> Result<String> {
    let s = engine.display_val(v);
    if l.accounts.contains_key(&(book.to_string(), s.clone())) {
        return Ok(s);
    }
    l.accounts
        .values()
        .find(|a| a.book == book && (a.name == s || a.name.replace(' ', "").eq_ignore_ascii_case(&s.replace(' ', ""))))
        .map(|a| a.key.clone())
        .ok_or_else(|| Error::new(Code::Account, format!("post: no account `{s}` in book {book}")))
}

/// Generate three-statement plan entries for a version from the model's `post`
/// declarations (spec 10 §4). Entries are balanced by construction and validated.
pub fn plan_postings(engine: &Engine, l: &Ledger, version: &str, book: &str, rounding: Rounding) -> Result<(Vec<Entry>, RunResult)> {
    let vi = engine
        .versions
        .get(version)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown version {version}")))?;
    let first_plan = vi.actuals_through.map(|a| a + 1).unwrap_or(vi.horizon.0);
    let bk = l.books.get(book).ok_or_else(|| Error::new(Code::Account, format!("unknown book {book}")))?;
    let cal = l.cal()?;
    let minor = ftern_types::currency::iso_minor(&bk.currency).unwrap_or(2);
    let mut grouped: BTreeMap<(String, String), Vec<Line>> = BTreeMap::new();
    let mut r = RunResult::new("plan_postings", &["measure", "entity", "period", "debit_account", "credit_account", "amount"]);
    for p in &engine.model.posts {
        for (keys, val) in engine.cells(&p.measure, version)? {
            let Some(d) = val.num() else { continue };
            let km: BTreeMap<String, String> = keys.iter().cloned().collect();
            let Some(period) = km.get(&engine.model.time_dim).cloned() else {
                return Err(Error::new(Code::Shape, format!("post {}: the measure needs a time dimension", p.measure)));
            };
            let pi = cal
                .by_key(&period)
                .ok_or_else(|| Error::new(Code::Domain, format!("{period} is not a period")))?;
            if pi < first_plan {
                continue;
            }
            let entity = km.get("Entity").cloned().unwrap_or_else(|| bk.entity.clone());
            let amt = d.round(minor, rounding)?;
            if amt.is_zero() {
                continue;
            }
            let dr = resolve_account(l, book, &engine.eval_at(&p.dr, version, &km)?, engine)?;
            let cr = resolve_account(l, book, &engine.eval_at(&p.cr, version, &km)?, engine)?;
            let (dr, cr, amt) = if amt.is_negative() { (cr, dr, amt.neg()) } else { (dr, cr, amt) };
            let dims: BTreeMap<String, String> = p.dims.iter().filter_map(|dn| km.get(dn).map(|v| (dn.clone(), v.clone()))).collect();
            let g = grouped.entry((entity.clone(), period.clone())).or_default();
            g.push(Line::dr(&dr, amt).with_dims(dims.clone()));
            g.push(Line::cr(&cr, amt).with_dims(dims));
            r.row(vec![
                p.measure.as_str().into(),
                entity.into(),
                period.into(),
                dr.into(),
                cr.into(),
                money(amt, &bk.currency),
            ]);
        }
    }
    let mut entries = vec![];
    for ((entity, period), lines) in grouped {
        let pi = cal.by_key(&period).expect("period");
        let mut e = Entry::new(book, &entity, &period, EntryType::Plan, cal.periods[pi].end.add_days(-1), &bk.currency, lines);
        e.version = Some(version.to_string());
        e.description = format!("plan postings {version}");
        let dr = sum(e.lines.iter().map(|x| x.debit))?;
        let cr = sum(e.lines.iter().map(|x| x.credit))?;
        if dr != cr {
            return Err(identity("plan_postings", "plan entry balances", &dr, &cr));
        }
        for ln in &e.lines {
            let a = l.account(book, &ln.account)?;
            if !a.ty.postable() {
                return Err(Error::new(Code::Account, format!("post: {} is a {} account", a.key, a.ty.as_str())));
            }
        }
        entries.push(e);
    }
    r.set("entries", SVal::Int(entries.len() as i64));
    r.set(
        "first_plan_period",
        SVal::Text(cal.periods.get(first_plan).map(|p| p.key.clone()).unwrap_or_default()),
    );
    Ok((entries, r))
}

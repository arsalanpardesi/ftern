//! Operator dispatch and run persistence (spec 13 §1, 14 §5).

use crate::json::*;
use crate::workspace::Workspace;
use duckdb::types::Value as DV;
use ftern_engine::fx::Rate;
use ftern_ops::consol::{Acquisition, OwnershipEdge};
use ftern_ops::ledger::{CcyMode, RevenueSchedule};
use ftern_ops::planning::{Employee, Instrument, RecurringLine};
use ftern_ops::statements::{Scope, StatementDef};
use ftern_ops::{RunResult, statements};
use ftern_store::{Store, canon, now_us};
use ftern_types::{Code, Date, DayCount, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;

pub const OPERATORS: &[(&str, &str, &str)] = &[
    ("trial_balance_v1", "Σ debit = Σ credit", r#"{"book":"mgmt","period":"2026-06"}"#),
    (
        "income_statement_v1",
        "NetIncome line = ledger net income",
        r#"{"book":"mgmt","from":"2026-01","to":"2026-06","version":"Fcst06"}"#,
    ),
    (
        "balance_sheet_v1",
        "assets = liabilities + equity; CYE = YTD net income",
        r#"{"book":"mgmt","period":"2026-06"}"#,
    ),
    (
        "cash_flow_indirect_v1",
        "net change in cash = movement of cash accounts (a miss is status break)",
        r#"{"book":"mgmt","from":"2026-01","to":"2026-06"}"#,
    ),
    (
        "cash_flow_direct_v1",
        "Σ direct lines = change in cash",
        r#"{"book":"mgmt","from":"2026-01","to":"2026-06"}"#,
    ),
    (
        "cash_forecast_v1",
        "opening + receipts − disbursements = closing",
        r#"{"book":"mgmt","from":"2026-07","to":"2026-12","version":"Fcst06"}"#,
    ),
    (
        "close_period_v1",
        "closing entry net = net income",
        r#"{"book":"mgmt","entity":"US","period":"2026-06","post":false}"#,
    ),
    (
        "tie_out_v1",
        "reports difference; never adjusts",
        r#"{"book":"mgmt","entity":"US","accounts":["1100"],"period":"2026-06","subledger_total":"1000.00"}"#,
    ),
    (
        "recognize_revenue_v1",
        "schedules sum to their price; nothing recognized twice",
        r#"{"book":"mgmt","entity":"US","period":"2026-06","schedules":[]}"#,
    ),
    (
        "schedule_v1",
        "each schedule sums exactly to its total; nothing generated twice",
        r#"{"book":"mgmt","entity":"US","period":"2026-06","kind":"prepaid","items":[{"id":"ins","amount":"1200.00","currency":"USD","start":"2026-01-01","end":"2027-01-01","expense_account":"6100","prepaid_account":"1300"}]}"#,
    ),
    ("plan_postings_v1", "every plan entry balances", r#"{"version":"Fcst06","book":"mgmt"}"#),
    (
        "rolling_forecast_v1",
        "horizon total = actual part + forecast part",
        r#"{"measure":"Revenue","actual":"Actual","forecast":"Fcst06"}"#,
    ),
    (
        "variance_explain_v1",
        "Σ contributions = total variance",
        r#"{"measure":"Revenue","left":"Fcst06","right":"Budget26","dim":"Product"}"#,
    ),
    (
        "pvm_v1",
        "volume + rate + cross = total",
        r#"{"volume":"Units","rate":"Price","left":"Actual","right":"Budget26","mix":"Product"}"#,
    ),
    (
        "waterfall_v1",
        "opening + steps = close",
        r#"{"opening":"100","steps":[["a","10"]],"currency":"USD"}"#,
    ),
    (
        "sensitivity_v1",
        "grid: base + delta = value; tornado: swing = |high - low|",
        r#"{"measure":"Revenue","version":"Budget","drivers":[{"input":"SeatPrice","mode":"adjust","values":["-10%","0%","10%"]}]}"#,
    ),
    (
        "review_v1",
        "close & plan health pack: checks, audit chain, three-statement ties, and material variances",
        r#"{"book":"mgmt","from":"2026-01","to":"2026-12","version":"Budget"}"#,
    ),
    (
        "allocate_v1",
        "Σ parts = pool (largest remainder)",
        r#"{"pool":"100.00","targets":{"a":"1","b":"2"},"currency":"USD"}"#,
    ),
    (
        "allocate_stepdown_v1",
        "Σ to production = Σ service cost",
        r#"{"services":[{"name":"IT","cost":"100","to":{"Ops":"1"}}],"currency":"USD"}"#,
    ),
    (
        "allocate_reciprocal_v1",
        "Σ to production = Σ service cost (exact solve)",
        r#"{"services":[],"currency":"USD"}"#,
    ),
    (
        "arr_bridge_v1",
        "S + new + expansion + reactivation − contraction − churn (+ fx) = E",
        r#"{"lines":[],"from":"2025-12-31","to":"2026-12-31","currency":"USD"}"#,
    ),
    (
        "retention_v1",
        "cohort grid",
        r#"{"lines":[],"from":"2026-01","to":"2026-12","currency":"USD"}"#,
    ),
    (
        "tie_arr_to_revenue_v1",
        "buckets = gap",
        r#"{"arr":"1000","recurring_revenue":"900","timing":"50","nonrecurring":"0","usage":"20","currency":"USD"}"#,
    ),
    (
        "headcount_v1",
        "closing = opening + hires − terms; Σ people = department cost",
        r#"{"employees":[],"from":"2026-01","to":"2026-12","currency":"USD"}"#,
    ),
    (
        "debt_schedule_v1",
        "opening + draws − repayments = closing",
        r#"{"instrument":{"principal":"1000"},"from":"2026-01","to":"2026-12","currency":"USD"}"#,
    ),
    (
        "fx_remeasure_v1",
        "monetary balances = transaction balance × closing rate",
        r#"{"book":"mgmt","entity":"UK","period":"2026-06"}"#,
    ),
    (
        "fx_translate_v1",
        "CTA by balancing = CTA by formula",
        r#"{"book":"uk.mgmt","entity":"UK","period":"2026-06","to":"USD"}"#,
    ),
    (
        "fx_variance_v1",
        "operational + fx = total",
        r#"{"actual":"100","plan":"90","actual_rate":"1.3","plan_rate":"1.25","currency":"USD"}"#,
    ),
    (
        "consolidate_v1",
        "consolidated TB balances; IC breaks reported, not plugged",
        r#"{"group":"US","period":"2026-06","currency":"USD","books":{"US":"us.mgmt","UK":"uk.mgmt"}}"#,
    ),
];

impl Workspace {
    fn scope_version<'a>(&'a self, a: &'a J) -> Result<Option<(&'a str, usize)>> {
        let Some(v) = so(a, "version") else { return Ok(None) };
        let e = self.engine()?;
        let vi = e.versions.get(v).ok_or_else(|| Error::new(Code::Name, format!("unknown version {v}")))?;
        if vi.kind == "actual" {
            return Ok(None);
        }
        Ok(Some((v, vi.actuals_through.map(|x| x + 1).unwrap_or(vi.horizon.0))))
    }

    fn period(&self, a: &J, k: &str) -> Result<usize> {
        self.ledger.period_idx(s(a, k)?)
    }

    fn statement_def(&self, a: &J, kind: &str) -> Result<StatementDef> {
        let e = self.engine()?;
        if let Some(name) = so(a, "statement") {
            let d = e
                .model
                .statements
                .get(name)
                .ok_or_else(|| Error::new(Code::Name, format!("unknown statement {name}")))?;
            return StatementDef::from_decl(d);
        }
        if let Some(d) = e.model.statements.values().find(|s| s.kind == kind) {
            return StatementDef::from_decl(d);
        }
        Ok(if kind == "income" {
            StatementDef::default_income()
        } else {
            StatementDef::default_balance()
        })
    }

    /// Run an operator by name with JSON arguments; the run is persisted with its summary,
    /// detail and lineage. Proposed entries are posted only when `post: true`.
    pub fn run(&mut self, op: &str, a: &J) -> Result<(String, RunResult)> {
        let settings = self.settings()?;
        // Ledger reads as recorded at an instant (spec 08 §7): entries posted after it are
        // left out. An `as_recorded` workspace view has already left them out.
        let recorded: Option<u64> = match so(a, "as_recorded") {
            Some(t) => Some(self.posted_seq_at(ftern_types::parse_timestamp_us(t)?)?),
            None => None,
        };
        if recorded.is_some() && b(a, "post") {
            return Err(Error::new(Code::Guard, "an as_recorded run cannot post").fix("Drop `post` or `as_recorded`."));
        }
        let mut post_after: Option<Vec<ftern_ops::Entry>> = None;
        let r: RunResult = match op {
            "trial_balance_v1" => {
                let to = self.period(a, "period")?;
                let from = match so(a, "from") {
                    Some(f) => Some(self.ledger.period_idx(f)?),
                    None => None,
                };
                self.ledger.trial_balance(
                    s(a, "book")?,
                    so(a, "entity"),
                    from,
                    to,
                    recorded,
                    if so(a, "currency_mode") == Some("transaction") {
                        CcyMode::Transaction
                    } else {
                        CcyMode::Functional
                    },
                    self.scope_version(a)?,
                )?
            }
            "income_statement_v1" | "balance_sheet_v1" | "cash_flow_indirect_v1" | "cash_flow_direct_v1" | "cash_forecast_v1" => {
                let book = s(a, "book")?;
                let sc = Scope {
                    book,
                    entity: so(a, "entity"),
                    as_recorded: recorded,
                    plan: self.scope_version(a)?,
                };
                let version = so(a, "version").map(String::from);
                let e = self.engine()?;
                let cal = e.model.calendar().clone();
                match op {
                    "balance_sheet_v1" => {
                        let at = self.period(a, "period")?;
                        let def = self.statement_def(a, "balance")?;
                        let mut m = |name: &str| -> Result<Option<Dec>> {
                            let mut c = BTreeMap::new();
                            c.insert(e.model.time_dim.clone(), cal.periods[at].key.clone());
                            Ok(e.value_at(name, version.as_deref().unwrap_or(&e.default_version().unwrap_or_default()), &c)?
                                .num()
                                .copied())
                        };
                        statements::balance_sheet(&self.ledger, &def, &sc, at, &mut m)?
                    }
                    _ => {
                        let from = self.period(a, "from")?;
                        let to = self.period(a, "to")?;
                        match op {
                            "income_statement_v1" => {
                                let def = self.statement_def(a, "income")?;
                                let mut m = |name: &str| -> Result<Option<Dec>> {
                                    let mut c = BTreeMap::new();
                                    c.insert(e.model.time_dim.clone(), format!("{}..{}", cal.periods[from].key, cal.periods[to].key));
                                    Ok(e.value_at(name, version.as_deref().unwrap_or(&e.default_version().unwrap_or_default()), &c)?
                                        .num()
                                        .copied())
                                };
                                statements::income_statement(&self.ledger, &def, &sc, from, to, &mut m)?
                            }
                            "cash_flow_indirect_v1" => statements::cash_flow_indirect(&self.ledger, &sc, from, to, b(a, "strict"))?,
                            "cash_flow_direct_v1" => statements::cash_flow_direct(&self.ledger, &sc, from, to)?,
                            _ => statements::cash_forecast(&self.ledger, &sc, from, to, d_opt(a, "minimum_cash")?)?,
                        }
                    }
                }
            }
            "close_period_v1" => {
                let r = self.ledger.close_period(s(a, "book")?, s(a, "entity")?, s(a, "period")?)?;
                if b(a, "post") {
                    post_after = Some(r.proposed.clone());
                }
                r
            }
            "tie_out_v1" => {
                let accts: Vec<String> = a
                    .get("accounts")
                    .and_then(|x| x.as_array())
                    .map(|v| v.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
                    .unwrap_or_default();
                self.ledger.tie_out(
                    s(a, "book")?,
                    s(a, "entity")?,
                    &accts,
                    s(a, "period")?,
                    d(a, "subledger_total")?,
                    d_opt(a, "reference")?,
                    &settings,
                )?
            }
            "recognize_revenue_v1" => {
                let mut sch = vec![];
                for x in a.get("schedules").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    sch.push(RevenueSchedule {
                        id: s(&x, "id")?.into(),
                        book: s(a, "book")?.into(),
                        entity: s(a, "entity")?.into(),
                        contract: so(&x, "contract").unwrap_or("").into(),
                        amount: d(&x, "amount")?,
                        ccy: s(&x, "currency")?.into(),
                        straight_line: so(&x, "pattern").unwrap_or("straight_line") == "straight_line",
                        start: date(&x, "start")?,
                        end: so(&x, "end").map(Date::parse).transpose()?,
                        recognize_on: so(&x, "recognize_on").map(Date::parse).transpose()?,
                        deferred_account: s(&x, "deferred_account")?.into(),
                        revenue_account: s(&x, "revenue_account")?.into(),
                    });
                }
                let r = self.ledger.recognize_revenue(&sch, s(a, "book")?, s(a, "entity")?, s(a, "period")?)?;
                if b(a, "post") {
                    post_after = Some(r.proposed.clone());
                }
                r
            }
            "schedule_v1" => {
                use ftern_ops::schedules::{ScheduleItem, ScheduleKind};
                let kind = ScheduleKind::parse(s(a, "kind")?)?;
                let acct = |x: &J, keys: &[&str]| -> Result<String> {
                    keys.iter()
                        .find_map(|k| so(x, k))
                        .map(String::from)
                        .ok_or_else(|| Error::new(Code::Type, format!("schedule rows need `{}`", keys[0])))
                };
                let credit_keys: &[&str] = match kind {
                    ScheduleKind::Prepaid => &["prepaid_account", "credit_account"],
                    ScheduleKind::AccrualReversing => &["accrual_account", "credit_account"],
                    ScheduleKind::Depreciation => &["accumulated_account", "credit_account"],
                };
                let mut items = vec![];
                for x in a.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let amount = match d_opt(&x, "amount")? {
                        Some(v) => v,
                        None => d_opt(&x, "cost")?.ok_or_else(|| Error::new(Code::Type, "schedule rows need `amount` (or `cost`)"))?,
                    };
                    items.push(ScheduleItem {
                        id: s(&x, "id")?.into(),
                        amount,
                        ccy: s(&x, "currency")?.into(),
                        start: so(&x, "start").map(Date::parse).transpose()?,
                        end: so(&x, "end").map(Date::parse).transpose()?,
                        period: so(&x, "period").map(String::from),
                        debit_account: acct(&x, &["expense_account", "debit_account"])?,
                        credit_account: acct(&x, credit_keys)?,
                        salvage: d_opt(&x, "salvage")?.unwrap_or(Dec::ZERO),
                        life_periods: int_arg(&x, "life_periods")?,
                        declining: so(&x, "method") == Some("declining"),
                        half_month: so(&x, "convention") == Some("half_month"),
                    });
                }
                let r = self.ledger.schedule(kind, &items, s(a, "book")?, s(a, "entity")?, s(a, "period")?)?;
                if b(a, "post") {
                    post_after = Some(r.proposed.clone());
                }
                r
            }
            "plan_postings_v1" => {
                let version = s(a, "version")?.to_string();
                let (entries, r) = statements::plan_postings(self.engine()?, &self.ledger, &version, s(a, "book")?, settings.rounding)?;
                self.store_plan_entries(&version, entries)?;
                r
            }
            "rolling_forecast_v1" => {
                ftern_ops::planning::rolling_forecast(self.engine()?, s(a, "measure")?, s(a, "actual")?, s(a, "forecast")?, so(a, "compare"))?
            }
            "variance_explain_v1" => ftern_ops::planning::variance_explain(
                self.engine()?,
                s(a, "measure")?,
                s(a, "left")?,
                s(a, "right")?,
                s(a, "dim")?,
                &map_ss(a, "filter"),
                b(a, "cost"),
            )?,
            "pvm_v1" => ftern_ops::planning::pvm(
                self.engine()?,
                s(a, "volume")?,
                s(a, "rate")?,
                s(a, "left")?,
                s(a, "right")?,
                s(a, "mix")?,
                &map_ss(a, "filter"),
            )?,
            "waterfall_v1" => {
                let mut steps = vec![];
                for x in a.get("steps").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let label = x.get(0).and_then(|v| v.as_str()).unwrap_or("").to_string();
                    steps.push((label, dec_of(x.get(1).unwrap_or(&J::Null), "step amount")?));
                }
                ftern_ops::planning::waterfall(d(a, "opening")?, &steps, d_opt(a, "close")?, so(a, "currency").unwrap_or(""))?
            }
            "sensitivity_v1" => {
                let e = self.engine()?;
                let measure = s(a, "measure")?;
                let version = so(a, "version")
                    .map(String::from)
                    .or_else(|| e.default_version())
                    .ok_or_else(|| Error::new(Code::Name, "no version specified"))?;
                let kind = so(a, "kind").unwrap_or("grid");
                let filter = map_ss(a, "filter");
                let mut drivers = Vec::new();
                for item in a.get("drivers").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let input = item
                        .get("input")
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| Error::new(Code::Type, "each sensitivity driver requires an \"input\" string"))?
                        .to_string();
                    let mode = item.get("mode").and_then(|v| v.as_str()).unwrap_or("adjust").to_string();
                    let cell = map_ss(&item, "cell");
                    let values: Vec<String> = if let Some(arr) = item.get("values").and_then(|v| v.as_array()) {
                        arr.iter()
                            .map(|v| match v {
                                J::String(s) => Ok(s.clone()),
                                J::Number(n) if n.is_i64() => Ok(n.to_string()),
                                _ => Err(Error::new(Code::Type, "sensitivity values must be exact strings (e.g. \"-10%\", \"100.00\")")),
                            })
                            .collect::<Result<_>>()?
                    } else if let (Some(lo), Some(hi)) = (item.get("low").and_then(|v| v.as_str()), item.get("high").and_then(|v| v.as_str())) {
                        vec![lo.to_string(), hi.to_string()]
                    } else {
                        vec![]
                    };
                    drivers.push(ftern_ops::planning::SensitivityDriver { input, cell, mode, values });
                }
                ftern_ops::planning::sensitivity(e, measure, &version, &filter, kind, &drivers)?
            }
            "review_v1" => {
                let book = so(a, "book").unwrap_or("mgmt");
                let from = s(a, "from")?;
                let to = s(a, "to")?;
                let version = so(a, "version");
                let compare = so(a, "compare");
                let materiality = d_opt(a, "materiality")?;
                self.review_pack(book, from, to, version, compare, materiality)?
            }
            "allocate_v1" => {
                let targets: Vec<(String, Dec)> = a
                    .get("targets")
                    .and_then(|v| v.as_object())
                    .map(|m| m.iter().map(|(k, v)| dec_of(v, k).map(|d| (k.clone(), d))).collect::<Result<_>>())
                    .transpose()?
                    .unwrap_or_default();
                let ccy = so(a, "currency").unwrap_or("");
                let scale = uint_arg(a, "scale")?
                    .map(|x| x as u8)
                    .unwrap_or_else(|| ftern_types::currency::iso_minor(ccy).unwrap_or(2));
                ftern_ops::planning::allocate(d(a, "pool")?, &targets, scale, ccy)?
            }
            "allocate_stepdown_v1" | "allocate_reciprocal_v1" => {
                let mut svc = vec![];
                for x in a.get("services").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let to: Vec<(String, Dec)> = x
                        .get("to")
                        .and_then(|v| v.as_object())
                        .map(|m| m.iter().map(|(k, v)| dec_of(v, k).map(|d| (k.clone(), d))).collect::<Result<_>>())
                        .transpose()?
                        .unwrap_or_default();
                    svc.push((s(&x, "name")?.to_string(), d(&x, "cost")?, to));
                }
                let ccy = so(a, "currency").unwrap_or("");
                let scale = ftern_types::currency::iso_minor(ccy).unwrap_or(2);
                if op == "allocate_stepdown_v1" {
                    ftern_ops::planning::allocate_stepdown(&svc, scale, ccy)?
                } else {
                    ftern_ops::planning::allocate_reciprocal(&svc, scale, ccy)?
                }
            }
            "arr_bridge_v1" | "retention_v1" => {
                let ccy = s(a, "currency")?.to_string();
                let mut lines = vec![];
                for x in a.get("lines").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    lines.push(RecurringLine {
                        id: so(&x, "id").unwrap_or("").into(),
                        customer: s(&x, "customer")?.into(),
                        product: so(&x, "product").map(String::from),
                        usage: so(&x, "class") == Some("usage_variable"),
                        valid_from: date(&x, "valid_from")?,
                        valid_to: date(&x, "valid_to")?,
                        qty: d_opt(&x, "qty")?.unwrap_or(Dec::ONE),
                        price: d(&x, "price")?,
                        ccy: so(&x, "currency").unwrap_or(&ccy).into(),
                        periods_per_year: match so(&x, "billing_frequency").unwrap_or("annual") {
                            "monthly" => 12,
                            "quarterly" => 4,
                            _ => 1,
                        },
                    });
                }
                let rates = self.rates.clone();
                if op == "retention_v1" {
                    let to_ccy = ccy.clone();
                    let cal = self.engine()?.model.calendar().clone();
                    let (f, t) = (self.period(a, "from")?, self.period(a, "to")?);
                    let on = cal.periods[t].end.add_days(-1);
                    let conv = |x: &Dec, c: &str| -> Result<Dec> { Ok(rates.convert(x, c, &to_ccy, "closing", on)?.0) };
                    ftern_ops::planning::retention(&lines, &cal, f, t, &ccy, &conv)?
                } else {
                    let from = date(a, "from")?;
                    let to = date(a, "to")?;
                    let lookback = from.add_months(-(int_arg(a, "lookback_periods")?.unwrap_or(12) as i32));
                    let to_ccy = ccy.clone();
                    let conv = |x: &Dec, c: &str| -> Result<Dec> { Ok(rates.convert(x, c, &to_ccy, "closing", to)?.0) };
                    let conv_from = |x: &Dec, c: &str| -> Result<Dec> { Ok(rates.convert(x, c, &to_ccy, "closing", from)?.0) };
                    let reported = so(a, "fx_mode") == Some("reported");
                    ftern_ops::planning::arr_bridge(
                        &lines,
                        from,
                        to,
                        lookback,
                        b(a, "include_usage"),
                        &ccy,
                        &conv,
                        if reported { Some(&conv_from) } else { None },
                    )?
                }
            }
            "tie_arr_to_revenue_v1" => ftern_ops::planning::tie_arr_to_revenue(
                d(a, "arr")?,
                d(a, "recurring_revenue")?,
                d(a, "timing")?,
                d(a, "nonrecurring")?,
                d(a, "usage")?,
                s(a, "currency")?,
            )?,
            "headcount_v1" => {
                let mut emps = vec![];
                for x in a.get("employees").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    emps.push(Employee {
                        id: s(&x, "id")?.into(),
                        department: s(&x, "department")?.into(),
                        start: date(&x, "start")?,
                        end: so(&x, "end").map(Date::parse).transpose()?,
                        annual_salary: d(&x, "annual_salary")?,
                    });
                }
                let cal = self.engine()?.model.calendar().clone();
                ftern_ops::planning::headcount_roster(&emps, &cal, self.period(a, "from")?, self.period(a, "to")?, s(a, "currency")?)?
            }
            "debt_schedule_v1" => {
                let x = a.get("instrument").cloned().unwrap_or(J::Null);
                let sched = |k: &str| -> Result<Vec<(usize, Dec)>> {
                    let mut out = vec![];
                    for p in x.get(k).and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                        out.push((self.ledger.period_idx(s(&p, "period")?)?, d(&p, "amount")?));
                    }
                    Ok(out)
                };
                let draws = sched("draws")?;
                let reps = sched("repayments")?;
                let ins = Instrument {
                    id: so(&x, "id").unwrap_or("loan").into(),
                    opening_principal: d_opt(&x, "principal")?.unwrap_or(Dec::ZERO),
                    draws,
                    repayments: reps,
                    annual_rate: d_opt(&x, "rate")?.unwrap_or(Dec::ZERO),
                    day_count: so(&x, "day_count").and_then(DayCount::parse).unwrap_or(settings.day_count),
                    amortization: so(&x, "amortization").unwrap_or("bullet").into(),
                    maturity: so(&x, "maturity").map(|p| self.ledger.period_idx(p)).transpose()?,
                };
                let cal = self.engine()?.model.calendar().clone();
                ftern_ops::planning::debt_schedule(&ins, &cal, self.period(a, "from")?, self.period(a, "to")?, s(a, "currency")?)?
            }
            "fx_remeasure_v1" => {
                let r = ftern_ops::fxops::remeasure(&self.ledger, &self.rates, s(a, "book")?, s(a, "entity")?, s(a, "period")?)?;
                if b(a, "post") {
                    post_after = Some(r.proposed.clone());
                }
                r
            }
            "fx_translate_v1" => ftern_ops::fxops::translate(&self.ledger, &self.rates, s(a, "book")?, s(a, "entity")?, s(a, "period")?, s(a, "to")?)?,
            "fx_variance_v1" => ftern_ops::planning::fx_variance(d(a, "actual")?, d(a, "plan")?, d(a, "actual_rate")?, d(a, "plan_rate")?, s(a, "currency")?)?,
            "consolidate_v1" => {
                let books = map_ss(a, "books");
                let mut acq = vec![];
                for x in a.get("acquisitions").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    acq.push(Acquisition {
                        entity: s(&x, "entity")?.into(),
                        equity_at_acquisition: d(&x, "equity_at_acquisition")?,
                        goodwill: d_opt(&x, "goodwill")?.unwrap_or(Dec::ZERO),
                    });
                }
                let r = ftern_ops::consol::consolidate(
                    &self.ledger,
                    &self.rates,
                    &books,
                    s(a, "group")?,
                    s(a, "period")?,
                    s(a, "currency")?,
                    &self.edges,
                    &acq,
                    &settings,
                )?;
                if b(a, "post") {
                    post_after = Some(r.proposed.clone());
                }
                r
            }
            _ => return Err(Error::new(Code::Name, format!("unknown operator {op}")).fix("List operators with the `tools` verb.")),
        };
        if let Some(entries) = post_after
            && !entries.is_empty()
        {
            self.post(entries)?;
        }
        let run_id = self.persist_run(op, a, &r)?;
        Ok((run_id, r))
    }

    fn persist_run(&self, op: &str, a: &J, r: &RunResult) -> Result<String> {
        self.store.tx(|s| self.persist_run_in(s, op, a, r))
    }

    /// Write a run record inside the caller's open transaction; returns its run id.
    pub(crate) fn persist_run_in(&self, s: &Store, op: &str, a: &J, r: &RunResult) -> Result<String> {
        let seq = s.next_seq()?;
        let run_id = format!("R{seq:010}");
        let summary: serde_json::Map<String, J> = r.summary.iter().map(|(k, v)| (k.clone(), sval_json(v))).collect();
        // A run on an as_recorded view says so in its stored arguments (spec 13 §1).
        let mut a = a.clone();
        if let (Some(t), J::Object(m)) = (self.as_recorded, &mut a) {
            m.entry("as_recorded").or_insert(J::String(ftern_types::format_timestamp_us(t)));
        }
        let a = &a;
        let hash = self.model_hash.clone().unwrap_or_default();
        let pack = self.engine.as_ref().map(|e| e.model.pack.clone()).unwrap_or_default();
        {
            s.exec(
                "INSERT INTO ftern_run.run VALUES (?, ?, ?, ?, ?, ?, make_timestamp(?), true, NULL, ?)",
                &[
                    DV::Text(run_id.clone()),
                    DV::Text(op.into()),
                    DV::Text(r.rule_version.clone()),
                    DV::Text(pack),
                    DV::Text(hash),
                    DV::Text(canon(a)),
                    DV::BigInt(now_us()),
                    DV::BigInt(seq),
                ],
            )?;
            s.exec(
                "INSERT INTO ftern_run.summary VALUES (?, ?, ?, ?, ?)",
                &[
                    DV::Text(run_id.clone()),
                    DV::Boolean(r.identity_ok),
                    DV::Text(r.status.as_str().into()),
                    DV::BigInt(r.rows.len() as i64),
                    DV::Text(canon(&J::Object(summary))),
                ],
            )?;
            let detail: Vec<Vec<DV>> = r
                .rows
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    vec![
                        DV::Text(run_id.clone()),
                        DV::BigInt(i as i64),
                        DV::Text(J::Array(row.iter().map(sval_json).collect()).to_string()),
                    ]
                })
                .collect();
            s.append("ftern_run", "detail", &detail)?;
            let lineage: Vec<Vec<DV>> = r
                .lineage
                .iter()
                .map(|l| {
                    let (c, sc, cc) = match &l.contribution {
                        Some((d, c)) => (DV::HugeInt(d.coef()), DV::UTinyInt(d.scale()), DV::Text(c.clone())),
                        None => (DV::Null, DV::Null, DV::Null),
                    };
                    vec![
                        DV::Text(run_id.clone()),
                        DV::Text(l.output_key.clone()),
                        DV::Text(l.source_kind.clone()),
                        DV::Text(l.source_key.clone()),
                        c,
                        sc,
                        cc,
                        DV::Text(l.role.clone()),
                        match &l.note {
                            Some(n) => DV::Text(n.clone()),
                            None => DV::Null,
                        },
                    ]
                })
                .collect();
            s.append("ftern_run", "lineage", &lineage)?;
        }
        Ok(run_id)
    }

    /// Close & plan review health pack (`review_v1`): runs model checks, audit chain
    /// verification, trial balance, income statement, balance sheet, strict indirect cash
    /// flow, and optional material variance flags into one prioritized exception table.
    fn review_pack(&mut self, book: &str, from: &str, to: &str, version: Option<&str>, compare: Option<&str>, materiality: Option<Dec>) -> Result<RunResult> {
        let mut r = RunResult::new("review", &["severity", "category", "item", "status", "detail"])
            .arg("book", book)
            .arg("from", from)
            .arg("to", to);
        if let Some(v) = version {
            r = r.arg("version", v);
        }

        let mut errors = 0i64;
        let mut warnings = 0i64;
        let mut material_variances = 0i64;
        let mut passed = 0i64;
        let mut total = 0i64;

        // 1. Model evaluation & `check` assertions
        if let Ok(e) = self.engine() {
            let v_check = version.map(String::from).or_else(|| e.default_version());
            if let Some(v) = v_check {
                total += 1;
                match self.recalc(std::slice::from_ref(&v)) {
                    Ok(rep) => {
                        passed += 1;
                        r.row(vec![
                            "ok".into(),
                            "model".into(),
                            format!("recalc({v})").into(),
                            "pass".into(),
                            format!("{} cells evaluated", rep.cells).into(),
                        ]);
                        for chk in rep.checks {
                            total += 1;
                            if chk.failed.is_empty() {
                                passed += 1;
                            } else {
                                let sev = if chk.warn {
                                    warnings += 1;
                                    "warn"
                                } else {
                                    errors += 1;
                                    "error"
                                };
                                r.row(vec![
                                    sev.into(),
                                    "check".into(),
                                    chk.name.into(),
                                    "fail".into(),
                                    format!("{} failing cell(s)", chk.failed.len()).into(),
                                ]);
                            }
                        }
                    }
                    Err(e) => {
                        errors += 1;
                        r.row(vec![
                            "error".into(),
                            "model".into(),
                            format!("recalc({v})").into(),
                            "fail".into(),
                            format!("{}: {}", e.code, e.message).into(),
                        ]);
                    }
                }
            }
        }

        // 2. Audit chain integrity
        total += 1;
        match self.verify() {
            Ok(n) => {
                passed += 1;
                r.row(vec![
                    "ok".into(),
                    "audit".into(),
                    "hash_chain".into(),
                    "pass".into(),
                    format!("{n} events verified").into(),
                ]);
            }
            Err(e) => {
                errors += 1;
                r.row(vec![
                    "error".into(),
                    "audit".into(),
                    "hash_chain".into(),
                    "fail".into(),
                    format!("{}: {}", e.code, e.message).into(),
                ]);
            }
        }

        // 3. Statement & ledger tie-outs
        let mut check_op = |ws: &mut Workspace, label: &str, op: &str, args: J| {
            total += 1;
            match ws.run(op, &args) {
                Ok((_, res)) if res.identity_ok && res.status == ftern_ops::Status::Ok => {
                    passed += 1;
                    r.row(vec!["ok".into(), "statement".into(), label.into(), "pass".into(), "identity_ok".into()]);
                }
                Ok((_, res)) => {
                    errors += 1;
                    r.row(vec![
                        "error".into(),
                        "statement".into(),
                        label.into(),
                        res.status.as_str().into(),
                        format!("identity_ok={}", res.identity_ok).into(),
                    ]);
                }
                Err(e) => {
                    errors += 1;
                    r.row(vec![
                        "error".into(),
                        "statement".into(),
                        label.into(),
                        "fail".into(),
                        format!("{}: {}", e.code, e.message).into(),
                    ]);
                }
            }
        };

        let mut tb_args = json!({"book": book, "period": to});
        let mut is_args = json!({"book": book, "from": from, "to": to});
        let mut bs_args = json!({"book": book, "period": to});
        let mut cf_args = json!({"book": book, "from": from, "to": to, "strict": true});
        if let Some(v) = version {
            tb_args["version"] = json!(v);
            is_args["version"] = json!(v);
            bs_args["version"] = json!(v);
            cf_args["version"] = json!(v);
        }
        check_op(self, "trial_balance_v1", "trial_balance_v1", tb_args);
        check_op(self, "income_statement_v1", "income_statement_v1", is_args);
        check_op(self, "balance_sheet_v1", "balance_sheet_v1", bs_args);
        check_op(self, "cash_flow_indirect_v1", "cash_flow_indirect_v1", cf_args);

        // 4. Optional material variance flags
        if let (Some(left), Some(right), Some(thresh)) = (version, compare, materiality)
            && let Ok(d) = self.diff(left, Some(right), None, None, 200)
            && let Some(impacts) = d.get("measure_impacts").and_then(|v| v.as_array())
        {
            for imp in impacts {
                let m = imp.get("measure").and_then(|v| v.as_str()).unwrap_or("");
                let delta_s = imp.get("delta").and_then(|v| v.as_str()).unwrap_or("");
                let head = delta_s.split_whitespace().next().unwrap_or("");
                if let Ok(dv) = Dec::parse(head)
                    && dv.abs() >= thresh
                {
                    material_variances += 1;
                    r.row(vec![
                        "info".into(),
                        "variance".into(),
                        m.into(),
                        "material".into(),
                        format!("{left} vs {right}: delta {delta_s}").into(),
                    ]);
                }
            }
        }

        let clean = errors == 0;
        r.identity_ok = clean;
        r.status = if clean { ftern_ops::Status::Ok } else { ftern_ops::Status::Break };
        r.set("clean", clean);
        r.set("errors", errors);
        r.set("warnings", warnings);
        r.set("material_variances", material_variances);
        r.set("checks_passed", passed);
        r.set("checks_total", total);
        Ok(r)
    }

    /// Detail rows of a stored run, paged.
    pub fn run_detail(&self, run_id: &str, offset: usize, limit: usize) -> Result<Vec<J>> {
        let rows = self.store.rows(
            "SELECT row FROM ftern_run.detail WHERE run_id = ? ORDER BY row_no LIMIT ? OFFSET ?",
            &[DV::Text(run_id.into()), DV::BigInt(limit as i64), DV::BigInt(offset as i64)],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| serde_json::from_str(r[0].as_str().unwrap_or("null")).unwrap_or(J::Null))
            .collect())
    }

    /// The recorded summary of a run: rule, arguments, model hash, identity and status, and
    /// the summary fields. `FTERN_NAME` when there is no such run.
    pub fn run_summary(&self, run_id: &str) -> Result<J> {
        let rows = self.store.rows(
            "SELECT r.rule_id, r.rule_version, r.model_hash, r.args, s.identity_ok, s.status, s.rows, s.detail \
             FROM ftern_run.run r JOIN ftern_run.summary s USING (run_id) WHERE r.run_id = ?",
            &[DV::Text(run_id.into())],
        )?;
        let r = rows.first().ok_or_else(|| Error::new(Code::Name, format!("no run {run_id}")))?;
        let parse = |v: &J| v.as_str().and_then(|t| serde_json::from_str::<J>(t).ok()).unwrap_or(J::Null);
        Ok(serde_json::json!({
            "run_id": run_id, "rule": r[0], "rule_version": r[1], "model_hash": r[2], "args": parse(&r[3]),
            "identity_ok": r[4], "status": r[5], "rows": r[6], "summary": parse(&r[7]),
        }))
    }

    pub fn lineage_of(&self, run_id: &str, key: Option<&str>) -> Result<Vec<J>> {
        let rows = self.store.rows("SELECT output_key, source_kind, source_key, contribution_coef, contribution_scale, contribution_ccy, role, note FROM ftern_run.lineage WHERE run_id = ?", &[DV::Text(run_id.into())])?;
        let mut out = vec![];
        for r in rows {
            if key.is_some_and(|k| r[0].as_str() != Some(k)) {
                continue;
            }
            let contrib = match (&r[3], &r[4]) {
                (J::String(c), J::Number(s)) => Dec::new(c.parse().unwrap_or(0), s.as_u64().unwrap_or(0) as u8)
                    .map(|d| format!("{d} {}", r[5].as_str().unwrap_or("")))
                    .ok(),
                _ => None,
            };
            out.push(json!({"output_key": r[0], "source_kind": r[1], "source_key": r[2], "contribution": contrib, "role": r[6], "note": r[7]}));
        }
        Ok(out)
    }

    /// Recorded operator runs, newest first, filtered by optional rule and time bounds
    /// (`runs` verb, ui_components_spec §4.2).
    pub fn list_runs(&self, rule: Option<&str>, since_us: Option<i64>, until_us: Option<i64>, offset: usize, limit: usize) -> Result<(usize, Vec<J>)> {
        let rule_dv = || rule.map(|r| DV::Text(r.to_string())).unwrap_or(DV::Null);
        let since_dv = || since_us.map(DV::BigInt).unwrap_or(DV::Null);
        let until_dv = || until_us.map(DV::BigInt).unwrap_or(DV::Null);
        let count_rows = self.store.rows(
            "SELECT count(*) FROM ftern_run.run r \
             WHERE (? IS NULL OR r.rule_id = ?) \
               AND (? IS NULL OR epoch_us(r.started_at) >= ?) \
               AND (? IS NULL OR epoch_us(r.started_at) <= ?)",
            &[rule_dv(), rule_dv(), since_dv(), since_dv(), until_dv(), until_dv()],
        )?;
        let total = count_rows.first().and_then(|r| r.first()).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let rows = self.store.rows(
            "SELECT r.run_id, r.rule_id, r.rule_version, r.pack, r.model_hash, \
                    epoch_us(r.started_at), r.ok, r.error_code, s.identity_ok, s.status, s.rows \
             FROM ftern_run.run r \
             LEFT JOIN ftern_run.summary s USING (run_id) \
             WHERE (? IS NULL OR r.rule_id = ?) \
               AND (? IS NULL OR epoch_us(r.started_at) >= ?) \
               AND (? IS NULL OR epoch_us(r.started_at) <= ?) \
             ORDER BY r.seq DESC \
             LIMIT ? OFFSET ?",
            &[
                rule_dv(),
                rule_dv(),
                since_dv(),
                since_dv(),
                until_dv(),
                until_dv(),
                DV::BigInt(limit as i64),
                DV::BigInt(offset as i64),
            ],
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let started = r[5].as_i64().map(ftern_types::format_timestamp_us);
            out.push(json!({
                "run_id": r[0],
                "rule": r[1],
                "rule_version": r[2],
                "pack": r[3],
                "model_hash": r[4],
                "started_at": started,
                "ok": r[6],
                "error_code": r[7],
                "identity_ok": r[8],
                "status": r[9],
                "rows": r[10],
            }));
        }
        Ok((total, out))
    }

    /// Calendar periods with start, end and per-book status history
    /// (`periods` verb, ui_components_spec §4.2).
    pub fn list_periods(&self, book: Option<&str>, offset: usize, limit: usize) -> Result<J> {
        let book_dv = || book.map(|b| DV::Text(b.to_string())).unwrap_or(DV::Null);
        let status_rows = self.store.rows(
            "SELECT book, period_key, status, \"by\", epoch_us(recorded_at), seq \
             FROM ftern.period_status \
             WHERE (? IS NULL OR book = ?) \
             ORDER BY seq ASC",
            &[book_dv(), book_dv()],
        )?;
        let mut books: std::collections::BTreeSet<String> = self
            .ledger
            .books
            .keys()
            .filter(|b| book.is_none_or(|want| want == b.as_str()))
            .cloned()
            .collect();
        // (period_key -> (book -> history))
        let mut history: BTreeMap<String, BTreeMap<String, Vec<J>>> = BTreeMap::new();
        for r in status_rows {
            let bk = r[0].as_str().unwrap_or("").to_string();
            let pk = r[1].as_str().unwrap_or("").to_string();
            let st = r[2].as_str().unwrap_or("open").to_string();
            let by = r[3].as_str().unwrap_or("").to_string();
            let at = r[4].as_i64().map(ftern_types::format_timestamp_us);
            let seq = r[5].as_i64().unwrap_or(0);
            books.insert(bk.clone());
            history.entry(pk).or_default().entry(bk).or_default().push(json!({
                "status": st,
                "by": by,
                "recorded_at": at,
                "seq": seq,
            }));
        }
        let mut all_periods: Vec<(String, String, Option<String>, Option<String>)> = vec![];
        if let Some(e) = &self.engine {
            for p in &e.model.calendar().periods {
                all_periods.push((p.key.clone(), p.label.clone(), Some(p.start.to_string()), Some(p.end.to_string())));
            }
        } else {
            for pk in history.keys() {
                all_periods.push((pk.clone(), pk.clone(), None, None));
            }
        }
        let total = all_periods.len();
        let page: Vec<J> = all_periods
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(key, label, start, end)| {
                let mut per_book = serde_json::Map::new();
                for bk in &books {
                    let h = history.get(&key).and_then(|m| m.get(bk)).cloned().unwrap_or_default();
                    let current = h.last().and_then(|x| x.get("status")).and_then(|v| v.as_str()).unwrap_or("open");
                    per_book.insert(bk.clone(), json!({"status": current, "history": h}));
                }
                json!({
                    "key": key,
                    "label": label,
                    "start": start,
                    "end": end,
                    "books": per_book,
                })
            })
            .collect();
        Ok(json!({
            "summary": {"total": total, "returned": page.len(), "books": books},
            "periods": page,
        }))
    }

    /// Audit timeline events, newest first, excluding host-only setting events so settings and
    /// file paths are never exposed to agents (`audit` verb, ui_components_spec §4.2, §8).
    pub fn list_audit(&self, action: Option<&str>, since_us: Option<i64>, until_us: Option<i64>, offset: usize, limit: usize) -> Result<(usize, Vec<J>, bool)> {
        const HIDDEN_ACTIONS: &[&str] = &["set_allow_remote_sources", "set_pushdown_db", "set_calc_backend"];
        let chain_ok = self.store.verify().is_ok();
        if action.is_some_and(|a| HIDDEN_ACTIONS.contains(&a)) {
            return Ok((0, vec![], chain_ok));
        }
        let act_dv = || action.map(|a| DV::Text(a.to_string())).unwrap_or(DV::Null);
        let since_dv = || since_us.map(DV::BigInt).unwrap_or(DV::Null);
        let until_dv = || until_us.map(DV::BigInt).unwrap_or(DV::Null);
        let count_rows = self.store.rows(
            "SELECT count(*) FROM ftern_audit.event \
             WHERE action NOT IN ('set_allow_remote_sources', 'set_pushdown_db', 'set_calc_backend') \
               AND (? IS NULL OR action = ?) \
               AND (? IS NULL OR epoch_us(\"at\") >= ?) \
               AND (? IS NULL OR epoch_us(\"at\") <= ?)",
            &[act_dv(), act_dv(), since_dv(), since_dv(), until_dv(), until_dv()],
        )?;
        let total = count_rows.first().and_then(|r| r.first()).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let rows = self.store.rows(
            "SELECT seq, epoch_us(\"at\"), actor, action, target \
             FROM ftern_audit.event \
             WHERE action NOT IN ('set_allow_remote_sources', 'set_pushdown_db', 'set_calc_backend') \
               AND (? IS NULL OR action = ?) \
               AND (? IS NULL OR epoch_us(\"at\") >= ?) \
               AND (? IS NULL OR epoch_us(\"at\") <= ?) \
             ORDER BY seq DESC \
             LIMIT ? OFFSET ?",
            &[
                act_dv(),
                act_dv(),
                since_dv(),
                since_dv(),
                until_dv(),
                until_dv(),
                DV::BigInt(limit as i64),
                DV::BigInt(offset as i64),
            ],
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let at = r[1].as_i64().map(ftern_types::format_timestamp_us);
            out.push(json!({
                "seq": r[0],
                "at": at,
                "actor": r[2],
                "action": r[3],
                "target": r[4],
            }));
        }
        Ok((total, out, chain_ok))
    }

    pub fn add_rate_json(&mut self, v: &J) -> Result<usize> {
        let mut rates = vec![];
        for x in v.as_array().cloned().unwrap_or_default() {
            rates.push(Rate {
                id: so(&x, "id").map(String::from).unwrap_or_else(|| {
                    format!(
                        "{}{}{}{}",
                        so(&x, "base").unwrap_or(""),
                        so(&x, "quote").unwrap_or(""),
                        so(&x, "type").unwrap_or(""),
                        so(&x, "valid_from").unwrap_or("")
                    )
                }),
                base: s(&x, "base")?.into(),
                quote: s(&x, "quote")?.into(),
                rate_type: s(&x, "type")?.into(),
                valid_from: date(&x, "valid_from")?,
                valid_to: date(&x, "valid_to")?,
                price: d(&x, "price")?,
                source: so(&x, "source").unwrap_or("").into(),
            });
        }
        self.add_rates(rates)
    }

    pub fn add_ownership_json(&mut self, v: &J) -> Result<usize> {
        let mut edges = vec![];
        for x in v.as_array().cloned().unwrap_or_default() {
            edges.push(OwnershipEdge {
                parent: s(&x, "parent")?.into(),
                child: s(&x, "child")?.into(),
                economic: d(&x, "economic")?,
                voting: d_opt(&x, "voting")?.unwrap_or(d(&x, "economic")?),
                control: b(&x, "control"),
                method_override: so(&x, "method").map(String::from),
                valid_from: date(&x, "valid_from")?,
                valid_to: date(&x, "valid_to")?,
            });
        }
        self.add_ownership(edges)
    }
}

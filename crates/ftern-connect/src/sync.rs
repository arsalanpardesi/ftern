//! Shared connector sync engine: propose, map, exact tie-out, and incremental, idempotent
//! loading into the double-entry ledger.
//!
//! Amounts in the staging contract come in one of two bases:
//! - `activity`: the movement in the period;
//! - `balance`: the balance at period end, balance sheet cumulative and income statement
//!   fiscal year to date (what ERP trial balance reports return).
//!
//! Balances are turned into period activity with the trial-balance loader's rule: the
//! difference from the prior period's balance, where at a fiscal-year start the prior year's
//! income statement balances are first closed to the account tagged `retained_earnings`.

use crate::config::{ConnectorConfig, Grain};
use crate::snapshot::Snapshot;
use ftern::{AtomicWrite, Workspace};
use ftern_engine::fx::Rate;
use ftern_ops::ledger::{Entry, EntryType, Line, PeriodStatus};
use ftern_ops::{RunResult, SVal};
use ftern_store::{DuckValue, Store, now_us};
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Options for [`sync_snapshot`].
#[derive(Clone, Debug, Default)]
pub struct SyncOpts {
    /// Optional inclusive period filter `(from, to)` (e.g. `("2026-01", "2026-06")`).
    pub periods: Option<(String, String)>,
    /// When `true`, runs full mapping and tie-out without writing to the workspace.
    pub dry_run: bool,
}

/// Per `(entity, period)` sync outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeriodSyncReport {
    pub entity: String,
    pub period: String,
    /// `"new"`, `"unchanged"`, `"reloaded"`, `"restated"`, or `"dry_run"`.
    pub status: String,
    pub content_hash: String,
    pub entries_posted: usize,
    pub entries_reversed: usize,
    pub lines: usize,
}

/// Overall result of a sync run.
#[derive(Clone, Debug)]
pub struct SyncReport {
    pub connector: String,
    pub snapshot_uri: String,
    pub dry_run: bool,
    pub identity_ok: bool,
    pub periods: Vec<PeriodSyncReport>,
    /// FX rates added to the workspace (or, on a dry run, that would be added).
    pub rates_added: usize,
    /// The `ftern_run` record of the sync (none on a dry run).
    pub run_id: Option<String>,
}

impl SyncReport {
    pub fn to_json(&self) -> J {
        json!({
            "connector": self.connector,
            "snapshot_uri": self.snapshot_uri,
            "dry_run": self.dry_run,
            "identity_ok": self.identity_ok,
            "rates_added": self.rates_added,
            "run_id": self.run_id,
            "periods": self.periods.iter().map(|p| json!({
                "entity": p.entity,
                "period": p.period,
                "status": p.status,
                "content_hash": p.content_hash,
                "entries_posted": p.entries_posted,
                "entries_reversed": p.entries_reversed,
                "lines": p.lines,
            })).collect::<Vec<_>>(),
        })
    }
}

/// Proposed candidate mappings from `ftern connect propose` (read-only: never writes).
#[derive(Clone, Debug)]
pub struct Proposal {
    pub connector: String,
    pub snapshot_uri: String,
    pub unmapped_accounts: Vec<(String, String, String)>,
    pub unmapped_entities: Vec<String>,
    pub unmapped_segments: BTreeMap<String, Vec<String>>,
}

impl Proposal {
    pub fn to_json(&self) -> J {
        json!({
            "connector": self.connector,
            "snapshot_uri": self.snapshot_uri,
            "unmapped_accounts": self.unmapped_accounts.iter().map(|(src, name, kind)| json!({
                "source_account": src, "name": name, "kind": kind
            })).collect::<Vec<_>>(),
            "unmapped_entities": self.unmapped_entities,
            "unmapped_segments": self.unmapped_segments,
        })
    }
}

fn period_in_range(p: &str, range: &Option<(String, String)>) -> bool {
    match range {
        None => true,
        Some((from, to)) => p >= from.as_str() && p <= to.as_str(),
    }
}

fn account_map_for_book(ws: &Workspace, book: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for r in &ws.ledger.account_map {
        if r.book == book {
            out.insert(r.source.clone(), r.account.clone());
        }
    }
    out
}

fn resolve_account(book: &str, src: &str, amap: &BTreeMap<String, String>, ws: &Workspace, suspense: Option<&str>) -> Option<String> {
    if let Some(a) = amap.get(src) {
        return Some(a.clone());
    }
    if ws.ledger.accounts.contains_key(&(book.to_string(), src.to_string())) {
        return Some(src.to_string());
    }
    suspense.map(String::from)
}

fn resolve_entity(ws: &Workspace, cfg: &ConnectorConfig, src: &str) -> Option<String> {
    if let Some(e) = cfg.entities.get(src) {
        return Some(e.clone());
    }
    if ws.ledger.entities.contains_key(src) {
        return Some(src.to_string());
    }
    None
}

/// Default period range for a live extract: every period of `book` that has started by
/// `today` and is not `hard_closed`, plus the last hard-closed one (so a change in it is
/// detected and fails `FTERN_PERIOD_LOCK` unless restatement is allowed).
pub fn default_periods(ws: &Workspace, book: &str, today: Date) -> Result<(String, String)> {
    let cal = ws
        .ledger
        .calendar
        .as_ref()
        .ok_or_else(|| Error::new(Code::Domain, "a default sync range needs a workspace calendar").fix("Pass --periods FROM..TO."))?;
    let started: Vec<usize> = (0..cal.periods.len()).filter(|&i| cal.periods[i].start <= today).collect();
    let Some(&last) = started.last() else {
        return Err(Error::new(Code::Domain, "no calendar period has started yet").fix("Pass --periods FROM..TO."));
    };
    let hard = |i: usize| {
        ws.ledger
            .status
            .get(&(book.to_string(), cal.periods[i].key.clone()))
            .and_then(|v| v.last().map(|(_, s)| *s))
            == Some(PeriodStatus::HardClosed)
    };
    let first_open = started.iter().copied().find(|&i| !hard(i));
    let last_hard = started.iter().copied().rev().find(|&i| hard(i));
    let from = match (first_open, last_hard) {
        (Some(o), Some(h)) => o.min(h),
        (Some(o), None) => o,
        (None, Some(h)) => h,
        (None, None) => last,
    };
    let (f, t) = (cal.periods[from].key.clone(), cal.periods[last].key.clone());
    for k in [&f, &t] {
        let ok = k.len() == 7 && k.as_bytes()[4] == b'-' && k[..4].parse::<u32>().is_ok() && k[5..].parse::<u32>().is_ok();
        if !ok {
            return Err(Error::new(Code::Domain, format!("calendar period {k:?} is not a YYYY-MM month")).fix("Pass --periods FROM..TO."));
        }
    }
    Ok((f, t))
}

/// Today's date (UTC).
pub fn today() -> Result<Date> {
    let ts = ftern_types::format_timestamp_us(now_us());
    Date::parse(ts.get(..10).unwrap_or(""))
}

/// Inspect a snapshot against the workspace and propose candidate account/member mappings.
/// Never writes to the workspace.
pub fn propose(ws: &Workspace, cfg: &ConnectorConfig, snap: &Snapshot) -> Proposal {
    let amap = account_map_for_book(ws, &cfg.book);
    let mut unmapped_accounts = vec![];
    let mut seen_accts = BTreeSet::new();

    let names: BTreeMap<&str, (&str, &str)> = snap
        .accounts
        .iter()
        .map(|a| (a.source_account.as_str(), (a.name.as_str(), a.kind.as_str())))
        .collect();
    let used = snap
        .accounts
        .iter()
        .map(|a| &a.source_account)
        .chain(snap.trial_balance.iter().map(|r| &r.source_account))
        .chain(snap.journals.iter().map(|r| &r.source_account))
        .chain(snap.control_totals.iter().map(|r| &r.source_account));
    for src in used {
        if seen_accts.insert(src.clone()) && resolve_account(&cfg.book, src, &amap, ws, None).is_none() {
            let (name, kind) = names.get(src.as_str()).copied().unwrap_or(("", ""));
            unmapped_accounts.push((src.clone(), name.to_string(), kind.to_string()));
        }
    }

    let mut unmapped_entities = BTreeSet::new();
    let ents = snap
        .trial_balance
        .iter()
        .map(|r| &r.entity)
        .chain(snap.journals.iter().map(|r| &r.entity))
        .chain(snap.control_totals.iter().map(|r| &r.entity));
    for e in ents {
        if resolve_entity(ws, cfg, e).is_none() {
            unmapped_entities.insert(e.clone());
        }
    }

    let mut unmapped_segments: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let check_segs = |segs: &BTreeMap<String, String>, out: &mut BTreeMap<String, BTreeSet<String>>| {
        for (dim, rule) in &cfg.segments {
            if let Some(src_val) = segs.get(&rule.segment) {
                let mapped = rule.members.get(src_val).unwrap_or(src_val);
                let known = ws.engine.as_ref().and_then(|e| e.data.dim(dim)).is_some_and(|d| d.find(mapped).is_some());
                if !known {
                    out.entry(dim.clone()).or_default().insert(src_val.clone());
                }
            }
        }
    };
    for r in &snap.trial_balance {
        check_segs(&r.segments, &mut unmapped_segments);
    }
    for r in &snap.journals {
        check_segs(&r.segments, &mut unmapped_segments);
    }

    Proposal {
        connector: cfg.name.clone(),
        snapshot_uri: snap.manifest.uri(),
        unmapped_accounts,
        unmapped_entities: unmapped_entities.into_iter().collect(),
        unmapped_segments: unmapped_segments.into_iter().map(|(k, v)| (k, v.into_iter().collect())).collect(),
    }
}

// ---------------------------------------------------------------------------------------------
// Sync state (`ftern.setting`, append-only; the latest row per key wins).
// ---------------------------------------------------------------------------------------------

/// Stored sync state for one `(connector, entity, period)`.
#[derive(Clone, Debug)]
struct StoredState {
    hash: String,
    entry_ids: Vec<String>,
}

const STATE_PREFIX: &str = "connect_state.";

/// Collision-free key: entity and period are hashed (they may contain any character); both
/// are also stored in the value.
fn state_key(connector: &str, entity: &str, period: &str) -> String {
    let mut h = Sha256::new();
    h.update(entity.as_bytes());
    h.update([0u8]);
    h.update(period.as_bytes());
    format!("{STATE_PREFIX}{connector}.{}", &hex::encode(h.finalize())[..32])
}

/// Key format written by earlier versions; read for compatibility only.
fn legacy_state_key(connector: &str, entity: &str, period: &str) -> String {
    format!("{STATE_PREFIX}{connector}.{entity}.{period}")
}

fn text(s: &str) -> DuckValue {
    DuckValue::Text(s.to_string())
}

fn latest_setting(ws: &Workspace, key: &str) -> Result<Option<String>> {
    let rows = ws.store.rows("SELECT value FROM ftern.setting WHERE key = ? ORDER BY seq", &[text(key)])?;
    Ok(rows.last().and_then(|r| r[0].as_str().map(String::from)))
}

fn parse_state(v: &str) -> Option<StoredState> {
    let v: J = serde_json::from_str(v).ok()?;
    let hash = v.get("hash").and_then(J::as_str).filter(|s| !s.is_empty())?.to_string();
    let entry_ids = v
        .get("entry_ids")
        .and_then(J::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Some(StoredState { hash, entry_ids })
}

fn load_state(ws: &Workspace, connector: &str, entity: &str, period: &str) -> Result<Option<StoredState>> {
    if let Some(v) = latest_setting(ws, &state_key(connector, entity, period))? {
        return Ok(parse_state(&v));
    }
    if let Some(v) = latest_setting(ws, &legacy_state_key(connector, entity, period))? {
        return Ok(parse_state(&v));
    }
    Ok(None)
}

/// Every recorded state as `(connector, entity, period, value, recorded_at)`, latest per key.
/// `(connector, entity, period, value, recorded_at)` of one recorded sync state.
type StateRow = (String, String, String, J, String);

fn all_states(ws: &Workspace) -> Result<Vec<StateRow>> {
    let rows = ws.store.rows(
        "SELECT key, value, CAST(recorded_at AS VARCHAR) FROM ftern.setting WHERE starts_with(key, 'connect_state.') ORDER BY seq",
        &[],
    )?;
    let mut latest: BTreeMap<String, (String, String)> = BTreeMap::new();
    for r in rows {
        let k = r[0].as_str().unwrap_or("").to_string();
        let v = r[1].as_str().unwrap_or("").to_string();
        let at = r[2].as_str().unwrap_or("").to_string();
        latest.insert(k, (v, at));
    }
    let mut out = vec![];
    for (k, (v, at)) in latest {
        let parsed: J = serde_json::from_str(&v).unwrap_or(J::Null);
        let rest = k.strip_prefix(STATE_PREFIX).unwrap_or("");
        let (conn, tail) = rest.split_once('.').unwrap_or((rest, ""));
        let (entity, period) = match (parsed.get("entity").and_then(J::as_str), parsed.get("period").and_then(J::as_str)) {
            (Some(e), Some(p)) => (e.to_string(), p.to_string()),
            // Legacy key: `<entity>.<period>`.
            _ => match tail.split_once('.') {
                Some((e, p)) => (e.to_string(), p.to_string()),
                None => continue,
            },
        };
        out.push((conn.to_string(), entity, period, parsed, at));
    }
    Ok(out)
}

/// Return recorded sync statuses from `ftern.setting` for `ftern connect status`.
pub fn status(ws: &Workspace, connector_filter: Option<&str>) -> Result<J> {
    let mut items = vec![];
    for (conn, entity, period, parsed, at) in all_states(ws)? {
        if connector_filter.is_some_and(|f| f != conn) {
            continue;
        }
        items.push(json!({
            "connector": conn,
            "entity": entity,
            "period": period,
            "hash": parsed.get("hash"),
            "entry_ids": parsed.get("entry_ids"),
            "recorded_at": at,
        }));
    }
    Ok(json!({ "states": items }))
}

// ---------------------------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------------------------

type Dims = BTreeMap<String, String>;
/// Signed (debit positive) amounts by `(account, dims)`.
type Signed = BTreeMap<(String, Dims), Dec>;

/// One entry to post for an `(entity, period)`.
#[derive(Clone, Debug)]
struct Planned {
    ty: EntryType,
    date: Date,
    ccy: String,
    desc: String,
    lines: Vec<Line>,
}

fn add_to(m: &mut Signed, key: (String, Dims), amt: Dec) -> Result<()> {
    let e = m.entry(key).or_insert(Dec::ZERO);
    *e = e.add(&amt)?;
    Ok(())
}

fn signed_line(account: &str, dims: &Dims, amt: Dec, memo: Option<String>) -> Line {
    let mut l = Line::signed(account, amt);
    l.dims = dims.clone();
    l.memo = memo;
    l
}

fn line_signed(l: &Line) -> Result<Dec> {
    l.debit.sub(&l.credit)
}

/// Net signed amount per account over all dims.
fn by_account(m: &Signed) -> Result<BTreeMap<String, Dec>> {
    let mut out: BTreeMap<String, Dec> = BTreeMap::new();
    for ((a, _), v) in m {
        let e = out.entry(a.clone()).or_insert(Dec::ZERO);
        *e = e.add(v)?;
    }
    Ok(out)
}

/// Close the income statement balances of `base` to retained earnings (in place), returning
/// the closing lines. Used at a fiscal-year boundary.
fn close_income_statement(ws: &Workspace, book: &str, base: &mut Signed) -> Result<Vec<Line>> {
    let mut lines = vec![];
    let mut closed = Dec::ZERO;
    let keys: Vec<(String, Dims)> = base.keys().cloned().collect();
    for k in keys {
        let b = base[&k];
        if b.is_zero() || !ws.ledger.account(book, &k.0)?.ty.is_is() {
            continue;
        }
        lines.push(signed_line(&k.0, &k.1, b.neg(), None));
        closed = closed.add(&b)?;
        base.insert(k, Dec::ZERO);
    }
    if lines.is_empty() {
        return Ok(lines);
    }
    let re = ws
        .ledger
        .need_tag(book, "retained_earnings", "connector sync of a balance trial balance across a fiscal year")?[0]
        .key
        .clone();
    lines.push(signed_line(&re, &Dims::new(), closed, None));
    add_to(base, (re, Dims::new()), closed)?;
    Ok(lines)
}

/// Whether period index `pi` starts a new fiscal year relative to the period before it.
fn starts_fiscal_year(ws: &Workspace, pi: usize) -> bool {
    let Some(cal) = ws.ledger.calendar.as_ref() else {
        return false;
    };
    pi > 0 && cal.periods[pi].fiscal_year != cal.periods[pi - 1].fiscal_year
}

/// Ledger balances (transaction currency) of `book`/`entity` in `ccy` through the period
/// before `pi`, by `(account, dims)`. Plan-version entries are excluded.
fn ledger_balance_before(ws: &Workspace, book: &str, entity: &str, ccy: &str, pi: usize) -> Result<Signed> {
    let mut out = Signed::new();
    for e in &ws.ledger.entries {
        if e.book != book || e.entity != entity || e.txn_ccy != ccy || e.version.is_some() {
            continue;
        }
        if ws.ledger.period_idx(&e.period)? >= pi {
            continue;
        }
        for l in &e.lines {
            add_to(&mut out, (l.account.clone(), l.dims.clone()), line_signed(l)?)?;
        }
    }
    Ok(out)
}

/// Check that the snapshot was extracted by the connector, company and grain `cfg` names.
fn check_snapshot_matches(cfg: &ConnectorConfig, snap: &Snapshot) -> Result<()> {
    let m = &snap.manifest;
    let mut bad = vec![];
    if m.connector != cfg.connector.as_str() {
        bad.push(format!("connector: snapshot {:?}, config {:?}", m.connector, cfg.connector.as_str()));
    }
    if m.account != cfg.account {
        bad.push(format!("account: snapshot {:?}, config {:?}", m.account, cfg.account));
    }
    if m.grain != cfg.grain.as_str() {
        bad.push(format!("grain: snapshot {:?}, config {:?}", m.grain, cfg.grain.as_str()));
    }
    if bad.is_empty() {
        return Ok(());
    }
    Err(
        Error::new(Code::Guard, format!("snapshot {} does not belong to connector {:?}", m.snapshot_id, cfg.name))
            .cells(bad)
            .fix("Sync the snapshot with the connector config that extracted it."),
    )
}

fn identity_error(cfg: &ConnectorConfig, what: &str, breaks: Vec<String>) -> Error {
    Error::new(Code::Identity, format!("connector {:?} {what} failed; nothing was committed", cfg.name))
        .cells(breaks)
        .fix("Inspect the snapshot extract, its control totals and the account map.")
}

/// Map, tie out, and incrementally load an immutable `Snapshot` into `ws`.
///
/// Guarantees:
/// - **All or nothing:** every mapping check (`FTERN_MAP`, `FTERN_DOMAIN`), every tie-out
///   (`FTERN_IDENTITY`) and every period-lock check (`FTERN_PERIOD_LOCK`) runs before
///   anything is written, and all entries, sync state and the `connect_sync` audit event are
///   committed in one transaction.
/// - **Idempotent:** unchanged `(entity, period)` slices write nothing (`status: "unchanged"`).
/// - **Append-only reloads:** changed slices reverse the prior sync entries and post new ones.
/// - **Period locks:** writing into a `hard_closed` period posts a `restatement`, which the
///   policy pack must allow; otherwise the sync fails `FTERN_PERIOD_LOCK`.
pub fn sync_snapshot(ws: &mut Workspace, cfg: &ConnectorConfig, snap: &Snapshot, opts: &SyncOpts) -> Result<SyncReport> {
    if !opts.dry_run && ws.as_recorded.is_some() {
        return Err(Error::new(Code::Guard, "cannot sync into a read-only as_recorded workspace view"));
    }
    check_snapshot_matches(cfg, snap)?;
    if !ws.ledger.books.contains_key(&cfg.book) {
        return Err(Error::new(Code::Domain, format!("unknown book {:?} in connector {:?}", cfg.book, cfg.name)));
    }
    if ws.ledger.calendar.is_none() {
        return Err(Error::new(Code::Domain, "connector sync needs a workspace calendar").fix("Load a model with a calendar first."));
    }

    let book = cfg.book.clone();
    let amap = account_map_for_book(ws, &book);
    let suspense = cfg.suspense.as_deref();
    let mut unmapped_accts: BTreeMap<String, Dec> = BTreeMap::new();
    let mut unmapped_domain: Vec<String> = vec![];
    let mut note_unmapped_acct = |src: &str, net: Dec| -> Result<()> {
        let e = unmapped_accts.entry(src.to_string()).or_insert(Dec::ZERO);
        *e = e.add(&net)?;
        Ok(())
    };

    let map_segments = |segs: &BTreeMap<String, String>, unmapped: &mut Vec<String>| -> Dims {
        let mut dims = Dims::new();
        for (dim, rule) in &cfg.segments {
            if let Some(src_val) = segs.get(&rule.segment) {
                let mapped = rule.members.get(src_val).unwrap_or(src_val);
                let valid = ws.engine.as_ref().and_then(|e| e.data.dim(dim)).is_none_or(|d| d.find(mapped).is_some());
                if valid {
                    dims.insert(dim.clone(), mapped.clone());
                } else {
                    unmapped.push(format!("{dim}={src_val}"));
                }
            }
        }
        dims
    };
    let period_idx = |p: &str, unmapped: &mut Vec<String>| -> Option<usize> {
        match ws.ledger.period_idx(p) {
            Ok(i) => Some(i),
            Err(_) => {
                unmapped.push(format!("Period={p}"));
                None
            }
        }
    };

    // ---- 1. Controls by source key: signed net, currency and basis ----------------------
    // (src_entity, period, src_account) -> signed
    let mut ctrl_src: BTreeMap<(String, String, String), Dec> = BTreeMap::new();
    let mut ctrl_basis: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut ctrl_ccy: BTreeMap<(String, String), String> = BTreeMap::new();
    for c in &snap.control_totals {
        let k = (c.entity.clone(), c.period_key.clone());
        if let Some(b) = ctrl_basis.get(&k)
            && *b != c.basis
        {
            return Err(Error::new(Code::Domain, format!("control totals for {}/{} mix bases", c.entity, c.period_key)));
        }
        if c.basis != "activity" && c.basis != "balance" {
            return Err(Error::new(Code::Parse, format!("control total basis {:?} is not activity or balance", c.basis)));
        }
        ctrl_basis.insert(k.clone(), c.basis.clone());
        ctrl_ccy.entry(k).or_insert_with(|| c.currency.clone());
        let e = ctrl_src
            .entry((c.entity.clone(), c.period_key.clone(), c.source_account.clone()))
            .or_insert(Dec::ZERO);
        *e = e.add(&c.debit.sub(&c.credit)?)?;
    }
    let control_periods: BTreeSet<String> = if snap.manifest.control_periods.is_empty() {
        snap.control_totals.iter().map(|c| c.period_key.clone()).collect()
    } else {
        snap.manifest.control_periods.iter().cloned().collect()
    };

    // ---- 2. Map the extract -----------------------------------------------------------------
    // Extract signed totals by source key (for the snapshot tie).
    let mut extract_src: BTreeMap<(String, String, String), Dec> = BTreeMap::new();
    // (entity, period) -> planned entries
    let mut planned: BTreeMap<(String, String), Vec<Planned>> = BTreeMap::new();
    // TB grain: (entity, period) -> basis, and (entity, period, ccy) -> signed balance/activity
    let mut tb_basis: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut tb_amounts: BTreeMap<(String, String, String), Signed> = BTreeMap::new();
    let mut tb_memos: BTreeMap<(String, String, String, String, Dims), String> = BTreeMap::new();
    // Source entities feeding each mapped (entity, period).
    let mut src_entities: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut pidx: BTreeMap<String, usize> = BTreeMap::new();

    match cfg.grain {
        Grain::TrialBalance => {
            for r in &snap.trial_balance {
                if !period_in_range(&r.period_key, &opts.periods) {
                    continue;
                }
                if r.basis != "activity" && r.basis != "balance" {
                    return Err(Error::new(Code::Parse, format!("trial balance basis {:?} is not activity or balance", r.basis)));
                }
                let Some(ent) = resolve_entity(ws, cfg, &r.entity) else {
                    unmapped_domain.push(format!("Entity={}", r.entity));
                    continue;
                };
                let Some(pi) = period_idx(&r.period_key, &mut unmapped_domain) else {
                    continue;
                };
                pidx.insert(r.period_key.clone(), pi);
                let net = r.debit.sub(&r.credit)?;
                let Some(acct) = resolve_account(&book, &r.source_account, &amap, ws, suspense) else {
                    note_unmapped_acct(&r.source_account, net)?;
                    continue;
                };
                let dims = map_segments(&r.segments, &mut unmapped_domain);
                let ep = (ent.clone(), r.period_key.clone());
                match tb_basis.get(&ep) {
                    Some(b) if *b != r.basis => {
                        return Err(Error::new(Code::Domain, format!("trial balance for {}/{} mixes bases", ent, r.period_key)));
                    }
                    _ => {
                        tb_basis.insert(ep.clone(), r.basis.clone());
                    }
                }
                src_entities.entry(ep).or_default().insert(r.entity.clone());
                let e = extract_src
                    .entry((r.entity.clone(), r.period_key.clone(), r.source_account.clone()))
                    .or_insert(Dec::ZERO);
                *e = e.add(&net)?;
                let ccy = if r.currency.is_empty() { cfg.currency.clone() } else { r.currency.clone() };
                if let Some(m) = &r.source_locator {
                    tb_memos
                        .entry((ent.clone(), r.period_key.clone(), ccy.clone(), acct.clone(), dims.clone()))
                        .or_insert_with(|| m.clone());
                }
                add_to(tb_amounts.entry((ent, r.period_key.clone(), ccy)).or_default(), (acct, dims), net)?;
            }
        }
        Grain::Journals => {
            // (entity, period, source_entry_id, ccy) -> (date, lines)
            type Groups = BTreeMap<(String, String, String, String), (Date, Vec<Line>)>;
            let mut groups = Groups::new();
            for r in &snap.journals {
                if !period_in_range(&r.period_key, &opts.periods) {
                    continue;
                }
                let Some(ent) = resolve_entity(ws, cfg, &r.entity) else {
                    unmapped_domain.push(format!("Entity={}", r.entity));
                    continue;
                };
                let Some(pi) = period_idx(&r.period_key, &mut unmapped_domain) else {
                    continue;
                };
                pidx.insert(r.period_key.clone(), pi);
                let net = r.debit.sub(&r.credit)?;
                let Some(acct) = resolve_account(&book, &r.source_account, &amap, ws, suspense) else {
                    note_unmapped_acct(&r.source_account, net)?;
                    continue;
                };
                let dims = map_segments(&r.segments, &mut unmapped_domain);
                src_entities.entry((ent.clone(), r.period_key.clone())).or_default().insert(r.entity.clone());
                let e = extract_src
                    .entry((r.entity.clone(), r.period_key.clone(), r.source_account.clone()))
                    .or_insert(Dec::ZERO);
                *e = e.add(&net)?;
                let p = &ws.ledger.calendar.as_ref().expect("checked above").periods[pi];
                let dt = Date::parse(&r.entry_date).unwrap_or_else(|_| p.end.add_days(-1));
                if dt < p.start || dt >= p.end {
                    unmapped_domain.push(format!("EntryDate={} outside period {}", r.entry_date, r.period_key));
                    continue;
                }
                let ccy = if r.txn_ccy.is_empty() { cfg.currency.clone() } else { r.txn_ccy.clone() };
                let g = groups
                    .entry((ent, r.period_key.clone(), r.source_entry_id.clone(), ccy))
                    .or_insert((dt, vec![]));
                g.1.push(Line {
                    account: acct,
                    debit: r.debit,
                    credit: r.credit,
                    fdebit: None,
                    fcredit: None,
                    rate_id: None,
                    counterparty: None,
                    dims,
                    memo: r.memo.clone().or_else(|| r.source_locator.clone()),
                });
            }
            for ((ent, period, src_id, ccy), (date, lines)) in groups {
                planned.entry((ent, period)).or_default().push(Planned {
                    ty: EntryType::Origin,
                    date,
                    ccy,
                    desc: format!("connect {} entry {}", cfg.name, src_id),
                    lines,
                });
            }
        }
    }

    // A period with complete controls but no trial balance rows has every balance at zero
    // (extracts omit zero rows). Process it, so the ledger is brought to zero instead of
    // keeping the prior period's balances.
    if cfg.grain == Grain::TrialBalance {
        let snapshot_basis = snap
            .trial_balance
            .first()
            .map(|r| r.basis.clone())
            .or_else(|| snap.control_totals.first().map(|c| c.basis.clone()));
        if let Some(basis) = snapshot_basis {
            let mut src_ents: BTreeSet<String> = snap
                .trial_balance
                .iter()
                .map(|r| r.entity.clone())
                .chain(snap.control_totals.iter().map(|c| c.entity.clone()))
                .collect();
            src_ents.insert(snap.manifest.account.clone());
            for p in &control_periods {
                if !period_in_range(p, &opts.periods) {
                    continue;
                }
                // Controls before the calendar (e.g. the prior period of a journal extract).
                let Ok(pi) = ws.ledger.period_idx(p) else {
                    continue;
                };
                for se in &src_ents {
                    let Some(ent) = resolve_entity(ws, cfg, se) else {
                        continue;
                    };
                    let ep = (ent.clone(), p.clone());
                    if tb_basis.contains_key(&ep) {
                        continue;
                    }
                    tb_basis.insert(ep.clone(), basis.clone());
                    pidx.insert(p.clone(), pi);
                    src_entities.entry(ep).or_default().insert(se.clone());
                    tb_amounts.entry((ent, p.clone(), cfg.currency.clone())).or_default();
                }
            }
        }
    }

    // Control accounts and entities must map too (their amounts take part in the tie-out).
    let mut ctrl_mapped_src: BTreeMap<(String, String, String), Dec> = BTreeMap::new(); // (ent, period, acct)
    for ((se, p, sa), v) in &ctrl_src {
        if !period_in_range(p, &opts.periods) && cfg.grain == Grain::TrialBalance {
            continue;
        }
        let Some(ent) = resolve_entity(ws, cfg, se) else {
            unmapped_domain.push(format!("Entity={se}"));
            continue;
        };
        let Some(acct) = resolve_account(&book, sa, &amap, ws, suspense) else {
            note_unmapped_acct(sa, Dec::ZERO)?;
            continue;
        };
        let e = ctrl_mapped_src.entry((ent, p.clone(), acct)).or_insert(Dec::ZERO);
        *e = e.add(v)?;
    }

    if !unmapped_domain.is_empty() {
        unmapped_domain.sort();
        unmapped_domain.dedup();
        return Err(Error::new(
            Code::Domain,
            format!("unmapped entity, period or segment member(s) in connector {:?}", cfg.name),
        )
        .cells(unmapped_domain)
        .fix("Add the missing mapping in connectors/<name>.toml or add the member to the model."));
    }
    if !unmapped_accts.is_empty() {
        let cells: Vec<String> = unmapped_accts.iter().map(|(a, amt)| format!("{a} (net {amt})")).collect();
        return Err(Error::new(
            Code::Map,
            format!("{} unmapped source account(s) in connector {:?}", unmapped_accts.len(), cfg.name),
        )
        .cells(cells)
        .fix("Run `ftern connect propose` and add rows to account_map, or set accounts.suspense."));
    }

    // ---- 3. Snapshot and segment tie (source terms, same basis) --------------------------
    // Every extract row, summed over its segments, equals the ERP control for the account.
    let src_tie_applies = |se: &str, p: &str| -> bool {
        let ctrl_b = ctrl_basis.get(&(se.to_string(), p.to_string())).map(String::as_str);
        match cfg.grain {
            Grain::TrialBalance => true,
            // Journals are activity: tie directly only to activity controls.
            Grain::Journals => ctrl_b != Some("balance"),
        }
    };
    let mut breaks = vec![];
    let mut keys: BTreeSet<(String, String, String)> = extract_src.keys().cloned().collect();
    for k in ctrl_src.keys() {
        if period_in_range(&k.1, &opts.periods) {
            keys.insert(k.clone());
        }
    }
    for k in &keys {
        if !src_tie_applies(&k.0, &k.1) {
            continue;
        }
        if cfg.grain == Grain::TrialBalance {
            let ext_basis = snap
                .trial_balance
                .iter()
                .find(|r| r.entity == k.0 && r.period_key == k.1)
                .map(|r| r.basis.as_str());
            let c_basis = ctrl_basis.get(&(k.0.clone(), k.1.clone())).map(String::as_str);
            if let (Some(eb), Some(cb)) = (ext_basis, c_basis)
                && eb != cb
            {
                return Err(Error::new(
                    Code::Domain,
                    format!("trial balance basis {eb:?} and control basis {cb:?} differ for {}/{}", k.0, k.1),
                ));
            }
        }
        let c = ctrl_src.get(k).copied().unwrap_or(Dec::ZERO);
        let x = extract_src.get(k).copied().unwrap_or(Dec::ZERO);
        if c != x {
            breaks.push(format!("entity={} period={} account={} erp={c} ftern={x} diff={}", k.0, k.1, k.2, x.sub(&c)?));
        }
    }
    if !breaks.is_empty() {
        return Err(identity_error(cfg, "snapshot tie-out against ERP control totals", breaks));
    }

    // ---- 4. Turn TB amounts into entries, in period order per entity ---------------------
    // Also computes, per (entity, period), the expected post-load balances for the load tie.
    let state_cache: BTreeMap<(String, String), Option<StoredState>> = {
        let mut m = BTreeMap::new();
        let eps: BTreeSet<(String, String)> = tb_amounts
            .keys()
            .map(|(e, p, _)| (e.clone(), p.clone()))
            .chain(planned.keys().cloned())
            .collect();
        for (e, p) in eps {
            let st = load_state(ws, &cfg.name, &e, &p)?;
            m.insert((e, p), st);
        }
        m
    };

    // Balance-basis loads depend on earlier periods: (entity, ccy) -> (new - old) signed
    // adjustments from earlier periods written in this sync.
    let mut adjust: BTreeMap<(String, String), Signed> = BTreeMap::new();
    // Expected balances (balance basis) or activity (activity basis) by mapped account, for
    // the load tie: (entity, period) -> acct -> signed.
    let mut load_expect: BTreeMap<(String, String), BTreeMap<String, Dec>> = BTreeMap::new();

    if cfg.grain == Grain::TrialBalance {
        // (entity, period index, period) -> currencies
        let mut order: BTreeMap<(String, usize, String), BTreeSet<String>> = BTreeMap::new();
        for (e, p, c) in tb_amounts.keys() {
            order.entry((e.clone(), pidx[p], p.clone())).or_default().insert(c.clone());
        }
        for ((ent, pi, period), ccys) in order {
            let basis = tb_basis[&(ent.clone(), period.clone())].clone();
            let p = ws.ledger.calendar.as_ref().expect("checked above").periods[pi].clone();
            let desc = format!("connect sync {} ({})", cfg.name, snap.manifest.snapshot_id);
            let mut entries = vec![];
            for ccy in &ccys {
                let cur = &tb_amounts[&(ent.clone(), period.clone(), ccy.clone())];
                let memo = |acct: &str, dims: &Dims| {
                    tb_memos
                        .get(&(ent.clone(), period.clone(), ccy.clone(), acct.to_string(), dims.clone()))
                        .cloned()
                };
                let activity: Signed = if basis == "balance" {
                    let mut base = ledger_balance_before(ws, &book, &ent, ccy, pi)?;
                    if let Some(adj) = adjust.get(&(ent.clone(), ccy.clone())) {
                        for (k, v) in adj {
                            add_to(&mut base, k.clone(), *v)?;
                        }
                    }
                    if starts_fiscal_year(ws, pi) {
                        let close = close_income_statement(ws, &book, &mut base)?;
                        if !close.is_empty() {
                            entries.push(Planned {
                                ty: EntryType::Close,
                                date: p.start,
                                ccy: ccy.clone(),
                                desc: format!("connect sync {}: close FY{} income statement to retained earnings", cfg.name, p.fiscal_year - 1),
                                lines: close,
                            });
                        }
                    }
                    let keys: BTreeSet<&(String, Dims)> = cur.keys().chain(base.keys()).collect();
                    let mut act = Signed::new();
                    for k in keys {
                        let v = cur.get(k).copied().unwrap_or(Dec::ZERO).sub(&base.get(k).copied().unwrap_or(Dec::ZERO))?;
                        act.insert(k.clone(), v);
                    }
                    act
                } else {
                    cur.clone()
                };
                let lines: Vec<Line> = activity
                    .iter()
                    .filter(|(_, v)| !v.is_zero())
                    .map(|((a, d), v)| signed_line(a, d, *v, memo(a, d)))
                    .collect();
                if !lines.is_empty() {
                    entries.push(Planned {
                        ty: EntryType::TbLoad,
                        date: p.end.add_days(-1),
                        ccy: ccy.clone(),
                        desc: desc.clone(),
                        lines,
                    });
                }
                // Load tie expectation: the TB balance (balance basis) or activity.
                let exp = load_expect.entry((ent.clone(), period.clone())).or_default();
                for (a, v) in by_account(cur)? {
                    let e = exp.entry(a).or_insert(Dec::ZERO);
                    *e = e.add(&v)?;
                }
            }

            // If this period will be written, later periods see its new lines instead of the
            // lines of the sync it replaces.
            let h = hash_planned(&entries);
            let prev = state_cache.get(&(ent.clone(), period.clone())).cloned().flatten();
            if prev.as_ref().is_none_or(|s| s.hash != h) {
                for pe in &entries {
                    let adj = adjust.entry((ent.clone(), pe.ccy.clone())).or_default();
                    for l in &pe.lines {
                        add_to(adj, (l.account.clone(), l.dims.clone()), line_signed(l)?)?;
                    }
                }
                if let Some(st) = &prev {
                    for id in &st.entry_ids {
                        if let Some(orig) = ws.ledger.entries.iter().find(|e| &e.id == id) {
                            let adj = adjust.entry((ent.clone(), orig.txn_ccy.clone())).or_default();
                            for l in &orig.lines {
                                add_to(adj, (l.account.clone(), l.dims.clone()), line_signed(l)?.neg())?;
                            }
                        }
                    }
                }
            }
            planned.insert((ent, period), entries);
        }
    }

    // ---- 5. Load tie (mapped terms) -------------------------------------------------------
    // Every planned entry balances, and the load equals the mapped ERP controls exactly.
    for ((ent, period), entries) in &planned {
        for pe in entries {
            let s = pe.lines.iter().try_fold(Dec::ZERO, |acc, l| acc.add(&line_signed(l)?))?;
            if !s.is_zero() {
                return Err(Error::new(
                    Code::Unbalanced,
                    format!("connector entry {:?} for {ent}/{period} does not balance (net {s})", pe.desc),
                ));
            }
        }
    }
    let mut breaks = vec![];
    match cfg.grain {
        Grain::TrialBalance => {
            for ((ent, period), exp) in &load_expect {
                let mut keys: BTreeSet<&String> = exp.keys().collect();
                let ctrl: BTreeMap<String, Dec> = ctrl_mapped_src
                    .iter()
                    .filter(|((e, p, _), _)| e == ent && p == period)
                    .map(|((_, _, a), v)| (a.clone(), *v))
                    .collect();
                keys.extend(ctrl.keys());
                for a in keys {
                    let x = exp.get(a).copied().unwrap_or(Dec::ZERO);
                    let c = ctrl.get(a).copied().unwrap_or(Dec::ZERO);
                    if x != c {
                        breaks.push(format!("entity={ent} period={period} account={a} erp={c} ftern={x} diff={}", x.sub(&c)?));
                    }
                }
            }
        }
        Grain::Journals => {
            let mut eps: BTreeSet<(String, String)> = planned.keys().cloned().collect();
            for (se, p) in ctrl_basis.keys() {
                if period_in_range(p, &opts.periods)
                    && control_periods.contains(p)
                    && let Some(ent) = resolve_entity(ws, cfg, se)
                    && let Ok(pi) = ws.ledger.period_idx(p)
                {
                    pidx.insert(p.clone(), pi);
                    src_entities.entry((ent.clone(), p.clone())).or_default().insert(se.clone());
                    eps.insert((ent, p.clone()));
                }
            }
            let empty = vec![];
            for (ent, period) in &eps {
                let entries = planned.get(&(ent.clone(), period.clone())).unwrap_or(&empty);
                let mut loaded: BTreeMap<String, Dec> = BTreeMap::new();
                for pe in entries {
                    for l in &pe.lines {
                        let e = loaded.entry(l.account.clone()).or_insert(Dec::ZERO);
                        *e = e.add(&line_signed(l)?)?;
                    }
                }
                let ses = src_entities.get(&(ent.clone(), period.clone())).cloned().unwrap_or_default();
                let expected = journal_control_activity(ws, cfg, &book, ent, period, pidx[period], &ses, &ctrl_basis, &ctrl_mapped_src, &control_periods)?;
                let Some(expected) = expected else {
                    return Err(identity_error(
                        cfg,
                        "journal tie-out",
                        vec![format!("entity={ent} period={period}: no control totals")],
                    ));
                };
                let keys: BTreeSet<&String> = loaded.keys().chain(expected.keys()).collect();
                for a in keys {
                    let x = loaded.get(a).copied().unwrap_or(Dec::ZERO);
                    let c = expected.get(a).copied().unwrap_or(Dec::ZERO);
                    if x != c {
                        breaks.push(format!("entity={ent} period={period} account={a} erp={c} ftern={x} diff={}", x.sub(&c)?));
                    }
                }
            }
        }
    }
    if !breaks.is_empty() {
        return Err(identity_error(cfg, "load tie-out", breaks));
    }

    // ---- 6. FX rates: append-only; a rate already loaded is skipped, a conflicting one refused.
    let uri = snap.manifest.uri();
    let mut new_rates: Vec<Rate> = vec![];
    let mut fx_conflicts = vec![];
    for r in &snap.fx_rates {
        let vf = Date::parse(&r.valid_from)?;
        let vt = Date::parse(&r.valid_to)?;
        if !period_in_range(&vf.to_string()[..7], &opts.periods) {
            continue;
        }
        let existing = ws
            .rates
            .rates
            .iter()
            .find(|o| o.base == r.base && o.quote == r.quote && o.rate_type == r.rate_type && o.valid_from < vt && vf < o.valid_to);
        match existing {
            Some(o) if o.valid_from == vf && o.valid_to == vt && o.price == r.price => {}
            Some(o) => fx_conflicts.push(format!(
                "{}/{} {} from {}: ERP {} vs workspace {} ({})",
                r.base, r.quote, r.rate_type, r.valid_from, r.price, o.price, o.id
            )),
            None => new_rates.push(Rate {
                id: format!("{}:{}{}:{}:{}", cfg.name, r.base, r.quote, r.rate_type, r.valid_from),
                base: r.base.clone(),
                quote: r.quote.clone(),
                rate_type: r.rate_type.clone(),
                valid_from: vf,
                valid_to: vt,
                price: r.price,
                source: uri.clone(),
            }),
        }
    }
    if !fx_conflicts.is_empty() {
        return Err(Error::new(
            Code::Overlap,
            format!(
                "connector {:?}: ERP FX rates differ from rates already in the workspace; nothing was committed",
                cfg.name
            ),
        )
        .cells(fx_conflicts)
        .fix("Rates are append-only. Investigate the ERP change; load a correcting rate type or period explicitly."));
    }

    // ---- 7. Decide what to write; check locks and dependent periods before writing --------
    let processed: BTreeSet<(String, String)> = planned.keys().cloned().collect();
    let later_states = all_states(ws)?;
    let mut to_post: Vec<Entry> = vec![];
    let mut writes: Vec<Write> = vec![];
    let mut reports = vec![];
    let mut ordered: Vec<((String, String), Vec<Planned>)> = planned.into_iter().collect();
    ordered.sort_by_key(|((e, p), _)| (e.clone(), pidx[p]));
    for ((ent, period), entries) in ordered {
        let h = hash_planned(&entries);
        let prev = match state_cache.get(&(ent.clone(), period.clone())) {
            Some(s) => s.clone(),
            None => load_state(ws, &cfg.name, &ent, &period)?,
        };
        let basis = tb_basis.get(&(ent.clone(), period.clone())).cloned().unwrap_or_else(|| "activity".into());
        let line_count: usize = entries.iter().map(|e| e.lines.len()).sum();
        if prev.as_ref().is_some_and(|s| s.hash == h) {
            reports.push(PeriodSyncReport {
                entity: ent,
                period,
                status: "unchanged".into(),
                content_hash: h,
                entries_posted: 0,
                entries_reversed: 0,
                lines: 0,
            });
            continue;
        }
        let pstatus = ws
            .ledger
            .status
            .get(&(book.clone(), period.clone()))
            .and_then(|v| v.last().map(|(_, s)| *s))
            .unwrap_or(PeriodStatus::Open);
        if pstatus == PeriodStatus::HardClosed && !ws.ledger.allow_restatement {
            return Err(Error::new(
                Code::PeriodLock,
                format!("period {period} in book {book:?} is hard_closed and connector {:?} would change it", cfg.name),
            )
            .fix("Enable allow_restatement in the policy pack to post a restatement, or exclude closed periods."));
        }
        // A change here alters the activity of any later balance-basis period synced before.
        let pi = pidx[&period];
        let mut stale = vec![];
        for (conn, e, p, v, _) in &later_states {
            if conn != &cfg.name || e != &ent || v.get("basis").and_then(J::as_str) != Some("balance") {
                continue;
            }
            if let Ok(qi) = ws.ledger.period_idx(p)
                && qi > pi
                && !processed.contains(&(ent.clone(), p.clone()))
            {
                stale.push(p.clone());
            }
        }
        if !stale.is_empty() {
            return Err(Error::new(
                Code::Domain,
                format!("changing {ent}/{period} would invalidate later synced balance periods; nothing was committed"),
            )
            .cells(stale)
            .fix("Re-run the sync with --periods covering every later synced period, from a snapshot that includes them."));
        }

        if opts.dry_run {
            reports.push(PeriodSyncReport {
                entity: ent,
                period,
                status: "dry_run".into(),
                content_hash: h,
                entries_posted: entries.len(),
                entries_reversed: prev.as_ref().map(|p| p.entry_ids.len()).unwrap_or(0),
                lines: line_count,
            });
            continue;
        }

        let restate = pstatus == PeriodStatus::HardClosed;
        let mut n_rev = 0usize;
        if let Some(st) = &prev {
            for old_id in &st.entry_ids {
                let orig = ws.ledger.entries.iter().find(|e| &e.id == old_id).ok_or_else(|| {
                    Error::new(
                        Code::Reversal,
                        format!("prior sync entry {old_id} for {ent}/{period} is not in the ledger; cannot reverse it"),
                    )
                })?;
                let rev_lines: Vec<Line> = orig
                    .lines
                    .iter()
                    .map(|l| Line {
                        account: l.account.clone(),
                        debit: l.credit,
                        credit: l.debit,
                        fdebit: l.fcredit,
                        fcredit: l.fdebit,
                        rate_id: l.rate_id.clone(),
                        counterparty: l.counterparty.clone(),
                        dims: l.dims.clone(),
                        memo: l.memo.clone(),
                    })
                    .collect();
                let ty = if restate { EntryType::Restatement } else { EntryType::Reversal };
                let mut rev = Entry::new(&orig.book, &orig.entity, &orig.period, ty, orig.date, &orig.txn_ccy, rev_lines);
                rev.reverses = Some(old_id.clone());
                rev.description = format!("reverse prior connect sync {old_id}");
                rev.source_document = Some(uri.clone());
                rev.confidence = Some(Dec::ONE);
                to_post.push(rev);
                n_rev += 1;
            }
        }
        let n_new = entries.len();
        for pe in entries {
            let ty = if restate { EntryType::Restatement } else { pe.ty };
            let mut e = Entry::new(&book, &ent, &period, ty, pe.date, &pe.ccy, pe.lines);
            e.description = pe.desc;
            e.source_document = Some(uri.clone());
            e.confidence = Some(Dec::ONE);
            to_post.push(e);
        }
        writes.push(Write {
            entity: ent,
            period,
            hash: h,
            basis,
            prev,
            pstatus,
            n_rev,
            n_new,
            lines: line_count,
        });
    }

    if opts.dry_run {
        return Ok(SyncReport {
            connector: cfg.name.clone(),
            snapshot_uri: uri,
            dry_run: true,
            identity_ok: true,
            periods: reports,
            rates_added: new_rates.len(),
            run_id: None,
        });
    }

    // ---- 8. Commit everything in one transaction -----------------------------------------
    let range = match &opts.periods {
        Some((f, t)) => format!("{f}..{t}"),
        None => "all".into(),
    };
    for w in &writes {
        let st_label = if w.prev.is_none() {
            "new"
        } else if w.pstatus == PeriodStatus::HardClosed {
            "restated"
        } else {
            "reloaded"
        };
        reports.push(PeriodSyncReport {
            entity: w.entity.clone(),
            period: w.period.clone(),
            status: st_label.into(),
            content_hash: w.hash.clone(),
            entries_posted: w.n_new,
            entries_reversed: w.n_rev,
            lines: w.lines,
        });
    }
    reports.sort_by_key(|r| (r.entity.clone(), ws.ledger.period_idx(&r.period).unwrap_or(usize::MAX)));
    let n_rates = new_rates.len();
    let mut run = RunResult::new("connect_sync", &["entity", "period", "status", "entries_posted", "entries_reversed", "lines"])
        .arg("connector", &cfg.name)
        .arg("snapshot", &uri)
        .arg("periods", &range);
    for r in &reports {
        run.row(vec![
            r.entity.as_str().into(),
            r.period.as_str().into(),
            r.status.as_str().into(),
            SVal::Int(r.entries_posted as i64),
            SVal::Int(r.entries_reversed as i64),
            SVal::Int(r.lines as i64),
        ]);
    }
    run.set("rates_added", SVal::Int(n_rates as i64));
    run.set("content_sha256", SVal::Text(snap.manifest.content_sha256.clone()));
    let run_args = json!({"connector": cfg.name, "snapshot": uri, "periods": range});
    let audit_target = format!("{}:{}:{}", cfg.name, range, snap.manifest.snapshot_id);
    let actor = ws.actor.clone();
    let connector = cfg.name.clone();
    let content_sha = snap.manifest.content_sha256.clone();
    let writes_ref = &writes;
    let atomic = AtomicWrite {
        entries: to_post,
        rates: new_rates,
        run: Some(("connect_sync", &run_args, &run)),
    };
    let (_, run_id) = ws.post_atomic(atomic, |s: &Store, ids: &[String]| {
        let mut at = 0usize;
        for w in writes_ref {
            let new_ids = &ids[at + w.n_rev..at + w.n_rev + w.n_new];
            at += w.n_rev + w.n_new;
            let val = json!({"entity": w.entity, "period": w.period, "hash": w.hash, "basis": w.basis, "entry_ids": new_ids}).to_string();
            let seq = s.next_seq()?;
            s.exec(
                "INSERT INTO ftern.setting VALUES (?, ?, make_timestamp(?), ?)",
                &[
                    text(&state_key(&connector, &w.entity, &w.period)),
                    text(&val),
                    DuckValue::BigInt(now_us()),
                    DuckValue::BigInt(seq),
                ],
            )?;
        }
        s.audit(&actor, "connect_sync", &audit_target, &content_sha)
    })?;

    Ok(SyncReport {
        connector: cfg.name.clone(),
        snapshot_uri: uri,
        dry_run: false,
        identity_ok: true,
        periods: reports,
        rates_added: n_rates,
        run_id,
    })
}

/// One `(entity, period)` slice that the sync writes.
struct Write {
    entity: String,
    period: String,
    hash: String,
    basis: String,
    prev: Option<StoredState>,
    pstatus: PeriodStatus,
    n_rev: usize,
    n_new: usize,
    lines: usize,
}

/// Expected journal activity per mapped account for `(ent, period)` from the ERP controls.
/// Activity controls are used as they are. Balance controls are differenced against the
/// prior period's controls, closing income statement balances at a fiscal-year start.
/// Returns `None` when there are no controls for the period.
#[allow(clippy::too_many_arguments)]
fn journal_control_activity(
    ws: &Workspace,
    cfg: &ConnectorConfig,
    book: &str,
    ent: &str,
    period: &str,
    pi: usize,
    src_entities: &BTreeSet<String>,
    ctrl_basis: &BTreeMap<(String, String), String>,
    ctrl_mapped: &BTreeMap<(String, String, String), Dec>,
    control_periods: &BTreeSet<String>,
) -> Result<Option<BTreeMap<String, Dec>>> {
    if !control_periods.contains(period) {
        return Ok(None);
    }
    let pick = |p: &str| -> BTreeMap<String, Dec> {
        ctrl_mapped
            .iter()
            .filter(|((e, q, _), _)| e == ent && q == p)
            .map(|((_, _, a), v)| (a.clone(), *v))
            .collect()
    };
    let cur = pick(period);
    let is_balance = src_entities
        .iter()
        .any(|se| ctrl_basis.get(&(se.clone(), period.to_string())).map(String::as_str) == Some("balance"));
    if !is_balance {
        return Ok(Some(cur));
    }
    let prev: BTreeMap<String, Dec> = if pi == 0 {
        BTreeMap::new()
    } else {
        let pk = ws.ledger.calendar.as_ref().expect("checked by caller").periods[pi - 1].key.clone();
        if !control_periods.contains(&pk) {
            return Err(Error::new(
                Code::Identity,
                format!(
                    "connector {:?}: the journal tie-out for {ent}/{period} needs the ERP control balances of {pk}",
                    cfg.name
                ),
            )
            .fix("Re-extract the snapshot; connectors include the prior period's control balances."));
        }
        pick(&pk)
    };
    let mut base: Signed = prev.into_iter().map(|(a, v)| ((a, Dims::new()), v)).collect();
    if starts_fiscal_year(ws, pi) {
        close_income_statement(ws, book, &mut base)?;
    }
    let base = by_account(&base)?;
    let keys: BTreeSet<&String> = cur.keys().chain(base.keys()).collect();
    let mut out = BTreeMap::new();
    for a in keys {
        let v = cur.get(a).copied().unwrap_or(Dec::ZERO).sub(&base.get(a).copied().unwrap_or(Dec::ZERO))?;
        out.insert(a.clone(), v);
    }
    Ok(Some(out))
}

fn hash_planned(entries: &[Planned]) -> String {
    let mut h = Sha256::new();
    for pe in entries {
        h.update(pe.ty.as_str().as_bytes());
        h.update(b"|");
        h.update(pe.date.to_string().as_bytes());
        h.update(b"|");
        h.update(pe.ccy.as_bytes());
        h.update(b"\n");
        for l in &pe.lines {
            h.update(l.account.as_bytes());
            h.update(b":");
            h.update(l.debit.to_string().as_bytes());
            h.update(b":");
            h.update(l.credit.to_string().as_bytes());
            for (d, m) in &l.dims {
                h.update(b";");
                h.update(d.as_bytes());
                h.update(b"=");
                h.update(m.as_bytes());
            }
            h.update(b"\n");
        }
    }
    hex::encode(h.finalize())
}

//! Shared connector sync engine: propose, map, 3-way exact tie-out, incremental & idempotent
//! loading into the double-entry ledger (connectors_spec §4, §6, §7).

use crate::config::{ConnectorConfig, Grain};
use crate::snapshot::Snapshot;
use ftern::Workspace;
use ftern_ops::ledger::{Entry, EntryType, Line, PeriodStatus};
use ftern_store::now_us;
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Options for [`sync_snapshot`].
#[derive(Clone, Debug, Default)]
pub struct SyncOpts {
    /// Optional inclusive period filter `(from, to)` (e.g. `("2026-01", "2026-06")`).
    pub periods: Option<(String, String)>,
    /// When `true`, runs full mapping and 3-way tie-out without writing to the workspace.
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
}

impl SyncReport {
    pub fn to_json(&self) -> J {
        json!({
            "connector": self.connector,
            "snapshot_uri": self.snapshot_uri,
            "dry_run": self.dry_run,
            "identity_ok": self.identity_ok,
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

fn period_end_date(ws: &Workspace, period: &str) -> Result<Date> {
    if let Some(cal) = &ws.ledger.calendar
        && let Some(p) = cal.periods.iter().find(|p| p.key == period || p.label == period)
    {
        return Ok(p.end.add_days(-1));
    }
    // Fallback for YYYY-MM keys.
    let parts: Vec<&str> = period.split('-').collect();
    if parts.len() == 2
        && let (Ok(y), Ok(m)) = (parts[0].parse::<i32>(), parts[1].parse::<u32>())
        && let Ok(d) = Date::from_ymd(y, m, 1)
    {
        return Ok(d.end_of_month());
    }
    Err(Error::new(Code::Domain, format!("unmapped period {period:?}: not in the workspace calendar")))
}

fn check_period_exists(ws: &Workspace, period: &str) -> Result<()> {
    if let Some(cal) = &ws.ledger.calendar
        && !cal.periods.iter().any(|p| p.key == period)
    {
        return Err(Error::new(Code::Domain, format!("unmapped period {period:?}: not in the workspace calendar")));
    }
    Ok(())
}

/// Inspect a snapshot against the workspace and propose candidate account/member mappings.
/// Never writes to the workspace (connectors_spec §4.2).
pub fn propose(ws: &Workspace, cfg: &ConnectorConfig, snap: &Snapshot) -> Proposal {
    let amap = account_map_for_book(ws, &cfg.book);
    let mut unmapped_accounts = vec![];
    let mut seen_accts = BTreeSet::new();

    for a in &snap.accounts {
        if seen_accts.insert(a.source_account.clone()) && resolve_account(&cfg.book, &a.source_account, &amap, ws, None).is_none() {
            unmapped_accounts.push((a.source_account.clone(), a.name.clone(), a.kind.clone()));
        }
    }
    for r in &snap.trial_balance {
        if seen_accts.insert(r.source_account.clone()) && resolve_account(&cfg.book, &r.source_account, &amap, ws, None).is_none() {
            unmapped_accounts.push((r.source_account.clone(), String::new(), String::new()));
        }
    }
    for r in &snap.journals {
        if seen_accts.insert(r.source_account.clone()) && resolve_account(&cfg.book, &r.source_account, &amap, ws, None).is_none() {
            unmapped_accounts.push((r.source_account.clone(), String::new(), String::new()));
        }
    }

    let mut unmapped_entities = BTreeSet::new();
    for r in &snap.trial_balance {
        if !cfg.entities.contains_key(&r.entity) && !ws.ledger.entities.contains_key(&r.entity) {
            unmapped_entities.insert(r.entity.clone());
        }
    }
    for r in &snap.journals {
        if !cfg.entities.contains_key(&r.entity) && !ws.ledger.entities.contains_key(&r.entity) {
            unmapped_entities.insert(r.entity.clone());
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

/// Stored sync state for one `(connector, entity, period)` in `ftern.setting`.
#[derive(Clone, Debug)]
struct StoredState {
    hash: String,
    entry_ids: Vec<String>,
}

fn state_key(connector: &str, entity: &str, period: &str) -> String {
    format!("connect_state.{connector}.{entity}.{period}")
}

fn load_state(ws: &Workspace, connector: &str, entity: &str, period: &str) -> Result<Option<StoredState>> {
    let key = state_key(connector, entity, period);
    let rows = ws
        .store
        .rows("SELECT value FROM ftern.setting WHERE key = ? ORDER BY seq", &[duckdb_text(&key)])?;
    let Some(last) = rows.last() else {
        return Ok(None);
    };
    let text = last[0].as_str().unwrap_or("");
    let v: J = serde_json::from_str(text).unwrap_or(J::Null);
    let hash = v.get("hash").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let entry_ids = v
        .get("entry_ids")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    if hash.is_empty() {
        return Ok(None);
    }
    Ok(Some(StoredState { hash, entry_ids }))
}

fn save_state(ws: &Workspace, connector: &str, entity: &str, period: &str, state: &StoredState) -> Result<()> {
    let key = state_key(connector, entity, period);
    let val = json!({"hash": state.hash, "entry_ids": state.entry_ids}).to_string();
    let at = now_us();
    ws.store.tx(|s| {
        let seq = s.next_seq()?;
        s.exec(
            "INSERT INTO ftern.setting VALUES (?, ?, make_timestamp(?), ?)",
            &[duckdb_text(&key), duckdb_text(&val), duckdb_bigint(at), duckdb_bigint(seq)],
        )?;
        Ok(())
    })
}

fn duckdb_text(s: &str) -> ftern_store::DuckValue {
    ftern_store::DuckValue::Text(s.to_string())
}
fn duckdb_bigint(i: i64) -> ftern_store::DuckValue {
    ftern_store::DuckValue::BigInt(i)
}

/// Return recorded sync statuses from `ftern.setting` for `ftern connect status`.
pub fn status(ws: &Workspace, connector_filter: Option<&str>) -> Result<J> {
    let rows = ws.store.rows(
        "SELECT key, value, recorded_at FROM ftern.setting WHERE key LIKE 'connect_state.%' ORDER BY seq",
        &[],
    )?;
    let mut latest: BTreeMap<String, (String, String)> = BTreeMap::new();
    for r in rows {
        let k = r[0].as_str().unwrap_or("").to_string();
        let v = r[1].as_str().unwrap_or("").to_string();
        let at = r[2].as_str().unwrap_or("").to_string();
        latest.insert(k, (v, at));
    }
    let mut items = vec![];
    for (k, (v, at)) in latest {
        let parts: Vec<&str> = k.splitn(4, '.').collect();
        if parts.len() != 4 {
            continue;
        }
        let (conn, entity, period) = (parts[1], parts[2], parts[3]);
        if let Some(f) = connector_filter
            && f != conn
        {
            continue;
        }
        let parsed: J = serde_json::from_str(&v).unwrap_or(J::Null);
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

type PlannedEntry = (Date, String, String, Vec<Line>);
type JournalGroup = (Date, String, Vec<Line>);

/// Map, tie out, and incrementally load an immutable `Snapshot` into `ws` (connectors_spec §6–§7).
///
/// Guarantees:
/// - **All or nothing:** every mapping check (`FTERN_MAP`, `FTERN_DOMAIN`) and all 3 tie-outs
///   (`FTERN_IDENTITY`) run before anything is committed.
/// - **Idempotent:** unchanged `(entity, period)` slices write nothing (`status: "unchanged"`).
/// - **Append-only reloads:** changed slices reverse the prior sync entry and post the new one.
/// - **Period locks:** changed slices in a `hard_closed` period fail `FTERN_PERIOD_LOCK` unless
///   the workspace allows restatement.
pub fn sync_snapshot(ws: &mut Workspace, cfg: &ConnectorConfig, snap: &Snapshot, opts: &SyncOpts) -> Result<SyncReport> {
    if !opts.dry_run && ws.as_recorded.is_some() {
        return Err(Error::new(Code::Guard, "cannot sync into a read-only as_recorded workspace view"));
    }
    if !ws.ledger.books.contains_key(&cfg.book) {
        return Err(Error::new(Code::Domain, format!("unknown book {:?} in connector {:?}", cfg.book, cfg.name)));
    }

    let amap = account_map_for_book(ws, &cfg.book);
    let mut unmapped_accts: BTreeMap<String, Dec> = BTreeMap::new();
    let mut unmapped_domain: Vec<String> = vec![];

    // Helper: resolve entity id via cfg.entities or direct ledger entity key.
    let resolve_entity = |src: &str| -> Option<String> {
        if let Some(e) = cfg.entities.get(src) {
            return Some(e.clone());
        }
        if ws.ledger.entities.contains_key(src) {
            return Some(src.to_string());
        }
        None
    };

    // Helper: map ERP segments to model dimensions, validating member keys.
    let map_segments = |segs: &BTreeMap<String, String>, unmapped: &mut Vec<String>| -> BTreeMap<String, String> {
        let mut dims = BTreeMap::new();
        for (dim, rule) in &cfg.segments {
            if let Some(src_val) = segs.get(&rule.segment) {
                let mapped = rule.members.get(src_val).unwrap_or(src_val);
                let valid = ws.engine.as_ref().and_then(|e| e.data.dim(dim)).is_none_or(|d| d.find(mapped).is_some());
                if !valid {
                    unmapped.push(format!("{dim}={src_val}"));
                } else {
                    dims.insert(dim.clone(), mapped.clone());
                }
            }
        }
        dims
    };

    // 1. Collect control totals by (src_entity, period, src_account) -> (debit, credit, ccy)
    let mut ctrl_by_src: BTreeMap<(String, String, String), (Dec, Dec, String)> = BTreeMap::new();
    for c in &snap.control_totals {
        if !period_in_range(&c.period_key, &opts.periods) {
            continue;
        }
        let e = ctrl_by_src
            .entry((c.entity.clone(), c.period_key.clone(), c.source_account.clone()))
            .or_insert((Dec::ZERO, Dec::ZERO, c.currency.clone()));
        e.0 = e.0.add(&c.debit)?;
        e.1 = e.1.add(&c.credit)?;
    }

    // 2. Collect extract totals by (src_entity, period, src_account) AND build candidate entries
    //    grouped by (mapped_entity, period).
    let mut extract_by_src: BTreeMap<(String, String, String), (Dec, Dec)> = BTreeMap::new();
    // Per (mapped_entity, period): list of planned (EntryType_hint, date, ccy, description, lines)
    let mut planned: BTreeMap<(String, String), Vec<PlannedEntry>> = BTreeMap::new();
    // Mapped control totals by (mapped_entity, period, mapped_account) -> (debit, credit)
    let mut ctrl_mapped: BTreeMap<(String, String, String), (Dec, Dec)> = BTreeMap::new();

    match cfg.grain {
        Grain::TrialBalance => {
            // Group TB rows by (mapped_entity, period, currency) into one balanced TbLoad entry.
            let mut tb_groups: BTreeMap<(String, String, String), Vec<Line>> = BTreeMap::new();
            for r in &snap.trial_balance {
                if !period_in_range(&r.period_key, &opts.periods) {
                    continue;
                }
                let ent = match resolve_entity(&r.entity) {
                    Some(e) => e,
                    None => {
                        unmapped_domain.push(format!("Entity={}", r.entity));
                        continue;
                    }
                };
                if check_period_exists(ws, &r.period_key).is_err() {
                    unmapped_domain.push(format!("Period={}", r.period_key));
                    continue;
                }
                let acct = match resolve_account(&cfg.book, &r.source_account, &amap, ws, cfg.suspense.as_deref()) {
                    Some(a) => a,
                    None => {
                        let net = r.debit.sub(&r.credit)?;
                        let entry = unmapped_accts.entry(r.source_account.clone()).or_insert(Dec::ZERO);
                        *entry = entry.add(&net)?;
                        continue;
                    }
                };
                let dims = map_segments(&r.segments, &mut unmapped_domain);
                let ex = extract_by_src
                    .entry((r.entity.clone(), r.period_key.clone(), r.source_account.clone()))
                    .or_insert((Dec::ZERO, Dec::ZERO));
                ex.0 = ex.0.add(&r.debit)?;
                ex.1 = ex.1.add(&r.credit)?;

                let ccy = if r.currency.is_empty() { cfg.currency.clone() } else { r.currency.clone() };
                tb_groups.entry((ent, r.period_key.clone(), ccy)).or_default().push(Line {
                    account: acct,
                    debit: r.debit,
                    credit: r.credit,
                    fdebit: None,
                    fcredit: None,
                    rate_id: None,
                    counterparty: None,
                    dims,
                    memo: r.source_locator.clone(),
                });
            }
            for ((ent, period, ccy), lines) in tb_groups {
                let d = period_end_date(ws, &period)?;
                let desc = format!("connect sync {} ({})", cfg.name, snap.manifest.snapshot_id);
                planned.entry((ent, period)).or_default().push((d, ccy, desc, lines));
            }
        }
        Grain::Journals => {
            // Group journal lines by (mapped_entity, period, source_entry_id).
            let mut j_groups: BTreeMap<(String, String, String), JournalGroup> = BTreeMap::new();
            for r in &snap.journals {
                if !period_in_range(&r.period_key, &opts.periods) {
                    continue;
                }
                let ent = match resolve_entity(&r.entity) {
                    Some(e) => e,
                    None => {
                        unmapped_domain.push(format!("Entity={}", r.entity));
                        continue;
                    }
                };
                if check_period_exists(ws, &r.period_key).is_err() {
                    unmapped_domain.push(format!("Period={}", r.period_key));
                    continue;
                }
                let acct = match resolve_account(&cfg.book, &r.source_account, &amap, ws, cfg.suspense.as_deref()) {
                    Some(a) => a,
                    None => {
                        let net = r.debit.sub(&r.credit)?;
                        let entry = unmapped_accts.entry(r.source_account.clone()).or_insert(Dec::ZERO);
                        *entry = entry.add(&net)?;
                        continue;
                    }
                };
                let dims = map_segments(&r.segments, &mut unmapped_domain);
                let ex = extract_by_src
                    .entry((r.entity.clone(), r.period_key.clone(), r.source_account.clone()))
                    .or_insert((Dec::ZERO, Dec::ZERO));
                ex.0 = ex.0.add(&r.debit)?;
                ex.1 = ex.1.add(&r.credit)?;

                let dt = Date::parse(&r.entry_date).or_else(|_| period_end_date(ws, &r.period_key))?;
                let ccy = if r.txn_ccy.is_empty() { cfg.currency.clone() } else { r.txn_ccy.clone() };
                let g = j_groups
                    .entry((ent, r.period_key.clone(), r.source_entry_id.clone()))
                    .or_insert((dt, ccy, vec![]));
                g.2.push(Line {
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
            for ((ent, period, src_id), (dt, ccy, lines)) in j_groups {
                let desc = format!("connect {} entry {}", cfg.name, src_id);
                planned.entry((ent, period)).or_default().push((dt, ccy, desc, lines));
            }
        }
    }

    // Refuse if any domain or account mapping failed (before tie-out or commit).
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

    // 3. Tie-out #1 & #3 (Snapshot tie & Segment tie): extract totals by (src_entity, period,
    //    src_account) must equal control_totals EXACTLY (connectors_spec §6).
    let mut all_src_keys: BTreeSet<(String, String, String)> = BTreeSet::new();
    all_src_keys.extend(ctrl_by_src.keys().cloned());
    all_src_keys.extend(extract_by_src.keys().cloned());
    let mut breaks = vec![];
    for k in &all_src_keys {
        let (cd, cc, ccy) = ctrl_by_src.get(k).cloned().unwrap_or((Dec::ZERO, Dec::ZERO, cfg.currency.clone()));
        let (ed, ec) = extract_by_src.get(k).copied().unwrap_or((Dec::ZERO, Dec::ZERO));
        let ctrl_net = cd.sub(&cc)?;
        let ext_net = ed.sub(&ec)?;
        if ctrl_net != ext_net || cd != ed || cc != ec {
            let diff = ext_net.sub(&ctrl_net)?;
            breaks.push(format!(
                "entity={} period={} account={} erp=({cd}/{cc} {ccy}) ftern=({ed}/{ec}) diff={diff}",
                k.0, k.1, k.2
            ));
        }
        // Accumulate mapped control totals for Tie-out #2.
        if let (Some(ent), Some(acct)) = (resolve_entity(&k.0), resolve_account(&cfg.book, &k.2, &amap, ws, cfg.suspense.as_deref())) {
            let cm = ctrl_mapped.entry((ent, k.1.clone(), acct)).or_insert((Dec::ZERO, Dec::ZERO));
            cm.0 = cm.0.add(&cd)?;
            cm.1 = cm.1.add(&cc)?;
        }
    }
    if !breaks.is_empty() {
        return Err(Error::new(
            Code::Identity,
            format!("connector {:?} snapshot tie-out failed against ERP control totals", cfg.name),
        )
        .cells(breaks)
        .fix("Inspect the snapshot extract and control_totals; nothing was committed."));
    }

    // 4. Tie-out #2 (Load tie): verify mapped lines per (entity, period, account) equal mapped
    //    control totals AND every entry balances (debits == credits).
    for ((ent, period), entries) in &planned {
        let mut by_acct: BTreeMap<String, (Dec, Dec)> = BTreeMap::new();
        for (_dt, _ccy, desc, lines) in entries {
            let mut dr = Dec::ZERO;
            let mut cr = Dec::ZERO;
            for l in lines {
                dr = dr.add(&l.debit)?;
                cr = cr.add(&l.credit)?;
                let a = by_acct.entry(l.account.clone()).or_insert((Dec::ZERO, Dec::ZERO));
                a.0 = a.0.add(&l.debit)?;
                a.1 = a.1.add(&l.credit)?;
            }
            if dr != cr {
                return Err(Error::new(
                    Code::Unbalanced,
                    format!("connector entry {desc:?} does not balance: debit {dr} != credit {cr}"),
                ));
            }
        }
        if !ctrl_mapped.is_empty() {
            for ((ce, cp, ca), (cd, cc)) in &ctrl_mapped {
                if ce != ent || cp != period {
                    continue;
                }
                let (ld, lc) = by_acct.get(ca).copied().unwrap_or((Dec::ZERO, Dec::ZERO));
                if ld != *cd || lc != *cc {
                    return Err(Error::new(
                        Code::Identity,
                        format!("load tie failed for {ent}/{period}/{ca}: expected ({cd}/{cc}), got ({ld}/{lc})"),
                    ));
                }
            }
        }
    }

    // 5. Incremental check & commit per (entity, period).
    let mut reports = Vec::new();
    let uri = snap.manifest.uri();

    // Pre-validate period locks before mutating anything (all-or-nothing!).
    let mut period_hashes: BTreeMap<(String, String), (String, Option<StoredState>, PeriodStatus)> = BTreeMap::new();
    for ((ent, period), entries) in &planned {
        let content_hash = hash_planned(entries);
        let prev = load_state(ws, &cfg.name, ent, period)?;
        let pstatus = ws
            .ledger
            .status
            .get(&(cfg.book.clone(), period.clone()))
            .and_then(|v| v.last().map(|(_, s)| *s))
            .unwrap_or(PeriodStatus::Open);
        if let Some(st) = &prev
            && st.hash != content_hash
            && pstatus == PeriodStatus::HardClosed
            && !ws.ledger.allow_restatement
        {
            return Err(Error::new(
                Code::PeriodLock,
                format!(
                    "period {period} in book {:?} is hard_closed and connector {:?} data changed",
                    cfg.book, cfg.name
                ),
            )
            .fix("Enable allow_restatement in the policy pack to post a restatement, or exclude closed periods."));
        }
        period_hashes.insert((ent.clone(), period.clone()), (content_hash, prev, pstatus));
    }

    for ((ent, period), entries) in planned {
        let (content_hash, prev, pstatus) = period_hashes.remove(&(ent.clone(), period.clone())).unwrap();
        let line_count: usize = entries.iter().map(|(_, _, _, ls)| ls.len()).sum();

        if let Some(st) = &prev
            && st.hash == content_hash
        {
            reports.push(PeriodSyncReport {
                entity: ent,
                period,
                status: "unchanged".into(),
                content_hash,
                entries_posted: 0,
                entries_reversed: 0,
                lines: 0,
            });
            continue;
        }

        if opts.dry_run {
            reports.push(PeriodSyncReport {
                entity: ent,
                period,
                status: "dry_run".into(),
                content_hash,
                entries_posted: entries.len(),
                entries_reversed: prev.as_ref().map(|p| p.entry_ids.len()).unwrap_or(0),
                lines: line_count,
            });
            continue;
        }

        let mut to_post: Vec<Entry> = Vec::new();
        let mut reversed = 0usize;
        if let Some(st) = &prev {
            for old_id in &st.entry_ids {
                if let Some(orig) = ws.ledger.entries.iter().find(|e| &e.id == old_id) {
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
                    let ty = if pstatus == PeriodStatus::HardClosed {
                        EntryType::Restatement
                    } else {
                        EntryType::Reversal
                    };
                    let mut rev = Entry::new(&cfg.book, &ent, &period, ty, orig.date, &orig.txn_ccy, rev_lines);
                    rev.reverses = Some(old_id.clone());
                    rev.description = format!("reverse prior connect sync {old_id}");
                    rev.source_document = Some(uri.clone());
                    rev.confidence = Some(Dec::ONE);
                    to_post.push(rev);
                    reversed += 1;
                }
            }
        }

        let new_ty = if pstatus == PeriodStatus::HardClosed {
            EntryType::Restatement
        } else if cfg.grain == Grain::TrialBalance {
            EntryType::TbLoad
        } else {
            EntryType::Origin
        };

        for (dt, ccy, desc, lines) in entries {
            let mut e = Entry::new(&cfg.book, &ent, &period, new_ty, dt, &ccy, lines);
            e.description = desc;
            e.source_document = Some(uri.clone());
            e.confidence = Some(Dec::ONE);
            to_post.push(e);
        }

        let ids = ws.post(to_post)?;
        // Record only the newly posted (non-reversal) entry IDs for future reloads.
        let new_ids = ids[reversed..].to_vec();
        save_state(
            ws,
            &cfg.name,
            &ent,
            &period,
            &StoredState {
                hash: content_hash.clone(),
                entry_ids: new_ids,
            },
        )?;

        let st_label = if prev.is_none() {
            "new"
        } else if pstatus == PeriodStatus::HardClosed {
            "restated"
        } else {
            "reloaded"
        };
        reports.push(PeriodSyncReport {
            entity: ent,
            period,
            status: st_label.into(),
            content_hash,
            entries_posted: ids.len() - reversed,
            entries_reversed: reversed,
            lines: line_count,
        });
    }

    if !opts.dry_run {
        let target = format!("{}:{}", cfg.name, snap.manifest.snapshot_id);
        ws.store.audit(&ws.actor, "connect_sync", &target, &snap.manifest.content_sha256)?;
    }

    Ok(SyncReport {
        connector: cfg.name.clone(),
        snapshot_uri: uri,
        dry_run: opts.dry_run,
        identity_ok: true,
        periods: reports,
    })
}

fn hash_planned(entries: &[(Date, String, String, Vec<Line>)]) -> String {
    let mut h = Sha256::new();
    for (dt, ccy, _desc, lines) in entries {
        h.update(dt.to_string().as_bytes());
        h.update(b"|");
        h.update(ccy.as_bytes());
        h.update(b"\n");
        for l in lines {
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

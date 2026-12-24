//! The agent interface (spec 15): one entry point, `Agent::call(verb, args)`, used by MCP,
//! the CLI and the conformance corpus. Every reply is an envelope: summary first, paged
//! detail, citations, and structured errors with a fix (spec 16).

pub mod addin;
pub mod conformance;
pub mod guard;
pub mod http;
pub mod mcp;
pub mod schema;
pub mod ui;
pub mod view;

use ftern::json::*;
use ftern::{OPERATORS, Workspace, entry_from_json};
use ftern_engine::{Member, SpreadBy, Val, WriteMode, WriteReq};
use ftern_lang::print::expr_text;
use ftern_types::{Code, Error, Result};
use serde_json::{Map, Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

pub const PAGE_ROWS: usize = 50;

/// How long one guarded `sql` call may run before it is interrupted (spec 15 §6).
pub const SQL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub const VERBS: &[(&str, &str, bool)] = &[
    (
        "orient",
        "Workspace overview: model, dimensions, versions, measures, statements, operators.",
        false,
    ),
    ("describe", "One object in full: a measure, input, metric, dimension or version.", false),
    ("members", "Search a dimension's members (paged).", false),
    ("query", "Run a Tern query; summary plus a first page of rows.", false),
    ("explain", "Cell lineage tree with formulas and contributions.", false),
    (
        "diff",
        "Compare two versions or two as_recorded instants: changed inputs, formulas and measure impacts.",
        false,
    ),
    ("run", "Run an operator by name with arguments.", true),
    ("detail", "Page through a run's detail rows.", false),
    ("lineage", "Lineage rows of a run.", false),
    ("runs", "Recorded operator runs, filtered by rule and time, newest first (paged).", false),
    ("periods", "Calendar periods with start, end and per-book close status history (paged).", false),
    (
        "audit",
        "Audit timeline events (actor, action, target, time) and chain verification status (paged).",
        false,
    ),
    (
        "view_check",
        "Validate a declarative JSON UI view spec against the schema and loaded model.",
        false,
    ),
    (
        "view",
        "Validate and render a declarative JSON UI view spec as an interactive MCP App (ui://ftern/view).",
        false,
    ),
    ("write", "Write inputs (set, spread, adjust, clear, breakback). Use dry_run first.", true),
    ("hold", "Hold or release input cells from spreading.", true),
    ("post", "Post journal entries (all or none). dry_run validates only.", true),
    ("version", "Create or lock a version.", true),
    ("model_check", "Type-check proposed Tern source and evaluate it on a scratch copy.", false),
    ("model_apply", "Load a model change that passed model_check.", true),
    (
        "function",
        "User functions: list (library; builtins: true adds the standard library), check, test (evaluate a call), define (after check), remove.",
        true,
    ),
    (
        "data",
        "Load reference data: members, relation rows, rates, ownership, account maps, period status.",
        true,
    ),
    ("sql", "One guarded read-only SELECT.", false),
    ("verify", "Recompute the audit chain and row hashes.", false),
    ("head", "Current audit sequence number, model hash and timestamp.", false),
    ("tools", "This catalog.", false),
];

pub const USAGE_GUIDE: &str = "ftern is an exact finance engine. Loop: orient → describe → query/run → explain → (write with dry_run first) → write. \
Rules: (1) blank is not zero; (2) an amount is never copied across a dimension it lacks; (3) statement amounts are presentation sign and variance is left − right (use favorable_variance for good/bad); \
(4) read the summary first, page detail only if needed; (5) quote every number with its run_id or query and version, exactly as returned with currency. \
If identity_ok is false or status is break, say so first.";

pub struct Agent {
    pub ws: Workspace,
    pub read_only: bool,
    checked: BTreeSet<String>,
    /// Function sources that passed `function check` in this session (by content hash).
    checked_fns: BTreeSet<String>,
}

fn err_json(e: &Error) -> J {
    let mut at = Map::new();
    for (k, v) in [
        ("file", e.at.file.clone()),
        ("measure", e.at.measure.clone()),
        ("version", e.at.version.clone()),
        ("entry", e.at.entry.clone()),
        ("run", e.at.run.clone()),
    ] {
        if let Some(v) = v {
            at.insert(k.into(), J::String(v));
        }
    }
    if let Some(l) = e.at.line {
        at.insert("line".into(), json!(l));
    }
    if let Some(c) = e.at.col {
        at.insert("col".into(), json!(c));
    }
    json!({
        "code": e.code.as_str(),
        "message": e.message,
        "at": at,
        "cells": e.cells,
        "fix": e.fix,
        "spec_version": ftern_types::SPEC_VERSION,
    })
}

fn files_of(a: &J) -> Result<Vec<(String, String)>> {
    let mut out = vec![];
    for f in a
        .get("files")
        .and_then(|v| v.as_array())
        .ok_or_else(|| Error::new(Code::Type, "`files` must be a list of {path, content}"))?
    {
        out.push((s(f, "path")?.to_string(), s(f, "content")?.to_string()));
    }
    Ok(out)
}

impl Agent {
    pub fn new(ws: Workspace, read_only: bool) -> Agent {
        Agent {
            ws,
            read_only,
            checked: BTreeSet::new(),
            checked_fns: BTreeSet::new(),
        }
    }

    /// The single entry point (spec 15 §2).
    pub fn call(&mut self, verb: &str, args: &J) -> J {
        let writes = VERBS.iter().find(|v| v.0 == verb).map(|v| v.2);
        let res = match writes {
            None => Err(Error::new(Code::Name, format!("unknown verb {verb}")).fix("Call `tools` for the catalog.")),
            Some(w) => {
                // A writing verb is allowed read-only only when it cannot write: a dry run, or an
                // operator run that neither posts nor stores plan entries.
                let effective_write = w
                    && !(matches!(verb, "write" | "post") && b(args, "dry_run"))
                    && !(verb == "run" && is_read_only_op(args))
                    && !(verb == "function" && !matches!(so(args, "action"), Some("define" | "remove")));
                if self.read_only && effective_write {
                    Err(Error::new(Code::Guard, format!("{verb} is not allowed: the server is read-only"))
                        .fix("Use dry_run: true, or ask the user to start the server without --read-only."))
                } else {
                    self.dispatch(verb, args)
                }
            }
        };
        match res {
            Ok(mut v) => {
                if let J::Object(m) = &mut v {
                    let mut out = Map::new();
                    out.insert("ok".into(), J::Bool(true));
                    out.insert("verb".into(), J::String(verb.into()));
                    out.extend(std::mem::take(m));
                    J::Object(out)
                } else {
                    json!({"ok": true, "verb": verb, "result": v})
                }
            }
            Err(e) => json!({"ok": false, "verb": verb, "error": err_json(&e)}),
        }
    }

    /// The recorded summary of a run, for the MCP resource `ftern://run/<run_id>/summary`.
    /// Read-only, so it is served under `--read-only` too.
    pub fn run_summary(&self, run_id: &str) -> J {
        match self.ws.run_summary(run_id) {
            Ok(s) => json!({"ok": true, "summary": s}),
            Err(e) => json!({"ok": false, "error": err_json(&e)}),
        }
    }

    fn dispatch(&mut self, verb: &str, a: &J) -> Result<J> {
        match verb {
            "head" => {
                let (seq, model_hash, at) = self.ws.head()?;
                Ok(json!({"seq": seq, "model_hash": model_hash, "at": at}))
            }
            "tools" => Ok(json!({
                "read_only": self.read_only,
                "verbs": VERBS
                    .iter()
                    .filter(|(n, _, _)| !(self.read_only && matches!(*n, "hold" | "version" | "model_apply" | "data")))
                    .map(|(n, d, w)| json!({"name": n, "description": d, "writes": w, "input_schema": schema::input_schema(n)}))
                    .collect::<Vec<_>>(),
                "operators": OPERATORS.iter().map(|(n, id, ex)| json!({"name": n, "identity": id, "example": serde_json::from_str::<J>(ex).unwrap_or(J::Null)})).collect::<Vec<_>>(),
                "guide": USAGE_GUIDE,
                "spec_version": ftern_types::SPEC_VERSION,
            })),
            "orient" => self.orient(),
            "describe" => self.describe(s(a, "name")?),
            "members" => {
                let e = self.ws.engine()?;
                let dn = s(a, "dim")?;
                let d = e.data.dim(dn).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dn}")))?;
                let q = so(a, "search").unwrap_or("").to_lowercase();
                let off = uint_arg(a, "offset")?.unwrap_or(0) as usize;
                let lim = uint_arg(a, "limit")?.unwrap_or(PAGE_ROWS as u64).min(500) as usize;
                let hits: Vec<J> = d
                    .members
                    .iter()
                    .filter(|m| q.is_empty() || m.key.to_lowercase().contains(&q) || m.name.to_lowercase().contains(&q))
                    .skip(off)
                    .take(lim)
                    .map(|m| json!({"key": m.key, "name": m.name, "attrs": m.attrs.iter().map(|(k, v)| (k.clone(), J::String(e.display_val(v)))).collect::<Map<_, _>>()}))
                    .collect();
                Ok(json!({"dim": dn, "total": d.len(), "members": hits}))
            }
            "query" => {
                let versions: Vec<String> = a
                    .get("versions")
                    .and_then(|v| v.as_array())
                    .map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let page = uint_arg(a, "page_rows")?.unwrap_or(PAGE_ROWS as u64) as usize;
                let text = s(a, "query")?;
                // `as_recorded` (spec 05 §11, 07 §3.3) comes from the query text or the
                // argument; the query then runs on a read-only view of the workspace as it had
                // been recorded at that instant.
                let parsed = ftern_lang::parse_query(text)?;
                let at = match (parsed.as_recorded.as_deref(), so(a, "as_recorded")) {
                    (Some(x), Some(y)) if ftern_types::parse_timestamp_us(x)? != ftern_types::parse_timestamp_us(y)? => {
                        return Err(Error::new(Code::Type, "the query text and the as_recorded argument name different instants"));
                    }
                    (Some(x), _) | (None, Some(x)) => Some(ftern_types::parse_timestamp_us(x)?),
                    (None, None) => None,
                };
                let view;
                let ws = match at {
                    Some(t) if self.ws.as_recorded != Some(t) => {
                        view = self.ws.snapshot_at(t)?;
                        &view
                    }
                    _ => &self.ws,
                };
                let e = ws.engine()?;
                let q = e.query(text, &versions)?;
                let body = query_json(&q, page, e);
                let vs: BTreeSet<&String> = q.rows.iter().map(|r| &r.version).collect();
                let stamp = at.or(ws.as_recorded).map(ftern_types::format_timestamp_us);
                Ok(
                    json!({"summary": {"rows": q.rows.len(), "versions": vs}, "detail": body, "cite": {"query": text, "model_hash": ws.model_hash, "as_recorded": stamp}}),
                )
            }
            "explain" => {
                let e = self.ws.engine()?;
                let depth = uint_arg(a, "depth")?.unwrap_or(2) as u32;
                let maxc = uint_arg(a, "max_children")?.unwrap_or(10) as usize;
                let version = so(a, "version").map(String::from).or_else(|| e.default_version()).unwrap_or_default();
                let x = e.explain(s(a, "measure")?, &version, &map_ss_exact(a, "cell")?, depth, maxc)?;
                Ok(json!({"summary": {"value": e.node_value_text(&x.node, &x.cell, &x.value), "version": version}, "tree": explain_json(&x, e)}))
            }
            "diff" => {
                let left = s(a, "left")?;
                let right = so(a, "right");
                let ar_left = so(a, "as_recorded_left");
                let ar_right = so(a, "as_recorded_right");
                let limit = uint_arg(a, "limit")?.unwrap_or(100) as usize;
                self.ws.diff(left, right, ar_left, ar_right, limit)
            }
            "run" => {
                let op = s(a, "operator")?;
                let args = a.get("args").cloned().unwrap_or(json!({}));
                let (id, r) = self.ws.run(op, &args)?;
                let mut out = run_json(&r, &id, PAGE_ROWS);
                if let J::Object(m) = &mut out {
                    m.insert("cite".into(), json!({"run_id": id, "model_hash": self.ws.model_hash}));
                }
                Ok(out)
            }
            "detail" => {
                let off = uint_arg(a, "offset")?.unwrap_or(0) as usize;
                let lim = uint_arg(a, "limit")?.unwrap_or(PAGE_ROWS as u64).min(1000) as usize;
                let run = s(a, "run_id")?.trim_start_matches("det_");
                Ok(json!({"rows": self.ws.run_detail(run, off, lim)?}))
            }
            "lineage" => Ok(json!({"rows": self.ws.lineage_of(s(a, "run_id")?, so(a, "key"))?})),
            "runs" => {
                let rule = so(a, "rule");
                let since = so(a, "since").map(ftern_types::parse_timestamp_us).transpose()?;
                let until = so(a, "until").map(ftern_types::parse_timestamp_us).transpose()?;
                let off = uint_arg(a, "offset")?.unwrap_or(0) as usize;
                let lim = uint_arg(a, "limit")?.unwrap_or(PAGE_ROWS as u64).min(500) as usize;
                let (total, rows) = self.ws.list_runs(rule, since, until, off, lim)?;
                Ok(json!({
                    "summary": {"total": total, "returned": rows.len(), "offset": off, "limit": lim},
                    "runs": rows,
                }))
            }
            "periods" => {
                let book = so(a, "book");
                let off = uint_arg(a, "offset")?.unwrap_or(0) as usize;
                let lim = uint_arg(a, "limit")?.unwrap_or(PAGE_ROWS as u64).min(500) as usize;
                self.ws.list_periods(book, off, lim)
            }
            "audit" => {
                let action = so(a, "action");
                let since = so(a, "since").map(ftern_types::parse_timestamp_us).transpose()?;
                let until = so(a, "until").map(ftern_types::parse_timestamp_us).transpose()?;
                let off = uint_arg(a, "offset")?.unwrap_or(0) as usize;
                let lim = uint_arg(a, "limit")?.unwrap_or(PAGE_ROWS as u64).min(500) as usize;
                let (total, events, verified) = self.ws.list_audit(action, since, until, off, lim)?;
                Ok(json!({
                    "summary": {"total": total, "returned": events.len(), "offset": off, "limit": lim, "verified": verified},
                    "events": events,
                }))
            }
            "view_check" => {
                let spec = a.get("spec").ok_or_else(|| Error::new(Code::Type, "argument `spec` is required"))?;
                let params = a.get("params");
                Ok(view::check_view_with_mode(&self.ws, spec, params, self.read_only))
            }
            "view" => {
                let spec = a.get("spec").ok_or_else(|| Error::new(Code::Type, "argument `spec` is required"))?;
                let params = a.get("params");
                let checked = view::check_view_with_mode(&self.ws, spec, params, self.read_only);
                if checked["summary"]["valid"] != J::Bool(true) {
                    let first = checked["diagnostics"].as_array().and_then(|d| d.first());
                    let code = match first.and_then(|d| d["code"].as_str()) {
                        Some("FTERN_NAME") => Code::Name,
                        Some("FTERN_DOMAIN") => Code::Domain,
                        Some("FTERN_GUARD") => Code::Guard,
                        _ => Code::Type,
                    };
                    let msg = first.and_then(|d| d["message"].as_str()).unwrap_or("view spec failed validation");
                    let fix = first.and_then(|d| d["fix"].as_str()).unwrap_or("Call `view_check` to inspect all diagnostics.");
                    return Err(Error::new(code, format!("invalid view spec: {msg}")).fix(fix));
                }
                Ok(json!({
                    "summary": checked["summary"],
                    "spec": spec,
                    "resolved": checked["resolved"],
                    "diagnostics": checked["diagnostics"],
                    "ui": {"resourceUri": ui::MCP_RESOURCE_URI},
                }))
            }
            "write" => {
                let parse_mode = |m: &str| -> Result<WriteMode> {
                    match m {
                        "set" => Ok(WriteMode::Set),
                        "spread" => Ok(WriteMode::Spread),
                        "adjust" => Ok(WriteMode::Adjust),
                        "clear" => Ok(WriteMode::Clear),
                        "breakback" => Ok(WriteMode::Breakback),
                        x => Err(Error::new(Code::Type, format!("unknown write mode {x}"))),
                    }
                };
                let parse_by = |x: &str| -> Result<SpreadBy> {
                    match x {
                        "even" => Ok(SpreadBy::Even),
                        "days" => Ok(SpreadBy::Days),
                        "current" => Ok(SpreadBy::Current),
                        s if s.starts_with("version:") => Ok(SpreadBy::Version(s[8..].to_string())),
                        s if s.starts_with("weights:") => Ok(SpreadBy::Weights(s[8..].to_string())),
                        s => Err(Error::new(Code::Type, format!("unknown spread rule {s}"))),
                    }
                };
                let preview_list = |v: &J| -> Vec<String> {
                    v.get("preview")
                        .and_then(|x| x.as_array())
                        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                        .unwrap_or_default()
                };
                let if_seq = int_arg(a, "if_seq")?;
                let top_dry = b(a, "dry_run");
                let top_via = so(a, "via").map(String::from);
                let top_preview = preview_list(a);
                let reqs: Vec<WriteReq> = if let Some(items) = a.get("cells").and_then(|v| v.as_array()) {
                    if items.is_empty() {
                        return Err(Error::new(Code::Type, "`cells` batch must not be empty"));
                    }
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        let version = so(item, "version")
                            .or_else(|| so(a, "version"))
                            .ok_or_else(|| Error::new(Code::Type, "argument `version` is required"))?;
                        let target = so(item, "input")
                            .or_else(|| so(item, "target"))
                            .or_else(|| so(a, "input"))
                            .or_else(|| so(a, "target"))
                            .ok_or_else(|| Error::new(Code::Type, "argument `input` is required"))?;
                        let mode = parse_mode(so(item, "mode").or_else(|| so(a, "mode")).unwrap_or("set"))?;
                        let by = parse_by(so(item, "by").or_else(|| so(a, "by")).unwrap_or("even"))?;
                        let dry_run = top_dry || b(item, "dry_run");
                        let via = so(item, "via").map(String::from).or_else(|| top_via.clone());
                        let mut preview = preview_list(item);
                        if preview.is_empty() {
                            preview = top_preview.clone();
                        }
                        out.push(WriteReq {
                            version: version.into(),
                            target: target.into(),
                            cell: map_ss_exact(item, "cell")?,
                            value: d_opt(item, "value")?,
                            mode,
                            by,
                            via,
                            dry_run,
                            preview,
                        });
                    }
                    out
                } else {
                    vec![WriteReq {
                        version: s(a, "version")?.into(),
                        target: s(a, "input").or_else(|_| s(a, "target"))?.into(),
                        cell: map_ss_exact(a, "cell")?,
                        value: d_opt(a, "value")?,
                        mode: parse_mode(so(a, "mode").unwrap_or("set"))?,
                        by: parse_by(so(a, "by").unwrap_or("even"))?,
                        via: top_via,
                        dry_run: top_dry,
                        preview: top_preview,
                    }]
                };
                let outs = self.ws.write_many_if_seq(&reqs, so(a, "reason"), if_seq)?;
                let (seq, _, _) = self.ws.head()?;
                let e = self.ws.engine()?;
                let all_changes: Vec<&ftern_engine::CellChange> = outs.iter().flat_map(|o| o.changes.iter()).collect();
                let committed = outs.iter().any(|o| o.committed);
                let achieved = outs.last().and_then(|o| o.achieved.as_ref()).map(|v| e.display_val(v));
                let previews: Vec<J> = outs
                    .last()
                    .map(|o| {
                        o.preview
                            .iter()
                            .map(|(n, b, af)| json!({"measure": n, "before": e.display_val(b), "after": e.display_val(af)}))
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(json!({
                    "summary": {"changed_cells": all_changes.len(), "committed": committed, "achieved": achieved, "seq": seq},
                    "changes": all_changes.iter().take(PAGE_ROWS).map(|c| json!({"input": c.input, "version": c.version, "cell": c.keys.iter().cloned().collect::<BTreeMap<_, _>>(), "old": e.display_val(&c.old), "new": e.display_val(&c.new)})).collect::<Vec<_>>(),
                    "preview": previews,
                }))
            }
            "hold" => Ok(
                json!({"cells": self.ws.hold(s(a, "version")?, s(a, "input")?, &map_ss_exact(a, "cell")?, a.get("held").and_then(|v| v.as_bool()).unwrap_or(true))?}),
            ),
            "post" => {
                let mut entries = vec![];
                for e in a
                    .get("entries")
                    .and_then(|v| v.as_array())
                    .ok_or_else(|| Error::new(Code::Type, "`entries` must be a list"))?
                {
                    entries.push(entry_from_json(e)?);
                }
                if b(a, "dry_run") {
                    let mut scratch = self.ws.ledger.clone();
                    scratch.post_journals(entries, "dry_run")?;
                    return Ok(json!({"summary": {"valid": true, "committed": false}}));
                }
                let ids = self.ws.post(entries)?;
                Ok(json!({"summary": {"posted": ids.len(), "committed": true}, "entry_ids": ids}))
            }
            "version" => match s(a, "action")? {
                "create" => {
                    self.ws.create_version(s(a, "name")?, so(a, "kind").unwrap_or("scenario"), so(a, "parent"))?;
                    Ok(json!({"summary": {"created": s(a, "name")?}}))
                }
                "lock" => Ok(json!({"summary": {"locked": s(a, "name")?, "cells": self.ws.lock_version(s(a, "name")?)?}})),
                x => Err(Error::new(Code::Type, format!("version action must be create or lock, not {x}"))),
            },
            "model_check" => self.model_check(a),
            "model_apply" => {
                let files = files_of(a)?;
                let h = content_hash(&files);
                if !self.checked.contains(&h) {
                    return Err(Error::new(Code::Guard, "model_apply needs a successful model_check of the same files first"));
                }
                let mh = self.ws.load_model(files)?;
                Ok(json!({"summary": {"model_hash": mh, "applied": true}}))
            }
            "data" => self.data(a),
            "function" => self.function(a),
            "sql" => {
                let sql = s(a, "sql")?;
                guard::validate_select(sql)?;
                let lim = uint_arg(a, "limit")?.unwrap_or(200).min(10_000) as usize;
                let (cols, rows, more) = self.ws.store.select_guarded(sql, lim, SQL_TIMEOUT)?;
                Ok(json!({"summary": {"rows": rows.len(), "more": more}, "columns": cols, "rows": rows}))
            }
            "verify" => Ok(json!({"summary": {"events": self.ws.verify()?, "ok": true}})),
            _ => Err(Error::new(Code::Name, format!("unknown verb {verb}"))),
        }
    }

    fn orient(&self) -> Result<J> {
        let Some(e) = &self.ws.engine else {
            return Ok(json!({"model": null, "hint": "No model loaded. Use model_check then model_apply, or `ftern load <dir>`."}));
        };
        let m = &e.model;
        let dims: Vec<J> = e
            .data
            .dims
            .iter()
            .map(|d| json!({"name": d.name, "members": d.len(), "levels": d.levels.keys().collect::<Vec<_>>(), "time": d.is_time}))
            .collect();
        let cal = m.calendar();
        let versions: Vec<J> = m
            .version_order
            .iter()
            .chain(e.versions.keys().filter(|k| !m.version_order.contains(k)))
            .map(|v| {
                let vi = &e.versions[v];
                json!({"name": v, "kind": vi.kind, "locked": vi.locked, "parent": vi.parent,
                    "horizon": [cal.periods.get(vi.horizon.0).map(|p| p.key.clone()), cal.periods.get(vi.horizon.1.saturating_sub(1)).map(|p| p.key.clone())],
                    "actuals_through": vi.actuals_through.map(|i| cal.periods[i].key.clone())})
            })
            .collect();
        let nodes: Vec<J> = m
            .node_order
            .iter()
            .map(|n| {
                let ni = &m.nodes[n];
                json!({"name": n, "kind": if ni.is_input() { "input" } else if ni.is_metric() { "metric" } else { "measure" },
                    "type": ni.ty.vt.to_string(), "over": ftern_lang::types::shape_text(&ni.ty.shape), "class": ftern_lang::types::class_name(ni.ty.class)})
            })
            .collect();
        Ok(json!({
            "model": m.name, "pack": m.pack, "model_hash": self.ws.model_hash,
            "dimensions": dims, "versions": versions, "nodes": nodes,
            "statements": m.statements.keys().collect::<Vec<_>>(),
            "books": self.ws.ledger.books.keys().collect::<Vec<_>>(),
            "entities": self.ws.ledger.entities.keys().collect::<Vec<_>>(),
            "journal_entries": self.ws.ledger.entries.len(),
            "operators": OPERATORS.iter().map(|o| o.0).collect::<Vec<_>>(),
            "guide": USAGE_GUIDE,
        }))
    }

    fn describe(&self, name: &str) -> Result<J> {
        let e = self.ws.engine()?;
        let m = &e.model;
        if let Some(ni) = m.nodes.get(name) {
            let dependents: Vec<&String> = m.nodes.iter().filter(|(_, x)| x.deps.iter().any(|d| d.node == name)).map(|(k, _)| k).collect();
            let deps: BTreeSet<&String> = ni.deps.iter().map(|d| &d.node).collect();
            return Ok(
                json!({"name": name, "kind": if ni.is_input() { "input" } else if ni.is_metric() { "metric" } else { "measure" },
                "type": ni.ty.vt.to_string(), "over": ftern_lang::types::shape_text(&ni.ty.shape), "class": ftern_lang::types::class_name(ni.ty.class),
                "formula": ni.expr().map(expr_text), "depends_on": deps, "used_by": dependents,
                "solve_block": m.solve_of.get(name)}),
            );
        }
        if let Some(d) = e.data.dim(name) {
            let di = &m.dims[name];
            return Ok(json!({"name": name, "kind": "dimension", "members": d.len(),
                "attributes": di.attrs.iter().map(|(k, t)| (k.clone(), J::String(format!("{t:?}")))).collect::<Map<_, _>>(),
                "levels": d.levels.iter().map(|(k, l)| (k.clone(), json!(l.values.len()))).collect::<Map<_, _>>(),
                "sample": d.members.iter().take(20).map(|x| x.key.clone()).collect::<Vec<_>>()}));
        }
        if let Some(v) = e.versions.get(name) {
            let mut chain = vec![];
            let mut cur = v.parent.clone();
            while let Some(p) = cur {
                chain.push(p.clone());
                cur = e.versions.get(&p).and_then(|x| x.parent.clone());
            }
            return Ok(json!({"name": name, "kind": "version", "version_kind": v.kind, "locked": v.locked, "parents": chain, "opening": v.opening}));
        }
        Err(Error::new(Code::Name, format!("no measure, dimension or version named {name}")))
    }

    fn model_check(&mut self, a: &J) -> Result<J> {
        let files = files_of(a)?;
        let cm = ftern_lang::compile(&self.ws.with_library(files.clone())?)?;
        let mut changed = vec![];
        if let Some(e) = &self.ws.engine {
            for (n, ni) in &cm.nodes {
                match e.model.nodes.get(n) {
                    Some(old) if old.ty == ni.ty && old.expr().map(expr_text) == ni.expr().map(expr_text) => {}
                    Some(old) => changed.push(json!({"name": n, "old": format!("{} over {}", old.ty.vt, ftern_lang::types::shape_text(&old.ty.shape)), "new": format!("{} over {}", ni.ty.vt, ftern_lang::types::shape_text(&ni.ty.shape))})),
                    None => changed.push(json!({"name": n, "old": null, "new": format!("{} over {}", ni.ty.vt, ftern_lang::types::shape_text(&ni.ty.shape))})),
                }
            }
            for n in e.model.nodes.keys() {
                if !cm.nodes.contains_key(n) {
                    changed.push(json!({"name": n, "removed": true}));
                }
            }
        }
        // Scratch evaluation on a copy of the workspace (spec 15 §4).
        let dir = std::env::temp_dir().join(format!("ftern-check-{}-{}", std::process::id(), ftern_store::now_us()));
        let dir_s = dir.to_string_lossy().to_string();
        let scratch = (|| -> Result<J> {
            self.ws.store.export(&dir_s)?;
            let mut copy = Workspace::memory()?;
            copy.store.import(&dir_s)?;
            copy.reload()?;
            copy.load_model(files.clone())?;
            let e = copy.engine()?;
            let unlocked: Vec<String> = e.versions.values().filter(|v| !v.locked).map(|v| v.name.clone()).collect();
            let rep = copy.recalc(&unlocked)?;
            Ok(
                json!({"ok": true, "cells": rep.cells, "warnings": rep.checks.iter().map(|c| json!({"check": c.name, "version": c.version, "failed": c.failed.len()})).collect::<Vec<_>>(), "versions": unlocked}),
            )
        })();
        let _ = std::fs::remove_dir_all(&dir);
        let scratch = match scratch {
            Ok(v) => v,
            Err(e) => json!({"ok": false, "error": err_json(&e)}),
        };
        let ok = scratch.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let h = content_hash(&files);
        if ok {
            self.checked.insert(h.clone());
        }
        Ok(
            json!({"summary": {"compiles": true, "evaluates": ok, "changed": changed.len(), "content_hash": h}, "changed": changed, "scratch": scratch,
            "locked_versions_unaffected": self.ws.engine.as_ref().map(|e| e.versions.values().filter(|v| v.locked).map(|v| v.name.clone()).collect::<Vec<_>>())}),
        )
    }

    /// The `function` verb (spec 05 §4.9, 15 §4). Source text is Tern code, checked like any
    /// model change: only one pure `fn` declaration is accepted.
    fn function(&mut self, a: &J) -> Result<J> {
        match s(a, "action")? {
            "list" => {
                let mut out = json!({"library": self.ws.library_json()?});
                if b(a, "builtins") {
                    out["builtins"] = ftern::functions::builtins_json();
                }
                Ok(out)
            }
            "check" => {
                let src = s(a, "source")?;
                let info = self.ws.check_function(src)?;
                self.checked_fns.insert(ftern_store::sha256_hex(src));
                Ok(json!({"summary": {"valid": true, "name": info["name"], "signature": info["signature"]}, "detail": info}))
            }
            "test" => {
                let rows = self.ws.test_function(s(a, "call")?, so(a, "source"), so(a, "version"))?;
                Ok(json!({"summary": {"rows": rows.as_array().map(|r| r.len()).unwrap_or(0)}, "rows": rows}))
            }
            "define" => {
                let src = s(a, "source")?;
                if !self.checked_fns.contains(&ftern_store::sha256_hex(src)) {
                    return Err(Error::new(Code::Guard, "define needs a successful `function check` of the same source first"));
                }
                let name = self.ws.define_function(src, so(a, "description").unwrap_or(""))?;
                Ok(json!({"summary": {"defined": name, "model_hash": self.ws.model_hash}}))
            }
            "remove" => {
                let name = s(a, "name")?;
                self.ws.remove_function(name)?;
                Ok(json!({"summary": {"removed": name}}))
            }
            x => Err(Error::new(
                Code::Type,
                format!("function action must be list, check, test, define or remove, not {x}"),
            )),
        }
    }

    fn data(&mut self, a: &J) -> Result<J> {
        let n = match s(a, "kind")? {
            "members" => {
                let mut ms = vec![];
                for m in a.get("members").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let key = s(&m, "key")?.to_string();
                    ms.push(Member {
                        name: so(&m, "name").unwrap_or(&key).to_string(),
                        key,
                        attrs: map_ss_exact(&m, "attrs")?.into_iter().map(|(k, v)| (k, Val::text(&v))).collect(),
                    });
                }
                self.ws.set_members(s(a, "dim")?, ms)?
            }
            "relation" => {
                let mut rows: Vec<BTreeMap<String, Val>> = Vec::new();
                for r in a.get("rows").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    rows.push(map_ss_exact(&r, "fields")?.into_iter().map(|(k, v)| (k, Val::text(&v))).collect());
                }
                self.ws.set_relation_rows(s(a, "relation")?, rows)?
            }
            "rates" => self.ws.add_rate_json(a.get("rates").unwrap_or(&J::Null))?,
            "ownership" => self.ws.add_ownership_json(a.get("edges").unwrap_or(&J::Null))?,
            "account_map" => {
                let mut rows = vec![];
                for r in a.get("rows").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    rows.push(ftern_ops::ledger::AccountMapRow {
                        book: s(&r, "book")?.into(),
                        source: s(&r, "source")?.into(),
                        account: s(&r, "account")?.into(),
                    });
                }
                self.ws.add_account_map(rows)?
            }
            "trial_balance" => {
                let mut rows = vec![];
                for r in a.get("rows").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    rows.push((s(&r, "period")?.to_string(), s(&r, "account")?.to_string(), d(&r, "balance")?));
                }
                let book = s(a, "book")?.to_string();
                // Build the entries on a scratch ledger, then post them through the workspace
                // so they are validated, persisted and audited like any other post.
                let mut scratch = self.ws.ledger.clone();
                let before = scratch.entries.len();
                scratch.load_trial_balance(&book, &rows, "tb", so(a, "suspense"))?;
                let new: Vec<ftern_ops::Entry> = scratch.entries[before..]
                    .iter()
                    .cloned()
                    .map(|mut e| {
                        e.id = String::new();
                        e
                    })
                    .collect();
                self.ws.post(new)?.len()
            }
            "period_status" => {
                let st = match s(a, "status")? {
                    "open" => ftern_ops::PeriodStatus::Open,
                    "soft_closed" => ftern_ops::PeriodStatus::SoftClosed,
                    "hard_closed" => ftern_ops::PeriodStatus::HardClosed,
                    x => return Err(Error::new(Code::Type, format!("unknown period status {x}"))),
                };
                self.ws.set_period_status(s(a, "book")?, s(a, "period")?, st)?;
                1
            }
            x => return Err(Error::new(Code::Type, format!("unknown data kind {x}"))),
        };
        Ok(json!({"summary": {"rows": n}}))
    }
}

fn is_read_only_op(a: &J) -> bool {
    let op = so(a, "operator").unwrap_or("");
    let args = a.get("args").cloned().unwrap_or(J::Null);
    op != "plan_postings_v1" && !b(&args, "post")
}

fn content_hash(files: &[(String, String)]) -> String {
    let mut s = String::new();
    for (p, c) in files {
        s.push_str(p);
        s.push('\0');
        s.push_str(c);
        s.push('\0');
    }
    ftern_store::sha256_hex(&s)
}

fn explain_json(x: &ftern_engine::ExplainNode, e: &ftern_engine::Engine) -> J {
    json!({
        "node": x.node, "kind": x.kind, "version": x.version,
        "cell": x.cell.iter().cloned().collect::<BTreeMap<_, _>>(),
        // Typed like a query: "24000 USD", "400 seat". The contribution is the child's own
        // (signed) value, so it takes the child's type.
        "value": e.node_value_text(&x.node, &x.cell, &x.value),
        "formula": x.formula,
        "contribution": x.contribution.as_ref().and_then(|v| e.node_value_text(&x.node, &x.cell, v)),
        "children": x.children.iter().map(|c| explain_json(c, e)).collect::<Vec<_>>(),
        "more": x.more,
        "backend": x.backend,
        "backend_reason": x.backend_reason,
        "sql": x.sql,
    })
}

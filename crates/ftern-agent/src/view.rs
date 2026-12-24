//! Declarative UI view spec validator, `view_check` verb, and JSON Schema generator
//! (ui_components_spec §3, §4, §6, §8, §9).
//!
//! Security:
//! - Specs are untrusted data. Unknown fields fail loudly (`FTERN_TYPE` or `FTERN_GUARD`).
//! - Only typed, read-only verbs (plus `write`/`hold` metadata on write components, without
//!   any value or commit trigger) are bindable. `sql`, `model_apply`, `data`, `version`, `post`,
//!   `function`, and all host-only paths are refused with `FTERN_GUARD`.
//! - Parameter substitution is structural in JSON arguments and produces only validated period
//!   literals or escaped string literals inside Tern query text, never raw unquoted text.
//! - `view_json_schema()` is generated from the same constants this validator enforces, so
//!   `ftern-view.schema.json` cannot drift.

use ftern::{OPERATORS, Workspace};
use ftern_engine::Engine;
use ftern_lang::ast::{BinOp, Expr, ExprKind};
use ftern_types::Code;
use serde_json::{Map, Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

pub const VIEW_SPEC_VERSION: &str = "1";

pub const DISPLAY_TYPES: &[&str] = &[
    "statement",
    "query_grid",
    "kpi",
    "waterfall",
    "timeseries",
    "scenario_compare",
    "lineage",
    "run",
    "runs",
    "periods",
    "audit",
    "stamp",
];

pub const WRITE_TYPES: &[&str] = &["input_grid", "driver"];

pub const PARAM_KINDS: &[&str] = &["version", "period", "period_range", "member", "enum", "boolean"];

pub const SCALE_VALUES: &[&str] = &["units", "thousands", "millions", "billions"];

pub const SIGN_STYLES: &[&str] = &["minus", "parens"];

/// Every read verb that a view component may bind. Every entry must exist in `crate::VERBS`.
pub const BINDABLE_READ_VERBS: &[&str] = &[
    "query", "run", "explain", "detail", "lineage", "runs", "periods", "audit", "head", "diff", "orient", "describe", "members",
];

/// Every write verb that a write component (`input_grid`, `driver`) may bind as a target.
pub const BINDABLE_WRITE_VERBS: &[&str] = &["write", "hold"];

/// Verbs explicitly disallowed in views (ui_components_spec §8).
pub const NON_BINDABLE_VERBS: &[&str] = &[
    "sql",
    "model_apply",
    "model_check",
    "data",
    "version",
    "post",
    "function",
    "verify",
    "tools",
    "view_check",
    "view",
];

pub const STATEMENT_OPERATORS: &[&str] = &[
    "income_statement_v1",
    "balance_sheet_v1",
    "cash_flow_indirect_v1",
    "cash_flow_direct_v1",
    "trial_balance_v1",
];

pub const WATERFALL_OPERATORS: &[&str] = &["variance_explain_v1", "pvm_v1", "arr_bridge_v1", "waterfall_v1"];

const FORBIDDEN_SPEC_KEYS: &[&str] = &[
    "script",
    "html",
    "innerHTML",
    "css",
    "style",
    "styles",
    "url",
    "href",
    "src",
    "onclick",
    "onload",
    "onerror",
    "oncommit",
    "auto_commit",
    "autoCommit",
    "commit",
];

const FORBIDDEN_WRITE_ARGS: &[&str] = &["value", "values", "cells", "dry_run", "commit", "auto_commit", "autoCommit", "if_seq"];

#[derive(Clone, Debug)]
struct Diag {
    severity: &'static str,
    code: Code,
    path: String,
    message: String,
    fix: String,
}

impl Diag {
    fn err(code: Code, path: impl Into<String>, message: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            severity: "error",
            code,
            path: path.into(),
            message: message.into(),
            fix: fix.into(),
        }
    }

    fn warn(code: Code, path: impl Into<String>, message: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            severity: "warning",
            code,
            path: path.into(),
            message: message.into(),
            fix: fix.into(),
        }
    }

    fn to_json(&self) -> J {
        json!({
            "severity": self.severity,
            "code": self.code.as_str(),
            "path": self.path,
            "message": self.message,
            "fix": self.fix,
        })
    }
}

#[derive(Clone, Debug)]
struct ParamDef {
    kind: String,
    value: J,
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_forbidden_key(k: &str) -> bool {
    let lower = k.to_ascii_lowercase();
    FORBIDDEN_SPEC_KEYS.iter().any(|f| f.eq_ignore_ascii_case(k)) || lower.starts_with("on") && lower.len() > 2
}

fn check_allowed_keys(obj: &Map<String, J>, allowed: &[&str], path: &str, diags: &mut Vec<Diag>) {
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) {
            let code = if is_forbidden_key(k) { Code::Guard } else { Code::Type };
            diags.push(Diag::err(
                code,
                format!("{path}.{k}"),
                format!("unknown or disallowed field `{k}`"),
                format!("Allowed fields here: {}.", allowed.join(", ")),
            ));
        }
    }
}

fn validate_param_value(val: &J, kind: &str, dim: Option<&str>, enum_vals: &[String], e: Option<&Engine>, path: &str, diags: &mut Vec<Diag>) {
    if val.is_null() {
        return;
    }
    match kind {
        "version" => {
            let Some(v) = val.as_str() else {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "version param value must be a string or null",
                    "Provide a version name string.",
                ));
                return;
            };
            if let Some(eng) = e
                && !eng.versions.contains_key(v)
            {
                diags.push(Diag::err(
                    Code::Name,
                    path,
                    format!("unknown version `{v}`"),
                    "Call `orient` to see available versions.",
                ));
            }
        }
        "period" => {
            let Some(p) = val.as_str() else {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "period param value must be a string or null",
                    "Provide a calendar period key such as \"2026-01\".",
                ));
                return;
            };
            if let Some(eng) = e {
                let cal = eng.model.calendar();
                if !cal.periods.iter().any(|x| x.key == p) {
                    diags.push(Diag::err(
                        Code::Domain,
                        path,
                        format!("unknown period `{p}`"),
                        "Use a period key from the workspace calendar (call `periods`).",
                    ));
                }
            }
        }
        "period_range" => {
            let Some(arr) = val.as_array() else {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "period_range param value must be a 2-element array [from, to] or null",
                    "Provide [\"2026-01\", \"2026-06\"].",
                ));
                return;
            };
            if arr.len() != 2 || arr[0].as_str().is_none() || arr[1].as_str().is_none() {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "period_range must be [from, to] with two period key strings",
                    "Provide two period keys, e.g. [\"2026-01\", \"2026-06\"].",
                ));
                return;
            }
            let from = arr[0].as_str().unwrap_or("");
            let to = arr[1].as_str().unwrap_or("");
            if let Some(eng) = e {
                let cal = eng.model.calendar();
                let fi = cal.periods.iter().position(|x| x.key == from);
                let ti = cal.periods.iter().position(|x| x.key == to);
                if fi.is_none() {
                    diags.push(Diag::err(
                        Code::Domain,
                        format!("{path}[0]"),
                        format!("unknown period `{from}`"),
                        "Use a period key from the workspace calendar.",
                    ));
                }
                if ti.is_none() {
                    diags.push(Diag::err(
                        Code::Domain,
                        format!("{path}[1]"),
                        format!("unknown period `{to}`"),
                        "Use a period key from the workspace calendar.",
                    ));
                }
                if let (Some(a), Some(b)) = (fi, ti)
                    && a > b
                {
                    diags.push(Diag::err(
                        Code::Domain,
                        path,
                        format!("period_range start `{from}` is after end `{to}`"),
                        "Order the period range from earlier to later.",
                    ));
                }
            }
        }
        "member" => {
            let Some(m) = val.as_str() else {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "member param value must be a string or null",
                    "Provide a member key string or null.",
                ));
                return;
            };
            if let (Some(eng), Some(dn)) = (e, dim)
                && let Some(d) = eng.data.dim(dn)
                && !d.members.iter().any(|x| x.key == m)
            {
                diags.push(Diag::err(
                    Code::Domain,
                    path,
                    format!("unknown member `{m}` in dimension `{dn}`"),
                    format!("Call `members` for dimension `{dn}` to list valid member keys."),
                ));
            }
        }
        "enum" => {
            let Some(s) = val.as_str() else {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "enum param value must be a string or null",
                    "Choose one of the declared enum values.",
                ));
                return;
            };
            if !enum_vals.iter().any(|x| x == s) {
                diags.push(Diag::err(
                    Code::Domain,
                    path,
                    format!("enum value `{s}` is not in declared values"),
                    format!("Use one of: {}.", enum_vals.join(", ")),
                ));
            }
        }
        "boolean" if !val.is_boolean() => {
            diags.push(Diag::err(
                Code::Type,
                path,
                "boolean param value must be true, false, or null",
                "Provide a JSON boolean.",
            ));
        }
        _ => {}
    }
}

fn quote_tern_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' | '\t' | '\0' => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn expand_period_range(from: &str, to: &str, e: Option<&Engine>) -> Vec<String> {
    if let Some(eng) = e {
        let cal = eng.model.calendar();
        if let (Some(a), Some(b)) = (cal.periods.iter().position(|p| p.key == from), cal.periods.iter().position(|p| p.key == to))
            && a <= b
        {
            return cal.periods[a..=b].iter().map(|p| p.key.clone()).collect();
        }
    }
    if from == to {
        vec![from.to_string()]
    } else {
        vec![from.to_string(), to.to_string()]
    }
}

fn format_period_lit(key: &str) -> String {
    if key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        format!("@{key}")
    } else {
        quote_tern_string(key)
    }
}

/// Resolve structural `$name`, `$name.from`, `$name.to` references in a JSON value.
fn substitute_json(val: &J, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> J {
    match val {
        J::String(s) if s.starts_with('$') => resolve_ref_value(s, params, path, diags),
        J::Array(arr) => J::Array(
            arr.iter()
                .enumerate()
                .map(|(i, x)| substitute_json(x, params, &format!("{path}[{i}]"), diags))
                .collect(),
        ),
        J::Object(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                out.insert(k.clone(), substitute_json(v, params, &format!("{path}.{k}"), diags));
            }
            J::Object(out)
        }
        other => other.clone(),
    }
}

fn resolve_ref_value(token: &str, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> J {
    let body = token.strip_prefix('$').unwrap_or(token);
    let (name, field) = match body.split_once('.') {
        Some((n, f)) => (n, Some(f)),
        None => (body, None),
    };
    let Some(p) = params.get(name) else {
        diags.push(Diag::err(
            Code::Name,
            path,
            format!("unknown param reference `${name}`"),
            "Declare the param in the top-level `params` list.",
        ));
        return J::Null;
    };
    match field {
        None => p.value.clone(),
        Some("from") => {
            if p.kind != "period_range" {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    format!("`${name}.from` requires a `period_range` param (got `{}`)", p.kind),
                    "Use `.from` / `.to` only on `period_range` params.",
                ));
                return J::Null;
            }
            p.value.as_array().and_then(|a| a.first()).cloned().unwrap_or(J::Null)
        }
        Some("to") => {
            if p.kind != "period_range" {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    format!("`${name}.to` requires a `period_range` param (got `{}`)", p.kind),
                    "Use `.from` / `.to` only on `period_range` params.",
                ));
                return J::Null;
            }
            p.value.as_array().and_then(|a| a.get(1)).cloned().unwrap_or(J::Null)
        }
        Some(other) => {
            diags.push(Diag::err(
                Code::Type,
                path,
                format!("unknown param selector `.{other}` on `${name}`"),
                "Only `.from` and `.to` are supported on `period_range` params.",
            ));
            J::Null
        }
    }
}

/// Substitute `$param`, `$param.from`, `$param.to` inside a Tern query string as safe literals.
/// Never inserts raw text; prevents a param value from changing the query's shape (ui_components_spec §3).
fn substitute_query_string(src: &str, params: &BTreeMap<String, ParamDef>, e: Option<&Engine>, path: &str, diags: &mut Vec<Diag>) -> String {
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len() + 32);
    let mut i = 0;
    let mut in_quote = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
            in_quote = !in_quote;
            out.push('"');
            i += 1;
            continue;
        }
        if !in_quote && b == b'$' {
            let start = i;
            i += 1;
            let name_start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = &src[name_start..i];
            if name.is_empty() {
                diags.push(Diag::err(
                    Code::Type,
                    path,
                    "bare `$` in query string",
                    "Use `$param_name` to reference a declared param.",
                ));
                out.push('$');
                continue;
            }
            let field = if i < bytes.len() && bytes[i] == b'.' {
                let dot = i;
                i += 1;
                let fstart = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let f = &src[fstart..i];
                if f.is_empty() {
                    i = dot;
                    None
                } else {
                    Some(f)
                }
            } else {
                None
            };
            let Some(p) = params.get(name) else {
                diags.push(Diag::err(
                    Code::Name,
                    path,
                    format!("unknown param reference `${name}` in query"),
                    "Declare the param in `params`.",
                ));
                out.push_str(&src[start..i]);
                continue;
            };
            match (p.kind.as_str(), field) {
                ("period_range", None) => {
                    if let Some(arr) = p.value.as_array()
                        && let (Some(from), Some(to)) = (arr.first().and_then(|v| v.as_str()), arr.get(1).and_then(|v| v.as_str()))
                    {
                        let keys = expand_period_range(from, to, e);
                        let list = format!("({})", keys.iter().map(|k| format_period_lit(k)).collect::<Vec<_>>().join(", "));
                        // Allow the idiomatic `where Time = $periods` form from §3 by rewriting `=` to `in`.
                        let trimmed = out.trim_end();
                        if trimmed.ends_with('=') && !trimmed.ends_with("!=") && !trimmed.ends_with("<=") && !trimmed.ends_with(">=") {
                            let new_len = trimmed.len() - 1;
                            out.truncate(new_len);
                            if !out.ends_with(' ') {
                                out.push(' ');
                            }
                            out.push_str("in ");
                        }
                        out.push_str(&list);
                    } else {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("param `${name}` is null but referenced in query"),
                            "Set a non-null default for this period_range param.",
                        ));
                    }
                }
                ("period_range", Some("from")) => {
                    if let Some(from) = p.value.as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
                        out.push_str(&format_period_lit(from));
                    } else {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("param `${name}.from` is null"),
                            "Set a non-null period_range default.",
                        ));
                    }
                }
                ("period_range", Some("to")) => {
                    if let Some(to) = p.value.as_array().and_then(|a| a.get(1)).and_then(|v| v.as_str()) {
                        out.push_str(&format_period_lit(to));
                    } else {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("param `${name}.to` is null"),
                            "Set a non-null period_range default.",
                        ));
                    }
                }
                (_, Some(f)) => {
                    diags.push(Diag::err(
                        Code::Type,
                        path,
                        format!("selector `.{f}` is only valid on `period_range` params"),
                        "Remove the selector or change the param kind to `period_range`.",
                    ));
                }
                ("period", None) => {
                    if let Some(pk) = p.value.as_str() {
                        out.push_str(&format_period_lit(pk));
                    } else {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("param `${name}` is null but referenced in query"),
                            "Set a non-null default period.",
                        ));
                    }
                }
                ("member" | "version" | "enum", None) => {
                    if let Some(s) = p.value.as_str() {
                        out.push_str(&quote_tern_string(s));
                    } else {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("param `${name}` is null but referenced in query"),
                            "Set a non-null default value.",
                        ));
                    }
                }
                ("boolean", None) => {
                    if let Some(bv) = p.value.as_bool() {
                        out.push_str(if bv { "true" } else { "false" });
                    } else {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("param `${name}` is null but referenced in query"),
                            "Set a boolean default.",
                        ));
                    }
                }
                _ => {}
            }
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn validate_filter_members(e: &Engine, expr: &Expr, path: &str, diags: &mut Vec<Diag>) {
    match &*expr.kind {
        ExprKind::Bin(BinOp::And | BinOp::Or, a, b) => {
            validate_filter_members(e, a, path, diags);
            validate_filter_members(e, b, path, diags);
        }
        ExprKind::Bin(BinOp::Eq, lhs, rhs) => check_dim_filter_items(e, lhs, &[rhs], path, diags),
        ExprKind::In { e: lhs, list } => {
            let items: Vec<&Expr> = list.iter().collect();
            check_dim_filter_items(e, lhs, &items, path, diags);
        }
        _ => {}
    }
}

fn check_dim_filter_items(e: &Engine, lhs: &Expr, items: &[&Expr], path: &str, diags: &mut Vec<Diag>) {
    let ExprKind::Ref(dim) = &*lhs.kind else {
        return;
    };
    if e.model.nodes.contains_key(dim) {
        return;
    }
    let Some(d) = e.data.dim_id(dim) else {
        diags.push(Diag::err(
            Code::Name,
            path,
            format!("unknown dimension `{dim}` in query filter"),
            "Call `orient` to see available dimensions.",
        ));
        return;
    };
    for it in items {
        match &*it.kind {
            ExprKind::Str(t) | ExprKind::TimeLit(t) => {
                if e.resolve_members(d, t).is_err() {
                    diags.push(Diag::err(
                        Code::Domain,
                        path,
                        format!("unknown member or period `{t}` in dimension `{dim}`"),
                        format!("Call `members` for `{dim}` or `periods` for calendar keys."),
                    ));
                }
            }
            ExprKind::MemberLit { dim: dm, key } => {
                if dm != dim {
                    diags.push(Diag::err(
                        Code::Type,
                        path,
                        format!("filter compares dimension `{dim}` with `{dm}.{key}`"),
                        format!("Use a member of `{dim}`."),
                    ));
                } else if e.resolve_members(d, key).is_err() {
                    diags.push(Diag::err(
                        Code::Domain,
                        path,
                        format!("unknown member `{key}` in dimension `{dim}`"),
                        format!("Call `members` for `{dim}`."),
                    ));
                }
            }
            ExprKind::Attr(base, key) => {
                if let ExprKind::Ref(dm) = &*base.kind {
                    if dm != dim {
                        diags.push(Diag::err(
                            Code::Type,
                            path,
                            format!("filter compares dimension `{dim}` with `{dm}.{key}`"),
                            format!("Use a member of `{dim}`."),
                        ));
                    } else if e.resolve_members(d, key).is_err() {
                        diags.push(Diag::err(
                            Code::Domain,
                            path,
                            format!("unknown member `{key}` in dimension `{dim}`"),
                            format!("Call `members` for `{dim}`."),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
}

fn validate_query_args(ws: &Workspace, args: &J, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> J {
    let e = ws.engine.as_ref();
    let mut resolved = substitute_json(args, params, path, diags);
    let Some(obj) = resolved.as_object_mut() else {
        diags.push(Diag::err(
            Code::Type,
            path,
            "query binding args must be an object",
            "Provide `{\"query\": \"query ...\"}`.",
        ));
        return resolved;
    };
    check_allowed_keys(obj, &["query", "versions", "as_recorded", "page_rows"], path, diags);
    let Some(raw_q) = obj.get("query").and_then(|v| v.as_str()).map(String::from) else {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.query"),
            "query binding requires a `query` string",
            "Add a Tern query, e.g. `query Revenue by Product, Time`.",
        ));
        return resolved;
    };
    let q_str = substitute_query_string(&raw_q, params, e, &format!("{path}.query"), diags);
    obj.insert("query".into(), J::String(q_str.clone()));

    let parsed = match ftern_lang::parse_query(&q_str) {
        Ok(q) => q,
        Err(err) => {
            diags.push(Diag::err(
                err.code,
                format!("{path}.query"),
                format!("invalid Tern query: {}", err.message),
                "Check Tern query syntax (`query <expr> [by Dim, ...] [where ...]`).",
            ));
            return resolved;
        }
    };
    if let Some(eng) = e {
        for (_, expr) in &parsed.exprs {
            if let Err(err) = ftern_lang::check::type_of(&eng.model, expr) {
                diags.push(Diag::err(
                    err.code,
                    format!("{path}.query"),
                    err.message,
                    err.fix.unwrap_or_else(|| "Call `orient` to see available measures and dimensions.".into()),
                ));
            }
        }
        for dref in &parsed.by {
            let Some(did) = eng.data.dim_id(&dref.dim) else {
                diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.query"),
                    format!("unknown dimension `{}` in `by` clause", dref.dim),
                    "Call `orient` to see available dimensions.",
                ));
                continue;
            };
            if let Some(lv) = &dref.level {
                let d = &eng.data.dims[did as usize];
                let di = &eng.model.dims[&dref.dim];
                if !d.levels.contains_key(lv) && !di.attrs.contains_key(lv) {
                    diags.push(Diag::err(
                        Code::Name,
                        format!("{path}.query"),
                        format!("unknown level or attribute `{lv}` on dimension `{}`", dref.dim),
                        format!("Call `describe` on `{}` to see its levels and attributes.", dref.dim),
                    ));
                }
            }
        }
        if let Some(filter) = &parsed.filter {
            validate_filter_members(eng, filter, &format!("{path}.query"), diags);
        }
        for v in &parsed.versions {
            if !eng.versions.contains_key(v) {
                diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.query"),
                    format!("unknown version `{v}` in query"),
                    "Call `orient` to see available versions.",
                ));
            }
        }
        if let Some(vs) = obj.get("versions") {
            match vs.as_array() {
                Some(arr) => {
                    for (i, item) in arr.iter().enumerate() {
                        match item.as_str() {
                            Some(v) => {
                                if !eng.versions.contains_key(v) {
                                    diags.push(Diag::err(
                                        Code::Name,
                                        format!("{path}.versions[{i}]"),
                                        format!("unknown version `{v}`"),
                                        "Call `orient` to see available versions.",
                                    ));
                                }
                            }
                            None => diags.push(Diag::err(
                                Code::Type,
                                format!("{path}.versions[{i}]"),
                                "version name must be a string",
                                "Provide version names as strings.",
                            )),
                        }
                    }
                }
                None => diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.versions"),
                    "`versions` must be an array of version names",
                    "Provide e.g. `[\"Budget\"]`.",
                )),
            }
        }
    }
    resolved
}

fn validate_run_args(ws: &Workspace, comp_type: &str, args: &J, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> J {
    let resolved = substitute_json(args, params, path, diags);
    let Some(obj) = resolved.as_object() else {
        diags.push(Diag::err(
            Code::Type,
            path,
            "run binding args must be an object",
            "Provide `{\"operator\": \"...\", \"args\": {...}}` (or flat operator arguments).",
        ));
        return resolved;
    };
    let Some(op) = obj.get("operator").and_then(|v| v.as_str()) else {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.operator"),
            "run binding requires `operator`",
            "Specify an operator name, e.g. `income_statement_v1` or `variance_explain_v1`.",
        ));
        return resolved;
    };
    if !OPERATORS.iter().any(|(n, _, _)| *n == op) {
        diags.push(Diag::err(
            Code::Name,
            format!("{path}.operator"),
            format!("unknown operator `{op}`"),
            "Call `tools` to list all supported operators.",
        ));
        return resolved;
    }
    // Never allow writing operators or `post: true` inside a view binding.
    let op_args_val = if let Some(inner) = obj.get("args") {
        inner.clone()
    } else {
        let mut flat = Map::new();
        for (k, v) in obj {
            if k != "operator" {
                flat.insert(k.clone(), v.clone());
            }
        }
        J::Object(flat)
    };
    let post_flag = op_args_val.get("post").and_then(|v| v.as_bool()).unwrap_or(false);
    if matches!(op, "plan_postings_v1" | "close_period_v1") || post_flag {
        diags.push(Diag::err(
            Code::Guard,
            format!("{path}.operator"),
            format!("operator `{op}` writes to the ledger and cannot be bound in a view"),
            "Bind only read-only operators in view components.",
        ));
        return resolved;
    }
    if comp_type == "statement" && !STATEMENT_OPERATORS.contains(&op) {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.operator"),
            format!("`statement` component cannot bind `{op}`"),
            format!("Use one of: {}.", STATEMENT_OPERATORS.join(", ")),
        ));
    }
    if comp_type == "waterfall" && !WATERFALL_OPERATORS.contains(&op) {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.operator"),
            format!("`waterfall` component cannot bind `{op}`"),
            format!("Use one of: {}.", WATERFALL_OPERATORS.join(", ")),
        ));
    }

    // Validate model references inside operator args.
    if let (Some(eng), Some(op_args)) = (ws.engine.as_ref(), op_args_val.as_object()) {
        if let Some(m) = op_args.get("measure").and_then(|v| v.as_str())
            && !eng.model.nodes.contains_key(m)
        {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.measure"),
                format!("unknown measure `{m}`"),
                "Call `orient` to see available measures.",
            ));
        }
        if let Some(d) = op_args.get("dim").and_then(|v| v.as_str())
            && eng.data.dim(d).is_none()
        {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.dim"),
                format!("unknown dimension `{d}`"),
                "Call `orient` to see available dimensions.",
            ));
        }
        for key in ["version", "left", "right"] {
            if let Some(v) = op_args.get(key).and_then(|x| x.as_str())
                && !eng.versions.contains_key(v)
            {
                diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.{key}"),
                    format!("unknown version `{v}`"),
                    "Call `orient` to see available versions.",
                ));
            }
        }
        if let Some(st) = op_args.get("statement").and_then(|v| v.as_str())
            && !eng.model.statements.contains_key(st)
        {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.statement"),
                format!("unknown statement `{st}`"),
                "Call `orient` to see available statements.",
            ));
        }
        let cal = eng.model.calendar();
        for key in ["period", "from", "to"] {
            if let Some(pk) = op_args.get(key).and_then(|x| x.as_str())
                && !cal.periods.iter().any(|p| p.key == pk)
            {
                diags.push(Diag::err(
                    Code::Domain,
                    format!("{path}.{key}"),
                    format!("unknown period `{pk}`"),
                    "Use a period key from the workspace calendar.",
                ));
            }
        }
        if let Some(bk) = op_args.get("book").and_then(|v| v.as_str())
            && !ws.ledger.books.is_empty()
            && !ws.ledger.books.contains_key(bk)
        {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.book"),
                format!("unknown book `{bk}`"),
                "Call `orient` to see available books.",
            ));
        }
    }
    // Canonicalize into `{operator, args}` for the resolved verb call.
    json!({"operator": op, "args": op_args_val})
}

fn validate_explain_args(ws: &Workspace, args: &J, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> J {
    let resolved = substitute_json(args, params, path, diags);
    let Some(obj) = resolved.as_object() else {
        diags.push(Diag::err(
            Code::Type,
            path,
            "explain binding args must be an object",
            "Provide `{\"measure\": \"...\", \"cell\": {...}}`.",
        ));
        return resolved;
    };
    check_allowed_keys(obj, &["measure", "cell", "version", "depth", "max_children"], path, diags);
    let Some(measure) = obj.get("measure").and_then(|v| v.as_str()) else {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.measure"),
            "explain binding requires `measure`",
            "Specify a measure name.",
        ));
        return resolved;
    };
    if let Some(eng) = ws.engine.as_ref() {
        if !eng.model.nodes.contains_key(measure) {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.measure"),
                format!("unknown measure `{measure}`"),
                "Call `orient` to see available measures.",
            ));
        }
        if let Some(v) = obj.get("version").and_then(|x| x.as_str())
            && !eng.versions.contains_key(v)
        {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.version"),
                format!("unknown version `{v}`"),
                "Call `orient` to see available versions.",
            ));
        }
        if let Some(cell) = obj.get("cell").and_then(|x| x.as_object()) {
            validate_cell_coords(eng, cell, &format!("{path}.cell"), diags);
        }
    }
    resolved
}

fn validate_cell_coords(eng: &Engine, cell: &Map<String, J>, path: &str, diags: &mut Vec<Diag>) {
    for (dim, val) in cell {
        let Some(d) = eng.data.dim(dim) else {
            diags.push(Diag::err(
                Code::Name,
                format!("{path}.{dim}"),
                format!("unknown dimension `{dim}`"),
                "Call `orient` to see available dimensions.",
            ));
            continue;
        };
        let Some(key) = val.as_str() else {
            diags.push(Diag::err(
                Code::Type,
                format!("{path}.{dim}"),
                "cell member key must be a string",
                "Provide a member key string.",
            ));
            continue;
        };
        if !d.members.iter().any(|m| m.key == key) && !d.levels.values().any(|l| l.values.iter().any(|v| v == key)) {
            diags.push(Diag::err(
                Code::Domain,
                format!("{path}.{dim}"),
                format!("unknown member `{key}` in dimension `{dim}`"),
                format!("Call `members` for `{dim}`."),
            ));
        }
    }
}

fn validate_write_args(ws: &Workspace, verb: &str, args: &J, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> (J, bool) {
    let resolved = substitute_json(args, params, path, diags);
    let mut renders_read_only = false;
    let Some(obj) = resolved.as_object() else {
        diags.push(Diag::err(
            Code::Type,
            path,
            format!("{verb} binding args must be an object"),
            "Provide `{\"version\": \"...\", \"input\": \"...\"}`.",
        ));
        return (resolved, renders_read_only);
    };
    for forbidden in FORBIDDEN_WRITE_ARGS {
        if obj.contains_key(*forbidden) {
            diags.push(Diag::err(
                Code::Guard,
                format!("{path}.{forbidden}"),
                format!("view spec cannot specify `{forbidden}` on a `{verb}` binding"),
                "A view spec cannot trigger writes, auto-commit, or pre-fill values. Remove this field.",
            ));
        }
    }
    let allowed: &[&str] = if verb == "hold" {
        &["version", "input", "cell"]
    } else {
        &["version", "input", "target", "cell", "mode", "by", "preview"]
    };
    for k in obj.keys() {
        if !allowed.contains(&k.as_str()) && !FORBIDDEN_WRITE_ARGS.contains(&k.as_str()) {
            let code = if is_forbidden_key(k) { Code::Guard } else { Code::Type };
            diags.push(Diag::err(
                code,
                format!("{path}.{k}"),
                format!("unknown or disallowed field `{k}` in `{verb}` binding"),
                format!("Allowed fields: {}.", allowed.join(", ")),
            ));
        }
    }
    let input = obj.get("input").or_else(|| obj.get("target")).and_then(|v| v.as_str());
    if input.is_none() {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.input"),
            format!("`{verb}` binding requires `input`"),
            "Specify the input measure name to edit.",
        ));
    }
    let version = obj.get("version").and_then(|v| v.as_str());
    if version.is_none() {
        diags.push(Diag::err(
            Code::Type,
            format!("{path}.version"),
            format!("`{verb}` binding requires `version`"),
            "Specify the target version (or a `$version` param).",
        ));
    }
    if let Some(eng) = ws.engine.as_ref() {
        if let Some(inp) = input {
            match eng.model.nodes.get(inp) {
                None => diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.input"),
                    format!("unknown input `{inp}`"),
                    "Call `orient` to see available inputs.",
                )),
                Some(ni) if !ni.is_input() => diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.input"),
                    format!("`{inp}` is not an input measure (write components can bind inputs only)"),
                    "Bind an input declared with `input` in the model.",
                )),
                Some(_) => {}
            }
        }
        if let Some(v) = version {
            match eng.versions.get(v) {
                None => diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.version"),
                    format!("unknown version `{v}`"),
                    "Call `orient` to see available versions.",
                )),
                Some(vi) if vi.locked || vi.kind == "actual" => {
                    renders_read_only = true;
                    diags.push(Diag::warn(
                        Code::Guard,
                        format!("{path}.version"),
                        format!("version `{v}` is locked or actuals; write component will render read-only"),
                        "Select an unlocked plan or scenario version to allow writes.",
                    ));
                }
                Some(_) => {}
            }
        }
        if let Some(cell) = obj.get("cell").and_then(|x| x.as_object()) {
            validate_cell_coords(eng, cell, &format!("{path}.cell"), diags);
        }
        if let Some(prev) = obj.get("preview") {
            match prev.as_array() {
                Some(arr) => {
                    for (i, item) in arr.iter().enumerate() {
                        match item.as_str() {
                            Some(m) if eng.model.nodes.contains_key(m) => {}
                            Some(m) => diags.push(Diag::err(
                                Code::Name,
                                format!("{path}.preview[{i}]"),
                                format!("unknown preview measure `{m}`"),
                                "Call `orient` to see available measures.",
                            )),
                            None => diags.push(Diag::err(
                                Code::Type,
                                format!("{path}.preview[{i}]"),
                                "preview measure name must be a string",
                                "Provide measure names as strings.",
                            )),
                        }
                    }
                }
                None => diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.preview"),
                    "`preview` must be an array of measure names",
                    "Provide e.g. `[\"Revenue\"]`.",
                )),
            }
        }
    }
    if let Some(by) = obj.get("by").and_then(|v| v.as_str()) {
        let valid = matches!(by, "even" | "days" | "current")
            || by.strip_prefix("version:").is_some_and(|v| !v.is_empty())
            || by.strip_prefix("weights:").is_some_and(|m| !m.is_empty());
        if !valid {
            diags.push(Diag::err(
                Code::Type,
                format!("{path}.by"),
                format!("unknown spread rule `{by}`"),
                "Use `even`, `days`, `current`, `version:<V>`, or `weights:<M>`.",
            ));
        }
    }
    (resolved, renders_read_only)
}

fn validate_simple_read_args(ws: &Workspace, verb: &str, args: &J, params: &BTreeMap<String, ParamDef>, path: &str, diags: &mut Vec<Diag>) -> J {
    let resolved = substitute_json(args, params, path, diags);
    let Some(obj) = resolved.as_object() else {
        diags.push(Diag::err(
            Code::Type,
            path,
            format!("{verb} binding args must be an object"),
            "Provide a JSON object of arguments.",
        ));
        return resolved;
    };
    match verb {
        "head" | "orient" => check_allowed_keys(obj, &[], path, diags),
        "runs" => {
            check_allowed_keys(obj, &["rule", "since", "until", "offset", "limit"], path, diags);
            if let Some(r) = obj.get("rule").and_then(|v| v.as_str())
                && !OPERATORS.iter().any(|(n, _, _)| *n == r)
                && r != "connect_sync"
            {
                diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.rule"),
                    format!("unknown operator rule `{r}`"),
                    "Call `tools` to list operator names.",
                ));
            }
        }
        "periods" => {
            check_allowed_keys(obj, &["book", "offset", "limit"], path, diags);
            if let Some(bk) = obj.get("book").and_then(|v| v.as_str())
                && !ws.ledger.books.is_empty()
                && !ws.ledger.books.contains_key(bk)
            {
                diags.push(Diag::err(
                    Code::Name,
                    format!("{path}.book"),
                    format!("unknown book `{bk}`"),
                    "Call `orient` to see available books.",
                ));
            }
        }
        "audit" => {
            check_allowed_keys(obj, &["action", "since", "until", "offset", "limit"], path, diags);
        }
        "detail" => {
            check_allowed_keys(obj, &["run_id", "offset", "limit"], path, diags);
            if obj.get("run_id").and_then(|v| v.as_str()).is_none() {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.run_id"),
                    "`detail` binding requires `run_id`",
                    "Provide a run_id string.",
                ));
            }
        }
        "lineage" => {
            check_allowed_keys(obj, &["run_id", "key"], path, diags);
            if obj.get("run_id").and_then(|v| v.as_str()).is_none() {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.run_id"),
                    "`lineage` binding requires `run_id`",
                    "Provide a run_id string.",
                ));
            }
        }
        "members" => {
            check_allowed_keys(obj, &["dim", "search", "offset", "limit"], path, diags);
            match obj.get("dim").and_then(|v| v.as_str()) {
                None => diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.dim"),
                    "`members` binding requires `dim`",
                    "Specify a dimension name.",
                )),
                Some(dn) => {
                    if let Some(eng) = ws.engine.as_ref()
                        && eng.data.dim(dn).is_none()
                    {
                        diags.push(Diag::err(
                            Code::Name,
                            format!("{path}.dim"),
                            format!("unknown dimension `{dn}`"),
                            "Call `orient` to see available dimensions.",
                        ));
                    }
                }
            }
        }
        "describe" => {
            check_allowed_keys(obj, &["name"], path, diags);
            if obj.get("name").and_then(|v| v.as_str()).is_none() {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{path}.name"),
                    "`describe` binding requires `name`",
                    "Specify a measure, dimension, or version name.",
                ));
            }
        }
        "diff" => {
            check_allowed_keys(obj, &["left", "right", "as_recorded_left", "as_recorded_right", "limit"], path, diags);
            if let Some(eng) = ws.engine.as_ref() {
                for key in ["left", "right"] {
                    if let Some(v) = obj.get(key).and_then(|x| x.as_str())
                        && !eng.versions.contains_key(v)
                    {
                        diags.push(Diag::err(
                            Code::Name,
                            format!("{path}.{key}"),
                            format!("unknown version `{v}`"),
                            "Call `orient` to see available versions.",
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    resolved
}

fn expected_verbs_for(comp_type: &str) -> &'static [&'static str] {
    match comp_type {
        "statement" | "waterfall" => &["run"],
        "query_grid" | "kpi" | "timeseries" | "scenario_compare" => &["query"],
        "lineage" => &["explain"],
        "run" => &["detail", "runs"],
        "runs" => &["runs"],
        "periods" => &["periods"],
        "audit" => &["audit"],
        "stamp" => &["head"],
        "input_grid" | "driver" => &["write", "hold"],
        _ => &[],
    }
}

/// Validate a declarative view spec against the schema and the workspace's loaded model.
pub fn check_view(ws: &Workspace, spec: &J, param_overrides: Option<&J>) -> J {
    check_view_with_mode(ws, spec, param_overrides, false)
}

/// Validate a declarative view spec, additionally marking write components read-only when
/// served from a `--read-only` agent (ui_components_spec §4.3, §8).
pub fn check_view_with_mode(ws: &Workspace, spec: &J, param_overrides: Option<&J>, read_only_server: bool) -> J {
    let mut diags: Vec<Diag> = Vec::new();
    let mut resolved_map: Map<String, J> = Map::new();
    let e = ws.engine.as_ref();

    let Some(root) = spec.as_object() else {
        diags.push(Diag::err(
            Code::Type,
            "$",
            "view spec must be a JSON object",
            "Provide an object with `ftern_view`, `title`, `layout`, and `components`.",
        ));
        return finish_check(diags, resolved_map, None, None, 0);
    };

    check_allowed_keys(root, &["ftern_view", "title", "description", "params", "layout", "components"], "$", &mut diags);

    let view_version = match root.get("ftern_view") {
        Some(J::String(v)) if v == VIEW_SPEC_VERSION => Some(v.clone()),
        Some(J::String(v)) => {
            diags.push(Diag::err(
                Code::Domain,
                "$.ftern_view",
                format!("unsupported ftern_view version `{v}` (expected \"{VIEW_SPEC_VERSION}\")"),
                format!("Set `\"ftern_view\": \"{VIEW_SPEC_VERSION}\"`."),
            ));
            Some(v.clone())
        }
        _ => {
            diags.push(Diag::err(
                Code::Type,
                "$.ftern_view",
                "`ftern_view` is required and must be \"1\"",
                format!("Add `\"ftern_view\": \"{VIEW_SPEC_VERSION}\"`."),
            ));
            None
        }
    };

    let title = match root.get("title") {
        Some(J::String(t)) if !t.trim().is_empty() => Some(t.clone()),
        _ => {
            diags.push(Diag::err(
                Code::Type,
                "$.title",
                "`title` is required and must be a non-empty plain-text string",
                "Add a short plain-text `title`.",
            ));
            None
        }
    };

    if let Some(desc) = root.get("description")
        && !desc.is_string()
    {
        diags.push(Diag::err(
            Code::Type,
            "$.description",
            "`description` must be a plain-text string",
            "Provide plain text or omit `description`.",
        ));
    }

    // Parse & validate params.
    let mut params: BTreeMap<String, ParamDef> = BTreeMap::new();
    if let Some(p_val) = root.get("params") {
        match p_val.as_array() {
            None => diags.push(Diag::err(
                Code::Type,
                "$.params",
                "`params` must be an array of parameter definitions",
                "Provide a JSON array or omit `params`.",
            )),
            Some(arr) => {
                for (i, item) in arr.iter().enumerate() {
                    let ppath = format!("$.params[{i}]");
                    let Some(pobj) = item.as_object() else {
                        diags.push(Diag::err(
                            Code::Type,
                            &ppath,
                            "each param must be an object",
                            "Provide `{name, kind, default?}`.",
                        ));
                        continue;
                    };
                    check_allowed_keys(pobj, &["name", "kind", "label", "default", "dimension", "values"], &ppath, &mut diags);
                    let name = match pobj.get("name").and_then(|v| v.as_str()) {
                        Some(n) if is_valid_ident(n) => {
                            if params.contains_key(n) {
                                diags.push(Diag::err(
                                    Code::Domain,
                                    format!("{ppath}.name"),
                                    format!("duplicate param name `{n}`"),
                                    "Use unique param names.",
                                ));
                            }
                            n.to_string()
                        }
                        _ => {
                            diags.push(Diag::err(
                                Code::Type,
                                format!("{ppath}.name"),
                                "param `name` must be a valid identifier [A-Za-z_][A-Za-z0-9_]*",
                                "Use a simple identifier such as `version` or `periods`.",
                            ));
                            continue;
                        }
                    };
                    let kind = match pobj.get("kind").and_then(|v| v.as_str()) {
                        Some(k) if PARAM_KINDS.contains(&k) => k.to_string(),
                        _ => {
                            diags.push(Diag::err(
                                Code::Type,
                                format!("{ppath}.kind"),
                                "param `kind` is required and must be a known param kind",
                                format!("Use one of: {}.", PARAM_KINDS.join(", ")),
                            ));
                            continue;
                        }
                    };
                    if let Some(lbl) = pobj.get("label")
                        && !lbl.is_string()
                    {
                        diags.push(Diag::err(
                            Code::Type,
                            format!("{ppath}.label"),
                            "param `label` must be a plain-text string",
                            "Use a plain string label.",
                        ));
                    }
                    let dim = pobj.get("dimension").and_then(|v| v.as_str()).map(String::from);
                    if kind == "member" {
                        match &dim {
                            None => diags.push(Diag::err(
                                Code::Type,
                                format!("{ppath}.dimension"),
                                "`member` param requires `dimension`",
                                "Specify the dimension name.",
                            )),
                            Some(dn) => {
                                if let Some(eng) = e
                                    && eng.data.dim(dn).is_none()
                                {
                                    diags.push(Diag::err(
                                        Code::Name,
                                        format!("{ppath}.dimension"),
                                        format!("unknown dimension `{dn}`"),
                                        "Call `orient` to see available dimensions.",
                                    ));
                                }
                            }
                        }
                    } else if pobj.contains_key("dimension") {
                        diags.push(Diag::err(
                            Code::Type,
                            format!("{ppath}.dimension"),
                            "`dimension` is only valid on `member` params",
                            "Remove `dimension` or set `kind` to `member`.",
                        ));
                    }
                    let mut enum_vals = Vec::new();
                    if kind == "enum" {
                        match pobj.get("values").and_then(|v| v.as_array()) {
                            Some(vs) if !vs.is_empty() && vs.iter().all(|x| x.is_string()) => {
                                enum_vals = vs.iter().filter_map(|x| x.as_str().map(String::from)).collect();
                            }
                            _ => diags.push(Diag::err(
                                Code::Type,
                                format!("{ppath}.values"),
                                "`enum` param requires a non-empty array of strings in `values`",
                                "Provide `\"values\": [...]`.",
                            )),
                        }
                    } else if pobj.contains_key("values") {
                        diags.push(Diag::err(
                            Code::Type,
                            format!("{ppath}.values"),
                            "`values` is only valid on `enum` params",
                            "Remove `values` or set `kind` to `enum`.",
                        ));
                    }
                    let effective_val = param_overrides
                        .and_then(|ov| ov.as_object())
                        .and_then(|m| m.get(&name))
                        .cloned()
                        .unwrap_or_else(|| pobj.get("default").cloned().unwrap_or(J::Null));
                    validate_param_value(&effective_val, &kind, dim.as_deref(), &enum_vals, e, &format!("{ppath}.default"), &mut diags);
                    params.insert(name, ParamDef { kind, value: effective_val });
                }
            }
        }
    }

    // Validate components.
    let components = match root.get("components").and_then(|v| v.as_object()) {
        Some(m) if !m.is_empty() => m,
        _ => {
            diags.push(Diag::err(
                Code::Type,
                "$.components",
                "`components` is required and must be a non-empty object",
                "Map component ids to component definitions.",
            ));
            return finish_check(diags, resolved_map, view_version, title, 0);
        }
    };

    // Validate layout references.
    let mut laid_out: BTreeSet<String> = BTreeSet::new();
    match root.get("layout").and_then(|v| v.as_array()) {
        Some(rows) if !rows.is_empty() => {
            for (r, row) in rows.iter().enumerate() {
                match row.as_array() {
                    Some(ids) if !ids.is_empty() => {
                        for (c, id_val) in ids.iter().enumerate() {
                            match id_val.as_str() {
                                Some(id) => {
                                    if !components.contains_key(id) {
                                        diags.push(Diag::err(
                                            Code::Name,
                                            format!("$.layout[{r}][{c}]"),
                                            format!("layout references unknown component `{id}`"),
                                            "Add this component to `components` or fix the id.",
                                        ));
                                    } else {
                                        laid_out.insert(id.to_string());
                                    }
                                }
                                None => diags.push(Diag::err(
                                    Code::Type,
                                    format!("$.layout[{r}][{c}]"),
                                    "layout entries must be component id strings",
                                    "Use string component ids.",
                                )),
                            }
                        }
                    }
                    _ => diags.push(Diag::err(
                        Code::Type,
                        format!("$.layout[{r}]"),
                        "each layout row must be a non-empty array of component ids",
                        "Provide e.g. `[\"kpi_rev\", \"kpi_arr\"]`.",
                    )),
                }
            }
        }
        _ => diags.push(Diag::err(
            Code::Type,
            "$.layout",
            "`layout` is required and must be a non-empty array of rows",
            "Provide `layout` as rows of component ids, e.g. `[[\"grid\"]]`.",
        )),
    }

    // Iterate components deterministically by id.
    let mut comp_ids: Vec<&String> = components.keys().collect();
    comp_ids.sort();
    for id in &comp_ids {
        if !laid_out.contains(*id) {
            diags.push(Diag::warn(
                Code::Domain,
                format!("$.components.{id}"),
                format!("component `{id}` is not referenced in `layout`"),
                "Add the component id to `layout` or remove the unused component.",
            ));
        }
        let cpath = format!("$.components.{id}");
        let Some(cobj) = components[*id].as_object() else {
            diags.push(Diag::err(
                Code::Type,
                &cpath,
                "component definition must be an object",
                "Provide `{type, bind}`.",
            ));
            continue;
        };
        check_allowed_keys(
            cobj,
            &["type", "title", "notes", "bind", "query", "drill", "scale", "sign_style", "preview", "hold"],
            &cpath,
            &mut diags,
        );
        let Some(ctype) = cobj.get("type").and_then(|v| v.as_str()) else {
            diags.push(Diag::err(
                Code::Type,
                format!("{cpath}.type"),
                "component `type` is required",
                format!("Use a display or write component type ({}).", DISPLAY_TYPES.join(", ")),
            ));
            continue;
        };
        let is_display = DISPLAY_TYPES.contains(&ctype);
        let is_write = WRITE_TYPES.contains(&ctype);
        if !is_display && !is_write {
            diags.push(Diag::err(
                Code::Type,
                format!("{cpath}.type"),
                format!("unknown component type `{ctype}`"),
                format!(
                    "Use a valid type: display ({}) or write ({}).",
                    DISPLAY_TYPES.join(", "),
                    WRITE_TYPES.join(", ")
                ),
            ));
            continue;
        }
        for txt_field in ["title", "notes"] {
            if let Some(v) = cobj.get(txt_field)
                && !v.is_string()
            {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{cpath}.{txt_field}"),
                    format!("`{txt_field}` must be a plain-text string"),
                    "Provide plain text.",
                ));
            }
        }
        if let Some(drill) = cobj.get("drill")
            && !drill.is_boolean()
        {
            diags.push(Diag::err(
                Code::Type,
                format!("{cpath}.drill"),
                "`drill` must be a boolean",
                "Use true or false.",
            ));
        }
        if let Some(hold) = cobj.get("hold") {
            if !is_write {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{cpath}.hold"),
                    "`hold` is only valid on write components",
                    "Remove `hold` from display components.",
                ));
            } else if !hold.is_boolean() {
                diags.push(Diag::err(Code::Type, format!("{cpath}.hold"), "`hold` must be a boolean", "Use true or false."));
            }
        }
        if let Some(prev) = cobj.get("preview") {
            if !is_write {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{cpath}.preview"),
                    "`preview` is only valid on write components",
                    "Remove `preview` from display components.",
                ));
            } else {
                match prev.as_array() {
                    Some(arr) => {
                        for (i, item) in arr.iter().enumerate() {
                            match item.as_str() {
                                Some(m) => {
                                    if let Some(eng) = e
                                        && !eng.model.nodes.contains_key(m)
                                    {
                                        diags.push(Diag::err(
                                            Code::Name,
                                            format!("{cpath}.preview[{i}]"),
                                            format!("unknown preview measure `{m}`"),
                                            "Call `orient` to see available measures.",
                                        ));
                                    }
                                }
                                None => diags.push(Diag::err(
                                    Code::Type,
                                    format!("{cpath}.preview[{i}]"),
                                    "preview measure name must be a string",
                                    "Provide measure names as strings.",
                                )),
                            }
                        }
                    }
                    None => diags.push(Diag::err(
                        Code::Type,
                        format!("{cpath}.preview"),
                        "`preview` must be an array of measure names",
                        "Provide e.g. `[\"Revenue\"]`.",
                    )),
                }
            }
        }
        if let Some(sc) = cobj.get("scale")
            && !sc.as_str().is_some_and(|s| SCALE_VALUES.contains(&s))
        {
            diags.push(Diag::err(
                Code::Domain,
                format!("{cpath}.scale"),
                "invalid `scale` value",
                format!("Use one of: {}.", SCALE_VALUES.join(", ")),
            ));
        }
        if let Some(ss) = cobj.get("sign_style")
            && !ss.as_str().is_some_and(|s| SIGN_STYLES.contains(&s))
        {
            diags.push(Diag::err(
                Code::Domain,
                format!("{cpath}.sign_style"),
                "invalid `sign_style` value",
                format!("Use one of: {}.", SIGN_STYLES.join(", ")),
            ));
        }

        // Stamp defaults its binding to `head` when omitted.
        let default_stamp_bind = json!({"verb": "head", "args": {}});
        let bind_val = match cobj.get("bind") {
            Some(v) => v,
            None if ctype == "stamp" => &default_stamp_bind,
            None => {
                diags.push(Diag::err(
                    Code::Type,
                    format!("{cpath}.bind"),
                    "component requires a `bind` object",
                    "Add `\"bind\": {\"verb\": \"...\", \"args\": {...}}`.",
                ));
                continue;
            }
        };
        let Some(bobj) = bind_val.as_object() else {
            diags.push(Diag::err(
                Code::Type,
                format!("{cpath}.bind"),
                "`bind` must be an object with `verb` and `args`",
                "Provide `{\"verb\": \"...\", \"args\": {...}}`.",
            ));
            continue;
        };
        check_allowed_keys(bobj, &["verb", "args"], &format!("{cpath}.bind"), &mut diags);
        let Some(verb) = bobj.get("verb").and_then(|v| v.as_str()) else {
            diags.push(Diag::err(
                Code::Type,
                format!("{cpath}.bind.verb"),
                "`bind.verb` is required",
                "Specify a bindable ftern verb.",
            ));
            continue;
        };
        let bargs = bobj.get("args").cloned().unwrap_or_else(|| json!({}));

        // Enforce verb security policy (ui_components_spec §3, §8).
        let is_read_verb = BINDABLE_READ_VERBS.contains(&verb);
        let is_write_verb = BINDABLE_WRITE_VERBS.contains(&verb);
        if !is_read_verb && !is_write_verb {
            diags.push(Diag::err(
                Code::Guard,
                format!("{cpath}.bind.verb"),
                format!("verb `{verb}` is not bindable in a view spec"),
                format!(
                    "Use a typed view verb: read ({}) or write ({}, write components only).",
                    BINDABLE_READ_VERBS.join(", "),
                    BINDABLE_WRITE_VERBS.join(", ")
                ),
            ));
            continue;
        }
        if is_display && is_write_verb {
            diags.push(Diag::err(
                Code::Guard,
                format!("{cpath}.bind.verb"),
                format!("display component `{ctype}` cannot bind write verb `{verb}`"),
                "Display components may bind read verbs only. Use `input_grid` or `driver` for writes.",
            ));
            continue;
        }
        let allowed_for_type = expected_verbs_for(ctype);
        if !allowed_for_type.contains(&verb) {
            diags.push(Diag::err(
                Code::Type,
                format!("{cpath}.bind.verb"),
                format!("component type `{ctype}` expects verb {}, not `{verb}`", allowed_for_type.join(" or ")),
                format!("Change `bind.verb` to {}.", allowed_for_type.join(" or ")),
            ));
            continue;
        }

        let bpath = format!("{cpath}.bind.args");
        if is_write {
            let (mut resolved_write, mut read_only) = validate_write_args(ws, verb, &bargs, &params, &bpath, &mut diags);
            if let Some(prev) = cobj.get("preview")
                && let Some(rw_obj) = resolved_write.as_object_mut()
                && !rw_obj.contains_key("preview")
            {
                rw_obj.insert("preview".into(), prev.clone());
            }
            if read_only_server && !read_only {
                read_only = true;
                diags.push(Diag::warn(
                    Code::Guard,
                    format!("{cpath}.bind"),
                    "server is read-only; write component will render read-only",
                    "Start the server without `--read-only` to allow writes.",
                ));
            }
            let mut resolved_query: Option<J> = None;
            if let Some(qbind) = cobj.get("query") {
                if let Some(qobj) = qbind.as_object() {
                    check_allowed_keys(qobj, &["verb", "args"], &format!("{cpath}.query"), &mut diags);
                    if qobj.get("verb").and_then(|v| v.as_str()) != Some("query") {
                        diags.push(Diag::err(
                            Code::Guard,
                            format!("{cpath}.query.verb"),
                            "component `query` binding must use verb `query`",
                            "Set `\"verb\": \"query\"`.",
                        ));
                    } else {
                        let qa = qobj.get("args").cloned().unwrap_or_else(|| json!({}));
                        resolved_query = Some(validate_query_args(ws, &qa, &params, &format!("{cpath}.query.args"), &mut diags));
                    }
                } else {
                    diags.push(Diag::err(
                        Code::Type,
                        format!("{cpath}.query"),
                        "`query` must be a `{verb: \"query\", args: {...}}` binding object",
                        "Provide a query binding or omit `query` to derive it from the input.",
                    ));
                }
            } else if let (Some(eng), Some(inp), Some(ver)) = (
                e,
                resolved_write.get("input").or_else(|| resolved_write.get("target")).and_then(|v| v.as_str()),
                resolved_write.get("version").and_then(|v| v.as_str()),
            ) && let Some(ni) = eng.model.nodes.get(inp)
            {
                // Auto-derive a display query for the bound input when `query` is omitted.
                let dims: Vec<String> = ni.ty.shape.keys().cloned().collect();
                let mut q = format!("query {inp}");
                if !dims.is_empty() {
                    q.push_str(" by ");
                    q.push_str(&dims.join(", "));
                }
                if let Some(cell) = resolved_write.get("cell").and_then(|x| x.as_object())
                    && !cell.is_empty()
                {
                    let conds: Vec<String> = cell
                        .iter()
                        .filter_map(|(d, v)| {
                            let s = v.as_str()?;
                            if eng.data.dim(d).is_some_and(|dm| dm.is_time) {
                                Some(format!("{d} = {}", format_period_lit(s)))
                            } else {
                                Some(format!("{d} = {}", quote_tern_string(s)))
                            }
                        })
                        .collect();
                    if !conds.is_empty() {
                        q.push_str(" where ");
                        q.push_str(&conds.join(" and "));
                    }
                }
                resolved_query = Some(json!({"query": q, "versions": [ver]}));
            }
            resolved_map.insert(
                (*id).clone(),
                json!({
                    "type": ctype,
                    "verb": verb,
                    "args": resolved_write,
                    "query": resolved_query,
                    "read_only": read_only,
                }),
            );
        } else {
            let resolved_args = match verb {
                "query" => validate_query_args(ws, &bargs, &params, &bpath, &mut diags),
                "run" => validate_run_args(ws, ctype, &bargs, &params, &bpath, &mut diags),
                "explain" => validate_explain_args(ws, &bargs, &params, &bpath, &mut diags),
                _ => validate_simple_read_args(ws, verb, &bargs, &params, &bpath, &mut diags),
            };
            resolved_map.insert(
                (*id).clone(),
                json!({
                    "type": ctype,
                    "verb": verb,
                    "args": resolved_args,
                }),
            );
        }
    }

    finish_check(diags, resolved_map, view_version, title, components.len())
}

fn finish_check(diags: Vec<Diag>, resolved: Map<String, J>, view_version: Option<String>, title: Option<String>, components: usize) -> J {
    let errors = diags.iter().filter(|d| d.severity == "error").count();
    let warnings = diags.iter().filter(|d| d.severity == "warning").count();
    json!({
        "summary": {
            "valid": errors == 0,
            "errors": errors,
            "warnings": warnings,
            "components": components,
            "view_version": view_version,
            "title": title,
        },
        "diagnostics": diags.iter().map(Diag::to_json).collect::<Vec<_>>(),
        "resolved": J::Object(resolved),
    })
}

/// Generate the canonical JSON Schema (`ftern-view.schema.json`) directly from the validator's
/// constants (ui_components_spec §9).
pub fn view_json_schema() -> J {
    let all_types: Vec<&str> = DISPLAY_TYPES.iter().chain(WRITE_TYPES.iter()).copied().collect();
    let all_verbs: Vec<&str> = BINDABLE_READ_VERBS.iter().chain(BINDABLE_WRITE_VERBS.iter()).copied().collect();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://ftern.dev/schemas/ftern-view.schema.json",
        "title": "ftern View Spec",
        "description": "Declarative, script-free JSON view specification validated by `view_check`.",
        "type": "object",
        "additionalProperties": false,
        "required": ["ftern_view", "title", "layout", "components"],
        "properties": {
            "ftern_view": {
                "type": "string",
                "const": VIEW_SPEC_VERSION,
                "description": "View specification version."
            },
            "title": {
                "type": "string",
                "minLength": 1,
                "description": "Plain-text title of the view."
            },
            "description": {
                "type": "string",
                "description": "Optional plain-text description."
            },
            "params": {
                "type": "array",
                "items": {"$ref": "#/$defs/param"},
                "description": "Typed filter and selector parameters referenced via `$name`, `$name.from`, `$name.to`."
            },
            "layout": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "array",
                    "minItems": 1,
                    "items": {"type": "string", "minLength": 1}
                },
                "description": "Rows of component ids."
            },
            "components": {
                "type": "object",
                "minProperties": 1,
                "additionalProperties": {"$ref": "#/$defs/component"},
                "description": "Component definitions keyed by component id."
            }
        },
        "$defs": {
            "param": {
                "type": "object",
                "additionalProperties": false,
                "required": ["name", "kind"],
                "properties": {
                    "name": {"type": "string", "pattern": "^[A-Za-z_][A-Za-z0-9_]*$"},
                    "kind": {"type": "string", "enum": PARAM_KINDS},
                    "label": {"type": "string"},
                    "default": {},
                    "dimension": {"type": "string"},
                    "values": {"type": "array", "minItems": 1, "items": {"type": "string"}}
                }
            },
            "binding": {
                "type": "object",
                "additionalProperties": false,
                "required": ["verb"],
                "properties": {
                    "verb": {"type": "string", "enum": all_verbs},
                    "args": {"type": "object"}
                }
            },
            "component": {
                "type": "object",
                "additionalProperties": false,
                "required": ["type"],
                "properties": {
                    "type": {"type": "string", "enum": all_types},
                    "title": {"type": "string"},
                    "notes": {"type": "string"},
                    "bind": {"$ref": "#/$defs/binding"},
                    "query": {"$ref": "#/$defs/binding"},
                    "drill": {"type": "boolean"},
                    "scale": {"type": "string", "enum": SCALE_VALUES},
                    "sign_style": {"type": "string", "enum": SIGN_STYLES},
                    "preview": {"type": "array", "items": {"type": "string"}},
                    "hold": {"type": "boolean"}
                }
            }
        }
    })
}

//! JSON Schemas for the verbs' arguments (spec 15 §2, §5): what `tools/list` and `tools`
//! advertise, so a client knows each argument's name, type and enum before its first call.
//!
//! The schemas describe the arguments `Agent::dispatch` reads; they do not replace its checks
//! (a missing argument is still a structured `FTERN_TYPE` error). Every verb carries one
//! example that runs on the `saas` starter template; crates/ftern-agent/tests/schema.rs
//! runs them all. The schemas are static: they hold no workspace data.

use ftern::OPERATORS;
use serde_json::{Value as J, json};

/// A JSON Schema object with properties, required names and one example.
fn obj(props: J, required: &[&str], example: J) -> J {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        // Some verbs take aliases or optional extras (for example `target` for `input`).
        "additionalProperties": true,
        "examples": [example],
    })
}

fn cell() -> J {
    json!({"type": "object", "additionalProperties": {"type": "string"},
           "description": "Dimension name -> member key, e.g. {\"Product\": \"Core\", \"Time\": \"2026-01\"}."})
}

fn amount() -> J {
    json!({"type": ["string", "integer"],
           "description": "An exact decimal as a string (\"120\", \"12.50\", \"12.50 USD\") or an exact 64-bit integer. Fractional, scientific-notation, and >64-bit JSON numbers are refused."})
}

const QUERY_SYNTAX: &str = "Tern query (not SQL): `query <expr> [as Name], ... [by Dim[.Level], ...] [where Dim = Dim.Member and Time = @2026-01 | Time in @FY26 | Time in (@2026-01, @2026-02)] [order by ...] [limit n]`. \
Examples: `query Revenue by Product where Time = @FY26`; `query Revenue, Payroll by Product, Time where Time in @FY26.Q2`; `query sum(Revenue over Product) as R by Time`.";

/// The argument schema of a verb. `None` for an unknown verb.
pub fn input_schema(verb: &str) -> Option<J> {
    let operators: Vec<&str> = OPERATORS.iter().map(|o| o.0).collect();
    Some(match verb {
        "orient" | "verify" | "head" | "tools" => obj(json!({}), &[], json!({})),
        "describe" => obj(
            json!({"name": {"type": "string", "description": "A measure, input, metric, dimension or version name."}}),
            &["name"],
            json!({"name": "Revenue"}),
        ),
        "diff" => obj(
            json!({
                "left": {"type": "string", "description": "Left version name (delta = left - right)."},
                "right": {"type": "string", "description": "Right version name (defaults to left when comparing as_recorded instants)."},
                "as_recorded_left": {"type": "string", "description": "Optional UTC ISO-8601 instant for the left side."},
                "as_recorded_right": {"type": "string", "description": "Optional UTC ISO-8601 instant for the right side."},
                "limit": {"type": "integer", "description": "Maximum rows returned per section (default 100)."}
            }),
            &["left"],
            json!({"left": "Fcst", "right": "Budget"}),
        ),
        "members" => obj(
            json!({
                "dim": {"type": "string", "description": "Dimension name."},
                "search": {"type": "string", "description": "Case-insensitive substring of key or name."},
                "offset": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500},
            }),
            &["dim"],
            json!({"dim": "Product", "search": "co"}),
        ),
        "query" => obj(
            json!({
                "query": {"type": "string", "description": QUERY_SYNTAX},
                "versions": {"type": "array", "items": {"type": "string"}, "description": "Versions to read, e.g. [\"Budget\", \"Actual\"]. Default: the model's default version."},
                "as_recorded": {"type": "string", "description": "Read the workspace as recorded at this instant (RFC 3339)."},
                "page_rows": {"type": "integer", "minimum": 1},
            }),
            &["query"],
            json!({"query": "query Revenue by Product where Time = @FY26", "versions": ["Budget"]}),
        ),
        "explain" => obj(
            json!({
                "measure": {"type": "string"},
                "cell": cell(),
                "version": {"type": "string"},
                "depth": {"type": "integer", "minimum": 0, "description": "Default 2."},
                "max_children": {"type": "integer", "minimum": 1, "description": "Default 10."},
            }),
            &["measure"],
            json!({"measure": "Revenue", "version": "Budget", "cell": {"Product": "Core", "Time": "2026-01"}}),
        ),
        "run" => obj(
            json!({
                "operator": {"type": "string", "enum": operators,
                             "description": "The operator. Call ftern_tools for each operator's identity and an example of its args."},
                "args": {"type": "object", "description": "The operator's arguments, e.g. {\"book\": \"mgmt\", \"period\": \"2026-12\", \"version\": \"Budget\"}."},
            }),
            &["operator"],
            json!({"operator": "plan_postings_v1", "args": {"version": "Budget", "book": "mgmt"}}),
        ),
        "detail" => obj(
            json!({
                "run_id": {"type": "string", "description": "The run_id from a run's cite."},
                "offset": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 1000},
            }),
            &["run_id"],
            json!({"run_id": "<run_id from ftern_run>", "limit": 50}),
        ),
        "lineage" => obj(
            json!({
                "run_id": {"type": "string"},
                "key": {"type": "string", "description": "Only the lineage of this output key."},
            }),
            &["run_id"],
            json!({"run_id": "<run_id from ftern_run>"}),
        ),
        "runs" => obj(
            json!({
                "rule": {"type": "string", "description": "Optional operator rule filter, e.g. income_statement_v1."},
                "since": {"type": "string", "description": "Optional lower bound timestamp (RFC 3339)."},
                "until": {"type": "string", "description": "Optional upper bound timestamp (RFC 3339)."},
                "offset": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500},
            }),
            &[],
            json!({"limit": 20}),
        ),
        "periods" => obj(
            json!({
                "book": {"type": "string", "description": "Optional ledger book filter, e.g. mgmt."},
                "offset": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500},
            }),
            &[],
            json!({"limit": 24}),
        ),
        "audit" => obj(
            json!({
                "action": {"type": "string", "description": "Optional audit action filter, e.g. write_input or post_journal."},
                "since": {"type": "string", "description": "Optional lower bound timestamp (RFC 3339)."},
                "until": {"type": "string", "description": "Optional upper bound timestamp (RFC 3339)."},
                "offset": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500},
            }),
            &[],
            json!({"limit": 20}),
        ),
        "view_check" | "view" => obj(
            json!({
                "spec": {"type": "object", "description": "A declarative ftern view spec (ftern_view: \"1\")."},
                "params": {"type": "object", "description": "Optional parameter value overrides to resolve against."},
            }),
            &["spec"],
            json!({
                "spec": {
                    "ftern_view": "1",
                    "title": "Revenue review",
                    "params": [{"name": "version", "kind": "version", "default": "Budget"}],
                    "layout": [["grid"]],
                    "components": {
                        "grid": {"type": "query_grid", "bind": {"verb": "query", "args": {"query": "query Revenue by Product, Time", "versions": ["$version"]}}}
                    }
                }
            }),
        ),
        "write" => {
            let one = json!({
                "version": {"type": "string"},
                "input": {"type": "string", "description": "The input to write (alias: target)."},
                "cell": cell(),
                "value": amount(),
                "mode": {"type": "string", "enum": ["set", "spread", "adjust", "clear", "breakback"], "description": "Default set."},
                "by": {"type": "string", "description": "Spread rule: even (default), days, current, version:<Version>, weights:<measure>."},
                "via": {"type": "string", "description": "breakback: the input to change to hit the target."},
                "dry_run": {"type": "boolean", "description": "Preview only; nothing is written. Use it first."},
                "preview": {"type": "array", "items": {"type": "string"}, "description": "Measures to show before and after."},
            });
            let mut props = one.clone();
            props["cells"] = json!({"type": "array", "items": {"type": "object", "properties": one},
                                    "description": "A batch written all or none. Each item takes the single-write fields; missing ones fall back to the top level."});
            props["reason"] = json!({"type": "string", "description": "Recorded in the audit log."});
            props["if_seq"] = json!({"type": "integer", "description": "Fail with FTERN_CONFLICT unless the audit sequence (ftern_head) is still this."});
            obj(
                props,
                &[],
                json!({"version": "Budget", "input": "Seats", "cell": {"Product": "Core", "Time": "2026-01"}, "value": "120", "mode": "set", "dry_run": true}),
            )
        }
        "hold" => obj(
            json!({"version": {"type": "string"}, "input": {"type": "string"}, "cell": cell(),
                   "held": {"type": "boolean", "description": "Default true; false releases."}}),
            &["version", "input"],
            json!({"version": "Budget", "input": "Seats", "cell": {"Product": "Core", "Time": "2026-02"}, "held": true}),
        ),
        "post" => obj(
            json!({
                "entries": {"type": "array", "description": "Journal entries, posted all or none. Each one balances.",
                    "items": {"type": "object", "required": ["book", "entity", "period", "currency", "lines"], "properties": {
                        "book": {"type": "string"}, "entity": {"type": "string"}, "period": {"type": "string", "description": "e.g. 2026-01"},
                        "currency": {"type": "string"}, "date": {"type": "string"}, "memo": {"type": "string"},
                        "lines": {"type": "array", "items": {"type": "object", "required": ["account"], "properties": {
                            "account": {"type": "string"}, "debit": amount(), "credit": amount(),
                            "dims": {"type": "object", "additionalProperties": {"type": "string"}}, "memo": {"type": "string"}}}}}}},
                "dry_run": {"type": "boolean", "description": "Validate only; nothing is posted."},
            }),
            &["entries"],
            json!({"entries": [{"book": "mgmt", "entity": "US", "period": "2026-01", "currency": "USD",
                                "lines": [{"account": "1000", "debit": "100.00"}, {"account": "3000", "credit": "100.00"}]}],
                   "dry_run": true}),
        ),
        "version" => obj(
            json!({
                "action": {"type": "string", "enum": ["create", "lock"]},
                "name": {"type": "string"},
                "kind": {"type": "string", "description": "create: the version kind, default scenario."},
                "parent": {"type": "string", "description": "create: the version it inherits from."},
            }),
            &["action", "name"],
            json!({"action": "create", "name": "Downside", "kind": "scenario", "parent": "Budget"}),
        ),
        "model_check" | "model_apply" => obj(
            json!({"files": {"type": "array", "description": "The model's Tern source files.",
                "items": {"type": "object", "required": ["path", "content"],
                          "properties": {"path": {"type": "string"}, "content": {"type": "string"}}}}}),
            &["files"],
            json!({"files": [{"path": "model.tern", "content": "<the full Tern source of model.tern>"}]}),
        ),
        "function" => obj(
            json!({
                "action": {"type": "string", "enum": ["list", "check", "test", "define", "remove"]},
                "source": {"type": "string", "description": "check, define (after check) and test: one pure `fn` declaration in Tern."},
                "call": {"type": "string", "description": "test: a call to evaluate, e.g. my_fn(Revenue)."},
                "version": {"type": "string", "description": "test: the version to evaluate in."},
                "name": {"type": "string", "description": "remove: the function name."},
                "description": {"type": "string", "description": "define: what the function is for."},
                "builtins": {"type": "boolean", "description": "list: include the standard library."},
            }),
            &["action"],
            json!({"action": "list", "builtins": false}),
        ),
        "data" => obj(
            json!({
                "kind": {"type": "string", "enum": ["members", "relation", "rates", "ownership", "account_map", "trial_balance", "period_status"]},
                "dim": {"type": "string", "description": "members: the dimension."},
                "members": {"type": "array", "description": "members: [{key, name, attrs}]."},
                "relation": {"type": "string", "description": "relation: the relation name."},
                "rows": {"type": "array", "description": "relation: [{fields}]; account_map: [{book, source, account}]; trial_balance: [{period, account, balance}]."},
                "rates": {"type": "array", "description": "rates: FX rate rows."},
                "edges": {"type": "array", "description": "ownership: ownership edges."},
                "book": {"type": "string", "description": "trial_balance and period_status: the book."},
                "suspense": {"type": "string", "description": "trial_balance: the suspense account."},
                "period": {"type": "string", "description": "period_status: e.g. 2026-01."},
                "status": {"type": "string", "enum": ["open", "soft_closed", "hard_closed"]},
            }),
            &["kind"],
            json!({"kind": "period_status", "book": "mgmt", "period": "2026-01", "status": "soft_closed"}),
        ),
        "sql" => obj(
            json!({
                "sql": {"type": "string", "description": "One read-only SELECT over the ftern schema (guarded: no DDL, DML, files or URLs)."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 10000, "description": "Default 200."},
            }),
            &["sql"],
            json!({"sql": "SELECT count(*) AS n FROM ftern.input_cell"}),
        ),
        _ => return None,
    })
}

/// A tool description for MCP: the verb's purpose, then a worked example of its arguments.
/// `run` also names every operator, so a client sees them without calling `tools` first.
pub fn tool_description(verb: &str, desc: &str, schema: &J) -> String {
    let mut out = desc.to_string();
    match verb {
        "run" => {
            out.push_str(" Operators: ");
            out.push_str(&OPERATORS.iter().map(|o| o.0).collect::<Vec<_>>().join(", "));
            out.push('.');
        }
        "query" => out.push_str(" The query is Tern, not SQL (syntax in the `query` property)."),
        _ => {}
    }
    if let Some(ex) = schema["examples"].get(0).filter(|e| e.as_object().is_some_and(|m| !m.is_empty())) {
        out.push_str(" Example arguments: ");
        out.push_str(&ex.to_string());
    }
    out
}

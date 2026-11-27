//! Agent interface: envelopes, read-only enforcement, guarded SQL, model check/apply.

use ftern::{Workspace, read_model_dir};
use ftern_agent::Agent;
use serde_json::json;

fn model_files() -> serde_json::Value {
    let files = read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/three_statement")).unwrap();
    json!(files.iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>())
}

#[test]
fn check_apply_query_and_errors() {
    let mut a = Agent::new(Workspace::memory().unwrap(), false);
    assert_eq!(a.call("orient", &json!({}))["ok"], true);
    // model_apply without a check is refused.
    let r = a.call("model_apply", &json!({"files": model_files()}));
    assert_eq!(r["error"]["code"], "FTERN_GUARD");
    let r = a.call("model_check", &json!({"files": model_files()}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["summary"]["evaluates"], true, "{r}");
    assert_eq!(a.call("model_apply", &json!({"files": model_files()}))["ok"], true);
    let w = a.call(
        "write",
        &json!({"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "10"}),
    );
    assert_eq!(w["ok"], true, "{w}");
    let w = a.call("write", &json!({"version": "Fcst", "input": "Seats", "cell": {"Product": "Core", "Time": "@FY26.Q2"}, "value": "300", "mode": "spread", "dry_run": true, "preview": ["Revenue"]}));
    assert_eq!(w["summary"]["committed"], false, "{w}");
    let q = a.call(
        "query",
        &json!({"query": "query Revenue by Product where Time = @2026-04", "versions": ["Fcst"]}),
    );
    assert_eq!(q["ok"], true, "{q}");
    // A type error in a query comes back as a structured error with a fix.
    let bad = a.call("query", &json!({"query": "query Revenue - Payroll"}));
    assert_eq!(bad["error"]["code"], "FTERN_REPLICATE", "{bad}");
    assert!(bad["error"]["fix"].is_string());
    let post = a.call("post", &json!({"entries": [{"book": "mgmt", "entity": "US", "period": "2026-01", "currency": "USD", "lines": [{"account": "1000", "debit": "5.00"}, {"account": "4000", "credit": "4.00"}]}]}));
    assert_eq!(post["error"]["code"], "FTERN_UNBALANCED");
    let tools = a.call("tools", &json!({}));
    assert!(tools["operators"].as_array().unwrap().len() >= 20);
    let sql = a.call("sql", &json!({"sql": "SELECT count(*) AS n FROM ftern.input_cell"}));
    assert_eq!(sql["ok"], true, "{sql}");
    let attack = a.call("sql", &json!({"sql": "SELECT * FROM read_csv('/etc/passwd')"}));
    assert_eq!(attack["error"]["code"], "FTERN_GUARD");
}

#[test]
fn read_only_server_cannot_write() {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/three_statement")).unwrap())
        .unwrap();
    let mut a = Agent::new(ws, true);
    let w = a.call(
        "write",
        &json!({"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "10"}),
    );
    assert_eq!(w["error"]["code"], "FTERN_GUARD");
    let dry = a.call(
        "write",
        &json!({"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "10", "dry_run": true}),
    );
    assert_eq!(dry["ok"], true, "{dry}");
    for (verb, args) in [
        ("version", json!({"action": "lock", "name": "Budget"})),
        ("data", json!({"kind": "rates", "rates": []})),
        ("hold", json!({"version": "Fcst", "input": "Seats", "cell": {}})),
        ("run", json!({"operator": "plan_postings_v1", "args": {"version": "Fcst", "book": "mgmt"}})),
        (
            "run",
            json!({"operator": "close_period_v1", "args": {"book": "mgmt", "entity": "US", "period": "2026-01", "post": true}}),
        ),
    ] {
        assert_eq!(a.call(verb, &args)["error"]["code"], "FTERN_GUARD", "{verb}");
    }
    let mut msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let list = ftern_agent::mcp::handle(&mut a, &msg).unwrap();
    let names: Vec<String> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(!names.contains(&"ftern_model_apply".to_string()));
    msg = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "ftern_orient", "arguments": {}}});
    let r = ftern_agent::mcp::handle(&mut a, &msg).unwrap();
    assert_eq!(r["result"]["isError"], false);
}

/// An agent can edit a model loaded from a template: `model_check` of the loaded model
/// evaluates on its scratch copy, so `model_apply` accepts it. Every template ships
/// `functions.tern`; re-storing its sources used to declare each fn twice.
#[test]
fn model_check_and_apply_work_on_a_loaded_template() {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == "saas").unwrap();
    let files: Vec<(String, String)> = files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect();
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(files.clone()).unwrap();
    let mut a = Agent::new(ws, false);
    let args = json!({"files": files.iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>()});
    let c = a.call("model_check", &args);
    assert_eq!(c["summary"]["evaluates"], true, "{c}");
    assert_eq!(a.call("model_apply", &args)["ok"], true);
}

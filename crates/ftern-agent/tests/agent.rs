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

/// Templates are host-only (spec 14 §4.1): reading a template directory or writing the user's
/// template library is file-system access outside an agent's allowance. No verb reaches
/// `ftern::templates`, and the names a client might guess are unknown verbs.
#[test]
fn agents_cannot_reach_templates() {
    for (v, _, _) in ftern_agent::VERBS {
        assert!(!v.contains("template") && *v != "init", "{v} must not be an agent verb");
    }
    let mut a = Agent::new(Workspace::memory().unwrap(), false);
    for v in ["template", "templates", "template_add", "init"] {
        let r = a.call(v, &json!({"name": "x", "dir": "/tmp"}));
        assert_eq!(r["ok"], false, "{v}: {r}");
    }
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut stack = vec![std::path::PathBuf::from(src)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                assert!(!text.contains("templates::"), "{} uses ftern::templates", p.display());
            }
        }
    }
}

/// Guarded SQL has a second line of defence behind the parser guard (spec 15 §6): it runs
/// in a read-only transaction that is always rolled back, so a statement that slipped past
/// the guard still cannot write, and a watchdog stops it after a time limit.
#[test]
fn guarded_sql_is_read_only_and_time_limited() {
    use std::time::{Duration, Instant};
    let ws = Workspace::memory().unwrap();
    let store = &ws.store;
    let t = Duration::from_secs(10);
    store
        .conn
        .execute_batch("CREATE SEQUENCE probe_seq; CREATE TABLE probe(a INTEGER); INSERT INTO probe VALUES (1)")
        .unwrap();

    // Reads work and see committed data, repeatedly (each call rolls back cleanly).
    for _ in 0..3 {
        let (cols, rows, more) = store.select_guarded("SELECT a FROM probe", 10, t).unwrap();
        assert_eq!((cols, rows, more), (vec!["a".to_string()], vec![vec![json!(1)]], false));
    }

    // Bypass the parser guard on purpose: writes fail inside the read-only transaction.
    for sql in [
        "INSERT INTO probe VALUES (2)",
        "UPDATE probe SET a = 3",
        "DELETE FROM probe",
        "CREATE TABLE escaped(a INTEGER)",
        "SELECT nextval('probe_seq')",
    ] {
        let e = store.select_guarded(sql, 10, t).unwrap_err();
        assert_eq!(e.code, ftern_types::Code::Guard, "{sql}: {e}");
    }
    let n: i64 = store.conn.query_row("SELECT count(*) FROM probe WHERE a = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1, "probe is unchanged");
    let tables: i64 = store
        .conn
        .query_row("SELECT count(*) FROM information_schema.tables WHERE table_name = 'escaped'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tables, 0, "no table was created");
    let next: i64 = store.conn.query_row("SELECT nextval('probe_seq')", [], |r| r.get(0)).unwrap();
    assert_eq!(next, 1, "the sequence never advanced");

    // A runaway query is interrupted at the time limit, and the store stays usable.
    let start = Instant::now();
    let e = store
        .select_guarded("SELECT count(*) FROM range(100000000) a, range(100000000) b", 10, Duration::from_millis(200))
        .unwrap_err();
    assert_eq!(e.code, ftern_types::Code::Guard);
    assert!(e.message.contains("time limit"), "{e}");
    assert!(start.elapsed() < Duration::from_secs(30), "stopped promptly: {:?}", start.elapsed());
    assert!(store.select_guarded("SELECT 1", 10, t).is_ok());

    // Through the agent, the verb still answers normally.
    let mut a = Agent::new(ws, true);
    let r = a.call("sql", &json!({"sql": "SELECT a FROM probe"}));
    assert_eq!(r["ok"], true, "{r}");
}

/// MCP run resources return what their names say: `summary` is the recorded run summary,
/// `lineage` is its lineage rows, and both work on a read-only server.
#[test]
fn mcp_run_resources_match_their_labels() {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == "saas").unwrap();
    let files: Vec<(String, String)> = files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect();
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(files).unwrap();
    let mut a = Agent::new(ws, false);
    let run = a.call("run", &json!({"operator": "plan_postings_v1", "args": {"version": "Budget", "book": "mgmt"}}));
    assert_eq!(run["ok"], true, "{run}");
    let id = run["summary"]["run_id"]
        .as_str()
        .or_else(|| run["cite"]["run_id"].as_str())
        .expect("run_id")
        .to_string();
    a.read_only = true;

    let list = ftern_agent::mcp::handle(&mut a, &json!({"jsonrpc": "2.0", "id": 1, "method": "resources/templates/list"})).unwrap();
    let names: Vec<(String, String)> = list["result"]["resourceTemplates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["uriTemplate"].as_str().unwrap().to_string(), t["name"].as_str().unwrap().to_string()))
        .collect();
    assert!(names.contains(&("ftern://run/{run_id}/summary".into(), "Run summary".into())), "{names:?}");
    assert!(names.contains(&("ftern://run/{run_id}/lineage".into(), "Run lineage".into())), "{names:?}");

    let read = |a: &mut Agent, uri: String| -> serde_json::Value {
        let r = ftern_agent::mcp::handle(a, &json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": {"uri": uri}})).unwrap();
        serde_json::from_str(r["result"]["contents"][0]["text"].as_str().unwrap()).unwrap()
    };
    let s = read(&mut a, format!("ftern://run/{id}/summary"));
    assert_eq!(s["ok"], true, "{s}");
    assert_eq!(s["summary"]["rule"], "plan_postings_v1");
    assert_eq!(s["summary"]["identity_ok"], true);
    assert_eq!(s["summary"]["args"]["version"], "Budget");
    let l = read(&mut a, format!("ftern://run/{id}/lineage"));
    assert_eq!(l["ok"], true, "{l}");
    assert!(l["rows"].is_array());
    let missing = read(&mut a, "ftern://run/no_such_run/summary".into());
    assert_eq!(missing["ok"], false);
    assert_eq!(missing["error"]["code"], "FTERN_NAME");
}

/// Integer arguments arrive as JSON numbers from most clients and as digit strings from the
/// Python binding. Both must be honoured: `detail` and `sql` used to ignore a string
/// `limit`/`offset` and silently fall back to their defaults. A value that is not an
/// integer is an error, never a silent default.
#[test]
fn integer_arguments_accept_numbers_and_digit_strings() {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == "saas").unwrap();
    let files: Vec<(String, String)> = files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect();
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(files).unwrap();
    let mut a = Agent::new(ws, false);
    let run = a.call("run", &json!({"operator": "plan_postings_v1", "args": {"version": "Budget", "book": "mgmt"}}));
    let id = run["summary"]["run_id"].as_str().unwrap().to_string();
    let rows = |a: &mut Agent, args: serde_json::Value| -> usize {
        let r = a.call("detail", &args);
        assert_eq!(r["ok"], true, "{r}");
        r["rows"].as_array().unwrap().len()
    };
    let all = rows(&mut a, json!({"run_id": id, "limit": 1000}));
    assert!(all > 60, "the run has more rows than one default page ({all})");
    assert_eq!(rows(&mut a, json!({"run_id": id, "limit": "1000"})), all);
    assert_eq!(rows(&mut a, json!({"run_id": id, "limit": "10"})), 10);
    assert_eq!(rows(&mut a, json!({"run_id": id, "offset": "50", "limit": "1000"})), all - 50);
    assert_eq!(rows(&mut a, json!({"run_id": id, "offset": 50, "limit": 1000})), all - 50);

    let sql = a.call("sql", &json!({"sql": "SELECT unnest(generate_series(1, 300)) AS n", "limit": "250"}));
    assert_eq!(sql["rows"].as_array().unwrap().len(), 250, "{sql}");

    for bad in [json!("ten"), json!(-1), json!(2.5)] {
        let r = a.call("detail", &json!({"run_id": id, "limit": bad}));
        assert_eq!(r["ok"], false, "{bad}: {r}");
        assert_eq!(r["error"]["code"], "FTERN_TYPE", "{bad}");
    }
}

/// Generic JSON writes (`write`, `post`, `data`, `run`) must refuse fractional,
/// scientific-notation, and >64-bit JSON numbers rather than silently losing precision through
/// binary64, while exact decimal strings keep every digit.
#[test]
fn json_writes_refuse_inexact_numbers_and_keep_exact_strings() {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/three_statement")).unwrap())
        .unwrap();
    let mut a = Agent::new(ws, false);

    // Single write: fractional and >64-bit JSON numbers are refused.
    for raw in [
        r#"{"version":"Fcst","input":"SeatPrice","cell":{"Product":"Core"},"value":10000000000000000.01}"#,
        r#"{"version":"Fcst","input":"SeatPrice","cell":{"Product":"Core"},"value":12.5}"#,
        r#"{"version":"Fcst","input":"SeatPrice","cell":{"Product":"Core"},"value":100000000000000000001}"#,
        r#"{"version":"Fcst","input":"SeatPrice","cell":{"Product":"Core"},"value":1e5}"#,
        // Batch write rejects fractional numbers too.
        r#"{"cells":[{"version":"Fcst","input":"SeatPrice","cell":{"Product":"Core"},"value":0.1234567890123456789}]}"#,
    ] {
        let args: serde_json::Value = serde_json::from_str(raw).unwrap();
        let r = a.call("write", &args);
        assert_eq!(r["ok"], false, "{raw}: {r}");
        assert_eq!(r["error"]["code"], "FTERN_TYPE", "{raw}: {r}");
    }

    // Exact decimal string keeps all 19 digits (would lose .01 under f64).
    let ok = a.call(
        "write",
        &json!({"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "10000000000000000.01"}),
    );
    assert_eq!(ok["ok"], true, "{ok}");
    let q = a.call("query", &json!({"query": "query SeatPrice where Product = Product.Core", "versions": ["Fcst"]}));
    assert_eq!(q["detail"]["first_page"][0]["SeatPrice"], "10000000000000000.01 USD/seat", "{q}");

    // Journal post: an unbalanced entry whose debit rounds to the credit in f64 must be refused.
    let bad_post: serde_json::Value = serde_json::from_str(
        r#"{"entries":[{"book":"mgmt","entity":"US","period":"2026-01","currency":"USD","lines":[{"account":"1000","debit":10000000000000000.01},{"account":"4000","credit":10000000000000000.00}]}]}"#,
    )
    .unwrap();
    let r = a.call("post", &bad_post);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["error"]["code"], "FTERN_TYPE", "{r}");

    // `data` (rates, trial_balance, members attrs) and `run` (allocate_v1) also refuse floats.
    for (verb, raw) in [
        (
            "data",
            r#"{"kind":"rates","rates":[{"base":"EUR","quote":"USD","type":"spot","valid_from":"2026-01-01","valid_to":"2026-01-31","price":1.0825}]}"#,
        ),
        (
            "data",
            r#"{"kind":"trial_balance","book":"mgmt","rows":[{"period":"2026-01","account":"1000","balance":100.50}]}"#,
        ),
        ("data", r#"{"kind":"members","dim":"Product","members":[{"key":"Core","attrs":{"tier":1.5}}]}"#),
        (
            "run",
            r#"{"operator":"allocate_v1","args":{"pool":100.50,"targets":{"a":"1","b":"1"},"currency":"USD"}}"#,
        ),
    ] {
        let args: serde_json::Value = serde_json::from_str(raw).unwrap();
        let r = a.call(verb, &args);
        assert_eq!(r["ok"], false, "{verb} {raw}: {r}");
        assert_eq!(r["error"]["code"], "FTERN_TYPE", "{verb} {raw}: {r}");
    }
}

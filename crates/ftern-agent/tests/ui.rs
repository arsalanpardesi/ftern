//! Security, schema, bundle, MCP Apps, and read-verb tests for the UI components kit
//! (ui_components_spec §3, §4.2, §7.1, §8, §9, §10).

use ftern::Workspace;
use ftern_agent::http::{HttpConfig, Request, handle_response};
use ftern_agent::{Agent, VERBS, mcp, ui, view};
use serde_json::json;

fn saas_files() -> Vec<(String, String)> {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == "saas").unwrap();
    files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect()
}

fn saas(read_only: bool) -> Agent {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(saas_files()).unwrap();
    Agent::new(ws, read_only)
}

fn req(method: &str, path: &str) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        headers: vec![("host".into(), "127.0.0.1:7470".into())],
        body: vec![],
    }
}

#[test]
fn embedded_ui_matches_dist() {
    let dist = format!("{}/../../ui/dist", env!("CARGO_MANIFEST_DIR"));
    if !std::path::Path::new(&dist).is_dir() {
        return; // built from a published crate
    }
    for (name, _, embedded) in ui::FILES {
        let canonical = std::fs::read(format!("{dist}/{name}")).unwrap();
        assert!(canonical == *embedded, "ui/dist/{name} changed: run python3 scripts/sync_embedded.py");
    }
}

#[test]
fn view_schema_matches_rust_definition() {
    let expected = serde_json::to_string_pretty(&view::view_json_schema()).unwrap();
    let embedded = ui::VIEW_SCHEMA_JSON.trim();
    assert_eq!(
        embedded,
        expected.trim(),
        "ftern-view.schema.json is stale: run `cargo run -p ftern-cli -- view-schema > ui/dist/ftern-view.schema.json && python3 scripts/sync_embedded.py`"
    );
}

#[test]
fn every_bindable_verb_is_in_catalog_and_disallowed_verbs_are_refused() {
    let verb_names: Vec<&str> = VERBS.iter().map(|v| v.0).collect();
    for v in view::BINDABLE_READ_VERBS.iter().chain(view::BINDABLE_WRITE_VERBS.iter()) {
        assert!(verb_names.contains(v), "bindable verb `{v}` is not in VERBS catalog");
    }
    let mut a = saas(false);
    // All explicitly disallowed verbs + host-only names must fail with FTERN_GUARD.
    for forbidden in [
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
        "connect",
        "template",
        "xlsx",
        "import",
        "export",
        "settings",
    ] {
        let spec = json!({
            "ftern_view": "1",
            "title": "Forbidden verb test",
            "layout": [["c"]],
            "components": {
                "c": {"type": "query_grid", "bind": {"verb": forbidden, "args": {}}}
            }
        });
        let r = a.call("view_check", &json!({"spec": spec}));
        assert_eq!(r["ok"], true, "{forbidden}: {r}");
        assert_eq!(r["summary"]["valid"], false, "{forbidden} should be refused");
        assert_eq!(r["diagnostics"][0]["code"], "FTERN_GUARD", "{forbidden}: {r}");
    }
}

#[test]
fn locked_version_write_emits_warning_and_read_only_flag() {
    let mut a = saas(false);
    assert_eq!(a.call("version", &json!({"action": "lock", "name": "Budget"}))["ok"], true);
    let spec = json!({
        "ftern_view": "1",
        "title": "Locked Edit",
        "layout": [["edit"]],
        "components": {
            "edit": {"type": "input_grid", "bind": {"verb": "write", "args": {"version": "Budget", "input": "Seats"}}}
        }
    });
    let r = a.call("view_check", &json!({"spec": spec}));
    assert_eq!(r["summary"]["valid"], true, "{r}");
    assert_eq!(r["summary"]["warnings"], 1, "{r}");
    assert_eq!(r["resolved"]["edit"]["read_only"], true, "{r}");
}

#[test]
fn read_only_server_flows_to_tools_and_view_check() {
    let mut ro = saas(true);
    let tools = ro.call("tools", &json!({}));
    assert_eq!(tools["ok"], true);
    assert_eq!(tools["read_only"], true);
    let names: Vec<&str> = tools["verbs"].as_array().unwrap().iter().filter_map(|v| v["name"].as_str()).collect();
    for hidden in ["hold", "version", "model_apply", "data"] {
        assert!(!names.contains(&hidden), "{hidden} should be omitted from `tools` under --read-only");
    }

    // Even on an unlocked version, a --read-only server marks write components read_only: true.
    let spec = json!({
        "ftern_view": "1",
        "title": "Read-only Server Edit",
        "layout": [["edit"]],
        "components": {
            "edit": {
                "type": "input_grid",
                "preview": ["Revenue"],
                "bind": {"verb": "write", "args": {"version": "Budget", "input": "Seats"}}
            }
        }
    });
    let r = ro.call("view_check", &json!({"spec": spec}));
    assert_eq!(r["summary"]["valid"], true, "{r}");
    assert_eq!(r["resolved"]["edit"]["read_only"], true, "{r}");
    assert_eq!(r["resolved"]["edit"]["args"]["preview"], json!(["Revenue"]), "{r}");

    // Top-level component `preview` is rejected on display components and validated against model nodes.
    let bad_prev = json!({
        "ftern_view": "1",
        "title": "Bad Preview",
        "layout": [["edit"]],
        "components": {
            "edit": {
                "type": "input_grid",
                "preview": ["NoSuchMeasure"],
                "bind": {"verb": "write", "args": {"version": "Budget", "input": "Seats"}}
            }
        }
    });
    let r_bad = ro.call("view_check", &json!({"spec": bad_prev}));
    assert_eq!(r_bad["summary"]["valid"], false, "{r_bad}");
    assert_eq!(r_bad["diagnostics"][0]["code"], "FTERN_NAME", "{r_bad}");
}

#[test]
fn param_substitution_cannot_inject_query_syntax() {
    let mut a = saas(false);
    let spec = json!({
        "ftern_view": "1",
        "title": "Injection test",
        "params": [
            {"name": "product", "kind": "member", "dimension": "Product", "default": "Core"}
        ],
        "layout": [["g"]],
        "components": {
            "g": {"type": "query_grid", "bind": {"verb": "query", "args": {"query": "query Revenue where Product = $product", "versions": ["Budget"]}}}
        }
    });
    // Attempt to break out of the query string with quotes and boolean injection.
    let r = a.call("view_check", &json!({"spec": spec, "params": {"product": "Core\" or 1 = 1"}}));
    assert_eq!(r["summary"]["valid"], false, "hostile member param must fail domain validation: {r}");
    let resolved_q = r["resolved"]["g"]["args"]["query"].as_str().unwrap();
    // Quotes are escaped inside one string literal; cannot inject a separate `or` token.
    assert!(
        resolved_q.contains(r#""Core\" or 1 = 1""#),
        "param must be safely escaped as one string literal, got: {resolved_q}"
    );
}

#[test]
fn runs_periods_audit_security_and_read_only() {
    let mut rw = saas(false);
    // Host toggles settings that must NEVER appear in the `audit` verb output (§4.2, §8).
    rw.ws.set_allow_remote_sources(true).unwrap();
    rw.ws.use_calc_backend(ftern::CalcBackend::Native, 5000).unwrap();
    // Run an operator and set a period status, plus write a hostile target string in member name.
    assert_eq!(
        rw.call("run", &json!({"operator": "plan_postings_v1", "args": {"version": "Budget", "book": "mgmt"}}))["ok"],
        true
    );
    assert_eq!(
        rw.call(
            "data",
            &json!({"kind": "period_status", "book": "mgmt", "period": "2026-01", "status": "hard_closed"})
        )["ok"],
        true
    );

    // Switch to read-only agent on the same workspace.
    let mut ro = Agent::new(rw.ws, true);
    let runs = ro.call("runs", &json!({"limit": 10}));
    assert_eq!(runs["ok"], true, "{runs}");
    assert_eq!(runs["summary"]["total"], 1);
    assert_eq!(runs["runs"][0]["rule"], "plan_postings_v1");

    let periods = ro.call("periods", &json!({"book": "mgmt", "limit": 5}));
    assert_eq!(periods["ok"], true, "{periods}");
    assert_eq!(periods["periods"][0]["books"]["mgmt"]["status"], "hard_closed");

    let audit = ro.call("audit", &json!({"limit": 100}));
    assert_eq!(audit["ok"], true, "{audit}");
    assert_eq!(audit["summary"]["verified"], true);
    let events = audit["events"].as_array().unwrap();
    assert!(!events.is_empty());
    // Settings actions and file paths MUST NOT leak via `audit`.
    for ev in events {
        let act = ev["action"].as_str().unwrap_or("");
        assert!(
            !matches!(act, "set_allow_remote_sources" | "set_calc_backend" | "set_pushdown_db"),
            "host setting leaked in audit verb: {ev}"
        );
        assert!(ev.get("rows_hash").is_none(), "rows_hash must not be exposed in audit verb");
    }
    // Filtering directly for a hidden setting action yields 0 rows.
    let probe = ro.call("audit", &json!({"action": "set_allow_remote_sources"}));
    assert_eq!(probe["summary"]["total"], 0);
}

#[test]
fn ui_routes_security_csp_and_route_table() {
    let mut a = saas(true);
    let off = HttpConfig {
        token: None,
        loopback: true,
        addin: false,
        ui: false,
    };
    let on = HttpConfig {
        token: None,
        loopback: true,
        addin: false,
        ui: true,
    };

    // Without --ui, /ui/* is not exposed.
    assert_eq!(handle_response(&mut a, &off, &req("GET", "/ui/")).status, 404);
    assert_eq!(handle_response(&mut a, &off, &req("GET", "/ui/ftern-ui.js")).status, 404);

    // With --ui, static assets are served by GET with strict CSP (no inline script, no remote CDN).
    for (path, expected_ct) in [
        ("/ui", "text/html"),
        ("/ui/", "text/html"),
        ("/ui/index.html", "text/html"),
        ("/ui/app.css", "text/css"),
        ("/ui/app.js", "application/javascript"),
        ("/ui/ftern-ui.js", "application/javascript"),
        ("/ui/ftern-ui-react.js", "application/javascript"),
        ("/ui/ftern-view.schema.json", "application/json"),
        ("/ui/mcp-app.html", "text/html"),
    ] {
        let resp = handle_response(&mut a, &on, &req("GET", path));
        assert_eq!(resp.status, 200, "{path}");
        assert!(resp.content_type.starts_with(expected_ct), "{path}: {}", resp.content_type);
        assert_eq!(resp.csp, Some(ui::CSP), "{path}");
        assert!(!resp.body.is_empty(), "{path}");
    }

    // Strict CSP refuses inline script and remote sources.
    assert!(ui::CSP.contains("default-src 'self'"));
    assert!(ui::CSP.contains("script-src 'self'"));
    assert!(ui::CSP.contains("object-src 'none'"));
    assert!(ui::CSP.contains("base-uri 'none'"));
    assert!(!ui::CSP.contains("unsafe-inline"));
    assert!(!ui::CSP.contains("unsafe-eval"));

    // Non-GET methods and path traversal on /ui/* are refused.
    assert_eq!(handle_response(&mut a, &on, &req("POST", "/ui/index.html")).status, 405);
    assert_eq!(handle_response(&mut a, &on, &req("DELETE", "/ui/ftern-ui.js")).status, 405);
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/ui/../Cargo.toml")).status, 404);
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/ui/no-such-file.js")).status, 404);

    // Route table equality outside /ui/*: normal routes behave identically under --ui.
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/health")).status, 200);
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/etc/passwd")).status, 404);
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/addin/taskpane.html")).status, 404);
}

#[test]
fn mcp_apps_resource_and_view_tool() {
    let mut ro = saas(true);

    // resources/list advertises ui://ftern/view.
    let list = mcp::handle(&mut ro, &json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list"})).unwrap();
    let resources = list["result"]["resources"].as_array().unwrap();
    let ui_res = resources.iter().find(|r| r["uri"] == ui::MCP_RESOURCE_URI).expect("ui://ftern/view listed");
    assert_eq!(ui_res["mimeType"], ui::MCP_RESOURCE_MIME);

    // resources/read returns self-contained HTML with zero remote scripts.
    let read = mcp::handle(
        &mut ro,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": {"uri": ui::MCP_RESOURCE_URI}}),
    )
    .unwrap();
    let html = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(html.contains("<ftern-view"));
    assert!(html.contains("mcpAppConnection"));
    let without_svg_ns = html.replace("http://www.w3.org/2000/svg", "");
    assert!(
        !without_svg_ns.contains("http://") && !without_svg_ns.contains("https://"),
        "MCP App resource must have zero remote scripts or URLs"
    );

    // tools/list advertises ftern_view with _meta.ui.resourceUri, even under --read-only.
    let tools = mcp::handle(&mut ro, &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})).unwrap();
    let view_tool = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "ftern_view")
        .expect("ftern_view tool present");
    assert_eq!(view_tool["_meta"]["ui"]["resourceUri"], ui::MCP_RESOURCE_URI);
    assert_eq!(view_tool["annotations"]["readOnlyHint"], true);

    // Calling ftern_view with a valid spec returns structuredContent + _meta.
    let valid_spec = json!({
        "ftern_view": "1",
        "title": "MCP View",
        "layout": [["grid"]],
        "components": {
            "grid": {"type": "query_grid", "bind": {"verb": "query", "args": {"query": "query Revenue by Product", "versions": ["Budget"]}}}
        }
    });
    let call_ok = mcp::handle(
        &mut ro,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "ftern_view", "arguments": {"spec": valid_spec}}}),
    )
    .unwrap();
    assert_eq!(call_ok["result"]["isError"], false, "{call_ok}");
    assert_eq!(call_ok["result"]["_meta"]["ui"]["resourceUri"], ui::MCP_RESOURCE_URI);

    // Calling ftern_view with a forbidden verb returns isError: true and omits _meta.
    let bad_spec = json!({
        "ftern_view": "1",
        "title": "Bad MCP View",
        "layout": [["g"]],
        "components": {"g": {"type": "query_grid", "bind": {"verb": "sql", "args": {"sql": "SELECT 1"}}}}
    });
    let call_bad = mcp::handle(
        &mut ro,
        &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "ftern_view", "arguments": {"spec": bad_spec}}}),
    )
    .unwrap();
    assert_eq!(call_bad["result"]["isError"], true);
    assert!(call_bad["result"].get("_meta").is_none());
}

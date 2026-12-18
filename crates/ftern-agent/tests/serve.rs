//! HTTP serve and as_recorded reads: every new way data or control leaves the engine is
//! covered here (CLAUDE.md). The HTTP router is exercised directly and over a real socket.

use ftern::{Workspace, read_model_dir};
use ftern_agent::Agent;
use ftern_agent::http::{HttpConfig, Request, check_bind, handle, handle_response, read_request};
use serde_json::{Value as J, json};
use std::io::{Read, Write};

fn agent(read_only: bool) -> Agent {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/three_statement")).unwrap())
        .unwrap();
    Agent::new(ws, read_only)
}

fn req(method: &str, path: &str, body: &J) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        headers: vec![("host".into(), "127.0.0.1:7470".into()), ("content-type".into(), "application/json".into())],
        body: if body.is_null() { vec![] } else { body.to_string().into_bytes() },
    }
}

fn with(mut r: Request, k: &str, v: &str) -> Request {
    r.headers.retain(|(a, _)| a != k);
    r.headers.push((k.into(), v.into()));
    r
}

const WRITE: &str = r#"{"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "10"}"#;

#[test]
fn http_routes_and_read_only() {
    let cfg = HttpConfig {
        token: None,
        loopback: true,
        addin: false,
        ui: false,
    };
    let mut a = agent(true);
    let (s, b) = handle(&mut a, &cfg, &req("GET", "/health", &J::Null));
    assert_eq!((s, b["read_only"].clone()), (200, json!(true)));
    let (s, b) = handle(&mut a, &cfg, &req("GET", "/tools", &J::Null));
    assert_eq!(s, 200);
    assert!(b["verbs"].as_array().unwrap().len() > 10);
    // A read-only server refuses writes over HTTP exactly as over MCP.
    let w: J = serde_json::from_str(WRITE).unwrap();
    let (s, b) = handle(&mut a, &cfg, &req("POST", "/call/write", &w));
    assert_eq!(s, 422);
    assert_eq!(b["error"]["code"], "FTERN_GUARD");
    // Guarded SQL still applies.
    let (_, b) = handle(
        &mut a,
        &cfg,
        &req("POST", "/call/sql", &json!({"sql": "SELECT * FROM read_csv('/etc/passwd')"})),
    );
    assert_eq!(b["error"]["code"], "FTERN_GUARD");
    let (_, b) = handle(
        &mut a,
        &cfg,
        &req("POST", "/call/sql", &json!({"sql": "COPY ftern.input_cell TO '/tmp/x.csv'"})),
    );
    assert_eq!(b["error"]["code"], "FTERN_GUARD");
    // The MCP endpoint is the same handler as stdio: read-only hides writing tools.
    let (s, b) = handle(&mut a, &cfg, &req("POST", "/mcp", &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})));
    assert_eq!(s, 200);
    let names: Vec<&str> = b["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(!names.contains(&"ftern_data") && !names.contains(&"ftern_model_apply"));
    let (_, b) = handle(
        &mut a,
        &cfg,
        &req(
            "POST",
            "/mcp",
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "ftern_write", "arguments": w}}),
        ),
    );
    assert_eq!(b["result"]["isError"], true);
    // Unknown routes and methods.
    assert_eq!(handle(&mut a, &cfg, &req("GET", "/etc/passwd", &J::Null)).0, 404);
    assert_eq!(handle(&mut a, &cfg, &req("DELETE", "/call/write", &J::Null)).0, 405);
    // A writable server writes.
    let mut rw = agent(false);
    let (s, b) = handle(&mut rw, &cfg, &req("POST", "/call/write", &w));
    assert_eq!(s, 200, "{b}");
}

#[test]
fn http_refuses_cross_site_rebinding_and_bad_tokens() {
    let cfg = HttpConfig {
        token: None,
        loopback: true,
        addin: false,
        ui: false,
    };
    let mut a = agent(false);
    let w: J = serde_json::from_str(WRITE).unwrap();
    // DNS rebinding: a foreign Host on a loopback bind.
    let r = with(req("POST", "/call/write", &w), "host", "evil.example:7470");
    assert_eq!(handle(&mut a, &cfg, &r).0, 403);
    let r = with(req("GET", "/health", &J::Null), "host", "127.0.0.1.evil.example");
    assert_eq!(handle(&mut a, &cfg, &r).0, 403);
    // A missing Host is refused too.
    let mut r = req("GET", "/health", &J::Null);
    r.headers.retain(|(k, _)| k != "host");
    assert_eq!(handle(&mut a, &cfg, &r).0, 403);
    for ok in ["localhost:7470", "[::1]:7470", "127.0.0.1"] {
        assert_eq!(handle(&mut a, &cfg, &with(req("GET", "/health", &J::Null), "host", ok)).0, 200, "{ok}");
    }
    // A browser page on another origin.
    let r = with(req("POST", "/call/write", &w), "origin", "https://evil.example");
    assert_eq!(handle(&mut a, &cfg, &r).0, 403);
    assert_eq!(
        handle(&mut a, &cfg, &with(req("GET", "/health", &J::Null), "origin", "http://localhost:3000")).0,
        200
    );
    // A "simple" cross-site POST (text/plain, no preflight) is refused before it runs.
    let r = with(req("POST", "/call/write", &w), "content-type", "text/plain");
    assert_eq!(handle(&mut a, &cfg, &r).0, 415);
    assert_eq!(
        handle(
            &mut a,
            &cfg,
            &with(req("POST", "/call/write", &J::Null), "content-type", "application/x-www-form-urlencoded")
        )
        .0,
        415
    );
    // Nothing was written by any of the refused requests.
    let n = a.call("sql", &json!({"sql": "SELECT count(*) FROM ftern.input_cell"}));
    assert_eq!(n["rows"][0][0], 0, "{n}");
    // Bodies must be JSON objects.
    let mut r = req("POST", "/call/query", &J::Null);
    r.body = b"not json".to_vec();
    assert_eq!(handle(&mut a, &cfg, &r).0, 400);
    assert_eq!(handle(&mut a, &cfg, &req("POST", "/call/query", &json!([1, 2]))).0, 400);
    // Tokens: required when configured, compared exactly.
    let tok = HttpConfig {
        token: Some("0123456789abcdef-secret".into()),
        loopback: true,
        addin: false,
        ui: false,
    };
    assert_eq!(handle(&mut a, &tok, &req("GET", "/health", &J::Null)).0, 401);
    assert_eq!(
        handle(&mut a, &tok, &with(req("GET", "/health", &J::Null), "authorization", "Bearer wrong")).0,
        401
    );
    assert_eq!(
        handle(
            &mut a,
            &tok,
            &with(req("GET", "/health", &J::Null), "authorization", "Bearer 0123456789abcdef-secre")
        )
        .0,
        401
    );
    assert_eq!(
        handle(
            &mut a,
            &tok,
            &with(req("GET", "/health", &J::Null), "authorization", "Bearer 0123456789abcdef-secret")
        )
        .0,
        200
    );
    // The token never appears in a reply.
    let (_, b) = handle(
        &mut a,
        &tok,
        &with(req("GET", "/health", &J::Null), "authorization", "Bearer 0123456789abcdef-secret"),
    );
    assert!(!b.to_string().contains("secret"));
}

#[test]
fn bind_rules() {
    let lo: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
    let any: std::net::SocketAddr = "0.0.0.0:7470".parse().unwrap();
    assert_eq!(check_bind(&lo, false, None), Ok(true));
    assert!(check_bind(&any, false, None).is_err(), "remote needs --allow-remote");
    assert!(check_bind(&any, true, None).is_err(), "remote needs a token");
    assert!(check_bind(&any, true, Some("short")).is_err(), "tokens have a minimum length");
    assert_eq!(check_bind(&any, true, Some("0123456789abcdef")), Ok(false));
}

#[test]
fn request_limits() {
    let big = format!(
        "POST /call/query HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        ftern_agent::http::MAX_BODY + 1
    );
    assert_eq!(read_request(&mut big.as_bytes()).unwrap_err().0, 413);
    let head = format!("GET /health HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "a".repeat(ftern_agent::http::MAX_HEAD));
    assert_eq!(read_request(&mut head.as_bytes()).unwrap_err().0, 431);
    let chunked = "POST /mcp HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
    assert_eq!(read_request(&mut chunked.as_bytes()).unwrap_err().0, 411);
    let ok = "POST /call/tools HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
    let r = read_request(&mut ok.as_bytes()).unwrap();
    assert_eq!(
        (r.method.as_str(), r.path.as_str(), r.body.as_slice()),
        ("POST", "/call/tools", b"{}".as_slice())
    );
}

#[test]
fn http_over_a_real_socket() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut a = agent(true);
        ftern_agent::http::serve(
            &mut a,
            listener,
            &HttpConfig {
                token: None,
                loopback: true,
                addin: false,
                ui: false,
            },
        );
    });
    let body = r#"{"query": "query Revenue by Product where Time = @2026-04", "versions": ["Fcst"]}"#;
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    write!(
        s,
        "POST /call/query HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 200 OK"), "{out}");
    assert!(out.contains("Content-Type: application/json") && out.contains("\"ok\":true"));
    assert!(
        !out.to_ascii_lowercase().contains("access-control-allow-origin"),
        "no CORS headers are ever sent"
    );
}

#[test]
fn as_recorded_queries_are_read_only_views() {
    let mut a = agent(false);
    let w: J = serde_json::from_str(WRITE).unwrap();
    assert_eq!(a.call("write", &w)["ok"], true);
    // The far future is "now"; before the model was loaded there is no model.
    let q = |t: &str| json!({"query": format!("query SeatPrice by Product as_recorded \"{t}\""), "versions": ["Fcst"]});
    let now = a.call("query", &q("9999-12-31T00:00:00Z"));
    assert_eq!(now["ok"], true, "{now}");
    assert_eq!(now["cite"]["as_recorded"], "9999-12-31T00:00:00.000000Z");
    let then = a.call("query", &q("2000-01-01"));
    assert_eq!(then["error"]["code"], "FTERN_NAME", "{then}");
    // The argument form, and a conflict between the two forms.
    let arg = a.call(
        "query",
        &json!({"query": "query SeatPrice by Product", "versions": ["Fcst"], "as_recorded": "2000-01-01"}),
    );
    assert_eq!(arg["error"]["code"], "FTERN_NAME");
    let clash = a.call(
        "query",
        &json!({"query": "query SeatPrice by Product as_recorded \"2001-01-01\"", "as_recorded": "2000-01-01"}),
    );
    assert_eq!(clash["error"]["code"], "FTERN_TYPE");
    let bad = a.call("query", &json!({"query": "query SeatPrice as_recorded \"yesterday\""}));
    assert_eq!(bad["error"]["code"], "FTERN_PARSE");
    // A view cannot write, whatever the agent's mode.
    let view = a.ws.snapshot_at(ftern_types::MAX_TIMESTAMP_US).unwrap();
    let mut va = Agent::new(view, false);
    let r = va.call("write", &w);
    assert_eq!(r["error"]["code"], "FTERN_GUARD", "{r}");
    let r = va.call("post", &json!({"entries": [{"book": "mgmt", "entity": "US", "period": "2026-01", "currency": "USD", "lines": [{"account": "1000", "debit": "1.00"}, {"account": "3000", "credit": "1.00"}]}]}));
    assert_eq!(r["error"]["code"], "FTERN_GUARD", "{r}");
    // A dry run is allowed on a view: it commits nothing.
    let mut dry = w.clone();
    dry["dry_run"] = json!(true);
    assert_eq!(va.call("write", &dry)["ok"], true);
}

#[test]
fn addin_routes_security_and_csp() {
    let mut a = agent(true);
    let off = HttpConfig {
        token: None,
        loopback: true,
        addin: false,
        ui: false,
    };
    let on = HttpConfig {
        token: None,
        loopback: true,
        addin: true,
        ui: false,
    };
    // Without --addin, /addin/* is not exposed.
    assert_eq!(handle_response(&mut a, &off, &req("GET", "/addin/taskpane.html", &J::Null)).status, 404);

    // With --addin, static assets are served by GET with strict CSP.
    for (path, expected_ct) in [
        ("/addin/taskpane.html", "text/html"),
        ("/addin/functions.html", "text/html"),
        ("/addin/taskpane.css", "text/css"),
        ("/addin/core.js", "application/javascript"),
        ("/addin/functions.js", "application/javascript"),
        ("/addin/taskpane.js", "application/javascript"),
        ("/addin/functions.json", "application/json"),
        ("/addin/icon-32.png", "image/png"),
        ("/addin/icon-80.png", "image/png"),
    ] {
        let r = handle_response(&mut a, &on, &req("GET", path, &J::Null));
        assert_eq!(r.status, 200, "{path}");
        assert!(r.content_type.starts_with(expected_ct), "{path}: {}", r.content_type);
        assert_eq!(r.csp, Some(ftern_agent::addin::CSP));
        assert!(!r.body.is_empty(), "{path}");
    }

    // Only GET is allowed on /addin/*; traversal and unknown paths are 404.
    assert_eq!(handle_response(&mut a, &on, &req("POST", "/addin/taskpane.html", &J::Null)).status, 405);
    assert_eq!(handle_response(&mut a, &on, &req("DELETE", "/addin/taskpane.html", &J::Null)).status, 405);
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/addin/../Cargo.toml", &J::Null)).status, 404);
    assert_eq!(handle_response(&mut a, &on, &req("GET", "/addin/unknown.js", &J::Null)).status, 404);

    // Foreign Host / Origin checks still apply to /addin/*.
    assert_eq!(
        handle_response(&mut a, &on, &with(req("GET", "/addin/taskpane.html", &J::Null), "host", "evil.example")).status,
        403
    );
    assert_eq!(
        handle_response(
            &mut a,
            &on,
            &with(req("GET", "/addin/taskpane.html", &J::Null), "origin", "https://evil.example")
        )
        .status,
        403
    );

    // --read-only still denies writes when --addin is enabled.
    let w: J = serde_json::from_str(WRITE).unwrap();
    let (s, b) = handle(&mut a, &on, &req("POST", "/call/write", &w));
    assert_eq!(s, 422);
    assert_eq!(b["error"]["code"], "FTERN_GUARD");

    // Static JS bundle never uses innerHTML or eval (excel_addin_spec §7).
    for (name, _, bytes) in ftern_agent::addin::FILES {
        if name.ends_with(".js") {
            let src = std::str::from_utf8(bytes).unwrap();
            assert!(!src.contains("innerHTML"), "{name} must not use innerHTML");
            assert!(!src.contains("eval("), "{name} must not call eval");
        }
    }
}

#[test]
fn head_batch_write_and_optimistic_concurrency() {
    // `head` works in read-only mode.
    let mut ro = agent(true);
    let h_ro = ro.call("head", &json!({}));
    assert_eq!(h_ro["ok"], true, "{h_ro}");
    assert!(h_ro["seq"].as_i64().unwrap() >= 1);
    assert!(h_ro["model_hash"].is_string());

    // Batch write: commits multiple cells as one audit event and records via=excel.
    let mut a = agent(false);
    let h0 = a.call("head", &json!({}));
    let seq0 = h0["seq"].as_i64().unwrap();
    let batch = json!({
        "if_seq": seq0,
        "via": "excel",
        "reason": "Q1 pricing update",
        "cells": [
            {"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "11.50", "mode": "set"},
            {"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Pro"}, "value": "22.00", "mode": "set"}
        ]
    });
    let r = a.call("write", &batch);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["summary"]["changed_cells"], 2);
    assert_eq!(r["summary"]["committed"], true);
    let seq1 = r["summary"]["seq"].as_i64().unwrap();
    assert_eq!(seq1, seq0 + 1, "one batch write = one audit event");

    // Stale `if_seq` on the same (input, version) fails with FTERN_CONFLICT.
    let stale = a.call(
        "write",
        &json!({
            "if_seq": seq0,
            "version": "Fcst",
            "input": "SeatPrice",
            "cell": {"Product": "Core"},
            "value": "99.00"
        }),
    );
    assert_eq!(stale["ok"], false);
    assert_eq!(stale["error"]["code"], "FTERN_CONFLICT", "{stale}");

    // Stale `if_seq` on a *different* input (`Capex`) does not conflict.
    let disjoint = a.call(
        "write",
        &json!({
            "if_seq": seq0,
            "version": "Fcst",
            "input": "Capex",
            "cell": {"Time": "2026-04"},
            "value": "500.00"
        }),
    );
    assert_eq!(disjoint["ok"], true, "{disjoint}");

    // Batch write all-or-none: second item fails (unknown member), so first item is NOT persisted.
    let seq2 = disjoint["summary"]["seq"].as_i64().unwrap();
    let bad_batch = a.call(
        "write",
        &json!({
            "if_seq": seq2,
            "cells": [
                {"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "777.00"},
                {"version": "Fcst", "input": "SeatPrice", "cell": {"Product": "NoSuchProduct"}, "value": "1.00"}
            ]
        }),
    );
    assert_eq!(bad_batch["ok"], false);
    let check_core = a.call("query", &json!({"query": "query SeatPrice where Product = \"Core\"", "versions": ["Fcst"]}));
    assert_eq!(check_core["detail"]["first_page"][0]["SeatPrice"], "11.50 USD/seat");
}

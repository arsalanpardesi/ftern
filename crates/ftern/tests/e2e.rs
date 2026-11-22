//! End-to-end: model → actuals → drivers → plan postings → statements, persisted and replayed.

use ftern::{Workspace, entry_from_json, read_model_dir};
use ftern_engine::{SpreadBy, Val, WriteMode, WriteReq};
use ftern_types::{Code, Dec};
use serde_json::json;
use std::collections::BTreeMap;

fn d(s: &str) -> Dec {
    Dec::parse(s).unwrap()
}

fn tmp(name: &str) -> String {
    let p = std::env::temp_dir().join(format!("ftern-e2e-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p.to_string_lossy().to_string()
}

fn model() -> Vec<(String, String)> {
    read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/three_statement")).unwrap()
}

fn cell(p: &[(&str, &str)]) -> BTreeMap<String, String> {
    p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn set(ws: &mut Workspace, v: &str, input: &str, c: &[(&str, &str)], x: &str) {
    let r = WriteReq {
        version: v.into(),
        target: input.into(),
        cell: cell(c),
        value: Some(d(x)),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec![],
    };
    ws.write(&r, Some("test")).unwrap();
}

fn je(period: &str, lines: serde_json::Value) -> ftern::Entry {
    entry_from_json(&json!({"book": "mgmt", "entity": "US", "period": period, "currency": "USD", "lines": lines})).unwrap()
}

fn seed(ws: &mut Workspace) {
    ws.post(vec![je(
        "2026-01",
        json!([{"account": "1000", "debit": "10000.00"}, {"account": "3000", "credit": "10000.00"}]),
    )])
    .unwrap();
    for m in ["2026-01", "2026-02", "2026-03"] {
        ws.post(vec![
            je(m, json!([{"account": "1100", "debit": "3000.00"}, {"account": "4000", "credit": "3000.00"}])),
            je(m, json!([{"account": "5000", "debit": "2000.00"}, {"account": "1000", "credit": "2000.00"}])),
            je(m, json!([{"account": "1000", "debit": "2500.00"}, {"account": "1100", "credit": "2500.00"}])),
        ])
        .unwrap();
    }
    for v in ["Fcst", "Budget"] {
        set(ws, v, "SeatPrice", &[("Product", "Core")], "10");
        set(ws, v, "SeatPrice", &[("Product", "Pro")], "25");
        set(ws, v, "MonthlyCost", &[("Department", "Sales")], "1000");
        set(ws, v, "MonthlyCost", &[("Department", "RnD")], "1200");
        for i in 1..=12 {
            let m = format!("2026-{i:02}");
            set(ws, v, "Seats", &[("Product", "Core"), ("Time", &m)], &format!("{}", 100 + 10 * i));
            set(ws, v, "Seats", &[("Product", "Pro"), ("Time", &m)], "40");
            set(ws, v, "Heads", &[("Department", "Sales"), ("Time", &m)], "1");
            set(ws, v, "Heads", &[("Department", "RnD"), ("Time", &m)], "1");
        }
        set(ws, v, "Capex", &[("Time", "2026-06")], "3600.00");
    }
}

#[test]
fn three_statement_plan_ties() {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(model()).unwrap();
    seed(&mut ws);
    ws.recalc(&[]).unwrap();
    // Plan postings for the forecast (Apr–Dec) on top of actuals (Jan–Mar).
    let (_, pp) = ws.run("plan_postings_v1", &json!({"version": "Fcst", "book": "mgmt"})).unwrap();
    assert!(pp.identity_ok);
    let (_, bs) = ws
        .run("balance_sheet_v1", &json!({"book": "mgmt", "period": "2026-12", "version": "Fcst"}))
        .unwrap();
    assert!(bs.identity_ok);
    let (_, is) = ws
        .run(
            "income_statement_v1",
            &json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Fcst"}),
        )
        .unwrap();
    // Actual revenue 9000; forecast Apr–Dec: Core seats 140..220 × 10 = 16200, Pro 40 × 25 × 9 = 9000.
    assert_eq!(is.summary["net_income"].to_string(), {
        let rev = d("9000").add(&d("16200")).unwrap().add(&d("9000")).unwrap();
        let pay = d("6000").add(&d("2200").mul(&d("9")).unwrap()).unwrap();
        let dep = d("100").mul(&d("7")).unwrap();
        format!(
            "{} USD",
            rev.sub(&pay).unwrap().sub(&dep).unwrap().round(2, ftern_types::Rounding::HalfEven).unwrap()
        )
    });
    let (_, ind) = ws
        .run(
            "cash_flow_indirect_v1",
            &json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Fcst", "strict": true}),
        )
        .unwrap();
    let (_, dir) = ws
        .run(
            "cash_flow_direct_v1",
            &json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Fcst"}),
        )
        .unwrap();
    assert_eq!(ind.summary["net_change_in_cash"], dir.summary["net_change_in_cash"]);
    let (_, cf) = ws
        .run(
            "cash_forecast_v1",
            &json!({"book": "mgmt", "from": "2026-04", "to": "2026-12", "version": "Fcst", "minimum_cash": "0"}),
        )
        .unwrap();
    assert!(cf.identity_ok, "{:?}", cf.warnings);
    // Forecast stitch: through March, Fcst reads Actual's inputs; Actual has no seat drivers,
    // so driver revenue is blank there (actual revenue lives in the ledger), and April onward
    // uses the forecast's own seats.
    let q = ws
        .engine()
        .unwrap()
        .query("query sum(Revenue over Product) by Time where Time in (@2026-03, @2026-04)", &["Fcst".into()])
        .unwrap();
    assert_eq!(q.rows.len(), 1);
    assert_eq!(q.rows[0].keys, vec!["2026-04"]);
    ws.verify().unwrap();
}

#[test]
fn persistence_replay_and_audit() {
    let dir = tmp("persist");
    let path = format!("{dir}/plan.ftern");
    {
        let mut ws = Workspace::open(&path).unwrap();
        ws.load_model(model()).unwrap();
        seed(&mut ws);
        ws.lock_version("Budget").unwrap();
    }
    let mut ws = Workspace::open(&path).unwrap();
    let e = ws.engine().unwrap();
    assert!(e.versions["Budget"].locked);
    let v = e.value_at("Revenue", "Fcst", &cell(&[("Product", "Core"), ("Time", "2026-05")])).unwrap();
    assert_eq!(v, Val::Num(d("1500")));
    assert_eq!(ws.ledger.entries.len(), 10);
    // Locked versions reject writes, and nothing is persisted.
    let r = WriteReq {
        version: "Budget".into(),
        target: "Seats".into(),
        cell: cell(&[("Product", "Core"), ("Time", "2026-05")]),
        value: Some(d("1")),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec![],
    };
    assert_eq!(ws.write(&r, None).unwrap_err().code, Code::VersionLock);
    // Unbalanced entries are rejected and leave no trace.
    let bad = je("2026-04", json!([{"account": "1000", "debit": "1.00"}, {"account": "4000", "credit": "2.00"}]));
    assert_eq!(ws.post(vec![bad]).unwrap_err().code, Code::Unbalanced);
    assert!(ws.verify().unwrap() > 0);
    // Tampering with a posted line is detected.
    ws.store
        .conn
        .execute_batch("UPDATE ftern.journal_line SET debit_coef = 999 WHERE entry_id = (SELECT min(entry_id) FROM ftern.journal_line)")
        .unwrap();
    assert_eq!(ws.verify().unwrap_err().code, Code::Tamper);
}

#[test]
fn export_import_roundtrip() {
    let dir = tmp("export");
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(model()).unwrap();
    seed(&mut ws);
    ws.store.export(&format!("{dir}/x")).unwrap();
    let q1 = ws
        .engine()
        .unwrap()
        .query("query Revenue by Product where Time in @FY26", &["Fcst".into()])
        .unwrap();
    let ws2 = Workspace::memory().unwrap();
    ws2.store.import(&format!("{dir}/x")).unwrap();
    let mut ws2 = ws2;
    ws2.reload().unwrap();
    let q2 = ws2
        .engine()
        .unwrap()
        .query("query Revenue by Product where Time in @FY26", &["Fcst".into()])
        .unwrap();
    let flat = |q: &ftern_engine::QueryResult| q.rows.iter().map(|r| (r.keys.clone(), r.vals.clone())).collect::<Vec<_>>();
    assert_eq!(flat(&q1), flat(&q2));
    ws2.verify().unwrap();
}

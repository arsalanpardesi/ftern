//! FP&A Intelligence tests: `sensitivity_v1` (1D/2D grid & tornado), `diff`, and `review_v1`.

use ftern::{Code, Workspace, read_model_dir};
use serde_json::json;

fn saas_ws() -> Workspace {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/saas")).unwrap())
        .unwrap();
    ws
}

#[test]
fn sensitivity_1d_and_2d_grid_exact_and_isolated() {
    let mut ws = saas_ws();
    let before = ws.engine().unwrap().cells("Revenue", "Budget").unwrap();

    // 1D grid on SeatPrice (-10%, 0%, +10%)
    let (id1, r1) = ws
        .run(
            "sensitivity_v1",
            &json!({
                "measure": "Revenue",
                "version": "Budget",
                "filter": {"Time": "@FY26"},
                "drivers": [{"input": "SeatPrice", "mode": "adjust", "values": ["-10%", "0%", "10%"]}]
            }),
        )
        .unwrap();
    assert!(id1.starts_with('R'));
    assert!(r1.identity_ok);
    assert_eq!(r1.rows.len(), 3);
    // 0% row must equal base with 0 delta.
    assert_eq!(r1.rows[1][0].to_string(), "0%");
    assert!(r1.rows[1][2].to_string().starts_with("0"));

    // 2D grid: SeatPrice x Seats (3 x 3 = 9 cells)
    let (id2, r2) = ws
        .run(
            "sensitivity_v1",
            &json!({
                "measure": "Revenue",
                "version": "Budget",
                "filter": {"Time": "@FY26.Q1"},
                "drivers": [
                    {"input": "SeatPrice", "mode": "adjust", "values": ["-10%", "0%", "10%"]},
                    {"input": "Seats", "mode": "adjust", "values": ["-5%", "0%", "5%"]}
                ]
            }),
        )
        .unwrap();
    assert!(r2.identity_ok);
    assert_eq!(r2.rows.len(), 9);
    // Arrow export of the sensitivity grid works directly.
    let batch = ws.run_arrow(&id2, &r2.columns).unwrap();
    assert_eq!(batch.num_rows(), 9);

    // Live workspace must be completely unchanged.
    let after = ws.engine().unwrap().cells("Revenue", "Budget").unwrap();
    assert_eq!(before, after);
}

#[test]
fn sensitivity_tornado_ranks_by_swing_and_enforces_limit() {
    let mut ws = saas_ws();
    let (_, r) = ws
        .run(
            "sensitivity_v1",
            &json!({
                "measure": "Revenue",
                "version": "Budget",
                "kind": "tornado",
                "drivers": [
                    {"input": "SeatPrice", "cell": {"Product": "Core"}, "mode": "adjust", "low": "-10%", "high": "10%"},
                    {"input": "SeatPrice", "cell": {"Product": "Pro"}, "mode": "adjust", "low": "-10%", "high": "10%"},
                    {"input": "Seats", "mode": "adjust", "low": "-20%", "high": "20%"}
                ]
            }),
        )
        .unwrap();
    assert!(r.identity_ok);
    assert_eq!(r.rows.len(), 3);
    // Seats (+/-20% across all products) has the largest swing.
    assert_eq!(r.rows[0][0].to_string(), "Seats");
    assert_eq!(r.summary.get("top_driver").map(|v| v.to_string()), Some("Seats".into()));

    // Exceeding 400 grid cells fails with FTERN_LIMIT.
    let many: Vec<String> = (0..21).map(|i| format!("{i}%")).collect();
    let err = ws
        .run(
            "sensitivity_v1",
            &json!({
                "measure": "Revenue",
                "version": "Budget",
                "drivers": [
                    {"input": "SeatPrice", "mode": "adjust", "values": many},
                    {"input": "Seats", "mode": "adjust", "values": many}
                ]
            }),
        )
        .unwrap_err();
    assert_eq!(err.code, Code::Limit);
}

#[test]
fn diff_compares_versions_and_as_recorded_instants() {
    let mut ws = saas_ws();
    ws.create_version("Upside", "scenario", Some("Budget")).unwrap();
    let (_, _, t_before) = ws.head().unwrap();
    let ts_before = t_before.unwrap();

    // Wait 2ms so the recorded timestamp advances cleanly.
    std::thread::sleep(std::time::Duration::from_millis(2));
    ws.write(
        &ftern::WriteReq {
            version: "Upside".into(),
            target: "SeatPrice".into(),
            cell: [("Product".into(), "Core".into())].into(),
            value: Some(ftern::Dec::parse("99.00").unwrap()),
            mode: ftern::WriteMode::Set,
            by: ftern::SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        },
        Some("upside pricing"),
    )
    .unwrap();

    // 1. Version-to-version diff: Upside vs Budget
    let d = ws.diff("Upside", Some("Budget"), None, None, 100).unwrap();
    assert_eq!(d.pointer("/summary/model_changed"), Some(&json!(false)));
    assert_eq!(d.pointer("/summary/input_changes"), Some(&json!(1)));
    assert!(d.pointer("/summary/measure_changes").and_then(|v| v.as_u64()).unwrap() >= 1);
    assert_eq!(d.pointer("/input_changes/0/input"), Some(&json!("SeatPrice")));

    // 2. Time-travel diff: Upside now vs Upside before write
    let dt = ws.diff("Upside", None, None, Some(&ts_before), 100).unwrap();
    assert_eq!(dt.pointer("/summary/input_changes"), Some(&json!(1)));
    assert_eq!(dt.pointer("/input_changes/0/input"), Some(&json!("SeatPrice")));
}

#[test]
fn review_v1_checks_three_statements_audit_and_material_variances() {
    let mut ws = saas_ws();
    ws.create_version("Upside", "scenario", Some("Budget")).unwrap();
    ws.write(
        &ftern::WriteReq {
            version: "Upside".into(),
            target: "SeatPrice".into(),
            cell: [("Product".into(), "Core".into())].into(),
            value: Some(ftern::Dec::parse("120.00").unwrap()),
            mode: ftern::WriteMode::Set,
            by: ftern::SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        },
        None,
    )
    .unwrap();
    ws.run("plan_postings_v1", &json!({"version": "Upside", "book": "mgmt"})).unwrap();

    let (_, rev) = ws
        .run(
            "review_v1",
            &json!({
                "book": "mgmt",
                "from": "2026-01",
                "to": "2026-12",
                "version": "Upside",
                "compare": "Budget",
                "materiality": "1000.00"
            }),
        )
        .unwrap();
    assert!(rev.identity_ok);
    assert_eq!(rev.summary.get("clean"), Some(&ftern_ops::SVal::Bool(true)));
    assert_eq!(rev.summary.get("errors"), Some(&ftern_ops::SVal::Int(0)));
    assert!(
        matches!(rev.summary.get("material_variances"), Some(ftern_ops::SVal::Int(n)) if *n >= 1),
        "expected material variance flagged: {:?}",
        rev.summary
    );
}

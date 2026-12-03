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

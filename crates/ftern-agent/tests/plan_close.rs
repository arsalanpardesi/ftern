//! A plan version's balance sheet must read only its own scope (spec 10 §4). Regression: the
//! year-end check for a close already posted in the period counted the *actual* year's close
//! (posted by the trial-balance loader in December) on a budget's December balance sheet.

use ftern::Workspace;
use ftern_agent::Agent;
use serde_json::json;

fn saas() -> Workspace {
    let (_, _, files) = ftern::templates::TEMPLATES.iter().find(|t| t.0 == "saas").unwrap();
    let files: Vec<(String, String)> = files.iter().map(|(p, c)| (p.to_string(), c.to_string())).collect();
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(files).unwrap();
    ws
}

#[test]
fn a_budget_year_end_ignores_the_actual_close() {
    let mut a = Agent::new(saas(), false);
    // FY26 actuals end in December; January 2027 makes the loader close FY26, dated 2026-12.
    let rows = json!([
        {"period": "2026-12", "account": "1000", "balance": "100"}, {"period": "2026-12", "account": "4000", "balance": "-100"},
        {"period": "2027-01", "account": "1000", "balance": "100"}, {"period": "2027-01", "account": "3100", "balance": "-100"},
    ]);
    let r = a.call("data", &json!({"kind": "trial_balance", "book": "mgmt", "rows": rows}));
    assert_eq!(r["ok"], true, "{r}");
    let r = a.call("run", &json!({"operator": "plan_postings_v1", "args": {"version": "Budget", "book": "mgmt"}}));
    assert_eq!(r["ok"], true, "{r}");
    for version in ["Budget", "Actual"] {
        let bs = a.call(
            "run",
            &json!({"operator": "balance_sheet_v1", "args": {"book": "mgmt", "period": "2026-12", "version": version}}),
        );
        assert_eq!(bs["ok"], true, "{version}: {bs}");
        assert_eq!(bs["summary"]["identity_ok"], true, "{version}: {bs}");
    }
}

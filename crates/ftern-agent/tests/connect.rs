//! Connector security boundary tests (SECURITY.md, connectors_spec §8):
//! - `ftern-agent` exposes no connector verb.
//! - No agent verb and no model `set` can enable `allow_remote_sources`.

use ftern::Workspace;
use ftern_agent::Agent;
use serde_json::json;

const MODEL: &str = r#"tern 1.0
model t
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Product { members ["A"] }
version Budget kind budget horizon @FY26
input Units: money<USD> over [Product, Time] default 1 USD
"#;

#[test]
fn agents_cannot_reach_connectors_or_enable_remote_sources() {
    for (verb, _, _) in ftern_agent::VERBS {
        assert!(
            !verb.contains("connect") && !verb.contains("sync"),
            "agent verb catalog must not expose connector verb {verb}"
        );
    }

    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    assert!(!ws.allow_remote_sources);
    let mut agent = Agent::new(ws, false);

    let payload = json!({
        "allow_remote_sources": true,
        "key": "allow_remote_sources",
        "value": "true",
        "settings": {"allow_remote_sources": true},
        "kind": "settings",
        "name": "allow_remote_sources",
    });
    for (verb, _, _) in ftern_agent::VERBS {
        let _ = agent.call(verb, &payload);
    }

    let src = format!("{MODEL}set allow_remote_sources = true\n");
    let r = agent.call("model_check", &json!({"files": [{"path": "model.tern", "content": src}]}));
    assert_eq!(r.pointer("/scratch/error/code"), Some(&json!("FTERN_POLICY")), "{r}");
    let r = agent.call("model_apply", &json!({"files": [{"path": "model.tern", "content": src}]}));
    assert_eq!(r["ok"], json!(false), "{r}");

    assert!(!agent.ws.allow_remote_sources);
    let rows = agent
        .ws
        .store
        .rows("SELECT count(*) FROM ftern.setting WHERE key = 'allow_remote_sources'", &[])
        .unwrap();
    assert_eq!(rows[0][0], json!(0));
}

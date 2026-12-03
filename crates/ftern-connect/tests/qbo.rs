//! QuickBooks Online connector integration tests over a local loopback mock HTTP server
//! (zero external network calls).

use ftern::Workspace;
use ftern_connect::creds::OAuthCreds;
use ftern_connect::{Connector, ConnectorConfig, ConnectorKind, Environment, Grain, QuickBooks, SyncOpts, sync_snapshot};
use ftern_ops::ledger::AccountMapRow;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

const MODEL: &str = r#"tern 1.0
model qbo_test
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity { member US name "US" { currency: "USD" } }
dimension Account {
  member "1000" name "Cash"    { type: asset, cf_class: cash }
  member "4000" name "Revenue" { type: revenue }
  member "6000" name "Payroll" { type: expense }
}
version Actual kind actual
"#;

fn start_mock_qbo(expected_requests: usize) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        for _ in 0..expected_requests {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            let path = first.split_whitespace().nth(1).unwrap_or("");

            let body = if path.starts_with("/oauth2/v1/tokens/bearer") {
                json!({
                    "access_token": "mock_qbo_access_token",
                    "refresh_token": "mock_qbo_rotated_refresh",
                    "token_type": "bearer",
                    "expires_in": 3600
                })
            } else if path.contains("/companyinfo/") {
                json!({"CompanyInfo": {"CompanyName": "Sandbox Design Co"}})
            } else if path.contains("FROM%20Account") {
                json!({
                    "QueryResponse": {
                        "Account": [
                            {"Id": "1", "AcctNum": "1000", "Name": "Checking", "AccountType": "Bank"},
                            {"Id": "2", "AcctNum": "4000", "Name": "Services", "AccountType": "Income"},
                            {"Id": "3", "AcctNum": "6000", "Name": "Payroll", "AccountType": "Expense"}
                        ]
                    }
                })
            } else if path.contains("FROM%20Class") {
                json!({"QueryResponse": {"Class": [{"Id": "C1", "Name": "Enterprise"}]}})
            } else if path.contains("FROM%20Department") {
                json!({"QueryResponse": {"Department": [{"Id": "D1", "Name": "Eng"}]}})
            } else if path.contains("/reports/TrialBalance") {
                json!({
                    "Header": {"Currency": "USD"},
                    "Rows": {
                        "Row": [
                            {"ColData": [{"id": "1000", "value": "Checking"}, {"value": "1,250.50"}, {"value": ""}]},
                            {"ColData": [{"id": "6000", "value": "Payroll"}, {"value": "249.50"}, {"value": ""}]},
                            {"ColData": [{"id": "4000", "value": "Services"}, {"value": ""}, {"value": "1,500.00"}]},
                            {"ColData": [{"value": "TOTAL"}, {"value": "1,500.00"}, {"value": "1,500.00"}]}
                        ]
                    }
                })
            } else if path.contains("/reports/JournalReport") {
                json!({
                    "Header": {"Currency": "USD"},
                    "Rows": {
                        "Row": [
                            {"ColData": [{"value": "2026-01-15"}, {"id": "101", "value": "Invoice"}, {"value": "101"}, {"value": "Acme"}, {"value": "Jan rev"}, {"id": "1000", "value": "Checking"}, {"value": "1,250.50"}, {"value": ""}]},
                            {"ColData": [{"value": ""}, {"value": ""}, {"value": ""}, {"value": ""}, {"value": "Payroll"}, {"id": "6000", "value": "Payroll"}, {"value": "249.50"}, {"value": ""}]},
                            {"ColData": [{"value": ""}, {"value": ""}, {"value": ""}, {"value": ""}, {"value": "Services"}, {"id": "4000", "value": "Services"}, {"value": ""}, {"value": "1,500.00"}]}
                        ]
                    }
                })
            } else {
                json!({})
            };
            let s = body.to_string();
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{s}", s.len());
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}"), handle)
}

fn qbo_cfg(grain: Grain) -> ConnectorConfig {
    let mut entities = BTreeMap::new();
    entities.insert("913035".into(), "US".into());
    ConnectorConfig {
        connector: ConnectorKind::QuickBooks,
        name: "qbo_test".into(),
        account: "913035".into(),
        environment: Environment::Sandbox,
        book: "mgmt".into(),
        grain,
        currency: "USD".into(),
        entities,
        suspense: None,
        segments: BTreeMap::new(),
        exclude_elimination: true,
    }
}

#[test]
fn qbo_mock_test_extract_tb_and_sync_ties() {
    // 1 token refresh + 1 companyinfo + 1 token refresh + 3 queries (Account, Class, Dept) + 1 TB = 7
    let (base, handle) = start_mock_qbo(7);
    let creds = OAuthCreds {
        client_id: "cid".into(),
        client_secret: "csec".into(),
        access_token: None,
        refresh_token: Some("rtok".into()),
    };
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds);
    let cfg = qbo_cfg(Grain::TrialBalance);

    let info = qbo.test_connection(&cfg).unwrap();
    assert_eq!(info["company_name"], json!("Sandbox Design Co"));

    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    assert_eq!(snap.accounts.len(), 3);
    assert_eq!(snap.members.len(), 2);
    assert_eq!(snap.trial_balance.len(), 3);
    assert_eq!(snap.control_totals.len(), 3);

    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    ws.add_account_map(vec![
        AccountMapRow {
            book: "mgmt".into(),
            source: "1000".into(),
            account: "1000".into(),
        },
        AccountMapRow {
            book: "mgmt".into(),
            source: "4000".into(),
            account: "4000".into(),
        },
        AccountMapRow {
            book: "mgmt".into(),
            source: "6000".into(),
            account: "6000".into(),
        },
    ])
    .unwrap();

    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    let (_, tb) = ws.run("trial_balance_v1", &json!({"book": "mgmt", "period": "2026-01"})).unwrap();
    assert!(tb.identity_ok);
    let _ = handle.join();
}

#[test]
fn qbo_mock_journal_grain_ties_against_tb_controls() {
    // 3 queries (Account, Class, Dept) + 1 TB (controls) + 1 JournalReport = 5
    let (base, handle) = start_mock_qbo(5);
    let creds = OAuthCreds {
        client_id: "cid".into(),
        client_secret: "csec".into(),
        access_token: Some("direct_token".into()),
        refresh_token: None,
    };
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds);
    let cfg = qbo_cfg(Grain::Journals);

    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    assert_eq!(snap.journals.len(), 3);
    assert_eq!(snap.control_totals.len(), 3);

    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    let _ = handle.join();
}

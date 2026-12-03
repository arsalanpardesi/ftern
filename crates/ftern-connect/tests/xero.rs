//! Xero connector integration tests over a local loopback mock HTTP server
//! (zero external network calls).

use ftern::Workspace;
use ftern_connect::creds::OAuthCreds;
use ftern_connect::{Connector, ConnectorConfig, ConnectorKind, Environment, Grain, SegmentRule, SyncOpts, Xero, sync_snapshot};
use ftern_ops::ledger::AccountMapRow;
use serde_json::json;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

const MODEL: &str = r#"tern 1.0
model xero_test
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity { member US name "US" { currency: "USD" } }
dimension Region { members ["North", "South"] }
dimension Account {
  member "1000" name "Cash"    { type: asset, cf_class: cash }
  member "4000" name "Revenue" { type: revenue }
  member "6000" name "Payroll" { type: expense }
}
version Actual kind actual
"#;

fn start_mock_xero(expected_requests: usize) -> (String, std::thread::JoinHandle<()>) {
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

            // Verify xero-tenant-id is sent on Accounting API calls.
            if path.starts_with("/api.xro/") {
                assert!(
                    req.to_ascii_lowercase().contains("xero-tenant-id: tenant-demo-1"),
                    "missing xero-tenant-id header: {req}"
                );
            }

            let body = if path.starts_with("/connect/token") {
                json!({
                    "access_token": "mock_xero_access",
                    "refresh_token": "mock_xero_refresh_2",
                    "token_type": "Bearer",
                    "expires_in": 1800
                })
            } else if path.starts_with("/api.xro/2.0/Organisation") {
                json!({"Organisations": [{"Name": "Demo Company (US)"}]})
            } else if path.starts_with("/api.xro/2.0/Accounts") {
                json!({
                    "Accounts": [
                        {"Code": "090", "Name": "Business Bank", "Type": "BANK"},
                        {"Code": "200", "Name": "Sales", "Type": "REVENUE"},
                        {"Code": "477", "Name": "Wages and Salaries", "Type": "EXPENSE"}
                    ]
                })
            } else if path.starts_with("/api.xro/2.0/TrackingCategories") {
                json!({
                    "TrackingCategories": [
                        {"Name": "Region", "Options": [{"Name": "North"}, {"Name": "South"}]}
                    ]
                })
            } else if path.starts_with("/api.xro/2.0/Reports/TrialBalance") {
                json!({
                    "Reports": [{
                        "Rows": [{
                            "RowType": "Section",
                            "Rows": [
                                {"RowType": "Row", "Cells": [{"Value": "Business Bank (090)"}, {"Value": "900.00"}, {"Value": ""}]},
                                {"RowType": "Row", "Cells": [{"Value": "Wages and Salaries (477)"}, {"Value": "100.00"}, {"Value": ""}]},
                                {"RowType": "Row", "Cells": [{"Value": "Sales (200)"}, {"Value": ""}, {"Value": "1,000.00"}]},
                                {"RowType": "SummaryRow", "Cells": [{"Value": "Total"}, {"Value": "1,000.00"}, {"Value": "1,000.00"}]}
                            ]
                        }]
                    }]
                })
            } else if path.starts_with("/api.xro/2.0/Journals") {
                json!({
                    "Journals": [{
                        "JournalID": "J-1",
                        "JournalNumber": 1,
                        "JournalDate": "2026-01-20",
                        "JournalLines": [
                            {"AccountCode": "090", "NetAmount": "900.00", "Description": "Deposit"},
                            {"AccountCode": "477", "NetAmount": "100.00", "Description": "Payroll", "TrackingCategories": [{"Name": "Region", "Option": "North"}]},
                            {"AccountCode": "200", "NetAmount": "-1000.00", "Description": "Sales"}
                        ]
                    }]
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

fn xero_cfg(grain: Grain) -> ConnectorConfig {
    let mut entities = BTreeMap::new();
    entities.insert("tenant-demo-1".into(), "US".into());
    let mut segments = BTreeMap::new();
    segments.insert(
        "Region".into(),
        SegmentRule {
            segment: "Region".into(),
            members: BTreeMap::new(),
        },
    );
    ConnectorConfig {
        connector: ConnectorKind::Xero,
        name: "xero_demo".into(),
        account: "tenant-demo-1".into(),
        environment: Environment::Sandbox,
        book: "mgmt".into(),
        grain,
        currency: "USD".into(),
        entities,
        suspense: None,
        segments,
        exclude_elimination: true,
    }
}

fn ws_xero() -> Workspace {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    ws.add_account_map(vec![
        AccountMapRow {
            book: "mgmt".into(),
            source: "090".into(),
            account: "1000".into(),
        },
        AccountMapRow {
            book: "mgmt".into(),
            source: "200".into(),
            account: "4000".into(),
        },
        AccountMapRow {
            book: "mgmt".into(),
            source: "477".into(),
            account: "6000".into(),
        },
    ])
    .unwrap();
    ws
}

#[test]
fn xero_mock_test_extract_tb_and_sync_ties() {
    // 1 token refresh + 1 org + 1 token refresh + 1 Accounts + 1 TrackingCategories + 1 TB = 6
    let (base, handle) = start_mock_xero(6);
    let creds = OAuthCreds {
        client_id: "xid".into(),
        client_secret: "xsec".into(),
        access_token: None,
        refresh_token: Some("xrtok".into()),
    };
    let xero = Xero::with_mock_urls(&base, &base, creds);
    let cfg = xero_cfg(Grain::TrialBalance);

    let info = xero.test_connection(&cfg).unwrap();
    assert_eq!(info["organisation"], json!("Demo Company (US)"));

    let snap = xero.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    assert_eq!(snap.accounts.len(), 3);
    assert_eq!(snap.members.len(), 2);
    assert_eq!(snap.trial_balance.len(), 3);

    let mut ws = ws_xero();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    let (_, tb) = ws.run("trial_balance_v1", &json!({"book": "mgmt", "period": "2026-01"})).unwrap();
    assert!(tb.identity_ok);
    let _ = handle.join();
}

#[test]
fn xero_mock_journals_with_tracking_categories_tie_to_tb() {
    // 1 Accounts + 1 TrackingCategories + 1 TB + 1 Journals = 4
    let (base, handle) = start_mock_xero(4);
    let creds = OAuthCreds {
        client_id: "xid".into(),
        client_secret: "xsec".into(),
        access_token: Some("direct_xero_token".into()),
        refresh_token: None,
    };
    let xero = Xero::with_mock_urls(&base, &base, creds);
    let cfg = xero_cfg(Grain::Journals);

    let snap = xero.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    assert_eq!(snap.journals.len(), 3);
    assert_eq!(snap.journals[1].segments.get("Region").map(String::as_str), Some("North"));

    let mut ws = ws_xero();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    let _ = handle.join();
}

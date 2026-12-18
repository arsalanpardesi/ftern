//! Xero connector integration tests over a local loopback mock HTTP server
//! (zero external network calls).
//!
//! The mock behaves like Xero: trial balance rows carry the `AccountID` attribute and five
//! columns (the year-to-date pair is the balance); journal dates use the `/Date(ms+0000)/`
//! form; the bank account moves on both sides within a month.

use ftern::Workspace;
use ftern_connect::creds::OAuthCreds;
use ftern_connect::{Connector, ConnectorConfig, ConnectorKind, Environment, Grain, SegmentRule, SyncOpts, Xero, sync_snapshot};
use ftern_ops::ledger::AccountMapRow;
use serde_json::{Value as J, json};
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

/// 2026-01-20T00:00:00Z in Xero's JSON date form.
const JAN_20: &str = "/Date(1768867200000+0000)/";

fn cell(v: &str) -> J {
    json!({"Value": v})
}

fn tb_row(label: &str, id: &str, ytd_dr: &str, ytd_cr: &str) -> J {
    json!({"RowType": "Row", "Cells": [
        {"Value": label, "Attributes": [{"Id": "account", "Value": id}]},
        cell(ytd_dr), cell(ytd_cr), cell(ytd_dr), cell(ytd_cr)
    ]})
}

fn trial_balance(date: &str) -> J {
    let (rows, td, tc) = match date {
        "2026-01-31" => (
            vec![
                tb_row("Business Bank (090)", "A-090", "900.00", ""),
                tb_row("Wages and Salaries (477)", "A-477", "100.00", ""),
                tb_row("Sales (200)", "A-200", "", "1,000.00"),
            ],
            "1,000.00",
            "1,000.00",
        ),
        _ => (vec![], "0.00", "0.00"),
    };
    json!({"Reports": [{"Rows": [
        {"RowType": "Header", "Cells": [cell("Account"), cell("Debit"), cell("Credit"), cell("YTD Debit"), cell("YTD Credit")]},
        {"RowType": "Section", "Rows": rows},
        {"RowType": "Section", "Rows": [
            {"RowType": "SummaryRow", "Cells": [cell("Total"), cell(td), cell(tc), cell(td), cell(tc)]}
        ]}
    ]}]})
}

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    while buf.len() < 65_536 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    for line in headers.lines().skip(1) {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                            && let Ok(len) = v.trim().parse::<usize>()
                        {
                            content_len = len;
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn start_mock_xero() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let req = read_http_request(&mut stream);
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
                        {"AccountID": "A-090", "Code": "090", "Name": "Business Bank", "Type": "BANK"},
                        {"AccountID": "A-200", "Code": "200", "Name": "Sales", "Type": "REVENUE"},
                        {"AccountID": "A-477", "Code": "477", "Name": "Wages and Salaries", "Type": "EXPENSE"}
                    ]
                })
            } else if path.starts_with("/api.xro/2.0/TrackingCategories") {
                json!({
                    "TrackingCategories": [
                        {"Name": "Region", "Options": [{"Name": "North"}, {"Name": "South"}]}
                    ]
                })
            } else if path.starts_with("/api.xro/2.0/Reports/TrialBalance") {
                let date = path.split("date=").nth(1).unwrap_or("");
                trial_balance(date)
            } else if path.starts_with("/api.xro/2.0/Journals") {
                if path.contains("offset=") {
                    json!({"Journals": []})
                } else {
                    json!({
                        "Journals": [
                            {
                                "JournalID": "J-1",
                                "JournalNumber": 1,
                                "JournalDate": JAN_20,
                                "JournalLines": [
                                    {"AccountID": "A-090", "AccountCode": "090", "NetAmount": 1000.00, "Description": "Deposit"},
                                    {"AccountID": "A-200", "AccountCode": "200", "NetAmount": -1000.00, "Description": "Sales"}
                                ]
                            },
                            {
                                "JournalID": "J-2",
                                "JournalNumber": 2,
                                "JournalDate": JAN_20,
                                "JournalLines": [
                                    {"AccountID": "A-477", "AccountCode": "477", "NetAmount": 100.00, "Description": "Payroll", "TrackingCategories": [{"Name": "Region", "Option": "North"}]},
                                    {"AccountID": "A-090", "AccountCode": "090", "NetAmount": -100.00, "Description": "Payroll"}
                                ]
                            }
                        ]
                    })
                }
            } else {
                json!({})
            };
            let s = body.to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{s}",
                s.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}")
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
    ws.add_account_map(
        [("090", "1000"), ("200", "4000"), ("477", "6000")]
            .iter()
            .map(|(s, a)| AccountMapRow {
                book: "mgmt".into(),
                source: (*s).into(),
                account: (*a).into(),
            })
            .collect(),
    )
    .unwrap();
    ws
}

fn creds(access: Option<&str>, refresh: Option<&str>) -> OAuthCreds {
    OAuthCreds {
        client_id: "xid".into(),
        client_secret: "xsec".into(),
        access_token: access.map(String::from),
        refresh_token: refresh.map(String::from),
        access_expires_at: None,
    }
}

#[test]
fn xero_mock_test_extract_tb_and_sync_ties() {
    let base = start_mock_xero();
    let xero = Xero::with_mock_urls(&base, &base, creds(None, Some("xrtok")));
    let cfg = xero_cfg(Grain::TrialBalance);

    let info = xero.test_connection(&cfg).unwrap();
    assert_eq!(info["organisation"], json!("Demo Company (US)"));

    let snap = xero.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    assert_eq!(snap.accounts.len(), 3);
    assert_eq!(snap.members.len(), 2);
    assert_eq!(snap.trial_balance.len(), 3);
    assert!(snap.trial_balance.iter().all(|r| r.basis == "balance"));
    let accts: Vec<&str> = snap.trial_balance.iter().map(|r| r.source_account.as_str()).collect();
    assert_eq!(accts, ["090", "477", "200"]);

    let mut ws = ws_xero();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    let (_, tb) = ws.run("trial_balance_v1", &json!({"book": "mgmt", "period": "2026-01"})).unwrap();
    assert!(tb.identity_ok);
}

#[test]
fn xero_mock_journals_with_tracking_categories_tie_to_tb() {
    let base = start_mock_xero();
    let xero = Xero::with_mock_urls(&base, &base, creds(Some("direct_xero_token"), None));
    let cfg = xero_cfg(Grain::Journals);

    let snap = xero.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    // `/Date(...)/` journal dates are read, not dropped.
    assert_eq!(snap.journals.len(), 4);
    assert!(snap.journals.iter().all(|j| j.period_key == "2026-01" && j.entry_date == "2026-01-20"));
    assert_eq!(snap.journals[2].segments.get("Region").map(String::as_str), Some("North"));

    let mut ws = ws_xero();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    assert_eq!(rep.periods[0].entries_posted, 2);
}

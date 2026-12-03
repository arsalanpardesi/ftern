//! Connector core tests (connectors_spec §6–§10): snapshot replay, 3-way tie-out,
//! incremental idempotent sync, reloads, period locks, tamper detection, and HTTP security.

use ftern::Workspace;
use ftern_connect::http::HttpClient;
use ftern_connect::{
    AccountRow, ConnectorConfig, ConnectorKind, ControlTotalRow, Environment, Grain, JournalRow, SegmentRule, Snapshot, SnapshotManifest, SyncOpts, TbRow,
    propose, require_remote_allowed, status, sync_snapshot,
};
use ftern_ops::ledger::{AccountMapRow, PeriodStatus};
use ftern_types::{Code, Dec};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

const MODEL: &str = r#"tern 1.0
model connect_test
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity { member US name "US" { currency: "USD" } }
dimension Department { members ["Eng", "Sales"] }
dimension Account {
  member "1000" name "Cash"     { type: asset, cf_class: cash }
  member "4000" name "Revenue"  { type: revenue }
  member "6000" name "Payroll"  { type: expense }
}
version Actual kind actual
"#;

const MODEL_RESTATE: &str = r#"tern 1.0
model connect_test
set allow_restatement = true
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity { member US name "US" { currency: "USD" } }
dimension Department { members ["Eng", "Sales"] }
dimension Account {
  member "1000" name "Cash"     { type: asset, cf_class: cash }
  member "4000" name "Revenue"  { type: revenue }
  member "6000" name "Payroll"  { type: expense }
}
version Actual kind actual
"#;

fn ws_with_model(src: &str) -> Workspace {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), src.into())]).unwrap();
    ws.add_account_map(vec![
        AccountMapRow {
            book: "mgmt".into(),
            source: "QBO-CASH".into(),
            account: "1000".into(),
        },
        AccountMapRow {
            book: "mgmt".into(),
            source: "QBO-REV".into(),
            account: "4000".into(),
        },
        AccountMapRow {
            book: "mgmt".into(),
            source: "QBO-PAY".into(),
            account: "6000".into(),
        },
    ])
    .unwrap();
    ws
}

fn base_cfg(grain: Grain) -> ConnectorConfig {
    let mut entities = BTreeMap::new();
    entities.insert("realm1".into(), "US".into());
    let mut segments = BTreeMap::new();
    segments.insert(
        "Department".into(),
        SegmentRule {
            segment: "department".into(),
            members: BTreeMap::new(),
        },
    );
    ConnectorConfig {
        connector: ConnectorKind::QuickBooks,
        name: "qbo_sandbox".into(),
        account: "realm1".into(),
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

fn tb_snapshot(snap_id: &str, cash: &str, rev: &str, pay: &str) -> Snapshot {
    let cash_d = Dec::parse(cash).unwrap();
    let rev_d = Dec::parse(rev).unwrap();
    let pay_d = Dec::parse(pay).unwrap();
    let mut seg = BTreeMap::new();
    seg.insert("department".into(), "Eng".into());
    let mut s = Snapshot {
        manifest: SnapshotManifest {
            snapshot_id: snap_id.into(),
            connector: "quickbooks".into(),
            account: "realm1".into(),
            grain: "trial_balance".into(),
            extracted_at: "2026-12-02T00:00:00Z".into(),
            extracted_by: "quickbooks@0.1.1".into(),
            content_sha256: String::new(),
            row_counts: BTreeMap::new(),
        },
        accounts: vec![
            AccountRow {
                source_account: "QBO-CASH".into(),
                name: "Operating Cash".into(),
                kind: "Asset".into(),
                parent: None,
            },
            AccountRow {
                source_account: "QBO-REV".into(),
                name: "Subscription Revenue".into(),
                kind: "Income".into(),
                parent: None,
            },
            AccountRow {
                source_account: "QBO-PAY".into(),
                name: "Salaries".into(),
                kind: "Expense".into(),
                parent: None,
            },
        ],
        members: vec![],
        trial_balance: vec![
            TbRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-CASH".into(),
                segments: BTreeMap::new(),
                debit: cash_d,
                credit: Dec::ZERO,
                currency: "USD".into(),
                basis: "activity".into(),
                source_locator: Some("tb:1".into()),
            },
            TbRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-PAY".into(),
                segments: seg,
                debit: pay_d,
                credit: Dec::ZERO,
                currency: "USD".into(),
                basis: "activity".into(),
                source_locator: Some("tb:2".into()),
            },
            TbRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-REV".into(),
                segments: BTreeMap::new(),
                debit: Dec::ZERO,
                credit: rev_d,
                currency: "USD".into(),
                basis: "activity".into(),
                source_locator: Some("tb:3".into()),
            },
        ],
        journals: vec![],
        fx_rates: vec![],
        control_totals: vec![
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-CASH".into(),
                debit: cash_d,
                credit: Dec::ZERO,
                currency: "USD".into(),
            },
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-PAY".into(),
                debit: pay_d,
                credit: Dec::ZERO,
                currency: "USD".into(),
            },
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-REV".into(),
                debit: Dec::ZERO,
                credit: rev_d,
                currency: "USD".into(),
            },
        ],
    };
    s.seal();
    s
}

#[test]
fn tb_sync_ties_is_idempotent_and_reloads_cleanly() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::TrialBalance);
    let snap1 = tb_snapshot("snap-001", "700.00", "1000.00", "300.00");

    // 1. Dry-run commits nothing.
    let dry = sync_snapshot(&mut ws, &cfg, &snap1, &SyncOpts { periods: None, dry_run: true }).unwrap();
    assert!(dry.identity_ok);
    assert_eq!(dry.periods[0].status, "dry_run");
    assert!(ws.ledger.entries.is_empty());

    // 2. Real sync posts balanced TbLoad entry with provenance URI and confidence = 1.
    let rep = sync_snapshot(&mut ws, &cfg, &snap1, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    assert_eq!(rep.periods[0].entries_posted, 1);
    assert_eq!(ws.ledger.entries.len(), 1);
    assert_eq!(
        ws.ledger.entries[0].source_document.as_deref(),
        Some("quickbooks://realm1/trial_balance/snap-001")
    );
    assert_eq!(ws.ledger.entries[0].confidence, Some(Dec::ONE));
    assert!(ws.verify().unwrap() > 0);

    // 3. Re-syncing unchanged snapshot is a no-op (idempotent).
    let rep2 = sync_snapshot(&mut ws, &cfg, &snap1, &SyncOpts::default()).unwrap();
    assert_eq!(rep2.periods[0].status, "unchanged");
    assert_eq!(rep2.periods[0].entries_posted, 0);
    assert_eq!(ws.ledger.entries.len(), 1);

    // 4. Changed data in an open period reverses prior entry and posts new entry.
    let snap2 = tb_snapshot("snap-002", "800.00", "1100.00", "300.00");
    let rep3 = sync_snapshot(&mut ws, &cfg, &snap2, &SyncOpts::default()).unwrap();
    assert_eq!(rep3.periods[0].status, "reloaded");
    assert_eq!(rep3.periods[0].entries_reversed, 1);
    assert_eq!(rep3.periods[0].entries_posted, 1);
    // Original + reversal + new = 3 append-only entries.
    assert_eq!(ws.ledger.entries.len(), 3);
    let (_, tb) = ws.run("trial_balance_v1", &serde_json::json!({"book": "mgmt", "period": "2026-01"})).unwrap();
    assert!(tb.identity_ok);
    let cash_row = tb.rows.iter().find(|r| r[0].to_string() == "1000").unwrap();
    assert!(cash_row.iter().any(|c| c.to_string().starts_with("800")));
    let rev_row = tb.rows.iter().find(|r| r[0].to_string() == "4000").unwrap();
    assert!(rev_row.iter().any(|c| c.to_string().starts_with("1100")));
    assert!(status(&ws, Some("qbo_sandbox")).unwrap()["states"].as_array().unwrap().len() == 1);
}

#[test]
fn journal_grain_sync_ties() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::Journals);
    let mut snap = Snapshot {
        manifest: SnapshotManifest {
            snapshot_id: "j-001".into(),
            connector: "quickbooks".into(),
            account: "realm1".into(),
            grain: "journals".into(),
            extracted_at: "2026-12-02T00:00:00Z".into(),
            extracted_by: "quickbooks@0.1.1".into(),
            content_sha256: String::new(),
            row_counts: BTreeMap::new(),
        },
        accounts: vec![],
        members: vec![],
        trial_balance: vec![],
        journals: vec![
            JournalRow {
                source_entry_id: "JE-42".into(),
                line_no: 1,
                entity: "realm1".into(),
                period_key: "2026-02".into(),
                entry_date: "2026-02-15".into(),
                source_account: "QBO-CASH".into(),
                segments: BTreeMap::new(),
                debit: Dec::parse("500.00").unwrap(),
                credit: Dec::ZERO,
                txn_ccy: "USD".into(),
                memo: Some("Customer payment".into()),
                source_locator: Some("JE-42:1".into()),
            },
            JournalRow {
                source_entry_id: "JE-42".into(),
                line_no: 2,
                entity: "realm1".into(),
                period_key: "2026-02".into(),
                entry_date: "2026-02-15".into(),
                source_account: "QBO-REV".into(),
                segments: BTreeMap::new(),
                debit: Dec::ZERO,
                credit: Dec::parse("500.00").unwrap(),
                txn_ccy: "USD".into(),
                memo: Some("Subscription".into()),
                source_locator: Some("JE-42:2".into()),
            },
        ],
        fx_rates: vec![],
        control_totals: vec![
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-02".into(),
                source_account: "QBO-CASH".into(),
                debit: Dec::parse("500.00").unwrap(),
                credit: Dec::ZERO,
                currency: "USD".into(),
            },
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-02".into(),
                source_account: "QBO-REV".into(),
                debit: Dec::ZERO,
                credit: Dec::parse("500.00").unwrap(),
                currency: "USD".into(),
            },
        ],
    };
    snap.seal();

    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods[0].status, "new");
    let (_, tb) = ws.run("trial_balance_v1", &serde_json::json!({"book": "mgmt", "period": "2026-02"})).unwrap();
    assert!(tb.identity_ok);
    let cash_row = tb.rows.iter().find(|r| r[0].to_string() == "1000").unwrap();
    assert!(cash_row.iter().any(|c| c.to_string().starts_with("500")));
}

#[test]
fn unmapped_account_segment_and_control_mismatch_refuse_cleanly() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::TrialBalance);

    // 1. Unmapped account -> FTERN_MAP
    let mut bad_acct = tb_snapshot("bad-acct", "700.00", "1000.00", "300.00");
    bad_acct.trial_balance[0].source_account = "QBO-UNKNOWN".into();
    bad_acct.control_totals[0].source_account = "QBO-UNKNOWN".into();
    let e = sync_snapshot(&mut ws, &cfg, &bad_acct, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::Map);
    assert!(ws.ledger.entries.is_empty());

    // propose() surfaces it without writing.
    let prop = propose(&ws, &cfg, &bad_acct);
    assert!(prop.unmapped_accounts.iter().any(|(a, _, _)| a == "QBO-UNKNOWN"));

    // 2. Unmapped segment member -> FTERN_DOMAIN
    let mut bad_seg = tb_snapshot("bad-seg", "700.00", "1000.00", "300.00");
    bad_seg.trial_balance[1].segments.insert("department".into(), "NoSuchDept".into());
    let e = sync_snapshot(&mut ws, &cfg, &bad_seg, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::Domain);
    assert!(ws.ledger.entries.is_empty());

    // 3. Control-total mismatch -> FTERN_IDENTITY (nothing committed)
    let mut bad_ctrl = tb_snapshot("bad-ctrl", "700.00", "1000.00", "300.00");
    bad_ctrl.control_totals[0].debit = Dec::parse("700.01").unwrap();
    let e = sync_snapshot(&mut ws, &cfg, &bad_ctrl, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::Identity);
    assert!(ws.ledger.entries.is_empty());
}

#[test]
fn hard_closed_period_enforces_lock_unless_restatement_allowed() {
    let cfg = base_cfg(Grain::TrialBalance);
    let snap1 = tb_snapshot("s1", "700.00", "1000.00", "300.00");
    let snap2 = tb_snapshot("s2", "750.00", "1050.00", "300.00");

    // Without restatement: hard_closed refuses reload with FTERN_PERIOD_LOCK.
    let mut ws = ws_with_model(MODEL);
    sync_snapshot(&mut ws, &cfg, &snap1, &SyncOpts::default()).unwrap();
    ws.set_period_status("mgmt", "2026-01", PeriodStatus::HardClosed).unwrap();
    let e = sync_snapshot(&mut ws, &cfg, &snap2, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::PeriodLock);

    // With allow_restatement = true: reload succeeds as "restated".
    let mut ws2 = ws_with_model(MODEL_RESTATE);
    sync_snapshot(&mut ws2, &cfg, &snap1, &SyncOpts::default()).unwrap();
    ws2.set_period_status("mgmt", "2026-01", PeriodStatus::HardClosed).unwrap();
    let rep = sync_snapshot(&mut ws2, &cfg, &snap2, &SyncOpts::default()).unwrap();
    assert_eq!(rep.periods[0].status, "restated");
}

#[test]
fn snapshot_disk_roundtrip_and_tamper_detection() {
    let dir = std::env::temp_dir().join(format!("ftern-snap-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut snap = tb_snapshot("disk-1", "700.00", "1000.00", "300.00");
    snap.write_dir(&dir).unwrap();

    let loaded = Snapshot::read_dir(&dir).unwrap();
    assert_eq!(loaded.manifest.content_sha256, snap.manifest.content_sha256);

    // Tamper with data.json -> FTERN_TAMPER.
    let tampered = std::fs::read_to_string(dir.join("data.json")).unwrap().replace("700.00", "700.01");
    std::fs::write(dir.join("data.json"), tampered).unwrap();
    assert_eq!(Snapshot::read_dir(&dir).unwrap_err().code, Code::Tamper);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn security_network_gate_config_secrets_and_http_guards() {
    let ws = ws_with_model(MODEL);
    assert!(!ws.allow_remote_sources);
    assert_eq!(require_remote_allowed(&ws).unwrap_err().code, Code::Guard);

    // Config refuses embedded secrets.
    let bad_toml = "connector = \"quickbooks\"\nname = \"q\"\naccount = \"123\"\nclient_secret = \"supersecret\"\n";
    assert_eq!(ConnectorConfig::parse(bad_toml).unwrap_err().code, Code::Guard);

    // HttpClient refuses non-HTTPS external URLs and non-relative paths.
    assert_eq!(HttpClient::new("http://evil.example.com").unwrap_err().code, Code::Guard);
    let client = HttpClient::new("https://sandbox-quickbooks.api.intuit.com").unwrap();
    assert_eq!(client.get_json("https://evil.example.com/x", "tok", &[]).unwrap_err().code, Code::Guard);

    // Loopback mock server: verify redirect refusal, size cap, and bearer redaction.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req_buf = [0u8; 2048];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&req_buf[..n]);
            let resp = if req.starts_with("GET /redirect ") {
                "HTTP/1.1 302 Found\r\nLocation: https://evil.example.com\r\nContent-Length: 0\r\n\r\n".to_string()
            } else if req.starts_with("GET /big ") {
                let body = format!("{{\"x\":\"{}\"}}", "a".repeat(2048));
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
            } else {
                let body = "error echoing super_secret_token_999";
                format!("HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{body}", body.len())
            };
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mock = HttpClient::new(&format!("http://{addr}")).unwrap().with_max_body_bytes(256).with_max_retries(0);
    assert_eq!(mock.get_json("/redirect", "tok1234", &[]).unwrap_err().code, Code::Guard);
    assert_eq!(mock.get_json("/big", "tok1234", &[]).unwrap_err().code, Code::Limit);
    let err = mock.get_json("/err", "super_secret_token_999", &[]).unwrap_err();
    assert_eq!(err.code, Code::Connect);
    assert!(!err.message.contains("super_secret_token_999"), "token leaked: {}", err.message);
    let _ = handle.join();
}

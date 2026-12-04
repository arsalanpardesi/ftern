//! Connector core tests: snapshot replay, 3-way tie-out,
//! incremental idempotent sync, reloads, period locks, tamper detection, and HTTP security.

use ftern::Workspace;
use ftern_connect::http::HttpClient;
use ftern_connect::{
    AccountRow, ConnectorConfig, ConnectorKind, ControlTotalRow, Environment, Grain, JournalRow, SegmentRule, Snapshot, SnapshotManifest, SyncOpts, TbRow,
    default_periods, propose, require_remote_allowed, status, sync_snapshot,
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
            control_periods: vec![],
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
                basis: "activity".into(),
            },
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-PAY".into(),
                debit: pay_d,
                credit: Dec::ZERO,
                currency: "USD".into(),
                basis: "activity".into(),
            },
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-01".into(),
                source_account: "QBO-REV".into(),
                debit: Dec::ZERO,
                credit: rev_d,
                currency: "USD".into(),
                basis: "activity".into(),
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
            control_periods: vec![],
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
                basis: "activity".into(),
            },
            ControlTotalRow {
                entity: "realm1".into(),
                period_key: "2026-02".into(),
                source_account: "QBO-REV".into(),
                debit: Dec::ZERO,
                credit: Dec::parse("500.00").unwrap(),
                currency: "USD".into(),
                basis: "activity".into(),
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

// ---------------------------------------------------------------------------------------------
// Regression tests for the connector review fixes.
// ---------------------------------------------------------------------------------------------

const MODEL_FY: &str = r#"tern 1.0
model connect_fy
calendar Fiscal = monthly(start: 2025-12-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity { member US name "US" { currency: "USD" } }
dimension Department { members ["Eng", "Sales"] }
dimension Account {
  member "1000" name "Cash"              { type: asset, cf_class: cash }
  member "3100" name "Retained earnings" { type: equity, cf_class: financing, tags: "retained_earnings" }
  member "4000" name "Revenue"           { type: revenue }
  member "6000" name "Payroll"           { type: expense }
}
version Actual kind actual
"#;

fn ws_fy() -> Workspace {
    let mut ws = ws_with_model(MODEL_FY);
    ws.add_account_map(vec![AccountMapRow {
        book: "mgmt".into(),
        source: "QBO-RE".into(),
        account: "3100".into(),
    }])
    .unwrap();
    ws
}

fn d(s: &str) -> Dec {
    Dec::parse(s).unwrap()
}

/// A snapshot whose trial balance and controls are the given signed amounts
/// `(period, source_account, signed debit-positive amount)` on `basis`.
fn snapshot_of(id: &str, grain: &str, basis: &str, rows: &[(&str, &str, &str)]) -> Snapshot {
    let mut tb = vec![];
    let mut ctrl = vec![];
    for (p, a, v) in rows {
        let v = d(v);
        let (dr, cr) = if v.is_negative() { (Dec::ZERO, v.neg()) } else { (v, Dec::ZERO) };
        tb.push(TbRow {
            entity: "realm1".into(),
            period_key: (*p).into(),
            source_account: (*a).into(),
            segments: BTreeMap::new(),
            debit: dr,
            credit: cr,
            currency: "USD".into(),
            basis: basis.into(),
            source_locator: None,
        });
        ctrl.push(ControlTotalRow {
            entity: "realm1".into(),
            period_key: (*p).into(),
            source_account: (*a).into(),
            debit: dr,
            credit: cr,
            currency: "USD".into(),
            basis: basis.into(),
        });
    }
    let mut s = Snapshot {
        manifest: SnapshotManifest {
            snapshot_id: id.into(),
            connector: "quickbooks".into(),
            account: "realm1".into(),
            grain: grain.into(),
            extracted_at: "2026-12-02T00:00:00Z".into(),
            extracted_by: "quickbooks@test".into(),
            content_sha256: String::new(),
            row_counts: BTreeMap::new(),
            control_periods: vec![],
        },
        accounts: vec![],
        members: vec![],
        trial_balance: if grain == "trial_balance" { tb } else { vec![] },
        journals: vec![],
        fx_rates: vec![],
        control_totals: ctrl,
    };
    s.seal();
    s
}

fn jline(id: &str, period: &str, date: &str, acct: &str, v: &str) -> JournalRow {
    let v = d(v);
    let (dr, cr) = if v.is_negative() { (Dec::ZERO, v.neg()) } else { (v, Dec::ZERO) };
    JournalRow {
        source_entry_id: id.into(),
        line_no: 1,
        entity: "realm1".into(),
        period_key: period.into(),
        entry_date: date.into(),
        source_account: acct.into(),
        segments: BTreeMap::new(),
        debit: dr,
        credit: cr,
        txn_ccy: "USD".into(),
        memo: None,
        source_locator: None,
    }
}

/// Signed (debit positive) trial balance per account at a period end.
fn tb_at(ws: &mut Workspace, period: &str) -> BTreeMap<String, String> {
    let (_, tb) = ws.run("trial_balance_v1", &serde_json::json!({"book": "mgmt", "period": period})).unwrap();
    assert!(tb.identity_ok);
    tb.rows
        .iter()
        .map(|r| {
            let dr = d(r[3].to_string().split_whitespace().next().unwrap_or("0"));
            let cr = d(r[4].to_string().split_whitespace().next().unwrap_or("0"));
            (r[0].to_string(), dr.sub(&cr).unwrap().to_string())
        })
        .filter(|(_, v)| v != "0" && v != "0.00")
        .collect()
}

fn m(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(a, b)| ((*a).to_string(), (*b).to_string())).collect()
}

const DEC_JAN: &[(&str, &str, &str)] = &[
    // FY2025 year to date at December.
    ("2025-12", "QBO-CASH", "700.00"),
    ("2025-12", "QBO-PAY", "300.00"),
    ("2025-12", "QBO-REV", "-1000.00"),
    // January: income statement restarts; FY2025 profit (700) is in retained earnings.
    ("2026-01", "QBO-CASH", "900.00"),
    ("2026-01", "QBO-RE", "-700.00"),
    ("2026-01", "QBO-PAY", "50.00"),
    ("2026-01", "QBO-REV", "-250.00"),
];

#[test]
fn balance_tb_across_fiscal_year_closes_and_ties_every_period() {
    let mut ws = ws_fy();
    let cfg = base_cfg(Grain::TrialBalance);
    let snap = snapshot_of("fy-1", "trial_balance", "balance", DEC_JAN);
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert_eq!(rep.periods.len(), 2);

    // trial_balance_v1 equals the ERP trial balance at each period end.
    assert_eq!(tb_at(&mut ws, "2025-12"), m(&[("1000", "700.00"), ("4000", "-1000.00"), ("6000", "300.00")]));
    assert_eq!(
        tb_at(&mut ws, "2026-01"),
        m(&[("1000", "900.00"), ("3100", "-700.00"), ("4000", "-250.00"), ("6000", "50.00")])
    );
    assert!(
        ws.ledger
            .entries
            .iter()
            .any(|e| e.entry_type == ftern_ops::ledger::EntryType::Close && e.period == "2026-01")
    );

    // Idempotent.
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.periods.iter().all(|p| p.status == "unchanged"));
}

#[test]
fn balance_tb_change_reloads_dependent_periods_or_refuses() {
    let mut ws = ws_fy();
    let cfg = base_cfg(Grain::TrialBalance);
    sync_snapshot(&mut ws, &cfg, &snapshot_of("fy-1", "trial_balance", "balance", DEC_JAN), &SyncOpts::default()).unwrap();

    // December restated in the ERP (+50 cash, +50 revenue); January balances move with it.
    let changed: Vec<(&str, &str, &str)> = vec![
        ("2025-12", "QBO-CASH", "750.00"),
        ("2025-12", "QBO-PAY", "300.00"),
        ("2025-12", "QBO-REV", "-1050.00"),
        ("2026-01", "QBO-CASH", "950.00"),
        ("2026-01", "QBO-RE", "-750.00"),
        ("2026-01", "QBO-PAY", "50.00"),
        ("2026-01", "QBO-REV", "-250.00"),
    ];
    let snap2 = snapshot_of("fy-2", "trial_balance", "balance", &changed);

    // Syncing December alone would leave January's load stale: refused, nothing written.
    let n = ws.ledger.entries.len();
    let only_dec = SyncOpts {
        periods: Some(("2025-12".into(), "2025-12".into())),
        dry_run: false,
    };
    let e = sync_snapshot(&mut ws, &cfg, &snap2, &only_dec).unwrap_err();
    assert_eq!(e.code, Code::Domain, "{e}");
    assert_eq!(ws.ledger.entries.len(), n);

    // Syncing both reloads both, and every period still ties.
    let rep = sync_snapshot(&mut ws, &cfg, &snap2, &SyncOpts::default()).unwrap();
    assert!(rep.periods.iter().all(|p| p.status == "reloaded"), "{:?}", rep.periods);
    assert_eq!(tb_at(&mut ws, "2025-12"), m(&[("1000", "750.00"), ("4000", "-1050.00"), ("6000", "300.00")]));
    assert_eq!(
        tb_at(&mut ws, "2026-01"),
        m(&[("1000", "950.00"), ("3100", "-750.00"), ("4000", "-250.00"), ("6000", "50.00")])
    );
}

#[test]
fn journal_grain_ties_gross_lines_to_balance_controls_across_fiscal_year() {
    let mut ws = ws_fy();
    let cfg = base_cfg(Grain::Journals);
    let mut snap = snapshot_of("fy-j", "journals", "balance", DEC_JAN);
    // January journals: cash is debited and credited within the month.
    snap.journals = vec![
        jline("J1", "2026-01", "2026-01-10", "QBO-CASH", "250.00"),
        jline("J1", "2026-01", "2026-01-10", "QBO-REV", "-250.00"),
        jline("J2", "2026-01", "2026-01-20", "QBO-PAY", "50.00"),
        jline("J2", "2026-01", "2026-01-20", "QBO-CASH", "-50.00"),
    ];
    snap.manifest.control_periods = vec!["2025-12".into(), "2026-01".into()];
    snap.seal();
    let jan = SyncOpts {
        periods: Some(("2026-01".into(), "2026-01".into())),
        dry_run: false,
    };
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &jan).unwrap();
    assert_eq!(rep.periods[0].entries_posted, 2);

    // A dropped journal line breaks the tie.
    let mut ws2 = ws_fy();
    let mut bad = snap.clone();
    bad.journals.truncate(2);
    bad.seal();
    let e = sync_snapshot(&mut ws2, &cfg, &bad, &jan).unwrap_err();
    assert_eq!(e.code, Code::Identity, "{e}");
    assert!(ws2.ledger.entries.is_empty());
}

#[test]
fn journal_grain_with_activity_controls_nets_two_sided_accounts() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::Journals);
    let mut snap = snapshot_of(
        "j-act",
        "journals",
        "activity",
        &[
            ("2026-02", "QBO-CASH", "200.00"),
            ("2026-02", "QBO-REV", "-500.00"),
            ("2026-02", "QBO-PAY", "300.00"),
        ],
    );
    snap.journals = vec![
        jline("J1", "2026-02", "2026-02-03", "QBO-CASH", "500.00"),
        jline("J1", "2026-02", "2026-02-03", "QBO-REV", "-500.00"),
        jline("J2", "2026-02", "2026-02-27", "QBO-PAY", "300.00"),
        jline("J2", "2026-02", "2026-02-27", "QBO-CASH", "-300.00"),
    ];
    snap.seal();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
}

#[test]
fn sync_is_all_or_nothing_across_periods() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::TrialBalance);
    let rows = [
        ("2026-01", "QBO-CASH", "100.00"),
        ("2026-01", "QBO-REV", "-100.00"),
        ("2026-02", "QBO-CASH", "40.00"),
        ("2026-02", "QBO-REV", "-40.00"),
    ];
    let snap = snapshot_of("aon", "trial_balance", "activity", &rows);
    // February is hard-closed before its first sync.
    ws.set_period_status("mgmt", "2026-02", PeriodStatus::HardClosed).unwrap();
    let e = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::PeriodLock);
    assert!(ws.ledger.entries.is_empty(), "January was committed before February failed");
    assert!(status(&ws, None).unwrap()["states"].as_array().unwrap().is_empty());
}

#[test]
fn missing_prior_entry_refuses_reload() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::TrialBalance);
    // A state row (legacy key form) that names an entry the ledger does not have.
    let seq = ws.store.next_seq().unwrap();
    ws.store
        .exec(
            "INSERT INTO ftern.setting VALUES (?, ?, make_timestamp(?), ?)",
            &[
                ftern_store::DuckValue::Text("connect_state.qbo_sandbox.US.2026-01".into()),
                ftern_store::DuckValue::Text(r#"{"hash":"old","entry_ids":["JE-MISSING"]}"#.into()),
                ftern_store::DuckValue::BigInt(0),
                ftern_store::DuckValue::BigInt(seq),
            ],
        )
        .unwrap();
    let e = sync_snapshot(&mut ws, &cfg, &tb_snapshot("s", "700.00", "1000.00", "300.00"), &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::Reversal, "{e}");
    assert!(ws.ledger.entries.is_empty());
}

#[test]
fn snapshot_from_another_company_is_refused() {
    let mut ws = ws_with_model(MODEL);
    let cfg = base_cfg(Grain::TrialBalance);
    let mut snap = tb_snapshot("s", "700.00", "1000.00", "300.00");
    snap.manifest.account = "other-realm".into();
    snap.seal();
    assert_eq!(sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap_err().code, Code::Guard);
}

#[test]
fn snapshot_without_hash_is_tampered() {
    let dir = std::env::temp_dir().join(format!("ftern-snap-nohash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut snap = tb_snapshot("disk-2", "700.00", "1000.00", "300.00");
    snap.write_dir(&dir).unwrap();
    let mf = std::fs::read_to_string(dir.join("manifest.json")).unwrap();
    let mf = mf.replace(&snap.manifest.content_sha256, "");
    std::fs::write(dir.join("manifest.json"), mf).unwrap();
    let data = std::fs::read_to_string(dir.join("data.json")).unwrap().replace("700.00", "9700.00");
    std::fs::write(dir.join("data.json"), data).unwrap();
    assert_eq!(Snapshot::read_dir(&dir).unwrap_err().code, Code::Tamper);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn credentials_file_is_private_and_keeps_rotated_tokens() {
    let dir = std::env::temp_dir().join(format!("ftern-creds-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("credentials.json");
    ftern_connect::creds::save_oauth_tokens(&path, "q", Some("acc1"), Some("ref1"), Some(3600)).unwrap();
    ftern_connect::creds::save_oauth_tokens(&path, "q", Some("acc2"), None, None).unwrap();
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(v["q"]["access_token"], "acc2");
    assert_eq!(v["q"]["refresh_token"], "ref1");
    assert!(v["q"].get("access_expires_at").is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // No temporary files are left behind.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn http_base_url_cannot_smuggle_another_host() {
    for bad in [
        "http://localhost:1@evil.example.com",
        "http://127.0.0.1:80@evil.example.com",
        "https://api.xero.com@evil.example.com",
        "https://api.xero.com/path",
        "https://api.xero.com?x=1",
        "http://evil.example.com",
        "https://",
        "https://api.xero.com:notaport",
    ] {
        assert_eq!(HttpClient::new(bad).unwrap_err().code, Code::Guard, "{bad}");
    }
    for good in [
        "https://api.xero.com",
        "https://api.xero.com:443/",
        "http://127.0.0.1:8080",
        "http://localhost:9",
    ] {
        assert!(HttpClient::new(good).is_ok(), "{good}");
    }
}

#[test]
fn http_honours_retry_after_on_429() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for (i, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let resp = if i == 0 {
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\n\r\n".to_string()
            } else {
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 8\r\n\r\n{\"a\":1}\n".to_string()
            };
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let client = HttpClient::new(&format!("http://{addr}")).unwrap().with_max_retries(1);
    let t0 = std::time::Instant::now();
    let v = client.get_json("/x", "tok1234", &[]).unwrap();
    assert_eq!(v["a"], 1);
    assert!(t0.elapsed() >= std::time::Duration::from_millis(900), "Retry-After ignored");
}

#[test]
fn config_rejects_nested_secrets() {
    let t = "connector = \"quickbooks\"\nname = \"q\"\naccount = \"123\"\n[accounts]\nrefresh_token = \"x\"\n";
    assert_eq!(ConnectorConfig::parse(t).unwrap_err().code, Code::Guard);
}

#[test]
fn balance_period_with_no_rows_brings_the_ledger_to_zero() {
    let mut ws = ws_fy();
    let cfg = base_cfg(Grain::TrialBalance);
    // February's controls were extracted complete, but every account is zero, so the
    // extract has no rows for it (zero rows are omitted).
    let mut snap = snapshot_of("fy-z", "trial_balance", "balance", DEC_JAN);
    snap.manifest.control_periods = vec!["2025-12".into(), "2026-01".into(), "2026-02".into()];
    snap.seal();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    let feb = rep.periods.iter().find(|p| p.period == "2026-02").expect("February is processed");
    assert_eq!(feb.status, "new");
    assert!(tb_at(&mut ws, "2026-02").is_empty(), "{:?}", tb_at(&mut ws, "2026-02"));
    // January is untouched.
    assert_eq!(
        tb_at(&mut ws, "2026-01"),
        m(&[("1000", "900.00"), ("3100", "-700.00"), ("4000", "-250.00"), ("6000", "50.00")])
    );
}

#[test]
fn later_synced_period_missing_from_the_snapshot_is_stale() {
    let mut ws = ws_fy();
    let cfg = base_cfg(Grain::TrialBalance);
    let mut with_feb: Vec<(&str, &str, &str)> = DEC_JAN.to_vec();
    with_feb.extend([
        ("2026-02", "QBO-CASH", "1000.00"),
        ("2026-02", "QBO-RE", "-700.00"),
        ("2026-02", "QBO-PAY", "100.00"),
        ("2026-02", "QBO-REV", "-400.00"),
    ]);
    sync_snapshot(&mut ws, &cfg, &snapshot_of("s1", "trial_balance", "balance", &with_feb), &SyncOpts::default()).unwrap();

    // January changes in a snapshot that does not contain February. The requested range
    // covers February, but February is not in the snapshot, so it cannot be reloaded.
    let mut changed: Vec<(&str, &str, &str)> = DEC_JAN.to_vec();
    changed[3] = ("2026-01", "QBO-CASH", "950.00");
    changed[6] = ("2026-01", "QBO-REV", "-300.00");
    let snap2 = snapshot_of("s2", "trial_balance", "balance", &changed);
    let n = ws.ledger.entries.len();
    let opts = SyncOpts {
        periods: Some(("2025-12".into(), "2026-02".into())),
        dry_run: false,
    };
    let e = sync_snapshot(&mut ws, &cfg, &snap2, &opts).unwrap_err();
    assert_eq!(e.code, Code::Domain, "{e}");
    assert_eq!(e.cells, ["2026-02"]);
    assert_eq!(ws.ledger.entries.len(), n);
}

#[test]
fn default_period_range_is_open_periods_plus_last_hard_closed() {
    let mut ws = ws_fy();
    let today = ftern_types::Date::parse("2026-03-15").unwrap();
    let r = |ws: &Workspace| default_periods(ws, "mgmt", today).unwrap();
    assert_eq!(r(&ws), ("2025-12".to_string(), "2026-03".to_string()));
    ws.set_period_status("mgmt", "2025-12", PeriodStatus::HardClosed).unwrap();
    assert_eq!(r(&ws), ("2025-12".to_string(), "2026-03".to_string()));
    ws.set_period_status("mgmt", "2026-01", PeriodStatus::HardClosed).unwrap();
    assert_eq!(r(&ws), ("2026-01".to_string(), "2026-03".to_string()));
    // Before the calendar starts there is nothing to sync.
    let e = default_periods(&ws, "mgmt", ftern_types::Date::parse("2025-01-01").unwrap()).unwrap_err();
    assert_eq!(e.code, Code::Domain);
}

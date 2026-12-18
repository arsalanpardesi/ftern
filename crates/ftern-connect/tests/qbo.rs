//! QuickBooks Online connector integration tests over a local loopback mock HTTP server
//! (zero external network calls).
//!
//! The mock behaves like QuickBooks: report rows carry internal account ids (`Id`), which
//! differ from account numbers (`AcctNum`); `TrialBalance` returns balances at the end date
//! (cumulative); journals move one account on both sides within a month.

use ftern::Workspace;
use ftern_connect::creds::OAuthCreds;
use ftern_connect::{Connector, ConnectorConfig, ConnectorKind, Environment, Grain, QuickBooks, SyncOpts, sync_snapshot};
use ftern_ops::ledger::AccountMapRow;
use ftern_types::Code;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

#[derive(Default)]
struct Counters {
    token_calls: AtomicUsize,
    unauthorized: AtomicUsize,
    total_override: AtomicUsize,
    /// Non-zero: the company has multicurrency on; its value selects the EUR rate set.
    multicurrency: AtomicUsize,
    /// Non-zero: the P&L by class disagrees with the trial balance.
    bad_segments: AtomicUsize,
}

/// `ProfitAndLoss` year to date by class for January (Services is income, Payroll expense).
fn pl_by_class(bad: bool) -> J {
    let ent = if bad { "999.00" } else { "1,000.00" };
    let total = if bad { "1,499.00" } else { "1,500.00" };
    json!({
        "Columns": {"Column": [
            {"ColTitle": "", "ColType": "Account"},
            {"ColTitle": "Enterprise", "ColType": "Money", "MetaData": [{"Name": "ColKey", "Value": "C1"}]},
            {"ColTitle": "Not Specified", "ColType": "Money", "MetaData": [{"Name": "ColKey", "Value": "0"}]},
            {"ColTitle": "Total", "ColType": "Money", "MetaData": [{"Name": "ColKey", "Value": "total"}]}
        ]},
        "Rows": {"Row": [
            {"type": "Section", "Rows": {"Row": [
                {"type": "Data", "ColData": [{"id": "2", "value": "Services"}, {"value": ent}, {"value": "500.00"}, {"value": total}]}
            ]}},
            {"type": "Section", "Rows": {"Row": [
                {"type": "Data", "ColData": [{"id": "3", "value": "Payroll"}, {"value": "249.50"}, {"value": ""}, {"value": "249.50"}]}
            ]}}
        ]}
    })
}

fn tb_row(id: &str, name: &str, dr: &str, cr: &str) -> J {
    json!({"ColData": [{"id": id, "value": name}, {"value": dr}, {"value": cr}]})
}

/// Trial balance at a period end (cumulative), in QuickBooks' report shape with the grand
/// total in a `GrandTotal` section summary.
fn trial_balance(end: &str, bad_total: bool) -> J {
    let (rows, td, tc): (Vec<J>, &str, &str) = match end {
        "2026-01-31" => (
            vec![
                tb_row("1", "Checking", "1,250.50", ""),
                tb_row("3", "Payroll", "249.50", ""),
                tb_row("2", "Services", "", "1,500.00"),
            ],
            "1,500.00",
            "1,500.00",
        ),
        "2026-02-28" => (
            vec![
                tb_row("1", "Checking", "1,450.50", ""),
                tb_row("3", "Payroll", "549.50", ""),
                tb_row("2", "Services", "", "2,000.00"),
            ],
            "2,000.00",
            "2,000.00",
        ),
        _ => (vec![], "0.00", "0.00"),
    };
    let td = if bad_total { "9,999.00" } else { td };
    json!({
        "Header": {"Currency": "USD"},
        "Rows": {"Row": [{
            "type": "Section",
            "group": "GrandTotal",
            "Rows": {"Row": rows},
            "Summary": {"ColData": [{"value": "TOTAL"}, {"value": td}, {"value": tc}]}
        }]}
    })
}

#[allow(clippy::too_many_arguments)]
fn jr(date: &str, txn: &str, num: &str, memo: &str, acct_id: &str, acct: &str, dr: &str, cr: &str) -> J {
    json!({"ColData": [
        {"value": date}, {"id": txn, "value": "Journal Entry"}, {"value": num}, {"value": ""},
        {"value": memo}, {"id": acct_id, "value": acct}, {"value": dr}, {"value": cr}
    ]})
}

/// Journal report for a period: cash moves on both sides each month.
fn journal_report(start: &str) -> J {
    let rows = match start {
        "2026-01-01" => vec![
            jr("2026-01-15", "101", "101", "Jan rev", "1", "Checking", "1,500.00", ""),
            jr("", "", "", "Jan rev", "2", "Services", "", "1,500.00"),
            jr("2026-01-28", "102", "102", "Payroll", "3", "Payroll", "249.50", ""),
            jr("", "", "", "Payroll", "1", "Checking", "", "249.50"),
        ],
        "2026-02-01" => vec![
            jr("2026-02-10", "103", "103", "Feb rev", "1", "Checking", "500.00", ""),
            jr("", "", "", "Feb rev", "2", "Services", "", "500.00"),
            jr("2026-02-25", "104", "104", "Payroll", "3", "Payroll", "300.00", ""),
            jr("", "", "", "Payroll", "1", "Checking", "", "300.00"),
        ],
        _ => vec![],
    };
    json!({"Header": {"Currency": "USD"}, "Rows": {"Row": rows}})
}

fn query_param<'a>(path: &'a str, key: &str) -> &'a str {
    path.split(['?', '&'])
        .find_map(|kv| kv.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
        .unwrap_or("")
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

/// Serve QuickBooks-like responses until the test process exits. A request bearing the token
/// `stale_token` or `expired_token` is refused with HTTP 401.
fn start_mock_qbo() -> (String, Arc<Counters>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let counters = Arc::new(Counters::default());
    let c = counters.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let req = read_http_request(&mut stream);
            let first = req.lines().next().unwrap_or("");
            let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
            let lower = req.to_ascii_lowercase();

            if !path.starts_with("/oauth2/") && (lower.contains("bearer stale_token") || lower.contains("bearer expired_token")) {
                c.unauthorized.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let body = if path.starts_with("/oauth2/v1/tokens/bearer") {
                c.token_calls.fetch_add(1, Ordering::SeqCst);
                json!({
                    "access_token": "mock_qbo_access_token",
                    "refresh_token": "mock_qbo_rotated_refresh",
                    "token_type": "bearer",
                    "expires_in": 3600
                })
            } else if path.contains("/companyinfo/") {
                json!({"CompanyInfo": {"CompanyName": "Sandbox Design Co", "FiscalYearStartMonth": "January"}})
            } else if path.contains("/preferences") {
                json!({"Preferences": {"CurrencyPrefs": {"MultiCurrencyEnabled": c.multicurrency.load(Ordering::SeqCst) > 0}}})
            } else if path.contains("FROM%20ExchangeRate") {
                let jan = path.contains("2026-01-31");
                let rate = match (c.multicurrency.load(Ordering::SeqCst), jan) {
                    (2, true) => json!(1.09),
                    (_, true) => json!(1.0825),
                    (_, false) => json!("1.0910"),
                };
                json!({"QueryResponse": {"ExchangeRate": [
                    {"SourceCurrencyCode": "EUR", "TargetCurrencyCode": "USD", "Rate": rate},
                    {"SourceCurrencyCode": "USD", "TargetCurrencyCode": "USD", "Rate": 1}
                ]}})
            } else if path.contains("/reports/ProfitAndLoss") {
                assert!(path.contains("summarize_column_by=Classes") && path.contains("start_date=2026-01-01"), "{path}");
                pl_by_class(c.bad_segments.load(Ordering::SeqCst) > 0)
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
                trial_balance(query_param(&path, "end_date"), c.total_override.load(Ordering::SeqCst) > 0)
            } else if path.contains("/reports/JournalReport") {
                journal_report(query_param(&path, "start_date"))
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
    (format!("http://{addr}"), counters)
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

fn creds(access: Option<&str>, refresh: Option<&str>, expires_at: Option<u64>) -> OAuthCreds {
    OAuthCreds {
        client_id: "cid".into(),
        client_secret: "csec".into(),
        access_token: access.map(String::from),
        refresh_token: refresh.map(String::from),
        access_expires_at: expires_at,
    }
}

fn ws_qbo() -> Workspace {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    // Mapped by account number: the connector translates QuickBooks' internal ids.
    ws.add_account_map(
        ["1000", "4000", "6000"]
            .iter()
            .map(|a| AccountMapRow {
                book: "mgmt".into(),
                source: (*a).into(),
                account: (*a).into(),
            })
            .collect(),
    )
    .unwrap();
    ws
}

/// Signed (debit positive) trial balance per account at a period end, from trial_balance_v1.
fn tb_at(ws: &mut Workspace, period: &str) -> BTreeMap<String, String> {
    let (_, tb) = ws.run("trial_balance_v1", &json!({"book": "mgmt", "period": period})).unwrap();
    assert!(tb.identity_ok);
    tb.rows
        .iter()
        .map(|r| {
            let d = ftern_types::Dec::parse(r[3].to_string().split_whitespace().next().unwrap_or("0")).unwrap();
            let c = ftern_types::Dec::parse(r[4].to_string().split_whitespace().next().unwrap_or("0")).unwrap();
            (r[0].to_string(), d.sub(&c).unwrap().to_string())
        })
        .collect()
}

#[test]
fn qbo_tb_grain_multi_month_does_not_double_count_balances() {
    let (base, counters) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(None, Some("rtok"), None));
    let cfg = qbo_cfg(Grain::TrialBalance);

    let info = qbo.test_connection(&cfg).unwrap();
    assert_eq!(info["company_name"], json!("Sandbox Design Co"));

    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-02".into()))).unwrap();
    // Internal ids are translated to account numbers everywhere.
    let accts: Vec<&str> = snap.accounts.iter().map(|a| a.source_account.as_str()).collect();
    assert_eq!(accts, ["1000", "4000", "6000"]);
    assert!(snap.trial_balance.iter().all(|r| ["1000", "4000", "6000"].contains(&r.source_account.as_str())));
    assert!(snap.trial_balance.iter().all(|r| r.basis == "balance"));
    assert_eq!(snap.trial_balance.len(), 6);

    let mut ws = ws_qbo();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert_eq!(rep.periods.len(), 2);
    assert!(rep.periods.iter().all(|p| p.status == "new"));

    // The ledger equals QuickBooks' trial balance at each period end: no double counting.
    let jan = tb_at(&mut ws, "2026-01");
    assert_eq!(jan["1000"], "1250.50");
    assert_eq!(jan["6000"], "249.50");
    assert_eq!(jan["4000"], "-1500.00");
    let feb = tb_at(&mut ws, "2026-02");
    assert_eq!(feb["1000"], "1450.50");
    assert_eq!(feb["6000"], "549.50");
    assert_eq!(feb["4000"], "-2000.00");

    // Re-extracting the same data is idempotent.
    let snap2 = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-02".into()))).unwrap();
    let rep2 = sync_snapshot(&mut ws, &cfg, &snap2, &SyncOpts::default()).unwrap();
    assert!(rep2.periods.iter().all(|p| p.status == "unchanged"), "{:?}", rep2.periods);
    assert!(counters.token_calls.load(Ordering::SeqCst) >= 2);
}

#[test]
fn qbo_report_total_mismatch_fails_extract() {
    let (base, counters) = start_mock_qbo();
    counters.total_override.store(1, Ordering::SeqCst);
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("good"), None, None));
    let e = qbo
        .extract(&qbo_cfg(Grain::TrialBalance), Some(&("2026-01".into(), "2026-01".into())))
        .unwrap_err();
    assert_eq!(e.code, Code::Identity, "{e}");
}

#[test]
fn qbo_journal_grain_ties_two_sided_accounts_to_tb_movement() {
    let (base, _) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("direct_token"), None, None));
    let cfg = qbo_cfg(Grain::Journals);

    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-02".into()))).unwrap();
    assert_eq!(snap.journals.len(), 8);
    // Controls for the month before the range are extracted too.
    assert_eq!(snap.manifest.control_periods, ["2025-12", "2026-01", "2026-02"]);
    assert!(snap.journals.iter().all(|j| ["1000", "4000", "6000"].contains(&j.source_account.as_str())));

    let mut ws = ws_qbo();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert!(rep.identity_ok);
    assert_eq!(rep.periods.len(), 2);
    assert_eq!(rep.periods[0].entries_posted, 2);
    let feb = tb_at(&mut ws, "2026-02");
    assert_eq!(feb["1000"], "1450.50");
    assert_eq!(feb["4000"], "-2000.00");
}

#[test]
fn qbo_refreshes_and_retries_once_on_401() {
    let (base, counters) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("stale_token"), Some("rtok"), None));
    let info = qbo.test_connection(&qbo_cfg(Grain::TrialBalance)).unwrap();
    assert_eq!(info["company_name"], json!("Sandbox Design Co"));
    assert_eq!(counters.unauthorized.load(Ordering::SeqCst), 1);
    assert_eq!(counters.token_calls.load(Ordering::SeqCst), 1);

    // Without a refresh token the 401 surfaces as an authentication error.
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("stale_token"), None, None));
    let e = qbo.test_connection(&qbo_cfg(Grain::TrialBalance)).unwrap_err();
    assert!(ftern_connect::http::is_auth_failure(&e), "{e}");
}

#[test]
fn qbo_expired_saved_token_is_refreshed_before_use() {
    let (base, counters) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("expired_token"), Some("rtok"), Some(1)));
    qbo.test_connection(&qbo_cfg(Grain::TrialBalance)).unwrap();
    assert_eq!(counters.unauthorized.load(Ordering::SeqCst), 0, "expired token was sent");
    assert_eq!(counters.token_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn qbo_authorize_url_is_encoded() {
    let u = QuickBooks::authorize_url("id 1", "http://localhost:8787/callback", "abc");
    assert!(u.contains("client_id=id%201"));
    assert!(u.contains("redirect_uri=http%3A%2F%2Flocalhost%3A8787%2Fcallback"));
}

const MODEL_SEG: &str = r#"tern 1.0
model qbo_seg
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity { member US name "US" { currency: "USD" } }
dimension Class { members ["Enterprise", "SMB"] }
dimension Account {
  member "1000" name "Cash"    { type: asset, cf_class: cash }
  member "4000" name "Revenue" { type: revenue }
  member "6000" name "Payroll" { type: expense }
}
version Actual kind actual
"#;

#[test]
fn qbo_fx_rates_load_once_and_conflicts_are_refused() {
    let (base, counters) = start_mock_qbo();
    counters.multicurrency.store(1, Ordering::SeqCst);
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("good"), None, None));
    let cfg = qbo_cfg(Grain::TrialBalance);
    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-02".into()))).unwrap();
    let fx: Vec<(String, String, String)> = snap
        .fx_rates
        .iter()
        .map(|r| (r.valid_from.clone(), r.valid_to.clone(), r.price.to_string()))
        .collect();
    assert_eq!(
        fx,
        [
            ("2026-01-01".into(), "2026-02-01".into(), "1.0825".into()),
            ("2026-02-01".into(), "2026-03-01".into(), "1.0910".into())
        ]
    );

    let mut ws = ws_qbo();
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert_eq!(rep.rates_added, 2);
    let jan = ws
        .rates
        .lookup("EUR", "USD", "closing", ftern_types::Date::parse("2026-01-31").unwrap())
        .unwrap();
    assert_eq!(jan.price.to_string(), "1.0825");

    // Re-sync: the same rates are already there.
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert_eq!(rep.rates_added, 0);

    // The ERP's January rate changed: rates are append-only, so the sync refuses.
    counters.multicurrency.store(2, Ordering::SeqCst);
    let snap2 = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-02".into()))).unwrap();
    let n = ws.ledger.entries.len();
    let e = sync_snapshot(&mut ws, &cfg, &snap2, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::Overlap, "{e}");
    assert_eq!(ws.ledger.entries.len(), n);
}

fn seg_cfg() -> ConnectorConfig {
    let mut cfg = qbo_cfg(Grain::TrialBalance);
    let mut members = BTreeMap::new();
    members.insert("C1".to_string(), "Enterprise".to_string());
    cfg.segments.insert(
        "Class".into(),
        ftern_connect::SegmentRule {
            segment: "class".into(),
            members,
        },
    );
    cfg
}

#[test]
fn qbo_trial_balance_splits_income_statement_by_class_and_ties() {
    let (base, _) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("good"), None, None));
    let cfg = seg_cfg();
    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    let mut rows: Vec<(String, Option<String>, String, String)> = snap
        .trial_balance
        .iter()
        .map(|r| {
            (
                r.source_account.clone(),
                r.segments.get("class").cloned(),
                r.debit.to_string(),
                r.credit.to_string(),
            )
        })
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("1000".into(), None, "1250.50".into(), "0".into()),
            ("4000".into(), None, "0".into(), "500.00".into()),
            ("4000".into(), Some("C1".into()), "0".into(), "1000.00".into()),
            ("6000".into(), Some("C1".into()), "249.50".into(), "0".into()),
        ]
    );

    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL_SEG.into())]).unwrap();
    ws.add_account_map(
        ["1000", "4000", "6000"]
            .iter()
            .map(|a| AccountMapRow {
                book: "mgmt".into(),
                source: (*a).into(),
                account: (*a).into(),
            })
            .collect(),
    )
    .unwrap();
    sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    let rev_by_class: Vec<(Option<String>, String)> = ws
        .ledger
        .entries
        .iter()
        .flat_map(|e| e.lines.iter())
        .filter(|l| l.account == "4000")
        .map(|l| (l.dims.get("Class").cloned(), l.credit.to_string()))
        .collect();
    assert!(rev_by_class.contains(&(Some("Enterprise".into()), "1000.00".into())), "{rev_by_class:?}");
    assert!(rev_by_class.contains(&(None, "500.00".into())), "{rev_by_class:?}");
}

#[test]
fn qbo_segments_that_do_not_add_up_fail_the_segment_tie() {
    let (base, counters) = start_mock_qbo();
    counters.bad_segments.store(1, Ordering::SeqCst);
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("good"), None, None));
    let cfg = seg_cfg();
    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap();
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL_SEG.into())]).unwrap();
    ws.add_account_map(
        ["1000", "4000", "6000"]
            .iter()
            .map(|a| AccountMapRow {
                book: "mgmt".into(),
                source: (*a).into(),
                account: (*a).into(),
            })
            .collect(),
    )
    .unwrap();
    let e = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap_err();
    assert_eq!(e.code, Code::Identity, "{e}");
    assert!(e.cells.iter().any(|c| c.contains("account=4000")), "{:?}", e.cells);
    assert!(ws.ledger.entries.is_empty());
}

#[test]
fn qbo_two_segments_are_refused() {
    let mut cfg = seg_cfg();
    cfg.segments.insert(
        "Department".into(),
        ftern_connect::SegmentRule {
            segment: "department".into(),
            members: BTreeMap::new(),
        },
    );
    let (base, _) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("good"), None, None));
    let e = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-01".into()))).unwrap_err();
    assert_eq!(e.code, Code::Domain, "{e}");
}

#[test]
fn qbo_sync_writes_one_run_record() {
    let (base, _) = start_mock_qbo();
    let qbo = QuickBooks::with_mock_urls(&base, &base, creds(Some("good"), None, None));
    let cfg = qbo_cfg(Grain::TrialBalance);
    let snap = qbo.extract(&cfg, Some(&("2026-01".into(), "2026-02".into()))).unwrap();
    let mut ws = ws_qbo();
    let dry = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts { periods: None, dry_run: true }).unwrap();
    assert!(dry.run_id.is_none());
    let rep = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    let run_id = rep.run_id.clone().expect("run id");
    let rows = ws
        .store
        .rows(
            "SELECT rule_id, CAST(args AS VARCHAR) FROM ftern_run.run WHERE run_id = ?",
            &[ftern_store::DuckValue::Text(run_id.clone())],
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0], json!("connect_sync"));
    let detail = ws
        .store
        .rows(
            "SELECT CAST(row AS VARCHAR) FROM ftern_run.detail WHERE run_id = ? ORDER BY row_no",
            &[ftern_store::DuckValue::Text(run_id)],
        )
        .unwrap();
    assert_eq!(detail.len(), 2, "{detail:?}");
    assert!(detail[0][0].as_str().unwrap().contains("\"new\""), "{detail:?}");

    // An unchanged re-sync records its own run, listing the periods as unchanged.
    let rep2 = sync_snapshot(&mut ws, &cfg, &snap, &SyncOpts::default()).unwrap();
    assert_ne!(rep2.run_id, rep.run_id);
}

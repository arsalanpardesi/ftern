//! QuickBooks Online (QBO) connector (connectors_spec §5.2).
//!
//! Free developer sandbox: `https://developer.intuit.com` (Sandbox Company + OAuth 2.0).
//! Endpoints are fixed per environment (Sandbox or Production); only the validated realm ID
//! is interpolated into the path.

use crate::Connector;
use crate::config::{ConnectorConfig, ConnectorKind, Environment, Grain};
use crate::creds::{self, OAuthCreds};
use crate::http::HttpClient;
use crate::snapshot::{AccountRow, ControlTotalRow, JournalRow, MemberRow, Snapshot, SnapshotManifest, TbRow};
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

pub const QBO_SANDBOX_BASE: &str = "https://sandbox-quickbooks.api.intuit.com";
pub const QBO_PROD_BASE: &str = "https://quickbooks.api.intuit.com";
pub const QBO_TOKEN_BASE: &str = "https://oauth.platform.intuit.com";
pub const QBO_AUTH_URL: &str = "https://appcenter.intuit.com/connect/oauth2";
const QBO_MINOR: &str = "73";

/// QuickBooks Online connector implementation.
#[derive(Clone, Debug, Default)]
pub struct QuickBooks {
    /// Optional override for local loopback mock testing.
    api_base_override: Option<String>,
    token_base_override: Option<String>,
    creds_override: Option<OAuthCreds>,
}

impl QuickBooks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a client targeting local loopback mock servers (for integration testing).
    pub fn with_mock_urls(api_base: &str, token_base: &str, creds: OAuthCreds) -> Self {
        Self {
            api_base_override: Some(api_base.to_string()),
            token_base_override: Some(token_base.to_string()),
            creds_override: Some(creds),
        }
    }

    fn api_client(&self, cfg: &ConnectorConfig) -> Result<HttpClient> {
        let base = match &self.api_base_override {
            Some(b) => b.as_str(),
            None => match cfg.environment {
                Environment::Sandbox => QBO_SANDBOX_BASE,
                Environment::Production => QBO_PROD_BASE,
            },
        };
        HttpClient::new(base)
    }

    fn token_client(&self) -> Result<HttpClient> {
        let base = self.token_base_override.as_deref().unwrap_or(QBO_TOKEN_BASE);
        HttpClient::new(base)
    }

    fn creds(&self, cfg: &ConnectorConfig) -> Result<OAuthCreds> {
        if let Some(c) = &self.creds_override {
            return Ok(c.clone());
        }
        creds::load_oauth(&cfg.name, "FTERN_QBO")
    }

    /// Obtain a valid bearer token: uses `access_token` if present, otherwise refreshes via
    /// `refresh_token` and persists rotated tokens if `FTERN_CONNECT_CREDENTIALS` is set.
    fn bearer(&self, cfg: &ConnectorConfig) -> Result<String> {
        let c = self.creds(cfg)?;
        if let Some(tok) = c.access_token
            && !tok.is_empty()
        {
            return Ok(tok);
        }
        let refresh = c.refresh_token.as_deref().ok_or_else(|| {
            Error::new(Code::Connect, format!("no QuickBooks access_token or refresh_token for {:?}", cfg.name))
                .fix("Set FTERN_QBO_ACCESS_TOKEN or run `ftern connect auth <config>`.")
        })?;
        self.refresh_tokens(cfg, &c.client_id, &c.client_secret, refresh)
    }

    /// Exchange a refresh token for a new access + refresh token pair.
    pub fn refresh_tokens(&self, cfg: &ConnectorConfig, client_id: &str, client_secret: &str, refresh_token: &str) -> Result<String> {
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(Error::new(
                Code::Connect,
                "FTERN_QBO_CLIENT_ID and FTERN_QBO_CLIENT_SECRET are required to refresh tokens",
            ));
        }
        let client = self.token_client()?;
        let basic = format!("Basic {}", base64_encode(format!("{client_id}:{client_secret}").as_bytes()));
        let resp = client.post_form_json(
            "/oauth2/v1/tokens/bearer",
            Some(&basic),
            &[("grant_type", "refresh_token"), ("refresh_token", refresh_token)],
        )?;
        let access = resp
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::new(Code::Connect, "QuickBooks token response missing access_token"))?
            .to_string();
        let new_refresh = resp.get("refresh_token").and_then(|v| v.as_str());
        if let Some(path) = creds::credentials_file_path() {
            creds::save_oauth_tokens(&path, &cfg.name, Some(&access), new_refresh)?;
        }
        Ok(access)
    }

    /// Build the QuickBooks OAuth 2.0 authorization URL.
    pub fn authorize_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
        format!(
            "{QBO_AUTH_URL}?client_id={}&scope=com.intuit.quickbooks.accounting&redirect_uri={}&response_type=code&state={}",
            pct_encode(client_id),
            pct_encode(redirect_uri),
            pct_encode(state),
        )
    }

    /// Run a one-shot loopback OAuth 2.0 authorization code flow on `127.0.0.1:8787`, exchange
    /// the code for tokens, and save them to `FTERN_CONNECT_CREDENTIALS`.
    pub fn auth_loopback(&self, cfg: &ConnectorConfig, port: u16) -> Result<()> {
        let cred_path = creds::credentials_file_path().ok_or_else(|| {
            Error::new(Code::Connect, "FTERN_CONNECT_CREDENTIALS must be set to store rotated QuickBooks OAuth tokens")
                .fix("Export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json and retry.")
        })?;
        let c = self.creds(cfg)?;
        if c.client_id.is_empty() || c.client_secret.is_empty() {
            return Err(Error::new(Code::Connect, "FTERN_QBO_CLIENT_ID and FTERN_QBO_CLIENT_SECRET must be set"));
        }
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let state = format!("ftern-{}", ftern_store::now_us());
        let url = Self::authorize_url(&c.client_id, &redirect_uri, &state);
        eprintln!("Open this URL in your browser to authorize QuickBooks Online:\n  {url}\nWaiting on {redirect_uri} ...");

        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| Error::new(Code::Io, format!("cannot bind 127.0.0.1:{port}: {e}")))?;
        let (mut stream, _) = listener.accept().map_err(|e| Error::new(Code::Io, format!("accept failed: {e}")))?;
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req_line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
        let path_q = req_line.split_whitespace().nth(1).unwrap_or("");
        let query = path_q.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = parse_query_params(query);
        let got_state = params.get("state").map(String::as_str).unwrap_or("");
        let code = params.get("code").map(String::as_str).unwrap_or("");
        if got_state != state || code.is_empty() {
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 19\r\n\r\nAuthorization error");
            return Err(Error::new(Code::Connect, "OAuth callback missing valid code or state"));
        }
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 42\r\n\r\nftern authorized. You may close this tab.\n");

        let client = self.token_client()?;
        let basic = format!("Basic {}", base64_encode(format!("{}:{}", c.client_id, c.client_secret).as_bytes()));
        let resp = client.post_form_json(
            "/oauth2/v1/tokens/bearer",
            Some(&basic),
            &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &redirect_uri)],
        )?;
        let access = resp.get("access_token").and_then(|v| v.as_str());
        let refresh = resp.get("refresh_token").and_then(|v| v.as_str());
        if access.is_none() {
            return Err(Error::new(Code::Connect, "QuickBooks token exchange missing access_token"));
        }
        creds::save_oauth_tokens(&cred_path, &cfg.name, access, refresh)?;
        Ok(())
    }

    fn extract_accounts(&self, client: &HttpClient, realm: &str, bearer: &str) -> Result<Vec<AccountRow>> {
        let path = format!("/v3/company/{realm}/query?query=SELECT%20*%20FROM%20Account%20MAXRESULTS%201000&minorversion={QBO_MINOR}");
        let resp = client.get_json(&path, bearer, &[])?;
        let mut out = vec![];
        if let Some(arr) = resp.pointer("/QueryResponse/Account").and_then(|v| v.as_array()) {
            for a in arr {
                let id = a
                    .get("AcctNum")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| a.get("Id").and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_string();
                let name = a.get("Name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let kind = a.get("AccountType").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let parent = a.pointer("/ParentRef/value").and_then(|v| v.as_str()).map(String::from);
                if !id.is_empty() {
                    out.push(AccountRow {
                        source_account: id,
                        name,
                        kind,
                        parent,
                    });
                }
            }
        }
        Ok(out)
    }

    fn extract_members(&self, client: &HttpClient, realm: &str, bearer: &str) -> Result<Vec<MemberRow>> {
        let mut out = vec![];
        for (entity, dim) in [("Class", "class"), ("Department", "department")] {
            let path = format!("/v3/company/{realm}/query?query=SELECT%20*%20FROM%20{entity}%20MAXRESULTS%201000&minorversion={QBO_MINOR}");
            if let Ok(resp) = client.get_json(&path, bearer, &[])
                && let Some(arr) = resp.pointer(&format!("/QueryResponse/{entity}")).and_then(|v| v.as_array())
            {
                for item in arr {
                    let key = item.get("Id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let name = item.get("Name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let parent = item.pointer("/ParentRef/value").and_then(|v| v.as_str()).map(String::from);
                    if !key.is_empty() {
                        out.push(MemberRow {
                            dim: dim.into(),
                            key,
                            name,
                            parent,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    fn extract_tb_period(&self, client: &HttpClient, cfg: &ConnectorConfig, bearer: &str, period: &str) -> Result<(Vec<TbRow>, Vec<ControlTotalRow>)> {
        let (start, end) = period_bounds(period)?;
        let path = format!(
            "/v3/company/{}/reports/TrialBalance?start_date={start}&end_date={end}&accounting_method=Accrual&minorversion={QBO_MINOR}",
            cfg.account
        );
        let resp = client.get_json(&path, bearer, &[])?;
        let ccy = resp
            .pointer("/Header/Currency")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.currency)
            .to_string();

        let mut tb = vec![];
        let mut ctrl = vec![];
        if let Some(rows) = resp.pointer("/Rows/Row").and_then(|v| v.as_array()) {
            collect_qbo_tb_rows(rows, &cfg.account, period, &ccy, &mut tb, &mut ctrl)?;
        }
        Ok((tb, ctrl))
    }

    fn extract_journals_period(&self, client: &HttpClient, cfg: &ConnectorConfig, bearer: &str, period: &str) -> Result<Vec<JournalRow>> {
        let (start, end) = period_bounds(period)?;
        let path = format!(
            "/v3/company/{}/reports/JournalReport?start_date={start}&end_date={end}&minorversion={QBO_MINOR}",
            cfg.account
        );
        let resp = client.get_json(&path, bearer, &[])?;
        let ccy = resp
            .pointer("/Header/Currency")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.currency)
            .to_string();

        let mut out = vec![];
        if let Some(rows) = resp.pointer("/Rows/Row").and_then(|v| v.as_array()) {
            let mut cur_id = format!("QBO-{period}-0");
            let mut cur_date = end.clone();
            let mut line_no = 0u32;
            collect_qbo_journal_rows(rows, &cfg.account, period, &ccy, &mut cur_id, &mut cur_date, &mut line_no, &mut out)?;
        }
        Ok(out)
    }
}

impl Connector for QuickBooks {
    fn kind(&self) -> ConnectorKind {
        ConnectorKind::QuickBooks
    }

    fn test_connection(&self, cfg: &ConnectorConfig) -> Result<J> {
        let client = self.api_client(cfg)?;
        let bearer = self.bearer(cfg)?;
        let path = format!("/v3/company/{}/companyinfo/{}?minorversion={QBO_MINOR}", cfg.account, cfg.account);
        let resp = client.get_json(&path, &bearer, &[])?;
        let name = resp.pointer("/CompanyInfo/CompanyName").and_then(|v| v.as_str()).unwrap_or("unknown");
        Ok(json!({
            "ok": true,
            "connector": "quickbooks",
            "account": cfg.account,
            "company_name": name,
        }))
    }

    fn extract(&self, cfg: &ConnectorConfig, periods: Option<&(String, String)>) -> Result<Snapshot> {
        let client = self.api_client(cfg)?;
        let bearer = self.bearer(cfg)?;
        let accounts = self.extract_accounts(&client, &cfg.account, &bearer)?;
        let members = self.extract_members(&client, &cfg.account, &bearer)?;

        let p_list = expand_periods(periods)?;
        let mut trial_balance = vec![];
        let mut journals = vec![];
        let mut control_totals = vec![];

        for p in &p_list {
            let (tb, ctrl) = self.extract_tb_period(&client, cfg, &bearer, p)?;
            control_totals.extend(ctrl);
            match cfg.grain {
                Grain::TrialBalance => trial_balance.extend(tb),
                Grain::Journals => journals.extend(self.extract_journals_period(&client, cfg, &bearer, p)?),
            }
        }

        let now = ftern_store::now_us();
        let mut snap = Snapshot {
            manifest: SnapshotManifest {
                snapshot_id: format!("qbo-{now}"),
                connector: "quickbooks".into(),
                account: cfg.account.clone(),
                grain: cfg.grain.as_str().into(),
                extracted_at: ftern_types::format_timestamp_us(now),
                extracted_by: format!("quickbooks@{}", env!("CARGO_PKG_VERSION")),
                content_sha256: String::new(),
                row_counts: BTreeMap::new(),
            },
            accounts,
            members,
            trial_balance,
            journals,
            fx_rates: vec![],
            control_totals,
        };
        snap.seal();
        Ok(snap)
    }
}

fn collect_qbo_tb_rows(rows: &[J], realm: &str, period: &str, ccy: &str, tb: &mut Vec<TbRow>, ctrl: &mut Vec<ControlTotalRow>) -> Result<()> {
    for row in rows {
        if row.get("type").and_then(|v| v.as_str()) == Some("Section") {
            if let Some(sub) = row.pointer("/Rows/Row").and_then(|v| v.as_array()) {
                collect_qbo_tb_rows(sub, realm, period, ccy, tb, ctrl)?;
            }
            continue;
        }
        let Some(cols) = row.get("ColData").and_then(|v| v.as_array()) else {
            continue;
        };
        if cols.len() < 3 {
            continue;
        }
        let acct_id = cols[0]
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| cols[0].get("value").and_then(|v| v.as_str()))
            .unwrap_or("")
            .trim();
        if acct_id.is_empty() || acct_id.eq_ignore_ascii_case("TOTAL") {
            continue;
        }
        let dr = parse_qbo_dec(cols[1].get("value").and_then(|v| v.as_str()).unwrap_or(""))?;
        let cr = parse_qbo_dec(cols[2].get("value").and_then(|v| v.as_str()).unwrap_or(""))?;
        if dr == Dec::ZERO && cr == Dec::ZERO {
            continue;
        }
        tb.push(TbRow {
            entity: realm.into(),
            period_key: period.into(),
            source_account: acct_id.into(),
            segments: BTreeMap::new(),
            debit: dr,
            credit: cr,
            currency: ccy.into(),
            basis: "balance".into(),
            source_locator: Some(format!("qbo:tb:{period}:{acct_id}")),
        });
        ctrl.push(ControlTotalRow {
            entity: realm.into(),
            period_key: period.into(),
            source_account: acct_id.into(),
            debit: dr,
            credit: cr,
            currency: ccy.into(),
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_qbo_journal_rows(
    rows: &[J],
    realm: &str,
    period: &str,
    ccy: &str,
    cur_id: &mut String,
    cur_date: &mut String,
    line_no: &mut u32,
    out: &mut Vec<JournalRow>,
) -> Result<()> {
    for row in rows {
        if row.get("type").and_then(|v| v.as_str()) == Some("Section") {
            if let Some(sub) = row.pointer("/Rows/Row").and_then(|v| v.as_array()) {
                collect_qbo_journal_rows(sub, realm, period, ccy, cur_id, cur_date, line_no, out)?;
            }
            continue;
        }
        let Some(cols) = row.get("ColData").and_then(|v| v.as_array()) else {
            continue;
        };
        // Standard QBO JournalReport columns: [Date, TxnType, Num, Name, Memo, Account, Debit, Credit]
        if cols.len() < 8 {
            continue;
        }
        let dt_str = cols[0].get("value").and_then(|v| v.as_str()).unwrap_or("").trim();
        let txn_id = cols[1]
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| cols[2].get("value").and_then(|v| v.as_str()).filter(|s| !s.is_empty()));
        if !dt_str.is_empty() {
            *cur_date = dt_str.to_string();
        }
        if let Some(id) = txn_id {
            let new_id = format!("QBO-{id}");
            if new_id != *cur_id {
                *cur_id = new_id;
                *line_no = 0;
            }
        }
        let acct = cols[5]
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| cols[5].get("value").and_then(|v| v.as_str()))
            .unwrap_or("")
            .trim();
        if acct.is_empty() {
            continue;
        }
        let dr = parse_qbo_dec(cols[6].get("value").and_then(|v| v.as_str()).unwrap_or(""))?;
        let cr = parse_qbo_dec(cols[7].get("value").and_then(|v| v.as_str()).unwrap_or(""))?;
        if dr == Dec::ZERO && cr == Dec::ZERO {
            continue;
        }
        *line_no += 1;
        let memo = cols[4].get("value").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from);
        out.push(JournalRow {
            source_entry_id: cur_id.clone(),
            line_no: *line_no,
            entity: realm.into(),
            period_key: period.into(),
            entry_date: cur_date.clone(),
            source_account: acct.into(),
            segments: BTreeMap::new(),
            debit: dr,
            credit: cr,
            txn_ccy: ccy.into(),
            memo,
            source_locator: Some(format!("qbo:jr:{}:{}", cur_id, line_no)),
        });
    }
    Ok(())
}

fn parse_qbo_dec(s: &str) -> Result<Dec> {
    let cleaned = s.trim().replace(',', "");
    if cleaned.is_empty() {
        return Ok(Dec::ZERO);
    }
    Dec::parse(&cleaned)
}

pub(crate) fn period_bounds(period: &str) -> Result<(String, String)> {
    let (ys, ms) = period
        .split_once('-')
        .ok_or_else(|| Error::new(Code::Parse, format!("expected YYYY-MM period, got {period:?}")))?;
    let y: i32 = ys.parse().map_err(|_| Error::new(Code::Parse, format!("invalid year in {period:?}")))?;
    let m: u32 = ms.parse().map_err(|_| Error::new(Code::Parse, format!("invalid month in {period:?}")))?;
    let start = Date::from_ymd(y, m, 1)?;
    let end = start.end_of_month();
    Ok((start.to_string(), end.to_string()))
}

pub(crate) fn expand_periods(range: Option<&(String, String)>) -> Result<Vec<String>> {
    let Some((from, to)) = range else {
        return Err(Error::new(
            Code::Parse,
            "live connector extraction requires --periods FROM..TO (e.g. --periods 2026-01..2026-03)",
        ));
    };
    let (fy, fm) = from
        .split_once('-')
        .ok_or_else(|| Error::new(Code::Parse, format!("invalid start period {from:?}")))?;
    let (ty, tm) = to
        .split_once('-')
        .ok_or_else(|| Error::new(Code::Parse, format!("invalid end period {to:?}")))?;
    let mut y: i32 = fy.parse().map_err(|_| Error::new(Code::Parse, format!("invalid year in {from:?}")))?;
    let mut m: u32 = fm.parse().map_err(|_| Error::new(Code::Parse, format!("invalid month in {from:?}")))?;
    let end_y: i32 = ty.parse().map_err(|_| Error::new(Code::Parse, format!("invalid year in {to:?}")))?;
    let end_m: u32 = tm.parse().map_err(|_| Error::new(Code::Parse, format!("invalid month in {to:?}")))?;
    if (y, m) > (end_y, end_m) || !(1..=12).contains(&m) || !(1..=12).contains(&end_m) {
        return Err(Error::new(Code::Parse, format!("invalid period range {from}..{to}")));
    }
    let mut out = vec![];
    while (y, m) <= (end_y, end_m) {
        out.push(format!("{y:04}-{m:02}"));
        if m == 12 {
            y += 1;
            m = 1;
        } else {
            m += 1;
        }
    }
    Ok(out)
}

pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3f) as usize] as char } else { '=' });
    }
    out
}

pub(crate) fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn parse_query_params(q: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    map
}

//! Xero Accounting API v2.0 connector.
//!
//! Free developer sandbox: `https://developer.xero.com` (Demo Company + OAuth 2.0).
//! Endpoints are fixed (`api.xero.com`, `identity.xero.com`); every Accounting API call
//! sends the validated tenant ID in the `xero-tenant-id` header.

use crate::Connector;
use crate::config::{ConnectorConfig, ConnectorKind, Grain};
use crate::creds::{self, OAuthCreds};
use crate::http::HttpClient;
use crate::qbo::{base64_encode, expand_periods, parse_query_params, pct_encode, period_bounds};
use crate::snapshot::{AccountRow, ControlTotalRow, JournalRow, MemberRow, Snapshot, SnapshotManifest, TbRow};
use ftern_types::{Code, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

pub const XERO_API_BASE: &str = "https://api.xero.com";
pub const XERO_TOKEN_BASE: &str = "https://identity.xero.com";
pub const XERO_AUTH_URL: &str = "https://login.xero.com/identity/connect/authorize";
const XERO_SCOPES: &str = "offline_access accounting.reports.read accounting.journals.read accounting.settings.read";

/// Xero connector implementation.
#[derive(Clone, Debug, Default)]
pub struct Xero {
    api_base_override: Option<String>,
    token_base_override: Option<String>,
    creds_override: Option<OAuthCreds>,
}

impl Xero {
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

    fn api_client(&self) -> Result<HttpClient> {
        let base = self.api_base_override.as_deref().unwrap_or(XERO_API_BASE);
        HttpClient::new(base)
    }

    fn token_client(&self) -> Result<HttpClient> {
        let base = self.token_base_override.as_deref().unwrap_or(XERO_TOKEN_BASE);
        HttpClient::new(base)
    }

    fn creds(&self, cfg: &ConnectorConfig) -> Result<OAuthCreds> {
        if let Some(c) = &self.creds_override {
            return Ok(c.clone());
        }
        creds::load_oauth(&cfg.name, "FTERN_XERO")
    }

    fn bearer(&self, cfg: &ConnectorConfig) -> Result<String> {
        let c = self.creds(cfg)?;
        if let Some(tok) = c.access_token
            && !tok.is_empty()
        {
            return Ok(tok);
        }
        let refresh = c.refresh_token.as_deref().ok_or_else(|| {
            Error::new(Code::Connect, format!("no Xero access_token or refresh_token for {:?}", cfg.name))
                .fix("Set FTERN_XERO_ACCESS_TOKEN or run `ftern connect auth <config>`.")
        })?;
        self.refresh_tokens(cfg, &c.client_id, &c.client_secret, refresh)
    }

    pub fn refresh_tokens(&self, cfg: &ConnectorConfig, client_id: &str, client_secret: &str, refresh_token: &str) -> Result<String> {
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(Error::new(
                Code::Connect,
                "FTERN_XERO_CLIENT_ID and FTERN_XERO_CLIENT_SECRET are required to refresh tokens",
            ));
        }
        let client = self.token_client()?;
        let basic = format!("Basic {}", base64_encode(format!("{client_id}:{client_secret}").as_bytes()));
        let resp = client.post_form_json(
            "/connect/token",
            Some(&basic),
            &[("grant_type", "refresh_token"), ("refresh_token", refresh_token)],
        )?;
        let access = resp
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::new(Code::Connect, "Xero token response missing access_token"))?
            .to_string();
        let new_refresh = resp.get("refresh_token").and_then(|v| v.as_str());
        if let Some(path) = creds::credentials_file_path() {
            creds::save_oauth_tokens(&path, &cfg.name, Some(&access), new_refresh)?;
        }
        Ok(access)
    }

    pub fn authorize_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
        format!(
            "{XERO_AUTH_URL}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
            pct_encode(client_id),
            pct_encode(redirect_uri),
            pct_encode(XERO_SCOPES),
            pct_encode(state),
        )
    }

    pub fn auth_loopback(&self, cfg: &ConnectorConfig, port: u16) -> Result<()> {
        let cred_path = creds::credentials_file_path().ok_or_else(|| {
            Error::new(Code::Connect, "FTERN_CONNECT_CREDENTIALS must be set to store rotated Xero OAuth tokens")
                .fix("Export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json and retry.")
        })?;
        let c = self.creds(cfg)?;
        if c.client_id.is_empty() || c.client_secret.is_empty() {
            return Err(Error::new(Code::Connect, "FTERN_XERO_CLIENT_ID and FTERN_XERO_CLIENT_SECRET must be set"));
        }
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let state = format!("ftern-{}", ftern_store::now_us());
        let url = Self::authorize_url(&c.client_id, &redirect_uri, &state);
        eprintln!("Open this URL in your browser to authorize Xero:\n  {url}\nWaiting on {redirect_uri} ...");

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
            "/connect/token",
            Some(&basic),
            &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &redirect_uri)],
        )?;
        let access = resp.get("access_token").and_then(|v| v.as_str());
        let refresh = resp.get("refresh_token").and_then(|v| v.as_str());
        if access.is_none() {
            return Err(Error::new(Code::Connect, "Xero token exchange missing access_token"));
        }
        creds::save_oauth_tokens(&cred_path, &cfg.name, access, refresh)?;
        Ok(())
    }

    fn extract_accounts(&self, client: &HttpClient, tenant: &str, bearer: &str) -> Result<Vec<AccountRow>> {
        let resp = client.get_json("/api.xro/2.0/Accounts", bearer, &[("xero-tenant-id", tenant)])?;
        let mut out = vec![];
        if let Some(arr) = resp.get("Accounts").and_then(|v| v.as_array()) {
            for a in arr {
                let code = a
                    .get("Code")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| a.get("AccountID").and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_string();
                let name = a.get("Name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let kind = a.get("Type").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if !code.is_empty() {
                    out.push(AccountRow {
                        source_account: code,
                        name,
                        kind,
                        parent: None,
                    });
                }
            }
        }
        Ok(out)
    }

    fn extract_members(&self, client: &HttpClient, tenant: &str, bearer: &str) -> Result<Vec<MemberRow>> {
        let resp = client.get_json("/api.xro/2.0/TrackingCategories", bearer, &[("xero-tenant-id", tenant)])?;
        let mut out = vec![];
        if let Some(cats) = resp.get("TrackingCategories").and_then(|v| v.as_array()) {
            for cat in cats {
                let dim = cat.get("Name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if let Some(opts) = cat.get("Options").and_then(|v| v.as_array()) {
                    for o in opts {
                        let name = o.get("Name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        if !dim.is_empty() && !name.is_empty() {
                            out.push(MemberRow {
                                dim: dim.clone(),
                                key: name.clone(),
                                name,
                                parent: None,
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn extract_tb_period(&self, client: &HttpClient, cfg: &ConnectorConfig, bearer: &str, period: &str) -> Result<(Vec<TbRow>, Vec<ControlTotalRow>)> {
        let (_start, end) = period_bounds(period)?;
        let path = format!("/api.xro/2.0/Reports/TrialBalance?date={end}");
        let resp = client.get_json(&path, bearer, &[("xero-tenant-id", cfg.account.as_str())])?;
        let mut tb = vec![];
        let mut ctrl = vec![];
        if let Some(rows) = resp.pointer("/Reports/0/Rows").and_then(|v| v.as_array()) {
            collect_xero_tb_rows(rows, &cfg.account, period, &cfg.currency, &mut tb, &mut ctrl)?;
        }
        Ok((tb, ctrl))
    }

    fn extract_journals(&self, client: &HttpClient, cfg: &ConnectorConfig, bearer: &str, periods: &[String]) -> Result<Vec<JournalRow>> {
        let pset: std::collections::BTreeSet<&str> = periods.iter().map(String::as_str).collect();
        let mut out = vec![];
        let mut offset: u64 = 0;
        // Xero returns up to 100 journals per page, ordered by JournalNumber.
        for _ in 0..1000 {
            let path = if offset == 0 {
                "/api.xro/2.0/Journals".to_string()
            } else {
                format!("/api.xro/2.0/Journals?offset={offset}")
            };
            let resp = client.get_json(&path, bearer, &[("xero-tenant-id", cfg.account.as_str())])?;
            let Some(arr) = resp.get("Journals").and_then(|v| v.as_array()) else {
                break;
            };
            if arr.is_empty() {
                break;
            }
            let mut max_num = offset;
            for j in arr {
                let jnum = j.get("JournalNumber").and_then(|v| v.as_u64()).unwrap_or(0);
                if jnum > max_num {
                    max_num = jnum;
                }
                let jid = j
                    .get("JournalID")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .unwrap_or_else(|| format!("XERO-{jnum}"));
                let jdate = j.get("JournalDate").and_then(|v| v.as_str()).unwrap_or("");
                let period_key = if jdate.len() >= 7 { &jdate[..7] } else { "" };
                if !pset.contains(period_key) {
                    continue;
                }
                if let Some(lines) = j.get("JournalLines").and_then(|v| v.as_array()) {
                    for (idx, l) in lines.iter().enumerate() {
                        let acct = l
                            .get("AccountCode")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| l.get("AccountID").and_then(|v| v.as_str()))
                            .unwrap_or("");
                        if acct.is_empty() {
                            continue;
                        }
                        let amt = parse_xero_json_dec(l.get("NetAmount"))?;
                        if amt == Dec::ZERO {
                            continue;
                        }
                        let (dr, cr) = if amt.coef() >= 0 { (amt, Dec::ZERO) } else { (Dec::ZERO, amt.neg()) };
                        let mut segs = BTreeMap::new();
                        if let Some(tcs) = l.get("TrackingCategories").and_then(|v| v.as_array()) {
                            for tc in tcs {
                                if let (Some(k), Some(v)) = (tc.get("Name").and_then(|x| x.as_str()), tc.get("Option").and_then(|x| x.as_str())) {
                                    segs.insert(k.to_string(), v.to_string());
                                }
                            }
                        }
                        out.push(JournalRow {
                            source_entry_id: jid.clone(),
                            line_no: (idx + 1) as u32,
                            entity: cfg.account.clone(),
                            period_key: period_key.to_string(),
                            entry_date: jdate.to_string(),
                            source_account: acct.to_string(),
                            segments: segs,
                            debit: dr,
                            credit: cr,
                            txn_ccy: cfg.currency.clone(),
                            memo: l.get("Description").and_then(|v| v.as_str()).map(String::from),
                            source_locator: Some(format!("xero:j:{jnum}:{}", idx + 1)),
                        });
                    }
                }
            }
            if arr.len() < 100 || max_num <= offset {
                break;
            }
            offset = max_num;
        }
        Ok(out)
    }
}

impl Connector for Xero {
    fn kind(&self) -> ConnectorKind {
        ConnectorKind::Xero
    }

    fn test_connection(&self, cfg: &ConnectorConfig) -> Result<J> {
        let client = self.api_client()?;
        let bearer = self.bearer(cfg)?;
        let resp = client.get_json("/api.xro/2.0/Organisation", &bearer, &[("xero-tenant-id", cfg.account.as_str())])?;
        let name = resp.pointer("/Organisations/0/Name").and_then(|v| v.as_str()).unwrap_or("unknown");
        Ok(json!({
            "ok": true,
            "connector": "xero",
            "account": cfg.account,
            "organisation": name,
        }))
    }

    fn extract(&self, cfg: &ConnectorConfig, periods: Option<&(String, String)>) -> Result<Snapshot> {
        let client = self.api_client()?;
        let bearer = self.bearer(cfg)?;
        let accounts = self.extract_accounts(&client, &cfg.account, &bearer)?;
        let members = self.extract_members(&client, &cfg.account, &bearer)?;

        let p_list = expand_periods(periods)?;
        let mut trial_balance = vec![];
        let mut control_totals = vec![];
        for p in &p_list {
            let (tb, ctrl) = self.extract_tb_period(&client, cfg, &bearer, p)?;
            control_totals.extend(ctrl);
            if cfg.grain == Grain::TrialBalance {
                trial_balance.extend(tb);
            }
        }
        let journals = if cfg.grain == Grain::Journals {
            self.extract_journals(&client, cfg, &bearer, &p_list)?
        } else {
            vec![]
        };

        let now = ftern_store::now_us();
        let mut snap = Snapshot {
            manifest: SnapshotManifest {
                snapshot_id: format!("xero-{now}"),
                connector: "xero".into(),
                account: cfg.account.clone(),
                grain: cfg.grain.as_str().into(),
                extracted_at: ftern_types::format_timestamp_us(now),
                extracted_by: format!("xero@{}", env!("CARGO_PKG_VERSION")),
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

fn collect_xero_tb_rows(rows: &[J], tenant: &str, period: &str, ccy: &str, tb: &mut Vec<TbRow>, ctrl: &mut Vec<ControlTotalRow>) -> Result<()> {
    for row in rows {
        let rtype = row.get("RowType").and_then(|v| v.as_str()).unwrap_or("");
        if rtype == "Section" {
            if let Some(sub) = row.get("Rows").and_then(|v| v.as_array()) {
                collect_xero_tb_rows(sub, tenant, period, ccy, tb, ctrl)?;
            }
            continue;
        }
        if rtype != "Row" {
            continue;
        }
        let Some(cells) = row.get("Cells").and_then(|v| v.as_array()) else {
            continue;
        };
        // Xero TrialBalance columns: [Account, Debit, Credit, YTD Debit, YTD Credit]
        if cells.len() < 3 {
            continue;
        }
        let raw_name = cells[0].get("Value").and_then(|v| v.as_str()).unwrap_or("").trim();
        let acct = extract_xero_acct_code(raw_name, cells[0].get("Attributes"));
        if acct.is_empty() {
            continue;
        }
        let dr = parse_xero_str_dec(cells[1].get("Value").and_then(|v| v.as_str()).unwrap_or(""))?;
        let cr = parse_xero_str_dec(cells[2].get("Value").and_then(|v| v.as_str()).unwrap_or(""))?;
        if dr == Dec::ZERO && cr == Dec::ZERO {
            continue;
        }
        tb.push(TbRow {
            entity: tenant.into(),
            period_key: period.into(),
            source_account: acct.clone(),
            segments: BTreeMap::new(),
            debit: dr,
            credit: cr,
            currency: ccy.into(),
            basis: "balance".into(),
            source_locator: Some(format!("xero:tb:{period}:{acct}")),
        });
        ctrl.push(ControlTotalRow {
            entity: tenant.into(),
            period_key: period.into(),
            source_account: acct,
            debit: dr,
            credit: cr,
            currency: ccy.into(),
        });
    }
    Ok(())
}

/// Extract account code from Xero TrialBalance label (e.g. `"Sales (200)"` -> `"200"`), falling
/// back to the cell's `account` attribute or the full label.
fn extract_xero_acct_code(label: &str, attrs: Option<&J>) -> String {
    if let Some(open) = label.rfind('(')
        && label.ends_with(')')
        && open + 1 < label.len() - 1
    {
        return label[open + 1..label.len() - 1].trim().to_string();
    }
    if let Some(arr) = attrs.and_then(|v| v.as_array()) {
        for a in arr {
            if a.get("Id").and_then(|v| v.as_str()) == Some("account")
                && let Some(val) = a.get("Value").and_then(|v| v.as_str())
                && !val.is_empty()
            {
                return val.to_string();
            }
        }
    }
    label.to_string()
}

fn parse_xero_str_dec(s: &str) -> Result<Dec> {
    let cleaned = s.trim().replace(',', "");
    if cleaned.is_empty() {
        return Ok(Dec::ZERO);
    }
    Dec::parse(&cleaned)
}

fn parse_xero_json_dec(v: Option<&J>) -> Result<Dec> {
    match v {
        None | Some(J::Null) => Ok(Dec::ZERO),
        Some(J::String(s)) => parse_xero_str_dec(s),
        Some(J::Number(n)) => Dec::parse(&n.to_string()),
        Some(other) => Err(Error::new(Code::Connect, format!("unexpected Xero numeric field: {other}"))),
    }
}

//! Xero Accounting API v2.0 connector.
//!
//! Free developer sandbox: `https://developer.xero.com` (Demo Company + OAuth 2.0).
//! Endpoints are fixed (`api.xero.com`, `identity.xero.com`); every Accounting API call
//! sends the validated tenant ID in the `xero-tenant-id` header.
//!
//! Trial balances use the report's year-to-date columns (`YTD Debit`, `YTD Credit`): balance
//! sheet accounts cumulative, income statement accounts fiscal year to date, so
//! `basis = balance`. The report's `Total` row is checked against the sum of its account
//! rows. Journal-grain extracts also read the trial balance of the period before the range,
//! so the sync can tie each period's journals to the change in the trial balance.

use crate::Connector;
use crate::config::{ConnectorConfig, ConnectorKind, Grain};
use crate::creds::{self, OAuthCreds};
use crate::http::HttpClient;
use crate::oauth::{self, OAuthSpec, Session};
use crate::qbo::{check_report_total, expand_periods, period_bounds, prev_month};
use crate::snapshot::{AccountRow, ControlTotalRow, JournalRow, MemberRow, Snapshot, SnapshotManifest, TbRow};
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

pub const XERO_API_BASE: &str = "https://api.xero.com";
pub const XERO_TOKEN_BASE: &str = "https://identity.xero.com";
pub const XERO_AUTH_URL: &str = "https://login.xero.com/identity/connect/authorize";
/// Granular Xero OAuth 2.0 scopes (Xero replaced broad `accounting.reports.read` with
/// per-report scopes on 2026-03-02, and restricts `accounting.journals.read` to approved
/// apps, so journals scope is requested only when `grain = "journals"`).
const XERO_TB_SCOPES: &str = "offline_access accounting.settings.read accounting.reports.trialbalance.read";
const XERO_JOURNAL_SCOPES: &str = "offline_access accounting.settings.read accounting.reports.trialbalance.read accounting.journals.read";
/// Journals per page returned by the Xero Journals endpoint.
const XERO_JOURNAL_PAGE: usize = 100;
/// Most Journals pages read before the extract fails rather than truncating.
const XERO_MAX_JOURNAL_PAGES: usize = 5000;

const SPEC: OAuthSpec = OAuthSpec {
    vendor: "Xero",
    env_prefix: "FTERN_XERO",
    token_path: "/connect/token",
};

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
        creds::load_oauth(&cfg.name, SPEC.env_prefix)
    }

    fn session<'a>(&self, cfg: &'a ConnectorConfig) -> Result<Session<'a>> {
        Ok(Session::new(&SPEC, self.token_client()?, cfg, self.creds(cfg)?))
    }

    /// Least-privilege Xero OAuth 2.0 scopes required for `grain`.
    pub fn scopes_for(grain: Grain) -> &'static str {
        match grain {
            Grain::TrialBalance => XERO_TB_SCOPES,
            Grain::Journals => XERO_JOURNAL_SCOPES,
        }
    }

    pub fn authorize_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
        Self::authorize_url_for(client_id, redirect_uri, state, Grain::TrialBalance)
    }

    pub fn authorize_url_for(client_id: &str, redirect_uri: &str, state: &str, grain: Grain) -> String {
        format!(
            "{XERO_AUTH_URL}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}",
            oauth::pct_encode(client_id),
            oauth::pct_encode(redirect_uri),
            oauth::pct_encode(Self::scopes_for(grain)),
            oauth::pct_encode(state),
        )
    }

    pub fn auth_loopback(&self, cfg: &ConnectorConfig, port: u16) -> Result<()> {
        let c = self.creds(cfg)?;
        let path = oauth::require_credentials_path(&SPEC)?;
        let grain = cfg.grain;
        oauth::auth_loopback(
            &SPEC,
            &self.token_client()?,
            cfg,
            &c,
            port,
            &path,
            oauth::AUTH_TIMEOUT,
            move |cid, ruri, st| Self::authorize_url_for(cid, ruri, st, grain),
            |_| Ok(()),
        )
    }

    /// Accounts, plus the map from Xero `AccountID` to the source account key used throughout
    /// the snapshot (`Code` when set, otherwise `AccountID`).
    fn extract_accounts(&self, client: &HttpClient, s: &Session, tenant: &str) -> Result<(Vec<AccountRow>, BTreeMap<String, String>)> {
        let resp = s.call(|b| client.get_json("/api.xro/2.0/Accounts", b, &[("xero-tenant-id", tenant)]))?;
        let mut out = vec![];
        let mut keys = BTreeMap::new();
        for a in resp.get("Accounts").and_then(J::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            let id = a.get("AccountID").and_then(J::as_str).filter(|s| !s.is_empty());
            let code = a.get("Code").and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty());
            let Some(key) = code.or(id) else {
                continue;
            };
            if let Some(id) = id {
                keys.insert(id.to_string(), key.to_string());
            }
            out.push(AccountRow {
                source_account: key.to_string(),
                name: a.get("Name").and_then(J::as_str).unwrap_or("").to_string(),
                kind: a.get("Type").and_then(J::as_str).unwrap_or("").to_string(),
                parent: None,
            });
        }
        Ok((out, keys))
    }

    fn extract_members(&self, client: &HttpClient, s: &Session, tenant: &str) -> Result<Vec<MemberRow>> {
        let resp = s.call(|b| client.get_json("/api.xro/2.0/TrackingCategories", b, &[("xero-tenant-id", tenant)]))?;
        let mut out = vec![];
        for cat in resp.get("TrackingCategories").and_then(J::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            let dim = cat.get("Name").and_then(J::as_str).unwrap_or("").to_string();
            for o in cat.get("Options").and_then(J::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                let name = o.get("Name").and_then(J::as_str).unwrap_or("").to_string();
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
        Ok(out)
    }

    fn extract_tb_period(
        &self,
        client: &HttpClient,
        s: &Session,
        cfg: &ConnectorConfig,
        keys: &BTreeMap<String, String>,
        period: &str,
    ) -> Result<(Vec<TbRow>, Vec<ControlTotalRow>)> {
        let (_start, end) = period_bounds(period)?;
        let path = format!("/api.xro/2.0/Reports/TrialBalance?date={end}");
        let resp = s.call(|b| client.get_json(&path, b, &[("xero-tenant-id", cfg.account.as_str())]))?;
        let mut tb = vec![];
        let mut total = None;
        if let Some(rows) = resp.pointer("/Reports/0/Rows").and_then(J::as_array) {
            collect_xero_tb_rows(rows, keys, &cfg.account, period, &cfg.currency, &mut tb, &mut total)?;
        }
        check_report_total("Xero", period, &tb, total)?;
        let ctrl = tb
            .iter()
            .map(|r| ControlTotalRow {
                entity: r.entity.clone(),
                period_key: r.period_key.clone(),
                source_account: r.source_account.clone(),
                debit: r.debit,
                credit: r.credit,
                currency: r.currency.clone(),
                basis: "balance".into(),
            })
            .collect();
        Ok((tb, ctrl))
    }

    fn extract_journals(
        &self,
        client: &HttpClient,
        s: &Session,
        cfg: &ConnectorConfig,
        keys: &BTreeMap<String, String>,
        periods: &[String],
    ) -> Result<Vec<JournalRow>> {
        let pset: BTreeSet<&str> = periods.iter().map(String::as_str).collect();
        let mut out = vec![];
        let mut offset: u64 = 0;
        // Xero returns up to 100 journals per page, ordered by JournalNumber; `offset` is the
        // last JournalNumber read. There is no journal-date filter, so every page is read.
        for _ in 0..XERO_MAX_JOURNAL_PAGES {
            let path = if offset == 0 {
                "/api.xro/2.0/Journals".to_string()
            } else {
                format!("/api.xro/2.0/Journals?offset={offset}")
            };
            let resp = s.call(|b| client.get_json(&path, b, &[("xero-tenant-id", cfg.account.as_str())]))?;
            let arr = resp.get("Journals").and_then(J::as_array).map(Vec::as_slice).unwrap_or(&[]);
            if arr.is_empty() {
                return Ok(out);
            }
            let mut max_num = offset;
            for j in arr {
                let jnum = j
                    .get("JournalNumber")
                    .and_then(J::as_u64)
                    .ok_or_else(|| Error::new(Code::Connect, "Xero journal without a JournalNumber"))?;
                max_num = max_num.max(jnum);
                let jid = j
                    .get("JournalID")
                    .and_then(J::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| format!("XERO-{jnum}"));
                let raw_date = j.get("JournalDate").and_then(J::as_str).unwrap_or("");
                let jdate = parse_xero_date(raw_date)
                    .ok_or_else(|| Error::new(Code::Parse, format!("Xero journal {jnum} has an unreadable JournalDate {raw_date:?}")))?;
                let date_s = jdate.to_string();
                let period_key = &date_s[..7];
                if !pset.contains(period_key) {
                    continue;
                }
                for (idx, l) in j.get("JournalLines").and_then(J::as_array).map(Vec::as_slice).unwrap_or(&[]).iter().enumerate() {
                    let acct = match l.get("AccountID").and_then(J::as_str).and_then(|id| keys.get(id)) {
                        Some(k) => k.clone(),
                        None => l
                            .get("AccountCode")
                            .and_then(J::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| l.get("AccountID").and_then(J::as_str))
                            .unwrap_or("")
                            .to_string(),
                    };
                    if acct.is_empty() {
                        continue;
                    }
                    let amt = parse_xero_json_dec(l.get("NetAmount"))?;
                    if amt.is_zero() {
                        continue;
                    }
                    let (dr, cr) = if amt.is_negative() { (Dec::ZERO, amt.neg()) } else { (amt, Dec::ZERO) };
                    let mut segs = BTreeMap::new();
                    for tc in l.get("TrackingCategories").and_then(J::as_array).map(Vec::as_slice).unwrap_or(&[]) {
                        if let (Some(k), Some(v)) = (tc.get("Name").and_then(J::as_str), tc.get("Option").and_then(J::as_str)) {
                            segs.insert(k.to_string(), v.to_string());
                        }
                    }
                    out.push(JournalRow {
                        source_entry_id: jid.clone(),
                        line_no: (idx + 1) as u32,
                        entity: cfg.account.clone(),
                        period_key: period_key.to_string(),
                        entry_date: date_s.clone(),
                        source_account: acct,
                        segments: segs,
                        debit: dr,
                        credit: cr,
                        txn_ccy: cfg.currency.clone(),
                        memo: l.get("Description").and_then(J::as_str).map(String::from),
                        source_locator: Some(format!("xero:j:{jnum}:{}", idx + 1)),
                    });
                }
            }
            if arr.len() < XERO_JOURNAL_PAGE {
                return Ok(out);
            }
            if max_num <= offset {
                return Err(Error::new(Code::Connect, "Xero Journals paging did not advance"));
            }
            offset = max_num;
        }
        Err(Error::new(
            Code::Limit,
            format!("Xero journal extract exceeded {} journals", XERO_JOURNAL_PAGE * XERO_MAX_JOURNAL_PAGES),
        ))
    }
}

impl Connector for Xero {
    fn kind(&self) -> ConnectorKind {
        ConnectorKind::Xero
    }

    fn test_connection(&self, cfg: &ConnectorConfig) -> Result<J> {
        let client = self.api_client()?;
        let s = self.session(cfg)?;
        let resp = s.call(|b| client.get_json("/api.xro/2.0/Organisation", b, &[("xero-tenant-id", cfg.account.as_str())]))?;
        let name = resp.pointer("/Organisations/0/Name").and_then(J::as_str).unwrap_or("unknown");
        Ok(json!({
            "ok": true,
            "connector": "xero",
            "account": cfg.account,
            "organisation": name,
        }))
    }

    fn extract(&self, cfg: &ConnectorConfig, periods: Option<&(String, String)>) -> Result<Snapshot> {
        let client = self.api_client()?;
        let s = self.session(cfg)?;
        let (accounts, keys) = self.extract_accounts(&client, &s, &cfg.account)?;
        let members = self.extract_members(&client, &s, &cfg.account)?;

        let p_list = expand_periods(periods)?;
        let mut trial_balance = vec![];
        let mut control_totals = vec![];
        let mut control_periods = vec![];
        if cfg.grain == Grain::Journals {
            let before = prev_month(&p_list[0])?;
            let (_, ctrl) = self.extract_tb_period(&client, &s, cfg, &keys, &before)?;
            control_totals.extend(ctrl);
            control_periods.push(before);
        }
        for p in &p_list {
            let (tb, ctrl) = self.extract_tb_period(&client, &s, cfg, &keys, p)?;
            control_totals.extend(ctrl);
            control_periods.push(p.clone());
            if cfg.grain == Grain::TrialBalance {
                trial_balance.extend(tb);
            }
        }
        let journals = if cfg.grain == Grain::Journals {
            self.extract_journals(&client, &s, cfg, &keys, &p_list)?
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
                control_periods,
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

/// Parse a Xero date: ISO `YYYY-MM-DD[...]` or the JSON form `/Date(<ms>[+-]hhmm)/`
/// (milliseconds since the Unix epoch, UTC).
fn parse_xero_date(s: &str) -> Option<Date> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix("/Date(").and_then(|r| r.strip_suffix(")/")) {
        let digits_end = inner
            .char_indices()
            .find(|(i, c)| !(c.is_ascii_digit() || (*i == 0 && *c == '-')))
            .map_or(inner.len(), |(i, _)| i);
        let ms: i64 = inner[..digits_end].parse().ok()?;
        let days = ms.div_euclid(86_400_000);
        return Some(Date::from_ymd(1970, 1, 1).ok()?.add_days(i32::try_from(days).ok()?));
    }
    Date::parse(s.get(..10)?).ok()
}

fn collect_xero_tb_rows(
    rows: &[J],
    keys: &BTreeMap<String, String>,
    tenant: &str,
    period: &str,
    ccy: &str,
    tb: &mut Vec<TbRow>,
    total: &mut Option<(Dec, Dec)>,
) -> Result<()> {
    for row in rows {
        let rtype = row.get("RowType").and_then(J::as_str).unwrap_or("");
        if rtype == "Section" {
            if let Some(sub) = row.get("Rows").and_then(J::as_array) {
                collect_xero_tb_rows(sub, keys, tenant, period, ccy, tb, total)?;
            }
            continue;
        }
        if rtype != "Row" && rtype != "SummaryRow" {
            continue;
        }
        let Some(cells) = row.get("Cells").and_then(J::as_array) else {
            continue;
        };
        // Xero TrialBalance columns: [Account, Debit, Credit, YTD Debit, YTD Credit]
        if cells.len() < 5 {
            return Err(Error::new(
                Code::Connect,
                format!(
                    "Xero trial balance row for {period} has {} columns; expected 5 (with YTD Debit/Credit)",
                    cells.len()
                ),
            ));
        }
        let cell = |i: usize| cells[i].get("Value").and_then(J::as_str).unwrap_or("");
        let dr = parse_xero_str_dec(cell(3))?;
        let cr = parse_xero_str_dec(cell(4))?;
        let raw_name = cell(0).trim();
        if rtype == "SummaryRow" {
            if raw_name.eq_ignore_ascii_case("total") {
                *total = Some((dr, cr));
            }
            continue;
        }
        let acct = xero_tb_account(raw_name, cells[0].get("Attributes"), keys);
        if acct.is_empty() || (dr.is_zero() && cr.is_zero()) {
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
    }
    Ok(())
}

/// Source account key of a Xero TrialBalance row: the `account` attribute (`AccountID`)
/// through the accounts map; else the code in a `"Sales (200)"` label; else the label.
fn xero_tb_account(label: &str, attrs: Option<&J>, keys: &BTreeMap<String, String>) -> String {
    if let Some(arr) = attrs.and_then(J::as_array) {
        for a in arr {
            if a.get("Id").and_then(J::as_str) == Some("account")
                && let Some(val) = a.get("Value").and_then(J::as_str).filter(|v| !v.is_empty())
            {
                return keys.get(val).cloned().unwrap_or_else(|| val.to_string());
            }
        }
    }
    if let Some(open) = label.rfind('(')
        && label.ends_with(')')
        && open + 1 < label.len() - 1
    {
        return label[open + 1..label.len() - 1].trim().to_string();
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

/// Parse a Xero amount. A JSON number arrives from serde_json as a binary float; it is
/// converted at this boundary by shortest round-trip text, which is exact for Xero's amounts
/// (at most 4 decimals, well inside 15 significant digits).
fn parse_xero_json_dec(v: Option<&J>) -> Result<Dec> {
    match v {
        None | Some(J::Null) => Ok(Dec::ZERO),
        Some(J::String(s)) => parse_xero_str_dec(s),
        Some(J::Number(n)) => Dec::parse(&n.to_string()),
        Some(other) => Err(Error::new(Code::Connect, format!("unexpected Xero numeric field: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xero_dates() {
        assert_eq!(parse_xero_date("/Date(1768867200000+0000)/").unwrap().to_string(), "2026-01-20");
        assert_eq!(parse_xero_date("2026-01-20T00:00:00").unwrap().to_string(), "2026-01-20");
        assert!(parse_xero_date("/Date(x)/").is_none());
        assert!(parse_xero_date("").is_none());
    }

    #[test]
    fn xero_scopes_are_granular_and_least_privilege() {
        let tb = Xero::authorize_url_for("cid", "http://localhost:8787/callback", "st", Grain::TrialBalance);
        assert!(tb.contains("accounting.reports.trialbalance.read"), "{tb}");
        assert!(tb.contains("accounting.settings.read"), "{tb}");
        assert!(!tb.contains("accounting.reports.read"), "deprecated broad scope in {tb}");
        assert!(!tb.contains("accounting.journals.read"), "restricted journals scope in TB auth: {tb}");

        let jr = Xero::authorize_url_for("cid", "http://localhost:8787/callback", "st", Grain::Journals);
        assert!(jr.contains("accounting.reports.trialbalance.read"), "{jr}");
        assert!(jr.contains("accounting.journals.read"), "{jr}");
    }
}

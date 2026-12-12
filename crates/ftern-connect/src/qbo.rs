//! QuickBooks Online (QBO) connector.
//!
//! Free developer sandbox: `https://developer.intuit.com` (Sandbox Company + OAuth 2.0).
//! Endpoints are fixed per environment (Sandbox or Production); only the validated realm ID
//! is interpolated into the path.
//!
//! Trial balances come from the `TrialBalance` report, whose amounts are balances at period
//! end (`basis = balance`); the report is also QuickBooks' own control total, and its
//! `TOTAL` row is checked against the sum of its account rows. Journal-grain extracts also
//! read the trial balance of the period before the range, so the sync can tie each period's
//! journals to the change in the trial balance.

use crate::Connector;
use crate::config::{ConnectorConfig, ConnectorKind, Environment, Grain};
use crate::creds::{self, OAuthCreds};
use crate::http::HttpClient;
use crate::oauth::{self, OAuthSpec, Session};
use crate::snapshot::{AccountRow, ControlTotalRow, FxRateRow, JournalRow, MemberRow, Snapshot, SnapshotManifest, TbRow};
use ftern_types::{Code, Date, Dec, Error, Result};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

pub const QBO_SANDBOX_BASE: &str = "https://sandbox-quickbooks.api.intuit.com";
pub const QBO_PROD_BASE: &str = "https://quickbooks.api.intuit.com";
pub const QBO_TOKEN_BASE: &str = "https://oauth.platform.intuit.com";
pub const QBO_AUTH_URL: &str = "https://appcenter.intuit.com/connect/oauth2";
const QBO_MINOR: &str = "73";
/// Page size of QBO query requests (the API maximum).
const QBO_PAGE: usize = 1000;
/// Most query pages read before the extract fails rather than truncating.
const QBO_MAX_PAGES: usize = 100;

const SPEC: OAuthSpec = OAuthSpec {
    vendor: "QuickBooks",
    env_prefix: "FTERN_QBO",
    token_path: "/oauth2/v1/tokens/bearer",
};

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
        creds::load_oauth(&cfg.name, SPEC.env_prefix)
    }

    fn session<'a>(&self, cfg: &'a ConnectorConfig) -> Result<Session<'a>> {
        Ok(Session::new(&SPEC, self.token_client()?, cfg, self.creds(cfg)?))
    }

    /// Build the QuickBooks OAuth 2.0 authorization URL.
    pub fn authorize_url(client_id: &str, redirect_uri: &str, state: &str) -> String {
        format!(
            "{QBO_AUTH_URL}?client_id={}&scope=com.intuit.quickbooks.accounting&redirect_uri={}&response_type=code&state={}",
            oauth::pct_encode(client_id),
            oauth::pct_encode(redirect_uri),
            oauth::pct_encode(state),
        )
    }

    /// Run a one-shot loopback OAuth 2.0 authorization code flow on `http://localhost:<port>/callback`, exchange
    /// the code for tokens, and save them to `FTERN_CONNECT_CREDENTIALS`. Refuses a callback
    /// for a different company (realm) than the config names.
    pub fn auth_loopback(&self, cfg: &ConnectorConfig, port: u16) -> Result<()> {
        let c = self.creds(cfg)?;
        let path = oauth::require_credentials_path(&SPEC)?;
        oauth::auth_loopback(
            &SPEC,
            &self.token_client()?,
            cfg,
            &c,
            port,
            &path,
            oauth::AUTH_TIMEOUT,
            Self::authorize_url,
            |params| match params.get("realmId") {
                Some(r) if r != &cfg.account => Err(Error::new(
                    Code::Connect,
                    format!("authorized QuickBooks company {r:?} is not the configured account {:?}", cfg.account),
                )),
                _ => Ok(()),
            },
        )
    }

    /// Run a QBO query over every page (`STARTPOSITION`), failing rather than truncating.
    fn query_all(&self, client: &HttpClient, s: &Session, realm: &str, entity: &str) -> Result<Vec<J>> {
        self.query_where(client, s, realm, entity, "")
    }

    /// [`Self::query_all`] with a `WHERE` clause (`where_sql` is built from constants and
    /// validated dates only, and is percent-encoded here).
    fn query_where(&self, client: &HttpClient, s: &Session, realm: &str, entity: &str, where_sql: &str) -> Result<Vec<J>> {
        let filter = if where_sql.is_empty() {
            String::new()
        } else {
            format!("%20WHERE%20{}", oauth::pct_encode(where_sql))
        };
        let mut out = vec![];
        for page in 0..QBO_MAX_PAGES {
            let start = page * QBO_PAGE + 1;
            let path = format!(
                "/v3/company/{realm}/query?query=SELECT%20*%20FROM%20{entity}{filter}%20STARTPOSITION%20{start}%20MAXRESULTS%20{QBO_PAGE}&minorversion={QBO_MINOR}"
            );
            let resp = s.call(|b| client.get_json(&path, b, &[]))?;
            let items = resp
                .pointer(&format!("/QueryResponse/{entity}"))
                .and_then(J::as_array)
                .cloned()
                .unwrap_or_default();
            let n = items.len();
            out.extend(items);
            if n < QBO_PAGE {
                return Ok(out);
            }
        }
        Err(Error::new(
            Code::Limit,
            format!("QuickBooks {entity} query exceeded {} rows", QBO_PAGE * QBO_MAX_PAGES),
        ))
    }

    /// Accounts, plus the map from QBO internal account `Id` to the source account key used
    /// throughout the snapshot (`AcctNum` when set, otherwise `Id`).
    fn extract_accounts(&self, client: &HttpClient, s: &Session, realm: &str) -> Result<(Vec<AccountRow>, BTreeMap<String, String>)> {
        let mut out = vec![];
        let mut keys = BTreeMap::new();
        for a in self.query_all(client, s, realm, "Account")? {
            let Some(id) = a.get("Id").and_then(J::as_str).filter(|s| !s.is_empty()) else {
                continue;
            };
            let key = a
                .get("AcctNum")
                .and_then(J::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            keys.insert(id.to_string(), key.clone());
            out.push(AccountRow {
                source_account: key,
                name: a.get("Name").and_then(J::as_str).unwrap_or("").to_string(),
                kind: a.get("AccountType").and_then(J::as_str).unwrap_or("").to_string(),
                parent: a.pointer("/ParentRef/value").and_then(J::as_str).map(String::from),
            });
        }
        // Parents are internal ids too.
        for a in &mut out {
            if let Some(p) = &a.parent
                && let Some(k) = keys.get(p)
            {
                a.parent = Some(k.clone());
            }
        }
        Ok((out, keys))
    }

    fn extract_members(&self, client: &HttpClient, s: &Session, realm: &str) -> Result<Vec<MemberRow>> {
        let mut out = vec![];
        for (entity, dim) in [("Class", "class"), ("Department", "department")] {
            for item in self.query_all(client, s, realm, entity)? {
                let key = item.get("Id").and_then(J::as_str).unwrap_or("").to_string();
                if key.is_empty() {
                    continue;
                }
                out.push(MemberRow {
                    dim: dim.into(),
                    key,
                    name: item.get("Name").and_then(J::as_str).unwrap_or("").to_string(),
                    parent: item.pointer("/ParentRef/value").and_then(J::as_str).map(String::from),
                });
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
        let (start, end) = period_bounds(period)?;
        let path = format!(
            "/v3/company/{}/reports/TrialBalance?start_date={start}&end_date={end}&accounting_method=Accrual&minorversion={QBO_MINOR}",
            cfg.account
        );
        let resp = s.call(|b| client.get_json(&path, b, &[]))?;
        let ccy = resp
            .pointer("/Header/Currency")
            .and_then(J::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.currency)
            .to_string();

        let mut tb = vec![];
        let mut total = None;
        if let Some(rows) = resp.pointer("/Rows/Row").and_then(J::as_array) {
            collect_qbo_tb_rows(rows, keys, &cfg.account, period, &ccy, &mut tb, &mut total)?;
        }
        check_report_total("QuickBooks", period, &tb, total)?;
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

    /// Fiscal year start month (1-12) from `CompanyInfo` (January when not set).
    fn fiscal_year_start(&self, client: &HttpClient, s: &Session, realm: &str) -> Result<u32> {
        let path = format!("/v3/company/{realm}/companyinfo/{realm}?minorversion={QBO_MINOR}");
        let resp = s.call(|b| client.get_json(&path, b, &[]))?;
        match resp.pointer("/CompanyInfo/FiscalYearStartMonth").and_then(J::as_str) {
            None => Ok(1),
            Some(m) => ftern_types::date::parse_month(m).ok_or_else(|| Error::new(Code::Connect, format!("unreadable QuickBooks FiscalYearStartMonth {m:?}"))),
        }
    }

    /// Whether the company has multicurrency enabled (`Preferences`).
    fn multicurrency(&self, client: &HttpClient, s: &Session, realm: &str) -> Result<bool> {
        let path = format!("/v3/company/{realm}/preferences?minorversion={QBO_MINOR}");
        let resp = s.call(|b| client.get_json(&path, b, &[]))?;
        Ok(resp
            .pointer("/Preferences/CurrencyPrefs/MultiCurrencyEnabled")
            .and_then(J::as_bool)
            .unwrap_or(false))
    }

    /// Closing rates for `period`: QuickBooks' exchange rates as of the period's last day,
    /// valid for the whole period (`rate_type = closing`).
    fn extract_fx_period(&self, client: &HttpClient, s: &Session, realm: &str, period: &str) -> Result<Vec<FxRateRow>> {
        let (start, end) = period_bounds(period)?;
        let next = Date::parse(&end)?.add_days(1).to_string();
        let mut out = vec![];
        for r in self.query_where(client, s, realm, "ExchangeRate", &format!("AsOfDate = '{end}'"))? {
            let base = r.get("SourceCurrencyCode").and_then(J::as_str).unwrap_or("");
            let quote = r.get("TargetCurrencyCode").and_then(J::as_str).unwrap_or("");
            if base.is_empty() || quote.is_empty() || base == quote {
                continue;
            }
            let price = json_dec(r.get("Rate"))?;
            if !price.is_positive() {
                return Err(Error::new(Code::Rate, format!("QuickBooks rate {base}/{quote} on {end} is not positive")));
            }
            out.push(FxRateRow {
                base: base.into(),
                quote: quote.into(),
                rate_type: "closing".into(),
                valid_from: start.clone(),
                valid_to: next.clone(),
                price,
            });
        }
        out.sort_by(|a, b| (&a.base, &a.quote).cmp(&(&b.base, &b.quote)));
        Ok(out)
    }

    /// Income statement accounts of `period`, year to date, split by `segment` (`class` or
    /// `department`) through the `ProfitAndLoss` report. Returns source account key ->
    /// (segment member or `None` for "Not Specified", signed debit-positive amount).
    #[allow(clippy::too_many_arguments)]
    fn extract_pl_segments(
        &self,
        client: &HttpClient,
        s: &Session,
        cfg: &ConnectorConfig,
        keys: &BTreeMap<String, String>,
        kinds: &BTreeMap<String, String>,
        fy_start_month: u32,
        segment: &str,
        period: &str,
    ) -> Result<SegmentSplit> {
        let (y, m) = parse_ym(period)?;
        let fy_year = if m >= fy_start_month { y } else { y - 1 };
        let fy_start = Date::from_ymd(fy_year, fy_start_month, 1)?;
        let (_, end) = period_bounds(period)?;
        let by = if segment == "class" { "Classes" } else { "Departments" };
        let path = format!(
            "/v3/company/{}/reports/ProfitAndLoss?start_date={fy_start}&end_date={end}&accounting_method=Accrual&summarize_column_by={by}&minorversion={QBO_MINOR}",
            cfg.account
        );
        let resp = s.call(|b| client.get_json(&path, b, &[]))?;

        // Columns: account, one per member (incl. "Not Specified"), then "Total".
        let cols = resp.pointer("/Columns/Column").and_then(J::as_array).cloned().unwrap_or_default();
        let mut seg_cols: Vec<(usize, Option<String>)> = vec![];
        let mut total_col = None;
        for (i, c) in cols.iter().enumerate().skip(1) {
            let title = c.get("ColTitle").and_then(J::as_str).unwrap_or("").trim();
            let key = c
                .get("MetaData")
                .and_then(J::as_array)
                .and_then(|md| md.iter().find(|x| x.get("Name").and_then(J::as_str) == Some("ColKey")))
                .and_then(|x| x.get("Value").and_then(J::as_str))
                .unwrap_or("")
                .trim();
            if title.eq_ignore_ascii_case("total") || key.eq_ignore_ascii_case("total") {
                total_col = Some(i);
            } else if title.eq_ignore_ascii_case("not specified") {
                seg_cols.push((i, None));
            } else {
                let k = if key.is_empty() { title } else { key };
                seg_cols.push((i, Some(k.to_string())));
            }
        }
        let total_col = total_col.ok_or_else(|| Error::new(Code::Identity, format!("QuickBooks ProfitAndLoss by {by} for {period} has no Total column")))?;

        let mut out: SegmentSplit = BTreeMap::new();
        let mut stack: Vec<J> = resp.pointer("/Rows/Row").and_then(J::as_array).cloned().unwrap_or_default();
        while let Some(row) = stack.pop() {
            if let Some(sub) = row.pointer("/Rows/Row").and_then(J::as_array) {
                stack.extend(sub.iter().cloned());
            }
            let Some(cd) = row.get("ColData").and_then(J::as_array) else {
                continue;
            };
            let Some(raw) = cd.first().and_then(|c| c.get("id")).and_then(J::as_str).filter(|x| !x.is_empty()) else {
                continue;
            };
            let acct = keys.get(raw).cloned().unwrap_or_else(|| raw.to_string());
            let kind = kinds.get(&acct).map(String::as_str).unwrap_or("");
            let credit_normal = match kind {
                "Income" | "Other Income" => true,
                "Expense" | "Other Expense" | "Cost of Goods Sold" => false,
                other => {
                    return Err(Error::new(
                        Code::Connect,
                        format!("QuickBooks ProfitAndLoss account {acct} has non income-statement type {other:?}"),
                    ));
                }
            };
            let cell = |i: usize| parse_qbo_dec(cd.get(i).and_then(|c| c.get("value")).and_then(J::as_str).unwrap_or(""));
            let mut sum = Dec::ZERO;
            let mut parts = vec![];
            for (i, seg) in &seg_cols {
                let v = cell(*i)?;
                sum = sum.add(&v)?;
                if !v.is_zero() {
                    parts.push((seg.clone(), if credit_normal { v.neg() } else { v }));
                }
            }
            let total = cell(total_col)?;
            if sum != total {
                return Err(Error::new(
                    Code::Identity,
                    format!("QuickBooks ProfitAndLoss for {period}: account {acct} segments sum to {sum} but its total is {total}"),
                ));
            }
            out.entry(acct).or_default().extend(parts);
        }
        Ok(out)
    }

    fn extract_journals_period(
        &self,
        client: &HttpClient,
        s: &Session,
        cfg: &ConnectorConfig,
        keys: &BTreeMap<String, String>,
        period: &str,
    ) -> Result<Vec<JournalRow>> {
        let (start, end) = period_bounds(period)?;
        let path = format!(
            "/v3/company/{}/reports/JournalReport?start_date={start}&end_date={end}&minorversion={QBO_MINOR}",
            cfg.account
        );
        let resp = s.call(|b| client.get_json(&path, b, &[]))?;
        let ccy = resp
            .pointer("/Header/Currency")
            .and_then(J::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.currency)
            .to_string();

        let mut out = vec![];
        if let Some(rows) = resp.pointer("/Rows/Row").and_then(J::as_array) {
            let mut st = JournalCursor {
                id: format!("QBO-{period}-0"),
                date: end.clone(),
                line_no: 0,
            };
            collect_qbo_journal_rows(rows, keys, &cfg.account, period, &ccy, &mut st, &mut out)?;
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
        let s = self.session(cfg)?;
        let path = format!("/v3/company/{}/companyinfo/{}?minorversion={QBO_MINOR}", cfg.account, cfg.account);
        let resp = s.call(|b| client.get_json(&path, b, &[]))?;
        let name = resp.pointer("/CompanyInfo/CompanyName").and_then(J::as_str).unwrap_or("unknown");
        Ok(json!({
            "ok": true,
            "connector": "quickbooks",
            "account": cfg.account,
            "company_name": name,
        }))
    }

    fn extract(&self, cfg: &ConnectorConfig, periods: Option<&(String, String)>) -> Result<Snapshot> {
        let client = self.api_client(cfg)?;
        let s = self.session(cfg)?;
        let (accounts, keys) = self.extract_accounts(&client, &s, &cfg.account)?;
        let members = self.extract_members(&client, &s, &cfg.account)?;
        let kinds: BTreeMap<String, String> = accounts.iter().map(|a| (a.source_account.clone(), a.kind.clone())).collect();
        let segment = qbo_segment(cfg)?;
        let fy_start_month = match (cfg.grain, &segment) {
            (Grain::TrialBalance, Some(_)) => self.fiscal_year_start(&client, &s, &cfg.account)?,
            _ => 1,
        };
        let multicurrency = self.multicurrency(&client, &s, &cfg.account)?;

        let p_list = expand_periods(periods)?;
        let mut fx_rates = vec![];
        let mut trial_balance = vec![];
        let mut journals = vec![];
        let mut control_totals = vec![];
        let mut control_periods = vec![];

        // Journal ties need the balance before the first period.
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
            match cfg.grain {
                Grain::TrialBalance => match &segment {
                    None => trial_balance.extend(tb),
                    Some(seg) => {
                        let pl = self.extract_pl_segments(&client, &s, cfg, &keys, &kinds, fy_start_month, seg, p)?;
                        trial_balance.extend(segment_tb_rows(tb, &pl, seg, p));
                    }
                },
                Grain::Journals => journals.extend(self.extract_journals_period(&client, &s, cfg, &keys, p)?),
            }
            if multicurrency {
                fx_rates.extend(self.extract_fx_period(&client, &s, &cfg.account, p)?);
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
                control_periods,
            },
            accounts,
            members,
            trial_balance,
            journals,
            fx_rates,
            control_totals,
        };
        snap.seal();
        Ok(snap)
    }
}

/// Source account key -> (segment member, `None` for "Not Specified"; signed amount).
type SegmentSplit = BTreeMap<String, Vec<(Option<String>, Dec)>>;

/// The QuickBooks segment the config maps (`class` or `department`), if any. The
/// `ProfitAndLoss` report splits by one of them at a time.
fn qbo_segment(cfg: &ConnectorConfig) -> Result<Option<String>> {
    let segs: BTreeSet<String> = cfg.segments.values().map(|r| r.segment.clone()).collect();
    for sg in &segs {
        if sg != "class" && sg != "department" {
            return Err(Error::new(
                Code::Domain,
                format!("QuickBooks segment {sg:?} is not supported: use \"class\" or \"department\""),
            ));
        }
    }
    if segs.len() > 1 {
        return Err(Error::new(
            Code::Domain,
            "a QuickBooks connector can split the trial balance by class or by department, not both",
        )
        .fix("Map one segment per connector; use a second connector config for the other."));
    }
    Ok(segs.into_iter().next())
}

/// Replace the income statement rows of a period's trial balance with rows split by
/// segment. Balance sheet rows stay unsegmented. The trial balance rows remain the controls,
/// so the sync's snapshot tie checks that the segments add up to each account (segment tie).
fn segment_tb_rows(tb: Vec<TbRow>, pl: &SegmentSplit, segment: &str, period: &str) -> Vec<TbRow> {
    let template = tb.first().cloned();
    let mut out: Vec<TbRow> = tb.into_iter().filter(|r| !pl.contains_key(&r.source_account)).collect();
    let Some(t) = template else {
        // No trial balance rows: any P&L amount is a break, so keep it for the tie to report.
        return out;
    };
    for (acct, parts) in pl {
        for (seg, v) in parts {
            let (dr, cr) = if v.is_negative() { (Dec::ZERO, v.neg()) } else { (*v, Dec::ZERO) };
            let mut segments = BTreeMap::new();
            if let Some(m) = seg {
                segments.insert(segment.to_string(), m.clone());
            }
            out.push(TbRow {
                entity: t.entity.clone(),
                period_key: period.into(),
                source_account: acct.clone(),
                segments,
                debit: dr,
                credit: cr,
                currency: t.currency.clone(),
                basis: "balance".into(),
                source_locator: Some(format!("qbo:pl:{period}:{acct}:{}", seg.as_deref().unwrap_or("-"))),
            });
        }
    }
    out
}

/// A JSON amount: a string, or a number converted at this boundary by shortest round-trip
/// text (serde_json reads JSON numbers as binary floats).
fn json_dec(v: Option<&J>) -> Result<Dec> {
    match v {
        Some(J::String(s)) => parse_qbo_dec(s),
        Some(J::Number(n)) => Dec::parse(&n.to_string()),
        _ => Err(Error::new(Code::Connect, "missing QuickBooks numeric field")),
    }
}

/// Check that a trial balance report's own total row equals the sum of its account rows.
pub(crate) fn check_report_total(vendor: &str, period: &str, tb: &[TbRow], total: Option<(Dec, Dec)>) -> Result<()> {
    let (td, tc) = total.ok_or_else(|| {
        Error::new(Code::Identity, format!("{vendor} trial balance for {period} has no total row to tie to"))
            .fix("The report format may have changed; nothing was extracted.")
    })?;
    let (mut sd, mut sc) = (Dec::ZERO, Dec::ZERO);
    for r in tb {
        sd = sd.add(&r.debit)?;
        sc = sc.add(&r.credit)?;
    }
    if sd != td || sc != tc {
        return Err(Error::new(
            Code::Identity,
            format!("{vendor} trial balance for {period}: account rows sum to {sd}/{sc} but the report total is {td}/{tc}"),
        ));
    }
    Ok(())
}

fn is_total_label(v: &str) -> bool {
    v.trim().eq_ignore_ascii_case("total")
}

fn qbo_total_from(cols: &[J]) -> Result<Option<(Dec, Dec)>> {
    if cols.len() >= 3 && cols[0].get("value").and_then(J::as_str).is_some_and(is_total_label) {
        let dr = parse_qbo_dec(cols[1].get("value").and_then(J::as_str).unwrap_or(""))?;
        let cr = parse_qbo_dec(cols[2].get("value").and_then(J::as_str).unwrap_or(""))?;
        return Ok(Some((dr, cr)));
    }
    Ok(None)
}

fn collect_qbo_tb_rows(
    rows: &[J],
    keys: &BTreeMap<String, String>,
    realm: &str,
    period: &str,
    ccy: &str,
    tb: &mut Vec<TbRow>,
    total: &mut Option<(Dec, Dec)>,
) -> Result<()> {
    for row in rows {
        if row.get("type").and_then(J::as_str) == Some("Section") {
            if let Some(sub) = row.pointer("/Rows/Row").and_then(J::as_array) {
                collect_qbo_tb_rows(sub, keys, realm, period, ccy, tb, total)?;
            }
            if let Some(cols) = row.pointer("/Summary/ColData").and_then(J::as_array)
                && let Some(t) = qbo_total_from(cols)?
            {
                *total = Some(t);
            }
            continue;
        }
        let Some(cols) = row.get("ColData").and_then(J::as_array) else {
            continue;
        };
        if cols.len() < 3 {
            continue;
        }
        if let Some(t) = qbo_total_from(cols)? {
            *total = Some(t);
            continue;
        }
        let raw = cols[0]
            .get("id")
            .and_then(J::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| cols[0].get("value").and_then(J::as_str))
            .unwrap_or("")
            .trim();
        if raw.is_empty() {
            continue;
        }
        let acct = keys.get(raw).map(String::as_str).unwrap_or(raw).to_string();
        let dr = parse_qbo_dec(cols[1].get("value").and_then(J::as_str).unwrap_or(""))?;
        let cr = parse_qbo_dec(cols[2].get("value").and_then(J::as_str).unwrap_or(""))?;
        if dr.is_zero() && cr.is_zero() {
            continue;
        }
        tb.push(TbRow {
            entity: realm.into(),
            period_key: period.into(),
            source_locator: Some(format!("qbo:tb:{period}:{raw}")),
            source_account: acct,
            segments: BTreeMap::new(),
            debit: dr,
            credit: cr,
            currency: ccy.into(),
            basis: "balance".into(),
        });
    }
    Ok(())
}

struct JournalCursor {
    id: String,
    date: String,
    line_no: u32,
}

fn collect_qbo_journal_rows(
    rows: &[J],
    keys: &BTreeMap<String, String>,
    realm: &str,
    period: &str,
    ccy: &str,
    st: &mut JournalCursor,
    out: &mut Vec<JournalRow>,
) -> Result<()> {
    for row in rows {
        if row.get("type").and_then(J::as_str) == Some("Section") {
            if let Some(sub) = row.pointer("/Rows/Row").and_then(J::as_array) {
                collect_qbo_journal_rows(sub, keys, realm, period, ccy, st, out)?;
            }
            continue;
        }
        let Some(cols) = row.get("ColData").and_then(J::as_array) else {
            continue;
        };
        // Standard QBO JournalReport columns: [Date, TxnType, Num, Name, Memo, Account, Debit, Credit]
        if cols.len() < 8 {
            continue;
        }
        let dt_str = cols[0].get("value").and_then(J::as_str).unwrap_or("").trim();
        // The transaction id (on the type column) identifies the entry; the Num column is not
        // unique across transaction types, so it is qualified by the type.
        let txn_id = cols[1]
            .get("id")
            .and_then(J::as_str)
            .filter(|s| !s.is_empty())
            .map(|id| format!("QBO-{id}"))
            .or_else(|| {
                let num = cols[2].get("value").and_then(J::as_str).filter(|s| !s.is_empty())?;
                let ty = cols[1].get("value").and_then(J::as_str).unwrap_or("");
                Some(format!("QBO-{ty}-{num}"))
            });
        if !dt_str.is_empty() {
            st.date = dt_str.to_string();
        }
        if let Some(new_id) = txn_id
            && new_id != st.id
        {
            st.id = new_id;
            st.line_no = 0;
        }
        let raw = cols[5]
            .get("id")
            .and_then(J::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| cols[5].get("value").and_then(J::as_str))
            .unwrap_or("")
            .trim();
        if raw.is_empty() {
            continue;
        }
        let acct = keys.get(raw).map(String::as_str).unwrap_or(raw).to_string();
        let dr = parse_qbo_dec(cols[6].get("value").and_then(J::as_str).unwrap_or(""))?;
        let cr = parse_qbo_dec(cols[7].get("value").and_then(J::as_str).unwrap_or(""))?;
        if dr.is_zero() && cr.is_zero() {
            continue;
        }
        st.line_no += 1;
        let memo = cols[4].get("value").and_then(J::as_str).filter(|s| !s.is_empty()).map(String::from);
        out.push(JournalRow {
            source_entry_id: st.id.clone(),
            line_no: st.line_no,
            entity: realm.into(),
            period_key: period.into(),
            entry_date: st.date.clone(),
            source_account: acct,
            segments: BTreeMap::new(),
            debit: dr,
            credit: cr,
            txn_ccy: ccy.into(),
            memo,
            source_locator: Some(format!("qbo:jr:{}:{}", st.id, st.line_no)),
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

fn parse_ym(period: &str) -> Result<(i32, u32)> {
    let (ys, ms) = period
        .split_once('-')
        .ok_or_else(|| Error::new(Code::Parse, format!("expected YYYY-MM period, got {period:?}")))?;
    let y: i32 = ys.parse().map_err(|_| Error::new(Code::Parse, format!("invalid year in {period:?}")))?;
    let m: u32 = ms.parse().map_err(|_| Error::new(Code::Parse, format!("invalid month in {period:?}")))?;
    if !(1..=12).contains(&m) {
        return Err(Error::new(Code::Parse, format!("invalid month in {period:?}")));
    }
    Ok((y, m))
}

pub(crate) fn period_bounds(period: &str) -> Result<(String, String)> {
    let (y, m) = parse_ym(period)?;
    let start = Date::from_ymd(y, m, 1)?;
    let end = start.end_of_month();
    Ok((start.to_string(), end.to_string()))
}

/// The calendar month before `period` (`YYYY-MM`).
pub(crate) fn prev_month(period: &str) -> Result<String> {
    let (y, m) = parse_ym(period)?;
    Ok(if m == 1 { format!("{:04}-12", y - 1) } else { format!("{y:04}-{:02}", m - 1) })
}

pub(crate) fn expand_periods(range: Option<&(String, String)>) -> Result<Vec<String>> {
    let Some((from, to)) = range else {
        return Err(Error::new(
            Code::Parse,
            "live connector extraction requires --periods FROM..TO (e.g. --periods 2026-01..2026-03)",
        ));
    };
    let (mut y, mut m) = parse_ym(from)?;
    let (end_y, end_m) = parse_ym(to)?;
    if (y, m) > (end_y, end_m) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods() {
        assert_eq!(prev_month("2026-01").unwrap(), "2025-12");
        assert_eq!(prev_month("2026-10").unwrap(), "2026-09");
        assert_eq!(
            expand_periods(Some(&("2025-11".into(), "2026-02".into()))).unwrap(),
            ["2025-11", "2025-12", "2026-01", "2026-02"]
        );
        assert!(expand_periods(Some(&("2026-13".into(), "2026-14".into()))).is_err());
    }
}

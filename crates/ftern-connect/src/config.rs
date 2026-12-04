//! Connector mapping configuration (`connectors/<name>.toml`).
//!
//! Configuration files are trusted host files and hold **no secrets**. Credentials come
//! from environment variables or the external credentials file (`creds.rs`).

use ftern_types::{Code, Error, Result};
use std::collections::BTreeMap;
use std::path::Path;

/// Supported connector kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorKind {
    QuickBooks,
    Xero,
}

impl ConnectorKind {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "quickbooks" | "qbo" => Ok(Self::QuickBooks),
            "xero" => Ok(Self::Xero),
            other => Err(Error::new(Code::Parse, format!("unknown connector {other:?}: use \"quickbooks\" or \"xero\""))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::QuickBooks => "quickbooks",
            Self::Xero => "xero",
        }
    }
}

/// Target API environment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Environment {
    #[default]
    Sandbox,
    Production,
}

impl Environment {
    pub fn parse(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "sandbox" => Ok(Self::Sandbox),
            "production" | "prod" => Ok(Self::Production),
            other => Err(Error::new(
                Code::Parse,
                format!("unknown environment {other:?}: use \"sandbox\" or \"production\""),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Production => "production",
        }
    }
}

/// Sync grain: trial balance (default) or journal detail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grain {
    #[default]
    TrialBalance,
    Journals,
}

impl Grain {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "trial_balance" => Ok(Self::TrialBalance),
            "journals" => Ok(Self::Journals),
            other => Err(Error::new(
                Code::Parse,
                format!("unknown grain {other:?}: use \"trial_balance\" or \"journals\""),
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TrialBalance => "trial_balance",
            Self::Journals => "journals",
        }
    }
}

/// Segment-to-dimension mapping rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentRule {
    /// ERP segment field name (e.g. `class`, `location`, `tracking_category`).
    pub segment: String,
    /// Optional explicit value map: ERP member key/name -> ftern member key.
    pub members: BTreeMap<String, String>,
}

/// Parsed `connectors/<name>.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorConfig {
    pub connector: ConnectorKind,
    pub name: String,
    /// ERP account / realm / tenant id; strictly validated `[A-Za-z0-9_-]+`.
    pub account: String,
    pub environment: Environment,
    pub book: String,
    pub grain: Grain,
    /// Currency code when ERP rows omit it (e.g. `"USD"`).
    pub currency: String,
    /// ERP subsidiary/company id -> ftern entity key.
    pub entities: BTreeMap<String, String>,
    /// Optional suspense account for unmapped source accounts (off by default: errors `FTERN_MAP`).
    pub suspense: Option<String>,
    /// Model dimension -> ERP segment mapping.
    pub segments: BTreeMap<String, SegmentRule>,
    /// Exclude ERP elimination subsidiaries (default `true`).
    pub exclude_elimination: bool,
}

pub fn validate_id(label: &str, value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 128 || !value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(Error::new(
            Code::Parse,
            format!("invalid {label} {value:?}: must match [A-Za-z0-9_-]+ (1..=128 chars)"),
        ));
    }
    Ok(())
}

impl ConnectorConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::new(Code::Io, format!("cannot read {}: {e}", path.display())))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let root: toml::Value = toml::from_str(text).map_err(|e| Error::new(Code::Parse, format!("connector config: {e}")))?;
        let tbl = root
            .as_table()
            .ok_or_else(|| Error::new(Code::Parse, "connector config must be a TOML table"))?;

        // Reject any secret-looking key, at any depth, in the mapping file.
        fn find_secret(t: &toml::Table) -> Option<String> {
            const FORBIDDEN: [&str; 6] = ["client_secret", "access_token", "refresh_token", "password", "private_key", "token"];
            for (k, v) in t {
                if FORBIDDEN.contains(&k.to_ascii_lowercase().as_str()) {
                    return Some(k.clone());
                }
                if let Some(sub) = v.as_table()
                    && let Some(f) = find_secret(sub)
                {
                    return Some(f);
                }
            }
            None
        }
        if let Some(forbidden) = find_secret(tbl) {
            return Err(Error::new(Code::Guard, format!("connector config must not contain secret key {forbidden:?}"))
                .fix("Store credentials in environment variables or FTERN_CONNECT_CREDENTIALS."));
        }

        let str_req = |k: &str| -> Result<String> {
            tbl.get(k)
                .and_then(|v| v.as_str())
                .map(String::from)
                .ok_or_else(|| Error::new(Code::Parse, format!("connector config missing string key {k:?}")))
        };

        let connector = ConnectorKind::parse(&str_req("connector")?)?;
        let name = str_req("name")?;
        let account = str_req("account")?;
        validate_id("connector name", &name)?;
        validate_id("account id", &account)?;

        let environment = match tbl.get("environment").and_then(|v| v.as_str()) {
            Some(s) => Environment::parse(s)?,
            None => Environment::Sandbox,
        };
        let book = tbl.get("book").and_then(|v| v.as_str()).unwrap_or("mgmt").to_string();
        let grain = match tbl.get("grain").and_then(|v| v.as_str()) {
            Some(s) => Grain::parse(s)?,
            None => Grain::TrialBalance,
        };
        let currency = tbl.get("currency").and_then(|v| v.as_str()).unwrap_or("USD").to_string();

        let mut entities = BTreeMap::new();
        let mut exclude_elimination = true;
        if let Some(ent) = tbl.get("entities").and_then(|v| v.as_table()) {
            for (k, v) in ent {
                if k == "exclude_elimination" {
                    if let Some(b) = v.as_bool() {
                        exclude_elimination = b;
                    }
                    continue;
                }
                let s = v.as_str().ok_or_else(|| Error::new(Code::Parse, format!("entities.{k} must be a string")))?;
                entities.insert(k.clone(), s.to_string());
            }
        }

        let suspense = tbl
            .get("accounts")
            .and_then(|v| v.as_table())
            .and_then(|a| a.get("suspense"))
            .and_then(|v| v.as_str())
            .map(String::from);

        let mut segments = BTreeMap::new();
        if let Some(segs) = tbl.get("segments").and_then(|v| v.as_table()) {
            for (dim, v) in segs {
                let st = v.as_table().ok_or_else(|| Error::new(Code::Parse, format!("segments.{dim} must be a table")))?;
                let segment = st
                    .get("segment")
                    .and_then(|x| x.as_str())
                    .ok_or_else(|| Error::new(Code::Parse, format!("segments.{dim}.segment is required")))?
                    .to_string();
                let mut members = BTreeMap::new();
                if let Some(m) = st.get("members").and_then(|x| x.as_table()) {
                    for (mk, mv) in m {
                        let ms = mv
                            .as_str()
                            .ok_or_else(|| Error::new(Code::Parse, format!("segments.{dim}.members.{mk} must be a string")))?;
                        members.insert(mk.clone(), ms.to_string());
                    }
                }
                segments.insert(dim.clone(), SegmentRule { segment, members });
            }
        }

        Ok(Self {
            connector,
            name,
            account,
            environment,
            book,
            grain,
            currency,
            entities,
            suspense,
            segments,
            exclude_elimination,
        })
    }

    /// Generate a starter TOML mapping file for `ftern connect add`.
    pub fn starter_toml(connector: ConnectorKind, name: &str, account: &str, env: Environment) -> Result<String> {
        validate_id("connector name", name)?;
        validate_id("account id", account)?;
        Ok(format!(
            "# ftern connector mapping (no secrets — credentials come from env or FTERN_CONNECT_CREDENTIALS)\n\
connector   = \"{conn}\"\n\
name        = \"{name}\"\n\
account     = \"{account}\"\n\
environment = \"{env}\"\n\
book        = \"mgmt\"\n\
grain       = \"trial_balance\"   # or \"journals\"\n\
currency    = \"USD\"\n\
\n\
[entities]\n\
\"{account}\" = \"US\"\n\
exclude_elimination = true\n\
\n\
[accounts]\n\
# suspense = \"9999\"   # uncomment only if you explicitly want unmapped accounts routed to suspense\n\
\n\
# [segments]\n\
# Department = {{ segment = \"department\" }}\n",
            conn = connector.as_str(),
            env = env.as_str(),
        ))
    }
}

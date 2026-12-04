//! Host-only credentials management.
//!
//! Credentials come from environment variables (`FTERN_QBO_*`, `FTERN_XERO_*`) or an
//! external credentials file named by `FTERN_CONNECT_CREDENTIALS` (created mode 0600 on
//! Unix and replaced atomically on token rotation). Secrets never enter the workspace,
//! audit log, run records, or error messages.

use ftern_types::{Code, Error, Result};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// OAuth 2.0 credential bundle for a connector instance.
#[derive(Clone, Default)]
pub struct OAuthCreds {
    pub client_id: String,
    pub client_secret: String,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    /// Unix time (seconds) after which the saved `access_token` must not be used.
    /// `None` when unknown (e.g. a token supplied through the environment).
    pub access_expires_at: Option<u64>,
}

impl OAuthCreds {
    /// The access token, if present and not known to be expired (with a 60 s margin).
    pub fn live_access_token(&self) -> Option<&str> {
        let tok = self.access_token.as_deref().filter(|t| !t.is_empty())?;
        match self.access_expires_at {
            Some(exp) if unix_now() + 60 >= exp => None,
            _ => Some(tok),
        }
    }
}

/// Current Unix time in whole seconds.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl std::fmt::Debug for OAuthCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCreds")
            .field("client_id", &"<redacted>")
            .field("client_secret", &"<redacted>")
            .field("access_token", &self.access_token.as_ref().map(|_| "<redacted>"))
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
            .field("access_expires_at", &self.access_expires_at)
            .finish()
    }
}

/// Redact any known secret values from a diagnostic or error message.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        if !s.is_empty() && s.len() >= 4 {
            out = out.replace(s, "<redacted>");
        }
    }
    out
}

/// Path to the external credentials file (`FTERN_CONNECT_CREDENTIALS`).
pub fn credentials_file_path() -> Option<PathBuf> {
    std::env::var("FTERN_CONNECT_CREDENTIALS").ok().filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Load OAuth credentials for `connector_name` (from env prefix `prefix`, e.g. `"FTERN_QBO"`,
/// merged with any saved tokens in `FTERN_CONNECT_CREDENTIALS`).
pub fn load_oauth(connector_name: &str, env_prefix: &str) -> Result<OAuthCreds> {
    let mut creds = OAuthCreds {
        client_id: std::env::var(format!("{env_prefix}_CLIENT_ID")).unwrap_or_default(),
        client_secret: std::env::var(format!("{env_prefix}_CLIENT_SECRET")).unwrap_or_default(),
        access_token: std::env::var(format!("{env_prefix}_ACCESS_TOKEN")).ok().filter(|s| !s.is_empty()),
        refresh_token: std::env::var(format!("{env_prefix}_REFRESH_TOKEN")).ok().filter(|s| !s.is_empty()),
        access_expires_at: None,
    };
    let access_from_env = creds.access_token.is_some();

    if let Some(path) = credentials_file_path()
        && path.exists()
    {
        let map = read_credentials_file(&path)?;
        if let Some(entry) = map.get(connector_name) {
            if creds.client_id.is_empty()
                && let Some(v) = entry.get("client_id").and_then(|x| x.as_str())
            {
                creds.client_id = v.to_string();
            }
            if creds.client_secret.is_empty()
                && let Some(v) = entry.get("client_secret").and_then(|x| x.as_str())
            {
                creds.client_secret = v.to_string();
            }
            if creds.access_token.is_none()
                && let Some(v) = entry.get("access_token").and_then(|x| x.as_str())
            {
                creds.access_token = Some(v.to_string());
            }
            if !access_from_env {
                creds.access_expires_at = entry.get("access_expires_at").and_then(|x| x.as_u64());
            }
            if creds.refresh_token.is_none()
                && let Some(v) = entry.get("refresh_token").and_then(|x| x.as_str())
            {
                creds.refresh_token = Some(v.to_string());
            }
        }
    }

    Ok(creds)
}

/// Atomically persist rotated OAuth tokens to `path`. The replacement file is created with
/// mode 0600 on Unix before any secret is written to it, then renamed over `path`.
/// `expires_in` is the token lifetime in seconds from the token response, if given.
pub fn save_oauth_tokens(path: &Path, connector_name: &str, access_token: Option<&str>, refresh_token: Option<&str>, expires_in: Option<u64>) -> Result<()> {
    let mut map = if path.exists() { read_credentials_file(path)? } else { BTreeMap::new() };
    let mut entry = map.get(connector_name).and_then(|v| v.as_object()).cloned().unwrap_or_default();
    if let Some(t) = access_token {
        entry.insert("access_token".into(), json!(t));
        match expires_in {
            Some(secs) => {
                entry.insert("access_expires_at".into(), json!(unix_now().saturating_add(secs)));
            }
            None => {
                entry.remove("access_expires_at");
            }
        }
    }
    if let Some(t) = refresh_token {
        entry.insert("refresh_token".into(), json!(t));
    }
    map.insert(connector_name.to_string(), J::Object(entry));

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| Error::new(Code::Io, format!("cannot create {}: {e}", parent.display())))?;
    }
    let body = serde_json::to_string_pretty(&map).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "credentials".into());
    let tmp = path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), unix_now_nanos()));
    let res = write_private(&tmp, body.as_bytes())
        .and_then(|()| std::fs::rename(&tmp, path).map_err(|e| Error::new(Code::Io, format!("cannot replace credentials file: {e}"))));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

fn unix_now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Create `path` (which must not exist) readable only by the owner, and write `bytes`.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| Error::new(Code::Io, format!("cannot create credentials file: {e}")))?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| Error::new(Code::Io, format!("cannot write credentials: {e}")))
}

fn read_credentials_file(path: &Path) -> Result<BTreeMap<String, J>> {
    let text = std::fs::read_to_string(path).map_err(|e| Error::new(Code::Io, format!("cannot read credentials file: {e}")))?;
    let v: J = serde_json::from_str(&text).map_err(|e| Error::new(Code::Parse, format!("invalid credentials JSON: {e}")))?;
    let obj = v.as_object().ok_or_else(|| Error::new(Code::Parse, "credentials file must be a JSON object"))?;
    Ok(obj.iter().map(|(k, val)| (k.clone(), val.clone())).collect())
}

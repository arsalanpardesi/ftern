//! Host-only credentials management (connectors_spec §8).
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
}

impl std::fmt::Debug for OAuthCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCreds")
            .field("client_id", &"<redacted>")
            .field("client_secret", &"<redacted>")
            .field("access_token", &self.access_token.as_ref().map(|_| "<redacted>"))
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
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
    };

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
            if creds.refresh_token.is_none()
                && let Some(v) = entry.get("refresh_token").and_then(|x| x.as_str())
            {
                creds.refresh_token = Some(v.to_string());
            }
        }
    }

    Ok(creds)
}

/// Atomically persist rotated OAuth tokens to `path` with mode 0600 on Unix.
pub fn save_oauth_tokens(path: &Path, connector_name: &str, access_token: Option<&str>, refresh_token: Option<&str>) -> Result<()> {
    let mut map = if path.exists() { read_credentials_file(path)? } else { BTreeMap::new() };
    let mut entry = map.get(connector_name).and_then(|v| v.as_object()).cloned().unwrap_or_default();
    if let Some(t) = access_token {
        entry.insert("access_token".into(), json!(t));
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
    let tmp = path.with_extension("tmp");
    let body = serde_json::to_string_pretty(&map).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
    std::fs::write(&tmp, body).map_err(|e| Error::new(Code::Io, format!("cannot write credentials: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| Error::new(Code::Io, format!("cannot set 0600 on credentials: {e}")))?;
    }
    std::fs::rename(&tmp, path).map_err(|e| Error::new(Code::Io, format!("cannot replace credentials file: {e}")))?;
    Ok(())
}

fn read_credentials_file(path: &Path) -> Result<BTreeMap<String, J>> {
    let text = std::fs::read_to_string(path).map_err(|e| Error::new(Code::Io, format!("cannot read credentials file: {e}")))?;
    let v: J = serde_json::from_str(&text).map_err(|e| Error::new(Code::Parse, format!("invalid credentials JSON: {e}")))?;
    let obj = v.as_object().ok_or_else(|| Error::new(Code::Parse, "credentials file must be a JSON object"))?;
    Ok(obj.iter().map(|(k, val)| (k.clone(), val.clone())).collect())
}

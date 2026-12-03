//! Hardened HTTP client for ERP connectors (connectors_spec §8).
//!
//! Enforces:
//! - fixed allowed base URL (no arbitrary URLs, no following `links` or redirects);
//! - rustls + webpki-roots certificate verification (never disabled);
//! - connect and read timeouts, 50 MiB response size cap, JSON nesting depth cap;
//! - bounded exponential backoff on HTTP 429 and 5xx;
//! - automatic redaction of bearer tokens in all errors.

use crate::creds::redact;
use ftern_types::{Code, Error, Result};
use serde_json::Value as J;
use std::io::Read;
use std::time::Duration;

/// Maximum response body size (50 MiB).
pub const MAX_BODY_BYTES: usize = 50 * 1024 * 1024;
/// Maximum JSON nesting depth accepted from a remote API.
pub const MAX_JSON_DEPTH: usize = 64;
/// Maximum retry attempts on HTTP 429 / 5xx.
pub const MAX_RETRIES: u32 = 3;

#[derive(Clone, Debug)]
pub struct HttpClient {
    base_url: String,
    timeout: Duration,
    max_body_bytes: usize,
    max_retries: u32,
}

impl HttpClient {
    /// Construct a client pinned to `base_url` (e.g. `https://sandbox-quickbooks.api.intuit.com`).
    /// Only HTTPS URLs (or `http://127.0.0.1:...` for local mock testing) are accepted.
    pub fn new(base_url: &str) -> Result<Self> {
        let trimmed = base_url.trim_end_matches('/');
        let ok = trimmed.starts_with("https://") || trimmed.starts_with("http://127.0.0.1:") || trimmed.starts_with("http://localhost:");
        if !ok {
            return Err(Error::new(Code::Guard, format!("connector base URL must use https:// (got {trimmed:?})")));
        }
        Ok(Self {
            base_url: trimmed.to_string(),
            timeout: Duration::from_secs(30),
            max_body_bytes: MAX_BODY_BYTES,
            max_retries: MAX_RETRIES,
        })
    }

    pub fn with_max_body_bytes(mut self, bytes: usize) -> Self {
        self.max_body_bytes = bytes;
        self
    }

    pub fn with_max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    fn build_agent(&self) -> ureq::Agent {
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(self.timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        ureq::Agent::new_with_config(cfg)
    }

    fn full_url(&self, path: &str) -> Result<String> {
        if !path.starts_with('/') || path.starts_with("//") || path.contains("://") {
            return Err(Error::new(
                Code::Guard,
                format!("connector request path must be a relative path starting with '/': {path:?}"),
            ));
        }
        Ok(format!("{}{}", self.base_url, path))
    }

    /// Perform an authenticated `GET` returning parsed, depth-checked JSON.
    pub fn get_json(&self, path: &str, bearer: &str, extra_headers: &[(&str, &str)]) -> Result<J> {
        let url = self.full_url(path)?;
        let agent = self.build_agent();
        let secrets = [bearer];
        let mut attempt = 0u32;

        loop {
            let mut req = agent
                .get(&url)
                .header("Accept", "application/json")
                .header("Authorization", &format!("Bearer {bearer}"));
            for (k, v) in extra_headers {
                req = req.header(*k, *v);
            }
            let resp = match req.call() {
                Ok(r) => r,
                Err(e) => {
                    if attempt < self.max_retries {
                        attempt += 1;
                        std::thread::sleep(Duration::from_millis(100 * (1u64 << attempt)));
                        continue;
                    }
                    return Err(Error::new(Code::Connect, format!("HTTP request failed: {}", redact(&e.to_string(), &secrets)))
                        .fix("Check network connectivity and connector credentials."));
                }
            };

            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                return Err(Error::new(Code::Guard, format!("refused HTTP {status} redirect from connector endpoint")));
            }
            if (status == 429 || (500..600).contains(&status)) && attempt < self.max_retries {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(100 * (1u64 << attempt)));
                continue;
            }

            let mut reader = resp.into_body().into_reader().take((self.max_body_bytes + 1) as u64);
            let mut buf = Vec::new();
            reader
                .read_to_end(&mut buf)
                .map_err(|e| Error::new(Code::Connect, format!("reading response body: {}", redact(&e.to_string(), &secrets))))?;
            if buf.len() > self.max_body_bytes {
                return Err(Error::new(
                    Code::Limit,
                    format!("connector response exceeded {} byte limit", self.max_body_bytes),
                ));
            }
            let text = String::from_utf8_lossy(&buf);

            if status == 401 || status == 403 {
                return Err(Error::new(Code::Connect, format!("authentication failed (HTTP {status})"))
                    .fix("Re-run `ftern connect auth <name>` or refresh your connector credentials."));
            }
            if !(200..300).contains(&status) {
                let snippet: String = text.chars().take(200).collect();
                return Err(Error::new(
                    Code::Connect,
                    format!("connector API returned HTTP {status}: {}", redact(&snippet, &secrets)),
                ));
            }

            let val: J = serde_json::from_slice(&buf).map_err(|e| Error::new(Code::Connect, format!("invalid JSON from connector: {e}")))?;
            check_json_depth(&val, MAX_JSON_DEPTH)?;
            return Ok(val);
        }
    }

    /// Perform a form-encoded `POST` (for OAuth 2.0 token exchange / refresh).
    pub fn post_form_json(&self, path: &str, basic_auth: Option<&str>, form: &[(&str, &str)]) -> Result<J> {
        let url = self.full_url(path)?;
        let agent = self.build_agent();
        let secrets: Vec<&str> = basic_auth.into_iter().collect();
        let mut req = agent.post(&url).header("Accept", "application/json");
        if let Some(auth) = basic_auth {
            req = req.header("Authorization", auth);
        }
        let resp = req
            .send_form(form.iter().copied())
            .map_err(|e| Error::new(Code::Connect, format!("token request failed: {}", redact(&e.to_string(), &secrets))))?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            return Err(Error::new(Code::Guard, format!("refused HTTP {status} redirect from token endpoint")));
        }
        let mut reader = resp.into_body().into_reader().take((self.max_body_bytes + 1) as u64);
        let mut buf = Vec::new();
        reader
            .read_to_end(&mut buf)
            .map_err(|e| Error::new(Code::Connect, format!("reading token response: {e}")))?;
        if buf.len() > self.max_body_bytes {
            return Err(Error::new(Code::Limit, "token response exceeded size limit"));
        }
        if !(200..300).contains(&status) {
            return Err(Error::new(Code::Connect, format!("token endpoint returned HTTP {status}")).fix("Verify client id, client secret, and refresh token."));
        }
        let val: J = serde_json::from_slice(&buf).map_err(|e| Error::new(Code::Connect, format!("invalid JSON from token endpoint: {e}")))?;
        check_json_depth(&val, MAX_JSON_DEPTH)?;
        Ok(val)
    }
}

fn check_json_depth(v: &J, max: usize) -> Result<()> {
    fn walk(v: &J, d: usize, max: usize) -> Result<()> {
        if d > max {
            return Err(Error::new(Code::Limit, format!("connector JSON exceeded nesting depth {max}")));
        }
        match v {
            J::Array(a) => {
                for x in a {
                    walk(x, d + 1, max)?;
                }
            }
            J::Object(m) => {
                for x in m.values() {
                    walk(x, d + 1, max)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(v, 0, max)
}

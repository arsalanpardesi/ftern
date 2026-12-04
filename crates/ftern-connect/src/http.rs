//! Hardened HTTP client for ERP connectors.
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
/// Longest `Retry-After` wait honoured (seconds); a longer server request is capped to this.
pub const MAX_RETRY_AFTER_SECS: u64 = 60;
/// Message prefix of the error returned on HTTP 401/403 (see [`is_auth_failure`]).
pub const AUTH_FAILED: &str = "authentication failed";

/// Whether `e` is the HTTP 401/403 error from [`HttpClient::get_json`], so a connector can
/// refresh its access token once and retry.
pub fn is_auth_failure(e: &Error) -> bool {
    e.code == Code::Connect && e.message.starts_with(AUTH_FAILED)
}

/// Parse a `Retry-After` header given in delta-seconds, capped at [`MAX_RETRY_AFTER_SECS`].
/// HTTP-date values are not parsed; the caller falls back to exponential backoff.
fn parse_retry_after(v: &str) -> Option<Duration> {
    let secs: u64 = v.trim().parse().ok()?;
    Some(Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)))
}

/// Check that `url` is `https://host[:port]` (or `http://` to the loopback host), with no
/// user info, path, query or fragment, so a request can never reach another host.
fn validate_base_url(url: &str) -> Result<()> {
    let bad = |why: &str| Error::new(Code::Guard, format!("connector base URL {url:?} rejected: {why}"));
    let (scheme, rest) = url.split_once("://").ok_or_else(|| bad("missing scheme"))?;
    if rest.is_empty() {
        return Err(bad("missing host"));
    }
    if rest.contains(['/', '?', '#', '@', '\\']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad("must be scheme://host[:port] only"));
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if let Some(p) = port
        && (p.is_empty() || p.parse::<u16>().is_err())
    {
        return Err(bad("invalid port"));
    }
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return Err(bad("invalid host"));
    }
    match scheme {
        "https" => Ok(()),
        "http" if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") => Ok(()),
        _ => Err(bad("must use https://")),
    }
}

#[derive(Clone, Debug)]
pub struct HttpClient {
    base_url: String,
    timeout: Duration,
    max_body_bytes: usize,
    max_retries: u32,
}

impl HttpClient {
    /// Construct a client pinned to `base_url` (e.g. `https://sandbox-quickbooks.api.intuit.com`).
    /// The URL must be exactly `scheme://host[:port]`: no user info, path, query or fragment.
    /// Only HTTPS is accepted, except plain HTTP to the loopback host for local mock testing.
    pub fn new(base_url: &str) -> Result<Self> {
        let trimmed = base_url.trim_end_matches('/');
        validate_base_url(trimmed)?;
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
                let backoff = Duration::from_millis(100 * (1u64 << attempt));
                let wait = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_retry_after)
                    .map_or(backoff, |ra| ra.max(backoff));
                std::thread::sleep(wait);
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
                return Err(Error::new(Code::Connect, format!("{AUTH_FAILED} (HTTP {status})"))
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

//! Shared OAuth 2.0 plumbing for vendor connectors: token refresh and rotation, a bearer
//! session that refreshes once on expiry or HTTP 401, and the one-shot loopback
//! authorization-code flow.

use crate::config::ConnectorConfig;
use crate::creds::{self, OAuthCreds};
use crate::http::{self, HttpClient};
use ftern_types::{Code, Error, Result};
use serde_json::Value as J;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;

/// How long the loopback flow waits for the browser to call back.
pub(crate) const AUTH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// Vendor-specific OAuth endpoints and naming.
pub(crate) struct OAuthSpec {
    /// Human label used in messages (e.g. `"QuickBooks"`).
    pub vendor: &'static str,
    /// Environment variable prefix (e.g. `"FTERN_QBO"`).
    pub env_prefix: &'static str,
    /// Token endpoint path on the token host.
    pub token_path: &'static str,
}

/// Exchange `form` at the token endpoint and persist the result. Returns the access token.
fn token_request(
    spec: &OAuthSpec,
    token_client: &HttpClient,
    cfg: &ConnectorConfig,
    c: &OAuthCreds,
    form: &[(&str, &str)],
    save_to: Option<&std::path::Path>,
) -> Result<String> {
    if c.client_id.is_empty() || c.client_secret.is_empty() {
        return Err(Error::new(
            Code::Connect,
            format!("{p}_CLIENT_ID and {p}_CLIENT_SECRET are required", p = spec.env_prefix),
        ));
    }
    let basic = format!("Basic {}", base64_encode(format!("{}:{}", c.client_id, c.client_secret).as_bytes()));
    let resp = token_client.post_form_json(spec.token_path, Some(&basic), form)?;
    let access = resp
        .get("access_token")
        .and_then(J::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::new(Code::Connect, format!("{} token response missing access_token", spec.vendor)))?
        .to_string();
    let new_refresh = resp.get("refresh_token").and_then(J::as_str).filter(|s| !s.is_empty());
    let expires_in = resp
        .get("expires_in")
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    if let Some(path) = save_to {
        creds::save_oauth_tokens(path, &cfg.name, Some(&access), new_refresh, expires_in)?;
    }
    Ok(access)
}

/// A bearer-token session. Uses a live saved access token when there is one, otherwise
/// refreshes. If a call fails with HTTP 401/403 it refreshes once and retries.
pub(crate) struct Session<'a> {
    spec: &'a OAuthSpec,
    token_client: HttpClient,
    cfg: &'a ConnectorConfig,
    creds: OAuthCreds,
    bearer: RefCell<Option<String>>,
    refreshed: RefCell<bool>,
}

impl<'a> Session<'a> {
    pub fn new(spec: &'a OAuthSpec, token_client: HttpClient, cfg: &'a ConnectorConfig, creds: OAuthCreds) -> Self {
        let bearer = creds.live_access_token().map(String::from);
        Self {
            spec,
            token_client,
            cfg,
            creds,
            bearer: RefCell::new(bearer),
            refreshed: RefCell::new(false),
        }
    }

    fn refresh(&self) -> Result<String> {
        let refresh = self.creds.refresh_token.as_deref().ok_or_else(|| {
            Error::new(
                Code::Connect,
                format!("no usable {} access token and no refresh token for {:?}", self.spec.vendor, self.cfg.name),
            )
            .fix(format!(
                "Run `ftern connect auth <config>` or set {p}_REFRESH_TOKEN with {p}_CLIENT_ID and {p}_CLIENT_SECRET.",
                p = self.spec.env_prefix
            ))
        })?;
        let path = creds::credentials_file_path();
        let tok = token_request(
            self.spec,
            &self.token_client,
            self.cfg,
            &self.creds,
            &[("grant_type", "refresh_token"), ("refresh_token", refresh)],
            path.as_deref(),
        )?;
        *self.refreshed.borrow_mut() = true;
        *self.bearer.borrow_mut() = Some(tok.clone());
        Ok(tok)
    }

    fn current(&self) -> Result<String> {
        if let Some(t) = self.bearer.borrow().as_ref() {
            return Ok(t.clone());
        }
        self.refresh()
    }

    /// Run `f` with the bearer token, refreshing once and retrying on an auth failure.
    pub fn call<T>(&self, f: impl Fn(&str) -> Result<T>) -> Result<T> {
        let tok = self.current()?;
        match f(&tok) {
            Err(e) if http::is_auth_failure(&e) && !*self.refreshed.borrow() && self.creds.refresh_token.is_some() => {
                let tok = self.refresh()?;
                f(&tok)
            }
            other => other,
        }
    }
}

/// Generate an unguessable OAuth `state` value (256 bits, hex).
fn random_state() -> String {
    let mut bytes = [0u8; 32];
    let mut filled = false;
    #[cfg(unix)]
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut bytes).is_ok()
    {
        filled = true;
    }
    if !filled {
        // Fallback: std's RandomState is seeded from the OS random source per process.
        use std::hash::{BuildHasher, Hasher};
        for (i, chunk) in bytes.chunks_mut(8).enumerate() {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_usize(i);
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            chunk.copy_from_slice(&h.finish().to_le_bytes());
        }
    }
    hex::encode(bytes)
}

/// The credentials file the loopback flow saves to (`FTERN_CONNECT_CREDENTIALS`).
pub(crate) fn require_credentials_path(spec: &OAuthSpec) -> Result<std::path::PathBuf> {
    creds::credentials_file_path().ok_or_else(|| {
        Error::new(
            Code::Connect,
            format!("FTERN_CONNECT_CREDENTIALS must be set to store rotated {} OAuth tokens", spec.vendor),
        )
        .fix("Export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json and retry.")
    })
}

/// Run the one-shot loopback authorization-code flow on `http://localhost:<port>/callback`
/// (binding loopback `127.0.0.1` and, when available, `[::1]`) and save the tokens
/// to `cred_path`, waiting at most `timeout` for the browser to call back.
/// `authorize_url` builds the vendor's consent URL from `(client_id, redirect_uri, state)`.
/// `check_callback` may reject the callback parameters (e.g. a QuickBooks realm mismatch).
#[allow(clippy::too_many_arguments)]
pub(crate) fn auth_loopback(
    spec: &OAuthSpec,
    token_client: &HttpClient,
    cfg: &ConnectorConfig,
    c: &OAuthCreds,
    port: u16,
    cred_path: &std::path::Path,
    timeout: std::time::Duration,
    authorize_url: impl Fn(&str, &str, &str) -> String,
    check_callback: impl Fn(&BTreeMap<String, String>) -> Result<()>,
) -> Result<()> {
    if c.client_id.is_empty() || c.client_secret.is_empty() {
        return Err(Error::new(
            Code::Connect,
            format!("{p}_CLIENT_ID and {p}_CLIENT_SECRET must be set", p = spec.env_prefix),
        ));
    }
    let v4 = TcpListener::bind(("127.0.0.1", port)).map_err(|e| Error::new(Code::Io, format!("cannot bind 127.0.0.1:{port}: {e}")))?;
    let bound_port = v4.local_addr().map(|a| a.port()).unwrap_or(port);
    let mut listeners = vec![v4];
    if let Ok(v6) = TcpListener::bind(("::1", bound_port)) {
        listeners.push(v6);
    }

    let redirect_uri = format!("http://localhost:{bound_port}/callback");
    let state = random_state();
    let url = authorize_url(&c.client_id, &redirect_uri, &state);

    eprintln!(
        "Open this URL in your browser to authorize {}:\n  {url}\nWaiting on {redirect_uri} ...",
        spec.vendor
    );

    // Ignore unrelated requests (e.g. /favicon.ico) until the callback arrives, and give up
    // after AUTH_TIMEOUT.
    for listener in &listeners {
        listener
            .set_nonblocking(true)
            .map_err(|e| Error::new(Code::Io, format!("cannot configure listener: {e}")))?;
    }
    let deadline = std::time::Instant::now() + timeout;
    let params = loop {
        let mut accepted = None;
        for listener in &listeners {
            match listener.accept() {
                Ok((s, _)) => {
                    accepted = Some(s);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(Error::new(Code::Io, format!("accept failed: {e}"))),
            }
        }
        let Some(mut stream) = accepted else {
            if std::time::Instant::now() >= deadline {
                return Err(Error::new(Code::Connect, format!("no OAuth callback within {} seconds", timeout.as_secs()))
                    .fix("Re-run `ftern connect auth` and complete the sign-in in the browser."));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        while raw.len() < 8192 {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let take = n.min(8192 - raw.len());
                    raw.extend_from_slice(&chunk[..take]);
                    if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
            }
        }
        let head = String::from_utf8_lossy(&raw);
        let req_line = head.lines().next().unwrap_or("");
        let target = req_line.split_whitespace().nth(1).unwrap_or("");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != "/callback" {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        }
        let params = parse_query_params(query);
        let ok = params.get("state").map(String::as_str) == Some(state.as_str()) && params.get("code").is_some_and(|c| !c.is_empty());
        if !ok {
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 19\r\nConnection: close\r\n\r\nAuthorization error");
            return Err(Error::new(Code::Connect, "OAuth callback missing valid code or state"));
        }
        if let Err(e) = check_callback(&params) {
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 19\r\nConnection: close\r\n\r\nAuthorization error");
            return Err(e);
        }
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 42\r\nConnection: close\r\n\r\nftern authorized. You may close this tab.\n",
        );
        break params;
    };

    let code = params.get("code").map(String::as_str).unwrap_or("");
    token_request(
        spec,
        token_client,
        cfg,
        c,
        &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &redirect_uri)],
        Some(cred_path),
    )?;
    Ok(())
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

/// Decode `application/x-www-form-urlencoded` text (`+` is a space, `%XX` a byte).
/// Invalid escapes are kept literally.
pub(crate) fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn parse_query_params(q: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(pct_decode(k), pct_decode(v));
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_params_are_decoded() {
        let p = parse_query_params("code=AB%2Bc%3D&state=x+y&realmId=123&bad=%zz&tail=%4");
        assert_eq!(p["code"], "AB+c=");
        assert_eq!(p["state"], "x y");
        assert_eq!(p["realmId"], "123");
        assert_eq!(p["bad"], "%zz");
        assert_eq!(p["tail"], "%4");
    }

    #[test]
    fn loopback_gives_up_without_a_callback() {
        let spec = OAuthSpec {
            vendor: "Test",
            env_prefix: "FTERN_TEST",
            token_path: "/token",
        };
        let cfg = crate::config::ConnectorConfig::parse("connector = \"xero\"\nname = \"t\"\naccount = \"a1\"\n").unwrap();
        let c = OAuthCreds {
            client_id: "id".into(),
            client_secret: "secret".into(),
            ..OAuthCreds::default()
        };
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let token = HttpClient::new("http://127.0.0.1:9").unwrap();
        let path = std::env::temp_dir().join(format!("ftern-oauth-timeout-{}.json", std::process::id()));
        let t0 = std::time::Instant::now();
        let e = auth_loopback(
            &spec,
            &token,
            &cfg,
            &c,
            port,
            &path,
            std::time::Duration::from_millis(300),
            |_, redirect_uri, _| {
                assert_eq!(redirect_uri, format!("http://localhost:{port}/callback"));
                String::new()
            },
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(e.code, Code::Connect, "{e}");
        assert!(e.message.contains("no OAuth callback"), "{e}");
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        assert!(!path.exists());
    }

    #[test]
    fn state_is_random_and_long() {
        let a = random_state();
        let b = random_state();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }

    fn read_http_request(s: &mut std::net::TcpStream) -> String {
        let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut header_end = None;
        let mut content_len = 0usize;
        while buf.len() < 65_536 {
            match s.read(&mut chunk) {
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

    #[test]
    fn loopback_uses_localhost_redirect_uri_and_exchanges_code() {
        let token_srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let token_addr = token_srv.local_addr().unwrap();
        let token_body = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let tb = token_body.clone();
        let srv_handle = std::thread::spawn(move || {
            if let Ok((mut s, _)) = token_srv.accept() {
                *tb.lock().unwrap() = read_http_request(&mut s);
                let resp = r#"{"access_token":"tok_1","refresh_token":"ref_1","expires_in":3600}"#;
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                    resp.len()
                );
            }
        });

        let spec = OAuthSpec {
            vendor: "Test",
            env_prefix: "FTERN_TEST",
            token_path: "/token",
        };
        let cfg = crate::config::ConnectorConfig::parse("connector = \"quickbooks\"\nname = \"t\"\naccount = \"913035\"\n").unwrap();
        let c = OAuthCreds {
            client_id: "cid".into(),
            client_secret: "csec".into(),
            ..OAuthCreds::default()
        };
        let token = HttpClient::new(&format!("http://{token_addr}")).unwrap();
        let path = std::env::temp_dir().join(format!("ftern-oauth-localhost-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let seen_redirect = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let sr = seen_redirect.clone();
        auth_loopback(
            &spec,
            &token,
            &cfg,
            &c,
            0,
            &path,
            std::time::Duration::from_secs(5),
            move |_, redirect_uri, state| {
                *sr.lock().unwrap() = redirect_uri.to_string();
                let port: u16 = redirect_uri
                    .strip_prefix("http://localhost:")
                    .and_then(|s| s.strip_suffix("/callback"))
                    .expect("redirect_uri must be http://localhost:<port>/callback")
                    .parse()
                    .unwrap();
                let st = state.to_string();
                std::thread::spawn(move || {
                    let mut conn = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                    let _ = write!(
                        conn,
                        "GET /callback?code=authcode123&state={st}&realmId=913035 HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
                    );
                    let mut reply = String::new();
                    let _ = conn.read_to_string(&mut reply);
                });
                format!("https://example.invalid/auth?redirect_uri={}&state={state}", pct_encode(redirect_uri))
            },
            |_| Ok(()),
        )
        .unwrap();

        let _ = srv_handle.join();
        let ruri = seen_redirect.lock().unwrap().clone();
        assert!(ruri.starts_with("http://localhost:") && ruri.ends_with("/callback"), "got {ruri}");
        let req = token_body.lock().unwrap().clone();
        assert!(req.contains(&format!("redirect_uri={}", pct_encode(&ruri))), "token request: {req}");
        assert!(path.exists());
        let _ = std::fs::remove_file(&path);
    }
}

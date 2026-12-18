//! `ftern serve --http` (spec 14 §4): the agent verbs as JSON over HTTP for local apps. The
//! same `Agent::call` as MCP and the CLI, so the read-only rule and every guard apply
//! unchanged.
//!
//! Routes:
//! - `GET  /health`        → `{"ok": true}`
//! - `GET  /tools`         → the tool catalog
//! - `POST /call/<verb>`   → `Agent::call(verb, body)`; the body is a JSON object
//! - `POST /mcp`           → one MCP JSON-RPC message (or a batch), as over stdio
//!
//! Security (SECURITY.md):
//! - It binds to loopback unless `allow_remote` is set, and a remote bind needs a token.
//! - With a token, every request must carry `Authorization: Bearer <token>` (compared in
//!   constant time). The token comes from an environment variable, never an argument.
//! - Against DNS rebinding and cross-site requests from a browser: the `Host` header must
//!   name a loopback host when bound to loopback, an `Origin` header (if any) must be a
//!   loopback origin, and a POST must be `Content-Type: application/json` (so a browser must
//!   preflight, and no CORS headers are ever sent).
//! - Request heads are capped at 16 KiB and bodies at 8 MiB; sockets time out after 30 s.
//! - One request at a time: writes are serialized (the v1 concurrency story).

use crate::{Agent, addin, mcp, ui};
use rustls::ServerConfig;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value as J, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

pub const MAX_HEAD: usize = 16 * 1024;
pub const MAX_BODY: usize = 8 * 1024 * 1024;
pub const MIN_TOKEN_LEN: usize = 16;

#[derive(Clone, Debug, Default)]
pub struct HttpConfig {
    /// Required bearer token, if any.
    pub token: Option<String>,
    /// The server is bound to a loopback address (the Host check applies).
    pub loopback: bool,
    /// Serve the embedded Excel add-in static bundle at `/addin/*` (excel_addin_spec §3).
    pub addin: bool,
    /// Serve the embedded headless UI view kit static bundle at `/ui/*` (ui_components_spec §8).
    pub ui: bool,
}

/// One HTTP response (JSON or embedded static asset).
#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub csp: Option<&'static str>,
}

impl Response {
    fn json(status: u16, value: &J) -> Response {
        Response {
            status,
            content_type: "application/json",
            body: value.to_string().into_bytes(),
            csp: None,
        }
    }
}

/// One parsed request.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Header names lowercased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Check a bind address against the remote rule. Returns whether it is loopback.
pub fn check_bind(addr: &SocketAddr, allow_remote: bool, token: Option<&str>) -> Result<bool, String> {
    let loopback = addr.ip().is_loopback();
    if !loopback && !allow_remote {
        return Err(format!("{addr} is not a loopback address; pass --allow-remote and set a token to bind it"));
    }
    if !loopback && token.is_none() {
        return Err("a remote bind needs a token (set FTERN_SERVE_TOKEN)".into());
    }
    if let Some(t) = token
        && t.len() < MIN_TOKEN_LEN
    {
        return Err(format!("the token must be at least {MIN_TOKEN_LEN} characters"));
    }
    Ok(loopback)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `localhost`, `127.0.0.1`, `[::1]` and friends, with or without a port.
fn loopback_host(h: &str) -> bool {
    let h = h.trim().to_ascii_lowercase();
    let host = if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else {
        h.rsplit_once(':')
            .filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit()))
            .map(|(a, _)| a.to_string())
            .unwrap_or(h)
    };
    host == "localhost" || host.ends_with(".localhost") || host == "::1" || host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}

fn loopback_origin(o: &str) -> bool {
    let rest = o.strip_prefix("http://").or_else(|| o.strip_prefix("https://"));
    rest.is_some_and(|r| loopback_host(r.split('/').next().unwrap_or("")))
}

/// Route one request to a full HTTP response (JSON or static `/addin/*` asset).
pub fn handle_response(agent: &mut Agent, cfg: &HttpConfig, req: &Request) -> Response {
    let path = req.path.split('?').next().unwrap_or("");
    if cfg.loopback && !req.header("host").is_some_and(loopback_host) {
        return Response::json(
            403,
            &json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "the Host header must name a loopback host"}}),
        );
    }
    if let Some(o) = req.header("origin")
        && !loopback_origin(o)
    {
        return Response::json(
            403,
            &json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "cross-origin requests are refused"}}),
        );
    }
    // Static add-in bundle: GET only, embedded at build time, strict CSP, no extra privilege (§7).
    // Served before bearer-token check so the browser/Office can load the task pane HTML/JS and
    // prompt the user for the session token in memory when `--allow-remote` is used.
    if cfg.addin && (path == "/addin" || path.starts_with("/addin/")) {
        if req.method != "GET" {
            return Response::json(405, &json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "method not allowed"}}));
        }
        return match addin::get(path) {
            Some((ct, bytes)) => Response {
                status: 200,
                content_type: ct,
                body: bytes.to_vec(),
                csp: Some(addin::CSP),
            },
            None => Response::json(404, &json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "no such route"}})),
        };
    }
    // Static UI view kit bundle: GET only, embedded at build time, strict CSP, no extra privilege (ui_components_spec §8).
    // Served before bearer-token check so the browser can load the shell HTML/JS and hold an
    // optional remote bearer token in memory only.
    if cfg.ui && (path == "/ui" || path.starts_with("/ui/")) {
        if req.method != "GET" {
            return Response::json(405, &json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "method not allowed"}}));
        }
        return match ui::get(path) {
            Some((ct, bytes)) => Response {
                status: 200,
                content_type: ct,
                body: bytes.to_vec(),
                csp: Some(ui::CSP),
            },
            None => Response::json(404, &json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "no such route"}})),
        };
    }
    if let Some(t) = &cfg.token {
        let given = req.header("authorization").and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
        if !ct_eq(given.as_bytes(), t.as_bytes()) {
            return Response::json(
                401,
                &json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "missing or wrong bearer token"}}),
            );
        }
    }
    let (status, body) = match (req.method.as_str(), path) {
        ("GET", "/health") => (200, json!({"ok": true, "server": "ftern", "read_only": agent.read_only})),
        ("GET", "/tools") => (200, agent.call("tools", &json!({}))),
        ("POST", p) if p == "/mcp" || p.starts_with("/call/") => {
            let ct = req.header("content-type").unwrap_or("").to_ascii_lowercase();
            if !ct.starts_with("application/json") {
                return Response::json(
                    415,
                    &json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "POST bodies must be Content-Type: application/json"}}),
                );
            }
            let body: J = if req.body.is_empty() {
                json!({})
            } else {
                match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(_) => {
                        return Response::json(
                            400,
                            &json!({"ok": false, "error": {"code": "FTERN_PARSE", "message": "the body is not valid JSON"}}),
                        );
                    }
                }
            };
            if p == "/mcp" {
                let reply = match &body {
                    J::Array(batch) => {
                        let out: Vec<J> = batch.iter().filter_map(|m| mcp::handle(agent, m)).collect();
                        if out.is_empty() { J::Null } else { J::Array(out) }
                    }
                    m => mcp::handle(agent, m).unwrap_or(J::Null),
                };
                return Response::json(200, &reply);
            }
            if !body.is_object() {
                return Response::json(
                    400,
                    &json!({"ok": false, "error": {"code": "FTERN_TYPE", "message": "the body must be a JSON object of verb arguments"}}),
                );
            }
            let verb = &p["/call/".len()..];
            let r = agent.call(verb, &body);
            let status = if r.get("ok") == Some(&J::Bool(true)) { 200 } else { 422 };
            (status, r)
        }
        ("GET" | "POST", _) => (404, json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "no such route"}})),
        _ => (405, json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "method not allowed"}})),
    };
    Response::json(status, &body)
}

/// Route one JSON request. Pure apart from the agent call, so it is tested without sockets.
pub fn handle(agent: &mut Agent, cfg: &HttpConfig, req: &Request) -> (u16, J) {
    let resp = handle_response(agent, cfg, req);
    let body = serde_json::from_slice(&resp.body).unwrap_or(J::Null);
    (resp.status, body)
}

/// Read one request from a stream, enforcing the size limits.
pub fn read_request(stream: &mut impl Read) -> Result<Request, (u16, &'static str)> {
    let mut r = BufReader::new(stream);
    let mut head_len = 0usize;
    let mut line = String::new();
    let mut read_line = |r: &mut BufReader<_>, line: &mut String| -> Result<(), (u16, &'static str)> {
        line.clear();
        let n = r
            .by_ref()
            .take((MAX_HEAD - head_len.min(MAX_HEAD)) as u64 + 1)
            .read_line(line)
            .map_err(|_| (400, "bad request"))?;
        head_len += n;
        if head_len > MAX_HEAD {
            return Err((431, "request head too large"));
        }
        if n == 0 {
            return Err((400, "connection closed"));
        }
        Ok(())
    };
    read_line(&mut r, &mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    if method.is_empty() || !path.starts_with('/') {
        return Err((400, "bad request line"));
    }
    let mut headers = vec![];
    loop {
        read_line(&mut r, &mut line)?;
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let req = Request {
        method,
        path,
        headers,
        body: vec![],
    };
    if req.header("transfer-encoding").is_some() {
        return Err((411, "send a Content-Length body"));
    }
    let len: usize = match req.header("content-length") {
        Some(v) => v.parse().map_err(|_| (400, "bad Content-Length"))?,
        None => 0,
    };
    if len > MAX_BODY {
        return Err((413, "request body too large"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).map_err(|_| (400, "body shorter than Content-Length"))?;
    Ok(Request { body, ..req })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    }
}

fn write_response(stream: &mut impl Write, resp: &Response) {
    let csp_line = match resp.csp {
        Some(c) => format!("Content-Security-Policy: {c}\r\n"),
        None => String::new(),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n{csp_line}Connection: close\r\n\r\n",
        resp.status,
        reason(resp.status),
        resp.content_type,
        resp.body.len(),
    );
    let _ = stream.write_all(&resp.body);
    let _ = stream.flush();
}

fn serve_one(agent: &mut Agent, stream: &mut (impl Read + Write), cfg: &HttpConfig) {
    match read_request(stream) {
        Ok(req) => {
            let resp = handle_response(agent, cfg, &req);
            write_response(stream, &resp);
        }
        Err((status, msg)) => {
            let resp = Response::json(status, &json!({"ok": false, "error": {"code": "FTERN_PARSE", "message": msg}}));
            write_response(stream, &resp);
        }
    }
}

/// Load a PEM certificate chain and private key into a rustls `ServerConfig`
/// (`FTERN_ADDIN_TLS_CERT` and `FTERN_ADDIN_TLS_KEY`, excel_addin_spec §3).
pub fn load_tls_config(cert_path: &str, key_path: &str) -> Result<Arc<ServerConfig>, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
        .map_err(|e| format!("cannot read TLS certificate {cert_path}: {e}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("invalid PEM certificate in {cert_path}: {e}"))?;
    if certs.is_empty() {
        return Err(format!("no certificates found in {cert_path}"));
    }
    let key = PrivateKeyDer::from_pem_file(key_path).map_err(|e| format!("cannot read TLS private key {key_path}: {e}"))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS protocol config error: {e}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("TLS certificate/key mismatch: {e}"))?;
    Ok(Arc::new(cfg))
}

/// Serve plain HTTP until the process is stopped.
pub fn serve(agent: &mut Agent, listener: TcpListener, cfg: &HttpConfig) {
    for conn in listener.incoming() {
        let Ok(mut stream) = conn else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
        serve_one(agent, &mut stream, cfg);
    }
}

/// Serve HTTPS (TLS via rustls) until the process is stopped.
pub fn serve_tls(agent: &mut Agent, listener: TcpListener, cfg: &HttpConfig, tls: Arc<ServerConfig>) {
    for conn in listener.incoming() {
        let Ok(mut tcp) = conn else { continue };
        // Short read timeout so idle browser preconnect sockets cannot stall the loop.
        let _ = tcp.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
        let Ok(mut server_conn) = rustls::ServerConnection::new(Arc::clone(&tls)) else {
            continue;
        };
        let mut tls_stream = rustls::Stream::new(&mut server_conn, &mut tcp);
        serve_one(agent, &mut tls_stream, cfg);
    }
}

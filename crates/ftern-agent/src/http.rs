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

use crate::{Agent, mcp};
use serde_json::{Value as J, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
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

/// Route one request. Pure apart from the agent call, so it is tested without sockets.
pub fn handle(agent: &mut Agent, cfg: &HttpConfig, req: &Request) -> (u16, J) {
    if let Some(t) = &cfg.token {
        let given = req.header("authorization").and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
        if !ct_eq(given.as_bytes(), t.as_bytes()) {
            return (
                401,
                json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "missing or wrong bearer token"}}),
            );
        }
    }
    if cfg.loopback && !req.header("host").is_some_and(loopback_host) {
        return (
            403,
            json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "the Host header must name a loopback host"}}),
        );
    }
    if let Some(o) = req.header("origin")
        && !loopback_origin(o)
    {
        return (
            403,
            json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "cross-origin requests are refused"}}),
        );
    }
    let path = req.path.split('?').next().unwrap_or("");
    match (req.method.as_str(), path) {
        ("GET", "/health") => (200, json!({"ok": true, "server": "ftern", "read_only": agent.read_only})),
        ("GET", "/tools") => (200, agent.call("tools", &json!({}))),
        ("POST", p) if p == "/mcp" || p.starts_with("/call/") => {
            let ct = req.header("content-type").unwrap_or("").to_ascii_lowercase();
            if !ct.starts_with("application/json") {
                return (
                    415,
                    json!({"ok": false, "error": {"code": "FTERN_GUARD", "message": "POST bodies must be Content-Type: application/json"}}),
                );
            }
            let body: J = if req.body.is_empty() {
                json!({})
            } else {
                match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(_) => {
                        return (
                            400,
                            json!({"ok": false, "error": {"code": "FTERN_PARSE", "message": "the body is not valid JSON"}}),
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
                return (200, reply);
            }
            if !body.is_object() {
                return (
                    400,
                    json!({"ok": false, "error": {"code": "FTERN_TYPE", "message": "the body must be a JSON object of verb arguments"}}),
                );
            }
            let verb = &p["/call/".len()..];
            let r = agent.call(verb, &body);
            let status = if r.get("ok") == Some(&J::Bool(true)) { 200 } else { 422 };
            (status, r)
        }
        ("GET" | "POST", _) => (404, json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "no such route"}})),
        _ => (405, json!({"ok": false, "error": {"code": "FTERN_NAME", "message": "method not allowed"}})),
    }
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

fn respond(stream: &mut TcpStream, status: u16, body: &J) {
    let text = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{text}",
        reason(status),
        text.len()
    );
    let _ = stream.flush();
}

/// Serve until the process is stopped.
pub fn serve(agent: &mut Agent, listener: TcpListener, cfg: &HttpConfig) {
    for conn in listener.incoming() {
        let Ok(mut stream) = conn else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
        match read_request(&mut stream) {
            Ok(req) => {
                let (status, body) = handle(agent, cfg, &req);
                respond(&mut stream, status, &body);
            }
            Err((status, msg)) => respond(&mut stream, status, &json!({"ok": false, "error": {"code": "FTERN_PARSE", "message": msg}})),
        }
    }
}

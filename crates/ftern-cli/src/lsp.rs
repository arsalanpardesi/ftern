//! `ftern lsp` (spec 05 §13): a language server over stdio (JSON-RPC 2.0 with LSP's
//! `Content-Length` framing). It offers diagnostics, hover types, go-to-definition and
//! completion of measures, inputs, dimensions and members.
//!
//! What it reads: the documents the editor sends, plus the other `.tern` files in the same
//! directory as an open document (a model is a directory). It never writes files, never
//! opens a workspace and never reaches the network.

use ftern_lang::CheckedModel;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Hard cap on one message, so a broken client cannot make the server allocate without bound.
const MAX_MESSAGE: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub struct Server {
    /// Open documents: uri → text.
    docs: BTreeMap<String, String>,
    shutdown: bool,
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let p = uri.strip_prefix("file://")?;
    // Percent-decoding of the characters editors escape in paths.
    let mut out: Vec<u8> = vec![];
    let b = p.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = p.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    let out = String::from_utf8_lossy(&out).to_string();
    Some(PathBuf::from(out))
}

impl Server {
    /// The model a document belongs to: every `.tern` file in its directory, with open
    /// documents taking precedence over the disk copy. Returns the files and the index of the
    /// document itself.
    fn model_of(&self, uri: &str) -> (Vec<(String, String)>, Option<usize>) {
        let mut files: BTreeMap<String, String> = BTreeMap::new();
        let me = uri_to_path(uri);
        if let Some(dir) = me.as_ref().and_then(|p| p.parent().map(Path::to_path_buf))
            && let Ok(rd) = std::fs::read_dir(&dir)
        {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.extension().is_some_and(|x| x == "tern")
                    && let Ok(s) = std::fs::read_to_string(&p)
                {
                    files.insert(p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), s);
                }
            }
            for (u, text) in &self.docs {
                if let Some(p) = uri_to_path(u)
                    && p.parent() == Some(dir.as_path())
                {
                    files.insert(p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), text.clone());
                }
            }
        }
        let my_name = me.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string());
        if let (Some(n), Some(text)) = (&my_name, self.docs.get(uri)) {
            files.insert(n.clone(), text.clone());
        }
        let list: Vec<(String, String)> = files.into_iter().collect();
        let idx = my_name.and_then(|n| list.iter().position(|(p, _)| *p == n));
        (list, idx)
    }

    fn diagnostics(&self, uri: &str) -> J {
        let (files, me) = self.model_of(uri);
        let my_name = me.map(|i| files[i].0.clone());
        let diags = match ftern_lang::compile(&files) {
            Ok(_) => vec![],
            Err(e) => {
                let here = e.at.file.is_none() || e.at.file == my_name;
                if !here {
                    // The error is in a sibling file: point at the top of this one.
                    vec![json!({"range": range(1, 1, 1), "severity": 1, "source": "ftern", "code": e.code.as_str(),
                        "message": format!("{} ({}:{})", e.message, e.at.file.unwrap_or_default(), e.at.line.unwrap_or(0))})]
                } else {
                    let mut msg = e.message.clone();
                    if let Some(f) = &e.fix {
                        msg.push_str("\nfix: ");
                        msg.push_str(f);
                    }
                    vec![
                        json!({"range": range(e.at.line.unwrap_or(1), e.at.col.unwrap_or(1), 1), "severity": 1, "source": "ftern",
                        "code": e.code.as_str(), "message": msg}),
                    ]
                }
            }
        };
        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": diags}})
    }

    fn compiled(&self, uri: &str) -> Option<(CheckedModel, Vec<(String, String)>)> {
        let (files, _) = self.model_of(uri);
        ftern_lang::compile(&files).ok().map(|cm| (cm, files))
    }

    fn word_at(&self, uri: &str, pos: &J) -> Option<String> {
        let text = self.docs.get(uri)?;
        let line = pos.get("line")?.as_u64()? as usize;
        let ch = pos.get("character")?.as_u64()? as usize;
        let l: Vec<char> = text.split('\n').nth(line)?.chars().collect();
        let is_w = |c: char| c.is_alphanumeric() || c == '_';
        let mut a = ch.min(l.len());
        while a > 0 && is_w(l[a - 1]) {
            a -= 1;
        }
        let mut b = ch.min(l.len());
        while b < l.len() && is_w(l[b]) {
            b += 1;
        }
        (a < b).then(|| l[a..b].iter().collect())
    }

    fn hover(&self, p: &J) -> J {
        let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("");
        let Some(w) = self.word_at(uri, p.get("position").unwrap_or(&J::Null)) else {
            return J::Null;
        };
        let Some((cm, _)) = self.compiled(uri) else { return J::Null };
        let text = if let Some(ni) = cm.nodes.get(&w) {
            let kind = if ni.is_input() {
                "input"
            } else if ni.is_metric() {
                "metric"
            } else {
                "measure"
            };
            let mut s = format!(
                "{kind} {w}: {} over {} ({})",
                ni.ty.vt,
                ftern_lang::types::shape_text(&ni.ty.shape),
                ftern_lang::types::class_name(ni.ty.class)
            );
            if let Some(e) = ni.expr() {
                s.push_str(&format!("\n= {}", ftern_lang::print::expr_text(e)));
            }
            s
        } else if let Some(d) = cm.dims.get(&w) {
            format!("dimension {w} ({} literal members)", d.decl.literal_members.len())
        } else if cm.versions.contains_key(&w) {
            format!("version {w}")
        } else {
            return J::Null;
        };
        json!({"contents": {"kind": "markdown", "value": format!("```tern\n{text}\n```")}})
    }

    fn definition(&self, p: &J) -> J {
        let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("");
        let Some(w) = self.word_at(uri, p.get("position").unwrap_or(&J::Null)) else {
            return J::Null;
        };
        let Some((cm, files)) = self.compiled(uri) else { return J::Null };
        let Some(ni) = cm.nodes.get(&w) else { return J::Null };
        let Some(dir) = uri_to_path(uri).and_then(|p| p.parent().map(Path::to_path_buf)) else {
            return J::Null;
        };
        let Some((name, _)) = files.get(ni.span.file as usize) else { return J::Null };
        let target = format!("file://{}", dir.join(name).to_string_lossy());
        json!({"uri": target, "range": range(ni.span.line, ni.span.col, w.chars().count() as u32)})
    }

    fn completion(&self, p: &J) -> J {
        let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("");
        let Some((cm, _)) = self.compiled(uri) else { return json!([]) };
        let mut items = vec![];
        for (n, ni) in &cm.nodes {
            let kind = if ni.is_input() { 6 } else { 3 }; // Variable, Function
            items.push(json!({"label": n, "kind": kind, "detail": format!("{} over {}", ni.ty.vt, ftern_lang::types::shape_text(&ni.ty.shape))}));
        }
        for (d, di) in &cm.dims {
            items.push(json!({"label": d, "kind": 7, "detail": "dimension"}));
            for m in &di.decl.literal_members {
                items.push(json!({"label": format!("{d}.\"{}\"", m.key), "kind": 20, "detail": m.name.clone().unwrap_or_default()}));
            }
        }
        for v in cm.versions.keys() {
            items.push(json!({"label": v, "kind": 21, "detail": "version"}));
        }
        J::Array(items)
    }

    /// Handle one message. Returns the replies and notifications to send, in order.
    pub fn handle(&mut self, msg: &J) -> Vec<J> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let p = msg.get("params").cloned().unwrap_or(J::Null);
        let reply = |result: J| json!({"jsonrpc": "2.0", "id": id.clone().unwrap_or(J::Null), "result": result});
        match method {
            "initialize" => vec![reply(json!({
                "capabilities": {
                    "textDocumentSync": 1,
                    "hoverProvider": true,
                    "definitionProvider": true,
                    "completionProvider": {"triggerCharacters": ["."]}
                },
                "serverInfo": {"name": "ftern-lsp", "version": env!("CARGO_PKG_VERSION")}
            }))],
            "initialized" => vec![],
            "shutdown" => {
                self.shutdown = true;
                vec![reply(J::Null)]
            }
            "textDocument/didOpen" => {
                let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let text = p.pointer("/textDocument/text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.docs.insert(uri.clone(), text);
                vec![self.diagnostics(&uri)]
            }
            "textDocument/didChange" => {
                let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("").to_string();
                // Full sync: the last change carries the whole text.
                if let Some(t) = p
                    .get("contentChanges")
                    .and_then(|c| c.as_array())
                    .and_then(|c| c.last())
                    .and_then(|c| c.get("text"))
                    .and_then(|t| t.as_str())
                {
                    self.docs.insert(uri.clone(), t.to_string());
                }
                vec![self.diagnostics(&uri)]
            }
            "textDocument/didSave" => {
                let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("").to_string();
                vec![self.diagnostics(&uri)]
            }
            "textDocument/didClose" => {
                let uri = p.pointer("/textDocument/uri").and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.docs.remove(&uri);
                vec![json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": []}})]
            }
            "textDocument/hover" => vec![reply(self.hover(&p))],
            "textDocument/definition" => vec![reply(self.definition(&p))],
            "textDocument/completion" => vec![reply(self.completion(&p))],
            _ if id.is_some() => {
                vec![json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {method}")}})]
            }
            _ => vec![],
        }
    }
}

/// An LSP range on one line from 1-based line and column.
fn range(line: u32, col: u32, len: u32) -> J {
    let l = line.saturating_sub(1);
    let c = col.saturating_sub(1);
    json!({"start": {"line": l, "character": c}, "end": {"line": l, "character": c + len.max(1)}})
}

/// Read one framed message. `None` at end of input or on a malformed frame.
pub fn read_message(r: &mut impl BufRead) -> Option<J> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().ok();
        }
    }
    let n = len.filter(|n| *n <= MAX_MESSAGE)?;
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

pub fn write_message(w: &mut impl Write, m: &J) -> std::io::Result<()> {
    let body = m.to_string();
    write!(w, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    w.flush()
}

/// Serve until `exit` or end of input. Returns the process exit code LSP asks for.
pub fn serve_stdio() -> u8 {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    let mut s = Server::default();
    while let Some(msg) = read_message(&mut input) {
        if msg.get("method").and_then(|v| v.as_str()) == Some("exit") {
            return if s.shutdown { 0 } else { 1 };
        }
        for r in s.handle(&msg) {
            if write_message(&mut out, &r).is_err() {
                return 1;
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "tern 1.0\nmodel m\ncalendar C = monthly(start: 2026-01-01, end: 2027-01-01)\ntime Time = C\ndimension P { members [\"a\", \"b\"] }\ninput X: number over [P, Time]\nmeasure Y = X * 2\n";

    fn open(s: &mut Server, uri: &str, text: &str) -> Vec<J> {
        s.handle(&json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": uri, "text": text}}}))
    }

    #[test]
    fn diagnostics_hover_definition_completion() {
        let mut s = Server::default();
        let init = s.handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}));
        assert_eq!(init[0]["result"]["capabilities"]["hoverProvider"], true);
        // A path that does not exist: only the open document is compiled.
        let uri = "file:///nonexistent-ftern-lsp-test/model.tern";
        let d = open(&mut s, uri, GOOD);
        assert_eq!(d[0]["params"]["diagnostics"].as_array().unwrap().len(), 0);
        let bad = GOOD.replace("X * 2", "X * Nope");
        let d = open(&mut s, uri, &bad);
        let diags = d[0]["params"]["diagnostics"].as_array().unwrap();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0]["range"]["start"]["line"], 6);
        open(&mut s, uri, GOOD);
        let h = s.handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/hover", "params": {"textDocument": {"uri": uri}, "position": {"line": 6, "character": 9}}}));
        let txt = h[0]["result"]["contents"]["value"].as_str().unwrap();
        assert!(txt.contains("measure Y: number over [P, Time]"), "{txt}");
        let g = s.handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "textDocument/definition", "params": {"textDocument": {"uri": uri}, "position": {"line": 6, "character": 12}}}));
        assert_eq!(g[0]["result"]["range"]["start"]["line"], 5);
        let c = s.handle(&json!({"jsonrpc": "2.0", "id": 4, "method": "textDocument/completion", "params": {"textDocument": {"uri": uri}}}));
        let labels: Vec<&str> = c[0]["result"].as_array().unwrap().iter().filter_map(|i| i["label"].as_str()).collect();
        assert!(labels.contains(&"Y") && labels.contains(&"P") && labels.contains(&"P.\"a\""));
        let u = s.handle(&json!({"jsonrpc": "2.0", "id": 5, "method": "nope"}));
        assert_eq!(u[0]["error"]["code"], -32601);
    }

    #[test]
    fn framing_roundtrip_and_limits() {
        let mut buf = vec![];
        write_message(&mut buf, &json!({"a": 1})).unwrap();
        let mut r = std::io::BufReader::new(&buf[..]);
        assert_eq!(read_message(&mut r), Some(json!({"a": 1})));
        let huge = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE + 1);
        let mut r = std::io::BufReader::new(huge.as_bytes());
        assert_eq!(read_message(&mut r), None);
    }
}

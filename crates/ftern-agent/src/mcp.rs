//! MCP server (spec 15 §5): JSON-RPC 2.0 over stdio, one tool per verb.

use crate::{Agent, USAGE_GUIDE, VERBS, schema, ui};
use serde_json::{Value as J, json};
use std::io::{BufRead, Write};

pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

fn err(id: &J, code: i64, message: &str) -> J {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Handle one JSON-RPC message. Returns None for notifications.
pub fn handle(agent: &mut Agent, msg: &J) -> Option<J> {
    let id = msg.get("id").cloned().unwrap_or(J::Null);
    let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    msg.get("id")?;
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSIONS[0] };
            json!({"protocolVersion": version,
                   "capabilities": {"tools": {"listChanged": false}, "resources": {"subscribe": false, "listChanged": false}},
                   "serverInfo": {"name": "ftern", "version": env!("CARGO_PKG_VERSION")},
                   "instructions": USAGE_GUIDE})
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools": VERBS.iter().filter(|(n, _, _)| !(agent.read_only && matches!(*n, "hold" | "version" | "model_apply" | "data"))).map(|(name, desc, writes)| {
                let input = schema::input_schema(name).unwrap_or_else(|| json!({"type": "object"}));
                let mut tool = json!({
                    "name": format!("ftern_{name}"), "description": schema::tool_description(name, desc, &input),
                    "inputSchema": input,
                    "annotations": {"readOnlyHint": !writes, "openWorldHint": false}});
                if *name == "view" {
                    tool["_meta"] = json!({"ui": {"resourceUri": ui::MCP_RESOURCE_URI}});
                }
                tool
            }).collect::<Vec<_>>()})
        }
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let verb = name.strip_prefix("ftern_").unwrap_or(name);
            let args = params.get("arguments").cloned().filter(|a| a.is_object()).unwrap_or(json!({}));
            let res = agent.call(verb, &args);
            let is_error = res.get("ok") == Some(&J::Bool(false));
            let mut out = json!({"content": [{"type": "text", "text": res.to_string()}], "structuredContent": res, "isError": is_error});
            if verb == "view" && !is_error {
                out["_meta"] = json!({"ui": {"resourceUri": ui::MCP_RESOURCE_URI}});
            }
            out
        }
        "resources/list" => json!({"resources": [
            {"uri": ui::MCP_RESOURCE_URI, "name": "ftern View Renderer", "description": "Self-contained interactive renderer for verified ftern view specs (MCP Apps).", "mimeType": ui::MCP_RESOURCE_MIME}]}),
        "resources/templates/list" => json!({"resourceTemplates": [
            {"uriTemplate": "ftern://measure/{name}", "name": "Measure", "description": "A measure's type, shape, formula and dependencies.", "mimeType": "application/json"},
            {"uriTemplate": "ftern://run/{run_id}/summary", "name": "Run summary", "description": "The recorded summary of an operator run: rule, arguments, model hash, identity and status.", "mimeType": "application/json"},
            {"uriTemplate": "ftern://run/{run_id}/lineage", "name": "Run lineage", "description": "Lineage rows of an operator run.", "mimeType": "application/json"}]}),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            if uri == ui::MCP_RESOURCE_URI {
                json!({"contents": [{"uri": uri, "mimeType": ui::MCP_RESOURCE_MIME, "text": ui::MCP_APP_HTML}]})
            } else {
                let rest = uri.strip_prefix("ftern://").unwrap_or("");
                let parts: Vec<&str> = rest.split('/').collect();
                let res = match parts.as_slice() {
                    ["measure", n] => agent.call("describe", &json!({"name": n})),
                    ["run", id, "summary"] => agent.run_summary(id),
                    ["run", id, "lineage"] => agent.call("lineage", &json!({"run_id": id})),
                    _ => return Some(err(&id, -32002, "unknown resource")),
                };
                json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": res.to_string()}]})
            }
        }
        "prompts/list" => json!({"prompts": []}),
        _ => return Some(err(&id, -32601, &format!("method not found: {method}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Serve MCP over stdio until stdin closes. Logs go to stderr, never stdout.
pub fn serve_stdio(agent: &mut Agent) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<J>(&line) {
            Ok(J::Array(batch)) => {
                let out: Vec<J> = batch.iter().filter_map(|m| handle(agent, m)).collect();
                if out.is_empty() { None } else { Some(J::Array(out)) }
            }
            Ok(msg) => handle(agent, &msg),
            Err(_) => Some(err(&J::Null, -32700, "parse error")),
        };
        if let Some(r) = reply
            && writeln!(stdout, "{r}").and_then(|_| stdout.flush()).is_err()
        {
            break;
        }
    }
}

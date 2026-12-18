//! Embedded static bundle for the headless UI view kit (`ftern serve --ui`,
//! ui_components_spec §7.1, §8, §9).
//!
//! Security:
//! - Every asset is embedded at compile time; nothing is ever read from disk at runtime.
//! - Paths are matched against a fixed table after stripping `/ui/`; traversal (`..`) and
//!   unknown paths return `None` (404).
//! - Served only on `GET` with a strict Content-Security-Policy (no inline script, no `eval`,
//!   no remote fonts or CDN).

pub const CSP: &str = "default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'none'";

pub const MCP_RESOURCE_URI: &str = "ui://ftern/view";
pub const MCP_RESOURCE_MIME: &str = "text/html;profile=mcp-app";

/// Self-contained MCP Apps HTML resource (`ui://ftern/view`) with the component bundle inlined
/// and zero remote scripts (ui_components_spec §7.1).
pub const MCP_APP_HTML: &str = include_str!("../ui/mcp-app.html");

/// Canonical JSON Schema file embedded alongside the UI assets (checked for freshness against
/// `crate::view::view_json_schema()`).
pub const VIEW_SCHEMA_JSON: &str = include_str!("../ui/ftern-view.schema.json");

pub const FILES: &[(&str, &str, &[u8])] = &[
    ("index.html", "text/html; charset=utf-8", include_bytes!("../ui/index.html")),
    ("app.css", "text/css; charset=utf-8", include_bytes!("../ui/app.css")),
    ("app.js", "application/javascript; charset=utf-8", include_bytes!("../ui/app.js")),
    ("ftern-ui.js", "application/javascript; charset=utf-8", include_bytes!("../ui/ftern-ui.js")),
    (
        "ftern-ui-react.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../ui/ftern-ui-react.js"),
    ),
    (
        "ftern-view.schema.json",
        "application/json; charset=utf-8",
        include_bytes!("../ui/ftern-view.schema.json"),
    ),
    ("mcp-app.html", "text/html; charset=utf-8", include_bytes!("../ui/mcp-app.html")),
];

/// Look up an embedded UI asset by request path (e.g. `/ui/index.html`, `/ui/ftern-ui.js`).
/// `/ui` and `/ui/` resolve to `index.html`. Traversal and unknown paths return `None`.
pub fn get(path: &str) -> Option<(&'static str, &'static [u8])> {
    if path == "/ui" || path == "/ui/" {
        return FILES.iter().find(|(name, _, _)| *name == "index.html").map(|(_, ct, bytes)| (*ct, *bytes));
    }
    let rel = path.strip_prefix("/ui/")?;
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    FILES.iter().find(|(name, _, _)| *name == rel).map(|(_, ct, bytes)| (*ct, *bytes))
}

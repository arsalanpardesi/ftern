//! Embedded static bundle for the Excel add-in (`ftern serve --addin`, excel_addin_spec §3, §7).
//!
//! Security:
//! - Every asset is embedded at compile time; nothing is ever read from disk at runtime.
//! - Paths are matched against a fixed table after stripping `/addin/`; traversal (`..`) and
//!   unknown paths return `None` (404).
//! - Served only on `GET` with a strict Content-Security-Policy (no inline script, no `eval`).

pub const CSP: &str = "default-src 'self'; script-src 'self' https://appsforoffice.microsoft.com; style-src 'self'; object-src 'none'";

pub const FILES: &[(&str, &str, &[u8])] = &[
    ("taskpane.html", "text/html; charset=utf-8", include_bytes!("../../../addin/dist/taskpane.html")),
    (
        "functions.html",
        "text/html; charset=utf-8",
        include_bytes!("../../../addin/dist/functions.html"),
    ),
    ("taskpane.css", "text/css; charset=utf-8", include_bytes!("../../../addin/dist/taskpane.css")),
    (
        "core.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../../../addin/dist/core.js"),
    ),
    (
        "functions.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../../../addin/dist/functions.js"),
    ),
    (
        "taskpane.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../../../addin/dist/taskpane.js"),
    ),
    (
        "functions.json",
        "application/json; charset=utf-8",
        include_bytes!("../../../addin/dist/functions.json"),
    ),
    ("icon-32.png", "image/png", include_bytes!("../../../addin/dist/icon-32.png")),
    ("icon-80.png", "image/png", include_bytes!("../../../addin/dist/icon-80.png")),
];

/// Look up an embedded add-in asset by request path (e.g. `/addin/taskpane.html`).
pub fn get(path: &str) -> Option<(&'static str, &'static [u8])> {
    let rel = path.strip_prefix("/addin/")?;
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    FILES.iter().find(|(name, _, _)| *name == rel).map(|(_, ct, bytes)| (*ct, *bytes))
}

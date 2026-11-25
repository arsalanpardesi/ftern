//! Conformance runner (spec 17 §2). A case is a directory with `case.toml`, an optional model
//! (`model = "<dir>"` relative to the case, or a `model/` directory), and `actions.jsonl`:
//! one agent call per line, `{"verb": ..., "args": {...}, "expect": {...}}`.
//!
//! Expectations (all optional): `ok` (bool), `code` (error code), `summary` (subset match of
//! the reply's summary object), and `at` (a list of `[json_pointer, value]` pairs). Values
//! are compared exactly as canonical strings: there is no float comparison.

use crate::Agent;
use ftern::{CalcBackend, Workspace, read_model_dir};
use serde_json::Value as J;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct CaseResult {
    pub id: String,
    pub passed: bool,
    pub failures: Vec<String>,
}

fn find_cases(root: &Path, out: &mut Vec<PathBuf>) {
    if root.join("case.toml").exists() {
        out.push(root.to_path_buf());
        return;
    }
    if let Ok(rd) = std::fs::read_dir(root) {
        let mut dirs: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for d in dirs {
            find_cases(&d, out);
        }
    }
}

fn matches(got: &J, want: &J) -> bool {
    match (got, want) {
        (J::Object(g), J::Object(w)) => w.iter().all(|(k, v)| g.get(k).is_some_and(|x| matches(x, v))),
        _ => got == want,
    }
}

pub fn run_case(dir: &Path) -> CaseResult {
    run_case_with(dir, None)
}

/// Run a case with a calculation backend for the session (sql_pushdown_spec §10.1): the host
/// sets it before the agent sees the workspace.
pub fn run_case_with(dir: &Path, calc: Option<(CalcBackend, u64)>) -> CaseResult {
    let mut failures = vec![];
    let case: toml::Table = match std::fs::read_to_string(dir.join("case.toml")).ok().and_then(|s| s.parse().ok()) {
        Some(c) => c,
        None => {
            return CaseResult {
                id: dir.display().to_string(),
                passed: false,
                failures: vec!["case.toml is missing or invalid".into()],
            };
        }
    };
    let id = case.get("id").and_then(|v| v.as_str()).unwrap_or("?").to_string();
    let ws = Workspace::memory().and_then(|mut w| {
        if let Some((mode, min_rows)) = calc {
            w.use_calc_backend(mode, min_rows)?;
        }
        Ok(w)
    });
    let mut ws = match ws {
        Ok(w) => w,
        Err(e) => {
            return CaseResult {
                id,
                passed: false,
                failures: vec![e.to_string()],
            };
        }
    };
    let model_dir = case
        .get("model")
        .and_then(|v| v.as_str())
        .map(|m| dir.join(m))
        .or_else(|| dir.join("model").exists().then(|| dir.join("model")));
    let mut model_err = None;
    if let Some(md) = model_dir {
        match read_model_dir(&md.to_string_lossy()).and_then(|f| ws.load_model(f)) {
            Ok(_) => {}
            Err(e) => model_err = Some(e),
        }
    }
    // A case may expect the model itself to fail to compile.
    if let Some(want) = case.get("expect_model_error").and_then(|v| v.as_str()) {
        match &model_err {
            Some(e) if e.code.as_str() == want => {}
            Some(e) => failures.push(format!("model error {} (want {want}): {}", e.code, e.message)),
            None => failures.push(format!("model compiled, want {want}")),
        }
        return CaseResult {
            passed: failures.is_empty(),
            id,
            failures,
        };
    }
    if let Some(e) = model_err {
        failures.push(format!("model failed: {e}"));
        return CaseResult { id, passed: false, failures };
    }
    let mut agent = Agent::new(ws, false);
    let actions = std::fs::read_to_string(dir.join("actions.jsonl")).unwrap_or_default();
    for (i, line) in actions.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let act: J = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("action {}: invalid JSON: {e}", i + 1));
                continue;
            }
        };
        let verb = act.get("verb").and_then(|v| v.as_str()).unwrap_or("");
        let args = act.get("args").cloned().unwrap_or(J::Object(Default::default()));
        let reply = agent.call(verb, &args);
        let Some(exp) = act.get("expect") else {
            if reply.get("ok") != Some(&J::Bool(true)) {
                failures.push(format!("action {} ({verb}) failed: {}", i + 1, reply.get("error").cloned().unwrap_or(J::Null)));
            }
            continue;
        };
        if let Some(ok) = exp.get("ok")
            && reply.get("ok") != Some(ok)
        {
            failures.push(format!("action {} ({verb}): ok = {}, want {ok}; reply {}", i + 1, reply["ok"], short(&reply)));
        }
        if let Some(code) = exp.get("code")
            && reply.pointer("/error/code") != Some(code)
        {
            failures.push(format!(
                "action {} ({verb}): error code {}, want {code}",
                i + 1,
                reply.pointer("/error/code").cloned().unwrap_or(J::Null)
            ));
        }
        if let Some(sum) = exp.get("summary")
            && !reply.get("summary").is_some_and(|s| matches(s, sum))
        {
            failures.push(format!(
                "action {} ({verb}): summary {} does not contain {sum}",
                i + 1,
                reply.get("summary").cloned().unwrap_or(J::Null)
            ));
        }
        if let Some(J::Array(pairs)) = exp.get("at") {
            for p in pairs {
                let (Some(ptr), Some(want)) = (p.get(0).and_then(|x| x.as_str()), p.get(1)) else {
                    continue;
                };
                if reply.pointer(ptr) != Some(want) {
                    failures.push(format!(
                        "action {} ({verb}): {ptr} = {}, want {want}",
                        i + 1,
                        reply.pointer(ptr).cloned().unwrap_or(J::Null)
                    ));
                }
            }
        }
    }
    CaseResult {
        passed: failures.is_empty(),
        id,
        failures,
    }
}

fn short(v: &J) -> String {
    let s = v.to_string();
    if s.len() > 400 { format!("{}…", &s[..400]) } else { s }
}

/// Run every case under `root`.
pub fn run_corpus(root: &Path) -> Vec<CaseResult> {
    run_corpus_with(root, None)
}

/// Run every case under `root` with a calculation backend (sql_pushdown_spec §10.1).
pub fn run_corpus_with(root: &Path, calc: Option<(CalcBackend, u64)>) -> Vec<CaseResult> {
    let mut cases = vec![];
    find_cases(root, &mut cases);
    cases.iter().map(|c| run_case_with(c, calc)).collect()
}

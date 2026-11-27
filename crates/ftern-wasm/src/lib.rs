//! `@ftern/wasm` (spec 14 §3): the Tern language and the native evaluator compiled to
//! WebAssembly. DuckDB is not part of this build (spec 18 Q4), so a browser model lives in
//! memory: compile, check and format sources; write inputs; query, explain and run the
//! engine-only planning operators (variance, PVM, rolling forecast). Ledger, statements and
//! storage stay in the native builds.
//!
//! Every function takes and returns JSON text, and amounts are canonical decimal strings
//! (`"1200.00 USD"`): no JS number ever carries money.

use ftern_engine::{Engine, SpreadBy, Val, WriteMode, WriteReq};
use ftern_ops::{RunResult, SVal};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

fn err(e: ftern_types::Error) -> JsError {
    JsError::new(&json!({"code": e.code.as_str(), "message": e.message, "fix": e.fix, "line": e.at.line, "col": e.at.col, "file": e.at.file}).to_string())
}

fn files_of(json_text: &str) -> Result<Vec<(String, String)>, JsError> {
    let v: J = serde_json::from_str(json_text).map_err(|e| JsError::new(&format!("invalid JSON: {e}")))?;
    match v {
        J::String(s) => Ok(vec![("model.tern".into(), s)]),
        J::Array(a) => Ok(a
            .iter()
            .filter_map(|f| match f {
                J::Array(p) => Some((p.first()?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string())),
                J::Object(_) => Some((f.get("path")?.as_str()?.to_string(), f.get("content")?.as_str()?.to_string())),
                _ => None,
            })
            .collect()),
        _ => Err(JsError::new("files must be a source string or [[path, source], …]")),
    }
}

/// Type-check model sources. Returns `{ok, name, nodes, dimensions}` or the error envelope.
#[wasm_bindgen]
pub fn check(files_json: &str) -> Result<String, JsError> {
    let files = files_of(files_json)?;
    Ok(match ftern_lang::compile(&files) {
        Ok(cm) => json!({"ok": true, "name": cm.name, "nodes": cm.nodes.len(), "dimensions": cm.dims.len()}),
        Err(e) => json!({"ok": false, "code": e.code.as_str(), "message": e.message, "fix": e.fix, "file": e.at.file, "line": e.at.line, "col": e.at.col}),
    }
    .to_string())
}

/// Canonical layout of one source file (comments kept).
#[wasm_bindgen]
pub fn format(source: &str) -> String {
    ftern_lang::fmt::format_source(source)
}

/// The built-in function reference as JSON.
#[wasm_bindgen]
pub fn stdlib() -> String {
    J::Array(
        ftern_lang::stdlib::BUILTINS
            .iter()
            .map(|(n, g, s, d)| json!({"name": n, "group": g, "signature": s, "meaning": d}))
            .collect(),
    )
    .to_string()
}

#[wasm_bindgen(js_name = specVersion)]
pub fn spec_version() -> String {
    ftern_types::SPEC_VERSION.to_string()
}

fn sval(v: &SVal) -> J {
    match v {
        SVal::Null => J::Null,
        SVal::Bool(b) => J::Bool(*b),
        other => J::String(other.to_string()),
    }
}

fn run_json(r: &RunResult) -> J {
    let summary: serde_json::Map<String, J> = r.summary.iter().map(|(k, v)| (k.clone(), sval(v))).collect();
    json!({"rule": r.rule, "identity_ok": r.identity_ok, "status": r.status.as_str(), "summary": summary,
        "columns": r.columns, "rows": r.rows.iter().map(|row| row.iter().map(sval).collect::<Vec<_>>()).collect::<Vec<_>>()})
}

/// An in-memory model: the compiled sources and the engine.
#[wasm_bindgen]
pub struct Model {
    engine: Engine,
}

#[wasm_bindgen]
impl Model {
    /// Compile sources (a string, or `[[path, source], …]` as JSON) into an engine.
    #[wasm_bindgen(constructor)]
    pub fn new(files_json: &str) -> Result<Model, JsError> {
        let cm = ftern_lang::compile(&files_of(files_json)?).map_err(err)?;
        Ok(Model {
            engine: Engine::new(cm).map_err(err)?,
        })
    }

    /// Write an input cell: `{version, input, cell, value, mode?, by?, dry_run?}`.
    pub fn write(&mut self, args_json: &str) -> Result<String, JsError> {
        let a: J = serde_json::from_str(args_json).map_err(|e| JsError::new(&format!("invalid JSON: {e}")))?;
        let s = |k: &str| a.get(k).and_then(|v| v.as_str()).map(String::from);
        let cell: BTreeMap<String, String> = a
            .get("cell")
            .and_then(|c| c.as_object())
            .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        let value = match a.get("value") {
            Some(J::String(t)) => Some(ftern_types::Dec::parse(t).map_err(err)?),
            Some(J::Number(n)) if n.is_i64() => Some(ftern_types::Dec::from_i64(n.as_i64().unwrap_or(0))),
            Some(J::Number(_)) => return Err(JsError::new("pass amounts as strings: JS numbers with fractions are not exact")),
            _ => None,
        };
        let mode = match s("mode").as_deref().unwrap_or("set") {
            "set" => WriteMode::Set,
            "spread" => WriteMode::Spread,
            "adjust" => WriteMode::Adjust,
            "clear" => WriteMode::Clear,
            m => return Err(JsError::new(&format!("unknown write mode {m}"))),
        };
        let by = match s("by").as_deref().unwrap_or("even") {
            "even" => SpreadBy::Even,
            "days" => SpreadBy::Days,
            "current" => SpreadBy::Current,
            b => return Err(JsError::new(&format!("unknown spread rule {b}"))),
        };
        let req = WriteReq {
            version: s("version").ok_or_else(|| JsError::new("write needs version"))?,
            target: s("input").ok_or_else(|| JsError::new("write needs input"))?,
            cell,
            value,
            mode,
            by,
            via: None,
            dry_run: a.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false),
            preview: vec![],
        };
        let out = self.engine.write(&req).map_err(err)?;
        let e = &self.engine;
        Ok(json!({"changed": out.changes.len(), "committed": out.committed,
            "changes": out.changes.iter().map(|c| json!({"cell": c.keys.iter().cloned().collect::<BTreeMap<_, _>>(), "old": e.display_val(&c.old), "new": e.display_val(&c.new)})).collect::<Vec<_>>()})
        .to_string())
    }

    /// Run a Tern query: `{columns, rows}` with canonical text values.
    pub fn query(&self, text: &str, versions_json: &str) -> Result<String, JsError> {
        let versions: Vec<String> = serde_json::from_str(versions_json).unwrap_or_default();
        let q = self.engine.query(text, &versions).map_err(err)?;
        let rows: Vec<J> = q
            .rows
            .iter()
            .map(|r| {
                let mut m = serde_json::Map::new();
                m.insert("version".into(), J::String(r.version.clone()));
                for (d, k) in q.dims.iter().zip(&r.keys) {
                    m.insert(d.clone(), J::String(k.clone()));
                }
                for ((n, v), ty) in q.exprs.iter().zip(&r.vals).zip(&q.types) {
                    // A dependent currency (`money<Entity.currency>`) is read from the row's member.
                    let here = match &ty.vt {
                        ftern_lang::VT::Num {
                            ccy: Some(ftern_lang::Ccy::Dep(dn, attr)),
                            ..
                        } => self.engine.data.dim_id(dn).and_then(|d| match r.ctx.get(d) {
                            Some(ftern_engine::Bind::Leaf(i)) => self.engine.member_attr(d, *i, attr).ok().map(|v| self.engine.display_val(&v)),
                            _ => None,
                        }),
                        _ => None,
                    };
                    m.insert(
                        n.clone(),
                        match v {
                            Val::Bool(b) => J::Bool(*b),
                            other => ftern_engine::value_text(other, &ty.vt, here.as_deref()).map(J::String).unwrap_or(J::Null),
                        },
                    );
                }
                J::Object(m)
            })
            .collect();
        Ok(json!({"columns": q.dims.iter().chain(q.exprs.iter()).collect::<Vec<_>>(), "rows": rows}).to_string())
    }

    /// Explain one cell: the formula tree with values and contributions.
    pub fn explain(&self, measure: &str, cell_json: &str, version: &str, depth: u32) -> Result<String, JsError> {
        let cell: BTreeMap<String, String> = serde_json::from_str(cell_json).unwrap_or_default();
        let x = self.engine.explain(measure, version, &cell, depth, 20).map_err(err)?;
        fn tree(x: &ftern_engine::ExplainNode, e: &Engine) -> J {
            json!({"node": x.node, "value": e.node_value_text(&x.node, &x.cell, &x.value), "formula": x.formula,
                "contribution": x.contribution.as_ref().and_then(|v| e.node_value_text(&x.node, &x.cell, v)),
                "children": x.children.iter().map(|c| tree(c, e)).collect::<Vec<_>>()})
        }
        Ok(tree(&x, &self.engine).to_string())
    }

    /// Evaluate every node of the versions and run the model's checks.
    pub fn recalc(&self, versions_json: &str) -> Result<String, JsError> {
        let versions: Vec<String> = serde_json::from_str(versions_json).unwrap_or_default();
        let r = self.engine.recalc(&versions).map_err(err)?;
        Ok(json!({"cells": r.cells, "checks": r.checks.iter().map(|c| json!({"check": c.name, "version": c.version, "failed": c.failed})).collect::<Vec<_>>()}).to_string())
    }

    /// Variance between two versions, explained by members of a dimension.
    pub fn variance(&self, measure: &str, left: &str, right: &str, dim: &str) -> Result<String, JsError> {
        let r = ftern_ops::planning::variance_explain(&self.engine, measure, left, right, dim, &BTreeMap::new(), false).map_err(err)?;
        Ok(run_json(&r).to_string())
    }

    /// Price-volume-mix between two versions.
    pub fn pvm(&self, volume: &str, rate: &str, left: &str, right: &str, mix: &str) -> Result<String, JsError> {
        let r = ftern_ops::planning::pvm(&self.engine, volume, rate, left, right, mix, &BTreeMap::new()).map_err(err)?;
        Ok(run_json(&r).to_string())
    }

    /// Node names with their types, for tooling.
    pub fn nodes(&self) -> String {
        let m = &self.engine.model;
        J::Array(
            m.node_order
                .iter()
                .map(|n| {
                    let ni = &m.nodes[n];
                    json!({"name": n, "type": ni.ty.vt.to_string(), "over": ftern_lang::types::shape_text(&ni.ty.shape), "input": ni.is_input()})
                })
                .collect(),
        )
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SRC: &str = "tern 1.0\nmodel w\ncalendar C = monthly(start: 2026-01-01, end: 2027-01-01)\ntime Time = C\ndimension P { members [\"a\", \"b\"] }\nversion Plan kind budget\nversion Alt kind scenario parent Plan\ninput U: number over [P, Time] default 1\ninput R: money<USD> over [P] default 2.50 USD\nmeasure Rev: money<USD> over [P, Time] = U * R\n";

    #[test]
    fn model_round_trip_without_duckdb() {
        let files = serde_json::to_string(SRC).unwrap();
        assert!(check(&files).unwrap().contains("\"ok\":true"));
        let mut m = Model::new(&files).unwrap();
        m.write(r#"{"version": "Alt", "input": "U", "cell": {"P": "a", "Time": "2026-01"}, "value": "4"}"#)
            .unwrap();
        let q: J = serde_json::from_str(&m.query("query Rev by P where Time = @2026-01", r#"["Alt"]"#).unwrap()).unwrap();
        assert_eq!(q["rows"][0]["Rev"], "10.00 USD");
        let v: J = serde_json::from_str(&m.variance("Rev", "Alt", "Plan", "P").unwrap()).unwrap();
        assert_eq!(v["identity_ok"], true);
        // Error paths build a JS error, which needs a wasm runtime: they are tested from Node
        // (crates/ftern-wasm/test.mjs).
        assert!(format("tern 1.0\n\n\n\nmodel x\n").starts_with("tern 1.0\n\nmodel x"));
    }
}

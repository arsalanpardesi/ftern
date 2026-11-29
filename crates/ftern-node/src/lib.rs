//! The native addon behind the `ftern` npm package (spec 14 §3). Like the Python module it
//! is a thin handle on `Agent::call`; `js/index.js` builds the promise API and turns amounts
//! into `Money` objects with string amounts (no JS number ever carries money).

use ftern::Workspace as Ws;
use ftern_agent::Agent;
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::{Value as J, json};

fn err(e: ftern_types::Error) -> Error {
    let env = json!({"code": e.code.as_str(), "message": e.message, "fix": e.fix, "cells": e.cells});
    Error::new(Status::GenericFailure, env.to_string())
}

fn parse(s: &str) -> Result<J> {
    serde_json::from_str(s).map_err(|e| Error::new(Status::InvalidArg, format!("invalid JSON: {e}")))
}

#[napi]
pub struct Workspace {
    agent: Agent,
}

#[napi]
impl Workspace {
    /// Open (or create) a workspace file.
    #[napi(factory)]
    pub fn open(path: String, actor: Option<String>, read_only: Option<bool>) -> Result<Workspace> {
        let mut ws = Ws::open(&path).map_err(err)?;
        ws.actor = actor.unwrap_or_else(|| "node".into());
        Ok(Workspace {
            agent: Agent::new(ws, read_only.unwrap_or(false)),
        })
    }

    /// A new in-memory workspace.
    #[napi(factory)]
    pub fn memory(actor: Option<String>) -> Result<Workspace> {
        let mut ws = Ws::memory().map_err(err)?;
        ws.actor = actor.unwrap_or_else(|| "node".into());
        Ok(Workspace { agent: Agent::new(ws, false) })
    }

    /// A read-only view as recorded at a UTC instant.
    #[napi]
    pub fn as_recorded(&self, instant: String) -> Result<Workspace> {
        let t = ftern_types::parse_timestamp_us(&instant).map_err(err)?;
        Ok(Workspace {
            agent: Agent::new(self.agent.ws.snapshot_at(t).map_err(err)?, true),
        })
    }

    /// Any agent verb; arguments and reply are JSON text.
    #[napi]
    pub fn call(&mut self, verb: String, args_json: String) -> Result<String> {
        Ok(self.agent.call(&verb, &parse(&args_json)?).to_string())
    }

    /// Check, scratch-evaluate and load the model in a directory.
    #[napi]
    pub fn load_model(&mut self, dir: String) -> Result<String> {
        let files = ftern::read_model_dir(&dir).map_err(err)?;
        let f = json!(files.iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>());
        let chk = self.agent.call("model_check", &json!({"files": f}));
        if chk.get("ok") != Some(&J::Bool(true)) || chk.pointer("/summary/evaluates") != Some(&J::Bool(true)) {
            let e = chk
                .get("error")
                .cloned()
                .or_else(|| chk.pointer("/scratch/error").cloned())
                .unwrap_or(chk.clone());
            return Err(Error::new(Status::GenericFailure, e.to_string()));
        }
        Ok(self.agent.call("model_apply", &json!({"files": f})).to_string())
    }

    #[napi]
    pub fn import_file(&mut self, path: String, mapping_toml: Option<String>) -> Result<String> {
        let p = std::path::Path::new(&path);
        let r = match mapping_toml {
            Some(t) => ftern_xlsx::import::Mapping::parse(&t).and_then(|m| ftern_xlsx::import::import(&mut self.agent, p, &m)),
            None => ftern_xlsx::import::import_template(&mut self.agent, p),
        };
        r.map(|j| j.to_string()).map_err(err)
    }

    #[napi]
    pub fn export_query(&self, query: String, versions: Vec<String>, path: String) -> Result<String> {
        ftern_xlsx::export::query(&self.agent.ws, &query, &versions, std::path::Path::new(&path))
            .map(|j| j.to_string())
            .map_err(err)
    }

    #[napi]
    pub fn export_statement(&mut self, operator: String, args_json: String, path: String) -> Result<String> {
        let a = parse(&args_json)?;
        ftern_xlsx::export::statement(&mut self.agent.ws, &operator, &a, std::path::Path::new(&path))
            .map(|j| j.to_string())
            .map_err(err)
    }

    #[napi]
    pub fn export_template(&self, input: String, version: String, path: String) -> Result<String> {
        ftern_xlsx::export::input_template(&self.agent.ws, &input, &version, std::path::Path::new(&path))
            .map(|j| j.to_string())
            .map_err(err)
    }

    #[napi(getter)]
    pub fn model_hash(&self) -> Option<String> {
        self.agent.ws.model_hash.clone()
    }

    #[napi(getter)]
    pub fn read_only(&self) -> bool {
        self.agent.read_only
    }
}

/// Write a template (built-in name, library name or directory path) into a directory.
#[napi]
pub fn init(dir: String, template: String) -> Result<Vec<String>> {
    ftern::templates::write_template(&template, &dir).map_err(err)
}

/// Names of the built-in templates, then the library's.
#[napi]
pub fn templates() -> Result<Vec<String>> {
    let lib = ftern::templates::library_dir();
    let (all, _) = ftern::templates::list(lib.as_deref()).map_err(err)?;
    Ok(all.into_iter().map(|t| t.name).collect())
}

/// Add a model directory to the template library. Returns the template's directory.
#[napi]
pub fn add_template(name: String, dir: String, description: Option<String>, replace: Option<bool>) -> Result<String> {
    let lib = ftern::templates::require_library().map_err(err)?;
    let p = ftern::templates::add(&name, std::path::Path::new(&dir), description.as_deref(), &lib, replace.unwrap_or(false)).map_err(err)?;
    Ok(p.display().to_string())
}

/// Remove a template from the library.
#[napi]
pub fn remove_template(name: String) -> Result<String> {
    let lib = ftern::templates::require_library().map_err(err)?;
    Ok(ftern::templates::remove(&name, &lib).map_err(err)?.display().to_string())
}

/// Test a template in memory. Returns `{passed, warnings}` as JSON.
#[napi]
pub fn test_template(template: String) -> Result<String> {
    let lib = ftern::templates::library_dir();
    let t = ftern::templates::resolve(&template, lib.as_deref()).map_err(err)?;
    let r = ftern::templates::test(&t).map_err(err)?;
    Ok(serde_json::json!({"passed": r.passed, "warnings": r.warnings}).to_string())
}

#[napi]
pub fn spec_version() -> String {
    ftern_types::SPEC_VERSION.to_string()
}

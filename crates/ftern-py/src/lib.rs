//! The `ftern._ftern` native module (spec 14 §2). It is deliberately small: a workspace
//! handle whose one general entry point is the agent's `call(verb, args)`, plus the host-side
//! operations agents do not have (load a model directory, xlsx import and export, templates).
//! The `ftern` Python package builds the idiomatic API on top and turns amounts into
//! `decimal.Decimal`: no float crosses this boundary.

mod arrow;

use arrow::ArrowStream;
use ftern::{ArrowMoneyMode, CalcBackend, Workspace as Ws};
use ftern_agent::Agent;
use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use serde_json::{Value as J, json};

create_exception!(_ftern, FternError, PyException, "An ftern error; args[0] is the error envelope as JSON.");

fn err(e: ftern_types::Error) -> PyErr {
    let env = json!({"code": e.code.as_str(), "message": e.message, "fix": e.fix, "cells": e.cells,
        "at": {"file": e.at.file, "line": e.at.line, "col": e.at.col, "measure": e.at.measure}});
    FternError::new_err(env.to_string())
}

fn parse(s: &str) -> PyResult<J> {
    serde_json::from_str(s).map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("invalid JSON: {e}")))
}

/// A workspace (`.ftern` file or in memory) behind the agent entry point.
#[pyclass(unsendable, module = "ftern._ftern")]
struct Workspace {
    agent: Agent,
}

#[pymethods]
impl Workspace {
    /// Open (or create) a workspace file.
    #[staticmethod]
    #[pyo3(signature = (path, actor = "python".to_string(), read_only = false))]
    fn open(path: &str, actor: String, read_only: bool) -> PyResult<Workspace> {
        let mut ws = Ws::open(path).map_err(err)?;
        ws.actor = actor;
        Ok(Workspace {
            agent: Agent::new(ws, read_only),
        })
    }

    /// A new in-memory workspace.
    #[staticmethod]
    #[pyo3(signature = (actor = "python".to_string()))]
    fn memory(actor: String) -> PyResult<Workspace> {
        let mut ws = Ws::memory().map_err(err)?;
        ws.actor = actor;
        Ok(Workspace { agent: Agent::new(ws, false) })
    }

    /// A read-only view as recorded at a UTC instant (spec 07 §3.3).
    fn as_recorded(&self, instant: &str) -> PyResult<Workspace> {
        let t = ftern_types::parse_timestamp_us(instant).map_err(err)?;
        let view = self.agent.ws.snapshot_at(t).map_err(err)?;
        Ok(Workspace { agent: Agent::new(view, true) })
    }

    /// Any agent verb: arguments and the reply envelope are JSON text.
    fn call(&mut self, verb: &str, args_json: &str) -> PyResult<String> {
        let args = parse(args_json)?;
        Ok(self.agent.call(verb, &args).to_string())
    }

    /// Compile and load the `.tern` files of a directory (check, scratch evaluation, apply).
    fn load_model(&mut self, dir: &str) -> PyResult<String> {
        let files = ftern::read_model_dir(dir).map_err(err)?;
        self.load_files(files)
    }

    /// Load a model from `[(path, source), …]` given as JSON.
    fn load_model_files(&mut self, files_json: &str) -> PyResult<String> {
        let v = parse(files_json)?;
        let files: Vec<(String, String)> = v
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| Some((f.get(0)?.as_str()?.to_string(), f.get(1)?.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        self.load_files(files)
    }

    /// Import a sheet or CSV through a TOML mapping, or an ftern input template.
    #[pyo3(signature = (path, mapping_toml = None))]
    fn import_file(&mut self, path: &str, mapping_toml: Option<&str>) -> PyResult<String> {
        let p = std::path::Path::new(path);
        let r = match mapping_toml {
            Some(t) => ftern_xlsx::import::Mapping::parse(t).and_then(|m| ftern_xlsx::import::import(&mut self.agent, p, &m)),
            None => ftern_xlsx::import::import_template(&mut self.agent, p),
        };
        r.map(|j| j.to_string()).map_err(err)
    }

    fn export_query(&self, query: &str, versions: Vec<String>, path: &str) -> PyResult<String> {
        ftern_xlsx::export::query(&self.agent.ws, query, &versions, std::path::Path::new(path))
            .map(|j| j.to_string())
            .map_err(err)
    }

    fn export_statement(&mut self, operator: &str, args_json: &str, path: &str) -> PyResult<String> {
        let a = parse(args_json)?;
        ftern_xlsx::export::statement(&mut self.agent.ws, operator, &a, std::path::Path::new(path))
            .map(|j| j.to_string())
            .map_err(err)
    }

    fn export_template(&self, input: &str, version: &str, path: &str) -> PyResult<String> {
        ftern_xlsx::export::input_template(&self.agent.ws, input, version, std::path::Path::new(path))
            .map(|j| j.to_string())
            .map_err(err)
    }

    /// Export every canonical table as Parquet into a directory.
    fn export_parquet(&self, dir: &str) -> PyResult<usize> {
        self.agent.ws.store.export(dir).map_err(err)
    }

    /// Run a Tern query and return an Arrow PyCapsule stream (zero-copy for Polars/PyArrow).
    #[pyo3(signature = (query, versions = vec![], as_recorded = None, money_as = "decimal"))]
    fn query_arrow(&self, query: &str, versions: Vec<String>, as_recorded: Option<&str>, money_as: &str) -> PyResult<ArrowStream> {
        let mode = ArrowMoneyMode::parse(money_as).map_err(err)?;
        let batch = self.agent.ws.query_arrow(query, &versions, as_recorded, mode).map_err(err)?;
        Ok(ArrowStream::from_batch(batch))
    }

    /// Return all detail rows of an operator run as an Arrow PyCapsule stream.
    fn run_arrow(&self, run_id: &str, columns: Vec<String>) -> PyResult<ArrowStream> {
        let batch = self.agent.ws.run_arrow(run_id, &columns).map_err(err)?;
        Ok(ArrowStream::from_batch(batch))
    }

    /// Bulk-import an Arrow-compatible table (Polars DataFrame, PyArrow Table/RecordBatch,
    /// DuckDB relation, or `ArrowStream`) into `staging.<table>` (host only).
    fn import_arrow(&mut self, table: &Bound<'_, PyAny>, into: &str) -> PyResult<usize> {
        if self.agent.read_only {
            return Err(err(ftern_types::Error::new(ftern_types::Code::Guard, "workspace is read-only")));
        }
        let (schema, batches) = arrow::read_arrow_input(table)?;
        self.agent.ws.import_arrow(into, &schema, &batches).map_err(err)
    }

    /// Current calculation backend (`"auto"`, `"native"` or `"shadow"`) and `pushdown_min_rows`.
    #[getter]
    fn calc_backend(&self) -> (String, u64) {
        (self.agent.ws.calc.0.as_str().to_string(), self.agent.ws.calc.1)
    }

    /// Set and persist the workspace calculation backend (host only).
    #[pyo3(signature = (mode, min_rows = 10000))]
    fn set_calc_backend(&mut self, mode: &str, min_rows: u64) -> PyResult<()> {
        if self.agent.read_only {
            return Err(err(ftern_types::Error::new(ftern_types::Code::Guard, "workspace is read-only")));
        }
        let m = CalcBackend::parse(mode).ok_or_else(|| {
            err(ftern_types::Error::new(
                ftern_types::Code::Type,
                format!("unknown calc_backend {mode:?}: use \"auto\", \"native\" or \"shadow\""),
            ))
        })?;
        self.agent.ws.set_calc_backend(m, min_rows).map_err(err)
    }

    /// Override the calculation backend for this session only (host only).
    #[pyo3(signature = (mode, min_rows = 10000))]
    fn use_calc_backend(&mut self, mode: &str, min_rows: u64) -> PyResult<()> {
        let m = CalcBackend::parse(mode).ok_or_else(|| {
            err(ftern_types::Error::new(
                ftern_types::Code::Type,
                format!("unknown calc_backend {mode:?}: use \"auto\", \"native\" or \"shadow\""),
            ))
        })?;
        self.agent.ws.use_calc_backend(m, min_rows).map_err(err)
    }

    #[getter]
    fn model_hash(&self) -> Option<String> {
        self.agent.ws.model_hash.clone()
    }

    #[getter]
    fn read_only(&self) -> bool {
        self.agent.read_only
    }
}

impl Workspace {
    fn load_files(&mut self, files: Vec<(String, String)>) -> PyResult<String> {
        let f = json!(files.iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>());
        let chk = self.agent.call("model_check", &json!({"files": f}));
        if chk.get("ok") != Some(&J::Bool(true)) || chk.pointer("/summary/evaluates") != Some(&J::Bool(true)) {
            let e = chk
                .get("error")
                .cloned()
                .or_else(|| chk.pointer("/scratch/error").cloned())
                .unwrap_or(chk.clone());
            return Err(FternError::new_err(e.to_string()));
        }
        Ok(self.agent.call("model_apply", &json!({"files": f})).to_string())
    }
}

/// Write a template (built-in name, library name or directory path) into a directory.
#[pyfunction]
fn init(dir: &str, template: &str) -> PyResult<Vec<String>> {
    ftern::templates::write_template(template, dir).map_err(err)
}

/// `[(name, description), …]` of the built-in and library templates.
#[pyfunction]
fn templates() -> PyResult<Vec<(String, String)>> {
    let lib = ftern::templates::library_dir();
    let (all, _) = ftern::templates::list(lib.as_deref()).map_err(err)?;
    Ok(all.into_iter().map(|t| (t.name, t.description)).collect())
}

/// Add a model directory to the template library. Returns the template's directory.
#[pyfunction]
#[pyo3(signature = (name, dir, description=None, replace=false))]
fn add_template(name: &str, dir: &str, description: Option<&str>, replace: bool) -> PyResult<String> {
    let lib = ftern::templates::require_library().map_err(err)?;
    let p = ftern::templates::add(name, std::path::Path::new(dir), description, &lib, replace).map_err(err)?;
    Ok(p.display().to_string())
}

/// Remove a template from the library.
#[pyfunction]
fn remove_template(name: &str) -> PyResult<String> {
    let lib = ftern::templates::require_library().map_err(err)?;
    Ok(ftern::templates::remove(name, &lib).map_err(err)?.display().to_string())
}

/// Test a template in memory; returns the steps that passed and any warnings.
#[pyfunction]
fn test_template(template: &str) -> PyResult<(Vec<String>, Vec<String>)> {
    let lib = ftern::templates::library_dir();
    let t = ftern::templates::resolve(template, lib.as_deref()).map_err(err)?;
    let r = ftern::templates::test(&t).map_err(err)?;
    Ok((r.passed, r.warnings))
}

#[pyfunction]
fn spec_version() -> &'static str {
    ftern_types::SPEC_VERSION
}

#[pymodule]
fn _ftern(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Workspace>()?;
    m.add_class::<ArrowStream>()?;
    m.add_function(wrap_pyfunction!(init, m)?)?;
    m.add_function(wrap_pyfunction!(templates, m)?)?;
    m.add_function(wrap_pyfunction!(add_template, m)?)?;
    m.add_function(wrap_pyfunction!(remove_template, m)?)?;
    m.add_function(wrap_pyfunction!(test_template, m)?)?;
    m.add_function(wrap_pyfunction!(spec_version, m)?)?;
    m.add("FternError", m.py().get_type::<FternError>())?;
    Ok(())
}

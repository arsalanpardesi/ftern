//! ftern: an open finance engine for FP&A. This crate is the public facade:
//! [`Workspace`] opens a `.ftern` file, loads a Tern model, writes inputs, posts journals,
//! runs operators and answers queries.

pub mod arrow_io;
pub mod diff;
pub mod functions;
pub mod json;
pub mod run;
pub mod templates;
pub mod workspace;

pub use arrow_io::ArrowMoneyMode;
pub use ftern_engine::{CalcBackend, Engine, SpreadBy, Val, WriteMode, WriteOutcome, WriteReq};
pub use ftern_ops::{Entry, Line, RunResult};
pub use ftern_store::arrow;
pub use ftern_types::{Code, Dec, Error, Result, SPEC_VERSION};
pub use run::OPERATORS;
pub use workspace::{AtomicWrite, Workspace, entry_from_json};

/// Read every `.tern` file under a directory (sorted) as `(relative path, source)`.
pub fn read_model_dir(dir: &str) -> Result<Vec<(String, String)>> {
    let mut out = vec![];
    let root = std::path::Path::new(dir);
    let mut stack = vec![root.to_path_buf()];
    while let Some(p) = stack.pop() {
        let rd = std::fs::read_dir(&p).map_err(|e| Error::new(Code::Io, format!("cannot read {}: {e}", p.display())))?;
        for ent in rd {
            let ent = ent.map_err(|e| Error::new(Code::Io, e.to_string()))?;
            let path = ent.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "tern") {
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
                let src = std::fs::read_to_string(&path).map_err(|e| Error::new(Code::Io, format!("cannot read {}: {e}", path.display())))?;
                out.push((rel, src));
            }
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(Error::new(Code::Io, format!("no .tern files in {dir}")));
    }
    Ok(out)
}

/// A SQL pushdown backend (over its own in-memory DuckDB) for an engine used without a
/// workspace (benchmarks, sql_pushdown_spec §11).
pub fn memory_pushdown(mode: CalcBackend, min_rows: u64, model_hash: &str) -> Result<ftern_engine::Pushdown> {
    memory_pushdown_with(mode, min_rows, model_hash, &ftern_store::pushdown::DbConfig::default())
}

/// As [`memory_pushdown`], with a memory limit and spill directory (sql_pushdown_spec Q4).
pub fn memory_pushdown_with(mode: CalcBackend, min_rows: u64, model_hash: &str, cfg: &ftern_store::pushdown::DbConfig) -> Result<ftern_engine::Pushdown> {
    let backend = ftern_store::pushdown::StoreBackend::with_config(cfg)?;
    ftern_engine::Pushdown::new(Box::new(backend), mode, min_rows, model_hash)
}

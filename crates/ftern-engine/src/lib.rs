//! The ftern engine (spec 06): model data, the native evaluator, versions and scenarios,
//! writeback, recalculation, queries and explanations.

pub mod data;
pub mod engine;
pub mod eval;
pub mod finance;
pub mod fx;
pub mod pushdown;
pub mod query;
pub mod slice;
pub mod value;

pub use data::Member;
pub use engine::{CellChange, CheckResult, Engine, RecalcReport, Settings, SpreadBy, VersionInfo, WriteMode, WriteOutcome, WriteReq};
pub use eval::{Bind, Ctx};
pub use pushdown::{CalcBackend, Pushdown, SqlBackend};
pub use query::{ExplainNode, QRow, QueryResult};
pub use value::{Val, value_text};

#[cfg(test)]
mod tests;

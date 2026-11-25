//! The Tern language (spec 05): lexer, parser and checker.

pub mod ast;
pub mod check;
pub mod fmt;
pub mod inline;
pub mod lexer;
pub mod parser;
pub mod print;
pub mod stdlib;
pub mod types;

pub use check::{CheckedModel, NodeInfo, NodeKind, check};
pub use parser::{Query, parse_expr_str, parse_model_files, parse_query};
pub use types::{Ccy, Shape, Ty, VT};

/// Parse and check a model from `(file name, source)` pairs.
pub fn compile(files: &[(String, String)]) -> ftern_types::Result<CheckedModel> {
    check(parse_model_files(files)?)
}

#[cfg(test)]
mod tests;

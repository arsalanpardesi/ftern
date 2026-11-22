//! Runtime cell values (spec 03 §7, §8).

use ftern_types::{Date, Dec};
use std::fmt;
use std::sync::Arc;

pub type DimId = u16;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Blank,
    Num(Dec),
    Bool(bool),
    Text(Arc<str>),
    Date(Date),
    /// One member of a dimension.
    Mem(DimId, u32),
    /// A set of leaves (an aggregate member such as `@FY26`).
    MemSet(DimId, Arc<Vec<u32>>),
}

impl Val {
    pub fn is_blank(&self) -> bool {
        matches!(self, Val::Blank)
    }
    pub fn num(&self) -> Option<&Dec> {
        match self {
            Val::Num(d) => Some(d),
            _ => None,
        }
    }
    pub fn text(s: &str) -> Val {
        Val::Text(Arc::from(s))
    }
}

impl fmt::Display for Val {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Val::Blank => Ok(()),
            Val::Num(d) => write!(f, "{d}"),
            Val::Bool(b) => write!(f, "{b}"),
            Val::Text(s) => f.write_str(s),
            Val::Date(d) => write!(f, "{d}"),
            Val::Mem(d, i) => write!(f, "#{d}:{i}"),
            Val::MemSet(d, s) => write!(f, "#{d}:{s:?}"),
        }
    }
}

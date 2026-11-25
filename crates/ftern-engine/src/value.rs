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

/// Canonical text of a value of a given type (spec 03 §8): amounts carry their currency (or
/// `ccy_here` for a dependent currency) and unit, quantities their unit. `None` is blank.
pub fn value_text(v: &Val, vt: &ftern_lang::types::VT, ccy_here: Option<&str>) -> Option<String> {
    use ftern_lang::types::{Ccy, VT};
    Some(match v {
        Val::Blank => return None,
        Val::Num(d) => match vt {
            VT::Num { ccy: Some(c), unit } => {
                let code = match c {
                    Ccy::Static(s) => s.clone(),
                    _ => ccy_here.unwrap_or("").to_string(),
                };
                let u = if unit.is_none() {
                    String::new()
                } else {
                    format!("/{}", unit.denominator().join("/"))
                };
                format!("{d} {code}{u}").trim_end().to_string()
            }
            VT::Num { ccy: None, unit } if !unit.is_none() => format!("{d} {unit}"),
            _ => d.to_string(),
        },
        Val::Text(s) => s.to_string(),
        Val::Date(d) => d.to_string(),
        other => other.to_string(),
    })
}

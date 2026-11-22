//! Static types of Tern expressions (spec 05 §5): value type, shape, additivity class.

use crate::ast::Class;
use ftern_types::UnitSig;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ccy {
    Static(String),
    /// `money<Entity.currency>`: the currency is an attribute of the member in the cell.
    Dep(String, String),
    /// A type variable in a function signature.
    Var(String),
}

impl fmt::Display for Ccy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ccy::Static(c) => f.write_str(c),
            Ccy::Dep(d, a) => write!(f, "{d}.{a}"),
            Ccy::Var(v) => f.write_str(v),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VT {
    /// Numbers, money, quantities and prices. `ccy` has exponent 1 when present.
    Num {
        ccy: Option<Ccy>,
        unit: UnitSig,
    },
    Bool,
    Text,
    Date,
    Period,
    Timestamp,
    Member(String),
    FxRate(String, String),
    DayCount,
    Interval,
    Blank,
}

impl VT {
    pub fn number() -> VT {
        VT::Num {
            ccy: None,
            unit: UnitSig::none(),
        }
    }
    pub fn money(c: &str) -> VT {
        VT::Num {
            ccy: Some(Ccy::Static(c.to_string())),
            unit: UnitSig::none(),
        }
    }
    pub fn is_num(&self) -> bool {
        matches!(self, VT::Num { .. })
    }
    pub fn is_money(&self) -> bool {
        matches!(self, VT::Num { ccy: Some(_), unit } if unit.is_none())
    }
    pub fn is_dimensionless(&self) -> bool {
        matches!(self, VT::Num { ccy: None, unit } if unit.is_none())
    }
    /// Default class for a value of this type (spec 03 §6).
    pub fn default_class(&self) -> Class {
        match self {
            VT::Num { ccy: Some(_), unit } if unit.is_none() => Class::Flow,
            VT::Num { ccy: None, unit } if !unit.is_none() && unit.denominator().is_empty() => Class::Flow,
            _ => Class::Intensive,
        }
    }
}

impl fmt::Display for VT {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VT::Num { ccy: None, unit } if unit.is_none() => f.write_str("number"),
            VT::Num { ccy: None, unit } => write!(f, "quantity<{unit}>"),
            VT::Num { ccy: Some(c), unit } if unit.is_none() => write!(f, "money<{c}>"),
            VT::Num { ccy: Some(c), unit } => {
                let num = unit.numerator();
                let den = unit.denominator();
                write!(f, "money<{c}>")?;
                if !num.is_empty() {
                    write!(f, "*{}", num.join("*"))?;
                }
                for d in den {
                    write!(f, "/{d}")?;
                }
                Ok(())
            }
            VT::Bool => f.write_str("bool"),
            VT::Text => f.write_str("text"),
            VT::Date => f.write_str("date"),
            VT::Period => f.write_str("period"),
            VT::Timestamp => f.write_str("timestamp"),
            VT::Member(d) => write!(f, "member<{d}>"),
            VT::FxRate(a, b) => write!(f, "fx_rate<{a}/{b}>"),
            VT::DayCount => f.write_str("day_count"),
            VT::Interval => f.write_str("interval"),
            VT::Blank => f.write_str("blank"),
        }
    }
}

/// Dimension name → level (`None` = leaf).
pub type Shape = BTreeMap<String, Option<String>>;

pub fn shape_text(s: &Shape) -> String {
    let parts: Vec<String> = s
        .iter()
        .map(|(d, l)| match l {
            Some(l) => format!("{d}.{l}"),
            None => d.clone(),
        })
        .collect();
    format!("[{}]", parts.join(", "))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ty {
    pub vt: VT,
    pub shape: Shape,
    pub class: Class,
}

impl Ty {
    pub fn scalar(vt: VT) -> Ty {
        Ty {
            vt,
            shape: Shape::new(),
            class: Class::Intensive,
        }
    }
    pub fn with_shape(mut self, s: Shape) -> Ty {
        self.shape = s;
        self
    }
}

pub fn class_name(c: Class) -> &'static str {
    match c {
        Class::Flow => "flow",
        Class::Stock => "stock",
        Class::Intensive => "intensive",
    }
}

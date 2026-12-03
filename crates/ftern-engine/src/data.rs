//! Dimension members, attributes, levels and hierarchies (spec 04 §1).

use crate::value::{DimId, Val};
use ftern_lang::ast::{Lit, TypeExpr};
use ftern_lang::check::{CheckedModel, TIME_LEVELS};
use ftern_types::{Calendar, Code, Date, Dec, Error, Result};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Member {
    pub key: String,
    pub name: String,
    pub attrs: BTreeMap<String, Val>,
}

#[derive(Clone, Debug, Default)]
pub struct Level {
    /// Distinct level values (sorted).
    pub values: Vec<String>,
    /// Level value index for each leaf.
    pub of_leaf: Vec<u32>,
    /// Leaves under each level value.
    pub leaves: Vec<Vec<u32>>,
}

#[derive(Clone, Debug, Default)]
pub struct DimData {
    pub id: DimId,
    pub name: String,
    pub is_time: bool,
    pub members: Vec<Member>,
    pub index: HashMap<String, u32>,
    pub levels: BTreeMap<String, Level>,
    /// Parent-child hierarchy nodes: node key → descendant leaves.
    pub nodes: BTreeMap<String, Vec<u32>>,
    /// Leaf indexes sorted by member key (UTF-8), for distribution tie-breaks.
    pub key_order: Vec<u32>,
}

impl DimData {
    pub fn len(&self) -> usize {
        self.members.len()
    }
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
    pub fn find(&self, key: &str) -> Option<u32> {
        self.index.get(key).copied()
    }
    pub fn all(&self) -> Vec<u32> {
        (0..self.members.len() as u32).collect()
    }
    pub fn key(&self, i: u32) -> &str {
        &self.members[i as usize].key
    }
}

pub fn lit_val(l: &Lit) -> Val {
    match l {
        Lit::Num(d) | Lit::Percent(d) => Val::Num(*d),
        Lit::Money(d, _) | Lit::Qty(d, _) => Val::Num(*d),
        Lit::Str(s) | Lit::Ident(s) | Lit::At(s) | Lit::DayCount(s) => Val::text(s),
        Lit::Bool(b) => Val::Bool(*b),
        Lit::Date(s) => Date::parse(s).map(Val::Date).unwrap_or(Val::text(s)),
        Lit::List(v) => Val::text(&v.iter().map(lit_text).collect::<Vec<_>>().join(",")),
    }
}

fn lit_text(l: &Lit) -> String {
    match lit_val(l) {
        Val::Text(s) => s.to_string(),
        v => v.to_string(),
    }
}

/// Convert raw attribute text (from a table or literal) to a typed value.
pub fn typed_val(te: Option<&TypeExpr>, raw: &Val) -> Result<Val> {
    let Some(te) = te else { return Ok(raw.clone()) };
    if raw.is_blank() {
        return Ok(Val::Blank);
    }
    let s = match raw {
        Val::Text(s) => s.to_string(),
        other => return Ok(other.clone()),
    };
    Ok(match te {
        TypeExpr::Number | TypeExpr::Money { .. } | TypeExpr::Quantity(_) => Val::Num(Dec::parse(&s)?),
        TypeExpr::Bool => Val::Bool(matches!(s.as_str(), "true" | "1" | "yes" | "TRUE")),
        TypeExpr::Date => Val::Date(Date::parse(&s)?),
        _ => Val::text(&s),
    })
}

#[derive(Clone, Debug)]
pub struct Data {
    pub dims: Vec<DimData>,
    pub by_name: BTreeMap<String, DimId>,
}

impl Data {
    pub fn dim(&self, name: &str) -> Option<&DimData> {
        self.by_name.get(name).map(|i| &self.dims[*i as usize])
    }
    pub fn dim_id(&self, name: &str) -> Option<DimId> {
        self.by_name.get(name).copied()
    }

    /// Build dimension data from the model: time from its calendar, literal members inline.
    /// Dimensions with `members from` start empty until `set_members` is called.
    pub fn from_model(cm: &CheckedModel) -> Result<Data> {
        let mut d = Data {
            dims: vec![],
            by_name: BTreeMap::new(),
        };
        for (i, (name, di)) in cm.dims.iter().enumerate() {
            let mut dd = DimData {
                id: i as DimId,
                name: name.clone(),
                is_time: di.is_time,
                ..Default::default()
            };
            if di.is_time {
                let cal: &Calendar = &cm.calendars[di.calendar.as_ref().expect("calendar")];
                for p in &cal.periods {
                    dd.members.push(Member {
                        key: p.key.clone(),
                        name: p.label.clone(),
                        attrs: BTreeMap::new(),
                    });
                }
            } else {
                for m in &di.decl.literal_members {
                    let mut attrs = BTreeMap::new();
                    for (k, l) in &m.attrs {
                        attrs.insert(k.clone(), typed_val(di.attrs.get(k), &lit_val(l))?);
                    }
                    dd.members.push(Member {
                        key: m.key.clone(),
                        name: m.name.clone().unwrap_or_else(|| m.key.clone()),
                        attrs,
                    });
                }
            }
            d.by_name.insert(name.clone(), i as DimId);
            d.dims.push(dd);
        }
        for i in 0..d.dims.len() {
            d.reindex(i as DimId, cm)?;
        }
        Ok(d)
    }

    /// Replace the members of a dimension (from a source binding or an import).
    pub fn set_members(&mut self, cm: &CheckedModel, dim: &str, members: Vec<Member>) -> Result<()> {
        let id = self.dim_id(dim).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dim}")))?;
        let di = &cm.dims[dim];
        let mut typed = Vec::with_capacity(members.len());
        for mut m in members {
            for (k, v) in m.attrs.iter_mut() {
                *v = typed_val(di.attrs.get(k), v)?;
            }
            typed.push(m);
        }
        self.dims[id as usize].members = typed;
        self.reindex(id, cm)
    }

    pub fn set_hierarchy_edges(&mut self, dim: &str, edges: &[(String, String)]) -> Result<()> {
        let id = self.dim_id(dim).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dim}")))?;
        let dd = &mut self.dims[id as usize];
        let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (p, c) in edges {
            children.entry(p.clone()).or_default().push(c.clone());
        }
        let mut nodes = BTreeMap::new();
        for p in children.keys() {
            let mut out = vec![];
            let mut stack = vec![p.clone()];
            let mut seen = std::collections::BTreeSet::new();
            while let Some(x) = stack.pop() {
                if !seen.insert(x.clone()) {
                    return Err(Error::new(Code::Cycle, format!("hierarchy of {dim} has a cycle through {x}")));
                }
                if let Some(i) = dd.index.get(&x) {
                    out.push(*i);
                }
                if let Some(cs) = children.get(&x) {
                    stack.extend(cs.iter().cloned());
                }
            }
            out.sort();
            nodes.insert(p.clone(), out);
        }
        dd.nodes = nodes;
        Ok(())
    }

    fn reindex(&mut self, id: DimId, cm: &CheckedModel) -> Result<()> {
        let dd = &mut self.dims[id as usize];
        dd.index.clear();
        for (i, m) in dd.members.iter().enumerate() {
            if dd.index.insert(m.key.clone(), i as u32).is_some() {
                return Err(Error::new(Code::Grain, format!("{} has member key {} twice", dd.name, m.key)));
            }
        }
        let mut ko: Vec<u32> = (0..dd.members.len() as u32).collect();
        ko.sort_by(|a, b| dd.members[*a as usize].key.as_bytes().cmp(dd.members[*b as usize].key.as_bytes()));
        dd.key_order = ko;
        dd.levels.clear();
        let di = &cm.dims[&dd.name];
        if dd.is_time {
            let cal = &cm.calendars[di.calendar.as_ref().expect("calendar")];
            for l in TIME_LEVELS {
                let f = |p: &ftern_types::Period| -> String {
                    let fy = format!("FY{:02}", p.fiscal_year.rem_euclid(100));
                    match *l {
                        "Year" | "fiscal_year" => fy,
                        "Half" | "fiscal_half" => format!("{fy}.H{}", p.fiscal_half),
                        _ => format!("{fy}.Q{}", p.fiscal_quarter),
                    }
                };
                let labels: Vec<String> = cal.periods.iter().map(f).collect();
                dd.levels.insert(l.to_string(), build_level(&labels));
            }
        } else {
            for (l, attr) in &di.levels {
                let mut labels = Vec::with_capacity(dd.members.len());
                for m in &dd.members {
                    match m.attrs.get(attr) {
                        Some(v) if !v.is_blank() => labels.push(match v {
                            Val::Text(s) => s.to_string(),
                            o => o.to_string(),
                        }),
                        _ => {
                            return Err(Error::new(
                                Code::Domain,
                                format!("{} member {} has no value for level {l} ({attr})", dd.name, m.key),
                            ));
                        }
                    }
                }
                dd.levels.insert(l.clone(), build_level(&labels));
            }
        }
        Ok(())
    }
}

fn build_level(labels: &[String]) -> Level {
    let mut values: Vec<String> = labels.to_vec();
    values.sort();
    values.dedup();
    let pos: HashMap<&str, u32> = values.iter().enumerate().map(|(i, v)| (v.as_str(), i as u32)).collect();
    let of_leaf: Vec<u32> = labels.iter().map(|l| pos[l.as_str()]).collect();
    let mut leaves = vec![vec![]; values.len()];
    for (i, v) in of_leaf.iter().enumerate() {
        leaves[*v as usize].push(i as u32);
    }
    Level { values, of_leaf, leaves }
}

pub fn arc_set(v: Vec<u32>) -> Arc<Vec<u32>> {
    Arc::new(v)
}

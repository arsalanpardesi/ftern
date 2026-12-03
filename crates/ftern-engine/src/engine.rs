//! The engine: model data, versions, inputs, writeback, recalculation and checks
//! (spec 04 §5, 06 §5–§8).

use crate::data::{Data, Member, lit_val};
use crate::eval::{Bind, Cache, Coord, Ctx, Eval, cartesian};
use crate::fx::RateStore;
use crate::value::{DimId, Val};
use ftern_lang::ast::{Class, Lit};
use ftern_lang::check::{CheckedModel, NodeKind};
use ftern_types::{Code, Date, DayCount, Dec, Error, Period, Result, Rounding, distribute};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Settings {
    pub rounding: Rounding,
    pub day_count: DayCount,
    pub materiality_abs: Dec,
    pub materiality_pct: Dec,
    /// `either`, `both`, `abs_only`
    pub materiality_combine: String,
    pub pack_currency: String,
    pub max_dense_cells: u64,
    pub max_error_cells: usize,
    pub values: BTreeMap<String, Val>,
}

impl Settings {
    /// Pack defaults (spec 13 §4); model `set` declarations override them.
    pub fn for_pack(pack: &str, overrides: &BTreeMap<String, Lit>) -> Result<Settings> {
        if !matches!(pack, "fpa_v1" | "saas_v1") {
            return Err(Error::new(Code::Policy, format!("unknown pack {pack}")));
        }
        let mut values: BTreeMap<String, Val> = BTreeMap::new();
        let d = |s: &str| Val::Num(Dec::parse(s).expect("const"));
        values.insert("rounding_mode".into(), Val::text("half_away"));
        values.insert("materiality_abs".into(), d("1000"));
        values.insert("materiality_pct".into(), d("0.01"));
        values.insert("materiality_combine".into(), Val::text("either"));
        values.insert("pack_currency".into(), Val::text("USD"));
        values.insert("stitch_actuals_win".into(), Val::Bool(true));
        values.insert("allow_restatement".into(), Val::Bool(false));
        values.insert("ic_plug".into(), Val::Bool(false));
        values.insert("ic_fx_to_cta".into(), Val::Bool(true));
        values.insert("control_voting_min".into(), d("0.50"));
        values.insert("influence_voting_min".into(), d("0.20"));
        values.insert("fx_triangulate".into(), Val::Bool(false));
        values.insert("fx_pivot".into(), Val::Blank);
        values.insert("fx_fill_forward".into(), d("0"));
        values.insert("translation_method".into(), Val::text("current_rate"));
        values.insert("day_count".into(), Val::text("ACT/365"));
        values.insert("max_dense_cells".into(), d("50000000"));
        values.insert("require_source".into(), Val::Bool(false));
        values.insert("typed_is_verified".into(), Val::Bool(false));
        if pack == "saas_v1" {
            values.insert("arr_fx_mode".into(), Val::text("constant"));
            values.insert("arr_include_usage".into(), Val::Bool(false));
            values.insert("arr_reactivation_lookback_periods".into(), d("12"));
        }
        for (k, v) in overrides {
            if !values.contains_key(k) {
                return Err(Error::new(Code::Policy, format!("unknown pack setting `{k}`")));
            }
            values.insert(k.clone(), lit_val(v));
        }
        let text = |k: &str| match &values[k] {
            Val::Text(s) => s.to_string(),
            o => o.to_string(),
        };
        let num = |k: &str| values[k].num().copied().unwrap_or(Dec::ZERO);
        Ok(Settings {
            rounding: Rounding::parse(&text("rounding_mode")).ok_or_else(|| Error::new(Code::Policy, "bad rounding_mode"))?,
            day_count: DayCount::parse(&text("day_count")).ok_or_else(|| Error::new(Code::Policy, "bad day_count"))?,
            materiality_abs: num("materiality_abs"),
            materiality_pct: num("materiality_pct"),
            materiality_combine: text("materiality_combine"),
            pack_currency: text("pack_currency"),
            max_dense_cells: num("max_dense_cells").to_i64().unwrap_or(50_000_000) as u64,
            max_error_cells: 20,
            values,
        })
    }

    pub fn flag(&self, k: &str) -> bool {
        matches!(self.values.get(k), Some(Val::Bool(true)))
    }

    /// Is a difference immaterial against a reference amount (spec 13 §3)?
    pub fn immaterial(&self, diff: &Dec, reference: &Dec) -> Result<bool> {
        let a = diff.abs() <= self.materiality_abs;
        let p = diff.abs() <= reference.abs().mul(&self.materiality_pct)?;
        Ok(match self.materiality_combine.as_str() {
            "both" => a && p,
            "abs_only" => a,
            _ => a || p,
        })
    }
}

#[derive(Clone, Debug)]
pub struct VersionInfo {
    pub name: String,
    pub kind: String,
    pub parent: Option<String>,
    pub opening: Option<String>,
    pub horizon: (usize, usize),
    pub actuals_through: Option<usize>,
    pub locked: bool,
    pub actual_source: Option<String>,
    pub role: Option<String>,
    pub rates: Option<String>,
}

/// A node's domain: stored keys (sparse) or member lists (dense).
enum Domain {
    Sparse(Vec<Coord>),
    Dense(Vec<Vec<u32>>),
}

/// One cell: member keys per dimension, and the value.
pub type CellRow = (Vec<(String, String)>, Val);

#[derive(Clone, Debug)]
pub struct RelRow {
    pub keys: BTreeMap<DimId, u32>,
    pub attrs: BTreeMap<String, Val>,
}

pub struct Engine {
    pub model: Arc<CheckedModel>,
    pub data: Data,
    pub time_id: DimId,
    pub versions: BTreeMap<String, VersionInfo>,
    pub inputs: BTreeMap<(String, String), BTreeMap<Coord, Val>>,
    pub holds: BTreeSet<(String, String, Coord)>,
    pub relations: BTreeMap<String, Vec<RelRow>>,
    pub rates: RateStore,
    pub settings: Settings,
    pub(crate) cache: RefCell<Cache>,
    /// The SQL pushdown backend, when attached (sql_pushdown_spec §9).
    pub pushdown: Option<crate::pushdown::Pushdown>,
    /// Dependency edges classified for dirty slices (06 §6), by (consumer, producer).
    pub(crate) edges: RefCell<std::collections::HashMap<(String, String), crate::slice::Edge>>,
    /// Native nodes evaluated over their whole domain since their last change: `None`, or
    /// the dirty slice a write has removed since (06 §6).
    pub(crate) complete: RefCell<std::collections::HashMap<(String, String), Option<crate::slice::Slice>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteMode {
    Set,
    Spread,
    Adjust,
    Clear,
    Breakback,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpreadBy {
    Even,
    Days,
    Current,
    Version(String),
    Weights(String),
}

#[derive(Clone, Debug)]
pub struct WriteReq {
    pub version: String,
    /// The input (or, for breakback, the measure) written.
    pub target: String,
    /// Dimension → member literal: a leaf key, `@FY26`/`FY26`, `Level=value`, or a hierarchy node.
    pub cell: BTreeMap<String, String>,
    pub value: Option<Dec>,
    pub mode: WriteMode,
    pub by: SpreadBy,
    /// Breakback: the input to solve for.
    pub via: Option<String>,
    pub dry_run: bool,
    /// Measures to report before/after totals for (dry runs).
    pub preview: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct CellChange {
    pub input: String,
    pub version: String,
    pub coord: Coord,
    pub keys: Vec<(String, String)>,
    pub old: Val,
    pub new: Val,
}

#[derive(Clone, Debug, Default)]
pub struct WriteOutcome {
    pub changes: Vec<CellChange>,
    pub preview: Vec<(String, Val, Val)>,
    pub achieved: Option<Val>,
    pub committed: bool,
}

#[derive(Clone, Debug)]
pub struct CheckResult {
    pub name: String,
    pub version: String,
    pub warn: bool,
    pub failed: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RecalcReport {
    pub cells: usize,
    pub checks: Vec<CheckResult>,
}

impl Engine {
    /// Clone this engine into an isolated scratch copy (no SQL pushdown, empty cache) for
    /// read-only what-if sweeps such as `sensitivity_v1`.
    pub fn clone_scratch(&self) -> Engine {
        Engine {
            model: self.model.clone(),
            data: self.data.clone(),
            time_id: self.time_id,
            versions: self.versions.clone(),
            inputs: self.inputs.clone(),
            holds: self.holds.clone(),
            relations: self.relations.clone(),
            rates: self.rates.clone(),
            settings: self.settings.clone(),
            cache: RefCell::new(Cache::default()),
            pushdown: None,
            edges: RefCell::new(std::collections::HashMap::new()),
            complete: RefCell::new(std::collections::HashMap::new()),
        }
    }

    /// Clear all cached cell values (used by scratch evaluations after input overrides).
    pub fn invalidate_all(&self) {
        self.cache.borrow_mut().clear();
        self.complete.borrow_mut().clear();
    }

    pub fn new(model: CheckedModel) -> Result<Engine> {
        let settings = Settings::for_pack(&model.pack, &model.settings)?;
        let data = Data::from_model(&model)?;
        let time_id = data.dim_id(&model.time_dim).expect("time dim");
        let cal = model.calendar().clone();
        let mut versions = BTreeMap::new();
        let first_actual = model.version_order.iter().find(|v| model.versions[*v].kind == "actual").cloned();
        for name in &model.version_order {
            let d = &model.versions[name];
            let horizon = match &d.horizon {
                Some((a, b)) => {
                    let (s, e1) = cal.resolve(a).expect("checked");
                    let e = b.as_ref().map(|b| cal.resolve(b).expect("checked").1).unwrap_or(e1);
                    (s, e)
                }
                None => (0, cal.periods.len()),
            };
            let at = d.actuals_through.as_ref().map(|t| cal.resolve(t).expect("checked").1 - 1);
            let actual_source = match &d.opening {
                Some(o) if model.versions[o].kind == "actual" => Some(o.clone()),
                _ => first_actual.clone(),
            };
            versions.insert(
                name.clone(),
                VersionInfo {
                    name: name.clone(),
                    kind: d.kind.clone(),
                    parent: d.parent.clone(),
                    opening: d.opening.clone(),
                    horizon,
                    actuals_through: at,
                    locked: d.locked,
                    actual_source,
                    role: d.role.clone(),
                    rates: d.rates.clone(),
                },
            );
        }
        // A scenario is its parent plus input overrides (spec 04 §5): without its own horizon,
        // actuals_through or opening source it takes its parent's, as a version created at run
        // time does. Parents may be declared after their scenarios, so resolve to a fixed point.
        loop {
            let mut changed = false;
            for name in &model.version_order {
                let d = &model.versions[name];
                let Some(p) = d.parent.as_ref().and_then(|p| versions.get(p)).cloned() else {
                    continue;
                };
                let v = versions.get_mut(name).expect("version");
                if d.horizon.is_none() && v.horizon != p.horizon {
                    v.horizon = p.horizon;
                    changed = true;
                }
                if d.actuals_through.is_none() && v.actuals_through != p.actuals_through {
                    v.actuals_through = p.actuals_through;
                    changed = true;
                }
                if d.opening.is_none() && v.opening != p.opening {
                    v.opening = p.opening.clone();
                    v.actual_source = p.actual_source.clone();
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut relations = BTreeMap::new();
        let model = Arc::new(model);
        let mut e = Engine {
            model: model.clone(),
            data,
            time_id,
            versions,
            inputs: BTreeMap::new(),
            holds: BTreeSet::new(),
            relations: BTreeMap::new(),
            rates: RateStore::default(),
            settings,
            cache: RefCell::new(Cache::new()),
            pushdown: None,
            edges: RefCell::default(),
            complete: RefCell::default(),
        };
        for (n, r) in &model.relations {
            let mut rows = vec![];
            for row in &r.rows {
                rows.push(e.rel_row(n, row.iter().map(|(k, l)| (k.clone(), lit_val(l))).collect())?);
            }
            relations.insert(n.clone(), rows);
        }
        e.relations = relations;
        if let Some(Val::Text(p)) = e.settings.values.get("fx_pivot") {
            e.rates.pivot = Some(p.to_string());
        }
        Ok(e)
    }

    fn rel_row(&self, rel: &str, fields: BTreeMap<String, Val>) -> Result<RelRow> {
        let r = &self.model.relations[rel];
        let mut keys = BTreeMap::new();
        let mut attrs = BTreeMap::new();
        for (k, v) in fields {
            if r.dims.contains(&k) {
                let d = self.data.dim_id(&k).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {k}")))?;
                let key = self.display_val(&v);
                let i = self.data.dims[d as usize]
                    .find(&key)
                    .ok_or_else(|| Error::new(Code::Domain, format!("relation {rel}: {k} has no member {key}")))?;
                keys.insert(d, i);
            } else {
                let te = r.attributes.iter().find(|(n, _)| *n == k).map(|(_, t)| t);
                attrs.insert(k, crate::data::typed_val(te, &v)?);
            }
        }
        Ok(RelRow { keys, attrs })
    }

    pub fn set_relation_rows(&mut self, rel: &str, rows: Vec<BTreeMap<String, Val>>) -> Result<()> {
        if !self.model.relations.contains_key(rel) {
            return Err(Error::new(Code::Name, format!("unknown relation {rel}")));
        }
        let mut out = vec![];
        for r in rows {
            out.push(self.rel_row(rel, r)?);
        }
        let unique = &self.model.relations[rel].unique_on;
        if !unique.is_empty() {
            let mut seen = BTreeSet::new();
            for r in &out {
                let k: Vec<String> = unique
                    .iter()
                    .map(|u| match self.data.dim_id(u) {
                        Some(d) => r.keys.get(&d).map(|x| x.to_string()).unwrap_or_default(),
                        None => r.attrs.get(u).map(|v| self.display_val(v)).unwrap_or_default(),
                    })
                    .collect();
                if !seen.insert(k.clone()) {
                    return Err(Error::new(
                        Code::Grain,
                        format!("relation {rel} is not unique on ({}): {}", unique.join(", "), k.join(", ")),
                    ));
                }
            }
        }
        self.relations.insert(rel.to_string(), out);
        self.invalidate();
        Ok(())
    }

    pub fn set_members(&mut self, dim: &str, members: Vec<Member>) -> Result<()> {
        let m = self.model.clone();
        self.data.set_members(&m, dim, members)?;
        self.invalidate();
        Ok(())
    }

    pub fn invalidate(&self) {
        self.cache.borrow_mut().clear();
        self.complete.borrow_mut().clear();
        if let Some(p) = &self.pushdown {
            p.reset();
        }
    }

    /// Every node whose value can change when `node` changes: the node itself, its transitive
    /// dependents along the model's dependency edges, and every member of a solve block it
    /// reaches (spec 06 §6, node granularity). Sorted, so the walk is deterministic.
    pub fn downstream_of(&self, node: &str) -> BTreeSet<String> {
        let m = &self.model;
        let mut users: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (n, ni) in &m.nodes {
            for d in &ni.deps {
                users.entry(d.node.as_str()).or_default().push(n.as_str());
            }
        }
        let mut out: BTreeSet<String> = BTreeSet::new();
        let mut stack = vec![node.to_string()];
        while let Some(n) = stack.pop() {
            if !out.insert(n.clone()) {
                continue;
            }
            if let Some(block) = m.solve_of.get(&n) {
                for (sib, b) in &m.solve_of {
                    if b == block && !out.contains(sib) {
                        stack.push(sib.clone());
                    }
                }
            }
            for u in users.get(n.as_str()).into_iter().flatten() {
                if !out.contains(*u) {
                    stack.push((*u).to_string());
                }
            }
        }
        out
    }

    /// Drop the cached values that depend on `input`, in every version (a scenario reads its
    /// parent's inputs, and a measure may read another version), and keep the rest. This is
    /// the dirty slice of spec 06 §6 at node granularity: nodes that cannot see the write keep
    /// their cache.
    pub fn invalidate_from(&self, input: &str) {
        let dirty = self.downstream_of(input);
        self.cache.borrow_mut().retain(|(n, _), _| !dirty.contains(n));
        self.complete.borrow_mut().retain(|(n, _), _| !dirty.contains(n));
        if let Some(p) = &self.pushdown {
            p.drop_nodes(&dirty, Some(input));
        }
    }

    /// Number of (node, version) caches currently held. Used by tests and benchmarks.
    pub fn cached_nodes(&self) -> usize {
        self.cache.borrow().len()
    }

    pub fn periods(&self) -> usize {
        self.data.dims[self.time_id as usize].len()
    }
    pub fn period(&self, t: u32) -> &Period {
        &self.model.calendar().periods[t as usize]
    }

    /// The node's shape as (dimension, level) pairs in coordinate order.
    pub fn shape_dims(&self, name: &str) -> Vec<(DimId, Option<String>)> {
        self.model.nodes[name]
            .ty
            .shape
            .iter()
            .filter_map(|(d, l)| self.data.dim_id(d).map(|id| (id, l.clone())))
            .collect()
    }

    pub fn member_valid(&self, d: DimId, i: u32, on: Date) -> bool {
        let dd = &self.data.dims[d as usize];
        let di = &self.model.dims[&dd.name];
        let m = &dd.members[i as usize];
        if let Some(f) = &di.decl.valid_from
            && let Some(Val::Date(from)) = m.attrs.get(f)
            && on < *from
        {
            return false;
        }
        if let Some(t) = &di.decl.valid_to
            && let Some(Val::Date(to)) = m.attrs.get(t)
            && on >= *to
        {
            return false;
        }
        true
    }

    pub fn member_attr(&self, d: DimId, i: u32, name: &str) -> Result<Val> {
        let dd = &self.data.dims[d as usize];
        if dd.is_time {
            let p = self.period(i);
            return Ok(match name {
                "start" => Val::Date(p.start),
                "end" => Val::Date(p.end),
                "days" => Val::Num(Dec::from_i64(p.days() as i64)),
                "index" => Val::Num(Dec::from_i64(p.idx as i64)),
                "fiscal_year" => Val::Num(Dec::from_i64(p.fiscal_year as i64)),
                "fiscal_quarter" => Val::Num(Dec::from_i64(p.fiscal_quarter as i64)),
                "fiscal_half" => Val::Num(Dec::from_i64(p.fiscal_half as i64)),
                "fiscal_period" => Val::Num(Dec::from_i64(p.fiscal_period as i64)),
                "label" => Val::text(&p.label),
                "key" => Val::text(&p.key),
                l if dd.levels.contains_key(l) => {
                    let lv = &dd.levels[l];
                    Val::text(&lv.values[lv.of_leaf[i as usize] as usize])
                }
                _ => return Err(Error::new(Code::Name, format!("time has no attribute {name}"))),
            });
        }
        let di = &self.model.dims[&dd.name];
        if let Some(lv) = dd.levels.get(name) {
            return Ok(Val::text(&lv.values[lv.of_leaf[i as usize] as usize]));
        }
        let v = dd.members[i as usize].attrs.get(name).cloned().unwrap_or(Val::Blank);
        if let Some(ftern_lang::ast::TypeExpr::Member(target)) = di.attrs.get(name) {
            if v.is_blank() {
                return Ok(Val::Blank);
            }
            let td = self
                .data
                .dim_id(target)
                .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {target}")))?;
            let key = self.display_val(&v);
            let j = self.data.dims[td as usize].find(&key).ok_or_else(|| {
                Error::new(
                    Code::Lookup,
                    format!("{}.{name} = {key} is not a member of {target}", dd.members[i as usize].key),
                )
            })?;
            return Ok(Val::Mem(td, j));
        }
        if !di.attrs.contains_key(name) {
            return Err(Error::new(Code::Name, format!("{} has no attribute {name}", dd.name)));
        }
        Ok(v)
    }

    /// A node's value at a cell as canonical text with its currency and unit, the way a
    /// query shows it ("24000 USD", "400 seat"). A currency that depends on a member
    /// attribute (`money<Entity.currency>`) is read from the cell's member. Members show
    /// their keys. Blank is `None`.
    pub fn node_value_text(&self, node: &str, cell: &[(String, String)], v: &Val) -> Option<String> {
        use ftern_lang::types::{Ccy, VT};
        let Some(ni) = self.model.nodes.get(node) else {
            return Some(self.display_val(v));
        };
        if matches!(v, Val::Mem(..) | Val::MemSet(..)) {
            return Some(self.display_val(v));
        }
        let here = match &ni.ty.vt {
            VT::Num {
                ccy: Some(Ccy::Dep(dn, attr)), ..
            } => cell.iter().find(|(d, _)| d == dn).and_then(|(_, key)| {
                let d = self.data.dim_id(dn)?;
                let i = self.data.dim(dn)?.find(key)?;
                self.member_attr(d, i, attr).ok().map(|a| self.display_val(&a))
            }),
            _ => None,
        };
        crate::value::value_text(v, &ni.ty.vt, here.as_deref())
    }

    pub fn display_val(&self, v: &Val) -> String {
        match v {
            Val::Mem(d, i) => self.data.dims[*d as usize].key(*i).to_string(),
            Val::MemSet(d, s) => s.iter().map(|i| self.data.dims[*d as usize].key(*i).to_string()).collect::<Vec<_>>().join("|"),
            Val::Text(s) => s.to_string(),
            o => o.to_string(),
        }
    }

    pub fn relation_has(&self, rel: &str, ctx: &Ctx) -> bool {
        self.relations.get(rel).is_some_and(|rows| {
            rows.iter().any(|r| {
                r.keys
                    .iter()
                    .all(|(d, i)| matches!(ctx.get(*d), Some(Bind::Leaf(j)) if j == i) || ctx.get(*d).is_none())
            })
        })
    }

    pub fn relation_rows(&self, rel: &str, ctx: &Ctx, at: &Val) -> Result<Vec<BTreeMap<String, Val>>> {
        let rows = self
            .relations
            .get(rel)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown relation {rel}")))?;
        let mut out = vec![];
        for r in rows {
            let ok = r.keys.iter().all(|(d, i)| match ctx.get(*d) {
                Some(Bind::Leaf(j)) => j == i,
                _ => true,
            });
            if !ok {
                continue;
            }
            if let Val::Date(at) = at {
                let s = r.attrs.get("start").or_else(|| r.attrs.get("valid_from"));
                let e = r.attrs.get("end").or_else(|| r.attrs.get("valid_to"));
                if let Some(Val::Date(s)) = s
                    && at < s
                {
                    continue;
                }
                if let Some(Val::Date(e)) = e
                    && at >= e
                {
                    continue;
                }
            }
            out.push(r.attrs.clone());
        }
        Ok(out)
    }

    pub fn unit_factor(&self, unit: &str) -> Result<Dec> {
        match self.model.units.get(unit) {
            Some(Some((n, _))) => Ok(*n),
            _ => Err(Error::new(Code::Unit, format!("unit {unit} has no declared conversion"))),
        }
    }

    // ---------- inputs ----------

    pub(crate) fn input_value(&self, ev: &mut Eval, name: &str, v: &str, coord: &Coord) -> Result<Val> {
        let NodeKind::Input(decl) = &self.model.nodes[name].kind else {
            unreachable!()
        };
        let dims = self.shape_dims(name);
        if decl.shared {
            if let Some(x) = self.inputs.get(&(name.to_string(), "*".to_string())).and_then(|m| m.get(coord)) {
                return Ok(x.clone());
            }
        } else {
            let vi = &self.versions[v];
            if vi.kind == "forecast"
                && let (Some(a), Some(src)) = (vi.actuals_through, &vi.actual_source)
                && let Some(tp) = dims.iter().position(|(d, l)| *d == self.time_id && l.is_none())
                && coord[tp] as usize <= a
            {
                return self.input_value(ev, name, src, coord);
            }
            let mut cur = Some(v.to_string());
            while let Some(cv) = cur {
                if let Some(x) = self.inputs.get(&(name.to_string(), cv.clone())).and_then(|m| m.get(coord)) {
                    return Ok(x.clone());
                }
                cur = self.versions[&cv].parent.clone();
            }
        }
        if let Some(d) = &decl.default {
            let ctx = ev.coord_ctx(&dims, coord);
            return ev.eval(d, &ctx, v);
        }
        if decl.required {
            let cell = self.coord_text(&dims, coord);
            ev.missing.push(format!("{name}[{cell}] in {v}"));
            return Err(
                Error::new(Code::Missing, format!("required input {name} has no value at [{cell}] in version {v}"))
                    .measure(name)
                    .cell(cell),
            );
        }
        Ok(Val::Blank)
    }

    pub fn coord_text(&self, dims: &[(DimId, Option<String>)], coord: &Coord) -> String {
        dims.iter()
            .zip(coord)
            .map(|((d, l), i)| {
                let dd = &self.data.dims[*d as usize];
                let k = match l {
                    None => dd.key(*i).to_string(),
                    Some(l) => dd.levels[l].values[*i as usize].clone(),
                };
                format!("{}={k}", dd.name)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn coord_keys(&self, name: &str, coord: &Coord) -> Vec<(String, String)> {
        self.shape_dims(name)
            .iter()
            .zip(coord)
            .map(|((d, l), i)| {
                let dd = &self.data.dims[*d as usize];
                (
                    dd.name.clone(),
                    match l {
                        None => dd.key(*i).to_string(),
                        Some(l) => dd.levels[l].values[*i as usize].clone(),
                    },
                )
            })
            .collect()
    }

    /// Resolve a member literal for a dimension to a set of leaves.
    pub fn resolve_members(&self, d: DimId, lit: &str) -> Result<Vec<u32>> {
        let dd = &self.data.dims[d as usize];
        let lit = lit.trim().trim_start_matches('@');
        if dd.is_time {
            let cal = self.model.calendar();
            if let Some((x, y)) = lit.split_once("..") {
                let a = cal
                    .resolve(x.trim().trim_start_matches('@'))
                    .ok_or_else(|| Error::new(Code::Domain, format!("{x} is not a period")))?
                    .0;
                let b = cal
                    .resolve(y.trim().trim_start_matches('@'))
                    .ok_or_else(|| Error::new(Code::Domain, format!("{y} is not a period")))?
                    .1;
                return Ok((a as u32..b as u32).collect());
            }
            let (a, b) = cal.resolve(lit).ok_or_else(|| Error::new(Code::Domain, format!("{lit} is not a period")))?;
            return Ok((a as u32..b as u32).collect());
        }
        if let Some(i) = dd.find(lit) {
            return Ok(vec![i]);
        }
        if let Some(n) = dd.nodes.get(lit) {
            return Ok(n.clone());
        }
        if let Some((l, val)) = lit.split_once(['=', ':'])
            && let Some(lv) = dd.levels.get(l.trim())
            && let Some(p) = lv.values.iter().position(|x| x == val.trim())
        {
            return Ok(lv.leaves[p].clone());
        }
        Err(Error::new(Code::Domain, format!("{} has no member {lit:?}", dd.name)))
    }

    /// Bulk-load input cells (imports, ledger actuals). Keys are member keys per dimension.
    pub fn load_input_cells(&mut self, input: &str, version: &str, rows: &[(BTreeMap<String, String>, Val)]) -> Result<usize> {
        let ni = self
            .model
            .nodes
            .get(input)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown input {input}")))?;
        let NodeKind::Input(decl) = &ni.kind else {
            return Err(Error::new(Code::Type, format!("{input} is not an input")));
        };
        let vkey = if decl.shared { "*".to_string() } else { version.to_string() };
        if !decl.shared && !self.versions.contains_key(version) {
            return Err(Error::new(Code::Name, format!("unknown version {version}")));
        }
        let dims = self.shape_dims(input);
        let mut map: BTreeMap<Coord, Val> = self.inputs.get(&(input.to_string(), vkey.clone())).cloned().unwrap_or_default();
        let mut bad = vec![];
        let mut seen = BTreeSet::new();
        for (keys, val) in rows {
            let mut coord = vec![];
            for (d, l) in &dims {
                let dn = &self.data.dims[*d as usize].name;
                let Some(k) = keys.get(dn) else {
                    return Err(Error::new(Code::Domain, format!("{input}: a row has no {dn} key")));
                };
                let i = match l {
                    None => {
                        let idx = if self.data.dims[*d as usize].is_time {
                            self.model.calendar().by_key(k).map(|x| x as u32)
                        } else {
                            self.data.dims[*d as usize].find(k)
                        };
                        match idx {
                            Some(i) => i,
                            None => {
                                bad.push(format!("{dn}={k}"));
                                continue;
                            }
                        }
                    }
                    Some(l) => match self.data.dims[*d as usize].levels[l].values.iter().position(|x| x == k) {
                        Some(p) => p as u32,
                        None => {
                            bad.push(format!("{dn}.{l}={k}"));
                            continue;
                        }
                    },
                };
                coord.push(i);
            }
            if coord.len() != dims.len() {
                continue;
            }
            if !seen.insert(coord.clone()) {
                return Err(Error::new(Code::Grain, format!("{input}: two rows for [{}]", self.coord_text(&dims, &coord))));
            }
            map.insert(coord, val.clone());
        }
        if !bad.is_empty() {
            return Err(Error::new(Code::Domain, format!("{input}: {} row(s) name unknown members; nothing was loaded", bad.len())).cells(bad));
        }
        let n = seen.len();
        self.inputs.insert((input.to_string(), vkey), map);
        self.invalidate_from(input);
        Ok(n)
    }

    pub fn create_version(&mut self, name: &str, kind: &str, parent: Option<&str>, horizon: Option<(usize, usize)>) -> Result<()> {
        if self.versions.contains_key(name) {
            return Err(Error::new(Code::Name, format!("version {name} exists")));
        }
        let p = parent
            .map(|p| {
                self.versions
                    .get(p)
                    .cloned()
                    .ok_or_else(|| Error::new(Code::Name, format!("unknown version {p}")))
            })
            .transpose()?;
        let vi = VersionInfo {
            name: name.into(),
            kind: kind.into(),
            parent: parent.map(String::from),
            opening: p.as_ref().and_then(|x| x.opening.clone()),
            horizon: horizon.or(p.as_ref().map(|x| x.horizon)).unwrap_or((0, self.periods())),
            actuals_through: p.as_ref().and_then(|x| x.actuals_through),
            locked: false,
            actual_source: p.as_ref().and_then(|x| x.actual_source.clone()),
            role: None,
            rates: p.as_ref().and_then(|x| x.rates.clone()),
        };
        self.versions.insert(name.into(), vi);
        Ok(())
    }

    /// Lock a version: it becomes immutable. Returns the input watermark (cell count).
    pub fn lock_version(&mut self, name: &str) -> Result<usize> {
        let v = self
            .versions
            .get_mut(name)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown version {name}")))?;
        if v.locked {
            return Err(Error::new(Code::VersionLock, format!("{name} is already locked")));
        }
        v.locked = true;
        Ok(self.inputs.iter().filter(|((_, ver), _)| ver == name).map(|(_, m)| m.len()).sum())
    }

    // ---------- writeback (spec 06 §8) ----------

    fn target_coords(&self, name: &str, version: &str, cell: &BTreeMap<String, String>) -> Result<Vec<Coord>> {
        let dims = self.shape_dims(name);
        for k in cell.keys() {
            if !dims.iter().any(|(d, _)| self.data.dims[*d as usize].name == *k) {
                return Err(Error::new(Code::Shape, format!("{name} has no dimension {k}")));
            }
        }
        let vi = &self.versions[version];
        let mut lists = vec![];
        for (d, l) in &dims {
            let dd = &self.data.dims[*d as usize];
            let leaves = match cell.get(&dd.name) {
                Some(lit) => self.resolve_members(*d, lit)?,
                None if *d == self.time_id => (vi.horizon.0 as u32..vi.horizon.1 as u32).collect(),
                None => dd.all(),
            };
            if *d == self.time_id && leaves.iter().any(|t| (*t as usize) < vi.horizon.0 || (*t as usize) >= vi.horizon.1) {
                return Err(Error::new(Code::Domain, format!("the cell is outside the horizon of {version}")));
            }
            let list = match l {
                None => {
                    let mut ls = leaves;
                    if !dd.is_time {
                        let pos: BTreeMap<u32, usize> = dd.key_order.iter().enumerate().map(|(p, x)| (*x, p)).collect();
                        ls.sort_by_key(|x| pos[x]);
                    }
                    ls
                }
                Some(l) => {
                    let mut s: Vec<u32> = leaves.iter().map(|x| dd.levels[l].of_leaf[*x as usize]).collect();
                    s.sort();
                    s.dedup();
                    s
                }
            };
            lists.push(list);
        }
        Ok(cartesian(&lists))
    }

    fn current(&self, input: &str, version: &str, coord: &Coord) -> Result<Val> {
        let mut ev = Eval::new(self, self.cache.take());
        let r = ev.cell(input, version, coord);
        *self.cache.borrow_mut() = ev.cache;
        match r {
            Ok(v) => Ok(v),
            Err(e) if e.code == Code::Missing => Ok(Val::Blank),
            Err(e) => Err(e),
        }
    }

    pub fn write(&mut self, req: &WriteReq) -> Result<WriteOutcome> {
        let vi = self
            .versions
            .get(&req.version)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown version {}", req.version)))?
            .clone();
        if vi.locked {
            return Err(Error::new(Code::VersionLock, format!("version {} is locked", req.version)));
        }
        if req.mode == WriteMode::Breakback {
            return self.breakback(req);
        }
        let ni = self
            .model
            .nodes
            .get(&req.target)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown input {}", req.target)))?;
        let NodeKind::Input(decl) = &ni.kind else {
            return Err(Error::new(
                Code::Type,
                format!("{} is a measure; write its inputs, or use mode breakback", req.target),
            ));
        };
        if vi.kind == "actual" && decl.source.as_ref().is_some_and(|(k, _)| k.starts_with("ledger")) {
            return Err(Error::new(
                Code::Actuals,
                format!("{} in {} comes from the ledger; post a journal instead", req.target, req.version),
            ));
        }
        let coords = self.target_coords(&req.target, &req.version, &req.cell)?;
        let held: BTreeSet<Coord> = self
            .holds
            .iter()
            .filter(|(i, v, _)| *i == req.target && *v == req.version)
            .map(|(_, _, c)| c.clone())
            .collect();
        let mut olds = vec![];
        for c in &coords {
            olds.push(self.current(&req.target, &req.version, c)?);
        }
        let news: Vec<Val> = match req.mode {
            WriteMode::Clear => coords.iter().map(|_| Val::Blank).collect(),
            WriteMode::Set => {
                if coords.len() != 1 {
                    return Err(Error::new(
                        Code::Shape,
                        format!("set writes one leaf cell; this cell covers {} leaves (use mode spread)", coords.len()),
                    ));
                }
                if held.contains(&coords[0]) {
                    return Err(Error::new(Code::Hold, "the cell is held"));
                }
                vec![Val::Num(req.value.ok_or_else(|| Error::new(Code::Type, "set needs a value"))?)]
            }
            WriteMode::Spread | WriteMode::Adjust => {
                let value = req.value.ok_or_else(|| Error::new(Code::Type, "spread needs a value"))?;
                let cur_total = olds.iter().try_fold(Dec::ZERO, |a, v| a.add(v.num().unwrap_or(&Dec::ZERO)))?;
                let target = if req.mode == WriteMode::Adjust { cur_total.add(&value)? } else { value };
                let held_sum = coords
                    .iter()
                    .zip(&olds)
                    .filter(|(c, _)| held.contains(*c))
                    .try_fold(Dec::ZERO, |a, (_, v)| a.add(v.num().unwrap_or(&Dec::ZERO)))?;
                let free: Vec<usize> = (0..coords.len()).filter(|i| !held.contains(&coords[*i])).collect();
                if free.is_empty() {
                    return Err(Error::new(Code::Hold, "every cell in the target is held"));
                }
                let remaining = target.sub(&held_sum)?;
                let by = if req.mode == WriteMode::Adjust && req.by == SpreadBy::Even {
                    SpreadBy::Current
                } else {
                    req.by.clone()
                };
                let mut weights = vec![];
                for &i in &free {
                    let c = &coords[i];
                    let w = match &by {
                        SpreadBy::Even => Dec::ONE,
                        SpreadBy::Days => {
                            let tp = self
                                .shape_dims(&req.target)
                                .iter()
                                .position(|(d, _)| *d == self.time_id)
                                .ok_or_else(|| Error::new(Code::Shape, "spread by days needs time"))?;
                            Dec::from_i64(self.period(c[tp]).days() as i64)
                        }
                        SpreadBy::Current => olds[i].num().copied().unwrap_or(Dec::ZERO),
                        SpreadBy::Version(v) => self.current(&req.target, v, c)?.num().copied().unwrap_or(Dec::ZERO),
                        SpreadBy::Weights(w) => self.current(w, &req.version, c)?.num().copied().unwrap_or(Dec::ZERO),
                    };
                    weights.push(w);
                }
                if weights.iter().all(|w| w.is_zero()) && matches!(by, SpreadBy::Current | SpreadBy::Version(_) | SpreadBy::Weights(_)) {
                    weights = vec![Dec::ONE; free.len()];
                }
                let scale = remaining.scale().max(value.scale());
                let parts = distribute(&remaining.rescale(scale, Rounding::HalfEven)?, &weights, scale)?;
                let mut news = olds.clone();
                for (k, &i) in free.iter().enumerate() {
                    news[i] = Val::Num(parts[k]);
                }
                news
            }
            WriteMode::Breakback => unreachable!(),
        };
        if let Some((lo, hi)) = &decl.range {
            let mut ev = Eval::new(self, Cache::new());
            let lo = ev.eval(lo, &Ctx::default(), &req.version)?;
            let hi = ev.eval(hi, &Ctx::default(), &req.version)?;
            for n in &news {
                if let (Some(x), Some(a), Some(b)) = (n.num(), lo.num(), hi.num())
                    && (x < a || x > b)
                {
                    return Err(Error::new(Code::Domain, format!("{} = {x} is outside its range {a}..{b}", req.target)));
                }
            }
        }
        let mut changes = vec![];
        for ((c, o), n) in coords.iter().zip(olds).zip(news) {
            if o != n {
                changes.push(CellChange {
                    input: req.target.clone(),
                    version: req.version.clone(),
                    coord: c.clone(),
                    keys: self.coord_keys(&req.target, c),
                    old: o,
                    new: n,
                });
            }
        }
        let before = self.preview_values(&req.preview, &req.version)?;
        let vkey = if decl.shared { "*".to_string() } else { req.version.clone() };
        let snapshot = self.inputs.get(&(req.target.clone(), vkey.clone())).cloned();
        {
            let m = self.inputs.entry((req.target.clone(), vkey.clone())).or_default();
            for ch in &changes {
                m.insert(ch.coord.clone(), ch.new.clone());
            }
        }
        // Only the written cells' dirty slice (06 §6).
        let written: Vec<Coord> = changes.iter().map(|c| c.coord.clone()).collect();
        self.invalidate_cells(&req.target, &vkey, &written);
        let after = self.preview_values(&req.preview, &req.version);
        if req.dry_run || after.is_err() {
            match snapshot {
                Some(s) => {
                    self.inputs.insert((req.target.clone(), vkey.clone()), s);
                }
                None => {
                    self.inputs.remove(&(req.target.clone(), vkey.clone()));
                }
            }
            self.invalidate_cells(&req.target, &vkey, &written);
        }
        let after = after?;
        let preview = req.preview.iter().cloned().zip(before).zip(after).map(|((n, b), a)| (n, b, a)).collect();
        Ok(WriteOutcome {
            changes,
            preview,
            achieved: None,
            committed: !req.dry_run,
        })
    }

    fn preview_values(&self, names: &[String], version: &str) -> Result<Vec<Val>> {
        let mut out = vec![];
        for n in names {
            let mut ev = Eval::new(self, Cache::new());
            out.push(ev.node_at(n, version, &Ctx::default())?);
        }
        Ok(out)
    }

    /// Breakback (spec 06 §8): find the change to one input that makes a measure cell hit a
    /// target. The measure must be affine in that input along the path; this is verified
    /// numerically with a second probe and refused otherwise.
    fn breakback(&mut self, req: &WriteReq) -> Result<WriteOutcome> {
        let m = &req.target;
        if !self.model.nodes.get(m).is_some_and(|n| !n.is_input() && !n.is_metric()) {
            return Err(Error::new(Code::Breakback, format!("breakback targets a measure; {m} is not one")));
        }
        let target = req.value.ok_or_else(|| Error::new(Code::Type, "breakback needs a target value"))?;
        let via = match &req.via {
            Some(v) => v.clone(),
            None => {
                let inputs = self.upstream_inputs(m);
                if inputs.len() != 1 {
                    return Err(Error::new(
                        Code::Breakback,
                        format!("{m} depends on {} inputs ({}); name one with `via`", inputs.len(), inputs.join(", ")),
                    ));
                }
                inputs[0].clone()
            }
        };
        let in_dims = self.shape_dims(&via);
        let cell_for_input: BTreeMap<String, String> = req
            .cell
            .iter()
            .filter(|(k, _)| in_dims.iter().any(|(d, _)| self.data.dims[*d as usize].name == **k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mctx = self.ctx_for(m, &req.cell)?;
        let eval_m = |e: &Engine| -> Result<Dec> {
            let mut ev = Eval::new(e, Cache::new());
            Ok(ev.node_at(m, &req.version, &mctx)?.num().copied().unwrap_or(Dec::ZERO))
        };
        let m0 = eval_m(self)?;
        let base = self.inputs.get(&(via.clone(), req.version.clone())).cloned();
        let probe = |e: &mut Engine, lam: Dec| -> Result<Dec> {
            let r = WriteReq {
                version: req.version.clone(),
                target: via.clone(),
                cell: cell_for_input.clone(),
                value: Some(lam),
                mode: WriteMode::Adjust,
                by: req.by.clone(),
                via: None,
                dry_run: false,
                preview: vec![],
            };
            e.write(&r)?;
            let v = eval_m(e)?;
            match &base {
                Some(b) => e.inputs.insert((via.clone(), req.version.clone()), b.clone()),
                None => e.inputs.remove(&(via.clone(), req.version.clone())),
            };
            e.invalidate();
            Ok(v)
        };
        let unit = Dec::from_i64(1000);
        let m1 = probe(self, unit)?;
        let m2 = probe(self, unit.mul(&Dec::from_i64(2))?)?;
        let g1 = m1.sub(&m0)?;
        let g2 = m2.sub(&m0)?;
        if g1.is_zero() {
            return Err(Error::new(Code::Breakback, format!("{m} does not respond to {via} at this cell")));
        }
        let tol = Dec::new(1, 9)?;
        if g2.sub(&g1.mul(&Dec::from_i64(2))?)?.abs() > tol.max(g1.abs().mul(&tol)?) {
            return Err(
                Error::new(Code::Breakback, format!("{m} is not linear in {via}; breakback needs a linear path"))
                    .fix("Write the input directly, or hold the other inputs that make the formula non-linear."),
            );
        }
        let lam = target.sub(&m0)?.mul(&unit)?.div(&g1)?;
        let current_total = {
            let coords = self.target_coords(&via, &req.version, &cell_for_input)?;
            let mut s = Dec::ZERO;
            for c in &coords {
                s = s.add(self.current(&via, &req.version, c)?.num().unwrap_or(&Dec::ZERO))?;
            }
            s
        };
        let scale = current_total.scale().max(2);
        let lam = lam.round(scale, self.settings.rounding)?;
        let w = WriteReq {
            version: req.version.clone(),
            target: via.clone(),
            cell: cell_for_input,
            value: Some(lam),
            mode: WriteMode::Adjust,
            by: req.by.clone(),
            via: None,
            dry_run: req.dry_run,
            preview: req.preview.clone(),
        };
        let mut out = self.write(&w)?;
        let achieved = if req.dry_run {
            // Re-apply temporarily to report the achieved value.
            let mut w2 = w.clone();
            w2.dry_run = false;
            let snap = self.inputs.get(&(via.clone(), req.version.clone())).cloned();
            self.write(&w2)?;
            let a = eval_m(self)?;
            match snap {
                Some(s) => self.inputs.insert((via.clone(), req.version.clone()), s),
                None => self.inputs.remove(&(via.clone(), req.version.clone())),
            };
            self.invalidate_from(&via);
            a
        } else {
            eval_m(self)?
        };
        out.achieved = Some(Val::Num(achieved));
        Ok(out)
    }

    pub fn upstream_inputs(&self, m: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        let mut stack = vec![m.to_string()];
        let mut seen = BTreeSet::new();
        while let Some(n) = stack.pop() {
            if !seen.insert(n.clone()) {
                continue;
            }
            let Some(ni) = self.model.nodes.get(&n) else { continue };
            if ni.is_input() {
                if !self.holds.iter().any(|(i, _, _)| *i == n) {
                    out.insert(n);
                }
                continue;
            }
            for d in &ni.deps {
                stack.push(d.node.clone());
            }
        }
        out.into_iter().collect()
    }

    /// A context from member literals (`{"Product": "Widget", "Time": "@FY26"}`).
    pub fn ctx_for(&self, _node: &str, cell: &BTreeMap<String, String>) -> Result<Ctx> {
        let mut ctx = Ctx::default();
        for (dn, lit) in cell {
            let d = self.data.dim_id(dn).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dn}")))?;
            let leaves = self.resolve_members(d, lit)?;
            ctx = ctx.with(
                d,
                if leaves.len() == 1 {
                    Bind::Leaf(leaves[0])
                } else {
                    Bind::Set(Arc::new(leaves))
                },
            );
        }
        Ok(ctx)
    }

    pub fn hold(&mut self, version: &str, input: &str, cell: &BTreeMap<String, String>, held: bool) -> Result<usize> {
        let coords = self.target_coords(input, version, cell)?;
        for c in &coords {
            let k = (input.to_string(), version.to_string(), c.clone());
            if held {
                self.holds.insert(k);
            } else {
                self.holds.remove(&k);
            }
        }
        Ok(coords.len())
    }

    // ---------- reading ----------

    /// Evaluate one node at a context (strict query semantics).
    pub fn value_at(&self, node: &str, version: &str, cell: &BTreeMap<String, String>) -> Result<Val> {
        let ctx = self.ctx_for(node, cell)?;
        let mut ev = Eval::new(self, self.cache.take());
        ev.strict = true;
        let r = ev.node_at(node, version, &ctx);
        *self.cache.borrow_mut() = ev.cache;
        r
    }

    /// Evaluate an expression at a cell given by member keys (non-strict, like a formula).
    pub fn eval_at(&self, e: &ftern_lang::ast::Expr, version: &str, keys: &BTreeMap<String, String>) -> Result<Val> {
        let mut ctx = Ctx::default();
        for (dn, k) in keys {
            if let Some(d) = self.data.dim_id(dn) {
                let leaves = self.resolve_members(d, k)?;
                ctx = ctx.with(
                    d,
                    if leaves.len() == 1 {
                        Bind::Leaf(leaves[0])
                    } else {
                        Bind::Set(Arc::new(leaves))
                    },
                );
            }
        }
        let mut ev = Eval::new(self, self.cache.take());
        let r = ev.eval(e, &ctx, version);
        *self.cache.borrow_mut() = ev.cache;
        r
    }

    /// Domain coordinates of a node for a version.
    pub fn domain_coords(&self, name: &str, v: &str) -> Result<Vec<Coord>> {
        Ok(match self.domain_parts(name, v)? {
            Domain::Sparse(c) => c,
            Domain::Dense(lists) => cartesian(&lists),
        })
    }

    /// A node's domain: the stored keys of a sparse node, or one member list per dimension.
    fn domain_parts(&self, name: &str, v: &str) -> Result<Domain> {
        let dims = self.shape_dims(name);
        let vi = self.versions.get(v).ok_or_else(|| Error::new(Code::Name, format!("unknown version {v}")))?;
        let mut lists = vec![];
        let mut total: u64 = 1;
        for (d, l) in &dims {
            let dd = &self.data.dims[*d as usize];
            let list: Vec<u32> = match l {
                Some(l) => (0..dd.levels[l].values.len() as u32).collect(),
                None if *d == self.time_id => (vi.horizon.0 as u32..vi.horizon.1 as u32).collect(),
                None => dd.all(),
            };
            total = total.saturating_mul(list.len() as u64);
            lists.push(list);
        }
        let sparse = match &self.model.nodes[name].kind {
            NodeKind::Measure(m) => m.domain == ftern_lang::ast::Domain::Sparse,
            NodeKind::Input(i) => i.domain == ftern_lang::ast::Domain::Sparse,
            _ => false,
        };
        if sparse {
            let mut set = BTreeSet::new();
            for dep in &self.model.nodes[name].deps {
                if self.model.nodes.get(&dep.node).is_some_and(|n| n.is_input()) && self.shape_dims(&dep.node) == dims {
                    let mut cur = Some(v.to_string());
                    while let Some(cv) = cur {
                        if let Some(m) = self.inputs.get(&(dep.node.clone(), cv.clone())) {
                            set.extend(m.keys().cloned());
                        }
                        cur = self.versions[&cv].parent.clone();
                    }
                }
            }
            if !set.is_empty() {
                return Ok(Domain::Sparse(set.into_iter().collect()));
            }
        }
        if total > self.settings.max_dense_cells {
            return Err(Error::new(
                Code::Limit,
                format!("{name} has {total} dense cells, more than max_dense_cells {}", self.settings.max_dense_cells),
            )
            .fix("Declare a restricted (`where`), mapped (`within`) or `sparse` domain."));
        }
        Ok(Domain::Dense(lists))
    }

    /// The domain cells of a node inside a dirty slice, and the size of the whole domain.
    fn domain_in_slice(&self, name: &str, v: &str, sl: &crate::slice::Slice) -> Result<(Vec<Coord>, usize)> {
        Ok(match self.domain_parts(name, v)? {
            Domain::Sparse(c) => {
                let n = c.len();
                (c.into_iter().filter(|x| sl.contains(x)).collect(), n)
            }
            Domain::Dense(lists) => {
                let n = lists.iter().map(|l| l.len()).product();
                let cut: Vec<Vec<u32>> = lists
                    .iter()
                    .zip(&sl.0)
                    .map(|(l, s)| l.iter().copied().filter(|i| s.contains(*i)).collect())
                    .collect();
                (cartesian(&cut), n)
            }
        })
    }

    /// Evaluate a native node in a version, skipping what is already cached: a node evaluated
    /// whole since the last change is only counted, and after a cell write only its dirty
    /// slice is evaluated (06 §6). Returns the cells in its domain, or the first error.
    fn eval_native(&self, ev: &mut Eval, n: &str, v: &str, mut missing: Option<&mut Vec<String>>) -> Result<usize> {
        let key = (n.to_string(), v.to_string());
        let state = self.complete.borrow().get(&key).cloned();
        let (coords, total) = match state {
            Some(None) => {
                let total = match self.domain_parts(n, v)? {
                    Domain::Sparse(c) => c.len(),
                    Domain::Dense(lists) => lists.iter().map(|l| l.len()).product(),
                };
                return Ok(total);
            }
            Some(Some(sl)) => self.domain_in_slice(n, v, &sl)?,
            None => {
                let c = self.domain_coords(n, v)?;
                let t = c.len();
                (c, t)
            }
        };
        let is_input = self.model.nodes[n].is_input();
        let mut any_missing = false;
        for c in coords {
            match ev.cell(n, v, &c) {
                Ok(_) => {}
                Err(e) if e.code == Code::Missing && is_input && missing.is_some() => {
                    any_missing = true;
                    if let Some(m) = missing.as_deref_mut() {
                        m.push(self.coord_text(&self.shape_dims(n), &c));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        if !any_missing {
            self.complete.borrow_mut().insert(key, None);
        }
        Ok(total)
    }

    /// Every non-blank cell of a node for a version, with member keys.
    pub fn cells(&self, name: &str, v: &str) -> Result<Vec<CellRow>> {
        let coords = self.domain_coords(name, v)?;
        let mut ev = Eval::new(self, self.cache.take());
        let mut out = vec![];
        let mut err = None;
        for c in coords {
            match ev.cell(name, v, &c) {
                Ok(Val::Blank) => {}
                Ok(x) => out.push((self.coord_keys(name, &c), x)),
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        *self.cache.borrow_mut() = ev.cache;
        match err {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }

    /// Evaluate one node over its whole domain in a version (filling its cache) and return
    /// the number of cells. What `recalc` does per node; used to profile evaluation.
    pub fn eval_node(&self, name: &str, v: &str) -> Result<usize> {
        if let Some(p) = &self.pushdown
            && self.runs_on_sql(name, v)
        {
            let mut ev = Eval::new(self, self.cache.take());
            let r = self.sql_node(&mut ev, p, name, v);
            *self.cache.borrow_mut() = ev.cache;
            return r.map(|n| n as usize);
        }
        let mut ev = Eval::new(self, self.cache.take());
        let r = self.eval_native(&mut ev, name, v, None);
        *self.cache.borrow_mut() = ev.cache;
        r
    }

    /// Evaluate every measure and check for the given versions (spec 06 §4).
    pub fn recalc(&self, versions: &[String]) -> Result<RecalcReport> {
        let mut report = RecalcReport::default();
        let vs: Vec<String> = if versions.is_empty() {
            self.versions.keys().cloned().collect()
        } else {
            versions.to_vec()
        };
        let mut ev = Eval::new(self, self.cache.take());
        let res = (|| -> Result<()> {
            for v in &vs {
                if !self.versions.contains_key(v) {
                    return Err(Error::new(Code::Name, format!("unknown version {v}")));
                }
                for n in &self.model.node_order {
                    let ni = &self.model.nodes[n];
                    if ni.is_metric() {
                        continue;
                    }
                    if let NodeKind::Input(i) = &ni.kind
                        && !i.required
                    {
                        continue;
                    }
                    if let Some(p) = &self.pushdown
                        && self.runs_on_sql(n, v)
                    {
                        report.cells += self.sql_node(&mut ev, p, n, v)? as usize;
                        continue;
                    }
                    let mut missing = vec![];
                    report.cells += self.eval_native(&mut ev, n, v, Some(&mut missing))?;
                    if !missing.is_empty() {
                        let n_missing = missing.len();
                        return Err(Error::new(Code::Missing, format!("required input {n} has {n_missing} blank cell(s) in {v}"))
                            .measure(n)
                            .version(v)
                            .cells(missing));
                    }
                }
                for c in &self.model.checks {
                    let mut failed = vec![];
                    let dims: Vec<(DimId, Option<String>)> = c.ty.shape.iter().filter_map(|(d, l)| self.data.dim_id(d).map(|id| (id, l.clone()))).collect();
                    let vi = &self.versions[v];
                    let lists: Vec<Vec<u32>> = dims
                        .iter()
                        .map(|(d, l)| match l {
                            Some(l) => (0..self.data.dims[*d as usize].levels[l].values.len() as u32).collect(),
                            None if *d == self.time_id => (vi.horizon.0 as u32..vi.horizon.1 as u32).collect(),
                            None => self.data.dims[*d as usize].all(),
                        })
                        .collect();
                    for coord in cartesian(&lists) {
                        let ctx = ev.coord_ctx(&dims, &coord);
                        let r = if c.decl.within_materiality {
                            self.check_material(&mut ev, &c.decl.expr, &ctx, v)?
                        } else {
                            ev.eval(&c.decl.expr, &ctx, v)?
                        };
                        if matches!(r, Val::Bool(false)) {
                            failed.push(self.coord_text(&dims, &coord));
                        }
                    }
                    if !failed.is_empty() {
                        if !c.decl.warn {
                            let msg = c.decl.message.clone().unwrap_or_else(|| format!("check {} failed", c.decl.name));
                            return Err(Error::new(Code::Check, format!("{msg} ({} cell(s) in {v})", failed.len()))
                                .version(v)
                                .cells(failed));
                        }
                        report.checks.push(CheckResult {
                            name: c.decl.name.clone(),
                            version: v.clone(),
                            warn: true,
                            failed,
                        });
                    }
                }
            }
            Ok(())
        })();
        *self.cache.borrow_mut() = ev.cache;
        res.map(|_| report)
    }

    /// Compute an SQL node over its domain and report its first erroring cell exactly as
    /// the native loop would: the error native gives for that cell (sql_pushdown_spec §3.5).
    fn sql_node(&self, ev: &mut Eval, p: &crate::pushdown::Pushdown, n: &str, v: &str) -> Result<u64> {
        crate::pushdown::exec::ensure(ev, p, n, v)?;
        if let Some(c) = crate::pushdown::exec::first_error(self, p, n, v)? {
            ev.cell(n, v, &c)?;
            return Err(Error::new(
                Code::Internal,
                format!(
                    "pushdown: {n} in {v} errors on SQL at [{}] but not natively",
                    self.coord_text(&self.shape_dims(n), &c)
                ),
            ));
        }
        Ok(crate::pushdown::exec::cells(self, p, n, v))
    }

    fn check_material(&self, ev: &mut Eval, e: &ftern_lang::ast::Expr, ctx: &Ctx, v: &str) -> Result<Val> {
        if let ftern_lang::ast::ExprKind::Bin(ftern_lang::ast::BinOp::Eq, a, b) = &*e.kind {
            let x = ev.eval(a, ctx, v)?;
            let y = ev.eval(b, ctx, v)?;
            if let (Some(x), Some(y)) = (x.num(), y.num()) {
                return Ok(Val::Bool(self.settings.immaterial(&x.sub(y)?, x)?));
            }
            return Ok(Val::Bool(x == y));
        }
        ev.eval(e, ctx, v)
    }

    /// Additivity class of a node (convenience for callers).
    pub fn class_of(&self, n: &str) -> Option<Class> {
        self.model.nodes.get(n).map(|x| x.ty.class)
    }
}

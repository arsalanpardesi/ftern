//! The native evaluator (spec 06 §3–§5). It is the reference backend: every node can be
//! evaluated here, and conformance is defined by its results.
//!
//! Evaluation is per cell with memoization. A context binds dimensions to a leaf, a set of
//! leaves (an aggregate member) or a level value. Measures are computed at leaf grain and
//! aggregated by their additivity class when read at a coarser binding; metrics and query
//! expressions are evaluated on aggregated operands.

use crate::engine::{Engine, VersionInfo};
use crate::value::{DimId, Val};
use ftern_lang::ast::{Arg, BinOp, Class, Expr, ExprKind, Selector};
use ftern_lang::check::NodeKind;
use ftern_lang::types::{Ccy, VT};
use ftern_types::{Code, Date, DayCount, Dec, Error, Result, Rounding, distribute, round_preserving, transcendental as tr, yearfrac};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

pub type Coord = Vec<u32>;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Bind {
    Leaf(u32),
    Set(Arc<Vec<u32>>),
    /// A value of a named level.
    Level(String, u32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Ctx(pub Vec<(DimId, Bind)>);

impl Ctx {
    pub fn get(&self, d: DimId) -> Option<&Bind> {
        self.0.iter().find(|(k, _)| *k == d).map(|(_, b)| b)
    }
    pub fn with(&self, d: DimId, b: Bind) -> Ctx {
        let mut c = self.0.clone();
        match c.iter_mut().find(|(k, _)| *k == d) {
            Some(x) => x.1 = b,
            None => {
                c.push((d, b));
                c.sort_by_key(|x| x.0);
            }
        }
        Ctx(c)
    }
    pub fn without(&self, d: DimId) -> Ctx {
        Ctx(self.0.iter().filter(|(k, _)| *k != d).cloned().collect())
    }
}

/// One reference recorded while explaining a cell.
#[derive(Clone, Debug)]
pub struct TraceRef {
    pub node: String,
    pub version: String,
    pub ctx: Ctx,
    pub value: Val,
    /// +1 / -1 when the reference reaches the result only through `+`, `-` and sums.
    pub sign: Option<i8>,
}

pub type Cache = HashMap<(String, String), HashMap<Coord, Val>>;

/// What a read of a node at a context covers.
pub(crate) enum Read {
    Blank,
    Cell(Coord),
    /// Leaf lists per dimension of the node, folded in their cartesian order.
    Agg(Vec<Vec<u32>>),
}

/// Aggregates computed ahead by the SQL backend for one query: (node, version, lists).
pub type AggMemo = HashMap<(String, String, Vec<Vec<u32>>), Val>;

pub struct Eval<'e> {
    pub e: &'e Engine,
    pub cache: Cache,
    in_progress: BTreeSet<(String, String, Coord)>,
    scopes: Vec<(String, Val)>,
    /// Query and metric mode: refuse to read an additive value across a dimension it lacks.
    pub strict: bool,
    pub trace: Option<Vec<TraceRef>>,
    depth: u32,
    sign: Option<i8>,
    dist_memo: HashMap<(String, String, Ctx), Vec<(u32, Val)>>,
    solved: BTreeSet<(String, String, u32)>,
    pub missing: Vec<String>,
    /// Inlined user-function calls, by the call's canonical text. Keys are content, never
    /// addresses: query and metric expressions are temporary, and a freed expression's address
    /// can be reused by a different one.
    inlined: HashMap<String, Arc<Expr>>,
    /// Evaluate every node natively, ignoring the SQL backend (`shadow` mode's reference).
    pub force_native: bool,
    /// Query aggregates computed in DuckDB (sql_pushdown_spec §6.3).
    pub agg_memo: AggMemo,
    /// SQL nodes being computed, to report a dependency cycle instead of recursing forever.
    pub(crate) sql_stack: BTreeSet<(String, String)>,
}

/// The canonical text of a call: equal text means the same call, wherever it sits in memory.
fn call_key(f: &str, args: &[Arg]) -> String {
    let mut k = String::from(f);
    for a in args {
        k.push('\u{1}');
        if let Some(n) = &a.name {
            k.push_str(n);
            k.push(':');
        }
        k.push_str(&ftern_lang::print::expr_text(&a.value));
        if let Some(o) = &a.over {
            k.push_str(&format!(" over {o:?}"));
        }
        if let Some(b) = &a.by {
            k.push_str(&format!(" by {b:?}"));
        }
    }
    k
}

fn num(v: &Val) -> Result<Option<Dec>> {
    match v {
        Val::Blank => Ok(None),
        Val::Num(d) => Ok(Some(*d)),
        other => Err(Error::new(Code::Type, format!("expected a number, got {other}"))),
    }
}

fn add(a: &Val, b: &Val, sub: bool) -> Result<Val> {
    Ok(match (num(a)?, num(b)?) {
        (None, None) => Val::Blank,
        (Some(x), None) => Val::Num(x),
        (None, Some(y)) => Val::Num(if sub { y.neg() } else { y }),
        (Some(x), Some(y)) => Val::Num(if sub { x.sub(&y)? } else { x.add(&y)? }),
    })
}

fn mul(a: &Val, b: &Val) -> Result<Val> {
    Ok(match (num(a)?, num(b)?) {
        (Some(x), Some(y)) => Val::Num(x.mul(&y)?),
        _ => Val::Blank,
    })
}

fn div(a: &Val, b: &Val) -> Result<Val> {
    Ok(match (num(a)?, num(b)?) {
        (Some(x), Some(y)) => Val::Num(x.div(&y)?),
        _ => Val::Blank,
    })
}

fn cmp_vals(a: &Val, b: &Val) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Val::Num(x), Val::Num(y)) => Some(x.cmp(y)),
        (Val::Text(x), Val::Text(y)) => Some(x.as_bytes().cmp(y.as_bytes())),
        (Val::Date(x), Val::Date(y)) => Some(x.cmp(y)),
        (Val::Bool(x), Val::Bool(y)) => Some(x.cmp(y)),
        (Val::Mem(d1, x), Val::Mem(d2, y)) if d1 == d2 => Some(x.cmp(y)),
        _ => None,
    }
}

fn sum_vals(vs: impl IntoIterator<Item = Val>) -> Result<Val> {
    let mut acc = Val::Blank;
    for v in vs {
        acc = add(&acc, &v, false)?;
    }
    Ok(acc)
}

impl<'e> Eval<'e> {
    pub fn new(e: &'e Engine, cache: Cache) -> Eval<'e> {
        Eval {
            e,
            cache,
            in_progress: BTreeSet::new(),
            scopes: vec![],
            strict: false,
            trace: None,
            depth: 0,
            sign: None,
            dist_memo: HashMap::new(),
            solved: BTreeSet::new(),
            missing: vec![],
            inlined: HashMap::new(),
            force_native: false,
            agg_memo: HashMap::new(),
            sql_stack: BTreeSet::new(),
        }
    }

    /// Start recording references for an explanation; the root has sign +1.
    pub fn start_trace(&mut self) {
        self.trace = Some(vec![]);
        self.sign = Some(1);
    }

    fn time(&self) -> DimId {
        self.e.time_id
    }

    fn version(&self, v: &str) -> Result<&'e VersionInfo> {
        self.e.versions.get(v).ok_or_else(|| Error::new(Code::Name, format!("unknown version {v}")))
    }

    /// Leaves of a dimension in scope for a version (time is limited to the horizon).
    pub fn scope_leaves(&self, d: DimId, v: &str) -> Result<Vec<u32>> {
        if d == self.time() {
            let vi = self.version(v)?;
            return Ok((vi.horizon.0 as u32..vi.horizon.1 as u32).collect());
        }
        Ok(self.e.data.dims[d as usize].all())
    }

    pub fn leaves_of(&self, d: DimId, b: &Bind) -> Vec<u32> {
        match b {
            Bind::Leaf(i) => vec![*i],
            Bind::Set(s) => s.as_ref().clone(),
            Bind::Level(l, v) => self.e.data.dims[d as usize]
                .levels
                .get(l)
                .map(|lv| lv.leaves[*v as usize].clone())
                .unwrap_or_default(),
        }
    }

    fn is_full(&self, d: DimId, b: &Bind, v: &str) -> bool {
        let n = self.leaves_of(d, b).len();
        n == self.scope_leaves(d, v).map(|s| s.len()).unwrap_or(0)
    }

    // ---------- node access ----------

    /// Read a node at a context, aggregating by its additivity class when the context binds
    /// a coarser member than the node's grain.
    pub fn node_at(&mut self, name: &str, v: &str, ctx: &Ctx) -> Result<Val> {
        let ni = self
            .e
            .model
            .nodes
            .get(name)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown node {name}")))?;
        if ni.is_metric() {
            let expr = ni.expr().expect("metric expr").clone();
            return self.eval(&expr, ctx, v).map_err(|e| e.measure(name));
        }
        let class = ni.ty.class;
        let lists = match self.node_lists(name, v, ctx)? {
            Read::Blank => return Ok(Val::Blank),
            Read::Cell(coord) => {
                let val = self.cell(name, v, &coord)?;
                self.record(name, v, ctx, &val);
                return Ok(val);
            }
            Read::Agg(lists) => lists,
        };
        // An aggregate the SQL backend computed for this query (sql_pushdown_spec §6.3).
        if !self.agg_memo.is_empty()
            && let Some(x) = self.agg_memo.get(&(name.to_string(), v.to_string(), lists.clone())).cloned()
        {
            self.record(name, v, ctx, &x);
            return Ok(x);
        }
        let mut acc = Val::Blank;
        let saved_trace = self.trace.take();
        for coord in cartesian(&lists) {
            let val = self.cell(name, v, &coord)?;
            acc = if class == Class::Intensive {
                if acc.is_blank() { val } else { acc }
            } else {
                add(&acc, &val, false)?
            };
        }
        self.trace = saved_trace;
        self.record(name, v, ctx, &acc);
        Ok(acc)
    }

    /// Which cells a read of `name` at `ctx` covers (the front half of `node_at`): one cell,
    /// nothing, or the leaf lists to fold by class, in native iteration order.
    pub(crate) fn node_lists(&mut self, name: &str, v: &str, ctx: &Ctx) -> Result<Read> {
        let ni = &self.e.model.nodes[name];
        let dims = self.e.shape_dims(name);
        let class = ni.ty.class;
        if self.strict && class != Class::Intensive && ni.ty.vt.is_num() {
            for (d, b) in &ctx.0 {
                if !dims.iter().any(|(x, _)| x == d) && !self.is_full(*d, b, v) {
                    let dn = &self.e.data.dims[*d as usize].name;
                    return Err(Error::new(Code::Shape, format!("{name} has no {dn} dimension; reading it by {dn} would repeat its total")).measure(name));
                }
            }
        }
        let mut lists: Vec<Vec<u32>> = Vec::with_capacity(dims.len());
        for (d, level) in &dims {
            let leaves = match ctx.get(*d) {
                Some(Bind::Level(l, val)) if Some(l) == level.as_ref() => vec![*val],
                Some(b) => {
                    let ls = self.leaves_of(*d, b);
                    match level {
                        None => ls,
                        Some(l) => {
                            let lv = &self.e.data.dims[*d as usize].levels[l];
                            let mut s: Vec<u32> = ls.iter().map(|x| lv.of_leaf[*x as usize]).collect();
                            s.dedup();
                            s
                        }
                    }
                }
                None => match level {
                    None => self.scope_leaves(*d, v)?,
                    Some(l) => (0..self.e.data.dims[*d as usize].levels[l].values.len() as u32).collect(),
                },
            };
            lists.push(leaves);
        }
        if lists.iter().all(|l| l.len() == 1) {
            return Ok(Read::Cell(lists.iter().map(|l| l[0]).collect()));
        }
        if lists.iter().any(|l| l.is_empty()) {
            return Ok(Read::Blank);
        }
        // Aggregate by class.
        let time_pos = dims.iter().position(|(d, l)| *d == self.time() && l.is_none());
        if class == Class::Stock
            && let Some(tp) = time_pos
        {
            let last = *lists[tp].iter().max().expect("non-empty");
            lists[tp] = vec![last];
        }
        let total: usize = lists.iter().map(|l| l.len()).product();
        if class == Class::Intensive && ni.ty.vt.is_num() && total > 1 {
            return Err(
                Error::new(Code::Aggregate, format!("{name} is intensive and cannot be aggregated across {total} cells"))
                    .measure(name)
                    .fix("Use wavg() or a metric."),
            );
        }
        Ok(Read::Agg(lists))
    }

    fn record(&mut self, name: &str, v: &str, ctx: &Ctx, val: &Val) {
        if self.depth == 0
            && let Some(t) = self.trace.as_mut()
        {
            t.push(TraceRef {
                node: name.to_string(),
                version: v.to_string(),
                ctx: ctx.clone(),
                value: val.clone(),
                sign: self.sign,
            });
        }
    }

    /// The value of one leaf cell of a node, computed once per version.
    pub fn cell(&mut self, name: &str, v: &str, coord: &Coord) -> Result<Val> {
        let key = (name.to_string(), v.to_string());
        if let Some(x) = self.cache.get(&key).and_then(|m| m.get(coord)) {
            return Ok(x.clone());
        }
        let ni = &self.e.model.nodes[name];
        let dims = self.e.shape_dims(name);
        // Outside the version horizon a node has no value.
        if let Some(tp) = dims.iter().position(|(d, l)| *d == self.time() && l.is_none()) {
            let vi = self.version(v)?;
            let t = coord[tp] as usize;
            if t < vi.horizon.0 || t >= vi.horizon.1 {
                return Ok(Val::Blank);
            }
        }
        // A node assigned to SQL (sql_pushdown_spec §5) is read from its cache table. A cell
        // the SQL run marked as an error is evaluated natively below for its exact error
        // envelope; if native does not error there, that is a pushdown bug, never hidden.
        let mut must_err = false;
        if !self.force_native
            && let Some(p) = &self.e.pushdown
            && p.mode != crate::pushdown::CalcBackend::Native
            && crate::pushdown::exec::route(self.e, p, &key)
        {
            crate::pushdown::exec::load(self, p, name, v)?;
            if let Some(x) = self.cache.get(&key).and_then(|m| m.get(coord)) {
                return Ok(x.clone());
            }
            must_err = crate::pushdown::exec::is_err_cell(p, name, v, coord);
        }
        let val = match &ni.kind {
            NodeKind::Input(_) => self.e.input_value(self, name, v, coord)?,
            NodeKind::Measure(m) => {
                if let Some(s) = self.e.model.solve_of.get(name).cloned() {
                    let tp = dims.iter().position(|(d, _)| *d == self.time());
                    let t = tp.map(|p| coord[p]).unwrap_or(0);
                    if !self.solved.contains(&(s.clone(), v.to_string(), t)) {
                        self.solve_period(&s, v, t)?;
                    }
                    return Ok(self.cache.get(&key).and_then(|m| m.get(coord)).cloned().unwrap_or(Val::Blank));
                }
                let k = (name.to_string(), v.to_string(), coord.clone());
                if !self.in_progress.insert(k.clone()) {
                    return Err(Error::new(Code::Cycle, format!("{name} depends on itself at the same cell")).measure(name));
                }
                let ctx = self.coord_ctx(&dims, coord);
                let in_domain = self.in_domain(name, v, &ctx)?;
                let r = if in_domain {
                    self.depth += 1;
                    let saved_sign = self.sign.take();
                    // Inside a measure formula the checker's rules apply, not query strictness.
                    let saved_strict = std::mem::replace(&mut self.strict, false);
                    let r = self.eval(&m.expr, &ctx, v);
                    self.strict = saved_strict;
                    self.sign = saved_sign;
                    self.depth -= 1;
                    r.map_err(|e| e.measure(name).version(v))
                } else {
                    Ok(Val::Blank)
                };
                self.in_progress.remove(&k);
                let mut val = r?;
                if let (Some((scale, mode)), Val::Num(d)) = (&m.round, &val) {
                    let mode = mode.as_deref().and_then(Rounding::parse).unwrap_or(self.e.settings.rounding);
                    val = Val::Num(d.round(*scale, mode)?);
                }
                val
            }
            NodeKind::Metric(_) => unreachable!("metrics are not cells"),
        };
        if must_err {
            return Err(Error::new(
                Code::Internal,
                format!(
                    "pushdown: {name} in {v} errors on SQL at [{}] but not natively",
                    self.e.coord_text(&dims, coord)
                ),
            ));
        }
        self.cache.entry(key).or_default().insert(coord.clone(), val.clone());
        Ok(val)
    }

    pub fn coord_ctx(&self, dims: &[(DimId, Option<String>)], coord: &Coord) -> Ctx {
        let mut c: Vec<(DimId, Bind)> = dims
            .iter()
            .zip(coord)
            .map(|((d, l), i)| {
                (
                    *d,
                    match l {
                        None => Bind::Leaf(*i),
                        Some(l) => Bind::Level(l.clone(), *i),
                    },
                )
            })
            .collect();
        c.sort_by_key(|x| x.0);
        Ctx(c)
    }

    fn in_domain(&mut self, name: &str, v: &str, ctx: &Ctx) -> Result<bool> {
        let ni = &self.e.model.nodes[name];
        let dom = match &ni.kind {
            NodeKind::Measure(m) => &m.domain,
            NodeKind::Input(i) => &i.domain,
            _ => return Ok(true),
        };
        // Member validity by time.
        if let Some(Bind::Leaf(t)) = ctx.get(self.time()) {
            let start = self.e.period(*t).start;
            for (d, b) in &ctx.0 {
                if let Bind::Leaf(i) = b
                    && !self.e.member_valid(*d, *i, start)
                {
                    return Ok(false);
                }
            }
        }
        match dom {
            ftern_lang::ast::Domain::Where(e) => {
                let e = e.clone();
                Ok(matches!(self.eval(&e, ctx, v)?, Val::Bool(true)))
            }
            ftern_lang::ast::Domain::Within(rel) => Ok(self.e.relation_has(rel, ctx)),
            _ => Ok(true),
        }
    }

    /// Solve one period of a solve block by fixed-point iteration (spec 05 §9).
    fn solve_period(&mut self, s: &str, v: &str, t: u32) -> Result<()> {
        let info = self.e.model.solves[s].clone();
        self.solved.insert((s.to_string(), v.to_string(), t));
        let tol = match &info.tolerance {
            Some(e) => num(&self.eval(e, &Ctx::default(), v)?)?.unwrap_or(Dec::ZERO).abs(),
            None => Dec::new(1, 9)?,
        };
        // Cells of each measure at period t.
        let mut cells: Vec<(String, Coord)> = vec![];
        for m in &info.measures {
            let dims = self.e.shape_dims(m);
            let mut lists = vec![];
            for (d, l) in &dims {
                if *d == self.time() {
                    lists.push(vec![t]);
                } else if let Some(l) = l {
                    lists.push((0..self.e.data.dims[*d as usize].levels[l].values.len() as u32).collect());
                } else {
                    lists.push(self.scope_leaves(*d, v)?);
                }
            }
            for c in cartesian(&lists) {
                cells.push((m.clone(), c));
            }
        }
        for (m, c) in &cells {
            self.cache.entry((m.clone(), v.to_string())).or_default().insert(c.clone(), Val::Num(Dec::ZERO));
        }
        for iter in 0..info.max_iter {
            let mut max_change = Dec::ZERO;
            let mut next = vec![];
            for (m, c) in &cells {
                let dims = self.e.shape_dims(m);
                let ctx = self.coord_ctx(&dims, c);
                let expr = self.e.model.nodes[m].expr().expect("measure").clone();
                self.depth += 1;
                let val = self.eval(&expr, &ctx, v).map_err(|e| e.measure(m));
                self.depth -= 1;
                let val = val?;
                let old = self.cache[&(m.clone(), v.to_string())].get(c).cloned().unwrap_or(Val::Blank);
                if let (Some(a), Some(b)) = (num(&val)?, num(&old)?) {
                    max_change = max_change.max(a.sub(&b)?.abs());
                }
                if info.jacobi {
                    next.push((m.clone(), c.clone(), val));
                } else {
                    self.cache.entry((m.clone(), v.to_string())).or_default().insert(c.clone(), val);
                }
            }
            for (m, c, val) in next {
                self.cache.entry((m, v.to_string())).or_default().insert(c, val);
            }
            if max_change <= tol && iter > 0 {
                // Round each measure by its declared rounding.
                for (m, c) in &cells {
                    if let NodeKind::Measure(md) = &self.e.model.nodes[m].kind
                        && let Some((scale, mode)) = &md.round
                    {
                        let mode = mode.as_deref().and_then(Rounding::parse).unwrap_or(self.e.settings.rounding);
                        let k = (m.clone(), v.to_string());
                        if let Some(Val::Num(d)) = self.cache[&k].get(c).cloned() {
                            self.cache.entry(k).or_default().insert(c.clone(), Val::Num(d.round(*scale, mode)?));
                        }
                    }
                }
                return Ok(());
            }
            if iter + 1 == info.max_iter {
                return Err(Error::new(
                    Code::Convergence,
                    format!(
                        "solve {s} did not converge in {} iterations at {}; last change {max_change}",
                        info.max_iter,
                        self.e.period(t).key
                    ),
                )
                .cell(self.e.period(t).key.clone()));
            }
        }
        Ok(())
    }

    // ---------- expressions ----------

    pub fn eval(&mut self, e: &Expr, ctx: &Ctx, v: &str) -> Result<Val> {
        let sp = e.span;
        let r = self.eval_inner(e, ctx, v);
        r.map_err(|err| if err.at.line.is_none() { err.span(None, sp.line, sp.col) } else { err })
    }

    fn eval_inner(&mut self, e: &Expr, ctx: &Ctx, v: &str) -> Result<Val> {
        Ok(match &*e.kind {
            ExprKind::Num(d) | ExprKind::Percent(d) | ExprKind::Money(d, _, _) | ExprKind::Qty(d, _) => Val::Num(*d),
            ExprKind::Str(s) => Val::text(s),
            ExprKind::Bool(b) => Val::Bool(*b),
            ExprKind::Blank => Val::Blank,
            ExprKind::Date(s) => Val::Date(Date::parse(s)?),
            ExprKind::DayCount(s) => Val::text(s),
            ExprKind::Interval(d, _) => Val::Num(*d),
            ExprKind::TimeLit(t) => self.time_member(t)?,
            ExprKind::MemberLit { dim, key } => self.member_lit(dim, key)?,
            ExprKind::Ref(n) => self.reference(n, ctx, v)?,
            ExprKind::Attr(base, name) => self.attr(base, name, ctx, v)?,
            ExprKind::Neg(x) => {
                let s = self.sign;
                self.sign = s.map(|x| -x);
                let r = self.eval(x, ctx, v);
                self.sign = s;
                match r? {
                    Val::Num(d) => Val::Num(d.neg()),
                    Val::Blank => Val::Blank,
                    o => return Err(Error::new(Code::Type, format!("cannot negate {o}"))),
                }
            }
            ExprKind::Not(x) => match self.eval(x, ctx, v)? {
                Val::Bool(b) => Val::Bool(!b),
                Val::Blank => Val::Blank,
                o => return Err(Error::new(Code::Type, format!("`not` of {o}"))),
            },
            ExprKind::Bin(op, a, b) => self.binary(*op, a, b, ctx, v)?,
            ExprKind::If { arms, else_, lenient } => {
                let s = self.sign.take();
                let mut out = None;
                for (c, x) in arms {
                    match self.eval(c, ctx, v)? {
                        Val::Bool(true) => {
                            self.sign = s;
                            out = Some(self.eval(x, ctx, v)?);
                            break;
                        }
                        Val::Bool(false) => {}
                        Val::Blank if *lenient => {}
                        Val::Blank => {
                            return Err(Error::new(Code::Blank, "an `if` condition is blank")
                                .fix("Write `if?` to treat a blank condition as false, or use `??` to give a default."));
                        }
                        o => return Err(Error::new(Code::Type, format!("`if` condition is {o}"))),
                    }
                }
                self.sign = s;
                match out {
                    Some(x) => x,
                    None => self.eval(else_, ctx, v)?,
                }
            }
            ExprKind::Let { binds, body } => {
                let n0 = self.scopes.len();
                for (n, x) in binds {
                    let val = self.eval(x, ctx, v)?;
                    self.scopes.push((n.clone(), val));
                }
                let r = self.eval(body, ctx, v);
                self.scopes.truncate(n0);
                r?
            }
            ExprKind::Call { name, args } => self.call(name, args, ctx, v)?,
            ExprKind::Index { base, sels, lenient } => self.index(base, sels, *lenient, ctx, v)?,
            ExprKind::IsBlank { e, not } => {
                let b = self.eval(e, ctx, v)?.is_blank();
                Val::Bool(b != *not)
            }
            ExprKind::In { e, list } => {
                let x = self.eval(e, ctx, v)?;
                if x.is_blank() {
                    return Ok(Val::Blank);
                }
                let mut found = false;
                for item in list {
                    let y = self.eval(item, ctx, v)?;
                    found |= match (&x, &y) {
                        (Val::Mem(d, i), Val::MemSet(d2, s)) => d == d2 && s.contains(i),
                        (Val::Mem(d, i), Val::Text(t)) => self.e.data.dims[*d as usize].key(*i) == &**t,
                        _ => cmp_vals(&x, &y) == Some(std::cmp::Ordering::Equal),
                    };
                }
                Val::Bool(found)
            }
            ExprKind::List(_) => return Err(Error::new(Code::Type, "a list is not a value here")),
        })
    }

    fn time_member(&self, t: &str) -> Result<Val> {
        let cal = self.e.model.calendar();
        let (a, b) = cal.resolve(t).ok_or_else(|| Error::new(Code::Domain, format!("@{t} is not a period")))?;
        Ok(if b - a == 1 {
            Val::Mem(self.time(), a as u32)
        } else {
            Val::MemSet(self.time(), Arc::new((a as u32..b as u32).collect()))
        })
    }

    fn member_lit(&self, dim: &str, key: &str) -> Result<Val> {
        let (d, level) = match dim.split_once('.') {
            Some((d, l)) => (d, Some(l)),
            None => (dim, None),
        };
        let id = self.e.data.dim_id(d).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {d}")))?;
        let dd = &self.e.data.dims[id as usize];
        if let Some(l) = level {
            let lv = dd.levels.get(l).ok_or_else(|| Error::new(Code::Name, format!("{d} has no level {l}")))?;
            let pos = lv
                .values
                .iter()
                .position(|x| x == key)
                .ok_or_else(|| Error::new(Code::Domain, format!("{d}.{l} has no value {key:?}")))?;
            return Ok(Val::MemSet(id, Arc::new(lv.leaves[pos].clone())));
        }
        if dd.is_time {
            return self.time_member(key);
        }
        if let Some(i) = dd.find(key) {
            return Ok(Val::Mem(id, i));
        }
        if let Some(n) = dd.nodes.get(key) {
            return Ok(Val::MemSet(id, Arc::new(n.clone())));
        }
        Err(Error::new(Code::Domain, format!("{d} has no member {key:?}")))
    }

    fn current_member(&self, d: DimId, ctx: &Ctx) -> Result<Val> {
        match ctx.get(d) {
            Some(Bind::Leaf(i)) => Ok(Val::Mem(d, *i)),
            Some(b) => Ok(Val::MemSet(d, Arc::new(self.leaves_of(d, b)))),
            None => Err(Error::new(Code::Shape, format!("{} is not bound here", self.e.data.dims[d as usize].name))),
        }
    }

    fn reference(&mut self, n: &str, ctx: &Ctx, v: &str) -> Result<Val> {
        if let Some((_, x)) = self.scopes.iter().rev().find(|(k, _)| k == n) {
            return Ok(x.clone());
        }
        if self.e.model.nodes.contains_key(n) {
            return self.node_at(n, v, ctx);
        }
        if let Some(d) = self.e.data.dim_id(n) {
            return self.current_member(d, ctx);
        }
        Ok(Val::text(n))
    }

    fn attr(&mut self, base: &Expr, name: &str, ctx: &Ctx, v: &str) -> Result<Val> {
        let (d, i) = match &*base.kind {
            ExprKind::Ref(dn) if self.e.data.dim_id(dn).is_some() && !self.e.model.nodes.contains_key(dn) => {
                let d = self.e.data.dim_id(dn).expect("dim");
                let di = &self.e.model.dims[dn];
                if !di.attrs.contains_key(name) && !di.levels.contains_key(name) {
                    return self.member_lit(dn, name);
                }
                match ctx.get(d) {
                    Some(Bind::Leaf(i)) => (d, *i),
                    Some(_) => return Ok(Val::Blank),
                    None => return Err(Error::new(Code::Shape, format!("{dn}.{name}: {dn} is not bound here"))),
                }
            }
            _ => match self.eval(base, ctx, v)? {
                Val::Mem(d, i) => (d, i),
                Val::Blank => return Ok(Val::Blank),
                o => return Err(Error::new(Code::Type, format!("`.{name}` on {o}"))),
            },
        };
        self.e.member_attr(d, i, name)
    }

    fn binary(&mut self, op: BinOp, a: &Expr, b: &Expr, ctx: &Ctx, v: &str) -> Result<Val> {
        let s = self.sign;
        let (sa, sb) = match op {
            BinOp::Add => (s, s),
            BinOp::Sub => (s, s.map(|x| -x)),
            _ => (None, None),
        };
        self.sign = sa;
        let x = self.eval(a, ctx, v);
        if op == BinOp::And
            && let Ok(Val::Bool(false)) = x
        {
            self.sign = s;
            return Ok(Val::Bool(false));
        }
        if op == BinOp::Or
            && let Ok(Val::Bool(true)) = x
        {
            self.sign = s;
            return Ok(Val::Bool(true));
        }
        if op == BinOp::Coalesce
            && let Ok(ref xv) = x
            && !xv.is_blank()
        {
            self.sign = s;
            return x;
        }
        self.sign = sb;
        let y = self.eval(b, ctx, v);
        self.sign = s;
        let (x, y) = (x?, y?);
        Ok(match op {
            BinOp::Add => add(&x, &y, false)?,
            BinOp::Sub => add(&x, &y, true)?,
            BinOp::Mul => mul(&x, &y)?,
            BinOp::Div => div(&x, &y)?,
            BinOp::Pow => match (num(&x)?, num(&y)?) {
                (Some(p), Some(q)) => Val::Num(tr::pow(&p, &q)?),
                _ => Val::Blank,
            },
            BinOp::Coalesce => y,
            BinOp::And | BinOp::Or => match (&x, &y) {
                (Val::Bool(p), Val::Bool(q)) => Val::Bool(if op == BinOp::And { *p && *q } else { *p || *q }),
                _ => Val::Blank,
            },
            _ => {
                if x.is_blank() || y.is_blank() {
                    return Ok(Val::Blank);
                }
                let ord = match (&x, &y) {
                    (Val::Mem(d, i), Val::Text(t)) | (Val::Text(t), Val::Mem(d, i)) => {
                        let k = self.e.data.dims[*d as usize].key(*i);
                        Some(k.as_bytes().cmp(t.as_bytes()))
                    }
                    _ => cmp_vals(&x, &y),
                };
                let Some(o) = ord else {
                    return Err(Error::new(Code::Type, format!("cannot compare {x} with {y}")));
                };
                use std::cmp::Ordering::*;
                Val::Bool(match op {
                    BinOp::Eq => o == Equal,
                    BinOp::Ne => o != Equal,
                    BinOp::Lt => o == Less,
                    BinOp::Le => o != Greater,
                    BinOp::Gt => o == Greater,
                    BinOp::Ge => o != Less,
                    _ => unreachable!(),
                })
            }
        })
    }

    fn index(&mut self, base: &Expr, sels: &[Selector], lenient: bool, ctx: &Ctx, v: &str) -> Result<Val> {
        let mut c = ctx.clone();
        let mut ver = v.to_string();
        for s in sels {
            if s.dim.as_deref() == Some("Version") {
                if let ExprKind::Ref(n) = &*s.value.kind {
                    ver = n.clone();
                }
                continue;
            }
            // Relative time: Time - k / Time + k
            if let Some(dn) = &s.dim
                && let Some(d) = self.e.data.dim_id(dn)
                && let ExprKind::Bin(op @ (BinOp::Add | BinOp::Sub), l, r) = &*s.value.kind
                && matches!(&*l.kind, ExprKind::Ref(x) if x == dn)
                && let ExprKind::Num(k) = &*r.kind
            {
                let k = k.to_i64().unwrap_or(0) * if *op == BinOp::Sub { -1 } else { 1 };
                match c.get(d) {
                    Some(Bind::Leaf(i)) => {
                        let j = *i as i64 + k;
                        if j < 0 || j >= self.e.data.dims[d as usize].len() as i64 {
                            return Ok(Val::Blank);
                        }
                        c = c.with(d, Bind::Leaf(j as u32));
                    }
                    _ => return Err(Error::new(Code::Shape, format!("{dn} - {k} needs a single {dn} member"))),
                }
                continue;
            }
            let val = match self.eval(&s.value, ctx, v) {
                Ok(x) => x,
                Err(e) if lenient && matches!(e.code, Code::Lookup | Code::Domain) => return Ok(Val::Blank),
                Err(e) => return Err(e),
            };
            let (d, bind) = match &val {
                Val::Mem(d, i) => (*d, Bind::Leaf(*i)),
                Val::MemSet(d, set) => (*d, Bind::Set(set.clone())),
                Val::Blank if lenient => return Ok(Val::Blank),
                Val::Blank => return Err(Error::new(Code::Lookup, "a selector is blank").fix("Write x[...]? to get blank instead.")),
                Val::Text(t) if s.dim.is_some() => {
                    let dn = s.dim.as_ref().expect("dim");
                    match self.member_lit(dn, t)? {
                        Val::Mem(d, i) => (d, Bind::Leaf(i)),
                        Val::MemSet(d, set) => (d, Bind::Set(set)),
                        _ => unreachable!(),
                    }
                }
                o => return Err(Error::new(Code::Type, format!("selector value {o} is not a member"))),
            };
            if s.is_in {
                continue;
            }
            c = c.with(d, bind);
        }
        // `D in (...)` keeps D: blank outside the list.
        for s in sels.iter().filter(|s| s.is_in) {
            let dn = s.dim.as_ref().expect("in selector has a dim");
            let d = self
                .e
                .data
                .dim_id(dn)
                .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dn}")))?;
            let ExprKind::List(items) = &*s.value.kind else { continue };
            let mut set = BTreeSet::new();
            for it in items {
                match self.eval(it, ctx, v)? {
                    Val::Mem(_, i) => {
                        set.insert(i);
                    }
                    Val::MemSet(_, s) => set.extend(s.iter().copied()),
                    Val::Text(t) => {
                        if let Val::Mem(_, i) = self.member_lit(dn, &t)? {
                            set.insert(i);
                        }
                    }
                    _ => {}
                }
            }
            match c.get(d) {
                Some(Bind::Leaf(i)) => {
                    if !set.contains(i) {
                        return Ok(Val::Blank);
                    }
                }
                Some(b) => {
                    let ls: Vec<u32> = self.leaves_of(d, b).into_iter().filter(|x| set.contains(x)).collect();
                    c = c.with(d, Bind::Set(Arc::new(ls)));
                }
                None => c = c.with(d, Bind::Set(Arc::new(set.into_iter().collect()))),
            }
        }
        // A compound expression read at an aggregate member is computed per leaf and summed.
        let compound = !matches!(&*base.kind, ExprKind::Ref(_));
        if compound && !self.strict {
            let mut agg_dims = vec![];
            for (d, b) in &c.0 {
                if !matches!(b, Bind::Leaf(_)) && ctx.get(*d) != Some(b) {
                    agg_dims.push((*d, self.leaves_of(*d, b)));
                }
            }
            if !agg_dims.is_empty() {
                let lists: Vec<Vec<u32>> = agg_dims.iter().map(|x| x.1.clone()).collect();
                let mut acc = Val::Blank;
                for combo in cartesian(&lists) {
                    let mut cc = c.clone();
                    for ((d, _), i) in agg_dims.iter().zip(&combo) {
                        cc = cc.with(*d, Bind::Leaf(*i));
                    }
                    let x = self.eval(base, &cc, &ver)?;
                    acc = add(&acc, &x, false)?;
                }
                return Ok(acc);
            }
        }
        self.eval(base, &c, &ver)
    }

    // ---------- iteration helpers for aggregation ----------

    /// The leaves an aggregation iterates for one `over`/`by` dimension reference.
    fn agg_targets(&self, dr: &ftern_lang::ast::DimRef, ctx: &Ctx, v: &str) -> Result<(DimId, Vec<u32>)> {
        let d = self
            .e
            .data
            .dim_id(&dr.dim)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {}", dr.dim)))?;
        let di = &self.e.model.dims[&dr.dim];
        if let Some(l) = &dr.level
            && !di.levels.contains_key(l)
            && let Some(ftern_lang::ast::TypeExpr::Member(target)) = di.attrs.get(l)
        {
            // by Customer.region: iterate customers in the bound region.
            let td = self
                .e
                .data
                .dim_id(target)
                .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {target}")))?;
            let all = self.scope_leaves(d, v)?;
            return Ok(match ctx.get(td) {
                Some(b) => {
                    let regions: BTreeSet<u32> = self.leaves_of(td, b).into_iter().collect();
                    let mut out = vec![];
                    for c in all {
                        if let Val::Mem(_, r) = self.e.member_attr(d, c, l)?
                            && regions.contains(&r)
                        {
                            out.push(c);
                        }
                    }
                    (d, out)
                }
                None => (d, all),
            });
        }
        Ok((
            d,
            match ctx.get(d) {
                Some(b) => self.leaves_of(d, b),
                None => self.scope_leaves(d, v)?,
            },
        ))
    }

    fn agg_values(&mut self, a: &Arg, ctx: &Ctx, v: &str) -> Result<Vec<Val>> {
        let mut targets = vec![];
        for dr in a.over.iter().flatten().chain(a.by.iter().flatten()) {
            targets.push(self.agg_targets(dr, ctx, v)?);
        }
        let lists: Vec<Vec<u32>> = targets.iter().map(|t| t.1.clone()).collect();
        let mut out = vec![];
        for combo in cartesian(&lists) {
            let mut c = ctx.clone();
            for ((d, _), i) in targets.iter().zip(&combo) {
                c = c.with(*d, Bind::Leaf(*i));
            }
            // Bindings of grouping targets (e.g. Region) do not apply inside.
            out.push(self.eval(&a.value, &c, v)?);
        }
        Ok(out)
    }

    fn arg<'a>(&self, args: &'a [Arg], pos: usize, name: &str) -> Option<&'a Arg> {
        args.iter()
            .find(|a| a.name.as_deref() == Some(name))
            .or_else(|| args.iter().filter(|a| a.name.is_none()).nth(pos))
    }

    fn arg_val(&mut self, args: &[Arg], pos: usize, name: &str, ctx: &Ctx, v: &str) -> Result<Val> {
        match self.arg(args, pos, name) {
            Some(a) => {
                let a = a.value.clone();
                self.eval(&a, ctx, v)
            }
            None => Ok(Val::Blank),
        }
    }

    fn arg_num(&mut self, args: &[Arg], pos: usize, name: &str, ctx: &Ctx, v: &str) -> Result<Option<Dec>> {
        num(&self.arg_val(args, pos, name, ctx, v)?)
    }

    fn time_leaf(&self, ctx: &Ctx) -> Result<u32> {
        match ctx.get(self.time()) {
            Some(Bind::Leaf(i)) => Ok(*i),
            _ => Err(Error::new(Code::Shape, "this function needs a single time period in context")),
        }
    }

    /// Value of `x` at time index `j` (may be outside the horizon: opening source, default).
    fn at_time(&mut self, x: &Expr, ctx: &Ctx, v: &str, j: i64, dflt: Option<&Expr>) -> Result<Val> {
        let n = self.e.periods() as i64;
        let vi = self.version(v)?;
        let mut val = Val::Blank;
        if j >= 0 && j < n {
            let c = ctx.with(self.time(), Bind::Leaf(j as u32));
            if (j as usize) < vi.horizon.0 {
                if let Some(o) = vi.opening.clone() {
                    let saved = self.sign;
                    val = self.eval(x, &c, &o)?;
                    self.sign = saved;
                }
            } else {
                val = self.eval(x, &c, v)?;
            }
            if !val.is_blank() || (j as usize) >= vi.horizon.0 {
                return Ok(val);
            }
        }
        match dflt {
            Some(d) => self.eval(d, ctx, v),
            None => Ok(val),
        }
    }

    fn window(&mut self, x: &Expr, ctx: &Ctx, v: &str, from: u32, to_incl: u32) -> Result<Val> {
        let mut acc = Val::Blank;
        for j in from..=to_incl {
            let c = ctx.with(self.time(), Bind::Leaf(j));
            let val = self.eval(x, &c, v)?;
            acc = add(&acc, &val, false)?;
        }
        Ok(acc)
    }

    /// The flow `x` at leaf `j` of version `v` (inside the horizon), as a number or blank.
    fn flow_at(&mut self, x: &Expr, ctx: &Ctx, v: &str, j: u32) -> Result<Option<Dec>> {
        let c = ctx.with(self.time(), Bind::Leaf(j));
        num(&self.eval(x, &c, v)?)
    }

    /// The balance left by a flow after `days` days of credit at the end of leaf `i` (spec 10
    /// §5): the flow of the trailing `days` days, whole leaves first, the oldest leaf by its
    /// share of days. Days that reach before the horizon start are covered by the opening
    /// balance, which runs off evenly over `days` days, so the balance just before the horizon
    /// is the opening balance itself. Exact until the single rounding at the end. `None` when
    /// a flow cell the window reads is blank (blank is not zero).
    #[allow(clippy::too_many_arguments)]
    fn trailing_balance(&mut self, x: &Expr, ctx: &Ctx, v: &str, i: i64, h0: i64, days: &Dec, opening: &Dec, scale: &mut u8) -> Result<Option<Dec>> {
        let cal = self.e.model.calendar().clone();
        let mut remaining = *days;
        let mut acc = Dec::ZERO;
        let mut j = i;
        while remaining.is_positive() && j >= h0 {
            let p = &cal.periods[j as usize];
            let d = Dec::from_i64(p.start.days_until(&p.end) as i64);
            let Some(val) = self.flow_at(x, ctx, v, j as u32)? else { return Ok(None) };
            *scale = (*scale).max(val.scale());
            if remaining >= d {
                acc = acc.add(&val)?;
                remaining = remaining.sub(&d)?;
            } else {
                acc = acc.add(&val.mul(&remaining)?.div_at(&d, ftern_types::dec::DIV_SCALE, self.e.settings.rounding)?)?;
                remaining = Dec::ZERO;
            }
            j -= 1;
        }
        if remaining.is_positive() {
            acc = acc.add(&opening.mul(&remaining)?.div_at(days, ftern_types::dec::DIV_SCALE, self.e.settings.rounding)?)?;
        }
        Ok(Some(acc))
    }

    /// `collections_dso`, `payments_dpo`, `inventory_dio` and `deferred_billing` (spec 10 §5).
    fn wc_driver(&mut self, f: &str, args: &[Arg], ctx: &Ctx, v: &str) -> Result<Val> {
        let saved = self.sign.take();
        let r = self.wc_driver_inner(f, args, ctx, v);
        self.sign = saved;
        r
    }

    fn wc_driver_inner(&mut self, f: &str, args: &[Arg], ctx: &Ctx, v: &str) -> Result<Val> {
        let x = self
            .arg(args, 0, "x")
            .map(|a| a.value.clone())
            .ok_or_else(|| Error::new(Code::Type, format!("{f}() needs a flow")))?;
        let word = |s: &Self, pos: usize, name: &str| -> Option<String> {
            s.arg(args, pos, name).and_then(|a| match &*a.value.kind {
                ExprKind::Ref(w) => Some(w.clone()),
                _ => None,
            })
        };
        let output = args.iter().find(|a| a.name.as_deref() == Some("output")).and_then(|a| match &*a.value.kind {
            ExprKind::Ref(w) => Some(w.clone()),
            _ => None,
        });
        let fixed_scale = match args.iter().find(|a| a.name.as_deref() == Some("scale")) {
            Some(a) => {
                let e = a.value.clone();
                match num(&self.eval(&e, ctx, v)?)? {
                    Some(d) if d.is_integer() && !d.is_negative() && d.to_i64().unwrap_or(99) <= 18 => Some(d.to_i64().unwrap_or(0) as u8),
                    Some(_) => return Err(Error::new(Code::Domain, format!("{f}() scale must be an integer from 0 to 18"))),
                    None => return Ok(Val::Blank),
                }
            }
            None => None,
        };
        let t = self.time_leaf(ctx)? as i64;
        let h0 = self.version(v)?.horizon.0 as i64;
        if t < h0 {
            return Ok(Val::Blank);
        }
        let mode = self.e.settings.rounding;
        if f == "deferred_billing" {
            let terms = word(self, 1, "terms").unwrap_or_default();
            let Some(k) = self.arg_num(args, 2, "recognition", ctx, v)? else {
                return Ok(Val::Blank);
            };
            let k = match k.to_i64() {
                Some(n) if k.is_integer() && n >= 1 => n,
                _ => {
                    return Err(Error::new(
                        Code::Domain,
                        "deferred_billing() recognition must be a whole number of periods, at least 1",
                    ));
                }
            };
            let step = match terms.as_str() {
                "annual" => 12,
                "quarterly" => 3,
                "monthly" => 1,
                "upfront" => k,
                other => return Err(Error::new(Code::Domain, format!("unknown billing terms {other}"))),
            };
            let (mut billed, mut recognized, mut billed_cum, mut recognized_cum) = (Dec::ZERO, Dec::ZERO, Dec::ZERO, Dec::ZERO);
            for s in h0..=t {
                let Some(b) = self.flow_at(&x, ctx, v, s as u32)? else {
                    return Ok(Val::Blank);
                };
                if b.is_zero() {
                    continue;
                }
                let scale = fixed_scale.unwrap_or(b.scale().max(2));
                // Installments cover `step` periods each (the last one the remainder) and sum
                // to the booking exactly; revenue is ratable over `k` periods (largest
                // remainder, 03 §2.1).
                let n = (k + step - 1) / step;
                let weights: Vec<Dec> = (0..n).map(|i| Dec::from_i64(step.min(k - i * step))).collect();
                for (i, part) in distribute(&b, &weights, scale)?.into_iter().enumerate() {
                    let at = s + i as i64 * step;
                    if at == t {
                        billed = billed.add(&part)?;
                    }
                    if at <= t {
                        billed_cum = billed_cum.add(&part)?;
                    }
                }
                let ones = vec![Dec::ONE; k as usize];
                for (i, part) in distribute(&b, &ones, scale)?.into_iter().enumerate() {
                    let at = s + i as i64;
                    if at == t {
                        recognized = recognized.add(&part)?;
                    }
                    if at <= t {
                        recognized_cum = recognized_cum.add(&part)?;
                    }
                }
            }
            return Ok(Val::Num(match output.as_deref() {
                Some("revenue") => recognized,
                Some("closing") => billed_cum.sub(&recognized_cum)?,
                _ => billed,
            }));
        }
        let Some(days) = self.arg_num(args, 1, "days", ctx, v)? else {
            return Ok(Val::Blank);
        };
        if days.is_negative() {
            return Err(Error::new(Code::Domain, format!("{f}() days must not be negative")));
        }
        let Some(opening) = self.arg_num(args, 2, "opening", ctx, v)? else {
            return Ok(Val::Blank);
        };
        let mut scale = opening.scale().max(2);
        let Some(open_raw) = self.trailing_balance(&x, ctx, v, t - 1, h0, &days, &opening, &mut scale)? else {
            return Ok(Val::Blank);
        };
        let Some(close_raw) = self.trailing_balance(&x, ctx, v, t, h0, &days, &opening, &mut scale)? else {
            return Ok(Val::Blank);
        };
        let Some(flow) = self.flow_at(&x, ctx, v, t as u32)? else {
            return Ok(Val::Blank);
        };
        let scale = fixed_scale.unwrap_or(scale.max(flow.scale()));
        let open_bal = if t == h0 { opening } else { open_raw.round(scale, mode)? };
        let close_bal = close_raw.round(scale, mode)?;
        if output.as_deref() == Some("closing") {
            return Ok(Val::Num(close_bal));
        }
        // AR and AP: cash = opening + increase − closing. Inventory: purchases are the
        // balancing flow, closing − opening + cogs.
        let (out, ok) = if f == "inventory_dio" {
            let purchases = close_bal.sub(&open_bal)?.add(&flow)?;
            let ok = open_bal.add(&purchases)?.sub(&flow)? == close_bal;
            (purchases, ok)
        } else {
            let cash = open_bal.add(&flow)?.sub(&close_bal)?;
            let ok = open_bal.add(&flow)?.sub(&cash)? == close_bal;
            (cash, ok)
        };
        if !ok {
            return Err(Error::new(Code::Identity, format!("{f}(): opening + increase − decrease ≠ closing")));
        }
        Ok(Val::Num(out))
    }

    fn call(&mut self, f: &str, args: &[Arg], ctx: &Ctx, v: &str) -> Result<Val> {
        let need = |s: &Self, pos: usize, name: &str| -> Result<Arg> {
            s.arg(args, pos, name)
                .cloned()
                .ok_or_else(|| Error::new(Code::Type, format!("{f}() needs `{name}`")))
        };
        Ok(match f {
            "sum" | "agg" => {
                let a = need(self, 0, "x")?;
                sum_vals(self.agg_values(&a, ctx, v)?)?
            }
            "avg" | "min" | "max" | "count" | "count_distinct" | "first" | "last" | "median" | "percentile" => {
                let a = need(self, 0, "x")?;
                let s = self.sign.take();
                let vals = self.agg_values(&a, ctx, v)?;
                self.sign = s;
                let nb: Vec<Val> = vals.into_iter().filter(|x| !x.is_blank()).collect();
                match f {
                    "count" => Val::Num(Dec::from_i64(nb.len() as i64)),
                    "count_distinct" => {
                        let mut ks: Vec<String> = nb.iter().map(|x| x.to_string()).collect();
                        ks.sort();
                        ks.dedup();
                        Val::Num(Dec::from_i64(ks.len() as i64))
                    }
                    _ if nb.is_empty() => Val::Blank,
                    "first" => nb[0].clone(),
                    "last" => nb[nb.len() - 1].clone(),
                    "avg" => div(&sum_vals(nb.clone())?, &Val::Num(Dec::from_i64(nb.len() as i64)))?,
                    "min" | "max" => {
                        let mut best = nb[0].clone();
                        for x in &nb[1..] {
                            let o = cmp_vals(x, &best);
                            if (f == "min" && o == Some(std::cmp::Ordering::Less)) || (f == "max" && o == Some(std::cmp::Ordering::Greater)) {
                                best = x.clone();
                            }
                        }
                        best
                    }
                    _ => {
                        let mut ds: Vec<Dec> = nb.iter().filter_map(|x| x.num().copied()).collect();
                        ds.sort();
                        let p = if f == "median" {
                            Dec::parse("0.5")?
                        } else {
                            self.arg_num(args, 1, "p", ctx, v)?.unwrap_or(Dec::parse("0.5")?)
                        };
                        // Nearest-rank on the sorted values (lower median for even counts).
                        let k = p
                            .mul(&Dec::from_i64(ds.len() as i64 - 1))?
                            .round(0, Rounding::Down)?
                            .to_i64()
                            .unwrap_or(0)
                            .clamp(0, ds.len() as i64 - 1);
                        Val::Num(ds[k as usize])
                    }
                }
            }
            "wavg" => {
                let a = need(self, 0, "x")?;
                let w = need(self, 1, "weight")?;
                let over = w.over.clone().or(a.over.clone());
                let by = w.by.clone().or(a.by.clone());
                let prod = Arg {
                    name: None,
                    value: Expr {
                        kind: Box::new(ExprKind::Bin(BinOp::Mul, a.value.clone(), w.value.clone())),
                        span: a.value.span,
                    },
                    over: over.clone(),
                    by: by.clone(),
                };
                let wa = Arg {
                    name: None,
                    value: w.value.clone(),
                    over,
                    by,
                };
                let s = self.sign.take();
                let num_ = sum_vals(self.agg_values(&prod, ctx, v)?)?;
                let den = sum_vals(self.agg_values(&wa, ctx, v)?)?;
                self.sign = s;
                match num(&den)? {
                    Some(d) if !d.is_zero() => div(&num_, &den)?,
                    _ => Val::Blank,
                }
            }
            "total" => {
                let a = need(self, 0, "x")?;
                let ExprKind::Ref(n) = &*a.value.kind else {
                    return Err(Error::new(Code::Type, "total() needs a measure name"));
                };
                let mut c = ctx.clone();
                for (d, _) in self.e.shape_dims(n) {
                    if d != self.time() {
                        c = c.without(d);
                    }
                }
                self.node_at(n, v, &c)?
            }
            "prev" | "next" | "shift" | "ago" => {
                let a = need(self, 0, "x")?;
                let t = self.time_leaf(ctx)? as i64;
                let j = match f {
                    "ago" => {
                        let Some(na) = self.arg(args, 1, "n") else {
                            return Err(Error::new(Code::Type, "ago() needs an interval"));
                        };
                        let ExprKind::Interval(k, unit) = &*na.value.kind else {
                            return Err(Error::new(Code::Type, "ago() needs an interval"));
                        };
                        let k = k.to_i64().unwrap_or(1);
                        let p = self.e.period(t as u32);
                        match unit.as_str() {
                            "year" => self
                                .e
                                .model
                                .calendar()
                                .periods
                                .iter()
                                .position(|q| q.fiscal_year == p.fiscal_year - k as i32 && q.fiscal_period == p.fiscal_period)
                                .map(|x| x as i64)
                                .unwrap_or(-1),
                            "quarter" => t - 3 * k,
                            _ => t - k,
                        }
                    }
                    _ => {
                        let k = match self.arg(args, 1, "n") {
                            None => 1,
                            Some(na) => match &*na.value.kind {
                                ExprKind::Num(d) => d.to_i64().unwrap_or(1),
                                ExprKind::Neg(x) => match &*x.kind {
                                    ExprKind::Num(d) => -d.to_i64().unwrap_or(1),
                                    _ => 1,
                                },
                                _ => 1,
                            },
                        };
                        match f {
                            "prev" => t - k,
                            _ => t + k,
                        }
                    }
                };
                let dflt = self.arg(args, 2, "default").map(|x| x.value.clone());
                self.at_time(&a.value, ctx, v, j, dflt.as_ref())?
            }
            "ytd" | "qtd" | "htd" | "ltm" | "cum" | "rolling" => {
                let a = need(self, 0, "x")?;
                let t = self.time_leaf(ctx)?;
                let cal = self.e.model.calendar();
                let p = &cal.periods[t as usize];
                let from = match f {
                    "ytd" => cal.periods.iter().position(|q| q.fiscal_year == p.fiscal_year).unwrap_or(0) as u32,
                    "qtd" => cal
                        .periods
                        .iter()
                        .position(|q| q.fiscal_year == p.fiscal_year && q.fiscal_quarter == p.fiscal_quarter)
                        .unwrap_or(0) as u32,
                    "htd" => cal
                        .periods
                        .iter()
                        .position(|q| q.fiscal_year == p.fiscal_year && q.fiscal_half == p.fiscal_half)
                        .unwrap_or(0) as u32,
                    "ltm" => {
                        let per_year = cal.periods.iter().filter(|q| q.fiscal_year == p.fiscal_year).count().max(1) as u32;
                        (t + 1).saturating_sub(per_year)
                    }
                    "cum" => self.version(v)?.horizon.0 as u32,
                    _ => {
                        let n = self.arg_num(args, 1, "n", ctx, v)?.and_then(|d| d.to_i64()).unwrap_or(1).max(1) as u32;
                        (t + 1).saturating_sub(n)
                    }
                };
                let s = self.window(&a.value, ctx, v, from.min(t), t)?;
                if f == "rolling" {
                    let kind = self.arg(args, 2, "kind").map(|x| x.value.clone());
                    if let Some(k) = kind
                        && matches!(&*k.kind, ExprKind::Ref(x) if x == "avg")
                    {
                        return div(&s, &Val::Num(Dec::from_i64((t - from.min(t) + 1) as i64)));
                    }
                }
                s
            }
            "opening" => {
                let a = need(self, 0, "x")?;
                let t = self.time_leaf(ctx)? as i64;
                self.at_time(&a.value, ctx, v, t - 1, None)?
            }
            "closing" => {
                let a = need(self, 0, "x")?;
                self.eval(&a.value, ctx, v)?
            }
            "movement" => {
                let a = need(self, 0, "x")?;
                let t = self.time_leaf(ctx)? as i64;
                let cur = self.eval(&a.value, ctx, v)?;
                let s = self.sign;
                self.sign = s.map(|x| -x);
                let p = self.at_time(&a.value, ctx, v, t - 1, None);
                self.sign = s;
                add(&cur, &p?, true)?
            }
            "yearfrac" | "days" | "is_actual" => {
                let t = self.time_leaf(ctx)?;
                let p = self.e.period(t);
                match f {
                    "days" => Val::Num(Dec::from_i64(p.days() as i64)),
                    "is_actual" => Val::Bool(self.version(v)?.actuals_through.is_some_and(|a| (t as usize) <= a)),
                    _ => {
                        let basis = match self.arg(args, 1, "basis").map(|a| &*a.value.kind) {
                            Some(ExprKind::DayCount(s)) => DayCount::parse(s).unwrap_or(DayCount::Act365),
                            _ => self.e.settings.day_count,
                        };
                        Val::Num(yearfrac(p.start, p.end, basis)?)
                    }
                }
            }
            "in_period" => {
                let d = self.arg_val(args, 0, "date", ctx, v)?;
                let t = self.time_leaf(ctx)?;
                let p = self.e.period(t);
                match d {
                    Val::Date(x) => Val::Bool(p.start <= x && x < p.end),
                    _ => Val::Blank,
                }
            }
            "days_overlap" => {
                let a = self.arg_val(args, 0, "start", ctx, v)?;
                let b = self.arg_val(args, 1, "end", ctx, v)?;
                let t = self.time_leaf(ctx)?;
                let p = self.e.period(t);
                match (a, b) {
                    (Val::Date(s), e) => {
                        let e = match e {
                            Val::Date(x) => x,
                            _ => p.end,
                        };
                        let lo = s.max(p.start);
                        let hi = e.min(p.end);
                        Val::Num(Dec::from_i64(lo.days_until(&hi).max(0) as i64))
                    }
                    _ => Val::Blank,
                }
            }
            "period_of" => match self.arg_val(args, 0, "date", ctx, v)? {
                Val::Date(d) => match self.e.model.calendar().period_of(d) {
                    Some(i) => Val::Mem(self.time(), i as u32),
                    None => Val::Blank,
                },
                _ => Val::Blank,
            },
            "abs" | "sign" | "floor" | "ceiling" | "trunc" => match self.arg_num(args, 0, "x", ctx, v)? {
                None => Val::Blank,
                Some(d) => Val::Num(match f {
                    "abs" => d.abs(),
                    "sign" => Dec::from_i64(d.signum() as i64),
                    "floor" => d.round(0, Rounding::Floor)?,
                    "ceiling" => d.round(0, Rounding::Ceiling)?,
                    _ => d.round(0, Rounding::Down)?,
                }),
            },
            "round" | "round_to" => {
                let x = self.arg_num(args, 0, "x", ctx, v)?;
                let mode = match self.arg(args, 2, "mode").map(|a| &*a.value.kind) {
                    Some(ExprKind::Ref(m)) | Some(ExprKind::Str(m)) => {
                        Rounding::parse(m).ok_or_else(|| Error::new(Code::Type, format!("unknown rounding mode {m}")))?
                    }
                    _ => self.e.settings.rounding,
                };
                let Some(x) = x else { return Ok(Val::Blank) };
                let s = self
                    .arg_num(args, 1, if f == "round" { "scale" } else { "step" }, ctx, v)?
                    .ok_or_else(|| Error::new(Code::Type, format!("{f}() needs a scale")))?;
                Val::Num(if f == "round" {
                    x.round(s.to_i64().unwrap_or(0).clamp(0, 38) as u8, mode)?
                } else {
                    x.round_to(&s, mode)?
                })
            }
            "min_of" | "max_of" | "avg_of" | "coalesce" => {
                let s = self.sign.take();
                let mut vals = vec![];
                for a in args {
                    let x = self.eval(&a.value, ctx, v)?;
                    if f == "coalesce" && !x.is_blank() {
                        self.sign = s;
                        return Ok(x);
                    }
                    if !x.is_blank() {
                        vals.push(x);
                    }
                }
                self.sign = s;
                if vals.is_empty() {
                    return Ok(Val::Blank);
                }
                match f {
                    "avg_of" => div(&sum_vals(vals.clone())?, &Val::Num(Dec::from_i64(vals.len() as i64)))?,
                    "min_of" => vals
                        .into_iter()
                        .reduce(|a, b| if cmp_vals(&b, &a) == Some(std::cmp::Ordering::Less) { b } else { a })
                        .expect("non-empty"),
                    "max_of" => vals
                        .into_iter()
                        .reduce(|a, b| if cmp_vals(&b, &a) == Some(std::cmp::Ordering::Greater) { b } else { a })
                        .expect("non-empty"),
                    _ => Val::Blank,
                }
            }
            "clamp" => {
                let x = self.arg_val(args, 0, "x", ctx, v)?;
                let lo = self.arg_val(args, 1, "lo", ctx, v)?;
                let hi = self.arg_val(args, 2, "hi", ctx, v)?;
                if x.is_blank() {
                    return Ok(x);
                }
                let mut r = x;
                if !lo.is_blank() && cmp_vals(&r, &lo) == Some(std::cmp::Ordering::Less) {
                    r = lo;
                }
                if !hi.is_blank() && cmp_vals(&r, &hi) == Some(std::cmp::Ordering::Greater) {
                    r = hi;
                }
                r
            }
            "safe_div" => {
                let s = self.sign.take();
                let a = self.arg_val(args, 0, "a", ctx, v)?;
                let b = self.arg_val(args, 1, "b", ctx, v)?;
                self.sign = s;
                match num(&b)? {
                    Some(d) if !d.is_zero() => div(&a, &b)?,
                    _ => self.arg_val(args, 2, "else", ctx, v)?,
                }
            }
            "percent_change" => {
                let a = self.arg_num(args, 0, "new", ctx, v)?;
                let b = self.arg_num(args, 1, "old", ctx, v)?;
                match (a, b) {
                    (Some(a), Some(b)) if !b.is_zero() => Val::Num(a.sub(&b)?.div(&b)?),
                    _ => Val::Blank,
                }
            }
            "cagr" => {
                let s0 = self.arg_num(args, 0, "start", ctx, v)?;
                let s1 = self.arg_num(args, 1, "end", ctx, v)?;
                let y = self.arg_num(args, 2, "years", ctx, v)?;
                match (s0, s1, y) {
                    (Some(a), Some(b), Some(y)) if a.is_positive() && !y.is_zero() => Val::Num(tr::pow(&b.div(&a)?, &Dec::ONE.div(&y)?)?.sub(&Dec::ONE)?),
                    _ => Val::Blank,
                }
            }
            "pow" | "sqrt" | "exp" | "ln" | "log10" | "mod" => {
                let x = self.arg_num(args, 0, "x", ctx, v)?;
                let y = self.arg_num(args, 1, "y", ctx, v)?;
                let Some(x) = x else { return Ok(Val::Blank) };
                Val::Num(match f {
                    "sqrt" => tr::sqrt(&x)?,
                    "exp" => tr::exp(&x)?,
                    "ln" => tr::ln(&x)?,
                    "log10" => tr::log10(&x)?,
                    "pow" => tr::pow(&x, &y.ok_or_else(|| Error::new(Code::Type, "pow() needs an exponent"))?)?,
                    _ => {
                        let m = y.ok_or_else(|| Error::new(Code::Type, "mod() needs a divisor"))?;
                        let q = x.div_at(&m, 0, Rounding::Floor)?;
                        x.sub(&q.mul(&m)?)?
                    }
                })
            }
            "is_blank" => Val::Bool(self.arg_val(args, 0, "x", ctx, v)?.is_blank()),
            "spread" | "spread_even" | "spread_days" | "allocate" | "round_preserving" => self.distribution(f, args, ctx, v)?,
            "fx" => self.fx_call(args, ctx, v)?,
            "pmt" | "ipmt" | "ppmt" => {
                let rate = self.arg_num(args, 0, "rate", ctx, v)?;
                let (per, base) = if f == "pmt" { (None, 1) } else { (self.arg_num(args, 1, "per", ctx, v)?, 2) };
                let nper = self.arg_num(args, base, "nper", ctx, v)?;
                let pv = self.arg_num(args, base + 1, "pv", ctx, v)?;
                let fv = self.arg_num(args, base + 2, "fv", ctx, v)?.unwrap_or(Dec::ZERO);
                let ty = self.arg_num(args, base + 3, "type", ctx, v)?.unwrap_or(Dec::ZERO);
                let (Some(r), Some(n), Some(pv)) = (rate, nper, pv) else {
                    return Ok(Val::Blank);
                };
                let p = crate::finance::pmt(&r, &n, &pv, &fv, &ty)?;
                Val::Num(match f {
                    "pmt" => p,
                    _ => {
                        let per = per.ok_or_else(|| Error::new(Code::Type, format!("{f}() needs per")))?;
                        let i = crate::finance::ipmt(&r, &per, &n, &pv, &fv, &ty)?;
                        if f == "ipmt" { i } else { p.sub(&i)? }
                    }
                })
            }
            "npv" | "irr" => {
                let a = need(self, if f == "npv" { 1 } else { 0 }, "flows")?;
                let s = self.sign.take();
                let flows: Vec<Dec> = self.agg_values(&a, ctx, v)?.iter().map(|x| x.num().copied().unwrap_or(Dec::ZERO)).collect();
                self.sign = s;
                if f == "npv" {
                    let r = self
                        .arg_num(args, 0, "rate", ctx, v)?
                        .ok_or_else(|| Error::new(Code::Type, "npv() needs a rate"))?;
                    Val::Num(crate::finance::npv(&r, &flows)?)
                } else {
                    let guess = self.arg_num(args, 1, "guess", ctx, v)?;
                    Val::Num(crate::finance::irr(&flows, guess)?)
                }
            }
            "xnpv" | "xirr" => {
                // xnpv(rate, flows over Time, dates?) and xirr(flows over Time, dates?, guess?).
                // Without dates, each flow is dated the last day of its period.
                let (fi, di) = if f == "xnpv" { (1, 2) } else { (0, 1) };
                let a = need(self, fi, "flows")?;
                let s = self.sign.take();
                let flows: Vec<Dec> = self.agg_values(&a, ctx, v)?.iter().map(|x| x.num().copied().unwrap_or(Dec::ZERO)).collect();
                let dates: Vec<Date> = match self.arg(args, di, "dates").cloned() {
                    Some(d) => self
                        .agg_values(&d, ctx, v)?
                        .iter()
                        .map(|x| match x {
                            Val::Date(d) => Ok(*d),
                            _ => Err(Error::new(Code::Type, format!("{f}() dates must be dates"))),
                        })
                        .collect::<Result<_>>()?,
                    None => {
                        let t = self.time();
                        self.scope_leaves(t, v)?.iter().map(|i| self.e.period(*i).end.add_days(-1)).collect()
                    }
                };
                self.sign = s;
                if f == "xnpv" {
                    let r = self
                        .arg_num(args, 0, "rate", ctx, v)?
                        .ok_or_else(|| Error::new(Code::Type, "xnpv() needs a rate"))?;
                    Val::Num(crate::finance::xnpv(&r, &flows, &dates)?)
                } else {
                    let guess = self.arg_num(args, 2, "guess", ctx, v)?;
                    Val::Num(crate::finance::xirr(&flows, &dates, guess)?)
                }
            }
            "accrue" => {
                let b = self.arg_num(args, 0, "balance", ctx, v)?;
                let r = self.arg_num(args, 1, "annual_rate", ctx, v)?;
                let t = self.time_leaf(ctx)?;
                let p = self.e.period(t);
                let basis = match self.arg(args, 2, "basis").map(|a| &*a.value.kind) {
                    Some(ExprKind::DayCount(s)) => DayCount::parse(s).unwrap_or(DayCount::Act365),
                    _ => self.e.settings.day_count,
                };
                match (b, r) {
                    (Some(b), Some(r)) => Val::Num(b.mul(&r)?.mul(&yearfrac(p.start, p.end, basis)?)?),
                    _ => Val::Blank,
                }
            }
            "collections_dso" | "payments_dpo" | "inventory_dio" | "deferred_billing" => self.wc_driver(f, args, ctx, v)?,
            "depreciate" => {
                let cost = self.arg_num(args, 0, "cost", ctx, v)?;
                let life = self.arg_num(args, 1, "life", ctx, v)?;
                let salvage = self.arg_num(args, 3, "salvage", ctx, v)?.unwrap_or(Dec::ZERO);
                let start = self.arg_val(args, 4, "start", ctx, v)?;
                let declining = matches!(self.arg(args, 2, "method").map(|a| &*a.value.kind), Some(ExprKind::Ref(m)) if m == "declining");
                let t = self.time_leaf(ctx)?;
                let (Some(cost), Some(life), Val::Date(start)) = (cost, life, start) else {
                    return Ok(Val::Blank);
                };
                let cal = self.e.model.calendar();
                let Some(s) = cal.period_of(start) else { return Ok(Val::Blank) };
                let ppy = cal.periods.iter().filter(|q| q.fiscal_year == cal.periods[s].fiscal_year).count().max(1) as i64;
                let n = life.mul(&Dec::from_i64(ppy))?.round(0, Rounding::HalfAway)?.to_i64().unwrap_or(0);
                let k = t as i64 - s as i64;
                if k < 0 || k >= n || n == 0 {
                    return Ok(Val::Blank);
                }
                Val::Num(crate::finance::depreciation(&cost, &salvage, n, k, declining)?)
            }
            "concat" => {
                let mut s = String::new();
                for a in args {
                    let x = self.eval(&a.value, ctx, v)?;
                    s.push_str(&self.e.display_val(&x));
                }
                Val::text(&s)
            }
            "upper" | "lower" => match self.arg_val(args, 0, "x", ctx, v)? {
                Val::Text(s) => Val::text(&if f == "upper" { s.to_uppercase() } else { s.to_lowercase() }),
                o => o,
            },
            "starts_with" | "contains" => {
                let a = self.arg_val(args, 0, "x", ctx, v)?;
                let b = self.arg_val(args, 1, "y", ctx, v)?;
                let (a, b) = (self.e.display_val(&a), self.e.display_val(&b));
                Val::Bool(if f == "starts_with" { a.starts_with(&b) } else { a.contains(&b) })
            }
            "key" | "name" | "label" => match self.arg_val(args, 0, "m", ctx, v)? {
                Val::Mem(d, i) => {
                    let m = &self.e.data.dims[d as usize].members[i as usize];
                    Val::text(if f == "key" { &m.key } else { &m.name })
                }
                o => o,
            },
            "is_member" => {
                let x = self.arg_val(args, 0, "x", ctx, v)?;
                Val::Bool(matches!(x, Val::Mem(..)))
            }
            "lookup" | "exists" => {
                let r = match self.arg(args, 0, "relation").map(|a| &*a.value.kind) {
                    Some(ExprKind::Ref(r)) => r.clone(),
                    _ => return Err(Error::new(Code::Type, format!("{f}() needs a relation"))),
                };
                let at = self.arg_val(args, 2, "at", ctx, v)?;
                let rows = self.e.relation_rows(&r, ctx, &at)?;
                if f == "exists" {
                    Val::Bool(!rows.is_empty())
                } else {
                    let attr = match self.arg(args, 1, "attribute").map(|a| &*a.value.kind) {
                        Some(ExprKind::Ref(a)) | Some(ExprKind::Str(a)) => a.clone(),
                        _ => return Err(Error::new(Code::Type, "lookup() needs an attribute name")),
                    };
                    match rows.len() {
                        0 => Val::Blank,
                        1 => rows[0].get(&attr).cloned().unwrap_or(Val::Blank),
                        n => return Err(Error::new(Code::Lookup, format!("lookup({r}, {attr}) matched {n} rows"))),
                    }
                }
            }
            "convert" => {
                let x = self.arg_num(args, 0, "x", ctx, v)?;
                let to = match self.arg(args, 1, "to").map(|a| &*a.value.kind) {
                    Some(ExprKind::Ref(u)) => u.clone(),
                    _ => return Err(Error::new(Code::Type, "convert() needs to: unit")),
                };
                let Some(x) = x else { return Ok(Val::Blank) };
                // `unit day = 8 hour`: converting hours to days divides by 8.
                let factor = self.e.unit_factor(&to)?;
                Val::Num(x.div(&factor)?)
            }
            "rank" | "top" => {
                let a = need(self, 0, "x")?;
                let me = self.eval(&a.value, ctx, v)?;
                let s = self.sign.take();
                let all = self.agg_values(&a, ctx, v)?;
                self.sign = s;
                let Some(m) = me.num().copied() else { return Ok(Val::Blank) };
                let higher = all.iter().filter(|x| x.num().is_some_and(|d| *d > m)).count() as i64;
                if f == "rank" {
                    Val::Num(Dec::from_i64(higher + 1))
                } else {
                    let n = self.arg_num(args, 1, "n", ctx, v)?.and_then(|d| d.to_i64()).unwrap_or(1);
                    Val::Bool(higher < n)
                }
            }
            _ => {
                let fd = self
                    .e
                    .model
                    .fns
                    .get(f)
                    .cloned()
                    .ok_or_else(|| Error::new(Code::Name, format!("unknown function {f}")))?;
                // Call by name (spec 05 §4.9): evaluate the body with the arguments
                // substituted, so `prev(p)` in a body reads the argument a period earlier.
                // The inlined expression is built once per call site.
                let key = call_key(f, args);
                let body = match self.inlined.get(&key) {
                    Some(b) => b.clone(),
                    None => {
                        let b = Arc::new(ftern_lang::inline::inline_call(&fd, args)?);
                        self.inlined.insert(key, b.clone());
                        b
                    }
                };
                self.eval(&body, ctx, v)?
            }
        })
    }

    /// spread / allocate / round_preserving: compute the whole vector along the target
    /// dimension once per context and pick the current member (largest remainder).
    fn distribution(&mut self, f: &str, args: &[Arg], ctx: &Ctx, v: &str) -> Result<Val> {
        let target_name = match f {
            "allocate" => "to",
            "round_preserving" => "",
            _ => "over",
        };
        let dim = if f == "round_preserving" {
            let a = self
                .arg(args, 0, "x")
                .ok_or_else(|| Error::new(Code::Type, "round_preserving() needs x over D"))?;
            a.over
                .as_ref()
                .and_then(|o| o.first())
                .map(|d| d.dim.clone())
                .ok_or_else(|| Error::new(Code::Type, "round_preserving(x over D, scale)"))?
        } else {
            match self.arg(args, 99, target_name).map(|a| &*a.value.kind) {
                Some(ExprKind::Ref(d)) => d.clone(),
                _ => return Err(Error::new(Code::Type, format!("{f}() needs `{target_name}: Dim`"))),
            }
        };
        let d = self
            .e
            .data
            .dim_id(&dim)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dim}")))?;
        let here = match ctx.get(d) {
            Some(Bind::Leaf(i)) => *i,
            _ => return Err(Error::new(Code::Shape, format!("{f}(): {dim} must be a single member here"))),
        };
        let base = ctx.without(d);
        let key = (call_key(f, args), v.to_string(), base.clone());
        if !self.dist_memo.contains_key(&key) {
            let s = self.sign.take();
            let leaves: Vec<u32> = {
                let mut ls = self.scope_leaves(d, v)?;
                let ko = &self.e.data.dims[d as usize].key_order;
                if !self.e.data.dims[d as usize].is_time {
                    let pos: HashMap<u32, usize> = ko.iter().enumerate().map(|(p, x)| (*x, p)).collect();
                    ls.sort_by_key(|x| pos.get(x).copied().unwrap_or(0));
                }
                ls
            };
            let out: Vec<(u32, Val)> = if f == "round_preserving" {
                let a = self.arg(args, 0, "x").expect("x").clone();
                let scale = self.arg_num(args, 1, "scale", ctx, v)?.and_then(|x| x.to_i64()).unwrap_or(2).clamp(0, 38) as u8;
                let mut vals = vec![];
                for l in &leaves {
                    vals.push(num(&self.eval(&a.value, &base.with(d, Bind::Leaf(*l)), v)?)?.unwrap_or(Dec::ZERO));
                }
                let r = round_preserving(&vals, scale, self.e.settings.rounding)?;
                leaves.iter().copied().zip(r.into_iter().map(Val::Num)).collect()
            } else {
                let total_e = self
                    .arg(args, 0, "total")
                    .or_else(|| self.arg(args, 0, "pool"))
                    .ok_or_else(|| Error::new(Code::Type, format!("{f}() needs a total")))?
                    .value
                    .clone();
                let total = self.eval(&total_e, &base, v)?;
                let Some(total) = num(&total)? else {
                    self.sign = s;
                    self.dist_memo.insert(key.clone(), leaves.iter().map(|l| (*l, Val::Blank)).collect());
                    return Ok(Val::Blank);
                };
                let mut weights = vec![];
                for l in &leaves {
                    let w = match f {
                        "spread_even" => Dec::ONE,
                        "spread_days" => Dec::from_i64(self.e.period(*l).days() as i64),
                        _ => {
                            let we = self
                                .arg(args, 99, "by")
                                .ok_or_else(|| Error::new(Code::Type, format!("{f}() needs by:")))?
                                .value
                                .clone();
                            num(&self.eval(&we, &base.with(d, Bind::Leaf(*l)), v)?)?.unwrap_or(Dec::ZERO)
                        }
                    };
                    weights.push(w);
                }
                if f == "spread" {
                    let sum = weights.iter().try_fold(Dec::ZERO, |a, b| a.add(b))?;
                    if sum.sub(&Dec::ONE)?.abs() > Dec::new(1, 12)? {
                        return Err(Error::new(Code::Weights, format!("spread() weights sum to {sum}, not 1"))
                            .fix("Normalize the curve, or use allocate() which normalizes weights."));
                    }
                }
                let parts = distribute(&total, &weights, total.scale())?;
                leaves.iter().copied().zip(parts.into_iter().map(Val::Num)).collect()
            };
            self.sign = s;
            self.dist_memo.insert(key.clone(), out);
        }
        Ok(self.dist_memo[&key].iter().find(|(l, _)| *l == here).map(|x| x.1.clone()).unwrap_or(Val::Blank))
    }

    fn fx_call(&mut self, args: &[Arg], ctx: &Ctx, v: &str) -> Result<Val> {
        let a = self.arg(args, 0, "x").ok_or_else(|| Error::new(Code::Type, "fx() needs x"))?.clone();
        let x = self.eval(&a.value, ctx, v)?;
        let Some(amount) = num(&x)? else { return Ok(Val::Blank) };
        let to = match self.arg(args, 99, "to").map(|a| &*a.value.kind) {
            Some(ExprKind::Ref(c)) | Some(ExprKind::Str(c)) => c.clone(),
            _ => return Err(Error::new(Code::Type, "fx() needs to: CCY")),
        };
        let rate_type = match self.arg(args, 99, "rate").map(|a| &*a.value.kind) {
            Some(ExprKind::Ref(r)) | Some(ExprKind::Str(r)) => r.clone(),
            _ => "closing".to_string(),
        };
        let from = self.ccy_of(&a.value, ctx)?;
        let on = match self.arg_val(args, 99, "on", ctx, v)? {
            Val::Date(d) => d,
            _ => {
                let t = self.time_leaf(ctx)?;
                let p = self.e.period(t);
                if rate_type == "closing" { p.end.add_days(-1) } else { p.start }
            }
        };
        let (out, _) = self.e.rates.convert(&amount, &from, &to, &rate_type, on)?;
        Ok(Val::Num(out))
    }

    /// The currency of a money expression at a context.
    pub fn ccy_of(&self, e: &Expr, ctx: &Ctx) -> Result<String> {
        let ty = ftern_lang::check::type_of(&self.e.model, e)?;
        match ty.vt {
            VT::Num { ccy: Some(Ccy::Static(c)), .. } => Ok(c),
            VT::Num {
                ccy: Some(Ccy::Dep(dn, attr)), ..
            } => {
                let d = self
                    .e
                    .data
                    .dim_id(&dn)
                    .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dn}")))?;
                match ctx.get(d) {
                    Some(Bind::Leaf(i)) => match self.e.member_attr(d, *i, &attr)? {
                        Val::Text(c) => Ok(c.to_string()),
                        _ => Err(Error::new(Code::Currency, format!("{dn} member has no {attr}"))),
                    },
                    _ => Err(Error::new(
                        Code::Currency,
                        format!("the currency depends on {dn}, which is not a single member here"),
                    )),
                }
            }
            other => Err(Error::new(Code::Type, format!("fx() converts money, not {other}"))),
        }
    }
}

pub fn cartesian(lists: &[Vec<u32>]) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = vec![vec![]];
    for l in lists {
        let mut next = Vec::with_capacity(out.len() * l.len());
        for prefix in &out {
            for x in l {
                let mut p = prefix.clone();
                p.push(*x);
                next.push(p);
            }
        }
        out = next;
    }
    out
}

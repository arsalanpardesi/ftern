//! Dirty slices (spec 06 §6): which cells of which nodes an input write can change.
//!
//! A slice is one selection per dimension of a node's shape: every member, a set of members
//! (leaf or level-value indices), or, along time, every period from one on. A write to input
//! cells defines the input's slice; it propagates along dependency edges:
//! - a read at the same cell (or through a leaf/level mapping) keeps the members;
//! - a read across a dimension (broadcast, aggregation, selection, distribution) widens that
//!   dimension to every member;
//! - a backward shift or window dirties every later period from the earliest touched one;
//!   a forward shift dirties every period.
//!
//! Each edge is classified once, by walking the consumer's formula. Anything the walk does
//! not recognize, temporal components, solve blocks and domains that read nodes widen to the
//! whole node, which is always correct: a slice only ever over-approximates.

use crate::engine::Engine;
use crate::eval::Coord;
use crate::value::DimId;
use ftern_lang::ast::{Domain, Expr, ExprKind};
use ftern_lang::check::NodeKind;
use std::collections::{BTreeMap, BTreeSet};

/// The dirty members of one dimension of a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sel {
    All,
    Set(BTreeSet<u32>),
    /// Every index from this one on (time).
    From(u32),
}

impl Sel {
    pub fn contains(&self, i: u32) -> bool {
        match self {
            Sel::All => true,
            Sel::Set(s) => s.contains(&i),
            Sel::From(t) => i >= *t,
        }
    }
    fn union(&self, o: &Sel) -> Sel {
        match (self, o) {
            (Sel::All, _) | (_, Sel::All) => Sel::All,
            (Sel::Set(a), Sel::Set(b)) => Sel::Set(a.union(b).copied().collect()),
            (Sel::From(a), Sel::From(b)) => Sel::From(*a.min(b)),
            (Sel::From(a), Sel::Set(s)) | (Sel::Set(s), Sel::From(a)) => Sel::From(s.iter().copied().min().map_or(*a, |m| m.min(*a))),
        }
    }
    fn onward(&self) -> Sel {
        match self {
            Sel::All => Sel::All,
            Sel::From(t) => Sel::From(*t),
            Sel::Set(s) => s.iter().copied().min().map_or(Sel::Set(BTreeSet::new()), Sel::From),
        }
    }
    fn is_empty(&self) -> bool {
        matches!(self, Sel::Set(s) if s.is_empty())
    }
}

/// A dirty slice of one node: a selection per dimension of its shape, in shape order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice(pub Vec<Sel>);

impl Slice {
    pub fn whole(n: usize) -> Slice {
        Slice(vec![Sel::All; n])
    }
    pub fn is_whole(&self) -> bool {
        self.0.iter().all(|s| *s == Sel::All)
    }
    pub fn is_empty(&self) -> bool {
        self.0.iter().any(Sel::is_empty)
    }
    pub fn contains(&self, c: &Coord) -> bool {
        self.0.iter().zip(c).all(|(s, i)| s.contains(*i))
    }
    pub fn union(&self, o: &Slice) -> Slice {
        if self.is_empty() {
            return o.clone();
        }
        if o.is_empty() {
            return self.clone();
        }
        Slice(self.0.iter().zip(&o.0).map(|(a, b)| a.union(b)).collect())
    }
    /// The slice of the cells `coords`: the members each dimension touches.
    pub fn of_coords(n: usize, coords: &[Coord]) -> Slice {
        let mut sets = vec![BTreeSet::new(); n];
        for c in coords {
            for (j, i) in c.iter().enumerate() {
                sets[j].insert(*i);
            }
        }
        Slice(sets.into_iter().map(Sel::Set).collect())
    }
    /// Every period from the earliest dirty one, along dimension `t`.
    pub fn later(&self, t: usize) -> Slice {
        let mut s = self.clone();
        s.0[t] = s.0[t].onward();
        s
    }
}

/// How a consumer dimension depends on the producer.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DimMap {
    All,
    /// The producer's dimension at this position, the same grain.
    Same(usize),
    /// The producer is at leaf grain, the consumer at this level.
    ToLevel(usize, String),
    /// The producer is at this level, the consumer at leaf grain.
    ToLeaves(usize, String),
}

/// How one edge maps a producer's slice to the consumer's.
#[derive(Clone, Debug)]
pub(crate) struct Edge {
    whole: bool,
    dims: Vec<DimMap>,
    /// Time position in the consumer, when it is a leaf dimension.
    time: Option<usize>,
    back: bool,
    fwd: bool,
}

#[derive(Default, Clone)]
struct Flags {
    agg: BTreeSet<DimId>,
    /// Dimensions the context binds (at first, the consumer's own): an aggregate over one of
    /// them reads only the bound member (native `agg_targets`), so it does not widen.
    bound: BTreeSet<DimId>,
    back: bool,
    fwd: bool,
}

#[derive(Default)]
struct Found {
    agg: BTreeSet<DimId>,
    back: bool,
    fwd: bool,
    opaque: bool,
    seen: bool,
}

fn walk(e: &Engine, x: &Expr, p: &str, f: &Flags, out: &mut Found, depth: u32) {
    if depth > 64 || out.opaque {
        out.opaque = true;
        return;
    }
    let d = depth + 1;
    let sub = |y: &Expr, out: &mut Found| walk(e, y, p, f, out, d);
    match &*x.kind {
        ExprKind::Ref(n) => {
            if n == p {
                out.seen = true;
                out.agg.extend(f.agg.iter().copied());
                out.back |= f.back;
                out.fwd |= f.fwd;
            } else if let Some(ni) = e.model.nodes.get(n)
                && ni.is_metric()
                && let Some(y) = ni.expr()
            {
                walk(e, y, p, f, out, d);
            }
        }
        ExprKind::Attr(b, _) | ExprKind::Neg(b) | ExprKind::Not(b) => sub(b, out),
        ExprKind::IsBlank { e: y, .. } => sub(y, out),
        ExprKind::In { e: y, list } => {
            sub(y, out);
            for i in list {
                sub(i, out);
            }
        }
        ExprKind::List(l) => {
            for i in l {
                sub(i, out);
            }
        }
        ExprKind::Bin(_, a, b) => {
            sub(a, out);
            sub(b, out);
        }
        ExprKind::If { arms, else_, .. } => {
            for (c, y) in arms {
                sub(c, out);
                sub(y, out);
            }
            sub(else_, out);
        }
        ExprKind::Let { binds, body } => {
            for (_, y) in binds {
                sub(y, out);
            }
            sub(body, out);
        }
        ExprKind::Index { base, sels, .. } => {
            let mut g = f.clone();
            for s in sels {
                if s.dim.as_deref() == Some("Version") {
                    continue;
                }
                let dim = s.dim.as_ref().and_then(|dn| e.data.dim_id(dn));
                // `Time - k` / `Time + k`.
                if let (Some(dd), ExprKind::Bin(op @ (ftern_lang::ast::BinOp::Add | ftern_lang::ast::BinOp::Sub), l, _)) = (dim, &*s.value.kind)
                    && matches!(&*l.kind, ExprKind::Ref(z) if Some(z) == s.dim.as_ref())
                    && dd == e.time_id
                {
                    if *op == ftern_lang::ast::BinOp::Sub {
                        g.back = true;
                    } else {
                        g.fwd = true;
                    }
                    continue;
                }
                if s.is_in {
                    // Keeps the dimension: blank outside the list.
                    continue;
                }
                match dim {
                    Some(dd) => {
                        g.agg.insert(dd);
                        g.bound.insert(dd);
                    }
                    None => {
                        out.opaque = true;
                        return;
                    }
                }
                sub(&s.value, out);
            }
            walk(e, base, p, &g, out, d);
        }
        ExprKind::Call { name, args } => {
            if let Some(fd) = e.model.fns.get(name)
                && !builtin(name)
            {
                match ftern_lang::inline::inline_call(fd, args) {
                    Ok(b) => walk(e, &b, p, f, out, d),
                    Err(_) => out.opaque = true,
                }
                return;
            }
            let mut g = f.clone();
            match name.as_str() {
                "sum" | "agg" | "avg" | "min" | "max" | "count" | "count_distinct" | "first" | "last" | "median" | "percentile" | "wavg" | "rank" | "top" => {
                    for a in args {
                        for dr in a.over.iter().flatten().chain(a.by.iter().flatten()) {
                            let Some(dd) = e.data.dim_id(&dr.dim) else {
                                out.opaque = true;
                                return;
                            };
                            let attribute = dr.level.as_ref().is_some_and(|l| !e.model.dims[&dr.dim].levels.contains_key(l));
                            if dr.via.is_some() || attribute || !f.bound.contains(&dd) {
                                g.agg.insert(dd);
                                g.bound.insert(dd);
                            }
                        }
                    }
                }
                "total" => {
                    for dd in 0..e.data.dims.len() as DimId {
                        if dd != e.time_id {
                            g.agg.insert(dd);
                        }
                    }
                }
                "prev" | "ago" | "opening" | "movement" | "ytd" | "qtd" | "htd" | "ltm" | "cum" | "rolling" | "collections_dso" | "payments_dpo"
                | "inventory_dio" | "deferred_billing" | "accrue" | "depreciate" => g.back = true,
                "next" | "shift" => {
                    g.back = true;
                    g.fwd = true;
                }
                "spread" | "spread_even" | "spread_days" | "allocate" | "round_preserving" | "irr" | "xirr" | "npv" | "xnpv" | "pmt" | "ipmt" | "ppmt" => {
                    out.opaque = true;
                    return;
                }
                n if builtin(n) => {}
                _ => {
                    out.opaque = true;
                    return;
                }
            }
            for a in args {
                walk(e, &a.value, p, &g, out, d);
            }
        }
        _ => {}
    }
}

fn builtin(f: &str) -> bool {
    matches!(
        f,
        "sum"
            | "agg"
            | "avg"
            | "min"
            | "max"
            | "count"
            | "count_distinct"
            | "first"
            | "last"
            | "median"
            | "percentile"
            | "wavg"
            | "total"
            | "prev"
            | "next"
            | "shift"
            | "ago"
            | "ytd"
            | "qtd"
            | "htd"
            | "ltm"
            | "cum"
            | "rolling"
            | "opening"
            | "closing"
            | "movement"
            | "yearfrac"
            | "days"
            | "is_actual"
            | "in_period"
            | "days_overlap"
            | "period_of"
            | "abs"
            | "sign"
            | "floor"
            | "ceiling"
            | "trunc"
            | "round"
            | "round_to"
            | "min_of"
            | "max_of"
            | "avg_of"
            | "coalesce"
            | "clamp"
            | "safe_div"
            | "percent_change"
            | "cagr"
            | "pow"
            | "sqrt"
            | "exp"
            | "ln"
            | "log10"
            | "mod"
            | "is_blank"
            | "spread"
            | "spread_even"
            | "spread_days"
            | "allocate"
            | "round_preserving"
            | "fx"
            | "pmt"
            | "ipmt"
            | "ppmt"
            | "npv"
            | "xnpv"
            | "irr"
            | "xirr"
            | "accrue"
            | "depreciate"
            | "concat"
            | "key"
            | "name"
            | "is_member"
            | "lookup"
            | "exists"
            | "convert"
            | "rank"
            | "top"
            | "collections_dso"
            | "payments_dpo"
            | "inventory_dio"
            | "deferred_billing"
    )
}

/// Classify the edge from producer `p` to consumer `c`.
pub(crate) fn edge(e: &Engine, c: &str, p: &str) -> Edge {
    let cdims = e.shape_dims(c);
    let whole = Edge {
        whole: true,
        dims: vec![],
        time: None,
        back: false,
        fwd: false,
    };
    let Some(ni) = e.model.nodes.get(c) else { return whole };
    let (expr, domain) = match &ni.kind {
        NodeKind::Measure(m) => (&m.expr, &m.domain),
        _ => return whole,
    };
    if e.model.solve_of.contains_key(c) || !matches!(domain, Domain::Dense | Domain::Within(_)) {
        return whole;
    }
    let mut found = Found::default();
    let flags = Flags {
        bound: cdims.iter().map(|(d, _)| *d).collect(),
        ..Flags::default()
    };
    walk(e, expr, p, &flags, &mut found, 0);
    if found.opaque || !found.seen {
        return whole;
    }
    let pdims = e.shape_dims(p);
    let mut dims = vec![];
    for (cd, cl) in &cdims {
        if found.agg.contains(cd) {
            dims.push(DimMap::All);
            continue;
        }
        dims.push(match pdims.iter().position(|(pd, _)| pd == cd) {
            None => DimMap::All,
            Some(j) => match (&pdims[j].1, cl) {
                (a, b) if a == b => DimMap::Same(j),
                (None, Some(l)) => DimMap::ToLevel(j, l.clone()),
                (Some(l), None) => DimMap::ToLeaves(j, l.clone()),
                _ => DimMap::All,
            },
        });
    }
    let time = cdims.iter().position(|(d, l)| *d == e.time_id && l.is_none());
    Edge {
        whole: false,
        dims,
        time,
        back: found.back,
        fwd: found.fwd,
    }
}

/// Map a producer's slice through an edge to the consumer's.
pub(crate) fn map(e: &Engine, c: &str, ed: &Edge, ps: &Slice) -> Slice {
    let cdims = e.shape_dims(c);
    if ed.whole {
        return Slice::whole(cdims.len());
    }
    let mut out = vec![];
    for (i, m) in ed.dims.iter().enumerate() {
        let d = cdims[i].0 as usize;
        out.push(match m {
            DimMap::All => Sel::All,
            DimMap::Same(j) => ps.0[*j].clone(),
            DimMap::ToLevel(j, l) => match &ps.0[*j] {
                Sel::Set(s) => {
                    let lv = &e.data.dims[d].levels[l];
                    Sel::Set(s.iter().map(|x| lv.of_leaf[*x as usize]).collect())
                }
                _ => Sel::All,
            },
            DimMap::ToLeaves(j, l) => match &ps.0[*j] {
                Sel::Set(s) => {
                    let lv = &e.data.dims[d].levels[l];
                    Sel::Set(s.iter().flat_map(|x| lv.leaves[*x as usize].iter().copied()).collect())
                }
                _ => Sel::All,
            },
        });
    }
    if let Some(t) = ed.time {
        if ed.fwd {
            out[t] = Sel::All;
        } else if ed.back {
            out[t] = out[t].onward();
        }
    }
    Slice(out)
}

impl Engine {
    /// The dirty slice of every node a write to `cells` of `input` can change (06 §6), in
    /// node order. Temporal components (cycles through other nodes) are dirtied whole.
    pub fn dirty_slices(&self, input: &str, cells: &[Coord]) -> BTreeMap<String, Slice> {
        let mut out: BTreeMap<String, Slice> = BTreeMap::new();
        out.insert(input.to_string(), Slice::of_coords(self.shape_dims(input).len(), cells));
        let reach = self.downstream_of(input);
        let cyc: BTreeSet<&String> = reach.iter().filter(|n| self.in_component(n)).collect();
        for n in &self.model.node_order {
            if n == input || !reach.contains(n) {
                continue;
            }
            let nd = self.shape_dims(n).len();
            let ni = &self.model.nodes[n];
            let mut s: Option<Slice> = None;
            if cyc.contains(n) {
                s = Some(Slice::whole(nd));
            } else {
                for dep in &ni.deps {
                    if dep.node == *n {
                        continue;
                    }
                    let Some(ps) = out.get(&dep.node) else { continue };
                    let m = map(self, n, &self.edge_cached(n, &dep.node), ps);
                    s = Some(match s {
                        Some(x) => x.union(&m),
                        None => m,
                    });
                }
                // A node that reads itself earlier in time (an accumulator): later periods too.
                if let Some(x) = &s
                    && ni.deps.iter().any(|d| d.node == *n)
                {
                    let t = self.shape_dims(n).iter().position(|(d, l)| *d == self.time_id && l.is_none());
                    s = Some(match t {
                        Some(t) => x.later(t),
                        None => Slice::whole(nd),
                    });
                }
            }
            // Anything downstream that no edge reached (metrics, defaults): whole.
            out.insert(n.clone(), s.unwrap_or_else(|| Slice::whole(nd)));
        }
        out
    }

    fn edge_cached(&self, c: &str, p: &str) -> Edge {
        let key = (c.to_string(), p.to_string());
        if let Some(x) = self.edges.borrow().get(&key) {
            return x.clone();
        }
        let x = edge(self, c, p);
        self.edges.borrow_mut().insert(key, x.clone());
        x
    }

    /// Is the node on a dependency cycle through other nodes (a temporal component or a solve
    /// block, 06 §4)?
    pub(crate) fn in_component(&self, node: &str) -> bool {
        if self.model.solve_of.contains_key(node) {
            return true;
        }
        let deps = |n: &str| -> Vec<String> {
            self.model
                .nodes
                .get(n)
                .map(|ni| ni.deps.iter().map(|d| d.node.clone()).collect())
                .unwrap_or_default()
        };
        let mut stack: Vec<String> = deps(node).into_iter().filter(|d| d != node).collect();
        let mut seen = BTreeSet::new();
        while let Some(d) = stack.pop() {
            if d == node {
                return true;
            }
            if seen.insert(d.clone()) {
                stack.extend(deps(&d));
            }
        }
        false
    }

    /// Drop exactly what a write to `cells` of `input` (stored under `vkey`) can change: the
    /// dirty slice of every downstream node in every version (06 §6). Native caches lose only
    /// their dirty cells; SQL nodes recompute only their dirty rows when next needed.
    pub fn invalidate_cells(&self, input: &str, vkey: &str, cells: &[Coord]) {
        if cells.is_empty() {
            return;
        }
        let slices = self.dirty_slices(input, cells);
        {
            let mut complete = self.complete.borrow_mut();
            complete.retain(|(n, _), st| match slices.get(n) {
                None => true,
                Some(s) if s.is_whole() => false,
                Some(s) => {
                    *st = Some(match st.take() {
                        Some(old) => old.union(s),
                        None => s.clone(),
                    });
                    true
                }
            });
        }
        {
            let mut cache = self.cache.borrow_mut();
            cache.retain(|(n, _), m| match slices.get(n) {
                None => true,
                Some(s) if s.is_whole() => false,
                Some(s) => {
                    m.retain(|c, _| !s.contains(c));
                    true
                }
            });
        }
        if let Some(p) = &self.pushdown {
            p.drop_slices(self, &slices, input, vkey, cells);
        }
    }
}

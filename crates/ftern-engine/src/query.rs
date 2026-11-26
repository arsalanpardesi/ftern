//! Queries (spec 05 §11) and cell explanations (spec 13 §2.1).

use crate::engine::Engine;
use crate::eval::{Bind, Cache, Ctx, Eval, TraceRef, cartesian};
use crate::value::{DimId, Val};
use ftern_lang::ast::{BinOp, Expr, ExprKind, TypeExpr};
use ftern_lang::check::type_of;
use ftern_lang::print::expr_text;
use ftern_lang::types::Ty;
use ftern_types::{Code, Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct QRow {
    pub version: String,
    pub keys: Vec<String>,
    pub vals: Vec<Val>,
    /// Context of the row (for currency display of dependent-currency values).
    pub ctx: Ctx,
}

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub dims: Vec<String>,
    pub exprs: Vec<String>,
    pub types: Vec<Ty>,
    pub rows: Vec<QRow>,
}

/// Per-dimension member restrictions from a query filter.
type Restrictions = BTreeMap<DimId, BTreeSet<u32>>;

enum Grain {
    Leaf(DimId),
    Level(DimId, String),
    /// group leaves of `dim` by a member-valued attribute
    Attr(DimId, String, DimId),
}

impl Engine {
    pub fn default_version(&self) -> Option<String> {
        self.model
            .version_order
            .iter()
            .find(|v| self.versions[*v].kind != "actual")
            .or(self.model.version_order.first())
            .cloned()
    }

    pub fn query(&self, text: &str, versions: &[String]) -> Result<QueryResult> {
        let q = ftern_lang::parse_query(text)?;
        let mut types = vec![];
        for (_, e) in &q.exprs {
            types.push(type_of(&self.model, e)?);
        }
        let vs: Vec<String> = if !q.versions.is_empty() {
            q.versions.clone()
        } else if !versions.is_empty() {
            versions.to_vec()
        } else {
            self.default_version().into_iter().collect()
        };
        for v in &vs {
            if !self.versions.contains_key(v) {
                return Err(Error::new(Code::Name, format!("unknown version {v}")));
            }
        }
        let mut grains = vec![];
        let mut dims_out = vec![];
        for d in &q.by {
            let id = self
                .data
                .dim_id(&d.dim)
                .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {}", d.dim)))?;
            let di = &self.model.dims[&d.dim];
            match &d.level {
                None => {
                    grains.push(Grain::Leaf(id));
                    dims_out.push(d.dim.clone());
                }
                Some(l) if di.levels.contains_key(l) => {
                    grains.push(Grain::Level(id, l.clone()));
                    dims_out.push(format!("{}.{l}", d.dim));
                }
                Some(a) => match di.attrs.get(a) {
                    Some(TypeExpr::Member(t)) => {
                        let tid = self.data.dim_id(t).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {t}")))?;
                        grains.push(Grain::Attr(id, a.clone(), tid));
                        dims_out.push(t.clone());
                    }
                    _ => return Err(Error::new(Code::Name, format!("{} has no level or member attribute {a}", d.dim))),
                },
            }
        }
        let mut rows = vec![];
        for v in &vs {
            let mut ev = Eval::new(self, self.cache.take());
            ev.strict = true;
            let res = (|| -> Result<()> {
                let (restrict, residual) = match &q.filter {
                    Some(f) => self.split_filter(&mut ev, f, v)?,
                    None => (BTreeMap::new(), vec![]),
                };
                let mut options: Vec<Vec<(String, DimId, Bind)>> = vec![];
                for g in &grains {
                    let mut opts = vec![];
                    match g {
                        Grain::Leaf(d) => {
                            for l in ev.scope_leaves(*d, v)? {
                                if restrict.get(d).is_none_or(|s: &BTreeSet<u32>| s.contains(&l)) {
                                    opts.push((self.data.dims[*d as usize].key(l).to_string(), *d, Bind::Leaf(l)));
                                }
                            }
                        }
                        Grain::Level(d, l) => {
                            let lv = &self.data.dims[*d as usize].levels[l];
                            let scope: BTreeSet<u32> = ev.scope_leaves(*d, v)?.into_iter().collect();
                            for (i, name) in lv.values.iter().enumerate() {
                                let ls: Vec<u32> = lv.leaves[i]
                                    .iter()
                                    .copied()
                                    .filter(|x| scope.contains(x) && restrict.get(d).is_none_or(|s| s.contains(x)))
                                    .collect();
                                if !ls.is_empty() {
                                    opts.push((name.clone(), *d, Bind::Set(Arc::new(ls))));
                                }
                            }
                        }
                        Grain::Attr(d, a, t) => {
                            let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
                            for l in ev.scope_leaves(*d, v)? {
                                if restrict.get(d).is_some_and(|s| !s.contains(&l)) {
                                    continue;
                                }
                                if let Val::Mem(_, r) = self.member_attr(*d, l, a)? {
                                    groups.entry(r).or_default().push(l);
                                }
                            }
                            for (r, ls) in groups {
                                opts.push((self.data.dims[*t as usize].key(r).to_string(), *d, Bind::Set(Arc::new(ls))));
                            }
                        }
                    }
                    options.push(opts);
                }
                let lens: Vec<Vec<u32>> = options.iter().map(|o| (0..o.len() as u32).collect()).collect();
                let mut base = Ctx::default();
                for (d, s) in &restrict {
                    if !grains
                        .iter()
                        .any(|g| matches!(g, Grain::Leaf(x) | Grain::Level(x, _) | Grain::Attr(x, _, _) if x == d))
                    {
                        let ls: Vec<u32> = s.iter().copied().collect();
                        base = base.with(*d, if ls.len() == 1 { Bind::Leaf(ls[0]) } else { Bind::Set(Arc::new(ls)) });
                    }
                }
                if let Some(p) = &self.pushdown {
                    let mut ctxs = vec![];
                    for combo in cartesian(&lens) {
                        let mut ctx = base.clone();
                        for (k, i) in combo.iter().enumerate() {
                            let (_, d, b) = &options[k][*i as usize];
                            ctx = ctx.with(*d, b.clone());
                        }
                        ctxs.push(ctx);
                    }
                    self.prefetch_query(&mut ev, p, &q.exprs, &ctxs, v)?;
                }
                for combo in cartesian(&lens) {
                    let mut ctx = base.clone();
                    let mut keys = vec![];
                    for (k, i) in combo.iter().enumerate() {
                        let (label, d, b) = &options[k][*i as usize];
                        ctx = ctx.with(*d, b.clone());
                        keys.push(label.clone());
                    }
                    let mut keep = true;
                    for r in &residual {
                        if !matches!(ev.eval(r, &ctx, v)?, Val::Bool(true)) {
                            keep = false;
                        }
                    }
                    if !keep {
                        continue;
                    }
                    let mut vals = vec![];
                    for (_, e) in &q.exprs {
                        vals.push(ev.eval(e, &ctx, v)?);
                    }
                    if vals.iter().all(|x| x.is_blank()) {
                        continue;
                    }
                    rows.push(QRow {
                        version: v.clone(),
                        keys,
                        vals,
                        ctx,
                    });
                }
                Ok(())
            })();
            *self.cache.borrow_mut() = ev.cache;
            res?;
        }
        if !q.order_by.is_empty() {
            let cols: Vec<String> = dims_out.iter().cloned().chain(q.exprs.iter().map(|x| x.0.clone())).collect();
            let idx: Vec<usize> = q.order_by.iter().filter_map(|c| cols.iter().position(|x| x == c)).collect();
            rows.sort_by(|a, b| {
                for &i in &idx {
                    let o = if i < a.keys.len() {
                        a.keys[i].cmp(&b.keys[i])
                    } else {
                        let (x, y) = (&a.vals[i - a.keys.len()], &b.vals[i - b.keys.len()]);
                        match (x.num(), y.num()) {
                            (Some(p), Some(q)) => q.cmp(p),
                            _ => x.to_string().cmp(&y.to_string()),
                        }
                    };
                    if o != std::cmp::Ordering::Equal {
                        return o;
                    }
                }
                std::cmp::Ordering::Equal
            });
        }
        if let Some(n) = q.limit {
            rows.truncate(n);
        }
        Ok(QueryResult {
            dims: dims_out,
            exprs: q.exprs.iter().map(|x| x.0.clone()).collect(),
            types,
            rows,
        })
    }

    /// Aggregate in DuckDB what a query reads from SQL nodes at its row grain, before the
    /// rows are evaluated (sql_pushdown_spec §6.3). Only reads at the row's own context are
    /// prefetched; anything else is read as before.
    fn prefetch_query(&self, ev: &mut Eval, p: &crate::pushdown::Pushdown, exprs: &[(String, Expr)], ctxs: &[Ctx], v: &str) -> Result<()> {
        let mut nodes: BTreeSet<(String, Vec<DimId>)> = BTreeSet::new();
        for (_, e) in exprs {
            self.row_reads(e, &[], &mut nodes, 0);
        }
        for (n, over) in nodes {
            if !self.runs_on_sql(&n, v) || crate::pushdown::exec::is_loaded(p, &n, v) {
                continue;
            }
            if self.model.nodes[&n].ty.class == ftern_lang::ast::Class::Intensive {
                continue;
            }
            let mut reads = vec![];
            let mut seen = BTreeSet::new();
            for c in ctxs {
                // An aggregate over `over` reads the node at each of its targets (native
                // `agg_targets`: the bound members, else every member in scope).
                let mut targets = vec![];
                for d in &over {
                    targets.push(match c.get(*d) {
                        Some(b) => ev.leaves_of(*d, b),
                        None => ev.scope_leaves(*d, v)?,
                    });
                }
                for combo in cartesian(&targets) {
                    let mut cc = c.clone();
                    for (d, i) in over.iter().zip(&combo) {
                        cc = cc.with(*d, Bind::Leaf(*i));
                    }
                    if let Ok(crate::eval::Read::Agg(l)) = ev.node_lists(&n, v, &cc)
                        && seen.insert(l.clone())
                    {
                        reads.push(l);
                    }
                }
            }
            crate::pushdown::exec::prefetch(ev, p, &n, v, reads)?;
        }
        Ok(())
    }

    /// Measures an expression reads at the row's own context (directly, through pointwise
    /// operators, or through a metric's formula), or once per member of an aggregate's plain
    /// `over`/`by` dimensions: (node, those dimensions).
    fn row_reads(&self, e: &Expr, over: &[DimId], out: &mut BTreeSet<(String, Vec<DimId>)>, depth: u32) {
        if depth > 32 {
            return;
        }
        match &*e.kind {
            ExprKind::Ref(n) => match self.model.nodes.get(n) {
                Some(ni) if ni.is_metric() => {
                    if let Some(x) = ni.expr() {
                        self.row_reads(x, over, out, depth + 1);
                    }
                }
                Some(ni) if !ni.is_input() => {
                    out.insert((n.clone(), over.to_vec()));
                }
                _ => {}
            },
            ExprKind::Neg(x) | ExprKind::Not(x) | ExprKind::IsBlank { e: x, .. } => self.row_reads(x, over, out, depth + 1),
            ExprKind::Bin(_, a, b) => {
                self.row_reads(a, over, out, depth + 1);
                self.row_reads(b, over, out, depth + 1);
            }
            ExprKind::If { arms, else_, .. } => {
                for (c, x) in arms {
                    self.row_reads(c, over, out, depth + 1);
                    self.row_reads(x, over, out, depth + 1);
                }
                self.row_reads(else_, over, out, depth + 1);
            }
            ExprKind::Call { name, args } if !self.model.fns.contains_key(name) => match name.as_str() {
                "safe_div" | "abs" | "round" | "coalesce" | "min_of" | "max_of" | "clamp" | "percent_change" => {
                    for a in args {
                        if a.over.is_none() && a.by.is_none() {
                            self.row_reads(&a.value, over, out, depth + 1);
                        }
                    }
                }
                "sum" | "agg" | "avg" | "min" | "max" | "count" if over.is_empty() => {
                    if let Some(a) = args.first() {
                        let mut ds = vec![];
                        for dr in a.over.iter().flatten().chain(a.by.iter().flatten()) {
                            match self.data.dim_id(&dr.dim) {
                                Some(d) if dr.level.is_none() && dr.via.is_none() => ds.push(d),
                                _ => return,
                            }
                        }
                        if !ds.is_empty() {
                            self.row_reads(&a.value, &ds, out, depth + 1);
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Split a filter into per-dimension restrictions and residual row conditions.
    fn split_filter(&self, ev: &mut Eval, f: &Expr, v: &str) -> Result<(Restrictions, Vec<Expr>)> {
        let mut out: BTreeMap<DimId, BTreeSet<u32>> = BTreeMap::new();
        let mut residual = vec![];
        let mut stack = vec![f.clone()];
        while let Some(e) = stack.pop() {
            if let ExprKind::Bin(BinOp::And, a, b) = &*e.kind {
                stack.push(a.clone());
                stack.push(b.clone());
                continue;
            }
            match self.dim_condition(ev, &e, v)? {
                Some((d, set)) => {
                    let entry = out.entry(d).or_insert_with(|| set.clone());
                    *entry = entry.intersection(&set).copied().collect();
                }
                None => residual.push(e),
            }
        }
        Ok((out, residual))
    }

    fn dim_condition(&self, ev: &mut Eval, e: &Expr, v: &str) -> Result<Option<(DimId, BTreeSet<u32>)>> {
        let (lhs, items): (&Expr, Vec<&Expr>) = match &*e.kind {
            ExprKind::Bin(BinOp::Eq, a, b) => (a, vec![b]),
            ExprKind::In { e, list } => (e, list.iter().collect()),
            _ => return Ok(None),
        };
        let (dim, attr) = match &*lhs.kind {
            ExprKind::Ref(d) if self.data.dim_id(d).is_some() && !self.model.nodes.contains_key(d) => (d.clone(), None),
            ExprKind::Attr(b, a) => match &*b.kind {
                ExprKind::Ref(d) if self.data.dim_id(d).is_some() => (d.clone(), Some(a.clone())),
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let d = self.data.dim_id(&dim).expect("dim");
        let mut set = BTreeSet::new();
        for it in items {
            let val = ev.eval(it, &Ctx::default(), v)?;
            match (&attr, val) {
                (None, Val::Mem(_, i)) => {
                    set.insert(i);
                }
                (None, Val::MemSet(_, s)) => set.extend(s.iter().copied()),
                (None, Val::Text(t)) => set.extend(self.resolve_members(d, &t)?),
                (Some(a), x) => {
                    let want = self.display_val(&x);
                    for l in 0..self.data.dims[d as usize].len() as u32 {
                        if self.display_val(&self.member_attr(d, l, a)?) == want {
                            set.insert(l);
                        }
                    }
                }
                _ => return Ok(None),
            }
        }
        Ok(Some((d, set)))
    }
}

/// A node of a cell explanation tree (spec 13 §2.1).
#[derive(Clone, Debug)]
pub struct ExplainNode {
    pub node: String,
    pub version: String,
    pub cell: Vec<(String, String)>,
    pub value: Val,
    pub kind: String,
    pub formula: Option<String>,
    pub contribution: Option<Val>,
    pub children: Vec<ExplainNode>,
    pub more: usize,
    /// `native` or `sql` (sql_pushdown_spec §9), why, and the generated SQL.
    pub backend: String,
    pub backend_reason: String,
    pub sql: Option<String>,
}

impl Engine {
    fn ctx_keys(&self, ctx: &Ctx) -> Vec<(String, String)> {
        ctx.0
            .iter()
            .map(|(d, b)| {
                let dd = &self.data.dims[*d as usize];
                let k = match b {
                    Bind::Leaf(i) => dd.key(*i).to_string(),
                    Bind::Set(s) => format!("{} members", s.len()),
                    Bind::Level(l, i) => dd.levels[l].values[*i as usize].clone(),
                };
                (dd.name.clone(), k)
            })
            .collect()
    }

    pub fn explain(&self, node: &str, version: &str, cell: &BTreeMap<String, String>, depth: u32, max_children: usize) -> Result<ExplainNode> {
        let ctx = self.ctx_for(node, cell)?;
        self.explain_ctx(node, version, &ctx, depth, max_children)
    }

    fn explain_ctx(&self, node: &str, version: &str, ctx: &Ctx, depth: u32, max_children: usize) -> Result<ExplainNode> {
        let ni = self
            .model
            .nodes
            .get(node)
            .ok_or_else(|| Error::new(Code::Name, format!("unknown node {node}")))?;
        let mut ev = Eval::new(self, self.cache.take());
        let value = ev.node_at(node, version, ctx);
        *self.cache.borrow_mut() = ev.cache;
        let value = value?;
        let dims = self.shape_dims(node);
        // Restrict the context to the node's own dimensions.
        let own = Ctx(ctx.0.iter().filter(|(d, _)| dims.iter().any(|(x, _)| x == d)).cloned().collect());
        let single = dims.iter().all(|(d, _)| matches!(own.get(*d), Some(Bind::Leaf(_)) | Some(Bind::Level(..))));
        let kind = if ni.is_input() {
            "input"
        } else if ni.is_metric() {
            "metric"
        } else {
            "measure"
        };
        let assign = self.backend_of(node, version);
        let mut out = ExplainNode {
            backend: assign.backend().to_string(),
            backend_reason: assign.reason.clone(),
            sql: assign.text.clone(),
            node: node.to_string(),
            version: version.to_string(),
            cell: self.ctx_keys(&own),
            value,
            kind: kind.into(),
            formula: ni.expr().map(expr_text),
            contribution: None,
            children: vec![],
            more: 0,
        };
        if depth == 0 || ni.is_input() {
            return Ok(out);
        }
        if !single && !ni.is_metric() {
            // An aggregate: children are the leaf cells.
            let mut lists = vec![];
            for (d, _) in &dims {
                let mut ev = Eval::new(self, Cache::new());
                ev.strict = false;
                lists.push(match own.get(*d) {
                    Some(b) => ev.leaves_of(*d, b),
                    None => ev.scope_leaves(*d, version)?,
                });
            }
            let combos = cartesian(&lists);
            out.more = combos.len().saturating_sub(max_children);
            for c in combos.into_iter().take(max_children) {
                let mut cc = Ctx::default();
                for ((d, _), i) in dims.iter().zip(&c) {
                    cc = cc.with(*d, Bind::Leaf(*i));
                }
                let mut child = self.explain_ctx(node, version, &cc, depth - 1, max_children)?;
                child.contribution = Some(child.value.clone());
                out.children.push(child);
            }
            return Ok(out);
        }
        let expr = ni.expr().expect("measure").clone();
        let mut ev = Eval::new(self, self.cache.take());
        ev.start_trace();
        let r = ev.eval(&expr, &own, version);
        let trace: Vec<TraceRef> = ev.trace.take().unwrap_or_default();
        *self.cache.borrow_mut() = ev.cache;
        r?;
        out.more = trace.len().saturating_sub(max_children);
        for t in trace.into_iter().take(max_children) {
            let mut child = self.explain_ctx(&t.node, &t.version, &t.ctx, depth - 1, max_children)?;
            child.contribution = t.sign.and_then(|s| match &t.value {
                Val::Num(d) => Some(Val::Num(if s < 0 { d.neg() } else { *d })),
                _ => None,
            });
            out.children.push(child);
        }
        Ok(out)
    }
}

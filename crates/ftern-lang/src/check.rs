//! The Tern checker (spec 05 §5, §6, §9): names, value types, units and currencies, shapes,
//! additivity classes, the replication and aggregation rules, and dependency cycles.

use crate::ast::*;
use crate::lexer::Span;
use crate::types::*;
use ftern_types::{Calendar, Code, Date, Dec, Error, Result, Scheme, UnitSig, YearEnd};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct DimInfo {
    pub name: String,
    pub decl: DimDecl,
    pub is_time: bool,
    pub calendar: Option<String>,
    pub attrs: BTreeMap<String, TypeExpr>,
    /// level name → attribute it groups by
    pub levels: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub enum NodeKind {
    Input(InputDecl),
    Measure(MeasureDecl),
    Metric(MeasureDecl),
}

/// A dependency edge recorded while checking a formula.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dep {
    pub node: String,
    /// Net shift along time: negative = strictly earlier periods.
    pub offset: i64,
    /// The reference includes the current period through an aggregation or window over time.
    pub over_time: bool,
    pub forward: bool,
    pub version: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NodeInfo {
    pub name: String,
    pub kind: NodeKind,
    pub ty: Ty,
    pub deps: Vec<Dep>,
    pub span: Span,
}

impl NodeInfo {
    pub fn is_input(&self) -> bool {
        matches!(self.kind, NodeKind::Input(_))
    }
    pub fn is_metric(&self) -> bool {
        matches!(self.kind, NodeKind::Metric(_))
    }
    pub fn expr(&self) -> Option<&Expr> {
        match &self.kind {
            NodeKind::Measure(m) | NodeKind::Metric(m) => Some(&m.expr),
            NodeKind::Input(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SolveInfo {
    pub name: String,
    pub measures: Vec<String>,
    pub max_iter: u32,
    pub tolerance: Option<Expr>,
    pub jacobi: bool,
}

#[derive(Clone, Debug)]
pub struct CheckInfo {
    pub decl: CheckDecl,
    pub ty: Ty,
}

#[derive(Clone, Debug)]
pub struct CheckedModel {
    pub ast: Model,
    pub name: String,
    pub pack: String,
    pub settings: BTreeMap<String, Lit>,
    pub calendars: BTreeMap<String, Calendar>,
    pub time_dim: String,
    pub units: BTreeMap<String, Option<(Dec, String)>>,
    pub currencies: BTreeMap<String, u8>,
    pub dims: BTreeMap<String, DimInfo>,
    pub relations: BTreeMap<String, RelDecl>,
    pub versions: BTreeMap<String, VersionDecl>,
    pub version_order: Vec<String>,
    pub nodes: BTreeMap<String, NodeInfo>,
    pub node_order: Vec<String>,
    pub checks: Vec<CheckInfo>,
    pub fns: BTreeMap<String, FnDecl>,
    pub solves: BTreeMap<String, SolveInfo>,
    pub solve_of: BTreeMap<String, String>,
    pub statements: BTreeMap<String, StatementDecl>,
    pub posts: Vec<PostDecl>,
    pub sources: BTreeMap<String, (String, String)>,
    pub period_maps: BTreeMap<String, (String, String, String)>,
}

impl CheckedModel {
    pub fn calendar(&self) -> &Calendar {
        let d = &self.dims[&self.time_dim];
        &self.calendars[d.calendar.as_ref().expect("time dim has a calendar")]
    }
    pub fn node(&self, n: &str) -> Option<&NodeInfo> {
        self.nodes.get(n)
    }
}

pub const TIME_ATTRS: &[(&str, &str)] = &[
    ("start", "date"),
    ("end", "date"),
    ("days", "number"),
    ("index", "number"),
    ("fiscal_year", "number"),
    ("fiscal_quarter", "number"),
    ("fiscal_half", "number"),
    ("fiscal_period", "number"),
    ("label", "text"),
    ("key", "text"),
];
pub const TIME_LEVELS: &[&str] = &["Year", "Half", "Quarter", "fiscal_year", "fiscal_half", "fiscal_quarter"];

const VERSION_KINDS: &[&str] = &["actual", "budget", "forecast", "scenario", "target", "prior"];

fn e_at(code: Code, msg: impl Into<String>, span: Span, files: &[String]) -> Error {
    Error::new(code, msg).span(files.get(span.file as usize).map(|s| s.as_str()), span.line, span.col)
}

fn lit_date(l: &Lit) -> Option<Date> {
    match l {
        Lit::Date(s) | Lit::Str(s) => Date::parse(s).ok(),
        _ => None,
    }
}
fn lit_int(l: &Lit) -> Option<i64> {
    match l {
        Lit::Num(d) => d.to_i64(),
        _ => None,
    }
}
fn lit_text(l: &Lit) -> Option<String> {
    match l {
        Lit::Ident(s) | Lit::Str(s) => Some(s.clone()),
        Lit::Num(d) => Some(d.to_string()),
        _ => None,
    }
}

fn pattern(l: Option<&Lit>, dflt: [u8; 3]) -> Result<[u8; 3]> {
    let Some(l) = l else { return Ok(dflt) };
    let s = lit_text(l).unwrap_or_default();
    let v: Vec<u8> = s.bytes().filter(|b| b.is_ascii_digit()).map(|b| b - b'0').collect();
    if v.len() != 3 || v.iter().map(|x| *x as u32).sum::<u32>() != 13 {
        return Err(Error::new(Code::Parse, format!("week pattern must be 445, 454 or 544, got {s}")));
    }
    Ok([v[0], v[1], v[2]])
}

pub fn build_calendar(name: &str, c: &CallLit) -> Result<Calendar> {
    let need_date = |k: &str| -> Result<Date> {
        c.get(k)
            .and_then(lit_date)
            .ok_or_else(|| Error::new(Code::Parse, format!("calendar {name}: `{k}:` must be a date")))
    };
    let scheme = match c.name.as_str() {
        "monthly" => {
            let fys = match c.get("fiscal_year_start") {
                None => 1,
                Some(l) => lit_text(l)
                    .and_then(|s| ftern_types::date::parse_month(&s))
                    .ok_or_else(|| Error::new(Code::Parse, "fiscal_year_start must be a month"))?,
            };
            Scheme::Monthly {
                start: need_date("start")?,
                end: need_date("end")?,
                fiscal_year_start: fys,
            }
        }
        "weeks_445" | "weeks_454" | "weeks_544" | "weeks" => {
            let dflt = match c.name.as_str() {
                "weeks_454" => [4, 5, 4],
                "weeks_544" => [5, 4, 4],
                _ => [4, 4, 5],
            };
            let years = c.get("years").and_then(lit_int).unwrap_or(1).clamp(1, 100) as u32;
            Scheme::Weeks {
                start: need_date("start")?,
                years,
                pattern: pattern(c.get("pattern"), dflt)?,
            }
        }
        "weeks_52_53" => {
            let wd = c
                .get("end_weekday")
                .and_then(lit_text)
                .and_then(|s| ftern_types::date::parse_weekday(&s))
                .ok_or_else(|| Error::new(Code::Parse, "end_weekday is required"))?;
            let mo = c
                .get("end_month")
                .and_then(lit_text)
                .and_then(|s| ftern_types::date::parse_month(&s))
                .ok_or_else(|| Error::new(Code::Parse, "end_month is required"))?;
            let rule = c.get("rule").and_then(lit_text).unwrap_or_else(|| "last".into());
            let year_end = if rule == "nearest" {
                YearEnd::Nearest { weekday: wd, month: mo }
            } else {
                YearEnd::Last { weekday: wd, month: mo }
            };
            let first = c
                .get("first_fy")
                .and_then(lit_int)
                .ok_or_else(|| Error::new(Code::Parse, "first_fy is required"))? as i32;
            let last = c.get("last_fy").and_then(lit_int).unwrap_or(first as i64) as i32;
            Scheme::FiftyTwoFiftyThree {
                year_end,
                first_fy: first,
                last_fy: last,
                pattern: pattern(c.get("pattern"), [4, 4, 5])?,
            }
        }
        "weekly" => {
            let we = c
                .get("week_ends")
                .and_then(lit_text)
                .and_then(|s| ftern_types::date::parse_weekday(&s))
                .unwrap_or(7);
            Scheme::Weekly {
                start: need_date("start")?,
                end: need_date("end")?,
                week_ends: we,
            }
        }
        "daily" => Scheme::Daily {
            start: need_date("start")?,
            end: need_date("end")?,
        },
        other => return Err(Error::new(Code::Parse, format!("unknown calendar scheme `{other}`"))),
    };
    Calendar::new(name, scheme)
}

fn vt_of(te: &TypeExpr) -> VT {
    match te {
        TypeExpr::Number => VT::number(),
        TypeExpr::Bool => VT::Bool,
        TypeExpr::Text => VT::Text,
        TypeExpr::Date => VT::Date,
        TypeExpr::Period => VT::Period,
        TypeExpr::Timestamp => VT::Timestamp,
        TypeExpr::Money { ccy, per } => {
            let c = if let Some((d, a)) = ccy.split_once('.') {
                Ccy::Dep(d.to_string(), a.to_string())
            } else if ftern_types::currency::is_code(ccy) {
                Ccy::Static(ccy.clone())
            } else {
                Ccy::Var(ccy.clone())
            };
            VT::Num {
                ccy: Some(c),
                unit: per.clone(),
            }
        }
        TypeExpr::Quantity(u) => VT::Num { ccy: None, unit: u.clone() },
        TypeExpr::Member(d) => VT::Member(d.clone()),
        TypeExpr::FxRate(a, b) => VT::FxRate(a.clone(), b.clone()),
    }
}

pub fn check(model: Model) -> Result<CheckedModel> {
    let files = model.files.clone();
    let mut cm = CheckedModel {
        name: model.name.clone(),
        pack: model.pack.clone().unwrap_or_else(|| "fpa_v1".into()),
        settings: BTreeMap::new(),
        calendars: BTreeMap::new(),
        time_dim: String::new(),
        units: BTreeMap::new(),
        currencies: BTreeMap::new(),
        dims: BTreeMap::new(),
        relations: BTreeMap::new(),
        versions: BTreeMap::new(),
        version_order: vec![],
        nodes: BTreeMap::new(),
        node_order: vec![],
        checks: vec![],
        fns: BTreeMap::new(),
        solves: BTreeMap::new(),
        solve_of: BTreeMap::new(),
        statements: BTreeMap::new(),
        posts: vec![],
        sources: BTreeMap::new(),
        period_maps: BTreeMap::new(),
        ast: model.clone(),
    };
    let mut names: BTreeMap<String, Span> = BTreeMap::new();
    let mut claim = |n: &str, span: Span| -> Result<()> {
        if let Some(prev) = names.keys().find(|k| k.eq_ignore_ascii_case(n)) {
            return Err(e_at(
                Code::Name,
                format!("`{n}` is declared twice (or differs only in case from `{prev}`)"),
                span,
                &files,
            ));
        }
        names.insert(n.to_string(), span);
        Ok(())
    };
    let mut times: Vec<(String, String, bool, Span)> = vec![];
    let mut pending_nodes: Vec<(String, NodeKind, Span)> = vec![];
    let mut checks = vec![];
    for d in model.decls {
        match d {
            Decl::Calendar { name, call, span } => {
                claim(&name, span)?;
                let cal = build_calendar(&name, &call).map_err(|e| e.span(None, span.line, span.col))?;
                cm.calendars.insert(name, cal);
            }
            Decl::Time {
                name,
                calendar,
                secondary,
                span,
                ..
            } => {
                claim(&name, span)?;
                times.push((name, calendar, secondary, span));
            }
            Decl::Unit { name, def, span } => {
                claim(&name, span)?;
                cm.units.insert(name, def);
            }
            Decl::Currency { code, minor, span } => {
                if !ftern_types::currency::is_private_code(&code) {
                    return Err(e_at(
                        Code::Currency,
                        format!("{code}: private currencies must be X followed by two letters and not an ISO code"),
                        span,
                        &files,
                    ));
                }
                cm.currencies.insert(code, minor);
            }
            Decl::Dimension(dd) => {
                claim(&dd.name, dd.span)?;
                let mut attrs: BTreeMap<String, TypeExpr> = dd.attributes.iter().cloned().collect();
                if dd.name == "Account" {
                    for a in ["type", "normal", "statement", "cf_class", "cf_code", "tags", "book"] {
                        attrs.entry(a.into()).or_insert(TypeExpr::Text);
                    }
                    attrs.entry("monetary".into()).or_insert(TypeExpr::Bool);
                }
                if dd.name == "Entity" {
                    attrs.entry("currency".into()).or_insert(TypeExpr::Text);
                    attrs.entry("counterparty_code".into()).or_insert(TypeExpr::Text);
                }
                let mut levels = BTreeMap::new();
                for (l, a) in &dd.levels {
                    if !attrs.contains_key(a) {
                        return Err(e_at(
                            Code::Name,
                            format!("level {l} of {} groups by unknown attribute {a}", dd.name),
                            dd.span,
                            &files,
                        ));
                    }
                    levels.insert(l.clone(), a.clone());
                }
                cm.dims.insert(
                    dd.name.clone(),
                    DimInfo {
                        name: dd.name.clone(),
                        decl: dd,
                        is_time: false,
                        calendar: None,
                        attrs,
                        levels,
                    },
                );
            }
            Decl::Relation(r) => {
                claim(&r.name, r.span)?;
                cm.relations.insert(r.name.clone(), r);
            }
            Decl::Version(v) => {
                claim(&v.name, v.span)?;
                if !VERSION_KINDS.contains(&v.kind.as_str()) {
                    return Err(e_at(
                        Code::Name,
                        format!("version kind must be one of {}", VERSION_KINDS.join(", ")),
                        v.span,
                        &files,
                    ));
                }
                cm.version_order.push(v.name.clone());
                cm.versions.insert(v.name.clone(), v);
            }
            Decl::Input(i) => {
                claim(&i.name, i.span)?;
                pending_nodes.push((i.name.clone(), NodeKind::Input(i.clone()), i.span));
            }
            Decl::Measure(m) => {
                claim(&m.name, m.span)?;
                let k = if m.metric {
                    NodeKind::Metric(m.clone())
                } else {
                    NodeKind::Measure(m.clone())
                };
                pending_nodes.push((m.name.clone(), k, m.span));
            }
            Decl::Solve(s) => {
                claim(&s.name, s.span)?;
                let mut ms = vec![];
                for m in &s.measures {
                    claim(&m.name, m.span)?;
                    ms.push(m.name.clone());
                    cm.solve_of.insert(m.name.clone(), s.name.clone());
                    pending_nodes.push((m.name.clone(), NodeKind::Measure(m.clone()), m.span));
                }
                cm.solves.insert(
                    s.name.clone(),
                    SolveInfo {
                        name: s.name,
                        measures: ms,
                        max_iter: s.max_iter,
                        tolerance: s.tolerance,
                        jacobi: s.jacobi,
                    },
                );
            }
            Decl::Check(c) => {
                claim(&c.name, c.span)?;
                checks.push(c);
            }
            Decl::Fn(f) => {
                claim(&f.name, f.span)?;
                cm.fns.insert(f.name.clone(), f);
            }
            Decl::Source { name, kind, arg, .. } => {
                cm.sources.insert(name, (kind, arg));
            }
            Decl::Statement(s) => {
                claim(&s.name, s.span)?;
                cm.statements.insert(s.name.clone(), s);
            }
            Decl::Post(p) => cm.posts.push(p),
            Decl::PeriodMap { name, from, to, source, span } => {
                claim(&name, span)?;
                cm.period_maps.insert(name, (from, to, source));
            }
            Decl::Set { key, value, .. } => {
                cm.settings.insert(key, value);
            }
        }
    }
    // Time dimensions.
    let primary: Vec<_> = times.iter().filter(|t| !t.2).collect();
    if primary.len() != 1 {
        return Err(Error::new(Code::Name, "a model declares exactly one primary `time` dimension").fix("Add `time Time = <calendar>`."));
    }
    for (name, cal, secondary, span) in &times {
        if !cm.calendars.contains_key(cal) {
            return Err(e_at(Code::Name, format!("unknown calendar `{cal}`"), *span, &files));
        }
        let mut attrs = BTreeMap::new();
        for (a, t) in TIME_ATTRS {
            attrs.insert(
                a.to_string(),
                if *t == "date" {
                    TypeExpr::Date
                } else if *t == "text" {
                    TypeExpr::Text
                } else {
                    TypeExpr::Number
                },
            );
        }
        let mut levels = BTreeMap::new();
        for l in TIME_LEVELS {
            levels.insert(l.to_string(), l.to_string());
        }
        let decl = DimDecl {
            name: name.clone(),
            span: *span,
            ..Default::default()
        };
        cm.dims.insert(
            name.clone(),
            DimInfo {
                name: name.clone(),
                decl,
                is_time: true,
                calendar: Some(cal.clone()),
                attrs,
                levels,
            },
        );
        if !secondary {
            cm.time_dim = name.clone();
        }
    }
    // Versions.
    let cal = cm.calendar().clone();
    for v in cm.versions.values() {
        for r in [&v.parent, &v.opening].into_iter().flatten() {
            if !cm.versions.contains_key(r) {
                return Err(e_at(Code::Name, format!("version {} refers to unknown version {r}", v.name), v.span, &files));
            }
        }
        if let Some((a, b)) = &v.horizon {
            for t in std::iter::once(a).chain(b.iter()) {
                if cal.resolve(t).is_none() {
                    return Err(e_at(Code::Domain, format!("horizon @{t} is not a period of the calendar"), v.span, &files));
                }
            }
        }
        if let Some(t) = &v.actuals_through
            && cal.resolve(t).is_none()
        {
            return Err(e_at(
                Code::Domain,
                format!("actuals_through @{t} is not a period of the calendar"),
                v.span,
                &files,
            ));
        }
        if v.kind == "scenario" && v.parent.is_none() {
            return Err(e_at(Code::Name, format!("scenario {} needs a parent version", v.name), v.span, &files));
        }
    }
    for (n, k, s) in pending_nodes {
        cm.node_order.push(n.clone());
        let placeholder = NodeInfo {
            name: n.clone(),
            kind: k,
            ty: Ty::scalar(VT::Blank),
            deps: vec![],
            span: s,
        };
        cm.nodes.insert(n, placeholder);
    }
    // User functions are checked whether or not they are used (spec 05 §4.9).
    {
        let nodes: BTreeSet<String> = cm.nodes.keys().cloned().collect();
        let dims: BTreeSet<String> = cm.dims.keys().cloned().collect();
        let versions: BTreeSet<String> = cm.versions.keys().cloned().collect();
        let relations: BTreeSet<String> = cm.relations.keys().cloned().collect();
        crate::inline::validate(
            &cm.fns,
            &crate::inline::Scope {
                nodes: &nodes,
                dims: &dims,
                versions: &versions,
                relations: &relations,
                time_dim: &cm.time_dim,
                files: &files,
            },
        )?;
    }
    // Type every node.
    let mut cx = Checker {
        cm: &cm,
        files: &files,
        done: BTreeMap::new(),
        stack: vec![],
    };
    for n in cm.node_order.clone() {
        cx.node(&n)?;
    }
    let done = cx.done;
    for (n, (ty, deps)) in done {
        let ni = cm.nodes.get_mut(&n).expect("node");
        ni.ty = ty;
        ni.deps = deps;
    }
    let mut infos = Vec::new();
    for c in checks {
        let mut cx = Checker {
            cm: &cm,
            files: &files,
            done: BTreeMap::new(),
            stack: vec![],
        };
        let mut env = Env::default();
        let ty = cx.ty(&c.expr, &mut env)?;
        if ty.vt != VT::Bool {
            return Err(e_at(
                Code::Type,
                format!("check {} must be a bool expression, not {}", c.name, ty.vt),
                c.span,
                &files,
            ));
        }
        infos.push(CheckInfo { decl: c, ty });
    }
    cm.checks = infos;
    check_cycles(&cm, &files)?;
    check_statements_and_posts(&cm, &files)?;
    Ok(cm)
}

fn check_statements_and_posts(cm: &CheckedModel, files: &[String]) -> Result<()> {
    for s in cm.statements.values() {
        if !matches!(s.kind.as_str(), "income" | "balance" | "cashflow") {
            return Err(e_at(
                Code::Statement,
                format!("statement kind must be income, balance or cashflow, not {}", s.kind),
                s.span,
                files,
            ));
        }
        let mut seen = BTreeSet::new();
        for l in &s.lines {
            let (n, sp) = match l {
                StatementLine::Accounts { name, span, .. }
                | StatementLine::Measure { name, span, .. }
                | StatementLine::Subtotal { name, span, .. }
                | StatementLine::Metric { name, span, .. } => (name, *span),
            };
            if !seen.insert(n.clone()) {
                return Err(e_at(Code::Statement, format!("statement {} has two lines named {n}", s.name), sp, files));
            }
            if let StatementLine::Measure { expr, .. } = l
                && let ExprKind::Ref(m) = &*expr.kind
                && !cm.nodes.contains_key(m)
            {
                return Err(e_at(Code::Name, format!("statement line {n} refers to unknown measure {m}"), sp, files));
            }
        }
    }
    for p in &cm.posts {
        let Some(n) = cm.nodes.get(&p.measure) else {
            return Err(e_at(Code::Name, format!("post refers to unknown measure {}", p.measure), p.span, files));
        };
        if !n.ty.vt.is_money() || n.ty.class == Class::Intensive {
            return Err(e_at(
                Code::Type,
                format!(
                    "post {}: only money flows can be posted (it is {} {})",
                    p.measure,
                    class_name(n.ty.class),
                    n.ty.vt
                ),
                p.span,
                files,
            ));
        }
        for d in &p.dims {
            if !n.ty.shape.contains_key(d) {
                return Err(e_at(
                    Code::Shape,
                    format!("post {}: {} has no dimension {d}", p.measure, p.measure),
                    p.span,
                    files,
                ));
            }
        }
    }
    Ok(())
}

/// Same-period cycles are errors unless every node is in one solve block; any cycle that
/// uses `next` is an error (spec 05 §9).
fn check_cycles(cm: &CheckedModel, files: &[String]) -> Result<()> {
    let names: Vec<&String> = cm.nodes.keys().collect();
    let idx: BTreeMap<&String, usize> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let n = names.len();
    let mut same: Vec<Vec<usize>> = vec![vec![]; n];
    let mut all: Vec<Vec<(usize, bool)>> = vec![vec![]; n];
    for (i, name) in names.iter().enumerate() {
        let node = &cm.nodes[*name];
        if node.is_metric() {
            continue;
        }
        for d in &node.deps {
            let Some(&j) = idx.get(&d.node) else { continue };
            if d.version.is_some() {
                continue;
            }
            all[i].push((j, d.forward));
            if d.offset >= 0 || d.over_time || d.forward {
                same[i].push(j);
            }
        }
    }
    let comps = tarjan(n, &same);
    for c in &comps {
        let cyclic = c.len() > 1 || same[c[0]].contains(&c[0]);
        if !cyclic {
            continue;
        }
        let members: Vec<&String> = c.iter().map(|i| names[*i]).collect();
        let solve = cm.solve_of.get(members[0]);
        let all_in = solve.is_some() && members.iter().all(|m| cm.solve_of.get(*m) == solve);
        if !all_in {
            let node = &cm.nodes[members[0]];
            let path: Vec<String> = members.iter().map(|s| s.to_string()).collect();
            return Err(
                e_at(Code::Cycle, format!("same-period dependency cycle: {}", path.join(" -> ")), node.span, files)
                    .fix("Use prev() for a value from the prior period, or declare a `solve` block for a real circularity."),
            );
        }
    }
    // Cycles through next(): find SCCs on the full graph.
    let plain: Vec<Vec<usize>> = all.iter().map(|v| v.iter().map(|x| x.0).collect()).collect();
    for c in tarjan(n, &plain) {
        let set: BTreeSet<usize> = c.iter().copied().collect();
        for &i in &c {
            if all[i].iter().any(|(j, fwd)| *fwd && set.contains(j)) && (c.len() > 1 || all[i].iter().any(|(j, _)| *j == i)) {
                let node = &cm.nodes[names[i]];
                return Err(e_at(
                    Code::Cycle,
                    format!("{} is part of a recursion that uses next()", names[i]),
                    node.span,
                    files,
                ));
            }
        }
    }
    Ok(())
}

fn tarjan(n: usize, g: &[Vec<usize>]) -> Vec<Vec<usize>> {
    struct T<'a> {
        g: &'a [Vec<usize>],
        idx: Vec<Option<usize>>,
        low: Vec<usize>,
        on: Vec<bool>,
        st: Vec<usize>,
        next: usize,
        out: Vec<Vec<usize>>,
    }
    fn go(t: &mut T, v: usize) {
        t.idx[v] = Some(t.next);
        t.low[v] = t.next;
        t.next += 1;
        t.st.push(v);
        t.on[v] = true;
        for &w in &t.g[v] {
            if t.idx[w].is_none() {
                go(t, w);
                t.low[v] = t.low[v].min(t.low[w]);
            } else if t.on[w] {
                t.low[v] = t.low[v].min(t.idx[w].unwrap_or(0));
            }
        }
        if Some(t.low[v]) == t.idx[v] {
            let mut c = vec![];
            while let Some(w) = t.st.pop() {
                t.on[w] = false;
                c.push(w);
                if w == v {
                    break;
                }
            }
            c.sort();
            t.out.push(c);
        }
    }
    let mut t = T {
        g,
        idx: vec![None; n],
        low: vec![0; n],
        on: vec![false; n],
        st: vec![],
        next: 0,
        out: vec![],
    };
    for v in 0..n {
        if t.idx[v].is_none() {
            go(&mut t, v);
        }
    }
    t.out
}

#[derive(Default, Clone)]
struct Env {
    lets: Vec<(String, Ty)>,
    params: BTreeMap<String, Ty>,
    current: Option<String>,
    offset: i64,
    over_time: bool,
    forward: bool,
    version: Option<String>,
    deps: Vec<Dep>,
}

struct Checker<'a> {
    cm: &'a CheckedModel,
    files: &'a [String],
    done: BTreeMap<String, (Ty, Vec<Dep>)>,
    stack: Vec<String>,
}

fn merge_class(a: Class, b: Class) -> Class {
    match (a, b) {
        (Class::Stock, _) | (_, Class::Stock) => Class::Stock,
        (Class::Flow, _) | (_, Class::Flow) => Class::Flow,
        _ => Class::Intensive,
    }
}

impl<'a> Checker<'a> {
    fn err(&self, code: Code, msg: impl Into<String>, span: Span) -> Error {
        e_at(code, msg, span, self.files)
    }

    fn declared_ty(&self, n: &NodeInfo) -> Result<Option<Ty>> {
        let (te, over, class) = match &n.kind {
            NodeKind::Input(i) => (Some(&i.ty), Some(&i.over), i.class),
            NodeKind::Measure(m) | NodeKind::Metric(m) => (m.ty.as_ref(), m.over.as_ref(), m.class),
        };
        let (Some(te), Some(over)) = (te, over) else { return Ok(None) };
        let vt = vt_of(te);
        let shape = self.shape_of(over)?;
        let class = class.unwrap_or_else(|| vt.default_class());
        Ok(Some(Ty { vt, shape, class }))
    }

    fn shape_of(&self, over: &[DimRef]) -> Result<Shape> {
        let mut s = Shape::new();
        for d in over {
            let di = self
                .cm
                .dims
                .get(&d.dim)
                .ok_or_else(|| self.err(Code::Name, format!("unknown dimension `{}`", d.dim), d.span))?;
            if let Some(l) = &d.level
                && !di.levels.contains_key(l)
            {
                return Err(self.err(Code::Name, format!("{} has no level `{l}`", d.dim), d.span));
            }
            if s.insert(d.dim.clone(), d.level.clone()).is_some() {
                return Err(self.err(Code::Shape, format!("dimension {} listed twice", d.dim), d.span));
            }
        }
        Ok(s)
    }

    fn validate_vt(&self, vt: &VT, span: Span) -> Result<()> {
        if let VT::Num { ccy, unit } = vt {
            for u in unit.0.keys() {
                if !self.cm.units.contains_key(u) && !matches!(u.as_str(), "day" | "month" | "year") {
                    return Err(self
                        .err(Code::Unit, format!("unknown unit `{u}`"), span)
                        .fix(format!("Declare it: `unit {u}`.")));
                }
            }
            match ccy {
                Some(Ccy::Static(c)) if ftern_types::currency::iso_minor(c).is_none() && !self.cm.currencies.contains_key(c) => {
                    return Err(self.err(Code::Currency, format!("unknown currency {c}"), span));
                }
                Some(Ccy::Dep(d, a)) => {
                    let ok = self.cm.dims.get(d).is_some_and(|di| di.attrs.contains_key(a));
                    if !ok {
                        return Err(self.err(Code::Currency, format!("money<{d}.{a}> needs dimension {d} with attribute {a}"), span));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn node(&mut self, name: &str) -> Result<Ty> {
        if let Some((t, _)) = self.done.get(name) {
            return Ok(t.clone());
        }
        let n = self.cm.nodes.get(name).expect("node").clone();
        if self.stack.iter().any(|s| s == name) {
            return self
                .declared_ty(&n)?
                .ok_or_else(|| self.err(Code::Type, format!("{name} refers to itself; declare its type and `over` dimensions"), n.span));
        }
        self.stack.push(name.to_string());
        let declared = self.declared_ty(&n)?;
        let result = match &n.kind {
            NodeKind::Input(i) => {
                let t = declared.expect("inputs declare type and over");
                self.validate_vt(&t.vt, i.span)?;
                let mut env = Env {
                    current: Some(name.into()),
                    ..Default::default()
                };
                if let Some(d) = &i.default {
                    let dt = self.ty(d, &mut env)?;
                    self.assignable(&dt, &t, false, i.span, name)?;
                }
                if let Some((lo, hi)) = &i.range {
                    for e in [lo, hi] {
                        let rt = self.ty(e, &mut env)?;
                        if rt.vt != t.vt {
                            return Err(self.err(Code::Type, format!("range of {name} must be {}, not {}", t.vt, rt.vt), i.span));
                        }
                    }
                }
                if let Domain::Where(e) = &i.domain {
                    self.ty(e, &mut env)?;
                }
                (t, vec![])
            }
            NodeKind::Measure(m) | NodeKind::Metric(m) => {
                let mut env = Env {
                    current: Some(name.into()),
                    ..Default::default()
                };
                let et = self.ty(&m.expr, &mut env)?;
                if let Domain::Where(e) = &m.domain {
                    self.ty(e, &mut env)?;
                }
                let t = match &declared {
                    Some(d) => {
                        self.validate_vt(&d.vt, m.span)?;
                        self.assignable(&et, d, m.metric, m.span, name)?;
                        d.clone()
                    }
                    None => {
                        let mut t = et.clone();
                        if let Some(te) = &m.ty {
                            let vt = vt_of(te);
                            self.validate_vt(&vt, m.span)?;
                            if !vt_compatible(&vt, &et.vt) {
                                return Err(self.err(Code::Type, format!("{name} is declared {vt} but its formula is {}", et.vt), m.span));
                            }
                            t.vt = vt;
                        }
                        if let Some(over) = &m.over {
                            let s = self.shape_of(over)?;
                            let d = Ty {
                                vt: t.vt.clone(),
                                shape: s,
                                class: m.class.unwrap_or(t.class),
                            };
                            self.assignable(&et, &d, m.metric, m.span, name)?;
                            t = d;
                        }
                        if let Some(c) = m.class {
                            t.class = c;
                        }
                        t
                    }
                };
                if m.metric {
                    // Metrics are evaluated at query grain; they are never aggregated.
                    (Ty { class: Class::Intensive, ..t }, env.deps)
                } else {
                    (t, env.deps)
                }
            }
        };
        self.stack.pop();
        self.done.insert(name.to_string(), result.clone());
        Ok(result.0)
    }

    /// Can a value of `src` be stored in a node declared `dst`?
    fn assignable(&self, src: &Ty, dst: &Ty, metric: bool, span: Span, name: &str) -> Result<()> {
        if src.vt != VT::Blank && !vt_compatible(&dst.vt, &src.vt) {
            return Err(self.err(Code::Type, format!("{name} is declared {} but its formula is {}", dst.vt, src.vt), span));
        }
        if metric {
            return Ok(());
        }
        for (d, l) in &src.shape {
            match dst.shape.get(d) {
                None => {
                    return Err(self
                        .err(Code::Shape, format!("{name}: the formula has dimension {d} that {name} does not have"), span)
                        .fix(format!("Aggregate it: sum(... over {d}), or add {d} to `over`.")));
                }
                Some(dl) if dl != l => {
                    return Err(self.err(Code::Shape, format!("{name}: {d} is at a different level in the formula"), span));
                }
                _ => {}
            }
        }
        if src.class != Class::Intensive && src.vt != VT::Blank {
            for d in dst.shape.keys() {
                if !src.shape.contains_key(d) && !src.shape.is_empty() {
                    return Err(self
                        .err(
                            Code::Replicate,
                            format!(
                                "{name}: a {} value over {} would be copied across {d}",
                                class_name(src.class),
                                shape_text(&src.shape)
                            ),
                            span,
                        )
                        .fix(format!("Split it with allocate(x, to: {d}, by: ...) or spread(x, over: {d}, by: ...).")));
                }
            }
        }
        Ok(())
    }

    fn ty(&mut self, e: &Expr, env: &mut Env) -> Result<Ty> {
        let sp = e.span;
        Ok(match &*e.kind {
            ExprKind::Num(_) | ExprKind::Percent(_) => Ty::scalar(VT::number()),
            ExprKind::Money(_, c, per) => {
                let vt = VT::Num {
                    ccy: Some(Ccy::Static(c.clone())),
                    unit: per.clone(),
                };
                self.validate_vt(&vt, sp)?;
                Ty::scalar(vt)
            }
            ExprKind::Qty(_, u) => {
                let vt = VT::Num { ccy: None, unit: u.clone() };
                self.validate_vt(&vt, sp)?;
                Ty::scalar(vt)
            }
            ExprKind::Str(_) => Ty::scalar(VT::Text),
            ExprKind::Bool(_) => Ty::scalar(VT::Bool),
            ExprKind::Blank => Ty::scalar(VT::Blank),
            ExprKind::Date(s) => {
                Date::parse(s).map_err(|e| e.span(None, sp.line, sp.col))?;
                Ty::scalar(VT::Date)
            }
            ExprKind::TimeLit(t) => {
                if self.cm.calendar().resolve(t).is_none() {
                    return Err(self.err(Code::Domain, format!("@{t} is not a period of the calendar"), sp));
                }
                Ty::scalar(VT::Member(self.cm.time_dim.clone()))
            }
            ExprKind::DayCount(_) => Ty::scalar(VT::DayCount),
            ExprKind::Interval(..) => Ty::scalar(VT::Interval),
            ExprKind::MemberLit { dim, .. } => {
                let d = dim.split('.').next().unwrap_or(dim);
                if !self.cm.dims.contains_key(d) {
                    return Err(self.err(Code::Name, format!("unknown dimension `{d}`"), sp));
                }
                Ty::scalar(VT::Member(d.to_string()))
            }
            ExprKind::Ref(n) => self.reference(n, env, sp)?,
            ExprKind::Attr(base, name) => self.attr(base, name, env, sp)?,
            ExprKind::Neg(x) => {
                let t = self.ty(x, env)?;
                if !t.vt.is_num() {
                    return Err(self.err(Code::Type, format!("cannot negate {}", t.vt), sp));
                }
                t
            }
            ExprKind::Not(x) => {
                let t = self.ty(x, env)?;
                if t.vt != VT::Bool {
                    return Err(self.err(Code::Type, format!("`not` needs a bool, not {}", t.vt), sp));
                }
                t
            }
            ExprKind::Bin(op, a, b) => {
                let ta = self.ty(a, env)?;
                let tb = self.ty(b, env)?;
                self.binary(*op, ta, tb, sp)?
            }
            ExprKind::If { arms, else_, .. } => {
                let mut shape = Shape::new();
                let mut out: Option<Ty> = None;
                for (c, v) in arms {
                    let tc = self.ty(c, env)?;
                    if tc.vt != VT::Bool {
                        return Err(self.err(Code::Type, format!("an `if` condition must be bool, not {}", tc.vt), c.span));
                    }
                    self.align(&mut shape, &tc.shape, sp)?;
                    let tv = self.ty(v, env)?;
                    out = Some(self.unify_branch(out, tv, sp)?);
                }
                let te = self.ty(else_, env)?;
                let mut t = self.unify_branch(out, te, sp)?;
                let s = t.shape.clone();
                self.align(&mut shape, &s, sp)?;
                t.shape = shape;
                t
            }
            ExprKind::Let { binds, body } => {
                let n0 = env.lets.len();
                for (n, x) in binds {
                    let t = self.ty(x, env)?;
                    env.lets.push((n.clone(), t));
                }
                let t = self.ty(body, env)?;
                env.lets.truncate(n0);
                t
            }
            ExprKind::Call { name, args } => self.call(name, args, env, sp)?,
            ExprKind::Index { base, sels, .. } => self.index(base, sels, env, sp)?,
            ExprKind::IsBlank { e, .. } => {
                let t = self.ty(e, env)?;
                Ty {
                    vt: VT::Bool,
                    shape: t.shape,
                    class: Class::Intensive,
                }
            }
            ExprKind::In { e, list } => {
                let t = self.ty(e, env)?;
                let mut shape = t.shape.clone();
                for x in list {
                    let tx = self.ty(x, env)?;
                    self.align(&mut shape, &tx.shape, sp)?;
                }
                Ty {
                    vt: VT::Bool,
                    shape,
                    class: Class::Intensive,
                }
            }
            ExprKind::List(xs) => {
                let mut shape = Shape::new();
                let mut vt = VT::Blank;
                for x in xs {
                    let t = self.ty(x, env)?;
                    self.align(&mut shape, &t.shape, sp)?;
                    vt = t.vt;
                }
                Ty {
                    vt,
                    shape,
                    class: Class::Intensive,
                }
            }
        })
    }

    fn unify_branch(&self, prev: Option<Ty>, t: Ty, sp: Span) -> Result<Ty> {
        let Some(p) = prev else { return Ok(t) };
        if p.vt == VT::Blank {
            return Ok(Ty {
                shape: merge_shapes(&p.shape, &t.shape),
                ..t
            });
        }
        if t.vt == VT::Blank {
            return Ok(Ty {
                shape: merge_shapes(&p.shape, &t.shape),
                ..p
            });
        }
        if !vt_compatible(&p.vt, &t.vt) {
            return Err(self.err(Code::Type, format!("`if` branches differ: {} and {}", p.vt, t.vt), sp));
        }
        Ok(Ty {
            vt: p.vt,
            shape: merge_shapes(&p.shape, &t.shape),
            class: merge_class(p.class, t.class),
        })
    }

    fn reference(&mut self, n: &str, env: &mut Env, sp: Span) -> Result<Ty> {
        if let Some((_, t)) = env.lets.iter().rev().find(|(k, _)| k == n) {
            return Ok(t.clone());
        }
        if let Some(t) = env.params.get(n) {
            return Ok(t.clone());
        }
        if self.cm.nodes.contains_key(n) {
            if env.current.as_deref() == Some(n) && env.offset >= 0 && env.version.is_none() {
                return Err(self
                    .err(Code::Cycle, format!("{n} refers to itself in the same period"), sp)
                    .fix(format!("Use prev({n}) for last period's value, or declare a solve block.")));
            }
            let t = self.node(n)?;
            env.deps.push(Dep {
                node: n.to_string(),
                offset: env.offset,
                over_time: env.over_time,
                forward: env.forward,
                version: env.version.clone(),
            });
            let node = &self.cm.nodes[n];
            if node.is_metric() && env.current.as_ref().is_some_and(|c| self.cm.nodes.get(c).is_some_and(|x| !x.is_metric())) {
                return Err(self.err(
                    Code::Type,
                    format!("measure formulas cannot use metric {n}; metrics exist only at query grain"),
                    sp,
                ));
            }
            return Ok(t);
        }
        if let Some(d) = self.cm.dims.get(n) {
            let mut s = Shape::new();
            s.insert(d.name.clone(), None);
            return Ok(Ty {
                vt: VT::Member(d.name.clone()),
                shape: s,
                class: Class::Intensive,
            });
        }
        if self.cm.versions.contains_key(n) {
            return Ok(Ty::scalar(VT::Member("Version".into())));
        }
        if self.cm.relations.contains_key(n) {
            return Ok(Ty::scalar(VT::Text));
        }
        // Bare identifiers used as enum-like arguments (rate types, methods) are text.
        if matches!(
            n,
            "closing"
                | "average"
                | "historical"
                | "spot"
                | "budget"
                | "even"
                | "days"
                | "straight_line"
                | "declining"
                | "sum"
                | "avg"
                | "half_away"
                | "half_even"
                | "half_up"
                | "down"
                | "floor"
                | "ceiling"
        ) {
            return Ok(Ty::scalar(VT::Text));
        }
        Err(self.err(Code::Name, format!("unknown name `{n}`"), sp))
    }

    fn attr(&mut self, base: &Expr, name: &str, env: &mut Env, sp: Span) -> Result<Ty> {
        if let ExprKind::Ref(d) = &*base.kind
            && let Some(di) = self.cm.dims.get(d)
            && !self.cm.nodes.contains_key(d)
        {
            if let Some(te) = di.attrs.get(name) {
                let mut s = Shape::new();
                s.insert(d.clone(), None);
                return Ok(Ty {
                    vt: vt_of(te),
                    shape: s,
                    class: Class::Intensive,
                });
            }
            if di.levels.contains_key(name) {
                let mut s = Shape::new();
                s.insert(d.clone(), None);
                return Ok(Ty {
                    vt: VT::Text,
                    shape: s,
                    class: Class::Intensive,
                });
            }
            // An unquoted member key.
            return Ok(Ty::scalar(VT::Member(d.clone())));
        }
        let bt = self.ty(base, env)?;
        if let VT::Member(d) = &bt.vt
            && let Some(di) = self.cm.dims.get(d)
            && let Some(te) = di.attrs.get(name)
        {
            return Ok(Ty {
                vt: vt_of(te),
                shape: bt.shape,
                class: Class::Intensive,
            });
        }
        Err(self.err(Code::Name, format!("no attribute `{name}` here"), sp))
    }

    fn align(&self, acc: &mut Shape, s: &Shape, sp: Span) -> Result<()> {
        for (d, l) in s {
            match acc.get(d) {
                Some(al) if al != l => {
                    return Err(self
                        .err(
                            Code::Shape,
                            format!(
                                "{d} is at two different levels ({} and {})",
                                al.as_deref().unwrap_or("leaf"),
                                l.as_deref().unwrap_or("leaf")
                            ),
                            sp,
                        )
                        .fix("Aggregate the finer side with sum(... by ...) first."));
                }
                _ => {
                    acc.insert(d.clone(), l.clone());
                }
            }
        }
        Ok(())
    }

    fn binary(&mut self, op: BinOp, a: Ty, b: Ty, sp: Span) -> Result<Ty> {
        let mut shape = a.shape.clone();
        self.align(&mut shape, &b.shape, sp)?;
        let (va, vb) = (&a.vt, &b.vt);
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Coalesce => {
                let vt = if *va == VT::Blank {
                    vb.clone()
                } else if *vb == VT::Blank || vt_compatible(va, vb) {
                    va.clone()
                } else {
                    let code = if matches!((va, vb), (VT::Num { ccy: Some(x), .. }, VT::Num { ccy: Some(y), .. }) if x != y) {
                        Code::Currency
                    } else {
                        Code::Unit
                    };
                    return Err(self.err(code, format!("cannot combine {va} and {vb}"), sp));
                };
                if op != BinOp::Coalesce && !vt.is_num() && vt != VT::Blank && vt != VT::Date {
                    return Err(self.err(Code::Type, format!("cannot add {vt}"), sp));
                }
                for (t, other) in [(&a, &b), (&b, &a)] {
                    if t.class != Class::Intensive && !t.shape.is_empty() {
                        for d in shape.keys() {
                            if !t.shape.contains_key(d) {
                                let what = if other.shape.contains_key(d) {
                                    "would be copied across"
                                } else {
                                    "is missing"
                                };
                                return Err(self
                                    .err(
                                        Code::Replicate,
                                        format!("a {} value over {} {what} {d}", class_name(t.class), shape_text(&t.shape)),
                                        sp,
                                    )
                                    .fix(format!(
                                        "Aggregate the other side over {d} first, or split this value with allocate(..., to: {d}, by: ...)."
                                    )));
                            }
                        }
                    }
                }
                Ok(Ty {
                    vt,
                    shape,
                    class: merge_class(a.class, b.class),
                })
            }
            BinOp::Mul | BinOp::Div => {
                let (VT::Num { ccy: ca, unit: ua }, VT::Num { ccy: cb, unit: ub }) = (va, vb) else {
                    if *va == VT::Blank || *vb == VT::Blank {
                        return Ok(Ty {
                            vt: VT::Blank,
                            shape,
                            class: Class::Intensive,
                        });
                    }
                    return Err(self.err(Code::Type, format!("cannot multiply or divide {va} and {vb}"), sp));
                };
                let (ccy, unit) = if op == BinOp::Mul {
                    if ca.is_some() && cb.is_some() {
                        return Err(self.err(Code::Unit, format!("money × money has no meaning ({va} × {vb})"), sp));
                    }
                    (ca.clone().or_else(|| cb.clone()), ua.mul(ub))
                } else {
                    match (ca, cb) {
                        (Some(x), Some(y)) if x == y => (None, ua.div(ub)),
                        (Some(_), Some(_)) => return Err(self.err(Code::Currency, format!("cannot divide {va} by {vb}; convert with fx() first"), sp)),
                        (None, Some(_)) => return Err(self.err(Code::Unit, format!("dividing by money ({vb}) gives a per-currency unit"), sp)),
                        _ => (ca.clone(), ua.div(ub)),
                    }
                };
                // Replication: an additive operand missing a result dimension is allowed only
                // when the other operand is intensive and carries that dimension.
                for (t, o) in [(&a, &b), (&b, &a)] {
                    if t.class != Class::Intensive && !t.shape.is_empty() {
                        for d in shape.keys() {
                            if !t.shape.contains_key(d) && !(o.class == Class::Intensive && o.shape.contains_key(d)) {
                                return Err(self.err(
                                    Code::Replicate,
                                    format!("a {} value over {} would be copied across {d}", class_name(t.class), shape_text(&t.shape)),
                                    sp,
                                ));
                            }
                        }
                    }
                }
                let vt = VT::Num { ccy, unit };
                let class = match (a.class, b.class, op) {
                    (Class::Intensive, Class::Intensive, _) => Class::Intensive,
                    (x, Class::Intensive, _) => x,
                    (Class::Intensive, y, BinOp::Mul) => y,
                    (Class::Intensive, _, _) => Class::Intensive,
                    (_, _, BinOp::Div) => Class::Intensive,
                    (x, y, _) => merge_class(x, y),
                };
                let class = if !vt.is_money() && matches!(&vt, VT::Num{unit,..} if !unit.denominator().is_empty()) {
                    Class::Intensive
                } else {
                    class
                };
                Ok(Ty { vt, shape, class })
            }
            BinOp::Pow => {
                if !va.is_dimensionless() || !vb.is_dimensionless() {
                    return Err(self.err(Code::Unit, "^ needs dimensionless numbers", sp));
                }
                Ok(Ty {
                    vt: VT::number(),
                    shape,
                    class: Class::Intensive,
                })
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let ok =
                    *va == VT::Blank || *vb == VT::Blank || vt_compatible(va, vb) || matches!((va, vb), (VT::Member(_), VT::Text) | (VT::Text, VT::Member(_)));
                if !ok {
                    return Err(self.err(Code::Type, format!("cannot compare {va} with {vb}"), sp));
                }
                Ok(Ty {
                    vt: VT::Bool,
                    shape,
                    class: Class::Intensive,
                })
            }
            BinOp::And | BinOp::Or => {
                if *va != VT::Bool || *vb != VT::Bool {
                    return Err(self.err(Code::Type, "`and`/`or` need bool operands", sp));
                }
                Ok(Ty {
                    vt: VT::Bool,
                    shape,
                    class: Class::Intensive,
                })
            }
        }
    }

    fn dims_of(&self, refs: &[DimRef]) -> Result<()> {
        for r in refs {
            if !self.cm.dims.contains_key(&r.dim) {
                return Err(self.err(Code::Name, format!("unknown dimension `{}`", r.dim), r.span));
            }
        }
        Ok(())
    }

    /// Shape after aggregating `t` `over` and/or `by`.
    fn aggregate(&self, t: &Ty, over: Option<&Vec<DimRef>>, by: Option<&Vec<DimRef>>, sp: Span, env: &mut Env) -> Result<Shape> {
        // Aggregating over the dimension a currency depends on mixes currencies (spec 05 §5).
        if let VT::Num {
            ccy: Some(Ccy::Dep(dd, _)), ..
        } = &t.vt
        {
            for d in over.into_iter().flatten().chain(by.into_iter().flatten()) {
                if &d.dim == dd {
                    return Err(self
                        .err(
                            Code::Currency,
                            format!("the currency of this value depends on {dd}; aggregating over {dd} would add different currencies"),
                            sp,
                        )
                        .fix("Convert first: sum(fx(x, to: USD, rate: average) over ...)."));
                }
            }
        }
        let mut s = t.shape.clone();
        if let Some(over) = over {
            self.dims_of(over)?;
            for d in over {
                if d.dim == self.cm.time_dim {
                    env.over_time = true;
                }
                s.remove(&d.dim);
            }
        }
        if let Some(by) = by {
            self.dims_of(by)?;
            for d in by {
                let di = &self.cm.dims[&d.dim];
                if d.dim == self.cm.time_dim {
                    env.over_time = true;
                }
                match &d.level {
                    Some(l) if di.levels.contains_key(l) => {
                        s.insert(d.dim.clone(), Some(l.clone()));
                    }
                    Some(a) => match di.attrs.get(a) {
                        Some(TypeExpr::Member(target)) => {
                            s.remove(&d.dim);
                            s.insert(target.clone(), None);
                        }
                        _ => return Err(self.err(Code::Name, format!("{} has no level or member attribute `{a}`", d.dim), d.span)),
                    },
                    None => {
                        s.insert(d.dim.clone(), None);
                    }
                }
            }
        }
        let _ = sp;
        Ok(s)
    }

    fn arg<'b>(&self, args: &'b [Arg], pos: usize, name: &str) -> Option<&'b Arg> {
        args.iter()
            .find(|a| a.name.as_deref() == Some(name))
            .or_else(|| args.iter().filter(|a| a.name.is_none()).nth(pos))
    }

    fn need<'b>(&self, args: &'b [Arg], pos: usize, name: &str, f: &str, sp: Span) -> Result<&'b Arg> {
        self.arg(args, pos, name)
            .ok_or_else(|| self.err(Code::Type, format!("{f}() needs argument `{name}`"), sp))
    }

    fn call(&mut self, f: &str, args: &[Arg], env: &mut Env, sp: Span) -> Result<Ty> {
        let a0 = |s: &mut Self, env: &mut Env| -> Result<Ty> {
            let a = s.need(args, 0, "x", f, sp)?;
            s.ty(&a.value, env)
        };
        match f {
            "sum" | "avg" | "min" | "max" | "count" | "count_distinct" | "first" | "last" | "median" | "percentile" | "agg" => {
                let a = self.need(args, 0, "x", f, sp)?.clone();
                let saved = env.over_time;
                let t = self.ty(&a.value, env)?;
                if a.over.is_none() && a.by.is_none() {
                    return Err(self
                        .err(Code::Type, format!("{f}() needs `over` or `by`"), sp)
                        .fix(format!("{f}(x over Dim) or {f}(x by Dim.Level)")));
                }
                if matches!(f, "sum" | "agg") && t.class == Class::Intensive && t.vt.is_num() {
                    return Err(self
                        .err(
                            Code::Aggregate,
                            format!("cannot sum an intensive value ({}): prices, rates and ratios do not add", t.vt),
                            sp,
                        )
                        .fix("Use wavg(x, weight: w over D), avg(...), or a metric computed from summed parts."));
                }
                let shape = self.aggregate(&t, a.over.as_ref(), a.by.as_ref(), sp, env)?;
                env.over_time = saved || env.over_time;
                let (vt, class) = match f {
                    "count" | "count_distinct" => (VT::number(), Class::Flow),
                    "avg" | "median" | "percentile" => (t.vt.clone(), Class::Intensive),
                    _ => (t.vt.clone(), t.class),
                };
                Ok(Ty { vt, shape, class })
            }
            "wavg" => {
                let a = self.need(args, 0, "x", f, sp)?.clone();
                let t = self.ty(&a.value, env)?;
                let w = self.need(args, 1, "weight", f, sp)?.clone();
                let wt = self.ty(&w.value, env)?;
                if !wt.vt.is_num() {
                    return Err(self.err(Code::Type, "wavg weight must be numeric", sp));
                }
                let shape = self.aggregate(&t, w.over.as_ref().or(a.over.as_ref()), w.by.as_ref().or(a.by.as_ref()), sp, env)?;
                Ok(Ty {
                    vt: t.vt,
                    shape,
                    class: Class::Intensive,
                })
            }
            "total" => {
                let t = a0(self, env)?;
                let shape: Shape = t
                    .shape
                    .iter()
                    .filter(|(d, _)| **d == self.cm.time_dim)
                    .map(|(a, b)| (a.clone(), b.clone()))
                    .collect();
                if t.class == Class::Intensive && t.vt.is_num() {
                    return Err(self.err(Code::Aggregate, "cannot total an intensive value", sp));
                }
                Ok(Ty { shape, ..t })
            }
            "prev" | "next" | "shift" | "ago" => {
                let a = self.need(args, 0, "x", f, sp)?.clone();
                let n = self.arg(args, 1, "n").map(|x| x.value.clone());
                let k: i64 = match (f, n.as_ref().map(|e| &*e.kind)) {
                    ("ago", Some(ExprKind::Interval(d, u))) => {
                        let per_year = 12;
                        let m = d.to_i64().unwrap_or(1);
                        -(match u.as_str() {
                            "year" => m * per_year,
                            "quarter" => m * 3,
                            _ => m,
                        })
                    }
                    ("ago", _) => return Err(self.err(Code::Type, "ago() needs an interval like `1 year`", sp)),
                    (_, Some(ExprKind::Num(d))) => d.to_i64().ok_or_else(|| self.err(Code::Type, "offset must be an integer", sp))?,
                    (_, Some(ExprKind::Neg(x))) => match &*x.kind {
                        ExprKind::Num(d) => -d.to_i64().unwrap_or(0),
                        _ => return Err(self.err(Code::Type, "offset must be an integer literal", sp)),
                    },
                    (_, None) => 1,
                    _ => return Err(self.err(Code::Type, "offset must be an integer literal", sp)),
                };
                let delta = match f {
                    "prev" => -k,
                    "next" => k,
                    "shift" => k,
                    _ => k,
                };
                if delta == 0 {
                    return Err(self.err(Code::Type, "a time offset of 0 is the value itself", sp));
                }
                let (so, sf) = (env.offset, env.forward);
                env.offset += delta;
                if delta > 0 {
                    env.forward = true;
                }
                let t = self.ty(&a.value, env)?;
                env.offset = so;
                env.forward = sf;
                if let Some(d) = self.arg(args, 2, "default") {
                    let dt = self.ty(&d.value.clone(), env)?;
                    if dt.vt != VT::Blank && !vt_compatible(&t.vt, &dt.vt) {
                        return Err(self.err(Code::Type, format!("default of {f}() must be {}, not {}", t.vt, dt.vt), sp));
                    }
                    let mut shape = t.shape.clone();
                    self.align(&mut shape, &dt.shape, sp)?;
                    return Ok(Ty { shape, ..t });
                }
                Ok(t)
            }
            "ytd" | "qtd" | "htd" | "ltm" | "cum" | "rolling" => {
                let saved = env.over_time;
                env.over_time = true;
                let t = a0(self, env)?;
                env.over_time = saved;
                if t.class == Class::Stock {
                    return Err(self.err(Code::Aggregate, format!("{f}() of a stock: a balance is already a level"), sp));
                }
                if t.class == Class::Intensive && t.vt.is_num() && f != "rolling" {
                    return Err(self.err(Code::Aggregate, format!("{f}() of an intensive value"), sp));
                }
                Ok(t)
            }
            "opening" | "closing" | "movement" => {
                let saved = env.offset;
                if f == "opening" {
                    env.offset -= 1;
                }
                let t = a0(self, env)?;
                env.offset = saved;
                if t.class != Class::Stock {
                    return Err(self.err(Code::Type, format!("{f}() needs a stock"), sp));
                }
                Ok(if f == "movement" { Ty { class: Class::Flow, ..t } } else { t })
            }
            "yearfrac" | "days" | "is_actual" => {
                let mut s = Shape::new();
                s.insert(self.cm.time_dim.clone(), None);
                for a in args {
                    self.ty(&a.value, env)?;
                }
                Ok(Ty {
                    vt: if f == "is_actual" { VT::Bool } else { VT::number() },
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "in_period" | "days_overlap" => {
                let mut s = Shape::new();
                s.insert(self.cm.time_dim.clone(), None);
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    self.align(&mut s, &t.shape, sp)?;
                }
                Ok(Ty {
                    vt: if f == "in_period" { VT::Bool } else { VT::number() },
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "period_of" => {
                let t = a0(self, env)?;
                Ok(Ty {
                    vt: VT::Member(self.cm.time_dim.clone()),
                    shape: t.shape,
                    class: Class::Intensive,
                })
            }
            "abs" | "floor" | "ceiling" | "trunc" | "round" | "round_to" | "sign" => {
                let t = a0(self, env)?;
                for a in args.iter().skip(1) {
                    self.ty(&a.value, env)?;
                }
                if !t.vt.is_num() {
                    return Err(self.err(Code::Type, format!("{f}() needs a number"), sp));
                }
                Ok(if f == "sign" {
                    Ty {
                        vt: VT::number(),
                        class: Class::Intensive,
                        ..t
                    }
                } else {
                    t
                })
            }
            "min_of" | "max_of" | "avg_of" | "clamp" | "coalesce" => {
                let mut out: Option<Ty> = None;
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    out = Some(match out {
                        None => t,
                        Some(p) => self.binary(BinOp::Coalesce, p, t, sp)?,
                    });
                }
                out.ok_or_else(|| self.err(Code::Type, format!("{f}() needs arguments"), sp))
            }
            "safe_div" => {
                let a = self.ty(&self.need(args, 0, "a", f, sp)?.value.clone(), env)?;
                let b = self.ty(&self.need(args, 1, "b", f, sp)?.value.clone(), env)?;
                let t = self.binary(BinOp::Div, a, b, sp)?;
                if let Some(e) = self.arg(args, 2, "else") {
                    let et = self.ty(&e.value.clone(), env)?;
                    if et.vt != VT::Blank && !vt_compatible(&et.vt, &t.vt) {
                        return Err(self.err(Code::Type, format!("safe_div else: must be {}", t.vt), sp));
                    }
                }
                Ok(t)
            }
            "percent_change" | "cagr" => {
                let mut s = Shape::new();
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    self.align(&mut s, &t.shape, sp)?;
                }
                Ok(Ty {
                    vt: VT::number(),
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "pow" | "sqrt" | "exp" | "ln" | "log10" | "mod" => {
                let mut s = Shape::new();
                let mut first = None;
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    self.align(&mut s, &t.shape, sp)?;
                    first.get_or_insert(t);
                }
                let vt = if f == "mod" {
                    first.map(|t| t.vt).unwrap_or_else(VT::number)
                } else {
                    VT::number()
                };
                Ok(Ty {
                    vt,
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "is_blank" => {
                let t = a0(self, env)?;
                Ok(Ty {
                    vt: VT::Bool,
                    shape: t.shape,
                    class: Class::Intensive,
                })
            }
            "spread" | "spread_even" | "spread_days" | "allocate" => {
                let total = self.ty(&self.need(args, 0, "total", f, sp)?.value.clone(), env)?;
                let target = self
                    .arg(args, 99, if f == "allocate" { "to" } else { "over" })
                    .ok_or_else(|| self.err(Code::Type, format!("{f}() needs `{}: Dim`", if f == "allocate" { "to" } else { "over" }), sp))?;
                let dim = match &*target.value.kind {
                    ExprKind::Ref(d) if self.cm.dims.contains_key(d) => d.clone(),
                    _ => return Err(self.err(Code::Type, format!("{f}(): the target must be a dimension"), sp)),
                };
                let mut shape = total.shape.clone();
                if shape.contains_key(&dim) {
                    return Err(self.err(Code::Shape, format!("{f}(): the total already has dimension {dim}"), sp));
                }
                shape.insert(dim.clone(), None);
                if let Some(w) = self.arg(args, 99, "by") {
                    let wt = self.ty(&w.value.clone(), env)?;
                    if !wt.vt.is_num() {
                        return Err(self.err(Code::Type, format!("{f}(): weights must be numeric"), sp));
                    }
                    if !wt.shape.contains_key(&dim) {
                        return Err(self.err(Code::Shape, format!("{f}(): the weights must have dimension {dim}"), sp));
                    }
                    self.align(&mut shape, &wt.shape, sp)?;
                } else if f == "spread" || f == "allocate" {
                    return Err(self.err(Code::Type, format!("{f}() needs `by:` weights"), sp));
                }
                if dim == self.cm.time_dim {
                    env.over_time = true;
                }
                Ok(Ty {
                    vt: total.vt,
                    shape,
                    class: if total.class == Class::Intensive { Class::Flow } else { total.class },
                })
            }
            "round_preserving" => {
                let a = self.need(args, 0, "x", f, sp)?.clone();
                let t = self.ty(&a.value, env)?;
                Ok(t)
            }
            "fx" => {
                let t = a0(self, env)?;
                let to = self.arg(args, 99, "to").ok_or_else(|| self.err(Code::Type, "fx() needs `to: CCY`", sp))?;
                let code = match &*to.value.kind {
                    ExprKind::Ref(c) if ftern_types::currency::is_code(c) => c.clone(),
                    ExprKind::Str(c) => c.clone(),
                    _ => return Err(self.err(Code::Type, "fx() `to:` must be a currency code", sp)),
                };
                let VT::Num { ccy: Some(_), unit } = t.vt else {
                    return Err(self.err(Code::Type, format!("fx() converts money, not {}", t.vt), sp));
                };
                let mut shape = t.shape;
                if self.cm.dims.contains_key(&self.cm.time_dim) {
                    shape.insert(self.cm.time_dim.clone(), None);
                }
                Ok(Ty {
                    vt: VT::Num {
                        ccy: Some(Ccy::Static(code)),
                        unit,
                    },
                    shape,
                    class: t.class,
                })
            }
            // Working-capital drivers (spec 10 §5): a flow over Time in, a flow (or, with
            // `output: closing`, the balance) out. They read earlier periods of the flow.
            "collections_dso" | "payments_dpo" | "inventory_dio" | "deferred_billing" => {
                let flow = self.need(args, 0, "x", f, sp)?.clone();
                let saved = env.over_time;
                env.over_time = true;
                let t = self.ty(&flow.value, env)?;
                env.over_time = saved;
                if !t.vt.is_num() {
                    return Err(self.err(Code::Type, format!("{f}() needs a money or number flow, not {}", t.vt), sp));
                }
                if !t.shape.contains_key(&self.cm.time_dim) {
                    return Err(self.err(Code::Shape, format!("{f}() needs a flow over {}", self.cm.time_dim), sp));
                }
                if t.class != Class::Flow {
                    return Err(self.err(Code::Type, format!("{f}() needs a flow, not a {}", crate::types::class_name(t.class)), sp));
                }
                let outputs: &[&str] = if f == "deferred_billing" {
                    &["billings", "revenue", "closing"]
                } else {
                    &["flow", "closing"]
                };
                let mut output = outputs[0];
                let mut shape = t.shape.clone();
                for (i, a) in args.iter().enumerate() {
                    let pos = args[..i].iter().filter(|x| x.name.is_none()).count();
                    let word = |a: &Arg| match &*a.value.kind {
                        ExprKind::Ref(w) => Some(w.clone()),
                        _ => None,
                    };
                    match (a.name.as_deref(), pos) {
                        (Some("output"), _) => {
                            let w = word(a).unwrap_or_default();
                            output = outputs
                                .iter()
                                .find(|o| **o == w)
                                .ok_or_else(|| self.err(Code::Type, format!("{f}() output must be one of {}", outputs.join(", ")), sp))?;
                        }
                        (Some("terms"), _) | (None, 1) if f == "deferred_billing" => {
                            if !matches!(word(a).as_deref(), Some("annual" | "quarterly" | "monthly" | "upfront")) {
                                return Err(self.err(Code::Type, "deferred_billing() terms must be annual, quarterly, monthly or upfront", sp));
                            }
                        }
                        (Some("x"), _) | (None, 0) => {}
                        _ => {
                            let at = self.ty(&a.value, env)?;
                            let opening = matches!((a.name.as_deref(), pos), (Some("opening"), _) | (None, 2)) && f != "deferred_billing";
                            if opening && !vt_compatible(&t.vt, &at.vt) {
                                return Err(self.err(Code::Type, format!("{f}() opening balance must be {}, not {}", t.vt, at.vt), sp));
                            }
                            if !opening && !at.vt.is_num() {
                                return Err(self.err(Code::Type, format!("{f}() needs a number here, not {}", at.vt), sp));
                            }
                            self.align(&mut shape, &at.shape, sp)?;
                        }
                    }
                }
                let class = if output == "closing" { Class::Stock } else { Class::Flow };
                Ok(Ty { vt: t.vt, shape, class })
            }
            "pmt" | "ipmt" | "ppmt" | "npv" | "xnpv" | "irr" | "xirr" | "accrue" | "depreciate" => {
                let mut s = Shape::new();
                let mut money: Option<VT> = None;
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    if t.vt.is_money() && money.is_none() {
                        money = Some(t.vt.clone());
                    }
                    self.align(&mut s, &t.shape, sp)?;
                }
                if matches!(f, "npv" | "irr" | "xnpv" | "xirr") {
                    s.remove(&self.cm.time_dim);
                    env.over_time = true;
                }
                let vt = if matches!(f, "irr" | "xirr") {
                    VT::number()
                } else {
                    money.unwrap_or_else(VT::number)
                };
                let class = if matches!(f, "irr" | "xirr") { Class::Intensive } else { Class::Flow };
                Ok(Ty { vt, shape: s, class })
            }
            "concat" | "upper" | "lower" | "key" | "name" | "label" => {
                let mut s = Shape::new();
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    self.align(&mut s, &t.shape, sp)?;
                }
                Ok(Ty {
                    vt: VT::Text,
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "starts_with" | "contains" | "is_member" | "exists" => {
                let mut s = Shape::new();
                for a in args {
                    let t = self.ty(&a.value, env)?;
                    self.align(&mut s, &t.shape, sp)?;
                }
                if f == "exists"
                    && let Some(a) = args.first()
                    && let ExprKind::Ref(r) = &*a.value.kind
                    && let Some(rel) = self.cm.relations.get(r)
                {
                    for d in &rel.dims {
                        s.insert(d.clone(), None);
                    }
                }
                Ok(Ty {
                    vt: VT::Bool,
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "lookup" => {
                let r = self.need(args, 0, "relation", f, sp)?;
                let ExprKind::Ref(rn) = &*r.value.kind else {
                    return Err(self.err(Code::Type, "lookup() needs a relation name", sp));
                };
                let rel = self
                    .cm
                    .relations
                    .get(rn)
                    .ok_or_else(|| self.err(Code::Name, format!("unknown relation {rn}"), sp))?
                    .clone();
                let at = self.need(args, 1, "attribute", f, sp)?;
                let an = match &*at.value.kind {
                    ExprKind::Ref(x) | ExprKind::Str(x) => x.clone(),
                    _ => return Err(self.err(Code::Type, "lookup() attribute must be a name", sp)),
                };
                let te = rel
                    .attributes
                    .iter()
                    .find(|(n, _)| *n == an)
                    .map(|(_, t)| t.clone())
                    .ok_or_else(|| self.err(Code::Name, format!("relation {rn} has no attribute {an}"), sp))?;
                let mut s = Shape::new();
                for d in &rel.dims {
                    s.insert(d.clone(), None);
                }
                Ok(Ty {
                    vt: vt_of(&te),
                    shape: s,
                    class: Class::Intensive,
                })
            }
            "convert" => {
                let t = a0(self, env)?;
                let to = self.need(args, 1, "to", f, sp)?;
                let ExprKind::Ref(u) = &*to.value.kind else {
                    return Err(self.err(Code::Type, "convert() needs `to: unit`", sp));
                };
                let VT::Num { ccy, .. } = t.vt else {
                    return Err(self.err(Code::Type, "convert() needs a quantity", sp));
                };
                Ok(Ty {
                    vt: VT::Num { ccy, unit: UnitSig::of(u) },
                    ..t
                })
            }
            "rank" | "top" => {
                let a = self.need(args, 0, "x", f, sp)?.clone();
                let t = self.ty(&a.value, env)?;
                Ok(Ty {
                    vt: if f == "top" { VT::Bool } else { VT::number() },
                    shape: t.shape,
                    class: Class::Intensive,
                })
            }
            _ => {
                if let Some(fd) = self.cm.fns.get(f).cloned() {
                    // Argument types against parameter types, in a scratch environment: the
                    // real dependencies come from typing the inlined body below.
                    let mut scratch = Env {
                        lets: env.lets.clone(),
                        params: env.params.clone(),
                        ..Env::default()
                    };
                    let bound = crate::inline::inline_call(&fd, args).map_err(|e| self.err(e.code, e.message, sp))?;
                    let by_param = crate::inline::bind(&fd, args).map_err(|e| self.err(e.code, e.message, sp))?;
                    let mut vars: BTreeMap<String, Ccy> = BTreeMap::new();
                    let mut arg_shape = Shape::new();
                    for (pn, pt) in &fd.params {
                        let arg = by_param[pn].clone();
                        let t = self.ty(&arg, &mut scratch)?;
                        let want = vt_of(pt);
                        if let (
                            VT::Num {
                                ccy: Some(Ccy::Var(v)),
                                unit: wu,
                            },
                            VT::Num { ccy: Some(c), unit: gu },
                        ) = (&want, &t.vt)
                        {
                            if wu != gu {
                                return Err(self.err(Code::Unit, format!("{f}(): argument {pn} must be {want}, not {}", t.vt), sp));
                            }
                            if let Some(prev) = vars.get(v)
                                && prev != c
                            {
                                return Err(self.err(Code::Currency, format!("{f}(): {v} is both {prev} and {c}"), sp));
                            }
                            vars.insert(v.clone(), c.clone());
                        } else if t.vt != VT::Blank && !vt_compatible(&want, &t.vt) {
                            return Err(self.err(Code::Type, format!("{f}(): argument {pn} must be {want}, not {}", t.vt), sp));
                        }
                        self.align(&mut arg_shape, &t.shape, sp)?;
                    }
                    // Call by name: the body with the arguments substituted (spec 05 §4.9).
                    let body = self.ty(&bound, env).map_err(|mut e| {
                        e.message = format!("in {f}(): {}", e.message);
                        e
                    })?;
                    let mut vt = vt_of(&fd.ret);
                    if let VT::Num { ccy: Some(Ccy::Var(v)), unit } = &vt {
                        match vars.get(v) {
                            Some(c) => {
                                vt = VT::Num {
                                    ccy: Some(c.clone()),
                                    unit: unit.clone(),
                                }
                            }
                            None => vt = body.vt.clone(),
                        }
                    }
                    if body.vt != VT::Blank && !vt_compatible(&vt, &body.vt) {
                        return Err(self
                            .err(Code::Type, format!("{f}() is declared to return {vt}, but its body gives {}", body.vt), sp)
                            .fix(format!("Change the return type of {f} or its body.")));
                    }
                    let mut shape = body.shape.clone();
                    self.align(&mut shape, &arg_shape, sp)?;
                    let class = if vt.default_class() == Class::Intensive {
                        Class::Intensive
                    } else {
                        body.class
                    };
                    return Ok(Ty { vt, shape, class });
                }
                Err(self.err(Code::Name, format!("unknown function `{f}`"), sp))
            }
        }
    }

    fn index(&mut self, base: &Expr, sels: &[Selector], env: &mut Env, sp: Span) -> Result<Ty> {
        // Version selectors change which version the base is read from.
        let mut version = None;
        let mut time_shift: Option<i64> = None;
        for s in sels {
            if s.dim.as_deref() == Some("Version") {
                match &*s.value.kind {
                    ExprKind::Ref(v) if self.cm.versions.contains_key(v) => version = Some(v.clone()),
                    _ => return Err(self.err(Code::Name, "Version: needs a version name", sp)),
                }
            }
            if s.dim.as_deref() == Some(self.cm.time_dim.as_str())
                && let ExprKind::Bin(op @ (BinOp::Add | BinOp::Sub), l, r) = &*s.value.kind
                && matches!(&*l.kind, ExprKind::Ref(t) if *t == self.cm.time_dim)
                && let ExprKind::Num(n) = &*r.kind
            {
                let k = n.to_i64().unwrap_or(0);
                time_shift = Some(if *op == BinOp::Sub { -k } else { k });
            }
        }
        let (sv, so, sf, sot) = (env.version.clone(), env.offset, env.forward, env.over_time);
        if version.is_some() {
            env.version = version;
        }
        if let Some(k) = time_shift {
            env.offset += k;
            if k > 0 {
                env.forward = true;
            }
        }
        let has_time_agg = sels
            .iter()
            .any(|s| matches!(&*s.value.kind, ExprKind::TimeLit(t) if self.cm.calendar().resolve(t).is_some_and(|(a, b)| b - a > 1)));
        if has_time_agg || sels.iter().any(|s| s.dim.as_deref() == Some(self.cm.time_dim.as_str()) && time_shift.is_none()) {
            env.over_time = true;
        }
        let bt = self.ty(base, env)?;
        env.version = sv;
        env.offset = so;
        env.forward = sf;
        env.over_time = sot;
        let mut shape = bt.shape.clone();
        let mut class = bt.class;
        for s in sels {
            if s.dim.as_deref() == Some("Version") || time_shift.is_some() && s.dim.as_deref() == Some(self.cm.time_dim.as_str()) {
                continue;
            }
            let vt = self.ty(&s.value, env)?;
            let dim = match (&s.dim, &vt.vt) {
                (Some(d), _) => d.clone(),
                (None, VT::Member(d)) => d.clone(),
                (None, other) => return Err(self.err(Code::Type, format!("a selector must be a member, not {other}"), s.value.span)),
            };
            if !self.cm.dims.contains_key(&dim) {
                return Err(self.err(Code::Name, format!("unknown dimension `{dim}`"), sp));
            }
            if s.is_in {
                continue;
            }
            if let VT::Member(d) = &vt.vt
                && *d != dim
            {
                return Err(self.err(Code::Type, format!("selector for {dim} is a member of {d}"), s.value.span));
            }
            shape.remove(&dim);
            // A mapping selector carries the dims of its value (e.g. Customer for Customer.region).
            for (d, l) in vt.shape {
                if d != dim {
                    shape.insert(d, l);
                }
            }
            if bt.class == Class::Intensive && bt.vt.is_num() && dim == self.cm.time_dim && has_time_agg {
                class = Class::Intensive;
            }
        }
        Ok(Ty { vt: bt.vt, shape, class })
    }
}

fn merge_shapes(a: &Shape, b: &Shape) -> Shape {
    let mut s = a.clone();
    for (k, v) in b {
        s.entry(k.clone()).or_insert(v.clone());
    }
    s
}

/// Value types are compatible when equal, or when one side is a currency variable.
pub fn vt_compatible(a: &VT, b: &VT) -> bool {
    match (a, b) {
        (VT::Num { ccy: ca, unit: ua }, VT::Num { ccy: cb, unit: ub }) => {
            ua == ub
                && match (ca, cb) {
                    (None, None) => true,
                    (Some(Ccy::Var(_)), Some(_)) | (Some(_), Some(Ccy::Var(_))) => true,
                    (Some(x), Some(y)) => x == y,
                    _ => false,
                }
        }
        (VT::Member(x), VT::Member(y)) => x == y,
        _ => a == b,
    }
}

/// Type an expression against a checked model (queries and API calls use the model's rules).
pub fn type_of(cm: &CheckedModel, e: &Expr) -> Result<Ty> {
    let files = cm.ast.files.clone();
    let mut cx = Checker {
        cm,
        files: &files,
        done: BTreeMap::new(),
        stack: vec![],
    };
    for (n, info) in &cm.nodes {
        cx.done.insert(n.clone(), (info.ty.clone(), info.deps.clone()));
    }
    let mut env = Env::default();
    cx.ty(e, &mut env)
}

/// Type a measure-like expression in the context of a measure (for `explain`).
pub fn deps_of(cm: &CheckedModel, e: &Expr) -> Result<Vec<Dep>> {
    let files = cm.ast.files.clone();
    let mut cx = Checker {
        cm,
        files: &files,
        done: BTreeMap::new(),
        stack: vec![],
    };
    for (n, info) in &cm.nodes {
        cx.done.insert(n.clone(), (info.ty.clone(), info.deps.clone()));
    }
    let mut env = Env::default();
    cx.ty(e, &mut env)?;
    Ok(env.deps)
}

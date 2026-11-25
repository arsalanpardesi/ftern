//! User functions (spec 05 §4.9): validation at declaration and call-by-name inlining.
//!
//! A call `f(a, b)` means the body of `f` with each parameter replaced by its argument
//! expression. Names bound by `let` inside the body are renamed first, so an argument can
//! never be captured by them. Because the argument is substituted rather than evaluated
//! once, `prev(p)` inside a body reads the argument one period earlier, exactly as if the
//! caller had written it out, and the checker sees every time offset (cycle detection stays
//! sound).
//!
//! Rules enforced when a model is checked, whether or not a function is used:
//! - a function does not reuse a built-in's name;
//! - its body names only its parameters, its own `let` bindings, dimensions, members,
//!   versions, relations and enum words: never a measure, input or metric;
//! - it calls only built-ins and other user functions, with no recursion (direct or
//!   mutual);
//! - parameter names are distinct.

use crate::ast::*;
use crate::stdlib::is_builtin;
use ftern_types::{Code, Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Fresh-name counter shared by every inlining, so nested inlinings never reuse a name.
static FRESH: AtomicU64 = AtomicU64::new(0);

/// Enum-like bare words accepted as arguments (rate types, methods, rounding modes,
/// driver outputs and billing terms).
pub const BARE_WORDS: &[&str] = &[
    "closing",
    "average",
    "historical",
    "spot",
    "budget",
    "even",
    "days",
    "straight_line",
    "declining",
    "sum",
    "avg",
    "half_away",
    "half_even",
    "half_up",
    "down",
    "floor",
    "ceiling",
    "flow",
    "billings",
    "revenue",
    "annual",
    "quarterly",
    "monthly",
    "upfront",
    "blank",
    "error",
];

/// What a function body may name besides its parameters.
pub struct Scope<'a> {
    pub nodes: &'a BTreeSet<String>,
    pub dims: &'a BTreeSet<String>,
    pub versions: &'a BTreeSet<String>,
    pub relations: &'a BTreeSet<String>,
    pub time_dim: &'a str,
    /// Source file names, for error positions.
    pub files: &'a [String],
}

fn calls(e: &Expr, out: &mut BTreeSet<String>) {
    walk(e, &mut |x| {
        if let ExprKind::Call { name, .. } = &*x.kind {
            out.insert(name.clone());
        }
    });
}

/// Visit every sub-expression (pre-order).
pub fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match &*e.kind {
        ExprKind::Attr(b, _) | ExprKind::Neg(b) | ExprKind::Not(b) => walk(b, f),
        ExprKind::Bin(_, a, b) => {
            walk(a, f);
            walk(b, f);
        }
        ExprKind::If { arms, else_, .. } => {
            for (c, v) in arms {
                walk(c, f);
                walk(v, f);
            }
            walk(else_, f);
        }
        ExprKind::Let { binds, body } => {
            for (_, x) in binds {
                walk(x, f);
            }
            walk(body, f);
        }
        ExprKind::Call { args, .. } => {
            for a in args {
                walk(&a.value, f);
            }
        }
        ExprKind::Index { base, sels, .. } => {
            walk(base, f);
            for s in sels {
                walk(&s.value, f);
            }
        }
        ExprKind::IsBlank { e, .. } => walk(e, f),
        ExprKind::In { e, list } => {
            walk(e, f);
            for x in list {
                walk(x, f);
            }
        }
        ExprKind::List(xs) => {
            for x in xs {
                walk(x, f);
            }
        }
        _ => {}
    }
}

fn err(fd: &FnDecl, code: Code, msg: String) -> Error {
    let mut e = Error::new(code, msg);
    e.at.line = Some(fd.span.line);
    e.at.col = Some(fd.span.col);
    e.at.measure = Some(fd.name.clone());
    e
}

fn with_file(mut e: Error, fd: &FnDecl, files: &[String]) -> Error {
    if e.at.file.is_none() {
        e.at.file = files.get(fd.span.file as usize).cloned();
    }
    e
}

/// Check one function's names against its scope.
fn check_names(fd: &FnDecl, e: &Expr, bound: &mut Vec<String>, fns: &BTreeMap<String, FnDecl>, sc: &Scope) -> Result<()> {
    let rec = |x: &Expr, bound: &mut Vec<String>| check_names(fd, x, bound, fns, sc);
    match &*e.kind {
        ExprKind::Ref(n) => {
            if bound.iter().any(|b| b == n)
                || sc.dims.contains(n)
                || sc.versions.contains(n)
                || sc.relations.contains(n)
                || n == sc.time_dim
                || BARE_WORDS.contains(&n.as_str())
            {
                return Ok(());
            }
            if sc.nodes.contains(n) {
                return Err(
                    err(fd, Code::Name, format!("function {} uses {n}; a function sees only its parameters", fd.name))
                        .fix(format!("Add a parameter and pass {n} at the call site.")),
                );
            }
            Err(err(fd, Code::Name, format!("function {}: unknown name `{n}`", fd.name)))
        }
        ExprKind::Let { binds, body } => {
            let n0 = bound.len();
            for (n, x) in binds {
                rec(x, bound)?;
                bound.push(n.clone());
            }
            rec(body, bound)?;
            bound.truncate(n0);
            Ok(())
        }
        ExprKind::Call { name, args } => {
            if !is_builtin(name) && !fns.contains_key(name) {
                return Err(err(fd, Code::Name, format!("function {}: unknown function `{name}`", fd.name)));
            }
            for a in args {
                // Named-dimension arguments (`over: Time`, `to: Product`) name dimensions.
                rec(&a.value, bound)?;
            }
            Ok(())
        }
        ExprKind::Attr(b, _) => rec(b, bound),
        _ => {
            let mut res = Ok(());
            // Recurse into direct children only; walk() would also visit nested lets
            // without their scope.
            children(e, &mut |c| {
                if res.is_ok() {
                    res = rec(c, bound);
                }
            });
            res
        }
    }
}

fn children<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    match &*e.kind {
        ExprKind::Neg(b) | ExprKind::Not(b) => f(b),
        ExprKind::Bin(_, a, b) => {
            f(a);
            f(b);
        }
        ExprKind::If { arms, else_, .. } => {
            for (c, v) in arms {
                f(c);
                f(v);
            }
            f(else_);
        }
        ExprKind::Index { base, sels, .. } => {
            f(base);
            for s in sels {
                f(&s.value);
            }
        }
        ExprKind::IsBlank { e, .. } => f(e),
        ExprKind::In { e, list } => {
            f(e);
            for x in list {
                f(x);
            }
        }
        ExprKind::List(xs) => {
            for x in xs {
                f(x);
            }
        }
        _ => {}
    }
}

/// Validate every user function (see the module docs).
pub fn validate(fns: &BTreeMap<String, FnDecl>, sc: &Scope) -> Result<()> {
    for fd in fns.values() {
        if is_builtin(&fd.name) {
            return Err(with_file(
                err(fd, Code::Name, format!("`{}` is a built-in function; choose another name", fd.name)),
                fd,
                sc.files,
            ));
        }
        let mut seen = BTreeSet::new();
        for (p, _) in &fd.params {
            if !seen.insert(p) {
                return Err(with_file(
                    err(fd, Code::Name, format!("function {}: parameter {p} appears twice", fd.name)),
                    fd,
                    sc.files,
                ));
            }
        }
        let mut bound: Vec<String> = fd.params.iter().map(|p| p.0.clone()).collect();
        check_names(fd, &fd.body, &mut bound, fns, sc).map_err(|e| with_file(e, fd, sc.files))?;
    }
    // No recursion: depth-first search over the call graph, in name order.
    let graph: BTreeMap<&str, BTreeSet<String>> = fns
        .iter()
        .map(|(n, fd)| {
            let mut c = BTreeSet::new();
            calls(&fd.body, &mut c);
            c.retain(|x| fns.contains_key(x));
            (n.as_str(), c)
        })
        .collect();
    fn dfs<'a>(n: &'a str, g: &'a BTreeMap<&str, BTreeSet<String>>, path: &mut Vec<&'a str>, done: &mut BTreeSet<&'a str>) -> Option<Vec<String>> {
        if let Some(i) = path.iter().position(|p| *p == n) {
            let mut cyc: Vec<String> = path[i..].iter().map(|s| s.to_string()).collect();
            cyc.push(n.to_string());
            return Some(cyc);
        }
        if done.contains(n) {
            return None;
        }
        path.push(n);
        for m in g.get(n).into_iter().flatten() {
            if let Some((k, _)) = g.get_key_value(m.as_str())
                && let Some(c) = dfs(k, g, path, done)
            {
                return Some(c);
            }
        }
        path.pop();
        done.insert(n);
        None
    }
    let mut done = BTreeSet::new();
    for n in graph.keys() {
        if let Some(cyc) = dfs(n, &graph, &mut vec![], &mut done) {
            let fd = &fns[&cyc[0]];
            return Err(with_file(
                err(fd, Code::Cycle, format!("functions may not recurse: {}", cyc.join(" → "))),
                fd,
                sc.files,
            ));
        }
    }
    // Inlining must stay small: nested calls can otherwise grow exponentially.
    let mut memo = BTreeMap::new();
    for fd in fns.values() {
        let n = fn_size(fd, fns, &mut memo);
        if n > MAX_EXPANDED {
            return Err(with_file(
                err(
                    fd,
                    Code::Domain,
                    format!("function {} expands to {n} expression nodes; the limit is {MAX_EXPANDED}", fd.name),
                ),
                fd,
                sc.files,
            ));
        }
    }
    Ok(())
}

/// Largest expanded size (expression nodes) of one function after inlining every call.
pub const MAX_EXPANDED: u64 = 100_000;

/// Expanded size of `e` when user calls are inlined: a call to `g` costs `g`'s own expanded
/// size plus each argument's size times the number of times `g` uses that parameter.
fn expanded(e: &Expr, fns: &BTreeMap<String, FnDecl>, memo: &mut BTreeMap<String, u64>) -> u64 {
    if let ExprKind::Call { name, args } = &*e.kind
        && let Some(g) = fns.get(name)
    {
        let body = fn_size(g, fns, memo);
        let mut total = body;
        if let Ok(bound) = bind(g, args) {
            for (p, _) in &g.params {
                let mut uses = 0u64;
                walk(&g.body, &mut |x| {
                    if matches!(&*x.kind, ExprKind::Ref(n) if n == p) {
                        uses += 1;
                    }
                });
                let a = bound.get(p).map(|x| expanded(x, fns, memo)).unwrap_or(1);
                total = total.saturating_add(uses.saturating_mul(a));
            }
        }
        return total;
    }
    let mut n = 1u64;
    let mut kids: Vec<&Expr> = vec![];
    children(e, &mut |c| kids.push(c));
    match &*e.kind {
        ExprKind::Attr(b, _) => kids.push(b),
        ExprKind::Let { binds, body } => {
            kids.extend(binds.iter().map(|b| &b.1));
            kids.push(body);
        }
        ExprKind::Call { args, .. } => kids.extend(args.iter().map(|a| &a.value)),
        _ => {}
    }
    for k in kids {
        n = n.saturating_add(expanded(k, fns, memo));
    }
    n
}

fn fn_size(fd: &FnDecl, fns: &BTreeMap<String, FnDecl>, memo: &mut BTreeMap<String, u64>) -> u64 {
    if let Some(v) = memo.get(&fd.name) {
        return *v;
    }
    let v = expanded(&fd.body, fns, memo);
    memo.insert(fd.name.clone(), v);
    v
}

/// Bind call arguments to parameters: named arguments by name, the rest by position.
pub fn bind<'a>(fd: &FnDecl, args: &'a [Arg]) -> Result<BTreeMap<String, &'a Expr>> {
    let mut out = BTreeMap::new();
    let mut positional = args.iter().filter(|a| a.name.is_none());
    for a in args {
        if a.over.is_some() || a.by.is_some() {
            return Err(Error::new(
                Code::Type,
                format!("{}(): user functions take plain arguments (no over/by)", fd.name),
            ));
        }
    }
    for (p, _) in &fd.params {
        let a = match args.iter().find(|a| a.name.as_deref() == Some(p.as_str())) {
            Some(a) => a,
            None => positional
                .next()
                .ok_or_else(|| Error::new(Code::Type, format!("{}() takes {} arguments", fd.name, fd.params.len())))?,
        };
        out.insert(p.clone(), &a.value);
    }
    if positional.next().is_some() {
        return Err(Error::new(Code::Type, format!("{}() takes {} arguments", fd.name, fd.params.len())));
    }
    for a in args {
        if let Some(n) = &a.name
            && !fd.params.iter().any(|p| &p.0 == n)
        {
            return Err(Error::new(Code::Type, format!("{}() has no parameter {n}", fd.name)));
        }
    }
    Ok(out)
}

/// Substitute `map` into `e`, renaming `let` bindings to fresh names first (hygiene).
fn subst(e: &Expr, map: &BTreeMap<String, Expr>) -> Expr {
    let s = |x: &Expr| subst(x, map);
    let kind = match &*e.kind {
        ExprKind::Ref(n) => match map.get(n) {
            Some(x) => return x.clone(),
            None => ExprKind::Ref(n.clone()),
        },
        ExprKind::Attr(b, n) => ExprKind::Attr(s(b), n.clone()),
        ExprKind::Neg(b) => ExprKind::Neg(s(b)),
        ExprKind::Not(b) => ExprKind::Not(s(b)),
        ExprKind::Bin(op, a, b) => ExprKind::Bin(*op, s(a), s(b)),
        ExprKind::If { arms, else_, lenient } => ExprKind::If {
            arms: arms.iter().map(|(c, v)| (s(c), s(v))).collect(),
            else_: s(else_),
            lenient: *lenient,
        },
        ExprKind::Let { binds, body } => {
            // Sequential bindings: each later binding and the body see the renamed names.
            let mut inner = map.clone();
            let mut nb = vec![];
            for (n, x) in binds {
                let value = subst(x, &inner);
                // `#` cannot occur in a Tern identifier, so the fresh name never clashes.
                let renamed = format!("{n}#{}", FRESH.fetch_add(1, Ordering::Relaxed));
                inner.insert(
                    n.clone(),
                    Expr {
                        kind: Box::new(ExprKind::Ref(renamed.clone())),
                        span: e.span,
                    },
                );
                nb.push((renamed, value));
            }
            ExprKind::Let {
                binds: nb,
                body: subst(body, &inner),
            }
        }
        ExprKind::Call { name, args } => ExprKind::Call {
            name: name.clone(),
            args: args
                .iter()
                .map(|a| Arg {
                    name: a.name.clone(),
                    value: s(&a.value),
                    over: a.over.clone(),
                    by: a.by.clone(),
                })
                .collect(),
        },
        ExprKind::Index { base, sels, lenient } => ExprKind::Index {
            base: s(base),
            sels: sels
                .iter()
                .map(|x| Selector {
                    dim: x.dim.clone(),
                    is_in: x.is_in,
                    value: s(&x.value),
                })
                .collect(),
            lenient: *lenient,
        },
        ExprKind::IsBlank { e: x, not } => ExprKind::IsBlank { e: s(x), not: *not },
        ExprKind::In { e: x, list } => ExprKind::In {
            e: s(x),
            list: list.iter().map(&s).collect(),
        },
        ExprKind::List(xs) => ExprKind::List(xs.iter().map(&s).collect()),
        other => other.clone(),
    };
    Expr {
        kind: Box::new(kind),
        span: e.span,
    }
}

/// The body of `fd` with `args` substituted for its parameters (call by name, hygienic).
pub fn inline_call(fd: &FnDecl, args: &[Arg]) -> Result<Expr> {
    let bound = bind(fd, args)?;
    let map: BTreeMap<String, Expr> = bound.into_iter().map(|(k, v)| (k, v.clone())).collect();
    Ok(subst(&fd.body, &map))
}

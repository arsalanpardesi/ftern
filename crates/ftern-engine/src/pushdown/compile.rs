//! The pushdown compiler (sql_pushdown_spec §5–§6): a node's formula to one DuckDB statement.
//!
//! Every expression is compiled at a *frame*: the key columns the current row binds, one per
//! dimension, each a leaf index or a level-value index, with the range of values it can take.
//! A value is a SQL expression of the in-query value struct (see `ftern-store`'s `ftfn`);
//! arithmetic goes through the `ft_*` functions, which are `ftern_types::Dec`. Reading a node
//! joins its cache table; aggregations, windows and shifts compile their operand at a derived
//! frame. Errors travel as values (scale 255), so a cell errors exactly where native errors.
//!
//! The compiler is conservative: anything whose native semantics it does not reproduce exactly
//! is refused with a reason, and the node runs natively (§5.2). The reason is what `explain`
//! shows.
//!
//! Security (§8): identifiers are node names from the compiled model, quoted by
//! [`super::quote`]; values from data are member *indices* (integers) and decimal literals
//! emitted as integers; versions are bound parameters.

use super::{CompiledSql, Param, Side, SqlVal, TableName, valid_name};
use crate::engine::Engine;
use crate::value::{DimId, Val};
use ftern_lang::ast::{Arg, BinOp, Class, Domain, Expr, ExprKind, MeasureDecl, Selector};
use ftern_lang::check::NodeKind;
use ftern_lang::types::{Ccy, VT};
use ftern_types::{Dec, Rounding};
use std::collections::{BTreeSet, HashMap};

type R<T> = std::result::Result<T, String>;

/// Rounding modes by the index the compiler emits; `ft_round` reads the same table.
pub const ROUNDING_ORDER: [Rounding; 6] = [
    Rounding::HalfAway,
    Rounding::HalfEven,
    Rounding::HalfUp,
    Rounding::Down,
    Rounding::Floor,
    Rounding::Ceiling,
];

fn mode_idx(r: Rounding) -> u8 {
    ROUNDING_ORDER.iter().position(|x| *x == r).unwrap_or(0) as u8
}

/// The schema of node cache tables (07 §6).
pub const CALC_SCHEMA: &str = "ftern_calc";
/// The schema of the pushdown's own side tables: input mirrors, maps and constant values.
pub const AUX_SCHEMA: &str = "ftern_calc_aux";

/// What must exist before a compiled statement runs.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    /// The cache table of a node in a version (computed on SQL, or materialized).
    Node(String, String),
    /// The mirror of an input's stored cells.
    Mirror(String),
}

/// One compiled node.
#[derive(Clone, Debug)]
pub struct Compiled {
    pub stmt: CompiledSql,
    /// An update of only the rows of the dirty slice (06 §6, §7), returning them.
    pub stmt_slice: CompiledSql,
    /// The time position when the node is an accumulator: its slice spans every period.
    pub accum_time: Option<usize>,
    pub params: Vec<Param>,
    pub needs: Vec<Need>,
    pub table: TableName,
    pub nkeys: usize,
    /// The largest number of rows any relation in the statement enumerates (§5.3).
    pub rows: u64,
    /// Cells in the node's domain.
    pub cells: u64,
    /// The pointwise kernels the statement calls, by id.
    pub programs: Vec<(u32, Program)>,
}

pub(crate) fn node_table(node: &str, hash12: &str) -> R<TableName> {
    if !valid_name(node) {
        return Err(format!("node name {node:?} cannot be a table name"));
    }
    Ok(TableName {
        schema: CALC_SCHEMA,
        name: format!("{node}__{hash12}"),
    })
}

pub(crate) fn mirror_table(input: &str, hash12: &str) -> R<TableName> {
    if !valid_name(input) {
        return Err(format!("input name {input:?} cannot be a table name"));
    }
    Ok(TableName {
        schema: AUX_SCHEMA,
        name: format!("input:{input}__{hash12}"),
    })
}

pub(crate) fn map_table(hash12: &str) -> TableName {
    TableName {
        schema: AUX_SCHEMA,
        name: format!("map__{hash12}"),
    }
}

pub(crate) fn val_table(hash12: &str) -> TableName {
    TableName {
        schema: AUX_SCHEMA,
        name: format!("val__{hash12}"),
    }
}

fn cols(n: usize) -> String {
    (0..n).map(|j| format!("k{j} BIGINT, ")).collect()
}

/// `CREATE OR REPLACE TABLE` for a node cache table with `nkeys` keys.
pub(crate) fn create_node(t: &TableName, nkeys: usize) -> CompiledSql {
    CompiledSql::new(format!(
        "CREATE OR REPLACE TABLE {} ({}version VARCHAR, c HUGEINT, s UTINYINT)",
        t.sql(),
        cols(nkeys)
    ))
}

pub(crate) fn create_mirror(t: &TableName, nkeys: usize) -> CompiledSql {
    CompiledSql::new(format!(
        "CREATE OR REPLACE TABLE {} (vkey VARCHAR, {}p BOOLEAN, hi BIGINT, lo UBIGINT, s UTINYINT)",
        t.sql(),
        cols(nkeys)
    ))
}

pub(crate) fn qmap_table(hash12: &str) -> TableName {
    TableName {
        schema: AUX_SCHEMA,
        name: format!("qmap__{hash12}"),
    }
}

pub(crate) fn create_side(hash12: &str) -> CompiledSql {
    CompiledSql::new(format!(
        "CREATE SCHEMA IF NOT EXISTS {CALC_SCHEMA}; CREATE SCHEMA IF NOT EXISTS {AUX_SCHEMA}; \
         CREATE OR REPLACE TABLE {} (id BIGINT, a BIGINT, b BIGINT, x BIGINT); \
         CREATE OR REPLACE TABLE {} (id BIGINT, a BIGINT, b BIGINT, c HUGEINT, s UTINYINT); \
         CREATE OR REPLACE TABLE {} (r BIGINT, j BIGINT, idx BIGINT, pos BIGINT)",
        map_table(hash12).sql(),
        val_table(hash12).sql(),
        qmap_table(hash12).sql()
    ))
}

/// Empty the query map before a query's aggregates are appended to it.
pub(crate) fn clear_qmap(hash12: &str) -> CompiledSql {
    CompiledSql::new(format!("DELETE FROM {}", qmap_table(hash12).sql()))
}

/// A query's aggregated reads of one node (sql_pushdown_spec §6.3): for each read `r`, the
/// query map lists the leaves per dimension and their positions; the fold runs in native
/// cartesian order. Returns `r`, then `c`, `s`.
pub(crate) fn aggregate(t: &TableName, nkeys: usize, hash12: &str) -> CompiledSql {
    let q = qmap_table(hash12).sql();
    let mut joins = vec![];
    let mut ord = vec![];
    for j in 0..nkeys {
        let r = if j == 0 { String::new() } else { format!("m{j}.r = m0.r AND ") };
        joins.push(format!("JOIN {q} m{j} ON {r}m{j}.j = {j} AND m{j}.idx = t.k{j}"));
        ord.push(format!("m{j}.pos"));
    }
    CompiledSql::new(format!(
        "SELECT g, ft_c(v), ft_s(v) FROM (SELECT m0.r AS g, ft_sum_list(list(ft_v(t.c, t.s) ORDER BY {})) AS v FROM {} t {} WHERE t.version = $1 GROUP BY m0.r) z",
        ord.join(", "),
        t.sql(),
        joins.join(" ")
    ))
}

pub(crate) fn delete_version(t: &TableName) -> CompiledSql {
    CompiledSql::new(format!("DELETE FROM {} WHERE version = $1", t.sql()))
}

/// Read every row of a node in a version: keys, then `c`, `s`.
pub(crate) fn select_rows(t: &TableName, nkeys: usize) -> CompiledSql {
    let ks: Vec<String> = (0..nkeys).map(|j| format!("k{j}")).collect();
    let mut k = ks.join(", ");
    if !k.is_empty() {
        k.push_str(", ");
    }
    CompiledSql::new(format!("SELECT {k}c, s FROM {} WHERE version = $1", t.sql()))
}

/// The first erroring row in native domain order (keys ascending in shape order).
pub(crate) fn first_error(t: &TableName, nkeys: usize) -> CompiledSql {
    let ks: Vec<String> = (0..nkeys).map(|j| format!("k{j}")).collect();
    let order = if ks.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", ks.join(", "))
    };
    let mut k = ks.join(", ");
    if !k.is_empty() {
        k.push_str(", ");
    }
    CompiledSql::new(format!("SELECT {k}c, s FROM {} WHERE version = $1 AND s = 255{order} LIMIT 1", t.sql()))
}

// ---------- frames ----------

#[derive(Clone, Debug)]
struct Key {
    dim: DimId,
    /// `None`: a leaf index. `Some(level)`: an index into the level's values.
    level: Option<String>,
    /// The SQL expression of the key in the current SELECT.
    col: String,
    /// The values the key can take, `[lo, hi)`.
    lo: i64,
    hi: i64,
}

#[derive(Clone, Debug, Default)]
struct Frame {
    keys: Vec<Key>,
}

impl Frame {
    fn get(&self, d: DimId) -> Option<&Key> {
        self.keys.iter().find(|k| k.dim == d)
    }
    fn pos(&self, d: DimId) -> Option<usize> {
        self.keys.iter().position(|k| k.dim == d)
    }
    fn with(&self, k: Key) -> Frame {
        let mut f = self.clone();
        match f.keys.iter_mut().find(|x| x.dim == k.dim) {
            Some(x) => *x = k,
            None => f.keys.push(k),
        }
        f
    }
}

/// The join list of one SELECT, with identical joins shared.
#[derive(Default)]
struct Sel {
    joins: Vec<String>,
    seen: HashMap<String, String>,
}

/// One instruction of a pointwise kernel: a postfix program over a stack of values and
/// conditions, evaluated per row by `ft_eval` with the same `Dec` operations as `ft_add` & co.
/// Fusing a node's pointwise operations into one call keeps the rows inside one function
/// instead of crossing DuckDB's Arrow boundary once per operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Instr {
    /// Push operand `i` (a value).
    Arg(u16),
    /// Push operand `i` as a condition.
    CArg(u16),
    Lit(Dec),
    Blank,
    CLit(u8),
    Add,
    Sub,
    Mul,
    Div,
    Neg,
    Abs,
    Sign,
    Floor,
    Ceiling,
    Trunc,
    Coalesce,
    SafeDiv,
    Clamp,
    Pct,
    /// Round to a scale with a rounding mode (an index into `ROUNDING_ORDER`).
    Round(u8, u8),
    /// `fx`: pop price and amount, multiply and round half-even to this scale.
    Fx(u8),
    /// Comparison `op` (0 `=`, 1 `!=`, 2 `<`, 3 `<=`, 4 `>`, 5 `>=`) to a condition.
    Cmp(u8),
    And,
    Or,
    Not,
    /// `is blank` (`true`: `is not blank`).
    IsBlank(bool),
    /// Pop else, then, condition. `true`: `if?` (a blank condition is false).
    If(bool),
    /// Pop `n` bindings and a body: the body unless a binding errors.
    Guard(u16),
    MinOf(u16),
    MaxOf(u16),
}

pub type Program = Vec<Instr>;

/// A compiled expression before emission: SQL leaves and pointwise operations over them.
#[derive(Clone, Debug)]
enum X {
    /// An SQL expression of the value struct.
    Leaf(String),
    /// An SQL expression of a condition (UTINYINT).
    CLeaf(String),
    Op(Instr, Vec<X>),
}

impl X {
    fn op(i: Instr, kids: Vec<X>) -> X {
        X::Op(i, kids)
    }
    fn is_cond(&self) -> bool {
        match self {
            X::CLeaf(_) => true,
            X::Leaf(_) => false,
            X::Op(i, _) => matches!(i, Instr::CLit(_) | Instr::Cmp(_) | Instr::And | Instr::Or | Instr::Not | Instr::IsBlank(_)),
        }
    }
}

fn domain_sql(alias: &str, ranges: &[(i64, i64)]) -> String {
    if ranges.is_empty() {
        return format!("(SELECT 1 AS one) {alias}");
    }
    let parts: Vec<String> = ranges
        .iter()
        .enumerate()
        .map(|(j, (lo, hi))| format!("range({lo}, {}) r{j}(k{j})", (*hi).max(*lo)))
        .collect();
    format!("(SELECT * FROM {}) {alias}", parts.join(" CROSS JOIN "))
}

/// Marks where a node statement's domain goes: the whole domain, or the dirty slice.
const DOMAIN: &str = "\u{1}DOMAIN\u{1}";

/// The table a dirty slice is appended to: one row `(slot, k)` per dirty member index `k` of
/// key `slot`. Its values arrive through the appender, never as SQL text (§8.3).
pub(crate) fn slice_table(hash12: &str) -> TableName {
    TableName {
        schema: AUX_SCHEMA,
        name: format!("slice__{hash12}"),
    }
}

/// Marks an inner domain key that equals an outer key (`d.kJ`): `\u{2}pos:J:lo:hi\u{2}`. The
/// whole statement reads its full range; the sliced statement reads only the dirty members,
/// because the inner rows are joined back to the outer rows on that key.
const MARK: char = '\u{2}';

/// The outer key an expression is, when it is one (`d.k3` is key 3 of the node's domain).
fn top_key(col: &str) -> Option<usize> {
    col.strip_prefix("d.k")?.parse().ok()
}

/// An inner domain whose keys may follow outer keys (see [`MARK`]).
fn inner_domain(alias: &str, keys: &[(i64, i64, Option<usize>)]) -> String {
    if keys.is_empty() {
        return format!("(SELECT 1 AS one) {alias}");
    }
    let parts: Vec<String> = keys
        .iter()
        .enumerate()
        .map(|(j, (lo, hi, top))| match top {
            Some(t) => format!("{MARK}{j}:{t}:{lo}:{}{MARK}", (*hi).max(*lo)),
            None => format!("range({lo}, {}) r{j}(k{j})", (*hi).max(*lo)),
        })
        .collect();
    format!("(SELECT * FROM {}) {alias}", parts.join(" CROSS JOIN "))
}

/// Marks a table read whose keys follow outer keys: `\u{3}table\u{4}j:J,…\u{3}`. The
/// sliced statement reads only the slice's rows of it, so its joins build over a handful
/// of rows instead of the whole table.
const TMARK: char = '\u{3}';
const TSEP: char = '\u{4}';

fn filtered(table: &str, keys: &[String]) -> String {
    let tops: Vec<String> = keys.iter().enumerate().filter_map(|(j, k)| top_key(k).map(|t| format!("{j}:{t}"))).collect();
    if tops.is_empty() {
        table.to_string()
    } else {
        format!("{TMARK}{table}{TSEP}{}{TMARK}", tops.join(","))
    }
}

fn expand_tables(s: &str, sliced: bool, hash12: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, part) in s.split(TMARK).enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
            continue;
        }
        let (table, tops) = part.split_once(TSEP).unwrap_or((part, ""));
        if !sliced {
            out.push_str(table);
            continue;
        }
        let conds: Vec<String> = tops
            .split(',')
            .filter_map(|x| x.split_once(':'))
            .map(|(j, t)| {
                let t: usize = t.parse().unwrap_or(0);
                format!("k{j} IN (SELECT k{t} FROM {})", slice_keys(t, 0, i64::MAX / 4, hash12))
            })
            .collect();
        out.push_str(&format!("(SELECT * FROM {table} WHERE {})", conds.join(" AND ")));
    }
    out
}

/// Replace inner-domain marks by full ranges, or by the slice's members.
fn expand_marks(s: &str, sliced: bool, hash12: &str) -> String {
    let s = &expand_tables(s, sliced, hash12);
    let mut out = String::with_capacity(s.len());
    let mut it = s.split(MARK);
    if let Some(first) = it.next() {
        out.push_str(first);
    }
    let rest: Vec<&str> = it.collect();
    for (i, part) in rest.iter().enumerate() {
        if i % 2 == 1 {
            out.push_str(part);
            continue;
        }
        let f: Vec<i64> = part.split(':').filter_map(|x| x.parse().ok()).collect();
        let (j, t, lo, hi) = (f[0], f[1] as usize, f[2], f[3]);
        if sliced {
            out.push_str(&format!(
                "{} s{j}",
                slice_keys(t, lo, hi, hash12).replace(&format!("AS k{t} "), &format!("AS k{j} "))
            ));
        } else {
            out.push_str(&format!("range({lo}, {hi}) r{j}(k{j})"));
        }
    }
    out
}

/// The dirty members of key `j` within `[lo, hi)`.
fn slice_keys(j: usize, lo: i64, hi: i64, hash12: &str) -> String {
    let t = slice_table(hash12).sql();
    format!("(SELECT x.k AS k{j} FROM {t} x WHERE x.slot = {j} AND x.k >= {lo} AND x.k < {hi})")
}

/// The domain restricted to the dirty slice: the cross product of each key's dirty members.
fn domain_slice_sql(alias: &str, ranges: &[(i64, i64)], hash12: &str) -> String {
    if ranges.is_empty() {
        return format!("(SELECT 1 AS one) {alias}");
    }
    let parts: Vec<String> = ranges
        .iter()
        .enumerate()
        .map(|(j, (lo, hi))| format!("{} s{j}", slice_keys(j, *lo, (*hi).max(*lo), hash12)))
        .collect();
    format!("(SELECT * FROM {}) {alias}", parts.join(" CROSS JOIN "))
}

pub(crate) fn create_slice(hash12: &str) -> CompiledSql {
    CompiledSql::new(format!("CREATE OR REPLACE TABLE {} (slot BIGINT, k BIGINT)", slice_table(hash12).sql()))
}

pub(crate) fn clear_slice(hash12: &str) -> CompiledSql {
    CompiledSql::new(format!("DELETE FROM {}", slice_table(hash12).sql()))
}

/// Delete a version's rows in the dirty slice (whose intervals are clipped to the domain),
/// by joining the slice's members: the slice is small, the table is not.
pub(crate) fn delete_slice(t: &TableName, nkeys: usize, hash12: &str) -> CompiledSql {
    if nkeys == 0 {
        return CompiledSql::new(format!("DELETE FROM {} WHERE version = $1", t.sql()));
    }
    let name = super::quote(t.name());
    let parts: Vec<String> = (0..nkeys).map(|j| format!("{} s{j}", slice_keys(j, 0, i64::MAX / 4, hash12))).collect();
    let on: String = (0..nkeys).map(|j| format!(" AND {name}.k{j} = z.k{j}")).collect();
    CompiledSql::new(format!(
        "DELETE FROM {} USING (SELECT * FROM {}) z WHERE {name}.version = $1{on}",
        t.sql(),
        parts.join(" CROSS JOIN ")
    ))
}

pub(crate) fn delta_table(input: &str, hash12: &str) -> R<TableName> {
    if !valid_name(input) {
        return Err(format!("input name {input:?} cannot be a table name"));
    }
    Ok(TableName {
        schema: AUX_SCHEMA,
        name: format!("delta:{input}__{hash12}"),
    })
}

pub(crate) fn create_delta(t: &TableName, nkeys: usize) -> CompiledSql {
    let ks: Vec<String> = (0..nkeys).map(|j| format!("k{j} BIGINT")).collect();
    CompiledSql::new(format!("CREATE OR REPLACE TABLE {} ({})", t.sql(), ks.join(", ")))
}

/// Remove a version's mirror rows at the cells listed in the delta table.
pub(crate) fn delete_delta(mirror: &TableName, delta: &TableName, nkeys: usize) -> CompiledSql {
    let m = super::quote(mirror.name());
    let mut on = vec![format!("{m}.vkey = $1")];
    for j in 0..nkeys {
        on.push(format!("x.k{j} = {m}.k{j}"));
    }
    CompiledSql::new(format!("DELETE FROM {} USING {} x WHERE {}", mirror.sql(), delta.sql(), on.join(" AND ")))
}

/// A decimal literal as a value struct, from its integer coefficient and scale.
fn lit(d: &Dec) -> String {
    let c = d.coef();
    format!("ft_lit({}, {}, {})", (c >> 64) as i64, c as u64, d.scale())
}

/// A literal number (or blank) written directly in a formula.
pub(crate) fn const_dec(e: &Expr) -> Option<Option<Dec>> {
    match &*e.kind {
        ExprKind::Num(d) | ExprKind::Percent(d) | ExprKind::Money(d, _, _) | ExprKind::Qty(d, _) => Some(Some(*d)),
        ExprKind::Blank => Some(None),
        ExprKind::Neg(x) => match const_dec(x)? {
            Some(d) => Some(Some(d.neg())),
            None => Some(None),
        },
        _ => None,
    }
}

/// Does an expression mention a name (through user functions too)?
fn mentions(e: &Engine, x: &Expr, name: &str, depth: u32) -> bool {
    if depth > 32 {
        return true;
    }
    let sub = |y: &Expr| mentions(e, y, name, depth + 1);
    match &*x.kind {
        ExprKind::Ref(n) => n == name,
        ExprKind::Attr(b, _) | ExprKind::Neg(b) | ExprKind::Not(b) => sub(b),
        ExprKind::Bin(_, a, b) => sub(a) || sub(b),
        ExprKind::If { arms, else_, .. } => arms.iter().any(|(c, v)| sub(c) || sub(v)) || sub(else_),
        ExprKind::Let { binds, body } => binds.iter().any(|(_, v)| sub(v)) || sub(body),
        ExprKind::Call { name: f, args } => {
            args.iter().any(|a| sub(&a.value))
                || e.model.fns.get(f).is_some_and(|fd| match ftern_lang::inline::inline_call(fd, args) {
                    Ok(b) => sub(&b),
                    Err(_) => true,
                })
        }
        ExprKind::Index { base, sels, .. } => sub(base) || sels.iter().any(|s| sub(&s.value)),
        ExprKind::IsBlank { e: y, .. } => sub(y),
        ExprKind::In { e: y, list } => sub(y) || list.iter().any(sub),
        ExprKind::List(l) => l.iter().any(sub),
        _ => false,
    }
}

/// Inputs SQL reads straight from the mirror of their stored cells (§5.1, Phase A): numeric,
/// not required, and with no default or a literal one.
pub(crate) fn input_inline(e: &Engine, n: &str) -> bool {
    let Some(ni) = e.model.nodes.get(n) else { return false };
    let NodeKind::Input(d) = &ni.kind else { return false };
    ni.ty.vt.is_num() && !d.required && d.default.as_ref().is_none_or(|x| const_dec(x).is_some())
}

struct Cx<'a> {
    e: &'a Engine,
    hash12: &'a str,
    side: &'a mut Side,
    params: Vec<Param>,
    needs: BTreeSet<Need>,
    alias: u32,
    rows: u64,
    lets: Vec<(String, X)>,
    programs: Vec<(u32, Program)>,
    /// The node being compiled, and its version: reading it there is recursion.
    this: (String, String),
    depth: u32,
}

impl<'a> Cx<'a> {
    fn p(&mut self, v: &str) -> String {
        let p = Param::Text(v.to_string());
        let i = match self.params.iter().position(|x| *x == p) {
            Some(i) => i,
            None => {
                self.params.push(p);
                self.params.len() - 1
            }
        };
        format!("${}", i + 1)
    }

    fn a(&mut self, prefix: &str) -> String {
        self.alias += 1;
        format!("{prefix}{}", self.alias)
    }

    fn time(&self) -> DimId {
        self.e.time_id
    }

    fn version(&self, v: &str) -> R<&'a crate::engine::VersionInfo> {
        self.e.versions.get(v).ok_or_else(|| format!("unknown version {v}"))
    }

    /// Add `<item> AS <alias> ON <cond>` to a SELECT (shared when identical); returns the alias.
    fn join(&mut self, s: &mut Sel, item: &str, on: &[String], prefix: &str) -> String {
        let key = format!("{item}\u{1}{}", on.join("\u{1}"));
        if let Some(a) = s.seen.get(&key) {
            return a.clone();
        }
        let a = self.a(prefix);
        let cond = if on.is_empty() {
            "true".to_string()
        } else {
            on.join(" AND ").replace("{A}", &a)
        };
        s.joins.push(format!("LEFT JOIN {item} {a} ON {cond}"));
        s.seen.insert(key, a.clone());
        a
    }

    fn note_rows(&mut self, ranges: &[(i64, i64)]) {
        let n = ranges.iter().fold(1u64, |acc, (lo, hi)| acc.saturating_mul((hi - lo).max(0) as u64));
        self.rows = self.rows.max(n);
    }

    /// The leaves of a dimension in scope for a version (time: the horizon).
    fn scope(&self, d: DimId, v: &str) -> R<(i64, i64)> {
        if d == self.time() {
            let vi = self.version(v)?;
            return Ok((vi.horizon.0 as i64, vi.horizon.1 as i64));
        }
        Ok((0, self.e.data.dims[d as usize].len() as i64))
    }

    fn level_len(&self, d: DimId, l: &str) -> R<i64> {
        self.e.data.dims[d as usize]
            .levels
            .get(l)
            .map(|lv| lv.values.len() as i64)
            .ok_or_else(|| format!("unknown level {l}"))
    }

    fn map_join(&mut self, s: &mut Sel, id: u32, col: &str) -> String {
        let t = map_table(self.hash12).sql();
        self.join(s, &t, &[format!("{{A}}.id = {id}"), format!("{{A}}.a = {col}")], "m")
    }

    fn val_join(&mut self, s: &mut Sel, id: u32, a: &str, b: &str) -> String {
        let t = val_table(self.hash12).sql();
        let x = self.join(s, &t, &[format!("{{A}}.id = {id}"), format!("{{A}}.a = {a}"), format!("{{A}}.b = {b}")], "c");
        format!("ft_v({x}.c, {x}.s)")
    }

    // ---------- values ----------

    /// A value as SQL text: pointwise operations fused into one kernel call.
    fn val(&mut self, e: &Expr, f: &Frame, v: &str, s: &mut Sel) -> R<String> {
        let x = self.vx(e, f, v, s)?;
        Ok(self.emit(x))
    }

    fn emit(&mut self, x: X) -> String {
        match x {
            X::Leaf(t) | X::CLeaf(t) => t,
            X::Op(Instr::Lit(d), _) => lit(&d),
            X::Op(Instr::Blank, _) => "ft_blank()".into(),
            X::Op(Instr::CLit(b), _) => format!("{b}::UTINYINT"),
            x => {
                let cond = x.is_cond();
                let mut prog = vec![];
                let mut leaves: Vec<String> = vec![];
                Self::flatten(x, &mut prog, &mut leaves);
                let id = self.side.prog(prog.clone());
                if !self.programs.iter().any(|(i, _)| *i == id) {
                    self.programs.push((id, prog));
                }
                let mut args = vec![format!("ft_int({id})")];
                args.extend(leaves);
                format!("{}({})", if cond { "ft_evalc" } else { "ft_eval" }, args.join(", "))
            }
        }
    }

    fn flatten(x: X, prog: &mut Program, leaves: &mut Vec<String>) {
        let arg = |t: String, leaves: &mut Vec<String>| -> u16 {
            match leaves.iter().position(|l| *l == t) {
                Some(i) => i as u16,
                None => {
                    leaves.push(t);
                    (leaves.len() - 1) as u16
                }
            }
        };
        match x {
            X::Leaf(t) => {
                let i = arg(t, leaves);
                prog.push(Instr::Arg(i));
            }
            X::CLeaf(t) => {
                let i = arg(format!("ft_cv({t})"), leaves);
                prog.push(Instr::CArg(i));
            }
            X::Op(i, kids) => {
                for k in kids {
                    Self::flatten(k, prog, leaves);
                }
                prog.push(i);
            }
        }
    }

    fn vx(&mut self, e: &Expr, f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        self.depth += 1;
        if self.depth > 200 {
            return Err("the formula nests too deeply".into());
        }
        let r = self.vx_inner(e, f, v, s);
        self.depth -= 1;
        r
    }

    fn vx_inner(&mut self, e: &Expr, f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        Ok(match &*e.kind {
            ExprKind::Num(d) | ExprKind::Percent(d) | ExprKind::Money(d, _, _) | ExprKind::Qty(d, _) => X::op(Instr::Lit(*d), vec![]),
            ExprKind::Blank => X::op(Instr::Blank, vec![]),
            ExprKind::Ref(n) => {
                if let Some((_, x)) = self.lets.iter().rev().find(|(k, _)| k == n) {
                    return Ok(x.clone());
                }
                if self.e.model.nodes.contains_key(n) {
                    return Ok(X::Leaf(self.read(n, f, v, s)?));
                }
                return Err(format!("`{n}` is not a numeric value here"));
            }
            ExprKind::Attr(base, name) => X::Leaf(self.attr(base, name, f, s)?),
            ExprKind::Neg(x) => X::op(Instr::Neg, vec![self.vx(x, f, v, s)?]),
            ExprKind::Bin(op, a, b) => {
                let i = match op {
                    BinOp::Add => Instr::Add,
                    BinOp::Sub => Instr::Sub,
                    BinOp::Mul => Instr::Mul,
                    BinOp::Div => Instr::Div,
                    BinOp::Coalesce => Instr::Coalesce,
                    BinOp::Pow => return Err("`^` (a transcendental function)".into()),
                    _ => return Err("a condition used as a number".into()),
                };
                let x = self.vx(a, f, v, s)?;
                let y = self.vx(b, f, v, s)?;
                X::op(i, vec![x, y])
            }
            ExprKind::If { arms, else_, lenient } => {
                let mut out = self.vx(else_, f, v, s)?;
                for (c, x) in arms.iter().rev() {
                    let cv = self.cx(c, f, v, s)?;
                    let xv = self.vx(x, f, v, s)?;
                    out = X::op(Instr::If(*lenient), vec![cv, xv, out]);
                }
                out
            }
            ExprKind::Let { binds, body } => {
                let n0 = self.lets.len();
                let mut guards = vec![];
                for (n, x) in binds {
                    let xv = self.vx(x, f, v, s)?;
                    guards.push(xv.clone());
                    self.lets.push((n.clone(), xv));
                }
                let b = self.vx(body, f, v, s);
                self.lets.truncate(n0);
                // Native evaluates every binding first: an error in one errors the cell.
                let n = guards.len() as u16;
                guards.push(b?);
                X::op(Instr::Guard(n), guards)
            }
            ExprKind::Call { name, args } => self.call(name, args, f, v, s)?,
            ExprKind::Index { base, sels, lenient } => self.index(base, sels, *lenient, f, v, s)?,
            _ => return Err("an expression that is not a number".into()),
        })
    }

    /// Conditions: 0 false, 1 true, 2 error, 3 blank (never NULL in SQL).
    fn cx(&mut self, e: &Expr, f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        Ok(match &*e.kind {
            ExprKind::Bool(b) => X::op(Instr::CLit(u8::from(*b)), vec![]),
            ExprKind::Not(x) => X::op(Instr::Not, vec![self.cx(x, f, v, s)?]),
            ExprKind::Bin(BinOp::And, a, b) => X::op(Instr::And, vec![self.cx(a, f, v, s)?, self.cx(b, f, v, s)?]),
            ExprKind::Bin(BinOp::Or, a, b) => X::op(Instr::Or, vec![self.cx(a, f, v, s)?, self.cx(b, f, v, s)?]),
            ExprKind::Bin(op @ (BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge), a, b) => {
                let code = match op {
                    BinOp::Eq => 0,
                    BinOp::Ne => 1,
                    BinOp::Lt => 2,
                    BinOp::Le => 3,
                    BinOp::Gt => 4,
                    _ => 5,
                };
                let x = self.vx(a, f, v, s)?;
                let y = self.vx(b, f, v, s)?;
                X::op(Instr::Cmp(code), vec![x, y])
            }
            ExprKind::IsBlank { e: x, not } => X::op(Instr::IsBlank(*not), vec![self.vx(x, f, v, s)?]),
            ExprKind::Call { name, args } if name == "is_blank" && !self.e.model.fns.contains_key(name) => {
                let a = args.first().ok_or("is_blank() needs x")?;
                X::op(Instr::IsBlank(false), vec![self.vx(&a.value, f, v, s)?])
            }
            ExprKind::Call { name, args } if name == "is_actual" && args.is_empty() => {
                let t = self.time_leaf(f)?;
                match self.version(v)?.actuals_through {
                    Some(a) => X::CLeaf(format!("(CASE WHEN {} <= {a} THEN 1 ELSE 0 END)::UTINYINT", t.col)),
                    None => X::op(Instr::CLit(0), vec![]),
                }
            }
            ExprKind::Call { name, args } if name == "exists" && !self.e.model.fns.contains_key(name) => {
                let (key, id) = self.relation(args, f, false)?;
                let x = self.val_join(s, id, &key, "0");
                X::CLeaf(format!("(CASE WHEN ft_isval({x}) THEN 1 ELSE 0 END)::UTINYINT"))
            }
            ExprKind::Call { name, args } if self.e.model.fns.contains_key(name) => {
                let body = self.inline(name, args)?;
                self.cx(&body, f, v, s)?
            }
            _ => return Err("a condition the SQL backend does not compile".into()),
        })
    }

    fn inline(&self, name: &str, args: &[Arg]) -> R<Expr> {
        let fd = &self.e.model.fns[name];
        ftern_lang::inline::inline_call(fd, args).map_err(|e| e.message)
    }

    fn time_leaf(&self, f: &Frame) -> R<Key> {
        match f.get(self.time()) {
            Some(k) if k.level.is_none() => Ok(k.clone()),
            _ => Err("a time function without a single period in context".into()),
        }
    }

    // ---------- reading nodes ----------

    /// Read node `n` at the frame, as the native `node_at` does.
    fn read(&mut self, n: &str, f: &Frame, v: &str, s: &mut Sel) -> R<String> {
        if self.this.0 == n && self.this.1 == v {
            return Err(format!("{n} reads itself (temporal recursion)"));
        }
        let ni = &self.e.model.nodes[n];
        if ni.is_metric() {
            return Err(format!("reads metric {n}"));
        }
        if !ni.ty.vt.is_num() {
            return Err(format!("{n} is not a number"));
        }
        self.version(v)?;
        let dims = self.e.shape_dims(n);
        let mut keys: Vec<Option<String>> = vec![];
        let mut free = vec![];
        for (pos, (d, lx)) in dims.iter().enumerate() {
            match f.get(*d) {
                Some(k) => match (&k.level, lx) {
                    (None, None) => keys.push(Some(k.col.clone())),
                    (None, Some(l)) => {
                        let (d, l2, col) = (*d, l.clone(), k.col.clone());
                        let e = self.e;
                        let id = self.side.map(format!("level:{d}:{l2}"), || {
                            let lv = &e.data.dims[d as usize].levels[&l2];
                            lv.of_leaf.iter().enumerate().map(|(i, x)| (i as i64, *x as i64, 0)).collect()
                        });
                        let m = self.map_join(s, id, &col);
                        keys.push(Some(format!("{m}.b")));
                    }
                    (Some(kl), Some(l)) if kl == l => keys.push(Some(k.col.clone())),
                    _ => return Err(format!("reads {n} at a coarser level than its grain")),
                },
                None => {
                    keys.push(None);
                    free.push(pos);
                }
            }
        }
        if free.is_empty() {
            let keys: Vec<String> = keys.into_iter().map(|k| k.expect("bound")).collect();
            if input_inline(self.e, n) {
                return self.input_cell(n, &keys, v, s);
            }
            self.needs.insert(Need::Node(n.to_string(), v.to_string()));
            let t = filtered(&node_table(n, self.hash12)?.sql(), &keys);
            let pv = self.p(v);
            let mut on = vec![format!("{{A}}.version = {pv}")];
            for (j, k) in keys.iter().enumerate() {
                on.push(format!("{{A}}.k{j} = {k}"));
            }
            let a = self.join(s, &t, &on, "n");
            return Ok(format!("ft_v({a}.c, {a}.s)"));
        }
        // The frame leaves some of the node's dimensions open: aggregate by class.
        let class = ni.ty.class;
        let mut lists = vec![];
        let tp = dims.iter().position(|(d, l)| *d == self.time() && l.is_none());
        for p in &free {
            let (d, l) = &dims[*p];
            let (mut lo, hi) = match l {
                None => self.scope(*d, v)?,
                Some(l) => (0, self.level_len(*d, l)?),
            };
            if class == Class::Stock && Some(*p) == tp && hi > lo {
                lo = hi - 1;
            }
            lists.push((*p, lo, hi));
        }
        if lists.iter().any(|(_, lo, hi)| hi <= lo) {
            return Ok("ft_blank()".into());
        }
        let total: i64 = lists.iter().map(|(_, lo, hi)| hi - lo).product();
        if class == Class::Intensive && total > 1 {
            return Err(format!("{n} is intensive and is read across {total} cells (native reports the error)"));
        }
        let rel = self.node_rel(n, v)?;
        let pv = self.p(v);
        let fixed: Vec<usize> = (0..dims.len()).filter(|p| !free.contains(p)).collect();
        let mut wh = vec![format!("version = {pv}")];
        for (p, lo, hi) in &lists {
            wh.push(format!("k{p} >= {lo} AND k{p} < {hi}"));
        }
        let gsel: Vec<String> = fixed.iter().map(|p| format!("k{p} AS g{p}")).collect();
        let gby: Vec<String> = fixed.iter().map(|p| format!("k{p}")).collect();
        let ord: Vec<String> = free.iter().map(|p| format!("k{p}")).collect();
        let mut sel = gsel.join(", ");
        if !sel.is_empty() {
            sel.push_str(", ");
        }
        let sub = format!(
            "(SELECT {sel}ft_sum_list(list(ft_v(c, s) ORDER BY {})) AS v FROM {rel} WHERE {}{})",
            ord.join(", "),
            wh.join(" AND "),
            if gby.is_empty() {
                String::new()
            } else {
                format!(" GROUP BY {}", gby.join(", "))
            }
        );
        let on: Vec<String> = fixed.iter().map(|p| format!("{{A}}.g{p} = {}", keys[*p].as_ref().expect("fixed"))).collect();
        let a = self.join(s, &sub, &on, "g");
        Ok(format!("coalesce({a}.v, ft_blank())"))
    }

    /// A FROM item with a node's rows: columns `version`, `k0..`, `c`, `s`.
    fn node_rel(&mut self, n: &str, v: &str) -> R<String> {
        if !input_inline(self.e, n) {
            self.needs.insert(Need::Node(n.to_string(), v.to_string()));
            return Ok(node_table(n, self.hash12)?.sql());
        }
        // An inlined input over its whole domain in version v.
        let dims = self.e.shape_dims(n);
        let mut ranges = vec![];
        for (d, l) in &dims {
            ranges.push(match l {
                None => self.scope(*d, v)?,
                Some(l) => (0, self.level_len(*d, l)?),
            });
        }
        self.note_rows(&ranges);
        let ia = self.a("d");
        let keys: Vec<String> = (0..dims.len()).map(|j| format!("{ia}.k{j}")).collect();
        let mut s = Sel::default();
        let x = self.input_cell(n, &keys, v, &mut s)?;
        let pv = self.p(v);
        let ks: Vec<String> = (0..dims.len()).map(|j| format!("{ia}.k{j} AS k{j}, ")).collect();
        Ok(format!(
            "(SELECT {pv} AS version, {}ft_c(x) AS c, ft_s(x) AS s FROM (SELECT {ia}.*, {x} AS x FROM {} {}) {ia})",
            ks.concat(),
            domain_sql(&ia, &ranges),
            s.joins.join(" ")
        ))
    }

    /// An input cell read straight from the mirror (native `input_value`): the version's own
    /// value, else its parent's, and so on; a stored blank stops the walk; then the default.
    /// Outside the version's horizon a cell is blank.
    fn input_cell(&mut self, n: &str, keys: &[String], v: &str, s: &mut Sel) -> R<String> {
        let dims = self.e.shape_dims(n);
        let tp = dims.iter().position(|(d, l)| *d == self.time() && l.is_none());
        let body = self.input_body(n, keys, v, tp, s, 0)?;
        Ok(match tp {
            Some(tp) => {
                let vi = self.version(v)?;
                format!(
                    "(CASE WHEN {k} >= {} AND {k} < {} THEN {body} ELSE ft_blank() END)",
                    vi.horizon.0,
                    vi.horizon.1,
                    k = keys[tp]
                )
            }
            None => body,
        })
    }

    fn input_body(&mut self, n: &str, keys: &[String], v: &str, tp: Option<usize>, s: &mut Sel, depth: u32) -> R<String> {
        if depth > 16 {
            return Err("version chain too deep".into());
        }
        let NodeKind::Input(decl) = &self.e.model.nodes[n].kind else {
            return Err(format!("{n} is not an input"));
        };
        let default = match &decl.default {
            None => "ft_blank()".to_string(),
            Some(d) => match const_dec(d) {
                Some(Some(x)) => lit(&x),
                Some(None) => "ft_blank()".to_string(),
                None => return Err(format!("{n} has a computed default")),
            },
        };
        let chain: Vec<String> = if decl.shared {
            vec!["*".to_string()]
        } else {
            let vi = self.version(v)?;
            if vi.kind == "forecast"
                && let (Some(a), Some(src), Some(tp)) = (vi.actuals_through, vi.actual_source.clone(), tp)
            {
                let actual = self.input_body(n, keys, &src, Some(tp), s, depth + 1)?;
                let own = self.chain(n, keys, v, &default, s)?;
                return Ok(format!("(CASE WHEN {} <= {a} THEN {actual} ELSE {own} END)", keys[tp]));
            }
            return self.chain(n, keys, v, &default, s);
        };
        self.chain_of(n, keys, &chain, &default, s)
    }

    fn chain(&mut self, n: &str, keys: &[String], v: &str, default: &str, s: &mut Sel) -> R<String> {
        let mut chain = vec![];
        let mut cur = Some(v.to_string());
        while let Some(c) = cur {
            if chain.contains(&c) || chain.len() > 32 {
                return Err("a version is its own parent".into());
            }
            cur = self.version(&c)?.parent.clone();
            chain.push(c);
        }
        self.chain_of(n, keys, &chain, default, s)
    }

    fn chain_of(&mut self, n: &str, keys: &[String], chain: &[String], default: &str, s: &mut Sel) -> R<String> {
        self.needs.insert(Need::Mirror(n.to_string()));
        let t = filtered(&mirror_table(n, self.hash12)?.sql(), keys);
        let mut arms = vec![];
        for cv in chain {
            let pv = self.p(cv);
            let mut on = vec![format!("{{A}}.vkey = {pv}")];
            for (j, k) in keys.iter().enumerate() {
                on.push(format!("{{A}}.k{j} = {k}"));
            }
            let a = self.join(s, &t, &on, "i");
            arms.push(format!("WHEN {a}.p THEN ft_hl({a}.hi, {a}.lo, {a}.s)"));
        }
        Ok(format!("(CASE {} ELSE {default} END)", arms.join(" ")))
    }

    // ---------- attributes ----------

    fn attr(&mut self, base: &Expr, name: &str, f: &Frame, s: &mut Sel) -> R<String> {
        let ExprKind::Ref(dn) = &*base.kind else {
            return Err("an attribute of a computed member".into());
        };
        let Some(d) = self.e.data.dim_id(dn) else {
            return Err(format!("`{dn}.{name}`"));
        };
        if self.e.model.nodes.contains_key(dn) {
            return Err(format!("`{dn}.{name}`"));
        }
        let dd = &self.e.data.dims[d as usize];
        let di = &self.e.model.dims[dn];
        let numeric = if dd.is_time {
            matches!(name, "days" | "index" | "fiscal_year" | "fiscal_quarter" | "fiscal_half" | "fiscal_period")
        } else {
            matches!(
                di.attrs.get(name),
                Some(ftern_lang::ast::TypeExpr::Number | ftern_lang::ast::TypeExpr::Money { .. } | ftern_lang::ast::TypeExpr::Quantity(_))
            )
        };
        if !numeric {
            return Err(format!("`{dn}.{name}` is not a number"));
        }
        let k = match f.get(d) {
            Some(k) if k.level.is_none() => k.clone(),
            Some(_) => return Ok("ft_blank()".into()),
            None => return Err(format!("{dn} is not bound for `{dn}.{name}`")),
        };
        let e = self.e;
        let nm = name.to_string();
        let id = self.side.vals(format!("attr:{d}:{name}"), || {
            (0..e.data.dims[d as usize].len() as u32)
                .map(|i| {
                    let v = match e.member_attr(d, i, &nm) {
                        Ok(Val::Num(x)) => SqlVal::Num(x),
                        Ok(Val::Blank) => SqlVal::Blank,
                        _ => SqlVal::Err,
                    };
                    (i as i64, 0, v)
                })
                .collect()
        });
        Ok(self.val_join(s, id, &k.col, "0"))
    }

    // ---------- functions ----------

    fn arg<'b>(&self, args: &'b [Arg], pos: usize, name: &str) -> Option<&'b Arg> {
        args.iter()
            .find(|a| a.name.as_deref() == Some(name))
            .or_else(|| args.iter().filter(|a| a.name.is_none()).nth(pos))
    }

    fn arg_x(&mut self, args: &[Arg], pos: usize, name: &str, f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        match self.arg(args, pos, name) {
            Some(a) => {
                let x = a.value.clone();
                self.vx(&x, f, v, s)
            }
            None => Ok(X::op(Instr::Blank, vec![])),
        }
    }

    fn call(&mut self, name: &str, args: &[Arg], f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        let need = |pos: usize, n: &str| -> R<Arg> {
            args.iter()
                .find(|a| a.name.as_deref() == Some(n))
                .or_else(|| args.iter().filter(|a| a.name.is_none()).nth(pos))
                .cloned()
                .ok_or_else(|| format!("{name}() needs `{n}`"))
        };
        Ok(match name {
            "sum" | "agg" | "count" | "min" | "max" | "avg" => {
                let a = need(0, "x")?;
                X::Leaf(self.agg(name, &a, None, f, v, s)?)
            }
            "wavg" => {
                let a = need(0, "x")?;
                let w = need(1, "weight")?;
                let over = w.over.clone().or(a.over.clone());
                let by = w.by.clone().or(a.by.clone());
                let x = Arg {
                    name: None,
                    value: a.value.clone(),
                    over,
                    by,
                };
                X::Leaf(self.agg("wavg", &x, Some(&w.value), f, v, s)?)
            }
            "prev" | "next" | "shift" | "ago" | "opening" => X::Leaf(self.shift(name, args, f, v, s)?),
            "movement" => {
                let a = need(0, "x")?;
                let cur = self.vx(&a.value, f, v, s)?;
                let p = self.shift("opening", args, f, v, s)?;
                X::op(Instr::Sub, vec![cur, X::Leaf(p)])
            }
            "closing" => {
                let a = need(0, "x")?;
                self.vx(&a.value, f, v, s)?
            }
            "ytd" | "qtd" | "htd" | "ltm" | "cum" | "rolling" => X::Leaf(self.window(name, args, f, v, s)?),
            "abs" | "sign" | "floor" | "ceiling" | "trunc" => {
                let x = self.arg_x(args, 0, "x", f, v, s)?;
                let i = match name {
                    "abs" => Instr::Abs,
                    "sign" => Instr::Sign,
                    "floor" => Instr::Floor,
                    "ceiling" => Instr::Ceiling,
                    _ => Instr::Trunc,
                };
                X::op(i, vec![x])
            }
            "round" => {
                let x = self.arg_x(args, 0, "x", f, v, s)?;
                let scale = match self.arg(args, 1, "scale").map(|a| const_dec(&a.value)) {
                    Some(Some(Some(d))) => d.to_i64().ok_or("round() scale is not an integer")?.clamp(0, 38) as u8,
                    _ => return Err("round() with a computed scale".into()),
                };
                let mode = match self.arg(args, 2, "mode").map(|a| &*a.value.kind) {
                    Some(ExprKind::Ref(m)) | Some(ExprKind::Str(m)) => Rounding::parse(m).ok_or("unknown rounding mode")?,
                    None => self.e.settings.rounding,
                    _ => return Err("round() with a computed mode".into()),
                };
                X::op(Instr::Round(scale, mode_idx(mode)), vec![x])
            }
            "min_of" | "max_of" => {
                let mut vs = vec![];
                for a in args {
                    let x = a.value.clone();
                    vs.push(self.vx(&x, f, v, s)?);
                }
                if vs.is_empty() {
                    return Ok(X::op(Instr::Blank, vec![]));
                }
                let n = vs.len() as u16;
                X::op(if name == "min_of" { Instr::MinOf(n) } else { Instr::MaxOf(n) }, vs)
            }
            "coalesce" => {
                let mut out = X::op(Instr::Blank, vec![]);
                for a in args.iter().rev() {
                    let x = a.value.clone();
                    out = X::op(Instr::Coalesce, vec![self.vx(&x, f, v, s)?, out]);
                }
                out
            }
            "clamp" => {
                let x = self.arg_x(args, 0, "x", f, v, s)?;
                let lo = self.arg_x(args, 1, "lo", f, v, s)?;
                let hi = self.arg_x(args, 2, "hi", f, v, s)?;
                X::op(Instr::Clamp, vec![x, lo, hi])
            }
            "safe_div" => {
                let a = self.arg_x(args, 0, "a", f, v, s)?;
                let b = self.arg_x(args, 1, "b", f, v, s)?;
                let d = self.arg_x(args, 2, "else", f, v, s)?;
                X::op(Instr::SafeDiv, vec![a, b, d])
            }
            "percent_change" => {
                let a = self.arg_x(args, 0, "new", f, v, s)?;
                let b = self.arg_x(args, 1, "old", f, v, s)?;
                X::op(Instr::Pct, vec![a, b])
            }
            "days" | "yearfrac" => {
                let t = self.time_leaf(f)?;
                let e = self.e;
                let key;
                let rows: Box<dyn FnOnce() -> Vec<(i64, i64, SqlVal)>> = if name == "days" {
                    key = "days".to_string();
                    Box::new(move || {
                        e.model
                            .calendar()
                            .periods
                            .iter()
                            .enumerate()
                            .map(|(i, p)| (i as i64, 0, SqlVal::Num(Dec::from_i64(p.days() as i64))))
                            .collect()
                    })
                } else {
                    let basis = match self.arg(args, 1, "basis").map(|a| &*a.value.kind) {
                        Some(ExprKind::DayCount(x)) => ftern_types::DayCount::parse(x).unwrap_or(ftern_types::DayCount::Act365),
                        None => self.e.settings.day_count,
                        _ => return Err("yearfrac() with a computed basis".into()),
                    };
                    key = format!("yearfrac:{basis:?}");
                    Box::new(move || {
                        e.model
                            .calendar()
                            .periods
                            .iter()
                            .enumerate()
                            .map(|(i, p)| {
                                (
                                    i as i64,
                                    0,
                                    match ftern_types::yearfrac(p.start, p.end, basis) {
                                        Ok(x) => SqlVal::Num(x),
                                        Err(_) => SqlVal::Err,
                                    },
                                )
                            })
                            .collect()
                    })
                };
                let id = self.side.vals(key, rows);
                X::Leaf(self.val_join(s, id, &t.col, "0"))
            }
            "convert" => {
                let x = self.arg_x(args, 0, "x", f, v, s)?;
                let to = match self.arg(args, 1, "to").map(|a| &*a.value.kind) {
                    Some(ExprKind::Ref(u)) => u.clone(),
                    _ => return Err("convert() needs to: unit".into()),
                };
                let factor = self.e.unit_factor(&to).map_err(|e| e.message)?;
                X::op(Instr::Div, vec![x, X::op(Instr::Lit(factor), vec![])])
            }
            "fx" => self.fx(args, f, v, s)?,
            "lookup" => {
                let (key, id) = self.relation(args, f, true)?;
                X::Leaf(self.val_join(s, id, &key, "0"))
            }
            _ if self.e.model.fns.contains_key(name) && !is_builtin(name) => {
                let body = self.inline(name, args)?;
                self.vx(&body, f, v, s)?
            }
            other => return Err(format!("{other}()")),
        })
    }

    /// `sum`/`count`/`min`/`max`/`avg`/`wavg` over dimensions (native `agg_values`): the
    /// operand at every combination of the targets, folded in native iteration order.
    fn agg(&mut self, fname: &str, a: &Arg, weight: Option<&Expr>, f: &Frame, v: &str, s: &mut Sel) -> R<String> {
        let ia = self.a("d");
        let mut ranges = vec![];
        let mut inner = Frame::default();
        for (j, k) in f.keys.iter().enumerate() {
            ranges.push((k.lo, k.hi));
            inner.keys.push(Key {
                col: format!("{ia}.k{j}"),
                ..k.clone()
            });
        }
        let nfixed = f.keys.len();
        let mut order = vec![];
        let mut wh: Vec<String> = vec![];
        let mut is = Sel::default();
        for dr in a.over.iter().flatten().chain(a.by.iter().flatten()) {
            if dr.via.is_some() {
                return Err(format!("{fname}() via a mapping"));
            }
            let d = self.e.data.dim_id(&dr.dim).ok_or_else(|| format!("unknown dimension {}", dr.dim))?;
            if let Some(l) = &dr.level
                && !self.e.model.dims[&dr.dim].levels.contains_key(l)
            {
                return Err(format!("{fname}() by an attribute"));
            }
            match inner.get(d).cloned() {
                Some(k) if k.level.is_none() => {}
                Some(k) => {
                    // Bound to a level value: iterate the leaves under it, in leaf order.
                    let l = k.level.clone().expect("level");
                    let (lo, hi) = (0, self.e.data.dims[d as usize].len() as i64);
                    let j = ranges.len();
                    ranges.push((lo, hi));
                    let leaf = format!("{ia}.k{j}");
                    let e = self.e;
                    let l2 = l.clone();
                    let id = self.side.map(format!("level:{d}:{l}"), || {
                        let lv = &e.data.dims[d as usize].levels[&l2];
                        lv.of_leaf.iter().enumerate().map(|(i, x)| (i as i64, *x as i64, 0)).collect()
                    });
                    let m = self.map_join(&mut is, id, &leaf);
                    wh.push(format!("{m}.b = {}", k.col));
                    inner = inner.with(Key {
                        dim: d,
                        level: None,
                        col: leaf.clone(),
                        lo,
                        hi,
                    });
                    order.push(leaf);
                }
                None => {
                    let (lo, hi) = self.scope(d, v)?;
                    let j = ranges.len();
                    ranges.push((lo, hi));
                    inner.keys.push(Key {
                        dim: d,
                        level: None,
                        col: format!("{ia}.k{j}"),
                        lo,
                        hi,
                    });
                    order.push(format!("{ia}.k{j}"));
                }
            }
        }
        self.note_rows(&ranges);
        let x = self.val(&a.value, &inner, v, &mut is)?;
        let w = match weight {
            Some(we) => Some(self.val(we, &inner, v, &mut is)?),
            None => None,
        };
        // Inner rows: the group keys, the order keys and the operand, each computed once.
        let mut cols_in: Vec<String> = (0..nfixed).map(|j| format!("{ia}.k{j} AS g{j}")).collect();
        for (i, o) in order.iter().enumerate() {
            cols_in.push(format!("{o} AS o{i}"));
        }
        cols_in.push(format!("{x} AS x"));
        if let Some(w) = &w {
            cols_in.push(format!("{w} AS w"));
        }
        let marked: Vec<(i64, i64, Option<usize>)> = ranges
            .iter()
            .enumerate()
            .map(|(j, (lo, hi))| (*lo, *hi, if j < nfixed { top_key(&f.keys[j].col) } else { None }))
            .collect();
        let inner_sql = format!(
            "SELECT {} FROM {} {}{}",
            cols_in.join(", "),
            inner_domain(&ia, &marked),
            is.joins.join(" "),
            if wh.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", wh.join(" AND "))
            },
        );
        let ord = if order.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", (0..order.len()).map(|i| format!("o{i}")).collect::<Vec<_>>().join(", "))
        };
        let aggx = match fname {
            "sum" | "agg" => format!("ft_sum_list(list(x{ord}))"),
            "min" => format!("ft_min_list(list(x{ord}))"),
            "max" => format!("ft_max_list(list(x{ord}))"),
            "count" => "CASE WHEN bool_or(ft_iserr(x)) THEN ft_err() ELSE ft_int(count(*) FILTER (WHERE ft_isval(x))) END".to_string(),
            "avg" => format!(
                "CASE WHEN bool_or(ft_iserr(x)) THEN ft_err() WHEN count(*) FILTER (WHERE ft_isval(x)) = 0 THEN ft_blank() \
                 ELSE ft_div(ft_sum_list(list(x{ord})), ft_int(count(*) FILTER (WHERE ft_isval(x)))) END"
            ),
            "wavg" => format!("ft_safe_div(ft_sum_list(list(ft_mul(x, w){ord})), ft_sum_list(list(w{ord})), ft_blank())"),
            _ => return Err(format!("{fname}()")),
        };
        let g: Vec<String> = (0..nfixed).map(|j| format!("g{j}")).collect();
        let mut gs = g.join(", ");
        if !gs.is_empty() {
            gs.push_str(", ");
        }
        let sub = format!(
            "(SELECT {gs}{aggx} AS v FROM ({inner_sql}) q{})",
            if g.is_empty() { String::new() } else { format!(" GROUP BY {}", g.join(", ")) }
        );
        let on: Vec<String> = f.keys.iter().enumerate().map(|(j, k)| format!("{{A}}.g{j} = {}", k.col)).collect();
        let al = self.join(s, &sub, &on, "a");
        // No combination at all (an empty dimension): native counts 0, and the rest is blank.
        Ok(if fname == "count" {
            format!("coalesce({al}.v, ft_int(0))")
        } else {
            format!("coalesce({al}.v, ft_blank())")
        })
    }

    /// `prev`, `next`, `shift`, `ago`, `opening` (native `at_time`).
    fn shift(&mut self, fname: &str, args: &[Arg], f: &Frame, v: &str, s: &mut Sel) -> R<String> {
        let a = self.arg(args, 0, "x").cloned().ok_or_else(|| format!("{fname}() needs x"))?;
        let t = self.time_leaf(f)?;
        let n = self.e.periods() as i64;
        let vi = self.version(v)?.clone();
        // j(t), the period read.
        let (jexpr, jlo, jhi) = match fname {
            "ago" => {
                let Some(na) = self.arg(args, 1, "n") else {
                    return Err("ago() needs an interval".into());
                };
                let ExprKind::Interval(k, unit) = &*na.value.kind else {
                    return Err("ago() needs an interval".into());
                };
                let k = k.to_i64().unwrap_or(1);
                match unit.as_str() {
                    "year" => {
                        let cal = self.e.model.calendar().clone();
                        let rows: Vec<(i64, i64, i64)> = (t.lo.max(0)..t.hi.min(n))
                            .map(|i| {
                                let p = &cal.periods[i as usize];
                                let j = cal
                                    .periods
                                    .iter()
                                    .position(|q| q.fiscal_year == p.fiscal_year - k as i32 && q.fiscal_period == p.fiscal_period)
                                    .map(|x| x as i64)
                                    .unwrap_or(-1);
                                (i, j, 0)
                            })
                            .collect();
                        let (lo, hi) = rows
                            .iter()
                            .filter(|r| r.1 >= 0)
                            .fold((i64::MAX, i64::MIN), |(lo, hi), r| (lo.min(r.1), hi.max(r.1 + 1)));
                        let id = self.side.map(format!("ago_year:{k}:{}:{}", t.lo, t.hi), || rows);
                        let m = self.map_join(s, id, &t.col);
                        (format!("coalesce({m}.b, -1)"), lo, hi.max(lo))
                    }
                    "quarter" => (format!("({} - {})", t.col, 3 * k), t.lo - 3 * k, t.hi - 3 * k),
                    _ => (format!("({} - {k})", t.col), t.lo - k, t.hi - k),
                }
            }
            "opening" => (format!("({} - 1)", t.col), t.lo - 1, t.hi - 1),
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
                let k = if fname == "prev" { -k } else { k };
                (format!("({} + {k})", t.col), t.lo + k, t.hi + k)
            }
        };
        let (jlo, jhi) = (jlo.max(0), jhi.min(n));
        let shifted = f.with(Key {
            col: jexpr.clone(),
            lo: jlo,
            hi: jhi.max(jlo),
            ..t.clone()
        });
        let dflt = match self.arg(args, 2, "default") {
            Some(d) if fname != "opening" => {
                let d = d.value.clone();
                Some(self.val(&d, f, v, s)?)
            }
            _ => None,
        };
        let blank_or_default = dflt.clone().unwrap_or_else(|| "ft_blank()".into());
        let xv = self.val(&a.value, &shifted, v, s)?;
        let before = match &vi.opening {
            Some(o) => {
                let xo = self.val(&a.value, &shifted, o, s)?;
                match &dflt {
                    Some(d) => format!("ft_coalesce({xo}, {d})"),
                    None => xo,
                }
            }
            None => blank_or_default.clone(),
        };
        Ok(format!(
            "(CASE WHEN {j} < 0 OR {j} >= {n} THEN {blank_or_default} WHEN {j} < {h0} THEN {before} ELSE {xv} END)",
            j = jexpr,
            h0 = vi.horizon.0
        ))
    }

    /// `ytd`, `qtd`, `htd`, `ltm`, `cum`, `rolling` (native `window`): the operand at every
    /// period from the window start to the current one, folded in period order.
    fn window(&mut self, fname: &str, args: &[Arg], f: &Frame, v: &str, s: &mut Sel) -> R<String> {
        let a = self.arg(args, 0, "x").cloned().ok_or_else(|| format!("{fname}() needs x"))?;
        let t = self.time_leaf(f)?;
        let n = self.e.periods() as i64;
        if t.lo < 0 || t.hi > n {
            return Err(format!("{fname}() at a shifted period"));
        }
        let cal = self.e.model.calendar().clone();
        let h0 = self.version(v)?.horizon.0 as i64;
        let width = match fname {
            "rolling" => match self.arg(args, 1, "n").map(|x| const_dec(&x.value)) {
                None => 1,
                Some(Some(Some(d))) => d.to_i64().unwrap_or(1).max(1),
                _ => return Err("rolling() with a computed width".into()),
            },
            _ => 0,
        };
        let avg = fname == "rolling"
            && self
                .arg(args, 2, "kind")
                .is_some_and(|k| matches!(&*k.value.kind, ExprKind::Ref(x) if x == "avg"));
        let from_of = |ti: i64| -> i64 {
            let p = &cal.periods[ti as usize];
            match fname {
                "ytd" => cal.periods.iter().position(|q| q.fiscal_year == p.fiscal_year).unwrap_or(0) as i64,
                "qtd" => cal
                    .periods
                    .iter()
                    .position(|q| q.fiscal_year == p.fiscal_year && q.fiscal_quarter == p.fiscal_quarter)
                    .unwrap_or(0) as i64,
                "htd" => cal
                    .periods
                    .iter()
                    .position(|q| q.fiscal_year == p.fiscal_year && q.fiscal_half == p.fiscal_half)
                    .unwrap_or(0) as i64,
                "ltm" => {
                    let per_year = cal.periods.iter().filter(|q| q.fiscal_year == p.fiscal_year).count().max(1) as i64;
                    (ti + 1 - per_year).max(0)
                }
                "cum" => h0,
                _ => (ti + 1 - width).max(0),
            }
            .min(ti)
        };
        let mut rows = vec![];
        let mut lo_min = t.lo;
        for ti in t.lo..t.hi {
            let from = from_of(ti);
            lo_min = lo_min.min(from);
            rows.push((ti, from, 0));
        }
        // The window as a SQL window frame, when the calendar makes it regular: a period group
        // (fiscal year, quarter, half, or the horizon) from its start, or a fixed number of
        // periods. Each is checked against the native window start for every period.
        let all: Vec<(i64, i64)> = (lo_min..t.hi).map(|ti| (ti, from_of(ti))).collect();
        let grouped = matches!(fname, "ytd" | "qtd" | "htd" | "cum")
            && all
                .iter()
                .all(|(ti, from)| all.iter().filter(|(tj, _)| tj <= ti).all(|(tj, fj)| (tj >= from) == (fj == from)));
        let rows_back = match fname {
            "rolling" => Some(width),
            "ltm" => {
                let w = all.last().map(|(ti, from)| ti + 1 - from).unwrap_or(1);
                all.iter().all(|(ti, from)| *from == (ti + 1 - w).max(0)).then_some(w)
            }
            _ => None,
        };
        let id = self.side.map(format!("win:{fname}:{width}:{h0}:{}:{}", t.lo, t.hi), || rows);
        let tpos = f.pos(self.time()).expect("time");
        // R: the operand over the window's whole period range.
        let ra = self.a("d");
        let mut rf = Frame::default();
        let mut rr = vec![];
        for (j, k) in f.keys.iter().enumerate() {
            let (lo, hi) = if j == tpos { (lo_min, t.hi) } else { (k.lo, k.hi) };
            rr.push((lo, hi));
            rf.keys.push(Key {
                col: format!("{ra}.k{j}"),
                lo,
                hi,
                ..k.clone()
            });
        }
        self.note_rows(&rr);
        let mut rs = Sel::default();
        let x = self.val(&a.value, &rf, v, &mut rs)?;
        let rks: Vec<String> = (0..f.keys.len()).map(|j| format!("{ra}.k{j} AS k{j}, ")).collect();
        let rmarked: Vec<(i64, i64, Option<usize>)> = rr
            .iter()
            .enumerate()
            .map(|(j, (lo, hi))| (*lo, *hi, if j == tpos { None } else { top_key(&f.keys[j].col) }))
            .collect();
        let rel = format!("(SELECT {}{x} AS v FROM {} {})", rks.concat(), inner_domain(&ra, &rmarked), rs.joins.join(" "));
        let g: Vec<String> = (0..f.keys.len()).map(|j| format!("k{j} AS g{j}, ")).collect();
        let others: Vec<String> = (0..f.keys.len()).filter(|j| *j != tpos).map(|j| format!("k{j}")).collect();
        let sub = if grouped || rows_back.is_some() {
            // W as a window function over R, partitioned by the other keys (and the period
            // group), ordered by period.
            let (src, part, frame) = if grouped {
                let gid = self.side.map(format!("wing:{fname}:{h0}:{lo_min}:{}", t.hi), || {
                    all.iter().map(|(a, b)| (*a, *b, 0)).collect()
                });
                let m = self.a("m");
                let mut part = others.clone();
                part.push("grp".into());
                (
                    format!(
                        "(SELECT q.*, {m}.b AS grp FROM {rel} q JOIN {} {m} ON {m}.id = {gid} AND {m}.a = q.k{tpos})",
                        map_table(self.hash12).sql()
                    ),
                    part,
                    "UNBOUNDED PRECEDING".to_string(),
                )
            } else {
                (rel.clone(), others.clone(), format!("{} PRECEDING", rows_back.expect("rows") - 1))
            };
            let w = format!(
                "(PARTITION BY {} ORDER BY k{tpos} ROWS BETWEEN {frame} AND CURRENT ROW)",
                if part.is_empty() { "1".to_string() } else { part.join(", ") }
            );
            let fold = format!("ft_sum_list(list(v ORDER BY k{tpos}) OVER {w})");
            let fold = if avg { format!("ft_div({fold}, ft_int(count(*) OVER {w}))") } else { fold };
            format!("(SELECT {}{fold} AS v FROM {src} q)", g.concat())
        } else {
            // W: per frame row, the fold over its window, as a range join.
            let wa = self.a("d");
            let wr: Vec<(i64, i64)> = f.keys.iter().map(|k| (k.lo, k.hi)).collect();
            let r = self.a("r");
            let m = self.a("m");
            let mut on = vec![format!("{r}.k{tpos} >= {m}.b"), format!("{r}.k{tpos} <= {wa}.k{tpos}")];
            for j in 0..f.keys.len() {
                if j != tpos {
                    on.push(format!("{r}.k{j} = {wa}.k{j}"));
                }
            }
            let fold = format!("ft_sum_list(list({r}.v ORDER BY {r}.k{tpos}))");
            let fold = if avg { format!("ft_div({fold}, ft_int(count(*)))") } else { fold };
            let g: Vec<String> = (0..f.keys.len()).map(|j| format!("{wa}.k{j} AS g{j}, ")).collect();
            let gby: Vec<String> = (0..f.keys.len()).map(|j| format!("{wa}.k{j}")).collect();
            format!(
                "(SELECT {}{fold} AS v FROM {} JOIN {} {m} ON {m}.id = {id} AND {m}.a = {wa}.k{tpos} JOIN {rel} {r} ON {} GROUP BY {})",
                g.concat(),
                inner_domain(
                    &wa,
                    &wr.iter().zip(&f.keys).map(|((lo, hi), k)| (*lo, *hi, top_key(&k.col))).collect::<Vec<_>>()
                ),
                map_table(self.hash12).sql(),
                on.join(" AND "),
                gby.join(", ")
            )
        };
        let on: Vec<String> = f.keys.iter().enumerate().map(|(j, k)| format!("{{A}}.g{j} = {}", k.col)).collect();
        let al = self.join(s, &sub, &on, "w");
        Ok(format!("coalesce({al}.v, ft_blank())"))
    }

    /// `lookup(rel, attr)` / `exists(rel)` (native `relation_rows`) when the frame binds every
    /// dimension of the relation to a leaf and every row names all of them: the matching rows
    /// are then exactly the rows with the frame's member tuple. The result per tuple is a
    /// compile-time constant: the attribute for one row, an error for several (`FTERN_LOOKUP`),
    /// blank for none. Returns the tuple's key expression and the value table id.
    fn relation(&mut self, args: &[Arg], f: &Frame, value: bool) -> R<(String, u32)> {
        let rel = match self.arg(args, 0, "relation").map(|a| &*a.value.kind) {
            Some(ExprKind::Ref(r)) => r.clone(),
            _ => return Err("lookup() needs a relation".into()),
        };
        if self.arg(args, 2, "at").is_some() {
            return Err("lookup() with at:".into());
        }
        let decl = self.e.model.relations.get(&rel).ok_or("unknown relation")?;
        let attr = if value {
            match self.arg(args, 1, "attribute").map(|a| &*a.value.kind) {
                Some(ExprKind::Ref(a)) | Some(ExprKind::Str(a)) => Some(a.clone()),
                _ => return Err("lookup() with a computed attribute".into()),
            }
        } else {
            None
        };
        if let Some(a) = &attr {
            let ty = decl.attributes.iter().find(|(n, _)| n == a).map(|(_, t)| t);
            if !matches!(
                ty,
                Some(ftern_lang::ast::TypeExpr::Number | ftern_lang::ast::TypeExpr::Money { .. } | ftern_lang::ast::TypeExpr::Quantity(_))
            ) {
                return Err(format!("lookup() of a non-numeric attribute {a}"));
            }
        }
        let mut dims = vec![];
        for dn in &decl.dims {
            let d = self.e.data.dim_id(dn).ok_or("unknown dimension")?;
            match f.get(d) {
                Some(k) if k.level.is_none() => dims.push((d, k.col.clone(), self.e.data.dims[d as usize].len() as i64)),
                _ => return Err(format!("lookup() on {rel} without a single {dn} member")),
            }
        }
        let rows = self.e.relations.get(&rel).ok_or("unknown relation")?;
        if rows.iter().any(|r| r.keys.len() != dims.len()) {
            return Err(format!("{rel} has rows that leave a dimension open"));
        }
        let span: i64 = dims
            .iter()
            .try_fold(1i64, |acc, (_, _, n)| acc.checked_mul((*n).max(1)))
            .ok_or("relation too large")?;
        if span > (1i64 << 62) {
            return Err("relation too large".into());
        }
        // Mixed-radix code of a member tuple.
        let mut key = String::from("0");
        for (_, col, n) in &dims {
            key = format!("(({key}) * {n} + {col})");
        }
        let code = |r: &crate::engine::RelRow| -> i64 { dims.iter().fold(0i64, |acc, (d, _, n)| acc * n + r.keys[d] as i64) };
        let mut by: std::collections::BTreeMap<i64, Vec<SqlVal>> = std::collections::BTreeMap::new();
        for r in rows {
            let v = match &attr {
                None => SqlVal::Num(Dec::ONE),
                Some(a) => match r.attrs.get(a) {
                    Some(Val::Num(x)) => SqlVal::Num(*x),
                    None | Some(Val::Blank) => SqlVal::Blank,
                    _ => return Err(format!("{rel}.{a} holds a value that is not a number")),
                },
            };
            by.entry(code(r)).or_default().push(v);
        }
        let out: Vec<(i64, i64, SqlVal)> = by
            .into_iter()
            .map(|(k, vs)| {
                let v = if vs.len() > 1 && value {
                    SqlVal::Err
                } else if value {
                    vs[0]
                } else {
                    SqlVal::Num(Dec::ONE)
                };
                (k, 0, v)
            })
            .collect();
        let id = self.side.vals(format!("rel:{rel}:{attr:?}:{}", out.len()), || out);
        Ok((key, id))
    }

    /// `fx(x, to:, rate:)` (native `fx_call`, 11 §1): the rate is looked up per period (and
    /// per member for a dependent currency) when the node is compiled.
    fn fx(&mut self, args: &[Arg], f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        let a = self.arg(args, 0, "x").cloned().ok_or("fx() needs x")?;
        if self.arg(args, 99, "on").is_some() {
            return Err("fx() with an explicit date".into());
        }
        let to = match self.arg(args, 99, "to").map(|a| &*a.value.kind) {
            Some(ExprKind::Ref(c)) | Some(ExprKind::Str(c)) => c.clone(),
            _ => return Err("fx() needs to: CCY".into()),
        };
        let rate_type = match self.arg(args, 99, "rate").map(|a| &*a.value.kind) {
            Some(ExprKind::Ref(r)) | Some(ExprKind::Str(r)) => r.clone(),
            None => "closing".to_string(),
            _ => return Err("fx() with a computed rate type".into()),
        };
        let t = self.time_leaf(f)?;
        let ty = ftern_lang::check::type_of(&self.e.model, &a.value).map_err(|e| e.message)?;
        // (member key column or none, currency per member index)
        let (mcol, ccys): (Option<String>, Vec<Option<String>>) = match ty.vt {
            VT::Num { ccy: Some(Ccy::Static(c)), .. } => (None, vec![Some(c)]),
            VT::Num {
                ccy: Some(Ccy::Dep(dn, attr)), ..
            } => {
                let d = self.e.data.dim_id(&dn).ok_or("unknown dimension")?;
                let k = match f.get(d) {
                    Some(k) if k.level.is_none() => k.clone(),
                    _ => return Err(format!("fx(): the currency depends on {dn}, which is not a single member here")),
                };
                let n = self.e.data.dims[d as usize].len() as u32;
                let cs = (0..n)
                    .map(|i| match self.e.member_attr(d, i, &attr) {
                        Ok(Val::Text(c)) => Some(c.to_string()),
                        _ => None,
                    })
                    .collect();
                (Some(k.col), cs)
            }
            _ => return Err("fx() of a value that is not money".into()),
        };
        let x = self.vx(&a.value, f, v, s)?;
        let minor = ftern_types::currency::iso_minor(&to).unwrap_or(2);
        let e = self.e;
        let cal = e.model.calendar().clone();
        let (to2, rt) = (to.clone(), rate_type.clone());
        let id = self.side.vals(format!("fx:{to}:{rate_type}:{ccys:?}"), move || {
            let mut out = vec![];
            for (mi, from) in ccys.iter().enumerate() {
                for (ti, p) in cal.periods.iter().enumerate() {
                    let on = if rt == "closing" { p.end.add_days(-1) } else { p.start };
                    let price = match from {
                        // Same currency: no conversion; the amount keeps its precision.
                        Some(c) if *c == to2 => SqlVal::Blank,
                        Some(c) => match e.rates.lookup(c, &to2, &rt, on) {
                            Ok(l) => SqlVal::Num(l.price),
                            Err(_) => SqlVal::Err,
                        },
                        None => SqlVal::Err,
                    };
                    out.push((mi as i64, ti as i64, price));
                }
            }
            out
        });
        let price = self.val_join(s, id, mcol.as_deref().unwrap_or("0"), &t.col);
        Ok(X::op(Instr::Fx(minor + 6), vec![x, X::Leaf(price)]))
    }

    /// `x[...]` (native `index`): a version, a relative period, or a single member. A
    /// selector that could be blank or fail to resolve (where `?` would matter) is refused at
    /// compile time, so `lenient` changes nothing for what is compiled here.
    fn index(&mut self, base: &Expr, sels: &[Selector], _lenient: bool, f: &Frame, v: &str, s: &mut Sel) -> R<X> {
        let mut fr = f.clone();
        let mut ver = v.to_string();
        let mut guard: Vec<String> = vec![];
        for sel in sels {
            if sel.is_in {
                return Err("an `in` selector".into());
            }
            if sel.dim.as_deref() == Some("Version") {
                if let ExprKind::Ref(x) = &*sel.value.kind {
                    if !self.e.versions.contains_key(x) {
                        return Err(format!("unknown version {x}"));
                    }
                    ver = x.clone();
                }
                continue;
            }
            if let Some(dn) = &sel.dim
                && let Some(d) = self.e.data.dim_id(dn)
                && let ExprKind::Bin(op @ (BinOp::Add | BinOp::Sub), l, r) = &*sel.value.kind
                && matches!(&*l.kind, ExprKind::Ref(x) if x == dn)
                && let ExprKind::Num(k) = &*r.kind
            {
                let k = k.to_i64().unwrap_or(0) * if *op == BinOp::Sub { -1 } else { 1 };
                let len = self.e.data.dims[d as usize].len() as i64;
                let key = match fr.get(d) {
                    Some(k0) if k0.level.is_none() => k0.clone(),
                    _ => return Err(format!("{dn} - k without a single {dn} member")),
                };
                let col = format!("({} + {k})", key.col);
                guard.push(format!("{col} < 0 OR {col} >= {len}"));
                fr = fr.with(Key {
                    col,
                    lo: (key.lo + k).max(0),
                    hi: (key.hi + k).min(len).max((key.lo + k).max(0)),
                    ..key
                });
                continue;
            }
            let (d, i) = match &*sel.value.kind {
                ExprKind::MemberLit { dim, key } if !dim.contains('.') => {
                    let d = self.e.data.dim_id(dim).ok_or("unknown dimension")?;
                    if self.e.data.dims[d as usize].is_time {
                        return Err("a period selector".into());
                    }
                    match self.e.data.dims[d as usize].find(key) {
                        Some(i) => (d, i),
                        None => return Err("a selector that is not a single member".into()),
                    }
                }
                ExprKind::Str(t) if sel.dim.is_some() => {
                    let dn = sel.dim.as_ref().expect("dim");
                    let d = self.e.data.dim_id(dn).ok_or("unknown dimension")?;
                    if self.e.data.dims[d as usize].is_time {
                        return Err("a period selector".into());
                    }
                    match self.e.data.dims[d as usize].find(t) {
                        Some(i) => (d, i),
                        None => return Err("a selector that is not a single member".into()),
                    }
                }
                _ => return Err("a computed selector".into()),
            };
            fr = fr.with(Key {
                dim: d,
                level: None,
                col: i.to_string(),
                lo: i as i64,
                hi: i as i64 + 1,
            });
        }
        if guard.is_empty() {
            return self.vx(base, &fr, &ver, s);
        }
        let x = self.val(base, &fr, &ver, s)?;
        Ok(X::Leaf(format!("(CASE WHEN {} THEN ft_blank() ELSE {x} END)", guard.join(" OR "))))
    }
}

/// Builtins the native evaluator handles before user functions.
fn is_builtin(f: &str) -> bool {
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

/// The accumulator form `x = prev(x [, 1] [, default: d]) ± f1 ± f2 …` (left to right) or
/// `x = f + prev(x …)`, with no `f` reading `x` (06 §3 rule 2). Returns the prev call's
/// arguments and the terms in native evaluation order, each with "subtract".
/// An accumulator: the `prev` call's arguments and the terms, each with "subtract".
type Accum<'m> = (&'m [Arg], Vec<(bool, &'m Expr)>);

fn accumulator<'m>(e: &Engine, name: &str, expr: &'m Expr) -> Option<Accum<'m>> {
    let is_prev = |x: &'m Expr| -> Option<&'m [Arg]> {
        let ExprKind::Call { name: f, args } = &*x.kind else { return None };
        if f != "prev" || e.model.fns.contains_key(f) {
            return None;
        }
        let first = args
            .iter()
            .find(|a| a.name.as_deref() == Some("x"))
            .or_else(|| args.iter().find(|a| a.name.is_none()))?;
        if !matches!(&*first.value.kind, ExprKind::Ref(n) if n == name) || first.over.is_some() || first.by.is_some() {
            return None;
        }
        let n = args
            .iter()
            .find(|a| a.name.as_deref() == Some("n"))
            .or_else(|| args.iter().filter(|a| a.name.is_none()).nth(1));
        match n.map(|a| const_dec(&a.value)) {
            None => {}
            Some(Some(Some(d))) if d == Dec::ONE => {}
            _ => return None,
        }
        Some(args)
    };
    let mut terms = vec![];
    let mut cur = expr;
    let args = loop {
        if let Some(a) = is_prev(cur) {
            break a;
        }
        match &*cur.kind {
            ExprKind::Bin(op @ (BinOp::Add | BinOp::Sub), l, r) => {
                terms.push((*op == BinOp::Sub, r));
                cur = l;
            }
            _ => {
                // `f + prev(x)`.
                if let ExprKind::Bin(BinOp::Add, l, r) = &*expr.kind
                    && let Some(a) = is_prev(r)
                {
                    terms = vec![(false, l)];
                    break a;
                }
                return None;
            }
        }
    };
    terms.reverse();
    if terms.is_empty() || terms.len() > 64 || terms.iter().any(|(_, t)| mentions(e, t, name, 0)) {
        return None;
    }
    if let Some(d) = args.iter().find(|a| a.name.as_deref() == Some("default"))
        && mentions(e, &d.value, name, 0)
    {
        return None;
    }
    Some((args, terms))
}

/// Compile one measure in one version, or say why it stays native.
pub fn node(e: &Engine, name: &str, v: &str, hash12: &str, side: &mut Side) -> R<Compiled> {
    let ni = e.model.nodes.get(name).ok_or("unknown node")?;
    let m: &MeasureDecl = match &ni.kind {
        NodeKind::Measure(m) => m,
        NodeKind::Input(_) => return Err("inputs are read where they are used".into()),
        NodeKind::Metric(_) => return Err("metrics are evaluated at query grain (06 §7)".into()),
    };
    if e.model.solve_of.contains_key(name) {
        return Err("a solve block".into());
    }
    if !ni.ty.vt.is_num() {
        return Err("not a number".into());
    }
    match &m.domain {
        Domain::Dense => {}
        Domain::Sparse => return Err("a sparse domain".into()),
        Domain::Where(_) => return Err("a `where` domain".into()),
        Domain::Within(_) => return Err("a `within` domain".into()),
    }
    let dims = e.shape_dims(name);
    for (d, _) in &dims {
        let di = &e.model.dims[&e.data.dims[*d as usize].name];
        if di.decl.valid_from.is_some() || di.decl.valid_to.is_some() {
            return Err(format!("member validity on {}", di.name));
        }
    }
    let vi = e.versions.get(v).ok_or("unknown version")?;
    let mut cx = Cx {
        e,
        hash12,
        side,
        params: vec![],
        needs: BTreeSet::new(),
        alias: 0,
        rows: 0,
        lets: vec![],
        programs: vec![],
        this: (name.to_string(), v.to_string()),
        depth: 0,
    };
    let pv = cx.p(v);
    let mut ranges = vec![];
    let mut frame = Frame::default();
    let mut total: u64 = 1;
    for (j, (d, l)) in dims.iter().enumerate() {
        let (lo, hi) = match l {
            Some(l) => (0, cx.level_len(*d, l)?),
            None if *d == e.time_id => (vi.horizon.0 as i64, vi.horizon.1 as i64),
            None => (0, e.data.dims[*d as usize].len() as i64),
        };
        total = total.saturating_mul((hi - lo).max(0) as u64);
        ranges.push((lo, hi));
        frame.keys.push(Key {
            dim: *d,
            level: l.clone(),
            col: format!("d.k{j}"),
            lo,
            hi,
        });
    }
    if total > e.settings.max_dense_cells {
        return Err("more dense cells than max_dense_cells (native reports the error)".into());
    }
    cx.note_rows(&ranges);
    let table = node_table(name, hash12)?;
    let rmode = m.round.as_ref().map(|(sc, md)| {
        let mode = md.as_deref().and_then(Rounding::parse).unwrap_or(e.settings.rounding);
        (*sc, mode_idx(mode))
    });
    let ks: Vec<String> = (0..dims.len()).map(|j| format!("k{j}")).collect();
    let mut sel = Sel::default();
    let accum = accumulator(e, name, &m.expr);
    let accum_time = if accum.is_some() {
        dims.iter().position(|(d, l)| *d == e.time_id && l.is_none())
    } else {
        None
    };
    let body = if let Some((pargs, terms)) = accum {
        let tp = dims
            .iter()
            .position(|(d, l)| *d == e.time_id && l.is_none())
            .ok_or("an accumulator without time")?;
        let mut tv = vec![];
        let mut signs: u64 = 0;
        for (i, (sub, t)) in terms.iter().enumerate() {
            tv.push(cx.val(t, &frame, v, &mut sel)?);
            if *sub {
                signs |= 1 << i;
            }
        }
        let k = tv.len();
        let fv = format!("list_value({})", tv.join(", "));
        // The value before the horizon's first period (native `at_time` at t = h0).
        let dflt = match pargs.iter().find(|a| a.name.as_deref() == Some("default")) {
            Some(d) => cx.val(&d.value, &frame, v, &mut sel)?,
            None => "ft_blank()".into(),
        };
        let h0 = vi.horizon.0 as i64;
        let base = if h0 == 0 {
            dflt
        } else {
            match &vi.opening {
                Some(o) => {
                    let mut f0 = frame.clone();
                    f0.keys[tp].col = format!("{}", h0 - 1);
                    f0.keys[tp].lo = h0 - 1;
                    f0.keys[tp].hi = h0;
                    let xo = cx.read(name, &f0, o, &mut sel)?;
                    format!("ft_coalesce({xo}, {dflt})")
                }
                None => dflt,
            }
        };
        let others: Vec<usize> = (0..dims.len()).filter(|j| *j != tp).collect();
        let g: Vec<String> = others.iter().map(|j| format!("q.k{j} AS k{j}, ")).collect();
        let gby: Vec<String> = others.iter().map(|j| format!("q.k{j}")).collect();
        let (rs, rm) = rmode.unwrap_or((255, 0));
        let inner = format!(
            "SELECT {}unnest(list(q.k{tp} ORDER BY q.k{tp})) AS k{tp}, unnest(ft_accum(list(q.base ORDER BY q.k{tp})[1], flatten(list(q.fv ORDER BY q.k{tp})), {k}::UTINYINT, {signs}::UBIGINT, {rs}::UTINYINT, {rm}::UTINYINT)) AS v \
             FROM (SELECT d.*, {fv} AS fv, {base} AS base FROM {} {}) q{}",
            g.concat(),
            DOMAIN,
            sel.joins.join(" "),
            if gby.is_empty() {
                String::new()
            } else {
                format!(" GROUP BY {}", gby.join(", "))
            }
        );
        inner
    } else {
        let x = cx.vx(&m.expr, &frame, v, &mut sel)?;
        let x = match rmode {
            Some((sc, md)) => X::op(Instr::Round(sc, md), vec![x]),
            None => x,
        };
        let x = cx.emit(x);
        let dk: Vec<String> = (0..dims.len()).map(|j| format!("d.k{j}, ")).collect();
        format!("SELECT {}{x} AS v FROM {DOMAIN} {}", dk.concat(), sel.joins.join(" "))
    };
    let mut kl = ks.join(", ");
    if !kl.is_empty() {
        kl.push_str(", ");
    }
    let stmt = format!("INSERT INTO {} SELECT {kl}{pv}, ft_c(v), ft_s(v) FROM ({body}) q0", table.sql());
    let full = expand_marks(&stmt.replace(DOMAIN, &domain_sql("d", &ranges)), false, hash12);
    // The sliced run updates the slice's rows in place (they exist: the node was computed
    // whole first) and returns them, so its errors are found without scanning the table.
    let tn = super::quote(table.name());
    let on: String = (0..dims.len()).map(|j| format!(" AND {tn}.k{j} = z.k{j}")).collect();
    let back: String = (0..dims.len()).map(|j| format!("{tn}.k{j}, ")).collect();
    let sliced_body = expand_marks(&body.replace(DOMAIN, &domain_slice_sql("d", &ranges, hash12)), true, hash12);
    let sliced = format!(
        "UPDATE {} SET c = z.c, s = z.s FROM (SELECT {kl}ft_c(v) AS c, ft_s(v) AS s FROM ({sliced_body}) q0) z WHERE {tn}.version = {pv}{on} RETURNING {back}{tn}.c, {tn}.s",
        table.sql()
    );
    Ok(Compiled {
        stmt: CompiledSql::new(full),
        stmt_slice: CompiledSql::new(sliced),
        accum_time,
        params: cx.params,
        needs: cx.needs.into_iter().collect(),
        table,
        nkeys: dims.len(),
        rows: cx.rows,
        cells: total,
        programs: cx.programs,
    })
}

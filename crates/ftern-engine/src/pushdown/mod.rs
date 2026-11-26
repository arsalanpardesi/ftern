//! SQL pushdown (sql_pushdown_spec): compile eligible nodes to DuckDB queries that give the
//! same digits as the native evaluator.
//!
//! The engine does no I/O. It compiles a node to SQL text and hands it to a [`SqlBackend`]
//! (implemented by `ftern-store` over DuckDB), which runs it and returns rows. The native
//! evaluator stays the reference (spec §3.1): a node runs on SQL only when the planner finds
//! every operation in its formula eligible (§5), and `shadow` mode checks every SQL node
//! against a native evaluation cell by cell (§9).
//!
//! Security (§8): SQL text is built only here, from the compiled model, the engine's member
//! indices and integer literals. Versions are bound parameters. The only way to hand SQL to
//! the backend is a [`CompiledSql`], whose constructor is private to this module.

pub mod compile;
pub(crate) mod exec;

use crate::eval::{Cache, Coord};
use ftern_types::{Code, Dec, Error, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The workspace setting `calc_backend` (§9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcBackend {
    /// Every node native. The default.
    Native,
    /// The planner's assignment (§5).
    Auto,
    /// Every eligible node both ways, compared cell by cell.
    Shadow,
}

impl CalcBackend {
    pub fn parse(s: &str) -> Option<CalcBackend> {
        Some(match s {
            "native" => CalcBackend::Native,
            "auto" => CalcBackend::Auto,
            "shadow" => CalcBackend::Shadow,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            CalcBackend::Native => "native",
            CalcBackend::Auto => "auto",
            CalcBackend::Shadow => "shadow",
        }
    }
}

/// Default for `pushdown_min_rows` (§5.3). A heuristic, tuned from `ftern bench`: below it a
/// query's fixed setup cost outweighs the native evaluator. On the 2026-11-25 runs, bench `s`
/// (nodes of 4 800 cells) was slower on SQL and bench `m` (24 000 to 48 000) 2.2× faster;
/// SQL nodes cost about 1.5 ms each plus about 0.6 µs per cell, native about 2.4 µs per cell.
pub const DEFAULT_MIN_ROWS: u64 = 10_000;

/// SQL text produced by the pushdown compiler. Only this module can make one (§8.4), so any
/// SQL the backend runs through [`SqlBackend`] was generated from the compiled model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledSql(String);

impl CompiledSql {
    fn new(s: String) -> CompiledSql {
        CompiledSql(s)
    }
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// A table the backend may append to: a schema and a table name, both checked by the
/// compiler's quoting function. Only this module can make one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TableName {
    schema: &'static str,
    name: String,
}

impl TableName {
    pub fn schema(&self) -> &'static str {
        self.schema
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// The quoted, qualified form used in SQL text.
    pub fn sql(&self) -> String {
        format!("{}.{}", self.schema, quote(&self.name))
    }
}

/// Double-quote an identifier, doubling any `"` (§8.2). Names come from the compiled model:
/// identifiers or backtick names the checker accepted. Anything with a control character is
/// refused, so no name can end a statement or smuggle a comment.
pub(crate) fn quote(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    out.push('"');
    for ch in name.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.chars().any(|c| c.is_control())
}

/// A bound parameter (§6.2): versions and nothing else that comes from data.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Param {
    Text(String),
}

/// A value as the backend returns it: blank, a cell that errors (spec §3.5), or a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlVal {
    Blank,
    Err,
    Num(Dec),
}

/// One appended value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Int(i64),
    Text(String),
    Bool(bool),
    /// Coefficient and scale; `None` is blank. Scale 255 marks an error.
    Val(Option<i128>, Option<u8>),
    U64(Option<u64>),
    U8(Option<u8>),
    Null,
}

/// A column for a columnar append.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Col {
    I64(Vec<i64>),
    Text(Vec<String>),
    Bool(Vec<bool>),
    OptI64(Vec<Option<i64>>),
    OptU64(Vec<Option<u64>>),
    OptU8(Vec<Option<u8>>),
}

/// What the engine needs from a SQL engine. `ftern-store` implements it over DuckDB.
pub trait SqlBackend: Send {
    /// Run a statement with bound parameters; returns rows changed.
    fn exec(&self, sql: &CompiledSql, params: &[Param]) -> Result<usize>;
    /// Run a query whose columns are `nkeys` BIGINT keys, then `c HUGEINT`, `s UTINYINT`.
    fn rows(&self, sql: &CompiledSql, params: &[Param], nkeys: usize) -> Result<Vec<(Coord, SqlVal)>>;
    /// Bulk-append rows to a table through the appender.
    fn append(&self, table: &TableName, rows: &[Vec<Cell>]) -> Result<()>;
    /// Bulk-append columns (all the same length) in one columnar batch.
    fn append_cols(&self, table: &TableName, cols: Vec<Col>) -> Result<()>;
    /// Make pointwise kernels available to `ft_eval` before a statement that calls them.
    fn programs(&self, progs: &[(u32, compile::Program)]) -> Result<()>;
    /// Run single-threaded (`true`) or on all cores (`false`). For determinism tests (§10.5).
    fn single_thread(&self, on: bool) -> Result<()>;
}

/// Where each (node, version) runs, and why.
#[derive(Clone, Debug)]
pub struct Assign {
    /// The compiled node when it runs on SQL.
    pub sql: Option<compile::Compiled>,
    /// `eligible`, or the first native-only operation found, or the cost rule.
    pub reason: String,
    /// The SQL text, also when the cost rule kept the node native (for `explain`).
    pub text: Option<String>,
}

impl Assign {
    pub fn backend(&self) -> &'static str {
        if self.sql.is_some() { "sql" } else { "native" }
    }
}

/// Side tables of compile-time constants: member maps (level of a leaf, the period a shift
/// reads) and value tables (member attributes, period days, FX prices). Keyed by content, so
/// a map is appended once per engine state.
/// Rows of a member map: (a, b, x).
pub type MapRows = Vec<(i64, i64, i64)>;
/// Rows of a value table: (a, b, value).
pub type ValRows = Vec<(i64, i64, SqlVal)>;

#[derive(Default, Debug)]
pub struct Side {
    pub maps: BTreeMap<String, (u32, MapRows)>,
    pub vals: BTreeMap<String, (u32, ValRows)>,
    pub appended_maps: BTreeSet<u32>,
    pub appended_vals: BTreeSet<u32>,
    /// Pointwise kernels, keyed by their canonical text (so a literal's scale is part of
    /// the key: `1.0` and `1.00` are different programs).
    pub progs: BTreeMap<String, u32>,
    next: u32,
}

impl Side {
    pub(crate) fn map(&mut self, key: String, rows: impl FnOnce() -> MapRows) -> u32 {
        if let Some((id, _)) = self.maps.get(&key) {
            return *id;
        }
        self.next += 1;
        let id = self.next;
        self.maps.insert(key, (id, rows()));
        id
    }
    pub(crate) fn prog(&mut self, p: compile::Program) -> u32 {
        let key = format!("{p:?}");
        if let Some(id) = self.progs.get(&key) {
            return *id;
        }
        self.next += 1;
        self.progs.insert(key, self.next);
        self.next
    }
    pub(crate) fn vals(&mut self, key: String, rows: impl FnOnce() -> ValRows) -> u32 {
        if let Some((id, _)) = self.vals.get(&key) {
            return *id;
        }
        self.next += 1;
        let id = self.next;
        self.vals.insert(key, (id, rows()));
        id
    }
}

/// Pushdown state that lives as long as the engine's caches. Dropped with them.
#[derive(Default)]
pub struct SqlState {
    /// Planner results per (node, version).
    pub assign: HashMap<(String, String), Assign>,
    /// Whether (node, version) runs on SQL: the evaluator's per-cell check, without cloning.
    pub route: HashMap<(String, String), bool>,
    /// SQL nodes whose cache table holds valid rows for a version.
    pub done: BTreeSet<(String, String)>,
    /// SQL nodes whose rows are also in the native cache.
    pub loaded: BTreeSet<(String, String)>,
    /// Cells of SQL nodes that error; reading one re-evaluates it natively for the envelope.
    pub errs: HashMap<(String, String), BTreeSet<Coord>>,
    /// Native nodes materialized into a cache table for SQL consumers (§6.1).
    pub mats: BTreeSet<(String, String)>,
    /// Dirty slices of computed SQL nodes, recomputed when next needed (06 §6, §7).
    pub pending: HashMap<(String, String), crate::slice::Slice>,
    /// Dirty slices of materialized native nodes.
    pub mat_pending: HashMap<(String, String), crate::slice::Slice>,
    /// Written cells of mirrored inputs, by (input, stored version key).
    pub mirror_delta: BTreeMap<(String, String), BTreeSet<Coord>>,
    /// Inputs whose stored cells are mirrored for SQL reads.
    pub mirrors: BTreeSet<String>,
    /// Tables created by this engine (replaced on first use, so rows left by an earlier
    /// process are never read).
    pub created: BTreeSet<String>,
    pub side: Side,
    pub side_ready: bool,
    /// The pure-native cache used by `shadow` mode.
    pub shadow: Cache,
    /// Every (node, version) run on SQL, in order. For tests and `explain`.
    pub log: Vec<(String, String)>,
    /// How many runs recomputed only a dirty slice (06 §6). For tests and benchmarks.
    pub partial_runs: usize,
    /// The slice table's current rows, so an unchanged slice is not written again.
    pub last_slice: Option<Vec<(i64, i64, i64)>>,
    /// The first erroring cell of an SQL node in native order, once known (`None`: none).
    pub first_err: HashMap<(String, String), Option<Coord>>,
}

/// The pushdown configuration attached to an engine.
pub struct Pushdown {
    pub backend: Box<dyn SqlBackend>,
    pub mode: CalcBackend,
    pub min_rows: u64,
    /// First 12 hex digits of the model hash (07 §6).
    pub hash12: String,
    pub state: std::cell::RefCell<SqlState>,
}

impl Pushdown {
    pub fn new(backend: Box<dyn SqlBackend>, mode: CalcBackend, min_rows: u64, model_hash: &str) -> Result<Pushdown> {
        let hash12: String = model_hash.chars().take(12).collect();
        if hash12.len() != 12 || !hash12.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::new(Code::Internal, "pushdown needs the model hash"));
        }
        Ok(Pushdown {
            backend,
            mode,
            min_rows,
            hash12,
            state: Default::default(),
        })
    }

    /// Forget every computed table and plan (members, relations or rates changed).
    pub fn reset(&self) {
        let mut st = self.state.borrow_mut();
        let created = std::mem::take(&mut st.created);
        *st = SqlState::default();
        st.created = created;
    }

    /// Forget the dirty slices of a cell write (06 §6): SQL nodes and materialized nodes
    /// recompute only those rows when next needed; the input's mirror takes the written
    /// cells as a delta. A loaded SQL node leaves the native cache whole (it reloads).
    pub fn drop_slices(&self, e: &crate::engine::Engine, slices: &BTreeMap<String, crate::slice::Slice>, input: &str, vkey: &str, cells: &[Coord]) {
        let mut st = self.state.borrow_mut();
        let done: Vec<(String, String)> = st.done.iter().filter(|(n, _)| slices.contains_key(n)).cloned().collect();
        for k in done {
            let s = &slices[&k.0];
            if s.is_whole() {
                st.done.remove(&k);
                st.pending.remove(&k);
            } else {
                let merged = match st.pending.remove(&k) {
                    Some(old) => old.union(s),
                    None => s.clone(),
                };
                st.pending.insert(k.clone(), merged);
            }
        }
        let mats: Vec<(String, String)> = st.mats.iter().filter(|(n, _)| slices.contains_key(n)).cloned().collect();
        for k in mats {
            let s = &slices[&k.0];
            if s.is_whole() {
                st.mats.remove(&k);
                st.mat_pending.remove(&k);
            } else {
                let merged = match st.mat_pending.remove(&k) {
                    Some(old) => old.union(s),
                    None => s.clone(),
                };
                st.mat_pending.insert(k, merged);
            }
        }
        let loaded: Vec<(String, String)> = st.loaded.iter().filter(|(n, _)| slices.contains_key(n)).cloned().collect();
        if !loaded.is_empty() {
            let mut cache = e.cache.borrow_mut();
            for k in loaded {
                cache.remove(&k);
                st.loaded.remove(&k);
            }
        }
        st.errs.retain(|(n, _), _| !slices.contains_key(n));
        st.shadow.retain(|(n, _), m| match slices.get(n) {
            None => true,
            Some(s) if s.is_whole() => false,
            Some(s) => {
                m.retain(|c, _| !s.contains(c));
                true
            }
        });
        if st.mirrors.contains(input) {
            st.mirror_delta
                .entry((input.to_string(), vkey.to_string()))
                .or_default()
                .extend(cells.iter().cloned());
        }
    }

    /// Forget what depends on the given nodes (an input write, spec 06 §6).
    pub fn drop_nodes(&self, dirty: &BTreeSet<String>, input: Option<&str>) {
        let mut st = self.state.borrow_mut();
        st.done.retain(|(n, _)| !dirty.contains(n));
        st.loaded.retain(|(n, _)| !dirty.contains(n));
        st.errs.retain(|(n, _), _| !dirty.contains(n));
        st.mats.retain(|(n, _)| !dirty.contains(n));
        st.pending.retain(|(n, _), _| !dirty.contains(n));
        st.first_err.retain(|(n, _), _| !dirty.contains(n));
        st.mat_pending.retain(|(n, _), _| !dirty.contains(n));
        st.shadow.retain(|(n, _), _| !dirty.contains(n));
        if let Some(i) = input {
            st.mirrors.remove(i);
            st.mirror_delta.retain(|(x, _), _| x != i);
        }
    }
}

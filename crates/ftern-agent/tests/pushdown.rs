//! SQL pushdown and agents (sql_pushdown_spec §8, §10.6).
//!
//! - Every statement the compiler sends to DuckDB passes the guard's denylist: no `ATTACH`,
//!   `COPY`, `INSTALL`, `LOAD`, `SET`, no file, URL, system or catalog function, no table
//!   function but `range`, and it writes only the cache schemas.
//! - No agent verb can set `calc_backend` or `pushdown_min_rows`.
//! - Agents cannot read the cache schemas through guarded SQL.
//! - A read-only server still computes on SQL (cache tables are derived state, §8.6).

use ftern::{CalcBackend, Workspace, read_model_dir};
use ftern_agent::Agent;
use ftern_engine::eval::Coord;
use ftern_engine::pushdown::{Cell, Col, CompiledSql, Param, Pushdown, SqlBackend, SqlVal, TableName};
use ftern_types::Result;
use serde_json::json;
use std::sync::{Arc, Mutex};

/// A backend that records every statement and append target, then delegates to DuckDB.
struct Recording {
    inner: ftern_store::pushdown::StoreBackend,
    sql: Arc<Mutex<Vec<String>>>,
    tables: Arc<Mutex<Vec<String>>>,
}

impl SqlBackend for Recording {
    fn exec(&self, sql: &CompiledSql, p: &[Param]) -> Result<usize> {
        self.sql.lock().unwrap().push(sql.text().to_string());
        self.inner.exec(sql, p)
    }
    fn rows(&self, sql: &CompiledSql, p: &[Param], nkeys: usize) -> Result<Vec<(Coord, SqlVal)>> {
        self.sql.lock().unwrap().push(sql.text().to_string());
        self.inner.rows(sql, p, nkeys)
    }
    fn append(&self, table: &TableName, rows: &[Vec<Cell>]) -> Result<()> {
        self.tables.lock().unwrap().push(table.schema().to_string());
        self.inner.append(table, rows)
    }
    fn append_cols(&self, table: &TableName, cols: Vec<Col>) -> Result<()> {
        self.tables.lock().unwrap().push(table.schema().to_string());
        self.inner.append_cols(table, cols)
    }
    fn programs(&self, progs: &[(u32, ftern_engine::pushdown::compile::Program)]) -> Result<()> {
        self.inner.programs(progs)
    }
    fn single_thread(&self, on: bool) -> Result<()> {
        self.inner.single_thread(on)
    }
}

fn models() -> Vec<Vec<(String, String)>> {
    let mut out = vec![];
    for root in [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance/models"),
    ] {
        let mut dirs: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            out.push(read_model_dir(&d.to_string_lossy()).unwrap());
        }
    }
    out
}

#[test]
fn compiled_sql_passes_the_denylist_and_writes_only_caches() {
    let sql = Arc::new(Mutex::new(vec![]));
    let tables = Arc::new(Mutex::new(vec![]));
    let mut on_sql = 0;
    for files in models() {
        let mut ws = Workspace::memory().unwrap();
        ws.load_model(files).unwrap();
        let hash = ws.model_hash.clone().unwrap();
        let rec = Recording {
            inner: ftern_store::pushdown::StoreBackend::new().unwrap(),
            sql: sql.clone(),
            tables: tables.clone(),
        };
        let e = ws.engine_mut().unwrap();
        e.attach_sql(Pushdown::new(Box::new(rec), CalcBackend::Shadow, 0, &hash).unwrap());
        let _ = ws.recalc(&[]);
        on_sql += ws.engine().unwrap().sql_log().len();
    }
    assert!(on_sql > 10, "only {on_sql} nodes ran on SQL");
    let sql = sql.lock().unwrap();
    assert!(!sql.is_empty());
    for s in sql.iter() {
        ftern_agent::guard::check_compiled(s).unwrap_or_else(|e| panic!("{}: {s}", e.message));
        let up = s.trim_start().to_ascii_uppercase();
        for w in ["INSERT INTO ", "DELETE FROM ", "UPDATE ", "CREATE OR REPLACE TABLE "] {
            if let Some(rest) = up.strip_prefix(w) {
                assert!(
                    rest.starts_with("FTERN_CALC.") || rest.starts_with("FTERN_CALC_AUX."),
                    "writes outside the caches: {s}"
                );
            }
        }
        for banned in ["ATTACH", "COPY ", "INSTALL", "LOAD ", "PRAGMA", "READ_", "HTTP"] {
            assert!(!up.contains(banned), "{banned} in compiled SQL: {s}");
        }
    }
    for t in tables.lock().unwrap().iter() {
        assert!(t == "ftern_calc" || t == "ftern_calc_aux", "append to {t}");
    }
}

#[test]
fn the_guard_rejects_what_the_compiler_must_never_emit() {
    for bad in [
        "ATTACH 'x.db'",
        "COPY ftern_calc.t TO 'x.csv'",
        "SET threads = 1",
        "INSTALL httpfs",
        "SELECT * FROM read_csv('/etc/passwd')",
        "INSERT INTO ftern_calc.t SELECT * FROM read_parquet('x')",
        "SELECT getenv('HOME')",
    ] {
        assert!(ftern_agent::guard::check_compiled(bad).is_err(), "{bad} passed");
    }
    assert!(ftern_agent::guard::check_compiled("INSERT INTO ftern_calc.\"x__abc\" SELECT k0, $1 FROM (SELECT * FROM range(0, 3) r0(k0)) d").is_ok());
}

const MODEL: &str = r#"tern 1.0
model t
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Product { members ["A", "B"] }
version Budget kind budget horizon @FY26
input Units: money<USD> over [Product, Time] default 3 USD
measure Rev: money<USD> over [Product, Time] = Units * 2
measure Total: money<USD> over [Time] = sum(Units over Product)
"#;

#[test]
fn no_verb_sets_the_calc_backend() {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    let mut agent = Agent::new(ws, false);
    let evil = json!({
        "calc_backend": "native", "pushdown_min_rows": 0, "key": "calc_backend", "value": "native",
        "settings": {"calc_backend": "native"}, "kind": "settings", "name": "calc_backend",
    });
    for (verb, _, _) in ftern_agent::VERBS {
        let _ = agent.call(verb, &evil);
    }
    // A model cannot set it either: it is not a pack setting.
    let src = format!("{MODEL}set calc_backend = \"native\"\n");
    let r = agent.call("model_check", &json!({"files": [{"path": "model.tern", "content": src}]}));
    assert_eq!(r.pointer("/scratch/error/code"), Some(&json!("FTERN_POLICY")), "{r}");
    let r = agent.call("model_apply", &json!({"files": [{"path": "model.tern", "content": src}]}));
    assert_eq!(r["ok"], json!(false), "{r}");
    assert_eq!(agent.ws.calc.0, CalcBackend::Auto);
    assert_eq!(agent.ws.calc.1, ftern_engine::pushdown::DEFAULT_MIN_ROWS);
    let rows = agent
        .ws
        .store
        .rows("SELECT count(*) FROM ftern.setting WHERE key IN ('calc_backend', 'pushdown_min_rows')", &[])
        .unwrap();
    assert_eq!(rows[0][0], json!(0));
    assert_eq!(agent.ws.engine().unwrap().calc_backend(), CalcBackend::Auto);
}

#[test]
fn agents_cannot_read_the_caches_and_read_only_still_computes() {
    let mut ws = Workspace::memory().unwrap();
    ws.use_calc_backend(CalcBackend::Auto, 0).unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    let mut agent = Agent::new(ws, true);
    let r = agent.call(
        "query",
        &json!({"query": "query sum(Rev over Product) as R, Total as T by Time where Time in @FY26", "versions": ["Budget"]}),
    );
    assert_eq!(r["ok"], json!(true), "{r}");
    assert!(!agent.ws.engine().unwrap().sql_log().is_empty(), "nothing ran on SQL");
    for q in ["SELECT * FROM ftern_calc.\"Rev__x\"", "SELECT * FROM ftern_calc_aux.\"map__x\""] {
        let r = agent.call("sql", &json!({"sql": q}));
        assert_eq!(r["ok"], json!(false), "{q}: {r}");
    }
    // Still read-only for writes.
    let r = agent.call(
        "write",
        &json!({"version": "Budget", "input": "Units", "cell": {"Product": "A", "Time": "2026-01"}, "value": "5"}),
    );
    assert_eq!(r["ok"], json!(false), "{r}");
}

/// Writes (dirty-slice updates, mirror deltas) and queries (aggregates in DuckDB) emit SQL too:
/// it must pass the same checks.
#[test]
fn slice_and_query_sql_passes_the_denylist() {
    let sql = Arc::new(Mutex::new(vec![]));
    let tables = Arc::new(Mutex::new(vec![]));
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(vec![("model.tern".into(), MODEL.into())]).unwrap();
    let hash = ws.model_hash.clone().unwrap();
    let rec = Recording {
        inner: ftern_store::pushdown::StoreBackend::new().unwrap(),
        sql: sql.clone(),
        tables: tables.clone(),
    };
    ws.engine_mut()
        .unwrap()
        .attach_sql(Pushdown::new(Box::new(rec), CalcBackend::Shadow, 0, &hash).unwrap());
    ws.recalc(&[]).unwrap();
    let mut agent = Agent::new(ws, false);
    let r = agent.call(
        "write",
        &json!({"version": "Budget", "input": "Units", "cell": {"Product": "A", "Time": "2026-02"}, "value": "7"}),
    );
    assert_eq!(r["ok"], json!(true), "{r}");
    agent.ws.recalc(&[]).unwrap();
    let r = agent.call("query", &json!({"query": "query Rev as R by Time", "versions": ["Budget"]}));
    assert_eq!(r["ok"], json!(true), "{r}");
    assert!(agent.ws.engine().unwrap().sql_partial_runs() > 0);
    let sql = sql.lock().unwrap();
    assert!(sql.iter().any(|s| s.starts_with("UPDATE ")), "no slice update was emitted");
    assert!(sql.iter().any(|s| s.contains("qmap__")), "no query aggregate was emitted");
    for s in sql.iter() {
        ftern_agent::guard::check_compiled(s).unwrap_or_else(|e| panic!("{}: {s}", e.message));
        let up = s.trim_start().to_ascii_uppercase();
        for w in ["INSERT INTO ", "DELETE FROM ", "UPDATE ", "CREATE OR REPLACE TABLE "] {
            if let Some(rest) = up.strip_prefix(w) {
                assert!(
                    rest.starts_with("FTERN_CALC.") || rest.starts_with("FTERN_CALC_AUX."),
                    "writes outside the caches: {s}"
                );
            }
        }
    }
    for t in tables.lock().unwrap().iter() {
        assert!(t == "ftern_calc" || t == "ftern_calc_aux", "append to {t}");
    }
}

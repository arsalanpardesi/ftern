//! The DuckDB side of SQL pushdown (sql_pushdown_spec §4, §8): a private in-memory database
//! with ftern's scalar functions registered, running only [`CompiledSql`] from the engine's
//! compiler.
//!
//! Security (§8.4): this is the one door for compiled SQL. It accepts a `CompiledSql`, which
//! only the pushdown compiler can construct; values arrive as bound parameters; appends go
//! to a `TableName` the compiler checked. Cache tables are derived state (§3.7): nothing here
//! writes canonical or append-only tables.

use crate::ftfn;
use duckdb::Connection;
use duckdb::arrow::array::{ArrayRef, BooleanArray, Int64Array, RecordBatch, StringArray, UInt8Array, UInt64Array};
use duckdb::types::Value as DV;
use ftern_engine::eval::Coord;
use ftern_engine::pushdown::{Cell, Col, CompiledSql, Param, SqlBackend, SqlVal, TableName};
use ftern_types::{Code, Dec, Error, Result};
use std::sync::Arc;

fn db(e: duckdb::Error) -> Error {
    Error::new(Code::Io, e.to_string())
}

/// A pushdown connection to a private in-memory DuckDB, one per engine. Pushdown reads only
/// what the engine hands it (input mirrors, materialized nodes), so it needs nothing from
/// the workspace file. A private database keeps engines apart (an `as_recorded` view never
/// writes the live engine's cache tables) and never writes the workspace file, so a
/// read-only workspace stays untouched.
///
/// The DuckDB connection is opened lazily on first SQL execution, so small models that keep
/// every node native under `calc_backend = auto` pay no startup or memory cost.
pub struct StoreBackend {
    cfg: DbConfig,
    live: std::cell::OnceCell<LiveConn>,
    programs: ftfn::Programs,
}

struct LiveConn {
    conn: Connection,
    /// The spill directory this backend created, removed when it is dropped.
    own_temp: Option<std::path::PathBuf>,
    /// The database file under a memory limit, removed when the backend is dropped.
    own_file: Option<std::path::PathBuf>,
}

/// Memory settings of the pushdown database (sql_pushdown_spec §6.1, Q4). Set by the host
/// only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DbConfig {
    /// DuckDB's `memory_limit` in bytes; `None` keeps DuckDB's default (80 % of RAM).
    pub memory_limit: Option<u64>,
    /// Where DuckDB spills when a query outgrows the limit. `None`: a fresh directory
    /// under the system temporary directory, removed when the engine is dropped.
    pub temp_dir: Option<std::path::PathBuf>,
}

impl StoreBackend {
    pub fn new() -> Result<StoreBackend> {
        StoreBackend::with_config(&DbConfig::default())
    }

    pub fn with_config(cfg: &DbConfig) -> Result<StoreBackend> {
        if let Some(t) = &cfg.temp_dir
            && t.to_str().is_none()
        {
            return Err(Error::new(Code::Io, "the pushdown spill directory is not valid UTF-8"));
        }
        Ok(StoreBackend {
            cfg: cfg.clone(),
            live: std::cell::OnceCell::new(),
            programs: ftfn::Programs::default(),
        })
    }

    fn conn(&self) -> Result<&Connection> {
        if let Some(live) = self.live.get() {
            return Ok(&live.conn);
        }
        let live = self.open()?;
        let _ = self.live.set(live);
        Ok(&self.live.get().expect("initialized").conn)
    }

    fn open(&self) -> Result<LiveConn> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let (temp, own_temp) = match &self.cfg.temp_dir {
            Some(t) => (t.clone(), None),
            None => {
                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let t = std::env::temp_dir().join(format!("ftern-pushdown-{}-{n}", std::process::id()));
                (t.clone(), Some(t))
            }
        };
        let temp_s = temp
            .to_str()
            .ok_or_else(|| Error::new(Code::Io, "the pushdown spill directory is not valid UTF-8"))?
            .to_string();
        // No file, URL or extension access from SQL at all: pushdown needs none (§8.5).
        // The spill directory and limit are set first: with external access off, DuckDB
        // refuses to change them.
        // Results never depend on row order (every fold has its ORDER BY), so DuckDB may drop
        // insertion order, which it recommends for memory-bound work.
        let mut config = duckdb::Config::default()
            .with("temp_directory", &temp_s)
            .and_then(|c| c.with("preserve_insertion_order", "false"))
            .map_err(db)?;
        if let Some(m) = self.cfg.memory_limit {
            // Heuristic (Q4, measured with tests/pushdown_memory.rs): each DuckDB thread needs
            // working memory that does not spill, so allow one thread per 64 MiB of limit.
            let cores = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1);
            let threads = (m >> 26).clamp(1, cores);
            config = config.max_memory(&format!("{m}B")).and_then(|c| c.threads(threads as i64)).map_err(db)?;
        }
        let config = config
            .enable_autoload_extension(false)
            .and_then(|c| c.enable_external_access(false))
            .map_err(db)?;
        // Under a memory limit the database is a file in the spill directory: DuckDB can evict
        // a file database's table blocks, while an in-memory database's tables must fit (Q4).
        // It is never the workspace file, and it is deleted with the directory.
        let conn = if self.cfg.memory_limit.is_some() {
            std::fs::create_dir_all(&temp).map_err(|e| Error::new(Code::Io, format!("pushdown spill directory: {e}")))?;
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let file = temp.join(format!("pushdown-{}-{n}.duckdb", std::process::id()));
            let _ = std::fs::remove_file(&file);
            Connection::open_with_flags(&file, config).map_err(db)?
        } else {
            Connection::open_in_memory_with_flags(config).map_err(db)?
        };
        ftfn::register_with(&conn, &self.programs)?;
        conn.execute_batch("CREATE SCHEMA IF NOT EXISTS ftern_calc; CREATE SCHEMA IF NOT EXISTS ftern_calc_aux;")
            .map_err(db)?;
        let own_file = conn.path().map(|p| p.to_path_buf()).filter(|p| p.starts_with(&temp));
        // Plans are reused across edits: a node's statements are the same text each time.
        conn.set_prepared_statement_cache_capacity(4096);
        Ok(LiveConn { conn, own_temp, own_file })
    }

    /// Bytes DuckDB has spilled to the temporary directory right now (Q4 tests).
    pub fn spilled_bytes(&self) -> Result<i64> {
        let Some(live) = self.live.get() else {
            return Ok(0);
        };
        live.conn
            .query_row("SELECT coalesce(sum(size), 0)::BIGINT FROM duckdb_temporary_files()", [], |r| r.get(0))
            .map_err(db)
    }
}

impl Drop for LiveConn {
    fn drop(&mut self) {
        if let Some(f) = &self.own_file {
            let _ = std::fs::remove_file(f);
            let _ = std::fs::remove_file(f.with_extension("duckdb.wal"));
        }
        if let Some(t) = &self.own_temp {
            let _ = std::fs::remove_dir_all(t);
        }
    }
}

fn params(ps: &[Param]) -> Vec<DV> {
    ps.iter()
        .map(|p| match p {
            Param::Text(s) => DV::Text(s.clone()),
        })
        .collect()
}

fn sql_val(c: Option<i128>, s: Option<u8>) -> Result<SqlVal> {
    Ok(match (c, s) {
        (_, Some(ftfn::ERR_SCALE)) => SqlVal::Err,
        (Some(c), Some(s)) => SqlVal::Num(Dec::new(c, s)?),
        _ => SqlVal::Blank,
    })
}

impl SqlBackend for StoreBackend {
    fn exec(&self, sql: &CompiledSql, ps: &[Param]) -> Result<usize> {
        let conn = self.conn()?;
        if ps.is_empty() {
            // Compiled DDL may be several statements; it never carries a parameter.
            conn.execute_batch(sql.text()).map_err(db)?;
            return Ok(0);
        }
        let mut st = conn.prepare_cached(sql.text()).map_err(db)?;
        st.execute(duckdb::params_from_iter(params(ps).iter())).map_err(db)
    }

    fn rows(&self, sql: &CompiledSql, ps: &[Param], nkeys: usize) -> Result<Vec<(Coord, SqlVal)>> {
        let conn = self.conn()?;
        let mut st = conn.prepare_cached(sql.text()).map_err(db)?;
        let mut rs = st.query(duckdb::params_from_iter(params(ps).iter())).map_err(db)?;
        let mut out = vec![];
        while let Some(r) = rs.next().map_err(db)? {
            let mut coord = Vec::with_capacity(nkeys);
            for j in 0..nkeys {
                let k: i64 = r.get(j).map_err(db)?;
                coord.push(u32::try_from(k).map_err(|_| Error::new(Code::Internal, "a cache key is out of range"))?);
            }
            let c: Option<i128> = r.get(nkeys).map_err(db)?;
            let s: Option<u8> = r.get(nkeys + 1).map_err(db)?;
            out.push((coord, sql_val(c, s)?));
        }
        Ok(out)
    }

    fn append(&self, table: &TableName, rows: &[Vec<Cell>]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let conn = self.conn()?;
        let mut app = conn.appender_to_db(table.name(), table.schema()).map_err(db)?;
        let mut vals: Vec<DV> = vec![];
        for r in rows {
            vals.clear();
            for c in r {
                match c {
                    Cell::Int(i) => vals.push(DV::BigInt(*i)),
                    Cell::Text(s) => vals.push(DV::Text(s.clone())),
                    Cell::Bool(b) => vals.push(DV::Boolean(*b)),
                    Cell::Val(c, s) => {
                        vals.push(c.map(DV::HugeInt).unwrap_or(DV::Null));
                        vals.push(s.map(DV::UTinyInt).unwrap_or(DV::Null));
                    }
                    Cell::U64(x) => vals.push(x.map(DV::UBigInt).unwrap_or(DV::Null)),
                    Cell::U8(x) => vals.push(x.map(DV::UTinyInt).unwrap_or(DV::Null)),
                    Cell::Null => vals.push(DV::Null),
                }
            }
            app.append_row(duckdb::appender_params_from_iter(vals.iter())).map_err(db)?;
        }
        app.flush().map_err(db)
    }

    fn append_cols(&self, table: &TableName, cols: Vec<Col>) -> Result<()> {
        let arrays: Vec<(String, ArrayRef)> = cols
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let a: ArrayRef = match c {
                    Col::I64(v) => Arc::new(Int64Array::from(v)),
                    Col::Text(v) => Arc::new(StringArray::from(v)),
                    Col::Bool(v) => Arc::new(BooleanArray::from(v)),
                    Col::OptI64(v) => Arc::new(Int64Array::from(v)),
                    Col::OptU64(v) => Arc::new(UInt64Array::from(v)),
                    Col::OptU8(v) => Arc::new(UInt8Array::from(v)),
                };
                (format!("c{i}"), a)
            })
            .collect();
        let batch = RecordBatch::try_from_iter(arrays).map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let conn = self.conn()?;
        let mut app = conn.appender_to_db(table.name(), table.schema()).map_err(db)?;
        app.append_record_batch(batch).map_err(db)?;
        app.flush().map_err(db)
    }

    fn programs(&self, progs: &[(u32, ftern_engine::pushdown::compile::Program)]) -> Result<()> {
        let mut reg = self.programs.write().map_err(|_| Error::new(Code::Internal, "kernel registry poisoned"))?;
        // Ids restart when the engine's caches are reset, so a newer program replaces an
        // older one with the same id.
        for (id, p) in progs {
            if reg.get(id).is_none_or(|q| **q != *p) {
                reg.insert(*id, Arc::new(p.clone()));
            }
        }
        Ok(())
    }

    fn single_thread(&self, on: bool) -> Result<()> {
        self.conn()?.execute_batch(if on { "SET threads = 1" } else { "RESET threads" }).map_err(db)
    }
}

//! The ftern workspace store (spec 07): one DuckDB file with the canonical schema, append-only
//! writers and a hash-chained audit log (spec 13 §6). Only this crate talks to DuckDB.
//!
//! Security rules (CLAUDE.md): every value is a bound parameter; identifiers that are
//! interpolated come from constants in this file.

use duckdb::types::Value as DV;
use duckdb::{Connection, params};
use ftern_types::{Code, Error, Result};
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub use duckdb::arrow;
pub use duckdb::types::Value as DuckValue;
pub mod ftfn;
pub mod pushdown;

pub const STORAGE_SCHEMA_VERSION: i64 = 1;

fn db(e: duckdb::Error) -> Error {
    Error::new(Code::Io, format!("workspace database: {e}"))
}

pub fn now_us() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Canonical JSON text: object keys sorted (serde_json keeps insertion order with
/// `preserve_order`, so callers build objects with sorted keys via `canon`).
pub fn canon(v: &J) -> String {
    fn sort(v: &J) -> J {
        match v {
            J::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                let mut out = serde_json::Map::new();
                for k in keys {
                    out.insert(k.clone(), sort(&m[k]));
                }
                J::Object(out)
            }
            J::Array(a) => J::Array(a.iter().map(sort).collect()),
            o => o.clone(),
        }
    }
    sort(v).to_string()
}

const DDL: &str = r#"
CREATE SCHEMA IF NOT EXISTS ftern;
CREATE SCHEMA IF NOT EXISTS ftern_model;
CREATE SCHEMA IF NOT EXISTS ftern_run;
CREATE SCHEMA IF NOT EXISTS ftern_audit;
CREATE SCHEMA IF NOT EXISTS ref;
CREATE SCHEMA IF NOT EXISTS staging;

CREATE TABLE IF NOT EXISTS ftern.meta (key VARCHAR PRIMARY KEY, value VARCHAR);
CREATE SEQUENCE IF NOT EXISTS ftern.seq START 1;

CREATE TABLE IF NOT EXISTS ftern_model.model (
  model_hash VARCHAR, tern_version VARCHAR, loaded_at TIMESTAMP, loaded_by VARCHAR, active BOOLEAN, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern_model.source_file (
  model_hash VARCHAR, path VARCHAR, content VARCHAR, sha256 VARCHAR);
CREATE TABLE IF NOT EXISTS ftern_model.function_def (
  name VARCHAR, action VARCHAR, source VARCHAR, description VARCHAR, sha256 VARCHAR,
  recorded_by VARCHAR, recorded_at TIMESTAMP, seq BIGINT);

CREATE TABLE IF NOT EXISTS ftern.member (
  dim VARCHAR, key VARCHAR, name VARCHAR, attrs JSON, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.hierarchy_edge (
  dim VARCHAR, hierarchy VARCHAR, parent VARCHAR, child VARCHAR, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.relation_row (
  relation VARCHAR, row_id BIGINT, fields JSON, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.entity (
  entity VARCHAR, name VARCHAR, functional_ccy VARCHAR, counterparty_code VARCHAR, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.book (
  book VARCHAR, entity VARCHAR, basis VARCHAR, role VARCHAR, currency VARCHAR, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.account (
  book VARCHAR, account VARCHAR, name VARCHAR, type VARCHAR, monetary BOOLEAN, cf_class VARCHAR, cf_code VARCHAR,
  required_dims JSON, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.account_tag (
  book VARCHAR, account VARCHAR, tag VARCHAR, pack VARCHAR, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.account_map (
  book VARCHAR, source VARCHAR, account VARCHAR, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.period_status (
  book VARCHAR, period_key VARCHAR, status VARCHAR, "by" VARCHAR, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.fx_rate (
  rate_id VARCHAR, base VARCHAR, quote VARCHAR, rate_type VARCHAR, valid_from DATE, valid_to DATE,
  price_coef HUGEINT, price_scale UTINYINT, source VARCHAR, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.ownership_edge (
  edge_id VARCHAR, parent VARCHAR, child VARCHAR, economic_coef HUGEINT, economic_scale UTINYINT,
  voting_coef HUGEINT, voting_scale UTINYINT, control BOOLEAN, method_override VARCHAR,
  valid_from DATE, valid_to DATE, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.source_document (
  document_id VARCHAR, uri VARCHAR, title VARCHAR, content_hash VARCHAR, recorded_at TIMESTAMP, seq BIGINT);

CREATE TABLE IF NOT EXISTS ftern.journal_entry (
  entry_id VARCHAR, book VARCHAR, entity VARCHAR, period_key VARCHAR, entry_type VARCHAR, entry_date DATE,
  posted_at TIMESTAMP, posted_by VARCHAR, posted_seq BIGINT, reverses_entry_id VARCHAR, description VARCHAR,
  txn_ccy VARCHAR, late BOOLEAN, version VARCHAR, source_document_id VARCHAR,
  confidence_coef HUGEINT, confidence_scale UTINYINT, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.journal_line (
  entry_id VARCHAR, line_no INTEGER, account VARCHAR,
  debit_coef HUGEINT, debit_scale UTINYINT, debit_ccy VARCHAR,
  credit_coef HUGEINT, credit_scale UTINYINT, credit_ccy VARCHAR,
  fdebit_coef HUGEINT, fdebit_scale UTINYINT, fcredit_coef HUGEINT, fcredit_scale UTINYINT,
  rate_id VARCHAR, counterparty_entity VARCHAR, memo VARCHAR);
CREATE TABLE IF NOT EXISTS ftern.journal_line_dim (
  entry_id VARCHAR, line_no INTEGER, dim VARCHAR, member VARCHAR);

CREATE TABLE IF NOT EXISTS ftern.version (
  version VARCHAR, kind VARCHAR, parent VARCHAR, horizon_from INTEGER, horizon_to INTEGER,
  actuals_through INTEGER, locked BOOLEAN, locked_at TIMESTAMP, locked_by VARCHAR, model_hash VARCHAR,
  recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.input_cell (
  seq BIGINT, input VARCHAR, version VARCHAR, coords JSON, coords_hash VARCHAR,
  value_coef HUGEINT, value_scale UTINYINT, value_text VARCHAR, blank BOOLEAN,
  batch_id VARCHAR, mode VARCHAR, written_by VARCHAR, written_at TIMESTAMP, reason VARCHAR, source_document_id VARCHAR);
CREATE TABLE IF NOT EXISTS ftern.hold (
  version VARCHAR, input VARCHAR, coords JSON, held BOOLEAN, recorded_at TIMESTAMP, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern.setting (key VARCHAR, value VARCHAR, recorded_at TIMESTAMP, seq BIGINT);

CREATE TABLE IF NOT EXISTS ftern_run.run (
  run_id VARCHAR, rule_id VARCHAR, rule_version VARCHAR, pack VARCHAR, model_hash VARCHAR, args JSON,
  started_at TIMESTAMP, ok BOOLEAN, error_code VARCHAR, seq BIGINT);
CREATE TABLE IF NOT EXISTS ftern_run.summary (
  run_id VARCHAR, identity_ok BOOLEAN, status VARCHAR, rows BIGINT, detail JSON);
CREATE TABLE IF NOT EXISTS ftern_run.detail (
  run_id VARCHAR, row_no BIGINT, row JSON);
CREATE TABLE IF NOT EXISTS ftern_run.lineage (
  run_id VARCHAR, output_key VARCHAR, source_kind VARCHAR, source_key VARCHAR,
  contribution_coef HUGEINT, contribution_scale UTINYINT, contribution_ccy VARCHAR, role VARCHAR, note VARCHAR);

CREATE TABLE IF NOT EXISTS ftern_audit.event (
  seq BIGINT, "at" TIMESTAMP, actor VARCHAR, action VARCHAR, target VARCHAR, rows_hash VARCHAR,
  prev_hash VARCHAR, this_hash VARCHAR);

CREATE OR REPLACE VIEW ftern.v_input_current AS
  SELECT * EXCLUDE (rn) FROM (
    SELECT *, row_number() OVER (PARTITION BY input, version, coords_hash ORDER BY seq DESC) AS rn
    FROM ftern.input_cell) WHERE rn = 1;
CREATE OR REPLACE VIEW ftern.v_journal_line AS
  SELECT l.*, e.book, e.entity, e.period_key, e.entry_type, e.version,
         CAST(l.debit_coef AS DOUBLE) / pow(10, l.debit_scale) AS debit_amount_approx,
         CAST(l.credit_coef AS DOUBLE) / pow(10, l.credit_scale) AS credit_amount_approx
  FROM ftern.journal_line l JOIN ftern.journal_entry e USING (entry_id);
"#;

pub struct Store {
    pub conn: Connection,
    pub path: Option<String>,
}

/// A table row as JSON values, for reading back.
pub type Row = Vec<J>;

fn dv_to_json(v: DV) -> J {
    match v {
        DV::Null => J::Null,
        DV::Boolean(b) => J::Bool(b),
        DV::TinyInt(i) => json!(i),
        DV::SmallInt(i) => json!(i),
        DV::Int(i) => json!(i),
        DV::BigInt(i) => json!(i),
        DV::HugeInt(i) => J::String(i.to_string()),
        DV::UTinyInt(i) => json!(i),
        DV::USmallInt(i) => json!(i),
        DV::UInt(i) => json!(i),
        DV::UBigInt(i) => json!(i),
        DV::Text(s) => J::String(s),
        DV::Date32(d) => J::String(ftern_types::Date(d).to_string()),
        DV::Decimal(d) => J::String(d.to_string()),
        other => J::String(format!("{other:?}")),
    }
}

impl Store {
    pub fn open(path: &str) -> Result<Store> {
        let conn = Connection::open(Path::new(path)).map_err(db)?;
        let s = Store {
            conn,
            path: Some(path.to_string()),
        };
        s.bootstrap()?;
        Ok(s)
    }

    pub fn memory() -> Result<Store> {
        let conn = Connection::open_in_memory().map_err(db)?;
        let s = Store { conn, path: None };
        s.bootstrap()?;
        Ok(s)
    }

    fn bootstrap(&self) -> Result<()> {
        self.conn.execute_batch(DDL).map_err(db)?;
        let existing: Option<String> = self
            .conn
            .query_row("SELECT value FROM ftern.meta WHERE key = 'spec_version'", [], |r| r.get(0))
            .ok();
        match existing {
            None => {
                let mut st = self.conn.prepare("INSERT INTO ftern.meta VALUES (?, ?)").map_err(db)?;
                for (k, v) in [
                    ("spec_version", ftern_types::SPEC_VERSION.to_string()),
                    ("storage_schema", STORAGE_SCHEMA_VERSION.to_string()),
                    ("impl_version", env!("CARGO_PKG_VERSION").to_string()),
                    ("duckdb_crate", "1.20000.1".to_string()),
                ] {
                    st.execute(params![k, v]).map_err(db)?;
                }
            }
            Some(v) => {
                let major = |s: &str| s.split('.').next().unwrap_or("0").to_string();
                if major(&v) != major(ftern_types::SPEC_VERSION) && major(&v) > major(ftern_types::SPEC_VERSION) {
                    return Err(Error::new(
                        Code::Schema,
                        format!("workspace spec version {v} is newer than this runtime ({})", ftern_types::SPEC_VERSION),
                    ));
                }
            }
        }
        Ok(())
    }

    /// A second connection to the same database (used for `as_recorded` views).
    pub fn try_clone(&self) -> Result<Store> {
        Ok(Store {
            conn: self.conn.try_clone().map_err(db)?,
            path: self.path.clone(),
        })
    }

    pub fn next_seq(&self) -> Result<i64> {
        self.conn.query_row("SELECT nextval('ftern.seq')", [], |r| r.get(0)).map_err(db)
    }

    pub fn begin(&self) -> Result<()> {
        self.conn.execute_batch("BEGIN TRANSACTION").map_err(db)
    }
    pub fn commit(&self) -> Result<()> {
        self.conn.execute_batch("COMMIT").map_err(db)
    }
    pub fn rollback(&self) {
        let _ = self.conn.execute_batch("ROLLBACK");
    }

    /// Run `f` in one transaction; roll back on error.
    pub fn tx<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        self.begin()?;
        match f(self) {
            Ok(v) => {
                self.commit()?;
                Ok(v)
            }
            Err(e) => {
                self.rollback();
                Err(e)
            }
        }
    }

    /// Execute one statement with bound parameters (the SQL text is a constant at call sites).
    pub fn exec(&self, sql: &'static str, args: &[DV]) -> Result<usize> {
        let mut st = self.conn.prepare_cached(sql).map_err(db)?;
        st.execute(duckdb::params_from_iter(args.iter())).map_err(db)
    }

    /// Tables that accept bulk appends. Identifiers come from this list, never from a caller.
    pub const APPEND_TABLES: &'static [(&'static str, &'static str)] = &[
        ("ftern", "journal_line"),
        ("ftern", "journal_line_dim"),
        ("ftern", "input_cell"),
        ("ftern_run", "detail"),
        ("ftern_run", "lineage"),
    ];

    /// Append many rows to one canonical table through DuckDB's appender (one round trip per
    /// batch instead of per row). Runs inside the caller's transaction, so it commits or rolls
    /// back with it. `table` must be one of `APPEND_TABLES`.
    pub fn append(&self, schema: &'static str, table: &'static str, rows: &[Vec<DV>]) -> Result<()> {
        if !Self::APPEND_TABLES.contains(&(schema, table)) {
            return Err(Error::new(Code::Internal, format!("{schema}.{table} does not take bulk appends")));
        }
        if rows.is_empty() {
            return Ok(());
        }
        let mut app = self.conn.appender_to_db(table, schema).map_err(db)?;
        for r in rows {
            app.append_row(duckdb::appender_params_from_iter(r.iter())).map_err(db)?;
        }
        app.flush().map_err(db)
    }

    /// Read rows of a constant query with bound parameters.
    pub fn rows(&self, sql: &'static str, args: &[DV]) -> Result<Vec<Row>> {
        let mut st = self.conn.prepare_cached(sql).map_err(db)?;
        let mut rs = st.query(duckdb::params_from_iter(args.iter())).map_err(db)?;
        let mut out = vec![];
        while let Some(r) = rs.next().map_err(db)? {
            let n = r.as_ref().column_count();
            let mut row = Vec::with_capacity(n);
            for i in 0..n {
                row.push(dv_to_json(r.get::<_, DV>(i).map_err(db)?));
            }
            out.push(row);
        }
        Ok(out)
    }

    /// Read-only SQL already validated by the agent guard (spec 15 §6). Returns column names
    /// and rows, truncated at `limit` (the flag says whether more rows existed).
    ///
    /// Defence in depth behind the guard: the statement runs on its own connection, inside a
    /// `READ ONLY` transaction that is always rolled back, so anything that slipped past the
    /// guard cannot write. A watchdog interrupts it after `timeout`, which is `FTERN_GUARD`.
    pub fn select_guarded(&self, sql: &str, limit: usize, timeout: std::time::Duration) -> Result<(Vec<String>, Vec<Row>, bool)> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let guard_err = |e: duckdb::Error| Error::new(Code::Guard, format!("query failed: {e}"));
        let conn = self.conn.try_clone().map_err(db)?;
        conn.execute_batch("BEGIN TRANSACTION READ ONLY").map_err(db)?;
        let timed_out = std::sync::Arc::new(AtomicBool::new(false));
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let watchdog = {
            let handle = conn.interrupt_handle();
            let timed_out = timed_out.clone();
            std::thread::spawn(move || {
                if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = wait.recv_timeout(timeout) {
                    timed_out.store(true, Ordering::SeqCst);
                    handle.interrupt();
                }
            })
        };
        let res = (|| -> Result<(Vec<String>, Vec<Row>, bool)> {
            let mut st = conn.prepare(sql).map_err(guard_err)?;
            let mut rs = st.query([]).map_err(guard_err)?;
            let mut out = vec![];
            let mut more = false;
            let mut cols = vec![];
            while let Some(r) = rs.next().map_err(guard_err)? {
                if cols.is_empty() {
                    cols = r.as_ref().column_names();
                }
                if out.len() >= limit {
                    more = true;
                    break;
                }
                let n = r.as_ref().column_count();
                let mut row = Vec::with_capacity(n);
                for i in 0..n {
                    row.push(dv_to_json(r.get::<_, DV>(i).map_err(db)?));
                }
                out.push(row);
            }
            Ok((cols, out, more))
        })();
        drop(stop);
        let _ = watchdog.join();
        // Always roll back. A failed rollback (for example after an interrupt) is harmless:
        // dropping the connection ends the transaction too.
        let _ = conn.execute_batch("ROLLBACK");
        match res {
            Err(_) if timed_out.load(Ordering::SeqCst) => Err(Error::new(
                Code::Guard,
                format!("query exceeded the {} ms time limit and was stopped", timeout.as_millis()),
            )
            .fix("Narrow the query: filter, aggregate, or add LIMIT.")),
            other => other,
        }
    }

    // ---------- audit chain (spec 13 §6) ----------

    pub fn audit(&self, actor: &str, action: &str, target: &str, rows_hash: &str) -> Result<()> {
        let last = self.rows("SELECT seq, this_hash FROM ftern_audit.event ORDER BY seq DESC LIMIT 1", &[])?;
        let (seq, prev) = match last.first() {
            Some(r) => (r[0].as_i64().unwrap_or(0) + 1, r[1].as_str().unwrap_or("genesis").to_string()),
            None => (1, "genesis".to_string()),
        };
        let at = now_us();
        let event = canon(&json!({"seq": seq, "at": at, "actor": actor, "action": action, "target": target, "rows_hash": rows_hash}));
        let this = sha256_hex(&format!("{prev}{event}"));
        self.exec(
            "INSERT INTO ftern_audit.event VALUES (?, make_timestamp(?), ?, ?, ?, ?, ?, ?)",
            &[
                DV::BigInt(seq),
                DV::BigInt(at),
                DV::Text(actor.into()),
                DV::Text(action.into()),
                DV::Text(target.into()),
                DV::Text(rows_hash.into()),
                DV::Text(prev),
                DV::Text(this),
            ],
        )?;
        Ok(())
    }

    /// Current audit head: `(seq, timestamp_us)`. Returns `(0, None)` on an empty log.
    pub fn audit_head(&self) -> Result<(i64, Option<i64>)> {
        let rows = self.rows("SELECT seq, epoch_us(\"at\") FROM ftern_audit.event ORDER BY seq DESC LIMIT 1", &[])?;
        match rows.first() {
            Some(r) => Ok((r[0].as_i64().unwrap_or(0), r[1].as_i64())),
            None => Ok((0, None)),
        }
    }

    /// True if any `model_apply` or `write_input` event touching one of `(input, version)`
    /// has landed strictly after `if_seq` (optimistic concurrency, excel_addin_spec §4.2/§5).
    pub fn has_input_writes_since(&self, if_seq: i64, targets: &[(String, String)]) -> Result<bool> {
        let model_changed = self.rows(
            "SELECT 1 FROM ftern_audit.event WHERE action = 'model_apply' AND seq > ? LIMIT 1",
            &[DV::BigInt(if_seq)],
        )?;
        if !model_changed.is_empty() {
            return Ok(true);
        }
        for (input, version) in targets {
            let hit = self.rows(
                "SELECT 1 FROM ftern_audit.event e JOIN ftern.input_cell c ON c.batch_id = e.target \
                 WHERE e.action = 'write_input' AND e.seq > ? AND c.input = ? AND (c.version = ? OR c.version = '*') LIMIT 1",
                &[DV::BigInt(if_seq), DV::Text(input.clone()), DV::Text(version.clone())],
            )?;
            if !hit.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Walk the chain and recompute every hash. Row hashes for journal entries and input
    /// batches are recomputed from the tables.
    pub fn verify(&self) -> Result<usize> {
        let rows = self.rows(
            "SELECT seq, epoch_us(\"at\"), actor, action, target, rows_hash, prev_hash, this_hash FROM ftern_audit.event ORDER BY seq",
            &[],
        )?;
        let mut prev = "genesis".to_string();
        for r in &rows {
            let seq = r[0].as_i64().unwrap_or(0);
            let event = canon(&json!({"seq": seq, "at": r[1].as_i64().unwrap_or(0), "actor": r[2], "action": r[3], "target": r[4], "rows_hash": r[5]}));
            let this = sha256_hex(&format!("{prev}{event}"));
            if r[6].as_str() != Some(prev.as_str()) || r[7].as_str() != Some(this.as_str()) {
                return Err(Error::new(Code::Tamper, format!("audit chain broken at event {seq}")));
            }
            let action = r[3].as_str().unwrap_or("");
            let target = r[4].as_str().unwrap_or("");
            let expect = r[5].as_str().unwrap_or("");
            let actual = match action {
                "post_journal" => Some(self.entries_hash(target)?),
                "write_input" => Some(self.batch_hash(target)?),
                "define_function" | "remove_function" => Some(self.function_hash(target)?),
                _ => None,
            };
            if let Some(a) = actual
                && a != expect
            {
                return Err(Error::new(
                    Code::Tamper,
                    format!("rows for event {seq} ({action} {target}) changed after they were written"),
                ));
            }
            prev = r[7].as_str().unwrap_or("").to_string();
        }
        Ok(rows.len())
    }

    /// Hash of the stored rows of a set of entries (`target` = comma-separated ids). Two
    /// queries for the whole set (not two per entry), grouped here in `target` order; the
    /// hash is the same text as hashing entry by entry.
    pub fn entries_hash(&self, target: &str) -> Result<String> {
        let ids: Vec<&str> = target.split(',').filter(|s| !s.is_empty()).collect();
        let es = self.rows(
            "SELECT entry_id, book, entity, period_key, entry_type, txn_ccy, version FROM ftern.journal_entry WHERE entry_id IN (SELECT unnest(string_split(?, ',')))",
            &[DV::Text(target.into())],
        )?;
        let ls = self.rows(
            "SELECT entry_id, line_no, account, debit_coef, debit_scale, credit_coef, credit_scale, fdebit_coef, fdebit_scale, fcredit_coef, fcredit_scale, counterparty_entity FROM ftern.journal_line WHERE entry_id IN (SELECT unnest(string_split(?, ','))) ORDER BY entry_id, line_no",
            &[DV::Text(target.into())],
        )?;
        let mut by_e: std::collections::BTreeMap<String, Vec<Row>> = std::collections::BTreeMap::new();
        for r in es {
            by_e.entry(r[0].as_str().unwrap_or("").to_string()).or_default().push(r);
        }
        let mut by_l: std::collections::BTreeMap<String, Vec<Row>> = std::collections::BTreeMap::new();
        for mut r in ls {
            let id = r.remove(0);
            by_l.entry(id.as_str().unwrap_or("").to_string()).or_default().push(r);
        }
        let mut parts = Vec::with_capacity(ids.len());
        for id in ids {
            let e = by_e.get(id).cloned().unwrap_or_default();
            let l = by_l.get(id).cloned().unwrap_or_default();
            parts.push(canon(&json!({"entry": e, "lines": l})));
        }
        Ok(sha256_hex(&parts.join("\n")))
    }

    /// Hash of the stored function-library row with sequence number `target`.
    pub fn function_hash(&self, target: &str) -> Result<String> {
        let seq: i64 = target
            .parse()
            .map_err(|_| Error::new(Code::Tamper, format!("bad function event target {target}")))?;
        let r = self.rows(
            "SELECT name, action, source, description, sha256, recorded_by FROM ftern_model.function_def WHERE seq = ?",
            &[DV::BigInt(seq)],
        )?;
        Ok(sha256_hex(&canon(&J::Array(r.into_iter().map(J::Array).collect()))))
    }

    pub fn batch_hash(&self, batch: &str) -> Result<String> {
        let r = self.rows(
            "SELECT seq, input, version, coords_hash, value_coef, value_scale, value_text, blank FROM ftern.input_cell WHERE batch_id = ? ORDER BY seq",
            &[DV::Text(batch.into())],
        )?;
        Ok(sha256_hex(&canon(&J::Array(r.into_iter().map(J::Array).collect()))))
    }

    // ---------- export / import (spec 07 §7) ----------

    pub const EXPORT_TABLES: &'static [&'static str] = &[
        "ftern.meta",
        "ftern_model.model",
        "ftern_model.source_file",
        "ftern_model.function_def",
        "ftern.member",
        "ftern.hierarchy_edge",
        "ftern.relation_row",
        "ftern.entity",
        "ftern.book",
        "ftern.account",
        "ftern.account_tag",
        "ftern.account_map",
        "ftern.period_status",
        "ftern.fx_rate",
        "ftern.ownership_edge",
        "ftern.source_document",
        "ftern.journal_entry",
        "ftern.journal_line",
        "ftern.journal_line_dim",
        "ftern.version",
        "ftern.input_cell",
        "ftern.hold",
        "ftern.setting",
        "ftern_run.run",
        "ftern_run.summary",
        "ftern_run.detail",
        "ftern_run.lineage",
        "ftern_audit.event",
    ];

    /// Tables an older export may lack.
    pub const ADDED_LATER: &'static [&'static str] = &["ftern_model.function_def"];

    /// Export every canonical table as Parquet into `dir`.
    pub fn export(&self, dir: &str) -> Result<usize> {
        std::fs::create_dir_all(dir).map_err(|e| Error::new(Code::Io, format!("cannot create {dir}: {e}")))?;
        for t in Self::EXPORT_TABLES {
            let file = Path::new(dir).join(format!("{t}.parquet"));
            let f = file.to_string_lossy().replace('\'', "''");
            // `t` is a constant table name; the path is quoted as a string literal.
            let sql = format!("COPY {t} TO '{f}' (FORMAT PARQUET)");
            self.conn.execute_batch(&sql).map_err(db)?;
        }
        Ok(Self::EXPORT_TABLES.len())
    }

    /// Import an export directory into an empty workspace.
    pub fn import(&self, dir: &str) -> Result<usize> {
        let n: i64 = self.conn.query_row("SELECT count(*) FROM ftern_audit.event", [], |r| r.get(0)).map_err(db)?;
        if n > 0 {
            return Err(Error::new(Code::Schema, "import needs an empty workspace"));
        }
        self.conn.execute_batch("DELETE FROM ftern.meta").map_err(db)?;
        for t in Self::EXPORT_TABLES {
            let file = Path::new(dir).join(format!("{t}.parquet"));
            if !file.exists() {
                // Tables added after an export was written are simply empty in it.
                if Self::ADDED_LATER.contains(t) {
                    continue;
                }
                return Err(Error::new(Code::Io, format!("{} is missing from the export", file.display())));
            }
            let f = file.to_string_lossy().replace('\'', "''");
            let sql = format!("INSERT INTO {t} SELECT * FROM read_parquet('{f}')");
            self.conn.execute_batch(&sql).map_err(db)?;
        }
        let max: i64 = self.conn.query_row("SELECT coalesce(max(seq), 0) FROM (SELECT seq FROM ftern.input_cell UNION ALL SELECT seq FROM ftern.journal_entry UNION ALL SELECT seq FROM ftern_audit.event)", [], |r| r.get(0)).map_err(db)?;
        // Move the sequence past imported rows.
        for _ in 0..max {
            self.next_seq()?;
        }
        Ok(Self::EXPORT_TABLES.len())
    }

    /// Bulk-import Arrow record batches into a `staging.<table>` table (spec 14 §6, host only).
    /// Target name must be `staging.<ident>` or `<ident>` where `<ident>` matches
    /// `[A-Za-z_][A-Za-z0-9_]{0,63}`. Replaces the staging table and appends batches zero-copy
    /// through DuckDB's Arrow appender. Never writes canonical `ftern*` schemas.
    pub fn import_arrow_staging(
        &self,
        into: &str,
        schema: &arrow::datatypes::SchemaRef,
        batches: &[arrow::record_batch::RecordBatch],
    ) -> Result<(String, usize)> {
        let ident = into.strip_prefix("staging.").unwrap_or(into);
        if ident.is_empty()
            || ident.len() > 64
            || !ident.as_bytes()[0].is_ascii_alphabetic() && ident.as_bytes()[0] != b'_'
            || !ident.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Error::new(
                Code::Parse,
                format!("invalid staging table name {into:?}: use staging.<name> with ASCII letters, digits and underscores"),
            ));
        }
        if schema.fields().is_empty() {
            return Err(Error::new(Code::Schema, "cannot import an Arrow table with zero columns"));
        }
        let mut cols = Vec::with_capacity(schema.fields().len());
        for f in schema.fields() {
            let name = f.name();
            if name.is_empty() || name.chars().any(|c| c.is_control()) {
                return Err(Error::new(Code::Parse, format!("invalid column name {name:?}")));
            }
            let quoted = format!("\"{}\"", name.replace('"', "\"\""));
            let ty = arrow_type_to_duckdb(f.data_type())?;
            cols.push(format!("{quoted} {ty}"));
        }
        let ddl = format!(
            "CREATE SCHEMA IF NOT EXISTS staging; CREATE OR REPLACE TABLE staging.\"{ident}\" ({});",
            cols.join(", ")
        );
        self.conn.execute_batch(&ddl).map_err(db)?;
        let mut total = 0usize;
        if !batches.is_empty() {
            let mut app = self.conn.appender_to_db(ident, "staging").map_err(db)?;
            for b in batches {
                if b.num_rows() > 0 {
                    app.append_record_batch(b.clone()).map_err(db)?;
                    total += b.num_rows();
                }
            }
            app.flush().map_err(db)?;
        }
        Ok((format!("staging.{ident}"), total))
    }
}

fn arrow_type_to_duckdb(dt: &arrow::datatypes::DataType) -> Result<String> {
    use arrow::datatypes::DataType;
    Ok(match dt {
        DataType::Boolean => "BOOLEAN".into(),
        DataType::Int8 => "TINYINT".into(),
        DataType::Int16 => "SMALLINT".into(),
        DataType::Int32 => "INTEGER".into(),
        DataType::Int64 => "BIGINT".into(),
        DataType::UInt8 => "UTINYINT".into(),
        DataType::UInt16 => "USMALLINT".into(),
        DataType::UInt32 => "UINTEGER".into(),
        DataType::UInt64 => "UBIGINT".into(),
        DataType::Float32 => "FLOAT".into(),
        DataType::Float64 => "DOUBLE".into(),
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => "VARCHAR".into(),
        DataType::Binary | DataType::LargeBinary => "BLOB".into(),
        DataType::Date32 | DataType::Date64 => "DATE".into(),
        DataType::Timestamp(_, _) => "TIMESTAMP".into(),
        DataType::Decimal128(p, s) if *p >= 1 && *p <= 38 && *s >= 0 && (*s as u8) <= *p => {
            format!("DECIMAL({p}, {s})")
        }
        other => {
            return Err(Error::new(Code::Type, format!("unsupported Arrow column type for staging import: {other}")));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_audit_and_tamper() {
        let s = Store::memory().unwrap();
        s.audit("t", "note", "x", "abc").unwrap();
        s.audit("t", "note", "y", "def").unwrap();
        assert_eq!(s.verify().unwrap(), 2);
        s.conn.execute_batch("UPDATE ftern_audit.event SET target = 'z' WHERE seq = 1").unwrap();
        assert_eq!(s.verify().unwrap_err().code, Code::Tamper);
    }

    #[test]
    fn hugeint_roundtrip() {
        let s = Store::memory().unwrap();
        s.exec(
            "INSERT INTO ftern.fx_rate VALUES ('r', 'EUR', 'USD', 'closing', DATE '2026-01-01', DATE '2026-02-01', ?, ?, 's', make_timestamp(0), 1)",
            &[DV::HugeInt(99_999_999_999_999_999_999_999_999_999_999_999_999), DV::UTinyInt(18)],
        )
        .unwrap();
        let r = s.rows("SELECT price_coef FROM ftern.fx_rate", &[]).unwrap();
        assert_eq!(r[0][0], J::String("99999999999999999999999999999999999999".into()));
    }
}

//! Guarded SQL for agents (spec 15 §6): exactly one
//! SELECT, no DDL/DML, no table functions, no file/system functions, and only allowed schemas.

use ftern_types::{Code, Error, Result};
use sqlparser::ast::{self, Expr, ObjectNamePart, Query, Select, SetExpr, Statement, TableFactor, Visit, Visitor};
use std::collections::BTreeSet;
use std::ops::ControlFlow;

const ALLOWED_SCHEMAS: &[&str] = &["ftern", "ftern_run", "ftern_model", "ref", "staging", "main"];
const FORBIDDEN_PREFIX: &[&str] = &[
    "read_",
    "parquet_",
    "sniff_",
    "duckdb_",
    "pragma_",
    "sqlite_",
    "postgres_",
    "mysql_",
    "iceberg_",
    "delta_",
    "shell",
    "load_",
    "install_",
    "pg_read",
    "pg_ls",
    "pg_stat",
    "lo_",
    "dblink",
    "copy_",
    "http_",
    "export_",
    "import_",
];
const FORBIDDEN_EXACT: &[&str] = &[
    "glob",
    "getenv",
    "query",
    "query_table",
    "current_setting",
    "system",
    "pg_sleep",
    "which_secret",
    "from_substrait",
    "set_config",
];

fn rejected(msg: impl Into<String>) -> Error {
    Error::new(Code::Guard, msg).fix("Send exactly one SELECT over ftern.*, ftern_run.*, ref.* or staging.* tables; no file or system functions.")
}

fn forbidden(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    FORBIDDEN_EXACT.contains(&n.as_str()) || FORBIDDEN_PREFIX.iter().any(|p| n.starts_with(p)) || n.ends_with("_scan") || n.contains("_scan_")
}

#[derive(Default)]
struct Check {
    ctes: BTreeSet<String>,
}

fn set_expr_ok(e: &SetExpr) -> bool {
    match e {
        SetExpr::Select(_) | SetExpr::Query(_) | SetExpr::Values(_) => true,
        SetExpr::SetOperation { left, right, .. } => set_expr_ok(left) && set_expr_ok(right),
        _ => false,
    }
}

impl Visitor for Check {
    type Break = Box<Error>;

    fn pre_visit_query(&mut self, q: &Query) -> ControlFlow<Self::Break> {
        if !set_expr_ok(&q.body) {
            return ControlFlow::Break(Box::new(rejected("Only SELECT is accepted; data-changing statements are rejected.")));
        }
        if !q.locks.is_empty() || q.for_clause.is_some() || q.settings.is_some() || q.format_clause.is_some() || !q.pipe_operators.is_empty() {
            return ControlFlow::Break(Box::new(rejected("Locking, FOR, SETTINGS and FORMAT clauses are not allowed.")));
        }
        if let Some(w) = &q.with {
            for c in &w.cte_tables {
                self.ctes.insert(c.alias.name.value.to_lowercase());
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_select(&mut self, s: &Select) -> ControlFlow<Self::Break> {
        if s.into.is_some() {
            return ControlFlow::Break(Box::new(rejected("SELECT INTO is not allowed.")));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, t: &TableFactor) -> ControlFlow<Self::Break> {
        match t {
            TableFactor::Table { name, args, .. } => {
                if args.is_some() {
                    return ControlFlow::Break(Box::new(rejected("Table functions are not allowed.")));
                }
                let parts: Vec<String> = name
                    .0
                    .iter()
                    .filter_map(|p| match p {
                        ObjectNamePart::Identifier(id) => Some(id.value.to_lowercase()),
                        _ => None,
                    })
                    .collect();
                if parts.len() != name.0.len() || parts.is_empty() || parts.len() > 2 {
                    return ControlFlow::Break(Box::new(rejected("Use table or schema.table names only.")));
                }
                if parts.len() == 1 {
                    if parts[0].contains('/') || parts[0].contains('.') {
                        return ControlFlow::Break(Box::new(rejected("File paths are not allowed.")));
                    }
                    return ControlFlow::Continue(());
                }
                if !ALLOWED_SCHEMAS.contains(&parts[0].as_str()) {
                    return ControlFlow::Break(Box::new(rejected(format!("Schema {} is not readable here.", parts[0]))));
                }
                ControlFlow::Continue(())
            }
            TableFactor::Derived { .. }
            | TableFactor::NestedJoin { .. }
            | TableFactor::UNNEST { .. }
            | TableFactor::Pivot { .. }
            | TableFactor::Unpivot { .. } => ControlFlow::Continue(()),
            _ => ControlFlow::Break(Box::new(rejected("Table functions and file paths are not allowed."))),
        }
    }

    fn pre_visit_expr(&mut self, e: &Expr) -> ControlFlow<Self::Break> {
        if let Expr::Function(f) = e {
            let name = f
                .name
                .0
                .last()
                .and_then(|p| match p {
                    ObjectNamePart::Identifier(id) => Some(id.value.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            if name.is_empty() || f.name.0.len() > 1 || forbidden(&name) {
                return ControlFlow::Break(Box::new(rejected("File, system and catalog functions are not allowed.")));
            }
        }
        ControlFlow::Continue(())
    }
}

/// Parse and allow a single SELECT.
pub fn validate_select(sql: &str) -> Result<()> {
    if sql.trim().is_empty() {
        return Err(rejected("The query is empty."));
    }
    let stmts = sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::DuckDbDialect {}, sql)
        .map_err(|e| rejected(format!("The query could not be parsed: {}", e.to_string().lines().next().unwrap_or(""))))?;
    if stmts.len() != 1 {
        return Err(rejected(format!("Exactly one statement is allowed; {} were sent.", stmts.len())));
    }
    let Statement::Query(_) = &stmts[0] else {
        return Err(rejected("Only SELECT is accepted."));
    };
    let mut chk = Check::default();
    if let ControlFlow::Break(e) = stmts[0].visit(&mut chk) {
        return Err(*e);
    }
    let _ = ast::Ident::new("");
    Ok(())
}

/// Check SQL generated by the pushdown compiler (sql_pushdown_spec §8.5) against the same
/// denylist: only `CREATE SCHEMA`/`CREATE TABLE`/`INSERT … SELECT`/`UPDATE`/`DELETE`/`SELECT`
/// statements, no `ATTACH`, `COPY`, `INSTALL`, `LOAD`, `SET` or `PRAGMA`, no file, system or
/// catalog function, and no table function but `range`. Used by tests over every statement
/// the compiler emits; compiled SQL never comes from a request.
pub fn check_compiled(sql: &str) -> Result<()> {
    let stmts =
        sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::DuckDbDialect {}, sql).map_err(|e| rejected(format!("compiled SQL did not parse: {e}")))?;
    for st in &stmts {
        match st {
            Statement::Query(_)
            | Statement::Insert(_)
            | Statement::Update { .. }
            | Statement::Delete(_)
            | Statement::CreateTable(_)
            | Statement::CreateSchema { .. } => {}
            other => {
                return Err(rejected(format!(
                    "compiled SQL may not contain {}",
                    other.to_string().split_whitespace().next().unwrap_or("?")
                )));
            }
        }
        let mut chk = CompiledCheck;
        if let ControlFlow::Break(e) = st.visit(&mut chk) {
            return Err(*e);
        }
    }
    Ok(())
}

struct CompiledCheck;

impl Visitor for CompiledCheck {
    type Break = Box<Error>;

    fn pre_visit_table_factor(&mut self, t: &TableFactor) -> ControlFlow<Self::Break> {
        if let TableFactor::Table { name, args: Some(_), .. } = t {
            let n = name.to_string().to_ascii_lowercase();
            if n != "range" {
                return ControlFlow::Break(Box::new(rejected(format!("compiled SQL uses table function {n}"))));
            }
        }
        if let TableFactor::Function { .. } | TableFactor::TableFunction { .. } = t {
            return ControlFlow::Break(Box::new(rejected("compiled SQL uses a table function")));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, e: &Expr) -> ControlFlow<Self::Break> {
        if let Expr::Function(f) = e {
            let name = f.name.0.last().map(|p| p.to_string()).unwrap_or_default();
            if f.name.0.len() > 1 || forbidden(&name) {
                return ControlFlow::Break(Box::new(rejected(format!("compiled SQL calls {name}"))));
            }
        }
        ControlFlow::Continue(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guard() {
        assert!(validate_select("SELECT * FROM ftern.journal_line LIMIT 5").is_ok());
        assert!(validate_select("WITH x AS (SELECT 1 AS a) SELECT a FROM x").is_ok());
        for bad in [
            "DELETE FROM ftern.journal_line",
            "SELECT 1; SELECT 2",
            "SELECT * FROM read_csv('/etc/passwd')",
            "SELECT * FROM '/etc/passwd'",
            "SELECT getenv('HOME')",
            "COPY ftern.journal_line TO 'x.csv'",
            "ATTACH 'x.db'",
            "INSTALL httpfs",
            "SELECT * FROM information_schema.tables",
            "SELECT * FROM glob('*')",
            "CREATE TABLE t AS SELECT 1",
            "SELECT current_setting('threads')",
            "PRAGMA version",
            "SET threads = 1",
            // Further file, network, settings and stacking tricks. The guard's verdict on these
            // must survive a parser upgrade unchanged.
            "SELECT * FROM read_text('/etc/hosts')",
            "SELECT * FROM read_parquet('x.parquet')",
            "SELECT * FROM 'https://example.com/a.csv'",
            "SELECT 1 /* ; */ ; INSERT INTO ftern.input_cell VALUES (1)",
            "WITH x AS (SELECT 1) INSERT INTO ftern.input_cell SELECT * FROM x",
            "SELECT * FROM duckdb_settings()",
            "DETACH x",
            "LOAD httpfs",
            "EXPORT DATABASE '/tmp/x'",
            "CALL pragma_version()",
        ] {
            assert_eq!(validate_select(bad).unwrap_err().code, Code::Guard, "{bad}");
        }
    }
}

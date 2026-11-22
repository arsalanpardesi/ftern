//! The `ftern` command-line tool (spec 14 §4). Every command goes through the agent's
//! single entry point, so the CLI, MCP and the conformance corpus behave the same.

use clap::{Parser, Subcommand};
use ftern::{Workspace, read_model_dir};
use ftern_agent::Agent;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::process::ExitCode;

const EXAMPLE_MODEL: &str = include_str!("../../../examples/three_statement/model.tern");

#[derive(Parser)]
#[command(name = "ftern", version, about = "ftern (\"eff-tern\"): an exact finance engine for FP&A")]
struct Cli {
    /// Workspace file (.ftern).
    #[arg(long, global = true, default_value = "plan.ftern")]
    ws: String,
    /// Print replies as JSON envelopes.
    #[arg(long, global = true)]
    json: bool,
    /// Actor recorded in the audit log.
    #[arg(long, global = true, default_value = "cli")]
    actor: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a model directory with the example three-statement model.
    Init { dir: String },
    /// Parse and type-check a model directory.
    Check { dir: String },
    /// Compile and store a model in the workspace.
    Load { dir: String },
    /// Run a Tern query.
    Query {
        query: String,
        #[arg(long = "version")]
        versions: Vec<String>,
        #[arg(long, default_value = "table")]
        format: String,
    },
    /// Run an operator with JSON arguments.
    Run {
        operator: String,
        #[arg(long, default_value = "{}")]
        args: String,
    },
    /// Call any agent verb with JSON arguments.
    Call {
        verb: String,
        #[arg(default_value = "{}")]
        args: String,
        #[arg(long)]
        read_only: bool,
    },
    /// Post journal entries from a JSON file (a list of entries).
    Post { file: String },
    /// Load a trial balance CSV (period,account,balance) into a book.
    LoadTb {
        file: String,
        #[arg(long)]
        book: String,
    },
    /// Import input cells from a CSV: one column per dimension, then `value`.
    ImportInputs {
        file: String,
        #[arg(long)]
        input: String,
        #[arg(long = "version")]
        version: String,
    },
    /// Write a query result to a CSV file.
    ExportQuery {
        query: String,
        #[arg(long)]
        to: String,
        #[arg(long = "version")]
        versions: Vec<String>,
    },
    /// Lock a version.
    Lock { version: String },
    /// Set a period's close status (open, soft_closed, hard_closed).
    Close {
        book: String,
        period: String,
        #[arg(long, default_value = "hard_closed")]
        status: String,
    },
    /// Explain a cell: formula, operands and contributions.
    Explain {
        measure: String,
        #[arg(long = "cell")]
        cells: Vec<String>,
        #[arg(long = "version")]
        version: Option<String>,
        #[arg(long, default_value_t = 2)]
        depth: u32,
    },
    /// One guarded read-only SELECT.
    Sql { sql: String },
    /// Recompute the audit chain and row hashes.
    Verify,
    /// Export every canonical table as Parquet.
    Export { dir: String },
    /// Import an export into an empty workspace.
    Import { dir: String },
    /// Run the conformance corpus against this build.
    Conformance {
        #[arg(long, default_value = "conformance/corpus")]
        corpus: String,
    },
    /// Serve the agent verbs over MCP (stdio).
    Mcp {
        #[arg(long)]
        read_only: bool,
    },
    /// List verbs and operators.
    Tools,
}

fn parse_json(s: &str) -> Result<J, String> {
    serde_json::from_str(s).map_err(|e| format!("invalid JSON: {e}"))
}

fn csv_rows(path: &str) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let split = |l: &str| -> Vec<String> {
        let mut out = vec![];
        let mut cur = String::new();
        let mut q = false;
        let mut chars = l.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '"' if q && chars.peek() == Some(&'"') => {
                    cur.push('"');
                    chars.next();
                }
                '"' => q = !q,
                ',' if !q => out.push(std::mem::take(&mut cur)),
                c => cur.push(c),
            }
        }
        out.push(cur);
        out.into_iter().map(|s| s.trim().to_string()).collect()
    };
    let header = split(lines.next().ok_or("the CSV is empty")?);
    Ok((header, lines.map(split).collect()))
}

fn print_reply(r: &J, as_json: bool) -> bool {
    let ok = r.get("ok") == Some(&J::Bool(true));
    if as_json || !ok {
        let s = serde_json::to_string_pretty(r).unwrap_or_default();
        if ok {
            println!("{s}")
        } else {
            eprintln!("{s}")
        }
        return ok;
    }
    if let Some(sum) = r.get("summary") {
        println!("{}", serde_json::to_string_pretty(sum).unwrap_or_default());
    }
    if let Some(d) = r.get("detail") {
        let cols: Vec<String> = d
            .get("columns")
            .and_then(|c| c.as_array())
            .map(|c| c.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default();
        if let Some(rows) = d.get("first_page").and_then(|v| v.as_array()) {
            if !cols.is_empty() {
                let objects = rows.first().is_some_and(|r| r.is_object());
                println!("{}{}", if objects { "version\t" } else { "" }, cols.join("\t"));
            }
            for row in rows {
                let cells: Vec<String> = match row {
                    J::Array(a) => a.iter().map(cell_text).collect(),
                    J::Object(o) => {
                        let mut v: Vec<String> = vec![o.get("version").map(cell_text).unwrap_or_default()];
                        v.extend(cols.iter().map(|c| o.get(c).map(cell_text).unwrap_or_default()));
                        v
                    }
                    other => vec![cell_text(other)],
                };
                println!("{}", cells.join("\t"));
            }
        }
    } else if r.get("summary").is_none() {
        println!("{}", serde_json::to_string_pretty(r).unwrap_or_default());
    }
    true
}

fn cell_text(v: &J) -> String {
    match v {
        J::String(s) => s.clone(),
        J::Null => String::new(),
        o => o.to_string(),
    }
}

fn open(cli: &Cli) -> Result<Agent, String> {
    let mut ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
    ws.actor = cli.actor.clone();
    Ok(Agent::new(ws, false))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res: Result<bool, String> = (|| {
        Ok(match &cli.cmd {
            Cmd::Init { dir } => {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                let p = std::path::Path::new(dir).join("model.tern");
                if p.exists() {
                    return Err(format!("{} already exists", p.display()));
                }
                std::fs::write(&p, EXAMPLE_MODEL).map_err(|e| e.to_string())?;
                println!("wrote {}. Next: ftern check {dir} && ftern --ws plan.ftern load {dir}", p.display());
                true
            }
            Cmd::Check { dir } => {
                let files = read_model_dir(dir).map_err(|e| e.to_string())?;
                match ftern_lang::compile(&files) {
                    Ok(cm) => {
                        println!(
                            "ok: model {} ({} nodes, {} dimensions, {} versions)",
                            cm.name,
                            cm.nodes.len(),
                            cm.dims.len(),
                            cm.versions.len()
                        );
                        true
                    }
                    Err(e) => {
                        if cli.json {
                            eprintln!(
                                "{}",
                                json!({"code": e.code.as_str(), "message": e.message, "file": e.at.file, "line": e.at.line, "col": e.at.col, "fix": e.fix})
                            );
                        } else {
                            eprintln!("{e}");
                            if let Some(f) = &e.fix {
                                eprintln!("  fix: {f}");
                            }
                        }
                        false
                    }
                }
            }
            Cmd::Load { dir } => {
                let mut a = open(&cli)?;
                let files = read_model_dir(dir).map_err(|e| e.to_string())?;
                let f = json!(files.iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>());
                let chk = a.call("model_check", &json!({"files": f}));
                if chk.get("ok") != Some(&J::Bool(true)) || chk.pointer("/summary/evaluates") != Some(&J::Bool(true)) {
                    print_reply(&chk, true);
                    return Ok(false);
                }
                print_reply(&a.call("model_apply", &json!({"files": f})), cli.json)
            }
            Cmd::Query { query, versions, format } => {
                let mut a = open(&cli)?;
                let r = a.call("query", &json!({"query": query, "versions": versions, "page_rows": 100000}));
                if format == "json" { print_reply(&r, true) } else { print_reply(&r, cli.json) }
            }
            Cmd::Run { operator, args } => {
                let mut a = open(&cli)?;
                print_reply(&a.call("run", &json!({"operator": operator, "args": parse_json(args)?})), cli.json)
            }
            Cmd::Call { verb, args, read_only } => {
                let mut a = open(&cli)?;
                a.read_only = *read_only;
                print_reply(&a.call(verb, &parse_json(args)?), true)
            }
            Cmd::Post { file } => {
                let mut a = open(&cli)?;
                let entries = parse_json(&std::fs::read_to_string(file).map_err(|e| e.to_string())?)?;
                print_reply(&a.call("post", &json!({"entries": entries})), cli.json)
            }
            Cmd::LoadTb { file, book } => {
                let mut a = open(&cli)?;
                let (h, rows) = csv_rows(file)?;
                let idx = |n: &str| h.iter().position(|x| x == n).ok_or(format!("the CSV needs a `{n}` column"));
                let (p, ac, b) = (idx("period")?, idx("account")?, idx("balance")?);
                let rows: Vec<J> = rows.iter().map(|r| json!({"period": r[p], "account": r[ac], "balance": r[b]})).collect();
                print_reply(&a.call("data", &json!({"kind": "trial_balance", "book": book, "rows": rows})), cli.json)
            }
            Cmd::ImportInputs { file, input, version } => {
                let mut a = open(&cli)?;
                let (h, rows) = csv_rows(file)?;
                let vi = h.iter().position(|x| x == "value").ok_or("the CSV needs a `value` column")?;
                let mut n = 0;
                for r in rows {
                    let cell: BTreeMap<&String, &String> = h.iter().zip(&r).filter(|(k, _)| *k != "value").collect();
                    let reply = a.call("write", &json!({"version": version, "input": input, "cell": cell, "value": r[vi]}));
                    if reply.get("ok") != Some(&J::Bool(true)) {
                        print_reply(&reply, true);
                        return Ok(false);
                    }
                    n += 1;
                }
                println!("wrote {n} cells");
                true
            }
            Cmd::ExportQuery { query, to, versions } => {
                let mut a = open(&cli)?;
                let r = a.call("query", &json!({"query": query, "versions": versions, "page_rows": 10_000_000}));
                if r.get("ok") != Some(&J::Bool(true)) {
                    return Ok(print_reply(&r, true));
                }
                let cols: Vec<String> = r
                    .pointer("/detail/columns")
                    .and_then(|c| c.as_array())
                    .map(|c| c.iter().map(cell_text).collect())
                    .unwrap_or_default();
                let esc = |s: String| {
                    if s.contains([',', '"', '\n']) {
                        format!("\"{}\"", s.replace('"', "\"\""))
                    } else {
                        s
                    }
                };
                let mut out = format!("version,{}\n", cols.iter().cloned().map(esc).collect::<Vec<_>>().join(","));
                for row in r.pointer("/detail/first_page").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                    let mut cells = vec![esc(row.get("version").map(cell_text).unwrap_or_default())];
                    cells.extend(cols.iter().map(|c| esc(row.get(c).map(cell_text).unwrap_or_default())));
                    out.push_str(&cells.join(","));
                    out.push('\n');
                }
                std::fs::write(to, out).map_err(|e| e.to_string())?;
                println!("wrote {to}");
                true
            }
            Cmd::Lock { version } => {
                let mut a = open(&cli)?;
                print_reply(&a.call("version", &json!({"action": "lock", "name": version})), cli.json)
            }
            Cmd::Close { book, period, status } => {
                let mut a = open(&cli)?;
                print_reply(
                    &a.call("data", &json!({"kind": "period_status", "book": book, "period": period, "status": status})),
                    cli.json,
                )
            }
            Cmd::Explain {
                measure,
                cells,
                version,
                depth,
            } => {
                let mut a = open(&cli)?;
                let cell: BTreeMap<String, String> = cells
                    .iter()
                    .filter_map(|c| c.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
                    .collect();
                print_reply(
                    &a.call("explain", &json!({"measure": measure, "cell": cell, "version": version, "depth": depth})),
                    true,
                )
            }
            Cmd::Sql { sql } => {
                let mut a = open(&cli)?;
                print_reply(&a.call("sql", &json!({"sql": sql})), true)
            }
            Cmd::Verify => {
                let mut a = open(&cli)?;
                print_reply(&a.call("verify", &json!({})), cli.json)
            }
            Cmd::Export { dir } => {
                let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                let n = ws.store.export(dir).map_err(|e| e.to_string())?;
                println!("exported {n} tables to {dir}");
                true
            }
            Cmd::Import { dir } => {
                let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                ws.store.import(dir).map_err(|e| e.to_string())?;
                let mut ws = ws;
                ws.reload().map_err(|e| e.to_string())?;
                println!("imported {dir} into {}", cli.ws);
                true
            }
            Cmd::Conformance { corpus } => {
                let results = ftern_agent::conformance::run_corpus(std::path::Path::new(corpus));
                let failed: Vec<_> = results.iter().filter(|r| !r.passed).collect();
                for f in &failed {
                    println!("FAIL {}\n  {}", f.id, f.failures.join("\n  "));
                }
                println!(
                    "{} of {} cases passed (spec {})",
                    results.len() - failed.len(),
                    results.len(),
                    ftern_types::SPEC_VERSION
                );
                failed.is_empty() && !results.is_empty()
            }
            Cmd::Mcp { read_only } => {
                let mut a = open(&cli)?;
                a.read_only = *read_only;
                ftern_agent::mcp::serve_stdio(&mut a);
                true
            }
            Cmd::Tools => {
                let mut a = Agent::new(Workspace::memory().map_err(|e| e.to_string())?, true);
                print_reply(&a.call("tools", &json!({})), true)
            }
        })
    })();
    match res {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("ftern: {e}");
            ExitCode::from(2)
        }
    }
}

//! The `ftern` command-line tool (spec 14 §4). Every command goes through the agent's
//! single entry point, so the CLI, MCP and the conformance corpus behave the same.

use clap::{Parser, Subcommand};
use ftern::{Workspace, read_model_dir};
use ftern_agent::Agent;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::process::ExitCode;

mod bench;
mod lsp;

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
    /// Open the workspace as it had been recorded at this instant (UTC, e.g.
    /// 2026-11-21T10:00:00Z). Read-only.
    #[arg(long, global = true)]
    as_recorded: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a model directory from a template (`--list` shows them).
    Init {
        #[arg(required_unless_present = "list")]
        dir: Option<String>,
        /// A built-in template (saas, retail, manufacturing, services, real_estate, lending,
        /// healthcare, energy), a template in your library, or a path to a template directory.
        #[arg(long, default_value = "saas")]
        template: String,
        #[arg(long)]
        list: bool,
        /// Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates).
        #[arg(long)]
        library: Option<String>,
    },
    /// Manage templates: list, show, add your own, remove, and test them.
    Template {
        /// Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates).
        #[arg(long, global = true)]
        library: Option<String>,
        #[command(subcommand)]
        action: TemplateCmd,
    },
    /// Parse and type-check a model directory.
    Check { dir: String },
    /// Format a model directory in place (layout only; comments are kept).
    Fmt {
        dir: String,
        /// Report files that would change and exit 1; write nothing.
        #[arg(long)]
        check: bool,
        /// Also write the inferred type on measures and metrics that do not declare one.
        #[arg(long)]
        annotate: bool,
    },
    /// Write an input: set, spread, adjust, clear or breakback.
    Write {
        input: String,
        #[arg(long = "version")]
        version: String,
        /// Cell coordinates as Dim=Member (repeatable).
        #[arg(long = "cell")]
        cells: Vec<String>,
        /// Negative values are fine: `--value -0.10`.
        #[arg(long, allow_hyphen_values = true)]
        value: Option<String>,
        #[arg(long, default_value = "set")]
        mode: String,
        /// Spread rule: even, days, current, version:<V> or weights:<measure>.
        #[arg(long)]
        by: Option<String>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        reason: Option<String>,
    },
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
    /// Run an operator with JSON arguments (`--args '{...}'`) and/or `--arg k=v` pairs.
    Run {
        operator: String,
        #[arg(long, default_value = "{}")]
        args: String,
        /// One argument as key=value; the value is parsed as JSON when it can be.
        #[arg(long = "arg", allow_hyphen_values = true)]
        arg: Vec<String>,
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
    /// Compare two versions or two as_recorded instants: changed inputs, formulas and measure impacts.
    Diff {
        /// Left version name (delta = left - right).
        left: String,
        /// Right version name (omit when comparing the same version across two as_recorded instants).
        right: Option<String>,
        /// Optional UTC ISO-8601 instant for the left side.
        #[arg(long)]
        as_recorded_left: Option<String>,
        /// Optional UTC ISO-8601 instant for the right side.
        #[arg(long)]
        as_recorded_right: Option<String>,
        /// Maximum rows per section.
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// One guarded read-only SELECT.
    Sql { sql: String },
    /// Recompute the audit chain and row hashes.
    Verify,
    /// Export. `ftern export <dir>`: every canonical table as Parquet. With `--to f.xlsx`:
    /// `query "<tern query>"`, `statement <operator> --args '{...}'` or `template <input>`.
    Export {
        what: String,
        target: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long = "version")]
        versions: Vec<String>,
        #[arg(long)]
        args: Option<String>,
    },
    /// Import. A directory: a Parquet export into an empty workspace. A file (.xlsx, .xls,
    /// .ods or .csv): data through a `--spec mapping.toml`, or an ftern input template.
    Import {
        path: String,
        #[arg(long)]
        spec: Option<String>,
    },
    /// Run the conformance corpus against this build.
    Conformance {
        #[arg(long, default_value = "conformance/corpus")]
        corpus: String,
        /// Run with SQL pushdown: `auto` (every eligible node pushed) or `shadow` (also
        /// checked against native cell by cell).
        #[arg(long, default_value = "auto")]
        backend: String,
    },
    /// Show or set the workspace's calculation backend: `native`,
    /// `auto` or `shadow`. Results are the same digits either way; only speed changes.
    CalcBackend {
        /// The backend to set; omit to show the current one.
        mode: Option<String>,
        /// `pushdown_min_rows`: nodes below this size stay native (heuristic, default 10000).
        #[arg(long)]
        min_rows: Option<u64>,
        /// Memory limit of the pushdown database, in bytes (default: DuckDB's, 80 % of RAM).
        #[arg(long)]
        memory_limit: Option<u64>,
        /// Where the pushdown database spills (default: a fresh directory under the system
        /// temporary directory, removed on exit).
        #[arg(long)]
        temp_dir: Option<String>,
    },
    /// Show or set whether host-side connectors may open network sockets (`true` or `false`,
    /// default `false`). Host only: agents can never turn it on.
    AllowRemoteSources {
        /// `true` or `false`; omit to show the current value.
        value: Option<String>,
    },
    /// Host-only ERP and accounting connectors: add mappings, propose account maps, sync
    /// snapshots into the ledger, and inspect sync status.
    Connect {
        #[command(subcommand)]
        action: ConnectCmd,
    },
    /// Serve the agent verbs over MCP (stdio).
    Mcp {
        #[arg(long)]
        read_only: bool,
    },
    /// Serve the agent verbs as JSON over HTTP (loopback only unless --allow-remote).
    Serve {
        #[arg(long, default_value = "127.0.0.1:7470")]
        http: String,
        #[arg(long)]
        read_only: bool,
        /// Allow a non-loopback bind. Needs a token in FTERN_SERVE_TOKEN.
        #[arg(long)]
        allow_remote: bool,
        /// Serve the embedded Excel add-in bundle at `/addin/*` over HTTPS (requires
        /// FTERN_ADDIN_TLS_CERT and FTERN_ADDIN_TLS_KEY; see addin/README.md).
        #[arg(long)]
        addin: bool,
        /// Serve the embedded headless UI view kit bundle at `/ui/*`.
        #[arg(long)]
        ui: bool,
    },
    /// Print the canonical JSON Schema for declarative ftern view specs (`ftern-view.schema.json`).
    ViewSchema,
    /// Language server over stdio (diagnostics, hover, definition, completion).
    Lsp,
    /// The workspace function library: functions shared by every model in the workspace.
    Fn {
        #[command(subcommand)]
        action: FnCmd,
    },
    /// Time the engine on a generated model (xs, s, m; l = the 10M-cell scale target; data =
    /// 10M stored input cells aggregated). Prints JSON.
    Bench {
        #[arg(long, default_value = "s")]
        size: String,
        /// `auto` (default, hybrid native + SQL pushdown) or `native`.
        #[arg(long, default_value = "auto")]
        backend: String,
        /// `pushdown_min_rows` for `--backend auto` (default 10000).
        #[arg(long)]
        min_rows: Option<u64>,
    },
    /// The built-in function reference.
    Stdlib {
        /// Print the reference as Markdown.
        #[arg(long)]
        markdown: bool,
    },
    /// List verbs and operators.
    Tools,
}

#[derive(Subcommand)]
enum ConnectCmd {
    /// Write a starter `connectors/<name>.toml` mapping file (contains no secrets).
    Add {
        /// Connector kind: `quickbooks` or `xero`.
        connector: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        account: String,
        /// Target directory (default: `connectors`).
        #[arg(long, default_value = "connectors")]
        dir: String,
        /// Environment: `sandbox` (default) or `production`.
        #[arg(long, default_value = "sandbox")]
        env: String,
    },
    /// Run the OAuth 2.0 loopback authorization flow and save tokens to FTERN_CONNECT_CREDENTIALS
    /// (requires allow_remote_sources).
    Auth {
        /// Path to `connectors/<name>.toml`.
        config: String,
        /// Loopback callback port (default: 8787).
        #[arg(long, default_value_t = 8787)]
        port: u16,
    },
    /// Authenticate and read one reference object from the ERP (requires allow_remote_sources).
    Test {
        /// Path to `connectors/<name>.toml`.
        config: String,
    },
    /// Propose candidate account and member mappings from a snapshot or live extract (writes nothing).
    Propose {
        /// Path to `connectors/<name>.toml`.
        config: String,
        /// Snapshot directory (`manifest.json` + `data.json`); omit to extract live.
        #[arg(long)]
        snapshot: Option<String>,
        /// Inclusive period range `FROM..TO` when extracting live (default: every started period
        /// that is not hard-closed, plus the last hard-closed one).
        #[arg(long)]
        periods: Option<String>,
    },
    /// Map, tie out, and incrementally sync a snapshot or live extract into the workspace ledger.
    Sync {
        /// Path to `connectors/<name>.toml`.
        config: String,
        /// Snapshot directory (`manifest.json` + `data.json`); omit to extract live.
        #[arg(long)]
        snapshot: Option<String>,
        /// Optional directory to archive the extracted immutable snapshot.
        #[arg(long)]
        save_snapshot: Option<String>,
        /// Inclusive period range `FROM..TO` (e.g. `2026-01..2026-06`). Live default: every started
        /// period that is not hard-closed, plus the last hard-closed one; with --snapshot: all.
        #[arg(long)]
        periods: Option<String>,
        /// Run full mapping and tie-out without committing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Show recorded sync status per connector, entity and period.
    Status {
        /// Optional connector name filter.
        name: Option<String>,
    },
}

#[derive(Subcommand)]
enum TemplateCmd {
    /// List built-in and library templates.
    List,
    /// Show a template's description, source, files and tie test.
    Show { template: String },
    /// Add a model directory to the library as a template. Only .tern, .csv, .md, .json and
    /// .toml files are copied, and the model must type-check.
    Add {
        name: String,
        dir: String,
        #[arg(long)]
        description: Option<String>,
        /// Replace a library template of the same name.
        #[arg(long)]
        replace: bool,
        /// Also run `ftern template test` before adding.
        #[arg(long)]
        test: bool,
    },
    /// Remove a template from the library (built-in templates cannot be removed).
    Remove { name: String },
    /// Load a template in memory, evaluate every version, and run its three-statement tie test.
    Test { template: String },
    /// Print the template library directory.
    Path,
}

#[derive(Subcommand)]
enum FnCmd {
    /// List the library (and the built-ins with --builtins).
    List {
        #[arg(long)]
        builtins: bool,
    },
    /// Type-check a definition against the active model without storing it.
    Check {
        /// A .tern file holding one `fn` declaration.
        file: Option<String>,
        /// The definition inline instead of a file.
        #[arg(short = 'e', long = "source")]
        source: Option<String>,
    },
    /// Check and store a definition (replacing one of the same name).
    Define {
        file: Option<String>,
        #[arg(short = 'e', long = "source")]
        source: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    /// Evaluate a call, e.g. "gross_margin(100 USD, 60 USD)" or "gross_margin(Revenue, Cogs)".
    Test {
        call: String,
        /// Try an unsaved definition from this file.
        #[arg(long)]
        file: Option<String>,
        #[arg(short = 'e', long = "source")]
        source: Option<String>,
        #[arg(long = "version")]
        version: Option<String>,
    },
    /// Remove a library function (refused while the model uses it).
    Remove { name: String },
}

fn fn_source(file: &Option<String>, source: &Option<String>) -> Result<Option<String>, String> {
    match (file, source) {
        (Some(_), Some(_)) => Err("give a file or --source, not both".into()),
        (Some(f), None) => std::fs::read_to_string(f).map(Some).map_err(|e| format!("cannot read {f}: {e}")),
        (None, s) => Ok(s.clone()),
    }
}

fn parse_json(s: &str) -> Result<J, String> {
    serde_json::from_str(s).map_err(|e| format!("invalid JSON: {e}"))
}

/// Parse one `--arg key=value` value for `ftern run`. Structured JSON (objects, arrays,
/// booleans, null) and exact 64-bit integers are parsed as JSON; fractional, scientific-notation,
/// and >64-bit numeric values stay exact strings so they never pass through binary64.
fn parse_cli_arg_value(v: &str) -> J {
    match serde_json::from_str::<J>(v) {
        Ok(J::Number(n)) if !n.is_i64() && !n.is_u64() => J::String(v.to_string()),
        Ok(val) => val,
        Err(_) => J::String(v.to_string()),
    }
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
    match &cli.as_recorded {
        None => Ok(Agent::new(ws, false)),
        Some(t) => {
            let at = ftern_types::parse_timestamp_us(t).map_err(|e| e.to_string())?;
            let view = ws.snapshot_at(at).map_err(|e| e.to_string())?;
            // A view of the past is read-only (spec 14 §7).
            Ok(Agent::new(view, true))
        }
    }
}

fn csv_escape(s: String) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// A query reply as CSV text: `version`, then the dimension and expression columns.
fn query_csv(r: &J) -> String {
    let cols: Vec<String> = r
        .pointer("/detail/columns")
        .and_then(|c| c.as_array())
        .map(|c| c.iter().map(cell_text).collect())
        .unwrap_or_default();
    let mut out = format!("version,{}\n", cols.iter().cloned().map(csv_escape).collect::<Vec<_>>().join(","));
    for row in r.pointer("/detail/first_page").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let mut cells = vec![csv_escape(row.get("version").map(cell_text).unwrap_or_default())];
        cells.extend(cols.iter().map(|c| csv_escape(row.get(c).map(cell_text).unwrap_or_default())));
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

fn template_library(flag: Option<&str>) -> Option<std::path::PathBuf> {
    flag.map(std::path::PathBuf::from).or_else(ftern::templates::library_dir)
}

fn print_templates(lib: Option<&std::path::Path>, as_json: bool) -> Result<(), String> {
    let (all, skipped) = ftern::templates::list(lib).map_err(|e| e.to_string())?;
    if as_json {
        let rows: Vec<J> = all
            .iter()
            .map(|t| {
                json!({"name": t.name, "description": t.description, "source": t.source.kind(),
                       "path": t.source.path().map(|p| p.display().to_string())})
            })
            .collect();
        println!("{}", json!({"templates": rows, "skipped": skipped}));
        return Ok(());
    }
    for t in &all {
        println!("{:14} {:9} {}", t.name, t.source.kind(), t.description);
    }
    for s in &skipped {
        eprintln!("skipped {s}");
    }
    Ok(())
}

fn template_cmd(action: &TemplateCmd, lib: Option<std::path::PathBuf>, as_json: bool) -> Result<bool, String> {
    use ftern::templates as t;
    let need_lib = || {
        lib.clone()
            .ok_or_else(|| "no template library: set FTERN_TEMPLATES or pass --library".to_string())
    };
    let e = |e: ftern_types::Error| e.to_string();
    Ok(match action {
        TemplateCmd::List => {
            print_templates(lib.as_deref(), as_json)?;
            true
        }
        TemplateCmd::Path => {
            println!("{}", need_lib()?.display());
            true
        }
        TemplateCmd::Show { template } => {
            let tp = t::resolve(template, lib.as_deref()).map_err(e)?;
            let test = tp
                .test
                .as_ref()
                .map(|x| json!({"version": x.version, "book": x.book, "from": x.from, "to": x.to}));
            if as_json {
                let files: Vec<&str> = tp.files.iter().map(|(p, _)| p.as_str()).collect();
                println!(
                    "{}",
                    json!({"name": tp.name, "description": tp.description, "source": tp.source.kind(),
                           "path": tp.source.path().map(|p| p.display().to_string()), "files": files, "test": test})
                );
            } else {
                println!("name:        {}", tp.name);
                println!("description: {}", tp.description);
                match tp.source.path() {
                    Some(p) => println!("source:      {} ({})", tp.source.kind(), p.display()),
                    None => println!("source:      {}", tp.source.kind()),
                }
                println!("files:");
                for (p, body) in &tp.files {
                    println!("  {p} ({} bytes)", body.len());
                }
                match &tp.test {
                    Some(x) => println!("tie test:    version {} book {} from {} to {}", x.version, x.book, x.from, x.to),
                    None => println!("tie test:    none (add [test] to template.toml)"),
                }
            }
            true
        }
        TemplateCmd::Add {
            name,
            dir,
            description,
            replace,
            test,
        } => {
            if *test {
                let tp = t::resolve(&path_spec(dir), None).map_err(e)?;
                t::test(&tp).map_err(e)?;
            }
            let dest = t::add(name, std::path::Path::new(dir), description.as_deref(), &need_lib()?, *replace).map_err(e)?;
            println!("added template {name} at {}", dest.display());
            println!("Next: ftern init <dir> --template {name}");
            true
        }
        TemplateCmd::Remove { name } => {
            let dest = t::remove(name, &need_lib()?).map_err(e)?;
            println!("removed template {name} ({})", dest.display());
            true
        }
        TemplateCmd::Test { template } => {
            let tp = t::resolve(template, lib.as_deref()).map_err(e)?;
            let rep = t::test(&tp).map_err(e)?;
            if as_json {
                println!("{}", json!({"ok": true, "template": tp.name, "passed": rep.passed, "warnings": rep.warnings}));
            } else {
                for p in &rep.passed {
                    println!("ok   {p}");
                }
                for w in &rep.warnings {
                    println!("warn {w}");
                }
                if tp.test.is_none() {
                    println!("note no [test] in template.toml: the three-statement tie test was skipped");
                }
            }
            true
        }
    })
}

/// A directory argument as a template spec: `my_model` would resolve as a name, so make it a path.
fn path_spec(dir: &str) -> String {
    if ftern::templates::is_path(dir) {
        dir.to_string()
    } else {
        format!("./{dir}")
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res: Result<bool, String> = (|| {
        Ok(match &cli.cmd {
            Cmd::Init { dir, template, list, library } => {
                let lib = template_library(library.as_deref());
                if *list {
                    print_templates(lib.as_deref(), cli.json)?;
                    return Ok(true);
                }
                let dir = dir.as_deref().unwrap_or(".");
                let t = ftern::templates::resolve(template, lib.as_deref()).map_err(|e| e.to_string())?;
                for p in ftern::templates::instantiate(&t, dir).map_err(|e| e.to_string())? {
                    println!("wrote {p}");
                }
                println!("Next: ftern check {dir} && ftern --ws plan.ftern load {dir}");
                true
            }
            Cmd::Template { library, action } => template_cmd(action, template_library(library.as_deref()), cli.json)?,
            Cmd::Check { dir } => {
                let mut files = read_model_dir(dir).map_err(|e| e.to_string())?;
                // The workspace's function library compiles with the model, when there is one.
                if std::path::Path::new(&cli.ws).exists() {
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    files = ws.with_library(files).map_err(|e| e.to_string())?;
                }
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
            Cmd::Fmt { dir, check, annotate } => {
                let files = read_model_dir(dir).map_err(|e| e.to_string())?;
                let out = if *annotate {
                    ftern_lang::fmt::annotate_files(&files)
                } else {
                    ftern_lang::fmt::format_files(&files)
                };
                let out = match out {
                    Ok(o) => o,
                    Err(e) => {
                        eprintln!("{e}");
                        return Ok(false);
                    }
                };
                let changed: Vec<&(String, String)> = out.iter().zip(&files).filter(|(a, b)| a.1 != b.1).map(|(a, _)| a).collect();
                if *check {
                    for (p, _) in &changed {
                        println!("would reformat {}", std::path::Path::new(dir).join(p).display());
                    }
                    return Ok(changed.is_empty());
                }
                for (p, text) in &changed {
                    let path = std::path::Path::new(dir).join(p);
                    std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                    println!("formatted {}", path.display());
                }
                if changed.is_empty() {
                    println!("{} file(s) already formatted", files.len());
                }
                true
            }
            Cmd::Write {
                input,
                version,
                cells,
                value,
                mode,
                by,
                dry_run,
                reason,
            } => {
                let mut a = open(&cli)?;
                let mut cell = BTreeMap::new();
                for c in cells {
                    let (k, v) = c.split_once('=').ok_or_else(|| format!("--cell needs Dim=Member, not {c}"))?;
                    cell.insert(k.to_string(), v.to_string());
                }
                let mut args = json!({"version": version, "input": input, "cell": cell, "mode": mode, "dry_run": dry_run});
                if let Some(v) = value {
                    args["value"] = J::String(v.clone());
                }
                if let Some(b) = by {
                    args["by"] = J::String(b.clone());
                }
                if let Some(r) = reason {
                    args["reason"] = J::String(r.clone());
                }
                print_reply(&a.call("write", &args), cli.json)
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
                match format.as_str() {
                    "json" => print_reply(&r, true),
                    "csv" if r.get("ok") == Some(&J::Bool(true)) => {
                        print!("{}", query_csv(&r));
                        true
                    }
                    "table" | "csv" => print_reply(&r, cli.json),
                    f => return Err(format!("unknown --format {f}; use table, csv or json")),
                }
            }
            Cmd::Run { operator, args, arg } => {
                let mut a = open(&cli)?;
                let mut args = parse_json(args)?;
                if !args.is_object() {
                    return Err("--args must be a JSON object".into());
                }
                for kv in arg {
                    let (k, v) = kv.split_once('=').ok_or_else(|| format!("--arg needs key=value, not {kv}"))?;
                    args[k] = parse_cli_arg_value(v);
                }
                print_reply(&a.call("run", &json!({"operator": operator, "args": args})), cli.json)
            }
            Cmd::Call { verb, args, read_only } => {
                let mut a = open(&cli)?;
                a.read_only = a.read_only || *read_only;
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
                std::fs::write(to, query_csv(&r)).map_err(|e| e.to_string())?;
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
            Cmd::Diff {
                left,
                right,
                as_recorded_left,
                as_recorded_right,
                limit,
            } => {
                let mut a = open(&cli)?;
                print_reply(
                    &a.call(
                        "diff",
                        &json!({
                            "left": left,
                            "right": right,
                            "as_recorded_left": as_recorded_left,
                            "as_recorded_right": as_recorded_right,
                            "limit": limit,
                        }),
                    ),
                    true,
                )
            }
            Cmd::Sql { sql } => {
                let mut a = open(&cli)?;
                print_reply(&a.call("sql", &json!({"sql": sql})), true)
            }
            Cmd::CalcBackend {
                mode,
                min_rows,
                memory_limit,
                temp_dir,
            } => {
                let mut ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                if memory_limit.is_some() || temp_dir.is_some() {
                    let mut cfg = ws.pushdown_db.clone();
                    if memory_limit.is_some() {
                        cfg.memory_limit = *memory_limit;
                    }
                    if let Some(t) = temp_dir {
                        cfg.temp_dir = Some(std::path::PathBuf::from(t));
                    }
                    ws.set_pushdown_db(cfg).map_err(|e| e.to_string())?;
                }
                if let Some(m) = mode {
                    let mode = ftern::CalcBackend::parse(m).ok_or_else(|| format!("unknown backend {m}: use native, auto or shadow"))?;
                    ws.set_calc_backend(mode, min_rows.unwrap_or(ftern_engine::pushdown::DEFAULT_MIN_ROWS))
                        .map_err(|e| e.to_string())?;
                }
                println!(
                    "calc_backend = {}, pushdown_min_rows = {}, pushdown_memory_limit = {}, pushdown_temp_dir = {}",
                    ws.calc.0.as_str(),
                    ws.calc.1,
                    ws.pushdown_db.memory_limit.map(|m| m.to_string()).unwrap_or_else(|| "default".into()),
                    ws.pushdown_db
                        .temp_dir
                        .as_ref()
                        .map(|d| d.display().to_string())
                        .unwrap_or_else(|| "default".into())
                );
                true
            }
            Cmd::AllowRemoteSources { value } => {
                let mut ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                ws.actor = cli.actor.clone();
                if let Some(v) = value {
                    let b = match v.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => return Err(format!("expected true or false, got {v}")),
                    };
                    ws.set_allow_remote_sources(b).map_err(|e| e.to_string())?;
                }
                println!("allow_remote_sources = {}", ws.allow_remote_sources);
                true
            }
            Cmd::Connect { action } => match action {
                ConnectCmd::Add {
                    connector,
                    name,
                    account,
                    dir,
                    env,
                } => {
                    let kind = ftern_connect::ConnectorKind::parse(connector).map_err(|e| e.to_string())?;
                    let environment = ftern_connect::Environment::parse(env).map_err(|e| e.to_string())?;
                    let text = ftern_connect::ConnectorConfig::starter_toml(kind, name, account, environment).map_err(|e| e.to_string())?;
                    let out_dir = std::path::Path::new(dir);
                    std::fs::create_dir_all(out_dir).map_err(|e| format!("cannot create {dir}: {e}"))?;
                    let path = out_dir.join(format!("{name}.toml"));
                    if path.exists() {
                        return Err(format!("{} already exists", path.display()));
                    }
                    std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                    println!("wrote {}", path.display());
                    true
                }
                ConnectCmd::Auth { config, port } => {
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    ftern_connect::require_remote_allowed(&ws).map_err(|e| e.to_string())?;
                    drop(ws);
                    let cfg = ftern_connect::ConnectorConfig::load(std::path::Path::new(config)).map_err(|e| e.to_string())?;
                    match cfg.connector {
                        ftern_connect::ConnectorKind::QuickBooks => {
                            ftern_connect::QuickBooks::new().auth_loopback(&cfg, *port).map_err(|e| e.to_string())?;
                            println!("saved OAuth tokens for {}", cfg.name);
                        }
                        ftern_connect::ConnectorKind::Xero => {
                            ftern_connect::Xero::new().auth_loopback(&cfg, *port).map_err(|e| e.to_string())?;
                            println!("saved OAuth tokens for {}", cfg.name);
                        }
                    }
                    true
                }
                ConnectCmd::Test { config } => {
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    ftern_connect::require_remote_allowed(&ws).map_err(|e| e.to_string())?;
                    let cfg = ftern_connect::ConnectorConfig::load(std::path::Path::new(config)).map_err(|e| e.to_string())?;
                    let res = match cfg.connector {
                        ftern_connect::ConnectorKind::QuickBooks => {
                            use ftern_connect::Connector;
                            ftern_connect::QuickBooks::new().test_connection(&cfg).map_err(|e| e.to_string())?
                        }
                        ftern_connect::ConnectorKind::Xero => {
                            use ftern_connect::Connector;
                            ftern_connect::Xero::new().test_connection(&cfg).map_err(|e| e.to_string())?
                        }
                    };
                    println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
                    true
                }
                ConnectCmd::Propose { config, snapshot, periods } => {
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    let cfg = ftern_connect::ConnectorConfig::load(std::path::Path::new(config)).map_err(|e| e.to_string())?;
                    let snap = match snapshot {
                        Some(dir) => ftern_connect::Snapshot::read_dir(std::path::Path::new(dir)).map_err(|e| e.to_string())?,
                        None => {
                            ftern_connect::require_remote_allowed(&ws).map_err(|e| e.to_string())?;
                            let range = match parse_period_range(periods.as_deref())? {
                                Some(r) => Some(r),
                                None => Some(default_sync_range(&ws, &cfg)?),
                            };
                            match cfg.connector {
                                ftern_connect::ConnectorKind::QuickBooks => {
                                    use ftern_connect::Connector;
                                    ftern_connect::QuickBooks::new().extract(&cfg, range.as_ref()).map_err(|e| e.to_string())?
                                }
                                ftern_connect::ConnectorKind::Xero => {
                                    use ftern_connect::Connector;
                                    ftern_connect::Xero::new().extract(&cfg, range.as_ref()).map_err(|e| e.to_string())?
                                }
                            }
                        }
                    };
                    let prop = ftern_connect::propose(&ws, &cfg, &snap);
                    println!("{}", serde_json::to_string_pretty(&prop.to_json()).unwrap_or_default());
                    true
                }
                ConnectCmd::Sync {
                    config,
                    snapshot,
                    save_snapshot,
                    periods,
                    dry_run,
                } => {
                    let mut ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    ws.actor = cli.actor.clone();
                    let cfg = ftern_connect::ConnectorConfig::load(std::path::Path::new(config)).map_err(|e| e.to_string())?;
                    let mut range = parse_period_range(periods.as_deref())?;
                    let mut snap = match snapshot {
                        Some(dir) => ftern_connect::Snapshot::read_dir(std::path::Path::new(dir)).map_err(|e| e.to_string())?,
                        None => {
                            ftern_connect::require_remote_allowed(&ws).map_err(|e| e.to_string())?;
                            if range.is_none() {
                                range = Some(default_sync_range(&ws, &cfg)?);
                            }
                            match cfg.connector {
                                ftern_connect::ConnectorKind::QuickBooks => {
                                    use ftern_connect::Connector;
                                    ftern_connect::QuickBooks::new().extract(&cfg, range.as_ref()).map_err(|e| e.to_string())?
                                }
                                ftern_connect::ConnectorKind::Xero => {
                                    use ftern_connect::Connector;
                                    ftern_connect::Xero::new().extract(&cfg, range.as_ref()).map_err(|e| e.to_string())?
                                }
                            }
                        }
                    };
                    if let Some(dir) = save_snapshot {
                        snap.write_dir(std::path::Path::new(dir)).map_err(|e| e.to_string())?;
                    }
                    let opts = ftern_connect::SyncOpts {
                        periods: range,
                        dry_run: *dry_run,
                    };
                    let rep = ftern_connect::sync_snapshot(&mut ws, &cfg, &snap, &opts).map_err(|e| e.to_string())?;
                    println!("{}", serde_json::to_string_pretty(&rep.to_json()).unwrap_or_default());
                    true
                }
                ConnectCmd::Status { name } => {
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    let st = ftern_connect::status(&ws, name.as_deref()).map_err(|e| e.to_string())?;
                    println!("{}", serde_json::to_string_pretty(&st).unwrap_or_default());
                    true
                }
            },
            Cmd::Verify => {
                let mut a = open(&cli)?;
                print_reply(&a.call("verify", &json!({})), cli.json)
            }
            Cmd::Export {
                what,
                target,
                to,
                versions,
                args,
            } => {
                let Some(to) = to else {
                    if target.is_some() {
                        return Err("an xlsx export needs --to <file.xlsx>".into());
                    }
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    let n = ws.store.export(what).map_err(|e| e.to_string())?;
                    println!("exported {n} tables to {what}");
                    return Ok(true);
                };
                let mut a = open(&cli)?;
                let path = std::path::Path::new(to);
                let arg = target.as_deref().ok_or_else(|| format!("ftern export {what} needs an argument"))?;
                let r = match what.as_str() {
                    "query" => ftern_xlsx::export::query(&a.ws, arg, versions, path),
                    "statement" => {
                        let args = parse_json(args.as_deref().unwrap_or("{}"))?;
                        ftern_xlsx::export::statement(&mut a.ws, arg, &args, path)
                    }
                    "template" => {
                        let v = versions.first().ok_or("a template needs --version")?;
                        ftern_xlsx::export::input_template(&a.ws, arg, v, path)
                    }
                    w => return Err(format!("export what? query, statement or template, not {w}")),
                };
                match r {
                    Ok(j) => {
                        println!("{}", serde_json::to_string_pretty(&j).unwrap_or_default());
                        true
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        false
                    }
                }
            }
            Cmd::Import { path, spec } => {
                let p = std::path::Path::new(path);
                if p.is_dir() {
                    let ws = Workspace::open(&cli.ws).map_err(|e| e.to_string())?;
                    ws.store.import(path).map_err(|e| e.to_string())?;
                    let mut ws = ws;
                    ws.reload().map_err(|e| e.to_string())?;
                    println!("imported {path} into {}", cli.ws);
                    return Ok(true);
                }
                let mut a = open(&cli)?;
                let r = match spec {
                    Some(s) => {
                        let text = std::fs::read_to_string(s).map_err(|e| format!("cannot read {s}: {e}"))?;
                        ftern_xlsx::import::Mapping::parse(&text).and_then(|m| ftern_xlsx::import::import(&mut a, p, &m))
                    }
                    None => ftern_xlsx::import::import_template(&mut a, p),
                };
                match r {
                    Ok(j) => {
                        println!("{}", serde_json::to_string_pretty(&j).unwrap_or_default());
                        true
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        for c in e.cells.iter().take(20) {
                            eprintln!("  {c}");
                        }
                        false
                    }
                }
            }
            Cmd::Conformance { corpus, backend } => {
                let mode = ftern::CalcBackend::parse(backend).ok_or_else(|| format!("unknown backend {backend}"))?;
                let calc = Some((mode, 0));
                let results = ftern_agent::conformance::run_corpus_with(std::path::Path::new(corpus), calc);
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
                a.read_only = a.read_only || *read_only;
                ftern_agent::mcp::serve_stdio(&mut a);
                true
            }
            Cmd::Serve {
                http,
                read_only,
                allow_remote,
                addin,
                ui,
            } => {
                let addr: std::net::SocketAddr = http.parse().map_err(|_| format!("--http needs host:port, not {http}"))?;
                let token = std::env::var("FTERN_SERVE_TOKEN").ok().filter(|t| !t.is_empty());
                let loopback = ftern_agent::http::check_bind(&addr, *allow_remote, token.as_deref())?;
                let tls = if *addin {
                    let cert = std::env::var("FTERN_ADDIN_TLS_CERT")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .ok_or("Excel requires HTTPS for --addin: set FTERN_ADDIN_TLS_CERT and FTERN_ADDIN_TLS_KEY (see addin/README.md)")?;
                    let key = std::env::var("FTERN_ADDIN_TLS_KEY")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .ok_or("Excel requires HTTPS for --addin: set FTERN_ADDIN_TLS_CERT and FTERN_ADDIN_TLS_KEY (see addin/README.md)")?;
                    Some(ftern_agent::http::load_tls_config(&cert, &key)?)
                } else {
                    None
                };
                let mut a = open(&cli)?;
                a.read_only = a.read_only || *read_only;
                let listener = std::net::TcpListener::bind(addr).map_err(|e| format!("cannot bind {addr}: {e}"))?;
                let bound = listener.local_addr().map_err(|e| e.to_string())?;
                let scheme = if tls.is_some() { "https" } else { "http" };
                eprintln!(
                    "ftern serving {} on {scheme}://{bound} ({}{}{}{})",
                    cli.ws,
                    if a.read_only { "read-only" } else { "read-write" },
                    if token.is_some() { ", token required" } else { "" },
                    if *addin { ", add-in at /addin/taskpane.html" } else { "" },
                    if *ui { ", UI kit at /ui/" } else { "" }
                );
                let cfg = ftern_agent::http::HttpConfig {
                    token,
                    loopback,
                    addin: *addin,
                    ui: *ui,
                };
                if let Some(tls_cfg) = tls {
                    ftern_agent::http::serve_tls(&mut a, listener, &cfg, tls_cfg);
                } else {
                    ftern_agent::http::serve(&mut a, listener, &cfg);
                }
                true
            }
            Cmd::ViewSchema => {
                println!("{}", serde_json::to_string_pretty(&ftern_agent::view::view_json_schema()).unwrap_or_default());
                true
            }
            Cmd::Lsp => return Ok(lsp::serve_stdio() == 0),
            Cmd::Bench { size, backend, min_rows } => {
                let mode = ftern::CalcBackend::parse(backend).ok_or_else(|| format!("unknown backend {backend}"))?;
                let r = bench::run(size, mode, min_rows.unwrap_or(ftern_engine::pushdown::DEFAULT_MIN_ROWS)).map_err(|e| e.to_string())?;
                println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
                true
            }
            Cmd::Stdlib { markdown } => {
                if *markdown {
                    print!("{}", ftern_lang::stdlib::markdown());
                } else {
                    for (_, group, sig, doc) in ftern_lang::stdlib::BUILTINS {
                        println!("{group:16} {sig}\n{:16} {doc}", "");
                    }
                }
                true
            }
            Cmd::Fn { action } => {
                let mut a = open(&cli)?;
                let need = |f: &Option<String>, s: &Option<String>| -> Result<String, String> {
                    fn_source(f, s)?.ok_or_else(|| "give a .tern file or --source".to_string())
                };
                match action {
                    FnCmd::List { builtins } => {
                        let r = a.call("function", &json!({"action": "list", "builtins": builtins}));
                        if cli.json || *builtins {
                            return Ok(print_reply(&r, true));
                        }
                        let lib = r.get("library").and_then(|l| l.as_array()).cloned().unwrap_or_default();
                        if lib.is_empty() {
                            println!("the function library is empty (built-ins: ftern stdlib)");
                        }
                        for f in lib {
                            println!("{}", cell_text(&f["signature"]));
                            let d = cell_text(&f["description"]);
                            if !d.is_empty() {
                                println!("    {d}");
                            }
                        }
                        r.get("ok") == Some(&J::Bool(true))
                    }
                    FnCmd::Check { file, source } => {
                        let src = need(file, source)?;
                        print_reply(&a.call("function", &json!({"action": "check", "source": src})), true)
                    }
                    FnCmd::Define { file, source, description } => {
                        let src = need(file, source)?;
                        let chk = a.call("function", &json!({"action": "check", "source": src}));
                        if chk.get("ok") != Some(&J::Bool(true)) {
                            return Ok(print_reply(&chk, true));
                        }
                        print_reply(
                            &a.call("function", &json!({"action": "define", "source": src, "description": description})),
                            cli.json,
                        )
                    }
                    FnCmd::Test { call, file, source, version } => {
                        let src = fn_source(file, source)?;
                        print_reply(
                            &a.call("function", &json!({"action": "test", "call": call, "source": src, "version": version})),
                            true,
                        )
                    }
                    FnCmd::Remove { name } => print_reply(&a.call("function", &json!({"action": "remove", "name": name})), cli.json),
                }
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

/// The default live sync range (every started period that is not hard-closed, plus the last
/// hard-closed one), printed so the user sees what is extracted.
fn default_sync_range(ws: &Workspace, cfg: &ftern_connect::ConnectorConfig) -> std::result::Result<(String, String), String> {
    let today = ftern_connect::today().map_err(|e| e.to_string())?;
    let r = ftern_connect::default_periods(ws, &cfg.book, today).map_err(|e| e.to_string())?;
    eprintln!("syncing periods {}..{} (default: open periods plus the last hard-closed one)", r.0, r.1);
    Ok(r)
}

fn parse_period_range(periods: Option<&str>) -> std::result::Result<Option<(String, String)>, String> {
    match periods {
        Some(r) => {
            let (a, b) = r.split_once("..").ok_or_else(|| format!("--periods must be FROM..TO, got {r}"))?;
            Ok(Some((a.to_string(), b.to_string())))
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_arg_keeps_decimals_and_large_ints_exact() {
        assert_eq!(parse_cli_arg_value("10000000000000000.01"), J::String("10000000000000000.01".into()));
        assert_eq!(parse_cli_arg_value("12.50"), J::String("12.50".into()));
        assert_eq!(parse_cli_arg_value("100000000000000000001"), J::String("100000000000000000001".into()));
        assert_eq!(parse_cli_arg_value("1e5"), J::String("1e5".into()));
        assert_eq!(parse_cli_arg_value("42"), json!(42));
        assert_eq!(parse_cli_arg_value("-7"), json!(-7));
        assert_eq!(parse_cli_arg_value("true"), J::Bool(true));
        assert_eq!(parse_cli_arg_value("null"), J::Null);
        assert_eq!(parse_cli_arg_value(r#"{"a":"1"}"#), json!({"a": "1"}));
        assert_eq!(parse_cli_arg_value("Budget"), J::String("Budget".into()));
    }
}

<p align="center">
  <img src="assets/ftern-logo.png" alt="ftern logo" width="128" height="128" />
</p>

<h1 align="center">ftern</h1>

<p align="center">
  <strong>An open, exact finance engine for FP&amp;A, three-statement planning, and AI agents.</strong><br/>
  <em>Pronounced "eff-tern": finance + tern.</em>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache_2.0-2563EB.svg?style=flat-square" alt="License: Apache-2.0" /></a>
  <img src="https://img.shields.io/badge/Rust-1.100%2B-0F172A.svg?style=flat-square&logo=rust" alt="Rust 1.100+" />
  <img src="https://img.shields.io/badge/Money-Exact_Decimal-10B981.svg?style=flat-square" alt="Exact Decimal" />
  <img src="https://img.shields.io/badge/Conformance-47%2F47_passing-10B981.svg?style=flat-square" alt="Conformance 47/47" />
  <img src="https://img.shields.io/badge/Surfaces-CLI_%C2%B7_MCP_%C2%B7_HTTP_%C2%B7_Excel-2563EB.svg?style=flat-square" alt="CLI, MCP, HTTP, Excel" />
  <img src="https://img.shields.io/badge/Bindings-Python_%C2%B7_Node_%C2%B7_WASM-0F172A.svg?style=flat-square" alt="Python, Node, WASM" />
</p>

---

**ftern** is a Rust-core FP&A engine backed by an embedded DuckDB workspace (`.ftern`). Every amount is an **exact decimal** (no floating-point arithmetic near money), and every operator either satisfies its published accounting identity (`identity_ok: true`) or fails loudly with a structured `FTERN_*` error and a fix hint — never a silent plug.

## What ftern Does

- **Exact Money & Dimensional Driver Models (`Tern`)** — Typed currencies (`money<USD>`), units (`quantity<seat>`), explicit aggregation, replication safety (never silently duplicates across dimensions), blank ≠ zero, and pure user/workspace KPI functions.
- **Double-Entry Ledger & Three-Statement Plans** — Load multi-year trial balances (`load-tb`), post balanced journals, run `plan_postings_v1` to turn driver forecasts into double-entry plan entries, and produce tying **Income Statement**, **Balance Sheet**, **Direct & Indirect Cash Flow**, and **Cash Forecast**.
- **27 Built-in Financial Operators** — Close, subledger tie-outs, ASC 606 revenue recognition, prepaid/accrual/depreciation schedules, variance explain, Price-Volume-Mix (PVM), waterfalls, rolling forecasts, direct/stepdown/reciprocal allocations, SaaS ARR bridges & cohort retention, headcount rosters, debt schedules, FX remeasurement/translation (CTA), and multi-entity consolidation.
- **Versions, Scenarios & Safe Writeback** — Inherited scenarios (`Budget`, `Fcst`, `Downside`, `Upside`), `set` / exact largest-remainder `spread` / `adjust` / `clear` / `breakback`, cell `hold`s, atomic batch writes, optimistic concurrency (`if_seq` → `FTERN_CONFLICT`), `dry_run` previews, and version locks.
- **Live Excel Add-in & `.xlsx` / Parquet I/O** — Thin Office.js add-in (`ftern serve --addin`) with 1-click Historical + Forecast Three Statements, a visual Pivot Builder (dates across columns, line items as rows), staged writeback, cell lineage `Explain`, and custom functions (`FTERN.VALUE`, `FTERN.QUERY`, `FTERN.STAMP`). Plus host-side Excel/CSV/Parquet export and import.
- **Agent-First & Auditable** — One audited `Agent::call(verb, args)` entrypoint shared by the CLI, **MCP** (`ftern mcp --read-only`), **HTTP** (`ftern serve`), Python, Node, and Excel. Append-only storage, SHA-256 hash-chained audit log (`ftern verify`), bi-temporal time travel (`--as-recorded`), and guarded read-only SQL.

---

## Quick Start

```sh
cargo build --release -p ftern-cli
B=./target/release/ftern

# 1. Start from a sector template (or write your own .tern model)
$B init --list
$B init mymodel --template saas
$B check mymodel
$B --ws plan.ftern load mymodel

# 2. Load actuals (trial balance CSV: period,account,balance)
$B --ws plan.ftern load-tb tb.csv --book mgmt

# 3. Edit forecast drivers (dry-run preview, then commit)
$B --ws plan.ftern write Seats --version Fcst --cell Product=Core --cell Time=@FY26.Q3 --value 900 --mode spread --dry-run
$B --ws plan.ftern write Seats --version Fcst --cell Product=Core --cell Time=@FY26.Q3 --value 900 --mode spread

# 4. Query, explain lineage, and run three-statement operators
$B --ws plan.ftern query "query Revenue by Product where Time in @FY26" --version Fcst
$B --ws plan.ftern explain Revenue --cell Product=Core --cell Time=2026-06 --version Fcst
$B --ws plan.ftern run plan_postings_v1 --arg version=Fcst --arg book=mgmt
$B --ws plan.ftern run income_statement_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12 --arg version=Fcst
$B --ws plan.ftern run balance_sheet_v1 --arg book=mgmt --arg period=2026-12 --arg version=Fcst
$B --ws plan.ftern run cash_flow_indirect_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12 --arg version=Fcst --arg strict=true

# 5. Governance, time travel, and audit verification
$B --ws plan.ftern lock Budget
$B --ws plan.ftern --as-recorded 2026-11-21T10:00:00Z query "query Revenue by Product" --version Fcst
$B --ws plan.ftern verify
```

A guided end-to-end walkthrough notebook is in [`notebooks/ftern_cli_demo.ipynb`](notebooks/ftern_cli_demo.ipynb).

---

## The Tern Language in One Screen

```tern
input Volume: quantity<pc> over [Product, Time] default 2000 pc
input Price: money<USD>/pc over [Product] default 85 USD/pc
measure Revenue: money<USD> over [Product, Time] = Volume * Price
measure Collections: money<USD> over [Time] = collections_dso(sum(Revenue over Product), 45, 0 USD)

fn unit_cost(cost: money<C>, units: quantity<pc>) -> money<C>/pc = safe_div(cost, units, else: blank)
metric CostPerUnit = unit_cost(sum(Materials over Product), sum(Volume over Product))

post Revenue dr TradeReceivables cr ProductRevenue dims [Product]
```

- **Types carry currency & unit:** adding USD to EUR or multiplying `money * money` is refused at compile time.
- **Explicit shapes:** an amount is never silently broadcast across a dimension it lacks; aggregate explicitly with `sum(x over Dim)`.
- **Classes:** flows add over time, stocks take their closing value, and intensive values (prices, ratios) never add.
- **Pure functions:** live in `.tern` files or the workspace function library (`ftern fn define`, `ftern fn test`, `ftern fn list`); see built-ins with `ftern stdlib`.

---

## Excel Add-in & Spreadsheet Interop

### Live Excel Add-in (`ftern serve --addin`)

Serve the embedded Office.js add-in and agent verbs over same-origin loopback HTTPS (requires a locally trusted TLS cert via `mkcert` or `office-addin-dev-certs`; see [`addin/README.md`](addin/README.md)):

```sh
export FTERN_ADDIN_TLS_CERT=./localhost.pem
export FTERN_ADDIN_TLS_KEY=./localhost-key.pem
ftern --ws plan.ftern serve --http 127.0.0.1:7471 --addin
```

Sideload [`addin/manifest.xml`](addin/manifest.xml) in Excel (Mac, Windows, Excel for the Web, or M365 Admin Center) to access:
- **Statements tab:** 1-click Historical + Forecast P&L, Balance Sheet, and Cash Flow (dates across columns, line items as rows, `identity_ok` verified).
- **Pivot tab:** Visual PivotTable-style builder over every model measure, metric, and input — no manual query typing required.
- **Plan tab:** Staged writeback with `dry_run` preview, atomic batch commit, and `FTERN_CONFLICT` refresh-and-replay.
- **Inspect tab:** Active-cell `Explain` lineage tree, drill-down, and Refresh All + `_ftern_pack_stamp`.
- **Custom Functions:** `=FTERN.VALUE(...)`, `=FTERN.QUERY(...)`, and `=FTERN.STAMP()`.

### Host-Side Excel, CSV & Parquet Export / Import

```sh
ftern --ws plan.ftern export statement income_statement_v1 --args '{"book":"mgmt","from":"2026-01","to":"2026-12","version":"Budget"}' --to is.xlsx
ftern --ws plan.ftern export query "query Revenue by Product" --version Budget --to revenue.xlsx
ftern --ws plan.ftern export template Seats --version Budget --to seats.xlsx
ftern --ws plan.ftern import seats.xlsx                       # round-trip input template
ftern --ws plan.ftern import prices.xlsx --spec prices.toml   # arbitrary sheet via TOML mapping
ftern --ws plan.ftern export ./parquet_backup                 # export all canonical tables as Parquet
```

---

## AI Agents, MCP, HTTP & Language Bindings

Every surface calls the exact same `Agent::call(verb, args)` interface, with identical read-only and SQL guardrails:

| Surface | Usage |
|---|---|
| **MCP (AI Assistants)** | `ftern --ws plan.ftern mcp --read-only` |
| **JSON over HTTP(S)** | `ftern --ws plan.ftern serve --http 127.0.0.1:7470 --read-only` (loopback default; `--allow-remote` requires `FTERN_SERVE_TOKEN`) |
| **Python** (`crates/ftern-py`) | `cd crates/ftern-py && maturin develop` — returns exact `Decimal` amounts and pandas frames |
| **Node** (`crates/ftern-node`) | `cargo build --release -p ftern-node` — exact string/decimal `Money` values |
| **WebAssembly** (`crates/ftern-wasm`) | `cargo build -p ftern-wasm --target wasm32-unknown-unknown --release` — Tern compiler + in-memory engine in the browser |
| **Rust** (`crates/ftern`) | Embed `ftern::Workspace` directly in Rust applications |
| **Editor Tooling** (`tooling/`) | `ftern lsp` (diagnostics, hover, completion), `ftern fmt`, Tree-sitter & TextMate grammars |

---

## Sector Templates

`ftern init --list` includes 8 complete three-statement starter models in [`examples/`](examples/): **SaaS**, **Retail**, **Manufacturing**, **Professional Services**, **Real Estate**, **Lending**, **Healthcare**, and **Energy**. Each includes a chart of accounts, drivers, posting rules, an income statement, and sector KPI functions, and is tested to tie through the balance sheet and cash flow.

---

## Development, Testing & Security

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo run -p ftern-cli -- conformance       # 47/47 conformance cases
node --test addin/test.mjs                  # Excel add-in unit & security tests
python3 scripts/install_tools.py            # once: install pinned security tools
python3 scripts/security_scan.py            # cargo-deny, cooldown, gitleaks, code baseline
```

- **Security:** See [`SECURITY.md`](SECURITY.md) for the trust model, guarded SQL, append-only audit chain, and vulnerability reporting.
- **License:** Apache-2.0 (see [`LICENSE`](LICENSE)). ftern is independent of the DuckDB Foundation; DuckDB is a trademark of the DuckDB Foundation.

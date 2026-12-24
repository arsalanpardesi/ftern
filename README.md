<p align="center">
  <img src="assets/ftern-logo.png" alt="ftern logo" width="128" height="128" />
</p>

<h1 align="center">ftern</h1>

<p align="center">
  <strong>An open, exact finance engine for FP&amp;A, three-statement planning, and AI agents.</strong><br/>
  <em>Pronounced "eff-tern": finance + tern.</em>
</p>

<p align="center">
  <a href="LICENSE"><img src="assets/badges/license.svg" alt="License: Apache-2.0" /></a>
  <img src="assets/badges/rust.svg" alt="Rust 1.100+" />
  <img src="assets/badges/money.svg" alt="Money: Exact Decimal" />
  <img src="assets/badges/conformance.svg" alt="Conformance: 56/56 passing" />
  <img src="assets/badges/surfaces.svg" alt="Surfaces: CLI, MCP, HTTP, Excel, UI Kit" />
  <img src="assets/badges/bindings.svg" alt="Bindings: Python, Node, WASM" />
</p>

---

**Driver models, ledger, three statements, FX and consolidation. Every number exact, every result proven, every change on the record.**

ftern is the open finance engine for FP&A. You write driver models in **Tern**, a small typed language for money, units and dimensions. ftern turns them into budgets, forecasts and scenarios that post to a real double-entry ledger. The output is an income statement, a balance sheet and a cash flow that tie. Every amount is an exact decimal with its currency. Every operator either satisfies its published accounting identity or fails with an `FTERN_*` error that says why. There is never a plug.

The same engine runs wherever your plan lives: the command line, Excel (as a live add-in), a Python notebook, a Node service, the browser (through WebAssembly), or an AI agent over MCP or HTTP. A workspace is one file, an embedded DuckDB database. There is no server to run and no vendor to call. The Node and WebAssembly bindings build from source today, and npm packages will follow in a later release.

It ships with 29 financial operators. They cover close and subledger tie-outs, ASC 606 revenue recognition, sensitivity grids and tornado rankings, automated close and plan review packs, price-volume-mix, allocations, SaaS ARR bridges, debt schedules, FX translation and multi-entity consolidation. It also has versions, structured diffs, and scenarios with safe writeback, and 8 sector templates to start from, or you can add your own. Inputs, journals and runs are append-only and recorded in a hash-chained audit log. You can trace any cell back to its source and see the plan exactly as it stood on any date.

## What's New in v0.2.0

See the [v0.2.0 release notes](https://github.com/arsalanpardesi/ftern/releases/tag/v0.2.0) for full details and prebuilt platform binaries.

- **Production/Stable Release & Verified Headless UI Components (`ui/` / `ftern serve --ui`)** — Graduated from Alpha to **Production/Stable** on PyPI. Zero-dependency `<ftern-*>` web components (18 custom elements including `<ftern-statement>`, `<ftern-query-grid>`, `<ftern-kpi>`, `<ftern-waterfall>`, `<ftern-timeseries>`, `<ftern-scenario-compare>`, `<ftern-lineage>`, `<ftern-run>`, `<ftern-runs>`, `<ftern-periods>`, `<ftern-audit>`, `<ftern-stamp>`, param pickers, `<ftern-input-grid>`, `<ftern-driver>`, and `<ftern-view>`), thin React peer wrapper (`ftern-ui-react.js`), declarative script-free JSON view specs validated by `view_check` (`ftern view-schema`), 2dp half-even `BigInt` display formatting with exact hover/copy citations and strict waterfall tie checks, failures-first banners, preview-then-confirm planning writeback (`if_seq` / `FTERN_CONFLICT`), `--read-only` propagation across `tools` and `view_check`, three new typed read verbs (`runs`, `periods`, `audit`), `serveConnection` / `wasmConnection` / `mcpAppConnection`, and self-contained MCP Apps rendering (`ui://ftern/view`, `ftern_view`).
- **QuickBooks Online → Verified CPM Workbench ([`notebooks/ui/`](notebooks/ui/))** — Full 7-module Anaplan-style CPM workbench built directly on `/ui/ftern-ui.js` and `ftern connect`: Executive Dashboard, 12-month Planning Sheet (holds, top-down spread, goal-seek breakback, dry-run preview & `if_seq` commit), Assumptions & Scenarios (`sensitivity_v1`, `diff`, scenario branching & locking), Three Statements (`identity_ok = true`), QBO Actuals & Close Calendar, Audit & Guardrails Lab, and an interactive Build Your Own developer guide.
- **Exact-Decimal JSON Write Hardening** — Refuses inexact fractional, scientific-notation, and >64-bit JSON numbers on write verbs (`FTERN_TYPE`) and preserves exact decimal precision in CLI `--arg`.
- **Host-Only ERP Connectors (`ftern-connect` / `ftern connect`)** — Crates.io crate and CLI subcommands for **QuickBooks Online** and **Xero** over OAuth 2.0 loopback (`http://localhost:<port>/callback`), gated behind `allow_remote_sources`, with immutable SHA-256 snapshots, three-way exact tie-outs, FX rates, QBO segments, and Xero tracking categories & granular scopes.
- **FP&A Analysis Verbs (`sensitivity_v1`, `diff`, `review_v1`) & Hybrid Engine Default** — 29 built-in checked operators, `calc_backend = "auto"` default (all 56/56 conformance cases pass identically across `native`, `auto`, and `shadow`), zero-copy `query_polars()` / `query_arrow()` / `import_arrow()` with exact `Decimal128`, and upgraded live Excel Add-in (`ftern serve --addin`).
- **Worked ERP → CPM Examples** — Standalone PyPI-first live sandbox notebooks ([`quickbooks_sandbox.ipynb`](notebooks/erp-connectors/quickbooks_sandbox.ipynb), [`xero_sandbox.ipynb`](notebooks/erp-connectors/xero_sandbox.ipynb)), the [Generative FP&A Studio](notebooks/erp-connectors/studio/), and the live [QBO CPM Workbench](notebooks/ui/).

## Why it matters

Finance teams make their biggest decisions from plans built on weak foundations. A spreadsheet balances because someone added a plug. Floating-point totals drift by a cent. A forecast changes, and nobody can say who changed it or why. The logic sits in a 40-tab workbook or a closed planning suite, where you can't diff it, test it or review it.

AI raises the stakes. An agent that edits a workbook or writes SQL against a ledger can produce numbers that look right but aren't, and nothing stops it.

ftern builds the guarantees into the engine:
- If the balance sheet doesn't balance, you get an error instead of a report.
- Models are plain text, so they go through review and CI like any other code.
- Agents work through one audited entry point, with typed verbs, read-only modes and guarded SQL. They can do only what a person could do, and everything they do is recorded.

## What are you building?

- **An FP&A agent.** `ftern mcp --read-only` gives any MCP client a typed, audited view of your plan. The agent can answer variance questions with numbers it cannot invent.
- **A three-statement plan.** Start from a template, load trial balances, edit drivers, and get statements that tie. Then branch into `Budget`, `Fcst`, `Downside` and `Upside` scenarios.
- **Your own planning product.** Embed the engine from Rust, Python, Node or the browser, and build the interface you want on exact, auditable foundations.
- **Close and revenue workflows.** Subledger tie-outs, accrual, prepaid and depreciation schedules, and ASC 606 schedules run as operators that prove their own totals.
- **A live Excel model.** Keep Excel as the grid. `ftern serve --addin` feeds it historical and forecast statements, pivots and cell lineage, and writes changes back after a preview. The repo includes a starter add-in you can build on.

## Documentation

The [guide](guide/) covers each feature in depth:
- [getting started](guide/getting-started.md) and [the Tern language](guide/tern-language.md);
- [planning](guide/planning.md), [ledger and statements](guide/ledger-and-statements.md) and [operators](guide/operators.md);
- [templates](guide/templates.md), [Excel and files](guide/excel.md), [UI components and MCP Apps](guide/ui.md), [ERP connectors](guide/connectors.md), and [agents, MCP and HTTP](guide/agents.md);
- [bindings](guide/bindings.md), [audit and time travel](guide/audit.md), [errors](guide/errors.md), the [function reference](guide/functions.md) and the [CLI reference](guide/cli.md).

## Features

- **Exact Money & Dimensional Driver Models (`Tern`)** — Typed currencies (`money<USD>`), units (`quantity<seat>`), explicit aggregation, replication safety (never silently duplicates across dimensions), blank ≠ zero, and pure user/workspace KPI functions. Runs on a hybrid engine by default (`calc_backend = auto`): small nodes stay native in Rust while large eligible nodes push down to DuckDB with exact decimal arithmetic.
- **Double-Entry Ledger & Three-Statement Plans** — Load multi-year trial balances (`load-tb`), post balanced journals, run `plan_postings_v1` to turn driver forecasts into double-entry plan entries, and produce tying **Income Statement**, **Balance Sheet**, **Direct & Indirect Cash Flow**, and **Cash Forecast**.
- **29 Built-in Financial Operators** — Close, subledger tie-outs, ASC 606 revenue recognition, prepaid/accrual/depreciation schedules, variance explain, Price-Volume-Mix (PVM), waterfalls, 1D/2D sensitivity grids & tornado rankings (`sensitivity_v1`), automated close & plan health review (`review_v1`), rolling forecasts, direct/stepdown/reciprocal allocations, SaaS ARR bridges & cohort retention, headcount rosters, debt schedules, FX remeasurement/translation (CTA), and multi-entity consolidation.
- **Versions, Scenarios, Diff & Safe Writeback** — Inherited scenarios (`Budget`, `Fcst`, `Downside`, `Upside`), structured version & time-travel `diff`, `set` / exact largest-remainder `spread` / `adjust` / `clear` / `breakback`, cell `hold`s, atomic batch writes, optimistic concurrency (`if_seq` → `FTERN_CONFLICT`), `dry_run` previews, and version locks.
- **Host-Only ERP Connectors (`ftern-connect`)** — Pull actuals and reference data from **QuickBooks Online** and **Xero** (`ftern connect`) over OAuth 2.0 loopback through immutable SHA-256 snapshots, three-way exact tie-outs against ERP control totals, FX rates, segments/tracking categories, idempotent re-syncs, and append-only period reloads. Gated behind `allow_remote_sources` and never reachable by agents.
- **Live Excel Add-in, `.xlsx` / Parquet & Zero-Copy Arrow I/O** — Thin Office.js add-in (`ftern serve --addin`) with 1-click Historical + Forecast 3-Statement Pack, a visual Pivot Builder (dates across columns, line items as rows), Analyze tab (Sensitivity, Diff, Review), active-cell auto-staging, cell holds, breakback, scenario switching, interactive lineage tree, native charts, and custom functions (`FTERN.VALUE`, `FTERN.QUERY`, `FTERN.STAMP`). Plus host-side Excel/CSV/Parquet import/export and zero-copy Arrow / Polars interchange with exact `Decimal128` columns.
- **Verified Headless UI Components & MCP Apps** — Zero-dependency `<ftern-*>` web components and thin React wrapper (`ui/`), declarative script-free JSON view specs checked by `view_check` (`ftern view-schema`), `ftern serve --ui` with strict CSP, exact `BigInt` formatting and chart tie checks, failures-first display, preview-then-confirm planning writeback, `serveConnection` / `wasmConnection` / `mcpAppConnection`, and self-contained MCP Apps rendering (`ui://ftern/view`, `ftern_view`).
- **Agent-First & Auditable** — One audited `Agent::call(verb, args)` entrypoint shared by the CLI, **MCP** (`ftern mcp --read-only`), **HTTP** (`ftern serve`), the UI kit, Python, Node, and Excel. Append-only storage, SHA-256 hash-chained audit log (`ftern verify`), typed `runs` / `periods` / `audit` read verbs, bi-temporal time travel (`--as-recorded`), and guarded read-only SQL.

---

## Install

```sh
cargo install ftern-cli --locked   # the `ftern` CLI (or download a prebuilt binary from GitHub Releases)
pip install ftern                  # Python (or with uv: `uv add ftern`, or `uv pip install ftern`)
cargo add ftern                    # Rust library (plus `cargo add ftern-connect` for host-only ERP connectors)
```

## Quick Start

From a clone of this repository:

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

Guided walkthrough notebooks and live demos are in [`notebooks/`](notebooks/): a full end-to-end trial-balance FP&A walkthrough, a CLI tour from a public 10-K, a three-statement SaaS plan, ASC 606 revenue recognition, price-volume-mix, SaaS ARR and retention, standalone PyPI-first QuickBooks Online and Xero sandbox notebooks ([`quickbooks_sandbox.ipynb`](notebooks/erp-connectors/quickbooks_sandbox.ipynb), [`xero_sandbox.ipynb`](notebooks/erp-connectors/xero_sandbox.ipynb)), a reference agent-built interactive CPM UI ([`notebooks/erp-connectors/studio/`](notebooks/erp-connectors/studio/)), and the live [QBO CPM Workbench](notebooks/ui/) built on `/ui/ftern-ui.js`.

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
- **Statements tab:** 1-click 3-Statement Pack and Historical + Forecast P&L, Balance Sheet, and Cash Flow (dates across columns, line items as rows, `identity_ok` verified).
- **Pivot tab:** Visual PivotTable-style builder over every model measure, metric, and input — no manual query typing required.
- **Plan tab:** Active-cell auto-staging, cell holds, top-down breakback, scenario switching, staged writeback with `dry_run` preview, atomic batch commit, and `FTERN_CONFLICT` refresh-and-replay.
- **Analyze tab:** Built-in Sensitivity grids & tornado rankings, structured version `Diff`, and one-shot `Review` close/plan health packs.
- **Inspect tab:** Active-cell interactive `Explain` lineage tree, native chart insertion, drill-down, and Refresh All + `_ftern_pack_stamp`.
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
| **MCP (AI Assistants)** | `ftern --ws plan.ftern mcp --read-only`. Every tool carries its argument schema and a worked example; `ftern_run` lists all 29 operators; `ftern_view` + `ui://ftern/view` render verified MCP Apps inline |
| **JSON over HTTP(S)** | `ftern --ws plan.ftern serve --http 127.0.0.1:7470 --read-only` (add `--ui` for the embedded UI view kit at `/ui/`, or `--addin` for the Excel add-in; `--allow-remote` requires `FTERN_SERVE_TOKEN`) |
| **Python** (`crates/ftern-py`) | `pip install ftern` or `uv add ftern` (or `cd crates/ftern-py && maturin develop` from a clone). Exact `Decimal` amounts, pandas frames, and zero-copy Arrow / Polars interchange (`Decimal128`) |
| **Node** (`crates/ftern-node`) | Development build from a clone (not on npm yet): see [Node binding](#node-binding-development-build) below. Exact string/decimal `Money` values |
| **WebAssembly** (`crates/ftern-wasm`) | `cargo build -p ftern-wasm --target wasm32-unknown-unknown --release` — Tern compiler + in-memory engine in the browser |
| **Rust** (`crates/ftern`) | Embed `ftern::Workspace` directly in Rust applications |
| **Editor Tooling** (`tooling/`) | `ftern lsp` (diagnostics, hover, completion), `ftern fmt`, Tree-sitter & TextMate grammars |

### Node binding (development build)

The Node binding is not published to npm yet. Build it from a clone; it needs Node 18 or
later and the Rust toolchain:

```sh
cargo build --release -p ftern-node
# Copy the built library next to index.js as ftern.node (the file name differs by OS):
cp target/release/libftern_node.dylib crates/ftern-node/js/ftern.node   # macOS
cp target/release/libftern_node.so    crates/ftern-node/js/ftern.node   # Linux
copy target\release\ftern_node.dll    crates\ftern-node\js\ftern.node    # Windows
cd crates/ftern-node/js && npm test                                     # the binding's tests
```

```js
const ftern = require('./crates/ftern-node/js');   // or `npm install ./crates/ftern-node/js` in your project

(async () => {
  await ftern.init('model', 'retail');
  const ws = await ftern.open('plan.ftern');
  await ws.loadModel('model');
  const r = await ws.query('query sum(Sales over Region, Category) as S where Time = @2026-01', { versions: ['Budget'] });
  console.log(String(r.rows[0].S));                  // e.g. "7200000 USD", an exact ftern.Money
})();
```

Every method returns a promise. Amounts are `ftern.Money` / `ftern.Quantity` holding the exact
decimal as a string; a fractional JS number passed as input is refused. To load the library
from somewhere else, set `FTERN_NATIVE` to its path.

---

## Templates

`ftern init --list` lists the 8 built-in three-statement starter models in [`examples/`](examples/): **SaaS**, **Retail**, **Manufacturing**, **Professional Services**, **Real Estate**, **Lending**, **Healthcare** and **Energy**. Each one has a chart of accounts, drivers, posting rules, an income statement and sector KPI functions. Each is tested to tie through the balance sheet and the cash flow.

You can turn any model directory into a reusable template:

```sh
ftern template add house ./my_model --description "Our retail house model" --test
ftern template list                         # built-in and library templates
ftern init q3_plan --template house         # new model from your template
ftern init q3_plan --template ../shared/tpl # or straight from a directory
ftern template test house                   # load, evaluate, run the tie test
ftern template remove house
```

Library templates live in `$FTERN_TEMPLATES`, or `~/.config/ftern/templates` if that is not set. You can also keep templates in a git repository and point `FTERN_TEMPLATES` at it.

A template can include a `template.toml` with a description and an optional three-statement tie test:

```toml
description = "Our retail house model"
[test]
version = "Budget"
book = "mgmt"
from = "2026-01"
to = "2026-12"
```

Only `.tern`, `.csv`, `.md`, `.json` and `.toml` files are copied, so workspaces and other files stay behind. A model must type-check before it can be added or instantiated, and symbolic links are refused. Agents cannot reach templates. Python (`ftern.add_template`, `ftern.test_template`, …) and Node (`addTemplate`, `testTemplate`, …) expose the same features. The full rules are in the [templates guide](guide/templates.md).

---

## Development, Testing & Security

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
cargo run -p ftern-cli -- conformance       # 56/56 conformance cases
node --test addin/test.mjs                  # Excel add-in unit & security tests
node --test ui/test.mjs                     # UI components unit & security tests
node ui/e2e.mjs                             # UI components live serve --ui end-to-end tests
python3 scripts/install_tools.py            # once: install pinned security tools
python3 scripts/security_scan.py            # cargo-deny, cooldown, gitleaks, code baseline
```

- **Security:** See [`SECURITY.md`](SECURITY.md) for the trust model, guarded SQL, append-only audit chain, and vulnerability reporting.
- **Contributing:** See [`CONTRIBUTING.md`](CONTRIBUTING.md).
- **License:** Apache-2.0 (see [`LICENSE`](LICENSE)). ftern is independent of the DuckDB Foundation; DuckDB is a trademark of the DuckDB Foundation.

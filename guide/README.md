# ftern guide

This guide covers what ftern does and how to use it. Each page is about one
feature. For a short overview, see the [project README](../README.md).

| Page | What it covers |
|---|---|
| [Getting started](getting-started.md) | Install, create a model from a template, load it, query it |
| [The Tern language](tern-language.md) | Models, types, dimensions, inputs, measures, metrics, checks, functions, queries |
| [Function reference](functions.md) | Every built-in function (generated) |
| [Planning](planning.md) | Versions and scenarios, writing inputs, spreads, holds, breakback, locks |
| [Ledger and statements](ledger-and-statements.md) | Journals, trial balances, close, three-statement plans, cash |
| [Operators](operators.md) | The 29 built-in operators and their identities (generated) |
| [Templates](templates.md) | Built-in templates, your own template library, template tests |
| [Excel and files](excel.md) | The live Excel add-in, and xlsx, CSV and Parquet import and export |
| [UI components and MCP Apps](ui.md) | Headless web components, declarative view specs (`view_check`), `ftern serve --ui`, and MCP Apps (`ui://ftern/view`) |
| [ERP connectors](connectors.md) | Host-only QuickBooks Online and Xero syncs, immutable snapshots, and tie-outs |
| [Agents, MCP and HTTP](agents.md) | The agent verbs, MCP, JSON over HTTP, and what agents can and cannot do |
| [Python, Node, browser and Rust](bindings.md) | Using ftern from code |
| [Audit, lineage and time travel](audit.md) | Explain, the audit chain, `verify`, `--as-recorded`, guarded SQL |
| [Errors](errors.md) | The error envelope and every `FTERN_*` code |
| [CLI reference](cli.md) | Every `ftern` command |

## Core ideas

- **Exact money.** Every amount is an exact decimal with a currency or unit.
  No floating point is used near money.
- **Identity or error.** Every operator checks a published identity: debits
  equal credits, the balance sheet balances, cash ties. A result either
  satisfies it or fails with an `FTERN_*` error. ftern never adds a plug.
- **Blank is not zero.** A missing value stays blank unless the model declares
  a default.
- **Append-only.** Inputs, journals, runs and lineage are never overwritten. A
  correction is a new row, and every write is in a hash-chained audit log.
- **One workspace file.** A workspace (`.ftern`) is a single DuckDB file that
  holds the model, inputs, versions, the ledger and every run.
- **One entry point.** The CLI, MCP, HTTP, Excel and the bindings all call the
  same audited verbs, so they all behave the same.

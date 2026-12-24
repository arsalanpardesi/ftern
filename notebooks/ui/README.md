# QuickBooks Online → Verified CPM Workbench (`notebooks/ui/`)

A real, Anaplan-style Corporate Performance Management (CPM) workbench built directly on ftern's QuickBooks Online connector (`ftern-connect`), audited agent verbs, and the zero-dependency `<ftern-*>` web components kit (`ui/`), with 2-decimal-place (2dp) display formatting and a built-in **Build Your Own** developer guide.

## What's included

| File | Purpose |
|---|---|
| `serve_demo.mjs` | Opens your live QuickBooks Online sandbox workspace (`--ws /tmp/ftern_qbo_sandbox/qbo_sandbox.ftern` if present) or seeds a 3-way tied QuickBooks Online sandbox workspace (`Actual` Sep–Nov 2026 + stitched `Fcst` + FY27 `Budget`, `Upside`, `Downside`), starts `ftern serve --ui`, and serves this CPM workbench on `http://127.0.0.1:7480/`. |
| `index.html`, `styles.css`, `app.js` | Anaplan-inspired CPM workspace with a left module sidebar, global Point-of-View (POV) toolbar (Version, Compare, Scale Units/K/M, Sign style, Re-post Plan, Light/Dark mode), slide-over Lineage Inspector, and 7 modules: **Executive Dashboard**, **Planning Sheet** (12-month matrix with inline edits, Hold locks, Top-Down Spread, Goal-Seek Breakback, dry-run Preview & Commit), **Assumptions & Scenarios** (global FY27 drivers, `+ Create Scenario`, `Lock Version`, `sensitivity_v1`, `diff`), **Three Statements**, **QBO Actuals & Close**, **Audit & Guardrails**, and **Build Your Own**. |
| `views/*.view.json` | Four QBO-backed declarative `ftern_view: "1"` specs validated by `view_check`. |
| `test_mcp_client.mjs` | Real MCP JSON-RPC 2.0 stdio client test against `ftern mcp` (read-write & `--read-only`). |
| `test_browser.mjs` | Real headless Google Chrome DevTools Protocol E2E test verifying every CPM module, 2dp formatting, Lineage Inspector, Planning Sheet edit/preview/commit/breakback, Scenario creation, Statements `Identity OK`, QBO Actuals, Guardrails refusals, Build Your Own live buttons, and 0 console/CSP errors. |

## Launch the CPM Workbench

Requires `ftern>=0.2.0` on your `PATH` (from [GitHub Releases](https://github.com/arsalanpardesi/ftern/releases/latest) or `cargo install ftern-cli --version 0.2.0 --locked`), or a local `cargo build -p ftern-cli`:

```sh
node notebooks/ui/serve_demo.mjs
# Open http://127.0.0.1:7480/

# Or connect directly to your own synced QuickBooks Online sandbox workspace:
node notebooks/ui/serve_demo.mjs --ws /tmp/ftern_qbo_sandbox/qbo_sandbox.ftern

# Or launch in read-only executive viewer mode:
node notebooks/ui/serve_demo.mjs --read-only
```

## Run automated tests

```sh
node notebooks/ui/test_mcp_client.mjs   # Live MCP stdio client + view specs
node notebooks/ui/test_browser.mjs      # Real headless Chrome E2E across all 7 modules
```

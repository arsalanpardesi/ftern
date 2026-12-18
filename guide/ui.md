# UI components and MCP Apps

ftern is headless: it ships no hosted application, but it includes a zero-dependency **verified view kit** so developers and AI agents can render ftern statements, grids, charts, lineage and planning inputs without losing exactness or accounting guarantees.

## Serving the UI kit

```sh
ftern --ws plan.ftern serve --http 127.0.0.1:7470 --ui
```

`--ui` adds static `GET`-only routes under `/ui/*` (`/ui/`, `/ui/ftern-ui.js`, `/ui/ftern-ui-react.js`, `/ui/ftern-view.schema.json`, `/ui/mcp-app.html`) with a strict Content Security Policy (`default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'none'`). It grants no privileges beyond the standard agent verbs, and works with `--read-only`.

## Declarative view specs and `view_check`

A view is a plain JSON document (`ftern_view: "1"`) containing no code, markup, CSS, or URLs. Validate any view spec before rendering with the `view_check` verb:

```json
{
  "ftern_view": "1",
  "title": "Revenue review",
  "params": [
    {"name": "version", "kind": "version", "default": "Fcst"},
    {"name": "compare", "kind": "version", "default": "Budget"},
    {"name": "periods", "kind": "period_range", "default": ["2026-01", "2026-06"]}
  ],
  "layout": [
    ["kpi_rev", "bridge"],
    ["grid"]
  ],
  "components": {
    "kpi_rev": {"type": "kpi", "bind": {"verb": "query", "args": {"query": "query Revenue where Time = $periods", "versions": ["$version", "$compare"]}}},
    "bridge":  {"type": "waterfall", "bind": {"verb": "run", "args": {"operator": "variance_explain_v1", "measure": "Revenue", "left": "$version", "right": "$compare", "dim": "Product"}}},
    "grid":    {"type": "query_grid", "bind": {"verb": "query", "args": {"query": "query Revenue by Product, Time", "versions": ["$version"]}}, "drill": true}
  }
}
```

- Print the canonical JSON Schema with `ftern view-schema`.
- Unknown fields fail loudly. `sql`, `model_apply`, `data`, `version`, `post`, `function`, and host-only features (connectors, templates, Excel/CSV import and export, settings) are not bindable.
- Parameters (`version`, `period`, `period_range`, `member`, `enum`, `boolean`) substitute structurally into JSON arguments and only as validated period literals or escaped string literals inside Tern queries.

## Component catalog

### Display components (read verbs only)

| Element | Binds | Purpose |
|---|---|---|
| `<ftern-statement>` | `run` (statement operators) | Income statement, balance sheet, cash flow, or trial balance with subtotal shading and format flags |
| `<ftern-query-grid>` | `query` | Sortable query grid with exact decimal sorting and optional drill-down |
| `<ftern-kpi>` | `query` | KPI value, comparison version, and `favorable_variance` status |
| `<ftern-waterfall>` | `run` (bridge operators) | Bridge chart with exact `BigInt` tie verification |
| `<ftern-timeseries>` | `query` | Time series chart that distinguishes actuals from forecast |
| `<ftern-scenario-compare>` | `query` | Side-by-side version comparison |
| `<ftern-lineage>` | `explain` | Expandable ARIA lineage tree |
| `<ftern-run>` | `detail` / `runs` | Run detail rows |
| `<ftern-runs>` | `runs` | Recorded operator runs, newest first |
| `<ftern-periods>` | `periods` | Calendar periods and per-book close status |
| `<ftern-audit>` | `audit` | Audit timeline and chain verification badge |
| `<ftern-stamp>` | `head` | Model hash, audit sequence, version, and refresh time |

Controls (`<ftern-version-picker>`, `<ftern-period-picker>`, `<ftern-member-picker>`) update view parameters only.

### Planning write components

`<ftern-input-grid>` and `<ftern-driver>` hold edits as raw typed text strings (never converted to JS floats), preview changes with `dry_run: true`, and require an explicit user click and confirmation before committing with `if_seq` optimistic concurrency (`FTERN_CONFLICT` refresh-and-replay), spread on totals, and cell holds. Under `--read-only` or on locked/actual versions they render read-only.

## Display and security guarantees

1. **No client arithmetic on amounts:** formatting, scaling, half-even rounding, sorting, and chart tie checks use strings and `BigInt`.
2. **Tie rule:** `<ftern-waterfall>` verifies that plotted parts equal the engine total; a mismatch renders an error instead of a chart.
3. **Failures first:** identity failures (`identity_ok: false`), breaks (`status: "break"`), and unverified sources (`confidence_min < 1`) render before data.
4. **Blank is not zero:** blanks render distinctly (`∅`), never as `0` or `-`.
5. **Content is data:** all data text is inserted with `textContent` (never `innerHTML`), and URLs in data are never linked.

## Connections, React, and MCP Apps

- **HTTP:** `serveConnection(baseUrl, token?)` calls `POST /call/<verb>` (bearer token held in memory only).
- **WebAssembly:** `wasmConnection(model)` adapts an in-memory `@ftern/wasm` `Model` with no server.
- **React:** `createFternReact(React)` in `ftern-ui-react.js` wraps every element with React as a peer dependency.
- **MCP Apps:** `ftern mcp` and `ftern serve`'s `/mcp` expose the self-contained HTML resource `ui://ftern/view` (`text/html;profile=mcp-app`) and the `ftern_view` tool (`_meta.ui.resourceUri`). Every call the rendered view makes goes through the MCP host's ordinary tool calls (`mcpAppConnection()`), subject to `--read-only` and host approvals.

See [agents, MCP and HTTP](agents.md) for the full verb catalog and [SECURITY.md](../SECURITY.md) for the trust model.

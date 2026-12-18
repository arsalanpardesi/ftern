# ftern UI Components

A zero-dependency verified web components kit, declarative JSON view spec, thin React wrapper, and MCP Apps renderer for ftern.

## Quick start

Serve the embedded UI bundle alongside the agent verbs:

```sh
ftern --ws plan.ftern serve --http 127.0.0.1:7470 --ui
```

Open `http://127.0.0.1:7470/ui/` in a browser. Static assets are embedded at build time and served on `GET` only with a strict Content Security Policy (`default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'none'`).

## What ships in `ui/dist/`

| File | Purpose |
|---|---|
| `ftern-ui.js` | Single ES module registering all `<ftern-*>` web components plus `serveConnection`, `wasmConnection`, `mcpAppConnection`, and exact `BigInt` decimal helpers. Zero runtime dependencies. |
| `ftern-ui-react.js` | Thin React wrapper (`createFternReact(React)`); React is a peer dependency and is never bundled. |
| `ftern-view.schema.json` | Canonical JSON Schema generated from `ftern view-schema` (matching `view_check`). |
| `mcp-app.html` | Self-contained MCP Apps HTML resource (`ui://ftern/view`) with zero remote scripts. |
| `index.html`, `app.js`, `app.css` | Standalone shell served at `/ui/` by `ftern serve --ui`. |

## Components

- **Display (read verbs only):** `<ftern-statement>`, `<ftern-query-grid>`, `<ftern-kpi>`, `<ftern-waterfall>`, `<ftern-timeseries>`, `<ftern-scenario-compare>`, `<ftern-lineage>`, `<ftern-run>`, `<ftern-runs>`, `<ftern-periods>`, `<ftern-audit>`, `<ftern-stamp>`.
- **Controls (change params only):** `<ftern-version-picker>`, `<ftern-period-picker>`, `<ftern-member-picker>`.
- **Planning writes (preview + confirmed commit with `if_seq`):** `<ftern-input-grid>`, `<ftern-driver>`.
- **View composer:** `<ftern-view>` validates specs through `view_check` before rendering, builds parameter pickers, lays out rows, renders the workspace stamp, and opens cell lineage on click.

## Guarantees

- **No client arithmetic on amounts:** formatting, scaling (`units`, `thousands`, `millions`, `billions`), half-even rounding, sorting, and chart tie checks use exact strings and `BigInt`.
- **Tie rule:** `<ftern-waterfall>` checks with exact `BigInt` math that plotted parts equal the engine summary total; if not, it renders an error instead of a chart.
- **Failures first:** identity failures (`identity_ok: false`), reconciliation breaks (`status: "break"`), and unverified sources (`confidence_min < 1`) render before data.
- **Blank is not zero:** blanks render distinctly (`∅`), never as `0` or `-`.
- **Content is data:** all text is inserted with `textContent` (never `innerHTML`), and URLs in data are never turned into links.
- **No auto-commit:** view specs cannot trigger writes or pre-fill values. Commits require a user click and confirmation, carry `if_seq` (`FTERN_CONFLICT` refresh-and-replay), and respect `--read-only` and version locks.

## Build & test

```sh
node ui/build.mjs
cargo run -p ftern-cli -- view-schema > ui/dist/ftern-view.schema.json
python3 scripts/sync_embedded.py
node --test ui/test.mjs
node ui/e2e.mjs
```

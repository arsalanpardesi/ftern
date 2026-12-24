# ftern ERP → CPM Generative FP&A Studio

An interactive, zero-dependency generative UI accompanying [`quickbooks_sandbox.ipynb`](../quickbooks_sandbox.ipynb) and [`xero_sandbox.ipynb`](../xero_sandbox.ipynb). It requires **no LLM API keys**—it works with whatever agent you already use (Claude Code, Antigravity, Codex, etc.) through declarative `ftern_view: "1"` JSON specs, plus a built-in deterministic prompt composer and 6 executive presets.

## Quick start (safe static showcase)

Open [`index.html`](index.html) directly in any browser:

```sh
open notebooks/erp-connectors/studio/index.html
```

The public studio runs purely on [`demo_data.js`](demo_data.js)—verified envelopes generated deterministically by [`build_demo_data.py`](build_demo_data.py) from real `ftern` engine runs on anonymized QuickBooks Online and Xero snapshots. It never connects to or exposes any personal sandbox.

- **ERP Switcher:** Toggle **QuickBooks Online** ↔ **Xero** in the top bar.
- **Generative Prompt Bar & Presets:** Type a prompt or pick a preset to generate a validated `ftern_view: "1"` JSON spec.
- **Slide-Over Inspector (`⌘I` / `Ctrl+I`, or click any KPI / row):** Inspect and edit the `ftern_view` JSON spec (including **Test Guard (`sql`)**), drill into `explain` formula lineage, preview `write` payloads & `FTERN_VERSION_LOCK`, and review snapshot provenance & SHA-256 audit verification.
- **Exact decimals, clean 2dp display:** Every currency amount is rounded for display at 2 decimal places using pure string half-even rounding (zero JavaScript floating-point math), with the exact canonical engine decimal string shown on hover.

---

## How to create your own Live Engine View

To build a live interactive view connected to **your own** locally synced QuickBooks Online or Xero `.ftern` workspace, point a loopback server at your workspace and call `ftern`'s typed agent verbs over HTTP (`POST /call/<verb>`).

### Option A: Start `ftern serve` directly (loopback HTTP server)

After running [`quickbooks_sandbox.ipynb`](../quickbooks_sandbox.ipynb) or [`xero_sandbox.ipynb`](../xero_sandbox.ipynb), serve your local workspace:

```sh
# Read-write (supports dry_run preview -> if_seq commit)
ftern --ws /tmp/ftern_qbo_sandbox/qbo_sandbox.ftern serve --http 127.0.0.1:7471

# Or read-only (refuses all writes with FTERN_GUARD)
ftern --ws /tmp/ftern_qbo_sandbox/qbo_sandbox.ftern serve --http 127.0.0.1:7471 --read-only
```

Every component in a `ftern_view: "1"` spec binds to a single verb call (`POST /call/<verb>` with `Content-Type: application/json`):

```js
async function callVerb(verb, args) {
  const res = await fetch(`http://127.0.0.1:7471/call/${verb}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  return res.json();
}

// Examples:
const orient = await callVerb("orient", {});
const kpis   = await callVerb("query", {
  query: "query PlanRevenue, PlanEbitda, PlanNetIncome where Time = @FY27",
  versions: ["Downside", "Budget", "Upside"],
});
const stmt   = await callVerb("run", {
  operator: "income_statement_v1",
  args: { book: "mgmt", from: "2027-01", to: "2027-12", version: "Budget" },
});
const tree   = await callVerb("explain", {
  measure: "PlanNetIncome",
  version: "Budget",
  cell: { Time: "2027-01" },
  depth: 3,
});
```

> **Loopback security note:** `ftern serve` refuses foreign `Origin` headers on loopback and sends no CORS headers. Serve your frontend from the same origin (for example via a local reverse proxy or a thin backend) rather than calling `127.0.0.1:7471` directly from a `file://` page.

### Option B: Use the included local proxy (`serve_studio.py`)

[`serve_studio.py`](serve_studio.py) is a reference Python loopback server (`127.0.0.1:7480`) that runs directly against the **PyPI `ftern>=0.2.0` package** (`pip install "ftern>=0.2.0"`, or falls back to an installed `ftern` CLI binary) and exposes a same-origin verb proxy (`/api/<erp>/call/<verb>`) enforcing the strict view-kit allowlist (`orient`, `head`, `query`, `run`, `explain`, `diff`, `verify`, `members`, `detail`, `lineage`, `tools`, `write`, `hold`) and rejecting `sql`, `post`, `data`, `model_apply`, and host-only commands with `403 FTERN_GUARD`:

```sh
pip install "ftern>=0.2.0"
python3 notebooks/erp-connectors/studio/serve_studio.py \
  --qbo /tmp/ftern_qbo_sandbox/qbo_sandbox.ftern \
  --xero /tmp/ftern_xero_sandbox/xero_sandbox.ftern \
  --port 7480
```

You can test live verbs against it with `curl` or wire your own custom frontend (`fetch("/api/qbo/call/query", ...)`):

```sh
# Dry-run preview before committing
curl -s -X POST http://127.0.0.1:7480/api/qbo/call/write \
  -H 'Content-Type: application/json' \
  -d '{
    "version": "Downside",
    "input": "RevenueGrowth",
    "cell": {"Time": "2027-01"},
    "value": "0.02",
    "dry_run": true,
    "preview": ["PlanRevenue", "PlanNetIncome"]
  }'
```

To commit a previewed edit safely with optimistic concurrency, pass `"dry_run": false` and `"if_seq": <seq from head>`.

---

## Architecture & Guarantees

- **Declarative `ftern_view: "1"` specs (data only):** Views contain only layout rows, typed params, and component verb bindings—never raw HTML, JavaScript, CSS, or URLs.
- **Strict verb allowlist:** Unknown fields, markup keys, and restricted verbs (`sql`, `post`, `data`, `model_apply`, `connect`) are rejected loudly with `FTERN_GUARD` / `FTERN_TYPE`.
- **Exact decimal invariants:** Currency formatting uses pure `BigInt` half-even rounding (never `Number`/`parseFloat`); waterfall tie checks verify `opening + Σ steps == close` at the full decimal scale using `BigInt`.
- **Content is data (XSS-safe):** Every engine label, account name, and identifier is rendered via `textContent`, never `innerHTML`.

## Regenerating `demo_data.js`

Requires an `ftern>=0.2.0` CLI binary on `PATH` (from [GitHub Releases](https://github.com/arsalanpardesi/ftern/releases/latest) or `cargo install ftern-cli --version 0.2.0 --locked`):

```sh
python3 notebooks/erp-connectors/studio/build_demo_data.py
```

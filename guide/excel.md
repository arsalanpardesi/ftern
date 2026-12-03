# Excel and files

ftern works with Excel in two ways. The live add-in keeps Excel as the grid,
with ftern behind it. Import and export move data between workspaces and
`.xlsx`, CSV or Parquet files.

## The live Excel add-in

The add-in is a thin Office.js task pane, plus custom functions, served by
`ftern serve --addin` over loopback HTTPS. Excel needs a locally trusted
certificate. ftern never generates or installs one, so make it with `mkcert` or
`office-addin-dev-certs`:

```sh
mkcert -install
mkcert -cert-file localhost.pem -key-file localhost-key.pem localhost 127.0.0.1 ::1

export FTERN_ADDIN_TLS_CERT=./localhost.pem
export FTERN_ADDIN_TLS_KEY=./localhost-key.pem
ftern --ws plan.ftern serve --http 127.0.0.1:7471 --addin
```

Then sideload [`addin/manifest.xml`](../addin/manifest.xml) in Excel for Mac,
Windows or the web, or deploy it through the Microsoft 365 Admin Center. The
steps are in [`addin/README.md`](../addin/README.md).

| Tab | What it does |
|---|---|
| Statements | Historical and forecast Income Statement (P&L), Balance Sheet and Indirect Cash Flow in one click—or **Insert Full 3-Statement Board Pack** to build all three tabs plus the `_ftern_pack_stamp` provenance sheet together. Dates across columns, line items down rows, every identity verified. |
| Pivot | Visual pivot builder over every model measure, metric and input with quick presets (`P&L`, `Breakdown`, `KPIs`), version comparison, period filters, optional `as_recorded` time travel, and Flat Excel Table export. |
| Plan | Staged writeback (`set`, `spread`, `adjust`, `breakback` goal-seek via a driver input, `clear`): edit one or many cells on the grid and click **Stage Selection**—or enable **Auto-stage in-place edits** to queue typed changes automatically via `_ftern_keys`. Supports **Hold Cell / Release Hold**, **Scenarios & Version Locking** (`create` / `lock`), dry-run **Preview**, atomic **Commit**, and `FTERN_CONFLICT` **Refresh & Replay**. |
| Analyze | **1D/2D Sensitivity & Tornado** (`sensitivity_v1`, base cell highlighted), **Scenario & Time-Travel Diff** (`diff`: summary, measure impacts, changed inputs), and **Close & Plan Health Review** (`review_v1`: live pass/fail status in the pane plus a full `Close Review` sheet). |
| Inspect | Interactive collapsible `Explain` formula lineage tree for the active cell, **Drill Down** across periods, 1-click **Quick Native Excel Chart** (`Column`, `Line`, `Bar`), **Refresh All & Stamp Pack**, and an Advanced Tern Query runner. |

| Custom function | Returns |
|---|---|
| `=FTERN.VALUE(measure, version, "Dim=Key", ...)` | One exact cell value. It is a number up to 15 significant digits, otherwise text, so precision is never lost silently. |
| `=FTERN.QUERY(tern_query, [version])` | A spilled table with headers |
| `=FTERN.STAMP()` | The workspace model hash and audit sequence number |

### End-to-end Excel workflow

1. **Build the board pack:** Open the **Statements** tab, pick your book, forecast version and horizon (Annual or Quarterly), and click **Insert Full 3-Statement Board Pack**.
2. **Slice and pivot:** Switch to **Pivot**, pick measures or a preset, choose Rows/Columns and optional **Compare To** version, and click **Insert Pivot Grid**.
3. **Edit drivers & manage scenarios safely:** Toggle **Auto-stage in-place edits** (or select a block of edited cells and click **Stage Selection**) on **Plan**. Use **Hold Cell** to lock values during spreading, use `breakback` to goal-seek a target measure via a driver input, or create/lock scenarios under **Scenarios & Version Locking**. Run **Preview** to inspect downstream impacts, then **Commit** with an audit reason.
4. **Stress-test and audit:** Open **Analyze** to insert a 2D **Sensitivity** matrix or **Tornado** ranking, run **Scenario Diff** (`Fcst` vs `Budget`, or against an `as_recorded` timestamp), and run **Close & Plan Health Review** to confirm every model check, audit hash and statement tie passes.
5. **Trace, chart and refresh:** Select any value cell and click **Explain Active Cell** on **Inspect** to browse its collapsible formula tree and source document. Click **Insert Chart** to add a native Excel chart bound to the active grid. After loading new actuals (from CSV/xlsx or `ftern connect sync`), click **Refresh All & Stamp Pack** to update every saved grid in the workbook.

### Enterprise deployment (M365 Admin Center)

For team-wide rollout without local `mkcert` certificates or manual sideloading, host `ftern serve --allow-remote --addin` behind a corporate TLS certificate, point `addin/manifest.xml` at that HTTPS origin, and upload it in **Microsoft 365 Admin Center → Settings → Integrated Apps** (see [`addin/README.md`](../addin/README.md) for step-by-step commands).

### Testing the add-in against live ERP sandboxes

You can test the full pipeline (**QuickBooks Online or Xero → ftern ledger → live Excel add-in**) at zero cost using the vendors' free developer sandboxes (see [ERP connectors](connectors.md#testing-live-with-free-developer-sandboxes)):

```sh
# 1. Sync actuals from your free QuickBooks Online Sandbox or Xero Demo Company
ftern --ws plan.ftern allow-remote-sources true
ftern --ws plan.ftern connect sync connectors/qbo_sandbox.toml --periods 2026-01..2026-03 --save-snapshot ./snaps/q1

# 2. Serve the workspace to Excel over loopback HTTPS
export FTERN_ADDIN_TLS_CERT=./localhost.pem
export FTERN_ADDIN_TLS_KEY=./localhost-key.pem
ftern --ws plan.ftern serve --http 127.0.0.1:7471 --addin
```

In Excel, click **Insert Full 3-Statement Board Pack** on **Statements**, then run **Close & Plan Health Review** on **Analyze** to confirm the synced actuals tie through Trial Balance, P&L, Balance Sheet and Cash Flow.

**Security.** The add-in has no privileges beyond the agent verbs. Member names
and memos are inserted as text, so a member named `=HYPERLINK(…)` stays text. A
workbook shared with you can only read until you press Commit. Under
`--read-only`, writing is not offered. A remote bind needs the bearer token
(see [SECURITY.md](../SECURITY.md)).

## Export

```sh
ftern --ws plan.ftern export query "query Revenue by Product" --version Budget --to revenue.xlsx
ftern --ws plan.ftern export statement income_statement_v1 --args '{"book":"mgmt","from":"2026-01","to":"2026-12","version":"Budget"}' --to is.xlsx
ftern --ws plan.ftern export template Seats --version Budget --to seats.xlsx   # an input grid to fill in
ftern --ws plan.ftern export-query "query Revenue by Product" --version Budget --to revenue.csv
ftern --ws plan.ftern export ./backup                             # every canonical table as Parquet
```

Exports hold values, not formulas, plus a header block. The exact decimals are
kept in a hidden sheet.

## Import

```sh
ftern --ws plan.ftern import seats.xlsx                       # an ftern input template: no mapping needed
ftern --ws plan.ftern import prices.xlsx --spec prices.toml   # any sheet, through a mapping
ftern --ws plan.ftern import ./backup                         # a Parquet export, into an empty workspace
```

Imports are all or none. Members that don't match are listed cell by cell.
Formats: `.xlsx`, `.xls`, `.ods` and `.csv`.

A mapping is a small TOML file:

```toml
kind = "input"          # input | trial_balance | journals | members | rates
sheet = "Plan"          # default: the first sheet
header_row = 1
match = "key_or_name"   # how dimension cells match members: key | name | key_or_name
scale = "1000"          # optional exact multiplier, for "in thousands" sheets

input = "Seats"
version = "Budget"
layout = "table"        # one row per cell (or "grid": members down, periods across)
value = "Seats"         # the value column's header
[dims]
Product = "Product"
Time = "Month"
```

- In a `grid` layout, `rows = ["Product"]` names the dimension columns on the
  left, and `columns = "Time"` names the dimension across the top.
- `trial_balance` needs a `book` and columns `period, account, balance`.
- `journals` needs `book`, `entity` and `currency`, and columns
  `entry, period, account, debit, credit` (`memo` and `date` are optional).
- `members` needs a `dim`, columns `key` (and optionally `name`), and
  `[attributes]`.
- `rates` needs columns `base, quote, type, valid_from, valid_to, price`.

Import and export run on your machine only. Agents cannot reach them.

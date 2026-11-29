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
| Statements | Historical and forecast income statement, balance sheet and cash flow in one click: dates across, lines down, identity checked |
| Pivot | A pivot-style builder over every measure, metric and input, with no query typing |
| Plan | Staged writeback: a dry-run preview, then an all-or-none batch commit. If someone else changed the workspace, it reports `FTERN_CONFLICT`, so you can refresh and replay. |
| Inspect | `Explain` lineage for the active cell, drill-down, Refresh All and a pack stamp |

| Custom function | Returns |
|---|---|
| `=FTERN.VALUE(measure, version, "Dim=Key", ...)` | One exact cell value. It is a number up to 15 significant digits, otherwise text, so precision is never lost silently. |
| `=FTERN.QUERY(tern_query, [version])` | A spilled table with headers |
| `=FTERN.STAMP()` | The workspace model hash and audit sequence number |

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

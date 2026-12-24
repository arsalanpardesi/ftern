# Audit, lineage and time travel

## Where a number comes from

```sh
ftern --ws plan.ftern explain Revenue --cell Product=Core --cell Time=2026-03 --version Budget --depth 3
```

`explain` returns a lineage tree for a cell: the formula, each operand's value,
and its contribution, down to inputs and ledger entries. Operator runs record
lineage too. `lineage` (agent verb) or `run.lineage()` (Python) returns it, and
for additive operators the contributions sum to the output.

## The audit log

- Inputs, journals, versions, model loads, function definitions and runs are
  **append-only**. Nothing is updated in place. A correction is a new row.
- Every write appends an event to a **hash chain** (SHA-256). Each event also
  hashes the rows it wrote.
- Each write records its actor (`--actor`, or the server's actor) and an
  optional reason (`--reason`).

```sh
ftern --ws plan.ftern verify      # recompute the chain and the row hashes
```

`verify` fails with `FTERN_TAMPER` if any event or row was changed.

For structured, paged inspection through the agent interface (CLI, MCP, HTTP, or UI components), use:
- `runs`: recorded operator runs filtered by rule and time, newest first;
- `periods`: fiscal calendar periods and per-book close status history;
- `audit`: audit timeline events (`seq`, `actor`, `action`, `target`, `at`) and chain verification status (host settings and file paths are never exposed);
- `diff` (`ftern diff <left> [right]`): structured comparison of changed inputs, formulas, and measure impacts across versions or `as_recorded` instants.

## Time travel

```sh
ftern --ws plan.ftern --as-recorded 2026-11-21T10:00:00Z query "query Revenue by Product" --version Budget
```

`--as-recorded <instant>` opens the workspace as it had been recorded at that
moment, including the model, inputs, ledger and function library. The view is
read-only. Ledger operators take an `as_recorded` argument too, so a board pack
can be reproduced exactly as it was published. In a query, the `as_recorded`
clause does the same, and the reply's citation carries it.

## Guarded SQL

```sh
ftern --ws plan.ftern sql "SELECT entry_type, count(*) FROM ftern.journal_entry GROUP BY 1"
```

`sql` runs one read-only `SELECT` over the canonical tables, with a row limit
(200 by default, at most 10 000) and a 10-second time limit.
Anything else is rejected (`FTERN_GUARD`). A workspace is an ordinary DuckDB
file, so stock DuckDB can also open it and read every table.

## Exporting everything

```sh
ftern --ws plan.ftern export ./backup     # every canonical table as Parquet
ftern --ws restored.ftern import ./backup # into an empty workspace
```

# CLI reference

Every command calls the same agent entry point as MCP, HTTP and the bindings. This page is generated from `ftern --help`; run `ftern <command> --help` for the same text.

## Global options

| Option | Meaning |
|---|---|
| `--ws <file>` | Workspace file (default `plan.ftern`) |
| `--json` | Print replies as JSON envelopes |
| `--actor <name>` | Actor recorded in the audit log (default `cli`) |
| `--as-recorded <instant>` | Open the workspace as it had been recorded at this UTC instant, for example `2026-11-21T10:00:00Z`. Read-only. |

Exit codes: 0 ok, 1 an ftern error, 2 a usage error.

## Commands

### `ftern init`

Create a model directory from a template (`--list` shows them)

```
ftern init [OPTIONS] [DIR]
```

| Option | Meaning |
|---|---|
| `--template <template>` | A built-in template (saas, retail, manufacturing, services, real_estate, lending, healthcare, energy), a template in your library, or a path to a template directory [default: saas] |
| `--list` |  |
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

### `ftern template`

Manage templates: list, show, add your own, remove, and test them

```
ftern template [OPTIONS] <COMMAND>
```

| Option | Meaning |
|---|---|
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

#### `ftern template list`

List built-in and library templates

```
ftern template list [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

#### `ftern template show`

Show a template's description, source, files and tie test

```
ftern template show [OPTIONS] <TEMPLATE>
```

| Option | Meaning |
|---|---|
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

#### `ftern template add`

Add a model directory to the library as a template. Only .tern, .csv, .md, .json and .toml files are copied, and the model must type-check

```
ftern template add [OPTIONS] <NAME> <DIR>
```

| Option | Meaning |
|---|---|
| `--description <description>` |  |
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |
| `--replace` | Replace a library template of the same name |
| `--test` | Also run `ftern template test` before adding |

#### `ftern template remove`

Remove a template from the library (built-in templates cannot be removed)

```
ftern template remove [OPTIONS] <NAME>
```

| Option | Meaning |
|---|---|
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

#### `ftern template test`

Load a template in memory, evaluate every version, and run its three-statement tie test

```
ftern template test [OPTIONS] <TEMPLATE>
```

| Option | Meaning |
|---|---|
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

#### `ftern template path`

Print the template library directory

```
ftern template path [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--library <library>` | Template library directory (default: $FTERN_TEMPLATES, else ~/.config/ftern/templates) |

### `ftern check`

Parse and type-check a model directory

```
ftern check [OPTIONS] <DIR>
```

### `ftern fmt`

Format a model directory in place (layout only; comments are kept)

```
ftern fmt [OPTIONS] <DIR>
```

| Option | Meaning |
|---|---|
| `--check` | Report files that would change and exit 1; write nothing |
| `--annotate` | Also write the inferred type on measures and metrics that do not declare one |

### `ftern write`

Write an input: set, spread, adjust, clear or breakback

```
ftern write [OPTIONS] --version <VERSION> <INPUT>
```

| Option | Meaning |
|---|---|
| `--version <version>` |  |
| `--cell <cells>` | Cell coordinates as Dim=Member (repeatable) |
| `--value <value>` | Negative values are fine: `--value -0.10` |
| `--mode <mode>` | [default: set] |
| `--by <by>` | Spread rule: even, days, current, version:<V> or weights:<measure> |
| `--dry-run` |  |
| `--reason <reason>` |  |

### `ftern load`

Compile and store a model in the workspace

```
ftern load [OPTIONS] <DIR>
```

### `ftern query`

Run a Tern query

```
ftern query [OPTIONS] <QUERY>
```

| Option | Meaning |
|---|---|
| `--version <versions>` |  |
| `--format <format>` | [default: table] |

### `ftern run`

Run an operator with JSON arguments (`--args '{...}'`) and/or `--arg k=v` pairs

```
ftern run [OPTIONS] <OPERATOR>
```

| Option | Meaning |
|---|---|
| `--args <args>` | [default: {}] |
| `--arg <arg>` | One argument as key=value; the value is parsed as JSON when it can be |

### `ftern call`

Call any agent verb with JSON arguments

```
ftern call [OPTIONS] <VERB> [ARGS]
```

| Option | Meaning |
|---|---|
| `--read-only` |  |

### `ftern post`

Post journal entries from a JSON file (a list of entries)

```
ftern post [OPTIONS] <FILE>
```

### `ftern load-tb`

Load a trial balance CSV (period,account,balance) into a book

```
ftern load-tb [OPTIONS] --book <BOOK> <FILE>
```

| Option | Meaning |
|---|---|
| `--book <book>` |  |

### `ftern import-inputs`

Import input cells from a CSV: one column per dimension, then `value`

```
ftern import-inputs [OPTIONS] --input <INPUT> --version <VERSION> <FILE>
```

| Option | Meaning |
|---|---|
| `--input <input>` |  |
| `--version <version>` |  |

### `ftern export-query`

Write a query result to a CSV file

```
ftern export-query [OPTIONS] --to <TO> <QUERY>
```

| Option | Meaning |
|---|---|
| `--to <to>` |  |
| `--version <versions>` |  |

### `ftern lock`

Lock a version

```
ftern lock [OPTIONS] <VERSION>
```

### `ftern close`

Set a period's close status (open, soft_closed, hard_closed)

```
ftern close [OPTIONS] <BOOK> <PERIOD>
```

| Option | Meaning |
|---|---|
| `--status <status>` | [default: hard_closed] |

### `ftern explain`

Explain a cell: formula, operands and contributions

```
ftern explain [OPTIONS] <MEASURE>
```

| Option | Meaning |
|---|---|
| `--cell <cells>` |  |
| `--version <version>` |  |
| `--depth <depth>` | [default: 2] |

### `ftern diff`

Compare two versions or two `as_recorded` instants: changed inputs, formulas and measure impacts

```
ftern diff [OPTIONS] <LEFT> [RIGHT]
```

| Option | Meaning |
|---|---|
| `--as-recorded-left <as_recorded_left>` | Optional UTC ISO-8601 instant for the left side |
| `--as-recorded-right <as_recorded_right>` | Optional UTC ISO-8601 instant for the right side |
| `--limit <limit>` | Maximum rows per section [default: 100] |

### `ftern sql`

One guarded read-only SELECT

```
ftern sql [OPTIONS] <SQL>
```

### `ftern verify`

Recompute the audit chain and row hashes

```
ftern verify [OPTIONS]
```

### `ftern export`

Export. `ftern export <dir>`: every canonical table as Parquet. With `--to f.xlsx`: `query "<tern query>"`, `statement <operator> --args '{...}'` or `template <input>`

```
ftern export [OPTIONS] <WHAT> [TARGET]
```

| Option | Meaning |
|---|---|
| `--to <to>` |  |
| `--version <versions>` |  |
| `--args <args>` |  |

### `ftern import`

Import. A directory: a Parquet export into an empty workspace. A file (.xlsx, .xls, .ods or .csv): data through a `--spec mapping.toml`, or an ftern input template

```
ftern import [OPTIONS] <PATH>
```

| Option | Meaning |
|---|---|
| `--spec <spec>` |  |

### `ftern conformance`

Run the conformance corpus against this build

```
ftern conformance [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--corpus <corpus>` | [default: conformance/corpus] |
| `--backend <backend>` | Run with SQL pushdown: `auto` (every eligible node pushed), `native`, or `shadow` (also checked against native cell by cell) [default: auto] |

### `ftern calc-backend`

Show or set the workspace's calculation backend: `native`, `auto` or `shadow`. Results are the same digits either way; only speed changes

```
ftern calc-backend [OPTIONS] [MODE]
```

| Option | Meaning |
|---|---|
| `--min-rows <min_rows>` | `pushdown_min_rows`: nodes below this size stay native (heuristic, default 10000) |
| `--memory-limit <memory_limit>` | Memory limit of the pushdown database, in bytes (default: DuckDB's, 80 % of RAM) |
| `--temp-dir <temp_dir>` | Where the pushdown database spills (default: a fresh directory under the system temporary directory, removed on exit) |

### `ftern allow-remote-sources`

Show or set whether host-side connectors may open network sockets (`true` or `false`, default `false`). Host only: agents can never turn it on

```
ftern allow-remote-sources [VALUE]
```

### `ftern connect`

Host-only ERP and accounting connectors (QuickBooks Online and Xero): add mappings, authenticate, propose account maps, sync snapshots or live extracts into the ledger, and inspect sync status

```
ftern connect <COMMAND>
```

#### `ftern connect add`

Write a starter `connectors/<name>.toml` mapping file (contains no secrets)

```
ftern connect add [OPTIONS] --name <name> --account <account> <CONNECTOR>
```

| Option | Meaning |
|---|---|
| `--name <name>` | Connector instance name |
| `--account <account>` | ERP realm or tenant id (`[A-Za-z0-9_-]+`) |
| `--dir <dir>` | Target directory [default: connectors] |
| `--env <env>` | `sandbox` or `production` [default: sandbox] |

#### `ftern connect auth`

Run the OAuth 2.0 loopback authorization flow and save tokens to `FTERN_CONNECT_CREDENTIALS` (requires `allow_remote_sources = true`)

```
ftern connect auth [OPTIONS] <CONFIG>
```

| Option | Meaning |
|---|---|
| `--port <port>` | Loopback callback port [default: 8787] |

#### `ftern connect test`

Authenticate and read one reference object from the ERP (requires `allow_remote_sources = true`)

```
ftern connect test <CONFIG>
```

#### `ftern connect propose`

Propose candidate account and member mappings from a snapshot or live extract (writes nothing)

```
ftern connect propose [OPTIONS] <CONFIG>
```

| Option | Meaning |
|---|---|
| `--snapshot <snapshot>` | Snapshot directory (`manifest.json` + `data.json`); omit to extract live |
| `--periods <periods>` | Inclusive period range `FROM..TO` when extracting live (default: every started period that is not hard-closed, plus the last hard-closed one) |

#### `ftern connect sync`

Map, tie out, and incrementally sync a snapshot or live extract into the workspace ledger

```
ftern connect sync [OPTIONS] <CONFIG>
```

| Option | Meaning |
|---|---|
| `--snapshot <snapshot>` | Snapshot directory (`manifest.json` + `data.json`); omit to extract live |
| `--save-snapshot <save_snapshot>` | Optional directory to archive the extracted immutable snapshot |
| `--periods <periods>` | Inclusive period range `FROM..TO` (e.g. `2026-01..2026-06`). Live default: every started period that is not hard-closed, plus the last hard-closed one; with --snapshot: all |
| `--dry-run` | Run full mapping and tie-out without committing |

#### `ftern connect status`

Show recorded sync status per connector, entity and period

```
ftern connect status [NAME]
```

### `ftern mcp`

Serve the agent verbs over MCP (stdio)

```
ftern mcp [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--read-only` |  |

### `ftern serve`

Serve the agent verbs as JSON over HTTP (loopback only unless --allow-remote)

```
ftern serve [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--http <http>` | [default: 127.0.0.1:7470] |
| `--read-only` |  |
| `--allow-remote` | Allow a non-loopback bind. Needs a token in FTERN_SERVE_TOKEN |
| `--addin` | Serve the embedded Excel add-in bundle at `/addin/*` over HTTPS (requires FTERN_ADDIN_TLS_CERT and FTERN_ADDIN_TLS_KEY; see addin/README.md) |
| `--ui` | Serve the embedded headless UI view kit bundle at `/ui/*` |

### `ftern view-schema`

Print the canonical JSON Schema for declarative ftern view specs (`ftern-view.schema.json`)

```
ftern view-schema
```

### `ftern lsp`

Language server over stdio (diagnostics, hover, definition, completion)

```
ftern lsp [OPTIONS]
```

### `ftern fn`

The workspace function library: functions shared by every model in the workspace

```
ftern fn [OPTIONS] <COMMAND>
```

#### `ftern fn list`

List the library (and the built-ins with --builtins)

```
ftern fn list [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--builtins` |  |

#### `ftern fn check`

Type-check a definition against the active model without storing it

```
ftern fn check [OPTIONS] [FILE]
```

| Option | Meaning |
|---|---|
| `--source <source>` | The definition inline instead of a file |

#### `ftern fn define`

Check and store a definition (replacing one of the same name)

```
ftern fn define [OPTIONS] [FILE]
```

| Option | Meaning |
|---|---|
| `--source <source>` |  |
| `--description <description>` |  |

#### `ftern fn test`

Evaluate a call, e.g. "gross_margin(100 USD, 60 USD)" or "gross_margin(Revenue, Cogs)"

```
ftern fn test [OPTIONS] <CALL>
```

| Option | Meaning |
|---|---|
| `--file <file>` | Try an unsaved definition from this file |
| `--source <source>` |  |
| `--version <version>` |  |

#### `ftern fn remove`

Remove a library function (refused while the model uses it)

```
ftern fn remove [OPTIONS] <NAME>
```

### `ftern bench`

Time the engine on a generated model (xs, s, m; l = the 10M-cell scale target; data = 10M stored input cells aggregated). Prints JSON

```
ftern bench [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--size <size>` | [default: s] |
| `--backend <backend>` | `auto` (default, hybrid native + SQL pushdown) or `native` [default: auto] |
| `--min-rows <min_rows>` | `pushdown_min_rows` for `--backend auto` (default 10000) |

### `ftern stdlib`

The built-in function reference

```
ftern stdlib [OPTIONS]
```

| Option | Meaning |
|---|---|
| `--markdown` | Print the reference as Markdown |

### `ftern tools`

List verbs and operators

```
ftern tools [OPTIONS]
```

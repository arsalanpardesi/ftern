# Agents, MCP and HTTP

Every surface, including the CLI, MCP, HTTP, Excel and the bindings, calls one
audited entry point: `Agent::call(verb, args)`. An AI agent gets the same typed
verbs a person uses, with the same checks, and every change it makes is
recorded.

## Connecting an AI assistant (MCP)

```sh
ftern --ws plan.ftern mcp --read-only      # MCP over stdio
```

Add it to any MCP client as a stdio server. Each verb is a tool named
`ftern_<verb>`. Every tool carries its argument schema and a worked example,
and `ftern_run` lists all 29 operators. The server's instructions give the
agent a usage loop: orient → describe → query or run → explain → dry-run →
write. They also give five rules:

1. Blank is not zero.
2. An amount is never copied across a dimension it lacks.
3. Statement amounts use presentation sign, and variance is left − right.
4. Read the summary first, and page the detail only if needed.
5. Quote every number exactly as returned, with its currency and its
   `run_id`, or its query and version.

Leave out `--read-only` to let the agent write. The usage guide tells agents to
dry-run every write first, and their writes go through the same checks and
audit log as yours.

## JSON over HTTP

```sh
ftern --ws plan.ftern serve --http 127.0.0.1:7470 --read-only
```

| Route | Purpose |
|---|---|
| `GET /health` | Liveness |
| `GET /tools` | The verb and operator catalog |
| `POST /call/<verb>` | Call a verb with a JSON body |
| `POST /mcp` | One MCP JSON-RPC message, as over stdio |
| `GET /ui/*` | Embedded UI view kit static bundle (when started with `--ui`) |
| `GET /addin/*` | Embedded Excel add-in static bundle (when started with `--addin`) |

The server binds to loopback only. `--allow-remote` needs a bearer token of at
least 16 characters in `FTERN_SERVE_TOKEN`. On loopback, the `Host` and
`Origin` headers must be loopback. POST bodies must be `application/json`. No
CORS headers are sent.

## Verbs

| Verb | Purpose | Writes |
|---|---|---|
| `orient` | Workspace overview: model, dimensions, versions, measures, statements, operators | no |
| `describe` | One measure, input, metric, dimension or version in full | no |
| `members` | Search a dimension's members (paged) | no |
| `query` | Run a Tern query: summary plus a first page of rows | no |
| `explain` | Cell lineage tree with formulas and contributions | no |
| `diff` | Compare two versions or two `as_recorded` instants: changed inputs, formulas and measure impacts | no |
| `run` | Run an operator by name with arguments | per operator |
| `detail` | Page through a run's detail rows | no |
| `lineage` | Lineage rows of a run | no |
| `runs` | Recorded operator runs, filtered by rule and time, newest first (paged) | no |
| `periods` | Calendar periods with start, end and per-book close status history (paged) | no |
| `audit` | Audit timeline events (actor, action, target, time) and chain verification status (paged) | no |
| `view_check` | Validate a declarative JSON UI view spec against the schema and loaded model | no |
| `view` | Validate and render a declarative JSON UI view spec as an MCP App (`ui://ftern/view`) | no |
| `write` | Write inputs (set, spread, adjust, clear, breakback), with `dry_run`, batches and `if_seq` | yes |
| `hold` | Hold or release input cells from spreading | yes |
| `post` | Post journal entries, all or none, with `dry_run` | yes |
| `version` | Create or lock a version | yes |
| `model_check` | Type-check proposed Tern source and evaluate it on a scratch copy | no |
| `model_apply` | Load a model change that passed `model_check` | yes |
| `function` | The workspace function library: list, check, test, define, remove | define, remove |
| `data` | Load members, relation rows, rates, ownership, account maps, trial balances and period status | yes |
| `sql` | One guarded, read-only `SELECT` | no |
| `verify` | Recompute the audit chain and row hashes | no |
| `head` | The current audit sequence number, model hash and time | no |
| `tools` | This catalog, with schemas | no |

From the CLI, `ftern call <verb> '<json>'` calls any verb, and `ftern tools`
prints the catalog.

## Replies

Every reply is a JSON envelope that opens with a small summary:

```json
{"ok": true, "verb": "run",
 "summary": {"rule": "pvm_v1", "run_id": "0193…", "identity_ok": true, "status": "ok",
             "total": "80.00 USD", "volume": "200.00 USD", "rate": "-100.00 USD", "cross": "-20.00 USD"}}
```

Amounts are exact decimal strings with their currency. Pass input amounts in
JSON arguments (`write`, `post`, `run`, `data`) as quoted decimal strings (for
example `"12.50"`) or exact 64-bit integers; fractional, scientific-notation,
and >64-bit JSON numbers are refused (`FTERN_TYPE`) so JSON parsing never
silently loses precision. Errors carry a code, a location and, where possible,
a fix (see [errors](errors.md)).

## What an agent cannot do

- **Write on a read-only server.** Under `--read-only`, the writing verbs are
  not even listed.
- **Change the model blind.** `model_apply` only accepts content that passed
  `model_check`.
- **Escape the SQL guard.** `sql` takes exactly one `SELECT`. DDL, DML,
  `COPY`, `ATTACH`, `INSTALL`, `LOAD`, `PRAGMA`, `SET`, and table functions
  that read files or URLs are rejected. Behind the guard, the query runs in a
  read-only transaction that is always rolled back, with a row limit and a
  10-second time limit.
- **Read files, URLs or settings.** No verb takes a file path, so templates,
  imports and exports are host-only.
- **Be steered by data.** Member names, memos and descriptions are returned as
  data, and never followed as instructions. A URL found in data is never
  fetched.
- **Hide its changes.** Every write is in the hash-chained audit log, under
  the server's actor.

## MCP resources

| Resource | Returns |
|---|---|
| `ui://ftern/view` | Self-contained MCP Apps HTML renderer for verified view specs (`text/html;profile=mcp-app`) |
| `ftern://measure/<name>` | A measure's type, shape, formula and dependencies |
| `ftern://run/<run_id>/summary` | The recorded summary of a run: rule, arguments, model hash, identity and status |
| `ftern://run/<run_id>/lineage` | The lineage rows of a run |

See [SECURITY.md](../SECURITY.md) for the full trust model.

# Security

ftern is an embedded finance engine that agents and applications call. It
holds an organization's actuals, plans and ledger. This file covers:
- how to report a vulnerability;
- what ftern trusts;
- how the code and its dependencies are kept safe.

## Reporting a vulnerability

Report it privately on GitHub. Choose one:
- **Report a vulnerability** on this repository's
  [Security tab](https://github.com/arsalanpardesi/ftern/security/advisories/new).
  This opens a private advisory that only the maintainer can see.
- Contact the maintainer, [arsalanpardesi on GitHub](https://github.com/arsalanpardesi).

Please do not open a public issue, discussion or pull request about it.

Say what you found, how to reproduce it, and what it lets someone do.

| What | Target |
|---|---|
| Acknowledge the report | 2 working days |
| Say how serious it is and what happens next | 5 working days |
| Fix a **critical** issue | within 7 days |
| Fix a **high** issue | within 30 days |
| Fix anything else | in the next planned release |

**Critical** for ftern means any of:
- an agent connected through MCP or HTTP writes in read-only mode, or reads
  files, URLs or settings outside its allowance;
- SQL sent by an agent escapes the guard (DDL, DML, file or network access);
- a posted journal, input history or audit record is changed without
  `ftern verify` detecting it;
- an identity check can be bypassed so that an unbalanced entry or a
  non-tying result is returned as `ok`.

## What ftern trusts

| Party | Trust |
|---|---|
| The host application or CLI user | Trusted. It opens the workspace and chooses settings. |
| Agents (MCP, HTTP, `ftern call`) | Untrusted. They reach only the verbs, guarded read-only SQL, and writes when the server is not `--read-only`. They cannot change settings. They may define workspace functions (pure Tern expressions, one `fn` per definition, after a `function check`). They cannot read or write files: xlsx/CSV import and export are host-only. |
| Model source (`.tern`) | Trusted code, but it is checked: sources cannot reach the network unless `allow_remote_sources` is on. |
| Data (source tables, files, member names, memos, documents) | Untrusted content. It is never interpreted as instructions. |

## Defences in the code

- **Guarded SQL** (`ftern-agent/src/guard.rs`): it accepts one `SELECT`,
  rejects DDL, DML, `COPY`, `ATTACH`, `INSTALL`, `LOAD`, `PRAGMA`, `SET` and
  file or URL table functions. Behind the guard, the statement runs on its own
  connection inside a `READ ONLY` transaction that is always rolled back, with a
  row limit and a 10-second time limit, so a statement that slipped past the
  parser still cannot write or run unbounded.
- **Bound parameters** for every value in SQL. The gate counts `format!`
  inside SQL calls.
- **Compiled SQL** (SQL pushdown): the engine
  compiles eligible nodes to DuckDB statements from the compiled model only.
  Names are quoted by one function, values are member indices, integer literals
  or bound versions. Statements run only as a `CompiledSql` or `TableName`,
  whose constructors are private to the compiler, on a private in-memory
  database per engine: pushdown never writes the workspace file. The gate
  counts `CompiledSql::new(` sites. A test runs every compiled statement through
  the guard's denylist and checks it writes only `ftern_calc*`. Agents cannot
  read those schemas or change `calc_backend`.
- **Append-only tables and a hash-chained audit log.** `ftern verify`
  recomputes the chain and the row hashes.
- **No network in the core.** Only `ftern serve` and `ftern mcp` open sockets
  or stdio servers (and `ftern lsp`, which reads only the editor's documents).
  HTTP binds to loopback by default. A remote bind needs `--allow-remote` and a
  token in `FTERN_SERVE_TOKEN`. On loopback, foreign `Host` and `Origin`
  headers are refused, POSTs must be `application/json`, and no CORS headers are
  sent.
- **Bounded parsing.** Nesting, operator chains and tree depth are capped, so
  hostile source is an error, never a stack overflow. Function inlining and the
  library are size-capped too.

The last review of new surfaces is
[`security/review-2026-11.md`](security/review-2026-11.md).

## Supply chain

- `scripts/security_scan.py` is run locally before every push. GitHub Actions
  runs the same gate and the tests once a week (`ci.yml`), not on every push.
  So a push is checked only when someone runs the gate. Before pushing, run:

  ```
  python3 scripts/install_tools.py   # once
  python3 scripts/security_scan.py
  cargo test --locked --workspace
  ```

  The security gate checks:
  - RustSec advisories, licences and sources (cargo-deny);
  - the seven-day dependency cooldown;
  - secrets (gitleaks);
  - the reviewed baseline of `unsafe`, process spawn, shell, TLS, SQL
    `format!`, compiled-SQL and float constructs;
  - workflow pinning;
  - toolchain agreement;
  - clippy.
- Dependencies come from crates.io only and are locked with checksums.
- Pinned tools are installed by `scripts/install_tools.py` and verified by
  sha256.

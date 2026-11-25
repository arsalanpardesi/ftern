# ftern

ftern ("eff-tern") is an open finance engine for FP&A. It has:
- exact money;
- dimensional driver models written in the **Tern** language;
- versions and scenarios;
- a ledger, three-statement plans, FX and consolidation.

Every result either satisfies a published identity or fails. It is a Rust
workspace (`crates/`) with an embedded DuckDB. The specification in `spec/`
is the source of truth. Start at `spec/README.md`. Its decisions log is
settled; do not reopen it.

## Security comes first

Read [`SECURITY.md`](SECURITY.md) before changing anything under:
- `crates/ftern-store` (SQL, files, the audit chain);
- `crates/ftern-agent` (everything agents can reach);
- `crates/ftern-cli` (`serve`, `mcp`);
- `scripts/`, `security/`, `deny.toml`, `Cargo.lock`, `rust-toolchain.toml`,
  `.github/`.

Rules for every change. They are not optional:

- **Run the gate.** `python3 scripts/security_scan.py` must pass before work
  is called done. Run `python3 scripts/install_tools.py` once first.
- **Default is deny for agents.** A new verb, field or error message must not
  let an agent:
  - write when the server is `--read-only`;
  - read files, URLs or settings outside its allowance;
  - escape the guarded SQL path.

  Add a test in `crates/ftern-agent/tests/` for any new way data or control
  leaves the engine.
- **Content is data.** Text loaded from sources, member names, descriptions,
  memos and source documents is never parsed for instructions, and a URL found
  in data is never followed. In agent envelopes it is returned only as data.
- **SQL from agents goes through `guard::validate_select`** and runs on a
  read-only connection with a row limit. Never build SQL from request data
  with `format!`. Bind parameters. Identifiers that must be interpolated
  (schema and table names) come from constants or the compiled model, never
  from a request.
- **Sources never write and never reach the network** unless the workspace
  setting `allow_remote_sources` is on. An agent can never turn it on.
- **No secrets in the store, logs, responses or the repo.** Credentials come
  from environment variables.
- **No new `unsafe`, process spawn, shell, or `f32`/`f64`** without review.
  The gate counts them against `security/code-baseline.json`. Record a
  reviewed one with `--update-baseline` and say why in the file. Floats are
  banned near money: they may appear only at a binding boundary, converted by
  shortest round-trip (spec 03 §1).
- **Dependencies:** crates.io only, locked, at least seven days old. Do not
  add a dependency for something the standard library or an existing
  dependency does. An exception needs a reason and an expiry date in the file
  the gate reads.
- **Do not weaken a test to make it pass.** If a conformance case or an
  identity test fails, the code is wrong until shown otherwise. Never change
  an expected value in `conformance/corpus` to match output.

## Finance invariants (spec 01 §3)

- **Identity or error.** An operator that cannot satisfy its identity returns
  an `FTERN_*` error. Never add a plug, an "other" bucket or a tolerance that
  the spec does not name.
- **Exact decimal** (`ftern_types::Dec`) everywhere. Round only where the
  spec names it. Use largest remainder (`ftern_types::distribute`) whenever a
  total must be preserved.
- **Blank is not zero** (spec 03 §7). Do not default a missing value to zero
  unless the model declares a default.
- **Append-only** for journals, input cells, runs, lineage and the audit log.
  Corrections are new rows. The store issues no `UPDATE`/`DELETE` against
  them.
- **Determinism.** Iterate in member-key order (`BTreeMap`, sorted vectors),
  never in `HashMap` order, wherever iteration order can reach an output.
- **Spec and corpus move together.** A behavior change updates the spec
  section and adds or changes `conformance/corpus` cases in the same change.

## Working in this repo

```
cargo build                                   # debug build (first build compiles DuckDB: slow)
cargo test                                    # unit, integration and conformance tests
cargo test -p ftern-types                     # fast: no DuckDB
cargo clippy --all-targets -- -D warnings
cargo fmt
python3 scripts/security_scan.py              # the security gate
cargo run -p ftern-cli -- conformance         # run the corpus
```

Crate map (spec 02 §2):

| Crate | Holds |
|---|---|
| `ftern-types` | `Dec`, rounding, `distribute`, currencies, units, dates, calendars, day counts, error codes. No I/O. |
| `ftern-lang` | Tern lexer, parser, AST, checker (types, units, shapes, replication, cycles) |
| `ftern-engine` | Model data, native evaluator, versions, writeback, queries, explain |
| `ftern-ops` | Ledger, statements, cash, FX, consolidation, planning operators, lineage |
| `ftern-store` | DuckDB workspace: canonical schema, append-only writers, audit chain |
| `ftern` | Facade: `Workspace` |
| `ftern-agent` | Verbs, envelopes, guarded SQL, MCP, HTTP serve |
| `ftern-cli` | The `ftern` binary (incl. `lsp`, `bench`) |
| `ftern-xlsx` | Excel/CSV import and export (host only; never reachable by agents) |
| `ftern-py` · `ftern-node` · `ftern-wasm` | Python (PyO3/maturin), Node (napi) and browser (wasm-bindgen) bindings |

Sector templates live in `examples/<sector>/` and are registered in
`crates/ftern/src/templates.rs`. `spec/stdlib.md` is generated by
`ftern stdlib --markdown`, and a test fails when it is stale.

Heuristics are labelled as heuristics in comments. Benchmark numbers come from
a run and are never edited by hand.

# Licence texts that the dependencies do not ship themselves

`scripts/third_party_licenses.py` writes `THIRD_PARTY_LICENSES.txt` into every binary
artifact (the CLI archives and the Python wheels). Most of it
comes from the licence files inside each crate. This directory holds the texts that the
crates do not ship themselves. The generator fails if a shipped crate has no licence text
either here or in its package, so a new gap cannot slip through.

| Path | What | Source |
|---|---|---|
| `duckdb-third-party/<lib>/` | The C/C++ libraries compiled into DuckDB from the `libduckdb-sys` bundle. The bundle drops their licence files. | `duckdb/duckdb`, `third_party/<lib>/` at commit `d54cbbe3df17e8e5ce68312f483b4155836112aa` (DuckDB v2.0.0, the source id in `libduckdb-sys` 1.20000.1 and 1.20000.2) |
| `crates/duckdb/LICENSE` | The `duckdb` crate (MIT). | `duckdb/duckdb-rs` tags `v1.20000.1` and `v1.20000.2` (identical) |
| `crates/napi-rs/LICENSE` | `napi`, `napi-derive`, `napi-derive-backend` and `napi-sys` (MIT). Used only by the Node binding, which is not packaged yet. | `napi-rs/napi-rs`, `main`, fetched 2026-11-26 (no matching release tag) |

**When `libduckdb-sys` changes version,** the generator refuses to run until this table
and `duckdb-third-party/` match the new bundle:
1. Read `DUCKDB_SOURCE_ID` from the new `duckdb.tar.gz`.
2. Fetch `third_party/*/LICENSE*` at that commit, for every directory under `third_party/`
   in the bundle.
3. Update `DUCKDB_BUNDLE` in the script.

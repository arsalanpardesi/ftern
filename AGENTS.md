# Agent Instructions

Follow all rules, security requirements, finance invariants, and build/verification gates in [`CLAUDE.md`](CLAUDE.md) and [`SECURITY.md`](SECURITY.md).

Summary of non-negotiables (see `CLAUDE.md` for full details):
- **Security first:** Read `SECURITY.md` before modifying `crates/ftern-store`, `crates/ftern-agent`, `crates/ftern-cli`, `scripts/`, `security/`, `deny.toml`, `Cargo.lock`, `rust-toolchain.toml`, or `.github/`. Run `python3 scripts/security_scan.py` before calling work done.
- **Finance invariants:** Identity-or-error (`FTERN_*`, never plug), exact `ftern_types::Dec` everywhere (no `f32`/`f64` near money), blank is not zero, append-only ledger/inputs/audit, deterministic `BTreeMap`/sorted iteration.
- **Spec, guide & corpus move together:** Every behavior change updates the relevant `spec/*.md` section (private, gitignored), the public `guide/` page, and `conformance/corpus` (via `conformance/generate.py`) in the same change. Public files never link to `spec/` or `docs/`.
- **Tests & lints:** Never weaken a test or conformance fixture; `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`, and `ftern conformance` must pass.
- **GitHub Actions:** Do not add `push` or `pull_request` triggers to `.github/workflows/` and do not trigger GitHub Actions rebuilds on each push. Run verification locally; CI rebuilds happen periodically or manually when the maintainer is ready.

# Contributing to ftern

Thanks for your interest in ftern. This guide covers how to propose a change and
what a change needs before it can merge.

## Before you start

- **Bugs:** open an issue. Include the ftern version, the command or call you
  ran, what you expected and what happened. Include the `FTERN_*` error code if
  you got one. Please remove any real financial data first.
- **Security problems:** do not open a public issue. Follow
  [SECURITY.md](SECURITY.md).
- **Features and behavior changes:** open an issue to discuss them before you
  write code. ftern's behavior is pinned by the conformance corpus and the
  identities each operator checks, so a change in behavior is a design decision
  as well as a code change.

## Setting up

```sh
git clone https://github.com/arsalanpardesi/ftern.git
cd ftern
cargo build                         # the first build compiles DuckDB, which is slow
python3 scripts/install_tools.py    # once: pinned security tools go into .tools/
```

The Rust toolchain is pinned in `rust-toolchain.toml`.

## The rules every change follows

These come from [CLAUDE.md](CLAUDE.md) and [SECURITY.md](SECURITY.md), which
apply to human and AI contributors alike. Please read both. In short:

**Finance invariants**
- **Identity or error.** An operator that cannot satisfy its identity returns
  an `FTERN_*` error. Never add a plug, an "other" bucket or an unnamed
  tolerance.
- **Exact decimal** (`ftern_types::Dec`) everywhere. No `f32`/`f64` near money.
  Use `ftern_types::distribute` when a total must be preserved.
- **Blank is not zero.** Don't default a missing value to zero.
- **Append-only** for journals, inputs, runs, lineage and the audit log.
- **Determinism.** Iterate in sorted order (`BTreeMap`, sorted vectors) wherever
  order can reach an output.

**Security**
- Agent-reachable code is deny by default. Any new way for data or control to
  leave the engine needs a test in `crates/ftern-agent/tests/`.
- Content loaded from data is never treated as instructions.
- SQL from agents goes through `guard::validate_select`. Bind parameters, and
  never build SQL with `format!` from request data.
- No new `unsafe`, process spawn, shell or float without review.
- Dependencies come from crates.io only, are locked, and are at least seven days
  old. Don't add one for something the standard library already does.

**Tests**
- Never weaken a test to make it pass. Never edit an expected value in
  `conformance/corpus` to match output.
- A behavior change updates the [guide](guide/) and the conformance corpus in
  the same pull request.

## Checks to run before opening a pull request

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p ftern-cli -- conformance
python3 scripts/security_scan.py      # the security gate: must pass
node --test addin/test.mjs            # if you touched addin/
```

CI runs on a schedule, not on every push, so run these locally.

## Pull requests

- Keep each pull request to one change, and explain *why* as well as *what*.
- Link the issue it addresses.
- Add or update tests. If you changed behavior, update the guide and the corpus.
- Paths listed in [`.github/CODEOWNERS`](.github/CODEOWNERS) need the
  maintainer's review.
- Commits don't need to be signed, but **check the email on your commits**:
  it becomes public. GitHub's noreply address keeps your personal email private.
  See [GitHub's guide](https://docs.github.com/en/account-and-profile/setting-up-and-managing-your-personal-account-on-github/managing-email-preferences/setting-your-commit-email-address).

## Licence

ftern is licensed under Apache-2.0. Unless you say otherwise, any contribution
you submit is licensed under Apache-2.0 too, with no extra terms (Apache-2.0
§5).

# ERP and accounting connectors

`ftern connect` pulls actuals and reference data from accounting systems into
your workspace ledger through the same double-entry rules and tie-outs as file
loads. Supported connectors today: **QuickBooks Online** and **Xero** (both
offer free developer sandboxes).

## Security model

- **Host only.** Connectors run only from the CLI or Rust host API. AI agents
  (MCP, HTTP) cannot trigger syncs, read credentials, or change mappings.
- **Network gate.** Live extraction requires `allow_remote_sources = true` on
  the workspace (`ftern --ws plan.ftern allow-remote-sources true`). By default
  it is `false`, and any live call refuses with `FTERN_GUARD` before opening a
  socket. Agents can never enable it.
- **No secrets in configs or workspaces.** Mapping files (`connectors/<name>.toml`)
  refuse secret keys. Credentials come from environment variables or an external
  credentials file pointed to by `FTERN_CONNECT_CREDENTIALS` (created with mode
  `0600` on Unix and replaced atomically on token rotation).
- **Fixed endpoints, no redirects.** Base URLs are fixed per connector and
  environment; redirects and URLs in response payloads are never followed.

## Quick start (QuickBooks Online or Xero)

```sh
# 1. Create a starter mapping file (no secrets)
ftern connect add quickbooks --name qbo_prod --account 913035 --env sandbox
# or for Xero:
ftern connect add xero --name xero_demo --account <tenant-uuid> --env sandbox

# 2. Enable remote sources on the workspace (host only)
ftern --ws plan.ftern allow-remote-sources true

# 3. Authenticate (OAuth 2.0 loopback flow -> saved to FTERN_CONNECT_CREDENTIALS)
export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json
export FTERN_QBO_CLIENT_ID=...
export FTERN_QBO_CLIENT_SECRET=...
ftern connect auth connectors/qbo_prod.toml

# 4. Verify connection and inspect unmapped accounts/segments (writes nothing)
ftern --ws plan.ftern connect test connectors/qbo_prod.toml
ftern --ws plan.ftern connect propose connectors/qbo_prod.toml --periods 2026-01..2026-03

# 5. Dry-run tie-out, archive the immutable snapshot, then commit
ftern --ws plan.ftern connect sync connectors/qbo_prod.toml --periods 2026-01..2026-03 --dry-run
ftern --ws plan.ftern connect sync connectors/qbo_prod.toml --periods 2026-01..2026-03 --save-snapshot ./snapshots/q1

# 6. Replay an archived snapshot offline (no network required)
ftern --ws plan.ftern connect sync connectors/qbo_prod.toml --snapshot ./snapshots/q1

# 7. Inspect sync state per entity and period
ftern --ws plan.ftern connect status
```

## Tie-out and incremental reloads

Every sync proves three identities before committing anything:

1. **Snapshot tie:** extracted totals by source account equal the ERP's own
   control totals exactly.
2. **Segment tie:** segmented rows sum to the unsegmented control total per
   account.
3. **Load tie:** mapped ledger lines balance (`debits == credits`) and match
   the mapped control totals exactly.

Any failure returns `FTERN_IDENTITY` (or `FTERN_MAP` / `FTERN_DOMAIN` for
unmapped accounts or members) and commits nothing.

- **Idempotent:** re-syncing unchanged data writes zero rows (`status: "unchanged"`).
- **Open-period reloads:** when ERP numbers change in an open or soft-closed
  period, `ftern` posts an append-only reversal of the prior sync entry and
  posts the new entry (`status: "reloaded"`).
- **Hard-closed periods:** changes in a `hard_closed` period fail with
  `FTERN_PERIOD_LOCK` unless the model's policy pack enables
  `allow_restatement = true` (`status: "restated"`).

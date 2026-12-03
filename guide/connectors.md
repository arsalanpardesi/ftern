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

## Testing live with free developer sandboxes

Both **QuickBooks Online** and **Xero** provide free developer sandboxes with
pre-populated sample accounting data—no paid ERP license is required.

### QuickBooks Online (free Intuit Sandbox Company)

1. Sign up at `https://developer.intuit.com` (free) and create an app with the
   `Accounting` scope.
2. Add `http://127.0.0.1:8787/callback` to the app's **Redirect URIs**, and
   copy your **Client ID**, **Client Secret**, and **Sandbox Realm ID**
   (Company ID).
3. Run the end-to-end sync:

```sh
ftern init mymodel --template saas
ftern --ws plan.ftern load mymodel
ftern --ws plan.ftern allow-remote-sources true
ftern connect add quickbooks --name qbo_sandbox --account <REALM_ID> --env sandbox

export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json
export FTERN_QBO_CLIENT_ID=<CLIENT_ID>
export FTERN_QBO_CLIENT_SECRET=<CLIENT_SECRET>

ftern connect auth connectors/qbo_sandbox.toml
ftern --ws plan.ftern connect test connectors/qbo_sandbox.toml
ftern --ws plan.ftern connect propose connectors/qbo_sandbox.toml --periods 2026-01..2026-03
# Add account_map rows for the proposed accounts, then:
ftern --ws plan.ftern connect sync connectors/qbo_sandbox.toml --periods 2026-01..2026-03 --dry-run
ftern --ws plan.ftern connect sync connectors/qbo_sandbox.toml --periods 2026-01..2026-03 --save-snapshot ./snaps/qbo_q1
```

### Xero (free Demo Company)

1. Sign up at `https://developer.xero.com` (free), enable the **Demo Company**,
   and create a Web App with Redirect URI `http://127.0.0.1:8787/callback`.
2. Copy your **Client ID**, **Client Secret**, and **Tenant ID** (available
   from `https://api.xero.com/connections` after authorizing).
3. Run the end-to-end sync:

```sh
ftern connect add xero --name xero_demo --account <TENANT_ID> --env sandbox

export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json
export FTERN_XERO_CLIENT_ID=<CLIENT_ID>
export FTERN_XERO_CLIENT_SECRET=<CLIENT_SECRET>

ftern connect auth connectors/xero_demo.toml
ftern --ws plan.ftern connect test connectors/xero_demo.toml
ftern --ws plan.ftern connect propose connectors/xero_demo.toml --periods 2026-01..2026-03
ftern --ws plan.ftern connect sync connectors/xero_demo.toml --periods 2026-01..2026-03 --dry-run
ftern --ws plan.ftern connect sync connectors/xero_demo.toml --periods 2026-01..2026-03 --save-snapshot ./snaps/xero_q1
```

Once synced, start `ftern --ws plan.ftern serve --http 127.0.0.1:7471 --addin`
to inspect the live synced statements, run sensitivity/diff/health checks, and
refresh your Excel board pack (see [Excel and files](excel.md)).

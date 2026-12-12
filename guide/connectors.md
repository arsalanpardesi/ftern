# ERP and accounting connectors

`ftern connect` pulls actuals and reference data from accounting systems into
your workspace ledger through the same double-entry rules and tie-outs as file
loads. Supported connectors today: **QuickBooks Online** and **Xero** (both
offer free developer sandboxes).

## Security model

- **Host only.** Connectors run only from the CLI or Rust host API. AI agents
  (MCP, HTTP) cannot trigger syncs, read credentials, or change mappings.
- **Network gate.** Every command that talks to the ERP (`auth`, `test`, and
  `propose`/`sync` without `--snapshot`) requires `allow_remote_sources = true`
  on the workspace (`ftern --ws plan.ftern allow-remote-sources true`). By
  default it is `false`, and the command refuses with `FTERN_GUARD` before
  opening a socket. Agents can never enable it.
- **No secrets in configs or workspaces.** Mapping files (`connectors/<name>.toml`)
  refuse secret keys. Credentials come from environment variables or an external
  credentials file pointed to by `FTERN_CONNECT_CREDENTIALS` (created with mode
  `0600` on Unix and replaced atomically on token rotation). Saved access tokens
  are refreshed automatically when they expire or are rejected, as long as a
  refresh token and the client id and secret are available.
- **Fixed endpoints, no redirects.** Base URLs are fixed per connector and
  environment; redirects and URLs in response payloads are never followed.
  Rate limits are respected: HTTP 429 and 5xx responses are retried a bounded
  number of times, waiting as long as the server's `Retry-After` asks (up to
  60 seconds).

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
ftern --ws plan.ftern connect auth connectors/qbo_prod.toml   # waits up to 5 minutes for the browser

# 4. Verify connection and inspect unmapped accounts/segments (writes nothing)
ftern --ws plan.ftern connect test connectors/qbo_prod.toml
ftern --ws plan.ftern connect propose connectors/qbo_prod.toml --periods 2026-01..2026-03

# 5. Dry-run tie-out, archive the immutable snapshot, then commit
ftern --ws plan.ftern connect sync connectors/qbo_prod.toml --periods 2026-01..2026-03 --dry-run
ftern --ws plan.ftern connect sync connectors/qbo_prod.toml --periods 2026-01..2026-03 --save-snapshot ./snapshots/q1

# Without --periods, a live extract covers every period that has started and is
# not hard_closed, plus the last hard_closed one (so a change there is caught).

# 6. Replay an archived snapshot offline (no network required)
ftern --ws plan.ftern connect sync connectors/qbo_prod.toml --snapshot ./snapshots/q1

# 7. Inspect sync state per entity and period
ftern --ws plan.ftern connect status
```

## What is extracted

- **Trial balance grain** (default): the ERP's trial balance report at each
  period end. These are *balances*: balance sheet accounts cumulative, income
  statement accounts year to date (for Xero, the report's YTD columns). `ftern`
  turns them into each period's activity against the ledger's balance at the
  end of the prior period, and at a fiscal-year start first closes the prior
  year's income statement to the account tagged `retained_earnings`, exactly
  as `load trial-balance` does. After a sync, `trial_balance_v1` at every
  synced period end equals the ERP's trial balance.
- **Journal grain**: one entry per ERP transaction. The extract also reads the
  trial balance at each period end and at the end of the period before the
  range, so each period's journals can be tied to the movement in the trial
  balance.
- A period whose controls were extracted but which has no rows (every account
  is zero) is still synced, so the ledger is brought to zero rather than
  keeping the prior period's balances.
- **QuickBooks segments:** map one QuickBooks segment, `class` or
  `department`, in `[segments]`. With trial balance grain, income statement
  accounts are split by it using the profit and loss report (fiscal year to
  date at each period end); amounts under "Not Specified" stay unsegmented, and
  balance sheet accounts are never segmented. The split must add up to the
  account's trial balance (the segment tie below).
- **FX rates:** when QuickBooks multicurrency is on, the extract reads its
  exchange rates as of each period end and loads them as `closing` rates valid
  for that period. Rates are append-only: a rate already in the workspace is
  skipped, and one that differs from it fails the sync with `FTERN_OVERLAP`.
- Account keys are the ERP's account numbers or codes when it has them, and its
  internal account ids otherwise, consistently across accounts, trial balances
  and journals.
- Each trial balance report's own total row must equal the sum of its account
  rows, or the extract fails with `FTERN_IDENTITY`. Paged reference data is
  read in full; an extract that would exceed its row cap fails with
  `FTERN_LIMIT` rather than being truncated.

## Tie-out and incremental reloads

Every sync proves these identities before writing anything:

1. **Snapshot and segment tie:** the extracted rows, summed over every segment,
   equal the ERP's control total per entity, period and source account
   exactly (net debit minus credit).
2. **Load tie:** every entry balances (`debits == credits`), and the mapped
   result equals the mapped ERP controls exactly: for a trial balance, the
   ledger balance at period end; for journals, the movement in the trial
   balance over the period.

Any failure returns `FTERN_IDENTITY` (or `FTERN_MAP` / `FTERN_DOMAIN` for
unmapped accounts or members) and commits nothing. A snapshot must also belong
to the connector that syncs it (same connector, account and grain), or the sync
refuses with `FTERN_GUARD`; a snapshot whose content hash is missing or wrong
refuses with `FTERN_TAMPER`.

- **All or nothing:** all mapping, tie-out, FX and period-lock checks run
  first, then every entry, FX rate, the sync state, one `connect_sync` audit
  event and one `connect_sync` run record (one row per entity and period, with
  its status and counts) are written in a single transaction. A dry run
  writes nothing.
- **Idempotent:** re-syncing unchanged data posts no entries (`status:
  "unchanged"`); only its run record is written.
- **Open-period reloads:** when ERP numbers change in an open or soft-closed
  period, `ftern` posts an append-only reversal of the prior sync entries and
  posts the new ones (`status: "reloaded"`). If a prior sync entry is missing
  from the ledger, the sync fails with `FTERN_REVERSAL` rather than post
  without reversing.
- **Dependent periods:** with a trial balance, each period's activity depends on
  the period before it. If a change would alter a later period that was synced
  before and is not reloaded by this sync (outside `--periods`, or not in the
  snapshot), the sync fails with `FTERN_DOMAIN` and names the periods to include.
- **Hard-closed periods:** any write into a `hard_closed` period, including a
  first sync, fails with `FTERN_PERIOD_LOCK` unless the model's policy pack
  enables `allow_restatement = true` (`status: "restated"`).

## Testing live with free developer sandboxes

Both **QuickBooks Online** and **Xero** provide free developer sandboxes with
pre-populated sample accounting data—no paid ERP license is required.

### QuickBooks Online (free Intuit Sandbox Company)

1. Sign up at `https://developer.intuit.com` (free) and create an app with the
   `Accounting` scope.
2. Add `http://localhost:8787/callback` to the app's **Redirect URIs**, and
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

ftern --ws plan.ftern connect auth connectors/qbo_sandbox.toml
ftern --ws plan.ftern connect test connectors/qbo_sandbox.toml
ftern --ws plan.ftern connect propose connectors/qbo_sandbox.toml --periods 2026-01..2026-03
# Add account_map rows for the proposed accounts, then:
ftern --ws plan.ftern connect sync connectors/qbo_sandbox.toml --periods 2026-01..2026-03 --dry-run
ftern --ws plan.ftern connect sync connectors/qbo_sandbox.toml --periods 2026-01..2026-03 --save-snapshot ./snaps/qbo_q1
```

### Xero (free Demo Company)

1. Sign up at `https://developer.xero.com` (free), enable the **Demo Company**,
   and create a Web App with Redirect URI `http://localhost:8787/callback`.
   `ftern connect auth` requests granular read-only scopes
   (`offline_access accounting.settings.read accounting.reports.trialbalance.read`,
   adding `accounting.journals.read` only when `grain = "journals"`).
2. Copy your **Client ID**, **Client Secret**, and **Tenant ID** (available
   from `https://api.xero.com/connections` after authorizing).
3. Run the end-to-end sync:

```sh
ftern connect add xero --name xero_demo --account <TENANT_ID> --env sandbox

export FTERN_CONNECT_CREDENTIALS=~/.config/ftern/credentials.json
export FTERN_XERO_CLIENT_ID=<CLIENT_ID>
export FTERN_XERO_CLIENT_SECRET=<CLIENT_SECRET>

ftern --ws plan.ftern connect auth connectors/xero_demo.toml
ftern --ws plan.ftern connect test connectors/xero_demo.toml
ftern --ws plan.ftern connect propose connectors/xero_demo.toml --periods 2026-01..2026-03
ftern --ws plan.ftern connect sync connectors/xero_demo.toml --periods 2026-01..2026-03 --dry-run
ftern --ws plan.ftern connect sync connectors/xero_demo.toml --periods 2026-01..2026-03 --save-snapshot ./snaps/xero_q1
```

Once synced, start `ftern --ws plan.ftern serve --http 127.0.0.1:7471 --addin`
to inspect the live synced statements, run sensitivity/diff/health checks, and
refresh your Excel board pack (see [Excel and files](excel.md)).

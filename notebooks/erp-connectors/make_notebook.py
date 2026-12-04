#!/usr/bin/env python3
"""Build and execute notebooks/erp-connectors/erp_connectors_demo.ipynb.

Demonstrates and end-to-end tests:
- Default hybrid engine (`calc_backend = auto`)
- Host-only `allow_remote_sources` security gate
- `ftern connect add | propose | sync | status` with immutable SHA-256 snapshots
- 3-way tie-out (`FTERN_IDENTITY`), `FTERN_MAP`, idempotent re-sync, open-period
  reversal reloads, and `FTERN_PERIOD_LOCK`
- `connect_sync` run records, append-only ERP FX rates (`FTERN_OVERLAP` on a
  conflicting rate), and months with no rows synced as zero
- Zero-copy Arrow PyCapsule interchange (`query_stream` + `import_arrow`)
- Full SHA-256 audit chain verification (`ftern verify`)
"""
from __future__ import annotations

import os
import sys
from pathlib import Path

import nbformat as nbf
from nbclient import NotebookClient

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
OUT = HERE / "erp_connectors_demo.ipynb"

CELLS = [
    (
        "markdown",
        """# ftern ERP Connectors, Hybrid Engine & Zero-Copy Arrow Demo

This notebook exercises the new `ftern` capabilities end-to-end:

1. **Hybrid engine default** (`calc_backend = auto`, `pushdown_min_rows = 10_000`)
2. **Host-only network gate** (`allow_remote_sources = false` by default)
3. **QuickBooks Online & Xero connector pipeline** (`ftern connect add | propose | sync | status`)
4. **Accounting & security invariants:** `FTERN_MAP`, 3-way tie-out (`FTERN_IDENTITY`), idempotent re-sync, append-only open-period reversals, and `FTERN_PERIOD_LOCK`
5. **Run records, ERP FX rates and zero-balance months:** one `connect_sync` run per sync, append-only closing rates (`FTERN_OVERLAP`), and months with no rows
6. **Zero-copy Arrow PyCapsule interchange** (`ws.query_stream` → `ws.import_arrow`) and SHA-256 audit verification (`ftern verify`)
""",
    ),
    (
        "code",
        """import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

# Locate repository root and freshly built ftern CLI
REPO = Path.cwd()
while not (REPO / "Cargo.toml").exists() and REPO != REPO.parent:
    REPO = REPO.parent

candidates = [p for p in [REPO / "target" / "release" / "ftern", REPO / "target" / "debug" / "ftern"] if p.exists()]
assert candidates, "Build ftern-cli first (`cargo build -p ftern-cli`)"
FTERN = max(candidates, key=lambda p: p.stat().st_mtime)

import ftern

WORK = Path(tempfile.mkdtemp(prefix="ftern_connect_demo_"))
WS_PATH = WORK / "demo.ftern"
MODEL_DIR = WORK / "model"
ftern.init(MODEL_DIR, "saas")

def cli(*args, check=True):
    res = subprocess.run(
        [str(FTERN), "--ws", str(WS_PATH), *args],
        capture_output=True,
        text=True,
        cwd=str(WORK),
    )
    if check and res.returncode != 0:
        raise RuntimeError(f"ftern {' '.join(args)} failed:\\n{res.stderr or res.stdout}")
    return res

ws = ftern.open(WS_PATH, actor="demo")
ws.load_model(MODEL_DIR)
print("CLI binary:", FTERN.relative_to(REPO))
print("Workspace calc_backend default:", ws.calc_backend)
assert ws.calc_backend == ("auto", 10_000)
del ws  # release DuckDB file lock before CLI invocations
""",
    ),
    (
        "markdown",
        """## 1. Host-Only `allow_remote_sources` Gate

By default `allow_remote_sources` is `false`. Any live remote connector call is refused with `FTERN_GUARD` before opening a socket, and AI agents can never enable it.
""",
    ),
    (
        "code",
        """# 1. Confirm default is false
print(cli("allow-remote-sources").stdout.strip())

# 2. Create starter QuickBooks Online & Xero connector configs (no secrets allowed)
print(cli("connect", "add", "quickbooks", "--name", "qbo_sandbox", "--account", "913035", "--env", "sandbox").stdout.strip())
print(cli("connect", "add", "xero", "--name", "xero_demo", "--account", "tenant-demo-1", "--env", "sandbox").stdout.strip())

# 3. Live test is refused while allow_remote_sources = false
denied = cli("connect", "test", "connectors/qbo_sandbox.toml", check=False)
print("Live test while disabled -> exit", denied.returncode, "|", denied.stderr.strip())
assert denied.returncode != 0 and "FTERN_GUARD" in denied.stderr

# 4. Enable as host
print(cli("allow-remote-sources", "true").stdout.strip())
""",
    ),
    (
        "markdown",
        """## 2. Immutable Snapshot, `propose`, and `FTERN_MAP` Refusal

Connectors extract ERP data into content-addressed snapshots (`manifest.json` + `data.json` verified by SHA-256). Unmapped source accounts are caught by `propose` (read-only) and refused by `sync` with `FTERN_MAP` before anything is committed.
""",
    ),
    (
        "code",
        """def write_snapshot(snap_dir: Path, connector: str, account: str, snap_id: str, tb_rows, ctrl_rows, accounts, fx_rates=(), control_periods=()):
    snap_dir.mkdir(parents=True, exist_ok=True)
    data = {
        "accounts": accounts,
        "members": [],
        "trial_balance": tb_rows,
        "journals": [],
        "fx_rates": list(fx_rates),
        "control_totals": ctrl_rows,
    }
    # Seal exactly as Snapshot::seal does: SHA-256 of the compact JSON of `data`, keys in
    # the order written above. A snapshot without a valid hash is refused (FTERN_TAMPER).
    raw = json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    manifest = {
        "snapshot_id": snap_id,
        "connector": connector,
        "account": account,
        "grain": "trial_balance",
        "extracted_at": "2026-12-02T00:00:00Z",
        "extracted_by": f"{connector}@0.1.1",
        "content_sha256": hashlib.sha256(raw).hexdigest(),
        "row_counts": {"accounts": len(accounts), "trial_balance": len(tb_rows), "control_totals": len(ctrl_rows)},
    }
    if control_periods:
        manifest["control_periods"] = list(control_periods)
    (snap_dir / "data.json").write_text(json.dumps(data, indent=2))
    (snap_dir / "manifest.json").write_text(json.dumps(manifest, indent=2))
    return snap_dir

accounts = [
    {"source_account": "QBO-1000", "name": "Operating Cash", "kind": "Bank", "parent": None},
    {"source_account": "QBO-4000", "name": "SaaS Subscriptions", "kind": "Income", "parent": None},
    {"source_account": "QBO-5000", "name": "Engineering Salaries", "kind": "Expense", "parent": None},
]

def qbo_rows(period: str, cash: str, rev: str, sal: str):
    tb = [
        {"entity": "913035", "period_key": period, "source_account": "QBO-1000", "segments": {}, "debit": cash, "credit": "0", "currency": "USD", "basis": "activity", "source_locator": f"qbo:{period}:1000"},
        {"entity": "913035", "period_key": period, "source_account": "QBO-5000", "segments": {}, "debit": sal, "credit": "0", "currency": "USD", "basis": "activity", "source_locator": f"qbo:{period}:5000"},
        {"entity": "913035", "period_key": period, "source_account": "QBO-4000", "segments": {}, "debit": "0", "credit": rev, "currency": "USD", "basis": "activity", "source_locator": f"qbo:{period}:4000"},
    ]
    ctrl = [
        {"entity": "913035", "period_key": period, "source_account": "QBO-1000", "debit": cash, "credit": "0", "currency": "USD"},
        {"entity": "913035", "period_key": period, "source_account": "QBO-5000", "debit": sal, "credit": "0", "currency": "USD"},
        {"entity": "913035", "period_key": period, "source_account": "QBO-4000", "debit": "0", "credit": rev, "currency": "USD"},
    ]
    return tb, ctrl

tb1, ctrl1 = qbo_rows("2026-01", "80000.00", "120000.00", "40000.00")
tb2, ctrl2 = qbo_rows("2026-02", "85000.00", "130000.00", "45000.00")
snap1 = write_snapshot(WORK / "snaps" / "qbo_v1", "quickbooks", "913035", "qbo-2026-q1-v1", tb1 + tb2, ctrl1 + ctrl2, accounts)

# Propose shows unmapped accounts without writing
prop = json.loads(cli("connect", "propose", "connectors/qbo_sandbox.toml", "--snapshot", str(snap1)).stdout)
print("Proposed unmapped accounts:", prop["unmapped_accounts"])
assert len(prop["unmapped_accounts"]) == 3

# Sync refuses with FTERN_MAP
refused = cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap1), check=False)
print("Unmapped sync refusal:", refused.stderr.strip())
assert "FTERN_MAP" in refused.stderr
""",
    ),
    (
        "markdown",
        """## 3. Map Accounts, Dry-Run, Sync, Idempotency & Reloads

Once `account_map` is loaded, `ftern connect sync` proves all 3 tie-out identities, posts balanced entries with provenance URIs and `confidence = 1`, skips unchanged periods on re-sync, and posts append-only reversals when an open period changes.
""",
    ),
    (
        "code",
        """# Map QBO source accounts -> ftern chart of accounts
ws = ftern.open(WS_PATH, actor="demo")
ws.data("account_map", rows=[
    {"book": "mgmt", "source": "QBO-1000", "account": "1000"},
    {"book": "mgmt", "source": "QBO-4000", "account": "4000"},
    {"book": "mgmt", "source": "QBO-5000", "account": "5000"},
])
del ws  # close handle before CLI write

# 1. Dry-run preview
dry = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap1), "--dry-run").stdout)
print("Dry run:", [(p["period"], p["status"]) for p in dry["periods"]])
assert dry["identity_ok"] and all(p["status"] == "dry_run" for p in dry["periods"])

# 2. Real sync
rep = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap1)).stdout)
print("Initial sync:", [(p["period"], p["status"], p["entries_posted"]) for p in rep["periods"]])
assert rep["identity_ok"] and all(p["status"] == "new" for p in rep["periods"])

# 3. Idempotent re-sync (0 entries posted)
rep2 = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap1)).stdout)
print("Idempotent re-sync:", [(p["period"], p["status"], p["entries_posted"]) for p in rep2["periods"]])
assert all(p["status"] == "unchanged" and p["entries_posted"] == 0 for p in rep2["periods"])

# 4. Open-period revision in 2026-02 -> reversal + repost
tb2_rev, ctrl2_rev = qbo_rows("2026-02", "90000.00", "135000.00", "45000.00")
snap2 = write_snapshot(WORK / "snaps" / "qbo_v2", "quickbooks", "913035", "qbo-2026-q1-v2", tb1 + tb2_rev, ctrl1 + ctrl2_rev, accounts)
rep3 = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap2)).stdout)
print("Reload sync:", [(p["period"], p["status"], p["entries_reversed"], p["entries_posted"]) for p in rep3["periods"]])
by_p = {p["period"]: p for p in rep3["periods"]}
assert by_p["2026-01"]["status"] == "unchanged"
assert by_p["2026-02"]["status"] == "reloaded" and by_p["2026-02"]["entries_reversed"] == 1
""",
    ),
    (
        "markdown",
        """## 4. Guardrails: Control-Total Mismatch (`FTERN_IDENTITY`) & Hard-Closed Period (`FTERN_PERIOD_LOCK`)
""",
    ),
    (
        "code",
        """# 1. Control-total mismatch (1 cent off) -> FTERN_IDENTITY, commits nothing
bad_ctrl = [dict(c) for c in ctrl2_rev]
bad_ctrl[0]["debit"] = "90000.01"
snap_bad = write_snapshot(WORK / "snaps" / "qbo_bad", "quickbooks", "913035", "qbo-bad", tb2_rev, bad_ctrl, accounts)
err_id = cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap_bad), check=False)
print("Control mismatch:", err_id.stderr.strip())
assert "FTERN_IDENTITY" in err_id.stderr

# 2. Hard-close 2026-01 and try to change it -> FTERN_PERIOD_LOCK
ws = ftern.open(WS_PATH, actor="demo")
ws.data("period_status", book="mgmt", period="2026-01", status="hard_closed")
del ws

tb1_chg, ctrl1_chg = qbo_rows("2026-01", "81000.00", "121000.00", "40000.00")
snap_locked = write_snapshot(WORK / "snaps" / "qbo_locked", "quickbooks", "913035", "qbo-locked", tb1_chg, ctrl1_chg, accounts)
err_lock = cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap_locked), check=False)
print("Hard-closed reload:", err_lock.stderr.strip())
assert "FTERN_PERIOD_LOCK" in err_lock.stderr

# 3. Inspect connector status
st = json.loads(cli("connect", "status").stdout)
print("Connector status rows:", len(st["states"]))
assert len(st["states"]) == 2
""",
    ),
    (
        "markdown",
        """## 5. Run Records, ERP FX Rates & Zero-Balance Months

- **Run record:** every committed sync writes one `connect_sync` run to `ftern_run`, in the same transaction as its entries, with one row per entity and period (status, entries posted and reversed, lines). A dry run or a failed sync writes nothing.
- **FX rates:** QuickBooks multicurrency exchange rates as of each period end arrive in the snapshot as `closing` rates for that period. The sync loads them in the same transaction. A rate already loaded is skipped; a *different* rate for the same period is refused with `FTERN_OVERLAP`, because rates are append-only.
- **Zero-balance months:** a period listed in the manifest's `control_periods` but with no rows (every account is zero, and extracts omit zero rows) is still synced, so the ledger never keeps stale balances.
- **Default range:** a live `connect sync` without `--periods` covers every started period that is not `hard_closed`, plus the last hard-closed one. (This notebook replays snapshots offline, where the default is the whole snapshot.)
""",
    ),
    (
        "code",
        """# 1. Every committed sync so far left a run record (dry run and refused syncs did not)
ws = ftern.open(WS_PATH, actor="demo")
runs = ws.sql("SELECT run_id FROM ftern_run.run WHERE rule_id = 'connect_sync' ORDER BY seq")
print("connect_sync runs:", runs)
assert len(runs) == 3  # initial sync, idempotent re-sync, reload
del ws

# 2. A snapshot carrying the ERP's EUR/USD closing rate for February
fx_feb = [{"base": "EUR", "quote": "USD", "rate_type": "closing", "valid_from": "2026-02-01", "valid_to": "2026-03-01", "price": "1.0825"}]
snap_fx = write_snapshot(WORK / "snaps" / "qbo_fx", "quickbooks", "913035", "qbo-fx-1", tb2_rev, ctrl2_rev, accounts, fx_rates=fx_feb)
rep_fx = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap_fx)).stdout)
print("FX sync:", {"rates_added": rep_fx["rates_added"], "run_id": rep_fx["run_id"], "periods": [(p["period"], p["status"]) for p in rep_fx["periods"]]})
assert rep_fx["rates_added"] == 1

# Re-sync: the rate is already loaded, so nothing new is added
rep_fx2 = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap_fx)).stdout)
assert rep_fx2["rates_added"] == 0

# The ERP later reports a different February rate: refused, nothing committed
fx_changed = [dict(fx_feb[0], price="1.0900")]
snap_fx_bad = write_snapshot(WORK / "snaps" / "qbo_fx_bad", "quickbooks", "913035", "qbo-fx-2", tb2_rev, ctrl2_rev, accounts, fx_rates=fx_changed)
err_fx = cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap_fx_bad), check=False)
print("Conflicting FX rate:", err_fx.stderr.strip())
assert "FTERN_OVERLAP" in err_fx.stderr

# 3. March was extracted with complete controls but every account is zero
snap_zero = write_snapshot(WORK / "snaps" / "qbo_zero", "quickbooks", "913035", "qbo-zero", tb2_rev, ctrl2_rev, accounts,
                           fx_rates=fx_feb, control_periods=["2026-02", "2026-03"])
rep_zero = json.loads(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", str(snap_zero)).stdout)
by_p = {p["period"]: p for p in rep_zero["periods"]}
print("Zero-balance month:", [(p["period"], p["status"], p["entries_posted"]) for p in rep_zero["periods"]])
assert by_p["2026-02"]["status"] == "unchanged" and "2026-03" in by_p

# 4. The latest run record lists each period with its status
ws = ftern.open(WS_PATH, actor="demo")
detail = ws.sql(
    "SELECT CAST(d.row AS VARCHAR) AS row FROM ftern_run.detail d JOIN ftern_run.run r USING (run_id) "
    "WHERE r.rule_id = 'connect_sync' AND r.seq = (SELECT max(seq) FROM ftern_run.run WHERE rule_id = 'connect_sync') ORDER BY d.row_no"
)
print("Latest run detail:", detail)
assert len(detail) == 2
del ws
""",
    ),
    (
        "markdown",
        """## 6. Statements, Zero-Copy Arrow PyCapsule Interchange & Audit Verification

Verify that the synced actuals tie through `trial_balance_v1` and `income_statement_v1`, round-trip a Tern query via zero-copy Arrow PyCapsule (`query_stream` → `import_arrow`), and verify the SHA-256 audit chain.
""",
    ),
    (
        "code",
        """ws = ftern.open(WS_PATH, actor="demo")

tb = ws.run("trial_balance_v1", book="mgmt", period="2026-02")
assert tb.identity_ok
print("Trial balance 2026-02:", tb.summary)

inc = ws.run("income_statement_v1", book="mgmt", **{"from": "2026-01", "to": "2026-02"})
assert inc.identity_ok
print("Income statement Jan-Feb 2026:", inc.summary)

# Zero-copy Arrow PyCapsule export -> zero-copy import into staging.*
stream = ws.query_stream("query Revenue, Seats by Product where Time = @2026-01", versions=["Budget"])
print("ArrowStream:", stream)
n_imported = ws.import_arrow(stream, into="staging.budget_jan_snapshot")
assert n_imported == 2
staged = ws.sql("SELECT Product, Revenue::VARCHAR AS rev, Seats::VARCHAR AS seats FROM staging.budget_jan_snapshot ORDER BY Product")
print("Staged via zero-copy Arrow:", staged)

# Verify full SHA-256 hash-chained audit log
events = ws.verify()
print(f"Audit chain verified: {events} events intact")
assert events > 0

# Clean up temporary working directory
del ws
shutil.rmtree(WORK)
print("ALL CHECKS PASSED")
""",
    ),
]


def main() -> None:
    nb = nbf.v4.new_notebook()
    for kind, src in CELLS:
        if kind == "markdown":
            nb.cells.append(nbf.v4.new_markdown_cell(src.strip()))
        else:
            nb.cells.append(nbf.v4.new_code_cell(src.strip()))

    env = os.environ.copy()
    env["PYTHONPATH"] = str(REPO / "crates" / "ftern-py" / "python") + os.pathsep + env.get("PYTHONPATH", "")
    old_pp = os.environ.get("PYTHONPATH")
    os.environ["PYTHONPATH"] = env["PYTHONPATH"]
    try:
        client = NotebookClient(nb, timeout=180, kernel_name="python3", resources={"metadata": {"path": str(HERE)}})
        client.execute()
    finally:
        if old_pp is None:
            os.environ.pop("PYTHONPATH", None)
        else:
            os.environ["PYTHONPATH"] = old_pp

    nbf.write(nb, OUT)
    print(f"Wrote executed notebook to {OUT.relative_to(REPO)}")


if __name__ == "__main__":
    main()

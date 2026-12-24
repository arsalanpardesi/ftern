#!/usr/bin/env python3
"""Generate notebooks/erp-connectors/xero_sandbox.ipynb.

Unlike `make_notebook.py` (which executes offline synthetic snapshots), this script writes
the interactive Xero Demo Company + CPM/FP&A notebook without running live network cells.
Fill in `.env` (gitignored; see `.env.example`) and run the notebook in Jupyter to test
your live Xero connection and full budgeting, forecasting, scenario, sensitivity, and
governance workflow end-to-end.
"""
from __future__ import annotations

from pathlib import Path

import nbformat as nbf

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
OUT = HERE / "xero_sandbox.ipynb"

CELLS = [
    (
        "markdown",
        """# Xero Demo Company → Full CPM, Budgeting & Forecasting with ftern

Use this notebook to connect `ftern` live to a free **Xero Demo Company** (or any Xero organisation) and run a complete **FP&A / CPM workflow** directly on top of your live Xero actuals.

## Before you run

1. Sign up at [developer.xero.com](https://developer.xero.com) (free) and log into [go.xero.com](https://go.xero.com) once so your **Demo Company** is provisioned.
2. Under **My Apps → New App (Web app)**, add this Redirect URI:
   `http://localhost:8787/callback`
3. Copy `.env.example` to `.env` (`.env` is gitignored) and fill in:
   - `FTERN_XERO_CLIENT_ID`
   - `FTERN_XERO_CLIENT_SECRET`
   - `FTERN_CONNECT_CREDENTIALS` (defaults to `~/.config/ftern/credentials.json`, kept outside the repo with mode `0600`)
   - Optional: `FTERN_XERO_TENANT_ID` (if omitted, Step 2 fetches your Demo Company's Tenant ID automatically from `https://api.xero.com/connections` right after OAuth)
4. **Install `ftern` (no source checkout or Rust build required):**
   - **Python FP&A / CPM engine (Part B):** installed automatically from **PyPI** (`pip install "ftern>=0.2.0"`) by the first code cell below.
   - **Host-only ERP connector CLI (Part A — `ftern connect`):** `ftern-connect` is intentionally host-only (not bundled in the Python wheel so agents/sandboxes cannot make outbound network calls). Install the `ftern` CLI once via either:
     - Download a prebuilt archive from [GitHub Releases](https://github.com/arsalanpardesi/ftern/releases/latest) and place `ftern` on your `PATH` (or set `FTERN_BIN`), **or**
     - `cargo install ftern-cli --version 0.2.0 --locked`

## What this notebook covers

**Part A — Live Xero Sync (host-only `ftern connect` CLI)**
1. **PyPI `ftern` install, CLI check & `.env` loading** (never prints secrets)
2. **Host-only network gate** (`allow_remote_sources = false` refuses live calls until explicitly enabled)
3. **OAuth 2.0 loopback flow** (`ftern connect auth` on `http://localhost:8787/callback`) + automatic Tenant ID discovery via `/connections`
4. **Live connectivity check** (`ftern connect test` → reads `/Organisation`)
5. **Chart of accounts discovery & mapping** (`ftern connect propose` → `account_map`)
6. **Dry-run tie-out, live sync with immutable SHA-256 snapshot, idempotent replay & actual statements**

**Part B — Full CPM, Budgeting, Forecasting & Governance on Top of Xero (PyPI `ftern` Python API)**
7. **Driver-based Budget calibrated from live Xero actuals**, top-down **spread**, **hold + breakback**, KPI queries & formula lineage (`ws.explain`)
8. **Period close & integrated Three-Statement Budget + Cash Forecast** (`close_period_v1`, `plan_postings_v1`, `income_statement_v1`, `balance_sheet_v1`, `cash_flow_indirect_v1`, `cash_forecast_v1`)
9. **Rolling Forecast & Exact Cost Allocation** (`rolling_forecast_v1`, `allocate_v1`)
10. **Multi-Scenario Modeling (`Budget` vs `Downside` vs `Upside`), Variance Explain, Waterfall Bridge & 2D/Tornado Sensitivity** (`variance_explain_v1`, `waterfall_v1`, `sensitivity_v1`)
11. **CPM Governance & Board Pack:** version diff (`ws.diff`), automated close/plan health review (`review_v1`), workspace KPI functions (`ws.define_function`), version lock (`FTERN_VERSION_LOCK`), time travel (`ws.as_recorded`), Excel `.xlsx` exports (`ws.export_statement` / `ws.export_query`), guarded read-only SQL (`ws.sql`) & SHA-256 audit verification (`ws.verify`)
""",
    ),
    (
        "code",
        """import base64
import datetime
import importlib.metadata
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import webbrowser
from decimal import Decimal as D, ROUND_HALF_EVEN
from pathlib import Path

# 1. Install/upgrade ftern>=0.2.0 from PyPI if missing or older (used directly for all Part B CPM/FP&A cells)
def _ver_tuple(v: str) -> tuple[int, ...]:
    return tuple(int(x) for x in re.findall(r"\\d+", v)[:3])


if importlib.util.find_spec("ftern") is None or _ver_tuple(importlib.metadata.version("ftern")) < (0, 2, 0):
    subprocess.check_call([sys.executable, "-m", "pip", "install", "-q", "--upgrade", "ftern>=0.2.0"])
import ftern


# 2. Locate an ftern>=0.2.0 CLI binary with `ftern connect` (used for host-only Part A; no repo checkout needed)
def _cli_supports_connect(path: Path) -> bool:
    res = subprocess.run([str(path), "connect", "--help"], capture_output=True, text=True)
    return res.returncode == 0


def find_ftern_cli() -> Path:
    found_old: list[str] = []
    candidates: list[Path] = []

    env_bin = os.environ.get("FTERN_BIN", "").strip()
    if env_bin:
        p = Path(os.path.expanduser(env_bin)).resolve()
        if not p.exists():
            raise RuntimeError(f"FTERN_BIN points to a missing file: {p}")
        candidates.append(p)

    on_path = shutil.which("ftern")
    if on_path:
        candidates.append(Path(on_path).resolve())

    cargo_bin = Path.home() / ".cargo" / "bin" / ("ftern.exe" if os.name == "nt" else "ftern")
    if cargo_bin.exists():
        candidates.append(cargo_bin.resolve())

    # Optional fallback if running inside a local source checkout
    cur = Path.cwd().resolve()
    while True:
        if (cur / "Cargo.toml").exists():
            local = [
                p
                for p in [cur / "target" / "release" / "ftern", cur / "target" / "debug" / "ftern"]
                if p.exists()
            ]
            if local:
                candidates.append(max(local, key=lambda p: p.stat().st_mtime).resolve())
            break
        if cur == cur.parent:
            break
        cur = cur.parent

    seen: set[Path] = set()
    for p in candidates:
        if p in seen:
            continue
        seen.add(p)
        if _cli_supports_connect(p):
            return p
        ver = subprocess.run([str(p), "--version"], capture_output=True, text=True).stdout.strip() or "unknown"
        found_old.append(f"{p} ({ver})")

    note = f"Found older ftern CLI(s) without `ftern connect`: {', '.join(found_old)}\\n" if found_old else ""
    raise RuntimeError(
        f"{note}Could not find an `ftern>=0.2.0` CLI binary (needed for host-only `ftern connect` in Part A).\\n"
        "Install/upgrade without cloning or building the source repo via either:\\n"
        "  1. Prebuilt binary: https://github.com/arsalanpardesi/ftern/releases/latest (put `ftern` on PATH or set FTERN_BIN)\\n"
        "  2. crates.io:       cargo install ftern-cli --version 0.2.0 --locked"
    )


FTERN = find_ftern_cli()


# 3. Load .env (searches current directory upwards; reloads edited non-empty values; never prints secrets)
def find_env_file() -> Path:
    cur = Path.cwd().resolve()
    while True:
        cand = cur / ".env"
        if cand.exists():
            return cand
        if cur == cur.parent:
            return Path.cwd().resolve() / ".env"
        cur = cur.parent


def load_dotenv(path: Path) -> dict[str, str]:
    loaded: dict[str, str] = {}
    if not path.exists():
        return loaded
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export "):].strip()
        key, sep, val = line.partition("=")
        if not sep:
            continue
        key = key.strip()
        val = val.strip()
        if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
            val = val[1:-1]
        if val:
            os.environ[key] = val
            loaded[key] = val
    return loaded


ENV_FILE = find_env_file()
load_dotenv(ENV_FILE)

# Expand ~ in FTERN_CONNECT_CREDENTIALS (Rust reads the raw path without shell tilde expansion)
cred_raw = os.environ.get("FTERN_CONNECT_CREDENTIALS") or "~/.config/ftern/credentials.json"
CRED_PATH = Path(os.path.expanduser(cred_raw)).resolve()
os.environ["FTERN_CONNECT_CREDENTIALS"] = str(CRED_PATH)

TENANT_ID = re.sub(r"\\s+", "", os.environ.get("FTERN_XERO_TENANT_ID", ""))
HAS_CLIENT_ID = bool(os.environ.get("FTERN_XERO_CLIENT_ID", "").strip())
HAS_CLIENT_SECRET = bool(os.environ.get("FTERN_XERO_CLIENT_SECRET", "").strip())
HAS_ACCESS_TOKEN = bool(os.environ.get("FTERN_XERO_ACCESS_TOKEN", "").strip())
HAS_ENV_TOKENS = bool(
    HAS_ACCESS_TOKEN
    or os.environ.get("FTERN_XERO_REFRESH_TOKEN", "").strip()
)

print(
    f"Python {sys.version.split()[0]} | ftern {importlib.metadata.version('ftern')} (PyPI) | "
    f"spec {ftern.spec_version()}"
)
print("ftern CLI (Part A):       ", FTERN)
print(".env file:                ", ENV_FILE if ENV_FILE.exists() else "MISSING (copy .env.example to .env)")
print("FTERN_XERO_CLIENT_ID:     ", "[SET]" if HAS_CLIENT_ID else "[MISSING]")
print("FTERN_XERO_CLIENT_SECRET: ", "[SET]" if HAS_CLIENT_SECRET else "[MISSING]")
print(
    "FTERN_XERO_TENANT_ID:     ",
    f"[SET] (...{TENANT_ID[-4:]})" if len(TENANT_ID) >= 4 else ("[SET]" if TENANT_ID else "(auto-detect after OAuth)"),
)
print("FTERN_CONNECT_CREDENTIALS:", CRED_PATH)
print("Env tokens supplied:      ", "yes" if HAS_ENV_TOKENS else "no (will use OAuth flow / credentials file)")

missing = []
if not HAS_ACCESS_TOKEN:
    if not HAS_CLIENT_ID:
        missing.append("FTERN_XERO_CLIENT_ID")
    if not HAS_CLIENT_SECRET:
        missing.append("FTERN_XERO_CLIENT_SECRET")
if missing:
    raise RuntimeError(
        f"Missing required variables in {ENV_FILE}: {', '.join(missing)}. "
        "Fill them in .env (see .env.example) and re-run this cell."
    )
""",
    ),
    (
        "markdown",
        """## 1. Initialize Workspace, CPM Driver Model, and Xero Connector Config

Creates a scratch workspace outside the git repo (`/tmp/ftern_xero_sandbox`), loads a complete Tern 1.0 CPM model (`model.tern` + `functions.tern`) with five versions (`Actual`, `Fcst`, `Budget`, `Downside`, `Upside`), writes `connectors/xero_demo.toml` (no secrets), verifies the `allow_remote_sources` gate refuses live calls while disabled, and then enables it as host.
""",
    ),
    (
        "code",
        """# Working directory outside the git repo so snapshots, exports, and workspaces stay out of git status
WORK = Path(tempfile.gettempdir()) / "ftern_xero_sandbox"
RESET_WORKSPACE = True  # set False to keep an existing workspace across runs

# Period range to sync from Xero: reads FTERN_XERO_PERIODS from .env, or defaults to last 3 completed months
def default_last_three_months() -> str:
    today = datetime.date.today()
    months = []
    y, m = today.year, today.month
    for _ in range(3):
        m -= 1
        if m == 0:
            m = 12
            y -= 1
        months.append(f"{y:04d}-{m:02d}")
    return f"{months[-1]}..{months[0]}"


def expand_ym_range(spec: str) -> list[str]:
    a, b = spec.split("..")
    y, m = int(a[:4]), int(a[5:7])
    ey, em = int(b[:4]), int(b[5:7])
    out = []
    while (y, m) <= (ey, em):
        out.append(f"{y:04d}-{m:02d}")
        m += 1
        if m > 12:
            m = 1
            y += 1
    return out


PERIODS = os.environ.get("FTERN_XERO_PERIODS", "").strip() or default_last_three_months()
SYNCED_MONTHS = expand_ym_range(PERIODS)
P_FROM, P_TO = SYNCED_MONTHS[0], SYNCED_MONTHS[-1]

CUR_YEAR = int(P_TO[:4])
CUR_YY = CUR_YEAR % 100
PLAN_YEAR = CUR_YEAR + 1
PLAN_YY = PLAN_YEAR % 100
PLAN_FY = f"@FY{PLAN_YY:02d}"
CUR_FY = f"@FY{CUR_YY:02d}"
# For rolling_forecast_v1, ensure at least one forecast month remains in CUR_FY
FCST_ACTUALS_THROUGH = P_TO if int(P_TO[5:7]) < 12 else f"{CUR_YEAR:04d}-11"
PLAN_MONTHS = [f"{PLAN_YEAR:04d}-{m:02d}" for m in range(1, 13)]

CONNECTOR_NAME = "xero_demo"
CONNECTOR_CFG = Path("connectors") / f"{CONNECTOR_NAME}.toml"

if RESET_WORKSPACE and WORK.exists():
    shutil.rmtree(WORK)
WORK.mkdir(parents=True, exist_ok=True)

WS_PATH = WORK / "xero_sandbox.ftern"
MODEL_DIR = WORK / "model"
MODEL_DIR.mkdir(exist_ok=True)

FUNCTIONS_TERN = '''# Pure reusable FP&A KPI functions
fn gross_margin(rev: money<C>, cogs: money<C>) -> number = safe_div(rev - cogs, rev, else: blank)
fn pct_of_rev(part: money<C>, rev: money<C>) -> number = safe_div(part, rev, else: blank)
'''

MODEL_TERN = f'''tern 1.0
model xero_sandbox_cpm
uses pack fpa_v1

calendar Fiscal = monthly(start: 2022-01-01, end: 2030-01-01, fiscal_year_start: Jan)
time Time = Fiscal

dimension Entity {{ member US name "Xero Demo Company" {{ currency: "USD" }} }}

dimension Account {{
  member "1000" name "Cash and Bank"             {{ type: asset, cf_class: cash, monetary: true, tags: "cash" }}
  member "1100" name "Accounts Receivable"       {{ type: asset, cf_class: operating, monetary: true, tags: "ar" }}
  member "1200" name "Other Current Assets"      {{ type: asset, cf_class: operating }}
  member "1500" name "Fixed Assets"              {{ type: asset, cf_class: investing }}
  member "1510" name "Accumulated Depreciation"  {{ type: contra_asset, cf_class: non_cash, tags: "accumulated_depreciation" }}
  member "1600" name "Other Assets"              {{ type: asset, cf_class: investing }}
  member "2000" name "Accounts Payable"          {{ type: liability, cf_class: operating, monetary: true, tags: "ap" }}
  member "2050" name "Credit Cards"              {{ type: liability, cf_class: operating, monetary: true }}
  member "2100" name "Other Current Liabilities" {{ type: liability, cf_class: operating, monetary: true }}
  member "2500" name "Long Term Liabilities"     {{ type: liability, cf_class: financing, monetary: true }}
  member "3000" name "Equity"                    {{ type: equity, cf_class: financing }}
  member "3100" name "Retained Earnings"         {{ type: equity, cf_class: financing, tags: "retained_earnings" }}
  member "3200" name "Current Year Earnings"     {{ type: equity, cf_class: financing, tags: "current_year_earnings" }}
  member "4000" name "Operating Revenue"         {{ type: revenue }}
  member "4100" name "Other Income"              {{ type: revenue }}
  member "5000" name "Cost of Goods Sold"        {{ type: expense }}
  member "6000" name "Operating Expenses"        {{ type: expense }}
  member "6100" name "Other Expenses"            {{ type: expense }}
  member "6200" name "Depreciation"              {{ type: expense, tags: "depreciation" }}
}}

version Actual   kind actual
version Fcst     kind forecast horizon {CUR_FY} actuals_through @{FCST_ACTUALS_THROUGH} opening Actual
version Budget   kind budget   horizon {PLAN_FY} opening Actual
version Downside kind scenario parent Budget
version Upside   kind scenario parent Budget

# Driver inputs (calibrated from synced Xero actuals)
input BaseRevenue:      money<USD> over [Time]
input RevenueGrowth:    number     over [Time] default 0
input CogsRatio:        number     over [Time] default 0
input OpexRatio:        number     over [Time] default 0
input OtherExpensePlan: money<USD> over [Time] default 0 USD
input CollectionRate:   number     over [Time] default 0.85
input PayableRate:      number     over [Time] default 0.90
input Capex:            money<USD> over [Time] default 0 USD
input DepExpense:       money<USD> over [Time] default 0 USD

# Driver-based P&L and cash measures (exact decimals, rounded to cents)
measure PlanRevenue:      money<USD> over [Time] round 2 = BaseRevenue * (1 + RevenueGrowth)
measure PlanCogs:         money<USD> over [Time] round 2 = PlanRevenue * CogsRatio
measure PlanGrossProfit:  money<USD> over [Time] = PlanRevenue - PlanCogs
measure PlanOpex:         money<USD> over [Time] round 2 = PlanRevenue * OpexRatio
measure PlanEbitda:       money<USD> over [Time] = PlanGrossProfit - PlanOpex
measure PlanEbit:         money<USD> over [Time] = PlanEbitda - DepExpense
measure PlanNetIncome:    money<USD> over [Time] = PlanEbit - OtherExpensePlan

# Working capital & cash flow drivers
measure PlanCollections:  money<USD> over [Time] round 2 = PlanRevenue * CollectionRate + prev(PlanRevenue, default: 0 USD) * (1 - CollectionRate)
measure PlanPayments:     money<USD> over [Time] round 2 = (PlanCogs + PlanOpex) * PayableRate + prev(PlanCogs + PlanOpex, default: 0 USD) * (1 - PayableRate)
measure FreeCashFlow:     money<USD> over [Time] = PlanCollections - PlanPayments - OtherExpensePlan - Capex

# Ratios & governance checks
metric GrossMarginPct:     number = gross_margin(PlanRevenue, PlanCogs)
metric EbitdaMarginPct:    number = pct_of_rev(PlanEbitda, PlanRevenue)
metric NetMarginPct:       number = pct_of_rev(PlanNetIncome, PlanRevenue)
check PositiveRevenue:     PlanRevenue >= 0 USD
check ReasonableCogsRatio: CogsRatio >= 0 and CogsRatio <= 1

# Double-entry plan postings (every entry balances; drives integrated 3-statement Budget + cash forecast)
post PlanRevenue      dr AccountsReceivable cr OperatingRevenue
post PlanCollections  dr CashAndBank        cr AccountsReceivable
post PlanCogs         dr CostOfGoodsSold    cr AccountsPayable
post PlanOpex         dr OperatingExpenses  cr AccountsPayable
post PlanPayments     dr AccountsPayable    cr CashAndBank
post OtherExpensePlan dr OtherExpenses      cr CashAndBank
post Capex            dr FixedAssets        cr CashAndBank
post DepExpense       dr Depreciation       cr AccumulatedDepreciation

statement IncomeStatement kind income {{
  line Revenue = accounts(keys: ["4000"])
  line COGS = accounts(keys: ["5000"])
  subtotal GrossProfit = Revenue - COGS
  line OpEx = accounts(keys: ["6000"])
  subtotal EBITDA = GrossProfit - OpEx
  line Depreciation = accounts(keys: ["6200"])
  subtotal OperatingIncome = EBITDA - Depreciation
  line OtherIncome = accounts(keys: ["4100"])
  line OtherExpense = accounts(keys: ["6100"])
  subtotal NetIncome = OperatingIncome + OtherIncome - OtherExpense
}}
'''
(MODEL_DIR / "functions.tern").write_text(FUNCTIONS_TERN, encoding="utf-8")
(MODEL_DIR / "model.tern").write_text(MODEL_TERN, encoding="utf-8")


def cli(*args, check: bool = True):
    res = subprocess.run(
        [str(FTERN), "--ws", str(WS_PATH), *[str(a) for a in args]],
        capture_output=True,
        text=True,
        cwd=str(WORK),
        env=os.environ.copy(),
    )
    if check and res.returncode != 0:
        raise RuntimeError(
            f"ftern {' '.join(str(a) for a in args)} failed (exit {res.returncode}):\\n"
            f"{res.stderr or res.stdout}"
        )
    return res


def money_dec(val) -> D:
    if isinstance(val, ftern.Money):
        return val.amount
    if isinstance(val, D):
        return val
    return D(str(val).split()[0])


def print_table(rows: list[dict], columns: list[str] | None = None) -> None:
    if not rows:
        print("(no rows)")
        return
    cols = columns or list(rows[0].keys())
    str_rows = [[str(r.get(c, "")) for c in cols] for r in rows]
    widths = [max(len(c), *(len(r[i]) for r in str_rows)) for i, c in enumerate(cols)]
    print("  " + " | ".join(c.ljust(widths[i]) for i, c in enumerate(cols)))
    print("  " + "-+-".join("-" * w for w in widths))
    for r in str_rows:
        print("  " + " | ".join(r[i].ljust(widths[i]) for i in range(len(cols))))


# Load model into workspace
print(cli("load", str(MODEL_DIR)).stdout.strip())

# Create starter Xero connector mapping (no secrets; placeholder replaced with Tenant ID after OAuth if omitted)
initial_account = TENANT_ID or "placeholder"
if not (WORK / CONNECTOR_CFG).exists():
    print(
        cli(
            "connect",
            "add",
            "xero",
            "--name",
            CONNECTOR_NAME,
            "--account",
            initial_account,
            "--env",
            "sandbox",
        ).stdout.strip()
    )

# Confirm network gate refuses live calls while allow_remote_sources = false
if "false" in cli("allow-remote-sources").stdout:
    denied = cli("connect", "test", str(CONNECTOR_CFG), check=False)
    assert denied.returncode != 0 and "FTERN_GUARD" in denied.stderr
    print("Security gate confirmed (refused while disabled):", denied.stderr.strip())
    print(cli("allow-remote-sources", "true").stdout.strip())
else:
    print(cli("allow-remote-sources").stdout.strip())

print("\\nWork directory:", WORK)
print(f"Sync periods:   {PERIODS}  |  Forecast horizon: {CUR_FY} (actuals through {FCST_ACTUALS_THROUGH})  |  Budget horizon: {PLAN_FY}")
""",
    ),
    (
        "markdown",
        """## 2. Authenticate with Xero (`ftern connect auth`) & Discover Tenant ID

Runs the one-shot OAuth 2.0 loopback flow on `http://localhost:8787/callback` and saves rotated tokens to `FTERN_CONNECT_CREDENTIALS` (mode `0600`).

- Make sure `http://localhost:8787/callback` is registered as a Redirect URI in your Xero Web App.
- When you run this cell, it prints the Xero login URL and opens it in your browser (set `OPEN_BROWSER = False` to open it manually).
- Sign in to Xero, select your **Demo Company**, and click **Allow access**.
- If `FTERN_XERO_TENANT_ID` was not set in `.env`, this cell automatically queries `https://api.xero.com/connections` with the saved token and writes the Demo Company's `tenantId` UUID into `connectors/xero_demo.toml`.
""",
    ),
    (
        "code",
        """AUTH_PORT = 8787
OPEN_BROWSER = True
FORCE_REAUTH = False


def read_saved_entry(cred_path: Path, connector_name: str) -> dict:
    if not cred_path.exists():
        return {}
    try:
        return json.loads(cred_path.read_text(encoding="utf-8")).get(connector_name, {})
    except Exception:
        return {}


saved = read_saved_entry(CRED_PATH, CONNECTOR_NAME)
already_authed = HAS_ENV_TOKENS or bool(saved.get("refresh_token") or saved.get("access_token"))

if already_authed and not FORCE_REAUTH:
    print(
        f"Existing credentials detected for {CONNECTOR_NAME!r} "
        f"(set FORCE_REAUTH = True to re-authorize)."
    )
else:
    cmd = [
        str(FTERN),
        "--ws",
        str(WS_PATH),
        "connect",
        "auth",
        str(CONNECTOR_CFG),
        "--port",
        str(AUTH_PORT),
    ]
    print(f"Starting OAuth loopback listener on http://localhost:{AUTH_PORT}/callback ...", flush=True)
    proc = subprocess.Popen(
        cmd,
        cwd=str(WORK),
        env=os.environ.copy(),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        bufsize=1,
    )
    opened = False
    assert proc.stdout is not None
    for line in proc.stdout:
        print(line, end="", flush=True)
        if OPEN_BROWSER and not opened:
            m = re.search(r"https://login\\.xero\\.com/\\S+", line)
            if m:
                opened = True
                webbrowser.open(m.group(0))
    rc = proc.wait()
    if rc != 0:
        raise RuntimeError(f"ftern connect auth failed (exit {rc})")
    print("Tokens persisted to:", CRED_PATH)

def fetch_xero_connections(token: str) -> list[dict]:
    req = urllib.request.Request(
        "https://api.xero.com/connections",
        headers={"Authorization": f"Bearer {token}", "Accept": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def refresh_xero_token_if_needed(cred_path: Path, connector_name: str) -> str:
    # Refresh an expired Xero access token using the saved refresh_token and persist the rotated tokens.
    entry = read_saved_entry(cred_path, connector_name)
    rt = os.environ.get("FTERN_XERO_REFRESH_TOKEN", "").strip() or entry.get("refresh_token", "")
    cid = os.environ.get("FTERN_XERO_CLIENT_ID", "").strip()
    csec = os.environ.get("FTERN_XERO_CLIENT_SECRET", "").strip()
    if not (rt and cid and csec):
        raise RuntimeError(
            "Saved Xero access token expired and cannot be refreshed automatically; "
            "set FORCE_REAUTH = True and re-run this cell."
        )
    basic = base64.b64encode(f"{cid}:{csec}".encode("utf-8")).decode("ascii")
    body = urllib.parse.urlencode({"grant_type": "refresh_token", "refresh_token": rt}).encode("utf-8")
    req = urllib.request.Request(
        "https://identity.xero.com/connect/token",
        data=body,
        headers={
            "Authorization": f"Basic {basic}",
            "Content-Type": "application/x-www-form-urlencoded",
            "Accept": "application/json",
        },
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        tok = json.loads(resp.read().decode("utf-8"))
    new_access = tok["access_token"]
    new_refresh = tok.get("refresh_token", rt)
    expires_in = int(tok.get("expires_in", 1800))
    if cred_path.exists():
        all_creds = json.loads(cred_path.read_text(encoding="utf-8"))
    else:
        all_creds = {}
    all_creds[connector_name] = {
        **entry,
        "access_token": new_access,
        "refresh_token": new_refresh,
        "expires_at": int(time.time()) + expires_in,
    }
    cred_path.parent.mkdir(parents=True, exist_ok=True)
    tmp = cred_path.with_suffix(".tmp")
    tmp.write_text(json.dumps(all_creds, indent=2), encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(cred_path)
    return new_access


# Auto-discover Xero Tenant ID via https://api.xero.com/connections if not already supplied in .env
if not TENANT_ID:
    token = os.environ.get("FTERN_XERO_ACCESS_TOKEN", "").strip() or read_saved_entry(CRED_PATH, CONNECTOR_NAME).get("access_token", "")
    assert token, "No Xero access token found; set FORCE_REAUTH = True and re-run this cell."
    try:
        conns = fetch_xero_connections(token)
    except urllib.error.HTTPError as e:
        if e.code != 401:
            raise
        print("Saved Xero access token expired; refreshing via refresh_token...")
        token = refresh_xero_token_if_needed(CRED_PATH, CONNECTOR_NAME)
        conns = fetch_xero_connections(token)
    assert conns, "No Xero organisations authorized; re-run with FORCE_REAUTH = True and select Demo Company."
    print(f"\\nFound {len(conns)} authorized Xero organisation(s):")
    for c in conns:
        tid = c.get("tenantId", "")
        print(f"  - {c.get('tenantName', 'unknown')} (tenantId=...{tid[-6:]})")
    # Prefer Demo Company when multiple organisations are connected
    chosen = next((c for c in conns if "demo" in c.get("tenantName", "").lower()), conns[0])
    TENANT_ID = chosen["tenantId"]
    cfg_path = WORK / CONNECTOR_CFG
    cfg_path.write_text(cfg_path.read_text(encoding="utf-8").replace("placeholder", TENANT_ID), encoding="utf-8")
    print(f"Selected {chosen.get('tenantName')!r} and updated {CONNECTOR_CFG}.")
""",
    ),
    (
        "markdown",
        """## 3. Test Live Connection (`ftern connect test`)

Authenticates (automatically refreshing the access token if needed) and reads `/api.xro/2.0/Organisation` from your Xero Demo Company without writing anything to the workspace.
""",
    ),
    (
        "code",
        """test_res = json.loads(cli("connect", "test", str(CONNECTOR_CFG)).stdout)
print(json.dumps(test_res, indent=2))
assert test_res.get("ok") is True
print(f"\\nConnected to Xero organisation: {test_res.get('organisation')}")
""",
    ),
    (
        "markdown",
        """## 4. Discover Accounts (`ftern connect propose`) & Load `account_map`

`ftern connect propose` extracts the Xero chart of accounts (`Code` when set, otherwise `AccountID`) and trial balance for `PERIODS` (read-only) and reports every unmapped source account.

The cell below maps every standard Xero `Account.Type` (`BANK`, `CURRENT`, `FIXED`, `CURRLIAB`, `TERMLIAB`, `EQUITY`, `REVENUE`, `SALES`, `OTHERINCOME`, `DIRECTCOSTS`, `EXPENSE`, `OVERHEADS`, `DEPRECIATN`, etc.) to the chart of accounts in `model.tern`. Add any custom override to `MANUAL_ACCOUNT_MAP` if needed.
""",
    ),
    (
        "code",
        """# Optional explicit overrides: {xero_source_account: ftern_account_code}
MANUAL_ACCOUNT_MAP: dict[str, str] = {}

XERO_TYPE_TO_ACCOUNT = {
    "BANK": "1000",
    "CURRENT": "1200",
    "INVENTORY": "1200",
    "PREPAYMENT": "1200",
    "FIXED": "1500",
    "NONCURRENT": "1600",
    "CURRLIAB": "2100",
    "LIABILITY": "2100",
    "PAYGLIABILITY": "2100",
    "SUPERANNUATIONLIABILITY": "2100",
    "TERMLIAB": "2500",
    "EQUITY": "3000",
    "REVENUE": "4000",
    "SALES": "4000",
    "OTHERINCOME": "4100",
    "DIRECTCOSTS": "5000",
    "EXPENSE": "6000",
    "OVERHEADS": "6000",
    "WAGESEXPENSE": "6000",
    "SUPERANNUATIONEXPENSE": "6000",
    "DEPRECIATN": "6200",
}

prop = json.loads(cli("connect", "propose", str(CONNECTOR_CFG), "--periods", PERIODS).stdout)
unmapped = prop.get("unmapped_accounts", [])
print(f"Discovered {len(unmapped)} unmapped Xero accounts for {PERIODS}")

rows_to_load = []
unresolved = []
for acct in unmapped:
    src = acct["source_account"]
    name = acct.get("name", "")
    kind = acct.get("kind", "").upper()
    lname = name.lower()

    if src in MANUAL_ACCOUNT_MAP:
        target = MANUAL_ACCOUNT_MAP[src]
    elif kind == "CURRENT" and "receivable" in lname:
        target = "1100"
    elif kind == "FIXED" and ("accumulated" in lname or "less accum" in lname):
        target = "1510"
    elif kind == "CURRLIAB" and "payable" in lname:
        target = "2000"
    elif kind == "EQUITY" and "retained earnings" in lname:
        target = "3100"
    else:
        target = XERO_TYPE_TO_ACCOUNT.get(kind)

    if target:
        rows_to_load.append({"book": "mgmt", "source": src, "account": target})
    else:
        unresolved.append(acct)

# Print a compact sample (first 15 rows)
for acct in unmapped[:15]:
    src = acct["source_account"]
    target = next((r["account"] for r in rows_to_load if r["source"] == src), "UNMAPPED")
    print(f"  {src:>8} | {acct.get('kind', ''):<16} | {acct.get('name', ''):<38} -> {target}")
if len(unmapped) > 15:
    print(f"  ... ({len(unmapped) - 15} more accounts)")

if unresolved:
    print("\\nUnresolved accounts (add them to MANUAL_ACCOUNT_MAP above and re-run):")
    print(json.dumps(unresolved, indent=2))
    raise RuntimeError(f"{len(unresolved)} account(s) need an explicit mapping in MANUAL_ACCOUNT_MAP")

if rows_to_load:
    res = json.loads(
        cli("call", "data", json.dumps({"kind": "account_map", "rows": rows_to_load})).stdout
    )
    assert res.get("ok") is True, res
    print(f"\\nLoaded {len(rows_to_load)} account_map rows into book 'mgmt'.")
else:
    print("\\nAll Xero accounts are already mapped.")
""",
    ),
    (
        "markdown",
        """## 5. Dry-Run Tie-Out, Live Sync with Snapshot Archive & Idempotent Re-Sync

1. `--dry-run` proves every accounting identity (Xero `TrialBalance` report `Total` row check, snapshot tie, and load tie) without committing anything.
2. Live `sync --save-snapshot` archives the immutable content-addressed snapshot (`manifest.json` + `data.json` with SHA-256, including Xero Tracking Categories) and commits balanced journal entries in one transaction.
3. Re-running `sync` against the archived snapshot verifies idempotency (`status == "unchanged"`, `entries_posted == 0`).
""",
    ),
    (
        "code",
        """SNAP_DIR = WORK / "snapshots" / f"xero_{PERIODS.replace('..', '_to_')}"

# 1. Dry-run tie-out (writes nothing)
dry = json.loads(
    cli("connect", "sync", str(CONNECTOR_CFG), "--periods", PERIODS, "--dry-run").stdout
)
print("Dry-run identity_ok:", dry["identity_ok"], "| periods:", [(p["period"], p["status"]) for p in dry["periods"]])
assert dry["identity_ok"], "Dry-run tie-out failed"

# 2. Live sync + archive immutable SHA-256 snapshot
if SNAP_DIR.exists():
    shutil.rmtree(SNAP_DIR)
rep = json.loads(
    cli(
        "connect",
        "sync",
        str(CONNECTOR_CFG),
        "--periods",
        PERIODS,
        "--save-snapshot",
        str(SNAP_DIR),
    ).stdout
)
print("Live sync committed: run_id =", rep["run_id"], "| periods:", [(p["period"], p["status"], p["lines"]) for p in rep["periods"]])
assert rep["identity_ok"]

# 3. Offline replay of the exact archived snapshot -> idempotent (0 entries posted)
replay = json.loads(
    cli("connect", "sync", str(CONNECTOR_CFG), "--snapshot", str(SNAP_DIR)).stdout
)
print("Idempotent replay:  ", [(p["period"], p["status"], p["entries_posted"]) for p in replay["periods"]])
assert all(p["status"] == "unchanged" and p["entries_posted"] == 0 for p in replay["periods"])
""",
    ),
    (
        "markdown",
        """## 6. Inspect Synced Xero Actuals via PyPI `ftern` (Statements & Snapshot Manifest)

From this point forward, we open the synced `.ftern` workspace directly in-process using the **PyPI `ftern` Python package** (`ws = ftern.open(WS_PATH)`). Every figure returns as an exact `ftern.Money` / `Decimal` value—no subprocess calls needed.

*(Note: DuckDB holds a single-writer lock while `ws` is open; if you re-run Part A `ftern connect` commands later, run `del ws` or restart from Step 1 first.)*
""",
    ),
    (
        "code",
        """ws = ftern.open(WS_PATH)

tb_act = ws.run("trial_balance_v1", book="mgmt", period=P_TO)
assert tb_act.identity_ok
print(f"Actual Trial Balance ({P_TO}): debit={tb_act.summary['total_debit']} == credit={tb_act.summary['total_credit']}")

inc_act = ws.run("income_statement_v1", book="mgmt", **{"from": P_FROM, "to": P_TO})
assert inc_act.identity_ok
print(f"\\nActual Income Statement ({P_FROM}..{P_TO}):")
act_lines = {}
for row in inc_act.first_page:
    vals = list(row.values())
    act_lines[vals[0]] = money_dec(vals[1])
    print(f"  {vals[0]:<18} {str(vals[1]):>16}")

bs_act = ws.run("balance_sheet_v1", book="mgmt", period=P_TO)
assert bs_act.identity_ok
print(
    f"\\nActual Balance Sheet ({P_TO}): assets={bs_act.summary['assets']} | "
    f"liabilities={bs_act.summary['liabilities']} | equity={bs_act.summary['equity']} "
    f"(CYE={bs_act.summary['current_year_earnings']})"
)

manifest = json.loads((SNAP_DIR / "manifest.json").read_text(encoding="utf-8"))
print(f"\\nArchived snapshot: {manifest['snapshot_id']} | sha256={manifest['content_sha256'][:16]}... | counts={manifest['row_counts']}")
""",
    ),
    (
        "markdown",
        """---
# Part B — Full CPM, Budgeting, Forecasting & Governance on Top of Xero

Now that Xero actuals are tied out in the `ftern` ledger, every FP&A / CPM capability runs natively in Python through the PyPI `ftern` package—exact decimals, full lineage, and zero spreadsheet plugs.

## 7. Calibrate Driver-Based Budget from Live Xero Actuals (+ Spread & Breakback)

We calibrate exact ratios (`CogsRatio`, `OpexRatio`, run-rate monthly revenue, depreciation, and other expense) directly from the synced Xero income statement, then build the **12-month Budget (`FY+1`)** using three CPM input modes:
- **Driver writes (`ws.write`):** load monthly calibrated baseline drivers into `Budget`.
- **Top-down exact spread (`ws.spread`):** spread an annual `$6,000.00` Capex plan across 12 months by largest remainder (exact to the cent).
- **Hold + Breakback (`ws.hold` + `breakback`):** lock Q1 `BaseRevenue` and raise the full-year `PlanRevenue` measure target by `+5%` (`via="BaseRevenue"`); ftern solves backwards, preserves Q1, and scales Q2–Q4 to hit the exact annual revenue target.
- **Lineage (`ws.explain`):** trace `PlanNetIncome` back to its formula and every input driver.
""",
    ),
    (
        "code",
        """q2 = lambda x: x.quantize(D("0.01"), ROUND_HALF_EVEN)
q6 = lambda x: x.quantize(D("0.000001"), ROUND_HALF_EVEN)

n_months = D(len(SYNCED_MONTHS))
act_rev = act_lines.get("Revenue", D("0"))
act_cogs = act_lines.get("COGS", D("0"))
act_opex = act_lines.get("OpEx", D("0"))
act_dep = act_lines.get("Depreciation", D("0"))
act_other_exp = act_lines.get("OtherExpense", D("0"))
act_ni = act_lines.get("NetIncome", D("0"))

# Fallback baseline if a brand-new or reset Demo Company has zero revenue in the synced window
monthly_base_rev = q2(act_rev / n_months) if act_rev > 0 else D("10000.00")
cogs_ratio = q6(min(max(act_cogs / act_rev, D("0")), D("0.90"))) if act_rev > 0 else D("0.150000")
opex_ratio = q6(min(max(act_opex / act_rev, D("0")), D("0.90"))) if act_rev > 0 else D("0.500000")
monthly_dep = q2(act_dep / n_months) if act_dep > 0 else D("250.00")
monthly_other_exp = q2(act_other_exp / n_months) if act_other_exp > 0 else D("0.00")

drivers = {
    "BaseRevenue": monthly_base_rev,
    "RevenueGrowth": D("0.080000"),     # +8% planned top-line growth
    "CogsRatio": cogs_ratio,            # calibrated from live Xero actuals
    "OpexRatio": opex_ratio,            # calibrated from live Xero actuals
    "OtherExpensePlan": monthly_other_exp,
    "CollectionRate": D("0.85"),        # 85% collected in-month, 15% next month
    "PayableRate": D("0.90"),           # 90% paid in-month, 10% next month
    "DepExpense": monthly_dep,          # monthly depreciation
}

print("Calibrated Budget drivers (from live Xero actuals):")
for k, v in drivers.items():
    print(f"  {k:<18} = {v}")

# 1. Write monthly drivers into Budget
for k, v in drivers.items():
    for m in PLAN_MONTHS:
        ws.write("Budget", k, {"Time": m}, v)

# 2. Top-down exact spread: $6,000 annual Capex across all 12 months
ws.spread("Budget", "Capex", {"Time": PLAN_FY}, D("6000.00"), reason="Annual Capex budget")

# 3. CPM Hold + Breakback: hold Q1 BaseRevenue fixed and solve backwards for a +5% higher full-year PlanRevenue target
q_before = ws.query(f"query PlanRevenue where Time = {PLAN_FY}", versions=["Budget"])
orig_fy_rev = money_dec(q_before.rows[0]["PlanRevenue"])
target_fy_rev = q2(orig_fy_rev * D("1.05"))
ws.hold("Budget", "BaseRevenue", {"Time": f"{PLAN_FY}.Q1"}, held=True)
bb = ws.call(
    "write",
    version="Budget",
    target="PlanRevenue",
    cell={"Time": PLAN_FY},
    value=target_fy_rev,
    mode="breakback",
    via="BaseRevenue",
    reason="Q2-Q4 expansion target with Q1 held",
)
assert bb["ok"], bb
ws.hold("Budget", "BaseRevenue", {"Time": f"{PLAN_FY}.Q1"}, held=False)

print(f"\\nQuarterly Budget ({PLAN_FY}) after Q1-held breakback ({orig_fy_rev} -> {target_fy_rev} USD PlanRevenue):")
q_qtr = ws.query(
    f"query BaseRevenue, PlanRevenue, PlanEbitda, PlanNetIncome, FreeCashFlow by Time.fiscal_quarter where Time in {PLAN_FY}",
    versions=["Budget"],
)
print_table(q_qtr.rows, q_qtr.columns)

print(f"\\nFull-year Budget KPIs ({PLAN_FY}):")
q_kpi = ws.query(
    f"query PlanRevenue, PlanGrossProfit, PlanEbitda, PlanNetIncome, GrossMarginPct, EbitdaMarginPct, NetMarginPct where Time = {PLAN_FY}",
    versions=["Budget"],
)
print_table(q_kpi.rows, q_kpi.columns)

# 4. Cell formula lineage (ws.explain)
exp = ws.explain("PlanNetIncome", {"Time": PLAN_MONTHS[0]}, version="Budget", depth=2)
print(f"\\nLineage for PlanNetIncome ({PLAN_MONTHS[0]}, Budget):")
def print_tree(node, indent=0):
    formula = f"   = {node['formula']}" if node.get("formula") else ""
    print("  " * indent + f"{node['node']:<18} {str(node['value']):>16}{formula}")
    for child in node.get("children", []):
        print_tree(child, indent + 1)
print_tree(exp["tree"])
""",
    ),
    (
        "markdown",
        """## 8. Period Close & Integrated Three-Statement Budget + Cash Forecast

Xero gives you historical actuals; `ftern` closes the fiscal year (`close_period_v1`), generates balanced double-entry plan postings (`plan_postings_v1`), and produces a fully integrated **three-statement Budget + monthly Cash Forecast** on top of Xero's opening balance sheet—where every single statement proves `identity_ok: true`:
- `income_statement_v1`: NetIncome line == ledger net income
- `balance_sheet_v1`: Assets == Liabilities + Equity (including Current Year Earnings)
- `cash_flow_indirect_v1` (`strict: true`): Net change in cash == movement of cash accounts (zero plugs)
- `cash_forecast_v1`: Opening + Receipts − Disbursements == Closing cash
""",
    ),
    (
        "code",
        """# 1. Close prior fiscal year actual earnings into Retained Earnings (3100)
close_rep = ws.run("close_period_v1", book="mgmt", entity="US", period=f"{CUR_YEAR:04d}-12", post=True)
assert close_rep.identity_ok
print(f"Closed FY{CUR_YY:02d} into Retained Earnings: {close_rep.summary}")

# 2. Generate balanced double-entry plan postings for Budget
pp = ws.run("plan_postings_v1", version="Budget", book="mgmt")
assert pp.identity_ok
print(f"Posted Budget plan entries: {pp.summary}")

# 3. Run full 3-statement Budget + monthly cash forecast
b_is = ws.run("income_statement_v1", book="mgmt", **{"from": PLAN_MONTHS[0], "to": PLAN_MONTHS[-1], "version": "Budget"})
b_bs = ws.run("balance_sheet_v1", book="mgmt", period=PLAN_MONTHS[-1], version="Budget")
b_cf = ws.run("cash_flow_indirect_v1", book="mgmt", **{"from": PLAN_MONTHS[0], "to": PLAN_MONTHS[-1], "version": "Budget", "strict": True})
b_cash = ws.run("cash_forecast_v1", book="mgmt", **{"from": PLAN_MONTHS[0], "to": PLAN_MONTHS[-1], "version": "Budget"})

for label, rep in [
    ("income_statement_v1", b_is),
    ("balance_sheet_v1", b_bs),
    ("cash_flow_indirect_v1", b_cf),
    ("cash_forecast_v1", b_cash),
]:
    assert rep.identity_ok, (label, rep.summary)
    print(f"  {label:<24} identity_ok={rep.identity_ok} | {rep.summary}")

print(f"\\n{PLAN_FY} Budget Income Statement:")
for row in b_is.first_page:
    vals = list(row.values())
    print(f"  {vals[0]:<18} {str(vals[1]):>16}")
""",
    ),
    (
        "markdown",
        """## 9. Rolling Forecast (`Actual` + `Forecast`) & Exact Overhead Allocation

1. **`rolling_forecast_v1`:** stitches live Xero monthly actual revenue (through `actuals_through`) with our remaining-year `Fcst` months—proving `horizon_total = actual_part + forecast_part` with zero overlap.
2. **`allocate_v1`:** allocates the synced Xero OpEx pool across three regions (`Eastside`, `North`, `South`) using exact largest-remainder rounding so the parts sum to the pool to the cent.
""",
    ),
    (
        "code",
        """# 1. Populate Actual monthly revenue from Xero synced months, and forecast remaining month(s) in Fcst
act_rev_by_month = {}
for m in SYNCED_MONTHS:
    mi = ws.run("income_statement_v1", book="mgmt", **{"from": m, "to": m})
    m_rev = next((money_dec(list(r.values())[1]) for r in mi.first_page if list(r.values())[0] == "Revenue"), D("0.00"))
    act_rev_by_month[m] = m_rev
    ws.write("Actual", "BaseRevenue", {"Time": m}, m_rev)

fcst_months = [f"{CUR_YEAR:04d}-{m:02d}" for m in range(int(FCST_ACTUALS_THROUGH[5:7]) + 1, 13)]
for m in fcst_months:
    ws.write("Fcst", "BaseRevenue", {"Time": m}, monthly_base_rev)
    ws.write("Fcst", "RevenueGrowth", {"Time": m}, D("0.05"))

rf = ws.run("rolling_forecast_v1", measure="PlanRevenue", actual="Actual", forecast="Fcst")
assert rf.identity_ok
print(f"Rolling Forecast ({CUR_FY}, actuals through {FCST_ACTUALS_THROUGH}):")
print("  Summary:", rf.summary)
for row in rf.first_page:
    vals = list(row.values())
    print(f"  {vals[1]}  [{str(vals[2]):<8}]  {vals[3]}")

# 2. Exact overhead allocation (largest remainder: parts sum to pool to the cent)
opex_pool = act_opex if act_opex > 0 else D("5000.00")
alloc = ws.run(
    "allocate_v1",
    pool=opex_pool,
    targets={"Eastside": "50", "North": "30", "South": "20"},
    currency="USD",
)
assert alloc.identity_ok
print(f"\\nExact Allocation of Xero OpEx pool ({opex_pool} USD):")
print_table(alloc.first_page, alloc.columns)
""",
    ),
    (
        "markdown",
        """## 10. Multi-Scenario Modeling (`Budget` vs `Downside` vs `Upside`), Variance Bridge & Sensitivity Analysis

`Downside` and `Upside` inherit every single `Budget` driver and override only what changes:
- **`Downside`:** revenue contracts (`-5%` growth) and COGS ratio increases by `+3` percentage points.
- **`Upside`:** revenue expands (`+15%` growth) and OpEx ratio improves by `-2` percentage points through operating leverage.

Then we prove:
- **`variance_explain_v1`:** decomposes `Downside − Budget` Net Income by month (`Σ contributions == total variance`).
- **`waterfall_v1`:** bridges annualized Xero Actual Net Income → `Budget` → `Downside`.
- **`sensitivity_v1`:** runs both a **2D Grid** (`RevenueGrowth × OpexRatio`) and a **Tornado ranking** across `RevenueGrowth`, `CogsRatio`, and `OpexRatio`.
""",
    ),
    (
        "code",
        """# 1. Write only the changed drivers in Downside and Upside (all other drivers inherit from Budget)
down_cogs = q6(min(cogs_ratio + D("0.030000"), D("0.950000")))
up_opex = q6(max(opex_ratio - D("0.020000"), D("0.050000")))

for m in PLAN_MONTHS:
    ws.write("Downside", "RevenueGrowth", {"Time": m}, D("-0.05"), reason="Downside demand contraction")
    ws.write("Downside", "CogsRatio", {"Time": m}, down_cogs, reason="Downside input inflation")
    ws.write("Upside", "RevenueGrowth", {"Time": m}, D("0.15"), reason="Upside growth acceleration")
    ws.write("Upside", "OpexRatio", {"Time": m}, up_opex, reason="Upside operating leverage")

print(f"Scenario Comparison ({PLAN_FY}):")
q_scen = ws.query(
    f"query PlanRevenue, PlanGrossProfit, PlanEbitda, PlanNetIncome, FreeCashFlow where Time = {PLAN_FY}",
    versions=["Downside", "Budget", "Upside"],
)
print_table(q_scen.rows, q_scen.columns)

# 2. Variance explain (Downside vs Budget by Time)
var = ws.run("variance_explain_v1", measure="PlanNetIncome", left="Downside", right="Budget", dim="Time")
assert var.identity_ok
print("\\nVariance Explain (Downside vs Budget PlanNetIncome):", var.summary)

# 3. Waterfall bridge: Annualized Xero Actual -> Budget -> Downside
ann_act_ni = q2(act_ni * D(12) / n_months)
q_ni = ws.query(f"query PlanNetIncome where Time = {PLAN_FY}", versions=["Budget", "Downside"])
ni_by_ver = {row["version"]: money_dec(row["PlanNetIncome"]) for row in q_ni.rows}
bud_ni, down_ni = ni_by_ver["Budget"], ni_by_ver["Downside"]

wf = ws.run(
    "waterfall_v1",
    opening=ann_act_ni,
    currency="USD",
    steps=[
        ["Growth & Budget calibration", bud_ni - ann_act_ni],
        ["Downside contraction & COGS", down_ni - bud_ni],
    ],
    close=down_ni,
)
assert wf.identity_ok
print("\\nNet Income Bridge (Annualized Xero Actual -> Budget -> Downside):")
for step in wf.first_page:
    print(f"  {step['step']:<32} delta={str(step['amount']):>14}  running={str(step['running']):>14}")

# 4. Sensitivity Analysis: 2D Grid + Tornado
grid = ws.run(
    "sensitivity_v1",
    measure="PlanNetIncome",
    version="Budget",
    kind="grid",
    drivers=[
        {"input": "RevenueGrowth", "mode": "set", "values": ["-0.05", "0.08", "0.15"]},
        {"input": "OpexRatio", "mode": "adjust", "values": ["-10%", "0%", "+10%"]},
    ],
)
assert grid.identity_ok
print("\\n2D Sensitivity Grid (PlanNetIncome: RevenueGrowth x OpexRatio):")
print_table(grid.first_page, grid.columns)

tornado = ws.run(
    "sensitivity_v1",
    measure="PlanNetIncome",
    version="Budget",
    kind="tornado",
    drivers=[
        {"input": "RevenueGrowth", "mode": "set", "low": "-0.05", "high": "0.15"},
        {"input": "OpexRatio", "mode": "adjust", "low": "-10%", "high": "+10%"},
        {"input": "CogsRatio", "mode": "adjust", "low": "-20%", "high": "+20%"},
    ],
)
assert tornado.identity_ok
print("\\nTornado Driver Impact Ranking (PlanNetIncome):")
print_table(tornado.first_page, tornado.columns)
""",
    ),
    (
        "markdown",
        """## 11. CPM Governance: Version Diff, Review Pack, Functions, Lock, Time Travel, Excel Export & Audit Chain

Everything an enterprise FP&A team needs to govern the plan built on top of Xero—all called natively through PyPI `ftern`:
- **`ws.diff`:** structured diff between `Budget` and `Downside`.
- **`review_v1`:** one-shot close & plan health pack (model checks, audit chain, 3-statement ties, material variances).
- **`ws.define_function` / `ws.test_function`:** register a pure workspace KPI function (`ebitda_conversion`) without modifying model files.
- **`ws.lock_version("Budget")`:** freeze the approved budget (`FTERN_VERSION_LOCK` refuses any subsequent write).
- **`ws.as_recorded` time travel:** snapshot timestamp before a Q4 shock, apply the shock, and compare before vs. after.
- **`ws.export_statement` / `ws.export_query`:** write exact-decimal `.xlsx` board packs (Budget Income Statement + Scenario comparison).
- **`ws.sql` & `ws.verify`:** guarded read-only SQL over ledger entries + full SHA-256 hash-chained audit verification.
""",
    ),
    (
        "code",
        """# 1. Structured version diff (Budget vs Downside)
diff_res = ws.diff("Budget", "Downside")
print("Version diff (Budget -> Downside):", diff_res["summary"])

# 2. Automated Close & Plan Review Health Pack (review_v1)
rev = ws.run(
    "review_v1",
    book="mgmt",
    **{"from": PLAN_MONTHS[0], "to": PLAN_MONTHS[-1], "version": "Budget", "compare": "Downside"},
)
assert rev.identity_ok
print("\\nClose & Plan Review Pack (review_v1):", rev.summary)
print_table(rev.first_page[:10], rev.columns)

# 3. Workspace function library (pure, type-checked KPIs)
ws.define_function(
    "fn ebitda_conversion(fcf: money<C>, ebitda: money<C>) -> number = safe_div(fcf, ebitda, else: blank)",
    description="Free cash flow as a share of EBITDA",
)
fn_test = ws.test_function("ebitda_conversion(10000 USD, 12500 USD)")
print("\\nWorkspace KPI function test (ebitda_conversion):", fn_test)

# 4. Lock approved Budget -> writes are refused with FTERN_VERSION_LOCK
locked_cells = ws.lock_version("Budget")
print(f"\\nLocked Budget ({locked_cells} cell(s) frozen)")
try:
    ws.write("Budget", "RevenueGrowth", {"Time": PLAN_MONTHS[0]}, D("0.50"))
    raise AssertionError("Expected FTERN_VERSION_LOCK")
except ftern.FternError as err:
    print("Write to locked Budget refused with:", err.code)
    assert err.code == "FTERN_VERSION_LOCK"

# 5. Time travel (ws.as_recorded): compare Downside Q4 before and after a late shock
before_shock = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")
time.sleep(0.02)
for m in PLAN_MONTHS[9:]:
    ws.write("Downside", "RevenueGrowth", {"Time": m}, D("-0.15"), reason="Q4 shock")
after_q4 = ws.query(f"query PlanRevenue, PlanNetIncome where Time = {PLAN_FY}.Q4", versions=["Downside"]).rows[0]
before_q4 = ws.as_recorded(before_shock).query(
    f"query PlanRevenue, PlanNetIncome where Time = {PLAN_FY}.Q4",
    versions=["Downside"],
).rows[0]
print("\\nTime travel (Downside Q4):")
print("  Before Q4 shock:", before_q4)
print("  After  Q4 shock:", after_q4)

# 6. Export Excel board pack (.xlsx with exact decimals preserved)
is_xlsx = WORK / f"xero_budget_{PLAN_YEAR}_income_statement.xlsx"
plan_xlsx = WORK / f"xero_scenarios_{PLAN_YEAR}.xlsx"
ws.export_statement(
    "income_statement_v1",
    is_xlsx,
    book="mgmt",
    **{"from": PLAN_MONTHS[0], "to": PLAN_MONTHS[-1], "version": "Budget"},
)
ws.export_query(
    f"query PlanRevenue, PlanEbitda, PlanNetIncome, FreeCashFlow by Time where Time in {PLAN_FY}",
    plan_xlsx,
    versions=["Downside", "Budget", "Upside"],
)
print(f"\\nExported Excel board packs:\\n  {is_xlsx}\\n  {plan_xlsx}")
assert is_xlsx.exists() and plan_xlsx.exists()

# 7. Guarded read-only SQL + Full SHA-256 audit chain verification
print("\\nLedger entries by type (guarded read-only SQL):")
print_table(ws.sql("SELECT entry_type, count(*) AS entries FROM ftern.journal_entry GROUP BY 1 ORDER BY 1"))

events = ws.verify()
print(f"\\nAudit chain verified: {events} hash-chained events intact")
print("ALL XERO + FULL CPM CHECKS PASSED")
""",
    ),
    (
        "markdown",
        """## 12. Explore the Interactive Generative FP&A Studio

Open `notebooks/erp-connectors/studio/index.html` in your browser to explore the accompanying interactive Generative FP&A Studio (Xero & QuickBooks Online switcher, declarative `ftern_view: "1"` JSON spec composer, slide-over Inspector for `explain` lineage, What-If payloads, and audit provenance).

To wire a **live engine view** directly against your own freshly synced `.ftern` workspace, see `notebooks/erp-connectors/studio/README.md` (`ftern serve` / `serve_studio.py`).
""",
    ),
]


def main() -> None:
    nb = nbf.v4.new_notebook()
    nb.metadata["kernelspec"] = {
        "display_name": "Python 3",
        "language": "python",
        "name": "python3",
    }
    nb.metadata["language_info"] = {"name": "python"}
    for kind, src in CELLS:
        if kind == "markdown":
            nb.cells.append(nbf.v4.new_markdown_cell(src.strip()))
        else:
            nb.cells.append(nbf.v4.new_code_cell(src.strip()))

    nbf.write(nb, OUT)
    print(f"Wrote {OUT.relative_to(REPO)} ({len(nb.cells)} cells)")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Builds AND executes `notebooks/three-statement/cloudforce_ftern_walkthrough.ipynb` with live,
verified outputs from the CloudForce Inc. 36-month SaaS dataset.
"""
import io
import json
import pathlib
import sys
import traceback
from contextlib import redirect_stdout, redirect_stderr

BASE = pathlib.Path(__file__).resolve().parent
OUT_NB = BASE / "cloudforce_ftern_walkthrough.ipynb"

cells = []


def md(text: str):
    cells.append({
        "cell_type": "markdown",
        "metadata": {},
        "source": text.strip("\n"),
    })


def code(text: str):
    cells.append({
        "cell_type": "code",
        "metadata": {},
        "execution_count": None,
        "outputs": [],
        "source": text.strip("\n"),
    })


# =============================================================================
# NOTEBOOK CONTENT
# =============================================================================

md(r"""
# CloudForce Inc. — End-to-End SaaS Financial Modeling with `ftern`

This notebook walks through a complete, realistic enterprise SaaS FP&A lifecycle using **`ftern`** — modeled after a Salesforce-scale multi-cloud software company (**CloudForce Inc.**):

- **36 months of historical actuals** (`FY24`–`FY26`: `2023-02` through `2026-01`, Feb–Jan fiscal year) across two entities:
  - **CloudForce US** (`US.mgmt`, USD): ~$27.4B → $30.0B → $32.9B revenue, 29-account chart of accounts
  - **CloudForce EMEA** (`EMEA.mgmt`, EUR): ~€7.7B → €8.4B → €9.2B revenue
- **12-month FY27 three-statement forecast** (`2026-02` through `2027-01`) across four clouds (`SalesCloud`, `ServiceCloud`, `PlatformCloud`, `MarketingCloud`) and four departments (`CloudOps`, `RnD`, `SalesMktg`, `GnA`), with `Budget`, `Fcst`, `Downside`, and `Upside` versions
- **Every major `ftern` capability**: `load-tb`, three-statement actuals & plan postings, `write` (`set`/`spread`/`adjust`/`hold`/`dry-run`), Tern queries & `explain`, `variance_explain_v1`, `pvm_v1`, `waterfall_v1`, `rolling_forecast_v1`, `arr_bridge_v1`, `retention_v1`, `tie_arr_to_revenue_v1`, `headcount_v1`, `debt_schedule_v1`, `allocate_*_v1`, `schedule_v1`, `recognize_revenue_v1`, `fx_translate_v1`, `fx_variance_v1`, `consolidate_v1`, workspace function library, Excel/CSV/Parquet export & round-trip import, `--as-recorded` time travel, locks, audit `verify`, guarded SQL, SQL pushdown shadow mode, and read-only MCP.

Along the way, each section explains **how AI agents use that feature**, and **Section 8** provides a detailed comparison of **building budgets, forecasts, and historical financials with `ftern` vs. building them natively** (in raw Python/pandas, SQL, or Excel).
""")

code(r"""
import datetime, json, pathlib, shutil, subprocess, time
from decimal import Decimal as D, ROUND_HALF_EVEN

REPO = pathlib.Path.cwd().resolve()
while not (REPO / "Cargo.toml").exists() and REPO != REPO.parent:
    REPO = REPO.parent

BASE = REPO / "notebooks/three-statement"
BIN = next((p for p in [REPO / "target/release/ftern", REPO / "target/debug/ftern"] if p.exists()), None)
assert BIN is not None, "Build ftern first: cargo build -p ftern-cli"

WS = BASE / "cloudforce_nb.ftern"
DATA = BASE / "data"
INPUTS = DATA / "inputs"
SUBLEDGERS = DATA / "subledgers"
EXPORTS = BASE / "exports"

for p in (WS, pathlib.Path(str(WS) + ".wal")):
    if p.exists():
        p.unlink()

def ftern(*args, ws=True, check=True, input_text=None):
    cmd = [str(BIN)] + (["--ws", str(WS)] if ws else []) + [str(a) for a in args]
    r = subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, input=input_text)
    if check and r.returncode != 0:
        raise RuntimeError(f"ftern failed ({r.returncode}): {r.stderr[-400:]}")
    return r

def run_op(op, **args):
    r = ftern("--json", "run", op, "--args", json.dumps(args), check=False)
    return json.loads(r.stdout.strip() or r.stderr.strip())

def call_verb(verb, args):
    r = ftern("--json", "call", verb, json.dumps(args), check=False)
    return json.loads(r.stdout.strip() or r.stderr.strip())

def bn(x):
    v = D(str(x).split()[0])
    return f"${(v / D(10**9)).quantize(D('0.01'), ROUND_HALF_EVEN):,}bn"

def pct(x):
    return f"{(D(str(x)) * 100).quantize(D('0.1'), ROUND_HALF_EVEN)}%"

print("ftern binary:", BIN.relative_to(REPO))
print("workspace:   ", WS.relative_to(REPO))
""")

md(r"""
## 1. Model Definition, Static Checks & Loading

Our CloudForce model lives in `notebooks/three-statement/model/model.tern` and `notebooks/three-statement/model/functions.tern`. Before any numbers are evaluated, the Tern compiler verifies:
- **Unit & currency safety** (cannot add USD to EUR, cannot multiply `money * money`, cannot sum an intensive ratio over time).
- **Dimensional replication rules** (an amount is never silently duplicated across a dimension it lacks; aggregation must be explicit with `sum(x over Dim)`).
- **Function purity** (KPI functions in `functions.tern` can only see their parameters and never recurse).

> **How AI agents use this:** Agents start every session with `orient` and `describe` to learn the model's exact dimensions, versions, inputs, and measures. When proposing a model change, an agent must first call `model_check` (which type-checks and scratch-evaluates on a copy) before `model_apply` is allowed. Compiler errors return structured `FTERN_*` codes with exact file/line locations and a `fix` hint, so agents self-correct without corrupting the workspace.
""")

code(r"""
print(ftern("check", str(BASE / "model"), ws=False).stdout.strip())
ftern("fmt", str(BASE / "model"), "--check", ws=False)
load_res = json.loads(ftern("--json", "load", str(BASE / "model")).stdout)
print("loaded model_hash:", load_res["summary"]["model_hash"])

# What an agent sees when orienting on a workspace
orient = call_verb("orient", {})
def _names(xs): return [x["name"] if isinstance(x, dict) and "name" in x else x for x in xs]
print("orient summary -> model:", orient.get("model"),
      "| dims:", _names(orient.get("dimensions", [])),
      "| versions:", _names(orient.get("versions", [])))
""")

md(r"""
## 2. Loading 36 Months of Historical Trial Balances (FY24–FY26)

We load 36 monthly trial balances (`2023-02` through `2026-01`) for both **CloudForce US** (`US.mgmt`, USD) and **CloudForce EMEA** (`EMEA.mgmt`, EUR).
- Every monthly TB must sum to `0.00` or the entire load is rejected (`FTERN_UNBALANCED`).
- `load-tb` computes each month's activity from period-end balances and automatically posts `close` entries at fiscal year boundaries (`2024-02` and `2025-02`) to roll prior-year P&L into Retained Earnings (`3100`).
- We then run `trial_balance_v1`, `income_statement_v1`, `balance_sheet_v1`, `cash_flow_indirect_v1(strict=True)`, `cash_flow_direct_v1`, `tie_out_v1` (AR subledger reconciliation), and `close_period_v1` (closing FY26 into equity so FY27's forecast balance sheet ties cleanly).

> **How AI agents use this:** Instead of scraping raw CSVs into pandas and manually writing balance-sheet checks, an agent invokes `run` on `trial_balance_v1`, `income_statement_v1`, `balance_sheet_v1`, and `cash_flow_indirect_v1`. Every response carries `identity_ok: true` and a persisted `run_id` — if a cash flow breaks or an AR subledger doesn't tie (`tie_out_v1`), `ftern` reports the exact break instead of plugging it, and the agent is instructed to report the break first.
""")

code(r"""
us_tb = json.loads(ftern("--json", "load-tb", str(DATA / "trial_balance_us_36m.csv"), "--book", "US.mgmt").stdout)
emea_tb = json.loads(ftern("--json", "load-tb", str(DATA / "trial_balance_emea_36m.csv"), "--book", "EMEA.mgmt").stdout)
print(f"US.mgmt   loaded: {us_tb['summary']['rows']} journal entries (36 monthly tb_load + 2 FY auto-close)")
print(f"EMEA.mgmt loaded: {emea_tb['summary']['rows']} journal entries (36 monthly tb_load + 2 FY auto-close)\n")

print(f"{'Fiscal Year':10} {'TB Dr=Cr':>11} {'Net Income':>12} {'End Assets':>12} {'Indirect ΔCash':>15} {'All Identities'}")
print("-" * 76)
for fy, f_start, f_end in [("FY24", "2023-02", "2024-01"), ("FY25", "2024-02", "2025-01"), ("FY26", "2025-02", "2026-01")]:
    tb = run_op("trial_balance_v1", book="US.mgmt", period=f_end)
    is_r = run_op("income_statement_v1", book="US.mgmt", **{"from": f_start, "to": f_end})
    bs_r = run_op("balance_sheet_v1", book="US.mgmt", period=f_end)
    cf_r = run_op("cash_flow_indirect_v1", book="US.mgmt", **{"from": f_start, "to": f_end, "strict": True})
    all_ok = all(x["summary"]["identity_ok"] for x in (tb, is_r, bs_r, cf_r))
    print(f"{fy:10} {bn(tb['summary']['total_debit']):>11} {bn(is_r['summary']['net_income']):>12} "
          f"{bn(bs_r['summary']['assets']):>12} {bn(cf_r['summary']['net_change_in_cash']):>15}  {all_ok}")

cfd = run_op("cash_flow_direct_v1", book="US.mgmt", **{"from": "2025-02", "to": "2026-01"})
tie = run_op("tie_out_v1", book="US.mgmt", entity="US", accounts=["1100"], period="2026-01", subledger_total="7649007459.09")
cl_us = run_op("close_period_v1", book="US.mgmt", entity="US", period="2026-01", post=True)
cl_emea = run_op("close_period_v1", book="EMEA.mgmt", entity="EMEA", period="2026-01", post=True)
print(f"\nDirect CF FY26: ΔCash={bn(cfd['summary']['net_change_in_cash'])} (identity_ok={cfd['summary']['identity_ok']})")
print(f"AR Tie-out FY26: status={tie['summary']['status']}, diff={tie['summary']['difference']}")
print(f"FY26 Close posted: US identity_ok={cl_us['summary']['identity_ok']} | EMEA identity_ok={cl_emea['summary']['identity_ok']}")
""")

md(r"""
## 3. Building the FY27 Three-Statement Forecast & Driver Planning

Next we populate FY27 (`2026-02`..`2027-01`) driver assumptions for `Budget` and `Fcst`:
- Multi-cloud `Seats` & `SeatPrice` across `SalesCloud`, `ServiceCloud`, `PlatformCloud`, `MarketingCloud`
- Departmental `Heads` & `MonthlyCost`, `BillingsGrowthFactor`, working-capital DSO/DPO calibrated to FY26 ending AR & AP, CapEx, D&A, interest, and tax.
- We test interactive planning writes: `write --mode spread --dry-run` (previewing largest-remainder spreading over `@FY27.Q4`), committing the spread with an audit `--reason`, and `hold`ing `2026-08` while spreading over `@FY27.Q3`.
- Finally, `plan_postings_v1` converts the driver measures into balanced double-entry plan postings, allowing `income_statement_v1`, `balance_sheet_v1`, `cash_flow_indirect_v1(strict=True)`, and `cash_forecast_v1` to run seamlessly across actuals + forecast.

> **How AI agents use this:** Agents follow the safe write loop: `query` → `explain` (inspecting the exact formula tree of any cell) → `write(..., dry_run=True)` (previewing `changed_cells` before committing) → `write(..., reason="...")`. Because `plan_postings_v1` enforces double-entry accounting on every forecast rule, an agent cannot accidentally create an out-of-balance forecast balance sheet.
""")

code(r"""
input_map = [
    ("seats.csv", "Seats"), ("seat_price.csv", "SeatPrice"), ("heads.csv", "Heads"),
    ("monthly_cost.csv", "MonthlyCost"), ("pro_serv_revenue.csv", "ProServRevenue"),
    ("billings_growth_factor.csv", "BillingsGrowthFactor"), ("receivable_days.csv", "ReceivableDays"),
    ("hosting_ratio.csv", "HostingRatio"), ("services_cost_ratio.csv", "ServicesCostRatio"),
    ("rd_ratio.csv", "RdRatio"), ("sm_ratio.csv", "SmRatio"), ("ga_ratio.csv", "GaRatio"),
    ("payable_days.csv", "PayableDays"), ("capex.csv", "Capex"), ("ppe_base.csv", "PpeBase"),
    ("dep_rate.csv", "DepRate"), ("amort_expense.csv", "AmortExpense"),
    ("interest_inc.csv", "InterestInc"), ("interest_exp.csv", "InterestExp"), ("tax_rate.csv", "TaxRate"),
]
for ver in ("Budget", "Fcst"):
    for fname, inp in input_map:
        ftern("import-inputs", str(INPUTS / fname), "--input", inp, "--version", ver)

# Dry-run spread, commit, and hold-aware spread
dry = json.loads(ftern("--json", "write", "Capex", "--version", "Fcst", "--cell", "Time=@FY27.Q4",
                       "--value", "240000000", "--mode", "spread", "--dry-run").stdout)
ftern("write", "Capex", "--version", "Fcst", "--cell", "Time=@FY27.Q4",
      "--value", "240000000", "--mode", "spread", "--reason", "Q4 AI data center buildout")
call_verb("hold", {"version": "Fcst", "input": "Capex", "cell": {"Time": "2026-08"}, "held": True})
ftern("write", "Capex", "--version", "Fcst", "--cell", "Time=@FY27.Q3", "--value", "230000000", "--mode", "spread")
call_verb("hold", {"version": "Fcst", "input": "Capex", "cell": {"Time": "2026-08"}, "held": False})
print("dry-run preview:", dry["summary"])

# Plan postings & FY27 three-statement tie-out
for ver in ("Budget", "Fcst"):
    pp = run_op("plan_postings_v1", version=ver, book="US.mgmt")
    print(f"plan_postings_v1 ({ver}): {pp['summary']['entries']} entries, identity_ok={pp['summary']['identity_ok']}")

is27 = run_op("income_statement_v1", book="US.mgmt", **{"from": "2026-02", "to": "2027-01", "version": "Fcst"})
bs27 = run_op("balance_sheet_v1", book="US.mgmt", period="2027-01", version="Fcst")
cf27 = run_op("cash_flow_indirect_v1", book="US.mgmt", **{"from": "2026-02", "to": "2027-01", "version": "Fcst", "strict": True})
cfo27 = run_op("cash_forecast_v1", book="US.mgmt", **{"from": "2026-02", "to": "2027-01", "version": "Fcst"})

print(f"\nFY27 Forecast Statements (US.mgmt):")
print(f"  Income Statement : Net Income = {bn(is27['summary']['net_income'])} (identity_ok={is27['summary']['identity_ok']})")
print(f"  Balance Sheet    : Assets     = {bn(bs27['summary']['assets'])} (identity_ok={bs27['summary']['identity_ok']})")
print(f"  Indirect CashFlow: ΔCash      = {bn(cf27['summary']['net_change_in_cash'])} (identity_ok={cf27['summary']['identity_ok']})")
print(f"  Cash Forecast    : {bn(cfo27['summary']['opening'])} -> {bn(cfo27['summary']['closing'])} (min={bn(cfo27['summary']['minimum_cash'])}, identity_ok={cfo27['summary']['identity_ok']})")

# Quarterly query, KPIs & cell explain
q_qtr = json.loads(ftern("query", "query TotalRevenue, OperatingIncome, NetIncome, FreeCashFlow by Time.fiscal_quarter where Time in @FY27",
                         "--version", "Fcst", "--format", "json").stdout)
print("\nFY27 Quarterly Forecast:")
for row in q_qtr["detail"]["first_page"]:
    print(f"  {row['Time.fiscal_quarter']:10} Rev={bn(row['TotalRevenue']):>9}  OpInc={bn(row['OperatingIncome']):>8}  NI={bn(row['NetIncome']):>8}  FCF={bn(row['FreeCashFlow']):>8}")

kpi = json.loads(ftern("query", "query GrossMarginPct, OperatingMarginPct, FcfMarginPct, RevenuePerHead where Time = @FY27",
                       "--version", "Fcst", "--format", "json").stdout)["detail"]["first_page"][0]
print(f"\nFY27 KPIs: Gross Margin={pct(kpi['GrossMarginPct'])}, Op Margin={pct(kpi['OperatingMarginPct'])}, FCF Margin={pct(kpi['FcfMarginPct'])}")

ex = json.loads(ftern("explain", "NetIncome", "--cell", "Time=2027-01", "--version", "Fcst", "--depth", "1").stdout)
print(f"\nexplain(NetIncome, 2027-01) = {bn(ex['tree']['value'])} = {ex['tree']['formula']}")
for ch in ex["tree"]["children"]:
    print(f"  ├─ {ch['node']:16} {bn(ch['value']):>9}")
""")

md(r"""
## 4. Scenarios, Variance Explain, Price-Volume-Mix (PVM), Waterfall & Rolling Forecast

`Downside` and `Upside` are child scenarios that inherit every input from `Fcst` and store only their overrides:
- **Downside**: `-500,000` seats across each cloud + `+1.5%` higher cloud hosting cost ratio
- **Upside**: `+450,000` seats + `+$3.00/seat` price uplift across each cloud

We run `variance_explain_v1` (by `Product`), `pvm_v1` (decomposing `Upside vs Fcst` into exact **Pure Volume + Mix = Volume**, **Rate**, and **Cross**), `waterfall_v1` (bridging FY26 Actual NI → FY27 Fcst → Downside), and `rolling_forecast_v1`.

> **How AI agents use this:** Executive questions like *"Why is Downside Net Income $470M lower than Forecast, and how much of Upside is price vs. volume vs. mix?"* are answered directly by `variance_explain_v1`, `pvm_v1`, and `waterfall_v1`. The agent never has to invent variance math in prose — every bridge is proven to sum to the exact total (`identity_ok: true`).
""")

code(r"""
fcst_months = [f"2026-{m:02d}" for m in range(2, 13)] + ["2027-01"]
for m in fcst_months:
    ftern("write", "HostingRatio", "--version", "Downside", "--cell", f"Time={m}", "--value", "0.150")
for prod in ("SalesCloud", "ServiceCloud", "PlatformCloud", "MarketingCloud"):
    ftern("write", "Seats", "--version", "Downside", "--cell", f"Product={prod}", "--cell", "Time=@FY27", "--value", "-500000", "--mode", "adjust")
    ftern("write", "Seats", "--version", "Upside", "--cell", f"Product={prod}", "--cell", "Time=@FY27", "--value", "450000", "--mode", "adjust")
    ftern("write", "SeatPrice", "--version", "Upside", "--cell", f"Product={prod}", "--cell", "Time=@FY27", "--value", "3.00", "--mode", "adjust")

ve = run_op("variance_explain_v1", measure="SubRevenue", left="Downside", right="Fcst", dim="Product")
print(f"variance_explain_v1 (Downside vs Fcst SubRevenue): {bn(ve['summary']['total_variance'])} (identity_ok={ve['summary']['identity_ok']})")

pvm = run_op("pvm_v1", volume="Seats", rate="SeatPrice", left="Upside", right="Fcst", mix="Product")
ps = pvm["summary"]
print(f"pvm_v1 (Upside vs Fcst): total={bn(ps['total'])} = vol({bn(ps['volume'])}) [pure={bn(ps['pure_volume'])} + mix={bn(ps['mix'])}] + rate({bn(ps['rate'])}) + cross({bn(ps['cross'])}) | identity_ok={ps['identity_ok']}")

is26_ni = D(run_op("income_statement_v1", book="US.mgmt", **{"from": "2025-02", "to": "2026-01"})["summary"]["net_income"].split()[0])
fcst_ni = D(is27["summary"]["net_income"].split()[0])
down_ni = D(json.loads(ftern("query", "query NetIncome where Time = @FY27", "--version", "Downside", "--format", "json").stdout)["detail"]["first_page"][0]["NetIncome"].split()[0])
wf = run_op("waterfall_v1", opening=str(is26_ni), currency="USD",
            steps=[["FY27 Base Growth & Margin Expansion", str(fcst_ni - is26_ni)],
                   ["Downside Seat & Hosting Shock", str(down_ni - fcst_ni)]],
            close=str(down_ni))
print(f"waterfall_v1: {bn(is26_ni)} -> {bn(fcst_ni)} -> {bn(down_ni)} (identity_ok={wf['summary']['identity_ok']})")

rf = run_op("rolling_forecast_v1", measure="TotalRevenue", actual="Actual", forecast="Fcst")
print(f"rolling_forecast_v1: horizon={bn(rf['summary']['horizon_total'])} (identity_ok={rf['summary']['identity_ok']})")
""")

md(r"""
## 5. Multi-Entity FX Translation, Consolidation & Specialized SaaS / FP&A Operators

Here we exercise the full suite of enterprise operators on CloudForce's subledgers:
- **FX & Consolidation**: Load 144 EUR/USD rates + 100% US→EMEA ownership; run `fx_translate_v1` (proving CTA by balancing = CTA by formula), `fx_variance_v1`, and `consolidate_v1` (US + EMEA consolidated TB in USD with zero IC breaks).
- **SaaS Metrics**: `arr_bridge_v1` (starting ARR + new + expansion + reactivation − contraction − churn = ending ARR, with NRR & GRR), `retention_v1` (cohort grid), and `tie_arr_to_revenue_v1`.
- **Operations & Close**: `headcount_v1`, `debt_schedule_v1` ($7.5B Senior Notes with $500M July repayment), `allocate_v1` (direct), `allocate_stepdown_v1` (one-way IT→Facilities→Depts), `allocate_reciprocal_v1` (exact linear system solve), `schedule_v1` (`prepaid`, `depreciation`, `accrual_reversing`), and `recognize_revenue_v1` (ASC 606 straight-line).

> **How AI agents use this:** Every operator has a single standardized JSON schema exposed via `tools`, returns a compact `summary` with `identity_ok` (plus paged `detail` and `lineage` on demand so it never floods the agent's context window), and proposes journal entries without posting unless explicitly requested.
""")

code(r"""
call_verb("data", {"kind": "rates", "rates": json.loads((SUBLEDGERS / "fx_rates.json").read_text())})
call_verb("data", {"kind": "ownership", "edges": [{"parent": "US", "child": "EMEA", "economic": "1.0", "control": True, "valid_from": "2023-02-01", "valid_to": "2030-01-01"}]})

fxt = run_op("fx_translate_v1", book="EMEA.mgmt", entity="EMEA", period="2026-01", to="USD")
fxv = run_op("fx_variance_v1", actual="9211028960.10", plan="8900000000.00", actual_rate="1.1000", plan_rate="1.0800", currency="USD")
cons = run_op("consolidate_v1", group="US", period="2026-01", currency="USD", books={"US": "US.mgmt", "EMEA": "EMEA.mgmt"})
print(f"fx_translate_v1 (EMEA->USD): CTA={fxt['summary']['cta']}, identity_ok={fxt['summary']['identity_ok']}")
print(f"fx_variance_v1             : op={bn(fxv['summary']['operational'])}, fx={bn(fxv['summary']['fx'])}, identity_ok={fxv['summary']['identity_ok']}")
print(f"consolidate_v1 (US+EMEA)   : entities={cons['summary']['entities']}, CTA={cons['summary']['cta']}, ic_breaks='{cons['summary']['ic_breaks']}', identity_ok={cons['summary']['identity_ok']}")

arr_lines = json.loads((SUBLEDGERS / "arr_contracts.json").read_text())
arr_b = run_op("arr_bridge_v1", lines=arr_lines, **{"from": "2025-01-31", "to": "2026-01-31", "currency": "USD"})
ret = run_op("retention_v1", lines=arr_lines, **{"from": "2025-02", "to": "2026-01", "currency": "USD"})
tie_arr = run_op("tie_arr_to_revenue_v1", arr="31500000000.00", recurring_revenue="31000000000.00",
                 timing="350000000.00", nonrecurring="0.00", usage="150000000.00", currency="USD")
print(f"\narr_bridge_v1              : {arr_b['summary']['starting']} -> {arr_b['summary']['ending']} | NRR={pct(arr_b['summary']['nrr'])}, GRR={pct(arr_b['summary']['grr'])}, identity_ok={arr_b['summary']['identity_ok']}")
print(f"retention_v1               : identity_ok={ret['summary']['identity_ok']}")
print(f"tie_arr_to_revenue_v1      : gap={bn(tie_arr['summary']['gap'])}, unexplained={tie_arr['summary']['unexplained']}, identity_ok={tie_arr['summary']['identity_ok']}")

hc = run_op("headcount_v1", employees=json.loads((SUBLEDGERS / "headcount_roster.json").read_text()), **{"from": "2026-02", "to": "2027-01", "currency": "USD"})
ds = run_op("debt_schedule_v1", instrument=json.loads((SUBLEDGERS / "debt_notes.json").read_text()), **{"from": "2026-02", "to": "2027-01", "currency": "USD"})
allocs = json.loads((SUBLEDGERS / "allocations.json").read_text())
a1 = run_op("allocate_v1", **allocs["direct"])
a2 = run_op("allocate_stepdown_v1", **allocs["stepdown"])
a3 = run_op("allocate_reciprocal_v1", **allocs["reciprocal"])
sched = json.loads((SUBLEDGERS / "schedules.json").read_text())
s_pre = run_op("schedule_v1", book="US.mgmt", entity="US", period="2026-02", kind="prepaid", items=sched["prepaid"], post=False)
s_dep = run_op("schedule_v1", book="US.mgmt", entity="US", period="2026-02", kind="depreciation", items=sched["depreciation"], post=False)
s_acc = run_op("schedule_v1", book="US.mgmt", entity="US", period="2026-01", kind="accrual_reversing", items=sched["accrual_reversing"], post=False)
r_rev = run_op("recognize_revenue_v1", book="US.mgmt", entity="US", period="2026-02", schedules=sched["revenue_schedules"], post=False)

print(f"\nheadcount_v1               : identity_ok={hc['summary']['identity_ok']}")
print(f"debt_schedule_v1           : closing={bn(ds['summary']['closing_principal'])}, interest={bn(ds['summary']['total_interest'])}, identity_ok={ds['summary']['identity_ok']}")
print(f"allocations (dir/step/rec) : {[a1['summary']['identity_ok'], a2['summary']['identity_ok'], a3['summary']['identity_ok']]}")
print(f"schedules (pre/dep/acc/rev): {[s_pre['summary']['identity_ok'], s_dep['summary']['identity_ok'], s_acc['summary']['identity_ok'], r_rev['summary']['identity_ok']]}")
""")

md(r"""
## 6. Workspace Function Library & Excel / CSV / Parquet Workflows

- **Function Library**: Analysts and agents can define reusable, type-checked, pure KPI functions (like `magic_number`) directly in the workspace without editing `.tern` files. Impure functions that peek at model measures are rejected.
- **Excel Round-Trip**: Export statements, multi-version scenario queries, and input templates to `.xlsx` (with exact decimals preserved in a hidden sheet and provenance headers), and import edited templates back atomically.
- **Parquet Backup**: Export every canonical DuckDB table to Parquet for lakehouse / BI consumption.

> **How AI agents use this:** Agents can extend the workspace's analytical vocabulary with `function check` → `function define` → `function test`, while host-side Excel/Parquet I/O stays strictly outside the agent sandbox (`SECURITY.md`: agents never read/write host files directly).
""")

code(r"""
ftern("fn", "define", "-e", "fn magic_number(net_new_arr: money<C>, sm_spend: money<C>) -> number = safe_div(net_new_arr, sm_spend, else: blank)",
      "--description", "SaaS sales efficiency: Net New ARR / S&M spend")
fn_test = json.loads(ftern("fn", "test", "magic_number(3500000000 USD, 10800000000 USD)").stdout)
bad_fn = ftern("fn", "define", "-e", "fn bad_peek(x: money<C>) -> money<C> = x + TotalRevenue", check=False)
print("magic_number($3.5B, $10.8B) =", fn_test["rows"][0]["result"])
print("impure function rejected    =", bad_fn.returncode != 0)

# Excel, CSV & Parquet exports + template round-trip import
ftern("export", "statement", "income_statement_v1", "--args",
      json.dumps({"book": "US.mgmt", "from": "2026-02", "to": "2027-01", "version": "Fcst"}),
      "--to", str(EXPORTS / "fy27_income_statement.xlsx"))
ftern("export", "query", "query TotalRevenue, OperatingIncome, NetIncome, FreeCashFlow by Time where Time in @FY27",
      "--version", "Fcst", "--version", "Downside", "--version", "Upside",
      "--to", str(EXPORTS / "fy27_scenarios.xlsx"))
ftern("export", "template", "Seats", "--version", "Fcst", "--to", str(EXPORTS / "seats_template.xlsx"))
ftern("import", str(EXPORTS / "seats_template.xlsx"))
print("Excel exports & Seats template round-trip import: OK")
""")

md(r"""
## 7. Governance, Time Travel, Audit Chain, Guarded SQL, SQL Pushdown & MCP

Finally, we verify `ftern`'s production controls:
1. **Bi-temporal time travel (`--as-recorded`)**: Reopen the workspace as it stood before a Q4 shock to reproduce any historical board pack exactly.
2. **Period close & version locking**: `close` marks `2026-01` `hard_closed`; `lock Budget` rejects any subsequent write with `FTERN_VERSION_LOCK`.
3. **Cryptographic audit verification (`verify`)**: Recomputes the hash chain over every append-only event.
4. **Guarded read-only SQL (`sql`)**: Allows analytical `SELECT` queries while blocking file access (`read_csv('/etc/passwd')` → `FTERN_GUARD`), DML, and audit-table tampering.
5. **SQL Pushdown (`calc-backend shadow`)**: Evaluates via DuckDB SQL pushdown and verifies cell-by-cell parity against the native Rust evaluator.
6. **MCP (`mcp --read-only`)**: Serves the exact same verbs over JSON-RPC stdio; queries succeed while writes are denied (`FTERN_GUARD`).

> **How AI agents use this:** Every surface (CLI, MCP, HTTP, Python/Node) calls the exact same `Agent::call(verb, args)` entrypoint. Default-deny security guarantees that an AI assistant connected over `mcp --read-only` can answer complex multi-scenario questions, explain any cell, and run guarded SQL — with **zero** ability to mutate numbers, read local files, or bypass locks.
""")

code(r"""
before_shock = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")
time.sleep(0.02)
ftern("write", "ProServRevenue", "--version", "Downside", "--cell", "Time=2027-01", "--value", "100000000", "--reason", "Q4 services shock")
now_v = json.loads(ftern("query", "query ProServRevenue where Time = @2027-01", "--version", "Downside", "--format", "json").stdout)["detail"]["first_page"][0]["ProServRevenue"]
past_v = json.loads(ftern("--as-recorded", before_shock, "query", "query ProServRevenue where Time = @2027-01", "--version", "Downside", "--format", "json").stdout)["detail"]["first_page"][0]["ProServRevenue"]
print(f"Time travel (--as-recorded): past={past_v} vs now={now_v}")

ftern("close", "US.mgmt", "2026-01", "--status", "hard_closed")
ftern("lock", "Budget")
lk = ftern("--json", "write", "ProServRevenue", "--version", "Budget", "--cell", "Time=2026-02", "--value", "999", check=False)
print("Write to locked Budget     :", json.loads(lk.stderr or lk.stdout)["error"]["code"])

ver = json.loads(ftern("--json", "verify").stdout)
print("Audit hash-chain verify    :", ver["summary"])

sql_ok = json.loads(ftern("sql", "SELECT entry_type, count(*) AS n FROM ftern.journal_entry GROUP BY 1 ORDER BY 2 DESC").stdout)
sql_bad = ftern("sql", "SELECT * FROM read_csv('/etc/passwd')", check=False)
print("Guarded SQL SELECT         :", sql_ok["rows"])
print("Guarded SQL blocks file I/O:", json.loads(sql_bad.stderr or sql_bad.stdout)["error"]["code"])

ftern("calc-backend", "shadow", "--min-rows", "1")
sh = json.loads(ftern("query", "query TotalRevenue, NetIncome by Time.fiscal_quarter where Time in @FY27", "--version", "Fcst", "--format", "json").stdout)
ftern("calc-backend", "native")
print("SQL pushdown shadow parity :", sh["ok"])

mcp_in = "\n".join(json.dumps(m) for m in [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "ftern_query", "arguments": {"query": "query TotalRevenue, NetIncome where Time = @FY27", "versions": ["Fcst", "Downside", "Upside"]}}},
    {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ftern_write", "arguments": {"version": "Downside", "input": "TaxRate", "cell": {"Time": "2026-02"}, "value": "0.5"}}},
]) + "\n"
mcp_out = [json.loads(line) for line in ftern("mcp", "--read-only", input_text=mcp_in).stdout.splitlines() if line.strip()]
m2 = next(m for m in mcp_out if m.get("id") == 2)["result"]["structuredContent"]
m3 = next(m for m in mcp_out if m.get("id") == 3)["result"]["structuredContent"]
print("MCP --read-only query      :", [(r["version"], bn(r["TotalRevenue"]), bn(r["NetIncome"])) for r in m2["detail"]["first_page"]])
print("MCP --read-only write block:", m3["error"]["code"])

# Clean up the scratch notebook workspace (the main workspace remains at notebooks/three-statement/cloudforce.ftern)
for p in (WS, pathlib.Path(str(WS) + ".wal")):
    if p.exists():
        p.unlink()
""")

md(r"""
## 8. Building Budgets, Forecasts & Historical Financials: `ftern` vs. Native Code / Excel

When teams (or AI agents) build financial models "natively" — meaning ad-hoc Python/pandas scripts, custom SQL pipelines, or hand-linked Excel workbooks — they end up re-implementing accounting, dimensionality, versioning, and auditability from scratch, usually with subtle bugs. Below is a concrete comparison of what `ftern` gives you out of the box versus building natively.

### Side-by-Side Comparison

| Capability | Building with `ftern` | Building Natively (Python/pandas, SQL, or Excel) |
|---|---|---|
| **Numeric Precision** | **Exact fixed/arbitrary-scale `Dec` everywhere**; largest-remainder `distribute` guarantees spreads and allocations sum to the exact penny. Floats are banned near money. | IEEE-754 `float64` in pandas/Excel silently accumulates rounding drift (`0.1 + 0.2 != 0.3`), forcing ugly "rounding plugs" on financial statements. |
| **Accounting Identities** | **Identity-or-error (`identity_ok: true` or `FTERN_*`)**. Every TB, BS, indirect/direct CF, PVM, ARR bridge, FX translation, and consolidation proves its mathematical identity or fails loudly. | Silent failures: a missing sign flip or forgotten working-capital account quietly produces a balance sheet that is off by $14M or a cash flow with an unexplained plug. |
| **Dimensional & Unit Safety** | **Compile-time Tern type checker**: prevents adding USD + EUR, multiplying `money * money`, summing ratios across months, or accidentally broadcasting a scalar across an unrelated dimension (replication rule). | pandas merges silently broadcast or fan-out rows (double-counting revenue!); Excel `SUMIF` happily adds percentages or mixed currencies without warning. |
| **Blank vs. Zero Semantics** | **Blank is not zero** unless a `default` is declared — missing actuals or unpopulated forecast months never masquerade as `$0`. | `fillna(0)` or empty Excel cells silently turn missing data into zero, distorting averages, margins, and YoY growth rates. |
| **Three-Statement Integration** | **Declarative `post` rules + `plan_postings_v1`** automatically generate balanced double-entry journals from driver measures, so IS, BS, and CF tie across historical actuals and future forecasts in one ledger. | Hand-coding BS and CF roll-forwards in Python or Excel is the #1 source of circular references, broken links, and reconciliation hours during every re-forecast. |
| **Versions, Scenarios & Writes** | **Native inheritance** (`Downside` / `Upside` store only diffs on top of `Fcst`), exact `spread`, `adjust`, `hold`, `dry_run`, and `lock`. | Copying tabs (`Budget_v3_FINAL_v2.xlsx`) or duplicating DataFrames — impossible to diff cleanly, easy to overwrite locked budget cells. |
| **Audit Trail & Time Travel** | **Append-only DuckDB store + cryptographic hash chain (`verify`) + `--as-recorded` time travel**. Reproduce any historical board pack down to the microsecond and model hash. | Overwriting cells or CSVs destroys history. Answering *"what did our Q4 forecast look like before the Nov 15 board meeting?"* requires manual git/file archaeology. |
| **AI Agent Safety & Reliability** | **Single audited `Agent::call` surface** (CLI, MCP, HTTP), default-deny `--read-only`, guarded SQL, `dry_run` write previews, structured `FTERN_*` error fixes, and `run_id` citations. | Giving an LLM raw Python/SQL/Excel write access risks silent formula corruption, hallucinated arithmetic, unguarded file/network I/O, and un-auditable mutations. |

---

### How AI Agents Actually Work Best with `ftern`

Instead of asking an LLM to *compute* financial statements or *write* 500 lines of fragile pandas code every time a CFO asks a question, **`ftern` turns the LLM into a safe, high-leverage FP&A operator**:

1. **Discover (`orient`, `describe`, `members`)**: The agent reads the exact chart of accounts, dimensions, versions, and driver formulas in milliseconds — no guessing column names.
2. **Analyze (`query`, `run`, `explain`, `sql`)**: The agent runs exact queries, variance bridges, PVM decompositions, ARR bridges, and consolidations. Every number comes back with its currency, `identity_ok`, and `run_id`, and `explain` gives the agent the exact formula tree to narrate *why* a number moved.
3. **Simulate Safely (`write --dry-run`, `hold`, child scenarios)**: When asked *"What happens to FY27 FCF if PlatformCloud seats grow 5% faster and we cap Q3 CapEx at $230M?"*, the agent previews the exact cell changes with `dry_run: true`, commits to a child scenario (`Upside`) with an audit `reason`, re-runs `plan_postings_v1` + `cash_forecast_v1`, and reports the exact delta — without ever touching locked `Budget` or `Actual`.
4. **Verify & Govern (`verify`, `--as-recorded`, `mcp --read-only`)**: Finance teams can expose a live workspace to an executive Q&A bot over `ftern mcp --read-only` knowing it is mathematically impossible for the agent to alter a single cell, leak a host file, or invent a number that violates a financial identity.

### When Native Tools Still Complement `ftern`

`ftern` is deliberately focused on **exact financial modeling, ledgers, statements, and planning** — not general data science or presentation design. The ideal modern FP&A stack pairs:
- **Python / SQL upstream** for ETL, CRM/ERP extraction, ML churn/demand prediction, and feeding clean driver CSVs/JSON into `ftern`;
- **`ftern` at the core** as the single, exact, audited, identity-verified financial engine; and
- **Excel / BI / Notebooks downstream** (via `ftern export` to `.xlsx` or Parquet) for executive decks, charts, and board packs.
""")


def execute_and_write():
    ns = {}
    exec_count = 0
    for i, cell in enumerate(cells):
        if cell["cell_type"] != "code":
            continue
        exec_count += 1
        cell["execution_count"] = exec_count
        buf_out = io.StringIO()
        buf_err = io.StringIO()
        try:
            with redirect_stdout(buf_out), redirect_stderr(buf_err):
                exec(compile(cell["source"], f"<cell-{exec_count}>", "exec"), ns)
        except Exception:
            traceback.print_exc(file=buf_err)
            print(f"ERROR in cell {exec_count}:\n{buf_err.getvalue()}", file=sys.stderr)
            raise
        out_text = buf_out.getvalue()
        err_text = buf_err.getvalue()
        outputs = []
        if out_text:
            outputs.append({
                "output_type": "stream",
                "name": "stdout",
                "text": [l + "\n" for l in out_text.splitlines()],
            })
        if err_text:
            outputs.append({
                "output_type": "stream",
                "name": "stderr",
                "text": [l + "\n" for l in err_text.splitlines()],
            })
        cell["outputs"] = outputs
        print(f"Executed cell {exec_count}: {len(out_text.splitlines())} stdout lines")

    # Format source as list of lines with trailing newlines (standard ipynb format)
    for idx, c in enumerate(cells):
        c["id"] = f"c{idx:02d}"
        lines = c["source"].split("\n")
        c["source"] = [l + "\n" for l in lines[:-1]] + [lines[-1]]

    nb = {
        "cells": cells,
        "metadata": {
            "kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"},
            "language_info": {"name": "python"},
        },
        "nbformat": 4,
        "nbformat_minor": 5,
    }
    OUT_NB.write_text(json.dumps(nb, indent=1) + "\n")
    print(f"\nWrote executed notebook: {OUT_NB} ({len(cells)} cells, {exec_count} executed code cells)")


if __name__ == "__main__":
    execute_and_write()

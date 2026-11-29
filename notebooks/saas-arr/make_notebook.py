#!/usr/bin/env python3
"""Builds AND executes `notebooks/saas-arr/saas_arr_retention.ipynb` with live,
verified outputs from the Meridian SaaS multi-currency ARR & cohort dataset.
"""
import io
import json
import pathlib
import sys
import traceback
from contextlib import redirect_stdout, redirect_stderr

BASE = pathlib.Path(__file__).resolve().parent
OUT_NB = BASE / "saas_arr_retention.ipynb"

cells = []


def md(text: str):
    cells.append({"cell_type": "markdown", "metadata": {}, "source": text.strip("\n")})


def code(text: str):
    cells.append({"cell_type": "code", "metadata": {}, "execution_count": None, "outputs": [], "source": text.strip("\n")})


md(r"""
# SaaS ARR Bridge, Cohort Retention & Revenue Tie-Out with `ftern` — Meridian SaaS (FY24–FY25)

This notebook demonstrates end-to-end **B2B SaaS ARR & Retention analytics** using **`ftern`** on a realistic multi-currency, multi-segment recurring contract subledger (`notebooks/saas-arr/data/`), modeled after public SaaS benchmark distributions (Enterprise, Mid-Market, and SMB tiers):

- **40 B2B customers / 57 recurring contract lines** across `2024-01` through `2025-12`
- **3 currencies** (`USD`, `EUR`, `GBP`) with monthly closing FX rates (`48` FX rate rows)
- **3 billing frequencies** (`annual`, `quarterly`, `monthly`) automatically annualized (`× 1`, `× 4`, `× 12`)
- **All ARR movement classes**: `new`, `expansion` (seat + price + cross-sell add-ons), `contraction`, `churn`, and **win-back `reactivation`** (customers who churned in 2024 and returned within the 12-month lookback window)
- **Usage-variable overage lines** (`class: usage_variable`) excluded from committed ARR by default, and included on demand via `include_usage=True`

We run `arr_bridge_v1` (constant-currency & reported FX modes, quarterly & by segment), `waterfall_v1`, `retention_v1` (cohort × age grid), `tie_arr_to_revenue_v1`, and workspace KPI functions (`magic_number`, `saas_quick_ratio`).
""")

code(r"""
import json, pathlib, subprocess
from decimal import Decimal as D, ROUND_HALF_EVEN

REPO = pathlib.Path.cwd().resolve()
while not (REPO / "Cargo.toml").exists() and REPO != REPO.parent:
    REPO = REPO.parent

BASE = REPO / "notebooks/saas-arr"
BIN = next((p for p in [REPO / "target/release/ftern", REPO / "target/debug/ftern"] if p.exists()), None)
assert BIN is not None, "Build ftern first: cargo build -p ftern-cli"

WS = BASE / "saas_arr_nb.ftern"
DATA = BASE / "data"
MODEL = BASE / "model"

for p in (WS, pathlib.Path(str(WS) + ".wal")):
    if p.exists():
        p.unlink()

def ftern(*args, ws=True, check=True):
    cmd = [str(BIN)] + (["--ws", str(WS)] if ws else []) + [str(a) for a in args]
    r = subprocess.run(cmd, cwd=REPO, capture_output=True, text=True)
    if check and r.returncode != 0:
        raise RuntimeError(f"ftern failed ({r.returncode}): {r.stderr[-400:]}")
    return r

def run_op(op, **args):
    r = ftern("--json", "run", op, "--args", json.dumps(args), check=False)
    return json.loads(r.stdout.strip() or r.stderr.strip())

def call_verb(verb, args):
    r = ftern("--json", "call", verb, json.dumps(args), check=False)
    return json.loads(r.stdout.strip() or r.stderr.strip())

def usd(x):
    v = D(str(x).split()[0])
    return f"${v:,.2f}"

def pct(x):
    return "—" if x is None else f"{(D(str(x)) * 100).quantize(D('0.1'), ROUND_HALF_EVEN)}%"

print("model check :", ftern("check", str(MODEL), ws=False).stdout.strip())
ftern("--json", "load", str(MODEL))

# Load FX rates (EUR/USD and GBP/USD closing rates across 2024-2025)
fx_rates = json.loads((DATA / "fx_rates.json").read_text())
lines = json.loads((DATA / "recurring_lines.json").read_text())
res_fx = call_verb("data", {"kind": "rates", "rates": fx_rates})
assert res_fx["ok"], res_fx
print(f"Loaded {len(fx_rates)} FX closing rates and {len(lines)} recurring contract lines.")
""")

md(r"""
## 1. Full-Year FY25 ARR Bridge: Constant Currency vs. Reported FX vs. Usage-Included

`arr_bridge_v1` enforces the exact SaaS identity (`spec/09-planning.md` §7.1):
- **Constant currency mode** (`fx_mode="constant"`, default): converts both Starting and Ending ARR at `to`'s closing rate (`fx = $0.00`).
- **Reported FX mode** (`fx_mode="reported"`): converts Starting ARR at `from`'s closing rate (`2024-12-31`) and Ending ARR at `to`'s closing rate (`2025-12-31`), isolating the exact FX translation tailwind/headwind so `Starting + New + Expansion + Reactivation − Contraction − Churn + FX = Ending`.
- **Usage-variable lines**: excluded by default (`include_usage=False`), or included with `include_usage=True` to compare Committed ARR vs. Total Run-Rate ARR.
""")

code(r"""
const_b = run_op("arr_bridge_v1", lines=lines, **{"from": "2024-12-31", "to": "2025-12-31", "currency": "USD"})
rep_b   = run_op("arr_bridge_v1", lines=lines, **{"from": "2024-12-31", "to": "2025-12-31", "currency": "USD", "fx_mode": "reported"})
usage_b = run_op("arr_bridge_v1", lines=lines, **{"from": "2024-12-31", "to": "2025-12-31", "currency": "USD", "include_usage": True})

print(f"{'Metric':22} {'Constant CCY':>16} {'Reported FX':>16} {'Incl. Usage':>16}")
print("-" * 74)
for field, label in [
    ("starting", "Starting ARR (Dec 24)"),
    ("new", "+ New Logos"),
    ("expansion", "+ Expansion"),
    ("reactivation", "+ Reactivation"),
    ("contraction", "- Contraction"),
    ("churn", "- Churn"),
    ("fx", "+ FX Translation"),
    ("ending", "Ending ARR (Dec 25)"),
]:
    print(f"{label:22} {usd(const_b['summary'][field]):>16} {usd(rep_b['summary'][field]):>16} {usd(usage_b['summary'][field]):>16}")
print("-" * 74)
for field, label in [("nrr", "Net Dollar Retention"), ("grr", "Gross Dollar Retention"), ("logo_gross_retention", "Logo Gross Retention")]:
    print(f"{label:22} {pct(const_b['summary'][field]):>16} {pct(rep_b['summary'][field]):>16} {pct(usage_b['summary'][field]):>16}")
print(f"{'identity_ok':22} {str(const_b['summary']['identity_ok']):>16} {str(rep_b['summary']['identity_ok']):>16} {str(usage_b['summary']['identity_ok']):>16}")
""")

md(r"""
## 2. Customer-Level Movement Attribution & Executive Waterfall

Let's inspect the customer-level classifications returned by `arr_bridge_v1` — specifically highlighting **win-back reactivations** (`HarborHealth`, `UrbanRoast`), major **expansions**, **contractions**, and **churns** — and feed the bridge into `waterfall_v1` to generate an audited running-balance waterfall.
""")

code(r"""
# Group customer movements by class
by_class = {}
for cust, start_s, end_s, cls, amt_s in rep_b["detail"]["first_page"]:
    by_class.setdefault(cls, []).append((cust, start_s, end_s, amt_s))

print("Customer movement summary (FY25 Reported FX):")
for cls in ("new", "expansion", "reactivation", "contraction", "churn", "flat"):
    items = by_class.get(cls, [])
    tot = sum((D(x[3].split()[0]) for x in items), D("0.00"))
    sample = ", ".join(x[0] for x in items[:4]) + ("..." if len(items) > 4 else "")
    print(f"  {cls:14} ({len(items):2d} logos) {usd(tot):>14}  [{sample}]")

# Build audited executive waterfall via waterfall_v1
s = rep_b["summary"]
def amt(k): return D(s[k].split()[0])
wf = run_op("waterfall_v1",
            opening=str(amt("starting")),
            currency="USD",
            steps=[
                ["New Logos", str(amt("new"))],
                ["Expansion", str(amt("expansion"))],
                ["Reactivation", str(amt("reactivation"))],
                ["Contraction", str(-amt("contraction"))],
                ["Churn", str(-amt("churn"))],
                ["FX Translation", str(amt("fx"))],
            ],
            close=str(amt("ending")))

print(f"\nExecutive ARR Waterfall (identity_ok={wf['summary']['identity_ok']}):")
for step, delta, running in wf["detail"]["first_page"]:
    print(f"  {step:18} {usd(delta):>15}  -> running: {usd(running):>15}")
""")

md(r"""
## 3. Quarterly ARR Progression & Segment Benchmarking (Enterprise vs. Mid-Market vs. SMB)

Because `arr_bridge_v1` operates on any date pair and any filtered slice of `recurring_lines`, we can run:
1. **Quarterly ARR bridges** across Q1–Q4 FY25 (`2024-12-31` → `2025-03-31` → `2025-06-30` → `2025-09-30` → `2025-12-31`)
2. **Segment benchmarks** comparing Enterprise vs. Mid-Market vs. SMB NRR, GRR, and Logo Retention.
""")

code(r"""
quarters = [
    ("Q1 FY25", "2024-12-31", "2025-03-31"),
    ("Q2 FY25", "2025-03-31", "2025-06-30"),
    ("Q3 FY25", "2025-06-30", "2025-09-30"),
    ("Q4 FY25", "2025-09-30", "2025-12-31"),
]
print("Quarterly Reported ARR Bridge (FY25):")
print(f"{'Quarter':8} {'Start ARR':>13} {'New+React':>12} {'Exp':>11} {'Contr+Chrn':>12} {'FX':>9} {'End ARR':>13} {'NRR':>6} {'GRR':>6}")
print("-" * 98)
for label, f_dt, t_dt in quarters:
    qb = run_op("arr_bridge_v1", lines=lines, **{"from": f_dt, "to": t_dt, "currency": "USD", "fx_mode": "reported"})["summary"]
    nr = D(qb["new"].split()[0]) + D(qb["reactivation"].split()[0])
    cc = -(D(qb["contraction"].split()[0]) + D(qb["churn"].split()[0]))
    print(f"{label:8} {usd(qb['starting']):>13} {usd(nr):>12} {usd(qb['expansion']):>11} {usd(cc):>12} {usd(qb['fx']):>9} {usd(qb['ending']):>13} {pct(qb['nrr']):>6} {pct(qb['grr']):>6}")

print("\nFY25 Segment Benchmark (Constant Currency):")
print(f"{'Segment':12} {'Start ARR':>13} {'End ARR':>13} {'Net New':>13} {'NRR':>7} {'GRR':>7} {'Logo Ret':>9} {'ID OK'}")
print("-" * 86)
for seg in ("Enterprise", "MidMarket", "SMB"):
    seg_lines = [l for l in lines if l["segment"] == seg]
    sb = run_op("arr_bridge_v1", lines=seg_lines, **{"from": "2024-12-31", "to": "2025-12-31", "currency": "USD"})["summary"]
    net_new = D(sb["ending"].split()[0]) - D(sb["starting"].split()[0])
    print(f"{seg:12} {usd(sb['starting']):>13} {usd(sb['ending']):>13} {usd(net_new):>13} {pct(sb['nrr']):>7} {pct(sb['grr']):>7} {pct(sb['logo_gross_retention']):>9}  {sb['identity_ok']}")
""")

md(r"""
## 4. Cohort Retention Matrix (`retention_v1`)

`retention_v1` assigns each customer to the first period in which they had positive committed ARR and tracks both **Dollar Retention %** and **Active Logo Count** at every cohort age (`0, 1, 2, ...`). A reactivated customer stays in their original cohort (`spec/09-planning.md` §7.2). Let's inspect the quarterly-milestone cohort grid across 2024–2025.
""")

code(r"""
ret = run_op("retention_v1", lines=lines, **{"from": "2024-01", "to": "2025-12", "currency": "USD"})
assert ret["ok"] and ret["summary"]["identity_ok"], ret

# Fetch all pages of the cohort grid via `detail` verb (ftern pages large run outputs by default)
rows = call_verb("detail", {"run_id": ret["summary"]["run_id"], "offset": 0, "limit": 500})["rows"]

# Organize into cohort -> {age: (arr, logos)}
grid = {}
for coh, age, arr_s, logos in rows:
    grid.setdefault(coh, {})[int(age)] = (D(arr_s.split()[0]), int(logos))

# Print major acquisition cohorts at milestone ages (0, 3, 6, 9, 12, 18, 23 months)
milestones = [0, 3, 6, 9, 12, 18, 23]
major_cohorts = ["2024-01", "2024-04", "2024-07", "2024-10", "2025-01", "2025-04"]

print("Dollar Retention % by Cohort & Age (Months):")
header = f"{'Cohort':8} {'Age 0 ARR':>13} {'Logos':>5} | " + " ".join(f"{'M'+str(m):>7}" for m in milestones)
print(header)
print("-" * len(header))
for coh in major_cohorts:
    if coh not in grid:
        continue
    base_arr, base_n = grid[coh][0]
    cells_str = []
    for m in milestones:
        if m in grid[coh]:
            r_pct = (grid[coh][m][0] / base_arr * 100).quantize(D("0.1"), ROUND_HALF_EVEN)
            cells_str.append(f"{r_pct:>6}%")
        else:
            cells_str.append(f"{'—':>7}")
    print(f"{coh:8} {usd(base_arr):>13} {base_n:>5} | " + " ".join(cells_str))
""")

md(r"""
## 5. ARR-to-GAAP-Revenue Reconciliation (`tie_arr_to_revenue_v1`) & SaaS Efficiency KPIs

CFOs and auditors always ask: *"Why is Ending ARR (~$8.14M) higher than Trailing-12-Month GAAP Recurring Revenue ($6.95M)?"*
`tie_arr_to_revenue_v1` reconciles the exact gap into **timing** (deferred revenue / mid-year bookings run-rate), **non-recurring** (implementation/setup), **usage** (variable overages), and **unexplained** — guaranteeing the buckets sum to the exact gap.

We also register pure SaaS efficiency KPIs (`saas_quick_ratio` and `magic_number`) directly in the workspace function library (`ftern fn define`).
""")

code(r"""
end_arr = D(rep_b["summary"]["ending"].split()[0])
ttm_rec_rev = D("6950000.00")
usage_rev   = D("234400.00")
nonrec_rev  = D("185000.00")
timing_gap  = end_arr - ttm_rec_rev - usage_rev - nonrec_rev

# 1. Clean tie-out (unexplained = $0.00)
tie_clean = run_op("tie_arr_to_revenue_v1",
                   arr=f"{end_arr:.2f}", recurring_revenue=f"{ttm_rec_rev:.2f}",
                   timing=f"{timing_gap:.2f}", nonrecurring=f"{nonrec_rev:.2f}",
                   usage=f"{usage_rev:.2f}", currency="USD")
print(f"ARR-to-Revenue Tie-Out (clean): gap={usd(tie_clean['summary']['gap'])}, unexplained={usd(tie_clean['summary']['unexplained'])}, identity_ok={tie_clean['summary']['identity_ok']}")
for bucket, amt_s in tie_clean["detail"]["first_page"]:
    print(f"  {bucket:15}: {usd(amt_s):>14}")

# 2. Define pure SaaS KPI functions in workspace library
ftern("fn", "define", "-e",
      "fn saas_quick_ratio(gross_add: money<C>, gross_loss: money<C>) -> number = safe_div(gross_add, gross_loss, else: blank)",
      "--description", "SaaS Quick Ratio = (New + Expansion + Reactivation) / (Contraction + Churn)")
ftern("fn", "define", "-e",
      "fn magic_number(net_new_arr: money<C>, sm_spend: money<C>) -> number = safe_div(net_new_arr, sm_spend, else: blank)",
      "--description", "SaaS Magic Number = Net New ARR / S&M Spend")

gross_add  = amt("new") + amt("expansion") + amt("reactivation")
gross_loss = amt("contraction") + amt("churn")
net_new    = amt("ending") - amt("starting")

qr = json.loads(ftern("fn", "test", f"saas_quick_ratio({gross_add:.2f} USD, {gross_loss:.2f} USD)").stdout)["rows"][0]["result"]
mn = json.loads(ftern("fn", "test", f"magic_number({net_new:.2f} USD, 3850000.00 USD)").stdout)["rows"][0]["result"]
print(f"\nWorkspace KPI Functions:")
print(f"  SaaS Quick Ratio : {D(qr).quantize(D('0.01'), ROUND_HALF_EVEN)}x (benchmark > 4.0x is top-quartile)")
print(f"  Magic Number     : {D(mn).quantize(D('0.01'), ROUND_HALF_EVEN)}x (benchmark > 0.75x is efficient)")

# Clean up scratch notebook workspace
for p in (WS, pathlib.Path(str(WS) + ".wal")):
    if p.exists():
        p.unlink()
""")

md(r"""
## 6. Using SaaS ARR & Retention Tables in Excel (`ftern` Excel Add-in)

See [`notebooks/EXCEL_ADDIN_GUIDE.md`](../EXCEL_ADDIN_GUIDE.md) for step-by-step Excel Add-in instructions:

- **Live Multi-Cloud ARR & KPI Grids** (on `notebooks/three-statement/cloudforce.ftern` served via `ftern --ws notebooks/three-statement/cloudforce.ftern serve --http 127.0.0.1:7471 --addin`):
  - Use **Pivot** tab → **By Cloud** or **KPIs** preset → **Insert Pivot Grid** (exact decimal totals) or **Flat Excel Table** (for native Excel charts).
  - Or use live custom functions in any cell:
    ```excel
    =FTERN.QUERY("query SubRevenue by Product, Time.fiscal_quarter where Time in @FY27", "Fcst")
    =FTERN.VALUE("ImpliedARR", "Fcst", "Time=@FY27")
    =FTERN.STAMP()
    ```
- **Customer ARR Bridge & Cohort Matrix**: Pair the verified `arr_bridge_v1` / `retention_v1` outputs with live **Statements** tabs and click **Inspect → Refresh All & Stamp Pack** to keep GAAP revenue and ARR tied to a single `model_hash` and `seq`.
""")


def execute_and_write():
    ns = {}
    exec_count = 0
    for cell in cells:
        if cell["cell_type"] != "code":
            continue
        exec_count += 1
        cell["execution_count"] = exec_count
        buf_out, buf_err = io.StringIO(), io.StringIO()
        try:
            with redirect_stdout(buf_out), redirect_stderr(buf_err):
                exec(compile(cell["source"], f"<saas-arr-cell-{exec_count}>", "exec"), ns)
        except Exception:
            traceback.print_exc(file=buf_err)
            print(f"ERROR in SaaS ARR cell {exec_count}:\n{buf_err.getvalue()}", file=sys.stderr)
            raise
        outputs = []
        if buf_out.getvalue():
            outputs.append({"output_type": "stream", "name": "stdout", "text": [l + "\n" for l in buf_out.getvalue().splitlines()]})
        if buf_err.getvalue():
            outputs.append({"output_type": "stream", "name": "stderr", "text": [l + "\n" for l in buf_err.getvalue().splitlines()]})
        cell["outputs"] = outputs
        print(f"[saas_arr] cell {exec_count}: {len(buf_out.getvalue().splitlines())} stdout lines")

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
    print(f"Wrote {OUT_NB} ({len(cells)} cells, {exec_count} executed)")


if __name__ == "__main__":
    execute_and_write()

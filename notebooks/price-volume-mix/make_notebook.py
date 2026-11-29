#!/usr/bin/env python3
"""Builds AND executes `notebooks/price-volume-mix/pvm_analysis.ipynb` with live,
verified outputs from the multi-product x multi-channel PVM dataset.
"""
import io
import json
import pathlib
import sys
import traceback
from contextlib import redirect_stdout, redirect_stderr

BASE = pathlib.Path(__file__).resolve().parent
OUT_NB = BASE / "pvm_analysis.ipynb"

cells = []


def md(text: str):
    cells.append({"cell_type": "markdown", "metadata": {}, "source": text.strip("\n")})


def code(text: str):
    cells.append({"cell_type": "code", "metadata": {}, "execution_count": None, "outputs": [], "source": text.strip("\n")})


md(r"""
# Price-Volume-Mix (PVM) Analysis with `ftern` — Multi-Product × Multi-Channel Portfolio (FY25)

This notebook walks through a rigorous **Price-Volume-Mix (PVM)** revenue decomposition using **`ftern`** on a synthetic 6-product × 3-channel × 12-month commercial dataset (`notebooks/price-volume-mix/data/`):

- **6 Products**: `EnterpriseSuite` ($1,850 ASP), `AIAddon` ($650), `ProTier` ($480), `AnalyticsAddon` ($320), `SupportPlan` ($260), and `StarterTier` ($140)
- **3 Channels**: `Direct`, `Partner`, `SelfServe`
- **3 Versions**: `Budget` (plan), `Actual` (enterprise/AI mix shift + H2 list price hike + SelfServe discounting), and `Promo` (a child scenario inheriting `Budget` to simulate a Q4 promotional discount campaign)

### Exact PVM Identities Enforced by `pvm_v1` (`spec/09-planning.md` §4.2)
For every member $i$ of the mix dimension with baseline $(V_{0,i}, R_{0,i})$ and comparison $(V_{1,i}, R_{1,i})$:
- **Volume** $= \sum_i (V_{1,i} - V_{0,i}) \cdot R_{0,i}$, split exactly into:
  - **Pure Volume** $= \sum_i (V_1 - V_0) \cdot s_{0,i} \cdot R_{0,i}$ (total unit growth at constant baseline mix)
  - **Mix** $= \sum_i (V_1 \cdot s_{1,i} - V_1 \cdot s_{0,i}) \cdot R_{0,i}$ (shift toward higher- or lower-ASP products)
- **Rate (Price)** $= \sum_i V_{0,i} \cdot (R_{1,i} - R_{0,i})$
- **Cross** $= \sum_i (V_{1,i} - V_{0,i}) \cdot (R_{1,i} - R_{0,i})$ (always explicit — never silently buried in Price or Volume!)
- **Double Identity**: $\text{Pure Volume} + \text{Mix} = \text{Volume}$ and $\text{Volume} + \text{Rate} + \text{Cross} = \Delta\text{Revenue}$ (`identity_ok: true`).
""")

code(r"""
import json, pathlib, subprocess
from decimal import Decimal as D, ROUND_HALF_EVEN

REPO = pathlib.Path.cwd().resolve()
while not (REPO / "Cargo.toml").exists() and REPO != REPO.parent:
    REPO = REPO.parent

BASE = REPO / "notebooks/price-volume-mix"
BIN = next((p for p in [REPO / "target/release/ftern", REPO / "target/debug/ftern"] if p.exists()), None)
assert BIN is not None, "Build ftern first: cargo build -p ftern-cli"

WS = BASE / "pvm_nb.ftern"
DATA = BASE / "data"
MODEL = BASE / "model"
EXPORTS = BASE / "exports"
EXPORTS.mkdir(parents=True, exist_ok=True)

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

def usd(x):
    v = D(str(x).split()[0])
    return f"${v:,.2f}"

def m_usd(x):
    v = D(str(x).split()[0]) / D("1000000")
    return f"${v:,.2f}M"

print("model check :", ftern("check", str(MODEL), ws=False).stdout.strip())
ftern("--json", "load", str(MODEL))

for ver in ("Budget", "Actual"):
    ftern("import-inputs", str(DATA / f"units_{ver.lower()}.csv"), "--input", "Units", "--version", ver)
    ftern("import-inputs", str(DATA / f"price_{ver.lower()}.csv"), "--input", "UnitPrice", "--version", ver)

q = json.loads(ftern("query", "query TotalRevenue, TotalUnits, BlendedASP where Time = @FY25",
                     "--version", "Budget", "--version", "Actual", "--format", "json").stdout)
print("\nFY25 Headline Totals (Budget vs Actual):")
for row in q["detail"]["first_page"]:
    print(f"  {row['version']:8} Rev={m_usd(row['TotalRevenue']):>9}  Units={row['TotalUnits']:>12}  Blended ASP={usd(row['BlendedASP']):>10}")
""")

md(r"""
## 1. Full-Year FY25 PVM Decomposition by Product (`Actual` vs. `Budget`)

Notice something fascinating in the headline numbers above: **Total Units barely grew**, yet **Total Revenue beat Budget significantly** and **Blended ASP jumped**. Why? Let's run `pvm_v1` over `mix="Product"` to separate **Pure Volume**, **Product Mix**, **Rate (Price)**, and **Cross** — both at the portfolio level and for every individual product.
""")

code(r"""
pvm_fy = run_op("pvm_v1", volume="Units", rate="UnitPrice", left="Actual", right="Budget", mix="Product")
assert pvm_fy["ok"] and pvm_fy["summary"]["identity_ok"], pvm_fy
ps = pvm_fy["summary"]

print(f"FY25 PVM Summary (Actual vs Budget, mix=Product) | identity_ok={ps['identity_ok']}")
print(f"  Total Revenue Variance : {usd(ps['total']):>14}")
print(f"  ├─ Volume              : {usd(ps['volume']):>14}")
print(f"  │  ├─ Pure Volume      : {usd(ps['pure_volume']):>14}")
print(f"  │  └─ Product Mix      : {usd(ps['mix']):>14}")
print(f"  ├─ Rate (Price)        : {usd(ps['rate']):>14}")
print(f"  └─ Cross (ΔV × ΔR)     : {usd(ps['cross']):>14}\n")

print(f"{'Product':16} {'Pure Vol':>13} {'Mix':>13} {'= Volume':>13} {'Rate':>13} {'Cross':>11} {'Total':>13}")
print("-" * 96)
for prod, vol_s, rate_s, cross_s, mix_s, pure_s in pvm_fy["detail"]["first_page"]:
    tot = D(vol_s.split()[0]) + D(rate_s.split()[0]) + D(cross_s.split()[0])
    print(f"{prod:16} {usd(pure_s):>13} {usd(mix_s):>13} {usd(vol_s):>13} {usd(rate_s):>13} {usd(cross_s):>11} {usd(tot):>13}")
""")

md(r"""
## 2. Channel-Filtered & Quarterly PVM — Uncovering Hidden Channel Divergence

A portfolio-level beat can hide very different channel dynamics. Using `pvm_v1`'s `filter` parameter, we decompose:
1. **By Channel** (`Direct`, `Partner`, `SelfServe`) — revealing how strong Direct enterprise mix & pricing offset SelfServe volume & price erosion.
2. **By Quarter** (`@FY25.Q1`..`@FY25.Q4`) — showing the exact H2 (`Q3`–`Q4`) jump in Rate (Price) when the mid-year list price increase took effect!
""")

code(r"""
print("FY25 PVM by Channel (mix=Product):")
print(f"{'Channel':10} {'Pure Vol':>12} {'Mix':>12} {'Rate':>12} {'Cross':>10} {'Total Var':>13} {'ID OK'}")
print("-" * 78)
ch_sum = D("0.00")
for ch in ("Direct", "Partner", "SelfServe"):
    r = run_op("pvm_v1", volume="Units", rate="UnitPrice", left="Actual", right="Budget",
               mix="Product", filter={"Channel": ch})["summary"]
    ch_sum += D(r["total"].split()[0])
    print(f"{ch:10} {usd(r['pure_volume']):>12} {usd(r['mix']):>12} {usd(r['rate']):>12} {usd(r['cross']):>10} {usd(r['total']):>13}  {r['identity_ok']}")
print("-" * 78)
print(f"Sum of Channel PVM totals: {usd(ch_sum)} vs Portfolio PVM total: {usd(ps['total'])}")

print("\nQuarterly PVM Progression (FY25, mix=Product):")
print(f"{'Quarter':10} {'Pure Vol':>12} {'Mix':>12} {'Rate':>12} {'Cross':>10} {'Total Var':>13} {'ID OK'}")
print("-" * 78)
for qtr in ("@FY25.Q1", "@FY25.Q2", "@FY25.Q3", "@FY25.Q4"):
    r = run_op("pvm_v1", volume="Units", rate="UnitPrice", left="Actual", right="Budget",
               mix="Product", filter={"Time": qtr})["summary"]
    print(f"{qtr:10} {usd(r['pure_volume']):>12} {usd(r['mix']):>12} {usd(r['rate']):>12} {usd(r['cross']):>10} {usd(r['total']):>13}  {r['identity_ok']}")
""")

md(r"""
## 3. Interactive Q4 Promotional Scenario (`Promo` vs. `Budget`) & Negative Cross-Term Analysis

Suppose Marketing proposes a Q4 SelfServe promotional campaign on `ProTier` and `StarterTier`:
- **Price discount**: `-$55/pkg` on `ProTier` and `-$22/pkg` on `StarterTier` in Q4 (`2025-10`, `2025-11`, `2025-12`)
- **Expected volume lift**: `+240 pkgs/mo` on `ProTier` and `+550 pkgs/mo` on `StarterTier`

Because `Promo` is a child scenario of `Budget`, we write only those Q4 overrides to `Promo` (with an audit `--reason`), then run `pvm_v1`, `variance_explain_v1`, and `waterfall_v1` to see **exactly how much the negative Cross term (`+ΔV × −ΔR`) eats into the volume gain**.
""")

code(r"""
for m in ("2025-10", "2025-11", "2025-12"):
    ftern("write", "UnitPrice", "--version", "Promo", "--cell", "Product=ProTier", "--cell", "Channel=SelfServe",
          "--cell", f"Time={m}", "--value", "-55.00", "--mode", "adjust", "--reason", "Q4 SelfServe promo discount")
    ftern("write", "Units", "--version", "Promo", "--cell", "Product=ProTier", "--cell", "Channel=SelfServe",
          "--cell", f"Time={m}", "--value", "240", "--mode", "adjust", "--reason", "Q4 SelfServe promo volume lift")
    ftern("write", "UnitPrice", "--version", "Promo", "--cell", "Product=StarterTier", "--cell", "Channel=SelfServe",
          "--cell", f"Time={m}", "--value", "-22.00", "--mode", "adjust", "--reason", "Q4 SelfServe promo discount")
    ftern("write", "Units", "--version", "Promo", "--cell", "Product=StarterTier", "--cell", "Channel=SelfServe",
          "--cell", f"Time={m}", "--value", "550", "--mode", "adjust", "--reason", "Q4 SelfServe promo volume lift")

pvm_promo = run_op("pvm_v1", volume="Units", rate="UnitPrice", left="Promo", right="Budget",
                   mix="Product", filter={"Channel": "SelfServe", "Time": "@FY25.Q4"})
ve_promo  = run_op("variance_explain_v1", measure="Revenue", left="Promo", right="Budget",
                   dim="Product", filter={"Channel": "SelfServe", "Time": "@FY25.Q4"})
pr = pvm_promo["summary"]

# Fetch exact Budget & Promo Q4 SelfServe revenue for waterfall_v1
q4_ss = json.loads(ftern("query", 'query ChannelRevenue where Channel = "SelfServe" and Time = @FY25.Q4',
                         "--version", "Budget", "--version", "Promo", "--format", "json").stdout)["detail"]["first_page"]
rev_b = D(next(r["ChannelRevenue"] for r in q4_ss if r["version"] == "Budget").split()[0])
rev_p = D(next(r["ChannelRevenue"] for r in q4_ss if r["version"] == "Promo").split()[0])

wf_promo = run_op("waterfall_v1",
                  opening=f"{rev_b:.2f}", currency="USD",
                  steps=[
                      ["Pure Volume Lift", pr["pure_volume"].split()[0]],
                      ["Product Mix Shift", pr["mix"].split()[0]],
                      ["Promo Price Discount (Rate)", pr["rate"].split()[0]],
                      ["Negative Cross Term (ΔV×ΔR)", pr["cross"].split()[0]],
                  ],
                  close=f"{rev_p:.2f}")

print(f"Q4 SelfServe Promo PVM (Promo vs Budget) | identity_ok={pr['identity_ok']}")
print(f"variance_explain_v1 total                : {usd(ve_promo['summary']['total_variance'])} (matches PVM total={usd(pr['total'])})\n")
for step, delta, running in wf_promo["detail"]["first_page"]:
    print(f"  {step:30} {usd(delta):>13}  -> {usd(running):>13}")
""")

md(r"""
## 4. Cell Lineage (`explain`), Excel Scenario Export & Audit Verification

Finally, we trace a single cell's formula tree with `explain`, export the multi-version scenario table (`Budget`, `Actual`, `Promo`) to Excel (`notebooks/price-volume-mix/exports/pvm_scenarios.xlsx`), and verify the cryptographic audit chain (`verify`).
""")

code(r"""
ex = json.loads(ftern("explain", "BlendedASP", "--cell", "Time=2025-12", "--version", "Actual", "--depth", "1").stdout)
print(f"explain(BlendedASP, 2025-12, Actual) = {usd(ex['tree']['value'])} = {ex['tree']['formula']}")
for ch in ex["tree"]["children"]:
    print(f"  ├─ {ch['node']:15} {ch['value']}")

ftern("export", "query",
      "query TotalRevenue, TotalUnits, BlendedASP by Time where Time in @FY25",
      "--version", "Budget", "--version", "Actual", "--version", "Promo",
      "--to", str(EXPORTS / "pvm_scenarios.xlsx"))
ver = json.loads(ftern("--json", "verify").stdout)
print(f"\nExported multi-version scenarios -> notebooks/price-volume-mix/exports/pvm_scenarios.xlsx")
print(f"Audit hash-chain verify          : {ver['summary']}")

# Clean up scratch notebook workspace
for p in (WS, pathlib.Path(str(WS) + ".wal")):
    if p.exists():
        p.unlink()
""")

md(r"""
## 5. Building This PVM Analysis Live in Excel (`ftern` Excel Add-in)

This PVM model works **100% live** in Microsoft Excel via `ftern serve --addin` (see [`notebooks/EXCEL_ADDIN_GUIDE.md`](../EXCEL_ADDIN_GUIDE.md) for complete setup and copy-paste formulas):

1. Serve the workspace:
   ```sh
   ftern --ws notebooks/price-volume-mix/pvm.ftern serve --http 127.0.0.1:7471 --addin
   ```
2. **Pivot Tab**: Check `TotalRevenue`, `TotalUnits`, `BlendedASP`, set **Cols** = `Time`, **Version** = `Actual`, **Compare** = `Budget`, and click **Insert Pivot Grid**.
3. **Custom Functions** (put product names in `A5:A10`):
   ```excel
   =FTERN.VALUE("Units","Budget","Product="&$A5,"Time=@FY25")
   =FTERN.VALUE("ProductRevenue","Actual","Product="&$A5,"Time=@FY25")
   =FTERN.QUERY("query ProductRevenue by Product, Time where Time in @FY25", "Actual")
   =FTERN.STAMP()
   ```
4. **Plan Tab**: Stage Q4 `Promo` overrides (`UnitPrice` `-55.00`, `Units` `+240` on `Product=ProTier, Channel=SelfServe`), click **Preview** (`dry_run: true`), then **Commit** (`if_seq` conflict-safe).
5. **Inspect Tab**: Select any `BlendedASP` cell and click **Explain Active Cell**, then **Refresh All & Stamp Pack**.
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
                exec(compile(cell["source"], f"<pvm-cell-{exec_count}>", "exec"), ns)
        except Exception:
            traceback.print_exc(file=buf_err)
            print(f"ERROR in PVM cell {exec_count}:\n{buf_err.getvalue()}", file=sys.stderr)
            raise
        outputs = []
        if buf_out.getvalue():
            outputs.append({"output_type": "stream", "name": "stdout", "text": [l + "\n" for l in buf_out.getvalue().splitlines()]})
        if buf_err.getvalue():
            outputs.append({"output_type": "stream", "name": "stderr", "text": [l + "\n" for l in buf_err.getvalue().splitlines()]})
        cell["outputs"] = outputs
        print(f"[pvm] cell {exec_count}: {len(buf_out.getvalue().splitlines())} stdout lines")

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

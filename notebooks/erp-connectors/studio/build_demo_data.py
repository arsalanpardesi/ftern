#!/usr/bin/env python3
"""Build notebooks/erp-connectors/studio/demo_data.js from real ftern engine runs.

Creates two clean, deterministic, anonymized workspaces (one synced from a synthetic
QuickBooks Online snapshot, one synced from a synthetic Xero snapshot), runs the full
CPM/FP&A workflow through the real `ftern` binary, and writes all verified JSON
envelopes to `demo_data.js` so the Generative FP&A Studio works both offline (Demo Mode)
and live against `serve_studio.py`.
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
from decimal import Decimal as D, ROUND_HALF_EVEN
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent.parent
OUT = HERE / "demo_data.js"

Q2 = lambda x: x.quantize(D("0.01"), ROUND_HALF_EVEN)
Q6 = lambda x: x.quantize(D("0.000001"), ROUND_HALF_EVEN)


def find_ftern() -> Path:
    candidates: list[Path] = []
    env_bin = os.environ.get("FTERN_BIN", "").strip()
    if env_bin:
        p = Path(os.path.expanduser(env_bin)).resolve()
        if p.exists():
            candidates.append(p)
    on_path = shutil.which("ftern")
    if on_path:
        candidates.append(Path(on_path).resolve())
    cargo_bin = Path.home() / ".cargo" / "bin" / ("ftern.exe" if os.name == "nt" else "ftern")
    if cargo_bin.exists():
        candidates.append(cargo_bin.resolve())
    local = [
        p
        for p in [REPO / "target" / "release" / "ftern", REPO / "target" / "debug" / "ftern"]
        if p.exists()
    ]
    if local:
        candidates.append(max(local, key=lambda p: p.stat().st_mtime).resolve())

    seen: set[Path] = set()
    for p in candidates:
        if p in seen:
            continue
        seen.add(p)
        if subprocess.run([str(p), "connect", "--help"], capture_output=True, text=True).returncode == 0:
            return p

    raise RuntimeError(
        "Install ftern>=0.2.0 CLI via GitHub Releases (https://github.com/arsalanpardesi/ftern/releases/latest) "
        "or `cargo install ftern-cli --version 0.2.0 --locked` (or set FTERN_BIN)."
    )


FUNCTIONS_TERN = """# Pure reusable FP&A KPI functions
fn gross_margin(rev: money<C>, cogs: money<C>) -> number = safe_div(rev - cogs, rev, else: blank)
fn pct_of_rev(part: money<C>, rev: money<C>) -> number = safe_div(part, rev, else: blank)
"""


def make_model_tern(model_name: str, entity_name: str) -> str:
    return f"""tern 1.0
model {model_name}
uses pack fpa_v1

calendar Fiscal = monthly(start: 2022-01-01, end: 2030-01-01, fiscal_year_start: Jan)
time Time = Fiscal

dimension Entity {{ member US name "{entity_name}" {{ currency: "USD" }} }}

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
version Fcst     kind forecast horizon @FY26 actuals_through @2026-11 opening Actual
version Budget   kind budget   horizon @FY27 opening Actual
version Downside kind scenario parent Budget
version Upside   kind scenario parent Budget

input BaseRevenue:      money<USD> over [Time]
input RevenueGrowth:    number     over [Time] default 0
input CogsRatio:        number     over [Time] default 0
input OpexRatio:        number     over [Time] default 0
input OtherExpensePlan: money<USD> over [Time] default 0 USD
input CollectionRate:   number     over [Time] default 0.85
input PayableRate:      number     over [Time] default 0.90
input Capex:            money<USD> over [Time] default 0 USD
input DepExpense:       money<USD> over [Time] default 0 USD

measure PlanRevenue:      money<USD> over [Time] = BaseRevenue * (1 + RevenueGrowth)
measure PlanCogs:         money<USD> over [Time] round 2 = PlanRevenue * CogsRatio
measure PlanGrossProfit:  money<USD> over [Time] = PlanRevenue - PlanCogs
measure PlanOpex:         money<USD> over [Time] round 2 = PlanRevenue * OpexRatio
measure PlanEbitda:       money<USD> over [Time] = PlanGrossProfit - PlanOpex
measure PlanEbit:         money<USD> over [Time] = PlanEbitda - DepExpense
measure PlanNetIncome:    money<USD> over [Time] = PlanEbit - OtherExpensePlan

measure PlanCollections:  money<USD> over [Time] round 2 = PlanRevenue * CollectionRate + prev(PlanRevenue, default: 0 USD) * (1 - CollectionRate)
measure PlanPayments:     money<USD> over [Time] round 2 = (PlanCogs + PlanOpex) * PayableRate + prev(PlanCogs + PlanOpex, default: 0 USD) * (1 - PayableRate)
measure FreeCashFlow:     money<USD> over [Time] = PlanCollections - PlanPayments - OtherExpensePlan - Capex

metric GrossMarginPct:     number = gross_margin(PlanRevenue, PlanCogs)
metric EbitdaMarginPct:    number = pct_of_rev(PlanEbitda, PlanRevenue)
metric NetMarginPct:       number = pct_of_rev(PlanNetIncome, PlanRevenue)
check PositiveRevenue:     PlanRevenue >= 0 USD
check ReasonableCogsRatio: CogsRatio >= 0 and CogsRatio <= 1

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
"""


def write_snapshot(
    snap_dir: Path,
    connector: str,
    account: str,
    snap_id: str,
    accounts: list[dict],
    tb_rows: list[dict],
    ctrl_rows: list[dict],
    members: list[dict],
) -> Path:
    snap_dir.mkdir(parents=True, exist_ok=True)
    data = {
        "accounts": accounts,
        "members": members,
        "trial_balance": tb_rows,
        "journals": [],
        "fx_rates": [],
        "control_totals": ctrl_rows,
    }
    raw = json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    manifest = {
        "snapshot_id": snap_id,
        "connector": connector,
        "account": account,
        "grain": "trial_balance",
        "extracted_at": "2026-12-12T00:00:00Z",
        "extracted_by": f"{connector}@0.2.0",
        "content_sha256": hashlib.sha256(raw).hexdigest(),
        "row_counts": {
            "accounts": len(accounts),
            "members": len(members),
            "trial_balance": len(tb_rows),
            "control_totals": len(ctrl_rows),
        },
        "control_periods": ["2026-09", "2026-10", "2026-11"],
    }
    (snap_dir / "data.json").write_text(json.dumps(data, indent=2), encoding="utf-8")
    (snap_dir / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    return snap_dir


def build_tb_from_activity(
    account_id: str,
    src_codes: dict[str, str],
    monthly_activity: list[tuple[str, dict[str, str]]],
) -> tuple[list[dict], list[dict]]:
    tb, ctrl = [], []
    for period, lines in monthly_activity:
        for role, signed in lines.items():
            v = D(signed)
            if v == 0:
                continue
            dr = str(v) if v > 0 else "0"
            cr = str(-v) if v < 0 else "0"
            src = src_codes[role]
            tb.append(
                {
                    "entity": account_id,
                    "period_key": period,
                    "source_account": src,
                    "segments": {},
                    "debit": dr,
                    "credit": cr,
                    "currency": "USD",
                    "basis": "activity",
                    "source_locator": f"{account_id}:{period}:{src}",
                }
            )
            ctrl.append(
                {
                    "entity": account_id,
                    "period_key": period,
                    "source_account": src,
                    "debit": dr,
                    "credit": cr,
                    "currency": "USD",
                }
            )
    return tb, ctrl


def build_erp_bundle(ftern_bin: Path, spec: dict) -> dict:
    work = Path(tempfile.mkdtemp(prefix=f"ftern_studio_{spec['id']}_"))
    try:
        ws = work / f"{spec['id']}.ftern"
        model_dir = work / "model"
        model_dir.mkdir()
        (model_dir / "functions.tern").write_text(FUNCTIONS_TERN, encoding="utf-8")
        (model_dir / "model.tern").write_text(
            make_model_tern(spec["model_name"], spec["company_name"]), encoding="utf-8"
        )

        def cli(*args, check: bool = True):
            r = subprocess.run(
                [str(ftern_bin), "--ws", str(ws), *[str(a) for a in args]],
                capture_output=True,
                text=True,
                cwd=str(work),
            )
            if check and r.returncode != 0:
                raise RuntimeError(f"ftern {' '.join(str(a) for a in args)} failed:\n{r.stderr or r.stdout}")
            return r

        def call_verb(verb: str, args: dict | None = None, check: bool = True) -> dict:
            r = cli("call", verb, json.dumps(args or {}), check=check)
            raw = (r.stdout or r.stderr).strip()
            return json.loads(raw)

        def run_op(op: str, **args) -> dict:
            r = cli("--json", "run", op, "--args", json.dumps(args))
            return json.loads(r.stdout)

        cli("load", str(model_dir))
        cli(
            "connect",
            "add",
            spec["connector"],
            "--name",
            spec["connector_name"],
            "--account",
            spec["account_id"],
            "--env",
            "sandbox",
        )
        cfg_rel = f"connectors/{spec['connector_name']}.toml"

        tb_rows, ctrl_rows = build_tb_from_activity(
            spec["account_id"], spec["src_codes"], spec["monthly_activity"]
        )
        snap_dir = write_snapshot(
            work / "snap",
            spec["connector"],
            spec["account_id"],
            spec["snapshot_id"],
            spec["accounts"],
            tb_rows,
            ctrl_rows,
            spec["members"],
        )

        # Account map
        amap_rows = [
            {"book": "mgmt", "source": src, "account": spec["role_to_ftern"][role]}
            for role, src in spec["src_codes"].items()
        ]
        assert call_verb("data", {"kind": "account_map", "rows": amap_rows})["ok"]

        # Sync snapshot
        sync_rep = json.loads(cli("connect", "sync", cfg_rel, "--snapshot", str(snap_dir)).stdout)
        assert sync_rep["identity_ok"]

        # Actual statements
        act_tb = run_op("trial_balance_v1", book="mgmt", period="2026-11")
        act_is = run_op("income_statement_v1", book="mgmt", **{"from": "2026-09", "to": "2026-11"})
        act_bs = run_op("balance_sheet_v1", book="mgmt", period="2026-11")
        act_lines = {r[0]: D(r[1].split()[0]) for r in act_is["detail"]["first_page"]}

        act_rev = act_lines["Revenue"]
        act_cogs = act_lines["COGS"]
        act_opex = act_lines["OpEx"]
        act_other = act_lines["OtherExpense"]
        act_ni = act_lines["NetIncome"]

        monthly_base = Q2(act_rev / D(3))
        cogs_ratio = Q6(act_cogs / act_rev)
        opex_ratio = Q6(min(act_opex / act_rev, D("0.880000")))
        monthly_other = Q2(act_other / D(3))

        plan_months = [f"2027-{m:02d}" for m in range(1, 13)]
        drivers = {
            "BaseRevenue": monthly_base,
            "RevenueGrowth": D("0.080000"),
            "CogsRatio": cogs_ratio,
            "OpexRatio": opex_ratio,
            "OtherExpensePlan": monthly_other,
            "CollectionRate": D("0.85"),
            "PayableRate": D("0.90"),
            "DepExpense": D("250.00"),
        }
        for k, v in drivers.items():
            p = work / f"drv_{k}.csv"
            p.write_text("Time,value\n" + "".join(f"{m},{v}\n" for m in plan_months), encoding="utf-8")
            cli("import-inputs", str(p), "--input", k, "--version", "Budget")

        cli("write", "Capex", "--version", "Budget", "--cell", "Time=@FY27", "--value", "6000.00", "--mode", "spread", "--reason", "Annual Capex budget")

        q_before = call_verb("query", {"query": "query PlanRevenue where Time = @FY27", "versions": ["Budget"]})
        orig_rev = D(q_before["detail"]["first_page"][0]["PlanRevenue"].split()[0])
        target_rev = Q2(orig_rev * D("1.05"))
        call_verb("hold", {"version": "Budget", "input": "BaseRevenue", "cell": {"Time": "@FY27.Q1"}, "held": True})
        assert call_verb(
            "write",
            {
                "version": "Budget",
                "target": "PlanRevenue",
                "cell": {"Time": "@FY27"},
                "value": str(target_rev),
                "mode": "breakback",
                "via": "BaseRevenue",
                "reason": "Q2-Q4 target with Q1 held",
            },
        )["ok"]
        call_verb("hold", {"version": "Budget", "input": "BaseRevenue", "cell": {"Time": "@FY27.Q1"}, "held": False})

        # Close FY26 and post FY27 Budget plan entries
        close_rep = run_op("close_period_v1", book="mgmt", entity="US", period="2026-12", post=True)
        assert close_rep["summary"]["identity_ok"]
        plan_post = run_op("plan_postings_v1", version="Budget", book="mgmt")
        assert plan_post["summary"]["identity_ok"]

        bud_is = run_op("income_statement_v1", book="mgmt", **{"from": "2027-01", "to": "2027-12", "version": "Budget"})
        bud_bs = run_op("balance_sheet_v1", book="mgmt", period="2027-12", version="Budget")
        bud_cf = run_op("cash_flow_indirect_v1", book="mgmt", **{"from": "2027-01", "to": "2027-12", "version": "Budget", "strict": True})
        bud_cash = run_op("cash_forecast_v1", book="mgmt", **{"from": "2027-01", "to": "2027-12", "version": "Budget"})
        bud_tb = run_op("trial_balance_v1", book="mgmt", period="2027-12", version="Budget")

        # Rolling forecast
        for m in ["2026-09", "2026-10", "2026-11"]:
            mi = run_op("income_statement_v1", book="mgmt", **{"from": m, "to": m})
            m_rev = next(D(r[1].split()[0]) for r in mi["detail"]["first_page"] if r[0] == "Revenue")
            cli("write", "BaseRevenue", "--version", "Actual", "--cell", f"Time={m}", "--value", str(m_rev))
        cli("write", "BaseRevenue", "--version", "Fcst", "--cell", "Time=2026-12", "--value", str(monthly_base))
        cli("write", "RevenueGrowth", "--version", "Fcst", "--cell", "Time=2026-12", "--value", "0.05")
        rolling = run_op("rolling_forecast_v1", measure="PlanRevenue", actual="Actual", forecast="Fcst")

        alloc = run_op("allocate_v1", pool=str(act_opex), targets=spec["alloc_targets"], currency="USD")

        # Scenarios
        down_cogs = Q6(min(cogs_ratio + D("0.030000"), D("0.950000")))
        up_opex = Q6(max(opex_ratio - D("0.020000"), D("0.050000")))
        for m in plan_months:
            cli("write", "RevenueGrowth", "--version", "Downside", "--cell", f"Time={m}", "--value", "-0.05", "--reason", "Downside contraction")
            cli("write", "CogsRatio", "--version", "Downside", "--cell", f"Time={m}", "--value", str(down_cogs), "--reason", "Downside COGS inflation")
            cli("write", "RevenueGrowth", "--version", "Upside", "--cell", f"Time={m}", "--value", "0.15", "--reason", "Upside expansion")
            cli("write", "OpexRatio", "--version", "Upside", "--cell", f"Time={m}", "--value", str(up_opex), "--reason", "Upside operating leverage")

        # Queries & bridges
        q_quarterly = call_verb(
            "query",
            {
                "query": "query BaseRevenue, PlanRevenue, PlanEbitda, PlanNetIncome, FreeCashFlow by Time.fiscal_quarter where Time in @FY27",
                "versions": ["Budget"],
            },
        )
        q_kpis = call_verb(
            "query",
            {
                "query": "query PlanRevenue, PlanGrossProfit, PlanEbitda, PlanNetIncome, FreeCashFlow, GrossMarginPct, EbitdaMarginPct, NetMarginPct where Time = @FY27",
                "versions": ["Downside", "Budget", "Upside"],
            },
        )
        q_monthly_scen = call_verb(
            "query",
            {
                "query": "query PlanRevenue, PlanNetIncome, FreeCashFlow by Time where Time in @FY27",
                "versions": ["Downside", "Budget", "Upside"],
            },
        )

        var_exp = run_op("variance_explain_v1", measure="PlanNetIncome", left="Downside", right="Budget", dim="Time")
        ni_by_ver = {r["version"]: Q2(D(r["PlanNetIncome"].split()[0])) for r in q_kpis["detail"]["first_page"]}
        ann_act_ni = Q2(act_ni * D(4))
        waterfall = run_op(
            "waterfall_v1",
            opening=str(ann_act_ni),
            currency="USD",
            steps=[
                ["Growth & Budget calibration", str(ni_by_ver["Budget"] - ann_act_ni)],
                ["Downside contraction & COGS", str(ni_by_ver["Downside"] - ni_by_ver["Budget"])],
            ],
            close=str(ni_by_ver["Downside"]),
        )

        sens_grid = run_op(
            "sensitivity_v1",
            measure="PlanNetIncome",
            version="Budget",
            kind="grid",
            drivers=[
                {"input": "RevenueGrowth", "mode": "set", "values": ["-0.05", "0.08", "0.15"]},
                {"input": "OpexRatio", "mode": "adjust", "values": ["-10%", "0%", "+10%"]},
            ],
        )
        sens_tornado = run_op(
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

        # Explanations for click-to-drill formula lineage across versions & time grains
        plan_measures = [
            "PlanRevenue",
            "PlanCogs",
            "PlanGrossProfit",
            "PlanOpex",
            "PlanEbitda",
            "PlanEbit",
            "PlanNetIncome",
            "FreeCashFlow",
        ]
        explains = {}
        # 1. Full-year @FY27 rollups for Budget, Downside, Upside (depth 1: clean 12-month breakdown)
        for ver in ("Budget", "Downside", "Upside"):
            for measure in plan_measures:
                explains[f"{ver}|{measure}|@FY27"] = call_verb(
                    "explain",
                    {"measure": measure, "version": ver, "cell": {"Time": "@FY27"}, "depth": 1},
                )
        # 2. Quarterly @FY27.Q1..Q4 rollups for Budget (depth 1: clean 3-month breakdown)
        for qtr in ("@FY27.Q1", "@FY27.Q2", "@FY27.Q3", "@FY27.Q4"):
            for measure in ("PlanRevenue", "PlanEbitda", "PlanNetIncome", "FreeCashFlow"):
                explains[f"Budget|{measure}|{qtr}"] = call_verb(
                    "explain",
                    {"measure": measure, "version": "Budget", "cell": {"Time": qtr}, "depth": 1},
                )
        # 3. Every leaf month 2027-01..2027-12 for Budget (depth 3 formula tree)
        for m in plan_months:
            for measure in plan_measures:
                explains[f"Budget|{measure}|{m}"] = call_verb(
                    "explain",
                    {"measure": measure, "version": "Budget", "cell": {"Time": m}, "depth": 3},
                )
        # 4. Representative leaf month per quarter for Downside & Upside
        for ver in ("Downside", "Upside"):
            for m in ("2027-01", "2027-04", "2027-07", "2027-10"):
                for measure in ("PlanRevenue", "PlanEbitda", "PlanNetIncome", "FreeCashFlow"):
                    explains[f"{ver}|{measure}|{m}"] = call_verb(
                        "explain",
                        {"measure": measure, "version": ver, "cell": {"Time": m}, "depth": 3},
                    )

        # True ERP Actuals Provenance Lineage (account_map + monthly actuals + ledger lineage)
        act_monthly_is = {}
        for m in ("2026-09", "2026-10", "2026-11"):
            mi = run_op("income_statement_v1", book="mgmt", **{"from": m, "to": m})
            act_monthly_is[m] = {r[0]: r[1] for r in mi["detail"]["first_page"]}

        act_is_lineage = call_verb("lineage", {"run_id": act_is["summary"]["run_id"]})
        act_bs_lineage = call_verb("lineage", {"run_id": act_bs["summary"]["run_id"]})
        act_tb_lineage = call_verb("lineage", {"run_id": act_tb["summary"]["run_id"]})

        acct_meta = {a["source_account"]: a for a in spec["accounts"]}
        account_map_info = [
            {
                "ftern_account": spec["role_to_ftern"][role],
                "source_account": src,
                "source_name": acct_meta[src]["name"],
                "source_kind": acct_meta[src]["kind"],
            }
            for role, src in spec["src_codes"].items()
        ]
        actual_lineage = {
            "snapshot_uri": sync_rep["snapshot_uri"],
            "sync_run_id": sync_rep["run_id"],
            "periods": sync_rep["periods"],
            "account_map": account_map_info,
            "monthly_is": act_monthly_is,
            "run_lineage": {
                "is": act_is_lineage.get("rows", []),
                "bs": act_bs_lineage.get("rows", []),
                "tb": act_tb_lineage.get("rows", []),
            },
        }

        diff_bud_down = call_verb("diff", {"left": "Budget", "right": "Downside"})
        review = run_op("review_v1", book="mgmt", **{"from": "2027-01", "to": "2027-12", "version": "Budget", "compare": "Downside"})

        # Lock Budget and capture authentic FTERN_VERSION_LOCK refusal
        cli("lock", "Budget")
        locked_err = call_verb(
            "write",
            {"version": "Budget", "input": "RevenueGrowth", "cell": {"Time": "2027-01"}, "value": "0.50"},
            check=False,
        )

        # Time travel before/after Q4 shock on Downside
        before_shock = time.strftime("%Y-%m-%dT%H:%M:%S.000000Z", time.gmtime())
        time.sleep(0.05)
        q4_before = call_verb(
            "query",
            {"query": "query PlanRevenue, PlanEbitda, PlanNetIncome, FreeCashFlow where Time = @FY27.Q4", "versions": ["Downside"]},
        )
        for m in ["2027-10", "2027-11", "2027-12"]:
            cli("write", "RevenueGrowth", "--version", "Downside", "--cell", f"Time={m}", "--value", "-0.15", "--reason", "Q4 shock")
        q4_after = call_verb(
            "query",
            {"query": "query PlanRevenue, PlanEbitda, PlanNetIncome, FreeCashFlow where Time = @FY27.Q4", "versions": ["Downside"]},
        )

        orient = call_verb("orient")
        head = call_verb("head")
        verify = call_verb("verify")

        return {
            "id": spec["id"],
            "label": spec["label"],
            "connector": spec["connector"],
            "company_name": spec["company_name"],
            "snapshot_manifest": json.loads((snap_dir / "manifest.json").read_text(encoding="utf-8")),
            "sync_report": sync_rep,
            "orient": orient,
            "head": head,
            "verify": verify,
            "drivers": {k: str(v) for k, v in drivers.items()},
            "actual": {
                "trial_balance": act_tb,
                "income_statement": act_is,
                "balance_sheet": act_bs,
            },
            "budget": {
                "trial_balance": bud_tb,
                "income_statement": bud_is,
                "balance_sheet": bud_bs,
                "cash_flow_indirect": bud_cf,
                "cash_forecast": bud_cash,
            },
            "quarterly_budget": q_quarterly,
            "scenario_kpis": q_kpis,
            "monthly_scenarios": q_monthly_scen,
            "rolling_forecast": rolling,
            "allocation": alloc,
            "variance_explain": var_exp,
            "waterfall": waterfall,
            "sensitivity_grid": sens_grid,
            "sensitivity_tornado": sens_tornado,
            "explains": explains,
            "actual_lineage": actual_lineage,
            "diff": diff_bud_down,
            "review": review,
            "locked_error": locked_err,
            "time_travel": {
                "as_recorded": before_shock,
                "before": q4_before,
                "after": q4_after,
            },
        }
    finally:
        shutil.rmtree(work, ignore_errors=True)


QBO_SPEC = {
    "id": "qbo",
    "label": "QuickBooks Online",
    "connector": "quickbooks",
    "connector_name": "qbo_sandbox",
    "account_id": "913035000001",
    "company_name": "Northwind Design & Landscape (QBO Sandbox)",
    "model_name": "qbo_sandbox_cpm",
    "snapshot_id": "qbo-demo-2026q4",
    "src_codes": {
        "cash": "35",
        "ar": "84",
        "fixed": "39",
        "ap": "33",
        "eq": "30",
        "rev": "82",
        "cogs": "80",
        "opex": "69",
        "other": "40",
    },
    "role_to_ftern": {
        "cash": "1000",
        "ar": "1100",
        "fixed": "1500",
        "ap": "2000",
        "eq": "3100",
        "rev": "4000",
        "cogs": "5000",
        "opex": "6000",
        "other": "6100",
    },
    "accounts": [
        {"source_account": "35", "name": "Checking", "kind": "Bank", "parent": None},
        {"source_account": "84", "name": "Accounts Receivable (A/R)", "kind": "Accounts Receivable", "parent": None},
        {"source_account": "39", "name": "Truck & Equipment", "kind": "Fixed Asset", "parent": None},
        {"source_account": "33", "name": "Accounts Payable (A/P)", "kind": "Accounts Payable", "parent": None},
        {"source_account": "30", "name": "Retained Earnings", "kind": "Equity", "parent": None},
        {"source_account": "82", "name": "Design & Services Revenue", "kind": "Income", "parent": None},
        {"source_account": "80", "name": "Cost of Goods Sold", "kind": "Cost of Goods Sold", "parent": None},
        {"source_account": "69", "name": "Operating Expenses", "kind": "Expense", "parent": None},
        {"source_account": "40", "name": "Other Expense", "kind": "Other Expense", "parent": None},
    ],
    "members": [
        {"dim": "class", "key": "Design", "name": "Design", "parent": None},
        {"dim": "class", "key": "Maintenance", "name": "Maintenance", "parent": None},
    ],
    "monthly_activity": [
        (
            "2026-09",
            {
                "cash": "8420.50",
                "ar": "4250.00",
                "fixed": "14800.00",
                "ap": "-6120.00",
                "eq": "-20400.00",
                "rev": "-4280.50",
                "cogs": "210.00",
                "opex": "2148.00",
                "other": "972.00",
            },
        ),
        (
            "2026-10",
            {
                "cash": "1140.25",
                "ar": "620.00",
                "ap": "-480.00",
                "rev": "-4890.25",
                "cogs": "240.00",
                "opex": "2398.00",
                "other": "972.00",
            },
        ),
        (
            "2026-11",
            {
                "cash": "1860.00",
                "ar": "790.00",
                "ap": "-350.00",
                "rev": "-6140.00",
                "cogs": "295.00",
                "opex": "2573.00",
                "other": "972.00",
            },
        ),
    ],
    "alloc_targets": {"FieldServices": "55", "Design": "30", "Maintenance": "15"},
}

XERO_SPEC = {
    "id": "xero",
    "label": "Xero",
    "connector": "xero",
    "connector_name": "xero_demo",
    "account_id": "demo-tenant-us-001",
    "company_name": "Harborview Studio (Xero Demo US)",
    "model_name": "xero_sandbox_cpm",
    "snapshot_id": "xero-demo-2026q4",
    "src_codes": {
        "cash": "090",
        "ar": "120",
        "fixed": "150",
        "ap": "200",
        "eq": "960",
        "rev": "400",
        "cogs": "500",
        "opex": "600",
        "other": "650",
    },
    "role_to_ftern": {
        "cash": "1000",
        "ar": "1100",
        "fixed": "1500",
        "ap": "2000",
        "eq": "3100",
        "rev": "4000",
        "cogs": "5000",
        "opex": "6000",
        "other": "6100",
    },
    "accounts": [
        {"source_account": "090", "name": "Checking Account", "kind": "BANK", "parent": None},
        {"source_account": "120", "name": "Accounts Receivable", "kind": "CURRENT", "parent": None},
        {"source_account": "150", "name": "Office Equipment", "kind": "FIXED", "parent": None},
        {"source_account": "200", "name": "Accounts Payable", "kind": "CURRLIAB", "parent": None},
        {"source_account": "960", "name": "Retained Earnings", "kind": "EQUITY", "parent": None},
        {"source_account": "400", "name": "Sales", "kind": "REVENUE", "parent": None},
        {"source_account": "500", "name": "Cost of Goods Sold", "kind": "DIRECTCOSTS", "parent": None},
        {"source_account": "600", "name": "General Expenses", "kind": "EXPENSE", "parent": None},
        {"source_account": "650", "name": "Other Expenses", "kind": "EXPENSE", "parent": None},
    ],
    "members": [
        {"dim": "Region", "key": "Eastside", "name": "Eastside", "parent": None},
        {"dim": "Region", "key": "North", "name": "North", "parent": None},
        {"dim": "Region", "key": "South", "name": "South", "parent": None},
    ],
    "monthly_activity": [
        (
            "2026-09",
            {
                "cash": "14200.00",
                "ar": "6850.00",
                "fixed": "9500.00",
                "ap": "-7400.00",
                "eq": "-21200.00",
                "rev": "-11546.94",
                "cogs": "580.00",
                "opex": "9016.94",
                "other": "0.00",
            },
        ),
        (
            "2026-10",
            {
                "cash": "1290.00",
                "ar": "420.00",
                "ap": "-610.00",
                "rev": "-9854.03",
                "cogs": "490.00",
                "opex": "8264.03",
                "other": "0.00",
            },
        ),
        (
            "2026-11",
            {
                "cash": "1610.00",
                "ar": "510.00",
                "ap": "-440.00",
                "rev": "-10710.15",
                "cogs": "520.00",
                "opex": "8510.15",
                "other": "0.00",
            },
        ),
    ],
    "alloc_targets": {"Eastside": "50", "North": "30", "South": "20"},
}


def main() -> None:
    ftern_bin = find_ftern()
    bundle = {
        "generated_by": "ftern build_demo_data.py",
        "erps": {
            "qbo": build_erp_bundle(ftern_bin, QBO_SPEC),
            "xero": build_erp_bundle(ftern_bin, XERO_SPEC),
        },
    }
    OUT.write_text(
        "// Auto-generated by build_demo_data.py from real ftern engine runs (synthetic anonymized ERP data).\n"
        "window.FTERN_DEMO_DATA = "
        + json.dumps(bundle, separators=(",", ":"), ensure_ascii=False)
        + ";\n",
        encoding="utf-8",
    )
    print(f"Wrote {OUT.relative_to(REPO)} ({OUT.stat().st_size:,} bytes)")


if __name__ == "__main__":
    main()

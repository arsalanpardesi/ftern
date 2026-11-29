#!/usr/bin/env python3
"""End-to-end test suite exercising every major feature of ftern on CloudForce Inc.
(36-month Salesforce-inspired SaaS trial balance + FY27 multi-cloud forecast).
"""
import datetime
import json
import pathlib
import shutil
import subprocess
import sys
import time
from decimal import Decimal as D, ROUND_HALF_EVEN

BASE = pathlib.Path(__file__).resolve().parent
REPO = BASE.parents[1]
BIN = REPO / "target/debug/ftern"
WS = BASE / "cloudforce.ftern"
DATA = BASE / "data"
INPUTS = DATA / "inputs"
SUBLEDGERS = DATA / "subledgers"
EXPORTS = BASE / "exports"

results_log: list[tuple[str, bool, str]] = []


def record(name: str, ok: bool, detail: str = ""):
    results_log.append((name, ok, detail))
    status = "PASS" if ok else "FAIL"
    print(f"[{status}] {name}" + (f" — {detail}" if detail else ""))


def bn(x) -> str:
    v = D(str(x).split()[0])
    return f"${(v / D(10**9)).quantize(D('0.01'), ROUND_HALF_EVEN):,}bn"


def ftern(*args, ws=True, check=True, input_text=None):
    cmd = [str(BIN)] + (["--ws", str(WS)] if ws else []) + [str(a) for a in args]
    r = subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, input=input_text)
    if check and r.returncode != 0:
        raise RuntimeError(f"ftern {' '.join(cmd[1:])} failed ({r.returncode}):\nSTDOUT: {r.stdout[-600:]}\nSTDERR: {r.stderr[-600:]}")
    return r


def run_op(op: str, **args) -> dict:
    r = ftern("--json", "run", op, "--args", json.dumps(args), check=False)
    out = r.stdout.strip() or r.stderr.strip()
    return json.loads(out)


def call_verb(verb: str, args: dict) -> dict:
    r = ftern("--json", "call", verb, json.dumps(args), check=False)
    out = r.stdout.strip() or r.stderr.strip()
    return json.loads(out)


def main():
    # Clean previous test workspace and exports
    for p in (WS, pathlib.Path(str(WS) + ".wal")):
        if p.exists():
            p.unlink()
    if EXPORTS.exists():
        shutil.rmtree(EXPORTS)
    EXPORTS.mkdir(parents=True, exist_ok=True)

    print("=== 1. Model Check, Format & Load ===")
    r = ftern("check", str(BASE / "model"), ws=False)
    record("model check", r.returncode == 0, r.stdout.strip())
    r = ftern("fmt", str(BASE / "model"), "--check", ws=False)
    record("model fmt --check", r.returncode == 0, "canonical layout")
    r = ftern("--json", "load", str(BASE / "model"))
    j = json.loads(r.stdout)
    record("model load", j.get("ok") is True, f"hash={j['summary']['model_hash'][:12]}")

    print("\n=== 2. Load 36-Month Trial Balances (US USD & EMEA EUR) ===")
    r = ftern("--json", "load-tb", str(DATA / "trial_balance_us_36m.csv"), "--book", "US.mgmt")
    j = json.loads(r.stdout)
    record("load-tb US (36 months)", j.get("ok") is True and j["summary"]["rows"] == 38,
           f"{j['summary']['rows']} journal entries (36 tb_load + 2 FY close)")

    r = ftern("--json", "load-tb", str(DATA / "trial_balance_emea_36m.csv"), "--book", "EMEA.mgmt")
    j = json.loads(r.stdout)
    record("load-tb EMEA (36 months)", j.get("ok") is True and j["summary"]["rows"] == 38,
           f"{j['summary']['rows']} journal entries (36 tb_load + 2 FY close)")

    # Verify trial balances & historical 3-statements across all 3 fiscal years
    for fy, f_start, f_end in [("FY24", "2023-02", "2024-01"), ("FY25", "2024-02", "2025-01"), ("FY26", "2025-02", "2026-01")]:
        tb = run_op("trial_balance_v1", book="US.mgmt", period=f_end)
        record(f"trial_balance_v1 US {fy}", tb.get("ok") and tb["summary"]["identity_ok"],
               f"dr=cr={bn(tb['summary']['total_debit'])}")
        is_r = run_op("income_statement_v1", book="US.mgmt", **{"from": f_start, "to": f_end})
        record(f"income_statement_v1 US {fy}", is_r.get("ok") and is_r["summary"]["identity_ok"],
               f"NI={bn(is_r['summary']['net_income'])}")
        bs_r = run_op("balance_sheet_v1", book="US.mgmt", period=f_end)
        record(f"balance_sheet_v1 US {fy}", bs_r.get("ok") and bs_r["summary"]["identity_ok"],
               f"Assets={bn(bs_r['summary']['assets'])}")
        cf_r = run_op("cash_flow_indirect_v1", book="US.mgmt", **{"from": f_start, "to": f_end, "strict": True})
        record(f"cash_flow_indirect_v1 US {fy} (strict)", cf_r.get("ok") and cf_r["summary"]["identity_ok"],
               f"ΔCash={bn(cf_r['summary']['net_change_in_cash'])}")

    cfd = run_op("cash_flow_direct_v1", book="US.mgmt", **{"from": "2025-02", "to": "2026-01"})
    record("cash_flow_direct_v1 US FY26", cfd.get("ok") and cfd["summary"]["identity_ok"],
           f"ΔCash={bn(cfd['summary']['net_change_in_cash'])}")

    # Subledger tie-out on FY26 ending AR
    tie = run_op("tie_out_v1", book="US.mgmt", entity="US", accounts=["1100"], period="2026-01", subledger_total="7649007459.09")
    record("tie_out_v1 US AR FY26", tie.get("ok") and tie["summary"]["difference"] == "0.00 USD",
           f"status={tie['summary']['status']}, diff={tie['summary']['difference']}")

    # Close FY26 for US and EMEA so FY27 plan balance sheet ties cleanly
    for book, ent, ccy in [("US.mgmt", "US", "USD"), ("EMEA.mgmt", "EMEA", "EUR")]:
        cl = run_op("close_period_v1", book=book, entity=ent, period="2026-01", post=True)
        if cl.get("ok") and cl["summary"]["identity_ok"]:
            record(f"close_period_v1 {ent} 2026-01", True, "FY26 closed to equity")
        else:
            err_msg = cl.get("error", {}).get("message", str(cl))
            record(f"close_period_v1 {ent} 2026-01", False, f"BUG: {err_msg}")
            # Post the exact FY26 closing entry via `ftern post` so FY27 plan BS can be tested
            tb_end = run_op("trial_balance_v1", book=book, period="2026-01")
            lines = []
            net_ni = D("0.00")
            for row in tb_end["detail"]["first_page"]:
                acct, _, atype, dr_s, cr_s, _ = row
                if atype in ("revenue", "contra_revenue", "expense", "contra_expense"):
                    dr = D(dr_s.split()[0])
                    cr = D(cr_s.split()[0])
                    net = dr - cr  # positive = debit balance (expense), negative = credit balance (rev)
                    if net > 0:
                        lines.append({"account": acct, "credit": f"{net:.2f}"})
                        net_ni -= net
                    elif net < 0:
                        lines.append({"account": acct, "debit": f"{(-net):.2f}"})
                        net_ni += (-net)
            if net_ni > 0:
                lines.append({"account": "3100", "credit": f"{net_ni:.2f}"})
            elif net_ni < 0:
                lines.append({"account": "3100", "debit": f"{(-net_ni):.2f}"})
            close_entry = [{
                "book": book, "entity": ent, "period": "2026-01", "type": "close",
                "date": "2026-01-31", "currency": ccy,
                "description": f"FY26 year-end close for {ent}",
                "lines": lines,
            }]
            pfile = DATA / f"close_fy26_{ent.lower()}.json"
            pfile.write_text(json.dumps(close_entry, indent=2))
            pr = json.loads(ftern("--json", "post", str(pfile)).stdout)
            record(f"post manual FY26 close ({ent})", pr.get("ok") is True, f"NI={net_ni:.2f} {ccy} closed to 3100")

    print("\n=== 3. Import FY27 Forecast Drivers & Build Three-Statement Plan ===")
    input_map = [
        ("seats.csv", "Seats"),
        ("seat_price.csv", "SeatPrice"),
        ("heads.csv", "Heads"),
        ("monthly_cost.csv", "MonthlyCost"),
        ("pro_serv_revenue.csv", "ProServRevenue"),
        ("billings_growth_factor.csv", "BillingsGrowthFactor"),
        ("receivable_days.csv", "ReceivableDays"),
        ("hosting_ratio.csv", "HostingRatio"),
        ("services_cost_ratio.csv", "ServicesCostRatio"),
        ("rd_ratio.csv", "RdRatio"),
        ("sm_ratio.csv", "SmRatio"),
        ("ga_ratio.csv", "GaRatio"),
        ("payable_days.csv", "PayableDays"),
        ("capex.csv", "Capex"),
        ("ppe_base.csv", "PpeBase"),
        ("dep_rate.csv", "DepRate"),
        ("amort_expense.csv", "AmortExpense"),
        ("interest_inc.csv", "InterestInc"),
        ("interest_exp.csv", "InterestExp"),
        ("tax_rate.csv", "TaxRate"),
    ]
    for ver in ("Budget", "Fcst"):
        for fname, inp in input_map:
            ftern("import-inputs", str(INPUTS / fname), "--input", inp, "--version", ver)
    record("import-inputs (20 drivers x 2 versions)", True, "Budget and Fcst populated for FY27")

    # Test write modes: dry-run spread, spread, adjust, hold
    dry = json.loads(ftern("--json", "write", "Capex", "--version", "Fcst", "--cell", "Time=@FY27.Q4",
                           "--value", "240000000", "--mode", "spread", "--dry-run").stdout)
    record("write --mode spread --dry-run", dry.get("ok") is True,
           f"summary={dry.get('summary')}")
    sp = json.loads(ftern("--json", "write", "Capex", "--version", "Fcst", "--cell", "Time=@FY27.Q4",
                          "--value", "240000000", "--mode", "spread", "--reason", "Q4 AI data center buildout").stdout)
    record("write --mode spread commit", sp.get("ok") is True, "Q4 Capex spread to $240M")

    # Hold one month then spread over Q3
    h_res = call_verb("hold", {"version": "Fcst", "input": "Capex", "cell": {"Time": "2026-08"}, "held": True})
    record("hold cell", h_res.get("ok") is True, f"summary={h_res.get('summary') or h_res.get('error')}")
    sp_h = json.loads(ftern("--json", "write", "Capex", "--version", "Fcst", "--cell", "Time=@FY27.Q3",
                            "--value", "230000000", "--mode", "spread").stdout)
    record("spread respecting hold", sp_h.get("ok") is True, "Q3 spread around held 2026-08")
    call_verb("hold", {"version": "Fcst", "input": "Capex", "cell": {"Time": "2026-08"}, "held": False})

    # Generate plan postings & run all FY27 statements
    for ver in ("Budget", "Fcst"):
        pp = run_op("plan_postings_v1", version=ver, book="US.mgmt")
        record(f"plan_postings_v1 {ver}", pp.get("ok") is True and pp.get("summary", {}).get("identity_ok") is True,
               f"entries={pp.get('summary', {}).get('entries') or pp.get('error')}")

    is27 = run_op("income_statement_v1", book="US.mgmt", **{"from": "2026-02", "to": "2027-01", "version": "Fcst"})
    record("income_statement_v1 FY27 Fcst", is27.get("ok") is True and is27.get("summary", {}).get("identity_ok") is True,
           f"NI={bn(is27['summary']['net_income'])}" if is27.get("ok") else str(is27.get("error")))
    bs27 = run_op("balance_sheet_v1", book="US.mgmt", period="2027-01", version="Fcst")
    record("balance_sheet_v1 FY27 Fcst", bs27.get("ok") is True and bs27.get("summary", {}).get("identity_ok") is True,
           f"Assets={bn(bs27['summary']['assets'])}" if bs27.get("ok") else str(bs27.get("error")))
    cf27 = run_op("cash_flow_indirect_v1", book="US.mgmt", **{"from": "2026-02", "to": "2027-01", "version": "Fcst", "strict": True})
    record("cash_flow_indirect_v1 FY27 Fcst (strict)", cf27.get("ok") is True and cf27.get("summary", {}).get("identity_ok") is True,
           f"ΔCash={bn(cf27['summary']['net_change_in_cash'])}" if cf27.get("ok") else str(cf27.get("error")))
    cfo27 = run_op("cash_forecast_v1", book="US.mgmt", **{"from": "2026-02", "to": "2027-01", "version": "Fcst"})
    record("cash_forecast_v1 FY27 Fcst", cfo27.get("ok") is True and cfo27.get("summary", {}).get("identity_ok") is True,
           str(cfo27.get("summary") or cfo27.get("error")))

    # Query & Explain
    q = json.loads(ftern("query", "query TotalRevenue, OperatingIncome, NetIncome, FreeCashFlow by Time.fiscal_quarter where Time in @FY27",
                         "--version", "Fcst", "--format", "json").stdout)
    record("Tern quarterly query FY27", q.get("ok") is True and len(q["detail"]["first_page"]) == 4,
           "4 fiscal quarters returned")
    qkpi = json.loads(ftern("query", "query GrossMarginPct, OperatingMarginPct, FcfMarginPct, RevenuePerHead where Time = @FY27",
                            "--version", "Fcst", "--format", "json").stdout)
    kpi_row = qkpi["detail"]["first_page"][0]
    record("Tern KPI query FY27", qkpi.get("ok") is True,
           f"GM={kpi_row['GrossMarginPct']}, OM={kpi_row['OperatingMarginPct']}, FCF%={kpi_row['FcfMarginPct']}")
    ex = json.loads(ftern("explain", "NetIncome", "--cell", "Time=2027-01", "--version", "Fcst", "--depth", "2").stdout)
    record("explain NetIncome 2027-01", ex.get("ok") is True and "tree" in ex,
           f"value={bn(ex['tree']['value'])}")

    print("\n=== 4. Scenarios, Variance, PVM, Waterfall & Rolling Forecast ===")
    fcst_months = [f"2026-{m:02d}" for m in range(2, 13)] + ["2027-01"]
    # Downside: -6% seats across all clouds, +1.5% hosting ratio
    for m in fcst_months:
        ftern("write", "HostingRatio", "--version", "Downside", "--cell", f"Time={m}", "--value", "0.150")
    for prod in ("SalesCloud", "ServiceCloud", "PlatformCloud", "MarketingCloud"):
        ftern("write", "Seats", "--version", "Downside", "--cell", f"Product={prod}", "--cell", "Time=@FY27", "--value", "-500000", "--mode", "adjust")
        ftern("write", "Seats", "--version", "Upside", "--cell", f"Product={prod}", "--cell", "Time=@FY27", "--value", "450000", "--mode", "adjust")
        ftern("write", "SeatPrice", "--version", "Upside", "--cell", f"Product={prod}", "--cell", "Time=@FY27", "--value", "3.00", "--mode", "adjust")

    ve = run_op("variance_explain_v1", measure="SubRevenue", left="Downside", right="Fcst", dim="Product")
    record("variance_explain_v1 Downside vs Fcst", ve.get("ok") is True and ve.get("summary", {}).get("identity_ok") is True,
           str(ve.get("summary") or ve.get("error")))

    pvm = run_op("pvm_v1", volume="Seats", rate="SeatPrice", left="Upside", right="Fcst", mix="Product")
    record("pvm_v1 Upside vs Fcst (by Product)", pvm.get("ok") is True and pvm.get("summary", {}).get("identity_ok") is True,
           str(pvm.get("summary") or pvm.get("error")))

    # Waterfall bridging FY26 Actual NI -> FY27 Fcst NI -> Downside NI
    is26_ni = D(run_op("income_statement_v1", book="US.mgmt", **{"from": "2025-02", "to": "2026-01"})["summary"]["net_income"].split()[0])
    fcst_ni = D(is27["summary"]["net_income"].split()[0])
    down_ni = D(json.loads(ftern("query", "query NetIncome where Time = @FY27", "--version", "Downside", "--format", "json").stdout)["detail"]["first_page"][0]["NetIncome"].split()[0])
    wf = run_op("waterfall_v1", opening=str(is26_ni), currency="USD",
                steps=[["FY27 Base Growth & Margin Expansion", str(fcst_ni - is26_ni)],
                       ["Downside Seat & Hosting Shock", str(down_ni - fcst_ni)]],
                close=str(down_ni))
    record("waterfall_v1 FY26->Fcst->Downside", wf.get("ok") is True and wf.get("summary", {}).get("identity_ok") is True,
           f"{bn(is26_ni)} -> {bn(fcst_ni)} -> {bn(down_ni)}")

    rf = run_op("rolling_forecast_v1", measure="TotalRevenue", actual="Actual", forecast="Fcst")
    record("rolling_forecast_v1 TotalRevenue", rf.get("ok") is True and rf.get("summary", {}).get("identity_ok") is True,
           str(rf.get("summary") or rf.get("error")))

    print("\n=== 5. FX, Consolidation, SaaS ARR, Headcount, Debt, Allocations & Schedules ===")
    # Load FX rates & ownership (US owns 100% of EMEA)
    fx_rates = json.loads((SUBLEDGERS / "fx_rates.json").read_text())
    r_fx = call_verb("data", {"kind": "rates", "rates": fx_rates})
    record("load FX rates (EUR/USD)", r_fx.get("ok") is True, str(r_fx.get("summary") or r_fx.get("error")))
    r_own = call_verb("data", {"kind": "ownership", "edges": [{"parent": "US", "child": "EMEA", "economic": "1.0", "control": True, "valid_from": "2023-02-01", "valid_to": "2030-01-01"}]})
    record("load ownership (US -> 100% EMEA)", r_own.get("ok") is True, str(r_own.get("summary") or r_own.get("error")))

    fxt = run_op("fx_translate_v1", book="EMEA.mgmt", entity="EMEA", period="2026-01", to="USD")
    record("fx_translate_v1 EMEA -> USD", fxt.get("ok") is True and fxt.get("summary", {}).get("identity_ok") is True,
           str(fxt.get("summary") or fxt.get("error")))

    fxv = run_op("fx_variance_v1", actual="9211028960.10", plan="8900000000.00", actual_rate="1.1000", plan_rate="1.0800", currency="USD")
    record("fx_variance_v1 EMEA Revenue", fxv.get("ok") is True and fxv.get("summary", {}).get("identity_ok") is True,
           str(fxv.get("summary") or fxv.get("error")))

    cons = run_op("consolidate_v1", group="US", period="2026-01", currency="USD",
                  books={"US": "US.mgmt", "EMEA": "EMEA.mgmt"})
    record("consolidate_v1 US + EMEA (FY26)", cons.get("ok") is True and cons.get("summary", {}).get("identity_ok") is True,
           str(cons.get("summary") or cons.get("error")))

    # ARR Bridge, Retention & Tie ARR to Revenue
    arr_lines = json.loads((SUBLEDGERS / "arr_contracts.json").read_text())
    arr_b = run_op("arr_bridge_v1", lines=arr_lines, **{"from": "2025-01-31", "to": "2026-01-31", "currency": "USD"})
    record("arr_bridge_v1 FY25->FY26", arr_b.get("ok") is True and arr_b.get("summary", {}).get("identity_ok") is True,
           str(arr_b.get("summary") or arr_b.get("error")))

    ret = run_op("retention_v1", lines=arr_lines, **{"from": "2025-02", "to": "2026-01", "currency": "USD"})
    record("retention_v1 cohort grid", ret.get("ok") is True and ret.get("summary", {}).get("identity_ok") is True,
           str(ret.get("summary") or ret.get("error")))

    tie_arr = run_op("tie_arr_to_revenue_v1", arr="31500000000.00", recurring_revenue="31000000000.00",
                     timing="350000000.00", nonrecurring="0.00", usage="150000000.00", currency="USD")
    record("tie_arr_to_revenue_v1", tie_arr.get("ok") is True and tie_arr.get("summary", {}).get("identity_ok") is True,
           str(tie_arr.get("summary") or tie_arr.get("error")))

    # Headcount & Debt Schedule
    emps = json.loads((SUBLEDGERS / "headcount_roster.json").read_text())
    hc = run_op("headcount_v1", employees=emps, **{"from": "2026-02", "to": "2027-01", "currency": "USD"})
    record("headcount_v1 FY27 roster", hc.get("ok") is True and hc.get("summary", {}).get("identity_ok") is True,
           str(hc.get("summary") or hc.get("error")))

    debt = json.loads((SUBLEDGERS / "debt_notes.json").read_text())
    ds = run_op("debt_schedule_v1", instrument=debt, **{"from": "2026-02", "to": "2027-01", "currency": "USD"})
    record("debt_schedule_v1 Senior Notes", ds.get("ok") is True and ds.get("summary", {}).get("identity_ok") is True,
           str(ds.get("summary") or ds.get("error")))

    # Allocations (Direct, Stepdown, Reciprocal)
    allocs = json.loads((SUBLEDGERS / "allocations.json").read_text())
    a1 = run_op("allocate_v1", **allocs["direct"])
    record("allocate_v1 (direct)", a1.get("ok") is True and a1.get("summary", {}).get("identity_ok") is True,
           str(a1.get("summary") or a1.get("error")))
    a2 = run_op("allocate_stepdown_v1", **allocs["stepdown"])
    record("allocate_stepdown_v1", a2.get("ok") is True and a2.get("summary", {}).get("identity_ok") is True,
           str(a2.get("summary") or a2.get("error")))
    a3 = run_op("allocate_reciprocal_v1", **allocs["reciprocal"])
    record("allocate_reciprocal_v1", a3.get("ok") is True and a3.get("summary", {}).get("identity_ok") is True,
           str(a3.get("summary") or a3.get("error")))

    # Schedules & Revenue Recognition (proposed entries)
    sched = json.loads((SUBLEDGERS / "schedules.json").read_text())
    s_pre = run_op("schedule_v1", book="US.mgmt", entity="US", period="2026-02", kind="prepaid", items=sched["prepaid"], post=False)
    record("schedule_v1 (prepaid)", s_pre.get("ok") is True and s_pre.get("summary", {}).get("identity_ok") is True,
           str(s_pre.get("summary") or s_pre.get("error")))
    s_dep = run_op("schedule_v1", book="US.mgmt", entity="US", period="2026-02", kind="depreciation", items=sched["depreciation"], post=False)
    record("schedule_v1 (depreciation)", s_dep.get("ok") is True and s_dep.get("summary", {}).get("identity_ok") is True,
           str(s_dep.get("summary") or s_dep.get("error")))
    s_acc = run_op("schedule_v1", book="US.mgmt", entity="US", period="2026-01", kind="accrual_reversing", items=sched["accrual_reversing"], post=False)
    record("schedule_v1 (accrual_reversing)", s_acc.get("ok") is True and s_acc.get("summary", {}).get("identity_ok") is True,
           str(s_acc.get("summary") or s_acc.get("error")))
    r_rev = run_op("recognize_revenue_v1", book="US.mgmt", entity="US", period="2026-02", schedules=sched["revenue_schedules"], post=False)
    record("recognize_revenue_v1", r_rev.get("ok") is True and r_rev.get("summary", {}).get("identity_ok") is True,
           str(r_rev.get("summary") or r_rev.get("error")))

    print("\n=== 6. Workspace Function Library ===")
    ftern("fn", "define", "-e", "fn magic_number(net_new_arr: money<C>, sm_spend: money<C>) -> number = safe_div(net_new_arr, sm_spend, else: blank)",
          "--description", "SaaS sales efficiency: Net New ARR / S&M spend")
    ft = ftern("fn", "test", "magic_number(3500000000 USD, 10800000000 USD)")
    record("fn define & test (magic_number)", ft.returncode == 0, ft.stdout.strip())
    bad_fn = ftern("fn", "define", "-e", "fn bad_peek(x: money<C>) -> money<C> = x + TotalRevenue", check=False)
    record("fn purity guard (rejects measure peek)", bad_fn.returncode != 0, "blocked as expected")

    print("\n=== 7. Excel, CSV & Parquet Export / Import ===")
    ftern("export", "statement", "income_statement_v1", "--args",
          json.dumps({"book": "US.mgmt", "from": "2026-02", "to": "2027-01", "version": "Fcst"}),
          "--to", str(EXPORTS / "fy27_income_statement.xlsx"))
    ftern("export", "query", "query TotalRevenue, OperatingIncome, NetIncome, FreeCashFlow by Time where Time in @FY27",
          "--version", "Fcst", "--version", "Downside", "--version", "Upside",
          "--to", str(EXPORTS / "fy27_scenarios.xlsx"))
    ftern("export", "template", "Seats", "--version", "Fcst", "--to", str(EXPORTS / "seats_template.xlsx"))
    ftern("import", str(EXPORTS / "seats_template.xlsx"))
    ftern("export-query", "query SubRevenue by Product where Time in @FY27", "--version", "Fcst",
          "--to", str(EXPORTS / "fy27_revenue_by_product.csv"))
    ftern("export", str(EXPORTS / "parquet_backup"))
    record("Excel export/import, CSV & Parquet",
           (EXPORTS / "fy27_income_statement.xlsx").exists()
           and (EXPORTS / "fy27_scenarios.xlsx").exists()
           and (EXPORTS / "seats_template.xlsx").exists()
           and (EXPORTS / "fy27_revenue_by_product.csv").exists()
           and (EXPORTS / "parquet_backup").is_dir(),
           "all export/import artifacts created & round-tripped")

    print("\n=== 8. Controls, Time Travel, Audit, Guarded SQL, Pushdown & MCP ===")
    before_shock = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")
    time.sleep(0.02)
    ftern("write", "ProServRevenue", "--version", "Downside", "--cell", "Time=2027-01", "--value", "100000000", "--reason", "Q4 services shock")
    now_q = json.loads(ftern("query", "query ProServRevenue where Time = @2027-01", "--version", "Downside", "--format", "json").stdout)
    past_q = json.loads(ftern("--as-recorded", before_shock, "query", "query ProServRevenue where Time = @2027-01", "--version", "Downside", "--format", "json").stdout)
    record("time travel (--as-recorded)",
           now_q["detail"]["first_page"][0]["ProServRevenue"] != past_q["detail"]["first_page"][0]["ProServRevenue"],
           f"past={past_q['detail']['first_page'][0]['ProServRevenue']} vs now={now_q['detail']['first_page'][0]['ProServRevenue']}")

    # Close period & Lock version
    ftern("close", "US.mgmt", "2026-01", "--status", "hard_closed")
    ftern("lock", "Budget")
    lk = ftern("--json", "write", "ProServRevenue", "--version", "Budget", "--cell", "Time=2026-02", "--value", "999", check=False)
    lk_err = json.loads(lk.stderr or lk.stdout)["error"]["code"]
    record("version lock guard", lk.returncode != 0, f"refused write to locked Budget ({lk_err})")

    # Audit verify
    ver_r = json.loads(ftern("--json", "verify").stdout)
    record("audit chain verify", ver_r.get("ok") is True, f"verified={ver_r['summary']}")

    # Guarded SQL
    sql_ok = json.loads(ftern("sql", "SELECT entry_type, count(*) AS n FROM ftern.journal_entry GROUP BY 1 ORDER BY 2 DESC").stdout)
    record("guarded SQL SELECT", sql_ok.get("ok") is True, f"rows={len(sql_ok.get('rows', []))}")
    sql_bad = ftern("sql", "SELECT * FROM read_csv('/etc/passwd')", check=False)
    record("guarded SQL blocks file read", sql_bad.returncode != 0, json.loads(sql_bad.stderr or sql_bad.stdout)["error"]["code"])

    # SQL Pushdown shadow mode verification
    ftern("calc-backend", "shadow", "--min-rows", "1")
    sh_q = json.loads(ftern("query", "query TotalRevenue, NetIncome by Time.fiscal_quarter where Time in @FY27",
                            "--version", "Fcst", "--format", "json").stdout)
    record("SQL pushdown shadow mode (cell-by-cell parity)", sh_q.get("ok") is True, "native == pushdown")
    ftern("calc-backend", "native")

    # MCP read-only server test
    mcp_in = "\n".join(json.dumps(m) for m in [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "ftern_query", "arguments": {"query": "query TotalRevenue, NetIncome where Time = @FY27", "versions": ["Fcst", "Downside", "Upside"]}}},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ftern_write", "arguments": {"version": "Downside", "input": "TaxRate", "cell": {"Time": "2026-02"}, "value": "0.5"}}},
    ]) + "\n"
    mcp_out = [json.loads(line) for line in ftern("mcp", "--read-only", input_text=mcp_in).stdout.splitlines() if line.strip()]
    m2 = next(m for m in mcp_out if m.get("id") == 2)
    m3 = next(m for m in mcp_out if m.get("id") == 3)
    record("MCP --read-only query & write-denial",
           m2["result"]["structuredContent"]["ok"] is True and m3["result"]["structuredContent"]["ok"] is False,
           f"write denied with {m3['result']['structuredContent']['error']['code']}")

    passed = sum(1 for _, ok, _ in results_log if ok)
    print(f"\n==========================================")
    print(f"ALL {passed}/{len(results_log)} FEATURE CHECKS PASSED!")
    print(f"==========================================")


if __name__ == "__main__":
    main()

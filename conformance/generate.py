#!/usr/bin/env python3
"""Writes the conformance corpus (spec 17). Expected values are written by hand from the
spec's worked examples and arithmetic, never copied from engine output."""
import json, os, shutil

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "corpus")
MODELS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "models")

BASIC = r'''tern 1.0
model basic
uses pack fpa_v1
calendar Fiscal = monthly(start: 2026-01-01, end: 2028-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit seat
unit head
dimension Product {
  member Widget { family: "HW" }
  member Gadget { family: "HW" }
  member Service { family: "SVC" }
  attribute family: text
  level Family = family
}
dimension Department { members ["Sales", "RnD"] }
version Actual kind actual
version Budget kind budget horizon @FY26
version Fcst   kind forecast horizon @FY26 actuals_through @2026-03 opening Actual
version Upside kind scenario parent Budget
input Units: quantity<seat> over [Product, Time]
input Price: money<USD>/seat over [Product, Time]
input Discount: number over [Product] default 0%
measure Revenue: money<USD> over [Product, Time] = Units * Price * (1 - Discount)
measure FamilyRevenue = sum(Revenue by Product.Family)
input OpeningHeads: quantity<head> over [Department]
input Hires: quantity<head> over [Department, Time] default 0 head
input Terms: quantity<head> over [Department, Time] default 0 head
measure Heads: quantity<head> over [Department, Time] stock = prev(Heads, default: OpeningHeads) + Hires - Terms
input Annual: money<USD> over [Department]
measure Seasonal: money<USD> over [Department, Time] = spread_even(Annual, over: Time)
input Required: number over [Product] required
measure UsesRequired: number over [Product] = Required * 2
'''

LEDGER = r'''tern 1.0
model ledger
uses pack fpa_v1
calendar Fiscal = monthly(start: 2025-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Entity {
  member US { currency: "USD" }
  member UK { currency: "GBP" }
}
dimension Account {
  member "1000" name "Cash"              { type: asset, cf_class: cash, monetary: true, tags: "cash" }
  member "1100" name "Receivables"       { type: asset, cf_class: operating, monetary: true, tags: "ar,ic_receivable" }
  member "1500" name "Equipment"         { type: asset, cf_class: investing }
  member "1510" name "Acc depreciation"  { type: contra_asset, cf_class: non_cash }
  member "1600" name "Investments"       { type: asset, cf_class: investing, tags: "ic_investment" }
  member "1700" name "Goodwill"          { type: asset, cf_class: investing, tags: "goodwill" }
  member "2000" name "Payables"          { type: liability, cf_class: operating, monetary: true, tags: "ap,ic_payable" }
  member "3000" name "Share capital"     { type: equity, cf_class: financing, tags: "ic_equity" }
  member "3100" name "Retained earnings" { type: equity, cf_class: financing, tags: "retained_earnings" }
  member "3200" name "CYE"               { type: equity, cf_class: financing, tags: "current_year_earnings" }
  member "3300" name "CTA"               { type: equity, cf_class: non_cash, tags: "cta" }
  member "3400" name "NCI"               { type: equity, cf_class: financing, tags: "nci_equity" }
  member "4000" name "Revenue"           { type: revenue }
  member "4100" name "Returns"           { type: contra_revenue }
  member "5000" name "Salaries"          { type: expense }
  member "5100" name "Depreciation"      { type: expense, tags: "depreciation" }
  member "5200" name "FX gain loss"      { type: expense, tags: "fx_gain_loss" }
}
version Actual kind actual
'''

def je(book, ent, period, ccy, lines, **kw):
    e = {"book": book, "entity": ent, "period": period, "currency": ccy, "lines": lines}
    e.update(kw)
    return e

def dr(a, x, **kw): return dict({"account": a, "debit": x}, **kw)
def cr(a, x, **kw): return dict({"account": a, "credit": x}, **kw)

def write(v, inp, cell, value, **kw):
    a = {"version": v, "input": inp, "cell": cell, "value": value}; a.update(kw)
    return {"verb": "write", "args": a}

def q(text, versions, **expect):
    return {"verb": "query", "args": {"query": text, "versions": versions}, "expect": expect}

def run(op, args, **expect):
    return {"verb": "run", "args": {"operator": op, "args": args}, "expect": expect}

CASES = {}
def case(cid, desc, actions, model=None, model_src=None, expect_model_error=None):
    CASES[cid] = dict(desc=desc, actions=actions, model=model, model_src=model_src, expect_model_error=expect_model_error)

FP = "/detail/first_page/0/"

# Scale note: canonical text keeps each value's exact scale (spec 03 §8). Revenue in the
# basic model is Units × Price × (1 − Discount) with Discount 0% = 0.00, so it has scale 2.

# ---------- types ----------
case("types.rounding", "Rounding modes on halves; division at scale 18 half-even (spec 03 §1, §2).", [
    q("query round(2.5, 0, half_even) as a, round(-2.5, 0, half_away) as b, round(2.45, 1, half_even) as c, round(1.005, 2, half_away) as e, round(-2.5, 0, half_up) as f, 1 / 3 as g, 2 / 3 as h", ["Budget"],
      ok=True, at=[[FP+"a", "2"], [FP+"b", "-3"], [FP+"c", "2.4"], [FP+"e", "1.01"], [FP+"f", "-2"], [FP+"g", "0.333333333333333333"], [FP+"h", "0.666666666666666667"]]),
], model="basic")
case("types.largest_remainder", "Thirds keep the cent; ties go to the first key (spec 03 §2.1).", [
    run("allocate_v1", {"pool": "100.00", "targets": {"a": "1", "b": "1", "c": "1"}, "currency": "USD"},
        ok=True, summary={"allocated": "100.00 USD", "identity_ok": True}, at=[["/detail/first_page/0/2", "33.34 USD"], ["/detail/first_page/1/2", "33.33 USD"]]),
], model="basic")
case("types.transcendental", "Reference transcendental digits (spec 03 §1.1).", [
    q("query sqrt(2) as a, exp(1) as b, ln(10) as c, pow(1.21, 0.5) as d", ["Budget"], ok=True,
      at=[[FP+"a", "1.414213562373095049"], [FP+"b", "2.718281828459045235"], [FP+"c", "2.302585092994045684"], [FP+"d", "1.100000000000000000"]]),
], model="basic")
case("types.blank", "Blank acts as 0 in + and propagates through * (spec 03 §7).", [
    q("query (1 + blank) as a, ((2 * blank) is blank) as b, (blank ?? 7) as c", ["Budget"], ok=True, at=[[FP+"a", "1"], [FP+"b", True], [FP+"c", "7"]]),
], model="basic")
case("types.json_float_refused", "Fractional and >64-bit JSON numbers are refused; exact decimal strings and 64-bit integers succeed (spec 03 §1, 15 §3).", [
    {"verb": "write", "args": {"version": "Budget", "input": "Price", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": 12.5},
     "expect": {"ok": False, "code": "FTERN_TYPE"}},
    {"verb": "write", "args": {"version": "Budget", "input": "Price", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": 100000000000000000001},
     "expect": {"ok": False, "code": "FTERN_TYPE"}},
    {"verb": "write", "args": {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": 10},
     "expect": {"ok": True}},
    {"verb": "write", "args": {"version": "Budget", "input": "Price", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "10000000000000000.01"},
     "expect": {"ok": True}},
    q("query Price where Product = Product.Widget and Time = @2026-01", ["Budget"], ok=True, at=[[FP+"Price", "10000000000000000.01 USD/seat"]]),
], model="basic")

# ---------- language refusals ----------
HEAD = BASIC
case("lang.replication", "An amount is not copied across a dimension it lacks (spec 05 §6.2).", [], model_src=HEAD + "input Rent: money<USD> over [Time]\nmeasure Bad = Revenue - Rent\n", expect_model_error="FTERN_REPLICATE")
case("lang.sum_intensive", "Prices do not add (spec 05 §6.3).", [], model_src=HEAD + "measure Bad = sum(Price over Product)\n", expect_model_error="FTERN_AGGREGATE")
case("lang.currency_mismatch", "No implicit currency conversion (spec 03 §3).", [], model_src=HEAD + "input A: money<USD> over [Time]\ninput B: money<EUR> over [Time]\nmeasure Bad = A + B\n", expect_model_error="FTERN_CURRENCY")
case("lang.dependent_currency", "Aggregating over the dimension a currency depends on is refused (spec 05 §5).", [],
     model_src=HEAD + "dimension Entity { member US { currency: \"USD\" } member UK { currency: \"GBP\" } }\ninput Sales: money<Entity.currency> over [Entity, Time]\nmeasure Bad = sum(Sales over Entity)\n", expect_model_error="FTERN_CURRENCY")
case("lang.cycle", "Same-period cycles are errors outside solve blocks (spec 05 §9).", [], model_src=HEAD + "input X: money<USD> over [Time]\nmeasure A: money<USD> over [Time] = B + X\nmeasure B: money<USD> over [Time] = A + X\n", expect_model_error="FTERN_CYCLE")
case("lang.unknown_unit", "Units must be declared (spec 03 §4).", [], model_src=HEAD + "input W: quantity<widget> over [Time]\n", expect_model_error="FTERN_UNIT")
case("lang.money_times_money", "money × money has no meaning (spec 03 §4).", [], model_src=HEAD + "input A: money<USD> over [Time]\nmeasure Bad = A * A\n", expect_model_error="FTERN_UNIT")

# ---------- evaluation ----------
case("eval.headcount_roll", "closing = prev + hires − terms; stocks read the closing value over a year (spec 09 §5.1).", [
    write("Budget", "OpeningHeads", {"Department": "Sales"}, "10"),
    write("Budget", "OpeningHeads", {"Department": "RnD"}, "5"),
    write("Budget", "Hires", {"Department": "Sales", "Time": "2026-03"}, "2"),
    write("Budget", "Terms", {"Department": "Sales", "Time": "2026-05"}, "1"),
    q("query Heads by Time where Department = Department.Sales and Time in (@2026-02, @2026-03, @2026-05)", ["Budget"], ok=True,
      at=[["/detail/first_page/0/Heads", "10 head"], ["/detail/first_page/1/Heads", "12 head"], ["/detail/first_page/2/Heads", "11 head"]]),
    q("query Heads where Time = @FY26", ["Budget"], ok=True, at=[["/detail/first_page/0/Heads", "16 head"]]),
], model="basic")
case("eval.spread_holds", "Spread is exact and skips held cells (spec 06 §8).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    {"verb": "hold", "args": {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "held": True}},
    write("Budget", "Units", {"Product": "Widget", "Time": "@FY26.Q1"}, "1000", mode="spread"),
    q("query Units by Time where Product = Product.Widget and Time in @FY26.Q1", ["Budget"], ok=True,
      at=[["/detail/first_page/0/Units", "100 seat"], ["/detail/first_page/1/Units", "450 seat"], ["/detail/first_page/2/Units", "450 seat"]]),
], model="basic")
case("eval.spread_even_cents", "spread_even keeps every cent (spec 05 §8.6).", [
    write("Budget", "Annual", {"Department": "RnD"}, "100.00"),
    q("query Seasonal where Department = Department.RnD and Time = @FY26", ["Budget"], ok=True, at=[["/detail/first_page/0/Seasonal", "100.00 USD"]]),
    q("query Seasonal where Department = Department.RnD and Time = @2026-01", ["Budget"], ok=True, at=[["/detail/first_page/0/Seasonal", "8.34 USD"]]),
], model="basic")
case("eval.scenario_override", "A scenario inherits its parent's inputs and overrides some (spec 04 §5).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    write("Upside", "Price", {"Product": "Widget", "Time": "2026-01"}, "12"),
    q("query Revenue where Product = Product.Widget and Time = @2026-01", ["Upside"], ok=True, at=[["/detail/first_page/0/Revenue", "1200.00 USD"]]),
    q("query Revenue where Product = Product.Widget and Time = @2026-01", ["Budget"], ok=True, at=[["/detail/first_page/0/Revenue", "1000.00 USD"]]),
], model="basic")
case("eval.locked_version", "A locked version rejects writes (spec 04 §5).", [
    {"verb": "version", "args": {"action": "lock", "name": "Budget"}},
    {"verb": "write", "args": {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "1"}, "expect": {"ok": False, "code": "FTERN_VERSION_LOCK"}},
], model="basic")
case("eval.required_missing", "A required input with no value is an error, not zero (spec 03 §7).", [
    q("query UsesRequired where Product = Product.Widget", ["Budget"], ok=False, code="FTERN_MISSING"),
], model="basic")
case("eval.breakback", "Breakback on a linear path hits the target; ambiguous paths are refused (spec 06 §8).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-02"}, "100"),
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-03"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-02"}, "10"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-03"}, "10"),
    {"verb": "write", "args": {"version": "Budget", "target": "Revenue", "cell": {"Product": "Widget", "Time": "@FY26.Q1"}, "value": "6000", "mode": "breakback", "via": "Units", "by": "current"},
     "expect": {"ok": True, "summary": {"achieved": "6000.0000"}}},
    {"verb": "write", "args": {"version": "Budget", "target": "Revenue", "cell": {"Product": "Widget", "Time": "@FY26.Q1"}, "value": "6000", "mode": "breakback"},
     "expect": {"ok": False, "code": "FTERN_BREAKBACK"}},
], model="basic")
case("eval.stitch_overlap", "Forecast values in actual periods are overlapped, not added (spec 09 §3).", [
    write("Actual", "Units", {"Product": "Widget", "Time": "2026-01"}, "1"),
    write("Actual", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    write("Fcst", "Units", {"Product": "Widget", "Time": "2026-01"}, "999"),
    write("Fcst", "Units", {"Product": "Widget", "Time": "2026-04"}, "5"),
    write("Fcst", "Price", {"Product": "Widget", "Time": "2026-04"}, "10"),
    run("rolling_forecast_v1", {"measure": "Revenue", "actual": "Actual", "forecast": "Fcst"}, ok=True,
        summary={"horizon_total": "60.00 USD", "actual_part": "10.00 USD", "forecast_part": "50.00 USD", "overlapped": 1, "identity_ok": True}),
], model="basic")

# ---------- planning ----------
case("planning.pvm_fixture", "Budget 100@10, actual 120@9 → volume 200, rate −100, cross −20 (spec 09 §4.2).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    write("Actual", "Units", {"Product": "Widget", "Time": "2026-01"}, "120"),
    write("Actual", "Price", {"Product": "Widget", "Time": "2026-01"}, "9"),
    run("pvm_v1", {"volume": "Units", "rate": "Price", "left": "Actual", "right": "Budget", "mix": "Product", "filter": {"Time": "2026-01"}}, ok=True,
        summary={"volume": "200 USD", "rate": "-100 USD", "cross": "-20 USD", "total": "80 USD", "identity_ok": True}),
], model="basic")
case("planning.variance_explain", "Σ contributions = total variance (spec 09 §4.1).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    write("Budget", "Units", {"Product": "Gadget", "Time": "2026-01"}, "10"),
    write("Budget", "Price", {"Product": "Gadget", "Time": "2026-01"}, "20"),
    write("Upside", "Units", {"Product": "Gadget", "Time": "2026-01"}, "15"),
    run("variance_explain_v1", {"measure": "Revenue", "left": "Upside", "right": "Budget", "dim": "Product", "filter": {"Time": "2026-01"}}, ok=True,
        summary={"total_variance": "100.00 USD", "identity_ok": True}),
], model="basic")
arr_lines = [
    {"customer": "A", "valid_from": "2024-01-01", "valid_to": "2025-07-01", "price": "120000"},
    {"customer": "A", "valid_from": "2025-07-01", "valid_to": "2027-01-01", "price": "150000"},
    {"customer": "B", "valid_from": "2024-01-01", "valid_to": "2025-06-01", "price": "80000"},
    {"customer": "C", "valid_from": "2025-03-01", "valid_to": "2027-01-01", "price": "60000"},
    {"customer": "D", "valid_from": "2024-01-01", "valid_to": "2025-07-01", "price": "40000"},
    {"customer": "D", "valid_from": "2025-07-01", "valid_to": "2027-01-01", "price": "25000"},
]
case("planning.arr_bridge", "The A/B/C/D fixture (spec 09 §7.1).", [
    run("arr_bridge_v1", {"lines": arr_lines, "from": "2024-12-31", "to": "2025-12-31", "currency": "USD"}, ok=True,
        summary={"starting": "240000 USD", "new": "60000 USD", "expansion": "30000 USD", "contraction": "15000 USD", "churn": "80000 USD", "ending": "235000 USD",
                 "grr": "0.604166666666666667", "nrr": "0.729166666666666667", "logo_gross_retention": "0.666666666666666667", "identity_ok": True}),
], model="basic")
case("planning.reciprocal", "Exact reciprocal solve: x1 = 120/0.98 (spec 09 §6.3).", [
    run("allocate_reciprocal_v1", {"currency": "USD", "services": [
        {"name": "S1", "cost": "100", "to": {"S2": "0.2", "P1": "0.4", "P2": "0.4"}},
        {"name": "S2", "cost": "200", "to": {"S1": "0.1", "P1": "0.45", "P2": "0.45"}}]}, ok=True,
        summary={"total": "300.00 USD", "service_total_S1": "122.448979591836734694 USD"}),
    run("allocate_reciprocal_v1", {"currency": "USD", "services": [{"name": "S1", "cost": "100", "to": {"S1": "1"}}]}, ok=False, code="FTERN_ALLOC"),
], model="basic")
case("planning.stepdown", "Step-down never allocates back (spec 09 §6.2).", [
    run("allocate_stepdown_v1", {"currency": "USD", "services": [
        {"name": "S1", "cost": "100", "to": {"S2": "1", "P1": "1"}},
        {"name": "S2", "cost": "200", "to": {"P1": "1", "P2": "1"}}]}, ok=True, summary={"total": "300.00 USD"}),
    run("allocate_stepdown_v1", {"currency": "USD", "services": [
        {"name": "S1", "cost": "100", "to": {"S2": "1"}}, {"name": "S2", "cost": "1", "to": {"S1": "1"}}]}, ok=False, code="FTERN_ALLOC"),
], model="basic")
case("planning.waterfall", "Opening + steps = close, or an identity error (spec 09 §4.3).", [
    run("waterfall_v1", {"opening": "100", "steps": [["a", "10"], ["b", "-5"]], "close": "105", "currency": "USD"}, ok=True, summary={"close": "105 USD"}),
    run("waterfall_v1", {"opening": "100", "steps": [["a", "10"]], "close": "111", "currency": "USD"}, ok=False, code="FTERN_IDENTITY"),
], model="basic")

# ---------- ledger ----------
US = "US.mgmt"; UK = "UK.mgmt"
seed_us = [
    je(US, "US", "2025-01", "USD", [dr("1000", "1000.00"), cr("3000", "1000.00")]),
    je(US, "US", "2025-01", "USD", [dr("1100", "500.00"), cr("4000", "500.00")]),
    je(US, "US", "2025-01", "USD", [dr("4100", "20.00"), cr("1100", "20.00")]),
    je(US, "US", "2025-01", "USD", [dr("5000", "200.00"), cr("1000", "200.00")]),
    je(US, "US", "2025-01", "USD", [dr("1500", "300.00"), cr("1000", "300.00")]),
    je(US, "US", "2025-01", "USD", [dr("5100", "10.00"), cr("1510", "10.00")]),
    je(US, "US", "2025-02", "USD", [dr("1000", "400.00"), cr("1100", "400.00")]),
]
case("ledger.posting_rules", "Unbalanced, hard-closed and statistical posts are rejected (spec 08 §2).", [
    {"verb": "post", "args": {"entries": [je(US, "US", "2025-01", "USD", [dr("1000", "10.00"), cr("4000", "9.99")])]}, "expect": {"ok": False, "code": "FTERN_UNBALANCED"}},
    {"verb": "post", "args": {"entries": [je(US, "US", "2025-01", "USD", [dr("1000", "1.001"), cr("4000", "1.001")])]}, "expect": {"ok": False, "code": "FTERN_CURRENCY"}},
    {"verb": "data", "args": {"kind": "period_status", "book": US, "period": "2025-01", "status": "hard_closed"}},
    {"verb": "post", "args": {"entries": [je(US, "US", "2025-01", "USD", [dr("1000", "1.00"), cr("4000", "1.00")])]}, "expect": {"ok": False, "code": "FTERN_PERIOD_LOCK"}},
    {"verb": "post", "args": {"entries": [je(US, "US", "2025-02", "USD", [dr("1000", "1.00"), cr("4000", "1.00")])]}, "expect": {"ok": True, "summary": {"posted": 1}}},
], model="ledger")
case("ledger.statements", "TB balances; BS identity; both cash flow methods = Δcash (spec 08, 10).", [
    {"verb": "post", "args": {"entries": seed_us}},
    run("trial_balance_v1", {"book": US, "entity": "US", "period": "2025-02"}, ok=True, summary={"total_debit": "1510.00 USD", "total_credit": "1510.00 USD", "identity_ok": True}),
    run("income_statement_v1", {"book": US, "entity": "US", "from": "2025-01", "to": "2025-02"}, ok=True, summary={"net_income": "270.00 USD"}),
    # Before the close, equity includes the unclosed 270.00 of net income (spec 10 §2), so the
    # presented LiabilitiesAndEquity line equals assets on the statement's face.
    run("balance_sheet_v1", {"book": US, "entity": "US", "period": "2025-02"}, ok=True, summary={"assets": "1270.00 USD", "identity_ok": True},
        at=[["/detail/first_page/3/0", "LiabilitiesAndEquity"], ["/detail/first_page/3/1", "1270.00 USD"]]),
    run("cash_flow_indirect_v1", {"book": US, "entity": "US", "from": "2025-01", "to": "2025-02", "strict": True}, ok=True, summary={"net_change_in_cash": "900.00 USD"}),
    run("cash_flow_direct_v1", {"book": US, "entity": "US", "from": "2025-01", "to": "2025-02"}, ok=True, summary={"net_change_in_cash": "900.00 USD"}),
    run("close_period_v1", {"book": US, "entity": "US", "period": "2025-02", "post": True}, ok=True, summary={"net_income": "270.00 USD"}),
    run("income_statement_v1", {"book": US, "entity": "US", "from": "2025-01", "to": "2025-02"}, ok=True, summary={"net_income": "270.00 USD"}),
    run("balance_sheet_v1", {"book": US, "entity": "US", "period": "2025-02"}, ok=True, summary={"current_year_earnings": "270.00 USD"}),
], model="ledger")
# cf_class takes one of five values (spec 04 §3). A typo is refused at load instead of
# landing outside every cash-flow line.
case("ledger.cf_class_unknown", "An account with an unknown cf_class is refused at load (spec 04 §3).", [],
     model_src=LEDGER.replace("cf_class: operating", "cf_class: operatng", 1), expect_model_error="FTERN_TAG")
case("ledger.trial_balance_load", "A TB load reproduces the TB; an unbalanced TB is rejected (spec 08 §3).", [
    {"verb": "data", "args": {"kind": "trial_balance", "book": US, "rows": [
        {"period": "2025-12", "account": "1000", "balance": "100"}, {"period": "2025-12", "account": "4000", "balance": "-100"},
        {"period": "2026-01", "account": "1000", "balance": "130"}, {"period": "2026-01", "account": "3100", "balance": "-100"}, {"period": "2026-01", "account": "4000", "balance": "-30"}]},
     "expect": {"ok": True, "summary": {"rows": 3}}},
    run("trial_balance_v1", {"book": US, "entity": "US", "period": "2026-01"}, ok=True, at=[["/detail/first_page/0/3", "130 USD"]]),
    {"verb": "data", "args": {"kind": "trial_balance", "book": US, "rows": [{"period": "2026-02", "account": "1000", "balance": "1"}]}, "expect": {"ok": False, "code": "FTERN_UNBALANCED"}},
], model="ledger")

# The FY2025 close is dated in FY2025's last period (spec 08 §3): December's trial balance
# shows the year's revenue (100) closed into retained earnings 3100, a credit of 100.
case("ledger.trial_balance_close_dated", "A TB load dates each year-end close in the closed year's last period (spec 08 §3).", [
    {"verb": "data", "args": {"kind": "trial_balance", "book": US, "rows": [
        {"period": "2025-12", "account": "1000", "balance": "100"}, {"period": "2025-12", "account": "4000", "balance": "-100"},
        {"period": "2026-01", "account": "1000", "balance": "130"}, {"period": "2026-01", "account": "3100", "balance": "-100"}, {"period": "2026-01", "account": "4000", "balance": "-30"}]},
     "expect": {"ok": True, "summary": {"rows": 3}}},
    run("trial_balance_v1", {"book": US, "entity": "US", "period": "2025-12"}, ok=True,
        at=[["/detail/first_page/1/0", "3100"], ["/detail/first_page/1/4", "100 USD"]]),
], model="ledger")

# ---------- currency and consolidation ----------
rates = [
    {"base": "GBP", "quote": "USD", "type": "historical", "valid_from": "2020-01-01", "valid_to": "2030-01-01", "price": "1.20"},
    {"base": "GBP", "quote": "USD", "type": "average", "valid_from": "2025-01-01", "valid_to": "2025-02-01", "price": "1.25"},
    {"base": "GBP", "quote": "USD", "type": "average", "valid_from": "2025-02-01", "valid_to": "2025-03-01", "price": "1.27"},
    {"base": "GBP", "quote": "USD", "type": "closing", "valid_from": "2025-01-01", "valid_to": "2025-02-01", "price": "1.26"},
    {"base": "GBP", "quote": "USD", "type": "closing", "valid_from": "2025-02-01", "valid_to": "2025-03-01", "price": "1.30"},
]
uk = [
    je(UK, "UK", "2025-01", "GBP", [dr("1000", "1000.00"), cr("3000", "1000.00")]),
    je(UK, "UK", "2025-01", "GBP", [dr("1000", "200.00"), cr("4000", "200.00")]),
    je(UK, "UK", "2025-02", "GBP", [dr("1000", "100.00"), cr("4000", "100.00")]),
]
case("currency.translate", "NA 1300×1.30 − equity 1000×1.20 − NI (200×1.25 + 100×1.27) = CTA 113 (spec 11 §5).", [
    {"verb": "data", "args": {"kind": "rates", "rates": rates}},
    {"verb": "post", "args": {"entries": uk}},
    run("fx_translate_v1", {"book": UK, "entity": "UK", "period": "2025-02", "to": "USD"}, ok=True, summary={"cta": "113.00 USD"}),
    run("fx_translate_v1", {"book": UK, "entity": "UK", "period": "2025-02", "to": "EUR"}, ok=False, code="FTERN_RATE"),
], model="ledger")
case("currency.conflicting_inverse", "Direct and inverse rates that disagree are an error (spec 11 §1).", [
    {"verb": "data", "args": {"kind": "rates", "rates": [
        {"base": "EUR", "quote": "USD", "type": "closing", "valid_from": "2025-01-01", "valid_to": "2025-02-01", "price": "1.10"},
        {"base": "USD", "quote": "EUR", "type": "closing", "valid_from": "2025-01-01", "valid_to": "2025-02-01", "price": "0.95"}]}},
    run("fx_variance_v1", {"actual": "100", "plan": "90", "actual_rate": "1.3", "plan_rate": "1.25", "currency": "USD"}, ok=True, summary={"operational": "12.50 USD", "fx": "5.00 USD"}),
], model="ledger")
case("consolidation.nci", "80% subsidiary: NCI = 20% × translated equity 1690 = 338 (spec 12 §6).", [
    {"verb": "data", "args": {"kind": "rates", "rates": rates}},
    {"verb": "post", "args": {"entries": uk + [je(US, "US", "2025-01", "USD", [dr("1000", "50.00"), cr("3000", "50.00")])]}},
    {"verb": "data", "args": {"kind": "ownership", "edges": [{"parent": "US", "child": "UK", "economic": "0.8", "valid_from": "2020-01-01", "valid_to": "2030-01-01"}]}},
    run("consolidate_v1", {"group": "US", "period": "2025-02", "currency": "USD", "books": {"US": US, "UK": UK}}, ok=True,
        summary={"method_UK": "full", "nci_equity": "338.00 USD", "identity_ok": True}),
], model="ledger")
case("consolidation.cycle", "Ownership cycles are errors (spec 12 §1).", [
    {"verb": "data", "args": {"kind": "ownership", "edges": [
        {"parent": "US", "child": "UK", "economic": "0.6", "valid_from": "2020-01-01", "valid_to": "2030-01-01"},
        {"parent": "UK", "child": "US", "economic": "0.1", "valid_from": "2020-01-01", "valid_to": "2030-01-01"}]}},
    run("consolidate_v1", {"group": "US", "period": "2025-02", "currency": "USD", "books": {"US": US, "UK": UK}}, ok=False, code="FTERN_CYCLE"),
], model="ledger")

# ---------- three-statement plan ----------
ts = []
for v in ["Fcst"]:
    ts += [write(v, "SeatPrice", {"Product": "Core"}, "10"), write(v, "SeatPrice", {"Product": "Pro"}, "25"),
           write(v, "MonthlyCost", {"Department": "Sales"}, "1000"), write(v, "MonthlyCost", {"Department": "RnD"}, "1200")]
    for i in range(4, 13):
        m = f"2026-{i:02d}"
        ts += [write(v, "Seats", {"Product": "Core", "Time": m}, str(100 + 10 * i)), write(v, "Seats", {"Product": "Pro", "Time": m}, "40"),
               write(v, "Heads", {"Department": "Sales", "Time": m}, "1"), write(v, "Heads", {"Department": "RnD", "Time": m}, "1")]
    ts.append(write(v, "Capex", {"Time": "2026-06"}, "3600.00"))
ts.insert(0, {"verb": "post", "args": {"entries": [je("mgmt", "US", "2026-01", "USD", [dr("1000", "10000.00"), cr("3000", "10000.00")])]}})
ts += [
    run("plan_postings_v1", {"version": "Fcst", "book": "mgmt"}, ok=True, summary={"identity_ok": True}),
    run("balance_sheet_v1", {"book": "mgmt", "period": "2026-12", "version": "Fcst"}, ok=True, summary={"identity_ok": True}),
    # Cash-flow rows carry the statement columns (10 §2): the computed totals are subtotals.
    run("cash_flow_indirect_v1", {"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Fcst", "strict": True}, ok=True, summary={"identity_ok": True},
        at=[["/detail/columns", ["line", "amount", "subtotal", "format"]],
            ["/detail/first_page/3/0", "CashFromOperations"], ["/detail/first_page/3/2", True],
            ["/detail/first_page/6/0", "NetChangeInCash"], ["/detail/first_page/6/2", True],
            ["/detail/first_page/0/2", False]]),
    run("cash_forecast_v1", {"book": "mgmt", "from": "2026-04", "to": "2026-12", "version": "Fcst"}, ok=True, summary={"identity_ok": True}),
    # A trial balance reads a plan version's scope when given one (spec 08 §4). Plan revenue,
    # April to December: Core Σ(100 + 10i, i = 4..12) = 1620 seats × 10 = 16200, Pro
    # 40 × 9 × 25 = 9000, so 4000 is credited 25200.00. Accounts with activity, by key: 1000,
    # 1100, 1500, 1510, 2100, 3000, 4000 (row 6), 5000, 5100. Without a version, the trial
    # balance is the actual ledger: the opening entry's 1000 and 3000 only.
    run("trial_balance_v1", {"book": "mgmt", "period": "2026-12", "version": "Fcst"}, ok=True, summary={"identity_ok": True},
        at=[["/detail/first_page/6/0", "4000"], ["/detail/first_page/6/4", "25200.00 USD"]]),
    run("trial_balance_v1", {"book": "mgmt", "period": "2026-12"}, ok=True,
        at=[["/detail/first_page/1/0", "3000"], ["/detail/first_page/1/4", "10000.00 USD"]]),
    # Each statement row says how it is shown (spec 10 §2): `amount` for a line in the book
    # currency, a metric's declared format (`metric EbitdaMargin ... format percent`, the sixth
    # line of the model's IncomeStatement), so a presentation layer never guesses from names.
    run("income_statement_v1", {"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Fcst"}, ok=True, summary={"identity_ok": True},
        at=[["/detail/columns", ["line", "amount", "subtotal", "format"]], ["/detail/first_page/0/3", "amount"],
            ["/detail/first_page/2/0", "EBITDA"], ["/detail/first_page/2/2", True],
            ["/detail/first_page/5/0", "EbitdaMargin"], ["/detail/first_page/5/3", "percent"]]),
]
case("statements.three_statement_plan", "Plan postings make the plan balance sheet balance by construction (spec 10 §4).", ts, model="example:three_statement")

# ---------- people and debt ----------
case("planning.headcount_debt", "Roster identities; straight-line debt repays to zero (spec 09 §5.1, §8).", [
    run("headcount_v1", {"currency": "USD", "from": "2026-01", "to": "2026-03", "employees": [
        {"id": "e1", "department": "Sales", "start": "2024-01-01", "annual_salary": "120000"},
        {"id": "e2", "department": "Sales", "start": "2026-01-15", "end": "2026-03-01", "annual_salary": "90000"}]}, ok=True, summary={"identity_ok": True},
        at=[["/detail/first_page/0/3", 1], ["/detail/first_page/1/4", 1]]),
    run("debt_schedule_v1", {"currency": "USD", "from": "2026-01", "to": "2026-12", "instrument": {"principal": "1200.00", "rate": "0.12", "day_count": "30/360", "amortization": "straight", "maturity": "2026-12"}},
        ok=True, summary={"closing_principal": "0.00 USD"}),
], model="basic")

# ---------- schedules (spec 08 §8) ----------
# Prepaid 1200.00 over 2025 by days at cents: floors are 101.91 (31-day months), 92.05 (Feb)
# and 98.63 (30-day months), 1199.94 in all; the six spare cents go to the largest remainders,
# the seven 31-day months (.007808 each), ties to the first: Jan, Mar, May, Jul, Aug, Oct.
SCHED_LEDGER = LEDGER.replace('  member "1500"', '  member "1300" name "Prepaid"           { type: asset, cf_class: operating }\n  member "2100" name "Accrued"           { type: liability, cf_class: operating }\n  member "5300" name "Insurance"         { type: expense }\n  member "1500"', 1)
prepaid = [{"id": "ins", "amount": "1200.00", "currency": "USD", "start": "2025-01-01", "end": "2026-01-01", "expense_account": "5300", "prepaid_account": "1300"}]
accrual = [{"id": "bonus", "amount": "500.00", "currency": "USD", "period": "2025-03", "expense_account": "5000", "accrual_account": "2100"}]
assets = [
    {"id": "laptops", "cost": "3600.00", "currency": "USD", "start": "2025-01-20", "life_periods": 36, "convention": "half_month", "expense_account": "5100", "accumulated_account": "1510"},
    {"id": "server", "cost": "1000.00", "currency": "USD", "start": "2025-01-05", "life_periods": 4, "method": "declining", "expense_account": "5100", "accumulated_account": "1510"},
]
def sched(kind, period, items, post=False, **expect):
    return run("schedule_v1", {"book": US, "entity": "US", "period": period, "kind": kind, "items": items, "post": post}, **expect)
case("ledger.schedules", "Prepaid by days, reversing accruals, depreciation conventions; exact and never twice (spec 08 §8).", [
    sched("prepaid", "2025-02", prepaid, ok=True, at=[["/detail/first_page/0/1", "92.05 USD"], ["/detail/first_page/0/2", "193.97 USD"]]),
    sched("prepaid", "2025-12", prepaid, ok=True, at=[["/detail/first_page/0/1", "101.91 USD"], ["/detail/first_page/0/2", "1200.00 USD"], ["/detail/first_page/0/3", "1200.00 USD"]]),
    sched("prepaid", "2025-01", prepaid, post=True, ok=True, summary={"entries": 1}),
    sched("prepaid", "2025-01", prepaid, ok=True, summary={"entries": 0, "skipped": "ins"}),
    sched("accrual_reversing", "2025-04", accrual, ok=True, summary={"entries": 0, "unposted_accruals": "bonus"}),
    sched("accrual_reversing", "2025-03", accrual, post=True, ok=True, summary={"entries": 1}),
    sched("accrual_reversing", "2025-04", accrual, post=True, ok=True, summary={"entries": 1}, at=[["/detail/first_page/0/1", "-500.00 USD"]]),
    # Through April: insurance 101.92 dr, prepaid 101.92 cr; the bonus and its reversal net to 0.
    run("trial_balance_v1", {"book": US, "entity": "US", "period": "2025-04"}, ok=True, summary={"total_debit": "101.92 USD", "total_credit": "101.92 USD", "identity_ok": True}),
    # Laptops are in service on the 20th: half-month starts in February at 3600/36 = 100.00.
    # The server is double-declining over 4 months: 500, 250, 125, then the remaining 125.
    sched("depreciation", "2025-01", assets, ok=True, summary={"entries": 1}, at=[["/detail/first_page/0/0", "server"], ["/detail/first_page/0/1", "500.00 USD"]]),
    sched("depreciation", "2025-03", assets, ok=True, summary={"entries": 2}, at=[["/detail/first_page/0/1", "100.00 USD"], ["/detail/first_page/0/2", "200.00 USD"], ["/detail/first_page/1/1", "125.00 USD"], ["/detail/first_page/1/2", "875.00 USD"]]),
    sched("depreciation", "2025-04", assets, ok=True, at=[["/detail/first_page/1/1", "125.00 USD"], ["/detail/first_page/1/2", "1000.00 USD"]]),
    sched("depreciation", "2025-03", [assets[0], dict(assets[1], id="laptops")], ok=False, code="FTERN_GRAIN"),
    sched("deferred_revenue", "2025-03", prepaid, ok=False, code="FTERN_TYPE"),
], model_src=SCHED_LEDGER)

# ---------- working-capital drivers (spec 10 §5) ----------
# Sales 3100.00, 2800.00, 3100.00 in Jan–Mar 2026; DSO 45 days; opening AR 600.00.
#   AR Jan = 3100 + 600 × 14/45 = 3286.67;  collections = 600 + 3100 − 3286.67 = 413.33
#   AR Feb = 2800 + 3100 × 17/31 = 4500.00; collections = 3286.67 + 2800 − 4500 = 1586.67
#   AR Mar = 3100 + 2800 × 14/28 = 4500.00; collections = 4500 + 3100 − 4500 = 3100.00
#   Inventory with the same numbers: purchases Jan = 3286.67 − 600 + 3100 = 5786.67.
#   Bookings of 1200.00 billed quarterly over 12 months: 300.00 in Jan and Apr, 100.00 of
#   revenue a month, deferred 200.00 at Jan and again at Apr.
WC = BASIC + """input Sales: money<USD> over [Time] default 0 USD
input Bookings: money<USD> over [Time] default 0 USD
measure Collections: money<USD> over [Time] = collections_dso(Sales, 45, 600.00 USD)
measure ARClosing = collections_dso(Sales, 45, 600.00 USD, output: closing)
measure Purchases: money<USD> over [Time] = inventory_dio(Sales, 45, 600.00 USD)
measure Billings: money<USD> over [Time] = deferred_billing(Bookings, quarterly, 12)
measure Recognized = deferred_billing(Bookings, quarterly, 12, output: revenue)
measure Deferred = deferred_billing(Bookings, quarterly, 12, output: closing)
check ArRoll: ARClosing = prev(ARClosing, default: 600.00 USD) + Sales - Collections
"""
WQ = "/detail/first_page/"
case("statements.working_capital", "DSO/DIO/billing drivers roll forward exactly (spec 10 §5).", [
    write("Budget", "Sales", {"Time": "2026-01"}, "3100.00"),
    write("Budget", "Sales", {"Time": "2026-02"}, "2800.00"),
    write("Budget", "Sales", {"Time": "2026-03"}, "3100.00"),
    write("Budget", "Bookings", {"Time": "2026-01"}, "1200.00"),
    q("query Collections, ARClosing, Purchases by Time where Time in (@2026-01, @2026-02, @2026-03)", ["Budget"], ok=True,
      at=[[WQ+"0/Collections", "413.33 USD"], [WQ+"1/Collections", "1586.67 USD"], [WQ+"2/Collections", "3100.00 USD"],
          [WQ+"0/ARClosing", "3286.67 USD"], [WQ+"1/ARClosing", "4500.00 USD"], [WQ+"2/ARClosing", "4500.00 USD"],
          [WQ+"0/Purchases", "5786.67 USD"]]),
    q("query Collections where Time = @FY26.Q1", ["Budget"], ok=True, at=[[WQ+"0/Collections", "5100.00 USD"]]),
    q("query Billings, Recognized, Deferred by Time where Time in (@2026-01, @2026-04)", ["Budget"], ok=True,
      at=[[WQ+"0/Billings", "300.00 USD"], [WQ+"0/Recognized", "100.00 USD"], [WQ+"0/Deferred", "200.00 USD"],
          [WQ+"1/Billings", "300.00 USD"], [WQ+"1/Deferred", "200.00 USD"]]),
], model_src=WC)
case("lang.wc_needs_flow", "Working-capital drivers take a flow over Time, not a price (spec 10 §5).", [],
     model_src=BASIC + "measure Bad = collections_dso(Price, 30, 0 USD)\n", expect_model_error="FTERN_TYPE")

# ---------- as_recorded (spec 07 §3.3, 05 §11) ----------
# Wall-clock instants are not reproducible, so the corpus pins the two ends: the far future
# is the current state, and an instant before the model was loaded has no model.
case("storage.as_recorded", "Queries read the workspace as recorded at an instant, read-only (spec 07 §3.3).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    q('query Units where Product = Product.Widget and Time = @2026-01 as_recorded "9999-12-31T23:59:59Z"', ["Budget"], ok=True,
      at=[["/detail/first_page/0/Units", "100 seat"], ["/cite/as_recorded", "9999-12-31T23:59:59.000000Z"]]),
    q('query Units where Product = Product.Widget and Time = @2026-01 as_recorded "2000-01-01"', ["Budget"], ok=False, code="FTERN_NAME"),
    q('query Units as_recorded "last tuesday"', ["Budget"], ok=False, code="FTERN_PARSE"),
], model="basic")

# Re-applying the loaded model stores its sources once (spec 07: one source_file row per
# model_hash and path), so the scratch copy model_check evaluates still compiles and
# model_apply accepts it. It used to read every declaration twice (FTERN_NAME).
# BASIC without its required input (left blank, it fails model_check's evaluation by design),
# plus a fn: the declarations the duplicate was first seen on.
REAPPLY = BASIC.replace("input Required: number over [Product] required\nmeasure UsesRequired: number over [Product] = Required * 2\n", "") \
    + "fn double(a: number) -> number = a * 2\n"
assert "Required" not in REAPPLY
_SAME = [{"path": "model.tern", "content": REAPPLY}]
case("storage.reapply_same_model", "Re-applying the loaded model keeps one copy of its sources (spec 07).", [
    {"verb": "model_check", "args": {"files": _SAME}, "expect": {"ok": True, "at": [["/summary/evaluates", True], ["/summary/changed", 0]]}},
    {"verb": "model_apply", "args": {"files": _SAME}, "expect": {"ok": True}},
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    q("query Units where Product = Product.Widget and Time = @2026-01", ["Budget"], ok=True, at=[["/detail/first_page/0/Units", "100 seat"]]),
], model_src=REAPPLY)

# A scenario takes its parent's horizon: Upside (parent Budget, FY26) spreads 100.00 over the
# 12 months of FY26, so January is 8.34 (as for Budget), not 100.00 / 24 months.
case("eval.scenario_horizon", "A scenario without its own horizon takes its parent's (spec 04 §5).", [
    write("Budget", "Annual", {"Department": "RnD"}, "100.00"),
    q("query Seasonal where Department = Department.RnD and Time = @2026-01", ["Upside"], ok=True, at=[["/detail/first_page/0/Seasonal", "8.34 USD"]]),
    q("query Seasonal where Department = Department.RnD and Time = @2027-01", ["Upside"], ok=True, at=[["/detail/rows", 0]]),
], model="basic")

# explain shows values typed like a query (spec 13 §2.1): Revenue at Widget, Jan is
# 100 seat × 10 USD/seat × (1 − 0.00) = 1000.00 USD (scale 2 from the 0% discount).
case("eval.explain_typed_values", "explain shows each value with its currency and unit (spec 13 §2.1).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    {"verb": "explain", "args": {"measure": "Revenue", "version": "Budget", "cell": {"Product": "Widget", "Time": "2026-01"}},
     "expect": {"ok": True, "at": [["/summary/value", "1000.00 USD"], ["/tree/children/0/node", "Units"], ["/tree/children/0/value", "100 seat"],
                                   ["/tree/children/1/node", "Price"], ["/tree/children/1/value", "10 USD/seat"]]}},
], model="basic")
# An error in a query is located in the query text: line 1, column 15 is the `-`. It names no
# model file (it used to name the first one).
case("lang.query_error_location", "A query error is located in the query, not in a model file (spec 05 §11).", [
    q("query Revenue - Seasonal", ["Budget"], ok=False, code="FTERN_REPLICATE", at=[["/error/at", {"line": 1, "col": 15}]]),
], model="basic")

# ---------- user functions (spec 05 §4.9) ----------
case("lang.fn_recursion", "User functions may not recurse (spec 05 §4.9).", [],
     model_src=BASIC + "fn f(a: number) -> number = g(a)\nfn g(a: number) -> number = f(a)\n", expect_model_error="FTERN_CYCLE")
case("lang.fn_sees_only_parameters", "A function body may not read a measure (spec 05 §4.9).", [],
     model_src=BASIC + "fn peek(a: number) -> number = a + Required\n", expect_model_error="FTERN_NAME")
case("lang.fn_builtin_name", "Built-in names are reserved (spec 05 §4.9).", [],
     model_src=BASIC + "fn sum(a: number) -> number = a\n", expect_model_error="FTERN_NAME")
# Call by name: lagged(Revenue) at Feb is Jan's revenue, 100 × 10.00 × (1 − 0) = 1000.00.
case("eval.fn_call_by_name", "prev() inside a function reads its argument a period earlier (spec 05 §4.9).", [
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-02"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-02"}, "12"),
    q("query Revenue, LagRev by Time where Product = Product.Widget and Time in (@2026-01, @2026-02)", ["Budget"], ok=True,
      at=[["/detail/first_page/1/Revenue", "1200.00 USD"], ["/detail/first_page/1/LagRev", "1000.00 USD"], ["/detail/first_page/0/LagRev", "1000.00 USD"]]),
], model_src=BASIC + "fn lagged(a: money<C>) -> money<C> = prev(a, default: a)\nmeasure LagRev = lagged(Revenue)\n")
TWICE = "fn twice(x: money<C>) -> money<C> = x + x"
case("eval.function_library", "Agents define workspace functions after a check; queries use them (spec 05 §4.9).", [
    {"verb": "function", "args": {"action": "define", "source": TWICE}, "expect": {"ok": False, "code": "FTERN_GUARD"}},
    {"verb": "function", "args": {"action": "check", "source": "fn bad(x: number) -> number = x + Revenue"}, "expect": {"ok": False, "code": "FTERN_NAME"}},
    {"verb": "function", "args": {"action": "check", "source": TWICE}, "expect": {"ok": True, "summary": {"name": "twice", "signature": "twice(x: money<C>) -> money<C>"}}},
    {"verb": "function", "args": {"action": "define", "source": TWICE}, "expect": {"ok": True, "summary": {"defined": "twice"}}},
    {"verb": "function", "args": {"action": "test", "call": "twice(21.50 USD)"}, "expect": {"ok": True, "at": [["/rows/0/result", "43.00 USD"]]}},
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    write("Budget", "Price", {"Product": "Widget", "Time": "2026-01"}, "10"),
    q("query twice(Revenue) as R2 where Product = Product.Widget and Time = @2026-01", ["Budget"], ok=True, at=[["/detail/first_page/0/R2", "2000.00 USD"]]),
    {"verb": "function", "args": {"action": "remove", "name": "twice"}, "expect": {"ok": True}},
    q("query twice(Revenue) as R2 where Time = @2026-01", ["Budget"], ok=False, code="FTERN_NAME"),
], model="basic")

# ---------- head, batch write and optimistic concurrency (excel_addin_spec §5) ----------
case("planning.head", "head returns current audit sequence number and advances on writes (excel_addin_spec §5).", [
    {"verb": "head", "args": {}, "expect": {"ok": True, "at": [["/seq", 1]]}},
    write("Budget", "Units", {"Product": "Widget", "Time": "2026-01"}, "100"),
    {"verb": "head", "args": {}, "expect": {"ok": True, "at": [["/seq", 2]]}},
], model="basic")
case("planning.write_batch_atomic", "Batch write commits all or none in one audit event (excel_addin_spec §5).", [
    {"verb": "write", "args": {"cells": [
        {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "100"},
        {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-02"}, "value": "200"},
    ]}, "expect": {"ok": True, "summary": {"changed_cells": 2, "committed": True, "seq": 2}}},
    {"verb": "write", "args": {"cells": [
        {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "999"},
        {"version": "Budget", "input": "Units", "cell": {"Product": "NoSuchProduct", "Time": "2026-01"}, "value": "1"},
    ]}, "expect": {"ok": False, "code": "FTERN_DOMAIN"}},
    q("query Units where Product = Product.Widget and Time = @2026-01", ["Budget"], ok=True, at=[["/detail/first_page/0/Units", "100 seat"]]),
], model="basic")
case("planning.write_conflict", "if_seq rejects stale writes on the same input/version with FTERN_CONFLICT (excel_addin_spec §5).", [
    {"verb": "write", "args": {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "100", "if_seq": 1},
     "expect": {"ok": True, "summary": {"committed": True, "seq": 2}}},
    {"verb": "write", "args": {"version": "Budget", "input": "Units", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "150", "if_seq": 1},
     "expect": {"ok": False, "code": "FTERN_CONFLICT"}},
    {"verb": "write", "args": {"version": "Budget", "input": "Price", "cell": {"Product": "Widget", "Time": "2026-01"}, "value": "10", "if_seq": 1},
     "expect": {"ok": True, "summary": {"committed": True, "seq": 3}}},
], model="basic")

# ---------- UI view specs and read verbs (ui_components_spec §3, §4.2, §10) ----------
SAAS_VALID_VIEW = {
    "ftern_view": "1",
    "title": "SaaS Revenue Review",
    "params": [
        {"name": "version", "kind": "version", "default": "Budget"},
        {"name": "periods", "kind": "period_range", "default": ["2026-01", "2026-03"]},
        {"name": "product", "kind": "member", "dimension": "Product", "default": "Core"},
    ],
    "layout": [
        ["kpi_rev"],
        ["grid"],
        ["edit_seats"],
        ["stamp"],
    ],
    "components": {
        "kpi_rev": {
            "type": "kpi",
            "title": "Q1 Revenue",
            "bind": {"verb": "query", "args": {"query": "query Revenue where Time = $periods and Product = $product", "versions": ["$version"]}},
        },
        "grid": {
            "type": "query_grid",
            "title": "Revenue by Product",
            "drill": True,
            "bind": {"verb": "query", "args": {"query": "query Revenue by Product, Time where Time = $periods", "versions": ["$version"]}},
        },
        "edit_seats": {
            "type": "input_grid",
            "title": "Plan Seats",
            "hold": True,
            "bind": {"verb": "write", "args": {"version": "$version", "input": "Seats", "preview": ["Revenue"]}},
        },
        "stamp": {"type": "stamp"},
    },
}

case("ui.view_valid_saas", "Valid display + write view spec passes view_check and resolves bindings on saas template (ui_components_spec §3.1, §10).", [
    {"verb": "view_check", "args": {"spec": SAAS_VALID_VIEW}, "expect": {
        "ok": True,
        "summary": {"valid": True, "errors": 0, "warnings": 0, "components": 4},
        "at": [
            ["/resolved/kpi_rev/verb", "query"],
            ["/resolved/kpi_rev/args/versions/0", "Budget"],
            ["/resolved/edit_seats/verb", "write"],
            ["/resolved/edit_seats/read_only", False],
        ],
    }},
    {"verb": "view", "args": {"spec": SAAS_VALID_VIEW}, "expect": {
        "ok": True,
        "summary": {"valid": True, "errors": 0},
        "at": [["/ui/resourceUri", "ui://ftern/view"]],
    }},
], model="example:saas")

case("ui.view_invalid_saas", "Invalid view specs report exact FTERN_* diagnostics (ui_components_spec §3.1, §8, §10).", [
    # Non-bindable verb `sql` -> FTERN_GUARD
    {"verb": "view_check", "args": {"spec": {
        "ftern_view": "1", "title": "Bad SQL", "layout": [["g"]],
        "components": {"g": {"type": "query_grid", "bind": {"verb": "sql", "args": {"sql": "SELECT 1"}}}},
    }}, "expect": {"ok": True, "summary": {"valid": False}, "at": [["/diagnostics/0/code", "FTERN_GUARD"]]}},
    # Display component trying to bind `write` -> FTERN_GUARD
    {"verb": "view_check", "args": {"spec": {
        "ftern_view": "1", "title": "Bad Display Write", "layout": [["g"]],
        "components": {"g": {"type": "kpi", "bind": {"verb": "write", "args": {"version": "Budget", "input": "Seats"}}}},
    }}, "expect": {"ok": True, "summary": {"valid": False}, "at": [["/diagnostics/0/code", "FTERN_GUARD"]]}},
    # Write component bound to non-input measure `Revenue` -> FTERN_TYPE
    {"verb": "view_check", "args": {"spec": {
        "ftern_view": "1", "title": "Non-input Write", "layout": [["g"]],
        "components": {"g": {"type": "input_grid", "bind": {"verb": "write", "args": {"version": "Budget", "input": "Revenue"}}}},
    }}, "expect": {"ok": True, "summary": {"valid": False}, "at": [["/diagnostics/0/code", "FTERN_TYPE"]]}},
    # Pre-filled value in write binding -> FTERN_GUARD (view spec cannot commit or pre-fill)
    {"verb": "view_check", "args": {"spec": {
        "ftern_view": "1", "title": "Auto Write", "layout": [["g"]],
        "components": {"g": {"type": "driver", "bind": {"verb": "write", "args": {"version": "Budget", "input": "Seats", "value": "999"}}}},
    }}, "expect": {"ok": True, "summary": {"valid": False}, "at": [["/diagnostics/0/code", "FTERN_GUARD"]]}},
    # Unknown field & script field -> FTERN_GUARD / FTERN_TYPE
    {"verb": "view_check", "args": {"spec": {
        "ftern_view": "1", "title": "Script", "script": "alert(1)", "layout": [["s"]],
        "components": {"s": {"type": "stamp"}},
    }}, "expect": {"ok": True, "summary": {"valid": False}, "at": [["/diagnostics/0/code", "FTERN_GUARD"]]}},
    # Unknown measure -> FTERN_NAME
    {"verb": "view_check", "args": {"spec": {
        "ftern_view": "1", "title": "Unknown Measure", "layout": [["g"]],
        "components": {"g": {"type": "query_grid", "bind": {"verb": "query", "args": {"query": "query NoSuchMeasure", "versions": ["Budget"]}}}},
    }}, "expect": {"ok": True, "summary": {"valid": False}, "at": [["/diagnostics/0/code", "FTERN_NAME"]]}},
    # `view` tool refuses an invalid spec with ok=False and the primary FTERN_* code
    {"verb": "view", "args": {"spec": {
        "ftern_view": "1", "title": "Bad", "layout": [["g"]],
        "components": {"g": {"type": "query_grid", "bind": {"verb": "sql", "args": {"sql": "SELECT 1"}}}},
    }}, "expect": {"ok": False, "code": "FTERN_GUARD"}},
], model="example:saas")

case("ui.read_verbs", "runs, periods and audit typed read verbs return summary-first paged results (ui_components_spec §4.2).", [
    {"verb": "run", "args": {"operator": "plan_postings_v1", "args": {"version": "Budget", "book": "mgmt"}}, "expect": {"ok": True}},
    {"verb": "runs", "args": {"rule": "plan_postings_v1", "limit": 10}, "expect": {
        "ok": True,
        "summary": {"total": 1, "returned": 1},
        "at": [["/runs/0/rule", "plan_postings_v1"]],
    }},
    {"verb": "data", "args": {"kind": "period_status", "book": "mgmt", "period": "2026-01", "status": "soft_closed"}, "expect": {"ok": True}},
    {"verb": "periods", "args": {"book": "mgmt", "limit": 1}, "expect": {
        "ok": True,
        "summary": {"returned": 1},
        "at": [["/periods/0/key", "2026-01"], ["/periods/0/books/mgmt/status", "soft_closed"]],
    }},
    {"verb": "audit", "args": {"limit": 10}, "expect": {
        "ok": True,
        "summary": {"verified": True},
    }},
], model="example:saas")

def main():
    shutil.rmtree(ROOT, ignore_errors=True)
    shutil.rmtree(MODELS, ignore_errors=True)
    for name, src in [("basic", BASIC), ("ledger", LEDGER)]:
        os.makedirs(os.path.join(MODELS, name))
        open(os.path.join(MODELS, name, "model.tern"), "w").write(src)
    for cid, c in CASES.items():
        d = os.path.join(ROOT, *cid.split("."))
        os.makedirs(d)
        lines = [f'id = "{cid}"', 'spec = "0.3"', f'description = {json.dumps(c["desc"])}']
        if c["model"]:
            m = c["model"]
            target = os.path.join(os.path.dirname(os.path.dirname(ROOT)), "examples", m[len("example:"):]) if m.startswith("example:") else os.path.join(MODELS, m)
            rel = os.path.relpath(target, d)
            lines.append(f'model = "{rel}"')
        if c["model_src"]:
            os.makedirs(os.path.join(d, "model"))
            open(os.path.join(d, "model", "model.tern"), "w").write(c["model_src"])
        if c["expect_model_error"]:
            lines.append(f'expect_model_error = "{c["expect_model_error"]}"')
        open(os.path.join(d, "case.toml"), "w").write("\n".join(lines) + "\n")
        with open(os.path.join(d, "actions.jsonl"), "w") as f:
            for a in c["actions"]:
                f.write(json.dumps(a) + "\n")
    print(f"wrote {len(CASES)} cases")

if __name__ == "__main__":
    main()

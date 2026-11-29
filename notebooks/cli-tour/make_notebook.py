"""Writes notebooks/ftern_cli_demo.ipynb: from a public company's 10-K to a three-statement plan."""
import json, sys

cells = []
def md(s): cells.append({"cell_type": "markdown", "metadata": {}, "source": s.strip("\n")})
def code(s): cells.append({"cell_type": "code", "metadata": {}, "execution_count": None, "outputs": [], "source": s.strip("\n")})

md(r"""
# From a 10-K to a plan with ftern

This notebook starts from a public company's reported financials and builds a working
financial model with the `ftern` command line. The company is **Apple Inc.**, using its
FY2026 Form 10-K, period ended 26 September 2026. It covers:

1. **Data:** read Apple's FY2026 numbers from SEC EDGAR (XBRL) and check that they tie.
2. **Model:** write a driver model in Tern from scratch, and let the checker catch mistakes.
3. **Actuals:** load the FY2026 trial balance and reproduce the 10-K income statement and balance sheet.
4. **Calibration:** set the FY2027 drivers from the 10-K, with exact decimals.
5. **Plan:** produce a three-statement FY2027 plan, monthly, where every operator proves its identity.
6. **Scenarios:** run a downside case, explain the variance, and bridge with a waterfall.
7. **Functions:** define company KPIs as functions, including in a library agents can extend.
8. **Excel:** export statements and input templates, and import them back.
9. **Controls:** lock a version, travel in time, verify the audit chain, run guarded SQL.
10. **Agents and code:** use the same workspace over MCP, HTTP and the Python API.
11. **Any sector:** run eight industry templates through the same chain.

> **Data and assumptions.** Actuals come from Apple's SEC filings through EDGAR's public
> XBRL API. The plan's assumptions (growth, ratios, days) are illustrative calibrations,
> **not a forecast and not investment advice**. A monthly calendar approximates Apple's
> 52/53-week fiscal year.

**Prerequisite:** run `cargo build --release -p ftern-cli` once in the repository root.
""")

code(r"""
import json, os, pathlib, shutil, subprocess, tempfile, time, datetime, urllib.request
from decimal import Decimal as D, ROUND_HALF_EVEN

REPO = pathlib.Path.cwd().resolve()
while not (REPO / "Cargo.toml").exists() and REPO != REPO.parent:
    REPO = REPO.parent
BIN = next((p for p in [REPO / "target/release/ftern", REPO / "target/debug/ftern"] if p.exists()), None)
assert BIN, "build the CLI first: cargo build --release -p ftern-cli"
WORK = pathlib.Path(tempfile.mkdtemp(prefix="ftern-apple-"))
WS = "apple.ftern"

def ftern(*args, ws=True, check=True, input=None, show=True, quiet=False):
    # Run `ftern [--ws apple.ftern] args...` in the scratch directory and show what it prints.
    cmd = [str(BIN)] + (["--ws", WS] if ws else []) + [str(a) for a in args]
    r = subprocess.run(cmd, cwd=WORK, capture_output=True, text=True, input=input)
    if show:
        shown = " ".join(a if len(a) < 90 else a[:87] + "..." for a in cmd[1:])
        print("$ ftern " + shown)
        if not quiet:
            if r.stdout: print(r.stdout.rstrip())
            if r.stderr: print(r.stderr.rstrip())
        print(f"[exit {r.returncode}]")
    if check and r.returncode != 0:
        raise RuntimeError(f"ftern exited {r.returncode}: {r.stderr[-400:]}")
    return r

def run(op, **args):
    # An operator run as a parsed JSON envelope.
    r = ftern("--json", "run", op, "--args", json.dumps(args), show=False, check=False)
    return json.loads(r.stdout or r.stderr)

def bn(x):
    # USD → $bn text for reading (the engine keeps every digit). Ratios print as percents.
    if isinstance(x, str) and not x.endswith("USD"):
        return f"{(D(x) * 100).quantize(D('0.1'), ROUND_HALF_EVEN)}%"
    v = D(str(x).split()[0]) if not isinstance(x, D) else x
    return f"${(v / D(10**9)).quantize(D('0.1'), ROUND_HALF_EVEN):,}bn"

print("binary: ", BIN.relative_to(REPO))
ftern("--version", ws=False);
""")

md(r"""
## 1. The company's numbers

`notebooks/cli-tour/data/apple_fy2026_10k.json` is a snapshot of the FY2026 values from EDGAR's XBRL
company facts, with their concept names and accession numbers. The next cell refreshes it
live from EDGAR when `SEC_USER_AGENT` is set. SEC asks automated clients to identify
themselves, so copy `.env.example` to `.env` (gitignored) and put your app name and email
there. Without it, the bundled snapshot is used.
""")
code(r"""
# Local settings from the repository's .env (gitignored): `SEC_USER_AGENT="<app> <email>"`.
# Values already in the environment win. The value is never printed.
env_file = REPO / ".env"
if env_file.exists():
    for line in env_file.read_text().splitlines():
        key, sep, val = line.strip().partition("=")
        if sep and not key.startswith("#"):
            os.environ.setdefault(key.strip(), val.strip().strip('"').strip("'"))
SNAP = REPO / "notebooks/cli-tour/data/apple_fy2026_10k.json"
snap = json.loads(SNAP.read_text())
if os.environ.get("SEC_USER_AGENT"):
    # Live refresh from EDGAR (public data; your User-Agent identifies you to SEC).
    req = urllib.request.Request(f"https://data.sec.gov/api/xbrl/companyfacts/CIK{snap['cik']:010d}.json",
                                 headers={"User-Agent": os.environ["SEC_USER_AGENT"]})
    facts = json.load(urllib.request.urlopen(req, timeout=30))["facts"]["us-gaap"]
    for key, concept in snap["xbrl_concepts"].items():
        rows = [r for r in facts[concept]["units"]["USD"] if r.get("form") == "10-K" and r["end"] == snap["period_end"]]
        snap["annual"][key] = str(sorted(rows, key=lambda r: r["filed"])[-1]["val"])
    print("refreshed live from EDGAR")
else:
    print("using the bundled snapshot (set SEC_USER_AGENT in .env to refresh from EDGAR)")
a = {k: D(v) for k, v in snap["annual"].items()}
print(snap["company"], snap["fiscal_year"], "ended", snap["period_end"], "| filings:", snap["filings"])
for k in ["revenue", "cost_of_sales", "gross_profit", "research_and_development", "selling_general_admin",
          "operating_income", "other_income", "income_tax", "net_income"]:
    print(f"  {k:26} {bn(a[k]):>10}")
print("  revenue by quarter:", {q: bn(D(v['value'])) for q, v in snap["revenue_by_quarter"].items()})
""")
code(r"""
# The reported numbers tie, exactly, before we model anything.
checks = {
    "gross profit = revenue - cost of sales": a["gross_profit"] == a["revenue"] - a["cost_of_sales"],
    "operating income = gross profit - R&D - SG&A": a["operating_income"] == a["gross_profit"] - a["research_and_development"] - a["selling_general_admin"],
    "net income = operating + other - tax": a["net_income"] == a["operating_income"] + a["other_income"] - a["income_tax"],
    "assets = liabilities + equity": a["total_assets"] == a["total_liabilities"] + a["shareholders_equity"],
    "quarters sum to the year": sum(D(q["value"]) for q in snap["revenue_by_quarter"].values()) == a["revenue"],
}
for k, ok in checks.items(): print("OK  " if ok else "FAIL", k)
assert all(checks.values())
""")

md(r"""
## 2. Write the model

A Tern model is plain text, usually kept in git. It declares:
- a **calendar**: monthly, with Apple's October fiscal year;
- **dimensions**: the entity, and a chart of accounts with types and cash-flow classes;
- **versions**: Actual, a FY2027 Budget, and a Downside scenario that inherits from Budget;
- **inputs** (drivers) and **measures** (formulas), with currencies in their types;
- **working-capital drivers** (`collections_dso`, `inventory_dio`, `payments_dpo`);
- **post rules** that turn plan measures into balanced journal entries;
- an **income statement** layout;
- **functions** for KPIs.

`ftern init --template <sector>` writes ready-made starting points (section 11). Here we
write the model by hand.
""")
code(r"""
MODEL = WORK / "model"; MODEL.mkdir()
(MODEL / "model.tern").write_text('''# A driver model of Apple Inc., built from its FY2026 Form 10-K (SEC EDGAR XBRL data).
# Actuals: the FY2026 trial balance. Plan: FY2027, month by month, from drivers calibrated
# on the 10-K. Illustrative assumptions, not a forecast.
tern 1.0
model apple
uses pack fpa_v1

# Apple's fiscal year ends in late September; a monthly calendar approximates its 52/53-week year.
calendar Fiscal = monthly(start: 2025-10-01, end: 2027-10-01, fiscal_year_start: Oct)
time Time = Fiscal

dimension Entity { member AAPL name "Apple Inc." { currency: "USD" } }

dimension Account {
  member "1000" name "Cash"                     { type: asset, cf_class: cash, monetary: true, tags: "cash" }
  member "1100" name "Trade receivables"        { type: asset, cf_class: operating, monetary: true, tags: "ar" }
  member "1200" name "Inventories"              { type: asset, cf_class: operating, tags: "inventory" }
  member "1500" name "Property and equipment"   { type: asset, cf_class: investing }
  member "1510" name "Accumulated depreciation" { type: contra_asset, cf_class: non_cash, tags: "accumulated_depreciation" }
  member "1900" name "Other assets"             { type: asset, cf_class: investing }
  member "2000" name "Trade payables"           { type: liability, cf_class: operating, monetary: true, tags: "ap" }
  member "2900" name "Other liabilities"        { type: liability, cf_class: financing, monetary: true }
  member "3100" name "Shareholders equity"      { type: equity, cf_class: financing, tags: "retained_earnings" }
  member "3200" name "Current year earnings"    { type: equity, cf_class: financing, tags: "current_year_earnings" }
  member "4000" name "Net sales"                { type: revenue }
  member "4900" name "Other income"             { type: revenue }
  member "5000" name "Cost of sales"            { type: expense }
  member "5100" name "Research and development" { type: expense }
  member "5200" name "Selling general and administrative" { type: expense }
  member "5300" name "Depreciation and amortization" { type: expense, tags: "depreciation" }
  member "7000" name "Income taxes"             { type: expense }
}

version Actual   kind actual
version Budget   kind budget   horizon @FY27 opening Actual
version Downside kind scenario parent Budget

# Revenue: last year's quarter, spread to months, grown.
input PriorYearSales: money<USD> over [Time] default 0 USD
input SalesGrowth: number over [Time] default 0%
measure Sales: money<USD> over [Time] round 2 = PriorYearSales * (1 + SalesGrowth)

# Costs as ratios of sales (calibrated on FY2026); D&A on the property base.
input CostRatio: number over [Time] default 0%
input RdRatio: number over [Time] default 0%
input SgaRatio: number over [Time] default 0%
measure Cogs: money<USD> over [Time] round 2 = Sales * CostRatio
measure RdSpend: money<USD> over [Time] round 2 = Sales * RdRatio
measure SgaSpend: money<USD> over [Time] round 2 = Sales * SgaRatio
input PpeBase: money<USD> over [Time] default 0 USD
input DepRate: number over [Time] default 0%
input Capex: money<USD> over [Time] default 0 USD
measure DepExpense: money<USD> over [Time] round 2 = (PpeBase + cum(Capex)) * DepRate

measure OperatingIncome: money<USD> over [Time] = Sales - Cogs - RdSpend - SgaSpend - DepExpense
input NonOperating: money<USD> over [Time] default 0 USD
input TaxRate: number over [Time] default 0%
measure TaxExpense: money<USD> over [Time] round 2 = (OperatingIncome + NonOperating) * TaxRate
measure NetIncome: money<USD> over [Time] = OperatingIncome + NonOperating - TaxExpense

# Working capital: days calibrated on the FY2026 balance sheet (spec 10 §5).
input ReceivableDays: number over [Time] default 30
input InventoryDays: number over [Time] default 20
input PayableDays: number over [Time] default 120
measure Collections: money<USD> over [Time] = collections_dso(Sales, ReceivableDays, 43817000000 USD)
measure Purchases: money<USD> over [Time] = inventory_dio(Cogs, InventoryDays, 14541000000 USD)
measure SupplierPayments: money<USD> over [Time] = payments_dpo(Purchases, PayableDays, 82252000000 USD)

# Capital returns: buybacks and dividends.
input ShareholderReturns: money<USD> over [Time] default 0 USD

measure FreeCashFlow: money<USD> over [Time] = Collections - SupplierPayments - RdSpend - SgaSpend - TaxExpense + NonOperating - Capex

metric GrossMarginPct = gross_margin(Sales, Cogs + DepExpense)
metric OperatingMarginPct = margin(OperatingIncome, Sales)
metric FcfConversion = margin(FreeCashFlow, NetIncome)
check GrowthIsSane: SalesGrowth < 50%

post Sales              dr TradeReceivables             cr NetSales
post Collections        dr Cash                         cr TradeReceivables
post Purchases          dr Inventories                  cr TradePayables
post SupplierPayments   dr TradePayables                cr Cash
post Cogs               dr CostOfSales                  cr Inventories
post RdSpend            dr ResearchAndDevelopment       cr Cash
post SgaSpend           dr SellingGeneralAndAdministrative cr Cash
post Capex              dr PropertyAndEquipment         cr Cash
post DepExpense         dr DepreciationAndAmortization  cr AccumulatedDepreciation
post NonOperating       dr Cash                         cr OtherIncome
post TaxExpense         dr IncomeTaxes                  cr Cash
post ShareholderReturns dr ShareholdersEquity           cr Cash

statement IncomeStatement kind income {
  line NetSales = accounts(keys: ["4000"])
  line CostOfSales = accounts(keys: ["5000", "5300"])
  subtotal GrossMargin = NetSales - CostOfSales
  line OperatingExpenses = accounts(keys: ["5100", "5200"])
  subtotal OperatingIncome = GrossMargin - OperatingExpenses
  line OtherIncome = accounts(keys: ["4900"])
  subtotal PretaxIncome = OperatingIncome + OtherIncome
  line Taxes = accounts(keys: ["7000"])
  subtotal NetIncome = PretaxIncome - Taxes
  metric GrossMarginRate = GrossMargin / NetSales format percent
}
''')
(MODEL / "functions.tern").write_text('''# Company KPIs (pure functions: they see only their parameters).
fn gross_margin(sales: money<C>, cost: money<C>) -> number = safe_div(sales - cost, sales, else: blank)
fn margin(part: money<C>, whole: money<C>) -> number = safe_div(part, whole, else: blank)
''')
ftern("check", "model", ws=False)
ftern("fmt", "model", "--check", ws=False);
""")

md(r"""
The checker is strict on purpose. Three mistakes an analyst might make each produce a
structured error with a fix:
- summing a ratio across months;
- multiplying money by money;
- a function that peeks at a measure instead of its parameters.
""")
code(r"""
base = (MODEL / "model.tern").read_text()
for name, extra in [("sum_a_ratio", "measure Bad = sum(CostRatio over Time)\n"),
                    ("money_times_money", "measure Bad = Sales * Cogs\n"),
                    ("function_peeks", "fn sneaky(x: money<C>) -> money<C> = x + Sales\n")]:
    d = WORK / f"bad_{name}"; d.mkdir()
    (d / "model.tern").write_text(base + extra)
    shutil.copy(MODEL / "functions.tern", d)
    ftern("check", d.name, ws=False, check=False)
""")

md(r"""
## 3. Load the model and the FY2026 actuals

The 10-K's year-end balances become a trial balance. Assets are debits and liabilities are
credits. Equity is shown before FY2026 earnings, because those arrive through the P&L
accounts. The TB must balance exactly, and the loader refuses it otherwise.
""")
code(r"""
ftern("load", "model", quiet=True)
other_assets = a["total_assets"] - a["cash"] - a["receivables"] - a["inventory"] - a["ppe_net"]
other_liab = a["total_liabilities"] - a["accounts_payable"]
equity_before = a["shareholders_equity"] - a["net_income"]
tb = [("1000", a["cash"]), ("1100", a["receivables"]), ("1200", a["inventory"]), ("1500", a["ppe_net"]),
      ("1900", other_assets), ("2000", -a["accounts_payable"]), ("2900", -other_liab), ("3100", -equity_before),
      ("4000", -a["revenue"]), ("4900", -a["other_income"]), ("5000", a["cost_of_sales"]),
      ("5100", a["research_and_development"]), ("5200", a["selling_general_admin"]), ("7000", a["income_tax"])]
assert sum(v for _, v in tb) == 0
(WORK / "fy2026_tb.csv").write_text("period,account,balance\n" + "".join(f"2026-09,{k},{v}\n" for k, v in tb))
ftern("load-tb", "fy2026_tb.csv", "--book", "mgmt")
tbr = run("trial_balance_v1", book="mgmt", period="2026-09")
print("trial balance:", tbr["summary"]["total_debit"], "=", tbr["summary"]["total_credit"], "identity_ok:", tbr["summary"]["identity_ok"])
""")
code(r"""
# ftern's income statement and balance sheet reproduce the 10-K exactly.
is26 = run("income_statement_v1", book="mgmt", **{"from": "2025-10", "to": "2026-09"})
bs26 = run("balance_sheet_v1", book="mgmt", period="2026-09")
cols = is26["detail"]["columns"]
for row in is26["detail"]["first_page"]:
    print(f"  {row[0]:20} {bn(row[1]):>10}")
print("net income  ftern:", is26["summary"]["net_income"], "| 10-K:", a["net_income"], "USD")
print("total assets ftern:", bs26["summary"]["assets"], "| 10-K:", a["total_assets"], "USD")
assert D(is26["summary"]["net_income"].split()[0]) == a["net_income"]
assert D(bs26["summary"]["assets"].split()[0]) == a["total_assets"]
""")

md(r"""
## 4. Calibrate the FY2027 drivers from the 10-K

Ratios and days are computed as exact decimals, then written to the Budget version. There
are three ways to write:
- `import-inputs` from a CSV, for the monthly drivers;
- `write --mode spread`, which splits a total over months exactly (largest remainder), for
  last year's quarterly revenue, capex, other income and shareholder returns;
- `write` for a single cell.
""")
code(r"""
q6 = lambda x: x.quantize(D("0.000001"), ROUND_HALF_EVEN)
cogs_ex_da = a["cost_of_sales"] - a["depreciation_amortization"]   # D&A is planned separately
drivers = {
    "SalesGrowth":    D("0.05"),                                                    # assumption
    "CostRatio":      q6(cogs_ex_da / a["revenue"]),
    "RdRatio":        q6(a["research_and_development"] / a["revenue"]),
    "SgaRatio":       q6(a["selling_general_admin"] / a["revenue"]),
    "DepRate":        q6(a["depreciation_amortization"] / a["ppe_net"] / 12),     # monthly
    "TaxRate":        q6(a["income_tax"] / (a["operating_income"] + a["other_income"])),
    "PpeBase":        a["ppe_net"],
    "ReceivableDays": (a["receivables"] / a["revenue"] * 365).quantize(D("0.1")),
    "InventoryDays":  (a["inventory"] / cogs_ex_da * 365).quantize(D("0.1")),
    "PayableDays":    (a["accounts_payable"] / cogs_ex_da * 365).quantize(D("0.1")),
}
for k, v in drivers.items(): print(f"  {k:15} {v}")
months = [f"2026-{m:02d}" for m in (10, 11, 12)] + [f"2027-{m:02d}" for m in range(1, 10)]
for k, v in drivers.items():
    (WORK / f"{k}.csv").write_text("Time,value\n" + "".join(f"{m},{v}\n" for m in months))
    ftern("import-inputs", f"{k}.csv", "--input", k, "--version", "Budget", show=False)
print("drivers imported for", len(months), "months")
""")
code(r"""
# Last year's quarters, spread to the months of the same fiscal quarter next year.
for i, q in enumerate(["Q1", "Q2", "Q3", "Q4"], 1):
    ftern("write", "PriorYearSales", "--version", "Budget", "--cell", f"Time=@FY27.Q{i}",
          "--value", snap["revenue_by_quarter"][q]["value"], "--mode", "spread", quiet=True)
for k, total in [("Capex", a["capex"]), ("NonOperating", a["other_income"]),
                 ("ShareholderReturns", a["share_repurchases"] + a["dividends_paid"])]:
    ftern("write", k, "--version", "Budget", "--cell", "Time=@FY27", "--value", total, "--mode", "spread", quiet=True)
# Spreads are exact: the months add back to the quarter to the cent.
ftern("query", "query PriorYearSales by Time.fiscal_quarter where Time in @FY27", "--version", "Budget");
""")

md(r"""
## 5. The FY2027 plan

Start with queries and a cell explanation, then generate plan postings and run the three
statements on the Budget version. Each operator reports `identity_ok`.

The balance sheet first **refuses** to run, because FY2026's earnings have not been closed
into equity. Closing the year is part of the workflow.
""")
code(r"""
ftern("query", "query Sales, OperatingIncome, NetIncome, FreeCashFlow by Time.fiscal_quarter where Time in @FY27", "--version", "Budget")
ftern("query", "query GrossMarginPct, OperatingMarginPct, FcfConversion where Time = @FY27", "--version", "Budget");
""")
code(r"""
x = json.loads(ftern("explain", "NetIncome", "--cell", "Time=2026-12", "--version", "Budget", "--depth", "2", show=False).stdout)
def show(n, ind=0):
    print("  " * ind + f'{n["node"]:16} {n["value"]:>28}' + (f'   = {n["formula"]}' if n.get("formula") else ""))
    for c in n["children"]: show(c, ind + 1)
show(x["tree"])
""")
code(r"""
pp = run("plan_postings_v1", version="Budget", book="mgmt")
print("plan postings:", pp["summary"]["entries"], "entries, identity_ok:", pp["summary"]["identity_ok"])
bs = run("balance_sheet_v1", book="mgmt", period="2027-09", version="Budget")
print(bs["error"]["code"], "-", bs["error"]["message"][:110], "\n  fix:", bs["error"]["fix"])
""")
code(r"""
ftern("run", "close_period_v1", "--arg", "book=mgmt", "--arg", "entity=AAPL", "--arg", "period=2026-09", "--arg", "post=true", quiet=True)
results = {}
for op, args in [("income_statement_v1", {"book": "mgmt", "from": "2026-10", "to": "2027-09", "version": "Budget"}),
                 ("balance_sheet_v1", {"book": "mgmt", "period": "2027-09", "version": "Budget"}),
                 ("cash_flow_indirect_v1", {"book": "mgmt", "from": "2026-10", "to": "2027-09", "version": "Budget", "strict": True}),
                 ("cash_forecast_v1", {"book": "mgmt", "from": "2026-10", "to": "2027-09", "version": "Budget"})]:
    r = results[op] = run(op, **args)
    s = r["summary"]
    print(f"{op:22} identity_ok={s['identity_ok']}", {k: bn(v) for k, v in s.items()
          if k in ("net_income", "assets", "net_change_in_cash", "closing_cash", "minimum_cash") and isinstance(v, str)})
print("\nFY2027 income statement (Budget):")
for row in results["income_statement_v1"]["detail"]["first_page"]:
    print(f"  {row[0]:20} {bn(row[1]):>10}")
print(f"\nnet income FY2026 actual {bn(a['net_income'])} -> FY2027 budget {bn(results['income_statement_v1']['summary']['net_income'])}")
""")

md(r"""
## 6. A downside scenario

`Downside` inherits every Budget input and overrides only what we write: flat sales, and a
cost ratio 1.5 points higher. Variance explain proves the parts add to
the total, and a waterfall bridges FY2026 to the downside.
""")
code(r"""
for m in months:
    ftern("write", "SalesGrowth", "--version", "Downside", "--cell", f"Time={m}", "--value", "0", show=False)
    ftern("write", "CostRatio", "--version", "Downside", "--cell", f"Time={m}", "--value", drivers["CostRatio"] + D("0.015"), show=False)
ftern("query", "query Sales, NetIncome, FreeCashFlow where Time = @FY27", "--version", "Budget", "--version", "Downside")
v = run("variance_explain_v1", measure="NetIncome", left="Downside", right="Budget", dim="Time")
print("net income variance:", bn(v["summary"]["total_variance"]), "identity_ok:", v["summary"]["identity_ok"])
q = json.loads(ftern("query", "query NetIncome where Time = @FY27", "--version", "Downside", "--format", "json", show=False).stdout)
down_ni = D(q["detail"]["first_page"][0]["NetIncome"].split()[0])
budget_ni = D(results["income_statement_v1"]["summary"]["net_income"].split()[0])
w = run("waterfall_v1", opening=str(a["net_income"]), currency="USD",
        steps=[["growth and calibration (Budget)", str(budget_ni - a["net_income"])], ["downside", str(down_ni - budget_ni)]], close=str(down_ni))
for step in w["detail"]["first_page"]: print(f"  {step[0]:32} {bn(step[1]):>10}  running {bn(step[2]):>10}")
""")

md(r"""
## 7. Functions: KPIs as code

The model's own `functions.tern` holds pure, checked functions. The **workspace function
library** adds functions without touching the model, and agents can use it too (after a
`check`). Functions see only their parameters, never recurse, and are type-checked.
""")
code(r"""
ftern("fn", "define", "-e", "fn cash_conversion_cycle(dso: number, dio: number, dpo: number) -> number = dso + dio - dpo",
      "--description", "Days of cash tied up in working capital")
ftern("fn", "test", f"cash_conversion_cycle({drivers['ReceivableDays']}, {drivers['InventoryDays']}, {drivers['PayableDays']})")
ftern("fn", "define", "-e", "fn peek(x: money<C>) -> money<C> = x + Sales", check=False)   # refused: reads a measure
ftern("fn", "list");   # built-ins: `ftern stdlib` (or `ftern stdlib --markdown`)
""")

md(r"""
## 8. Excel

Exports hold values, not formulas, with a header block that traces back to the workspace.
Exact decimals are kept in a hidden sheet. An input template round-trips without a mapping
file, while any other sheet or CSV imports through a TOML mapping. Imports are all or
nothing.
""")
code(r"""
ftern("export", "statement", "income_statement_v1", "--args",
      json.dumps({"book": "mgmt", "from": "2026-10", "to": "2027-09", "version": "Budget"}), "--to", "apple_fy27_is.xlsx")
ftern("export", "query", "query Sales, NetIncome, FreeCashFlow by Time where Time in @FY27", "--version", "Budget", "--version", "Downside", "--to", "apple_plan.xlsx")
ftern("export", "template", "SalesGrowth", "--version", "Downside", "--to", "growth_template.xlsx")
ftern("import", "growth_template.xlsx")   # edited or not, it imports back unambiguously
# A CSV with a mapping: stress Q4 growth in Downside.
(WORK / "stress.csv").write_text("Month,Growth\n2027-07,-0.05\n2027-08,-0.05\n2027-09,-0.05\n")
(WORK / "stress.toml").write_text('kind = "input"\ninput = "SalesGrowth"\nversion = "Downside"\nvalue = "Growth"\n[dims]\nTime = "Month"\n')
ftern("import", "stress.csv", "--spec", "stress.toml")
(WORK / "typo.csv").write_text("Month,Growth\n2027-07,-0.05\n2027-13,-0.05\n")
ftern("import", "typo.csv", "--spec", "stress.toml", check=False);   # an unknown period: nothing is imported
""")

md(r"""
## 9. Controls: locks, time travel, audit

- **Locks.** A locked version is frozen, so writes to it are refused.
- **Time travel.** `--as-recorded` reopens the workspace as it stood at an instant. Here
  that's before the Q4 stress test.
- **Audit.** `verify` recomputes the hash chain over every write.
- **SQL.** Read-only and guarded: no files, no DML, no audit tables.
""")
code(r"""
before_stress = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")
time.sleep(0.01)
for m in ["2027-07", "2027-08", "2027-09"]:
    ftern("write", "SalesGrowth", "--version", "Downside", "--cell", f"Time={m}", "--value", "-0.10", "--reason", "Q4 shock", show=False)
ftern("query", "query Sales where Time = @FY27.Q4", "--version", "Downside", "--format", "csv")
ftern("--as-recorded", before_stress, "query", "query Sales where Time = @FY27.Q4", "--version", "Downside", "--format", "csv")
ftern("lock", "Budget")
r = ftern("--json", "write", "SalesGrowth", "--version", "Budget", "--cell", "Time=2026-10", "--value", "0.5", check=False, show=False)
print("write to locked Budget:", json.loads(r.stderr)["error"]["code"])
ftern("verify")
ftern("sql", "SELECT entry_type, count(*) AS entries FROM ftern.journal_entry GROUP BY entry_type ORDER BY entries DESC")
r = ftern("sql", "SELECT * FROM read_csv('/etc/passwd')", check=False, show=False)
print("file read through SQL:", json.loads(r.stderr)["error"]["code"])
""")

md(r"""
## 10. The same workspace for agents and code

Every surface calls the same verbs. **MCP** (for AI assistants) and **HTTP** run
read-only here, so their writes are refused. The **Python API** returns exact `Decimal`
amounts and pandas frames.
""")
code(r"""
mcp_in = "\n".join(json.dumps(m) for m in [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "ftern_query", "arguments": {"query": "query NetIncome where Time = @FY27", "versions": ["Budget", "Downside"]}}},
    {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ftern_write", "arguments": {"version": "Downside", "input": "SalesGrowth", "cell": {"Time": "2026-10"}, "value": "1"}}},
]) + "\n"
for line in ftern("mcp", "--read-only", input=mcp_in, show=False).stdout.splitlines():
    m = json.loads(line)
    if m["id"] == 2: print("MCP query:", [(r["version"], bn(r["NetIncome"])) for r in m["result"]["structuredContent"]["detail"]["first_page"]])
    if m["id"] == 3: print("MCP write on a read-only server:", m["result"]["structuredContent"]["error"]["code"])

import socket
with socket.socket() as s:
    s.bind(("127.0.0.1", 0)); PORT = s.getsockname()[1]
srv = subprocess.Popen([str(BIN), "--ws", WS, "serve", "--http", f"127.0.0.1:{PORT}", "--read-only"], cwd=WORK, stderr=subprocess.PIPE, text=True)
print(srv.stderr.readline().strip())
req = urllib.request.Request(f"http://127.0.0.1:{PORT}/call/query", method="POST", headers={"Content-Type": "application/json"},
                             data=json.dumps({"query": "query FreeCashFlow where Time = @FY27", "versions": ["Budget"]}).encode())
print("HTTP:", json.load(urllib.request.urlopen(req, timeout=10))["detail"]["first_page"])
srv.terminate(); srv.wait()
""")
code(r"""
try:
    import ftern as ft      # the Python binding: cd crates/ftern-py && maturin develop
except ImportError:
    ft = None
    print("Python binding not installed; skipping (pip install ftern)")
if ft:
    py = ft.open(WORK / WS, read_only=True)
    r = py.query("query Sales, NetIncome by Time.fiscal_quarter where Time in @FY27", versions=["Budget", "Downside"])
    print(type(r.rows[0]["Sales"]).__name__, r.rows[0]["Sales"])
    try:
        import pandas
        print(r.to_pandas())
    except ImportError:
        print(r.rows)
""")

md(r"""
## 11. Any sector

The same engine models any business that can be written as drivers over dimensions. Each
template is a complete three-statement model with sector KPIs. Here every one goes through
plan postings, balance sheet and cash flow, and every identity must hold.
""")
code(r"""
ftern("init", "--list", ws=False)
for t in [line.split()[0] for line in ftern("init", "--list", ws=False, show=False).stdout.splitlines()]:
    d = WORK / f"t_{t}"
    ftern("init", d.name, "--template", t, ws=False, show=False)
    w = f"{t}.ftern"
    ftern("--ws", w, "load", d.name, ws=False, show=False)
    ok = []
    for op, args in [("plan_postings_v1", {"version": "Budget", "book": "mgmt"}),
                     ("balance_sheet_v1", {"book": "mgmt", "period": "2026-12", "version": "Budget"}),
                     ("cash_flow_indirect_v1", {"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget", "strict": True})]:
        r = json.loads(ftern("--ws", w, "--json", "run", op, "--args", json.dumps(args), ws=False, show=False).stdout)
        ok.append(r["summary"]["identity_ok"])
    ni = json.loads(ftern("--ws", w, "--json", "run", "income_statement_v1", "--args", json.dumps({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget"}), ws=False, show=False).stdout)
    print(f"  {t:14} identities {ok}   FY net income {ni['summary']['net_income']}")
""")
code(r"""
r = subprocess.run([str(BIN), "conformance", "--corpus", str(REPO / "conformance/corpus")], capture_output=True, text=True)
print(r.stdout.strip().splitlines()[-1])
shutil.rmtree(WORK)
print("removed the scratch workspace")
""")

nb = {"cells": cells, "metadata": {"kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"},
                                     "language_info": {"name": "python"}}, "nbformat": 4, "nbformat_minor": 5}
for i, c in enumerate(nb["cells"]):
    c["id"] = f"c{i:02d}"
    src = c["source"]
    c["source"] = [l + "\n" for l in src.split("\n")[:-1]] + [src.split("\n")[-1]]
json.dump(nb, open(sys.argv[1], "w"), indent=1)
print("wrote", sys.argv[1], len(cells), "cells")

#!/usr/bin/env python3
"""Builds notebooks/trial-balance/charles_river_fpa.ipynb and runs it in Jupyter.

Run from anywhere, with the repository's .venv (Jupyter and ftern installed):

    .venv/bin/python notebooks/trial-balance/make_notebook.py

The cells are written first, then `jupyter nbconvert --execute` runs them in order, so the
committed notebook holds real outputs from a real run.
"""
import json
import pathlib
import subprocess
import sys

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE / "charles_river_fpa.ipynb"
cells = []


def md(s):
    cells.append({"cell_type": "markdown", "metadata": {}, "source": s.strip("\n")})


def code(s):
    cells.append({"cell_type": "code", "metadata": {}, "execution_count": None, "outputs": [], "source": s.strip("\n")})


# --------------------------------------------------------------------------------------
md(r"""
# FP&A from a trial balance, end to end, with ftern

This notebook takes a company's monthly trial balance and builds a complete FP&A model
from it with [ftern](https://github.com/arsalanpardesi/ftern). It is written as a demo you
can follow cell by cell:

1. **Install** ftern into a virtual environment.
2. **Read the data**: three years of monthly trial balances, and what they contain.
3. **Start from a template** and **adapt it to the company's chart of accounts**.
4. **Load actuals** and check they reproduce the books: the trial balance, and the
   company's own year-end close, to the cent.
5. **Three-statement financials** for FY2024 to FY2026: income statement, balance sheet
   balances by account, and the cash flow.
6. **KPIs**: margins, working-capital days, liquidity and leverage.
7. **Budget FY2026**, as it would have been built in December 2025.
8. **Q1 2026 actuals arrive**: variance against budget, price-volume-mix, and a reforecast.
9. **Full-year 2026 review**: actual against budget and forecast.
10. **Budget FY2027** with quarterly detail, and **scenarios** around it.
11. **Explain, audit and lock**: where a number comes from, tamper checks, time travel.

Every amount is an exact decimal. Every statement and operator checks its accounting
identity (`identity_ok`), or fails with an `FTERN_*` error instead of plugging a difference.

---

**Data and licence.** The data is from **Charles River Home Furnishings, Inc.**, a
*fictional* company with *synthetic* records created for accounting education, by
Mauricio Codesso: <https://charlesriver.accountinganalyticshub.com> (source:
<https://github.com/mmcodesso/CharlesRiver_Database>, release v2027.1). It is licensed
under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). This notebook
**changes** the data: it reshapes period activity into pre-close balances, separates the
opening and year-end close entries, aggregates units sold by product line, and derives
drivers, budgets, forecasts and scenarios from it. The data files in `data/` and the
figures in this notebook's outputs are therefore shared under CC BY-SA 4.0 too (see
[`data/README.md`](data/README.md)). The code is Apache-2.0, like the rest of ftern.

**Caveats.** The company is fictional, and no figure here describes a real business. The
budgets, forecasts and scenarios are illustrations of method, built by this notebook; they
are not the company's. The model simplifies some balance-sheet mechanics, as noted where
they arise.
""")

# --------------------------------------------------------------------------------------
md(r"""
## 1. Install

ftern is a Python package (`pip install ftern`), a CLI (`cargo install ftern-cli`) and a
Rust library. This notebook uses only the Python package. Create a virtual environment
and install it, with pandas for tables and Jupyter to run this notebook:

```sh
python3 -m venv .venv
.venv/bin/pip install "ftern[pandas]" notebook
.venv/bin/jupyter notebook
```

With uv, `uv venv && uv pip install "ftern[pandas]" notebook` does the same.

**Version note.** This notebook needs ftern **0.1.1 or later**. Building it uncovered four
engine fixes that are not in 0.1.0 (integer arguments from Python, the year-end close
dating of trial-balance loads, plan balance sheets at a year end, and trial balances for
plan versions). Until 0.1.1 is on PyPI, install from a clone of the repository, which
needs a Rust toolchain:

```sh
.venv/bin/pip install "./crates/ftern-py[pandas]" notebook
```

The next cell installs ftern if it is missing, and checks that it has those fixes.
""")
code(r"""
import importlib.metadata, importlib.util, subprocess, sys
if importlib.util.find_spec("ftern") is None:
    subprocess.check_call([sys.executable, "-m", "pip", "install", "-q", "ftern[pandas]"])
import ftern

# A behaviour check rather than a version check: ask for 60 detail rows and expect 60.
probe = ftern.memory().run("allocate_v1", pool="60", targets={f"t{i}": "1" for i in range(60)}, currency="USD")
if len(probe.detail(limit=60)) != 60:
    raise SystemExit("This ftern build predates fixes the notebook needs. Install ftern 0.1.1 or later, "
                     "or from the repository: pip install './crates/ftern-py[pandas]'")
print("Python", sys.version.split()[0], "| ftern", importlib.metadata.version("ftern"), "| spec", ftern.spec_version(),
      "| environment:", sys.prefix.split("/")[-1])
""")
code(r"""
# Everything the notebook uses, and a few helpers for display.
import collections, csv, datetime, json, pathlib, re, shutil
from decimal import Decimal as D, ROUND_HALF_EVEN
import pandas as pd

HERE = pathlib.Path.cwd()
DATA = HERE / "data"
MODEL = HERE / "model"
WORK = HERE / "work"
WORK.mkdir(exist_ok=True)
WS_PATH = WORK / "charles_river.ftern"
for p in (WS_PATH, pathlib.Path(str(WS_PATH) + ".wal")):
    p.unlink(missing_ok=True)

pd.set_option("display.max_rows", 120)
pd.set_option("display.width", 160)

def amount(x):
    # ftern returns Money(amount, currency) for amounts; plain Decimals for numbers.
    return x.amount if hasattr(x, "amount") else (D(str(x)) if x is not None else None)

def fmt(x, places=0):
    # A display format only: thousands separators. The engine keeps every digit.
    if x is None:
        return ""
    q = D(1).scaleb(-places)
    return f"{amount(x).quantize(q, ROUND_HALF_EVEN):,}"

def pct(x, places=1):
    return "" if x is None else f"{(D(x) * 100).quantize(D(1).scaleb(-places), ROUND_HALF_EVEN)}%"

def lines(run):
    # Statement rows as {line: amount}.
    return {r["line"]: amount(r["amount"]) for r in run.detail(limit=1000)}

def show(rows, index=None):
    df = pd.DataFrame(rows)
    return df.set_index(index) if index else df
""")

# --------------------------------------------------------------------------------------
md(r"""
## 2. The data

`data/trial-balance-by-period.csv` is the company's *Trial Balance by Period* report: one
row per account and fiscal period, with the period's debits, credits and net
(debit − credit).
""")
code(r"""
tb = list(csv.DictReader(open(DATA / "trial-balance-by-period.csv")))
periods = sorted({(int(r["FiscalYear"]), int(r["FiscalPeriod"])) for r in tb})
accounts = {r["AccountNumber"]: r for r in tb}
print(f"{len(tb):,} rows | {len(accounts)} accounts | {len(periods)} periods, {periods[0][0]}-{periods[0][1]:02d} to {periods[-1][0]}-{periods[-1][1]:02d}")

net_by_period = collections.defaultdict(D)
for r in tb:
    net_by_period[(r["FiscalYear"], r["FiscalPeriod"])] += D(r["NetDebitLessCredit"])
print("every period balances (debits = credits):", all(v == 0 for v in net_by_period.values()))
show(tb[:6])
""")
md(r"""
Three things about this report decide how it is loaded:

- **It is period activity, not balances.** Each row is what moved in the period. A
  balance is the running total.
- **January 2024 includes the opening balance sheet.** The company's books start on
  1 January 2024 with an opening entry.
- **Each December includes the year-end close.** The close moves every revenue and expense
  balance to Income Summary (8010) and then to Retained Earnings (3030). That is why
  revenue in December 2024 shows a large *debit*.

The close matters. A December income statement must not include it, and on accounts that
post on both sides (COGS credits, expense reversals) it cannot be separated from
December's own activity using this report alone. So `data/` also holds two small extracts
from the same dataset's journal: the opening entry and the six close entries
(`extract_source_data.py` rebuilds them, and checks that the journal reproduces this
report to the cent first).
""")
code(r"""
opening = list(csv.DictReader(open(DATA / "opening_balance_entry.csv")))
closes = list(csv.DictReader(open(DATA / "year_end_close_entries.csv")))
sales_volume = list(csv.DictReader(open(DATA / "sales_volume_by_month.csv")))

print("opening entry:", len(opening), "lines, dated", opening[0]["PostingDate"])
for (y, t), n in sorted(collections.Counter((c["FiscalYear"], c["EntryType"]) for c in closes).items()):
    print(f"  FY{y} close: {t} ({n} lines)")
print("units sold:", len(sales_volume), "product-months, product lines:", sorted({r["Product"] for r in sales_volume}))

revenue_dec_2024 = [r for r in tb if r["AccountNumber"] == "4010" and r["FiscalYear"] == "2024" and r["FiscalPeriod"] == "12"][0]
print("\nDecember 2024, 4010 Sales Revenue - Furniture: debits", revenue_dec_2024["DebitAmount"],
      "(the close) and credits", revenue_dec_2024["CreditAmount"], "(December's sales)")
""")

# --------------------------------------------------------------------------------------
md(r"""
## 3. Start from a template

ftern ships eight sector templates, each a complete three-statement model that is tested
to tie. Charles River buys and resells furniture, lighting, textiles and accessories,
makes some products in-house, and bills design services by the hour. The `manufacturing`
template (volume × price, standard cost, inventory, suppliers) is the closest start.
""")
code(r"""
for name, description in ftern.templates():
    print(f"  {name:14} {description}")
shutil.rmtree(MODEL, ignore_errors=True)
written = ftern.init(str(MODEL), "manufacturing")
print("\nwrote", [pathlib.Path(p).name for p in written])
template = (MODEL / "model.tern").read_text()
print("\n".join(template.splitlines()[:40]))
""")
md(r"""
The template has the right shape: a calendar and versions, products with volume, price and
unit cost, working-capital drivers in days, `post` rules that turn each measure into
double-entry plan entries, and an income statement. What it does not have is this
company's calendar, entity, chart of accounts, product lines and cost structure. The next
section replaces those, keeping the structure.
""")

# --------------------------------------------------------------------------------------
md(r"""
## 4. Adapt the template to the chart of accounts

### 4.1 Accounts

Every account in the trial balance becomes a member of the `Account` dimension. Its type
and sub-type in the report decide its ftern **type** (asset, liability, revenue, contra
revenue, …), its **cash-flow class** (operating, investing, financing, non-cash) and its
**tags**. The tags are how statements and operators find accounts (`cash`, `ar`, `ap`,
`inventory`, `retained_earnings`, …), so no account number is hard-coded in a statement.
""")
code(r"""
def account_attrs(number, typ, sub):
    tags = []
    if typ == "Asset":
        if sub == "Contra Fixed Asset":
            t, cf = "contra_asset", "non_cash"; tags.append("accumulated_depreciation")
        elif sub == "Fixed Asset":
            t, cf = "asset", "investing"
        else:
            t, cf = "asset", "operating"
    elif typ == "Liability":
        t, cf = "liability", ("financing" if sub == "Long-Term Liability" else "operating")
    elif typ == "Equity":
        t, cf = "equity", "financing"
    elif typ == "Revenue":
        t, cf = ("contra_revenue" if sub == "Contra Revenue" else "revenue"), None
        tags.append("other_income" if sub == "Other Income or Expense" else "sales")
    else:
        t, cf = "expense", None
        tags.append({"COGS": "cogs", "Other Expense": "interest"}.get(sub, "opex"))
    special = {"1010": "cash", "1020": "ar", "1040": "inventory", "1045": "inventory", "1046": "inventory",
               "2010": "ap", "3030": "retained_earnings", "8010": "current_year_earnings"}
    if number == "1010":
        cf = "cash"
    if number in special:
        tags.append(special[number])
    if number == "6130":
        tags = ["depreciation"]
    return t, cf, tags

coa_rows = []
member_lines = []
for n in sorted(accounts):
    r = accounts[n]
    t, cf, tags = account_attrs(n, r["AccountType"], r["AccountSubType"])
    coa_rows.append({"account": n, "name": r["AccountName"], "report type": f'{r["AccountType"]} / {r["AccountSubType"]}',
                     "ftern type": t, "cash-flow class": cf or "", "tags": ",".join(tags)})
    attrs = [f"type: {t}"] + ([f"cf_class: {cf}"] if cf else []) + ([f'tags: "{",".join(tags)}"'] if tags else [])
    member_lines.append(f'  member "{n}" name "{r["AccountName"]}" {{ {", ".join(attrs)} }}')
show(coa_rows, "account")
""")
md(r"""
Two choices worth noting:

- **8010 Income Summary** is a clearing account the company uses only during the close.
  ftern needs an account for *current-year earnings* (profit not yet closed into retained
  earnings), and 8010 is exactly that, so it gets the `current_year_earnings` tag.
- **Accumulated depreciation** is a *contra asset* with cash-flow class `non_cash`, so the
  indirect cash flow adds depreciation back automatically.

### 4.2 Products, cost lines and asset classes

The four goods revenue accounts (4010 to 4040) become the `Product` dimension, each with
its revenue and COGS account. Design services (4080) are billed hours, so they are modelled
separately. The remaining 28 cost-of-sales and operating-expense accounts become a
`CostLine` dimension whose members **are the account numbers**: one `post` rule then posts
each cost line to its own GL account. Depreciation expense (6130) is planned per
accumulated-depreciation account of the non-manufacturing assets (`AssetClass`).
Manufacturing-equipment depreciation is absorbed into product cost by the company, so it
is already inside the cost-of-sales ratios.
""")
code(r"""
PRODUCTS = {"Furniture": ("4010", "5010"), "Lighting": ("4020", "5020"),
            "Textiles": ("4030", "5030"), "Accessories": ("4040", "5040")}
COST_LINES = [n for n in sorted(accounts)
              if (n.startswith("5") and n not in ("5010", "5020", "5030", "5040")) or (n.startswith("6") and n != "6130")]
ASSET_CLASSES = ["1150", "1160", "1170"]

def product_account(index):
    # (if Product = Product.Furniture then "4010" else if ... ) : the account per product
    items = list(PRODUCTS.items())
    expr = f'"{items[-1][1][index]}"'
    for name, accts in reversed(items[:-1]):
        expr = f'if Product = Product.{name} then "{accts[index]}" else {expr}'
    return f"({expr})"

print("cost lines:", ", ".join(f"{c} {accounts[c]['AccountName']}" for c in COST_LINES[:6]), "…", len(COST_LINES), "in all")
print("revenue account by product:", product_account(0))
""")
md(r"""
### 4.3 The model

The adapted model keeps the template's structure and replaces its content:

| Template | Charles River |
|---|---|
| calendar 2026–2027 | December 2023 (the opening balance sheet) to December 2027 |
| entity `US` | `CRHF`, Charles River Home Furnishings, Inc. |
| 14 accounts | the company's 71 accounts |
| `Valve`, `Pump`, `Controller` | Furniture, Lighting, Textiles, Accessories, plus design services |
| material, labor, overhead per unit | cost of sales as a ratio of sales, per product |
| one overhead line | 28 cost lines, each a fixed run-rate plus a share of net sales |
| `Budget`, `Fcst` | `Budget26`, `Fcst26` (after Q1), `Budget27`, and two FY2027 scenarios |

The drivers are **inputs** (units, net price, cost ratios, days of working capital, …).
**Measures** compute from them, and each `post` rule turns a measure into balanced plan
entries, so every plan version has a balance sheet and a cash flow that tie.
""")
code(r"""
model_tern = f'''# Charles River Home Furnishings: a three-statement driver model, adapted from ftern's
# manufacturing template to the company's chart of accounts.
tern 1.0
model charles_river
uses pack fpa_v1

calendar Fiscal = monthly(start: 2023-12-01, end: 2028-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit pc
unit hr

dimension Entity {{ member CRHF name "Charles River Home Furnishings, Inc." {{ currency: "USD" }} }}

dimension Account {{
{chr(10).join(member_lines)}
}}

dimension Product {{ members [{", ".join(f'"{p}"' for p in PRODUCTS)}] }}
dimension CostLine {{ members [{", ".join(f'"{c}"' for c in COST_LINES)}] }}
dimension AssetClass {{ members [{", ".join(f'"{c}"' for c in ASSET_CLASSES)}] }}

version Actual     kind actual
version Budget26   kind budget   horizon @FY26 opening Actual
version Fcst26     kind forecast horizon @FY26 actuals_through @2026-03 opening Actual parent Budget26
version Budget27   kind budget   horizon @FY27 opening Actual
version Downside27 kind scenario parent Budget27
version Upside27   kind scenario parent Budget27

# Goods: units x net price. Actual months carry the booked sales exactly (SalesActual).
input Units: quantity<pc> over [Product, Time]
input NetPrice: money<USD>/pc over [Product, Time]
input SalesActual: money<USD> over [Product, Time]
measure Sales: money<USD> over [Product, Time] round 2 = coalesce(SalesActual, Units * NetPrice)
measure AvgPrice: money<USD>/pc over [Product, Time] intensive = safe_div(Sales, Units, else: blank)
input CostRatio: number over [Product, Time]
measure ProductCOGS: money<USD> over [Product, Time] round 2 = Sales * CostRatio
measure GoodsSales: money<USD> over [Time] = sum(Sales over Product)
measure GoodsCOGS: money<USD> over [Time] = sum(ProductCOGS over Product)

# Freight billed to customers, and returns, as rates of goods sales
input FreightRate: number over [Time]
input ReturnRate: number over [Time]
measure FreightRevenue: money<USD> over [Time] round 2 = GoodsSales * FreightRate
measure Returns: money<USD> over [Time] round 2 = GoodsSales * ReturnRate

# Design services: billed hours x hourly rate
input ServiceHours: quantity<hr> over [Time]
input BillRate: money<USD>/hr over [Time]
measure ServicesRevenue: money<USD> over [Time] round 2 = ServiceHours * BillRate

measure NetSales: money<USD> over [Time] = GoodsSales + FreightRevenue + ServicesRevenue - Returns

# Operating costs by GL account: a fixed run-rate plus a share of net sales
input FixedCost: money<USD> over [CostLine, Time]
input VariableRate: number over [CostLine, Time]
measure CostLineAmount: money<USD> over [CostLine, Time] round 2 = FixedCost + VariableRate * NetSales
measure TotalCostLines: money<USD> over [Time] = sum(CostLineAmount over CostLine)

# Fixed assets, depreciation by asset class, and debt
input Capex: money<USD> over [Time]
input DepreciationCharge: money<USD> over [AssetClass, Time]
input DebtRepayment: money<USD> over [Time]
input InterestCost: money<USD> over [Time]

# Working capital: receivables, finished goods and payables, in days of trailing flow
input DSO: number over [Time]
input DIO: number over [Time]
input DPO: number over [Time]
input OpeningAR: money<USD> over []
input OpeningInventory: money<USD> over []
input OpeningAP: money<USD> over []
measure Collections: money<USD> over [Time] = collections_dso(NetSales, DSO, OpeningAR)
measure Purchases: money<USD> over [Time] = inventory_dio(GoodsCOGS, DIO, OpeningInventory)
measure SupplierPayments: money<USD> over [Time] = payments_dpo(Purchases, DPO, OpeningAP)

# KPIs (functions.tern). Metrics evaluate at whatever grain they are queried.
metric UnitPrice = per_unit(Sales, Units)
metric GoodsMarginPct = margin_pct(sum(Sales over Product), sum(ProductCOGS over Product))
metric ProductMarginPct = margin_pct(Sales, ProductCOGS)
metric ServicesShare = share(ServicesRevenue, NetSales)
metric CostToSales = share(TotalCostLines, NetSales)

check NonNegativeUnits: Units >= 0 pc

post Sales            dr AccountsReceivable     cr {product_account(0)} dims [Product]
post FreightRevenue   dr AccountsReceivable     cr "4050"
post ServicesRevenue  dr AccountsReceivable     cr "4080"
post Returns          dr "4060"                 cr AccountsReceivable
post Collections      dr CashAndCashEquivalents cr AccountsReceivable
post ProductCOGS      dr {product_account(1)} cr "1040" dims [Product]
post Purchases        dr "1040"                 cr AccountsPayable
post SupplierPayments dr AccountsPayable        cr CashAndCashEquivalents
post CostLineAmount   dr CostLine               cr CashAndCashEquivalents
post Capex            dr ManufacturingEquipment cr CashAndCashEquivalents
post DepreciationCharge dr DepreciationExpense  cr AssetClass
post DebtRepayment    dr NotesPayable           cr CashAndCashEquivalents
post InterestCost     dr InterestExpense        cr CashAndCashEquivalents

statement IncomeStatement kind income {{
  line Revenue = accounts(tag: [sales])
  line CostOfSales = accounts(tag: [cogs])
  subtotal GrossProfit = Revenue - CostOfSales
  line Opex = accounts(tag: [opex])
  subtotal EBITDA = GrossProfit - Opex
  line DandA = accounts(tag: [depreciation])
  subtotal OperatingIncome = EBITDA - DandA
  line FinanceCost = accounts(tag: [interest])
  line OtherIncome = accounts(tag: [other_income])
  subtotal NetIncome = OperatingIncome - FinanceCost + OtherIncome
  metric GrossMargin = GrossProfit / Revenue format percent
  metric EbitdaMargin = EBITDA / Revenue format percent
  metric NetMargin = NetIncome / Revenue format percent
}}
'''
functions_tern = '''# Charles River KPIs: pure functions (they see only their arguments).
fn margin_pct(revenue: money<C>, cost: money<C>) -> number = safe_div(revenue - cost, revenue, else: blank)
fn share(part: money<C>, whole: money<C>) -> number = safe_div(part, whole, else: blank)
fn per_unit(amount: money<C>, units: quantity<pc>) -> money<C>/pc = safe_div(amount, units, else: blank)
'''
(MODEL / "model.tern").write_text(model_tern)
(MODEL / "functions.tern").write_text(functions_tern)
print(f"model.tern: {len(template.splitlines())} lines in the template -> {len(model_tern.splitlines())} lines adapted")
""")
md(r"""
### 4.4 The checker catches modelling mistakes before any number is computed

Types carry currency and unit, and shapes are dimensions. Before loading, here are two
mistakes the checker refuses, on a scratch copy of the model:
""")
code(r"""
def try_model(extra):
    scratch = WORK / "scratch_model"
    shutil.rmtree(scratch, ignore_errors=True)
    shutil.copytree(MODEL, scratch)
    (scratch / "mistake.tern").write_text(extra)
    try:
        ftern.memory().load_model(str(scratch))
        return "accepted"
    except ftern.FternError as e:
        return f"{e.code}: {e.message}"
    finally:
        shutil.rmtree(scratch, ignore_errors=True)

print("units + sales   ->", try_model("measure Wrong: money<USD> over [Product, Time] = Units + Sales\n"))
print("rent - sales    ->", try_model("measure Wrong: money<USD> over [Product, Time] = Sales - TotalCostLines\n"))
""")
md(r"""
The first adds a quantity of pieces to an amount of dollars. The second subtracts a cost
that exists only per month from sales that exist per product and month: ftern refuses to
copy the cost into every product silently (the *replication rule*). Aggregate first
(`sum(Sales over Product) - TotalCostLines`), or allocate the cost.

Now load the real model into a workspace: one file, `work/charles_river.ftern`.
""")
code(r"""
ws = ftern.open(str(WS_PATH))
model_hash = ws.load_model(str(MODEL))
o = ws.orient()
print("loaded model", o["model"], "| hash", model_hash[:12], "| books", o["books"], "| entities", o["entities"])
print("dimensions:", {d["name"]: d["members"] for d in o["dimensions"]})
show([{"version": v["name"], "kind": v["kind"], "parent": v["parent"] or "", "horizon": " to ".join(v["horizon"]),
       "actuals through": v["actuals_through"] or ""} for v in o["versions"]], "version")
""")

# --------------------------------------------------------------------------------------
md(r"""
## 5. Load the actuals

ftern's trial-balance loader takes **balances**: balance-sheet accounts cumulative, and
income-statement accounts year to date, before the close. It then posts its own year-end
close at each fiscal-year boundary. So the activity report is turned into pre-close
balances:

- December 2023: the opening balance sheet (the opening entry).
- Each later month: the running total of activity, less the current year's close entries.
""")
code(r"""
pk = lambda y, p: f"{int(y)}-{int(p):02d}"
activity = collections.defaultdict(D)
for r in tb:
    activity[(pk(r["FiscalYear"], r["FiscalPeriod"]), r["AccountNumber"])] += D(r["NetDebitLessCredit"])
close_by_year = collections.defaultdict(D)
for c in closes:
    close_by_year[(int(c["FiscalYear"]), c["AccountNumber"])] += D(c["Debit"]) - D(c["Credit"])

tb_rows = [{"period": "2023-12", "account": o_["AccountNumber"], "balance": str(D(o_["Debit"]) - D(o_["Credit"]))} for o_ in opening]
running = collections.defaultdict(D)
for y, p in periods:
    key = pk(y, p)
    for a in accounts:
        running[a] += activity.get((key, a), D(0))
        balance = running[a] - (close_by_year.get((y, a), D(0)) if p == 12 else D(0))
        if balance != 0:
            tb_rows.append({"period": key, "account": a, "balance": str(balance)})

loaded = ws.data("trial_balance", book="mgmt", rows=tb_rows)
print(f"{len(tb_rows):,} balances loaded as {loaded} journal entries: one per month, plus a close entry dated each December")
""")
md(r"""
**Check 1: ftern's year-end close equals the company's.** ftern computed its own closing
entries from the balances. Compare them, account by account, with the six close entries in
the company's journal:
""")
code(r"""
src_close = collections.defaultdict(D)
for c in closes:
    if c["AccountNumber"] not in ("8010", "3030"):
        src_close[(int(c["FiscalYear"]), c["AccountNumber"])] += D(c["Debit"]) - D(c["Credit"])

def dec(coef, scale):
    return D(coef).scaleb(-int(scale))

ftern_close = collections.defaultdict(D)
q = '''SELECT e.period_key AS period, l.account, l.debit_coef, l.debit_scale, l.credit_coef, l.credit_scale
       FROM ftern.journal_line l JOIN ftern.journal_entry e USING (entry_id) WHERE e.entry_type = 'close' '''
for row in ws.sql(q, limit=10000):
    fy = int(str(row["period"])[:4])
    acct = str(row["account"])
    if acct != "3030":
        ftern_close[(fy, acct)] += dec(row["debit_coef"], row["debit_scale"]) - dec(row["credit_coef"], row["credit_scale"])
diff = {k: (src_close[k], ftern_close[k]) for k in set(src_close) | set(ftern_close) if src_close[k] != ftern_close[k]}
print(f"{len(src_close)} account-year close amounts compared; differences: {diff or 'none'}")
for fy in (2024, 2025, 2026):
    ni = -sum(v for (y, a), v in src_close.items() if y == fy)
    print(f"  FY{fy} net income closed to retained earnings: {fmt(ni, 2)}")
""")
md(r"""
**Check 2: the trial balance reproduces the company's report.** `trial_balance_v1` reads
the ledger back for a period. At December 2026, after the year-end close, every account's
balance equals the running total of the company's report, and debits equal credits:
""")
code(r"""
tbr = ws.run("trial_balance_v1", book="mgmt", period="2026-12")
ours = {str(r["account"]): amount(r["debit"]) - amount(r["credit"]) for r in tbr.detail(limit=1000)}
expected = collections.defaultdict(D)
for r in tb:
    if (int(r["FiscalYear"]), int(r["FiscalPeriod"])) <= (2026, 12):
        expected[r["AccountNumber"]] += D(r["NetDebitLessCredit"])
expected = {a: v for a, v in expected.items() if v != 0}
mismatch = {a: (expected.get(a), ours.get(a)) for a in set(expected) | set(ours) if (expected.get(a) or D(0)) != (ours.get(a) or D(0))}
print("identity_ok:", tbr.identity_ok, "| total debit", fmt(tbr.summary["total_debit"], 2), "= total credit", fmt(tbr.summary["total_credit"], 2))
print(f"{len(expected)} non-zero account balances compared at 2026-12; differences: {mismatch or 'none'}")
""")

# --------------------------------------------------------------------------------------
md(r"""
## 6. Three-statement financials, FY2024 to FY2026

### 6.1 Income statement

The income statement is defined in the model (`statement IncomeStatement`) by account tags,
and read from the ledger. Closing entries are excluded, so December shows December.
""")
code(r"""
YEARS = ["2024", "2025", "2026"]
IS = {}
for y in YEARS:
    run = ws.run("income_statement_v1", book="mgmt", version="Actual", **{"from": f"{y}-01", "to": f"{y}-12"})
    assert run.identity_ok, run
    IS[y] = lines(run)
order = ["Revenue", "CostOfSales", "GrossProfit", "Opex", "EBITDA", "DandA", "OperatingIncome", "FinanceCost", "OtherIncome", "NetIncome"]
rows = [{"line": l, **{f"FY{y}": fmt(IS[y][l]) for y in YEARS}} for l in order]
rows += [{"line": m, **{f"FY{y}": pct(IS[y][m]) for y in YEARS}} for m in ("GrossMargin", "EbitdaMargin", "NetMargin")]
show(rows, "line")
""")
md(r"""
### 6.2 Balance sheet, and balances by account

`balance_sheet_v1` checks assets = liabilities + equity, and that current-year earnings
equal year-to-date net income. `trial_balance_v1` gives every account's balance.
""")
code(r"""
BS = {}
for y in YEARS:
    run = ws.run("balance_sheet_v1", book="mgmt", period=f"{y}-12", version="Actual")
    assert run.identity_ok, run
    BS[y] = lines(run)
print("identity_ok for every year-end: True (asserted above)")
show([{"line": l, **{f"Dec {y}": fmt(BS[y][l]) for y in YEARS}} for l in BS["2026"]], "line")
""")
code(r"""
def account_balances(period, version="Actual"):
    run = ws.run("trial_balance_v1", book="mgmt", period=period, **({} if version == "Actual" else {"version": version}))
    return {str(r["account"]): amount(r["debit"]) - amount(r["credit"]) for r in run.detail(limit=1000)}

bal = {y: account_balances(f"{y}-12") for y in YEARS}
bs_accounts = [a for a in sorted(accounts) if a[0] in "123"]
show([{"account": a, "name": accounts[a]["AccountName"], **{f"Dec {y}": fmt(bal[y].get(a, D(0))) for y in YEARS}}
      for a in bs_accounts if any(bal[y].get(a) for y in YEARS)], "account")
""")
md(r"""
Balances are signed debit − credit: assets positive, liabilities and equity negative.
Retained earnings grow by each year's net income at the following January's close.

### 6.3 Cash flow

The indirect cash flow starts from net income, adds back non-cash items, and moves through
working capital, investing and financing. With `strict: true` it must equal the actual
movement in the cash accounts, or it errors.
""")
code(r"""
CF = {}
for y in YEARS:
    run = ws.run("cash_flow_indirect_v1", book="mgmt", version="Actual", strict=True, **{"from": f"{y}-01", "to": f"{y}-12"})
    CF[y] = lines(run)
show([{"line": l, **{f"FY{y}": fmt(CF[y].get(l)) for y in YEARS}} for l in CF["2026"]], "line")
""")
code(r"""
for y in YEARS:
    opening_cash = bal[str(int(y) - 1)].get("1010", D(0)) if y != "2024" else sum(D(o_["Debit"]) for o_ in opening if o_["AccountNumber"] == "1010")
    print(f"FY{y}: opening cash {fmt(opening_cash)} + net change {fmt(CF[y]['NetChangeInCash'])} = closing cash {fmt(opening_cash + CF[y]['NetChangeInCash'])} (ledger: {fmt(bal[y]['1010'])})")
""")

# --------------------------------------------------------------------------------------
md(r"""
## 7. KPIs

Two kinds of KPI. **Statement KPIs** come straight from the statements above. **Driver
KPIs** (unit volumes, prices, margins by product) need the actuals at driver level, which
the next cell loads: units and booked sales per product and month, and the actual
cost and rate drivers derived from the ledger. Loading actuals into the `Actual` version is
what later lets a forecast stitch actual months to plan months.
""")
code(r"""
MONTHS = [pk(y, p) for (y, p) in periods if y <= 2026]
pl = collections.defaultdict(D)          # (month, account) -> amount, sign: revenue +, expense +
for (m, a), v in activity.items():
    if a[0] in "4567":
        pl[(m, a)] = v
for c in closes:                          # remove the close from December
    if c["AccountNumber"][0] in "4567":
        pl[(pk(c["FiscalYear"], c["FiscalPeriod"]), c["AccountNumber"])] -= D(c["Debit"]) - D(c["Credit"])
def rev(m, a): return -pl.get((m, a), D(0))
def exp(m, a): return pl.get((m, a), D(0))

units = {(r["Product"], pk(r["FiscalYear"], r["FiscalPeriod"])): D(r["Units"]) for r in sales_volume}
booked = {(r["Product"], pk(r["FiscalYear"], r["FiscalPeriod"])): D(r["NetSales"]) for r in sales_volume}

def write(version, input_, values, reason=None):
    # One all-or-nothing batch per input; every write is in the audit log.
    cells = [{"input": input_, "cell": cell, "value": str(v)} for cell, v in values]
    for i in range(0, len(cells), 2000):
        ws.call("write", version=version, cells=cells[i:i + 2000], reason=reason)
    return len(cells)

R10 = D("0.0000000001")
n = 0
for p, (ra, ca) in PRODUCTS.items():
    n += write("Actual", "Units", [({"Product": p, "Time": m}, units[(p, m)]) for m in MONTHS])
    n += write("Actual", "SalesActual", [({"Product": p, "Time": m}, booked[(p, m)]) for m in MONTHS])
    n += write("Actual", "CostRatio", [({"Product": p, "Time": m}, (exp(m, ca) / rev(m, ra)).quantize(R10)) for m in MONTHS])
goods = {m: sum(rev(m, PRODUCTS[p][0]) for p in PRODUCTS) for m in MONTHS}
n += write("Actual", "FreightRate", [({"Time": m}, (rev(m, "4050") / goods[m]).quantize(R10)) for m in MONTHS])
n += write("Actual", "ReturnRate", [({"Time": m}, (exp(m, "4060") / goods[m]).quantize(R10)) for m in MONTHS])
n += write("Actual", "ServiceHours", [({"Time": m}, units[("DesignServices", m)]) for m in MONTHS])
n += write("Actual", "BillRate", [({"Time": m}, (booked[("DesignServices", m)] / units[("DesignServices", m)]).quantize(R10)) for m in MONTHS])
for c in COST_LINES:
    n += write("Actual", "FixedCost", [({"CostLine": c, "Time": m}, exp(m, c)) for m in MONTHS])
    n += write("Actual", "VariableRate", [({"CostLine": c, "Time": m}, 0) for m in MONTHS])
print(f"{n:,} actual driver cells written to the Actual version")
""")
code(r"""
kpi = []
for y in YEARS:
    i, b, prev = IS[y], bal[y], bal.get(str(int(y) - 1))
    revenue, cogs = i["Revenue"], i["CostOfSales"]
    current_assets = sum(v for a, v in b.items() if accounts[a]["AccountSubType"] == "Current Asset")
    current_liabs = -sum(v for a, v in b.items() if accounts[a]["AccountSubType"] == "Current Liability")
    inventory = sum(b.get(a, D(0)) for a in ("1040", "1045", "1046"))
    equity = -sum(v for a, v in b.items() if accounts[a]["AccountType"] == "Equity") + i["NetIncome"] * 0
    debt = -b.get("2110", D(0))
    kpi.append({
        "KPI": f"FY{y}",
        "revenue growth": pct((revenue / IS[str(int(y) - 1)]["Revenue"]) - 1) if y != "2024" else "",
        "gross margin": pct(i["GrossMargin"]), "EBITDA margin": pct(i["EbitdaMargin"]), "net margin": pct(i["NetMargin"]),
        "opex / revenue": pct(i["Opex"] / revenue),
        "DSO (days)": fmt(b["1020"] / revenue * 365, 1),
        "DIO (days)": fmt(inventory / cogs * 365, 1),
        "DPO (days)": fmt(-b["2010"] / cogs * 365, 1),
        "current ratio": fmt(current_assets / current_liabs, 2),
        "debt / equity": fmt(debt / equity, 3),
        "return on equity": pct(i["NetIncome"] / equity),
    })
show(kpi, "KPI").T
""")
md(r"""
And the driver KPIs, queried from the model with Tern. A price per unit cannot be added up
over months, and ftern refuses to try:
""")
code(r"""
try:
    ws.query("query AvgPrice by Product, Time.fiscal_year where Time in (@FY24, @FY25, @FY26)", versions=["Actual"])
except ftern.FternError as e:
    print(e.code, "-", e.message, "| fix:", e.fix)
""")
md(r"""
`UnitPrice` and `ProductMarginPct` are *metrics*: they are computed at whatever grain you
ask for, from the totals at that grain. A yearly price is total sales ÷ total units, and a
yearly margin is never an average of monthly margins.
""")
code(r"""
r = ws.query("query Units, Sales, UnitPrice, ProductMarginPct by Product, Time.fiscal_year where Time in (@FY24, @FY25, @FY26)", versions=["Actual"])
show([{"product": x["Product"], "year": x["Time.fiscal_year"], "units": fmt(x["Units"]), "sales": fmt(x["Sales"]),
       "price per unit": fmt(x["UnitPrice"], 2), "margin": pct(x["ProductMarginPct"])} for x in r.rows], ["product", "year"])
""")

# --------------------------------------------------------------------------------------
md(r"""
## 8. Budget FY2026

It is December 2025. FY2025 is closed and the FY2026 budget is due. The budget is built
from FY2025's drivers, with explicit assumptions:

| Driver | FY2026 budget assumption |
|---|---|
| Units per product | FY2025's units in the same month × (1 + that product's FY2024→FY2025 unit growth) |
| Net price | FY2025's average net price per product, +3% |
| Cost ratio | FY2025's cost of sales / sales, per product |
| Freight, returns | FY2025's rates of goods sales |
| Design services | FY2025's hours in the same month × (1 + hours growth); rate +3% |
| Variable cost lines (freight out, price and manufacturing variances, commission) | FY2025's share of net sales |
| Fixed cost lines (salaries, rent, utilities, …) | FY2025's monthly average, +3% |
| Depreciation | December 2025's depreciation expense, split across asset classes exactly (`allocate_v1`) |
| Interest, debt repayment | December 2025's run-rate |
| Capex | $25,000 a month |
| Working capital | December 2025's DSO, DIO and DPO, from balances |
""")
code(r"""
def months_of(year): return [f"{year}-{p:02d}" for p in range(1, 13)]
def total(f, year): return sum(f(m) for m in months_of(year))

def days_of(balance, flows, month_keys):
    # Days of trailing flow that make up a balance (the inverse of collections_dso and friends).
    days, left = D(0), balance
    for m in reversed(month_keys):
        y, mm = int(m[:4]), int(m[5:])
        dim = D((datetime.date(y + mm // 12, mm % 12 + 1, 1) - datetime.date(y, mm, 1)).days)
        f = flows[m]
        if f <= 0:
            continue
        if left <= f:
            return (days + dim * left / f).quantize(D("0.01"))
        days, left = days + dim, left - f
    return days.quantize(D("0.01"))

def build_budget(version, base, prior):
    # Calibrate every driver of `version` (a full year) from the `base` year's actuals.
    year = str(int(base) + 1)
    M, B, P = months_of(year), months_of(base), months_of(prior)
    n = 0
    for p, (ra, ca) in PRODUCTS.items():
        growth = sum(units[(p, m)] for m in B) / sum(units[(p, m)] for m in P)
        price = (sum(booked[(p, m)] for m in B) / sum(units[(p, m)] for m in B) * D("1.03")).quantize(D("0.0001"))
        ratio = (total(lambda m: exp(m, ca), base) / total(lambda m: rev(m, ra), base)).quantize(R10)
        n += write(version, "Units", [({"Product": p, "Time": m}, (units[(p, b)] * growth).quantize(D("0.01"))) for m, b in zip(M, B)])
        n += write(version, "NetPrice", [({"Product": p, "Time": m}, price) for m in M])
        n += write(version, "CostRatio", [({"Product": p, "Time": m}, ratio) for m in M])
    g = total(lambda m: goods[m], base)
    n += write(version, "FreightRate", [({"Time": m}, (total(lambda x: rev(x, "4050"), base) / g).quantize(R10)) for m in M])
    n += write(version, "ReturnRate", [({"Time": m}, (total(lambda x: exp(x, "4060"), base) / g).quantize(R10)) for m in M])
    hgrowth = sum(units[("DesignServices", m)] for m in B) / sum(units[("DesignServices", m)] for m in P)
    rate = (sum(booked[("DesignServices", m)] for m in B) / sum(units[("DesignServices", m)] for m in B) * D("1.03")).quantize(D("0.01"))
    n += write(version, "ServiceHours", [({"Time": m}, (units[("DesignServices", b)] * hgrowth).quantize(D("0.01"))) for m, b in zip(M, B)])
    n += write(version, "BillRate", [({"Time": m}, rate) for m in M])
    net_sales = total(lambda m: goods[m] + rev(m, "4050") + rev(m, "4080") - exp(m, "4060"), base)
    for c in COST_LINES:
        if c in VARIABLE:
            n += write(version, "VariableRate", [({"CostLine": c, "Time": m}, (total(lambda x: exp(x, c), base) / net_sales).quantize(R10)) for m in M])
            n += write(version, "FixedCost", [({"CostLine": c, "Time": m}, 0) for m in M])
        else:
            n += write(version, "FixedCost", [({"CostLine": c, "Time": m}, (total(lambda x: exp(x, c), base) / 12 * D("1.03")).quantize(D("0.01"))) for m in M])
            n += write(version, "VariableRate", [({"CostLine": c, "Time": m}, 0) for m in M])
    dec_ = f"{base}-12"
    # December's depreciation expense (6130), split across the asset classes by their December charge.
    dep = exp(dec_, "6130")
    charges = {ac: -activity.get((dec_, ac), D(0)) for ac in ASSET_CLASSES}
    split = ftern_distribute(dep, charges)
    for ac in ASSET_CLASSES:
        n += write(version, "DepreciationCharge", [({"AssetClass": ac, "Time": m}, split[ac]) for m in M])
    n += write(version, "InterestCost", [({"Time": m}, exp(dec_, "7030")) for m in M])
    n += write(version, "DebtRepayment", [({"Time": m}, activity.get((dec_, "2110"), D(0))) for m in M])
    n += write(version, "Capex", [({"Time": m}, D("25000")) for m in M])
    b = bal[base]
    monthly_sales = {m: goods[m] + rev(m, "4050") + rev(m, "4080") - exp(m, "4060") for m in P + B}
    monthly_cogs = {m: sum(exp(m, PRODUCTS[p][1]) for p in PRODUCTS) for m in P + B}
    dso, dio, dpo = days_of(b["1020"], monthly_sales, P + B), days_of(b["1040"], monthly_cogs, P + B), days_of(-b["2010"], monthly_cogs, P + B)
    for name, v in (("DSO", dso), ("DIO", dio), ("DPO", dpo)):
        n += write(version, name, [({"Time": m}, v) for m in M])
    for name, v in (("OpeningAR", b["1020"]), ("OpeningInventory", b["1040"]), ("OpeningAP", -b["2010"])):
        n += write(version, name, [({}, v)])
    return n, {"DSO": dso, "DIO": dio, "DPO": dpo}

VARIABLE = {"5050", "5060", "5080", "6290"}

def ftern_distribute(total, weights):
    # Split a total across weights exactly with ftern's own allocate_v1 (largest remainder).
    run = ws.run("allocate_v1", pool=str(total), targets={k: str(v) for k, v in weights.items()}, currency="USD")
    assert run.identity_ok
    return {str(r["target"]): amount(r["amount"]) for r in run.detail()}
# Actual working-capital days for every actual month. A forecast's actual months use them,
# so its receivables, inventory and payables roll forward from real balances.
month_end = {}
cum = collections.defaultdict(D)
for m in MONTHS:
    for a in ("1020", "1040", "2010"):
        cum[a] += activity.get((m, a), D(0))
        month_end[(m, a)] = cum[a]
all_sales = {m: goods[m] + rev(m, "4050") + rev(m, "4080") - exp(m, "4060") for m in MONTHS}
all_cogs = {m: sum(exp(m, PRODUCTS[p][1]) for p in PRODUCTS) for m in MONTHS}
upto = lambda m: [x for x in MONTHS if x <= m]
n = write("Actual", "DSO", [({"Time": m}, days_of(month_end[(m, "1020")], all_sales, upto(m))) for m in MONTHS])
n += write("Actual", "DIO", [({"Time": m}, days_of(month_end[(m, "1040")], all_cogs, upto(m))) for m in MONTHS])
n += write("Actual", "DPO", [({"Time": m}, days_of(-month_end[(m, "2010")], all_cogs, upto(m))) for m in MONTHS])
print(f"{n} actual working-capital day cells written (DSO, DIO, DPO for every month)")

n, wc = build_budget("Budget26", "2025", "2024")
print(f"Budget26: {n:,} driver cells written | working capital from Dec 2025 balances: {wc}")
""")
md(r"""
The budget's drivers are in. `plan_postings_v1` turns every posting measure into balanced
plan entries for the version, and the statements then read the plan exactly as they read
actuals. The budget's opening balance sheet is the actual one at December 2025.
""")
code(r"""
def plan(version):
    run = ws.run("plan_postings_v1", version=version, book="mgmt")
    assert run.identity_ok
    return run.summary["entries"]

def statements(version, year, quarters=False):
    spans = [(f"{year}-{q * 3 - 2:02d}", f"{year}-{q * 3:02d}", f"Q{q}") for q in range(1, 5)] if quarters else [(f"{year}-01", f"{year}-12", f"FY{year}")]
    out = {}
    for a, b_, label in spans:
        i = ws.run("income_statement_v1", book="mgmt", version=version, **{"from": a, "to": b_})
        s = ws.run("balance_sheet_v1", book="mgmt", version=version, period=b_)
        c = ws.run("cash_flow_indirect_v1", book="mgmt", version=version, strict=True, **{"from": a, "to": b_})
        assert i.identity_ok and s.identity_ok and c.identity_ok, (version, label)
        out[label] = {**lines(i), **{f"BS {k}": v for k, v in lines(s).items()}, **{f"CF {k}": v for k, v in lines(c).items()},
                      "NetChangeInCash": lines(c)["NetChangeInCash"]}
    return out

print("Budget26 plan entries:", plan("Budget26"))
B26 = statements("Budget26", "2026", quarters=True)
B26.update(statements("Budget26", "2026"))
cols = ["Q1", "Q2", "Q3", "Q4", "FY2026"]
show([{"line": l, **{c: fmt(B26[c][l]) for c in cols}} for l in order + ["NetChangeInCash", "BS Assets", "BS Liabilities", "BS Equity"]], "line")
""")

# --------------------------------------------------------------------------------------
md(r"""
## 9. Q1 2026 actuals arrive: variance and reforecast

It is April 2026, and the first quarter is closed. The actuals for January to March are
already in the ledger and in the `Actual` version. First, how did the quarter do against
budget?
""")
code(r"""
q1_actual = statements("Actual", "2026", quarters=True)["Q1"]
show([{"line": l, "Actual Q1": fmt(q1_actual[l]), "Budget Q1": fmt(B26["Q1"][l]),
       "variance": fmt(q1_actual[l] - B26["Q1"][l]),
       "%": pct((q1_actual[l] - B26["Q1"][l]) / B26["Q1"][l]) if B26["Q1"][l] else ""} for l in order], "line")
""")
md(r"""
Variance is always **left − right** (here actual − budget). For revenue, positive is good;
for a cost line, positive is overspend. `variance_explain_v1` attributes a measure's
variance to the members of a dimension, and checks that the parts sum to the total.
""")
code(r"""
v = ws.run("variance_explain_v1", measure="Sales", left="Actual", right="Budget26", dim="Product", filter={"Time": "FY26.Q1"})
print("identity_ok:", v.identity_ok, "| actual", fmt(v.summary["left_total"]), "- budget", fmt(v.summary["right_total"]), "= variance", fmt(v.summary["total_variance"]))
show([{k: (fmt(x) if hasattr(x, "amount") else x) for k, x in r.items()} for r in v.detail()], "member")
""")
md(r"""
**Price-volume-mix** splits the goods-sales variance into how much came from selling more
or fewer units (volume, itself split into overall volume and mix), from net price, and
the cross effect. The identity volume + rate + cross = total is checked.
""")
code(r"""
pvm_q1 = ws.run("pvm_v1", volume="Units", rate="AvgPrice", left="Actual", right="Budget26", mix="Product", filter={"Time": "FY26.Q1"})
print("identity_ok:", pvm_q1.identity_ok)
print({k: fmt(pvm_q1.summary[k]) for k in ("total", "volume", "rate", "cross", "mix", "pure_volume") if k in pvm_q1.summary})
show([{k: (fmt(x) if hasattr(x, "amount") else x) for k, x in r.items()} for r in pvm_q1.detail()], "member")
""")
code(r"""
vc = ws.run("variance_explain_v1", measure="CostLineAmount", left="Actual", right="Budget26", dim="CostLine", filter={"Time": "FY26.Q1"}, cost=True)
top = sorted(vc.detail(limit=100), key=lambda r: -abs(amount(r["variance"])))[:8]
print("cost lines, identity_ok:", vc.identity_ok, "| total cost variance (actual - budget):", fmt(vc.summary["total_variance"]))
show([{"account": r["member"], "name": accounts[str(r["member"])]["AccountName"], "actual": fmt(r["left"]), "budget": fmt(r["right"]),
       "variance": fmt(r["variance"]), "favorable": fmt(r["favorable_variance"])} for r in top], "account")
""")
md(r"""
### 9.1 The reforecast

`Fcst26` is a forecast version with `actuals_through @2026-03` and `parent Budget26`:

- **January to March** come from the actuals: the ledger for the statements, and the
  `Actual` version for drivers.
- **April to December** inherit the budget's drivers, unless the forecast overrides them.
  Only overrides are stored.

Before changing anything, Fcst26 is the budget with Q1 replaced by actuals. Now reforecast
April to December from what Q1 showed: units at the Q1 actual-to-budget ratio per product,
and price and cost ratio at Q1's actual levels.
""")
code(r"""
before = ws.call("head")
q = ws.query("query Units, Sales, UnitPrice, ProductMarginPct by Product where Time in @FY26.Q1", versions=["Actual", "Budget26"]).rows
by = {(r["version"], r["Product"]): r for r in q}
REST = [f"2026-{m:02d}" for m in range(4, 13)]
budget_units = {(r["Product"], r["Time"]): amount(r["Units"]) for r in ws.query("query Units by Product, Time where Time in @FY26", versions=["Budget26"]).rows}
n = 0
notes = []
for p, (ra, ca) in PRODUCTS.items():
    a, b_ = by[("Actual", p)], by[("Budget26", p)]
    ratio = (amount(a["Units"]) / amount(b_["Units"])).quantize(D("0.0001"))
    price = amount(a["UnitPrice"]).quantize(D("0.0001"))
    cost_ratio = (1 - D(a["ProductMarginPct"])).quantize(R10)
    n += write("Fcst26", "Units", [({"Product": p, "Time": m}, (budget_units[(p, m)] * ratio).quantize(D("0.01"))) for m in REST], reason="Q1 reforecast")
    n += write("Fcst26", "NetPrice", [({"Product": p, "Time": m}, price) for m in REST], reason="Q1 reforecast")
    n += write("Fcst26", "CostRatio", [({"Product": p, "Time": m}, cost_ratio) for m in REST], reason="Q1 reforecast")
    notes.append({"product": p, "Q1 units vs budget": pct(ratio - 1), "Q1 avg price": fmt(price, 2), "budget price": fmt(amount(b_["UnitPrice"]), 2), "Q1 cost ratio": pct(cost_ratio)})
print(f"{n} forecast overrides written for April-December")
show(notes, "product")
""")
code(r"""
print("Fcst26 plan entries:", plan("Fcst26"))
F26 = statements("Fcst26", "2026")["FY2026"]
show([{"line": l, "Budget26": fmt(B26["FY2026"][l]), "Fcst26 (3+9)": fmt(F26[l]), "change": fmt(F26[l] - B26["FY2026"][l])} for l in order + ["NetChangeInCash"]], "line")
""")
md(r"""
The forecast's statements combine three months of ledger actuals with nine months of
plan, and still tie: the balance sheet balances and the cash flow equals the change in
cash.

### 9.2 Time travel

Every write is recorded with the time it was made. The workspace can be read **as it was**
at any instant, read-only. Here is the forecast's full-year revenue now, and as recorded
just before the reforecast:
""")
code(r"""
rev_now = amount(ws.query("query NetSales where Time = @FY26", versions=["Fcst26"]).rows[0]["NetSales"])
old = ws.as_recorded(before["at"])
rev_then = amount(old.query("query NetSales where Time = @FY26", versions=["Fcst26"]).rows[0]["NetSales"])
print(f"Fcst26 FY2026 net sales now: {fmt(rev_now)}; as recorded at {before['at']} (before the reforecast): {fmt(rev_then)}")
""")

# --------------------------------------------------------------------------------------
md(r"""
## 10. Full-year 2026 review

It is January 2027 and FY2026 is closed. Three views of the same year: the budget made in
December 2025, the forecast made in April, and what happened.
""")
code(r"""
A26 = statements("Actual", "2026")["FY2026"]
show([{"line": l, "Budget26": fmt(B26["FY2026"][l]), "Fcst26": fmt(F26[l]), "Actual": fmt(A26[l]),
       "actual − budget": fmt(A26[l] - B26["FY2026"][l]), "actual − forecast": fmt(A26[l] - F26[l])} for l in order], "line")
""")
code(r"""
pvm_fy = ws.run("pvm_v1", volume="Units", rate="AvgPrice", left="Actual", right="Budget26", mix="Product", filter={"Time": "FY26"})
print("FY2026 goods sales, actual vs budget: identity_ok", pvm_fy.identity_ok)
print({k: fmt(pvm_fy.summary[k]) for k in ("total", "volume", "rate", "cross", "mix", "pure_volume") if k in pvm_fy.summary})
show([{k: (fmt(x) if hasattr(x, "amount") else x) for k, x in r.items()} for r in pvm_fy.detail()], "member")
""")
md(r"""
The forecast was closer than the budget: the Q1 signal on price and volume carried through
the year. The waterfall below bridges budgeted to actual net income by income-statement
line, and `waterfall_v1` checks that opening + steps = close.
""")
code(r"""
steps = [[l, str(A26[l] - B26["FY2026"][l]) if l in ("Revenue", "OtherIncome") else str(B26["FY2026"][l] - A26[l])]
         for l in ("Revenue", "CostOfSales", "Opex", "DandA", "FinanceCost", "OtherIncome")]
wf = ws.run("waterfall_v1", opening=str(B26["FY2026"]["NetIncome"]), steps=steps, close=str(A26["NetIncome"]), currency="USD")
print("identity_ok:", wf.identity_ok)
show([{k: (fmt(x) if hasattr(x, "amount") else x) for k, x in r.items()} for r in wf.detail()])
""")

# --------------------------------------------------------------------------------------
md(r"""
## 11. Budget FY2027, by quarter

The FY2027 budget is built the same way, from FY2026's actual drivers and with December
2026's balance sheet as its opening. Each quarter gets an income statement, a balance sheet
at quarter end and a cash flow, all checked.
""")
code(r"""
n, wc27 = build_budget("Budget27", "2026", "2025")
print(f"Budget27: {n:,} driver cells | working capital from Dec 2026 balances: {wc27} | plan entries: {plan('Budget27')}")
B27 = statements("Budget27", "2027", quarters=True)
B27.update(statements("Budget27", "2027"))
cols = ["Q1", "Q2", "Q3", "Q4", "FY2027"]
show([{"line": l, **{c: fmt(B27[c][l]) for c in cols}} for l in order + ["NetChangeInCash"]] +
     [{"line": m, **{c: pct(B27[c][m]) for c in cols}} for m in ("GrossMargin", "EbitdaMargin", "NetMargin")], "line")
""")
code(r"""
qb = {q: account_balances(f"2027-{int(q[1]) * 3:02d}", "Budget27") for q in ("Q1", "Q2", "Q3", "Q4")}
keys = ["1010", "1020", "1040", "1045", "1185", "1186", "2010", "2110", "3010", "3030"]
show([{"account": a, "name": accounts[a]["AccountName"], "Dec 2026 (actual)": fmt(bal["2026"].get(a, D(0))),
       **{f"{q} 2027": fmt(qb[q].get(a, D(0))) for q in qb}} for a in keys], "account")
""")
md(r"""
Retained earnings stay at their December 2026 value through the year: the year's profit
sits in current-year earnings (inside equity on the balance sheet) until the close.

The quarterly cash flow, from the indirect method:
""")
code(r"""
cf_lines = ["NetIncome", "NonCashAdjustments", "WorkingCapital", "CashFromOperations", "CashFromInvesting", "CashFromFinancing", "NetChangeInCash"]
show([{"line": l, **{c: fmt(B27[c].get(f"CF {l}")) for c in cols}} for l in cf_lines], "line")
""")
md(r"""
`cash_forecast_v1` rolls cash month by month and flags the first month below a minimum.
Its inflow and outflow columns are net per cash-flow class (operating, investing,
financing), not gross receipts and payments.
""")
code(r"""
cf = ws.run("cash_forecast_v1", book="mgmt", version="Budget27", **{"from": "2027-01", "to": "2027-12"}, minimum_cash="5000000")
print("cash forecast identity_ok:", cf.identity_ok, "| minimum", fmt(cf.summary["minimum_cash"]), "in", cf.summary["minimum_cash_period"],
      "| first month below $5M:", cf.summary["first_period_below_minimum"] or "none")
show([{"period": r["period"], "opening": fmt(r["opening"]), "net inflows": fmt(r["receipts"]), "net outflows": fmt(r["disbursements"]),
       "closing": fmt(r["closing"])} for r in cf.detail()], "period")
""")
md(r"""
Product detail for the budget year, by quarter:
""")
code(r"""
r = ws.query("query Units, Sales, ProductMarginPct by Product, Time.fiscal_quarter where Time in @FY27", versions=["Budget27"])
show([{"product": x["Product"], "quarter": x["Time.fiscal_quarter"], "units": fmt(x["Units"]), "sales": fmt(x["Sales"]),
       "margin": pct(x["ProductMarginPct"])} for x in r.rows], ["product", "quarter"])
""")

# --------------------------------------------------------------------------------------
md(r"""
## 12. Scenarios

`Downside27` and `Upside27` are scenario versions with `parent Budget27`: they inherit
every budget driver and store only what they change.

| Scenario | Overrides |
|---|---|
| Downside27 | units −10% in every product and month; cost ratio +1 point |
| Upside27 | units +6%; net price +1% |
""")
code(r"""
base = ws.query("query Units, NetPrice, CostRatio by Product, Time where Time in @FY27", versions=["Budget27"]).rows
def scenario(version, unit_f, price_f=D(1), cost_add=D(0)):
    n = 0
    n += write(version, "Units", [({"Product": r["Product"], "Time": r["Time"]}, (amount(r["Units"]) * unit_f).quantize(D("0.01"))) for r in base], reason=version)
    if price_f != 1:
        n += write(version, "NetPrice", [({"Product": r["Product"], "Time": r["Time"]}, (amount(r["NetPrice"]) * price_f).quantize(D("0.0001"))) for r in base], reason=version)
    if cost_add:
        n += write(version, "CostRatio", [({"Product": r["Product"], "Time": r["Time"]}, D(r["CostRatio"]) + cost_add) for r in base], reason=version)
    return n
print("Downside27 overrides:", scenario("Downside27", D("0.90"), cost_add=D("0.01")))
print("Upside27 overrides:", scenario("Upside27", D("1.06"), price_f=D("1.01")))
S = {"Budget27": B27["FY2027"]}
for v in ("Downside27", "Upside27"):
    plan(v)
    S[v] = statements(v, "2027")["FY2027"]
show([{"line": l, **{v: fmt(S[v][l]) for v in S}} for l in order + ["NetChangeInCash"]] +
     [{"line": m, **{v: pct(S[v][m]) for v in S}} for m in ("GrossMargin", "NetMargin")], "line")
""")
code(r"""
pvm_s = ws.run("pvm_v1", volume="Units", rate="AvgPrice", left="Upside27", right="Downside27", mix="Product", filter={"Time": "FY27"})
print("goods sales, Upside27 vs Downside27:", {k: fmt(pvm_s.summary[k]) for k in ("total", "volume", "rate", "cross")}, "| identity_ok", pvm_s.identity_ok)
""")

# --------------------------------------------------------------------------------------
md(r"""
## 13. Explain, audit and lock

**Where does a number come from?** `explain` returns a cell's formula and the values that
feed it, down to the inputs.
""")
code(r"""
def tree(node, depth=0, out=None):
    out = [] if out is None else out
    val = node.get("value")
    out.append("  " * depth + f"{node.get('measure') or node.get('node') or node.get('name')}: {val} {('= ' + node['formula']) if node.get('formula') else ''}")
    for ch in node.get("children", []):
        tree(ch, depth + 1, out)
    return out
e = ws.explain("ProductCOGS", {"Product": "Furniture", "Time": "2027-03"}, version="Downside27", depth=3)
print("\n".join(tree(e.get("tree", e))[:14]))
""")
md(r"""
**Is the workspace intact?** Every write is in a hash-chained audit log. `verify`
recomputes the chain and every row hash, and fails with `FTERN_TAMPER` if anything changed.
""")
code(r"""
print("audit events verified:", ws.verify())
h = ws.call("head")
print("head: audit sequence", h["seq"], "| model", h["model_hash"][:12], "| at", h["at"])
""")
md(r"""
**Lock the budget.** Once approved, a version is locked: its values are kept even if the
model changes, and writes are refused.
""")
code(r"""
ws.lock_version("Budget27")
try:
    ws.write("Budget27", "Units", {"Product": "Furniture", "Time": "2027-01"}, "1")
except ftern.FternError as e:
    print(e.code, "-", e.message)
""")

# --------------------------------------------------------------------------------------
md(r"""
## 14. What next

- **Excel.** `ftern --ws notebooks/trial-balance/work/charles_river.ftern serve --addin`
  opens these statements, pivots and drivers live in Excel, with writeback
  ([guide](../../guide/excel.md)).
- **AI agents.** The same workspace is available to an assistant such as Claude Code over
  MCP: `ftern --ws notebooks/trial-balance/work/charles_river.ftern mcp`. See the
  interactive replay in [`agent-demo/index.html`](agent-demo/index.html) for an agent
  running this analysis.
- **Your own data.** Replace the trial balance, adjust `account_attrs` to your chart of
  accounts, and re-run. To reuse the model, save it as a template:
  `ftern template add my_company notebooks/trial-balance/model`.

**Simplifications in this model, for transparency:**
- Plan cost of sales is credited to finished goods (1040); materials, work in process and
  the manufacturing clearing account are held at their opening balances in plan versions.
- Accrued liabilities, payroll liabilities, prepaid expenses and customer deposits are held
  flat in plan versions; all plan costs other than purchases are paid in the month.
- The fixed/variable split of cost lines (four variable lines) is a judgement, not a
  regression.
- Working-capital days are measured against cost of sales for inventory and payables.
- The dataset also contains the company's own budget. It is not used: its revenue budget is
  three to four times actual revenue in every year, so variance against it says little.

*Data: Charles River Home Furnishings, Inc. (fictional, synthetic) by Mauricio Codesso,
CC BY-SA 4.0. Changes and derived figures in this notebook: CC BY-SA 4.0.*
""")

# --------------------------------------------------------------------------------------
nb = {
    "cells": cells,
    "metadata": {
        "kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"},
        "language_info": {"name": "python"},
    },
    "nbformat": 4,
    "nbformat_minor": 5,
}
for i, c in enumerate(nb["cells"]):
    c["id"] = f"c{i:02d}"
    src = c["source"]
    c["source"] = [l + "\n" for l in src.split("\n")[:-1]] + [src.split("\n")[-1]]
OUT.write_text(json.dumps(nb, indent=1) + "\n")
print(f"wrote {OUT.name}: {len(cells)} cells")

if "--no-run" not in sys.argv:
    jupyter = pathlib.Path(sys.executable).parent / "jupyter"
    subprocess.run([str(jupyter), "nbconvert", "--to", "notebook", "--execute", "--inplace",
                    "--ExecutePreprocessor.timeout=1200", str(OUT)], check=True, cwd=HERE)
    print("executed", OUT.name)

#!/usr/bin/env python3
"""Generate realistic 36-month synthetic trial balances (FY24-FY26: 2023-02 to 2026-01)
and FY27 forecast inputs & subledgers for CloudForce Inc. (Salesforce-inspired SaaS).

Every single month is built from balanced double-entry accounting events using exact
Decimal arithmetic so that every trial balance period sums to 0.00 to the penny.
"""
from decimal import Decimal as D, ROUND_HALF_EVEN
import csv
import json
import pathlib

BASE = pathlib.Path(__file__).resolve().parent
DATA = BASE / "data"
INPUTS = DATA / "inputs"
SUBLEDGERS = DATA / "subledgers"
for d in (DATA, INPUTS, SUBLEDGERS):
    d.mkdir(parents=True, exist_ok=True)


def q2(x: D) -> D:
    return x.quantize(D("0.01"), rounding=ROUND_HALF_EVEN)


def generate_months(start_ym: str, count: int) -> list[str]:
    y, m = map(int, start_ym.split("-"))
    out = []
    for _ in range(count):
        out.append(f"{y:04d}-{m:02d}")
        m += 1
        if m == 13:
            m = 1
            y += 1
    return out


# 36 months of Actuals: FY24 (2023-02..2024-01), FY25 (2024-02..2025-01), FY26 (2025-02..2026-01)
ACTUAL_MONTHS = generate_months("2023-02", 36)
# 12 months of Forecast: FY27 (2026-02..2027-01)
FCST_MONTHS = generate_months("2026-02", 12)

IS_ACCOUNTS = {"4010", "4020", "4900", "5010", "5020", "6100", "6200", "6300", "6400", "6410", "7000", "7500"}

# Salesforce-like monthly seasonality factors (Feb=month 1 of FY .. Jan=month 12 of FY)
# Q4 (Nov-Jan) has strong enterprise bookings/billings; Q1 (Feb-Apr) has strong collections.
BILLING_SEASONALITY = [
    D("0.88"), D("0.92"), D("0.95"),  # Q1 (Feb, Mar, Apr)
    D("0.96"), D("0.98"), D("1.00"),  # Q2 (May, Jun, Jul)
    D("0.97"), D("0.99"), D("1.02"),  # Q3 (Aug, Sep, Oct)
    D("1.06"), D("1.12"), D("1.27"),  # Q4 (Nov, Dec, Jan - enterprise renewal peak)
]
COLLECTION_FACTOR = [
    D("0.42"), D("0.40"), D("0.38"),  # Q1 heavy collections from Q4 billings
    D("0.34"), D("0.33"), D("0.33"),  # Q2 steady
    D("0.33"), D("0.32"), D("0.32"),  # Q3 steady
    D("0.30"), D("0.29"), D("0.27"),  # Q4 AR builds as billings surge
]


def simulate_entity_tb(scale: D, filename: str) -> dict[str, D]:
    """Simulate 36 months of exact double-entry accounting for an entity scaled by `scale`."""
    # Opening Balance Sheet at 2023-01-31 (signed debit balances; credits negative)
    bal: dict[str, D] = {
        "1000": q2(D("6200000000") * scale),   # Cash
        "1050": q2(D("4100000000") * scale),   # Marketable securities
        "1100": q2(D("4200000000") * scale),   # Accounts receivable
        "1200": q2(D("950000000") * scale),    # Prepaid expenses
        "1250": q2(D("3800000000") * scale),   # Capitalized contract costs
        "1500": q2(D("5600000000") * scale),   # Property and equipment
        "1510": q2(D("-2400000000") * scale),  # Accumulated depreciation
        "1600": q2(D("38500000000") * scale),  # Goodwill and intangibles
        "1610": q2(D("-6200000000") * scale),  # Accumulated amortization
        "2000": q2(D("-480000000") * scale),   # Accounts payable
        "2100": q2(D("-2150000000") * scale),  # Accrued compensation
        "2200": q2(D("-11800000000") * scale), # Unearned revenue
        "2500": q2(D("-7500000000") * scale),  # Senior notes payable
        "3000": q2(D("-27820000000") * scale), # Common stock & APIC
        "3100": q2(D("-5000000000") * scale),  # Retained earnings
    }
    assert sum(bal.values()) == D("0.00"), f"Opening BS unbalanced: {sum(bal.values())}"

    def post(dr: str, cr: str, amt: D):
        amt = q2(amt)
        if amt == D("0.00"):
            return
        bal[dr] = bal.get(dr, D("0.00")) + amt
        bal[cr] = bal.get(cr, D("0.00")) - amt

    rows_out = []
    # Base monthly subscription revenue at start of FY24 (~$2.00B/mo for US -> ~$25.3B FY24)
    base_sub_rev = q2(D("2000000000") * scale)
    base_srv_rev = q2(D("145000000") * scale)
    monthly_growth = D("1.0080")  # ~10.03% annualized compounding

    fy_summaries = {}
    for idx, ym in enumerate(ACTUAL_MONTHS):
        fy_idx = idx // 12  # 0=FY24, 1=FY25, 2=FY26
        m_in_fy = idx % 12  # 0=Feb .. 11=Jan
        fy_name = f"FY{24 + fy_idx}"

        # At fiscal year boundary (m_in_fy == 0 and idx > 0), roll prior year P&L into Retained Earnings
        if m_in_fy == 0 and idx > 0:
            prior_pl_net = sum(bal.get(a, D("0.00")) for a in IS_ACCOUNTS)
            # prior_pl_net is negative when profitable (credits > debits)
            bal["3100"] = bal["3100"] + prior_pl_net
            for a in IS_ACCOUNTS:
                bal[a] = D("0.00")

        # 1. Revenue & Billings
        growth_factor = monthly_growth ** idx
        sub_rev = q2(base_sub_rev * growth_factor * (D("1.00") + D("0.004") * m_in_fy))
        srv_rev = q2(base_srv_rev * (D("1.002") ** idx))
        tot_rev = sub_rev + srv_rev

        # Billings exceed recognized subscription rev by ~3-5% overall, with strong Q4 spike
        sub_billings = q2(sub_rev * BILLING_SEASONALITY[m_in_fy] * D("1.025"))
        post("1100", "2200", sub_billings)   # Bill customer -> AR / Unearned Rev
        post("2200", "4010", sub_rev)        # Recognize subscription revenue
        post("1100", "4020", srv_rev)        # Bill & recognize professional services

        # 2. Cash collections on AR
        collections = q2(bal["1100"] * COLLECTION_FACTOR[m_in_fy])
        post("1000", "1100", collections)

        # 3. Cost of Revenue (improving gross margin from FY24 -> FY26 as SaaS scales)
        hosting_pct = D("0.155") - D("0.0075") * fy_idx  # 15.5% -> 14.75% -> 14.0%
        srv_cost_pct = D("0.85") - D("0.015") * fy_idx   # 85% -> 83.5% -> 82%
        cost_sub = q2(sub_rev * hosting_pct)
        cost_srv = q2(srv_rev * srv_cost_pct)
        post("5010", "2000", cost_sub)
        post("5020", "2000", cost_srv)
        # Pay ~78% of AP each month (keeps ~35 DPO)
        ap_pay = q2((-bal["2000"]) * D("0.78"))
        post("2000", "1000", ap_pay)

        # 4. Operating Expenses (Salesforce-like margin expansion: R&D ~14%, S&M 37%->33%, G&A 7.5%->6.5%)
        rd_pct = D("0.145") - D("0.0025") * fy_idx
        sm_pct = D("0.370") - D("0.0150") * fy_idx
        ga_pct = D("0.075") - D("0.0050") * fy_idx
        rd_exp = q2(tot_rev * rd_pct)
        sm_exp = q2(tot_rev * sm_pct)
        ga_exp = q2(tot_rev * ga_pct)

        # Accrue payroll portion & pay cash (keeping accrued comp realistic)
        post("6100", "2100", rd_exp)
        post("6200", "2100", sm_exp)
        post("6300", "2100", ga_exp)
        # Pay ~98% of monthly opex + annual bonus payout in Q1 (Mar)
        comp_pay = q2((rd_exp + sm_exp + ga_exp) * (D("1.04") if m_in_fy == 1 else D("0.992")))
        post("2100", "1000", comp_pay)

        # Capitalized sales commissions (ASC 606): capitalize 2% of billings, amortize 1/36 of balance
        comm_cap = q2(sub_billings * D("0.02"))
        comm_amort = q2(bal["1250"] / D("36"))
        post("1250", "1000", comm_cap)
        post("6200", "1250", comm_amort)

        # Prepaid expenses: renew annual cloud/insurance in Feb, amortize monthly
        if m_in_fy == 0:
            post("1200", "1000", q2(D("360000000") * scale))
        post("6300", "1200", q2(D("30000000") * scale))

        # 5. CapEx, Depreciation & Intangible Amortization
        capex = q2(tot_rev * D("0.024"))  # ~2.4% of revenue
        post("1500", "1000", capex)
        dep_exp = q2(bal["1500"] * D("0.0115"))  # ~13.8% annual dep on gross PP&E
        post("6400", "1510", dep_exp)
        amort_exp = q2(D("125000000") * scale)  # $1.5B/yr intangible amortization
        post("6410", "1610", amort_exp)

        # 6. Interest Income, Interest Expense & Income Taxes
        # ~4.5% annualized yield on cash + marketable securities
        int_inc = q2((bal["1000"] + bal["1050"]) * D("0.045") / D("12"))
        post("1000", "4900", int_inc)
        # 4.20% annualized coupon on Senior Notes Payable
        int_exp = q2((-bal["2500"]) * D("0.042") / D("12"))
        post("7000", "1000", int_exp)

        # Monthly pretax income & 20% effective tax rate
        m_pretax = (sub_rev + srv_rev + int_inc) - (
            cost_sub + cost_srv + rd_exp + sm_exp + ga_exp + comm_amort
            + q2(D("30000000") * scale) + dep_exp + amort_exp + int_exp
        )
        tax_exp = q2(max(m_pretax, D("0.00")) * D("0.20"))
        post("7500", "1000", tax_exp)

        # 7. Treasury sweep: invest excess cash above $6B*scale into marketable securities quarterly
        if m_in_fy in (2, 5, 8, 11) and bal["1000"] > q2(D("7500000000") * scale):
            sweep = q2((bal["1000"] - q2(D("7000000000") * scale)) * D("0.40"))
            post("1050", "1000", sweep)

        # Verify exact balance for this month!
        net_check = sum(bal.values())
        assert net_check == D("0.00"), f"{ym} unbalanced by {net_check}"

        for acct in sorted(bal.keys()):
            if bal[acct] != D("0.00"):
                rows_out.append((ym, acct, f"{bal[acct]:.2f}"))

        if m_in_fy == 11:
            fy_rev = -(bal.get("4010", D("0")) + bal.get("4020", D("0")))
            fy_ni = -sum(bal.get(a, D("0")) for a in IS_ACCOUNTS)
            fy_summaries[fy_name] = {"revenue": fy_rev, "net_income": fy_ni, "ending_cash": bal["1000"], "ending_ar": bal["1100"], "ending_ap": -bal["2000"], "ending_ppe": bal["1500"]}

    out_path = DATA / filename
    with out_path.open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["period", "account", "balance"])
        w.writerows(rows_out)

    print(f"Wrote {out_path.name}: {len(rows_out)} rows across {len(ACTUAL_MONTHS)} months")
    for fy, s in fy_summaries.items():
        print(f"  {fy}: Rev={s['revenue']:>16,.2f}  NI={s['net_income']:>15,.2f}  Cash={s['ending_cash']:>15,.2f}  AR={s['ending_ar']:>14,.2f}")
    return bal


def generate_fy27_inputs(us_end_bal: dict[str, D]):
    """Generate FY27 monthly driver CSVs for CloudForce US calibrated to FY26 ending actuals."""
    # 4 Salesforce-style clouds (seats in thousands -> actual seats, monthly price per seat)
    # Target FY27 US Subscription Revenue ~$34.4B (~10.5% growth over FY26 ~$31.1B)
    # Monthly average ~$2.87B/mo across 4 clouds:
    #   SalesCloud:    34% (~$975M/mo) -> 9,750,000 seats @ $100/seat
    #   ServiceCloud:  31% (~$890M/mo) -> 9,368,000 seats @ $95/seat
    #   PlatformCloud: 22% (~$631M/mo) -> 7,424,000 seats @ $85/seat
    #   MarketingCloud:13% (~$373M/mo) -> 3,108,000 seats @ $120/seat
    products = {
        "SalesCloud":     (D("9300000"), D("100.00"), D("1.0085")),
        "ServiceCloud":   (D("8950000"), D("95.00"),  D("1.0080")),
        "PlatformCloud":  (D("7000000"), D("85.00"),  D("1.0110")),  # fastest growing (AI & Data Cloud!)
        "MarketingCloud": (D("3000000"), D("120.00"), D("1.0065")),
    }
    with (INPUTS / "seats.csv").open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Product", "Time", "value"])
        for prod, (start_seats, _, g) in products.items():
            for i, m in enumerate(FCST_MONTHS):
                seats = (start_seats * (g ** i)).quantize(D("1"), rounding=ROUND_HALF_EVEN)
                w.writerow([prod, m, str(seats)])

    with (INPUTS / "seat_price.csv").open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Product", "Time", "value"])
        for prod, (_, price, _) in products.items():
            for i, m in enumerate(FCST_MONTHS):
                # 2% price list uplift in Q3 (Aug 2026)
                p = q2(price * (D("1.02") if i >= 6 else D("1.00")))
                w.writerow([prod, m, f"{p:.2f}"])

    # Headcount by department (total ~56,000 US heads growing ~4% over FY27)
    depts = {
        "CloudOps":  (8500,  D("14500.00")),
        "RnD":       (18000, D("18500.00")),
        "SalesMktg": (23500, D("16000.00")),
        "GnA":       (6000,  D("15000.00")),
    }
    with (INPUTS / "heads.csv").open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Department", "Time", "value"])
        for dept, (start_h, _) in depts.items():
            for i, m in enumerate(FCST_MONTHS):
                h = int(round(start_h * (1.0033 ** i)))
                w.writerow([dept, m, str(h)])

    with (INPUTS / "monthly_cost.csv").open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Department", "value"])
        for dept, (_, cost) in depts.items():
            w.writerow([dept, f"{cost:.2f}"])

    # Time-series scalar drivers for FY27
    time_drivers = {
        "pro_serv_revenue.csv": [f"{q2(D('158000000') * (D('1.002') ** i)):.2f}" for i in range(12)],
        "billings_growth_factor.csv": [f"{(BILLING_SEASONALITY[i] * D('1.025') - D('1.00')):.4f}" for i in range(12)],
        "receivable_days.csv": ["62"] * 12,
        "hosting_ratio.csv": ["0.135"] * 12,
        "services_cost_ratio.csv": ["0.81"] * 12,
        "rd_ratio.csv": ["0.138"] * 12,
        "sm_ratio.csv": ["0.325"] * 12,
        "ga_ratio.csv": ["0.062"] * 12,
        "payable_days.csv": ["35"] * 12,
        "capex.csv": ["72000000.00"] * 12,
        "ppe_base.csv": [f"{us_end_bal['1500']:.2f}"] * 12,
        "dep_rate.csv": ["0.0115"] * 12,
        "amort_expense.csv": ["125000000.00"] * 12,
        "interest_inc.csv": ["68000000.00"] * 12,
        "interest_exp.csv": ["26250000.00"] * 12,
        "tax_rate.csv": ["0.20"] * 12,
    }
    for fname, vals in time_drivers.items():
        with (INPUTS / fname).open("w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["Time", "value"])
            for m, v in zip(FCST_MONTHS, vals):
                w.writerow([m, v])
    print(f"Wrote {len(time_drivers) + 4} FY27 forecast input CSVs to {INPUTS.relative_to(BASE)}")


def generate_subledgers():
    """Generate realistic JSON datasets for all specialized ftern operators."""
    # 1. FX rates (EUR -> USD) across FY24-FY27 (valid_from .. valid_to)
    rates = []
    all_months = ACTUAL_MONTHS + FCST_MONTHS
    for idx, ym in enumerate(all_months):
        y, m = map(int, ym.split("-"))
        ny, nm = (y + 1, 1) if m == 12 else (y, m + 1)
        v_from = f"{y:04d}-{m:02d}-01"
        v_to = f"{ny:04d}-{nm:02d}-01"
        offset = D(((y - 2023) * 12 + m) % 7) * D("0.008")
        closing = q2(D("1.07") + offset)
        avg = q2(closing - D("0.005"))
        hist = D("1.08")
        rates.append({"base": "EUR", "quote": "USD", "type": "closing", "valid_from": v_from, "valid_to": v_to, "price": f"{closing:.4f}"})
        rates.append({"base": "EUR", "quote": "USD", "type": "average", "valid_from": v_from, "valid_to": v_to, "price": f"{avg:.4f}"})
        rates.append({"base": "EUR", "quote": "USD", "type": "historical", "valid_from": v_from, "valid_to": v_to, "price": f"{hist:.4f}"})
    (SUBLEDGERS / "fx_rates.json").write_text(json.dumps(rates, indent=2))

    # 2. ARR Bridge & Cohort Retention contracts (enterprise customers, FY25 -> FY26)
    arr_lines = [
        # Retained + Expanded enterprise accounts
        {"id": "c1", "customer": "ApexBank", "product": "SalesCloud", "valid_from": "2024-02-01", "valid_to": "2025-02-01", "qty": "5000", "price": "1200.00", "currency": "USD", "billing_frequency": "annual"},
        {"id": "c1_exp", "customer": "ApexBank", "product": "SalesCloud", "valid_from": "2025-02-01", "valid_to": "2026-02-01", "qty": "6200", "price": "1200.00", "currency": "USD", "billing_frequency": "annual"},
        {"id": "c2", "customer": "GlobalMed", "product": "ServiceCloud", "valid_from": "2024-02-01", "valid_to": "2026-02-01", "qty": "4000", "price": "1140.00", "currency": "USD", "billing_frequency": "annual"},
        {"id": "c2_add", "customer": "GlobalMed", "product": "PlatformCloud", "valid_from": "2025-06-01", "valid_to": "2026-06-01", "qty": "1500", "price": "1020.00", "currency": "USD", "billing_frequency": "annual"},
        # Contraction
        {"id": "c3", "customer": "RetailCorp", "product": "MarketingCloud", "valid_from": "2024-02-01", "valid_to": "2025-02-01", "qty": "3000", "price": "1440.00", "currency": "USD", "billing_frequency": "annual"},
        {"id": "c3_con", "customer": "RetailCorp", "product": "MarketingCloud", "valid_from": "2025-02-01", "valid_to": "2026-02-01", "qty": "2400", "price": "1440.00", "currency": "USD", "billing_frequency": "annual"},
        # Churn
        {"id": "c4", "customer": "LegacyTelco", "product": "SalesCloud", "valid_from": "2024-02-01", "valid_to": "2025-08-01", "qty": "1800", "price": "1200.00", "currency": "USD", "billing_frequency": "annual"},
        # New Logos in FY26
        {"id": "c5", "customer": "AeroDynamics", "product": "PlatformCloud", "valid_from": "2025-04-01", "valid_to": "2026-04-01", "qty": "4500", "price": "1020.00", "currency": "USD", "billing_frequency": "annual"},
        {"id": "c6", "customer": "EuroAuto", "product": "SalesCloud", "valid_from": "2025-05-01", "valid_to": "2026-05-01", "qty": "3200", "price": "1100.00", "currency": "EUR", "billing_frequency": "annual"},
        # Reactivation (active in FY24, lapsed before FY25 end, returned in FY26)
        {"id": "c7_old", "customer": "PacificLogistics", "product": "ServiceCloud", "valid_from": "2024-02-01", "valid_to": "2024-11-01", "qty": "1200", "price": "1140.00", "currency": "USD", "billing_frequency": "annual"},
        {"id": "c7_new", "customer": "PacificLogistics", "product": "ServiceCloud", "valid_from": "2025-09-01", "valid_to": "2026-09-01", "qty": "1600", "price": "1140.00", "currency": "USD", "billing_frequency": "annual"},
    ]
    (SUBLEDGERS / "arr_contracts.json").write_text(json.dumps(arr_lines, indent=2))

    # 3. Headcount Roster (sample engineering & GTM cohort for headcount_v1)
    employees = [
        {"id": "E001", "department": "RnD", "start": "2023-02-01", "annual_salary": "240000.00"},
        {"id": "E002", "department": "RnD", "start": "2024-05-01", "annual_salary": "210000.00"},
        {"id": "E003", "department": "RnD", "start": "2026-04-01", "annual_salary": "225000.00"},
        {"id": "E004", "department": "SalesMktg", "start": "2023-02-01", "end": "2026-09-30", "annual_salary": "195000.00"},
        {"id": "E005", "department": "SalesMktg", "start": "2026-03-01", "annual_salary": "185000.00"},
        {"id": "E006", "department": "CloudOps", "start": "2023-06-01", "annual_salary": "175000.00"},
        {"id": "E007", "department": "GnA", "start": "2023-02-01", "annual_salary": "180000.00"},
    ]
    (SUBLEDGERS / "headcount_roster.json").write_text(json.dumps(employees, indent=2))

    # 4. Senior Notes Debt Schedule (CloudForce $7.5B 4.20% Senior Notes)
    debt = {
        "id": "SENIOR_NOTES_2030",
        "principal": "7500000000.00",
        "rate": "0.042",
        "day_count": "30/360",
        "amortization": "bullet",
        "draws": [],
        "repayments": [{"period": "2026-07", "amount": "500000000.00"}],
    }
    (SUBLEDGERS / "debt_notes.json").write_text(json.dumps(debt, indent=2))

    # 5. Schedules & Revenue Recognition
    schedules = {
        "prepaid": [
            {
                "id": "aws_reserved_fy27",
                "amount": "120000000.00",
                "currency": "USD",
                "start": "2026-02-01",
                "end": "2027-02-01",
                "expense_account": "5010",
                "prepaid_account": "1200",
            }
        ],
        "depreciation": [
            {
                "id": "gpu_cluster_fy26",
                "cost": "180000000.00",
                "salvage": "0.00",
                "currency": "USD",
                "start": "2026-02-01",
                "life_periods": 36,
                "method": "straight_line",
                "expense_account": "6400",
                "accumulated_account": "1510",
            }
        ],
        "accrual_reversing": [
            {
                "id": "q4_audit_fee",
                "amount": "4500000.00",
                "currency": "USD",
                "period": "2026-01",
                "expense_account": "6300",
                "accrual_account": "2100",
            }
        ],
        "revenue_schedules": [
            {
                "id": "ent_apex_fy27",
                "contract": "APEX-2026-001",
                "amount": "12000000.00",
                "currency": "USD",
                "pattern": "straight_line",
                "start": "2026-02-01",
                "end": "2027-02-01",
                "deferred_account": "2200",
                "revenue_account": "4010",
            }
        ],
    }
    (SUBLEDGERS / "schedules.json").write_text(json.dumps(schedules, indent=2))

    # 6. Shared-Service Cost Allocations (IT & Facilities -> Operating Departments)
    allocations = {
        "direct": {
            "pool": "45000000.00",
            "currency": "USD",
            "targets": {"CloudOps": "8500", "RnD": "18000", "SalesMktg": "23500", "GnA": "6000"},
        },
        "stepdown": {
            "currency": "USD",
            "services": [
                {"name": "IT", "cost": "30000000.00", "to": {"Facilities": "10", "RnD": "40", "SalesMktg": "35", "CloudOps": "15"}},
                {"name": "Facilities", "cost": "18000000.00", "to": {"RnD": "40", "SalesMktg": "40", "CloudOps": "20"}},
            ],
        },
        "reciprocal": {
            "currency": "USD",
            "services": [
                {"name": "IT", "cost": "30000000.00", "to": {"Facilities": "10", "RnD": "40", "SalesMktg": "35", "CloudOps": "15"}},
                {"name": "Facilities", "cost": "18000000.00", "to": {"IT": "15", "RnD": "35", "SalesMktg": "35", "CloudOps": "15"}},
            ],
        },
    }
    (SUBLEDGERS / "allocations.json").write_text(json.dumps(allocations, indent=2))
    print(f"Wrote 6 subledger/operator datasets to {SUBLEDGERS.relative_to(BASE)}")


if __name__ == "__main__":
    print("=== CloudForce US (USD) 36-Month Trial Balance ===")
    us_end = simulate_entity_tb(D("1.00"), "trial_balance_us_36m.csv")
    print("\n=== CloudForce EMEA (EUR) 36-Month Trial Balance ===")
    simulate_entity_tb(D("0.28"), "trial_balance_emea_36m.csv")
    print("\n=== FY27 Forecast Inputs & Subledgers ===")
    generate_fy27_inputs(us_end)
    generate_subledgers()
    print(f"\nExact FY26 US ending balances for model.tern calibration:")
    print(f"  Ending AR (1100): {us_end['1100']:.2f} USD")
    print(f"  Ending AP (2000): {-us_end['2000']:.2f} USD")
    print(f"  Ending PP&E (1500): {us_end['1500']:.2f} USD")

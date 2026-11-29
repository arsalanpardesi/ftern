#!/usr/bin/env python3
"""Generate realistic, exact-Decimal datasets for the three specialized ftern notebooks:
  1. notebooks/revenue-recognition/data/   — Multi-element ASC 606 enterprise software contracts & SSP allocations
  2. notebooks/saas-arr/data/ — Multi-currency B2B SaaS recurring contract lines (48 customers, 6 cohorts) & FX rates
  3. notebooks/price-volume-mix/data/      — Multi-product x multi-channel monthly Units & UnitPrice across Actual/Budget/Promo

All monetary values use exact Decimal arithmetic and largest-remainder distribution where totals must tie.
"""
from decimal import Decimal as D, ROUND_HALF_EVEN
import csv
import json
import pathlib

BASE = pathlib.Path(__file__).resolve().parent


def q2(x: D) -> D:
    return x.quantize(D("0.01"), rounding=ROUND_HALF_EVEN)


def distribute_exact(total: D, weights: list[D], scale: int = 2) -> list[D]:
    """Largest-remainder distribution matching ftern_types::distribute."""
    q = D(10) ** -scale
    w_sum = sum(weights, D(0))
    exact = [total * w / w_sum for w in weights]
    floors = [(x / q).to_integral_value(rounding="ROUND_FLOOR") * q for x in exact]
    rem = int(((total - sum(floors, D(0))) / q).to_integral_value(rounding=ROUND_HALF_EVEN))
    fracs = sorted(range(len(weights)), key=lambda i: (-(exact[i] - floors[i]), i))
    out = list(floors)
    for i in range(rem):
        out[fracs[i]] += q
    assert sum(out, D(0)) == total
    return out


# =============================================================================
# 1. ASC 606 REVENUE RECOGNITION DATASET (NovaCloud Inc., FY25: 2025-01..2025-12)
# =============================================================================
def generate_asc606():
    out_dir = BASE / "revenue-recognition" / "data"
    out_dir.mkdir(parents=True, exist_ok=True)

    # 16 realistic enterprise contracts with bundled performance obligations:
    # - SaaS Subscription (straight_line over service term, exact day-of-intersection)
    # - On-Prem Connector License (point_in_time on delivery/activation date)
    # - Implementation / Onboarding (straight_line over 2-4 month delivery window)
    # - Premium 24x7 Support (straight_line over subscription term)
    # Includes mid-month starts (e.g., 2025-01-15, 2025-03-10), multi-year deals (24m),
    # and mid-year contract amendments/upsells.
    raw_contracts = [
        {
            "contract_id": "NC-2025-001", "customer": "Vanguard Logistics", "billed_period": "2025-01",
            "transaction_price": D("648000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Cloud Platform Subscription (12m)", "ssp": D("540000.00"),
                 "pattern": "straight_line", "start": "2025-01-01", "end": "2026-01-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "On-Prem Data Connector License", "ssp": D("90000.00"),
                 "pattern": "point_in_time", "start": "2025-01-01", "recognize_on": "2025-01-15",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "impl", "desc": "Enterprise Onboarding (3m)", "ssp": D("90000.00"),
                 "pattern": "straight_line", "start": "2025-01-01", "end": "2025-04-01",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-002", "customer": "Helios BioLabs", "billed_period": "2025-01",
            "transaction_price": D("1120000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Cloud Platform Subscription (24m)", "ssp": D("960000.00"),
                 "pattern": "straight_line", "start": "2025-01-15", "end": "2027-01-15",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "supp", "desc": "24x7 Validated Support (24m)", "ssp": D("192000.00"),
                 "pattern": "straight_line", "start": "2025-01-15", "end": "2027-01-15",
                 "deferred_account": "2200", "revenue_account": "4040"},
                {"ob_id": "impl", "desc": "GxP Implementation (4m)", "ssp": D("128000.00"),
                 "pattern": "straight_line", "start": "2025-01-15", "end": "2025-05-15",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-003", "customer": "Summit Financial", "billed_period": "2025-02",
            "transaction_price": D("425000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Analytics Cloud (12m)", "ssp": D("360000.00"),
                 "pattern": "straight_line", "start": "2025-02-01", "end": "2026-02-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "FIX Gateway On-Prem License", "ssp": D("75000.00"),
                 "pattern": "point_in_time", "start": "2025-02-01", "recognize_on": "2025-02-10",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "supp", "desc": "Premier Support (12m)", "ssp": D("65000.00"),
                 "pattern": "straight_line", "start": "2025-02-01", "end": "2026-02-01",
                 "deferred_account": "2200", "revenue_account": "4040"},
            ],
        },
        {
            "contract_id": "NC-2025-004", "customer": "Pacific Retail Group", "billed_period": "2025-02",
            "transaction_price": D("288000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Commerce Cloud (12m)", "ssp": D("270000.00"),
                 "pattern": "straight_line", "start": "2025-02-15", "end": "2026-02-15",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "impl", "desc": "POS Connector Setup (2m)", "ssp": D("50000.00"),
                 "pattern": "straight_line", "start": "2025-02-15", "end": "2025-04-15",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-005", "customer": "Atlas Manufacturing", "billed_period": "2025-03",
            "transaction_price": D("510000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "IoT Telemetry Cloud (12m)", "ssp": D("420000.00"),
                 "pattern": "straight_line", "start": "2025-03-01", "end": "2026-03-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "Edge Agent License", "ssp": D("110000.00"),
                 "pattern": "point_in_time", "start": "2025-03-01", "recognize_on": "2025-03-20",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "impl", "desc": "Plant Rollout Services (3m)", "ssp": D("70000.00"),
                 "pattern": "straight_line", "start": "2025-03-01", "end": "2025-06-01",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-006", "customer": "Meridian Health", "billed_period": "2025-03",
            "transaction_price": D("840000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "HIPAA Cloud Suite (18m)", "ssp": D("750000.00"),
                 "pattern": "straight_line", "start": "2025-03-10", "end": "2026-09-10",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "supp", "desc": "Dedicated TAM Support (18m)", "ssp": D("150000.00"),
                 "pattern": "straight_line", "start": "2025-03-10", "end": "2026-09-10",
                 "deferred_account": "2200", "revenue_account": "4040"},
                {"ob_id": "impl", "desc": "EHR Integration (3m)", "ssp": D("100000.00"),
                 "pattern": "straight_line", "start": "2025-03-10", "end": "2025-06-10",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-007", "customer": "Cobalt Energy", "billed_period": "2025-04",
            "transaction_price": D("390000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Grid Analytics Cloud (12m)", "ssp": D("330000.00"),
                 "pattern": "straight_line", "start": "2025-04-01", "end": "2026-04-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "SCADA Bridge License", "ssp": D("100000.00"),
                 "pattern": "point_in_time", "start": "2025-04-01", "recognize_on": "2025-04-05",
                 "deferred_account": "2200", "revenue_account": "4020"},
            ],
        },
        {
            "contract_id": "NC-2025-008", "customer": "Vanguard Logistics (Upsell)", "billed_period": "2025-05",
            "transaction_price": D("180000.00"),
            "obligations": [
                {"ob_id": "saas_add", "desc": "AI Forecasting Add-on (8m co-term)", "ssp": D("160000.00"),
                 "pattern": "straight_line", "start": "2025-05-01", "end": "2026-01-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "impl_add", "desc": "Model Calibration (2m)", "ssp": D("40000.00"),
                 "pattern": "straight_line", "start": "2025-05-01", "end": "2025-07-01",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-009", "customer": "Northstar Telecom", "billed_period": "2025-06",
            "transaction_price": D("950000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Core Platform Subscription (12m)", "ssp": D("780000.00"),
                 "pattern": "straight_line", "start": "2025-06-01", "end": "2026-06-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "On-Prem Billing Connector", "ssp": D("150000.00"),
                 "pattern": "point_in_time", "start": "2025-06-01", "recognize_on": "2025-06-18",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "supp", "desc": "24x7 Telco Support (12m)", "ssp": D("130000.00"),
                 "pattern": "straight_line", "start": "2025-06-01", "end": "2026-06-01",
                 "deferred_account": "2200", "revenue_account": "4040"},
            ],
        },
        {
            "contract_id": "NC-2025-010", "customer": "Redwood Capital", "billed_period": "2025-07",
            "transaction_price": D("312000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Portfolio Cloud (12m)", "ssp": D("280000.00"),
                 "pattern": "straight_line", "start": "2025-07-01", "end": "2026-07-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "impl", "desc": "Data Migration (2m)", "ssp": D("60000.00"),
                 "pattern": "straight_line", "start": "2025-07-01", "end": "2025-09-01",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-011", "customer": "Orion Aerospace", "billed_period": "2025-08",
            "transaction_price": D("720000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "GovCloud Subscription (12m)", "ssp": D("600000.00"),
                 "pattern": "straight_line", "start": "2025-08-15", "end": "2026-08-15",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "Air-Gapped Key Server License", "ssp": D("120000.00"),
                 "pattern": "point_in_time", "start": "2025-08-15", "recognize_on": "2025-08-25",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "supp", "desc": "Cleared Support (12m)", "ssp": D("80000.00"),
                 "pattern": "straight_line", "start": "2025-08-15", "end": "2026-08-15",
                 "deferred_account": "2200", "revenue_account": "4040"},
            ],
        },
        {
            "contract_id": "NC-2025-012", "customer": "Cascade Foods", "billed_period": "2025-09",
            "transaction_price": D("240000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Supply Chain Cloud (12m)", "ssp": D("225000.00"),
                 "pattern": "straight_line", "start": "2025-09-01", "end": "2026-09-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "impl", "desc": "ERP Integration (3m)", "ssp": D("45000.00"),
                 "pattern": "straight_line", "start": "2025-09-01", "end": "2025-12-01",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-013", "customer": "Apex Insurance", "billed_period": "2025-10",
            "transaction_price": D("580000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Actuarial Cloud (12m)", "ssp": D("480000.00"),
                 "pattern": "straight_line", "start": "2025-10-01", "end": "2026-10-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "On-Prem Policy Engine", "ssp": D("120000.00"),
                 "pattern": "point_in_time", "start": "2025-10-01", "recognize_on": "2025-10-12",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "supp", "desc": "Premier Support (12m)", "ssp": D("60000.00"),
                 "pattern": "straight_line", "start": "2025-10-01", "end": "2026-10-01",
                 "deferred_account": "2200", "revenue_account": "4040"},
            ],
        },
        {
            "contract_id": "NC-2025-014", "customer": "Stratos Media", "billed_period": "2025-11",
            "transaction_price": D("360000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Audience Cloud (12m)", "ssp": D("340000.00"),
                 "pattern": "straight_line", "start": "2025-11-01", "end": "2026-11-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "impl", "desc": "CDP Onboarding (2m)", "ssp": D("60000.00"),
                 "pattern": "straight_line", "start": "2025-11-01", "end": "2026-01-01",
                 "deferred_account": "2210", "revenue_account": "4030"},
            ],
        },
        {
            "contract_id": "NC-2025-015", "customer": "Vertex Automotive", "billed_period": "2025-12",
            "transaction_price": D("690000.00"),
            "obligations": [
                {"ob_id": "saas", "desc": "Connected Fleet Cloud (12m)", "ssp": D("550000.00"),
                 "pattern": "straight_line", "start": "2025-12-01", "end": "2026-12-01",
                 "deferred_account": "2200", "revenue_account": "4010"},
                {"ob_id": "lic", "desc": "CAN-Bus Telemetry License", "ssp": D("140000.00"),
                 "pattern": "point_in_time", "start": "2025-12-01", "recognize_on": "2025-12-15",
                 "deferred_account": "2200", "revenue_account": "4020"},
                {"ob_id": "supp", "desc": "24x7 Fleet Support (12m)", "ssp": D("90000.00"),
                 "pattern": "straight_line", "start": "2025-12-01", "end": "2026-12-01",
                 "deferred_account": "2200", "revenue_account": "4040"},
            ],
        },
    ]

    csv_rows = []
    schedules = []
    for c in raw_contracts:
        ssps = [ob["ssp"] for ob in c["obligations"]]
        allocated = distribute_exact(c["transaction_price"], ssps, scale=2)
        ssp_total = sum(ssps, D(0))
        discount_pct = ((ssp_total - c["transaction_price"]) / ssp_total * D(100)).quantize(D("0.01"), ROUND_HALF_EVEN)
        for ob, alloc in zip(c["obligations"], allocated):
            sched_id = f"{c['contract_id']}_{ob['ob_id']}"
            csv_rows.append({
                "schedule_id": sched_id,
                "contract_id": c["contract_id"],
                "customer": c["customer"],
                "billed_period": c["billed_period"],
                "obligation": ob["desc"],
                "pattern": ob["pattern"],
                "start": ob["start"],
                "end": ob.get("end", ""),
                "recognize_on": ob.get("recognize_on", ""),
                "ssp": f"{ob['ssp']:.2f}",
                "contract_price": f"{c['transaction_price']:.2f}",
                "bundle_discount_pct": f"{discount_pct:.2f}",
                "allocated_price": f"{alloc:.2f}",
                "deferred_account": ob["deferred_account"],
                "revenue_account": ob["revenue_account"],
            })
            item = {
                "id": sched_id,
                "contract": c["contract_id"],
                "customer": c["customer"],
                "billed_period": c["billed_period"],
                "amount": f"{alloc:.2f}",
                "currency": "USD",
                "pattern": ob["pattern"],
                "start": ob["start"],
                "deferred_account": ob["deferred_account"],
                "revenue_account": ob["revenue_account"],
            }
            if ob["pattern"] == "straight_line":
                item["end"] = ob["end"]
            else:
                item["recognize_on"] = ob["recognize_on"]
            schedules.append(item)

    with open(out_dir / "contracts.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(csv_rows[0].keys()))
        w.writeheader()
        w.writerows(csv_rows)

    (out_dir / "revenue_schedules.json").write_text(json.dumps(schedules, indent=2) + "\n")
    print(f"ASC 606: wrote {len(raw_contracts)} contracts / {len(schedules)} performance obligations -> {out_dir}")


# =============================================================================
# 2. SAAS ARR & COHORT RETENTION DATASET (Meridian SaaS, FY24-FY25)
# =============================================================================
def generate_saas_arr():
    out_dir = BASE / "saas-arr" / "data"
    out_dir.mkdir(parents=True, exist_ok=True)

    # Monthly closing FX rates (EUR/USD and GBP/USD) across 2024-01..2025-12
    # Realistic modest FX drift so constant vs reported ARR bridge shows a clear FX step.
    fx_rates = []
    eur_start, gbp_start = D("1.0850"), D("1.2650")
    for idx in range(24):
        y = 2024 + idx // 12
        m = 1 + idx % 12
        vf = f"{y:04d}-{m:02d}-01"
        vt = f"{y + 1:04d}-01-01" if m == 12 else f"{y:04d}-{m + 1:02d}-01"
        # Deterministic smooth drift: EUR 1.085 -> 1.131, GBP 1.265 -> 1.311
        eur_r = (eur_start + D("0.0020") * idx).quantize(D("0.0001"), ROUND_HALF_EVEN)
        gbp_r = (gbp_start + D("0.0020") * idx).quantize(D("0.0001"), ROUND_HALF_EVEN)
        fx_rates.append({"base": "EUR", "quote": "USD", "type": "closing", "valid_from": vf, "valid_to": vt, "price": str(eur_r)})
        fx_rates.append({"base": "GBP", "quote": "USD", "type": "closing", "valid_from": vf, "valid_to": vt, "price": str(gbp_r)})

    (out_dir / "fx_rates.json").write_text(json.dumps(fx_rates, indent=2) + "\n")

    # 36 realistic customers across 3 segments (Enterprise, MidMarket, SMB), 3 currencies (USD, EUR, GBP),
    # 3 billing frequencies (annual, quarterly, monthly), 6 cohorts, plus usage_variable overage lines
    # and win-back reactivations!
    lines = []
    lid = 0

    def add(customer, segment, product, vf, vt, qty, price, ccy="USD", freq="annual", cls="committed"):
        nonlocal lid
        lid += 1
        lines.append({
            "id": f"rl_{lid:03d}",
            "customer": customer,
            "segment": segment,
            "product": product,
            "class": cls,
            "valid_from": vf,
            "valid_to": vt,
            "qty": str(qty),
            "price": f"{D(str(price)):.2f}",
            "currency": ccy,
            "billing_frequency": freq,
        })

    # --- Cohort 1: 2024-01 (Existing base entering FY25) ---
    # Enterprise (strong expansion, high GRR)
    add("ApexBank", "Enterprise", "CorePlatform", "2024-01-01", "2025-01-01", 400, 1200, "USD", "annual")
    add("ApexBank", "Enterprise", "CorePlatform", "2025-01-01", "2026-01-01", 520, 1250, "USD", "annual")  # expansion (seats + price)
    add("ApexBank", "Enterprise", "AIUsage", "2025-01-01", "2026-01-01", 1, 6500, "USD", "monthly", "usage_variable")

    add("GlobalMed", "Enterprise", "CorePlatform", "2024-01-01", "2026-01-01", 350, 1200, "USD", "annual")
    add("GlobalMed", "Enterprise", "AnalyticsAddOn", "2025-04-01", "2026-04-01", 350, 360, "USD", "annual")  # cross-sell Q2

    add("NordicFreight", "Enterprise", "CorePlatform", "2024-01-01", "2025-01-01", 300, 1100, "EUR", "annual")
    add("NordicFreight", "Enterprise", "CorePlatform", "2025-01-01", "2026-01-01", 360, 1100, "EUR", "annual")  # EUR expansion

    add("ThamesInsure", "Enterprise", "CorePlatform", "2024-01-01", "2026-01-01", 260, 950, "GBP", "annual")  # GBP flat

    add("PacificGrid", "Enterprise", "CorePlatform", "2024-01-01", "2025-01-01", 300, 1200, "USD", "annual")
    add("PacificGrid", "Enterprise", "CorePlatform", "2025-01-01", "2026-01-01", 250, 1200, "USD", "annual")  # contraction

    add("SummitAero", "Enterprise", "CorePlatform", "2024-01-01", "2025-07-01", 220, 1200, "USD", "annual")  # churned Q3

    # MidMarket (mixed expansion, contraction, 1 churn, 1 reactivation!)
    add("BeaconRetail", "MidMarket", "CorePlatform", "2024-01-01", "2025-01-01", 120, 300, "USD", "quarterly")
    add("BeaconRetail", "MidMarket", "CorePlatform", "2025-01-01", "2026-01-01", 150, 300, "USD", "quarterly")  # expansion

    add("AlpineLogistics", "MidMarket", "CorePlatform", "2024-01-01", "2025-01-01", 100, 280, "EUR", "quarterly")
    add("AlpineLogistics", "MidMarket", "CorePlatform", "2025-01-01", "2026-01-01", 85, 280, "EUR", "quarterly")  # contraction

    add("HarborHealth", "MidMarket", "CorePlatform", "2024-01-01", "2024-09-01", 90, 300, "USD", "quarterly")  # churned in 2024
    add("HarborHealth", "MidMarket", "CorePlatform", "2025-05-01", "2026-05-01", 110, 300, "USD", "quarterly")  # REACTIVATED in May 2025!

    add("MetroMedia", "MidMarket", "CorePlatform", "2024-01-01", "2025-04-01", 80, 300, "USD", "quarterly")  # churned Q2 2025

    add("CelticFoods", "MidMarket", "CorePlatform", "2024-01-01", "2026-01-01", 95, 250, "GBP", "quarterly")

    # SMB (monthly billing, higher churn, 1 reactivation)
    add("BrightDesk", "SMB", "StarterCloud", "2024-01-01", "2026-01-01", 40, 80, "USD", "monthly")
    add("SwiftPrint", "SMB", "StarterCloud", "2024-01-01", "2025-03-01", 35, 80, "USD", "monthly")  # churned Q1 2025
    add("GreenLeaf", "SMB", "StarterCloud", "2024-01-01", "2025-01-01", 50, 80, "USD", "monthly")
    add("GreenLeaf", "SMB", "StarterCloud", "2025-01-01", "2026-01-01", 38, 80, "USD", "monthly")  # contraction
    add("UrbanRoast", "SMB", "StarterCloud", "2024-01-01", "2024-10-01", 30, 80, "USD", "monthly")  # churned late 2024
    add("UrbanRoast", "SMB", "StarterCloud", "2025-08-01", "2026-08-01", 45, 80, "USD", "monthly")  # REACTIVATED Aug 2025!
    add("PixelCraft", "SMB", "StarterCloud", "2024-01-01", "2025-09-01", 28, 80, "USD", "monthly")  # churned Q3 2025

    # --- Cohort 2: 2024-04 ---
    add("OrionCapital", "Enterprise", "CorePlatform", "2024-04-01", "2025-04-01", 280, 1200, "USD", "annual")
    add("OrionCapital", "Enterprise", "CorePlatform", "2025-04-01", "2026-04-01", 340, 1250, "USD", "annual")
    add("OrionCapital", "Enterprise", "AIUsage", "2025-04-01", "2026-04-01", 1, 4500, "USD", "monthly", "usage_variable")

    add("RheinAuto", "MidMarket", "CorePlatform", "2024-04-01", "2026-04-01", 110, 290, "EUR", "quarterly")
    add("BlueSkyLabs", "MidMarket", "CorePlatform", "2024-04-01", "2025-10-01", 75, 300, "USD", "quarterly")  # churned Q4 2025
    add("CraftWorks", "SMB", "StarterCloud", "2024-04-01", "2026-04-01", 45, 80, "USD", "monthly")
    add("PulseFit", "SMB", "StarterCloud", "2024-04-01", "2025-06-01", 32, 80, "USD", "monthly")  # churned Q2 2025

    # --- Cohort 3: 2024-07 ---
    add("VeritasPharma", "Enterprise", "CorePlatform", "2024-07-01", "2025-07-01", 310, 1200, "USD", "annual")
    add("VeritasPharma", "Enterprise", "CorePlatform", "2025-07-01", "2026-07-01", 400, 1200, "USD", "annual")  # expansion

    add("SolsticeSolar", "MidMarket", "CorePlatform", "2024-07-01", "2026-07-01", 130, 300, "USD", "quarterly")
    add("SolsticeSolar", "MidMarket", "AnalyticsAddOn", "2025-07-01", "2026-07-01", 130, 90, "USD", "quarterly")
    add("ClearPath", "SMB", "StarterCloud", "2024-07-01", "2026-07-01", 50, 80, "USD", "monthly")
    add("SparkStudio", "SMB", "StarterCloud", "2024-07-01", "2025-05-01", 25, 80, "USD", "monthly")

    # --- Cohort 4: 2024-10 ---
    add("TitanMining", "Enterprise", "CorePlatform", "2024-10-01", "2025-10-01", 250, 1200, "USD", "annual")
    add("TitanMining", "Enterprise", "CorePlatform", "2025-10-01", "2026-10-01", 300, 1260, "USD", "annual")
    add("AlbionBank", "MidMarket", "CorePlatform", "2024-10-01", "2026-10-01", 120, 260, "GBP", "quarterly")
    add("FreshCart", "SMB", "StarterCloud", "2024-10-01", "2026-10-01", 42, 80, "USD", "monthly")

    # --- Cohort 5: 2025-01 (New logos in Q1 2025) ---
    add("QuantumLogistics", "Enterprise", "CorePlatform", "2025-01-15", "2026-01-15", 320, 1250, "USD", "annual")
    add("QuantumLogistics", "Enterprise", "AIUsage", "2025-06-01", "2026-06-01", 1, 5000, "USD", "monthly", "usage_variable")
    add("EuroTelecom", "Enterprise", "CorePlatform", "2025-02-01", "2026-02-01", 290, 1150, "EUR", "annual")
    add("SilverLine", "MidMarket", "CorePlatform", "2025-02-01", "2026-02-01", 115, 310, "USD", "quarterly")
    add("CloudBistro", "SMB", "StarterCloud", "2025-03-01", "2026-03-01", 48, 85, "USD", "monthly")

    # --- Cohort 6: 2025-04..2025-11 (New logos across Q2-Q4 2025) ---
    add("VanguardBio", "Enterprise", "CorePlatform", "2025-04-10", "2026-04-10", 380, 1250, "USD", "annual")
    add("RedwoodEnergy", "MidMarket", "CorePlatform", "2025-05-01", "2026-05-01", 140, 310, "USD", "quarterly")
    add("CrownRetail", "MidMarket", "CorePlatform", "2025-06-01", "2026-06-01", 105, 270, "GBP", "quarterly")
    add("NovaRobotics", "Enterprise", "CorePlatform", "2025-07-01", "2026-07-01", 420, 1300, "USD", "annual")
    add("NovaRobotics", "Enterprise", "AIUsage", "2025-09-01", "2026-09-01", 1, 7200, "USD", "monthly", "usage_variable")
    add("KestrelAviation", "MidMarket", "CorePlatform", "2025-08-01", "2026-08-01", 125, 310, "USD", "quarterly")
    add("LumenDesign", "SMB", "StarterCloud", "2025-09-01", "2026-09-01", 55, 85, "USD", "monthly")
    add("HeliosFinance", "Enterprise", "CorePlatform", "2025-10-01", "2026-10-01", 450, 1300, "USD", "annual")
    add("BalticShipping", "MidMarket", "CorePlatform", "2025-11-01", "2026-11-01", 130, 300, "EUR", "quarterly")

    (out_dir / "recurring_lines.json").write_text(json.dumps(lines, indent=2) + "\n")
    with open(out_dir / "recurring_lines.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(lines[0].keys()))
        w.writeheader()
        w.writerows(lines)

    customers = sorted({x["customer"] for x in lines})
    print(f"SaaS ARR: wrote {len(lines)} recurring lines across {len(customers)} customers & {len(fx_rates)} FX rates -> {out_dir}")


# =============================================================================
# 3. PRICE-VOLUME-MIX (PVM) DATASET (FY25: 6 Products x 3 Channels x 12 Months)
# =============================================================================
def generate_pvm():
    out_dir = BASE / "price-volume-mix" / "data"
    out_dir.mkdir(parents=True, exist_ok=True)

    months = [f"2025-{m:02d}" for m in range(1, 13)]
    products = ["EnterpriseSuite", "ProTier", "StarterTier", "AnalyticsAddon", "AIAddon", "SupportPlan"]
    channels = ["Direct", "Partner", "SelfServe"]

    # Base monthly Budget units & ASP (USD/pkg) per (Product, Channel)
    base_units = {
        "EnterpriseSuite": {"Direct": 420, "Partner": 180, "SelfServe": 20},
        "ProTier":         {"Direct": 650, "Partner": 520, "SelfServe": 900},
        "StarterTier":     {"Direct": 180, "Partner": 320, "SelfServe": 2400},
        "AnalyticsAddon":  {"Direct": 310, "Partner": 210, "SelfServe": 340},
        "AIAddon":         {"Direct": 190, "Partner": 110, "SelfServe": 160},
        "SupportPlan":     {"Direct": 360, "Partner": 240, "SelfServe": 180},
    }
    base_price = {
        "EnterpriseSuite": {"Direct": D("1850.00"), "Partner": D("1620.00"), "SelfServe": D("1750.00")},
        "ProTier":         {"Direct": D("480.00"),  "Partner": D("420.00"),  "SelfServe": D("450.00")},
        "StarterTier":     {"Direct": D("140.00"),  "Partner": D("125.00"),  "SelfServe": D("130.00")},
        "AnalyticsAddon":  {"Direct": D("320.00"),  "Partner": D("280.00"),  "SelfServe": D("300.00")},
        "AIAddon":         {"Direct": D("650.00"),  "Partner": D("580.00"),  "SelfServe": D("600.00")},
        "SupportPlan":     {"Direct": D("260.00"),  "Partner": D("220.00"),  "SelfServe": D("240.00")},
    }
    # Seasonal volume curve across Q1..Q4
    season = [D("0.92"), D("0.94"), D("0.98"), D("0.97"), D("0.99"), D("1.03"),
              D("0.98"), D("1.00"), D("1.04"), D("1.06"), D("1.10"), D("1.18")]

    # Actual vs Budget story:
    # - Positive Mix Shift: EnterpriseSuite (+16% Direct) and AIAddon (+38% overall) surged!
    # - StarterTier SelfServe softened (-11% volume) and faced competitive discounting (-$12/pkg)
    # - Mid-year list price increase in H2 (Jul-Dec) on EnterpriseSuite (+$90/pkg) & AIAddon (+$50/pkg)
    # - Partner channel saw slight discount pressure (-3% price) to win volume (+6% volume)
    def actual_adj(prod, ch, m_idx):
        v_mult = D("1.00")
        p_delta = D("0.00")
        if prod == "EnterpriseSuite":
            v_mult = D("1.16") if ch == "Direct" else (D("1.08") if ch == "Partner" else D("1.00"))
            p_delta = D("90.00") if m_idx >= 6 else D("25.00")
        elif prod == "AIAddon":
            v_mult = D("1.42") if ch == "Direct" else D("1.30")
            p_delta = D("50.00") if m_idx >= 6 else D("15.00")
        elif prod == "ProTier":
            v_mult = D("1.04") if ch != "SelfServe" else D("0.97")
            p_delta = D("-10.00") if ch == "Partner" else D("5.00")
        elif prod == "StarterTier":
            v_mult = D("0.89") if ch == "SelfServe" else D("0.94")
            p_delta = D("-12.00") if ch == "SelfServe" else D("-5.00")
        elif prod == "AnalyticsAddon":
            v_mult = D("1.09")
            p_delta = D("10.00") if ch == "Direct" else D("-8.00")
        elif prod == "SupportPlan":
            v_mult = D("1.12") if ch == "Direct" else D("1.03")
            p_delta = D("12.00") if m_idx >= 6 else D("0.00")
        return v_mult, p_delta

    for ver in ("Budget", "Actual"):
        u_rows = []
        p_rows = []
        for m_idx, ym in enumerate(months):
            s = season[m_idx]
            for prod in products:
                for ch in channels:
                    bu = (D(base_units[prod][ch]) * s).quantize(D("1"), ROUND_HALF_EVEN)
                    bp = base_price[prod][ch]
                    if ver == "Budget":
                        u, p = bu, bp
                    else:
                        vm, pd = actual_adj(prod, ch, m_idx)
                        u = (bu * vm).quantize(D("1"), ROUND_HALF_EVEN)
                        p = q2(bp + pd)
                    u_rows.append({"Product": prod, "Channel": ch, "Time": ym, "value": str(u)})
                    p_rows.append({"Product": prod, "Channel": ch, "Time": ym, "value": f"{p:.2f}"})

        for name, rows in ((f"units_{ver.lower()}.csv", u_rows), (f"price_{ver.lower()}.csv", p_rows)):
            with open(out_dir / name, "w", newline="") as f:
                w = csv.DictWriter(f, fieldnames=["Product", "Channel", "Time", "value"])
                w.writeheader()
                w.writerows(rows)

    print(f"PVM: wrote Budget & Actual Units/UnitPrice ({len(months)*len(products)*len(channels)} cells each) -> {out_dir}")


if __name__ == "__main__":
    generate_asc606()
    generate_saas_arr()
    generate_pvm()

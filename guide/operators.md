# Operators

ftern has 27 built-in operators. Each one checks an identity, a rule that must hold for the result to be right. If the identity holds, the reply says `identity_ok: true`. If it can't hold, the operator returns an `FTERN_*` error, or for reports such as a cash break or a tie-out difference, it shows the difference with `status: break`. It never adds a plug to force a match.

Run an operator from the CLI, an agent or a binding:

```sh
ftern --ws plan.ftern run pvm_v1 --arg volume=Units --arg rate=Price --arg left=Actual --arg right=Budget --arg mix=Product
ftern --ws plan.ftern run balance_sheet_v1 --args '{"book": "mgmt", "period": "2026-12", "version": "Budget"}'
```

`ftern tools` (or the `tools` agent verb) lists every operator with its identity and an example argument set. Every reply opens with a summary. Detail rows are paged with the `detail` verb, and lineage rows come from `lineage`.

## Ledger and close

| Operator | Identity | Example arguments |
|---|---|---|
| `trial_balance_v1` | Σ debit = Σ credit | `{"book": "mgmt", "period": "2026-06"}` |
| `close_period_v1` | closing entry net = net income | `{"book": "mgmt", "entity": "US", "period": "2026-06", "post": false}` |
| `tie_out_v1` | reports difference; never adjusts | `{"book": "mgmt", "entity": "US", "accounts": ["1100"], "period": "2026-06", "subledger_total": "1000.00"}` |
| `recognize_revenue_v1` | schedules sum to their price; nothing recognized twice | `{"book": "mgmt", "entity": "US", "period": "2026-06", "schedules": []}` |
| `schedule_v1` | each schedule sums exactly to its total; nothing generated twice | `{"book": "mgmt", "entity": "US", "period": "2026-06", "kind": "prepaid", "items": [{"id": "ins", "amount": "1200.00", "currency": "USD", "start": "2026-01-01", "end": "2027-01-01", "expense_account": "6100", "prepaid_account": "1300"}]}` |

## Statements and cash

| Operator | Identity | Example arguments |
|---|---|---|
| `income_statement_v1` | NetIncome line = ledger net income | `{"book": "mgmt", "from": "2026-01", "to": "2026-06", "version": "Fcst06"}` |
| `balance_sheet_v1` | assets = liabilities + equity; CYE = YTD net income | `{"book": "mgmt", "period": "2026-06"}` |
| `cash_flow_indirect_v1` | net change in cash = movement of cash accounts (a miss is status break) | `{"book": "mgmt", "from": "2026-01", "to": "2026-06"}` |
| `cash_flow_direct_v1` | Σ direct lines = change in cash | `{"book": "mgmt", "from": "2026-01", "to": "2026-06"}` |
| `cash_forecast_v1` | opening + receipts − disbursements = closing | `{"book": "mgmt", "from": "2026-07", "to": "2026-12", "version": "Fcst06"}` |
| `plan_postings_v1` | every plan entry balances | `{"version": "Fcst06", "book": "mgmt"}` |

## Variance and forecasting

| Operator | Identity | Example arguments |
|---|---|---|
| `variance_explain_v1` | Σ contributions = total variance | `{"measure": "Revenue", "left": "Fcst06", "right": "Budget26", "dim": "Product"}` |
| `pvm_v1` | volume + rate + cross = total | `{"volume": "Units", "rate": "Price", "left": "Actual", "right": "Budget26", "mix": "Product"}` |
| `waterfall_v1` | opening + steps = close | `{"opening": "100", "steps": [["a", "10"]], "currency": "USD"}` |
| `sensitivity_v1` | grid: base + delta = value; tornado: swing = \|high − low\| | `{"measure": "Revenue", "version": "Budget", "drivers": [{"input": "SeatPrice", "mode": "adjust", "values": ["-10%", "0%", "10%"]}]}` |
| `review_v1` | close & plan health pack: checks, audit chain, three-statement ties, and material variances | `{"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget"}` |
| `rolling_forecast_v1` | horizon total = actual part + forecast part | `{"measure": "Revenue", "actual": "Actual", "forecast": "Fcst06"}` |

## Allocation

| Operator | Identity | Example arguments |
|---|---|---|
| `allocate_v1` | Σ parts = pool (largest remainder) | `{"pool": "100.00", "targets": {"a": "1", "b": "2"}, "currency": "USD"}` |
| `allocate_stepdown_v1` | Σ to production = Σ service cost | `{"services": [{"name": "IT", "cost": "100", "to": {"Ops": "1"}}], "currency": "USD"}` |
| `allocate_reciprocal_v1` | Σ to production = Σ service cost (exact solve) | `{"services": [], "currency": "USD"}` |

## SaaS, people and debt

| Operator | Identity | Example arguments |
|---|---|---|
| `arr_bridge_v1` | S + new + expansion + reactivation − contraction − churn (+ fx) = E | `{"lines": [], "from": "2025-12-31", "to": "2026-12-31", "currency": "USD"}` |
| `retention_v1` | cohort grid | `{"lines": [], "from": "2026-01", "to": "2026-12", "currency": "USD"}` |
| `tie_arr_to_revenue_v1` | buckets = gap | `{"arr": "1000", "recurring_revenue": "900", "timing": "50", "nonrecurring": "0", "usage": "20", "currency": "USD"}` |
| `headcount_v1` | closing = opening + hires − terms; Σ people = department cost | `{"employees": [], "from": "2026-01", "to": "2026-12", "currency": "USD"}` |
| `debt_schedule_v1` | opening + draws − repayments = closing | `{"instrument": {"principal": "1000"}, "from": "2026-01", "to": "2026-12", "currency": "USD"}` |

## Currency and consolidation

| Operator | Identity | Example arguments |
|---|---|---|
| `fx_remeasure_v1` | monetary balances = transaction balance × closing rate | `{"book": "mgmt", "entity": "UK", "period": "2026-06"}` |
| `fx_translate_v1` | CTA by balancing = CTA by formula | `{"book": "uk.mgmt", "entity": "UK", "period": "2026-06", "to": "USD"}` |
| `fx_variance_v1` | operational + fx = total | `{"actual": "100", "plan": "90", "actual_rate": "1.3", "plan_rate": "1.25", "currency": "USD"}` |
| `consolidate_v1` | consolidated TB balances; IC breaks reported, not plugged | `{"group": "US", "period": "2026-06", "currency": "USD", "books": {"US": "us.mgmt", "UK": "uk.mgmt"}}` |

Operator names carry a rule version (`_v1`). A released version never changes behaviour. A change in behaviour ships as `_v2` alongside `_v1`.

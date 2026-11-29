# Ledger and statements

ftern has a real double-entry ledger. Actuals and plans both land in it as
journal entries, and the statements are read from it. That is why the
statements tie.

## Accounts

The chart of accounts is a dimension named `Account`. Each member declares
its `type` (`asset`, `contra_asset`, `liability`, `equity`, `revenue`,
`contra_revenue`, `expense`, …), its cash-flow class (`cf_class`), and tags
such as `cash`, `retained_earnings` and `current_year_earnings`:

```tern
dimension Account {
  member "1000" name "Cash"                  { type: asset, cf_class: cash, monetary: true, tags: "cash" }
  member "3100" name "Retained earnings"     { type: equity, cf_class: financing, tags: "retained_earnings" }
  member "3200" name "Current year earnings" { type: equity, cf_class: financing, tags: "current_year_earnings" }
  member "4000" name "Subscription revenue"  { type: revenue }
}
```

## Posting journals

```sh
ftern --ws plan.ftern post entries.json
```

```json
[{"book": "mgmt", "entity": "US", "period": "2026-01", "currency": "USD",
  "lines": [{"account": "1000", "debit": "100.00"}, {"account": "3000", "credit": "100.00"}]}]
```

- A batch posts all or none. Every entry must balance (`FTERN_UNBALANCED`).
- Amounts are exact decimal strings. Fractional JSON numbers are refused.
- A line may carry `dims` (for example `{"Product": "Core"}`) and a `memo`.
- Posting into a `hard_closed` period is refused (`FTERN_PERIOD_LOCK`).
- Entries are never edited. A correction is a reversal plus a new entry.
- The `post` verb accepts `dry_run`, which validates without writing.

## Loading a trial balance

```sh
ftern --ws plan.ftern load-tb tb.csv --book mgmt      # columns: period,account,balance
```

Give balance-sheet accounts as cumulative balances and income-statement accounts
year to date, before the close. The loader turns them into one entry per period
holding that period's activity, and at each fiscal-year boundary posts a close
entry, dated in the closed year's last period, that moves the year's profit to
retained earnings. Afterwards `trial_balance_v1` reproduces the source trial
balance exactly. An unbalanced trial balance is refused.

`trial_balance_v1` also takes a `version`: for a plan version it shows actual
balances before the plan starts, plus the plan's entries, as the statements do. Account maps, period
status, rates, ownership and members are loaded through the `data` verb (see
[agents](agents.md)).

## Close

```sh
ftern --ws plan.ftern close mgmt 2026-06 --status soft_closed   # open, soft_closed, hard_closed
ftern --ws plan.ftern run close_period_v1 --arg book=mgmt --arg entity=US --arg period=2026-06
```

`close_period_v1` proposes the closing entry. Revenue and expense accounts
close into `current_year_earnings`, and at year end into `retained_earnings`.
The net of the entry must equal net income, or the operator fails.

## Subledgers and schedules

| Operator | What it does |
|---|---|
| `tie_out_v1` | Compares a subledger total with the GL balance and reports the difference. It never adjusts either side. |
| `schedule_v1` | Prepaid, reversing accrual and depreciation schedules. Each schedule sums exactly to its total. |
| `recognize_revenue_v1` | Revenue recognition schedules (ASC 606 style). Each schedule sums to its price, and nothing is recognized twice. |

## Three-statement plans

A model's `post` rules turn measures into plan journal entries, and
`statement` declarations define how lines are presented:

```tern
post Revenue     dr AccountsReceivable cr SubscriptionRevenue dims [Product]
post Collections dr Cash               cr AccountsReceivable  dims [Product]

statement IncomeStatement kind income {
  line Revenue = accounts(type: [revenue, contra_revenue])
  line Payroll = accounts(keys: ["5000"])
  subtotal EBITDA = Revenue - Payroll
  metric EbitdaMargin = EBITDA / Revenue format percent
}
```

```sh
ftern --ws plan.ftern run plan_postings_v1 --arg version=Budget --arg book=mgmt
ftern --ws plan.ftern run income_statement_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12 --arg version=Budget
ftern --ws plan.ftern run balance_sheet_v1 --arg book=mgmt --arg period=2026-12 --arg version=Budget
ftern --ws plan.ftern run cash_flow_indirect_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12 --arg version=Budget --arg strict=true
ftern --ws plan.ftern run cash_flow_direct_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12
```

| Statement | Identity |
|---|---|
| Income statement | The net income line equals ledger net income (closing entries excluded) |
| Balance sheet | Assets = liabilities + equity. Unclosed current-year earnings are shown inside equity. |
| Cash flow, indirect | Net change in cash = movement of the cash accounts. A miss is shown as `status: break`, never plugged. With `strict: true` it is an error. |
| Cash flow, direct | The direct lines sum to the change in cash |

Statement amounts use presentation sign, and every amount line in a statement
has one scale.

## Cash and debt

- `cash_forecast_v1`: opening + receipts − disbursements = closing, by
  period.
- `debt_schedule_v1`: opening + draws − repayments = closing per period, with
  interest accrued and paid.
- Working-capital helpers in Tern: `collections_dso`, `payments_dpo`,
  `inventory_dio`, `deferred_billing`.

## Currency and consolidation

- Rates are loaded with the `data` verb (`kind: rates`). Conversion is always
  explicit (`fx()` in Tern), and a missing or conflicting rate is `FTERN_RATE`.
- `fx_remeasure_v1` remeasures monetary balances at the closing rate.
- `fx_translate_v1` translates at current rates and checks CTA two ways.
- `fx_variance_v1` splits a variance into an operational part and an FX part.
- `consolidate_v1` consolidates a group. It handles ownership and the full,
  proportionate and equity methods, NCI, investment elimination and
  intercompany elimination. Intercompany breaks are reported, not plugged.
  Ownership cycles are errors.

See [operators](operators.md) for every identity and example arguments.

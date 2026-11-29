# Data: Charles River Home Furnishings, Inc.

**Licence: [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).** These files
are third-party data, not part of ftern's Apache-2.0 code. The licence applies to them, and
to the figures derived from them in this folder's notebook and agent demo.

## Source and attribution

- **Dataset:** Charles River Home Furnishings, Inc., by Mauricio Codesso.
  Copyright (c) 2026 Mauricio Codesso.
- **Site:** <https://charlesriver.accountinganalyticshub.com>
  ([Trial Balance by Period](https://charlesriver.accountinganalyticshub.com/docs/analytics/reports/trial-balance-by-period),
  [licence](https://charlesriver.accountinganalyticshub.com/docs/technical/license)).
- **Repository:** <https://github.com/mmcodesso/CharlesRiver_Database>, release `v2027.1`.
- **Licence:** Creative Commons Attribution-ShareAlike 4.0 International.

Charles River is a **fictional** company with **synthetic** records, created for accounting
education. No figure here describes a real business.

## Files

| File | What it is | Changes from the source |
|---|---|---|
| `trial-balance-by-period.csv` | The *Trial Balance by Period* report: debits, credits and net per account and fiscal period, January 2024 to February 2027 | None |
| `opening_balance_entry.csv` | The opening balance journal entry (1 January 2024), 18 lines | Extracted from `GLEntry` and `JournalEntry`; columns reduced |
| `year_end_close_entries.csv` | The six year-end close entries (FY2024 to FY2026, two per year), 134 lines | Extracted from `GLEntry` and `JournalEntry`; columns reduced |
| `sales_volume_by_month.csv` | Units (or billed hours) and net sales per product line and month, FY2024 to FY2026 | Aggregated: GL revenue lines for accounts 4010 to 4040 and 4080, joined to their invoice lines for quantities |

`../extract_source_data.py` rebuilds the three extracts from the release's CSV files. It
first checks that the release's general ledger reproduces `trial-balance-by-period.csv` to
the cent, and writes nothing if it does not.

## Adaptations in the notebook

The notebook reshapes the period activity into pre-close balances, loads them into ftern,
and derives monthly drivers, budgets (FY2026, FY2027), a forecast and scenarios from them.
Those budgets, forecasts and scenarios are illustrations built by the notebook, not the
company's. The derived figures are shared under CC BY-SA 4.0, as the licence requires for
adaptations.

The dataset also includes the company's own budget tables. They are not used: the revenue
budget is three to four times actual revenue in every year.

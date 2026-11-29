# The Tern language

Tern is a small typed language for dimensional driver models. A model is a
directory of `.tern` files. Every `.tern` file in it is included, and the order
of declarations does not matter.

## A small model

```tern
tern 1.0
model acme
uses pack fpa_v1

calendar Fiscal = monthly(start: 2026-01-01, end: 2028-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit seat

dimension Product { members ["Core", "Pro"] }

version Actual kind actual
version Budget kind budget   horizon @FY26 opening Actual
version Fcst   kind forecast horizon @FY26 actuals_through @2026-03 opening Actual

input Seats: quantity<seat> over [Product, Time] default 400 seat
input SeatPrice: money<USD>/seat over [Product] default 60 USD/seat
measure Revenue: money<USD> over [Product, Time] = Seats * SeatPrice
metric RevenuePerSeat: money<USD>/seat = sum(Revenue over Product) / sum(Seats over Product)

check SeatsNonNegative: Seats >= 0 seat
```

`ftern check <dir>` parses and type-checks a model. `ftern fmt <dir>` formats
it, `--annotate` writes inferred types back into the source, and `--check`
exits 1 if a file would change.

## Declarations

| Declaration | Purpose |
|---|---|
| `tern 1.0` · `model <name>` · `uses pack <pack>` | Header. The pack sets policy defaults (`fpa_v1`, or `saas_v1`). |
| `calendar` · `time` | Calendars (monthly, 4-4-5 family, 52/53-week, weekly, daily) and the one primary time dimension |
| `unit` · `currency` | Units (`unit seat`, `unit day = 8 hour`) and private currencies (`currency XPT minor 0`) |
| `dimension` | Members, attributes, levels, hierarchies |
| `relation` | Many-to-many rows between dimensions, with attributes |
| `version` | `kind actual\|budget\|forecast\|scenario\|target\|prior`, with `horizon`, `parent`, `actuals_through`, `opening` |
| `input` | A value that is entered or loaded: `required`, or `default <literal>`; `range lo..hi`; `stock`, `flow` or `intensive`; `versioned` (default) or `shared` |
| `measure` | Computed cell by cell at leaf grain, then aggregated by its class. Optional `round <scale> [<mode>]`. |
| `metric` | Evaluated at whatever grain it is queried, from aggregated operands. Use metrics for margins, ratios and per-head figures. |
| `check` | A condition checked on every cell. `severity error` (default) fails the evaluation; `warn` only reports. |
| `fn` | A pure function (see below) |
| `solve` | A block of simultaneous equations, solved iteratively (for example interest on average cash) |
| `post` | A plan posting rule: `post Revenue dr AccountsReceivable cr SubscriptionRevenue dims [Product]` |
| `statement` | A statement definition: `line`, `subtotal` and `metric` rows over account selectors |

## Types

- **Money carries its currency** (`money<USD>`), and **quantities carry their
  unit** (`quantity<seat>`). Rates are ratios such as `money<USD>/seat`.
- Adding USD to EUR, adding seats to hours, or multiplying money by money is a
  compile error (`FTERN_CURRENCY`, `FTERN_UNIT`, `FTERN_TYPE`).
- Conversion between currencies is always explicit (`fx(...)`), with rates
  from the workspace rate store.
- Numbers are exact decimals with up to 38 digits. Literals such as `25%`,
  `60 USD` and `400 seat` are typed.

## Dimensions and the replication rule

A value's shape is the list of dimensions it is `over`. Two rules keep shapes
honest:

- **No silent replication.** An additive amount is never copied across a
  dimension it lacks. `Revenue - Rent`, where `Revenue` is over
  `[Product, Time]` and `Rent` over `[Time]`, is refused (`FTERN_REPLICATE`).
  Aggregate first (`sum(Revenue over Product) - Rent`) or split the cost with
  `allocate`.
- **Aggregation is explicit.** `sum(x over D)` removes dimension `D`. Summing
  an intensive value such as a price or a ratio is refused
  (`FTERN_AGGREGATE`).

## Classes

- **Flows** (revenue, payroll) add over time.
- **Stocks** (headcount, balances) take their closing value over time.
- **Intensive** values (prices, rates, ratios) never add.

## Blank is not zero

A missing value is **blank**. Arithmetic with blank gives blank, so a gap shows
up as a gap instead of a silent zero. A value becomes zero only when the model
says so: `default 0 USD` on an input, `prev(x, default: 0 USD)`, or
`safe_div(a, b, else: blank)`. Writing `clear` restores blank.

## Time

- Periods are written `@2026-03`, `@FY26`, `@FY26.Q3`, and `@FY26-06` (fiscal
  month).
- `prev`, `next`, `shift`, `ago`, `cum`, `ytd`, `ltm`, `rolling` windows and the working-capital helpers
  (`collections_dso`, `payments_dpo`, `inventory_dio`, `deferred_billing`) read
  across periods.
- Temporal recursion such as `Heads = prev(Heads) + Hires - Terms` is allowed.
  A same-period cycle is an error (`FTERN_CYCLE`) unless it sits in a `solve`
  block.

## Functions

```tern
fn gross_margin(rev: money<C>, cogs: money<C>) -> number = safe_div(rev - cogs, rev, else: blank)
metric GrossMargin = gross_margin(sum(Revenue over Product), sum(Cogs over Product))
```

- Functions are pure. They see only their parameters, and they may be generic
  over a currency (`C`) or unit (`U`).
- They are checked even when unused, and they never recurse.
- A call substitutes the arguments into the body, so
  `fn lagged(a: money<C>) -> money<C> = prev(a)` reads its argument one period
  earlier.
- Functions can live in the model or in the **workspace function library**,
  which every model in the workspace shares and which agents can extend:

```sh
ftern --ws plan.ftern fn define -e 'fn markup(cost: money<C>, pct: number) -> money<C> = cost * (1 + pct)'
ftern --ws plan.ftern fn test "markup(80 USD, 25%)"
ftern --ws plan.ftern fn list
```

The built-in functions are listed in the [function reference](functions.md),
and by `ftern stdlib`.

## Queries

A query reads values without declaring a measure:

```
query <expr>[, <expr>…]
      [by <dim or level>, …]
      [where <filter>]
      [for Version in (…)]
      [as_recorded <timestamp>]
      [order by …] [limit n]
```

```sh
ftern --ws plan.ftern query "query Revenue by Product where Time in @FY26" --version Budget
ftern --ws plan.ftern query "query sum(Revenue over Product) by Time.fiscal_quarter where Time in @FY26 for Version in (Budget, Fcst)"
```

The result is a tidy table: one row per cell, a column per dimension, then a
column per expression, plus `version`. Queries never write.

## Editor support

`ftern lsp` is a language server with diagnostics, hover, go-to-definition and
completion. TextMate and tree-sitter grammars are in [`tooling/`](../tooling/).

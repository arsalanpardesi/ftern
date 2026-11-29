# Planning

## Versions and scenarios

Versions are declared in the model:

```tern
version Actual kind actual
version Budget kind budget   horizon @FY26 opening Actual
version Fcst   kind forecast horizon @FY26 actuals_through @2026-03 opening Actual
version Stress kind scenario parent Budget
```

- A **scenario** inherits every value from its `parent` and stores only what
  it overrides.
- A **forecast** with `actuals_through` stitches actuals up to that period and
  forecast after it, without double counting the overlap.
- `opening` names the version whose closing balances open this one.

Versions can also be created at run time, for example by an agent:

```sh
ftern --ws plan.ftern call version '{"action": "create", "name": "Downside", "kind": "scenario", "parent": "Budget"}'
```

`ftern lock <version>` locks a version. A locked version refuses writes
(`FTERN_VERSION_LOCK`) and keeps its values even when the model changes.
Actuals cannot be written as inputs: they come from the ledger
(`FTERN_ACTUALS`).

## Writing inputs

```sh
ftern --ws plan.ftern write Seats --version Budget --cell Product=Core --cell Time=2026-03 --value 420
ftern --ws plan.ftern write Seats --version Budget --cell Product=Core --cell Time=@FY26.Q3 --value 900 --mode spread --dry-run
```

| Mode | What it does |
|---|---|
| `set` | Set one leaf cell (the default) |
| `spread` | Write a total to a parent cell, and spread it exactly over the leaves. `--by even` (default), `days`, `current` (in proportion to current values), `version:<V>`, or `weights:<measure>`. Spreading uses largest remainder, so the leaves always add back to the total. |
| `adjust` | Add to the current value |
| `clear` | Make the cell blank again |
| `breakback` | Hit a target on a measure by changing one input (`via`). Only paths that are linear in one unheld input are supported. Anything else is `FTERN_BREAKBACK`. |

Every write:
- accepts `--dry-run`, which shows what would change and writes nothing;
- accepts `--reason`, which is recorded in the audit log;
- is append-only: the previous value stays in history.

Through the `write` verb you can also send:
- a batch of `cells: [...]`, written all or none as one audit event;
- `if_seq`, which fails with `FTERN_CONFLICT` if anything else changed the
  workspace since you read it (use `head` to get the sequence);
- `preview`, which lists measures to show before and after.

## Holds

A held cell keeps its value when a spread runs over it:

```sh
ftern --ws plan.ftern call hold '{"version": "Budget", "input": "Seats", "cell": {"Product": "Core", "Time": "2026-02"}}'
```

If every candidate cell is held, the spread fails with `FTERN_HOLD`.

## Loading many inputs at once

```sh
ftern --ws plan.ftern import-inputs seats.csv --input Seats --version Budget   # Product,Time,value
ftern --ws plan.ftern import seats.xlsx                                       # an ftern input template
```

See [Excel and files](excel.md) for templates and mappings.

## Analysis operators

| Operator | What it answers |
|---|---|
| `variance_explain_v1` | Which members drive the variance of a measure between two versions |
| `pvm_v1` | Price, volume and mix: volume + rate + cross = total |
| `waterfall_v1` | A bridge from an opening value through steps to a close |
| `rolling_forecast_v1` | A horizon made of an actual part and a forecast part |
| `allocate_v1` · `allocate_stepdown_v1` · `allocate_reciprocal_v1` | Direct, step-down and exact reciprocal allocation |
| `headcount_v1` | A roster roll-forward and department cost |
| `arr_bridge_v1` · `retention_v1` · `tie_arr_to_revenue_v1` | SaaS ARR bridges, cohort retention, and the ARR-to-revenue tie |

Variance is always left minus right. `variance_explain_v1` also returns a
`favorable_variance` column, with the sign flipped for debit-normal measures
such as costs, so positive always means good. See [operators](operators.md) for identities
and example arguments.

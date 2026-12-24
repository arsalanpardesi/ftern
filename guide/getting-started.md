# Getting started

## Install

```sh
cargo install ftern-cli      # the `ftern` CLI
pip install ftern            # Python (or with uv: `uv add ftern`, or `uv pip install ftern`)
cargo add ftern              # Rust library
```

Prebuilt CLI binaries are attached to each GitHub Release. The Node and
browser bindings build from a clone for now (see [bindings](bindings.md)).

## Create a model

A model is a directory of `.tern` files. The quickest start is a template:

```sh
ftern init --list                      # built-in and library templates
ftern init mymodel --template saas     # saas, retail, manufacturing, services,
                                       # real_estate, lending, healthcare, energy
ftern check mymodel                    # parse and type-check
```

Every built-in template has:
- a chart of accounts;
- `Actual`, `Budget` and `Fcst` versions;
- drivers with default assumptions;
- posting rules that turn measures into plan journal entries;
- an income statement;
- sector KPI functions in `functions.tern`.

Each one is tested to tie through the balance sheet and the cash flow. To turn
your own models into templates, see [templates](templates.md).

## Load it into a workspace

A workspace is one file. `--ws` names it, and the default is `plan.ftern`.

```sh
ftern --ws plan.ftern load mymodel
ftern --ws plan.ftern query "query Revenue by Product where Time in @FY26" --version Budget
```

```
version  Product  Revenue
Budget   Core     288000 USD
Budget   Pro      288000 USD
```

## Change a driver, then look again

```sh
# Preview a spread of 900 seats over Q3, then commit it
ftern --ws plan.ftern write Seats --version Budget --cell Product=Core --cell Time=@FY26.Q3 --value 900 --mode spread --dry-run
ftern --ws plan.ftern write Seats --version Budget --cell Product=Core --cell Time=@FY26.Q3 --value 900 --mode spread

# Where does a number come from?
ftern --ws plan.ftern explain Revenue --cell Product=Core --cell Time=2026-07 --version Budget
```

## Produce statements

```sh
ftern --ws plan.ftern run plan_postings_v1 --arg version=Budget --arg book=mgmt
ftern --ws plan.ftern run income_statement_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12 --arg version=Budget
ftern --ws plan.ftern run balance_sheet_v1 --arg book=mgmt --arg period=2026-12 --arg version=Budget
ftern --ws plan.ftern run cash_flow_indirect_v1 --arg book=mgmt --arg from=2026-01 --arg to=2026-12 --arg version=Budget --arg strict=true
```

Each reply opens with a summary that says whether the identity held
(`identity_ok`).

## Next

- Write your own model: [the Tern language](tern-language.md).
- Load actuals: [ledger and statements](ledger-and-statements.md) or sync from QuickBooks Online / Xero with [ERP connectors](connectors.md).
- Work in Excel: [Excel and files](excel.md).
- Build verified web views and MCP Apps: [UI components and MCP Apps](ui.md).
- Connect an AI assistant: [agents, MCP and HTTP](agents.md).

# Templates

A template is a starter model: a directory of `.tern` files, optionally with
data files, notes and a `template.toml` manifest. You can use a built-in
template, keep your own in a library, or use any directory as a template.

## Using a template

```sh
ftern init --list                              # built-in and library templates
ftern init q3_plan --template retail           # built-in
ftern init q3_plan --template house            # from your library
ftern init q3_plan --template ../shared/tpl    # straight from a directory
```

`init` type-checks the model before it writes anything, and it never
overwrites an existing file.

## Built-in templates

| Name | Model |
|---|---|
| `saas` | Subscription software: seats x price, payroll, capex, ARR KPIs |
| `retail` | Stores x sales per store by category, margin, inventory days, wages and rent |
| `manufacturing` | Volume x price, bill of materials, labor hours, overhead absorption, capacity |
| `services` | Professional services: headcount x utilization x bill rate, bonuses, receivable days |
| `real_estate` | Area x occupancy x rent, property costs, NOI, mortgage interest, cap-rate value |
| `lending` | A loan book roll-forward, yields, cost of funds, provisions, net interest margin |
| `healthcare` | Visits x payer mix x reimbursement, price concessions, staffing, claims days |
| `energy` | Power generation: MW x capacity factor x hours x price, O&M, depreciation |

Each one is tested to load, evaluate on its default assumptions, and tie
through plan postings, the balance sheet and the cash flow. The sources are in
[`examples/`](../examples/).

## Your own templates

```sh
ftern template add house ./my_model --description "Our retail house model" --test
ftern template list
ftern template show house
ftern template test house
ftern template add house ./my_model --replace     # update it
ftern template remove house
ftern template path                               # where the library is
```

The library is a directory with one folder per template. It is
`$FTERN_TEMPLATES` if that is set, otherwise `$XDG_CONFIG_HOME/ftern/templates`,
then `~/.config/ftern/templates`, then `%APPDATA%\ftern\templates` on Windows.
`--library <dir>` overrides it for one command. To share templates across a
team, keep the library in a git repository and point `FTERN_TEMPLATES` at your
clone.

## The manifest

```toml
description = "Our retail house model"

[test]                 # optional: the three-statement tie test
version = "Budget"
book = "mgmt"
from = "2026-01"
to = "2026-12"
```

Only `description` and `[test]` are allowed. An unknown key is an error, so a
typo is caught instead of being ignored.

## Testing a template

`ftern template test <name|path>` loads the template into an in-memory
workspace and evaluates every version. A failing check is an error, and a
`warn` check is only reported. If the manifest has a `[test]` table, the
command then runs `plan_postings_v1`, the income statement, the balance sheet
(at `to`) and the strict indirect cash flow. Each one must satisfy its
identity. `template add --test` runs the same test before adding.

## Rules

- **Names** start with a lowercase letter, followed by up to 63 lowercase
  letters, digits, `_` or `-`.
- **Built-in names are reserved.** You can't add or remove a template called
  `saas`, and a library folder with a built-in name is ignored.
- **Files:** only `.tern`, `.csv`, `.md`, `.json` and `.toml` files are part of
  a template. Hidden files, workspaces (`.ftern`) and anything else are left
  out. The manifest is never copied into a new model.
- **Symbolic links are refused**, so a shared template cannot point at files
  elsewhere on your machine.
- **Limits:** a template holds at most 256 files and 16 MiB.
- **Safe updates:** a template is staged and then moved into place, so a
  failed add never leaves a partial template.
- **Host only:** templates read and write your file system, so no agent verb
  can reach them.

## From code

```python
import ftern
ftern.add_template("house", "my_model", description="Our retail house model")
passed, warnings = ftern.test_template("house")
ftern.init("q3_plan", "house")
ftern.templates()               # [(name, description), …]
ftern.remove_template("house")
```

Node has the same functions: `templates`, `addTemplate`, `testTemplate`,
`removeTemplate` and `init`.

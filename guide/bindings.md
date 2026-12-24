# Python, Node, browser and Rust

Every binding is a thin layer over the same agent entry point, so it behaves
exactly like the CLI. Amounts are exact on every side: no float or JS number
ever carries money.

## Python

```sh
pip install ftern              # optional extras: ftern[pandas], ftern[arrow], ftern[polars]
uv add ftern                   # the same with uv
```

```python
import ftern

ftern.init("model", "retail")
ws = ftern.open("plan.ftern")              # or ftern.memory(); read_only=True is available
ws.load_model("model")

ws.write("Budget", "Stores", {"Region": "North", "Time": "2026-03"}, "24")
r = ws.query("query Sales by Region where Time = @FY26", versions=["Budget"])
r.rows[0]["Sales"]                          # Money(amount=Decimal('…'), currency='USD')
df = r.to_pandas()                          # amounts stay Decimal

# Zero-copy Arrow / Polars interchange (exact Decimal128, no JSON, no floats)
tbl = ws.query_arrow("query Sales by Region where Time = @FY26", versions=["Budget"])
pl_df = ws.query_polars("query Sales by Region where Time = @FY26", versions=["Budget"])
stream = ws.query_stream("query Sales by Region where Time = @FY26", versions=["Budget"])
ws.import_arrow(pl_df, into="staging.sales_snapshot")  # host-only staging load

bs = ws.run("balance_sheet_v1", book="mgmt", period="2026-12", version="Budget")
assert bs.identity_ok
bs.summary, bs.detail(), bs.lineage(), bs.to_polars()

ws.explain("Sales", {"Region": "North", "Time": "2026-03"}, version="Budget")
ws.sql("SELECT entry_type, count(*) AS n FROM ftern.journal_entry GROUP BY 1")
ws.define_function("fn twice(x: money<C>) -> money<C> = x + x")
ws.export_statement("income_statement_v1", "is.xlsx", book="mgmt",
                    **{"from": "2026-01", "to": "2026-12", "version": "Budget"})
```

- Money is `ftern.Money` (a `Decimal` plus a currency), and quantities are
  `ftern.Quantity`.
- Passing a float raises `TypeError`. Use a `Decimal` or a string.
- Errors raise `ftern.FternError`, which carries the full error envelope.
- `ws.query_stream` / `ws.query_arrow` / `ws.query_polars` and
  `run.to_stream()` / `to_arrow()` / `to_polars()` export exact
  `Decimal128(38, scale)` columns over the Arrow PyCapsule interface without
  JSON serialization; `ws.import_arrow(table, into="staging.<name>")` loads
  any Arrow-compatible table (Polars, PyArrow, DuckDB, `ArrowStream`) into a
  staging table (host only).
- `ws.calc_backend` defaults to `("auto", 10_000)` (hybrid native + DuckDB SQL
  pushdown); override with `ws.use_calc_backend(mode, min_rows)` or persist
  with `ws.set_calc_backend(mode, min_rows)`.
- `ws.call(verb, **args)` reaches any agent verb directly (including `runs`, `periods`, `audit`, `diff`, `view_check`, and `view`).
- Template functions: `templates`, `add_template`, `test_template`,
  `remove_template` (see [templates](templates.md)).

## Node

The Node binding is not on npm yet. Build it from a clone; it needs Node 18 or
later and the Rust toolchain:

```sh
cargo build --release -p ftern-node
cp target/release/libftern_node.dylib crates/ftern-node/js/ftern.node   # .so on Linux, ftern_node.dll on Windows
cd crates/ftern-node/js && npm test
```

```js
const ftern = require('./crates/ftern-node/js');

const ws = await ftern.open('plan.ftern');
await ws.loadModel('model');
const r = await ws.query('query Sales by Region where Time = @FY26', { versions: ['Budget'] });
String(r.rows[0].Sales);                    // "… USD", an exact ftern.Money
```

Every method returns a promise. Amounts are `ftern.Money` or `ftern.Quantity`,
and they hold the exact decimal as a string. A fractional JS number passed as
input is refused. To load the library from elsewhere, set `FTERN_NATIVE` to
its path.

## Browser (WebAssembly)

```sh
rustup target add wasm32-unknown-unknown
cargo build -p ftern-wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir pkg target/wasm32-unknown-unknown/release/ftern_wasm.wasm
```

The browser build has the Tern language (`check`, `format`, `stdlib`) and the
in-memory engine (`new Model(src)` with `write`, `query`, `explain`, `recalc`,
`variance`, `pvm` and `nodes`). Pair it with `wasmConnection(model)` from the
[UI components kit](ui.md) to render verified `<ftern-*>` components completely
offline in the browser. The ledger, statements and storage need DuckDB, so they
are native only. Publishing to npm is planned.

## Rust

```sh
cargo add ftern ftern-agent serde_json
```

```rust
use ftern::{Workspace, read_model_dir};
use ftern_agent::Agent;
use serde_json::json;

let mut ws = Workspace::open("plan.ftern")?;
ws.load_model(read_model_dir("model")?)?;

let mut agent = Agent::new(ws, /* read_only */ false);
let reply = agent.call("query", &json!({"query": "query Revenue by Product", "versions": ["Budget"]}));
```

`Workspace` also has direct methods (`write`, `run`, `post`, `lock_version`,
`recalc`, `verify`, `query_arrow`, `run_arrow`, `import_arrow`), and `engine()`
gives `query` and `explain`.

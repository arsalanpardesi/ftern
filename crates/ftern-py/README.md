# ftern for Python

**ftern** ("eff-tern") is an open, exact finance engine for FP&A. It provides:
- dimensional driver models written in the Tern language;
- versions and scenarios;
- a double-entry ledger;
- three-statement plans;
- FX and consolidation.

Everything is stored in an embedded DuckDB workspace. Every amount is an exact decimal. Every
operator either satisfies its accounting identity or fails with a structured `FTERN_*`
error. Nothing is plugged silently.

```sh
pip install ftern
pip install "ftern[pandas]"   # adds QueryResult.to_pandas()
pip install "ftern[arrow]"    # adds pyarrow for ws.query_arrow() / run.to_arrow()
pip install "ftern[polars]"   # adds polars for ws.query_polars() / run.to_polars()

# or with uv
uv add ftern                  # in a uv project; `uv pip install ftern` in any environment
uv add "ftern[polars]"
```

```python
import ftern

ftern.init("model", "saas")                    # write a sector starter model
ws = ftern.open("plan.ftern")                  # or ftern.memory()
ws.load_model("model")

r = ws.query("query Revenue by Product where Time = @FY26", versions=["Budget"])
r.rows[0]["Revenue"]          # Money(amount=Decimal('…'), currency='USD')

# Zero-copy Arrow / Polars interchange (exact Decimal128, no JSON, no floats)
df = ws.query_polars("query Revenue by Product where Time = @FY26", versions=["Budget"])
ws.import_arrow(df, into="staging.revenue_snapshot")

run = ws.run("balance_sheet_v1", book="mgmt", period="2026-12", version="Budget")
run.identity_ok               # True, or the call raised ftern.FternError
```

- Money is `ftern.Money` (a `decimal.Decimal` and a currency). Quantities are
  `ftern.Quantity`. Plain numbers are `Decimal`. Floats are refused as inputs.
- Every method maps onto one ftern agent verb, so Python, the `ftern` CLI, MCP and HTTP
  all behave the same.
- Wheels are built for CPython 3.9 and later (abi3) on macOS, Linux (glibc) and Windows.
  On other platforms pip builds from the source distribution. That needs a Rust toolchain
  and a C++ compiler, and the bundled DuckDB takes several minutes to compile.

The documentation, the CLI and the Rust crates are at
<https://github.com/arsalanpardesi/ftern>. Licensed under Apache-2.0.

# Notebooks

Worked examples of ftern on realistic data. Each folder is one test type. It holds the
notebook, the script that builds it, and the model and data the notebook uses. The
committed notebooks include their outputs, so you can read them on GitHub without running
anything.

| Folder | What it covers |
|---|---|
| [`trial-balance/`](trial-balance/) | **The most complete example.** From a company's monthly trial balance to a full FP&A model in Python: install, adapt a template to the chart of accounts, load actuals (checked against the books to the cent), three statements, KPIs, an FY2026 budget, a Q1 reforecast, variance and price-volume-mix, an FY2027 quarterly budget, scenarios, audit and time travel. Plus an [interactive replay](trial-balance/agent-demo/) of an AI agent running the analysis over MCP. Data: CC BY-SA 4.0 ([details](trial-balance/data/README.md)). |
| [`cli-tour/`](cli-tour/) | From Apple's FY2026 10-K to a three-statement plan, using the `ftern` CLI: load the trial balance, write a driver model, calibrate, forecast, scenarios, Excel, agents |
| [`three-statement/`](three-statement/) | CloudForce, a SaaS company with US and EMEA books: 36-month trial balances, close, an FY27 multi-cloud forecast, subledgers, statements, exports. `run_all_features.py` checks every major feature (66 checks). |
| [`revenue-recognition/`](revenue-recognition/) | ASC 606 / IFRS 15: multi-element software contracts, SSP allocation, recognition schedules posted to the ledger |
| [`price-volume-mix/`](price-volume-mix/) | Price, volume and mix decomposition of revenue across products and channels, Budget against Actual |
| [`saas-arr/`](saas-arr/) | B2B SaaS ARR bridges and cohort retention across currencies |
| [`erp-connectors/`](erp-connectors/) | Host-only ERP connectors (`ftern connect`), `allow_remote_sources` gate, 3-way tie-out, reloads, period locks, and zero-copy Arrow interchange (`erp_connectors_demo.ipynb`), live end-to-end ERP → full CPM/FP&A notebooks for QuickBooks Online (`quickbooks_sandbox.ipynb`) and Xero (`xero_sandbox.ipynb`), plus the interactive [Generative FP&A Studio](erp-connectors/studio/) |
| [`ui/`](ui/) | Interactive front-end demo (`serve_demo.mjs`) built directly on `/ui/ftern-ui.js` (`<ftern-view>` and all `<ftern-*>` web components across Executive Review, Three Statements, Planning & Writeback, Governance & Audit, and Guardrails Lab), plus a live MCP stdio client test (`test_mcp_client.mjs`) exercising `ftern_view`, `ui://ftern/view`, `ftern_view_check`, `ftern_runs`, `ftern_periods`, and `ftern_audit`. |

[`EXCEL_ADDIN_GUIDE.md`](EXCEL_ADDIN_GUIDE.md) shows how to open any of these workspaces
live in Excel.

## Running them

Build the CLI once, from the repository root:

```sh
cargo build --release -p ftern-cli
```

Then open a notebook in Jupyter, or rebuild it with its outputs from the repository root.
Each `make_notebook.py` runs every cell and writes the `.ipynb` with fresh outputs:

```sh
.venv/bin/python notebooks/trial-balance/make_notebook.py     # needs Jupyter in .venv
python3 notebooks/three-statement/make_notebook.py
python3 notebooks/revenue-recognition/make_notebook.py
python3 notebooks/price-volume-mix/make_notebook.py
python3 notebooks/saas-arr/make_notebook.py
python3 notebooks/three-statement/run_all_features.py
```

`cli-tour/make_notebook.py <out.ipynb>` writes that notebook's cells only. Run it in
Jupyter to fill in the outputs. It uses the bundled SEC snapshot unless `SEC_USER_AGENT` is
set in `.env`.

The data is synthetic, apart from Apple's public 10-K figures, and generated
deterministically:
- `three-statement/generate_data.py` writes the CloudForce data;
- `generate_analytics_datasets.py` writes the data for `revenue-recognition/`,
  `price-volume-mix/` and `saas-arr/`.

Re-running either produces the same files.

## Adding a test

1. Make a folder named for the test type, for example `notebooks/trial-balance/`.
2. Put the inputs in `data/` and the Tern model in `model/`.
3. Add a `make_notebook.py`. Copy one from a sibling folder: they find the repository root
   from the working directory, set `BASE = REPO / "notebooks/<folder>"`, and create their
   workspace inside the folder. Workspaces (`*.ftern`) are gitignored.
4. Add a row to the table above.

Files under `notebooks/` are kept byte for byte by git (`.gitattributes`), so a CSV with
Windows line endings stays exactly as it was dropped in.

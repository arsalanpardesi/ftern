# Building ASC 606, SaaS ARR & Retention, and PVM Tables in Excel with the `ftern` Excel Add-in

Every model and dataset in `notebooks/` can be opened live in **Microsoft Excel** (macOS & Windows, Microsoft 365) using the `ftern` Office.js Excel Add-in ([`addin/`](../addin/README.md)).

The add-in connects over same-origin loopback HTTPS to `ftern serve --addin` and exposes:
- **4 Task Pane Tabs** (**Statements**, **Pivot**, **Plan**, **Inspect**)
- **3 Live Custom Functions**:
  - `=FTERN.VALUE(measure, version, "Dim=Key", ...)` — exact single cell value
  - `=FTERN.QUERY(tern_query, [version])` — spilled dynamic array with headers
  - `=FTERN.STAMP()` — live provenance stamp (`model=<hash> seq=<n>`)

---

## 0. One-Time Setup & Starting `ftern serve --addin`

### 1. Create a local HTTPS certificate (required by Excel)
```sh
# Option A: mkcert
mkcert -install
mkcert -cert-file localhost.pem -key-file localhost-key.pem localhost 127.0.0.1 ::1

# Option B: Microsoft dev certs
npx office-addin-dev-certs install
# Certs live at ~/.office-addin-dev-certs/localhost.crt and localhost.key
```

### 2. Sideload `addin/manifest.xml` into Excel
- **macOS**:
  ```sh
  mkdir -p ~/Library/Containers/com.microsoft.Excel/Data/Documents/wef
  cp addin/manifest.xml ~/Library/Containers/com.microsoft.Excel/Data/Documents/wef/
  ```
  Restart Excel, then click **Home → ftern FP&A**.
- **Windows**: Share the `addin/` folder as a Trusted Add-in Catalog (**File → Options → Trust Center → Trusted Add-in Catalogs**), then **Insert → My Add-ins → Shared Folder → ftern FP&A**.

### 3. Serve any `notebooks/` workspace
```sh
export FTERN_ADDIN_TLS_CERT=./localhost.pem
export FTERN_ADDIN_TLS_KEY=./localhost-key.pem

# Example: serve the PVM workspace (or asc606 / saas_arr / cloudforce.ftern)
ftern --ws notebooks/price-volume-mix/pvm.ftern serve --http 127.0.0.1:7471 --addin
```
*(Add `--read-only` to share a locked executive pack where the **Plan** tab is disabled.)*

---

## 1. PVM Analysis Tables in Excel (`notebooks/price-volume-mix/model`)

The PVM model (`Units`, `UnitPrice`, `Revenue`, `ProductRevenue`, `ChannelRevenue`, `TotalRevenue`, `TotalUnits`, `BlendedASP` across `Product`, `Channel`, `Time`, and versions `Budget`, `Actual`, `Promo`) works **100% live** in the Excel Add-in.

### Build the persistent workspace once
```sh
ftern --ws notebooks/price-volume-mix/pvm.ftern load notebooks/price-volume-mix/model
ftern --ws notebooks/price-volume-mix/pvm.ftern import-inputs notebooks/price-volume-mix/data/units_budget.csv --input Units --version Budget
ftern --ws notebooks/price-volume-mix/pvm.ftern import-inputs notebooks/price-volume-mix/data/price_budget.csv --input UnitPrice --version Budget
ftern --ws notebooks/price-volume-mix/pvm.ftern import-inputs notebooks/price-volume-mix/data/units_actual.csv --input Units --version Actual
ftern --ws notebooks/price-volume-mix/pvm.ftern import-inputs notebooks/price-volume-mix/data/price_actual.csv --input UnitPrice --version Actual
ftern --ws notebooks/price-volume-mix/pvm.ftern serve --http 127.0.0.1:7471 --addin
```

### Table 1A — Monthly & Quarterly Revenue / Units / Blended ASP (Pivot Tab)
1. Open **Home → ftern FP&A → Pivot** tab.
2. Check fields: `TotalRevenue`, `TotalUnits`, `BlendedASP` (note: `BlendedASP` is a Tern `metric`, so `ftern` recomputes exact weighted ASP at every aggregate—never summing prices).
3. Set **Rows** = `Measures`, **Cols** = `Time`, **Version** = `Actual`, **Compare** = `Budget`, **Time** = `@FY25`.
4. Click **Insert Pivot Grid** (exact decimal totals) or **Flat Excel Table** (to attach native Excel charts/PivotTables).

### Table 1B — Product × Channel PVM Summary Table (Live Custom Functions)
Create a sheet `PVM_Summary` with product names in `A5:A10` (`EnterpriseSuite`, `ProTier`, `StarterTier`, `AnalyticsAddon`, `AIAddon`, `SupportPlan`):

| Cell | Header / Purpose | Exact Excel Formula |
|---|---|---|
| `A1` | Provenance Stamp | `=FTERN.STAMP()` |
| `B5` | Budget Units ($V_0$) | `=FTERN.VALUE("Units","Budget","Product="&$A5,"Time=@FY25")` |
| `C5` | Actual Units ($V_1$) | `=FTERN.VALUE("Units","Actual","Product="&$A5,"Time=@FY25")` |
| `D5` | Budget Revenue ($R_0 V_0$) | `=FTERN.VALUE("ProductRevenue","Budget","Product="&$A5,"Time=@FY25")` |
| `E5` | Actual Revenue ($R_1 V_1$) | `=FTERN.VALUE("ProductRevenue","Actual","Product="&$A5,"Time=@FY25")` |
| `F5` | Budget ASP ($R_0$) | `=D5/B5` |
| `G5` | Actual ASP ($R_1$) | `=E5/C5` |
| `H5` | **Pure Volume** | `=D5*(SUM($C$5:$C$10)-SUM($B$5:$B$10))/SUM($B$5:$B$10)` |
| `I5` | **Product Mix** | `=(C5-B5)*F5 - H5` |
| `J5` | **Rate (Price)** | `=B5*(G5-F5)` |
| `K5` | **Cross ($\Delta V \times \Delta R$)** | `=(C5-B5)*(G5-F5)` |
| `L5` | **Total Variance** | `=H5+I5+J5+K5` *(ties to `=E5-D5`)* |

*(Add `"Channel=Direct"`, `"Channel=Partner"`, or `"Channel=SelfServe"` to the `FTERN.VALUE` coordinates—or reference a dropdown cell `$B$2` as `"Channel="&$B$2`—to get an interactive channel-filtered PVM table!)*

### Table 1C — Spilled Dynamic Array Tables (`=FTERN.QUERY`)
- **Monthly Revenue by Product (Actual)**:
  ```excel
  =FTERN.QUERY("query ProductRevenue by Product, Time where Time in @FY25", "Actual")
  ```
- **Quarterly Revenue by Channel (Budget vs. Actual)**:
  ```excel
  =FTERN.QUERY("query ChannelRevenue by Channel, Time.fiscal_quarter where Time in @FY25", "Actual")
  ```

### Table 1D — Interactive Q4 Promo Scenario Writeback (Plan Tab)
1. Switch to the **Plan** tab in the task pane.
2. Stage the Q4 SelfServe promo overrides on child version `Promo`:
   - **Version**: `Promo`, **Input**: `UnitPrice`, **Mode**: `adjust`, **Value**: `-55.00`, **Cell**: `Product=ProTier, Channel=SelfServe, Time=2025-10`, **Reason**: `Q4 SelfServe promo discount` → **Stage Edit** (repeat for `2025-11`, `2025-12` and `Units` `+240`).
3. Click **Preview** (`dry_run: true`) to inspect `changed_cells` and check for any errors before touching the database.
4. Click **Commit** (enforces optimistic concurrency `if_seq`; if someone else edited the workspace, `FTERN_CONFLICT` appears with a **Refresh & Replay** button).
5. Select any `BlendedASP` or `TotalRevenue` cell and click **Inspect → Explain Active Cell** to view the exact formula tree in the pane, then **Refresh All & Stamp Pack** to update every grid and stamp the board pack.

---

## 2. ASC 606 Revenue Recognition Tables in Excel (`notebooks/revenue-recognition/model`)

### Build & serve the workspace
Run the ASC 606 close script (or keep the workspace from `make_asc606_notebook.py` without unlinking `WS` at the end) so all 12 months of `recognize_revenue_v1(..., post=True)` entries are posted in `notebooks/revenue-recognition/asc606.ftern`:
```sh
ftern --ws notebooks/revenue-recognition/asc606.ftern serve --http 127.0.0.1:7471 --addin
```

### Table 2A — Disaggregated Income Statement, Balance Sheet (Deferred Revenue) & Indirect Cash Flow (Statements Tab)
1. Open **Home → ftern FP&A → Statements** tab.
2. Select **Book** = `mgmt`, **Version** = `Actual`, **Horizon** = `FY25 (2025-01..2025-12)`.
3. Click **Income Statement** on Sheet 1 → writes formatted ASC 606 disaggregated revenue (`4010` Subscription, `4020` On-Prem License, `4030` Implementation, `4040` Premium Support) and Net Income with `identity_ok` footnote.
4. Click **Balance Sheet** on Sheet 2 → displays exact ending Deferred Revenue (`2200` SaaS + `2210` Services = `$3,167,260.32`), AR (`1100`), and Cash (`1000`).
5. Click **Cash Flow** on Sheet 3 → displays the indirect cash flow statement tying Deferred Revenue & AR working-capital changes to exact `ΔCash`.

### Table 2B — Monthly Deferred Revenue Roll-Forward & Contract Schedule Waterfall
Because `recognize_revenue_v1` is a ledger operator (not a Tern measure), there are two clean ways to keep the contract-level waterfall in the same Excel workbook:
1. **Export directly to `.xlsx` via CLI** (preserves exact decimals in a hidden sheet and provenance stamp):
   ```sh
   ftern --ws notebooks/revenue-recognition/asc606.ftern export statement income_statement_v1 \
     --args '{"book":"mgmt","from":"2025-01","to":"2025-12"}' \
     --to notebooks/three-statement/exports/asc606_income_statement.xlsx
   ```
2. **Import `notebooks/revenue-recognition/data/contracts.csv` as an Excel Table** (`Data → From Text/CSV`) on a `Contracts` tab for the Step 4 SSP Allocation schedule, and stamp the workbook with `=FTERN.STAMP()` alongside the live **Statements** tab outputs.

---

## 3. SaaS ARR & Cohort Retention Tables in Excel (`notebooks/saas-arr/model` & `cloudforce.ftern`)

### Option A — Live Multi-Cloud ARR & KPI Grids on `notebooks/three-statement/cloudforce.ftern`
`cloudforce.ftern` already has `SubRevenue`, `TotalSubRevenue`, `ImpliedARR`, `GrossMarginPct`, `OperatingMarginPct`, `Seats`, and `SeatPrice` across 4 clouds (`SalesCloud`, `ServiceCloud`, `PlatformCloud`, `MarketingCloud`) and 4 versions (`Budget`, `Fcst`, `Downside`, `Upside`):
```sh
ftern --ws notebooks/three-statement/cloudforce.ftern serve --http 127.0.0.1:7471 --addin
```
- **Pivot Tab**: Click the **By Cloud** or **KPIs** preset chip → **Insert Pivot Grid** to get a live multi-cloud ARR & margin table.
- **Custom Functions**:
  ```excel
  =FTERN.QUERY("query SubRevenue by Product, Time.fiscal_quarter where Time in @FY27", "Fcst")
  =FTERN.VALUE("ImpliedARR", "Fcst", "Time=@FY27")
  =FTERN.VALUE("GrossMarginPct", "Upside", "Time=@FY27")
  =FTERN.STAMP()
  ```

### Option B — Customer-Level ARR Bridge & Cohort Retention Tables (`notebooks/saas-arr/data/`)
`arr_bridge_v1`, `retention_v1`, and `tie_arr_to_revenue_v1` operate directly on the recurring contract subledger (`recurring_lines.json` / `recurring_lines.csv`). To bring them into an executive Excel pack:
1. Run the operator via CLI/notebook (e.g., `ftern --ws notebooks/saas-arr/saas_arr.ftern --json run arr_bridge_v1 ...` and `retention_v1 ...`) to generate exact, identity-verified (`identity_ok: true`) movement & cohort tables, or load `notebooks/saas-arr/data/recurring_lines.csv` as a backing data tab.
2. Combine those verified ARR Bridge / Cohort Retention tabs with live **Statements** / **Pivot** tabs from `ftern serve --addin` and a `Pack_Stamp` tab generated by **Inspect → Refresh All & Stamp Pack**, so every GAAP revenue figure and ARR reconciliation ties back to one `model_hash` and `seq`.

---

## 4. Quick Reference: Which Add-in Feature to Use

| Analysis Table | Best Add-in Surface | Exact Decimal Totals? | Live Refresh? |
|---|---|---|---|
| **3-Statement Pack (IS / BS / CF)** | **Statements** tab | Yes (computed by `ftern`) | Yes (1-click / Refresh All) |
| **Multi-Dim PVM / Cloud / Scenario Grid** | **Pivot** tab → **Insert Pivot Grid** | Yes (computed by `ftern`) | Yes |
| **Custom Board Layout / PVM Formulas** | `=FTERN.VALUE(...)` & `=FTERN.QUERY(...)` | Yes (`≤15` digits numeric, else text) | Yes (auto-polls `head` every 5s) |
| **Native Excel PivotTables & Charts** | **Pivot** tab → **Flat Excel Table** | Excel float sums (labeled by pane) | Yes |
| **Interactive Scenario Edits (`Promo`/`Upside`)** | **Plan** tab (`Stage → Preview → Commit`) | Yes (exact string decimal) | Yes (`if_seq` conflict safe) |
| **Cell Audit & Formula Lineage** | **Inspect** tab → **Explain Active Cell** | Yes | Live |
| **Subledger Operators (`recognize_revenue_v1`, `arr_bridge_v1`, `retention_v1`, `pvm_v1`)** | `ftern run` / `ftern export` + live `Statements`/`Pivot` tabs | Yes (`identity_ok: true`) | Via `ftern` CLI / notebook |

#!/usr/bin/env node
/**
 * One-command launcher for the ftern QuickBooks Online -> CPM Workbench (`notebooks/ui/`).
 *
 * 1. Opens an existing QBO sandbox workspace if `--ws <path>` is given (or if
 *    `/tmp/ftern_qbo_sandbox/qbo_sandbox.ftern` exists from `quickbooks_sandbox.ipynb`).
 * 2. Otherwise, seeds a complete QuickBooks Online Sandbox workspace through the real
 *    `ftern connect add quickbooks` + `ftern connect sync --snapshot` pipeline with:
 *      - Authentic QBO Chart of Accounts & 3-way tie-out against QBO control totals
 *      - FY26 Actuals (2026-09..2026-11), stitched Rolling Forecast (`Fcst`: Actuals -> FY27),
 *        FY27 `Budget`, `Upside`, and `Downside` scenarios
 *      - All 9 editable CPM driver assumptions & posted 3-statement plans (`identity_ok = true`)
 *      - Realistic close calendar statuses (`hard_closed`, `soft_closed`, `open`)
 * 3. Starts `ftern serve --ui` on a loopback backend port and proxies `/call/*`, `/ui/*`,
 *    `/mcp`, `/health`, `/tools` on one same-origin loopback URL (`http://127.0.0.1:7480/`).
 *
 * Usage:
 *   node notebooks/ui/serve_demo.mjs [--port 7480] [--read-only] [--ws /path/to/qbo_sandbox.ftern]
 */

import { execFileSync, spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(DIR, "..", "..");

export function findFternBin() {
  const candidates = [];
  if (process.env.FTERN_BIN) candidates.push(path.resolve(process.env.FTERN_BIN));
  candidates.push(
    path.join(ROOT, "target", "release", "ftern"),
    path.join(ROOT, "target", "debug", "ftern"),
    path.join(os.homedir(), ".cargo", "bin", process.platform === "win32" ? "ftern.exe" : "ftern"),
  );
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  try {
    const resolved = execFileSync(process.platform === "win32" ? "where" : "which", ["ftern"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    })
      .trim()
      .split(/\r?\n/)[0];
    if (resolved && fs.existsSync(resolved)) return resolved;
  } catch {
    // fall through
  }
  throw new Error(
    "Install ftern>=0.2.0 (`cargo install ftern-cli --version 0.2.0 --locked` or download from GitHub Releases) or run `cargo build -p ftern-cli`.",
  );
}

const QBO_FUNCTIONS_TERN = `# Pure reusable FP&A KPI functions
fn gross_margin(rev: money<C>, cogs: money<C>) -> number = safe_div(rev - cogs, rev, else: blank)
fn pct_of_rev(part: money<C>, rev: money<C>) -> number = safe_div(part, rev, else: blank)
`;

const QBO_MODEL_TERN = `tern 1.0
model qbo_sandbox_cpm
uses pack fpa_v1

calendar Fiscal = monthly(start: 2022-01-01, end: 2030-01-01, fiscal_year_start: Jan)
time Time = Fiscal

dimension Entity { member US name "Northwind Design & Landscape (QBO Sandbox)" { currency: "USD" } }

dimension Account {
  member "1000" name "Cash and Bank"             { type: asset, cf_class: cash, monetary: true, tags: "cash" }
  member "1100" name "Accounts Receivable"       { type: asset, cf_class: operating, monetary: true, tags: "ar" }
  member "1200" name "Other Current Assets"      { type: asset, cf_class: operating }
  member "1500" name "Fixed Assets"              { type: asset, cf_class: investing }
  member "1510" name "Accumulated Depreciation"  { type: contra_asset, cf_class: non_cash, tags: "accumulated_depreciation" }
  member "1600" name "Other Assets"              { type: asset, cf_class: investing }
  member "2000" name "Accounts Payable"          { type: liability, cf_class: operating, monetary: true, tags: "ap" }
  member "2050" name "Credit Cards"              { type: liability, cf_class: operating, monetary: true }
  member "2100" name "Other Current Liabilities" { type: liability, cf_class: operating, monetary: true }
  member "2500" name "Long Term Liabilities"     { type: liability, cf_class: financing, monetary: true }
  member "3000" name "Equity"                    { type: equity, cf_class: financing }
  member "3100" name "Retained Earnings"         { type: equity, cf_class: financing, tags: "retained_earnings" }
  member "3200" name "Current Year Earnings"     { type: equity, cf_class: financing, tags: "current_year_earnings" }
  member "4000" name "Operating Revenue"         { type: revenue }
  member "4100" name "Other Income"              { type: revenue }
  member "5000" name "Cost of Goods Sold"        { type: expense }
  member "6000" name "Operating Expenses"        { type: expense }
  member "6100" name "Other Expenses"            { type: expense }
  member "6200" name "Depreciation"              { type: expense, tags: "depreciation" }
}

version Actual   kind actual
version Fcst     kind forecast horizon @2026-09..@2027-12 actuals_through @2026-11 opening Actual
version Budget   kind budget   horizon @FY27 opening Actual
version Upside   kind scenario parent Budget
version Downside kind scenario parent Budget

# Editable CPM driver assumptions
input BaseRevenue:      money<USD> over [Time]
input RevenueGrowth:    number     over [Time] default 0
input CogsRatio:        number     over [Time] default 0
input OpexRatio:        number     over [Time] default 0
input OtherExpensePlan: money<USD> over [Time] default 0 USD
input CollectionRate:   number     over [Time] default 0.85
input PayableRate:      number     over [Time] default 0.90
input Capex:            money<USD> over [Time] default 0 USD
input DepExpense:       money<USD> over [Time] default 0 USD

# Calculated P&L and Cash Flow measures
measure PlanRevenue:      money<USD> over [Time] = BaseRevenue * (1 + RevenueGrowth)
measure PlanCogs:         money<USD> over [Time] round 2 = PlanRevenue * CogsRatio
measure PlanGrossProfit:  money<USD> over [Time] = PlanRevenue - PlanCogs
measure PlanOpex:         money<USD> over [Time] round 2 = PlanRevenue * OpexRatio
measure PlanEbitda:       money<USD> over [Time] = PlanGrossProfit - PlanOpex
measure PlanEbit:         money<USD> over [Time] = PlanEbitda - DepExpense
measure PlanNetIncome:    money<USD> over [Time] = PlanEbit - OtherExpensePlan

measure PlanCollections:  money<USD> over [Time] round 2 = PlanRevenue * CollectionRate + prev(PlanRevenue, default: 0 USD) * (1 - CollectionRate)
measure PlanPayments:     money<USD> over [Time] round 2 = (PlanCogs + PlanOpex) * PayableRate + prev(PlanCogs + PlanOpex, default: 0 USD) * (1 - PayableRate)
measure FreeCashFlow:     money<USD> over [Time] = PlanCollections - PlanPayments - OtherExpensePlan - Capex

metric GrossMarginPct:     number = gross_margin(PlanRevenue, PlanCogs)
metric EbitdaMarginPct:    number = pct_of_rev(PlanEbitda, PlanRevenue)
metric NetMarginPct:       number = pct_of_rev(PlanNetIncome, PlanRevenue)
check PositiveRevenue:     PlanRevenue >= 0 USD
check ReasonableCogsRatio: CogsRatio >= 0 and CogsRatio <= 1

# Double-entry three-statement plan postings
post PlanRevenue      dr AccountsReceivable cr OperatingRevenue
post PlanCollections  dr CashAndBank        cr AccountsReceivable
post PlanCogs         dr CostOfGoodsSold    cr AccountsPayable
post PlanOpex         dr OperatingExpenses  cr AccountsPayable
post PlanPayments     dr AccountsPayable    cr CashAndBank
post OtherExpensePlan dr OtherExpenses      cr CashAndBank
post Capex            dr FixedAssets        cr CashAndBank
post DepExpense       dr Depreciation       cr AccumulatedDepreciation

statement IncomeStatement kind income {
  line Revenue = accounts(keys: ["4000"])
  line COGS = accounts(keys: ["5000"])
  subtotal GrossProfit = Revenue - COGS
  line OpEx = accounts(keys: ["6000"])
  subtotal EBITDA = GrossProfit - OpEx
  line Depreciation = accounts(keys: ["6200"])
  subtotal OperatingIncome = EBITDA - Depreciation
  line OtherIncome = accounts(keys: ["4100"])
  line OtherExpense = accounts(keys: ["6100"])
  subtotal NetIncome = OperatingIncome + OtherIncome - OtherExpense
}
`;

const QBO_ACCOUNTS = [
  { source_account: "35", name: "Checking", kind: "Bank", parent: null },
  { source_account: "84", name: "Accounts Receivable (A/R)", kind: "Accounts Receivable", parent: null },
  { source_account: "39", name: "Truck & Equipment", kind: "Fixed Asset", parent: null },
  { source_account: "33", name: "Accounts Payable (A/P)", kind: "Accounts Payable", parent: null },
  { source_account: "30", name: "Retained Earnings", kind: "Equity", parent: null },
  { source_account: "82", name: "Design & Services Revenue", kind: "Income", parent: null },
  { source_account: "80", name: "Cost of Goods Sold", kind: "Cost of Goods Sold", parent: null },
  { source_account: "69", name: "Operating Expenses", kind: "Expense", parent: null },
  { source_account: "40", name: "Other Expense", kind: "Other Expense", parent: null },
];

const QBO_SRC_CODES = {
  cash: "35",
  ar: "84",
  fixed: "39",
  ap: "33",
  eq: "30",
  rev: "82",
  cogs: "80",
  opex: "69",
  other: "40",
};

const QBO_ROLE_TO_FTERN = {
  cash: "1000",
  ar: "1100",
  fixed: "1500",
  ap: "2000",
  eq: "3100",
  rev: "4000",
  cogs: "5000",
  opex: "6000",
  other: "6100",
};

const QBO_ACTIVITY = [
  [
    "2026-09",
    {
      cash: "8420.50",
      ar: "4250.00",
      fixed: "14800.00",
      ap: "-6120.00",
      eq: "-20400.00",
      rev: "-4280.50",
      cogs: "210.00",
      opex: "2148.00",
      other: "972.00",
    },
  ],
  [
    "2026-10",
    {
      cash: "1140.25",
      ar: "620.00",
      ap: "-480.00",
      rev: "-4890.25",
      cogs: "240.00",
      opex: "2398.00",
      other: "972.00",
    },
  ],
  [
    "2026-11",
    {
      cash: "1860.00",
      ar: "790.00",
      ap: "-350.00",
      rev: "-6140.00",
      cogs: "295.00",
      opex: "2573.00",
      other: "972.00",
    },
  ],
];

/** Seed a realistic QuickBooks Online Sandbox CPM workspace (Actuals + Fcst + Budget + Upside + Downside). */
export function seedWorkspace(bin, wsPath, modelDir) {
  const workDir = path.dirname(wsPath);
  if (fs.existsSync(wsPath)) fs.rmSync(wsPath, { force: true });
  if (fs.existsSync(modelDir)) fs.rmSync(modelDir, { recursive: true, force: true });
  fs.mkdirSync(modelDir, { recursive: true });
  fs.writeFileSync(path.join(modelDir, "functions.tern"), QBO_FUNCTIONS_TERN);
  fs.writeFileSync(path.join(modelDir, "model.tern"), QBO_MODEL_TERN);

  const cli = (...args) =>
    execFileSync(bin, ["--ws", wsPath, ...args], {
      cwd: workDir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });

  const call = (verb, args = {}) => {
    const out = cli("call", verb, JSON.stringify(args));
    const parsed = JSON.parse(out);
    if (!parsed.ok) {
      throw new Error(`seed call ${verb} failed: ${out}`);
    }
    return parsed;
  };

  // 1. Load QBO CPM model and register QBO Sandbox connector.
  cli("load", modelDir);
  cli("connect", "add", "quickbooks", "--name", "qbo_sandbox", "--account", "913035000001", "--env", "sandbox");

  // 2. Write immutable QBO sandbox snapshot (exact 3-way control-total tie-out).
  const accountId = "913035000001";
  const tbRows = [];
  const ctrlRows = [];
  for (const [period, lines] of QBO_ACTIVITY) {
    for (const [role, signed] of Object.entries(lines)) {
      const neg = signed.startsWith("-");
      const abs = neg ? signed.slice(1) : signed;
      const dr = neg ? "0" : abs;
      const cr = neg ? abs : "0";
      const src = QBO_SRC_CODES[role];
      tbRows.push({
        entity: accountId,
        period_key: period,
        source_account: src,
        segments: {},
        debit: dr,
        credit: cr,
        currency: "USD",
        basis: "activity",
        source_locator: `${accountId}:${period}:${src}`,
      });
      ctrlRows.push({
        entity: accountId,
        period_key: period,
        source_account: src,
        debit: dr,
        credit: cr,
        currency: "USD",
      });
    }
  }
  const snapDir = path.join(workDir, "qbo_snap");
  fs.mkdirSync(snapDir, { recursive: true });
  const dataObj = {
    accounts: QBO_ACCOUNTS,
    members: [
      { dim: "class", key: "Design", name: "Design", parent: null },
      { dim: "class", key: "Maintenance", name: "Maintenance", parent: null },
    ],
    trial_balance: tbRows,
    journals: [],
    fx_rates: [],
    control_totals: ctrlRows,
  };
  const dataJson = JSON.stringify(dataObj);
  const sha = crypto.createHash("sha256").update(dataJson, "utf8").digest("hex");
  const manifest = {
    snapshot_id: "qbo-sandbox-2026q4",
    connector: "quickbooks",
    account: accountId,
    grain: "trial_balance",
    extracted_at: "2026-12-12T00:00:00Z",
    extracted_by: "quickbooks@0.2.0",
    content_sha256: sha,
    row_counts: {
      accounts: QBO_ACCOUNTS.length,
      members: 2,
      trial_balance: tbRows.length,
      control_totals: ctrlRows.length,
    },
    control_periods: ["2026-09", "2026-10", "2026-11"],
  };
  fs.writeFileSync(path.join(snapDir, "data.json"), JSON.stringify(dataObj, null, 2));
  fs.writeFileSync(path.join(snapDir, "manifest.json"), JSON.stringify(manifest, null, 2));

  // Map QBO accounts -> ftern COA and sync snapshot with 3-way tie-out.
  const amapRows = Object.entries(QBO_SRC_CODES).map(([role, src]) => ({
    book: "mgmt",
    source: src,
    account: QBO_ROLE_TO_FTERN[role],
  }));
  call("data", { kind: "account_map", rows: amapRows });
  const syncOut = JSON.parse(cli("connect", "sync", "connectors/qbo_sandbox.toml", "--snapshot", snapDir));
  if (!syncOut.identity_ok) {
    throw new Error(`QBO sync failed tie-out: ${JSON.stringify(syncOut)}`);
  }

  // 3. Seed Actual driver history (2026-09..2026-11) from QBO synced revenue/COGS/OpEx.
  const actuals = [
    ["2026-09", "4280.50", "0.049060", "0.501811", "972.00"],
    ["2026-10", "4890.25", "0.049077", "0.490363", "972.00"],
    ["2026-11", "6140.00", "0.048046", "0.419055", "972.00"],
  ];
  for (const [m, rev, cogs, opex, other] of actuals) {
    call("write", {
      version: "Actual",
      reason: `QBO actuals baseline ${m}`,
      cells: [
        { input: "BaseRevenue", cell: { Time: m }, value: rev, mode: "set" },
        { input: "RevenueGrowth", cell: { Time: m }, value: "0", mode: "set" },
        { input: "CogsRatio", cell: { Time: m }, value: cogs, mode: "set" },
        { input: "OpexRatio", cell: { Time: m }, value: opex, mode: "set" },
        { input: "OtherExpensePlan", cell: { Time: m }, value: other, mode: "set" },
      ],
    });
  }

  // 4. Seed FY27 Budget drivers (seasonality ramp off QBO run-rate) + Capex spread.
  const fy27Months = Array.from({ length: 12 }, (_, i) => `2027-${String(i + 1).padStart(2, "0")}`);
  const budgetBaseByMonth = [
    "5400.00", "5600.00", "6100.00", "6400.00", "6800.00", "7100.00",
    "7200.00", "7000.00", "6700.00", "6900.00", "7300.00", "7500.00",
  ];
  const budgetCells = [];
  fy27Months.forEach((m, idx) => {
    budgetCells.push(
      { input: "BaseRevenue", cell: { Time: m }, value: budgetBaseByMonth[idx], mode: "set" },
      { input: "RevenueGrowth", cell: { Time: m }, value: "0.08", mode: "set" },
      { input: "CogsRatio", cell: { Time: m }, value: "0.05", mode: "set" },
      { input: "OpexRatio", cell: { Time: m }, value: "0.46", mode: "set" },
      { input: "OtherExpensePlan", cell: { Time: m }, value: "972.00", mode: "set" },
      { input: "CollectionRate", cell: { Time: m }, value: "0.85", mode: "set" },
      { input: "PayableRate", cell: { Time: m }, value: "0.90", mode: "set" },
      { input: "DepExpense", cell: { Time: m }, value: "250.00", mode: "set" },
    );
  });
  call("write", { version: "Budget", reason: "FY27 Budget driver calibration from QBO actuals", cells: budgetCells });
  call("write", {
    version: "Budget",
    input: "Capex",
    cell: { Time: "@FY27" },
    value: "6000.00",
    mode: "spread",
    by: "even",
    reason: "FY27 Budget Capex spread",
  });

  // 5. Seed Rolling Forecast (`Fcst`: QBO Actuals Sep-Nov 2026 + Dec 2026 + FY27 reforecast).
  const fcstCells = [
    { input: "BaseRevenue", cell: { Time: "2026-12" }, value: "6350.00", mode: "set" },
    { input: "RevenueGrowth", cell: { Time: "2026-12" }, value: "0.05", mode: "set" },
    { input: "CogsRatio", cell: { Time: "2026-12" }, value: "0.048", mode: "set" },
    { input: "OpexRatio", cell: { Time: "2026-12" }, value: "0.44", mode: "set" },
    { input: "OtherExpensePlan", cell: { Time: "2026-12" }, value: "972.00", mode: "set" },
    { input: "DepExpense", cell: { Time: "2026-12" }, value: "250.00", mode: "set" },
  ];
  fy27Months.forEach((m, idx) => {
    fcstCells.push(
      { input: "BaseRevenue", cell: { Time: m }, value: budgetBaseByMonth[idx], mode: "set" },
      { input: "RevenueGrowth", cell: { Time: m }, value: "0.11", mode: "set" },
      { input: "CogsRatio", cell: { Time: m }, value: "0.048", mode: "set" },
      { input: "OpexRatio", cell: { Time: m }, value: "0.44", mode: "set" },
      { input: "OtherExpensePlan", cell: { Time: m }, value: "972.00", mode: "set" },
      { input: "CollectionRate", cell: { Time: m }, value: "0.87", mode: "set" },
      { input: "PayableRate", cell: { Time: m }, value: "0.90", mode: "set" },
      { input: "DepExpense", cell: { Time: m }, value: "250.00", mode: "set" },
    );
  });
  call("write", { version: "Fcst", reason: "FY26-FY27 Rolling Forecast on top of QBO Actuals", cells: fcstCells });
  call("write", {
    version: "Fcst",
    input: "Capex",
    cell: { Time: "@FY27" },
    value: "7200.00",
    mode: "spread",
    by: "even",
    reason: "FY27 Forecast Capex spread",
  });

  // 6. Seed Upside & Downside scenarios (inherit Budget, override key assumptions).
  call("write", {
    version: "Upside",
    reason: "Upside scenario: +16% growth, 42% OpEx ratio",
    cells: fy27Months.flatMap((m) => [
      { input: "RevenueGrowth", cell: { Time: m }, value: "0.16", mode: "set" },
      { input: "OpexRatio", cell: { Time: m }, value: "0.42", mode: "set" },
    ]),
  });
  call("write", {
    version: "Downside",
    reason: "Downside scenario: +2% growth, 8% COGS ratio",
    cells: fy27Months.flatMap((m) => [
      { input: "RevenueGrowth", cell: { Time: m }, value: "0.02", mode: "set" },
      { input: "CogsRatio", cell: { Time: m }, value: "0.08", mode: "set" },
    ]),
  });

  // 7. Close FY26 and post three-statement plans for Budget, Fcst, Upside, Downside.
  call("run", { operator: "close_period_v1", args: { book: "mgmt", entity: "US", period: "2026-12", post: true } });
  for (const v of ["Budget", "Fcst", "Upside", "Downside"]) {
    call("run", { operator: "plan_postings_v1", args: { version: v, book: "mgmt" } });
  }

  // Record a baseline variance bridge & close review so `runs` table is rich immediately.
  call("run", {
    operator: "variance_explain_v1",
    args: { measure: "PlanRevenue", left: "Fcst", right: "Budget", dim: "Time" },
  });

  // Mark QBO synced actuals months as hard_closed, 2026-12 soft_closed, FY27 open.
  for (const p of ["2026-09", "2026-10", "2026-11"]) {
    call("data", { kind: "period_status", book: "mgmt", period: p, status: "hard_closed" });
  }
  call("data", { kind: "period_status", book: "mgmt", period: "2026-12", status: "soft_closed" });
}

function freePort() {
  return new Promise((resolve, reject) => {
    const s = net.createServer();
    s.listen(0, "127.0.0.1", () => {
      const p = s.address().port;
      s.close(() => resolve(p));
    });
    s.on("error", reject);
  });
}

async function waitForHealth(port, child) {
  for (let i = 0; i < 60; i++) {
    if (child.exitCode !== null) throw new Error(`ftern serve exited early (${child.exitCode})`);
    try {
      const r = await fetch(`http://127.0.0.1:${port}/health`);
      await r.text();
      if (r.ok) return;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for ftern serve");
}

const STATIC_FILES = new Map([
  ["/", { file: "index.html", ct: "text/html; charset=utf-8" }],
  ["/index.html", { file: "index.html", ct: "text/html; charset=utf-8" }],
  ["/styles.css", { file: "styles.css", ct: "text/css; charset=utf-8" }],
  ["/app.js", { file: "app.js", ct: "application/javascript; charset=utf-8" }],
  ["/views/revenue_review.view.json", { file: "views/revenue_review.view.json", ct: "application/json; charset=utf-8" }],
  ["/views/statements.view.json", { file: "views/statements.view.json", ct: "application/json; charset=utf-8" }],
  ["/views/planning.view.json", { file: "views/planning.view.json", ct: "application/json; charset=utf-8" }],
  ["/views/governance.view.json", { file: "views/governance.view.json", ct: "application/json; charset=utf-8" }],
]);

async function main() {
  const args = process.argv.slice(2);
  const readOnly = args.includes("--read-only");
  const forceSeed = args.includes("--seed");
  const portIdx = args.indexOf("--port");
  const frontPort = portIdx >= 0 ? Number(args[portIdx + 1]) : 7480;
  const wsIdx = args.indexOf("--ws");
  const explicitWs = wsIdx >= 0 ? args[wsIdx + 1] : null;
  const defaultLiveQbo = path.join(os.tmpdir(), "ftern_qbo_sandbox", "qbo_sandbox.ftern");

  const bin = findFternBin();
  let workDir = null;
  let wsPath;
  let wsSource;

  if (explicitWs && fs.existsSync(explicitWs)) {
    wsPath = path.resolve(explicitWs);
    wsSource = "explicit workspace";
  } else if (!forceSeed && !explicitWs && fs.existsSync(defaultLiveQbo)) {
    wsPath = defaultLiveQbo;
    wsSource = `live QuickBooks Online sandbox (${defaultLiveQbo})`;
  } else {
    workDir = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-qbo-cpm-"));
    wsPath = path.join(workDir, "qbo_cpm.ftern");
    const modelDir = path.join(workDir, "model");
    console.log("Seeding QuickBooks Online Sandbox CPM workspace (Actuals + Fcst + Budget + Upside + Downside)...");
    seedWorkspace(bin, wsPath, modelDir);
    wsSource = "QuickBooks Online Sandbox snapshot (3-way tied)";
  }

  const backendPort = await freePort();
  const serveArgs = ["--ws", wsPath, "serve", "--http", `127.0.0.1:${backendPort}`, "--ui"];
  if (readOnly) serveArgs.push("--read-only");
  const backend = spawn(bin, serveArgs, { stdio: ["ignore", "inherit", "inherit"] });
  await waitForHealth(backendPort, backend);

  const server = http.createServer((req, res) => {
    const urlPath = (req.url || "/").split("?")[0];

    const hit = STATIC_FILES.get(urlPath);
    if (hit) {
      if (req.method !== "GET") {
        res.writeHead(405, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: false, error: { code: "FTERN_NAME", message: "method not allowed" } }));
        return;
      }
      const body = fs.readFileSync(path.join(DIR, hit.file));
      res.writeHead(200, {
        "Content-Type": hit.ct,
        "Content-Security-Policy": "default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'none'",
        "X-Content-Type-Options": "nosniff",
        "Cache-Control": "no-store",
      });
      res.end(body);
      return;
    }

    if (
      urlPath === "/health" ||
      urlPath === "/tools" ||
      urlPath === "/mcp" ||
      urlPath === "/ui" ||
      urlPath.startsWith("/ui/") ||
      urlPath.startsWith("/call/")
    ) {
      const proxyReq = http.request(
        {
          hostname: "127.0.0.1",
          port: backendPort,
          path: req.url,
          method: req.method,
          headers: {
            ...req.headers,
            host: `127.0.0.1:${backendPort}`,
            origin: `http://127.0.0.1:${backendPort}`,
          },
        },
        (proxyRes) => {
          res.writeHead(proxyRes.statusCode || 500, proxyRes.headers);
          proxyRes.pipe(res);
        },
      );
      proxyReq.on("error", (err) => {
        res.writeHead(502, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: false, error: { code: "FTERN_IO", message: err.message } }));
      });
      req.pipe(proxyReq);
      return;
    }

    res.writeHead(404, { "Content-Type": "application/json" });
    res.end(JSON.stringify({ ok: false, error: { code: "FTERN_NAME", message: "not found" } }));
  });

  const cleanup = () => {
    server.close();
    backend.kill("SIGTERM");
    if (workDir) fs.rmSync(workDir, { recursive: true, force: true });
    process.exit(0);
  };
  process.on("SIGINT", cleanup);
  process.on("SIGTERM", cleanup);

  server.listen(frontPort, "127.0.0.1", () => {
    console.log(`\nftern CPM Workbench ready at: http://127.0.0.1:${frontPort}/`);
    console.log(`Raw embedded /ui/ shell:      http://127.0.0.1:${frontPort}/ui/`);
    console.log(`Source: ${wsSource} | Mode: ${readOnly ? "read-only" : "read-write"}`);
    console.log(`Workspace: ${wsPath}`);
    console.log("Press Ctrl+C to stop.\n");
  });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(err);
    process.exit(1);
  });
}

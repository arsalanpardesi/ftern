import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  FternClient,
  PendingEditQueue,
  QueryBatcher,
  buildPivotQuery,
  diffResultToTables,
  extractEditsFromSelection,
  formatValueForExcel,
  isFormulaTrigger,
  numberToDecimalString,
  parseCoords,
  mergeKeyRows,
  parseFiscalPeriods,
  pivotQueryToMatrix,
  presetFields,
  queryColumns,
  rebaseKeyRows,
  reviewResultToTable,
  sensitivityResultToMatrix,
  statementColumns,
  statementLineKind,
} from "./dist/core.js";

const DIR = path.dirname(fileURLToPath(import.meta.url));

test("numberToDecimalString uses shortest round-trip and rejects non-finite", () => {
  assert.equal(numberToDecimalString(10.5), "10.5");
  assert.equal(numberToDecimalString(0.1), "0.1");
  assert.equal(numberToDecimalString("  (1,234.50)  "), "(1,234.50)");
  assert.throws(() => numberToDecimalString(Number.NaN));
  assert.throws(() => numberToDecimalString(Number.POSITIVE_INFINITY));
});

test("formatValueForExcel returns number for <=15 sig digits and exact text for >15", () => {
  assert.equal(formatValueForExcel("12345.67 USD"), 12345.67);
  assert.equal(formatValueForExcel("123456789012345 USD"), 123456789012345);
  assert.equal(formatValueForExcel("1234567890123456.78 USD"), "1234567890123456.78");
  assert.equal(formatValueForExcel("=HYPERLINK(\"https://evil.example\")"), "=HYPERLINK(\"https://evil.example\")");
  assert.equal(isFormulaTrigger("=HYPERLINK(\"https://evil.example\")"), true);
  assert.equal(isFormulaTrigger("SalesCloud"), false);
});

test("parseCoords parses Dim=Member pairs and rejects malformed", () => {
  assert.deepEqual(parseCoords("Product=SalesCloud, Time=2026-02"), { Product: "SalesCloud", Time: "2026-02" });
  assert.throws(() => parseCoords("BadToken"));
});

test("QueryBatcher deduplicates queries within same audit seq and invalidates on change", async () => {
  let calls = 0;
  const fakeFetch = async () => {
    calls += 1;
    return {
      json: async () => ({ ok: true, detail: { columns: ["Revenue"], first_page: [{ Revenue: "100 USD" }] } }),
    };
  };
  const client = new FternClient("", fakeFetch);
  const batcher = new QueryBatcher(client);
  batcher.invalidateIfSeqChanged(5);
  const [a, b] = await Promise.all([
    batcher.cachedQuery("query Revenue", ["Fcst"]),
    batcher.cachedQuery("query Revenue", ["Fcst"]),
  ]);
  assert.equal(calls, 1);
  assert.equal(a.ok, true);
  assert.equal(b.ok, true);
  assert.equal(batcher.invalidateIfSeqChanged(6), true);
  await batcher.cachedQuery("query Revenue", ["Fcst"]);
  assert.equal(calls, 2);
});

test("PendingEditQueue sends dry_run preview, via=excel, and preserves edits on FTERN_CONFLICT", async () => {
  const sent = [];
  let conflict = true;
  const fakeFetch = async (_url, init) => {
    const body = JSON.parse(init.body);
    sent.push(body);
    if (!body.dry_run && conflict) {
      return { json: async () => ({ ok: false, error: { code: "FTERN_CONFLICT", message: "stale seq" } }) };
    }
    return { json: async () => ({ ok: true, summary: { committed: !body.dry_run, changed_cells: 1, seq: 11 } }) };
  };
  const client = new FternClient("", fakeFetch);
  const q = new PendingEditQueue();
  q.add({ version: "Fcst", input: "SeatPrice", cell: { Product: "Core" }, value: "12.5", mode: "set" });

  const prev = await q.preview(client, "test");
  assert.equal(prev.ok, true);
  assert.equal(sent[0].dry_run, true);
  assert.equal(sent[0].via, "excel");
  assert.equal(q.size(), 1);

  const c1 = await q.commit(client, 10, "test");
  assert.equal(c1.ok, false);
  assert.equal(c1.error.code, "FTERN_CONFLICT");
  assert.equal(q.size(), 1, "edits preserved for refresh-and-replay");

  conflict = false;
  const c2 = await q.commit(client, 11, "test");
  assert.equal(c2.ok, true);
  assert.equal(q.size(), 0);
});

test("static bundle security invariants: no innerHTML, no eval, no inline script", () => {
  const distDir = path.join(DIR, "dist");
  for (const name of ["core.js", "functions.js", "taskpane.js"]) {
    const src = fs.readFileSync(path.join(distDir, name), "utf8");
    assert.equal(/\binnerHTML\b/.test(src), false, `${name} must not use innerHTML`);
    assert.equal(/\beval\s*\(/.test(src), false, `${name} must not call eval`);
  }
  for (const name of ["taskpane.html", "functions.html"]) {
    const html = fs.readFileSync(path.join(distDir, name), "utf8");
    assert.equal(/<script(?![^>]*\bsrc=)/i.test(html), false, `${name} must not contain inline scripts`);
  }
});

test("buildPivotQuery and pivotQueryToMatrix put dates on top and line items as rows", () => {
  const spec = {
    measures: ["TotalRevenue", "NetIncome"],
    rowAxis: "Measures",
    colAxis: "Time.fiscal_quarter",
    versions: ["Fcst"],
    timeFilter: "@FY27",
  };
  assert.equal(
    buildPivotQuery(spec),
    "query TotalRevenue, NetIncome by Time.fiscal_quarter where Time in @FY27"
  );
  const sample = [
    { version: "Fcst", "Time.fiscal_quarter": "FY27.Q1", TotalRevenue: "100.00 USD", NetIncome: "20.00 USD" },
    { version: "Fcst", "Time.fiscal_quarter": "FY27.Q2", TotalRevenue: "110.00 USD", NetIncome: "25.00 USD" },
  ];
  const m = pivotQueryToMatrix(spec, sample, "P&L", 2);
  assert.deepEqual(m.headers, ["Line Item", "FY27.Q1", "FY27.Q2"]);
  assert.deepEqual(m.rows, [
    ["TotalRevenue", 100, 110],
    ["NetIncome", 20, 25],
  ]);
  assert.deepEqual(m.rowKinds, ["subtotal", "subtotal"]);
});

test("formatValueForExcel keeps amounts exact but shows long unitless ratios as numbers", () => {
  // A margin from division has 18 places: unitless, so a number (its % format applies).
  assert.equal(formatValueForExcel("0.256410256410256410"), 0.25641025641025641);
  // Amounts stay exact text past 15 significant digits, as before.
  assert.equal(formatValueForExcel("0.256410256410256410 USD"), "0.256410256410256410");
  // A per-unit value (its unit has a "/") is a ratio too, not an amount.
  assert.equal(formatValueForExcel("53624.635446178980116405 USD/head"), 53624.635446178980116405);
  // A large unitless integer is not a ratio: exact text.
  assert.equal(formatValueForExcel("1234567890123456789"), "1234567890123456789");
});

test("statementLineKind formats by ftern's format column and subtotal flag, not by name", () => {
  assert.equal(statementLineKind(["EbitdaMargin", "0.25", true, "percent"]), "percent");
  assert.equal(statementLineKind(["DaysSalesOutstanding", "41.2", true, "number"]), "ratio");
  // A money line whose name says "Margin" is an amount, not a percent.
  assert.equal(statementLineKind(["GrossMargin", "450000.00 USD", true, "amount"]), "subtotal");
  // "Liabilities" is not a subtotal just because of its name.
  assert.equal(statementLineKind(["Liabilities", "0.00 USD", false, "amount"]), "normal");
  // Older servers without the format column: a plain number is a ratio.
  assert.equal(statementLineKind(["Margin", "0.25", true]), "ratio");
  assert.equal(statementLineKind(["NetIncome", "100.00 USD", true]), "subtotal");
});

test("statementColumns follows the model's calendar, not fixed years", () => {
  // A February-start fiscal year (FY27 runs 2026-02..2027-01) over three years.
  const months = [];
  for (let i = 0; i < 36; i++) {
    const y = 2025 + Math.floor((i + 1) / 12), m = ((i + 1) % 12) + 1;   // FY26-01 = 2025-02
    const fy = 26 + Math.floor(i / 12), fp = (i % 12) + 1;
    months.push({ key: `${y}-${String(m).padStart(2, "0")}`, name: `FY${fy}-${String(fp).padStart(2, "0")}` });
  }
  const periods = parseFiscalPeriods(months);
  assert.equal(periods.length, 36);
  const fcst = { name: "Fcst", horizon: ["2026-02", "2027-01"] };
  const annual = statementColumns(periods, "annual", fcst, "is");
  assert.deepEqual(annual.map((c) => c.label), ["FY26 Actual", "FY27 Fcst"]);
  assert.deepEqual([annual[1].from, annual[1].to, annual[1].version], ["2026-02", "2027-01", "Fcst"]);
  assert.equal(annual[0].version, null);
  const q = statementColumns(periods, "quarterly", fcst, "is");
  assert.deepEqual(q.map((c) => [c.label, c.from, c.to]), [
    ["FY27 Q1", "2026-02", "2026-04"], ["FY27 Q2", "2026-05", "2026-07"],
    ["FY27 Q3", "2026-08", "2026-10"], ["FY27 Q4", "2026-11", "2027-01"], ["FY27 Fcst", "2026-02", "2027-01"],
  ]);
  // A balance sheet is a point in time: no full-year column; `at` is each quarter's last month.
  const bs = statementColumns(periods, "quarterly", fcst, "bs");
  assert.deepEqual(bs.map((c) => c.at), ["2026-04", "2026-07", "2026-10", "2027-01"]);
  // A calendar-year model (the saas template: FY26 = 2026) works too.
  const cal = parseFiscalPeriods(Array.from({ length: 24 }, (_, i) => ({
    key: `${2026 + Math.floor(i / 12)}-${String((i % 12) + 1).padStart(2, "0")}`,
    name: `FY${26 + Math.floor(i / 12)}-${String((i % 12) + 1).padStart(2, "0")}`,
  })));
  const budget = statementColumns(cal, "annual", { name: "Budget", horizon: ["2026-01", "2026-12"] }, "is");
  assert.deepEqual(budget.map((c) => [c.label, c.from, c.to]), [["FY26 Budget", "2026-01", "2026-12"]]);
  // A non-monthly calendar yields no columns (the pane says so instead of guessing).
  assert.deepEqual(statementColumns(parseFiscalPeriods([{ key: "W1", name: "Week 1" }]), "annual", budget[0] && { name: "Budget", horizon: [null, null] }, "is"), []);
});

test("presets come from the model's nodes, not from one model's names", () => {
  const nodes = [
    { name: "Seats", kind: "input", type: "quantity<seat>", over: "[Product, Time]" },
    { name: "Revenue", kind: "measure", type: "money<USD>", over: "[Product, Time]" },
    { name: "Payroll", kind: "measure", type: "money<USD>", over: "[Department, Time]" },
    { name: "Capex", kind: "measure", type: "money<USD>", over: "[Time]" },
    { name: "RevenuePerHead", kind: "metric", type: "money<USD>/head", over: "[]" },
  ];
  assert.deepEqual(presetFields("pnl", nodes).fields, ["Revenue", "Payroll", "Capex"]);
  assert.deepEqual(presetFields("breakdown", nodes), { fields: ["Revenue"], rowAxis: "Product", colAxis: "Time.fiscal_quarter" });
  assert.deepEqual(presetFields("kpi", nodes).fields, ["RevenuePerHead"]);
  assert.deepEqual(presetFields("clear", nodes).fields, []);
});

test("keys are kept per sheet and carry the real sheet name", () => {
  const fresh = rebaseKeyRows([["Sheet!R4C2", "Revenue", "Budget", "{}"]], "P&L");
  assert.deepEqual(fresh, [["P&L!R4C2", "Revenue", "Budget", "{}"]]);
  const existing = [["P&L!R4C2", "Old", "Budget", "{}"], ["KPIs!R4C2", "Margin", "Budget", "{}"], ["", "", "", ""]];
  // This sheet's keys are replaced; another sheet's stay; blanks are dropped.
  assert.deepEqual(mergeKeyRows(existing, "P&L", fresh), [["KPIs!R4C2", "Margin", "Budget", "{}"], ["P&L!R4C2", "Revenue", "Budget", "{}"]]);
});

test("queryColumns adds a version column only when rows span versions", () => {
  const one = { columns: ["Product", "Revenue"], first_page: [{ version: "Budget", Product: "Core", Revenue: "1 USD" }] };
  assert.deepEqual(queryColumns(one), ["Product", "Revenue"]);
  const two = { columns: ["Product", "Revenue"], first_page: [{ version: "Budget" }, { version: "Fcst" }] };
  assert.deepEqual(queryColumns(two), ["version", "Product", "Revenue"]);
});

test("sensitivityResultToMatrix builds 2D matrix with base highlight and tornado table", () => {
  const reply2d = {
    summary: { base: "1000.00 USD" },
    detail: {
      columns: ["SeatPrice", "Seats", "value", "delta"],
      first_page: [
        ["-10%", "-5%", "855.00 USD", "-145.00 USD"],
        ["-10%", "0%", "900.00 USD", "-100.00 USD"],
        ["0%", "-5%", "950.00 USD", "-50.00 USD"],
        ["0%", "0%", "1000.00 USD", "0.00 USD"],
      ],
    },
  };
  const m = sensitivityResultToMatrix(reply2d, "grid");
  assert.deepEqual(m.headers, ["SeatPrice \\ Seats", "-5%", "0%"]);
  assert.equal(m.rows.length, 2);
  assert.equal(m.baseRow, 1);
  assert.equal(m.baseCol, 2);
  assert.equal(m.rows[1][2], 1000);

  const tornado = sensitivityResultToMatrix(
    {
      summary: { base: "1000.00 USD" },
      detail: {
        columns: ["driver", "low_step", "high_step", "low_value", "high_value", "low_delta", "high_delta", "swing"],
        first_page: [["Seats", "-20%", "20%", "800.00 USD", "1200.00 USD", "-200.00 USD", "200.00 USD", "400.00 USD"]],
      },
    },
    "tornado",
  );
  assert.deepEqual(tornado.headers, ["Driver", "Low", "High", "Low Value", "High Value", "Swing"]);
  assert.equal(tornado.rows[0][5], 400);
});

test("diffResultToTables and reviewResultToTable shape Analyze tab outputs cleanly", () => {
  const diff = diffResultToTables({
    summary: { left_version: "Fcst", right_version: "Budget", model_changed: false, input_changes: 1, measure_changes: 1 },
    input_changes: [{ input: "SeatPrice", cell: "Product=Core", left: "99.00 USD", right: "85.00 USD", delta: "14.00 USD" }],
    measure_impacts: [{ measure: "Revenue", left: "1200.00 USD", right: "1000.00 USD", delta: "200.00 USD" }],
  });
  assert.equal(diff.inputRows.length, 1);
  assert.equal(diff.inputRows[0][4], 14);
  assert.equal(diff.impactRows[0][3], 200);

  const rev = reviewResultToTable({
    summary: { clean: true, errors: 0, warnings: 0, material_variances: 1, checks_passed: 6, checks_total: 6 },
    detail: { first_page: [["ok", "statement", "balance_sheet_v1", "pass", "identity_ok"]] },
  });
  assert.equal(rev.clean, true);
  assert.equal(rev.checksPassed, 6);
  assert.equal(rev.rows[0][2], "balance_sheet_v1");
});

test("extractEditsFromSelection maps multi-cell ranges against _ftern_keys and skips blanks", () => {
  const keyRows = [
    ["Plan!R4C2", "Seats", "Fcst", JSON.stringify({ Product: "Core", "Time.fiscal_quarter": "FY26-Q1", Seats: "100" })],
    ["Plan!R4C3", "Seats", "Fcst", JSON.stringify({ Product: "Core", "Time.fiscal_quarter": "FY26-Q2", Seats: "110" })],
    ["Other!R4C2", "Seats", "Budget", JSON.stringify({ Product: "Core", Time: "2026-01" })],
  ];
  // Selection starts at R4C2 (0-based rowIndex=3, colIndex=1), 1x3 with blank in col 3
  const edits = extractEditsFromSelection("Plan", 3, 1, [[125, "", 999]], keyRows);
  assert.equal(edits.length, 1);
  assert.deepEqual(edits[0], {
    version: "Fcst",
    input: "Seats",
    cell: { Product: "Core", Time: "FY26-Q1" },
    mode: "set",
    value: "125",
  });
});

test("PendingEditQueue.upsert deduplicates same-cell edits and preserves breakback via driver", async () => {
  const sent = [];
  const fakeFetch = async (_url, init) => {
    sent.push(JSON.parse(init.body));
    return { json: async () => ({ ok: true, summary: { committed: false, changed_cells: 2, seq: 1 } }) };
  };
  const client = new FternClient("", fakeFetch);
  const q = new PendingEditQueue();
  q.upsert({ version: "Fcst", input: "Seats", cell: { Time: "2026-01", Product: "Core" }, value: "100", mode: "set" });
  q.upsert({ version: "Fcst", input: "Seats", cell: { Product: "Core", Time: "2026-01" }, value: "120", mode: "set" });
  q.upsert({ version: "Fcst", input: "Revenue", cell: { Time: "@FY26" }, value: "5000000", mode: "breakback", via: "SeatPrice" });
  assert.equal(q.size(), 2);
  await q.preview(client, "goal-seek");
  assert.equal(sent[0].cells[0].value, "120");
  assert.equal(sent[0].cells[1].mode, "breakback");
  assert.equal(sent[0].cells[1].via, "SeatPrice");
});

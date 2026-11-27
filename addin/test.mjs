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
  formatValueForExcel,
  isFormulaTrigger,
  numberToDecimalString,
  parseCoords,
  pivotQueryToMatrix,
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

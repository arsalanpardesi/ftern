/**
 * Unit tests for `ui/dist/ftern-ui.js` and `ui/dist/ftern-ui-react.js`
 * (ui_components_spec §5, §6, §7, §8, §10).
 *
 * Run with: node --test ui/test.mjs
 */

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  checkTie,
  compareAmounts,
  extractFailure,
  formatAmount,
  formatCitation,
  formatPercentRatio,
  mcpAppConnection,
  parseAmount,
  parseDecimal,
  roundHalfEven,
  scaleHeaderLabel,
  serveConnection,
  wasmConnection,
} from "./dist/ftern-ui.js";
import { createFternReact } from "./dist/ftern-ui-react.js";

const DIR = path.dirname(fileURLToPath(import.meta.url));

test("shared exact decimal formatting & scaling table (2dp default, half-even, grouping, sign styles, >15 digits)", () => {
  const cases = [
    // [raw, opts, expected]
    ["24000 USD", {}, "24,000.00 USD"],
    ["1234.50 USD", {}, "1,234.50 USD"],
    ["-1234.50 USD", { signStyle: "minus" }, "-1,234.50 USD"],
    ["-1234.50 USD", { signStyle: "parens" }, "(1,234.50) USD"],
    ["0.00 USD", {}, "0.00 USD"],
    ["-0.00 USD", {}, "0.00 USD"],
    ["1234567.89 USD", { scale: "thousands" }, "1,234.57 USD"],
    ["1234567.89 USD", { scale: "thousands", decimals: 1 }, "1,234.6 USD"],
    // Half-even tie breaking (spec 03 §2): 1.25 -> 1.2 (even), 1.35 -> 1.4 (even); 2dp: 12.345 -> 12.34, 12.355 -> 12.36
    ["1250 USD", { scale: "thousands", decimals: 1 }, "1.2 USD"],
    ["1350 USD", { scale: "thousands", decimals: 1 }, "1.4 USD"],
    ["12.345 USD", {}, "12.34 USD"],
    ["12.355 USD", {}, "12.36 USD"],
    ["2500000 USD", { scale: "millions" }, "2.50 USD"],
    ["-2500000 USD", { scale: "millions", signStyle: "parens" }, "(2.50) USD"],
    ["12345678901234567890.12 USD", {}, "12,345,678,901,234,567,890.12 USD"],
    // >53-bit integer precision preserved exactly (JS Number would round 9007199254740993 to ...992)
    ["9007199254740993.01 USD", {}, "9,007,199,254,740,993.01 USD"],
    ["12.5%", {}, "12.50%"],
    ["-4.25%", { signStyle: "parens" }, "(4.25)%"],
    ["400 seat", {}, "400 seat"],
  ];
  for (const [raw, opts, expected] of cases) {
    assert.equal(formatAmount(raw, opts), expected, `formatAmount(${raw}, ${JSON.stringify(opts)})`);
  }
  assert.equal(formatPercentRatio("0.441860465116279070"), "44.19%");
  assert.equal(scaleHeaderLabel("USD", "thousands"), "USD thousands");
  assert.equal(scaleHeaderLabel("USD", "units"), "USD");
});

test("blank is never zero", () => {
  for (const blank of [null, undefined, "", "   "]) {
    const p = parseAmount(blank);
    assert.equal(p.blank, true);
    assert.equal(p.dec, null);
    assert.equal(formatAmount(blank), "");
  }
  const zero = parseAmount("0.00 USD");
  assert.equal(zero.blank, false);
  assert.equal(zero.dec?.coef, 0n);
  assert.equal(formatAmount("0.00 USD"), "0.00 USD");
});

test("exact BigInt decimal sorting preserves precision beyond 53 bits", () => {
  const vals = [
    "9007199254740995 USD",
    null,
    "9007199254740992 USD",
    "9007199254740993 USD",
    "-10.50 USD",
  ];
  const sorted = vals.slice().sort(compareAmounts);
  assert.deepEqual(sorted, [
    "-10.50 USD",
    "9007199254740992 USD",
    "9007199254740993 USD",
    "9007199254740995 USD",
    null,
  ]);
});

test("tie rule enforces exact equality and rejects 1-cent, unit, and >53-bit misses", () => {
  // Exact tie (including classic binary64 failure 0.1 + 0.2 == 0.3)
  const ok = checkTie(["0.10 USD", "0.20 USD"], "0.30 USD");
  assert.equal(ok.ok, true);
  assert.equal(ok.diff, "0.00");

  // Off by 1 cent -> fails tie rule
  const miss = checkTie(["200.00 USD", "-100.00 USD", "-19.99 USD"], "80.00 USD");
  assert.equal(miss.ok, false);
  assert.equal(miss.diff, "0.01");

  // Currency mismatch -> fails tie rule
  const ccy = checkTie(["100.00 USD", "50.00 EUR"], "150.00 USD");
  assert.equal(ccy.ok, false);
  assert.equal(ccy.diff, "UNIT_MISMATCH");

  // >53-bit precision miss where float addition would falsely look equal
  const bigMiss = checkTie(["9007199254740992 USD", "1 USD"], "9007199254740992 USD");
  assert.equal(bigMiss.ok, false);
  assert.equal(bigMiss.diff, "1");
});

test("failures-first detection catches identity_ok=false, status=break, confidence_min<1, and errors", () => {
  assert.equal(extractFailure({ ok: true, summary: { identity_ok: true, status: "ok", confidence_min: "1" } }), null);

  const idFail = extractFailure({ ok: true, summary: { identity_ok: false, status: "break" }, cite: { run_id: "r1" } });
  assert.equal(idFail?.severity, "error");
  assert.equal(idFail?.runId, "r1");

  const brk = extractFailure({ ok: true, summary: { status: "break" }, cite: { run_id: "r2" } });
  assert.equal(brk?.severity, "error");

  const lowConf = extractFailure({ ok: true, summary: { identity_ok: true, confidence_min: "0.75" } });
  assert.equal(lowConf?.severity, "warning");

  const errEnv = extractFailure({ ok: false, error: { code: "FTERN_GUARD", message: "read-only", fix: "use dry_run" } });
  assert.equal(errEnv?.severity, "error");
  assert.match(errEnv?.title ?? "", /FTERN_GUARD/);
});

test("half-even rounding and citation formatting", () => {
  const d = parseDecimal("2.5");
  assert.ok(d);
  assert.equal(roundHalfEven(d, 0).coef, 2n);
  const d3 = parseDecimal("3.5");
  assert.ok(d3);
  assert.equal(roundHalfEven(d3, 0).coef, 4n);

  const cite = formatCitation("1200.00 USD", { run_id: "run_1", model_hash: "abcdef1234567890" }, "Budget");
  assert.match(cite, /1200\.00 USD/);
  assert.match(cite, /run_id=run_1/);
  assert.match(cite, /version=Budget/);
});

test("security: built bundle has no innerHTML, eval, Function, or remote URLs", () => {
  const bundle = fs.readFileSync(path.join(DIR, "dist", "ftern-ui.js"), "utf8");
  assert.equal(bundle.includes("innerHTML"), false, "bundle must never use innerHTML");
  assert.equal(/\beval\s*\(/.test(bundle), false, "bundle must never call eval");
  assert.equal(/\bnew\s+Function\b/.test(bundle), false, "bundle must never call new Function");
  assert.equal(bundle.includes("localStorage"), false, "bundle must never persist tokens to localStorage");

  const indexHtml = fs.readFileSync(path.join(DIR, "dist", "index.html"), "utf8");
  assert.equal(/<script[^>]*>[\s\S]*\S[\s\S]*<\/script>/i.test(indexHtml), false, "index.html must have no inline script");

  const mcpHtml = fs.readFileSync(path.join(DIR, "dist", "mcp-app.html"), "utf8");
  const withoutSvgNs = mcpHtml.replaceAll("http://www.w3.org/2000/svg", "");
  assert.equal(/https?:\/\//i.test(withoutSvgNs), false, "mcp-app.html must have zero remote URLs");
});

test("serveConnection sends JSON POST with optional in-memory bearer token", async () => {
  const seen = [];
  const conn = serveConnection({
    baseUrl: "http://127.0.0.1:7470",
    token: "tok-memory-only-12345",
    fetchImpl: async (url, init) => {
      seen.push({ url, init });
      return { json: async () => ({ ok: true, verb: "head", seq: 7 }) };
    },
  });
  const res = await conn.call("head", {});
  assert.equal(res.ok, true);
  assert.equal(res.seq, 7);
  assert.equal(seen[0].url, "http://127.0.0.1:7470/call/head");
  assert.equal(seen[0].init.headers["Authorization"], "Bearer tok-memory-only-12345");
});

test("wasmConnection adapts in-memory WASM model with exact bindings & optimistic concurrency", async () => {
  let stored = "100";
  const calls = [];
  const fakeModel = {
    nodes: () => JSON.stringify([{ name: "Seats", type: "quantity<seat>", over: "[Product]", input: true }]),
    query: () => JSON.stringify({ columns: ["Product", "Seats"], dims: ["Product"], rows: [["Core", `${stored} seat`]] }),
    explain: (measure, cellJson, version, depth) => {
      calls.push({ fn: "explain", measure, cellJson, version, depth });
      return JSON.stringify({ node: measure, value: "100 seat", formula: null, children: [] });
    },
    variance: (measure, left, right, dim) => {
      calls.push({ fn: "variance", measure, left, right, dim });
      return JSON.stringify({
        rule: "variance_explain_v1",
        identity_ok: true,
        status: "ok",
        summary: { total: "20.00 USD" },
        columns: ["member", "contribution"],
        rows: [["Core", "20.00 USD"]],
      });
    },
    pvm: (volume, rate, left, right, mix) => {
      calls.push({ fn: "pvm", volume, rate, left, right, mix });
      return JSON.stringify({
        rule: "pvm_v1",
        identity_ok: true,
        status: "ok",
        summary: { total: "80.00 USD" },
        columns: ["component", "amount"],
        rows: [["volume", "80.00 USD"]],
      });
    },
    write: (argsJson) => {
      const a = JSON.parse(argsJson);
      if (!a.dry_run) stored = String(a.value);
      return JSON.stringify({ committed: !a.dry_run, changes: [{ input: "Seats", old: "100", new: String(a.value) }] });
    },
  };
  const conn = wasmConnection(fakeModel);
  const ori = await conn.call("orient", {});
  assert.equal(ori.ok, true);
  assert.equal(ori.nodes[0].name, "Seats");

  const q1 = await conn.call("query", { query: "query Seats by Product", versions: ["Budget"] });
  assert.equal(q1.ok, true);
  assert.equal(q1.detail.first_page[0][1], "100 seat");

  const exp = await conn.call("explain", { measure: "Seats", version: "Budget", cell: { Product: "Core" }, depth: 3 });
  assert.equal(exp.ok, true);
  assert.deepEqual(calls[0], { fn: "explain", measure: "Seats", cellJson: '{"Product":"Core"}', version: "Budget", depth: 3 });

  const vrun = await conn.call("run", { operator: "variance_explain_v1", args: { measure: "Rev", left: "Fcst", right: "Budget", dim: "Product" } });
  assert.equal(vrun.ok, true);
  assert.deepEqual(calls[1], { fn: "variance", measure: "Rev", left: "Fcst", right: "Budget", dim: "Product" });

  const prun = await conn.call("run", { operator: "pvm_v1", args: { volume: "Units", rate: "Price", left: "Fcst", right: "Budget", mix: "Product" } });
  assert.equal(prun.ok, true);
  assert.deepEqual(calls[2], { fn: "pvm", volume: "Units", rate: "Price", left: "Fcst", right: "Budget", mix: "Product" });

  const w1 = await conn.call("write", { version: "Budget", input: "Seats", cell: { Product: "Core" }, value: "120", if_seq: 0 });
  assert.equal(w1.ok, true);
  assert.equal(w1.summary.seq, 1);

  const stale = await conn.call("write", { version: "Budget", input: "Seats", cell: { Product: "Core" }, value: "130", if_seq: 0 });
  assert.equal(stale.ok, false);
  assert.equal(stale.error.code, "FTERN_CONFLICT");
});

test("mcpAppConnection speaks JSON-RPC tools/call and receives view specs", async () => {
  const sent = [];
  const bus = new EventTarget();
  const conn = mcpAppConnection(
    {
      postMessage(msg) {
        sent.push(msg);
        if (msg.method === "tools/call") {
          const ev = new Event("message");
          ev.data = {
            jsonrpc: "2.0",
            id: msg.id,
            result: { structuredContent: { ok: true, verb: "head", seq: 4 }, isError: false },
          };
          bus.dispatchEvent(ev);
        }
      },
    },
    bus,
  );
  assert.equal(sent[0].method, "ui/initialize");

  let pushed = null;
  conn.onViewSpec((s) => {
    pushed = s;
  });
  const notif = new Event("message");
  notif.data = {
    jsonrpc: "2.0",
    method: "ui/notifications/tool-result",
    params: { structuredContent: { ok: true, spec: { ftern_view: "1", title: "From Host" } } },
  };
  bus.dispatchEvent(notif);
  assert.equal(pushed?.title, "From Host");

  const r = await conn.call("head", {});
  assert.equal(r.ok, true);
  assert.equal(r.seq, 4);
  assert.equal(sent[1].params.name, "ftern_head");
});

test("React wrapper exposes all components and pickers without bundling React", () => {
  const created = [];
  const fakeReact = {
    createElement(type, props) {
      created.push({ type, props });
      return { type, props };
    },
    useEffect() {},
    useRef(init) {
      return { current: init };
    },
  };
  const R = createFternReact(fakeReact);
  for (const name of [
    "FternView",
    "FternStatement",
    "FternQueryGrid",
    "FternKpi",
    "FternWaterfall",
    "FternTimeseries",
    "FternScenarioCompare",
    "FternLineage",
    "FternRun",
    "FternRuns",
    "FternPeriods",
    "FternAudit",
    "FternStamp",
    "FternVersionPicker",
    "FternPeriodPicker",
    "FternMemberPicker",
    "FternInputGrid",
    "FternDriver",
  ]) {
    assert.equal(typeof R[name], "function", `missing React wrapper ${name}`);
  }
  const node = R.FternKpi({ heading: "ARR", className: "my-kpi" });
  assert.equal(node.type, "ftern-kpi");
  assert.equal(created[0].props.class, "my-kpi");
  const picker = R.FternVersionPicker({ paramName: "version", value: "Budget" });
  assert.equal(picker.type, "ftern-version-picker");
});

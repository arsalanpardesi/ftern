// End-to-end tests of the task pane against a real `ftern serve`, with a recording stand-in
// for the Excel API. Every button is clicked as a user would, and every value, number
// format and fill the add-in writes is checked.
//
//   FTERN_BIN=target/debug/ftern node --test addin/e2e.mjs
//   FTERN_E2E_WS=notebooks/three-statement/cloudforce.ftern   (optional: also run on an existing workspace)
//
// Without FTERN_BIN the tests are skipped. Nothing here needs Excel or a browser: Office.js
// is replaced by a model of the calls the add-in makes (Excel.run, ranges, sheets, settings).

import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const DIR = path.dirname(fileURLToPath(import.meta.url));
const BIN = process.env.FTERN_BIN ? path.resolve(process.env.FTERN_BIN) : null;
const TEMPLATES = ["saas", "retail", "manufacturing", "services", "real_estate", "lending", "healthcare", "energy"];
const MONEY_FMT = '#,##0;(#,##0);"-"';
const SUBTOTAL_FILL = "#f1f5f9";

// ---------- a minimal DOM built from the real taskpane.html ----------

class ClassList {
  constructor(el) { this.el = el; }
  get set() { return new Set(this.el.className.split(/\s+/).filter(Boolean)); }
  add(c) { const s = this.set; s.add(c); this.el.className = [...s].join(" "); }
  remove(c) { const s = this.set; s.delete(c); this.el.className = [...s].join(" "); }
  contains(c) { return this.set.has(c); }
  toggle(c, force) { const on = force ?? !this.contains(c); on ? this.add(c) : this.remove(c); return on; }
}

class El {
  constructor(tag, attrs = {}) {
    this.tagName = tag.toUpperCase();
    this.id = attrs.id ?? "";
    this.className = attrs.class ?? "";
    this.type = attrs.type ?? "";
    this.dataset = {};
    for (const [k, v] of Object.entries(attrs)) if (k.startsWith("data-")) this.dataset[k.slice(5)] = v;
    this.children = [];
    this.listeners = {};
    this.textContent = "";
    this.checked = false;
    this.disabled = false;
    this._value = attrs.value ?? "";
    this._sel = 0;
    this.classList = new ClassList(this);
  }
  get options() { return this.children.filter((c) => c.tagName === "OPTION"); }
  // <select> semantics: the first option is selected by default; an unknown value selects none.
  get value() {
    if (this.tagName !== "SELECT") return this._value;
    const o = this.options;
    return this._sel >= 0 && this._sel < o.length ? o[this._sel]._value : "";
  }
  set value(v) {
    if (this.tagName !== "SELECT") { this._value = String(v); return; }
    this._sel = this.options.findIndex((o) => o._value === String(v));
  }
  appendChild(c) { this.children.push(c); return c; }
  replaceChildren(...c) { this.children = [...c]; this._sel = 0; }
  addEventListener(type, fn) { (this.listeners[type] ??= []).push(fn); }
  fire(type) { for (const fn of this.listeners[type] ?? []) fn(); }
}

function domFromHtml(html) {
  const byId = new Map();
  const all = [];
  let select = null;
  const re = /<(\/?)(\w+)([^>]*)>([^<]*)/g;
  for (let m; (m = re.exec(html));) {
    const [, close, tag, rawAttrs, text] = m;
    const t = tag.toLowerCase();
    if (close) { if (t === "select") select = null; continue; }
    const attrs = {};
    for (const a of rawAttrs.matchAll(/([\w-]+)(?:="([^"]*)")?/g)) attrs[a[1]] = a[2] ?? "";
    const el = new El(t, attrs);
    if (t === "option") { el.textContent = text.trim(); if (select) select.appendChild(el); }
    if (t === "select") select = el;
    if (t === "textarea") el._value = text;
    if (el.id) byId.set(el.id, el);
    all.push(el);
  }
  return {
    readyState: "complete",
    addEventListener() {},
    getElementById(id) {
      const el = byId.get(id);
      if (!el) throw new Error(`taskpane.html has no element #${id}`);
      return el;
    },
    createElement(tag) { return new El(tag); },
    querySelectorAll(sel) {
      const m = /^\.([\w-]+)(?:\[data-([\w-]+)\])?$/.exec(sel);
      if (!m) throw new Error(`unsupported selector ${sel}`);
      return all.filter((e) => e.classList.contains(m[1]) && (!m[2] || m[2] in e.dataset));
    },
  };
}

// ---------- a model of the Excel API calls the add-in makes ----------

function colLetters(n) { let s = ""; n += 1; while (n > 0) { const r = (n - 1) % 26; s = String.fromCharCode(65 + r) + s; n = Math.floor((n - 1) / 26); } return s; }

class Sheet {
  constructor(name) { this.name = name; this.cells = new Map(); this.tables = []; this.visibility = "Visible"; this.tables.add = (range, headers) => this.tables.push({ range, headers }); }
  cell(r, c) { const k = `${r},${c}`; if (!this.cells.has(k)) this.cells.set(k, { value: "", fmt: "General" }); return this.cells.get(k); }
  get(r, c) { return this.cells.get(`${r},${c}`); }
  load() {}
  getRange(addr) { const m = /^([A-Z]+)(\d+)$/.exec(addr); let c = 0; for (const ch of m[1]) c = c * 26 + ch.charCodeAt(0) - 64; return new Range(this, Number(m[2]) - 1, c - 1, 1, 1); }
  getRangeByIndexes(r, c, nr, nc) { return new Range(this, r, c, nr, nc); }
  getUsedRangeOrNullObject() {
    if (this.cells.size === 0) return { isNullObject: true };
    let r1 = Infinity, c1 = Infinity, r2 = -1, c2 = -1;
    for (const k of this.cells.keys()) { const [r, c] = k.split(",").map(Number); r1 = Math.min(r1, r); c1 = Math.min(c1, c); r2 = Math.max(r2, r); c2 = Math.max(c2, c); }
    const rg = new Range(this, r1, c1, r2 - r1 + 1, c2 - c1 + 1);
    rg.isNullObject = false;
    return rg;
  }
  // The used rows as plain arrays (for assertions).
  grid() {
    const u = this.getUsedRangeOrNullObject();
    if (u.isNullObject) return [];
    u.load("values");
    return u.values;
  }
}

class Range {
  constructor(sheet, r, c, nr, nc) {
    Object.assign(this, { sheet, r, c, nr, nc, isNullObject: false });
    const each = (fn) => { for (let i = 0; i < nr; i++) for (let j = 0; j < nc; j++) fn(sheet.cell(r + i, c + j)); };
    this.format = {
      font: {
        set bold(v) { each((x) => (x.bold = v)); }, set italic(v) { each((x) => (x.italic = v)); },
        set size(v) { each((x) => (x.size = v)); }, set color(v) { each((x) => (x.color = v)); },
      },
      fill: { set color(v) { each((x) => (x.fill = v)); } },
      autofitColumns() {},
    };
  }
  shape(m, what) {
    // Excel rejects a 2-D array whose shape differs from the range.
    if (!Array.isArray(m) || m.length !== this.nr || m.some((row) => !Array.isArray(row) || row.length !== this.nc)) {
      throw new Error(`InvalidArgument: ${what} is not ${this.nr}x${this.nc} at ${this.sheet.name}!${colLetters(this.c)}${this.r + 1}`);
    }
  }
  set values(m) { this.shape(m, "values"); m.forEach((row, i) => row.forEach((v, j) => (this.sheet.cell(this.r + i, this.c + j).value = v))); }
  get values() { return this._loaded; }
  set numberFormat(m) { this.shape(m, "numberFormat"); m.forEach((row, i) => row.forEach((f, j) => (this.sheet.cell(this.r + i, this.c + j).fmt = f))); }
  load(what) {
    if (what === "values" || (Array.isArray(what) && what.includes("values"))) {
      this._loaded = Array.from({ length: this.nr }, (_, i) => Array.from({ length: this.nc }, (_, j) => this.sheet.get(this.r + i, this.c + j)?.value ?? ""));
    }
  }
  clear() { for (let i = 0; i < this.nr; i++) for (let j = 0; j < this.nc; j++) this.sheet.cells.delete(`${this.r + i},${this.c + j}`); }
}

function makeExcel() {
  const sheets = new Map();
  let active = null;
  const book = {
    calculations: 0,
    selected: { rowIndex: 0, columnIndex: 0 },
    sheets,
    addSheet(name) { const s = new Sheet(name); sheets.set(name, s); return s; },
    activate(name) { active = sheets.get(name) ?? book.addSheet(name); return active; },
  };
  book.activate("Sheet1");
  let inflight = 0;
  const workbook = {
    worksheets: {
      getActiveWorksheet: () => active,
      getItem: (name) => { const s = sheets.get(name); if (!s) throw new Error(`ItemNotFound: ${name}`); return s; },
      getItemOrNullObject: (name) => sheets.get(name) ?? { isNullObject: true },
      add: (name) => book.addSheet(name),
    },
    getSelectedRange: () => ({ ...book.selected, load() {} }),
    application: { calculate: () => { book.calculations++; } },
  };
  const Excel = {
    run: async (fn) => { inflight++; try { return await fn({ workbook, sync: async () => {} }); } finally { inflight--; } },
    SheetVisibility: { veryHidden: "VeryHidden" },
    CalculationType: { full: "Full" },
  };
  return { Excel, book, busy: () => inflight > 0 };
}

// ---------- a real ftern server per workspace ----------

function cli(...args) {
  const r = spawnSync(BIN, args, { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`ftern ${args.join(" ")}: ${r.stderr || r.stdout}`);
  return r.stdout;
}

async function startServer(ws, readOnly = false) {
  const port = 20000 + Math.floor(Math.random() * 20000);
  const args = ["--ws", ws, "serve", "--http", `127.0.0.1:${port}`, ...(readOnly ? ["--read-only"] : [])];
  const proc = spawn(BIN, args, { stdio: ["ignore", "ignore", "pipe"] });
  const base = `http://127.0.0.1:${port}`;
  for (let i = 0; i < 100; i++) {
    try { if ((await fetch(`${base}/health`)).ok) return { base, stop: () => proc.kill() }; } catch { /* not up yet */ }
    await new Promise((r) => setTimeout(r, 100));
  }
  proc.kill();
  throw new Error("ftern serve did not start");
}

// ---------- boot the real compiled task pane against a server ----------

const realFetch = globalThis.fetch.bind(globalThis);
const net = { base: "", inflight: 0 };
globalThis.fetch = async (url, opts) => {
  net.inflight++;
  try { return await realFetch(String(url).startsWith("http") ? url : net.base + url, opts); } finally { net.inflight--; }
};
globalThis.window = { setInterval: () => 0, clearInterval() {} };
let paneCount = 0;

async function openPane(base) {
  net.base = base;
  const doc = domFromHtml(fs.readFileSync(path.join(DIR, "dist", "taskpane.html"), "utf8"));
  const settings = new Map();
  const excel = makeExcel();
  globalThis.document = doc;
  globalThis.Excel = excel.Excel;
  globalThis.Office = {
    context: { document: { settings: { get: (k) => settings.get(k), set: (k, v) => settings.set(k, JSON.parse(JSON.stringify(v))), saveAsync: (cb) => cb() } } },
    onReady: (cb) => cb(),
  };
  await import(`./dist/taskpane.js?pane=${++paneCount}`);
  const settle = async () => {
    // Event handlers start work without returning it: wait until no request or Excel.run is
    // in flight for several turns of the event loop.
    for (let quiet = 0; quiet < 5;) {
      await new Promise((r) => setTimeout(r, 15));
      quiet = net.inflight === 0 && !excel.busy() ? quiet + 1 : 0;
    }
  };
  await settle();
  const el = (id) => doc.getElementById(id);
  const click = async (id) => { el(id).fire("click"); await settle(); };
  const error = () => (el("error-box").classList.contains("hidden") ? "" : el("error-box").textContent);
  return { doc, el, click, settle, error, excel, settings };
}

// ---------- what a well-formed sheet looks like ----------

/** Rows below the header (row 3) up to the footnote: [label, ...values] with formats. */
function dataRows(sheet) {
  const out = [];
  for (let r = 3; ; r++) {
    const label = sheet.get(r, 0);
    if (!label || label.value === "") break;
    const cells = [];
    for (let c = 1; sheet.get(r, c) !== undefined; c++) cells.push(sheet.get(r, c));
    out.push({ r, label: label.value, labelFmt: label.fmt, fill: label.fill, cells });
  }
  return out;
}

function headerRow(sheet) {
  const h = [];
  for (let c = 0; sheet.get(2, c) !== undefined; c++) h.push(sheet.get(2, c).value);
  return h;
}

const exactText = [];

/** Every value cell is a formatted number or blank; labels are text. Returns the rows. */
function assertFormatted(sheet, where) {
  const rows = dataRows(sheet);
  assert.ok(rows.length > 0, `${where}: no rows`);
  for (const row of rows) {
    assert.equal(row.labelFmt, "@", `${where} ${row.label}: label is text`);
    row.cells.forEach((cell, i) => {
      if (cell.value === "") return;
      // The documented exception (14 §8): an amount Excel cannot hold exactly is exact text.
      if (typeof cell.value === "string" && /^-?\d+(\.\d+)?$/.test(cell.value)) {
        const sig = cell.value.replace(/^-/, "").replace(".", "").replace(/^0+/, "").replace(/0+$/, "").length;
        assert.ok(sig > 15, `${where} ${row.label} col ${i + 1}: ${cell.value} could be a number`);
        exactText.push(`${where} ${row.label}: ${cell.value}`);
        return;
      }
      assert.equal(typeof cell.value, "number", `${where} ${row.label} col ${i + 1}: ${JSON.stringify(cell.value)} is not a number`);
      assert.notEqual(cell.fmt, "@", `${where} ${row.label} col ${i + 1}: number written with text format`);
      assert.ok([MONEY_FMT, "0.0%", "0.00"].includes(cell.fmt), `${where} ${row.label}: unexpected format ${cell.fmt}`);
    });
  }
  return rows;
}

// ---------- the scenarios ----------

async function statementScenarios(pane, label) {
  const { el, click, error, excel } = pane;
  const results = {};
  for (const horizon of ["annual", "quarterly"]) {
    el("stmt-horizon").value = horizon;
    for (const kind of ["is", "bs", "cf"]) {
      const name = `${kind}-${horizon}`;
      excel.book.activate(name);
      await click(`btn-stmt-${kind}`);
      assert.equal(error(), "", `${label} ${name}: ${error()}`);
      const sheet = excel.book.sheets.get(name);
      const hdr = headerRow(sheet);
      assert.equal(hdr[0], "Line Item", `${label} ${name}: header`);
      assert.ok(hdr.length >= 2, `${label} ${name}: at least one period column`);
      const rows = assertFormatted(sheet, `${label} ${name}`);
      // The last two lines are formatted like the rest (the reported defect).
      for (const row of rows.slice(-2)) {
        for (const cell of row.cells) if (cell.value !== "") assert.equal(typeof cell.value, "number", `${label} ${name} last line ${row.label}`);
      }
      const foot = sheet.get(3 + rows.length + 1, 0);
      assert.match(String(foot?.value), /identity_ok=true/, `${label} ${name}: footnote ${foot?.value}`);
      results[name] = { sheet, rows, hdr };
    }
  }
  // Balance sheet ties on its face: LiabilitiesAndEquity = Assets in every column.
  for (const h of ["annual", "quarterly"]) {
    const { rows } = results[`bs-${h}`];
    const a = rows.find((r) => r.label === "Assets"), le = rows.find((r) => r.label === "LiabilitiesAndEquity");
    if (a && le) assert.deepEqual(le.cells.map((c) => c.value), a.cells.map((c) => c.value), `${label} bs-${h}: L&E = Assets`);
    // A balance sheet is a point in time: no full-year column in quarterly mode.
    if (h === "quarterly") assert.ok(!results[`bs-${h}`].hdr.slice(1).some((x) => !/ Q\d$/.test(x)), `${label}: bs quarterly columns ${results[`bs-${h}`].hdr}`);
  }
  // Cash-flow subtotals are shaded, other lines are not.
  const cf = results["cf-annual"].rows;
  for (const r of cf) {
    const isSub = r.label === "CashFromOperations" || r.label === "NetChangeInCash";
    assert.equal(r.fill === SUBTOTAL_FILL, isSub, `${label} cf ${r.label}: subtotal shading`);
  }
  // Income-statement ratio lines (metric ... format percent) are percentages.
  for (const r of results["is-annual"].rows) {
    if (/Margin$/.test(r.label) && r.cells.some((c) => typeof c.value === "number" && Math.abs(c.value) <= 5)) {
      assert.equal(r.cells.find((c) => c.value !== "").fmt, "0.0%", `${label} ${r.label}: percent`);
    }
  }
  return results;
}

async function pivotScenarios(pane, label) {
  const { el, click, error, excel, doc } = pane;
  const chips = doc.querySelectorAll(".chip[data-preset]");
  const made = [];
  for (const preset of ["pnl", "breakdown", "kpi"]) {
    chips.find((c) => c.dataset.preset === preset).fire("click");
    const fields = el("field-list").children.filter((r) => r.children[0]?.children[0]?.checked).length;
    if (fields === 0) continue; // e.g. a model without metrics has no KPI preset to insert
    el("pivot-time").value = ""; // all periods: a fixed year could lie outside the version's horizon
    const name = `pivot-${preset}`;
    excel.book.activate(name);
    await click("btn-insert-pivot");
    assert.equal(error(), "", `${label} ${name}: ${error()}`);
    const sheet = excel.book.sheets.get(name);
    assertFormatted(sheet, `${label} ${name}`);
    made.push(name);
  }
  // A period outside the version's horizon says so instead of writing an empty grid.
  chips.find((c) => c.dataset.preset === "pnl").fire("click");
  el("pivot-time").value = el("pivot-time").options[1]?.value ?? "";
  el("pivot-version").value = el("pivot-version").options.map((o) => o._value).find((v) => v !== "Actual") ?? el("pivot-version").value;
  excel.book.activate("pivot-empty");
  await click("btn-insert-pivot");
  if (error()) assert.match(error(), /^No values for /, `${label}: empty result message`);
  el("pivot-time").value = "";
  // A flat Excel table too.
  excel.book.activate("table");
  chips.find((c) => c.dataset.preset === "pnl").fire("click");
  await click("btn-insert-table");
  assert.equal(error(), "", `${label} table: ${error()}`);
  assert.equal(excel.book.sheets.get("table").tables.length, 1, `${label}: an Excel table was added`);
  // Compared with a second version, the flat table carries a version column.
  const versions = el("pivot-compare").options.map((o) => o._value).filter((v) => v && v !== el("pivot-version").value);
  if (versions.length) {
    el("pivot-compare").value = versions[0];
    excel.book.activate("table-compare");
    await click("btn-insert-table");
    assert.equal(error(), "", `${label} table-compare: ${error()}`);
    assert.equal(headerRow(excel.book.sheets.get("table-compare"))[0], "version", `${label}: comparison table has a version column`);
    el("pivot-compare").value = "";
  }
  return made;
}

async function explainScenario(pane, label, pivots) {
  const { el, click, excel } = pane;
  if (pivots.length < 2) return;
  // Keys survive across sheets and are matched by sheet and cell: the same position on two
  // grids explains each grid's own measure.
  const keys = excel.book.sheets.get("_ftern_keys").grid();
  for (const p of pivots) assert.ok(keys.some((k) => String(k[0]).startsWith(`${p}!`)), `${label}: keys for ${p}`);
  assert.ok(!keys.some((k) => String(k[0]).startsWith("Active!") || String(k[0]).startsWith("Sheet!")), `${label}: keys carry real sheet names`);
  for (const p of pivots.slice(0, 2)) {
    excel.book.activate(p);
    excel.book.selected = { rowIndex: 3, columnIndex: 1 };
    const key = keys.find((k) => k[0] === `${p}!R4C2`);
    await click("btn-explain");
    const tree = el("explain-tree");
    const findName = (node) => {
      if (!node) return "";
      if (node.classList?.contains("tree-name")) return node.textContent;
      for (const ch of node.children ?? []) {
        const hit = findName(ch);
        if (hit) return hit;
      }
      return "";
    };
    const rootName = findName(tree);
    if (key) assert.equal(rootName, key[1], `${label}: explain on ${p} R4C2 explains ${key[1]}, got ${JSON.stringify(rootName)}`);
  }
}

async function refreshScenario(pane, label, ws) {
  const { el, click, error, excel, settings } = pane;
  const grids = settings.get("ftern_grids") ?? [];
  assert.ok(grids.some((g) => g.kind === "statement"), `${label}: statements are saved for refresh`);
  assert.equal(new Set(grids.map((g) => g.sheet)).size, grids.length, `${label}: one saved grid per sheet`);
  const before = excel.book.calculations;
  await click("btn-refresh-all");
  assert.equal(error(), "", `${label} refresh: ${error()}`);
  assert.equal(excel.book.calculations, before + 1, `${label}: FTERN functions recalculated`);
  const stamp = excel.book.sheets.get("_ftern_pack_stamp").grid();
  assert.deepEqual(stamp[0].slice(0, 6), ["Grid", "Kind", "Sheet", "Query", "Version(s)", "Run ids"]);
  assert.equal(stamp.length - 1, grids.length, `${label}: every grid stamped`);
  assert.ok(stamp.slice(1).filter((r) => r[1] === "statement").every((r) => /^R\d+/.test(r[5])), `${label}: statements stamped with run ids`);
}

for (const t of TEMPLATES) {
  test(`task pane on the ${t} template`, { skip: !BIN && "set FTERN_BIN to run" }, async () => {
    const d = fs.mkdtempSync(path.join(os.tmpdir(), `ftern-e2e-${t}-`));
    cli("init", path.join(d, "m"), "--template", t);
    const ws = path.join(d, "plan.ftern");
    cli("--ws", ws, "load", path.join(d, "m"));
    for (const v of JSON.parse(cli("--ws", ws, "--json", "call", "orient", "{}")).versions.map((v) => v.name).filter((v) => v !== "Actual")) {
      cli("--ws", ws, "run", "plan_postings_v1", "--arg", `version=${v}`, "--arg", "book=mgmt");
    }
    const srv = await startServer(ws);
    try {
      const pane = await openPane(srv.base);
      assert.equal(pane.error(), "", `${t} boot: ${pane.error()}`);
      assert.equal(pane.el("status-badge").textContent, "Connected");
      assert.ok(pane.el("pivot-time").options.some((o) => /^@FY\d\d$/.test(o._value)), `${t}: period filter from the calendar`);
      await statementScenarios(pane, t);
      const pivots = await pivotScenarios(pane, t);
      await explainScenario(pane, t, pivots);
      await refreshScenario(pane, t, ws);
    } finally {
      srv.stop();
    }
  });
}

test("writeback: stage, preview, commit, and a conflict", { skip: !BIN && "set FTERN_BIN to run" }, async () => {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-e2e-write-"));
  cli("init", path.join(d, "m"), "--template", "saas");
  const ws = path.join(d, "plan.ftern");
  cli("--ws", ws, "load", path.join(d, "m"));
  const srv = await startServer(ws);
  try {
    const { el, click, error } = await openPane(srv.base);
    el("write-version").value = "Fcst";
    el("write-input").value = "Seats";
    el("write-mode").value = "set";
    el("write-cell").value = "Product=Core, Time=2026-06";
    el("write-value").value = "500";
    await click("btn-stage-edit");
    assert.equal(error(), "");
    assert.equal(el("pending-summary").textContent, "1 pending edit(s)");
    await click("btn-preview-batch");
    const preview = JSON.parse(el("write-output").textContent);
    assert.equal(preview.ok, true, JSON.stringify(preview));
    assert.equal(preview.summary.committed, false, "a preview writes nothing");
    await click("btn-commit-batch");
    const commit = JSON.parse(el("write-output").textContent);
    assert.equal(commit.ok, true, JSON.stringify(commit));
    // Read through the server: it holds the workspace's lock.
    const q = await (await fetch(`${srv.base}/call/query`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ query: "query Seats where Product = Product.Core and Time = @2026-06", versions: ["Fcst"] }) })).json();
    assert.equal(q.detail.first_page[0].Seats, "500 seat");
    // A write from elsewhere moves the audit sequence: the pane's next commit conflicts.
    await fetch(`${srv.base}/call/write`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ version: "Fcst", input: "Seats", cell: { Product: "Pro", Time: "2026-06" }, value: "7" }) });
    el("write-value").value = "600";
    await click("btn-stage-edit");
    await click("btn-commit-batch");
    assert.equal(el("conflict-banner").classList.contains("hidden"), false, `conflict shown: ${el("write-output").textContent}`);
    await click("btn-conflict-replay");
    assert.equal(JSON.parse(el("write-output").textContent).ok, true, "replay after refresh commits");
  } finally {
    srv.stop();
  }
});

test("read-only server: the pane says so and cannot commit", { skip: !BIN && "set FTERN_BIN to run" }, async () => {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-e2e-ro-"));
  cli("init", path.join(d, "m"), "--template", "saas");
  const ws = path.join(d, "plan.ftern");
  cli("--ws", ws, "load", path.join(d, "m"));
  const srv = await startServer(ws, true);
  try {
    const { el } = await openPane(srv.base);
    assert.equal(el("status-badge").textContent, "Read-Only");
    assert.equal(el("readonly-banner").classList.contains("hidden"), false);
    assert.equal(el("btn-commit-batch").disabled, true);
  } finally {
    srv.stop();
  }
});

test("custom functions FTERN.VALUE, FTERN.QUERY and FTERN.STAMP", { skip: !BIN && "set FTERN_BIN to run" }, async () => {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-e2e-fn-"));
  cli("init", path.join(d, "m"), "--template", "saas");
  const ws = path.join(d, "plan.ftern");
  cli("--ws", ws, "load", path.join(d, "m"));
  const srv = await startServer(ws);
  try {
    net.base = srv.base;
    const fns = await import("./dist/functions.js");
    // 400 seats x 60 USD/seat (the template's defaults).
    assert.equal(await fns.fternValue("Revenue", "Budget", "Product=Core", "Time=@2026-06"), 24000);
    assert.equal(await fns.fternValue("Revenue", "Budget", "Product=Core", "Time=2026-06"), 24000);
    const grid = await fns.fternQuery("query Revenue by Product where Time = @FY26", "Budget");
    assert.deepEqual(grid[0], ["Product", "Revenue"], "one version: no version column");
    assert.deepEqual(grid.slice(1).map((r) => r[1]), [288000, 288000]);
    // Two versions: each row says which version it is.
    const cmp = await fns.fternQuery("query Revenue by Product where Time = @FY26 for Version in (Budget, Fcst)");
    assert.equal(cmp[0][0], "version");
    assert.deepEqual(new Set(cmp.slice(1).map((r) => r[0])), new Set(["Budget", "Fcst"]));
    assert.match(await fns.fternStamp(), /^model=[0-9a-f]{64} seq=\d+$/);
  } finally {
    srv.stop();
  }
});

test("task pane on an existing workspace (FTERN_E2E_WS)", { skip: (!BIN || !process.env.FTERN_E2E_WS) && "set FTERN_BIN and FTERN_E2E_WS to run" }, async () => {
  // Work on a copy, so the original workspace is never touched.
  const src = path.resolve(process.env.FTERN_E2E_WS);
  const d = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-e2e-ws-"));
  const ws = path.join(d, path.basename(src));
  fs.copyFileSync(src, ws);
  if (fs.existsSync(`${src}.wal`)) fs.copyFileSync(`${src}.wal`, `${ws}.wal`);
  const srv = await startServer(ws);
  try {
    const pane = await openPane(srv.base);
    assert.equal(pane.error(), "", `boot: ${pane.error()}`);
    await statementScenarios(pane, path.basename(src));
    const pivots = await pivotScenarios(pane, path.basename(src));
    await explainScenario(pane, path.basename(src), pivots);
    await refreshScenario(pane, path.basename(src), ws);
  } finally {
    srv.stop();
  }
});

test.after(() => {
  if (exactText.length) console.log(`exact-text amounts (more than 15 significant digits, by design):\n  ${exactText.join("\n  ")}`);
});

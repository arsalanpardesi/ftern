// Compiled from addin/src/core.ts (zero runtime npm dependencies).

export function numberToDecimalString(v) {
  if (typeof v === "number") {
    if (!Number.isFinite(v)) {
      throw new Error("Non-finite number cannot be written to ftern");
    }
    return v.toString();
  }
  return String(v).trim();
}

export function formatValueForExcel(raw) {
  if (raw === null || raw === undefined || raw === "") return "";
  const s = String(raw).trim();
  const numPart = s.split(/\s+/)[0];
  if (!/^-?\d+(\.\d+)?$/.test(numPart)) {
    return s;
  }
  const digits = numPart.replace(/^-/, "").replace(".", "").replace(/^0+/, "").replace(/0+$/, "");
  if (digits.length <= 15) {
    return Number(numPart);
  }
  return numPart;
}

export function isFormulaTrigger(text) {
  return /^[=+\-@\t\r]/.test(text);
}

export function parseCoords(spec) {
  const out = {};
  for (const part of spec.split(",")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const eq = trimmed.indexOf("=");
    if (eq <= 0) {
      throw new Error(`Invalid coordinate "${trimmed}"; expected Dim=Member`);
    }
    out[trimmed.slice(0, eq).trim()] = trimmed.slice(eq + 1).trim();
  }
  return out;
}

export class FternClient {
  constructor(baseUrl = "", fetchImpl = globalThis.fetch.bind(globalThis)) {
    this.token = null;
    this.baseUrl = baseUrl.replace(/\/$/, "");
    this.fetchImpl = fetchImpl;
  }

  setToken(token) {
    this.token = token && token.trim() ? token.trim() : null;
  }

  async call(verb, args = {}) {
    const headers = { "Content-Type": "application/json" };
    if (this.token) {
      headers["Authorization"] = `Bearer ${this.token}`;
    }
    const resp = await this.fetchImpl(`${this.baseUrl}/call/${encodeURIComponent(verb)}`, {
      method: "POST",
      headers,
      body: JSON.stringify(args),
    });
    return await resp.json();
  }

  async head() {
    const r = await this.call("head", {});
    if (!r.ok) throw new Error(r.error?.message ?? "head failed");
    return {
      seq: Number(r.seq ?? 0),
      model_hash: r.model_hash ?? null,
      at: r.at ?? null,
    };
  }

  async tools() {
    return this.call("tools", {});
  }

  async orient() {
    return this.call("orient", {});
  }

  async query(queryText, versions = [], asRecorded) {
    const args = { query: queryText, versions, page_rows: 100000 };
    if (asRecorded && asRecorded.trim()) {
      args.as_recorded = asRecorded.trim();
    }
    return this.call("query", args);
  }

  async explain(measure, version, cell, depth = 2) {
    return this.call("explain", { measure, version, cell, depth });
  }
}

export class QueryBatcher {
  constructor(client) {
    this.client = client;
    this.cacheSeq = -1;
    this.cache = new Map();
  }

  invalidateIfSeqChanged(seq) {
    if (seq !== this.cacheSeq) {
      this.cacheSeq = seq;
      this.cache.clear();
      return true;
    }
    return false;
  }

  currentSeq() {
    return this.cacheSeq;
  }

  cachedQuery(queryText, versions) {
    const key = JSON.stringify([queryText, versions]);
    let p = this.cache.get(key);
    if (!p) {
      p = this.client.query(queryText, versions);
      this.cache.set(key, p);
    }
    return p;
  }
}

export class PendingEditQueue {
  constructor() {
    this.edits = [];
  }

  add(edit) {
    this.edits.push(edit);
  }

  list() {
    return [...this.edits];
  }

  clear() {
    this.edits = [];
  }

  size() {
    return this.edits.length;
  }

  async preview(client, reason) {
    if (this.edits.length === 0) {
      return { ok: false, error: { code: "FTERN_TYPE", message: "No pending edits to preview" } };
    }
    const args = { cells: this.edits, dry_run: true, via: "excel" };
    if (reason) args.reason = reason;
    return client.call("write", args);
  }

  async commit(client, ifSeq, reason) {
    if (this.edits.length === 0) {
      return { ok: false, error: { code: "FTERN_TYPE", message: "No pending edits to commit" } };
    }
    const args = { cells: this.edits, dry_run: false, if_seq: ifSeq, via: "excel" };
    if (reason) args.reason = reason;
    const r = await client.call("write", args);
    if (r.ok) {
      this.edits = [];
    }
    return r;
  }
}

export function buildPivotQuery(spec) {
  if (!spec.measures || spec.measures.length === 0) {
    throw new Error("Select at least one measure or input.");
  }
  const byDims = [];
  for (const ax of [spec.rowAxis, spec.colAxis]) {
    if (ax && ax !== "Measures" && ax !== "Version" && !byDims.includes(ax)) {
      byDims.push(ax);
    }
  }
  const byClause = byDims.length ? ` by ${byDims.join(", ")}` : "";
  const whereClause = spec.timeFilter && spec.timeFilter.trim()
    ? ` where Time in ${spec.timeFilter.trim()}`
    : "";
  return `query ${spec.measures.join(", ")}${byClause}${whereClause}`;
}

export function pivotQueryToMatrix(spec, rows, sheetName = "Sheet1", startRow = 3) {
  const rowKinds = [];
  const keyRows = [];

  if (spec.rowAxis === "Measures") {
    const colKey = spec.colAxis === "Version" ? "version" : spec.colAxis;
    const colLabels = [];
    const seenCols = new Set();
    const multiVer = (spec.versions?.length ?? 0) > 1 && spec.colAxis !== "Version";

    const colIdOf = (r) => {
      const base = colKey ? String(r[colKey] ?? r.version ?? "Total") : String(r.version ?? "Total");
      return multiVer ? `${base} (${String(r.version ?? "")})` : base;
    };

    for (const r of rows) {
      const cid = colIdOf(r);
      if (!seenCols.has(cid)) {
        seenCols.add(cid);
        colLabels.push(cid);
      }
    }
    const headers = ["Line Item", ...colLabels];
    const lookup = new Map();
    for (const r of rows) {
      lookup.set(colIdOf(r), r);
    }

    const matrixRows = [];
    for (let mIdx = 0; mIdx < spec.measures.length; mIdx++) {
      const m = spec.measures[mIdx];
      const outRow = [m];
      for (let cIdx = 0; cIdx < colLabels.length; cIdx++) {
        const rec = lookup.get(colLabels[cIdx]);
        const v = rec ? formatValueForExcel(rec[m]) : "";
        outRow.push(v);
        if (rec && typeof v === "number") {
          keyRows.push([
            `${sheetName}!R${startRow + 1 + mIdx}C${cIdx + 2}`,
            m,
            String(rec.version ?? spec.versions?.[0] ?? ""),
            JSON.stringify(rec),
          ]);
        }
      }
      matrixRows.push(outRow);
      const isPct = m.endsWith("Pct") || m.endsWith("Rate") || m.endsWith("Margin");
      const isSub = /^(Total|GrossProfit|OperatingIncome|PretaxIncome|NetIncome|FreeCashFlow|EBITDA)/.test(m);
      rowKinds.push(isPct ? "percent" : isSub ? "subtotal" : "normal");
    }
    return { headers, rows: matrixRows, rowKinds, keyRows };
  }

  const rowField = spec.rowAxis;
  const colField = spec.colAxis === "Version" ? "version" : spec.colAxis;
  const measure = spec.measures[0];
  const rowLabels = [];
  const colLabels = [];
  const grid = new Map();

  for (const r of rows) {
    const rl = String(r[rowField] ?? "");
    const cl = colField === "Measures" ? measure : String(r[colField] ?? r.version ?? "Total");
    if (!rowLabels.includes(rl)) rowLabels.push(rl);
    if (!colLabels.includes(cl)) colLabels.push(cl);
    grid.set(`${rl}\0${cl}`, r);
  }

  const headers = [rowField, ...colLabels];
  const matrixRows = [];
  for (let rIdx = 0; rIdx < rowLabels.length; rIdx++) {
    const rl = rowLabels[rIdx];
    const outRow = [rl];
    for (let cIdx = 0; cIdx < colLabels.length; cIdx++) {
      const rec = grid.get(`${rl}\0${colLabels[cIdx]}`);
      const v = rec ? formatValueForExcel(rec[measure]) : "";
      outRow.push(v);
      if (rec && typeof v === "number") {
        keyRows.push([
          `${sheetName}!R${startRow + 1 + rIdx}C${cIdx + 2}`,
          measure,
          String(rec.version ?? spec.versions?.[0] ?? ""),
          JSON.stringify(rec),
        ]);
      }
    }
    matrixRows.push(outRow);
    rowKinds.push("normal");
  }
  return { headers, rows: matrixRows, rowKinds, keyRows };
}


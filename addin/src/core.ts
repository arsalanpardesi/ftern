// Core client, decimal-boundary conversion, formula-injection guard,
// custom-function batcher, and pending writeback queue.

export interface FternError {
  code: string;
  message: string;
  fix?: string | null;
  cells?: string[];
}

export interface FternEnvelope {
  ok: boolean;
  verb?: string;
  error?: FternError;
  [key: string]: unknown;
}

export interface HeadInfo {
  seq: number;
  model_hash: string | null;
  at: string | null;
}

export interface PendingEdit {
  version: string;
  input: string;
  cell: Record<string, string>;
  value?: string;
  mode: "set" | "spread" | "adjust" | "clear" | "breakback";
  by?: string;
  via?: string;
}

/** What a statement grid re-runs on refresh. */
export interface StatementSpec {
  kind: "is" | "bs" | "cf";
  book: string;
  version: string;
  horizon: "annual" | "quarterly";
}

/**
 * A grid saved in the workbook (excel_addin_spec §4.1), one per sheet: a pivot grid, a flat
 * table or a statement. "Refresh all" re-runs every saved grid on its own sheet (§4.4).
 */
export interface GridDefinition {
  id: string;            // `${kind}:${sheet}`
  sheet: string;         // the worksheet's real name
  anchor: string;
  query: string;         // the Tern query, or the statement operator
  versions: string[];
  as_recorded?: string;
  kind: "grid" | "table" | "statement";
  pivot?: PivotSpec;     // grids built from the visual pivot builder
  statement?: StatementSpec;
  runs?: string[];       // statement run ids at the last refresh
  last_seq?: number;
  last_model_hash?: string | null;
  last_refresh?: string;
}

/** The saved-grid id for a sheet: one grid per sheet, so a new insert replaces the old one. */
export function gridId(kind: GridDefinition["kind"], sheet: string): string {
  return `${kind}:${sheet}`;
}

/**
 * Keys map value cells to coordinates (`[sheet!RrCc, measure, version, coords]`). Rows built
 * before the sheet name is known are rebased onto the real sheet name.
 */
export function rebaseKeyRows(rows: Array<[string, string, string, string]>, sheet: string): Array<[string, string, string, string]> {
  return rows.map((r) => [`${sheet}!${r[0].replace(/^.*!/, "")}`, r[1], r[2], r[3]]);
}

/** Replace one sheet's keys and keep every other sheet's, so Explain never reads another grid's key. */
export function mergeKeyRows(existing: string[][], sheet: string, fresh: Array<[string, string, string, string]>): string[][] {
  const keep = existing.filter((r) => r.length >= 4 && r[0] && !String(r[0]).startsWith(`${sheet}!`));
  return [...keep, ...fresh];
}

export interface PresetNode {
  name: string;
  kind: string;
  type: string;
  over: string;
}

/**
 * Pivot presets chosen from the model itself (not from one model's measure names):
 * - "pnl": every money measure over Time, measures down the rows, fiscal quarters across;
 * - "breakdown": the first money measure with a dimension besides Time, by that dimension;
 * - "kpi": every metric (ratios and per-unit values), measures down the rows.
 */
export function presetFields(preset: string, nodes: PresetNode[]): { fields: string[]; rowAxis: string; colAxis: string } {
  const dimsOf = (n: PresetNode) => n.over.replace(/^\[|\]$/g, "").split(",").map((s) => s.trim()).filter(Boolean);
  const money = nodes.filter((n) => n.kind === "measure" && /^money/.test(n.type) && dimsOf(n).includes("Time"));
  if (preset === "pnl") return { fields: money.map((n) => n.name), rowAxis: "Measures", colAxis: "Time.fiscal_quarter" };
  if (preset === "breakdown") {
    const m = money.find((n) => dimsOf(n).some((d) => d !== "Time"));
    const dim = m ? dimsOf(m).find((d) => d !== "Time")! : "Measures";
    return { fields: m ? [m.name] : [], rowAxis: dim, colAxis: "Time.fiscal_quarter" };
  }
  if (preset === "kpi") return { fields: nodes.filter((n) => n.kind === "metric").map((n) => n.name), rowAxis: "Measures", colAxis: "Time.fiscal_year" };
  return { fields: [], rowAxis: "Measures", colAxis: "Time.fiscal_quarter" };
}

/**
 * Convert an Excel-typed value at the boundary (spec 03 §1, excel_addin_spec §4.2).
 * Numbers use Number.prototype.toString (ECMAScript shortest round-trip) and are
 * always sent as decimal strings, never as JSON numbers.
 */
export function numberToDecimalString(v: number | string): string {
  if (typeof v === "number") {
    if (!Number.isFinite(v)) {
      throw new Error("Non-finite number cannot be written to ftern");
    }
    return v.toString();
  }
  return v.trim();
}

/**
 * Parse a display value from ftern (e.g. "1234.56 USD" or "0.2345") for Excel.
 * Returns a JS number ONLY when the decimal has at most 15 significant digits so
 * Excel's IEEE-754 double round-trips without precision loss (spec 14 §8, §4.3).
 * Longer amounts are returned as exact text.
 */
export function formatValueForExcel(raw: unknown): number | string {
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
  // An amount (money or a quantity) past 15 significant digits stays exact text. A ratio is
  // not an amount: a unitless one (a margin) or a per-unit one (USD/head, USD/seat: its unit
  // has a "/"). When only its fraction runs past 15 digits (division gives 18 places), show
  // the nearest number so its number format applies (excel_addin_spec §4.2). Large integers
  // stay exact text.
  const unit = s.slice(numPart.length).trim();
  const ratio = unit === "" || unit.includes("/");
  const intDigits = numPart.replace(/^-/, "").split(".")[0].replace(/^0+/, "").length;
  if (ratio && intDigits <= 15) {
    return Number(numPart);
  }
  return numPart;
}

/**
 * The columns of a query result as a table. ftern lists dimensions and expressions; each row
 * also carries its version. When the rows span more than one version (a comparison), the
 * version is a column too, or rows of different versions could not be told apart.
 */
export function queryColumns(detail: { columns?: string[]; first_page?: Array<Record<string, unknown>> }): string[] {
  const rows = detail.first_page ?? [];
  const cols = detail.columns ?? (rows[0] ? Object.keys(rows[0]) : []);
  const versions = new Set(rows.map((r) => r.version));
  return versions.size > 1 && !cols.includes("version") ? ["version", ...cols] : cols;
}

/** How a statement line is laid out in Excel. */
export type LineKind = "normal" | "subtotal" | "percent" | "ratio";

/**
 * The layout of one statement row `[line, amount, subtotal, format]`, taken from what ftern
 * returns, never from the line's name: `format` is `amount`, a metric's declared format
 * (`percent`), or `number`. Rows without a format column (older servers) fall back to the
 * value: an amount carries its currency, a ratio is a plain number.
 */
export function statementLineKind(row: unknown[]): LineKind {
  const format = row[3];
  const isSubtotal = row[2] === true;
  if (format === "percent") return "percent";
  if (format === "number") return "ratio";
  if (format === undefined && row[1] !== null && row[1] !== undefined && /^-?\d+(\.\d+)?$/.test(String(row[1]).trim())) {
    return "ratio";
  }
  return isSubtotal ? "subtotal" : "normal";
}

/** A month of a monthly fiscal calendar, from a Time member `{key: "2026-02", name: "FY27-01"}`. */
export interface FiscalPeriod {
  key: string;
  fy: string;     // "FY27"
  fp: number;     // fiscal period 1..12
}

/** Parse Time members whose labels follow the monthly calendar form `FY<yy>-<pp>`. */
export function parseFiscalPeriods(members: Array<{ key: string; name: string }>): FiscalPeriod[] {
  const out: FiscalPeriod[] = [];
  for (const m of members) {
    const match = /^(FY\d{2})-(\d{2})$/.exec(String(m.name));
    if (match) out.push({ key: m.key, fy: match[1], fp: Number(match[2]) });
  }
  return out;
}

export interface StatementColumn {
  label: string;
  from: string;
  to: string;
  at: string;          // the balance-sheet date: the column's last period
  version: string | null;  // null: the workspace's default version
}

/**
 * The period columns of a statement, from the model's own calendar (no hard-coded years):
 * - "annual": up to four fiscal years ending with the last year of the version's horizon.
 *   A year inside the horizon reads the version; an earlier year reads actuals.
 * - "quarterly": the quarters of the first fiscal year of the version's horizon, then the
 *   full year (not for a balance sheet, which is a point in time).
 */
export function statementColumns(
  periods: FiscalPeriod[],
  mode: "annual" | "quarterly",
  version: { name: string; horizon: [string | null, string | null] },
  kind: "is" | "bs" | "cf",
): StatementColumn[] {
  if (periods.length === 0) return [];
  const years: string[] = [];
  for (const p of periods) if (!years.includes(p.fy)) years.push(p.fy);
  const inYear = (fy: string) => periods.filter((p) => p.fy === fy);
  const [hFrom, hTo] = version.horizon;
  const fyOf = (key: string | null) => periods.find((p) => p.key === key)?.fy;
  const firstFy = fyOf(hFrom) ?? years[0];
  const lastFy = fyOf(hTo) ?? years[years.length - 1];
  const span = (ps: FiscalPeriod[]) => ({ from: ps[0].key, to: ps[ps.length - 1].key, at: ps[ps.length - 1].key });
  if (mode === "quarterly") {
    const yp = inYear(firstFy);
    const cols: StatementColumn[] = [];
    for (let q = 1; q <= 4; q++) {
      const qp = yp.filter((p) => Math.ceil(p.fp / 3) === q);
      if (qp.length) cols.push({ label: `${firstFy} Q${q}`, ...span(qp), version: version.name });
    }
    if (kind !== "bs" && yp.length) cols.push({ label: `${firstFy} ${version.name}`, ...span(yp), version: version.name });
    return cols;
  }
  const end = years.indexOf(lastFy);
  const chosen = years.slice(Math.max(0, end - 3), end + 1);
  const firstIdx = years.indexOf(firstFy);
  return chosen.map((fy) => {
    const planned = years.indexOf(fy) >= firstIdx;
    return { label: `${fy} ${planned ? version.name : "Actual"}`, ...span(inYear(fy)), version: planned ? version.name : null };
  });
}

/**
 * Guard against Excel formula injection (excel_addin_spec §7):
 * Label cells are formatted as text ('@') before writing, and any string starting
 * with formula-trigger characters is kept strictly as text.
 */
export function isFormulaTrigger(text: string): boolean {
  return /^[=+\-@\t\r]/.test(text);
}

/**
 * Parse "Dim1=Key1, Dim2=Key2" into a coordinate map.
 */
export function parseCoords(spec: string): Record<string, string> {
  const out: Record<string, string> = {};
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

/**
 * Same-origin HTTP/HTTPS client for `ftern serve --addin`.
 * Bearer token (for `--allow-remote`) is kept in memory only and never persisted.
 */
export class FternClient {
  private token: string | null = null;
  private fetchImpl: typeof fetch;
  private baseUrl: string;

  constructor(baseUrl = "", fetchImpl: typeof fetch = globalThis.fetch.bind(globalThis)) {
    this.baseUrl = baseUrl.replace(/\/$/, "");
    this.fetchImpl = fetchImpl;
  }

  setToken(token: string | null): void {
    this.token = token && token.trim() ? token.trim() : null;
  }

  async call(verb: string, args: Record<string, unknown> = {}): Promise<FternEnvelope> {
    const headers: Record<string, string> = { "Content-Type": "application/json" };
    if (this.token) {
      headers["Authorization"] = `Bearer ${this.token}`;
    }
    const resp = await this.fetchImpl(`${this.baseUrl}/call/${encodeURIComponent(verb)}`, {
      method: "POST",
      headers,
      body: JSON.stringify(args),
    });
    const data = (await resp.json()) as FternEnvelope;
    return data;
  }

  async head(): Promise<HeadInfo> {
    const r = await this.call("head", {});
    if (!r.ok) throw new Error(r.error?.message ?? "head failed");
    return {
      seq: Number(r.seq ?? 0),
      model_hash: (r.model_hash as string | null) ?? null,
      at: (r.at as string | null) ?? null,
    };
  }

  async tools(): Promise<FternEnvelope> {
    return this.call("tools", {});
  }

  async orient(): Promise<FternEnvelope> {
    return this.call("orient", {});
  }

  async query(queryText: string, versions: string[] = [], asRecorded?: string): Promise<FternEnvelope> {
    const args: Record<string, unknown> = { query: queryText, versions, page_rows: 100000 };
    if (asRecorded && asRecorded.trim()) {
      args.as_recorded = asRecorded.trim();
    }
    return this.call("query", args);
  }

  async explain(measure: string, version: string, cell: Record<string, string>, depth = 2): Promise<FternEnvelope> {
    return this.call("explain", { measure, version, cell, depth });
  }
}

/**
 * Batches FTERN.VALUE / FTERN.QUERY calls per recalculation tick and caches by audit seq.
 */
export class QueryBatcher {
  private cacheSeq = -1;
  private cache = new Map<string, Promise<FternEnvelope>>();

  constructor(private client: FternClient) {}

  invalidateIfSeqChanged(seq: number): boolean {
    if (seq !== this.cacheSeq) {
      this.cacheSeq = seq;
      this.cache.clear();
      return true;
    }
    return false;
  }

  currentSeq(): number {
    return this.cacheSeq;
  }

  cachedQuery(queryText: string, versions: string[]): Promise<FternEnvelope> {
    const key = JSON.stringify([queryText, versions]);
    let p = this.cache.get(key);
    if (!p) {
      p = this.client.query(queryText, versions);
      this.cache.set(key, p);
    }
    return p;
  }
}

/**
 * Holds staged planning edits until Preview (dry_run) or Commit (with if_seq).
 */
export class PendingEditQueue {
  private edits: PendingEdit[] = [];

  add(edit: PendingEdit): void {
    this.edits.push(edit);
  }

  /**
   * Insert or replace an edit targeting the same (version, input, cell, mode) so
   * repeated in-place edits on the same Excel cell stay compact and deterministic.
   */
  upsert(edit: PendingEdit): void {
    const sig = (e: PendingEdit) =>
      JSON.stringify([
        e.version,
        e.input,
        e.mode,
        e.via ?? "",
        Object.keys(e.cell).sort().map((k) => [k, e.cell[k]]),
      ]);
    const target = sig(edit);
    const idx = this.edits.findIndex((e) => sig(e) === target);
    if (idx >= 0) {
      this.edits[idx] = edit;
    } else {
      this.edits.push(edit);
    }
  }

  list(): PendingEdit[] {
    return [...this.edits];
  }

  clear(): void {
    this.edits = [];
  }

  size(): number {
    return this.edits.length;
  }

  async preview(client: FternClient, reason?: string): Promise<FternEnvelope> {
    if (this.edits.length === 0) {
      return { ok: false, error: { code: "FTERN_TYPE", message: "No pending edits to preview" } };
    }
    return client.call("write", {
      cells: this.edits,
      dry_run: true,
      via: "excel",
      ...(reason ? { reason } : {}),
    });
  }

  async commit(client: FternClient, ifSeq: number, reason?: string): Promise<FternEnvelope> {
    if (this.edits.length === 0) {
      return { ok: false, error: { code: "FTERN_TYPE", message: "No pending edits to commit" } };
    }
    const r = await client.call("write", {
      cells: this.edits,
      dry_run: false,
      if_seq: ifSeq,
      via: "excel",
      ...(reason ? { reason } : {}),
    });
    if (r.ok) {
      this.edits = [];
    }
    return r;
  }
}

export interface PivotSpec {
  measures: string[];
  rowAxis: string;      // "Measures" | dimension/level name (e.g. "Product", "Time")
  colAxis: string;      // dimension/level name (e.g. "Time.fiscal_quarter", "Time", "Product", "Version")
  versions: string[];
  timeFilter?: string;  // e.g. "@FY26", "@FY26.Q1", or ""
}

/**
 * Build a valid Tern query from a visual PivotSpec (no user-typed query required).
 */
export function buildPivotQuery(spec: PivotSpec): string {
  if (spec.measures.length === 0) {
    throw new Error("Select at least one measure or input.");
  }
  const byDims: string[] = [];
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

export interface PivotedMatrix {
  headers: string[];
  rows: Array<Array<number | string>>;
  rowKinds: Array<"normal" | "subtotal" | "percent">;
  keyRows: Array<[string, string, string, string]>;
}

/**
 * Pivot flat ftern query rows into a human-readable financial matrix:
 * - Default (rowAxis="Measures", colAxis="Time.fiscal_quarter"):
 *   Dates/Periods across TOP columns, Measures/Line items down LEFT rows.
 * - Cross-tab (rowAxis="Product", colAxis="Time.fiscal_quarter"):
 *   Products down LEFT rows, Periods across TOP columns.
 */
export function pivotQueryToMatrix(
  spec: PivotSpec,
  rows: Array<Record<string, unknown>>,
  sheetName = "Sheet1",
  startRow = 3
): PivotedMatrix {
  const rowKinds: Array<"normal" | "subtotal" | "percent"> = [];
  const keyRows: Array<[string, string, string, string]> = [];

  // Case 1: Measures as Rows, Period/Dim/Version as Columns (classic financial layout)
  if (spec.rowAxis === "Measures") {
    const colKey = spec.colAxis === "Version" ? "version" : spec.colAxis;
    const colLabels: string[] = [];
    const seenCols = new Set<string>();
    const multiVer = spec.versions.length > 1 && spec.colAxis !== "Version";

    const colIdOf = (r: Record<string, unknown>): string => {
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
    const lookup = new Map<string, Record<string, unknown>>();
    for (const r of rows) {
      lookup.set(colIdOf(r), r);
    }

    const matrixRows: Array<Array<number | string>> = [];
    for (let mIdx = 0; mIdx < spec.measures.length; mIdx++) {
      const m = spec.measures[mIdx];
      const outRow: Array<number | string> = [m];
      for (let cIdx = 0; cIdx < colLabels.length; cIdx++) {
        const rec = lookup.get(colLabels[cIdx]);
        const v = rec ? formatValueForExcel(rec[m]) : "";
        outRow.push(v);
        if (rec && typeof v === "number") {
          keyRows.push([
            `${sheetName}!R${startRow + 1 + mIdx}C${cIdx + 2}`,
            m,
            String(rec.version ?? spec.versions[0] ?? ""),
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

  // Case 2: Dimension as Rows (e.g. Product), Dimension/Time/Version as Columns
  const rowField = spec.rowAxis;
  const colField = spec.colAxis === "Version" ? "version" : spec.colAxis;
  const measure = spec.measures[0];
  const rowLabels: string[] = [];
  const colLabels: string[] = [];
  const grid = new Map<string, Record<string, unknown>>();

  for (const r of rows) {
    const rl = String(r[rowField] ?? "");
    const cl = colField === "Measures" ? measure : String(r[colField] ?? r.version ?? "Total");
    if (!rowLabels.includes(rl)) rowLabels.push(rl);
    if (!colLabels.includes(cl)) colLabels.push(cl);
    grid.set(`${rl}\0${cl}`, r);
  }

  const headers = [rowField, ...colLabels];
  const matrixRows: Array<Array<number | string>> = [];
  for (let rIdx = 0; rIdx < rowLabels.length; rIdx++) {
    const rl = rowLabels[rIdx];
    const outRow: Array<number | string> = [rl];
    for (let cIdx = 0; cIdx < colLabels.length; cIdx++) {
      const rec = grid.get(`${rl}\0${colLabels[cIdx]}`);
      const v = rec ? formatValueForExcel(rec[measure]) : "";
      outRow.push(v);
      if (rec && typeof v === "number") {
        keyRows.push([
          `${sheetName}!R${startRow + 1 + rIdx}C${cIdx + 2}`,
          measure,
          String(rec.version ?? spec.versions[0] ?? ""),
          JSON.stringify(rec),
        ]);
      }
    }
    matrixRows.push(outRow);
    rowKinds.push("normal");
  }
  return { headers, rows: matrixRows, rowKinds, keyRows };
}

export interface SensitivityMatrix {
  title: string;
  headers: string[];
  rows: Array<Array<number | string>>;
  baseRow?: number;
  baseCol?: number;
}

/**
 * Turn a `sensitivity_v1` operator reply into a 1D table, 2D Excel heatmap matrix, or
 * tornado ranking table. Preserves exact `formatValueForExcel` precision rules.
 */
export function sensitivityResultToMatrix(
  reply: Record<string, unknown>,
  kind: "grid" | "tornado" = "grid",
): SensitivityMatrix {
  const summary = (reply.summary ?? {}) as Record<string, unknown>;
  const detail = (reply.detail ?? {}) as Record<string, unknown>;
  const cols = (detail.columns ?? []) as string[];
  const rawRows = (detail.first_page ?? []) as Array<unknown[]>;

  if (kind === "tornado") {
    const rows = rawRows.map((r) => [
      String(r[0] ?? ""),
      String(r[1] ?? ""),
      String(r[2] ?? ""),
      formatValueForExcel(r[3]),
      formatValueForExcel(r[4]),
      formatValueForExcel(r[7]),
    ]);
    return {
      title: `Tornado Sensitivity (Base: ${String(summary.base ?? "")})`,
      headers: ["Driver", "Low", "High", "Low Value", "High Value", "Swing"],
      rows,
    };
  }

  // 2D Grid: [driver0, driver1, value, delta] -> true 2D matrix
  if (cols.length >= 4) {
    const rLabels: string[] = [];
    const cLabels: string[] = [];
    const grid = new Map<string, unknown>();
    for (const r of rawRows) {
      const rl = String(r[0] ?? "");
      const cl = String(r[1] ?? "");
      if (!rLabels.includes(rl)) rLabels.push(rl);
      if (!cLabels.includes(cl)) cLabels.push(cl);
      grid.set(`${rl}\0${cl}`, r[2]);
    }
    const headers = [`${cols[0]} \\ ${cols[1]}`, ...cLabels];
    let baseRow: number | undefined;
    let baseCol: number | undefined;
    const rows: Array<Array<number | string>> = [];
    for (let i = 0; i < rLabels.length; i++) {
      const rl = rLabels[i];
      const out: Array<number | string> = [rl];
      for (let j = 0; j < cLabels.length; j++) {
        const cl = cLabels[j];
        if ((rl === "0%" || rl === "0") && (cl === "0%" || cl === "0")) {
          baseRow = i;
          baseCol = j + 1;
        }
        out.push(formatValueForExcel(grid.get(`${rl}\0${cl}`)));
      }
      rows.push(out);
    }
    return {
      title: `2D Sensitivity: ${cols[0]} × ${cols[1]} (Base: ${String(summary.base ?? "")})`,
      headers,
      rows,
      baseRow,
      baseCol,
    };
  }

  // 1D Grid: [driver0, value, delta]
  const rows = rawRows.map((r) => [
    String(r[0] ?? ""),
    formatValueForExcel(r[1]),
    formatValueForExcel(r[2]),
  ]);
  return {
    title: `1D Sensitivity: ${cols[0] ?? "Driver"} (Base: ${String(summary.base ?? "")})`,
    headers: [cols[0] ?? "Driver", "Value", "Delta vs Base"],
    rows,
  };
}

export interface DiffTables {
  summaryRows: Array<[string, string | number]>;
  inputHeaders: string[];
  inputRows: Array<Array<number | string>>;
  impactHeaders: string[];
  impactRows: Array<Array<number | string>>;
}

/** Turn a `diff` verb reply into Excel-ready summary, input change, and measure impact tables. */
export function diffResultToTables(reply: Record<string, unknown>): DiffTables {
  const s = (reply.summary ?? {}) as Record<string, unknown>;
  const summaryRows: Array<[string, string | number]> = [
    ["Left Version", String(s.left_version ?? "")],
    ["Right Version", String(s.right_version ?? "")],
    ["Model Changed", s.model_changed ? "Yes" : "No"],
    ["Changed Inputs", Number(s.input_changes ?? 0)],
    ["Changed Measures", Number(s.measure_changes ?? 0)],
  ];
  const inputs = (reply.input_changes ?? []) as Array<Record<string, unknown>>;
  const inputRows = inputs.map((r) => [
    String(r.input ?? ""),
    String(r.cell ?? ""),
    formatValueForExcel(r.left),
    formatValueForExcel(r.right),
    formatValueForExcel(r.delta),
  ]);
  const impacts = (reply.measure_impacts ?? []) as Array<Record<string, unknown>>;
  const impactRows = impacts.map((r) => [
    String(r.measure ?? ""),
    formatValueForExcel(r.left),
    formatValueForExcel(r.right),
    formatValueForExcel(r.delta),
  ]);
  return {
    summaryRows,
    inputHeaders: ["Input", "Cell", "Left", "Right", "Delta (L - R)"],
    inputRows,
    impactHeaders: ["Measure", "Left Total", "Right Total", "Delta (L - R)"],
    impactRows,
  };
}

export interface ReviewTable {
  clean: boolean;
  errors: number;
  warnings: number;
  materialVariances: number;
  checksPassed: number;
  checksTotal: number;
  headers: string[];
  rows: Array<Array<string>>;
}

/** Turn a `review_v1` operator reply into a status summary and Excel exception table. */
export function reviewResultToTable(reply: Record<string, unknown>): ReviewTable {
  const s = (reply.summary ?? {}) as Record<string, unknown>;
  const detail = (reply.detail ?? {}) as Record<string, unknown>;
  const rawRows = (detail.first_page ?? []) as Array<unknown[]>;
  return {
    clean: Boolean(s.clean),
    errors: Number(s.errors ?? 0),
    warnings: Number(s.warnings ?? 0),
    materialVariances: Number(s.material_variances ?? 0),
    checksPassed: Number(s.checks_passed ?? 0),
    checksTotal: Number(s.checks_total ?? 0),
    headers: ["Severity", "Category", "Item", "Status", "Detail"],
    rows: rawRows.map((r) => r.slice(0, 5).map((c) => String(c ?? ""))),
  };
}

/**
 * Map a rectangular Excel range (from a multi-cell selection or an `onChanged` event)
 * against `_ftern_keys` rows (`[sheet!RrCc, measure, version, coordsJson]`) into
 * `PendingEdit[]`. Non-keyed cells and empty cells are skipped; numeric values use
 * `numberToDecimalString` so exact decimals cross the boundary.
 */
export function extractEditsFromSelection(
  sheetName: string,
  startRowIndex: number,
  startColIndex: number,
  values: unknown[][],
  keyRows: string[][],
): PendingEdit[] {
  const keyMap = new Map<string, { measure: string; version: string; cell: Record<string, string> }>();
  for (const row of keyRows) {
    if (!row || row.length < 4 || !row[0]) continue;
    try {
      const parsed = JSON.parse(row[3] || "{}") as Record<string, unknown>;
      const cell: Record<string, string> = {};
      for (const [k, v] of Object.entries(parsed)) {
        if (k !== "version" && k !== row[1] && !String(v).includes(" ")) {
          cell[k.split(".")[0]] = String(v);
        }
      }
      keyMap.set(String(row[0]), { measure: String(row[1]), version: String(row[2]), cell });
    } catch {
      // Ignore malformed key rows
    }
  }

  const out: PendingEdit[] = [];
  for (let r = 0; r < values.length; r++) {
    const rowVals = values[r] ?? [];
    for (let c = 0; c < rowVals.length; c++) {
      const addr = `${sheetName}!R${startRowIndex + r + 1}C${startColIndex + c + 1}`;
      const meta = keyMap.get(addr);
      if (!meta) continue;
      const raw = rowVals[c];
      if (raw === null || raw === undefined || raw === "") continue;
      const decStr = typeof raw === "number" ? numberToDecimalString(raw) : String(raw).trim();
      if (!decStr) continue;
      out.push({
        version: meta.version,
        input: meta.measure,
        cell: meta.cell,
        mode: "set",
        value: decStr,
      });
    }
  }
  return out;
}



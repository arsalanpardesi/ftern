/**
 * Verified web components for ftern (ui_components_spec §4, §5, §6, §8, §9).
 *
 * Display components (read verbs only):
 * - ftern-statement, ftern-query-grid, ftern-kpi, ftern-waterfall, ftern-timeseries,
 *   ftern-scenario-compare, ftern-lineage, ftern-run, ftern-runs, ftern-periods,
 *   ftern-audit, ftern-stamp
 *
 * Controls (change params only, never data):
 * - ftern-version-picker, ftern-period-picker, ftern-member-picker
 *
 * Write components (pending -> preview -> explicit confirmed commit with if_seq):
 * - ftern-input-grid, ftern-driver
 *
 * View composer:
 * - ftern-view (runs view_check before rendering; lays out rows; renders stamp & lineage drawer)
 */

import type { FternConnection, FternEnvelope } from "./connections.js";
import {
  checkTie,
  compareAmounts,
  decimalToString,
  formatAmount,
  formatPercentRatio,
  parseAmount,
  scaleHeaderLabel,
  toGeometryNumber,
  type ScaleMode,
  type SignStyle,
} from "./decimal.js";
import {
  attachStyles,
  clearNode,
  copyText,
  extractFailure,
  formatCitation,
  h,
  renderFailureBanner,
  svgEl,
} from "./dom.js";

export interface ComponentBinding {
  verb: string;
  args?: Record<string, unknown>;
}

export interface ViewParamSpec {
  name: string;
  kind: "version" | "period" | "period_range" | "member" | "enum" | "boolean";
  label?: string;
  default?: unknown;
  dimension?: string;
  values?: string[];
}

export interface ViewComponentSpec {
  type: string;
  title?: string;
  notes?: string;
  bind?: ComponentBinding;
  query?: ComponentBinding;
  drill?: boolean;
  scale?: ScaleMode;
  sign_style?: SignStyle;
  preview?: string[];
  hold?: boolean;
}

export interface ViewSpec {
  ftern_view: string;
  title: string;
  description?: string;
  params?: ViewParamSpec[];
  layout: string[][];
  components: Record<string, ViewComponentSpec>;
}

/** Allowed read verbs for display components (mirrors view.rs BINDABLE_READ_VERBS). */
export const DISPLAY_VERBS = new Set([
  "query",
  "run",
  "explain",
  "detail",
  "lineage",
  "runs",
  "periods",
  "audit",
  "head",
  "diff",
  "orient",
  "describe",
  "members",
]);

/** Allowed write verbs for write components (mirrors view.rs BINDABLE_WRITE_VERBS). */
export const WRITE_VERBS = new Set(["write", "hold"]);

const BaseElement = (
  typeof HTMLElement !== "undefined" ? HTMLElement : (class {} as unknown as typeof HTMLElement)
) as typeof HTMLElement;

/** Helper: render a formatted amount cell (blank != zero, hover exact value, click to copy/explain). */
function makeAmountTd(
  rawValue: unknown,
  opts: {
    scale?: ScaleMode;
    signStyle?: SignStyle;
    format?: string;
    cite?: Record<string, unknown>;
    version?: string;
    onSelect?: () => void;
  },
): HTMLTableCellElement {
  const parsed = parseAmount(rawValue);
  if (parsed.blank) {
    return h(
      "td",
      { class: "num ftern-blank", "aria-label": "blank", title: "Blank (not zero)" },
      "∅",
    );
  }
  const formatted =
    opts.format === "percent"
      ? formatPercentRatio(rawValue, opts.signStyle)
      : formatAmount(rawValue, { scale: opts.scale, signStyle: opts.signStyle });
  const td = h(
    "td",
    {
      class: opts.onSelect ? "num clickable" : "num",
      title: `Exact: ${parsed.raw} (click to explain / shift-click to copy citation)`,
      tabindex: opts.onSelect ? "0" : null,
    },
    formatted,
  );
  if (opts.onSelect) {
    const trigger = (ev: MouseEvent | KeyboardEvent) => {
      if ("shiftKey" in ev && ev.shiftKey) {
        void copyText(formatCitation(parsed.raw, opts.cite, opts.version));
        return;
      }
      opts.onSelect?.();
    };
    td.addEventListener("click", trigger);
    td.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        trigger(ev);
      }
    });
  }
  return td;
}

/**
 * Normalize query / operator detail payloads regardless of whether `first_page` holds
 * object rows (from `ftern serve` `query`) or array rows (from `run` / WASM).
 */
function extractTableData(
  detail: Record<string, unknown> | undefined,
  knownDims: ReadonlySet<string>,
): { cols: string[]; dims: Set<string>; rows: unknown[][]; versions: string[] } {
  const rawCols = Array.isArray(detail?.columns) ? (detail!.columns as string[]) : [];
  const rawRows = Array.isArray(detail?.first_page) ? (detail!.first_page as unknown[]) : [];
  const explicitDims = new Set(Array.isArray(detail?.dims) ? (detail!.dims as string[]) : []);
  if (rawRows.length === 0) {
    return { cols: rawCols, dims: explicitDims, rows: [], versions: [] };
  }

  const isObjRows =
    rawRows[0] !== null && typeof rawRows[0] === "object" && !Array.isArray(rawRows[0]);

  let cols: string[];
  let rows: unknown[][];
  const rowVersions: string[] = [];

  if (isObjRows) {
    const objs = rawRows as Array<Record<string, unknown>>;
    const distinctVers = new Set<string>();
    for (const o of objs) {
      const v = typeof o.version === "string" ? o.version : "";
      rowVersions.push(v);
      if (v) distinctVers.add(v);
    }
    const baseCols = rawCols.length > 0 ? rawCols.slice() : Object.keys(objs[0]).filter((k) => k !== "version");
    // Include `version` column automatically when rows span more than one version.
    cols = distinctVers.size > 1 && !baseCols.includes("version") ? ["version", ...baseCols] : baseCols;
    rows = objs.map((o) => cols.map((c) => o[c]));
  } else {
    cols = rawCols;
    rows = rawRows as unknown[][];
    const vIdx = cols.indexOf("version");
    for (const r of rows) {
      rowVersions.push(vIdx >= 0 && r[vIdx] != null ? String(r[vIdx]) : "");
    }
  }

  const dims = new Set<string>(explicitDims);
  for (const c of cols) {
    if (c === "version") continue;
    if (knownDims.has(c) || c === "Time") {
      dims.add(c);
    }
  }
  // If no explicit or known dims matched, detect non-numeric text columns heuristically.
  if (dims.size === 0 && cols.length > 1) {
    cols.forEach((c, idx) => {
      if (c === "version") return;
      const sample = rows.find((r) => r[idx] !== null && r[idx] !== undefined)?.[idx];
      if (typeof sample === "string" && parseAmount(sample).dec === null) {
        dims.add(c);
      }
    });
  }

  return { cols, dims, rows, versions: rowVersions };
}

/** Check whether a period key is actuals based on `actuals_through` lexical/order comparison. */
function isActualPeriod(periodKey: string, actualsThrough?: string | null, periodOrder?: string[]): boolean {
  if (!actualsThrough || !periodKey) return false;
  if (periodOrder && periodOrder.length > 0) {
    const idx = periodOrder.indexOf(periodKey);
    const thr = periodOrder.indexOf(actualsThrough);
    if (idx >= 0 && thr >= 0) return idx <= thr;
  }
  return periodKey <= actualsThrough;
}

/** Base class for every `<ftern-*>` custom element. */
export abstract class FternElement extends BaseElement {
  protected root: ShadowRoot;
  protected _connection: FternConnection | null = null;
  protected _binding: ComponentBinding | null = null;
  protected _title = "";
  protected _notes = "";
  protected _scale: ScaleMode = "units";
  protected _signStyle: SignStyle = "minus";
  protected _actualsThrough: string | null = null;
  protected _periodOrder: string[] = [];
  protected _knownDims: Set<string> = new Set();
  protected _envelope: FternEnvelope | null = null;
  protected _loading = false;
  protected _refreshedAt = "";

  constructor() {
    super();
    this.root = this.attachShadow({ mode: "open" });
    attachStyles(this.root);
  }

  get connection(): FternConnection | null {
    return this._connection;
  }
  set connection(c: FternConnection | null) {
    this._connection = c;
    if (this._binding && c) void this.refresh();
  }

  get binding(): ComponentBinding | null {
    return this._binding;
  }
  set binding(b: ComponentBinding | null) {
    this._binding = b;
    if (b && this._connection) void this.refresh();
  }

  get heading(): string {
    return this._title || this.getAttribute("heading") || "";
  }
  set heading(t: string) {
    this._title = t;
    this.render();
  }

  get notes(): string {
    return this._notes;
  }
  set notes(n: string) {
    this._notes = n;
    this.render();
  }

  get scale(): ScaleMode {
    return this._scale;
  }
  set scale(s: ScaleMode) {
    this._scale = s;
    this.render();
  }

  get signStyle(): SignStyle {
    return this._signStyle;
  }
  set signStyle(s: SignStyle) {
    this._signStyle = s;
    this.render();
  }

  get actualsThrough(): string | null {
    return this._actualsThrough;
  }
  set actualsThrough(p: string | null) {
    this._actualsThrough = p;
    this.render();
  }

  get periodOrder(): string[] {
    return this._periodOrder;
  }
  set periodOrder(order: string[]) {
    this._periodOrder = order;
    this.render();
  }

  get knownDims(): Set<string> {
    return this._knownDims;
  }
  set knownDims(dims: Iterable<string>) {
    this._knownDims = new Set(dims);
    this.render();
  }

  get data(): FternEnvelope | null {
    return this._envelope;
  }
  /** Directly feed an envelope (useful for testing tie rules & failures-first without a network). */
  set data(env: FternEnvelope | null) {
    this._envelope = env;
    this._loading = false;
    this._refreshedAt = new Date().toISOString();
    this.render();
  }

  protected emit(name: string, detail: Record<string, unknown>): void {
    this.dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
  }

  async refresh(): Promise<void> {
    if (!this._connection || !this._binding) {
      this.render();
      return;
    }
    if (!DISPLAY_VERBS.has(this._binding.verb)) {
      this._envelope = {
        ok: false,
        verb: this._binding.verb,
        error: {
          code: "FTERN_GUARD",
          message: `verb ${this._binding.verb} is not allowed on display component`,
        },
      };
      this.emit("ftern-error", { error: this._envelope.error });
      this.render();
      return;
    }
    this._loading = true;
    this.render();
    const env = await this._connection.call(this._binding.verb, this._binding.args ?? {});
    this._loading = false;
    this._envelope = env;
    this._refreshedAt = new Date().toISOString();
    if (!env.ok) {
      this.emit("ftern-error", { error: env.error, verb: this._binding.verb });
    }
    this.render();
  }

  protected renderShell(subtitle?: string): HTMLElement {
    clearNode(this.root);
    const card = h("section", { class: "ftern-card" });
    if (this.heading || subtitle) {
      const hdr = h("header", { class: "ftern-header" });
      if (this.heading) hdr.appendChild(h("h3", { class: "ftern-title" }, this.heading));
      if (subtitle) hdr.appendChild(h("span", { class: "ftern-subtitle" }, subtitle));
      card.appendChild(hdr);
    }
    if (this._notes) {
      card.appendChild(h("p", { class: "ftern-notes" }, this._notes));
    }
    this.root.appendChild(card);
    return card;
  }

  protected renderStampFooter(card: HTMLElement): void {
    const cite = this._envelope?.cite;
    if (!cite && !this._refreshedAt) return;
    const parts: string[] = [];
    if (cite?.run_id) parts.push(`run: ${String(cite.run_id)}`);
    if (cite?.model_hash) parts.push(`model: ${String(cite.model_hash).slice(0, 12)}`);
    if (cite?.as_recorded) parts.push(`as_recorded: ${String(cite.as_recorded)}`);
    if (this._refreshedAt) parts.push(`refreshed: ${this._refreshedAt}`);
    if (parts.length > 0) {
      card.appendChild(h("div", { class: "ftern-meta ftern-stamp-footer" }, parts.join(" · ")));
    }
  }

  protected abstract renderBody(card: HTMLElement, env: FternEnvelope): void;

  render(): void {
    const unit = this.detectUnit();
    const scaleLabel = this._scale !== "units" ? scaleHeaderLabel(unit, this._scale) : undefined;
    const card = this.renderShell(scaleLabel);
    if (this._loading) {
      card.appendChild(h("div", { class: "ftern-state", role: "status" }, "Loading…"));
      return;
    }
    if (!this._envelope) {
      card.appendChild(h("div", { class: "ftern-state" }, "No data loaded."));
      return;
    }
    // Failures first (ui_components_spec §5.4): ALWAYS render failures before any table or chart.
    const failure = extractFailure(this._envelope);
    if (failure) {
      card.appendChild(renderFailureBanner(failure));
    }
    if (!this._envelope.ok) {
      return;
    }
    this.renderBody(card, this._envelope);
    this.renderStampFooter(card);
  }

  protected detectUnit(): string {
    const rows = (this._envelope?.detail?.first_page as unknown[]) ?? [];
    for (const r of rows) {
      const vals = Array.isArray(r) ? r : r && typeof r === "object" ? Object.values(r) : [];
      for (const v of vals) {
        const p = parseAmount(v);
        if (p.unit) return p.unit;
      }
    }
    return "";
  }
}

/** 1. `<ftern-statement>` — IS/BS/CF/TB with subtotal shading, indentation, format flags. */
export class FternStatementElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const detail = env.detail ?? {};
    const cols = (detail.columns as string[]) ?? [];
    const rows = (detail.first_page as unknown[]) ?? [];
    if (env.summary?.identity_ok === true) {
      const hdr = card.querySelector(".ftern-header");
      if (hdr) {
        hdr.appendChild(h("span", { class: "ftern-badge ftern-badge-ok" }, "Identity OK"));
      }
    }
    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No statement lines returned."));
      return;
    }
    const colIdx = (name: string) => cols.indexOf(name);
    const labelIdx = colIdx("label") >= 0 ? colIdx("label") : colIdx("line") >= 0 ? colIdx("line") : 0;
    const subIdx = colIdx("subtotal");
    const fmtIdx = colIdx("format");
    const depthIdx = colIdx("depth") >= 0 ? colIdx("depth") : colIdx("indent");
    const hiddenCols = new Set([subIdx, fmtIdx, depthIdx, colIdx("sign")].filter((i) => i >= 0));

    const visibleCols = cols
      .map((c, i) => ({ name: c, idx: i }))
      .filter((c) => !hiddenCols.has(c.idx));

    const table = h("table", { class: "ftern-table", role: "table" });
    const thead = h("thead");
    const trHead = h("tr");
    for (const c of visibleCols) {
      const isActual = isActualPeriod(c.name, this._actualsThrough, this._periodOrder);
      const cls = c.idx === labelIdx ? "" : isActual ? "num ftern-actual" : "num";
      trHead.appendChild(h("th", { scope: "col", class: cls }, c.name));
    }
    thead.appendChild(trHead);
    table.appendChild(thead);

    const tbody = h("tbody");
    for (const rawRow of rows) {
      const arr = Array.isArray(rawRow)
        ? rawRow
        : cols.map((c) => (rawRow as Record<string, unknown>)[c]);
      const isSub = subIdx >= 0 && (arr[subIdx] === true || arr[subIdx] === "true");
      const fmt = fmtIdx >= 0 ? String(arr[fmtIdx] ?? "") : "";
      const depth = depthIdx >= 0 ? Math.max(0, Number(arr[depthIdx] ?? 0)) : 0;
      const tr = h("tr", { class: isSub ? "subtotal" : "" });
      for (const c of visibleCols) {
        const val = arr[c.idx];
        if (c.idx === labelIdx) {
          const indent = "\u00A0\u00A0".repeat(depth);
          tr.appendChild(h("td", {}, `${indent}${String(val ?? "")}`));
        } else {
          tr.appendChild(
            makeAmountTd(val, {
              scale: this._scale,
              signStyle: this._signStyle,
              format: fmt,
              cite: env.cite,
              onSelect: () =>
                this.emit("ftern-select", {
                  line: String(arr[labelIdx] ?? ""),
                  column: c.name,
                  value: val,
                  cite: env.cite,
                }),
            }),
          );
        }
      }
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 2. `<ftern-query-grid>` — sortable query table with exact decimal sorting & drill. */
export class FternQueryGridElement extends FternElement {
  private sortCol = -1;
  private sortAsc = true;
  public drill = false;

  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const { cols, dims, rows: rawRows, versions: rowVersions } = extractTableData(env.detail, this._knownDims);
    if (rawRows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "Query returned 0 rows."));
      return;
    }

    const indexed = rawRows.map((row, idx) => ({ row, ver: rowVersions[idx] || undefined }));
    if (this.sortCol >= 0 && this.sortCol < cols.length) {
      const idx = this.sortCol;
      const dir = this.sortAsc ? 1 : -1;
      indexed.sort((a, b) => dir * compareAmounts(a.row[idx], b.row[idx]));
    }

    const versionIdx = cols.indexOf("version");
    const timeIdx = cols.indexOf("Time");

    const table = h("table", { class: "ftern-table", role: "grid" });
    const thead = h("thead");
    const trHead = h("tr");
    cols.forEach((col, i) => {
      const isDim = dims.has(col) || col === "version";
      const arrow = this.sortCol === i ? (this.sortAsc ? " ▲" : " ▼") : "";
      const th = h(
        "th",
        { scope: "col", class: isDim ? "" : "num", tabindex: "0" },
        `${col}${arrow}`,
      );
      const toggleSort = () => {
        if (this.sortCol === i) {
          this.sortAsc = !this.sortAsc;
        } else {
          this.sortCol = i;
          this.sortAsc = true;
        }
        this.render();
      };
      th.addEventListener("click", toggleSort);
      th.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter" || ev.key === " ") {
          ev.preventDefault();
          toggleSort();
        }
      });
      trHead.appendChild(th);
    });
    thead.appendChild(trHead);
    table.appendChild(thead);

    const tbody = h("tbody");
    for (const { row, ver } of indexed) {
      const tr = h("tr");
      const cellMap: Record<string, string> = {};
      cols.forEach((c, idx) => {
        if (dims.has(c) && row[idx] !== null && row[idx] !== undefined) {
          cellMap[c] = String(row[idx]);
        }
      });
      const rowVersion =
        versionIdx >= 0 && row[versionIdx] ? String(row[versionIdx]) : ver;
      const periodVal = timeIdx >= 0 && row[timeIdx] ? String(row[timeIdx]) : "";

      cols.forEach((col, i) => {
        const val = row[i];
        if (dims.has(col) || col === "version") {
          const td = h("td", { class: this.drill && dims.has(col) ? "clickable" : "" });
          td.appendChild(document.createTextNode(String(val ?? "")));
          if (col === "Time" && this._actualsThrough && periodVal) {
            const actual = isActualPeriod(periodVal, this._actualsThrough, this._periodOrder);
            td.appendChild(document.createTextNode(" "));
            td.appendChild(
              h(
                "span",
                { class: actual ? "ftern-badge ftern-badge-actual" : "ftern-badge ftern-badge-forecast" },
                actual ? "Actual" : "Plan",
              ),
            );
          }
          if (this.drill && dims.has(col)) {
            td.title = `Click to drill on ${col} = ${String(val ?? "")}`;
            td.addEventListener("click", () => {
              this.emit("ftern-drill", { dim: col, member: String(val ?? ""), cell: cellMap });
            });
          }
          tr.appendChild(td);
        } else {
          tr.appendChild(
            makeAmountTd(val, {
              scale: this._scale,
              signStyle: this._signStyle,
              cite: env.cite,
              version: rowVersion,
              onSelect: () =>
                this.emit("ftern-select", {
                  measure: col,
                  version: rowVersion,
                  cell: cellMap,
                  value: val,
                  cite: env.cite,
                }),
            }),
          );
        }
      });
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 3. `<ftern-kpi>` — single KPI value with optional comparison version & favorable_variance. */
export class FternKpiElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const { cols, dims, rows, versions: rowVersions } = extractTableData(env.detail, this._knownDims);
    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No value returned."));
      return;
    }
    const versionIdx = cols.indexOf("version");
    const valIdx = cols.findIndex((c) => !dims.has(c) && c !== "version");
    const measureName = valIdx >= 0 ? cols[valIdx] : cols[0] ?? "Value";
    const primaryRow = rows[0];
    const primaryRaw = valIdx >= 0 ? primaryRow[valIdx] : primaryRow[0];
    const primaryVer = versionIdx >= 0 && primaryRow[versionIdx] ? String(primaryRow[versionIdx]) : rowVersions[0];
    const parsedPrimary = parseAmount(primaryRaw);

    const valNode = h(
      "div",
      {
        class: parsedPrimary.blank ? "ftern-kpi-val ftern-blank" : "ftern-kpi-val",
        title: parsedPrimary.blank ? "Blank (not zero)" : `Exact: ${parsedPrimary.raw}`,
      },
      parsedPrimary.blank
        ? "∅"
        : formatAmount(primaryRaw, { scale: this._scale, signStyle: this._signStyle }),
    );
    valNode.addEventListener("click", () => {
      const cell: Record<string, string> = {};
      cols.forEach((c, i) => {
        if (dims.has(c) && primaryRow[i] != null) cell[c] = String(primaryRow[i]);
      });
      this.emit("ftern-select", {
        measure: measureName,
        version: primaryVer || undefined,
        cell,
        value: primaryRaw,
        cite: env.cite,
      });
    });
    card.appendChild(valNode);

    const sub = h("div", { class: "ftern-kpi-sub" });
    if (primaryVer) {
      sub.appendChild(h("span", { class: "ftern-badge ftern-badge-actual" }, primaryVer));
    }
    if (rows.length >= 2) {
      const cmpRow = rows[1];
      const cmpRaw = valIdx >= 0 ? cmpRow[valIdx] : cmpRow[0];
      const cmpVer =
        (versionIdx >= 0 && cmpRow[versionIdx] ? String(cmpRow[versionIdx]) : rowVersions[1]) || "Compare";
      const cmpFmt = parseAmount(cmpRaw).blank
        ? "∅"
        : formatAmount(cmpRaw, { scale: this._scale, signStyle: this._signStyle });
      sub.appendChild(h("span", {}, `vs ${cmpVer}: ${cmpFmt}`));
    }
    const fav = env.summary?.favorable_variance;
    if (typeof fav === "boolean") {
      sub.appendChild(
        h(
          "span",
          { class: fav ? "ftern-badge ftern-badge-ok" : "ftern-badge ftern-badge-fail" },
          fav ? "Favorable" : "Unfavorable",
        ),
      );
    }
    card.appendChild(sub);
  }
}

/** 4. `<ftern-waterfall>` — bridge chart with strict exact BigInt tie rule (§5.3). */
export class FternWaterfallElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const detail = env.detail ?? {};
    const summary = env.summary ?? {};
    const cols = (detail.columns as string[]) ?? [];
    const rows = (detail.first_page as unknown[]) ?? [];
    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No bridge steps returned."));
      return;
    }

    // Locate label and contribution/amount columns cleanly.
    const amtIdx = cols.findIndex((c) =>
      ["amount", "contribution", "delta", "variance", "impact", "value"].includes(c.toLowerCase()),
    );
    const valueCol = amtIdx >= 0 ? amtIdx : cols.length - 1;
    const labelIdx = cols.findIndex((c) =>
      ["member", "step", "label", "bucket", "component", "driver"].includes(c.toLowerCase()),
    );
    const labelCol = labelIdx >= 0 ? labelIdx : 0;

    // Extract step parts and expected total from summary (supports both array and object rows).
    const steps: Array<{ label: string; raw: unknown }> = rows.map((r) => {
      if (Array.isArray(r)) {
        return { label: String(r[labelCol] ?? ""), raw: r[valueCol] };
      }
      const obj = (r ?? {}) as Record<string, unknown>;
      return {
        label: String(obj[cols[labelCol]] ?? ""),
        raw: obj[cols[valueCol]],
      };
    });

    const expectedTotal =
      summary.total ??
      summary.variance ??
      summary.total_variance ??
      summary.net_change ??
      summary.ending ??
      summary.closing;

    // TIE RULE (ui_components_spec §5.3): exact BigInt sum of plotted steps MUST equal summary total.
    if (expectedTotal !== undefined && expectedTotal !== null) {
      // For waterfall/ARR bridge that include opening + steps = closing, include opening if separate.
      const tieParts: unknown[] = [];
      if (summary.opening !== undefined && summary.opening !== null && summary.closing !== undefined) {
        tieParts.push(summary.opening);
      } else if (summary.starting_arr !== undefined && summary.ending_arr !== undefined) {
        tieParts.push(summary.starting_arr);
      }
      for (const s of steps) tieParts.push(s.raw);
      const target = summary.closing ?? summary.ending_arr ?? expectedTotal;
      const tie = checkTie(tieParts, target);
      if (!tie.ok) {
        card.appendChild(
          renderFailureBanner({
            severity: "error",
            title: "Tie rule failure — chart refused",
            detail: `Plotted parts sum to ${tie.sum}${tie.unit ? " " + tie.unit : ""}, but engine summary total is ${tie.expected}${tie.unit ? " " + tie.unit : ""} (diff: ${tie.diff}).`,
            runId: typeof env.cite?.run_id === "string" ? env.cite.run_id : undefined,
            fix: "Check that all bridge rows are included (page size) and that no client filtering dropped a step.",
          }),
        );
        return;
      }
    }

    // Render SVG waterfall (pixel geometry uses JS numbers; labels/tooltips ALWAYS exact strings).
    const width = 560;
    const height = 220;
    const padL = 16;
    const padR = 16;
    const padT = 24;
    const padB = 46;
    const plotW = width - padL - padR;
    const plotH = height - padT - padB;

    const geomVals = steps.map((s) => toGeometryNumber(s.raw));
    let running = 0;
    const bars = steps.map((s, idx) => {
      const v = geomVals[idx];
      const start = running;
      running += v;
      return { ...s, start, end: running, v };
    });
    const allY = [0, ...bars.flatMap((b) => [b.start, b.end])];
    const minY = Math.min(...allY);
    const maxY = Math.max(...allY);
    const span = maxY - minY || 1;
    const yOf = (y: number) => padT + ((maxY - y) / span) * plotH;

    const svg = svgEl("svg", {
      class: "ftern-chart-svg",
      viewBox: `0 0 ${width} ${height}`,
      role: "img",
      "aria-label": this.heading || "Waterfall bridge chart",
    });

    // Zero baseline.
    const y0 = yOf(0);
    svg.appendChild(svgEl("line", { x1: padL, y1: y0, x2: width - padR, y2: y0, stroke: "#9ca3af", "stroke-width": 1 }));

    const stepW = plotW / Math.max(1, bars.length);
    const barW = Math.max(12, Math.min(54, stepW * 0.65));

    bars.forEach((b, i) => {
      const x = padL + i * stepW + (stepW - barW) / 2;
      const yTop = Math.min(yOf(b.start), yOf(b.end));
      const yBot = Math.max(yOf(b.start), yOf(b.end));
      const hBar = Math.max(2, yBot - yTop);
      const fill = b.v >= 0 ? "var(--ftern-positive, #15803d)" : "var(--ftern-negative, #b91c1c)";
      const exactLabel = formatAmount(b.raw, { scale: this._scale, signStyle: this._signStyle });
      const rect = svgEl("rect", { x, y: yTop, width: barW, height: hBar, fill, rx: 3 });
      rect.appendChild(svgEl("title", {}, `${b.label}: ${parseAmount(b.raw).raw}`));
      svg.appendChild(rect);
      svg.appendChild(
        svgEl(
          "text",
          { x: x + barW / 2, y: Math.max(12, yTop - 4), "text-anchor": "middle", "font-size": 10, fill: "currentColor" },
          exactLabel,
        ),
      );
      svg.appendChild(
        svgEl(
          "text",
          { x: x + barW / 2, y: height - 12, "text-anchor": "middle", "font-size": 10, fill: "#6b7280" },
          b.label.length > 14 ? b.label.slice(0, 13) + "…" : b.label,
        ),
      );
    });

    card.appendChild(svg);
    if (expectedTotal !== undefined && expectedTotal !== null) {
      const hdr = card.querySelector(".ftern-header");
      if (hdr) {
        hdr.appendChild(h("span", { class: "ftern-badge ftern-badge-ok" }, "Tie Verified"));
      }
      card.appendChild(
        h(
          "div",
          { class: "ftern-meta" },
          `Engine total: ${formatAmount(expectedTotal, { scale: this._scale, signStyle: this._signStyle })}`,
        ),
      );
    }
  }
}

/** 5. `<ftern-timeseries>` — time chart that strictly distinguishes actuals vs forecast (§5.6). */
export class FternTimeseriesElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const { cols, dims, rows } = extractTableData(env.detail, this._knownDims);
    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No time series rows returned."));
      return;
    }

    const timeIdx = cols.indexOf("Time") >= 0 ? cols.indexOf("Time") : 0;
    const valIdx = cols.findIndex((c, i) => i !== timeIdx && !dims.has(c) && c !== "version");
    const valueCol = valIdx >= 0 ? valIdx : cols.length - 1;

    const points = rows.map((r) => {
      const period = String(r[timeIdx] ?? "");
      const raw = r[valueCol];
      const parsed = parseAmount(raw);
      return {
        period,
        raw,
        blank: parsed.blank,
        exact: parsed.raw,
        actual: isActualPeriod(period, this._actualsThrough, this._periodOrder),
        yNum: parsed.blank ? null : toGeometryNumber(raw),
      };
    });

    const width = 560;
    const height = 210;
    const padL = 24;
    const padR = 20;
    const padT = 22;
    const padB = 38;
    const plotW = width - padL - padR;
    const plotH = height - padT - padB;

    const nonNullY = points.filter((p) => p.yNum !== null).map((p) => p.yNum as number);
    const minY = Math.min(0, ...nonNullY);
    const maxY = Math.max(0, ...nonNullY);
    const span = maxY - minY || 1;
    const xOf = (i: number) => padL + (points.length <= 1 ? plotW / 2 : (i / (points.length - 1)) * plotW);
    const yOf = (y: number) => padT + ((maxY - y) / span) * plotH;

    const svg = svgEl("svg", {
      class: "ftern-chart-svg",
      viewBox: `0 0 ${width} ${height}`,
      role: "img",
      "aria-label": this.heading || "Time series chart",
    });

    svg.appendChild(svgEl("line", { x1: padL, y1: yOf(0), x2: width - padR, y2: yOf(0), stroke: "#d1d5db", "stroke-width": 1 }));

    // Draw actuals segments (solid blue) and forecast segments (dashed green) separately — never one continuous series!
    for (let i = 1; i < points.length; i++) {
      const prev = points[i - 1];
      const cur = points[i];
      if (prev.yNum === null || cur.yNum === null) continue;
      const isAct = prev.actual && cur.actual;
      svg.appendChild(
        svgEl("line", {
          x1: xOf(i - 1),
          y1: yOf(prev.yNum),
          x2: xOf(i),
          y2: yOf(cur.yNum),
          stroke: isAct ? "var(--ftern-actual, #1d4ed8)" : "var(--ftern-forecast, #059669)",
          "stroke-width": 2.5,
          "stroke-dasharray": isAct ? null : "5 4",
        }),
      );
    }

    points.forEach((p, i) => {
      const x = xOf(i);
      if (p.yNum !== null) {
        const y = yOf(p.yNum);
        const dot = svgEl("circle", {
          cx: x,
          cy: y,
          r: 4,
          fill: p.actual ? "var(--ftern-actual, #1d4ed8)" : "var(--ftern-forecast, #059669)",
          "data-period-kind": p.actual ? "actual" : "forecast",
        });
        dot.appendChild(
          svgEl(
            "title",
            {},
            `${p.period} (${p.actual ? "Actual" : "Plan"}): ${p.exact}`,
          ),
        );
        svg.appendChild(dot);
      }
      if (points.length <= 12 || i % Math.ceil(points.length / 12) === 0 || i === points.length - 1) {
        svg.appendChild(
          svgEl("text", { x, y: height - 10, "text-anchor": "middle", "font-size": 10, fill: "#6b7280" }, p.period),
        );
      }
    });

    card.appendChild(svg);
    const legend = h(
      "div",
      { class: "ftern-legend" },
      h("span", { class: "ftern-badge ftern-badge-actual" }, "Actual (solid)"),
      h("span", { class: "ftern-badge ftern-badge-forecast" }, "Plan / Forecast (dashed)"),
    );
    card.appendChild(legend);
  }
}

/** 6. `<ftern-scenario-compare>` — side-by-side versions table. */
export class FternScenarioCompareElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const { cols, dims, rows } = extractTableData(env.detail, this._knownDims);
    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No comparison rows returned."));
      return;
    }

    const versionIdx = cols.indexOf("version");
    const dimCols = cols.map((c, i) => ({ name: c, idx: i })).filter((c) => dims.has(c.name));
    const valCols = cols.map((c, i) => ({ name: c, idx: i })).filter((c) => !dims.has(c.name) && c.name !== "version");

    if (versionIdx < 0 || valCols.length === 0) {
      // Fallback: render flat table.
      const grid = document.createElement("ftern-query-grid") as FternQueryGridElement;
      grid.scale = this._scale;
      grid.signStyle = this._signStyle;
      grid.actualsThrough = this._actualsThrough;
      grid.periodOrder = this._periodOrder;
      grid.knownDims = this._knownDims;
      grid.data = env;
      card.appendChild(grid);
      return;
    }

    const versions: string[] = [];
    const grouped = new Map<string, { keys: string[]; byVer: Map<string, unknown> }>();
    const targetVal = valCols[0];

    for (const r of rows) {
      const v = String(r[versionIdx] ?? "");
      if (!versions.includes(v)) versions.push(v);
      const keys = dimCols.map((d) => String(r[d.idx] ?? ""));
      const gk = keys.join("\u0000");
      if (!grouped.has(gk)) grouped.set(gk, { keys, byVer: new Map() });
      grouped.get(gk)!.byVer.set(v, r[targetVal.idx]);
    }

    const table = h("table", { class: "ftern-table", role: "table" });
    const thead = h("thead");
    const trH = h("tr");
    for (const d of dimCols) trH.appendChild(h("th", { scope: "col" }, d.name));
    for (const v of versions) trH.appendChild(h("th", { scope: "col", class: "num" }, `${targetVal.name} (${v})`));
    thead.appendChild(trH);
    table.appendChild(thead);

    const tbody = h("tbody");
    for (const g of grouped.values()) {
      const tr = h("tr");
      g.keys.forEach((k) => tr.appendChild(h("td", {}, k)));
      versions.forEach((v) => {
        const val = g.byVer.get(v);
        tr.appendChild(
          makeAmountTd(val, {
            scale: this._scale,
            signStyle: this._signStyle,
            cite: env.cite,
            version: v,
          }),
        );
      });
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 7. `<ftern-lineage>` — expandable ARIA tree of cell lineage (content strictly as text). */
export class FternLineageElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const tree = env.tree as Record<string, unknown> | undefined;
    if (!tree) {
      card.appendChild(h("div", { class: "ftern-state" }, "Select any value to inspect its lineage."));
      return;
    }

    const renderNode = (node: Record<string, unknown>, isRoot = false): HTMLLIElement => {
      const li = h("li", { class: "ftern-tree-item", role: "treeitem" });
      const title = `${String(node.node ?? "")} (${String(node.kind ?? "")})`;
      const val = node.value !== undefined && node.value !== null ? formatAmount(node.value) : "∅";
      const header = h("div", {}, h("strong", {}, title), h("span", {}, ` = ${val}`));
      if (node.version) {
        header.appendChild(h("span", { class: "ftern-meta" }, ` [${String(node.version)}]`));
      }
      li.appendChild(header);
      if (node.formula) {
        li.appendChild(h("div", { class: "ftern-meta" }, `Formula: ${String(node.formula)}`));
      }
      if (node.cell && typeof node.cell === "object") {
        const coords = Object.entries(node.cell as Record<string, unknown>)
          .map(([k, v]) => `${k}=${String(v)}`)
          .join(", ");
        if (coords) li.appendChild(h("div", { class: "ftern-meta" }, `Cell: ${coords}`));
      }
      if (node.source_document_id) {
        // Content is data: NEVER turn source document ids or URIs into clickable links (§8).
        li.appendChild(h("div", { class: "ftern-meta" }, `Source doc: ${String(node.source_document_id)}`));
      }
      const children = Array.isArray(node.children) ? (node.children as Record<string, unknown>[]) : [];
      if (children.length > 0) {
        const ul = h("ul", { class: "ftern-tree-list", role: "group" });
        for (const ch of children) ul.appendChild(renderNode(ch, false));
        li.appendChild(ul);
      }
      if (typeof node.more === "number" && node.more > 0) {
        li.appendChild(h("div", { class: "ftern-meta" }, `… ${node.more} more children`));
      }
      if (isRoot) li.setAttribute("aria-expanded", "true");
      return li;
    };

    const ul = h("ul", { class: "ftern-tree-list ftern-tree-root", role: "tree" }, renderNode(tree, true));
    card.appendChild(ul);
  }
}

/** 8. `<ftern-run>` — single run summary & paged detail rows. */
export class FternRunElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const rows = (env.rows as unknown[]) ?? (env.detail?.first_page as unknown[]) ?? [];
    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No detail rows for this run."));
      return;
    }
    const table = h("table", { class: "ftern-table", role: "table" });
    const first = rows[0];
    const keys = Array.isArray(first)
      ? first.map((_, i) => `col_${i}`)
      : first && typeof first === "object"
        ? Object.keys(first as Record<string, unknown>)
        : ["value"];
    const thead = h("thead");
    const trH = h("tr");
    for (const k of keys) trH.appendChild(h("th", { scope: "col" }, k));
    thead.appendChild(trH);
    table.appendChild(thead);

    const tbody = h("tbody");
    for (const r of rows) {
      const tr = h("tr");
      const vals = Array.isArray(r)
        ? r
        : r && typeof r === "object"
          ? keys.map((k) => (r as Record<string, unknown>)[k])
          : [r];
      for (const v of vals) {
        tr.appendChild(h("td", {}, v === null || v === undefined ? "∅" : String(v)));
      }
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 9. `<ftern-runs>` — recorded runs table (`runs` verb). */
export class FternRunsElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const runs = (env.runs as Array<Record<string, unknown>>) ?? [];
    if (runs.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No operator runs recorded yet."));
      return;
    }
    const table = h("table", { class: "ftern-table", role: "table" });
    const thead = h(
      "thead",
      {},
      h(
        "tr",
        {},
        h("th", { scope: "col" }, "Run ID"),
        h("th", { scope: "col" }, "Rule"),
        h("th", { scope: "col" }, "Status"),
        h("th", { scope: "col" }, "Identity"),
        h("th", { scope: "col", class: "num" }, "Rows"),
        h("th", { scope: "col" }, "Started"),
      ),
    );
    table.appendChild(thead);
    const tbody = h("tbody");
    for (const r of runs) {
      const ok = r.identity_ok !== false && r.status !== "break" && r.ok !== false;
      const tr = h(
        "tr",
        {},
        h("td", { class: "clickable" }, String(r.run_id ?? "")),
        h("td", {}, String(r.rule ?? "")),
        h("td", {}, h("span", { class: ok ? "ftern-badge ftern-badge-ok" : "ftern-badge ftern-badge-fail" }, String(r.status ?? (r.ok ? "ok" : "error")))),
        h("td", {}, r.identity_ok === false ? "FAIL" : "OK"),
        h("td", { class: "num" }, String(r.rows ?? "")),
        h("td", {}, String(r.started_at ?? "")),
      );
      tr.addEventListener("click", () => this.emit("ftern-select", { run_id: r.run_id, run: r }));
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 10. `<ftern-periods>` — calendar periods & per-book close status (`periods` verb). */
export class FternPeriodsElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const periods = (env.periods as Array<Record<string, unknown>>) ?? [];
    const books = ((env.summary?.books as string[]) ?? []).slice().sort();
    if (periods.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No calendar periods found."));
      return;
    }
    const table = h("table", { class: "ftern-table", role: "table" });
    const trH = h(
      "tr",
      {},
      h("th", { scope: "col" }, "Period"),
      h("th", { scope: "col" }, "Label"),
      h("th", { scope: "col" }, "Start"),
      h("th", { scope: "col" }, "End"),
    );
    for (const b of books) trH.appendChild(h("th", { scope: "col" }, `Book: ${b}`));
    table.appendChild(h("thead", {}, trH));

    const tbody = h("tbody");
    for (const p of periods) {
      const tr = h(
        "tr",
        {},
        h("td", {}, String(p.key ?? "")),
        h("td", {}, String(p.label ?? "")),
        h("td", {}, String(p.start ?? "")),
        h("td", {}, String(p.end ?? "")),
      );
      const bmap = (p.books as Record<string, { status?: string }>) ?? {};
      for (const b of books) {
        const st = bmap[b]?.status ?? "open";
        const cls =
          st === "hard_closed"
            ? "ftern-badge ftern-badge-fail"
            : st === "soft_closed"
              ? "ftern-badge ftern-badge-warn"
              : "ftern-badge ftern-badge-ok";
        tr.appendChild(h("td", {}, h("span", { class: cls }, st)));
      }
      tbody.appendChild(tr);
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 11. `<ftern-audit>` — audit timeline & chain verification badge (`audit` verb). */
export class FternAuditElement extends FternElement {
  protected renderBody(card: HTMLElement, env: FternEnvelope): void {
    const verified = env.summary?.verified === true;
    card.appendChild(
      h(
        "div",
        { class: "ftern-audit-badge" },
        h(
          "span",
          { class: verified ? "ftern-badge ftern-badge-ok" : "ftern-badge ftern-badge-fail" },
          verified ? "Audit chain verified" : "Audit chain verification FAILED",
        ),
      ),
    );
    const events = (env.events as Array<Record<string, unknown>>) ?? [];
    if (events.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No audit events recorded."));
      return;
    }
    const table = h("table", { class: "ftern-table", role: "table" });
    table.appendChild(
      h(
        "thead",
        {},
        h(
          "tr",
          {},
          h("th", { scope: "col", class: "num" }, "Seq"),
          h("th", { scope: "col" }, "Time"),
          h("th", { scope: "col" }, "Actor"),
          h("th", { scope: "col" }, "Action"),
          h("th", { scope: "col" }, "Target"),
        ),
      ),
    );
    const tbody = h("tbody");
    for (const ev of events) {
      // Content is data: target is ALWAYS plain text, never linked or parsed as HTML (§8).
      tbody.appendChild(
        h(
          "tr",
          {},
          h("td", { class: "num" }, String(ev.seq ?? "")),
          h("td", {}, String(ev.at ?? "")),
          h("td", {}, String(ev.actor ?? "")),
          h("td", {}, String(ev.action ?? "")),
          h("td", {}, String(ev.target ?? "")),
        ),
      );
    }
    table.appendChild(tbody);
    card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
  }
}

/** 12. `<ftern-stamp>` — workspace model hash, seq, versions, run ids, refresh timestamp. */
export class FternStampElement extends FternElement {
  public versionLabel = "";
  public asRecorded = "";
  public runIds: string[] = [];

  render(): void {
    clearNode(this.root);
    const seq = this._envelope?.seq ?? "";
    const hash = typeof this._envelope?.model_hash === "string" ? this._envelope.model_hash.slice(0, 12) : "—";
    const at = typeof this._envelope?.at === "string" ? this._envelope.at : this._refreshedAt || "—";
    const bar = h(
      "div",
      { class: "ftern-stamp-bar", role: "contentinfo" },
      h("span", {}, `Model: ${hash}`),
      h("span", {}, `Audit seq: ${String(seq)}`),
      this.versionLabel ? h("span", {}, `Version: ${this.versionLabel}`) : null,
      this.asRecorded ? h("span", {}, `As recorded: ${this.asRecorded}`) : null,
      this.runIds.length > 0 ? h("span", {}, `Runs: ${this.runIds.join(", ")}`) : null,
      h("span", {}, `Stamped: ${at}`),
    );
    this.root.appendChild(bar);
  }

  protected renderBody(): void {
    // Handled in render()
  }
}

/** Param pickers (controls only, never write data; ui_components_spec §4.1). */
export class FternPickerElement extends BaseElement {
  protected root: ShadowRoot;
  public paramName = "";
  public label = "";
  public options: Array<{ value: string; label: string }> = [];
  public value = "";
  public allowNull = false;

  constructor() {
    super();
    this.root = this.attachShadow({ mode: "open" });
    attachStyles(this.root);
  }

  render(): void {
    clearNode(this.root);
    const wrap = h("label", { class: "ftern-picker-label" });
    wrap.appendChild(h("span", { class: "ftern-meta" }, this.label || this.paramName));
    const sel = h("select", { class: "ftern-select", "aria-label": this.label || this.paramName });
    if (this.allowNull) {
      const opt = h("option", { value: "" }, "(All)");
      if (!this.value) opt.selected = true;
      sel.appendChild(opt);
    }
    for (const o of this.options) {
      const opt = h("option", { value: o.value }, o.label);
      if (o.value === this.value) opt.selected = true;
      sel.appendChild(opt);
    }
    sel.addEventListener("change", () => {
      this.value = sel.value;
      this.dispatchEvent(
        new CustomEvent("ftern-param-change", {
          detail: { name: this.paramName, value: sel.value || null },
          bubbles: true,
          composed: true,
        }),
      );
    });
    wrap.appendChild(sel);
    this.root.appendChild(wrap);
  }
}

export class FternVersionPickerElement extends FternPickerElement {}
export class FternPeriodPickerElement extends FternPickerElement {}
export class FternMemberPickerElement extends FternPickerElement {}

interface PendingEdit {
  key: string;
  cell: Record<string, string>;
  /** Raw typed text string — NEVER parsed to JS Number (§6). */
  text: string;
  mode: "set" | "spread";
}

/**
 * 13. `<ftern-input-grid>` — planning input grid with pending edits, dry-run preview,
 * explicit user-confirmed commit with `if_seq` / `FTERN_CONFLICT` replay, spread on totals,
 * and hold toggles (ui_components_spec §4.3, §6).
 */
export class FternInputGridElement extends BaseElement {
  private root: ShadowRoot;
  private _connection: FternConnection | null = null;
  private _writeBinding: ComponentBinding | null = null;
  private _queryBinding: ComponentBinding | null = null;
  public heading = "";
  public viewTitle = "";
  public componentId = "";
  public workspaceName = "workspace";
  public scale: ScaleMode = "units";
  public signStyle: SignStyle = "minus";
  public allowHold = true;
  public readOnly = false;
  public actualsThrough: string | null = null;
  public periodOrder: string[] = [];
  public knownDims: Set<string> = new Set();

  private gridData: FternEnvelope | null = null;
  private headSeq: number | null = null;
  private pending = new Map<string, PendingEdit>();
  private held = new Set<string>();
  private previewEnv: FternEnvelope | null = null;
  private statusBanner: HTMLElement | null = null;
  private confirming = false;
  private conflictPending: PendingEdit[] | null = null;
  private serverReadOnly = false;

  constructor() {
    super();
    this.root = this.attachShadow({ mode: "open" });
    attachStyles(this.root);
  }

  get connection(): FternConnection | null {
    return this._connection;
  }
  set connection(c: FternConnection | null) {
    this._connection = c;
    if (c && this._queryBinding) void this.refresh();
  }

  get writeBinding(): ComponentBinding | null {
    return this._writeBinding;
  }
  set writeBinding(b: ComponentBinding | null) {
    this._writeBinding = b;
    if (this._connection && this._queryBinding) void this.refresh();
  }

  /** Alias for `writeBinding` so generic bindings work uniformly. */
  get binding(): ComponentBinding | null {
    return this._writeBinding;
  }
  set binding(b: ComponentBinding | null) {
    this.writeBinding = b;
  }

  get queryBinding(): ComponentBinding | null {
    return this._queryBinding;
  }
  set queryBinding(b: ComponentBinding | null) {
    this._queryBinding = b;
    if (b && this._connection) void this.refresh();
  }

  private get effectiveReadOnly(): boolean {
    return this.readOnly || this.serverReadOnly;
  }

  async refresh(): Promise<void> {
    if (!this._connection || !this._queryBinding) {
      this.render();
      return;
    }
    // Learn read-only status from `tools` (§8).
    const [toolsEnv, headEnv, dataEnv] = await Promise.all([
      this._connection.call("tools", {}),
      this._connection.call("head", {}),
      this._connection.call(this._queryBinding.verb, this._queryBinding.args ?? {}),
    ]);
    if (toolsEnv.ok) {
      const hasWrite =
        Array.isArray(toolsEnv.verbs) &&
        (toolsEnv.verbs as Array<{ name?: string }>).some((v) => v.name === "write");
      this.serverReadOnly = toolsEnv.read_only === true || (Array.isArray(toolsEnv.verbs) && !hasWrite);
    }
    if (headEnv.ok && typeof headEnv.seq === "number") {
      this.headSeq = headEnv.seq;
    }
    this.gridData = dataEnv;
    this.render();
  }

  private buildWritePayload(dryRun: boolean, includeIfSeq: boolean): Record<string, unknown> {
    const wa = this.writeBinding?.args ?? {};
    const cells = Array.from(this.pending.values()).map((e) => ({
      cell: e.cell,
      value: e.text, // Typed text stays text; NEVER converted to JS Number (§6).
      mode: e.mode,
    }));
    const reasonParts = [this.viewTitle, this.componentId].filter(Boolean);
    const payload: Record<string, unknown> = {
      version: wa.version,
      input: wa.input ?? wa.target,
      by: wa.by ?? "even",
      via: "ui",
      reason: reasonParts.length > 0 ? reasonParts.join(" / ") : "ui edit",
      dry_run: dryRun,
      cells,
    };
    if (Array.isArray(wa.preview) && wa.preview.length > 0) {
      payload.preview = wa.preview;
    }
    if (includeIfSeq && this.headSeq !== null) {
      payload.if_seq = this.headSeq;
    }
    return payload;
  }

  async preview(): Promise<void> {
    if (!this.connection || this.pending.size === 0) return;
    this.statusBanner = null;
    this.previewEnv = await this.connection.call("write", this.buildWritePayload(true, false));
    if (!this.previewEnv.ok) {
      const f = extractFailure(this.previewEnv);
      if (f) this.statusBanner = renderFailureBanner(f);
    }
    this.render();
  }

  async commitConfirmed(): Promise<void> {
    if (!this.connection || this.pending.size === 0 || this.effectiveReadOnly) return;
    this.confirming = false;
    this.statusBanner = null;
    const env = await this.connection.call("write", this.buildWritePayload(false, true));
    if (!env.ok) {
      if (env.error?.code === "FTERN_CONFLICT") {
        this.conflictPending = Array.from(this.pending.values());
        this.statusBanner = renderFailureBanner({
          severity: "error",
          title: "Conflict (FTERN_CONFLICT)",
          detail: env.error.message,
          fix: "Refresh the grid and replay your pending edits.",
        });
      } else {
        const f = extractFailure(env);
        if (f) this.statusBanner = renderFailureBanner(f);
      }
      this.dispatchEvent(new CustomEvent("ftern-error", { detail: { error: env.error }, bubbles: true, composed: true }));
      this.render();
      return;
    }
    this.pending.clear();
    this.previewEnv = null;
    this.conflictPending = null;
    this.dispatchEvent(new CustomEvent("ftern-committed", { detail: { envelope: env }, bubbles: true, composed: true }));
    await this.refresh();
  }

  async refreshAndReplay(): Promise<void> {
    const saved = this.conflictPending ?? Array.from(this.pending.values());
    this.conflictPending = null;
    this.statusBanner = null;
    await this.refresh();
    this.pending.clear();
    for (const e of saved) this.pending.set(e.key, e);
    this.render();
  }

  async toggleHold(cellKey: string, cell: Record<string, string>): Promise<void> {
    if (!this.connection || this.effectiveReadOnly) return;
    const wa = this.writeBinding?.args ?? {};
    const nextHeld = !this.held.has(cellKey);
    const env = await this.connection.call("hold", {
      version: wa.version,
      input: wa.input ?? wa.target,
      cell,
      held: nextHeld,
    });
    if (env.ok) {
      if (nextHeld) this.held.add(cellKey);
      else this.held.delete(cellKey);
    } else {
      const f = extractFailure(env);
      if (f) this.statusBanner = renderFailureBanner(f);
    }
    this.render();
  }

  render(): void {
    clearNode(this.root);
    const wa = this.writeBinding?.args ?? {};
    const version = String(wa.version ?? "");
    const inputName = String(wa.input ?? wa.target ?? "");
    const card = h("section", { class: "ftern-card" });
    card.appendChild(
      h(
        "header",
        { class: "ftern-header" },
        h("h3", { class: "ftern-title" }, this.heading || `Input: ${inputName}`),
        h(
          "span",
          { class: this.effectiveReadOnly ? "ftern-badge ftern-badge-warn" : "ftern-badge ftern-badge-ok" },
          this.effectiveReadOnly ? `Read-only (${version})` : `Editable (${version})`,
        ),
      ),
    );
    if (this.statusBanner) card.appendChild(this.statusBanner);

    if (this.conflictPending) {
      const btn = h("button", { class: "ftern-btn ftern-btn-primary", type: "button" }, "Refresh & Replay Edits");
      btn.addEventListener("click", () => void this.refreshAndReplay());
      card.appendChild(h("div", { class: "ftern-toolbar" }, btn));
    }

    const { cols, dims, rows } = extractTableData(this.gridData?.detail, this.knownDims);
    const valIdx = cols.findIndex((c) => !dims.has(c) && c !== "version");
    const timeIdx = cols.indexOf("Time");

    if (rows.length === 0) {
      card.appendChild(h("div", { class: "ftern-state" }, "No editable cells loaded."));
    } else {
      const table = h("table", { class: "ftern-table", role: "grid" });
      const trH = h("tr");
      cols.forEach((c) => trH.appendChild(h("th", { scope: "col", class: dims.has(c) ? "" : "num" }, c)));
      if (this.allowHold && !this.effectiveReadOnly) trH.appendChild(h("th", { scope: "col" }, "Hold"));
      table.appendChild(h("thead", {}, trH));

      const tbody = h("tbody");
      for (const r of rows) {
        const tr = h("tr");
        const cell: Record<string, string> = {};
        cols.forEach((c, i) => {
          if (dims.has(c) && r[i] != null) cell[c] = String(r[i]);
        });
        const cellKey = JSON.stringify(cell);
        const periodKey = timeIdx >= 0 && r[timeIdx] ? String(r[timeIdx]) : "";
        const inActuals = isActualPeriod(periodKey, this.actualsThrough, this.periodOrder);
        const isHeld = this.held.has(cellKey);
        const isTotal = dims.size === 0 || Object.keys(cell).length === 0;

        cols.forEach((c, i) => {
          if (i !== valIdx) {
            tr.appendChild(h("td", {}, String(r[i] ?? "")));
            return;
          }
          const parsedCell = parseAmount(r[i]);
          const currentNum = parsedCell.dec ? decimalToString(parsedCell.dec) : "";
          const pendingEdit = this.pending.get(cellKey);
          const locked = this.effectiveReadOnly || inActuals;
          if (locked) {
            tr.appendChild(makeAmountTd(r[i], { scale: this.scale, signStyle: this.signStyle }));
          } else {
            const inp = h("input", {
              type: "text",
              class: `ftern-input${pendingEdit ? " ftern-input-pending" : ""}${isHeld ? " ftern-input-held" : ""}`,
              value: pendingEdit ? pendingEdit.text : currentNum,
              title: parsedCell.unit ? `Exact: ${parsedCell.raw} (unit: ${parsedCell.unit})` : `Exact: ${parsedCell.raw}`,
              "aria-label": `${inputName} ${cellKey}`,
              disabled: isHeld,
            });
            inp.addEventListener("change", () => {
              const typed = inp.value.trim();
              if (typed === currentNum || typed === "") {
                this.pending.delete(cellKey);
              } else {
                this.pending.set(cellKey, {
                  key: cellKey,
                  cell,
                  text: typed,
                  mode: isTotal ? "spread" : "set",
                });
              }
              this.previewEnv = null;
              this.confirming = false;
              this.render();
            });
            tr.appendChild(h("td", { class: "num" }, inp));
          }
        });

        if (this.allowHold && !this.effectiveReadOnly) {
          const btn = h("button", { class: "ftern-btn", type: "button" }, isHeld ? "Release" : "Hold");
          btn.disabled = inActuals;
          btn.addEventListener("click", () => void this.toggleHold(cellKey, cell));
          tr.appendChild(h("td", {}, btn));
        }
        tbody.appendChild(tr);
      }
      table.appendChild(tbody);
      card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
    }

    if (!this.effectiveReadOnly) {
      const toolbar = h("div", { class: "ftern-toolbar" });
      const prevBtn = h("button", { class: "ftern-btn", type: "button", disabled: this.pending.size === 0 }, `Preview (${this.pending.size})`);
      prevBtn.addEventListener("click", () => void this.preview());
      const commitBtn = h("button", { class: "ftern-btn ftern-btn-primary", type: "button", disabled: this.pending.size === 0 }, "Commit…");
      commitBtn.addEventListener("click", () => {
        this.confirming = true;
        this.render();
      });
      const discardBtn = h("button", { class: "ftern-btn", type: "button", disabled: this.pending.size === 0 }, "Discard");
      discardBtn.addEventListener("click", () => {
        this.pending.clear();
        this.previewEnv = null;
        this.confirming = false;
        this.render();
      });
      toolbar.append(prevBtn, commitBtn, discardBtn);
      card.appendChild(toolbar);
    }

    if (this.previewEnv?.ok) {
      const prevBox = h("div", { class: "ftern-confirm" });
      const changed = (this.previewEnv.summary?.changed_cells as number) ?? 0;
      prevBox.appendChild(h("strong", {}, `Dry-run preview: ${changed} cell(s) would change`));
      const measures = (this.previewEnv.preview as Array<{ measure: string; before: string; after: string }>) ?? [];
      for (const m of measures) {
        const beforeFmt = formatAmount(m.before, { scale: this.scale, signStyle: this.signStyle }) || "∅";
        const afterFmt = formatAmount(m.after, { scale: this.scale, signStyle: this.signStyle }) || "∅";
        prevBox.appendChild(
          h(
            "div",
            { title: `Exact: ${m.before ?? "blank"} → ${m.after ?? "blank"}` },
            `${m.measure}: ${beforeFmt} → ${afterFmt}`,
          ),
        );
      }
      card.appendChild(prevBox);
    }

    if (this.confirming && this.pending.size > 0) {
      const box = h(
        "div",
        { class: "ftern-confirm", role: "dialog", "aria-label": "Confirm commit" },
        h(
          "div",
          {},
          `Commit ${this.pending.size} pending cell edit(s) to workspace "${this.workspaceName}", version "${version}"?`,
        ),
      );
      const yes = h("button", { class: "ftern-btn ftern-btn-primary", type: "button" }, "Confirm Commit");
      yes.addEventListener("click", () => void this.commitConfirmed());
      const no = h("button", { class: "ftern-btn", type: "button" }, "Cancel");
      no.addEventListener("click", () => {
        this.confirming = false;
        this.render();
      });
      box.appendChild(h("div", { class: "ftern-toolbar" }, yes, no));
      card.appendChild(box);
    }

    this.root.appendChild(card);
  }
}

/** 14. `<ftern-driver>` — single-cell assumption driver with preview and confirmed commit. */
export class FternDriverElement extends FternInputGridElement {
  // Shares exact same zero-float, preview -> confirmed commit, if_seq, and read-only guarantees.
}

/**
 * `<ftern-view>` — declarative view renderer (ui_components_spec §3, §5, §6, §8).
 * Calls `view_check` BEFORE first render; renders diagnostics instead of the view on failure.
 */
export class FternViewElement extends BaseElement {
  private root: ShadowRoot;
  private _connection: FternConnection | null = null;
  private _spec: ViewSpec | null = null;
  private paramValues: Record<string, unknown> = {};
  private orientData: FternEnvelope | null = null;
  private periodsData: FternEnvelope | null = null;
  private checkData: FternEnvelope | null = null;
  private lineageRequest: { measure: string; version?: string; cell: Record<string, string> } | null = null;
  private drawerSlot: HTMLElement | null = null;
  /** Set to false when the host app renders its own lineage inspector from `ftern-select`. */
  public inlineLineage = true;

  constructor() {
    super();
    this.root = this.attachShadow({ mode: "open" });
    attachStyles(this.root);
  }

  get connection(): FternConnection | null {
    return this._connection;
  }
  set connection(c: FternConnection | null) {
    this._connection = c;
    if (c?.onViewSpec) {
      c.onViewSpec((spec) => {
        this.spec = spec as unknown as ViewSpec;
      });
    }
    if (this._spec && c) void this.load();
  }

  get spec(): ViewSpec | null {
    return this._spec;
  }
  set spec(s: ViewSpec | null) {
    this._spec = s;
    this.paramValues = {};
    if (s?.params) {
      for (const p of s.params) {
        this.paramValues[p.name] = p.default ?? null;
      }
    }
    if (s && this._connection) void this.load();
    else this.render();
  }

  async load(): Promise<void> {
    if (!this._connection || !this._spec) return;
    clearNode(this.root);
    this.root.appendChild(h("div", { class: "ftern-state", role: "status" }, "Validating view spec…"));

    const [checkEnv, orientEnv, periodsEnv] = await Promise.all([
      this._connection.call("view_check", { spec: this._spec, params: this.paramValues }),
      this._connection.call("orient", {}),
      this._connection.call("periods", { limit: 200 }),
    ]);
    this.checkData = checkEnv;
    this.orientData = orientEnv.ok ? orientEnv : null;
    this.periodsData = periodsEnv.ok ? periodsEnv : null;
    this.render();
  }

  render(): void {
    clearNode(this.root);
    if (!this._spec) {
      this.root.appendChild(h("div", { class: "ftern-state" }, "No view spec loaded."));
      return;
    }

    const wrap = h("div", { class: "ftern-view-root" });
    wrap.appendChild(
      h(
        "header",
        { class: "ftern-view-header" },
        h("h2", { class: "ftern-title ftern-view-title" }, String(this._spec.title ?? "")),
        this._spec.description ? h("span", { class: "ftern-view-desc" }, String(this._spec.description)) : null,
      ),
    );

    // Check diagnostics first: refuse to render an invalid spec (§3.1).
    if (!this.checkData) {
      wrap.appendChild(h("div", { class: "ftern-state" }, "Waiting for view_check…"));
      this.root.appendChild(wrap);
      return;
    }
    if (!this.checkData.ok) {
      const f = extractFailure(this.checkData);
      if (f) wrap.appendChild(renderFailureBanner(f));
      this.root.appendChild(wrap);
      return;
    }

    const diags = (this.checkData.diagnostics as Array<Record<string, unknown>>) ?? [];
    const valid = this.checkData.summary?.valid === true;
    if (!valid) {
      wrap.appendChild(
        renderFailureBanner({
          severity: "error",
          title: "View spec failed validation",
          detail: `${String(this.checkData.summary?.errors ?? diags.length)} error(s) found by view_check.`,
          fix: "Fix the diagnostics listed below before rendering.",
        }),
      );
      const ul = h("ul");
      for (const d of diags) {
        ul.appendChild(
          h(
            "li",
            {},
            `[${String(d.code ?? "")}] ${String(d.path ?? "")}: ${String(d.message ?? "")}${d.fix ? ` — ${String(d.fix)}` : ""}`,
          ),
        );
      }
      wrap.appendChild(ul);
      this.root.appendChild(wrap);
      return;
    }

    // Show non-fatal warnings (e.g. write bound to locked version).
    for (const d of diags) {
      if (d.severity === "warning") {
        wrap.appendChild(
          renderFailureBanner({
            severity: "warning",
            title: String(d.code ?? "Warning"),
            detail: `${String(d.path ?? "")}: ${String(d.message ?? "")}`,
            fix: d.fix ? String(d.fix) : undefined,
          }),
        );
      }
    }

    // Param controls built from orient / periods / members (§3).
    if (this._spec.params && this._spec.params.length > 0) {
      const bar = h("div", { class: "ftern-view-params" });
      const versions = ((this.orientData?.versions as Array<{ name: string }>) ?? []).map((v) => ({
        value: v.name,
        label: v.name,
      }));
      const periods = ((this.periodsData?.periods as Array<{ key: string; label?: string }>) ?? []).map((p) => ({
        value: p.key,
        label: p.label || p.key,
      }));

      for (const p of this._spec.params) {
        if (p.kind === "version") {
          const picker = document.createElement("ftern-version-picker") as FternVersionPickerElement;
          picker.paramName = p.name;
          picker.label = p.label || p.name;
          picker.options = versions;
          picker.value = String(this.paramValues[p.name] ?? "");
          picker.render();
          bar.appendChild(picker);
        } else if (p.kind === "period") {
          const picker = document.createElement("ftern-period-picker") as FternPeriodPickerElement;
          picker.paramName = p.name;
          picker.label = p.label || p.name;
          picker.options = periods;
          picker.value = String(this.paramValues[p.name] ?? "");
          picker.render();
          bar.appendChild(picker);
        } else if (p.kind === "period_range") {
          const rangeVal = Array.isArray(this.paramValues[p.name])
            ? (this.paramValues[p.name] as string[])
            : ["", ""];
          const fromKey = String(rangeVal[0] ?? periods[0]?.value ?? "");
          const toKey = String(rangeVal[1] ?? periods[periods.length - 1]?.value ?? fromKey);
          const wrapRange = h("span", { class: "ftern-picker-label" });
          wrapRange.appendChild(h("span", { class: "ftern-meta" }, p.label || p.name));
          const fromSel = h("select", { class: "ftern-select", "aria-label": `${p.label || p.name} from` });
          const toSel = h("select", { class: "ftern-select", "aria-label": `${p.label || p.name} to` });
          for (const optDef of periods) {
            const o1 = h("option", { value: optDef.value }, optDef.label);
            if (optDef.value === fromKey) o1.selected = true;
            fromSel.appendChild(o1);
            const o2 = h("option", { value: optDef.value }, optDef.label);
            if (optDef.value === toKey) o2.selected = true;
            toSel.appendChild(o2);
          }
          const emitRange = () => {
            let f = fromSel.value;
            let t = toSel.value;
            const fi = periods.findIndex((x) => x.value === f);
            const ti = periods.findIndex((x) => x.value === t);
            if (fi >= 0 && ti >= 0 && fi > ti) {
              t = f;
              toSel.value = t;
            }
            this.paramValues[p.name] = [f, t];
            void this.load();
          };
          fromSel.addEventListener("change", emitRange);
          toSel.addEventListener("change", emitRange);
          wrapRange.append(fromSel, h("span", { class: "ftern-meta" }, "→"), toSel);
          bar.appendChild(wrapRange);
        } else if (p.kind === "boolean") {
          const checked = this.paramValues[p.name] === true;
          const cb = h("input", {
            type: "checkbox",
            "aria-label": p.label || p.name,
            checked,
          });
          cb.addEventListener("change", () => {
            this.paramValues[p.name] = cb.checked;
            void this.load();
          });
          bar.appendChild(
            h("label", { class: "ftern-picker-label" }, cb, h("span", { class: "ftern-meta" }, p.label || p.name)),
          );
        } else if (p.kind === "enum" && p.values) {
          const picker = document.createElement("ftern-member-picker") as FternMemberPickerElement;
          picker.paramName = p.name;
          picker.label = p.label || p.name;
          picker.options = p.values.map((v) => ({ value: v, label: v }));
          picker.value = String(this.paramValues[p.name] ?? "");
          picker.render();
          bar.appendChild(picker);
        } else if (p.kind === "member" && p.dimension) {
          const picker = document.createElement("ftern-member-picker") as FternMemberPickerElement;
          picker.paramName = p.name;
          picker.label = p.label || p.name;
          picker.allowNull = true;
          picker.value = String(this.paramValues[p.name] ?? "");
          picker.render();
          void this._connection?.call("members", { dim: p.dimension, limit: 200 }).then((mEnv) => {
            if (mEnv.ok && Array.isArray(mEnv.members)) {
              picker.options = (mEnv.members as Array<{ key: string; name?: string }>).map((m) => ({
                value: m.key,
                label: m.name && m.name !== m.key ? `${m.name} (${m.key})` : m.key,
              }));
              picker.render();
            }
          });
          bar.appendChild(picker);
        }
      }
      bar.addEventListener("ftern-param-change", (ev) => {
        const d = (ev as CustomEvent<{ name: string; value: unknown }>).detail;
        this.paramValues[d.name] = d.value;
        void this.load();
      });
      wrap.appendChild(bar);
    }

    // Determine active version's actuals_through and period order for time-based components.
    const versionsList = (this.orientData?.versions as Array<{ name: string; actuals_through?: string | null }>) ?? [];
    const activeVerName = typeof this.paramValues.version === "string" ? this.paramValues.version : versionsList[0]?.name;
    const activeVer = versionsList.find((v) => v.name === activeVerName);
    const actualsThrough = activeVer?.actuals_through ?? null;
    const periodOrder = ((this.periodsData?.periods as Array<{ key: string }>) ?? []).map((p) => p.key);
    const knownDims = new Set(
      ((this.orientData?.dimensions as Array<{ name: string }>) ?? []).map((d) => d.name),
    );
    const resolved = (this.checkData.resolved as Record<string, Record<string, unknown>>) ?? {};
    const wsName = String(this.orientData?.model ?? "workspace");

    // Layout rows.
    for (const rowIds of this._spec.layout) {
      const colsClass = `ftern-cols-${Math.max(1, Math.min(4, rowIds.length))}`;
      const rowEl = h("div", {
        class: `ftern-view-row ${colsClass}`,
      });
      for (const id of rowIds) {
        const compSpec = this._spec.components[id];
        const res = resolved[id];
        if (!compSpec || !res) continue;

        if (compSpec.type === "input_grid" || compSpec.type === "driver") {
          const tag = compSpec.type === "driver" ? "ftern-driver" : "ftern-input-grid";
          const el = document.createElement(tag) as FternInputGridElement;
          el.heading = compSpec.title || id;
          el.viewTitle = this._spec.title;
          el.componentId = id;
          el.workspaceName = wsName;
          el.scale = compSpec.scale ?? "units";
          el.signStyle = compSpec.sign_style ?? "minus";
          el.allowHold = compSpec.hold ?? true;
          el.readOnly = res.read_only === true;
          el.actualsThrough = actualsThrough;
          el.periodOrder = periodOrder;
          el.knownDims = knownDims;
          el.writeBinding = { verb: String(res.verb), args: (res.args as Record<string, unknown>) ?? {} };
          if (res.query && typeof res.query === "object") {
            el.queryBinding = { verb: "query", args: res.query as Record<string, unknown> };
          }
          el.addEventListener("ftern-committed", () => void this.load());
          el.connection = this._connection;
          rowEl.appendChild(el);
        } else {
          const tag = `ftern-${compSpec.type.replace(/_/g, "-")}`;
          const el = document.createElement(tag) as FternElement;
          el.heading = compSpec.title || id;
          el.notes = compSpec.notes || "";
          el.scale = compSpec.scale ?? "units";
          el.signStyle = compSpec.sign_style ?? "minus";
          el.actualsThrough = actualsThrough;
          el.periodOrder = periodOrder;
          el.knownDims = knownDims;
          if (el instanceof FternQueryGridElement && compSpec.drill) {
            el.drill = true;
          }
          el.binding = { verb: String(res.verb), args: (res.args as Record<string, unknown>) ?? {} };
          el.connection = this._connection;
          rowEl.appendChild(el);
        }
      }
      wrap.appendChild(rowEl);
    }

    // Dedicated lineage drawer slot so opening/closing lineage never tears down sibling cards (§5.8).
    this.drawerSlot = h("div", { class: "ftern-drawer-slot" });
    wrap.appendChild(this.drawerSlot);
    this.renderLineageDrawer();

    wrap.addEventListener("ftern-select", (ev) => {
      if (!this.inlineLineage) return;
      const d = (ev as CustomEvent<Record<string, unknown>>).detail;
      if (typeof d.measure === "string" && d.cell && typeof d.cell === "object") {
        this.lineageRequest = {
          measure: d.measure,
          version: typeof d.version === "string" ? d.version : activeVerName,
          cell: d.cell as Record<string, string>,
        };
        this.renderLineageDrawer();
      }
    });

    // Always render one workspace stamp (§5.7).
    const stamp = document.createElement("ftern-stamp") as FternStampElement;
    stamp.versionLabel = activeVerName ?? "";
    stamp.binding = { verb: "head", args: {} };
    stamp.connection = this._connection;
    wrap.appendChild(stamp);

    this.root.appendChild(wrap);
  }

  private renderLineageDrawer(): void {
    if (!this.drawerSlot) return;
    clearNode(this.drawerSlot);
    if (!this.inlineLineage || !this.lineageRequest || !this._connection) return;
    const drawer = h("div", { class: "ftern-drawer" });
    const closeBtn = h("button", { class: "ftern-btn", type: "button" }, "Close Lineage");
    closeBtn.addEventListener("click", () => {
      this.lineageRequest = null;
      this.renderLineageDrawer();
    });
    drawer.appendChild(
      h(
        "div",
        { class: "ftern-header" },
        h("strong", {}, `Explain: ${this.lineageRequest.measure}`),
        closeBtn,
      ),
    );
    const lin = document.createElement("ftern-lineage") as FternLineageElement;
    lin.binding = {
      verb: "explain",
      args: {
        measure: this.lineageRequest.measure,
        version: this.lineageRequest.version,
        cell: this.lineageRequest.cell,
      },
    };
    lin.connection = this._connection;
    drawer.appendChild(lin);
    this.drawerSlot.appendChild(drawer);
  }
}

export const ELEMENT_REGISTRY: ReadonlyArray<[string, CustomElementConstructor]> = [
  ["ftern-statement", FternStatementElement],
  ["ftern-query-grid", FternQueryGridElement],
  ["ftern-kpi", FternKpiElement],
  ["ftern-waterfall", FternWaterfallElement],
  ["ftern-timeseries", FternTimeseriesElement],
  ["ftern-scenario-compare", FternScenarioCompareElement],
  ["ftern-lineage", FternLineageElement],
  ["ftern-run", FternRunElement],
  ["ftern-runs", FternRunsElement],
  ["ftern-periods", FternPeriodsElement],
  ["ftern-audit", FternAuditElement],
  ["ftern-stamp", FternStampElement],
  ["ftern-version-picker", FternVersionPickerElement],
  ["ftern-period-picker", FternPeriodPickerElement],
  ["ftern-member-picker", FternMemberPickerElement],
  ["ftern-input-grid", FternInputGridElement],
  ["ftern-driver", FternDriverElement],
  ["ftern-view", FternViewElement],
];

/** Register all `<ftern-*>` custom elements in browser environments (idempotent). */
export function registerElements(): void {
  if (typeof customElements === "undefined") return;
  for (const [tag, ctor] of ELEMENT_REGISTRY) {
    if (!customElements.get(tag)) {
      customElements.define(tag, ctor);
    }
  }
}

// Core client, decimal-boundary conversion, formula-injection guard,
// custom-function batcher, and pending writeback queue.
/** The saved-grid id for a sheet: one grid per sheet, so a new insert replaces the old one. */
export function gridId(kind, sheet) {
    return `${kind}:${sheet}`;
}
/**
 * Keys map value cells to coordinates (`[sheet!RrCc, measure, version, coords]`). Rows built
 * before the sheet name is known are rebased onto the real sheet name.
 */
export function rebaseKeyRows(rows, sheet) {
    return rows.map((r) => [`${sheet}!${r[0].replace(/^.*!/, "")}`, r[1], r[2], r[3]]);
}
/** Replace one sheet's keys and keep every other sheet's, so Explain never reads another grid's key. */
export function mergeKeyRows(existing, sheet, fresh) {
    const keep = existing.filter((r) => r.length >= 4 && r[0] && !String(r[0]).startsWith(`${sheet}!`));
    return [...keep, ...fresh];
}
/**
 * Pivot presets chosen from the model itself (not from one model's measure names):
 * - "pnl": every money measure over Time, measures down the rows, fiscal quarters across;
 * - "breakdown": the first money measure with a dimension besides Time, by that dimension;
 * - "kpi": every metric (ratios and per-unit values), measures down the rows.
 */
export function presetFields(preset, nodes) {
    const dimsOf = (n) => n.over.replace(/^\[|\]$/g, "").split(",").map((s) => s.trim()).filter(Boolean);
    const money = nodes.filter((n) => n.kind === "measure" && /^money/.test(n.type) && dimsOf(n).includes("Time"));
    if (preset === "pnl")
        return { fields: money.map((n) => n.name), rowAxis: "Measures", colAxis: "Time.fiscal_quarter" };
    if (preset === "breakdown") {
        const m = money.find((n) => dimsOf(n).some((d) => d !== "Time"));
        const dim = m ? dimsOf(m).find((d) => d !== "Time") : "Measures";
        return { fields: m ? [m.name] : [], rowAxis: dim, colAxis: "Time.fiscal_quarter" };
    }
    if (preset === "kpi")
        return { fields: nodes.filter((n) => n.kind === "metric").map((n) => n.name), rowAxis: "Measures", colAxis: "Time.fiscal_year" };
    return { fields: [], rowAxis: "Measures", colAxis: "Time.fiscal_quarter" };
}
/**
 * Convert an Excel-typed value at the boundary (spec 03 §1, excel_addin_spec §4.2).
 * Numbers use Number.prototype.toString (ECMAScript shortest round-trip) and are
 * always sent as decimal strings, never as JSON numbers.
 */
export function numberToDecimalString(v) {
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
export function formatValueForExcel(raw) {
    if (raw === null || raw === undefined || raw === "")
        return "";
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
export function queryColumns(detail) {
    const rows = detail.first_page ?? [];
    const cols = detail.columns ?? (rows[0] ? Object.keys(rows[0]) : []);
    const versions = new Set(rows.map((r) => r.version));
    return versions.size > 1 && !cols.includes("version") ? ["version", ...cols] : cols;
}
/**
 * The layout of one statement row `[line, amount, subtotal, format]`, taken from what ftern
 * returns, never from the line's name: `format` is `amount`, a metric's declared format
 * (`percent`), or `number`. Rows without a format column (older servers) fall back to the
 * value: an amount carries its currency, a ratio is a plain number.
 */
export function statementLineKind(row) {
    const format = row[3];
    const isSubtotal = row[2] === true;
    if (format === "percent")
        return "percent";
    if (format === "number")
        return "ratio";
    if (format === undefined && row[1] !== null && row[1] !== undefined && /^-?\d+(\.\d+)?$/.test(String(row[1]).trim())) {
        return "ratio";
    }
    return isSubtotal ? "subtotal" : "normal";
}
/** Parse Time members whose labels follow the monthly calendar form `FY<yy>-<pp>`. */
export function parseFiscalPeriods(members) {
    const out = [];
    for (const m of members) {
        const match = /^(FY\d{2})-(\d{2})$/.exec(String(m.name));
        if (match)
            out.push({ key: m.key, fy: match[1], fp: Number(match[2]) });
    }
    return out;
}
/**
 * The period columns of a statement, from the model's own calendar (no hard-coded years):
 * - "annual": up to four fiscal years ending with the last year of the version's horizon.
 *   A year inside the horizon reads the version; an earlier year reads actuals.
 * - "quarterly": the quarters of the first fiscal year of the version's horizon, then the
 *   full year (not for a balance sheet, which is a point in time).
 */
export function statementColumns(periods, mode, version, kind) {
    if (periods.length === 0)
        return [];
    const years = [];
    for (const p of periods)
        if (!years.includes(p.fy))
            years.push(p.fy);
    const inYear = (fy) => periods.filter((p) => p.fy === fy);
    const [hFrom, hTo] = version.horizon;
    const fyOf = (key) => periods.find((p) => p.key === key)?.fy;
    const firstFy = fyOf(hFrom) ?? years[0];
    const lastFy = fyOf(hTo) ?? years[years.length - 1];
    const span = (ps) => ({ from: ps[0].key, to: ps[ps.length - 1].key, at: ps[ps.length - 1].key });
    if (mode === "quarterly") {
        const yp = inYear(firstFy);
        const cols = [];
        for (let q = 1; q <= 4; q++) {
            const qp = yp.filter((p) => Math.ceil(p.fp / 3) === q);
            if (qp.length)
                cols.push({ label: `${firstFy} Q${q}`, ...span(qp), version: version.name });
        }
        if (kind !== "bs" && yp.length)
            cols.push({ label: `${firstFy} ${version.name}`, ...span(yp), version: version.name });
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
export function isFormulaTrigger(text) {
    return /^[=+\-@\t\r]/.test(text);
}
/**
 * Parse "Dim1=Key1, Dim2=Key2" into a coordinate map.
 */
export function parseCoords(spec) {
    const out = {};
    for (const part of spec.split(",")) {
        const trimmed = part.trim();
        if (!trimmed)
            continue;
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
    token = null;
    fetchImpl;
    baseUrl;
    constructor(baseUrl = "", fetchImpl = globalThis.fetch.bind(globalThis)) {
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
        const data = (await resp.json());
        return data;
    }
    async head() {
        const r = await this.call("head", {});
        if (!r.ok)
            throw new Error(r.error?.message ?? "head failed");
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
/**
 * Batches FTERN.VALUE / FTERN.QUERY calls per recalculation tick and caches by audit seq.
 */
export class QueryBatcher {
    client;
    cacheSeq = -1;
    cache = new Map();
    constructor(client) {
        this.client = client;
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
/**
 * Holds staged planning edits until Preview (dry_run) or Commit (with if_seq).
 */
export class PendingEditQueue {
    edits = [];
    add(edit) {
        this.edits.push(edit);
    }
    /**
     * Insert or replace an edit targeting the same (version, input, cell, mode) so
     * repeated in-place edits on the same Excel cell stay compact and deterministic.
     */
    upsert(edit) {
        const sig = (e) => JSON.stringify([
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
        }
        else {
            this.edits.push(edit);
        }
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
        return client.call("write", {
            cells: this.edits,
            dry_run: true,
            via: "excel",
            ...(reason ? { reason } : {}),
        });
    }
    async commit(client, ifSeq, reason) {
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
/**
 * Build a valid Tern query from a visual PivotSpec (no user-typed query required).
 */
export function buildPivotQuery(spec) {
    if (spec.measures.length === 0) {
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
/**
 * Pivot flat ftern query rows into a human-readable financial matrix:
 * - Default (rowAxis="Measures", colAxis="Time.fiscal_quarter"):
 *   Dates/Periods across TOP columns, Measures/Line items down LEFT rows.
 * - Cross-tab (rowAxis="Product", colAxis="Time.fiscal_quarter"):
 *   Products down LEFT rows, Periods across TOP columns.
 */
export function pivotQueryToMatrix(spec, rows, sheetName = "Sheet1", startRow = 3) {
    const rowKinds = [];
    const keyRows = [];
    // Case 1: Measures as Rows, Period/Dim/Version as Columns (classic financial layout)
    if (spec.rowAxis === "Measures") {
        const colKey = spec.colAxis === "Version" ? "version" : spec.colAxis;
        const colLabels = [];
        const seenCols = new Set();
        const multiVer = spec.versions.length > 1 && spec.colAxis !== "Version";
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
    const rowLabels = [];
    const colLabels = [];
    const grid = new Map();
    for (const r of rows) {
        const rl = String(r[rowField] ?? "");
        const cl = colField === "Measures" ? measure : String(r[colField] ?? r.version ?? "Total");
        if (!rowLabels.includes(rl))
            rowLabels.push(rl);
        if (!colLabels.includes(cl))
            colLabels.push(cl);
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
/**
 * Turn a `sensitivity_v1` operator reply into a 1D table, 2D Excel heatmap matrix, or
 * tornado ranking table. Preserves exact `formatValueForExcel` precision rules.
 */
export function sensitivityResultToMatrix(reply, kind = "grid") {
    const summary = (reply.summary ?? {});
    const detail = (reply.detail ?? {});
    const cols = (detail.columns ?? []);
    const rawRows = (detail.first_page ?? []);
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
        const rLabels = [];
        const cLabels = [];
        const grid = new Map();
        for (const r of rawRows) {
            const rl = String(r[0] ?? "");
            const cl = String(r[1] ?? "");
            if (!rLabels.includes(rl))
                rLabels.push(rl);
            if (!cLabels.includes(cl))
                cLabels.push(cl);
            grid.set(`${rl}\0${cl}`, r[2]);
        }
        const headers = [`${cols[0]} \\ ${cols[1]}`, ...cLabels];
        let baseRow;
        let baseCol;
        const rows = [];
        for (let i = 0; i < rLabels.length; i++) {
            const rl = rLabels[i];
            const out = [rl];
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
/** Turn a `diff` verb reply into Excel-ready summary, input change, and measure impact tables. */
export function diffResultToTables(reply) {
    const s = (reply.summary ?? {});
    const summaryRows = [
        ["Left Version", String(s.left_version ?? "")],
        ["Right Version", String(s.right_version ?? "")],
        ["Model Changed", s.model_changed ? "Yes" : "No"],
        ["Changed Inputs", Number(s.input_changes ?? 0)],
        ["Changed Measures", Number(s.measure_changes ?? 0)],
    ];
    const inputs = (reply.input_changes ?? []);
    const inputRows = inputs.map((r) => [
        String(r.input ?? ""),
        String(r.cell ?? ""),
        formatValueForExcel(r.left),
        formatValueForExcel(r.right),
        formatValueForExcel(r.delta),
    ]);
    const impacts = (reply.measure_impacts ?? []);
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
/** Turn a `review_v1` operator reply into a status summary and Excel exception table. */
export function reviewResultToTable(reply) {
    const s = (reply.summary ?? {});
    const detail = (reply.detail ?? {});
    const rawRows = (detail.first_page ?? []);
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
export function extractEditsFromSelection(sheetName, startRowIndex, startColIndex, values, keyRows) {
    const keyMap = new Map();
    for (const row of keyRows) {
        if (!row || row.length < 4 || !row[0])
            continue;
        try {
            const parsed = JSON.parse(row[3] || "{}");
            const cell = {};
            for (const [k, v] of Object.entries(parsed)) {
                if (k !== "version" && k !== row[1] && !String(v).includes(" ")) {
                    cell[k.split(".")[0]] = String(v);
                }
            }
            keyMap.set(String(row[0]), { measure: String(row[1]), version: String(row[2]), cell });
        }
        catch {
            // Ignore malformed key rows
        }
    }
    const out = [];
    for (let r = 0; r < values.length; r++) {
        const rowVals = values[r] ?? [];
        for (let c = 0; c < rowVals.length; c++) {
            const addr = `${sheetName}!R${startRowIndex + r + 1}C${startColIndex + c + 1}`;
            const meta = keyMap.get(addr);
            if (!meta)
                continue;
            const raw = rowVals[c];
            if (raw === null || raw === undefined || raw === "")
                continue;
            const decStr = typeof raw === "number" ? numberToDecimalString(raw) : String(raw).trim();
            if (!decStr)
                continue;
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

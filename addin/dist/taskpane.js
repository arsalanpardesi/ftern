// Office.js Task Pane controller (excel_addin_spec §4, §7).
// Security invariants:
// - DOM writes use textContent only; no dynamic script execution.
// - Label cells are formatted as '@' text before writing (prevents formula injection).
// - Workbooks are untrusted: grid definitions only run read verbs until Commit is clicked.
// - Bearer tokens are kept in memory only and never stored in workbook settings.
import { PendingEditQueue, buildPivotQuery, diffResultToTables, extractEditsFromSelection, formatValueForExcel, gridId, mergeKeyRows, numberToDecimalString, parseCoords, parseFiscalPeriods, pivotQueryToMatrix, presetFields, queryColumns, rebaseKeyRows, reviewResultToTable, sensitivityResultToMatrix, statementColumns, statementLineKind, } from "./core.js";
import { getSharedBatcher, getSharedClient } from "./functions.js";
const client = getSharedClient();
const batcher = getSharedBatcher();
const queue = new PendingEditQueue();
let currentSeq = 0;
let currentHash = null;
let currentModel = "ftern";
let serverReadOnly = true;
let pollTimer = null;
let allNodes = [];
// The model's own calendar and version horizons (from orient and the Time members), so
// statement columns and period filters never assume particular fiscal years.
let fiscalPeriods = [];
const versionHorizons = new Map();
const selectedFields = new Set();
const POLL_MS = 5000;
function el(id) {
    return document.getElementById(id);
}
function setText(id, text) {
    el(id).textContent = text;
}
function showBanner(kind, msg) {
    const errBox = el("error-box");
    const okBox = el("ok-box");
    if (kind === "error") {
        okBox.classList.add("hidden");
        errBox.classList.toggle("hidden", !msg);
        errBox.textContent = msg ?? "";
    }
    else {
        errBox.classList.add("hidden");
        okBox.classList.toggle("hidden", !msg);
        okBox.textContent = msg ?? "";
    }
}
function showError(msg) {
    showBanner("error", msg);
}
function showOk(msg) {
    showBanner("ok", msg);
}
function populateSelect(id, items) {
    const sel = el(id);
    const prev = sel.value;
    sel.replaceChildren();
    for (const item of items) {
        const opt = document.createElement("option");
        opt.value = item.value;
        opt.textContent = item.label;
        sel.appendChild(opt);
    }
    if (prev && items.some((i) => i.value === prev)) {
        sel.value = prev;
    }
}
function buildExplainNode(node, depth = 0) {
    const children = Array.isArray(node?.children) ? node.children : [];
    const makeMeta = (parent) => {
        const nameEl = document.createElement("span");
        nameEl.className = "tree-name";
        nameEl.textContent = String(node?.node ?? "");
        const valEl = document.createElement("span");
        valEl.className = "tree-val";
        valEl.textContent = String(node?.value ?? "blank");
        parent.appendChild(nameEl);
        parent.appendChild(valEl);
        if (node?.formula) {
            const fEl = document.createElement("span");
            fEl.className = "tree-formula";
            fEl.textContent = `= ${String(node.formula)}`;
            parent.appendChild(fEl);
        }
        if (node?.source_document_id) {
            const dEl = document.createElement("span");
            dEl.className = "tree-doc";
            dEl.textContent = `doc:${String(node.source_document_id)}`;
            parent.appendChild(dEl);
        }
    };
    if (children.length === 0) {
        const leaf = document.createElement("div");
        leaf.className = "tree-node tree-leaf";
        makeMeta(leaf);
        return leaf;
    }
    const det = document.createElement("details");
    det.className = "tree-node";
    if (depth < 2)
        det.open = true;
    const sum = document.createElement("summary");
    sum.className = "tree-summary";
    makeMeta(sum);
    det.appendChild(sum);
    for (const ch of children) {
        det.appendChild(buildExplainNode(ch, depth + 1));
    }
    return det;
}
function renderExplainTreeDom(container, node) {
    container.replaceChildren();
    if (!node)
        return;
    container.appendChild(buildExplainNode(node, 0));
}
function renderFieldList(filter = "") {
    const container = el("field-list");
    container.replaceChildren();
    const q = filter.trim().toLowerCase();
    for (const node of allNodes) {
        if (q && !node.name.toLowerCase().includes(q) && !node.kind.toLowerCase().includes(q)) {
            continue;
        }
        const row = document.createElement("label");
        row.className = "field-item";
        const left = document.createElement("span");
        left.className = "field-left";
        const cb = document.createElement("input");
        cb.type = "checkbox";
        cb.checked = selectedFields.has(node.name);
        cb.addEventListener("change", () => {
            if (cb.checked)
                selectedFields.add(node.name);
            else
                selectedFields.delete(node.name);
        });
        const nameSpan = document.createElement("span");
        nameSpan.className = "field-name";
        nameSpan.textContent = node.name;
        left.appendChild(cb);
        left.appendChild(nameSpan);
        const pill = document.createElement("span");
        pill.className = `pill ${node.kind}`;
        pill.textContent = `${node.kind} ${node.over}`;
        row.appendChild(left);
        row.appendChild(pill);
        container.appendChild(row);
    }
}
async function loadSavedGrids() {
    if (typeof Office === "undefined" || !Office.context?.document?.settings)
        return [];
    const raw = Office.context.document.settings.get("ftern_grids");
    return Array.isArray(raw) ? raw : [];
}
async function saveGrids(grids) {
    if (typeof Office === "undefined" || !Office.context?.document?.settings)
        return;
    Office.context.document.settings.set("ftern_grids", grids);
    await new Promise((resolve) => Office.context.document.settings.saveAsync(() => resolve()));
}
/**
 * Write a clean, publication-grade financial matrix into Excel:
 * - Row 1 Col A: Title (nothing in adjacent columns)
 * - Row 3: Dark-slate bold column headers (dates/periods across top)
 * - Rows 4..N: Line items down Col A ('@' text format), formatted numbers/percents, shaded subtotals
 * - Bottom + 2 Col A ONLY: Single clean provenance footnote (no query text, nothing next to it)
 */
async function writeMatrixToSheet(opts) {
    if (typeof Excel === "undefined") {
        showOk(`${opts.title}: ${opts.rows.length} row(s) x ${opts.headers.length} col(s)`);
        return "";
    }
    return await Excel.run(async (ctx) => {
        const sheet = opts.sheetName
            ? ctx.workbook.worksheets.getItem(opts.sheetName)
            : ctx.workbook.worksheets.getActiveWorksheet();
        sheet.load("name");
        await ctx.sync();
        const sheetName = sheet.name;
        // Clear previous content on the active sheet cleanly
        const used = sheet.getUsedRangeOrNullObject();
        await ctx.sync();
        if (!used.isNullObject) {
            used.clear();
        }
        // Row 1 Col A only: Title
        const titleCell = sheet.getRange("A1");
        titleCell.numberFormat = [["@"]];
        titleCell.values = [[opts.title]];
        titleCell.format.font.bold = true;
        titleCell.format.font.size = 13;
        titleCell.format.font.color = "#0f172a";
        const numCols = opts.headers.length;
        if (numCols > 0) {
            // Row 3 (index 2): Column headers
            const headerRange = sheet.getRangeByIndexes(2, 0, 1, numCols);
            headerRange.numberFormat = [opts.headers.map(() => "@")];
            headerRange.values = [opts.headers];
            headerRange.format.fill.color = "#0f172a";
            headerRange.format.font.color = "#ffffff";
            headerRange.format.font.bold = true;
            headerRange.format.font.size = 10;
        }
        if (opts.rows.length > 0 && numCols > 0) {
            const dataRange = sheet.getRangeByIndexes(3, 0, opts.rows.length, numCols);
            const fmts = opts.rows.map((r, rIdx) => {
                const kind = opts.rowKinds[rIdx] ?? "normal";
                return r.map((v, cIdx) => {
                    if (cIdx === 0 || typeof v === "string")
                        return "@";
                    if (kind === "percent")
                        return "0.0%";
                    if (kind === "ratio")
                        return "0.00";
                    return "#,##0;(#,##0);\"-\"";
                });
            });
            dataRange.numberFormat = fmts;
            dataRange.values = opts.rows;
            dataRange.format.font.size = 10;
            for (let rIdx = 0; rIdx < opts.rows.length; rIdx++) {
                if (opts.rowKinds[rIdx] === "subtotal") {
                    const sr = sheet.getRangeByIndexes(3 + rIdx, 0, 1, numCols);
                    sr.format.font.bold = true;
                    sr.format.fill.color = "#f1f5f9";
                }
            }
            if (opts.asTable) {
                sheet.tables.add(sheet.getRangeByIndexes(2, 0, opts.rows.length + 1, numCols), true);
            }
        }
        // Bottom footnote in Column A ONLY (nothing in Col B/C/D so Excel never clips or wraps!)
        const footRowIdx = 3 + opts.rows.length + 1;
        const footCell = sheet.getRangeByIndexes(footRowIdx, 0, 1, 1);
        footCell.numberFormat = [["@"]];
        footCell.values = [[opts.footnote]];
        footCell.format.font.italic = true;
        footCell.format.font.size = 9;
        footCell.format.font.color = "#64748b";
        // Auto-fit data columns (rows 3..N, excluding the footnote so Col A stays compact)
        if (numCols > 0) {
            sheet.getRangeByIndexes(2, 0, opts.rows.length + 1, numCols).format.autofitColumns();
        }
        // The hidden _ftern_keys sheet maps value cells to coordinates, for every grid in the
        // workbook: this sheet's keys are replaced, other sheets' keys are kept.
        let keysSheet = ctx.workbook.worksheets.getItemOrNullObject("_ftern_keys");
        await ctx.sync();
        if (keysSheet.isNullObject) {
            keysSheet = ctx.workbook.worksheets.add("_ftern_keys");
            keysSheet.visibility = Excel.SheetVisibility.veryHidden;
        }
        const kUsed = keysSheet.getUsedRangeOrNullObject();
        await ctx.sync();
        let existing = [];
        if (!kUsed.isNullObject) {
            kUsed.load("values");
            await ctx.sync();
            existing = kUsed.values;
            kUsed.clear();
        }
        const merged = mergeKeyRows(existing, sheetName, rebaseKeyRows(opts.keyRows ?? [], sheetName));
        if (merged.length > 0) {
            const kr = keysSheet.getRangeByIndexes(0, 0, merged.length, 4);
            kr.numberFormat = merged.map(() => ["@", "@", "@", "@"]);
            kr.values = merged;
        }
        await ctx.sync();
        return sheetName;
    });
}
/**
 * Insert a statement on the active sheet, or re-run a saved one on its own sheet (refresh).
 * Returns true when it was written.
 */
async function insertStatement(kindArg, saved) {
    showError(null);
    const spec = saved?.statement ?? {
        kind: kindArg,
        book: el("stmt-book").value,
        version: el("stmt-version").value,
        horizon: el("stmt-horizon").value === "quarterly" ? "quarterly" : "annual",
    };
    const { kind, book, version, horizon } = spec;
    const op = kind === "is" ? "income_statement_v1" : kind === "bs" ? "balance_sheet_v1" : "cash_flow_indirect_v1";
    const labelMap = { is: "Income Statement (P&L)", bs: "Balance Sheet", cf: "Cash Flow Statement (Indirect)" };
    showOk(`Building ${labelMap[kind]}…`);
    const periods = statementColumns(fiscalPeriods, horizon === "quarterly" ? "quarterly" : "annual", { name: version, horizon: versionHorizons.get(version) ?? [null, null] }, kind);
    if (periods.length === 0) {
        showError("Statements need a monthly calendar (Time members labelled like FY26-01); this model's calendar has none.");
        return false;
    }
    const colResults = [];
    for (const p of periods) {
        const args = kind === "bs"
            ? { book, period: p.at }
            : { book, from: p.from, to: p.to, ...(kind === "cf" ? { strict: true } : {}) };
        if (p.version)
            args.version = p.version;
        const res = await client.call("run", { operator: op, args });
        if (!res.ok) {
            showError(`${res.error?.code ?? "FTERN_ERROR"}: ${res.error?.message ?? "statement failed"}`);
            return false;
        }
        const summary = res.summary ?? {};
        const detail = res.detail ?? {};
        colResults.push({
            label: p.label,
            rows: detail.first_page ?? [],
            runId: String(summary.run_id ?? ""),
            ok: Boolean(summary.identity_ok),
        });
    }
    // Merge line names in order across all periods
    // Line order and layout come from ftern's rows: the subtotal flag and the format column
    // (amount, percent, number), never from a line's name.
    const lineOrder = [];
    const lineKinds = new Map();
    const colMaps = colResults.map((c) => {
        const m = new Map();
        for (const r of c.rows) {
            const name = String(r[0]);
            if (!lineOrder.includes(name))
                lineOrder.push(name);
            if (!lineKinds.has(name))
                lineKinds.set(name, statementLineKind(r));
            m.set(name, formatValueForExcel(r[1]));
        }
        return m;
    });
    const headers = ["Line Item", ...colResults.map((c) => c.label)];
    const matrixRows = [];
    const rowKinds = [];
    for (const line of lineOrder) {
        matrixRows.push([line, ...colMaps.map((m) => m.get(line) ?? "")]);
        rowKinds.push(lineKinds.get(line) ?? "normal");
    }
    const head = await client.head();
    currentSeq = head.seq;
    const allOk = colResults.every((c) => c.ok);
    const runs = colResults.map((c) => c.runId).filter(Boolean).join(", ");
    const footnote = `ftern · ${currentModel} · ${book} · ${version} · seq ${head.seq} · identity_ok=${allOk} · runs ${runs}`;
    try {
        const sheet = await writeMatrixToSheet({
            title: `${currentModel} — ${labelMap[kind]} (${book})`,
            headers,
            rows: matrixRows,
            rowKinds,
            footnote,
            sheetName: saved?.sheet,
        });
        if (sheet) {
            await saveGrid({
                id: gridId("statement", sheet),
                sheet,
                anchor: "A1",
                query: op,
                versions: [version],
                kind: "statement",
                statement: spec,
                runs: colResults.map((c) => c.runId).filter(Boolean),
                last_seq: head.seq,
                last_model_hash: head.model_hash,
                last_refresh: new Date().toISOString(),
            });
        }
        showOk(`Inserted ${labelMap[kind]} (${colResults.length} periods, identity_ok=${allOk})`);
        return true;
    }
    catch (err) {
        showError(`Excel write error: ${String(err)}`);
        return false;
    }
}
/** Save a grid definition, replacing any other grid on the same sheet. */
async function saveGrid(def) {
    const grids = (await loadSavedGrids()).filter((g) => g.sheet !== def.sheet);
    grids.push(def);
    await saveGrids(grids);
}
/**
 * Insert a pivot grid or flat table on the active sheet, or re-run a saved one on its own
 * sheet (refresh). Returns true when it was written.
 */
async function insertPivotGrid(asTable, customQuery, saved) {
    showError(null);
    let versions;
    let asRec;
    let queryText;
    let spec = null;
    if (saved) {
        versions = saved.versions;
        asRec = saved.as_recorded;
        queryText = saved.query;
        spec = saved.pivot ?? null;
    }
    else {
        const version = el("pivot-version").value;
        const compare = el("pivot-compare").value;
        versions = [version, ...(compare ? [compare] : [])].filter(Boolean);
        asRec = el("pivot-as-recorded").value.trim() || undefined;
        const rowAxis = el("pivot-rows").value;
        const colAxis = el("pivot-cols").value;
        const timeFilter = el("pivot-time").value;
        queryText = customQuery?.trim() ?? "";
        if (!queryText) {
            const measures = Array.from(selectedFields);
            if (measures.length === 0) {
                showError("Select at least one measure or input in Fields (or click a preset like P&L).");
                return false;
            }
            spec = { measures, rowAxis, colAxis, versions, timeFilter };
            queryText = buildPivotQuery(spec);
        }
    }
    showOk("Querying ftern…");
    const res = await client.query(queryText, versions, asRec);
    if (!res.ok) {
        showError(`${res.error?.code ?? "FTERN_ERROR"}: ${res.error?.message ?? "query failed"}${res.error?.fix ? " — " + res.error.fix : ""}`);
        return false;
    }
    const detail = res.detail ?? {};
    const rows = detail.first_page ?? [];
    if (rows.length === 0) {
        // Say why instead of writing an empty grid (often a period outside the version's horizon).
        showError(`No values for ${versions.join(" vs ") || "the default version"}${asRec ? ` as recorded at ${asRec}` : ""}: check the version and the period filter. Query: ${queryText}`);
        return false;
    }
    const head = await client.head();
    currentSeq = head.seq;
    currentHash = head.model_hash;
    const footnote = `ftern · ${currentModel} · ${versions.join(" vs ")} · seq ${head.seq} · ${asRec ? `as_recorded ${asRec}` : new Date().toISOString().slice(0, 10)}`;
    try {
        let sheet;
        if (spec && !asTable) {
            // Keys are built for a placeholder sheet name and rebased onto the real one on write.
            const m = pivotQueryToMatrix(spec, rows, "Sheet", 3);
            sheet = await writeMatrixToSheet({
                title: `${currentModel} — ${versions.join(" vs ")} (${spec.colAxis})`,
                headers: m.headers,
                rows: m.rows,
                rowKinds: m.rowKinds,
                footnote,
                keyRows: m.keyRows,
                asTable: false,
                sheetName: saved?.sheet,
            });
            showOk(`Inserted Pivot Grid (${m.rows.length} rows x ${m.headers.length - 1} cols, seq ${head.seq})`);
        }
        else {
            const cols = queryColumns(detail);
            const flatRows = rows.map((r) => cols.map((c) => formatValueForExcel(r[c])));
            sheet = await writeMatrixToSheet({
                title: `${currentModel} — ${versions.join(" vs ")}`,
                headers: cols,
                rows: flatRows,
                rowKinds: flatRows.map(() => "normal"),
                footnote,
                asTable,
                sheetName: saved?.sheet,
            });
            showOk(`Inserted ${asTable ? "Excel Table" : "Query Grid"} (${flatRows.length} rows, seq ${head.seq})`);
        }
        if (sheet) {
            const kind = asTable ? "table" : "grid";
            await saveGrid({
                id: gridId(kind, sheet),
                sheet,
                anchor: "A1",
                query: queryText,
                versions,
                as_recorded: asRec,
                kind,
                pivot: spec ?? undefined,
                last_seq: head.seq,
                last_model_hash: head.model_hash,
                last_refresh: new Date().toISOString(),
            });
        }
        return true;
    }
    catch (err) {
        showError(`Excel write error: ${String(err)}`);
        return false;
    }
}
/**
 * Refresh all (excel_addin_spec §4.4): re-run every saved statement and grid on its own sheet
 * in a fixed order (by sheet name), recalculate the FTERN.* functions, then write the pack
 * stamp sheet listing each grid's query, versions, run ids and as_recorded.
 */
async function refreshAll() {
    const grids = (await loadSavedGrids()).slice().sort((a, b) => a.sheet.localeCompare(b.sheet) || a.id.localeCompare(b.id));
    const failed = [];
    for (const g of grids) {
        const ok = g.kind === "statement"
            ? await insertStatement(g.statement?.kind ?? "is", g)
            : await insertPivotGrid(g.kind === "table", undefined, g);
        if (!ok)
            failed.push(g.sheet);
    }
    const refreshed = await loadSavedGrids();
    if (typeof Excel !== "undefined") {
        await Excel.run(async (ctx) => {
            ctx.workbook.application.calculate(Excel.CalculationType.full);
            let stampSheet = ctx.workbook.worksheets.getItemOrNullObject("_ftern_pack_stamp");
            await ctx.sync();
            if (stampSheet.isNullObject)
                stampSheet = ctx.workbook.worksheets.add("_ftern_pack_stamp");
            const used = stampSheet.getUsedRangeOrNullObject();
            await ctx.sync();
            if (!used.isNullObject)
                used.clear();
            const rows = [
                ["Grid", "Kind", "Sheet", "Query", "Version(s)", "Run ids", "as_recorded", "Model hash", "Audit seq", "Refreshed"],
                ...refreshed
                    .slice()
                    .sort((a, b) => a.sheet.localeCompare(b.sheet))
                    .map((g) => [g.id, g.kind, g.sheet, g.query, g.versions.join(","), (g.runs ?? []).join(","), g.as_recorded ?? "live",
                    g.last_model_hash ?? "", String(g.last_seq ?? ""), g.last_refresh ?? ""]),
            ];
            const r = stampSheet.getRangeByIndexes(0, 0, rows.length, rows[0].length);
            r.numberFormat = rows.map((row) => row.map(() => "@"));
            r.values = rows;
            await ctx.sync();
        });
    }
    if (failed.length)
        showError(`Refreshed ${grids.length - failed.length} of ${grids.length} grid(s); failed on: ${failed.join(", ")}`);
    else
        showOk(`Refreshed ${grids.length} grid(s) and the FTERN functions; stamped _ftern_pack_stamp`);
    await refreshStatus();
}
function applyPreset(preset) {
    selectedFields.clear();
    // Chosen from this model's own nodes (kind and type), not from one model's names.
    const p = presetFields(preset, allNodes);
    p.fields.forEach((n) => selectedFields.add(n));
    if (preset !== "clear") {
        el("pivot-rows").value = p.rowAxis;
        el("pivot-cols").value = p.colAxis;
    }
    renderFieldList(el("field-search").value);
}
async function refreshStatus() {
    try {
        const tools = await client.tools();
        if (!tools.ok) {
            if (tools.error?.code === "FTERN_GUARD")
                el("auth-section").classList.remove("hidden");
            showError(tools.error?.message ?? "Unable to reach ftern server");
            return;
        }
        const orient = await client.orient();
        const head = await client.head();
        el("auth-section").classList.add("hidden");
        const healthResp = await fetch("/health");
        const health = healthResp.ok ? await healthResp.json() : { read_only: false };
        serverReadOnly = Boolean(health.read_only);
        currentSeq = head.seq;
        currentHash = head.model_hash;
        currentModel = String(orient.model ?? "ftern");
        batcher.invalidateIfSeqChanged(head.seq);
        setText("meta-sub", `${currentModel} · seq ${head.seq} · ${(head.model_hash ?? "").slice(0, 8)}`);
        const badge = el("status-badge");
        badge.textContent = serverReadOnly ? "Read-Only" : "Connected";
        badge.className = serverReadOnly ? "badge ro" : "badge ok";
        el("readonly-banner").classList.toggle("hidden", !serverReadOnly);
        for (const id of ["btn-commit-batch", "btn-hold-cell", "btn-release-hold", "btn-ver-create", "btn-ver-lock"]) {
            const btn = document.getElementById(id);
            if (btn)
                btn.disabled = serverReadOnly;
        }
        const books = (orient.books ?? ["mgmt"]).map((b) => ({ value: b, label: b }));
        populateSelect("stmt-book", books);
        populateSelect("rev-book", books);
        if (books.some((b) => b.value === "US.mgmt"))
            el("stmt-book").value = "US.mgmt";
        const versionsRaw = orient.versions ?? [];
        const verOpts = versionsRaw.map((v) => {
            const name = typeof v === "string" ? v : v.name;
            const locked = typeof v === "object" && v.locked;
            return { value: name, label: locked ? `${name} (locked)` : name };
        });
        versionHorizons.clear();
        for (const v of versionsRaw) {
            if (typeof v === "object" && Array.isArray(v.horizon))
                versionHorizons.set(v.name, [v.horizon[0] ?? null, v.horizon[1] ?? null]);
        }
        const fcstOpts = verOpts.filter((v) => v.value !== "Actual");
        populateSelect("stmt-version", fcstOpts.length ? fcstOpts : verOpts);
        populateSelect("pivot-version", verOpts);
        populateSelect("pivot-compare", [{ value: "", label: "None" }, ...verOpts]);
        populateSelect("write-version", verOpts);
        populateSelect("sens-version", verOpts);
        populateSelect("diff-left", verOpts);
        populateSelect("diff-right", verOpts);
        populateSelect("rev-version", fcstOpts.length ? fcstOpts : verOpts);
        populateSelect("rev-compare", [{ value: "", label: "None" }, ...verOpts]);
        populateSelect("ver-new-parent", [{ value: "", label: "None (root)" }, ...verOpts]);
        const unlockedOpts = versionsRaw
            .filter((v) => typeof v === "string" || !v.locked)
            .map((v) => {
            const name = typeof v === "string" ? v : v.name;
            return { value: name, label: name };
        });
        populateSelect("ver-lock-name", unlockedOpts.length ? unlockedOpts : verOpts);
        for (const id of ["stmt-version", "pivot-version", "write-version"]) {
            if (verOpts.some((v) => v.value === "Fcst"))
                el(id).value = "Fcst";
        }
        allNodes = (orient.nodes ?? []);
        const inputOpts = allNodes.filter((n) => n.kind === "input").map((n) => ({ value: n.name, label: `${n.name} ${n.over}` }));
        populateSelect("write-input", inputOpts);
        populateSelect("write-via", inputOpts);
        const measOpts = allNodes
            .filter((n) => n.kind === "measure")
            .map((n) => ({ value: n.name, label: n.name }));
        populateSelect("write-target", measOpts.length ? measOpts : inputOpts);
        populateSelect("sens-measure", measOpts.length ? measOpts : inputOpts);
        populateSelect("sens-driver1", inputOpts);
        populateSelect("sens-driver2", [{ value: "", label: "None (1D)" }, ...inputOpts]);
        const dims = orient.dimensions ?? [];
        const timeDim = dims.find((d) => d.time)?.name;
        if (timeDim) {
            const tm = await client.call("members", { dim: timeDim, limit: 500 });
            fiscalPeriods = parseFiscalPeriods((tm.members ?? []));
        }
        else {
            fiscalPeriods = [];
        }
        const timeSel = el("pivot-time");
        const keepTime = timeSel.value;
        const timeOpts = [{ value: "", label: "All periods" }];
        for (const fy of Array.from(new Set(fiscalPeriods.map((p) => p.fy)))) {
            timeOpts.push({ value: `@${fy}`, label: `${fy} (@${fy})` });
            for (let q = 1; q <= 4; q++)
                timeOpts.push({ value: `@${fy}.Q${q}`, label: `${fy} Q${q}` });
        }
        populateSelect("pivot-time", timeOpts);
        if (timeOpts.some((o) => o.value === keepTime))
            timeSel.value = keepTime;
        const axisOpts = [
            { value: "Measures", label: "Measures (Line Items)" },
            { value: "Time.fiscal_quarter", label: "Time · Fiscal Quarter" },
            { value: "Time", label: "Time · Monthly" },
            { value: "Time.fiscal_year", label: "Time · Fiscal Year" },
        ];
        for (const d of dims) {
            if (!d.time && d.name !== "Account" && d.name !== "Entity") {
                axisOpts.push({ value: d.name, label: d.name });
            }
        }
        axisOpts.push({ value: "Version", label: "Version" });
        populateSelect("pivot-rows", axisOpts);
        populateSelect("pivot-cols", axisOpts);
        el("pivot-rows").value = "Measures";
        el("pivot-cols").value = "Time.fiscal_quarter";
        if (selectedFields.size === 0)
            applyPreset("pnl");
        else
            renderFieldList(el("field-search").value);
    }
    catch (err) {
        const badge = el("status-badge");
        badge.textContent = "Disconnected";
        badge.className = "badge err";
        showError(String(err));
    }
}
function startPolling() {
    if (pollTimer !== null)
        window.clearInterval(pollTimer);
    pollTimer = window.setInterval(async () => {
        try {
            const h = await client.head();
            if (batcher.invalidateIfSeqChanged(h.seq)) {
                currentSeq = h.seq;
                currentHash = h.model_hash;
                setText("meta-sub", `${currentModel} · seq ${h.seq} · ${(h.model_hash ?? "").slice(0, 8)}`);
            }
        }
        catch {
            // retry next tick
        }
    }, POLL_MS);
}
async function lookupActiveCellKey() {
    if (typeof Excel === "undefined")
        return null;
    try {
        return await Excel.run(async (ctx) => {
            const sheet = ctx.workbook.worksheets.getActiveWorksheet();
            const active = ctx.workbook.getSelectedRange();
            sheet.load("name");
            active.load(["rowIndex", "columnIndex"]);
            const keysSheet = ctx.workbook.worksheets.getItemOrNullObject("_ftern_keys");
            await ctx.sync();
            if (keysSheet.isNullObject)
                return null;
            const used = keysSheet.getUsedRangeOrNullObject();
            await ctx.sync();
            if (used.isNullObject)
                return null;
            used.load("values");
            await ctx.sync();
            const targetAddr = `${sheet.name}!R${active.rowIndex + 1}C${active.columnIndex + 1}`;
            // Exact sheet and cell only: a cell at the same position on another sheet's grid is a
            // different value.
            for (const row of used.values) {
                if (row[0] === targetAddr) {
                    const parsed = JSON.parse(row[3] || "{}");
                    const cell = {};
                    for (const [k, v] of Object.entries(parsed)) {
                        if (k !== "version" && k !== row[1] && !String(v).includes(" ")) {
                            cell[k.split(".")[0]] = String(v);
                        }
                    }
                    return { measure: row[1], version: row[2], cell };
                }
            }
            return null;
        });
    }
    catch {
        return null;
    }
}
function wireEvents() {
    // Tab switching
    document.querySelectorAll(".tab").forEach((btn) => {
        btn.addEventListener("click", () => {
            const target = btn.dataset.tab;
            document.querySelectorAll(".tab").forEach((b) => b.classList.toggle("active", b === btn));
            document.querySelectorAll(".tab-panel").forEach((p) => p.classList.toggle("hidden", p.id !== `tab-${target}`));
        });
    });
    el("token-apply").addEventListener("click", () => {
        client.setToken(el("token-input").value);
        el("token-input").value = "";
        void refreshStatus();
    });
    // Tab 1: Statements
    el("btn-stmt-is").addEventListener("click", () => { void insertStatement("is"); });
    el("btn-stmt-bs").addEventListener("click", () => { void insertStatement("bs"); });
    el("btn-stmt-cf").addEventListener("click", () => { void insertStatement("cf"); });
    el("btn-stmt-pack").addEventListener("click", async () => {
        try {
            await insertStatement("is");
            await insertStatement("bs");
            await insertStatement("cf");
            await refreshAll();
            showOk("Inserted full 3-Statement Board Pack (P&L, Balance Sheet, Cash Flow + stamp).");
        }
        catch (err) {
            showError(String(err));
        }
    });
    // Tab 2: Pivot Builder
    el("field-search").addEventListener("input", () => {
        renderFieldList(el("field-search").value);
    });
    document.querySelectorAll(".chip[data-preset]").forEach((btn) => {
        btn.addEventListener("click", () => applyPreset(btn.dataset.preset));
    });
    el("btn-insert-pivot").addEventListener("click", () => {
        el("pivot-note").classList.add("hidden");
        void insertPivotGrid(false);
    });
    el("btn-insert-table").addEventListener("click", () => {
        el("pivot-note").classList.remove("hidden");
        void insertPivotGrid(true);
    });
    // Tab 3: Plan Writeback
    const updatePendingUi = () => setText("pending-summary", `${queue.size()} pending edit(s)`);
    const syncWriteModeUi = () => {
        const isBreakback = el("write-mode").value === "breakback";
        el("write-input-wrap").classList.toggle("hidden", isBreakback);
        el("write-target-wrap").classList.toggle("hidden", !isBreakback);
        el("write-via-wrap").classList.toggle("hidden", !isBreakback);
    };
    el("write-mode").addEventListener("change", syncWriteModeUi);
    syncWriteModeUi();
    el("btn-stage-edit").addEventListener("click", () => {
        try {
            const version = el("write-version").value;
            const mode = el("write-mode").value;
            const input = mode === "breakback"
                ? el("write-target").value
                : el("write-input").value;
            const cell = parseCoords(el("write-cell").value);
            const rawVal = el("write-value").value;
            const edit = { version, input, cell, mode };
            if (mode === "breakback") {
                edit.via = el("write-via").value;
            }
            if (mode !== "clear")
                edit.value = numberToDecimalString(rawVal);
            queue.upsert(edit);
            updatePendingUi();
            showError(null);
        }
        catch (err) {
            showError(String(err));
        }
    });
    el("btn-preview-batch").addEventListener("click", async () => {
        const reason = el("write-reason").value.trim() || undefined;
        const r = await queue.preview(client, reason);
        setText("write-output", JSON.stringify(r, null, 2));
    });
    const doCommit = async () => {
        const reason = el("write-reason").value.trim() || undefined;
        const r = await queue.commit(client, currentSeq, reason);
        if (!r.ok && r.error?.code === "FTERN_CONFLICT") {
            el("conflict-banner").classList.remove("hidden");
            setText("conflict-text", `${r.error.message}. Refresh to replay edits.`);
        }
        else {
            el("conflict-banner").classList.add("hidden");
            if (r.ok) {
                updatePendingUi();
                await refreshStatus();
            }
        }
        setText("write-output", JSON.stringify(r, null, 2));
    };
    el("btn-commit-batch").addEventListener("click", () => { void doCommit(); });
    el("btn-conflict-replay").addEventListener("click", async () => {
        await refreshStatus();
        el("conflict-banner").classList.add("hidden");
        await doCommit();
    });
    el("btn-clear-batch").addEventListener("click", () => {
        queue.clear();
        updatePendingUi();
        el("conflict-banner").classList.add("hidden");
        setText("write-output", "");
    });
    el("btn-stage-active").addEventListener("click", async () => {
        try {
            if (typeof Excel === "undefined" || !Excel.run) {
                showError("Excel runtime is required to stage worksheet cells.");
                return;
            }
            const edits = await Excel.run(async (ctx) => {
                const sheet = ctx.workbook.worksheets.getActiveWorksheet();
                const sel = ctx.workbook.getSelectedRange();
                sheet.load("name");
                sel.load(["rowIndex", "columnIndex", "values"]);
                const keysSheet = ctx.workbook.worksheets.getItemOrNullObject("_ftern_keys");
                await ctx.sync();
                if (keysSheet.isNullObject)
                    return [];
                const used = keysSheet.getUsedRangeOrNullObject();
                await ctx.sync();
                if (used.isNullObject)
                    return [];
                used.load("values");
                await ctx.sync();
                return extractEditsFromSelection(sheet.name, sel.rowIndex, sel.columnIndex, sel.values, used.values);
            });
            if (edits.length === 0) {
                showError("No keyed numeric cells found in the current selection.");
                return;
            }
            for (const e of edits)
                queue.upsert(e);
            updatePendingUi();
            showOk(`Staged ${edits.length} cell edit(s) from selection.`);
        }
        catch (err) {
            showError(String(err));
        }
    });
    let autoStageHandler = null;
    let autoStageSheetName = null;
    const detachAutoStage = async () => {
        if (!autoStageHandler || typeof Excel === "undefined" || !Excel.run)
            return;
        try {
            await Excel.run(async (ctx) => {
                autoStageHandler.remove();
                await ctx.sync();
            });
        }
        catch {
            // ignore if worksheet was closed
        }
        autoStageHandler = null;
        autoStageSheetName = null;
    };
    el("chk-auto-stage").addEventListener("change", async () => {
        const enabled = el("chk-auto-stage").checked;
        if (!enabled) {
            await detachAutoStage();
            showOk("Auto-staging disabled.");
            return;
        }
        if (typeof Excel === "undefined" || !Excel.run) {
            el("chk-auto-stage").checked = false;
            showError("Excel runtime is required for live auto-staging.");
            return;
        }
        try {
            await detachAutoStage();
            await Excel.run(async (ctx) => {
                const sheet = ctx.workbook.worksheets.getActiveWorksheet();
                sheet.load("name");
                await ctx.sync();
                autoStageSheetName = sheet.name;
                autoStageHandler = sheet.onChanged.add(async (event) => {
                    if (event.source !== "Local")
                        return;
                    try {
                        const edits = await Excel.run(async (ictx) => {
                            const ws = ictx.workbook.worksheets.getItem(autoStageSheetName);
                            const rng = ws.getRange(event.address);
                            rng.load(["rowIndex", "columnIndex", "values"]);
                            const ks = ictx.workbook.worksheets.getItemOrNullObject("_ftern_keys");
                            await ictx.sync();
                            if (ks.isNullObject)
                                return [];
                            const used = ks.getUsedRangeOrNullObject();
                            await ictx.sync();
                            if (used.isNullObject)
                                return [];
                            used.load("values");
                            await ictx.sync();
                            return extractEditsFromSelection(autoStageSheetName, rng.rowIndex, rng.columnIndex, rng.values, used.values);
                        });
                        if (edits.length > 0) {
                            for (const e of edits)
                                queue.upsert(e);
                            updatePendingUi();
                            showOk(`Auto-staged ${edits.length} edit(s) (${queue.size()} pending).`);
                        }
                    }
                    catch {
                        // ignore transient edit errors
                    }
                });
                await ctx.sync();
            });
            showOk(`Auto-staging active on "${autoStageSheetName}". Type directly into keyed grid cells.`);
        }
        catch (err) {
            el("chk-auto-stage").checked = false;
            showError(String(err));
        }
    });
    el("btn-ver-create").addEventListener("click", async () => {
        try {
            const name = el("ver-new-name").value.trim();
            if (!name) {
                showError("Enter a scenario/version name (e.g. Downside).");
                return;
            }
            const kind = el("ver-new-kind").value;
            const parent = el("ver-new-parent").value || undefined;
            const args = { action: "create", name, kind };
            if (parent)
                args.parent = parent;
            const r = await client.call("version", args);
            if (!r.ok) {
                showError(`${r.error?.code}: ${r.error?.message}`);
                return;
            }
            el("ver-new-name").value = "";
            await refreshStatus();
            showOk(`Created ${kind} version "${name}"${parent ? ` inheriting from ${parent}` : ""}.`);
        }
        catch (err) {
            showError(String(err));
        }
    });
    el("btn-ver-lock").addEventListener("click", async () => {
        try {
            const name = el("ver-lock-name").value;
            if (!name)
                return;
            const r = await client.call("version", { action: "lock", name });
            if (!r.ok) {
                showError(`${r.error?.code}: ${r.error?.message}`);
                return;
            }
            await refreshStatus();
            showOk(`Locked version "${name}".`);
        }
        catch (err) {
            showError(String(err));
        }
    });
    const doHold = async (held) => {
        try {
            const activeKey = await lookupActiveCellKey();
            const version = activeKey?.version || el("write-version").value;
            const input = activeKey?.measure || el("write-input").value;
            const cell = activeKey?.cell && Object.keys(activeKey.cell).length > 0
                ? activeKey.cell
                : parseCoords(el("write-cell").value);
            const r = await client.call("hold", { version, input, cell, held });
            setText("write-output", JSON.stringify(r, null, 2));
            if (r.ok)
                showOk(`${held ? "Held" : "Released"} ${input} in ${version}.`);
            else
                showError(`${r.error?.code}: ${r.error?.message}`);
        }
        catch (err) {
            showError(String(err));
        }
    };
    el("btn-hold-cell").addEventListener("click", () => { void doHold(true); });
    el("btn-release-hold").addEventListener("click", () => { void doHold(false); });
    // Tab 4: Analyze (Sensitivity, Diff & Health Review)
    el("btn-run-sens").addEventListener("click", async () => {
        try {
            showError(null);
            const measure = el("sens-measure").value;
            const version = el("sens-version").value;
            const kind = el("sens-kind").value;
            const d1 = el("sens-driver1").value;
            const d2 = el("sens-driver2").value;
            const steps = el("sens-steps").value
                .split(",")
                .map((s) => s.trim())
                .filter((s) => s.length > 0);
            if (steps.length === 0) {
                showError("Enter at least one step (e.g. -10%, 0%, 10%).");
                return;
            }
            const drivers = [];
            if (kind === "tornado") {
                const lo = steps[0];
                const hi = steps[steps.length - 1];
                drivers.push({ input: d1, mode: "adjust", low: lo, high: hi });
                if (d2 && d2 !== d1)
                    drivers.push({ input: d2, mode: "adjust", low: lo, high: hi });
            }
            else {
                drivers.push({ input: d1, mode: "adjust", values: steps });
                if (d2 && d2 !== d1)
                    drivers.push({ input: d2, mode: "adjust", values: steps });
            }
            const reply = await client.call("run", {
                operator: "sensitivity_v1",
                args: { measure, version, kind, drivers },
            });
            if (!reply.ok) {
                showError(`${reply.error?.code}: ${reply.error?.message}`);
                return;
            }
            const mat = sensitivityResultToMatrix(reply, kind);
            await writeMatrixToSheet({
                sheetName: kind === "tornado" ? "Tornado" : "Sensitivity",
                title: `${currentModel} — ${mat.title} (${measure}, ${version})`,
                headers: mat.headers,
                rows: mat.rows,
                rowKinds: mat.rows.map((_, i) => (i === mat.baseRow ? "subtotal" : "normal")),
                footnote: `ftern sensitivity_v1 · identity_ok · model ${currentHash?.slice(0, 12) ?? ""} · seq ${currentSeq}`,
                keyRows: [],
            });
            showOk(`Inserted ${mat.title}.`);
        }
        catch (err) {
            showError(String(err));
        }
    });
    el("btn-run-diff").addEventListener("click", async () => {
        try {
            showError(null);
            const left = el("diff-left").value;
            const right = el("diff-right").value;
            const asRecordedRight = el("diff-as-recorded").value.trim() || undefined;
            const reply = await client.call("diff", {
                left,
                right,
                as_recorded_right: asRecordedRight,
                limit: 100,
            });
            if (!reply.ok) {
                showError(`${reply.error?.code}: ${reply.error?.message}`);
                return;
            }
            const tables = diffResultToTables(reply);
            const rows = [
                ...tables.summaryRows.map(([k, v]) => [k, v, "", "", ""]),
                ["", "", "", "", ""],
                tables.impactHeaders.concat([""]),
                ...tables.impactRows.map((r) => [...r, ""]),
                ["", "", "", "", ""],
                tables.inputHeaders,
                ...tables.inputRows,
            ];
            const kinds = rows.map((_, i) => i === tables.summaryRows.length + 1 || i === tables.summaryRows.length + 3 + tables.impactRows.length
                ? "subtotal"
                : "normal");
            await writeMatrixToSheet({
                sheetName: "Scenario Diff",
                title: `${currentModel} — Diff: ${left} vs ${right}${asRecordedRight ? ` (${asRecordedRight})` : ""}`,
                headers: ["Item", "Cell / Left", "Left / Right", "Right / Delta", "Delta"],
                rows,
                rowKinds: kinds,
                footnote: `ftern diff (delta = left - right) · model ${currentHash?.slice(0, 12) ?? ""} · seq ${currentSeq}`,
                keyRows: [],
            });
            showOk(`Inserted Scenario Diff (${tables.inputRows.length} input change(s), ${tables.impactRows.length} measure impact(s)).`);
        }
        catch (err) {
            showError(String(err));
        }
    });
    const executeReview = async (insertSheet) => {
        try {
            showError(null);
            const book = el("rev-book").value;
            const version = el("rev-version").value;
            const compare = el("rev-compare").value || undefined;
            const materiality = el("rev-materiality").value.trim() || undefined;
            const periodKeys = fiscalPeriods.map((p) => p.key);
            const from = periodKeys[0] ?? "2026-01";
            const to = periodKeys[periodKeys.length - 1] ?? "2026-12";
            const args = { book, from, to, version };
            if (compare)
                args.compare = compare;
            if (materiality)
                args.materiality = materiality;
            const reply = await client.call("run", { operator: "review_v1", args });
            if (!reply.ok) {
                showError(`${reply.error?.code}: ${reply.error?.message}`);
                return;
            }
            const rev = reviewResultToTable(reply);
            const statusLine = rev.clean
                ? `CLEAN: ${rev.checksPassed}/${rev.checksTotal} checks passed · ${rev.warnings} warn · ${rev.materialVariances} material variance(s)`
                : `ISSUES FOUND: ${rev.errors} error(s) · ${rev.warnings} warn · ${rev.checksPassed}/${rev.checksTotal} passed`;
            setText("review-output", [statusLine, "", ...rev.rows.map((r) => `[${r[0]}] ${r[1]}/${r[2]}: ${r[3]} — ${r[4]}`)].join("\n"));
            if (rev.clean)
                showOk(statusLine);
            else
                showError(statusLine);
            if (insertSheet) {
                await writeMatrixToSheet({
                    sheetName: "Close Review",
                    title: `${currentModel} — Close & Plan Health Review (${version})`,
                    headers: rev.headers,
                    rows: rev.rows,
                    rowKinds: rev.rows.map((r) => (r[0] === "error" ? "subtotal" : "normal")),
                    footnote: `ftern review_v1 · ${statusLine} · model ${currentHash?.slice(0, 12) ?? ""} · seq ${currentSeq}`,
                    keyRows: [],
                });
            }
        }
        catch (err) {
            showError(String(err));
        }
    };
    el("btn-run-review").addEventListener("click", () => { void executeReview(false); });
    el("btn-insert-review").addEventListener("click", () => { void executeReview(true); });
    // Tab 5: Inspect, Explain, Charts & Pack
    el("btn-explain").addEventListener("click", async () => {
        const container = el("explain-tree");
        try {
            const activeKey = await lookupActiveCellKey();
            const version = activeKey?.version || el("write-version").value;
            const measure = activeKey?.measure || el("write-input").value;
            const cell = activeKey?.cell && Object.keys(activeKey.cell).length > 0
                ? activeKey.cell
                : parseCoords(el("write-cell").value);
            const r = await client.explain(measure, version, cell, 3);
            if (r.ok && r.tree) {
                renderExplainTreeDom(container, r.tree);
                showError(null);
            }
            else {
                container.replaceChildren();
                showError(`${r.error?.code ?? "FTERN_ERR"}: ${r.error?.message ?? "Explain failed"}`);
            }
        }
        catch (err) {
            container.replaceChildren();
            showError(String(err));
        }
    });
    el("btn-insert-chart").addEventListener("click", async () => {
        try {
            if (typeof Excel === "undefined" || !Excel.run) {
                showError("Excel runtime is required to insert charts.");
                return;
            }
            const chartType = el("chart-type").value;
            const customTitle = el("chart-title").value.trim();
            await Excel.run(async (ctx) => {
                const sheet = ctx.workbook.worksheets.getActiveWorksheet();
                const sel = ctx.workbook.getSelectedRange();
                const used = sheet.getUsedRangeOrNullObject();
                sheet.load("name");
                sel.load(["rowCount", "columnCount"]);
                await ctx.sync();
                let dataRange = sel;
                if (sel.rowCount <= 1 && sel.columnCount <= 1) {
                    if (used.isNullObject)
                        throw new Error("No data range on active sheet to chart.");
                    used.load(["rowCount", "columnCount"]);
                    await ctx.sync();
                    // Skip title/subtitle (rows 0-1) and footnote (last row) on standard ftern sheets.
                    const startRow = used.rowCount > 4 ? 2 : 0;
                    const rows = Math.max(2, used.rowCount - startRow - (used.rowCount > 4 ? 1 : 0));
                    dataRange = sheet.getRangeByIndexes(startRow, 0, rows, used.columnCount);
                }
                const chart = sheet.charts.add(chartType, dataRange, Excel.ChartSeriesBy.auto);
                chart.title.text = customTitle || `${sheet.name} — ftern`;
                chart.legend.position = Excel.ChartLegendPosition.bottom;
                chart.width = 480;
                chart.height = 280;
                chart.top = 20;
                chart.left = 480;
                await ctx.sync();
            });
            showOk(`Inserted ${chartType} chart.`);
        }
        catch (err) {
            showError(String(err));
        }
    });
    el("btn-drill").addEventListener("click", async () => {
        const activeKey = await lookupActiveCellKey();
        if (!activeKey) {
            showError("Select a value cell inside an ftern Pivot Grid to drill down.");
            return;
        }
        selectedFields.clear();
        selectedFields.add(activeKey.measure);
        el("pivot-rows").value = "Measures";
        el("pivot-cols").value = "Time";
        await insertPivotGrid(false);
    });
    el("btn-refresh-all").addEventListener("click", () => { void refreshAll(); });
    el("btn-adv-run").addEventListener("click", () => {
        const q = el("adv-query").value;
        void insertPivotGrid(false, q);
    });
}
let booted = false;
function boot() {
    if (booted)
        return;
    booted = true;
    wireEvents();
    void refreshStatus();
    startPolling();
}
if (typeof document !== "undefined") {
    if (document.readyState === "loading")
        document.addEventListener("DOMContentLoaded", boot);
    else
        boot();
}
if (typeof Office !== "undefined" && Office.onReady) {
    Office.onReady(() => boot());
}

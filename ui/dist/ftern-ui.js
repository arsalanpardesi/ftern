// ftern-ui.js — generated from ui/src/*.ts (zero runtime dependencies)

// --- decimal.js ---
const TEN = 10n;
function pow10(n) {
    return TEN ** BigInt(n);
}
export function parseDecimal(text) {
    const s = text.trim();
    if (!s)
        return null;
    const m = /^([+-])?(\d+)(?:\.(\d+))?$/.exec(s);
    if (!m)
        return null;
    const neg = m[1] === "-";
    const intPart = m[2];
    const fracPart = m[3] ?? "";
    const digits = intPart + fracPart;
    let coef = BigInt(digits);
    if (neg && coef !== 0n)
        coef = -coef;
    return { coef, scale: fracPart.length };
}
export function parseAmount(value) {
    if (value === null || value === undefined) {
        return { dec: null, unit: "", raw: "", blank: true };
    }
    const raw = String(value).trim();
    if (raw === "") {
        return { dec: null, unit: "", raw: "", blank: true };
    }
    const pct = /^([+-]?\d+(?:\.\d+)?)%$/.exec(raw);
    if (pct) {
        const dec = parseDecimal(pct[1]);
        return { dec, unit: "%", raw, blank: false };
    }
    const spaceIdx = raw.indexOf(" ");
    if (spaceIdx > 0) {
        const numPart = raw.slice(0, spaceIdx);
        const unitPart = raw.slice(spaceIdx + 1).trim();
        const dec = parseDecimal(numPart);
        if (dec !== null) {
            return { dec, unit: unitPart, raw, blank: false };
        }
    }
    const dec = parseDecimal(raw);
    return { dec, unit: "", raw, blank: false };
}
function align(a, b) {
    if (a.scale === b.scale)
        return [a.coef, b.coef, a.scale];
    if (a.scale < b.scale) {
        return [a.coef * pow10(b.scale - a.scale), b.coef, b.scale];
    }
    return [a.coef, b.coef * pow10(a.scale - b.scale), a.scale];
}
export function compareDecimal(a, b) {
    const [ac, bc] = align(a, b);
    if (ac < bc)
        return -1;
    if (ac > bc)
        return 1;
    return 0;
}
export function compareAmounts(a, b) {
    const pa = parseAmount(a);
    const pb = parseAmount(b);
    if (pa.blank && pb.blank)
        return 0;
    if (pa.blank)
        return 1;
    if (pb.blank)
        return -1;
    if (pa.dec && pb.dec)
        return compareDecimal(pa.dec, pb.dec);
    return pa.raw.localeCompare(pb.raw);
}
export function addDecimal(a, b) {
    const [ac, bc, scale] = align(a, b);
    return { coef: ac + bc, scale };
}
export function subDecimal(a, b) {
    const [ac, bc, scale] = align(a, b);
    return { coef: ac - bc, scale };
}
export function roundHalfEven(d, targetScale) {
    if (targetScale < 0)
        targetScale = 0;
    if (d.scale === targetScale)
        return d;
    if (d.scale < targetScale) {
        return { coef: d.coef * pow10(targetScale - d.scale), scale: targetScale };
    }
    const diff = d.scale - targetScale;
    const divisor = pow10(diff);
    const neg = d.coef < 0n;
    const abs = neg ? -d.coef : d.coef;
    const q = abs / divisor;
    const r = abs % divisor;
    const half = divisor / 2n;
    let rounded = q;
    if (r > half || (r === half && q % 2n === 1n)) {
        rounded = q + 1n;
    }
    return { coef: neg && rounded !== 0n ? -rounded : rounded, scale: targetScale };
}
export function scaleShift(mode) {
    switch (mode) {
        case "thousands":
            return 3;
        case "millions":
            return 6;
        case "billions":
            return 9;
        default:
            return 0;
    }
}
export function scaleHeaderLabel(unit, mode) {
    if (!mode || mode === "units")
        return unit;
    return unit ? `${unit} ${mode}` : mode;
}
export function scaleDecimal(d, mode, decimals) {
    const shift = scaleShift(mode);
    const shifted = { coef: d.coef, scale: d.scale + shift };
    if (decimals !== undefined) {
        return roundHalfEven(shifted, decimals);
    }
    if (shift === 0) {
        return shifted;
    }
    const target = Math.max(1, d.scale);
    return roundHalfEven(shifted, target);
}
export function decimalToString(d) {
    const neg = d.coef < 0n;
    const abs = neg ? -d.coef : d.coef;
    const s = abs.toString();
    let out;
    if (d.scale === 0) {
        out = s;
    }
    else if (s.length <= d.scale) {
        out = "0." + "0".repeat(d.scale - s.length) + s;
    }
    else {
        const split = s.length - d.scale;
        out = s.slice(0, split) + "." + s.slice(split);
    }
    return neg ? "-" + out : out;
}
function groupDigits(intDigits) {
    let out = "";
    let count = 0;
    for (let i = intDigits.length - 1; i >= 0; i--) {
        if (count > 0 && count % 3 === 0)
            out = "," + out;
        out = intDigits[i] + out;
        count++;
    }
    return out;
}
export function formatDecimal(d, opts = {}) {
    const scaled = scaleDecimal(d, opts.scale ?? "units", opts.decimals);
    const neg = scaled.coef < 0n;
    const abs = { coef: neg ? -scaled.coef : scaled.coef, scale: scaled.scale };
    const raw = decimalToString(abs);
    const dot = raw.indexOf(".");
    const intPart = dot >= 0 ? raw.slice(0, dot) : raw;
    const fracPart = dot >= 0 ? raw.slice(dot) : "";
    const grouped = groupDigits(intPart) + fracPart;
    if (!neg)
        return grouped;
    return (opts.signStyle ?? "minus") === "parens" ? `(${grouped})` : `-${grouped}`;
}
export function formatAmount(value, opts = {}) {
    const parsed = parseAmount(value);
    if (parsed.blank)
        return "";
    if (!parsed.dec)
        return parsed.raw;
    const formatted = formatDecimal(parsed.dec, opts);
    const includeUnit = opts.includeUnit ?? true;
    if (!includeUnit || !parsed.unit)
        return formatted;
    if (parsed.unit === "%")
        return `${formatted}%`;
    return `${formatted} ${parsed.unit}`;
}
export function checkTie(parts, expectedTotal) {
    const exp = parseAmount(expectedTotal);
    if (exp.blank || !exp.dec) {
        return { ok: false, sum: "", expected: exp.raw, diff: "", unit: exp.unit };
    }
    let acc = { coef: 0n, scale: exp.dec.scale };
    for (const p of parts) {
        const pa = parseAmount(p);
        if (pa.blank)
            continue;
        if (!pa.dec) {
            return { ok: false, sum: decimalToString(acc), expected: exp.raw, diff: "NaN", unit: exp.unit };
        }
        if (exp.unit && pa.unit && pa.unit !== exp.unit) {
            return { ok: false, sum: decimalToString(acc), expected: exp.raw, diff: "UNIT_MISMATCH", unit: exp.unit };
        }
        acc = addDecimal(acc, pa.dec);
    }
    const diff = subDecimal(acc, exp.dec);
    const ok = diff.coef === 0n;
    return {
        ok,
        sum: decimalToString(acc),
        expected: decimalToString(exp.dec),
        diff: decimalToString(diff),
        unit: exp.unit,
    };
}
export function toGeometryNumber(value) {
    const parsed = parseAmount(value);
    if (!parsed.dec)
        return 0;
    return Number(decimalToString(parsed.dec));
}

// --- connections.js ---
export function serveConnection(baseUrlOrOpts = "", tokenArg) {
    const opts = typeof baseUrlOrOpts === "string"
        ? { baseUrl: baseUrlOrOpts, token: tokenArg }
        : baseUrlOrOpts;
    const base = (opts.baseUrl ?? "").replace(/\/+$/, "");
    let token = opts.token ?? "";
    const doFetch = opts.fetchImpl ?? globalThis.fetch.bind(globalThis);
    const conn = {
        setToken(t) {
            token = t;
        },
        async call(verb, args = {}) {
            const headers = {
                "Content-Type": "application/json",
            };
            if (token) {
                headers["Authorization"] = `Bearer ${token}`;
            }
            try {
                const res = await doFetch(`${base}/call/${encodeURIComponent(verb)}`, {
                    method: "POST",
                    headers,
                    body: JSON.stringify(args ?? {}),
                });
                const data = (await res.json());
                return data;
            }
            catch (err) {
                return {
                    ok: false,
                    verb,
                    error: {
                        code: "FTERN_IO",
                        message: err instanceof Error ? err.message : String(err),
                        fix: "Check that `ftern serve` is running and reachable.",
                    },
                };
            }
        },
    };
    return conn;
}
export function wasmConnection(model) {
    let seq = 0;
    return {
        async call(verb, args = {}) {
            try {
                switch (verb) {
                    case "head":
                        return {
                            ok: true,
                            verb,
                            seq,
                            model_hash: "wasm-memory",
                            at: new Date().toISOString(),
                        };
                    case "tools":
                        return {
                            ok: true,
                            verb,
                            verbs: [
                                { name: "orient", writes: false },
                                { name: "query", writes: false },
                                { name: "explain", writes: false },
                                { name: "run", writes: false },
                                { name: "write", writes: true },
                                { name: "head", writes: false },
                                { name: "view_check", writes: false },
                                { name: "tools", writes: false },
                            ],
                        };
                    case "orient": {
                        const raw = model.orient ? model.orient() : model.info ? model.info() : "{}";
                        return { ok: true, verb, ...JSON.parse(raw) };
                    }
                    case "query": {
                        const q = String(args.query ?? "");
                        const versions = Array.isArray(args.versions) ? JSON.stringify(args.versions) : "[]";
                        const raw = JSON.parse(model.query(q, versions));
                        const rows = Array.isArray(raw.rows) ? raw.rows : [];
                        return {
                            ok: true,
                            verb,
                            summary: { rows: rows.length, versions: args.versions ?? [] },
                            detail: {
                                columns: raw.columns ?? [],
                                dims: raw.dims ?? [],
                                first_page: rows,
                                rows: rows.length,
                            },
                            cite: { query: q, model_hash: "wasm-memory", as_recorded: null },
                        };
                    }
                    case "explain": {
                        if (!model.explain) {
                            return {
                                ok: false,
                                verb,
                                error: { code: "FTERN_GUARD", message: "explain is not available on this WASM build" },
                            };
                        }
                        const raw = JSON.parse(model.explain(String(args.measure ?? ""), String(args.version ?? ""), JSON.stringify(args.cell ?? {}), typeof args.depth === "number" ? args.depth : 2));
                        return { ok: true, verb, summary: { value: raw.value, version: args.version }, tree: raw };
                    }
                    case "write": {
                        if (!model.write) {
                            return {
                                ok: false,
                                verb,
                                error: { code: "FTERN_GUARD", message: "write is not available on this WASM build" },
                            };
                        }
                        if (typeof args.if_seq === "number" && args.if_seq !== seq) {
                            return {
                                ok: false,
                                verb,
                                error: {
                                    code: "FTERN_CONFLICT",
                                    message: `workspace changed (expected seq ${args.if_seq}, current ${seq})`,
                                    fix: "Refresh the grid and replay pending edits.",
                                },
                            };
                        }
                        const cells = Array.isArray(args.cells) ? args.cells : [args];
                        const changes = [];
                        let committed = false;
                        let preview = [];
                        for (const c of cells) {
                            const merged = { ...args, ...c };
                            delete merged.cells;
                            const out = JSON.parse(model.write(JSON.stringify(merged)));
                            if (Array.isArray(out.changes))
                                changes.push(...out.changes);
                            if (out.committed)
                                committed = true;
                            if (Array.isArray(out.preview))
                                preview = out.preview;
                        }
                        if (committed)
                            seq += 1;
                        return {
                            ok: true,
                            verb,
                            summary: { changed_cells: changes.length, committed, seq },
                            changes,
                            preview,
                        };
                    }
                    case "run": {
                        const op = String(args.operator ?? "");
                        const opArgs = JSON.stringify(args.args ?? {});
                        let rawStr;
                        if (op === "variance_explain_v1" && model.variance) {
                            rawStr = model.variance(opArgs);
                        }
                        else if (op === "pvm_v1" && model.pvm) {
                            rawStr = model.pvm(opArgs);
                        }
                        else if (op === "rolling_forecast_v1" && model.rollingForecast) {
                            rawStr = model.rollingForecast(opArgs);
                        }
                        else {
                            return {
                                ok: false,
                                verb,
                                error: {
                                    code: "FTERN_GUARD",
                                    message: `operator ${op} requires a native ftern server (not available in browser WASM)`,
                                    fix: "Connect via serveConnection() for ledger and statement operators.",
                                },
                            };
                        }
                        const parsed = JSON.parse(rawStr);
                        return {
                            ok: true,
                            verb,
                            summary: {
                                rule: parsed.rule ?? op,
                                identity_ok: parsed.identity_ok ?? true,
                                status: parsed.status ?? "ok",
                                ...(parsed.summary ?? {}),
                            },
                            detail: {
                                columns: parsed.columns ?? [],
                                first_page: parsed.rows ?? [],
                                rows: Array.isArray(parsed.rows) ? parsed.rows.length : 0,
                            },
                            cite: { run_id: `wasm_${++seq}`, model_hash: "wasm-memory" },
                        };
                    }
                    case "view_check": {
                        const spec = args.spec;
                        if (!spec || spec.ftern_view !== "1" || !spec.components || !spec.layout) {
                            return {
                                ok: true,
                                verb,
                                summary: { valid: false, errors: 1, warnings: 0 },
                                diagnostics: [
                                    {
                                        severity: "error",
                                        code: "FTERN_TYPE",
                                        path: "$",
                                        message: "view spec must include ftern_view: \"1\", title, layout, and components",
                                    },
                                ],
                                resolved: {},
                            };
                        }
                        const comps = spec.components;
                        const resolved = {};
                        for (const [id, c] of Object.entries(comps)) {
                            const bind = c.bind ?? { verb: "head", args: {} };
                            resolved[id] = { type: c.type, verb: bind.verb, args: bind.args ?? {} };
                        }
                        return {
                            ok: true,
                            verb,
                            summary: { valid: true, errors: 0, warnings: 0, components: Object.keys(comps).length },
                            diagnostics: [],
                            resolved,
                        };
                    }
                    default:
                        return {
                            ok: false,
                            verb,
                            error: {
                                code: "FTERN_NAME",
                                message: `verb ${verb} is not supported by wasmConnection`,
                                fix: "Use serveConnection() for full workspace verbs.",
                            },
                        };
                }
            }
            catch (err) {
                return {
                    ok: false,
                    verb,
                    error: {
                        code: "FTERN_INTERNAL",
                        message: err instanceof Error ? err.message : String(err),
                    },
                };
            }
        },
    };
}
export function mcpAppConnection(target = globalThis.parent, listenOn = globalThis) {
    let nextId = 1;
    const pending = new Map();
    const specListeners = new Set();
    const onMessage = (ev) => {
        const me = ev;
        const msg = me.data;
        if (!msg || typeof msg !== "object" || msg.jsonrpc !== "2.0")
            return;
        if ((msg.method === "ui/notifications/tool-result" || msg.method === "ui/notifications/tool-input") &&
            msg.params &&
            typeof msg.params === "object") {
            const p = msg.params;
            const sc = p.structuredContent;
            const spec = (sc?.spec ?? p.spec ?? p.arguments?.spec);
            if (spec && typeof spec === "object") {
                for (const cb of specListeners)
                    cb(spec);
            }
            return;
        }
        if (typeof msg.id === "number" && pending.has(msg.id)) {
            const resolve = pending.get(msg.id);
            pending.delete(msg.id);
            if (msg.error) {
                resolve({
                    ok: false,
                    error: {
                        code: "FTERN_GUARD",
                        message: String(msg.error.message ?? "MCP host refused tool call"),
                    },
                });
                return;
            }
            const res = msg.result;
            if (res && typeof res.structuredContent === "object" && res.structuredContent !== null) {
                resolve(res.structuredContent);
                return;
            }
            const text = res && Array.isArray(res.content) && res.content[0] && typeof res.content[0].text === "string"
                ? res.content[0].text
                : "";
            if (text) {
                try {
                    resolve(JSON.parse(text));
                    return;
                }
                catch {
                }
            }
            resolve({ ok: !res?.isError, ...(res ?? {}) });
        }
    };
    listenOn.addEventListener("message", onMessage);
    try {
        target.postMessage({
            jsonrpc: "2.0",
            id: nextId++,
            method: "ui/initialize",
            params: {
                appInfo: { name: "ftern-view", version: "0.1.0" },
                appCapabilities: {},
                protocolVersion: "2025-06-18",
            },
        }, "*");
    }
    catch {
    }
    return {
        async call(verb, args = {}) {
            const id = nextId++;
            return new Promise((resolve) => {
                const timer = setTimeout(() => {
                    if (pending.delete(id)) {
                        resolve({
                            ok: false,
                            verb,
                            error: { code: "FTERN_IO", message: `timed out waiting for MCP host response to ftern_${verb}` },
                        });
                    }
                }, 30_000);
                pending.set(id, (env) => {
                    clearTimeout(timer);
                    resolve(env);
                });
                target.postMessage({
                    jsonrpc: "2.0",
                    id,
                    method: "tools/call",
                    params: {
                        name: `ftern_${verb}`,
                        arguments: args ?? {},
                    },
                }, "*");
            });
        },
        onViewSpec(cb) {
            specListeners.add(cb);
            return () => specListeners.delete(cb);
        },
    };
}

// --- dom.js ---
export function h(tag, attrs, ...children) {
    const el = document.createElement(tag);
    if (attrs) {
        for (const [k, v] of Object.entries(attrs)) {
            if (v === false || v === null || v === undefined)
                continue;
            if (v === true) {
                el.setAttribute(k, "");
            }
            else {
                el.setAttribute(k, String(v));
            }
        }
    }
    for (const child of children) {
        if (child === null || child === undefined)
            continue;
        if (typeof child === "string") {
            el.appendChild(document.createTextNode(child));
        }
        else {
            el.appendChild(child);
        }
    }
    return el;
}
export function svgEl(tag, attrs, ...children) {
    const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
    if (attrs) {
        for (const [k, v] of Object.entries(attrs)) {
            if (v === null || v === undefined)
                continue;
            el.setAttribute(k, String(v));
        }
    }
    for (const child of children) {
        if (child === null || child === undefined)
            continue;
        if (typeof child === "string") {
            el.appendChild(document.createTextNode(child));
        }
        else {
            el.appendChild(child);
        }
    }
    return el;
}
export function clearNode(node) {
    while (node.firstChild) {
        node.removeChild(node.firstChild);
    }
}
export function extractFailure(env) {
    if (!env)
        return null;
    if (!env.ok) {
        const code = env.error?.code ?? "FTERN_ERROR";
        const msg = env.error?.message ?? "Request failed";
        return {
            severity: "error",
            title: `Error: ${code}`,
            detail: msg,
            fix: env.error?.fix,
        };
    }
    const s = env.summary ?? {};
    const runId = (typeof env.cite?.run_id === "string" && env.cite.run_id) ||
        (typeof s.run_id === "string" && s.run_id) ||
        undefined;
    if (s.identity_ok === false) {
        return {
            severity: "error",
            title: "Identity failure",
            detail: `identity_ok is false (status: ${String(s.status ?? "break")})`,
            runId,
            fix: "Inspect lineage and underlying entries before relying on any figure below.",
        };
    }
    if (s.status === "break") {
        return {
            severity: "error",
            title: "Reconciliation break",
            detail: "Operator reported status = break.",
            runId,
            fix: "Inspect the break rows and lineage to resolve the discrepancy.",
        };
    }
    if (s.confidence_min !== undefined && s.confidence_min !== null) {
        const dec = parseDecimal(String(s.confidence_min));
        if (dec !== null) {
            const one = 10n ** BigInt(dec.scale);
            if (dec.coef < one) {
                return {
                    severity: "warning",
                    title: "Unverified source data",
                    detail: `confidence_min = ${String(s.confidence_min)} (< 1)`,
                    runId,
                    fix: "Use Explain / Lineage to locate unverified source documents.",
                };
            }
        }
    }
    return null;
}
export function renderFailureBanner(info) {
    const cls = info.severity === "error" ? "ftern-banner ftern-banner-error" : "ftern-banner ftern-banner-warn";
    const box = h("div", { class: cls, role: "alert" }, h("strong", {}, info.title), h("span", { class: "ftern-banner-sep" }, " — "), h("span", {}, info.detail));
    if (info.runId) {
        box.appendChild(h("div", { class: "ftern-banner-meta" }, `Run ID: ${info.runId}`));
    }
    if (info.fix) {
        box.appendChild(h("div", { class: "ftern-banner-fix" }, `Fix: ${info.fix}`));
    }
    return box;
}
export function formatCitation(value, cite, version) {
    const parts = [];
    if (cite?.run_id)
        parts.push(`run_id=${String(cite.run_id)}`);
    if (cite?.query)
        parts.push(`query=${String(cite.query)}`);
    if (version)
        parts.push(`version=${version}`);
    if (cite?.model_hash)
        parts.push(`model=${String(cite.model_hash).slice(0, 12)}`);
    if (cite?.as_recorded)
        parts.push(`as_recorded=${String(cite.as_recorded)}`);
    return parts.length > 0 ? `${value} [${parts.join("; ")}]` : value;
}
export async function copyText(text) {
    try {
        if (globalThis.navigator?.clipboard?.writeText) {
            await globalThis.navigator.clipboard.writeText(text);
            return true;
        }
    }
    catch {
    }
    return false;
}
export const COMPONENT_CSS = `
:host {
  display: block;
  font-family: var(--ftern-font, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif);
  font-size: var(--ftern-font-size, 13px);
  color: var(--ftern-text, #111827);
  background: var(--ftern-surface, #ffffff);
  box-sizing: border-box;
}
*, *::before, *::after { box-sizing: border-box; }
.ftern-card {
  border: 1px solid var(--ftern-border, #e5e7eb);
  border-radius: var(--ftern-radius, 8px);
  padding: 12px 14px;
  background: var(--ftern-surface, #ffffff);
}
.ftern-header {
  display: flex;
  justify-content: space-between;
  align-items: baseline;
  gap: 8px;
  margin-bottom: 8px;
  flex-wrap: wrap;
}
.ftern-title {
  font-weight: 600;
  font-size: 14px;
  margin: 0;
}
.ftern-subtitle, .ftern-meta {
  font-size: 11px;
  color: var(--ftern-muted, #6b7280);
}
.ftern-notes {
  font-size: 12px;
  color: var(--ftern-muted, #6b7280);
  margin: 0 0 8px 0;
}
.ftern-state {
  padding: 16px;
  text-align: center;
  color: var(--ftern-muted, #6b7280);
  font-size: 12px;
}
.ftern-banner {
  padding: 8px 10px;
  border-radius: 6px;
  margin-bottom: 10px;
  font-size: 12px;
  line-height: 1.4;
}
.ftern-banner-error {
  background: var(--ftern-error-bg, #fef2f2);
  border: 1px solid var(--ftern-error, #dc2626);
  color: var(--ftern-error, #991b1b);
}
.ftern-banner-warn {
  background: var(--ftern-warn-bg, #fffbeb);
  border: 1px solid var(--ftern-warn, #d97706);
  color: var(--ftern-warn-text, #92400e);
}
.ftern-banner-meta, .ftern-banner-fix {
  margin-top: 3px;
  font-size: 11px;
}
.ftern-table-wrap {
  overflow-x: auto;
  max-width: 100%;
}
table.ftern-table {
  width: 100%;
  border-collapse: collapse;
  font-variant-numeric: tabular-nums;
}
table.ftern-table th, table.ftern-table td {
  padding: 6px 8px;
  border-bottom: 1px solid var(--ftern-border, #e5e7eb);
  text-align: left;
  white-space: nowrap;
}
table.ftern-table th {
  font-weight: 600;
  font-size: 12px;
  background: var(--ftern-header-bg, #f9fafb);
  cursor: pointer;
  user-select: none;
}
table.ftern-table td.num, table.ftern-table th.num {
  text-align: right;
}
table.ftern-table tr.subtotal td {
  font-weight: 600;
  background: var(--ftern-subtotal-bg, #f3f4f6);
  border-top: 1px solid var(--ftern-border-strong, #d1d5db);
}
table.ftern-table td.clickable {
  cursor: pointer;
}
table.ftern-table td.clickable:hover {
  background: var(--ftern-hover-bg, #eff6ff);
}
.ftern-blank {
  color: var(--ftern-muted, #9ca3af);
  font-style: italic;
}
.ftern-actual {
  border-bottom: 2px solid var(--ftern-actual, #1d4ed8);
}
.ftern-forecast {
  border-bottom: 2px dashed var(--ftern-forecast, #059669);
}
.ftern-badge {
  display: inline-block;
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.03em;
}
.ftern-badge-actual {
  background: var(--ftern-actual-bg, #dbeafe);
  color: var(--ftern-actual, #1e40af);
}
.ftern-badge-forecast {
  background: var(--ftern-forecast-bg, #d1fae5);
  color: var(--ftern-forecast, #065f46);
}
.ftern-badge-ok {
  background: #dcfce7;
  color: var(--ftern-positive, #166534);
}
.ftern-badge-fail {
  background: #fee2e2;
  color: var(--ftern-negative, #991b1b);
}
.ftern-badge-warn {
  background: #fef3c7;
  color: #92400e;
}
.ftern-positive { color: var(--ftern-positive, #15803d); }
.ftern-negative { color: var(--ftern-negative, #b91c1c); }
.ftern-kpi-val {
  font-size: 26px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  line-height: 1.2;
}
.ftern-kpi-sub {
  margin-top: 6px;
  display: flex;
  gap: 10px;
  align-items: center;
  font-size: 12px;
  color: var(--ftern-muted, #6b7280);
}
.ftern-btn {
  padding: 5px 10px;
  border-radius: 6px;
  border: 1px solid var(--ftern-border-strong, #d1d5db);
  background: var(--ftern-surface, #ffffff);
  color: var(--ftern-text, #111827);
  font-size: 12px;
  cursor: pointer;
}
.ftern-btn:hover:not(:disabled) {
  background: var(--ftern-hover-bg, #f3f4f6);
}
.ftern-btn-primary {
  background: var(--ftern-accent, #1d4ed8);
  border-color: var(--ftern-accent, #1d4ed8);
  color: #ffffff;
}
.ftern-btn-primary:hover:not(:disabled) {
  opacity: 0.92;
}
.ftern-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
.ftern-input {
  width: 100%;
  min-width: 80px;
  padding: 4px 6px;
  border: 1px solid var(--ftern-border-strong, #d1d5db);
  border-radius: 4px;
  font: inherit;
  font-variant-numeric: tabular-nums;
  text-align: right;
  background: var(--ftern-surface, #ffffff);
  color: var(--ftern-text, #111827);
}
.ftern-input-pending {
  border-color: var(--ftern-accent, #1d4ed8);
  background: var(--ftern-pending-bg, #eff6ff);
}
.ftern-input-held {
  background: var(--ftern-warn-bg, #fefce8);
}
.ftern-toolbar {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
  margin-top: 8px;
}
.ftern-select {
  padding: 4px 8px;
  border: 1px solid var(--ftern-border-strong, #d1d5db);
  border-radius: 5px;
  font: inherit;
  background: var(--ftern-surface, #ffffff);
  color: var(--ftern-text, #111827);
}
.ftern-tree-list {
  list-style: none;
  margin: 0;
  padding-left: 16px;
}
.ftern-tree-root {
  padding-left: 0;
}
.ftern-tree-item {
  padding: 4px 0;
  border-left: 1px solid var(--ftern-border, #e5e7eb);
  padding-left: 8px;
}
.ftern-stamp-bar {
  display: flex;
  gap: 12px;
  flex-wrap: wrap;
  font-size: 11px;
  color: var(--ftern-muted, #6b7280);
  padding: 6px 10px;
  background: var(--ftern-header-bg, #f9fafb);
  border: 1px solid var(--ftern-border, #e5e7eb);
  border-radius: 6px;
}
.ftern-view-params {
  display: flex;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 12px;
  padding: 10px 12px;
  background: var(--ftern-header-bg, #f9fafb);
  border: 1px solid var(--ftern-border, #e5e7eb);
  border-radius: 8px;
}
.ftern-view-row {
  display: grid;
  gap: 12px;
  margin-bottom: 12px;
}
.ftern-drawer {
  margin-top: 12px;
  padding: 10px;
  border: 1px solid var(--ftern-accent, #1d4ed8);
  border-radius: 8px;
  background: var(--ftern-surface, #ffffff);
}
.ftern-confirm {
  margin-top: 8px;
  padding: 8px 10px;
  border: 1px solid var(--ftern-accent, #1d4ed8);
  border-radius: 6px;
  background: var(--ftern-pending-bg, #eff6ff);
  font-size: 12px;
}
.ftern-chart-svg {
  width: 100%;
  height: auto;
  display: block;
}
.ftern-legend {
  display: flex;
  gap: 12px;
  font-size: 11px;
  color: var(--ftern-muted, #6b7280);
  margin-top: 4px;
}
.ftern-stamp-footer { margin-top: 6px; }
.ftern-audit-badge { margin-bottom: 8px; }
.ftern-picker-label { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; }
.ftern-view-title { font-size: 18px; }
.ftern-cols-1 { grid-template-columns: minmax(0, 1fr); }
.ftern-cols-2 { grid-template-columns: repeat(2, minmax(0, 1fr)); }
.ftern-cols-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
.ftern-cols-4 { grid-template-columns: repeat(4, minmax(0, 1fr)); }
`;
let sharedSheet = null;
export function attachStyles(shadow) {
    if (typeof CSSStyleSheet !== "undefined" && "adoptedStyleSheets" in shadow) {
        if (!sharedSheet) {
            sharedSheet = new CSSStyleSheet();
            sharedSheet.replaceSync(COMPONENT_CSS);
        }
        shadow.adoptedStyleSheets = [sharedSheet];
    }
}

// --- components.js ---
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
export const WRITE_VERBS = new Set(["write", "hold"]);
const BaseElement = (typeof HTMLElement !== "undefined" ? HTMLElement : class {
});
function makeAmountTd(rawValue, opts) {
    const parsed = parseAmount(rawValue);
    if (parsed.blank) {
        return h("td", { class: "num ftern-blank", "aria-label": "blank", title: "Blank (not zero)" }, "∅");
    }
    const formatted = opts.format === "percent" && parsed.unit === "" && parsed.dec
        ? formatAmount(`${rawValue}%`, { signStyle: opts.signStyle })
        : formatAmount(rawValue, { scale: opts.scale, signStyle: opts.signStyle });
    const td = h("td", {
        class: opts.onSelect ? "num clickable" : "num",
        title: `Exact: ${parsed.raw} (click to explain / shift-click to copy citation)`,
        tabindex: opts.onSelect ? "0" : null,
    }, formatted);
    if (opts.onSelect) {
        const trigger = (ev) => {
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
function isActualPeriod(periodKey, actualsThrough, periodOrder) {
    if (!actualsThrough || !periodKey)
        return false;
    if (periodOrder && periodOrder.length > 0) {
        const idx = periodOrder.indexOf(periodKey);
        const thr = periodOrder.indexOf(actualsThrough);
        if (idx >= 0 && thr >= 0)
            return idx <= thr;
    }
    return periodKey <= actualsThrough;
}
export class FternElement extends BaseElement {
    root;
    _connection = null;
    _binding = null;
    _title = "";
    _notes = "";
    _scale = "units";
    _signStyle = "minus";
    _actualsThrough = null;
    _periodOrder = [];
    _envelope = null;
    _loading = false;
    _refreshedAt = "";
    constructor() {
        super();
        this.root = this.attachShadow({ mode: "open" });
        attachStyles(this.root);
    }
    get connection() {
        return this._connection;
    }
    set connection(c) {
        this._connection = c;
        if (this._binding && c)
            void this.refresh();
    }
    get binding() {
        return this._binding;
    }
    set binding(b) {
        this._binding = b;
        if (b && this._connection)
            void this.refresh();
    }
    get heading() {
        return this._title || this.getAttribute("heading") || "";
    }
    set heading(t) {
        this._title = t;
        this.render();
    }
    get notes() {
        return this._notes;
    }
    set notes(n) {
        this._notes = n;
        this.render();
    }
    get scale() {
        return this._scale;
    }
    set scale(s) {
        this._scale = s;
        this.render();
    }
    get signStyle() {
        return this._signStyle;
    }
    set signStyle(s) {
        this._signStyle = s;
        this.render();
    }
    get actualsThrough() {
        return this._actualsThrough;
    }
    set actualsThrough(p) {
        this._actualsThrough = p;
        this.render();
    }
    get periodOrder() {
        return this._periodOrder;
    }
    set periodOrder(order) {
        this._periodOrder = order;
        this.render();
    }
    get data() {
        return this._envelope;
    }
    set data(env) {
        this._envelope = env;
        this._loading = false;
        this._refreshedAt = new Date().toISOString();
        this.render();
    }
    emit(name, detail) {
        this.dispatchEvent(new CustomEvent(name, { detail, bubbles: true, composed: true }));
    }
    async refresh() {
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
    renderShell(subtitle) {
        clearNode(this.root);
        const card = h("section", { class: "ftern-card" });
        if (this.heading || subtitle) {
            const hdr = h("header", { class: "ftern-header" });
            if (this.heading)
                hdr.appendChild(h("h3", { class: "ftern-title" }, this.heading));
            if (subtitle)
                hdr.appendChild(h("span", { class: "ftern-subtitle" }, subtitle));
            card.appendChild(hdr);
        }
        if (this._notes) {
            card.appendChild(h("p", { class: "ftern-notes" }, this._notes));
        }
        this.root.appendChild(card);
        return card;
    }
    renderStampFooter(card) {
        const cite = this._envelope?.cite;
        if (!cite && !this._refreshedAt)
            return;
        const parts = [];
        if (cite?.run_id)
            parts.push(`run: ${String(cite.run_id)}`);
        if (cite?.model_hash)
            parts.push(`model: ${String(cite.model_hash).slice(0, 12)}`);
        if (cite?.as_recorded)
            parts.push(`as_recorded: ${String(cite.as_recorded)}`);
        if (this._refreshedAt)
            parts.push(`refreshed: ${this._refreshedAt}`);
        if (parts.length > 0) {
            card.appendChild(h("div", { class: "ftern-meta ftern-stamp-footer" }, parts.join(" · ")));
        }
    }
    render() {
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
    detectUnit() {
        const rows = this._envelope?.detail?.first_page ?? [];
        for (const r of rows) {
            const vals = Array.isArray(r) ? r : r && typeof r === "object" ? Object.values(r) : [];
            for (const v of vals) {
                const p = parseAmount(v);
                if (p.unit)
                    return p.unit;
            }
        }
        return "";
    }
}
export class FternStatementElement extends FternElement {
    renderBody(card, env) {
        const detail = env.detail ?? {};
        const cols = detail.columns ?? [];
        const rows = detail.first_page ?? [];
        if (rows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No statement lines returned."));
            return;
        }
        const colIdx = (name) => cols.indexOf(name);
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
                : visibleCols.map((c) => rawRow[c.name]);
            const isSub = subIdx >= 0 && (arr[subIdx] === true || arr[subIdx] === "true");
            const fmt = fmtIdx >= 0 ? String(arr[fmtIdx] ?? "") : "";
            const depth = depthIdx >= 0 ? Math.max(0, Number(arr[depthIdx] ?? 0)) : 0;
            const tr = h("tr", { class: isSub ? "subtotal" : "" });
            for (const c of visibleCols) {
                const val = arr[c.idx];
                if (c.idx === labelIdx) {
                    const indent = "\u00A0\u00A0".repeat(depth);
                    tr.appendChild(h("td", {}, `${indent}${String(val ?? "")}`));
                }
                else {
                    tr.appendChild(makeAmountTd(val, {
                        scale: this._scale,
                        signStyle: this._signStyle,
                        format: fmt,
                        cite: env.cite,
                        onSelect: () => this.emit("ftern-select", {
                            line: String(arr[labelIdx] ?? ""),
                            column: c.name,
                            value: val,
                            cite: env.cite,
                        }),
                    }));
                }
            }
            tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
    }
}
export class FternQueryGridElement extends FternElement {
    sortCol = -1;
    sortAsc = true;
    drill = false;
    renderBody(card, env) {
        const detail = env.detail ?? {};
        const cols = detail.columns ?? [];
        const dims = new Set(detail.dims ?? []);
        const rawRows = (detail.first_page ?? []).slice();
        if (rawRows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "Query returned 0 rows."));
            return;
        }
        if (this.sortCol >= 0 && this.sortCol < cols.length) {
            const idx = this.sortCol;
            const dir = this.sortAsc ? 1 : -1;
            rawRows.sort((a, b) => dir * compareAmounts(a[idx], b[idx]));
        }
        const versionIdx = cols.indexOf("version");
        const timeIdx = cols.indexOf("Time");
        const table = h("table", { class: "ftern-table", role: "grid" });
        const thead = h("thead");
        const trHead = h("tr");
        cols.forEach((col, i) => {
            const isDim = dims.has(col) || col === "version";
            const arrow = this.sortCol === i ? (this.sortAsc ? " ▲" : " ▼") : "";
            const th = h("th", { scope: "col", class: isDim ? "" : "num", tabindex: "0" }, `${col}${arrow}`);
            const toggleSort = () => {
                if (this.sortCol === i) {
                    this.sortAsc = !this.sortAsc;
                }
                else {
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
        for (const row of rawRows) {
            const tr = h("tr");
            const cellMap = {};
            cols.forEach((c, idx) => {
                if (dims.has(c) && row[idx] !== null && row[idx] !== undefined) {
                    cellMap[c] = String(row[idx]);
                }
            });
            const rowVersion = versionIdx >= 0 && row[versionIdx] ? String(row[versionIdx]) : undefined;
            const periodVal = timeIdx >= 0 && row[timeIdx] ? String(row[timeIdx]) : "";
            cols.forEach((col, i) => {
                const val = row[i];
                if (dims.has(col) || col === "version") {
                    const td = h("td", { class: this.drill && dims.has(col) ? "clickable" : "" });
                    td.appendChild(document.createTextNode(String(val ?? "")));
                    if (col === "Time" && this._actualsThrough && periodVal) {
                        const actual = isActualPeriod(periodVal, this._actualsThrough, this._periodOrder);
                        td.appendChild(document.createTextNode(" "));
                        td.appendChild(h("span", { class: actual ? "ftern-badge ftern-badge-actual" : "ftern-badge ftern-badge-forecast" }, actual ? "Actual" : "Plan"));
                    }
                    if (this.drill && dims.has(col)) {
                        td.title = `Click to drill on ${col} = ${String(val ?? "")}`;
                        td.addEventListener("click", () => {
                            this.emit("ftern-drill", { dim: col, member: String(val ?? ""), cell: cellMap });
                        });
                    }
                    tr.appendChild(td);
                }
                else {
                    tr.appendChild(makeAmountTd(val, {
                        scale: this._scale,
                        signStyle: this._signStyle,
                        cite: env.cite,
                        version: rowVersion,
                        onSelect: () => this.emit("ftern-select", {
                            measure: col,
                            version: rowVersion,
                            cell: cellMap,
                            value: val,
                            cite: env.cite,
                        }),
                    }));
                }
            });
            tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
    }
}
export class FternKpiElement extends FternElement {
    renderBody(card, env) {
        const detail = env.detail ?? {};
        const cols = detail.columns ?? [];
        const dims = new Set(detail.dims ?? []);
        const rows = detail.first_page ?? [];
        if (rows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No value returned."));
            return;
        }
        const versionIdx = cols.indexOf("version");
        const valIdx = cols.findIndex((c) => !dims.has(c) && c !== "version");
        const measureName = valIdx >= 0 ? cols[valIdx] : cols[0] ?? "Value";
        const primaryRow = rows[0];
        const primaryRaw = valIdx >= 0 ? primaryRow[valIdx] : primaryRow[0];
        const parsedPrimary = parseAmount(primaryRaw);
        const valNode = h("div", {
            class: parsedPrimary.blank ? "ftern-kpi-val ftern-blank" : "ftern-kpi-val",
            title: parsedPrimary.blank ? "Blank (not zero)" : `Exact: ${parsedPrimary.raw}`,
        }, parsedPrimary.blank
            ? "∅"
            : formatAmount(primaryRaw, { scale: this._scale, signStyle: this._signStyle }));
        valNode.addEventListener("click", () => {
            const cell = {};
            cols.forEach((c, i) => {
                if (dims.has(c) && primaryRow[i] != null)
                    cell[c] = String(primaryRow[i]);
            });
            this.emit("ftern-select", {
                measure: measureName,
                version: versionIdx >= 0 ? String(primaryRow[versionIdx] ?? "") : undefined,
                cell,
                value: primaryRaw,
                cite: env.cite,
            });
        });
        card.appendChild(valNode);
        const sub = h("div", { class: "ftern-kpi-sub" });
        if (versionIdx >= 0 && primaryRow[versionIdx]) {
            sub.appendChild(h("span", {}, `Version: ${String(primaryRow[versionIdx])}`));
        }
        if (rows.length >= 2) {
            const cmpRow = rows[1];
            const cmpRaw = valIdx >= 0 ? cmpRow[valIdx] : cmpRow[0];
            const cmpVer = versionIdx >= 0 ? String(cmpRow[versionIdx] ?? "Compare") : "Compare";
            const cmpFmt = parseAmount(cmpRaw).blank
                ? "∅"
                : formatAmount(cmpRaw, { scale: this._scale, signStyle: this._signStyle });
            sub.appendChild(h("span", {}, `vs ${cmpVer}: ${cmpFmt}`));
        }
        const fav = env.summary?.favorable_variance;
        if (typeof fav === "boolean") {
            sub.appendChild(h("span", { class: fav ? "ftern-badge ftern-badge-ok" : "ftern-badge ftern-badge-fail" }, fav ? "Favorable" : "Unfavorable"));
        }
        card.appendChild(sub);
    }
}
export class FternWaterfallElement extends FternElement {
    renderBody(card, env) {
        const detail = env.detail ?? {};
        const summary = env.summary ?? {};
        const cols = detail.columns ?? [];
        const rows = detail.first_page ?? [];
        if (rows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No bridge steps returned."));
            return;
        }
        const amtIdx = cols.findIndex((c) => ["amount", "contribution", "delta", "variance", "impact", "value"].includes(c.toLowerCase()));
        const valueCol = amtIdx >= 0 ? amtIdx : cols.length - 1;
        const labelCol = valueCol === 0 ? 0 : 0;
        const steps = rows.map((r) => ({
            label: cols
                .slice(0, valueCol)
                .map((_, idx) => String(r[idx] ?? ""))
                .filter(Boolean)
                .join(" / ") || String(r[labelCol] ?? ""),
            raw: r[valueCol],
        }));
        const expectedTotal = summary.total ??
            summary.variance ??
            summary.total_variance ??
            summary.net_change ??
            summary.ending ??
            summary.closing;
        if (expectedTotal !== undefined && expectedTotal !== null) {
            const tieParts = [];
            if (summary.opening !== undefined && summary.opening !== null && summary.closing !== undefined) {
                tieParts.push(summary.opening);
            }
            else if (summary.starting_arr !== undefined && summary.ending_arr !== undefined) {
                tieParts.push(summary.starting_arr);
            }
            for (const s of steps)
                tieParts.push(s.raw);
            const target = summary.closing ?? summary.ending_arr ?? expectedTotal;
            const tie = checkTie(tieParts, target);
            if (!tie.ok) {
                card.appendChild(renderFailureBanner({
                    severity: "error",
                    title: "Tie rule failure — chart refused",
                    detail: `Plotted parts sum to ${tie.sum}${tie.unit ? " " + tie.unit : ""}, but engine summary total is ${tie.expected}${tie.unit ? " " + tie.unit : ""} (diff: ${tie.diff}).`,
                    runId: typeof env.cite?.run_id === "string" ? env.cite.run_id : undefined,
                    fix: "Check that all bridge rows are included (page size) and that no client filtering dropped a step.",
                }));
                return;
            }
        }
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
        const yOf = (y) => padT + ((maxY - y) / span) * plotH;
        const svg = svgEl("svg", {
            class: "ftern-chart-svg",
            viewBox: `0 0 ${width} ${height}`,
            role: "img",
            "aria-label": this.heading || "Waterfall bridge chart",
        });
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
            svg.appendChild(svgEl("text", { x: x + barW / 2, y: Math.max(12, yTop - 4), "text-anchor": "middle", "font-size": 10, fill: "currentColor" }, exactLabel));
            svg.appendChild(svgEl("text", { x: x + barW / 2, y: height - 12, "text-anchor": "middle", "font-size": 10, fill: "#6b7280" }, b.label.length > 14 ? b.label.slice(0, 13) + "…" : b.label));
        });
        card.appendChild(svg);
        if (expectedTotal !== undefined && expectedTotal !== null) {
            card.appendChild(h("div", { class: "ftern-meta" }, `Engine total: ${formatAmount(expectedTotal, { scale: this._scale, signStyle: this._signStyle })} (tie verified)`));
        }
    }
}
export class FternTimeseriesElement extends FternElement {
    renderBody(card, env) {
        const detail = env.detail ?? {};
        const cols = detail.columns ?? [];
        const dims = new Set(detail.dims ?? []);
        const rows = detail.first_page ?? [];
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
        const nonNullY = points.filter((p) => p.yNum !== null).map((p) => p.yNum);
        const minY = Math.min(0, ...nonNullY);
        const maxY = Math.max(0, ...nonNullY);
        const span = maxY - minY || 1;
        const xOf = (i) => padL + (points.length <= 1 ? plotW / 2 : (i / (points.length - 1)) * plotW);
        const yOf = (y) => padT + ((maxY - y) / span) * plotH;
        const svg = svgEl("svg", {
            class: "ftern-chart-svg",
            viewBox: `0 0 ${width} ${height}`,
            role: "img",
            "aria-label": this.heading || "Time series chart",
        });
        svg.appendChild(svgEl("line", { x1: padL, y1: yOf(0), x2: width - padR, y2: yOf(0), stroke: "#d1d5db", "stroke-width": 1 }));
        for (let i = 1; i < points.length; i++) {
            const prev = points[i - 1];
            const cur = points[i];
            if (prev.yNum === null || cur.yNum === null)
                continue;
            const isAct = prev.actual && cur.actual;
            svg.appendChild(svgEl("line", {
                x1: xOf(i - 1),
                y1: yOf(prev.yNum),
                x2: xOf(i),
                y2: yOf(cur.yNum),
                stroke: isAct ? "var(--ftern-actual, #1d4ed8)" : "var(--ftern-forecast, #059669)",
                "stroke-width": 2.5,
                "stroke-dasharray": isAct ? null : "5 4",
            }));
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
                dot.appendChild(svgEl("title", {}, `${p.period} (${p.actual ? "Actual" : "Plan"}): ${p.exact}`));
                svg.appendChild(dot);
            }
            if (points.length <= 12 || i % Math.ceil(points.length / 12) === 0 || i === points.length - 1) {
                svg.appendChild(svgEl("text", { x, y: height - 10, "text-anchor": "middle", "font-size": 10, fill: "#6b7280" }, p.period));
            }
        });
        card.appendChild(svg);
        const legend = h("div", { class: "ftern-legend" }, h("span", { class: "ftern-badge ftern-badge-actual" }, "Actual (solid)"), h("span", { class: "ftern-badge ftern-badge-forecast" }, "Plan / Forecast (dashed)"));
        card.appendChild(legend);
    }
}
export class FternScenarioCompareElement extends FternElement {
    renderBody(card, env) {
        const detail = env.detail ?? {};
        const cols = detail.columns ?? [];
        const dims = new Set(detail.dims ?? []);
        const rows = detail.first_page ?? [];
        if (rows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No comparison rows returned."));
            return;
        }
        const versionIdx = cols.indexOf("version");
        const dimCols = cols.map((c, i) => ({ name: c, idx: i })).filter((c) => dims.has(c.name));
        const valCols = cols.map((c, i) => ({ name: c, idx: i })).filter((c) => !dims.has(c.name) && c.name !== "version");
        if (versionIdx < 0 || valCols.length === 0) {
            const grid = document.createElement("ftern-query-grid");
            grid.data = env;
            card.appendChild(grid);
            return;
        }
        const versions = [];
        const grouped = new Map();
        const targetVal = valCols[0];
        for (const r of rows) {
            const v = String(r[versionIdx] ?? "");
            if (!versions.includes(v))
                versions.push(v);
            const keys = dimCols.map((d) => String(r[d.idx] ?? ""));
            const gk = keys.join("\u0000");
            if (!grouped.has(gk))
                grouped.set(gk, { keys, byVer: new Map() });
            grouped.get(gk).byVer.set(v, r[targetVal.idx]);
        }
        const table = h("table", { class: "ftern-table", role: "table" });
        const thead = h("thead");
        const trH = h("tr");
        for (const d of dimCols)
            trH.appendChild(h("th", { scope: "col" }, d.name));
        for (const v of versions)
            trH.appendChild(h("th", { scope: "col", class: "num" }, `${targetVal.name} (${v})`));
        thead.appendChild(trH);
        table.appendChild(thead);
        const tbody = h("tbody");
        for (const g of grouped.values()) {
            const tr = h("tr");
            g.keys.forEach((k) => tr.appendChild(h("td", {}, k)));
            versions.forEach((v) => {
                const val = g.byVer.get(v);
                tr.appendChild(makeAmountTd(val, {
                    scale: this._scale,
                    signStyle: this._signStyle,
                    cite: env.cite,
                    version: v,
                }));
            });
            tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
    }
}
export class FternLineageElement extends FternElement {
    renderBody(card, env) {
        const tree = env.tree;
        if (!tree) {
            card.appendChild(h("div", { class: "ftern-state" }, "Select any value to inspect its lineage."));
            return;
        }
        const renderNode = (node, isRoot = false) => {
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
                const coords = Object.entries(node.cell)
                    .map(([k, v]) => `${k}=${String(v)}`)
                    .join(", ");
                if (coords)
                    li.appendChild(h("div", { class: "ftern-meta" }, `Cell: ${coords}`));
            }
            if (node.source_document_id) {
                li.appendChild(h("div", { class: "ftern-meta" }, `Source doc: ${String(node.source_document_id)}`));
            }
            const children = Array.isArray(node.children) ? node.children : [];
            if (children.length > 0) {
                const ul = h("ul", { class: "ftern-tree-list", role: "group" });
                for (const ch of children)
                    ul.appendChild(renderNode(ch, false));
                li.appendChild(ul);
            }
            if (typeof node.more === "number" && node.more > 0) {
                li.appendChild(h("div", { class: "ftern-meta" }, `… ${node.more} more children`));
            }
            if (isRoot)
                li.setAttribute("aria-expanded", "true");
            return li;
        };
        const ul = h("ul", { class: "ftern-tree-list ftern-tree-root", role: "tree" }, renderNode(tree, true));
        card.appendChild(ul);
    }
}
export class FternRunElement extends FternElement {
    renderBody(card, env) {
        const rows = env.rows ?? env.detail?.first_page ?? [];
        if (rows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No detail rows for this run."));
            return;
        }
        const table = h("table", { class: "ftern-table", role: "table" });
        const first = rows[0];
        const keys = Array.isArray(first)
            ? first.map((_, i) => `col_${i}`)
            : first && typeof first === "object"
                ? Object.keys(first)
                : ["value"];
        const thead = h("thead");
        const trH = h("tr");
        for (const k of keys)
            trH.appendChild(h("th", { scope: "col" }, k));
        thead.appendChild(trH);
        table.appendChild(thead);
        const tbody = h("tbody");
        for (const r of rows) {
            const tr = h("tr");
            const vals = Array.isArray(r)
                ? r
                : r && typeof r === "object"
                    ? keys.map((k) => r[k])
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
export class FternRunsElement extends FternElement {
    renderBody(card, env) {
        const runs = env.runs ?? [];
        if (runs.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No operator runs recorded yet."));
            return;
        }
        const table = h("table", { class: "ftern-table", role: "table" });
        const thead = h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "Run ID"), h("th", { scope: "col" }, "Rule"), h("th", { scope: "col" }, "Status"), h("th", { scope: "col" }, "Identity"), h("th", { scope: "col", class: "num" }, "Rows"), h("th", { scope: "col" }, "Started")));
        table.appendChild(thead);
        const tbody = h("tbody");
        for (const r of runs) {
            const ok = r.identity_ok !== false && r.status !== "break" && r.ok !== false;
            const tr = h("tr", {}, h("td", { class: "clickable" }, String(r.run_id ?? "")), h("td", {}, String(r.rule ?? "")), h("td", {}, h("span", { class: ok ? "ftern-badge ftern-badge-ok" : "ftern-badge ftern-badge-fail" }, String(r.status ?? (r.ok ? "ok" : "error")))), h("td", {}, r.identity_ok === false ? "FAIL" : "OK"), h("td", { class: "num" }, String(r.rows ?? "")), h("td", {}, String(r.started_at ?? "")));
            tr.addEventListener("click", () => this.emit("ftern-select", { run_id: r.run_id, run: r }));
            tbody.appendChild(tr);
        }
        table.appendChild(tbody);
        card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
    }
}
export class FternPeriodsElement extends FternElement {
    renderBody(card, env) {
        const periods = env.periods ?? [];
        const books = (env.summary?.books ?? []).slice().sort();
        if (periods.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No calendar periods found."));
            return;
        }
        const table = h("table", { class: "ftern-table", role: "table" });
        const trH = h("tr", {}, h("th", { scope: "col" }, "Period"), h("th", { scope: "col" }, "Label"), h("th", { scope: "col" }, "Start"), h("th", { scope: "col" }, "End"));
        for (const b of books)
            trH.appendChild(h("th", { scope: "col" }, `Book: ${b}`));
        table.appendChild(h("thead", {}, trH));
        const tbody = h("tbody");
        for (const p of periods) {
            const tr = h("tr", {}, h("td", {}, String(p.key ?? "")), h("td", {}, String(p.label ?? "")), h("td", {}, String(p.start ?? "")), h("td", {}, String(p.end ?? "")));
            const bmap = p.books ?? {};
            for (const b of books) {
                const st = bmap[b]?.status ?? "open";
                const cls = st === "hard_closed"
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
export class FternAuditElement extends FternElement {
    renderBody(card, env) {
        const verified = env.summary?.verified === true;
        card.appendChild(h("div", { class: "ftern-audit-badge" }, h("span", { class: verified ? "ftern-badge ftern-badge-ok" : "ftern-badge ftern-badge-fail" }, verified ? "Audit chain verified" : "Audit chain verification FAILED")));
        const events = env.events ?? [];
        if (events.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No audit events recorded."));
            return;
        }
        const table = h("table", { class: "ftern-table", role: "table" });
        table.appendChild(h("thead", {}, h("tr", {}, h("th", { scope: "col", class: "num" }, "Seq"), h("th", { scope: "col" }, "Time"), h("th", { scope: "col" }, "Actor"), h("th", { scope: "col" }, "Action"), h("th", { scope: "col" }, "Target"))));
        const tbody = h("tbody");
        for (const ev of events) {
            tbody.appendChild(h("tr", {}, h("td", { class: "num" }, String(ev.seq ?? "")), h("td", {}, String(ev.at ?? "")), h("td", {}, String(ev.actor ?? "")), h("td", {}, String(ev.action ?? "")), h("td", {}, String(ev.target ?? ""))));
        }
        table.appendChild(tbody);
        card.appendChild(h("div", { class: "ftern-table-wrap" }, table));
    }
}
export class FternStampElement extends FternElement {
    versionLabel = "";
    asRecorded = "";
    runIds = [];
    render() {
        clearNode(this.root);
        const seq = this._envelope?.seq ?? "";
        const hash = typeof this._envelope?.model_hash === "string" ? this._envelope.model_hash.slice(0, 12) : "—";
        const at = typeof this._envelope?.at === "string" ? this._envelope.at : this._refreshedAt || "—";
        const bar = h("div", { class: "ftern-stamp-bar", role: "contentinfo" }, h("span", {}, `Model: ${hash}`), h("span", {}, `Audit seq: ${String(seq)}`), this.versionLabel ? h("span", {}, `Version: ${this.versionLabel}`) : null, this.asRecorded ? h("span", {}, `As recorded: ${this.asRecorded}`) : null, this.runIds.length > 0 ? h("span", {}, `Runs: ${this.runIds.join(", ")}`) : null, h("span", {}, `Stamped: ${at}`));
        this.root.appendChild(bar);
    }
    renderBody() {
    }
}
export class FternPickerElement extends BaseElement {
    root;
    paramName = "";
    label = "";
    options = [];
    value = "";
    allowNull = false;
    constructor() {
        super();
        this.root = this.attachShadow({ mode: "open" });
        attachStyles(this.root);
    }
    render() {
        clearNode(this.root);
        const wrap = h("label", { class: "ftern-picker-label" });
        wrap.appendChild(h("span", { class: "ftern-meta" }, this.label || this.paramName));
        const sel = h("select", { class: "ftern-select", "aria-label": this.label || this.paramName });
        if (this.allowNull) {
            const opt = h("option", { value: "" }, "(All)");
            if (!this.value)
                opt.selected = true;
            sel.appendChild(opt);
        }
        for (const o of this.options) {
            const opt = h("option", { value: o.value }, o.label);
            if (o.value === this.value)
                opt.selected = true;
            sel.appendChild(opt);
        }
        sel.addEventListener("change", () => {
            this.value = sel.value;
            this.dispatchEvent(new CustomEvent("ftern-param-change", {
                detail: { name: this.paramName, value: sel.value || null },
                bubbles: true,
                composed: true,
            }));
        });
        wrap.appendChild(sel);
        this.root.appendChild(wrap);
    }
}
export class FternVersionPickerElement extends FternPickerElement {
}
export class FternPeriodPickerElement extends FternPickerElement {
}
export class FternMemberPickerElement extends FternPickerElement {
}
export class FternInputGridElement extends BaseElement {
    root;
    connection = null;
    writeBinding = null;
    queryBinding = null;
    heading = "";
    viewTitle = "";
    componentId = "";
    workspaceName = "workspace";
    scale = "units";
    signStyle = "minus";
    allowHold = true;
    readOnly = false;
    actualsThrough = null;
    periodOrder = [];
    gridData = null;
    headSeq = null;
    pending = new Map();
    held = new Set();
    previewEnv = null;
    statusBanner = null;
    confirming = false;
    conflictPending = null;
    serverReadOnly = false;
    constructor() {
        super();
        this.root = this.attachShadow({ mode: "open" });
        attachStyles(this.root);
    }
    get effectiveReadOnly() {
        return this.readOnly || this.serverReadOnly;
    }
    async refresh() {
        if (!this.connection || !this.queryBinding) {
            this.render();
            return;
        }
        const [toolsEnv, headEnv, dataEnv] = await Promise.all([
            this.connection.call("tools", {}),
            this.connection.call("head", {}),
            this.connection.call(this.queryBinding.verb, this.queryBinding.args ?? {}),
        ]);
        if (toolsEnv.ok && Array.isArray(toolsEnv.verbs)) {
            const hasWrite = toolsEnv.verbs.some((v) => v.name === "write");
            if (!hasWrite)
                this.serverReadOnly = true;
        }
        if (headEnv.ok && typeof headEnv.seq === "number") {
            this.headSeq = headEnv.seq;
        }
        this.gridData = dataEnv;
        this.render();
    }
    buildWritePayload(dryRun, includeIfSeq) {
        const wa = this.writeBinding?.args ?? {};
        const cells = Array.from(this.pending.values()).map((e) => ({
            cell: e.cell,
            value: e.text,
            mode: e.mode,
        }));
        const reasonParts = [this.viewTitle, this.componentId].filter(Boolean);
        const payload = {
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
    async preview() {
        if (!this.connection || this.pending.size === 0)
            return;
        this.statusBanner = null;
        this.previewEnv = await this.connection.call("write", this.buildWritePayload(true, false));
        if (!this.previewEnv.ok) {
            const f = extractFailure(this.previewEnv);
            if (f)
                this.statusBanner = renderFailureBanner(f);
        }
        this.render();
    }
    async commitConfirmed() {
        if (!this.connection || this.pending.size === 0 || this.effectiveReadOnly)
            return;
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
            }
            else {
                const f = extractFailure(env);
                if (f)
                    this.statusBanner = renderFailureBanner(f);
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
    async refreshAndReplay() {
        const saved = this.conflictPending ?? Array.from(this.pending.values());
        this.conflictPending = null;
        this.statusBanner = null;
        await this.refresh();
        this.pending.clear();
        for (const e of saved)
            this.pending.set(e.key, e);
        this.render();
    }
    async toggleHold(cellKey, cell) {
        if (!this.connection || this.effectiveReadOnly)
            return;
        const wa = this.writeBinding?.args ?? {};
        const nextHeld = !this.held.has(cellKey);
        const env = await this.connection.call("hold", {
            version: wa.version,
            input: wa.input ?? wa.target,
            cell,
            held: nextHeld,
        });
        if (env.ok) {
            if (nextHeld)
                this.held.add(cellKey);
            else
                this.held.delete(cellKey);
        }
        else {
            const f = extractFailure(env);
            if (f)
                this.statusBanner = renderFailureBanner(f);
        }
        this.render();
    }
    render() {
        clearNode(this.root);
        const wa = this.writeBinding?.args ?? {};
        const version = String(wa.version ?? "");
        const inputName = String(wa.input ?? wa.target ?? "");
        const card = h("section", { class: "ftern-card" });
        card.appendChild(h("header", { class: "ftern-header" }, h("h3", { class: "ftern-title" }, this.heading || `Input: ${inputName}`), h("span", { class: this.effectiveReadOnly ? "ftern-badge ftern-badge-warn" : "ftern-badge ftern-badge-ok" }, this.effectiveReadOnly ? `Read-only (${version})` : `Editable (${version})`)));
        if (this.statusBanner)
            card.appendChild(this.statusBanner);
        if (this.conflictPending) {
            const btn = h("button", { class: "ftern-btn ftern-btn-primary", type: "button" }, "Refresh & Replay Edits");
            btn.addEventListener("click", () => void this.refreshAndReplay());
            card.appendChild(h("div", { class: "ftern-toolbar" }, btn));
        }
        const detail = this.gridData?.detail ?? {};
        const cols = detail.columns ?? [];
        const dims = new Set(detail.dims ?? []);
        const rows = detail.first_page ?? [];
        const valIdx = cols.findIndex((c) => !dims.has(c) && c !== "version");
        const timeIdx = cols.indexOf("Time");
        if (rows.length === 0) {
            card.appendChild(h("div", { class: "ftern-state" }, "No editable cells loaded."));
        }
        else {
            const table = h("table", { class: "ftern-table", role: "grid" });
            const trH = h("tr");
            cols.forEach((c) => trH.appendChild(h("th", { scope: "col", class: dims.has(c) ? "" : "num" }, c)));
            if (this.allowHold && !this.effectiveReadOnly)
                trH.appendChild(h("th", { scope: "col" }, "Hold"));
            table.appendChild(h("thead", {}, trH));
            const tbody = h("tbody");
            for (const r of rows) {
                const tr = h("tr");
                const cell = {};
                cols.forEach((c, i) => {
                    if (dims.has(c) && r[i] != null)
                        cell[c] = String(r[i]);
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
                    const currentRaw = parseAmount(r[i]).raw;
                    const pendingEdit = this.pending.get(cellKey);
                    const locked = this.effectiveReadOnly || inActuals;
                    if (locked) {
                        tr.appendChild(makeAmountTd(r[i], { scale: this.scale, signStyle: this.signStyle }));
                    }
                    else {
                        const inp = h("input", {
                            type: "text",
                            class: `ftern-input${pendingEdit ? " ftern-input-pending" : ""}${isHeld ? " ftern-input-held" : ""}`,
                            value: pendingEdit ? pendingEdit.text : currentRaw,
                            "aria-label": `${inputName} ${cellKey}`,
                            disabled: isHeld,
                        });
                        inp.addEventListener("change", () => {
                            const typed = inp.value.trim();
                            if (typed === currentRaw || typed === "") {
                                this.pending.delete(cellKey);
                            }
                            else {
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
            const changed = this.previewEnv.summary?.changed_cells ?? 0;
            prevBox.appendChild(h("strong", {}, `Dry-run preview: ${changed} cell(s) would change`));
            const measures = this.previewEnv.preview ?? [];
            for (const m of measures) {
                prevBox.appendChild(h("div", {}, `${m.measure}: ${m.before} → ${m.after}`));
            }
            card.appendChild(prevBox);
        }
        if (this.confirming && this.pending.size > 0) {
            const box = h("div", { class: "ftern-confirm", role: "dialog", "aria-label": "Confirm commit" }, h("div", {}, `Commit ${this.pending.size} pending cell edit(s) to workspace "${this.workspaceName}", version "${version}"?`));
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
export class FternDriverElement extends FternInputGridElement {
}
export class FternViewElement extends BaseElement {
    root;
    _connection = null;
    _spec = null;
    paramValues = {};
    orientData = null;
    periodsData = null;
    checkData = null;
    lineageRequest = null;
    constructor() {
        super();
        this.root = this.attachShadow({ mode: "open" });
        attachStyles(this.root);
    }
    get connection() {
        return this._connection;
    }
    set connection(c) {
        this._connection = c;
        if (c?.onViewSpec) {
            c.onViewSpec((spec) => {
                this.spec = spec;
            });
        }
        if (this._spec && c)
            void this.load();
    }
    get spec() {
        return this._spec;
    }
    set spec(s) {
        this._spec = s;
        this.paramValues = {};
        if (s?.params) {
            for (const p of s.params) {
                this.paramValues[p.name] = p.default ?? null;
            }
        }
        if (s && this._connection)
            void this.load();
        else
            this.render();
    }
    async load() {
        if (!this._connection || !this._spec)
            return;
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
    render() {
        clearNode(this.root);
        if (!this._spec) {
            this.root.appendChild(h("div", { class: "ftern-state" }, "No view spec loaded."));
            return;
        }
        const wrap = h("div", { class: "ftern-view-root" });
        wrap.appendChild(h("header", { class: "ftern-header" }, h("h2", { class: "ftern-title ftern-view-title" }, String(this._spec.title ?? "")), this._spec.description ? h("span", { class: "ftern-meta" }, String(this._spec.description)) : null));
        if (!this.checkData) {
            wrap.appendChild(h("div", { class: "ftern-state" }, "Waiting for view_check…"));
            this.root.appendChild(wrap);
            return;
        }
        if (!this.checkData.ok) {
            const f = extractFailure(this.checkData);
            if (f)
                wrap.appendChild(renderFailureBanner(f));
            this.root.appendChild(wrap);
            return;
        }
        const diags = this.checkData.diagnostics ?? [];
        const valid = this.checkData.summary?.valid === true;
        if (!valid) {
            wrap.appendChild(renderFailureBanner({
                severity: "error",
                title: "View spec failed validation",
                detail: `${String(this.checkData.summary?.errors ?? diags.length)} error(s) found by view_check.`,
                fix: "Fix the diagnostics listed below before rendering.",
            }));
            const ul = h("ul");
            for (const d of diags) {
                ul.appendChild(h("li", {}, `[${String(d.code ?? "")}] ${String(d.path ?? "")}: ${String(d.message ?? "")}${d.fix ? ` — ${String(d.fix)}` : ""}`));
            }
            wrap.appendChild(ul);
            this.root.appendChild(wrap);
            return;
        }
        for (const d of diags) {
            if (d.severity === "warning") {
                wrap.appendChild(renderFailureBanner({
                    severity: "warning",
                    title: String(d.code ?? "Warning"),
                    detail: `${String(d.path ?? "")}: ${String(d.message ?? "")}`,
                    fix: d.fix ? String(d.fix) : undefined,
                }));
            }
        }
        if (this._spec.params && this._spec.params.length > 0) {
            const bar = h("div", { class: "ftern-view-params" });
            const versions = (this.orientData?.versions ?? []).map((v) => ({
                value: v.name,
                label: v.name,
            }));
            const periods = (this.periodsData?.periods ?? []).map((p) => ({
                value: p.key,
                label: p.label || p.key,
            }));
            for (const p of this._spec.params) {
                if (p.kind === "version") {
                    const picker = document.createElement("ftern-version-picker");
                    picker.paramName = p.name;
                    picker.label = p.label || p.name;
                    picker.options = versions;
                    picker.value = String(this.paramValues[p.name] ?? "");
                    picker.render();
                    bar.appendChild(picker);
                }
                else if (p.kind === "period") {
                    const picker = document.createElement("ftern-period-picker");
                    picker.paramName = p.name;
                    picker.label = p.label || p.name;
                    picker.options = periods;
                    picker.value = String(this.paramValues[p.name] ?? "");
                    picker.render();
                    bar.appendChild(picker);
                }
                else if (p.kind === "enum" && p.values) {
                    const picker = document.createElement("ftern-member-picker");
                    picker.paramName = p.name;
                    picker.label = p.label || p.name;
                    picker.options = p.values.map((v) => ({ value: v, label: v }));
                    picker.value = String(this.paramValues[p.name] ?? "");
                    picker.render();
                    bar.appendChild(picker);
                }
                else if (p.kind === "member" && p.dimension) {
                    const picker = document.createElement("ftern-member-picker");
                    picker.paramName = p.name;
                    picker.label = p.label || p.name;
                    picker.allowNull = true;
                    picker.value = String(this.paramValues[p.name] ?? "");
                    picker.render();
                    void this._connection?.call("members", { dim: p.dimension, limit: 200 }).then((mEnv) => {
                        if (mEnv.ok && Array.isArray(mEnv.members)) {
                            picker.options = mEnv.members.map((m) => ({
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
                const d = ev.detail;
                this.paramValues[d.name] = d.value;
                void this.load();
            });
            wrap.appendChild(bar);
        }
        const versionsList = this.orientData?.versions ?? [];
        const activeVerName = typeof this.paramValues.version === "string" ? this.paramValues.version : versionsList[0]?.name;
        const activeVer = versionsList.find((v) => v.name === activeVerName);
        const actualsThrough = activeVer?.actuals_through ?? null;
        const periodOrder = (this.periodsData?.periods ?? []).map((p) => p.key);
        const resolved = this.checkData.resolved ?? {};
        const wsName = String(this.orientData?.model ?? "workspace");
        for (const rowIds of this._spec.layout) {
            const colsClass = `ftern-cols-${Math.max(1, Math.min(4, rowIds.length))}`;
            const rowEl = h("div", {
                class: `ftern-view-row ${colsClass}`,
            });
            for (const id of rowIds) {
                const compSpec = this._spec.components[id];
                const res = resolved[id];
                if (!compSpec || !res)
                    continue;
                if (compSpec.type === "input_grid" || compSpec.type === "driver") {
                    const tag = compSpec.type === "driver" ? "ftern-driver" : "ftern-input-grid";
                    const el = document.createElement(tag);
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
                    el.writeBinding = { verb: String(res.verb), args: res.args ?? {} };
                    if (res.query && typeof res.query === "object") {
                        el.queryBinding = { verb: "query", args: res.query };
                    }
                    el.connection = this._connection;
                    el.addEventListener("ftern-committed", () => void this.load());
                    void el.refresh();
                    rowEl.appendChild(el);
                }
                else {
                    const tag = `ftern-${compSpec.type.replace(/_/g, "-")}`;
                    const el = document.createElement(tag);
                    el.heading = compSpec.title || id;
                    el.notes = compSpec.notes || "";
                    el.scale = compSpec.scale ?? "units";
                    el.signStyle = compSpec.sign_style ?? "minus";
                    el.actualsThrough = actualsThrough;
                    el.periodOrder = periodOrder;
                    if (el instanceof FternQueryGridElement && compSpec.drill) {
                        el.drill = true;
                    }
                    el.binding = { verb: String(res.verb), args: res.args ?? {} };
                    el.connection = this._connection;
                    rowEl.appendChild(el);
                }
            }
            wrap.appendChild(rowEl);
        }
        wrap.addEventListener("ftern-select", (ev) => {
            const d = ev.detail;
            if (typeof d.measure === "string" && d.cell && typeof d.cell === "object") {
                this.lineageRequest = {
                    measure: d.measure,
                    version: typeof d.version === "string" ? d.version : activeVerName,
                    cell: d.cell,
                };
                this.render();
            }
        });
        if (this.lineageRequest && this._connection) {
            const drawer = h("div", { class: "ftern-drawer" });
            const closeBtn = h("button", { class: "ftern-btn", type: "button" }, "Close Lineage");
            closeBtn.addEventListener("click", () => {
                this.lineageRequest = null;
                this.render();
            });
            drawer.appendChild(h("div", { class: "ftern-header" }, h("strong", {}, `Explain: ${this.lineageRequest.measure}`), closeBtn));
            const lin = document.createElement("ftern-lineage");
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
            wrap.appendChild(drawer);
        }
        const stamp = document.createElement("ftern-stamp");
        stamp.versionLabel = activeVerName ?? "";
        stamp.binding = { verb: "head", args: {} };
        stamp.connection = this._connection;
        wrap.appendChild(stamp);
        this.root.appendChild(wrap);
    }
}
export const ELEMENT_REGISTRY = [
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
export function registerElements() {
    if (typeof customElements === "undefined")
        return;
    for (const [tag, ctor] of ELEMENT_REGISTRY) {
        if (!customElements.get(tag)) {
            customElements.define(tag, ctor);
        }
    }
}

registerElements();

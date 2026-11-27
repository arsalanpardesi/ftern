// Office Custom Functions: FTERN.VALUE, FTERN.QUERY, FTERN.STAMP (excel_addin_spec §4.3).
import { FternClient, QueryBatcher, formatValueForExcel } from "./core.js";
const sharedClient = new FternClient("");
const batcher = new QueryBatcher(sharedClient);
export function getSharedClient() {
    return sharedClient;
}
export function getSharedBatcher() {
    return batcher;
}
export async function fternValue(measure, version, ...coords) {
    const filters = [];
    for (const c of coords) {
        if (!c)
            continue;
        const trimmed = String(c).trim();
        if (!trimmed)
            continue;
        const eq = trimmed.indexOf("=");
        if (eq <= 0)
            throw new Error(`FTERN_PARSE: invalid coordinate "${trimmed}"`);
        const dim = trimmed.slice(0, eq).trim();
        const val = trimmed.slice(eq + 1).trim();
        const rhs = val.startsWith("@") ? val : `"${val.replace(/"/g, '\\"')}"`;
        filters.push(`${dim} = ${rhs}`);
    }
    const whereClause = filters.length ? ` where ${filters.join(" and ")}` : "";
    const q = `query ${measure}${whereClause}`;
    const res = await batcher.cachedQuery(q, version ? [version] : []);
    if (!res.ok) {
        throw new Error(`${res.error?.code ?? "FTERN_ERROR"}: ${res.error?.message ?? "query failed"}`);
    }
    const rows = (res.detail?.first_page) ?? [];
    if (rows.length === 0)
        return "";
    return formatValueForExcel(rows[0][measure]);
}
export async function fternQuery(ternQuery, version) {
    const versions = version && String(version).trim() ? [String(version).trim()] : [];
    const res = await batcher.cachedQuery(ternQuery, versions);
    if (!res.ok) {
        throw new Error(`${res.error?.code ?? "FTERN_ERROR"}: ${res.error?.message ?? "query failed"}`);
    }
    const detail = res.detail ?? {};
    const rows = detail.first_page ?? [];
    const cols = detail.columns ?? (rows[0] ? Object.keys(rows[0]) : []);
    const matrix = [cols];
    for (const r of rows) {
        matrix.push(cols.map((c) => formatValueForExcel(r[c])));
    }
    return matrix;
}
export async function fternStamp() {
    const h = await sharedClient.head();
    batcher.invalidateIfSeqChanged(h.seq);
    return `model=${h.model_hash ?? "none"} seq=${h.seq}`;
}
if (typeof CustomFunctions !== "undefined") {
    CustomFunctions.associate("VALUE", fternValue);
    CustomFunctions.associate("QUERY", fternQuery);
    CustomFunctions.associate("STAMP", fternStamp);
}

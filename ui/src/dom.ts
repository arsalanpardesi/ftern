/**
 * Safe DOM helpers and Shadow DOM styling for ftern UI components (ui_components_spec §5, §8, §9).
 *
 * Security:
 * - Content is ALWAYS inserted via `textContent` or `document.createTextNode`, NEVER `innerHTML`.
 * - URLs in data (source document ids, memos, audit targets) are never rendered as clickable links.
 * - Styles use `CSSStyleSheet` (`adoptedStyleSheets`) so Shadow DOM styling works under strict CSP
 *   `default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'none'` without inline styles.
 */

import { parseDecimal } from "./decimal.js";
import type { FternEnvelope } from "./connections.js";

/** Create an element safely with attributes and optional plain-text children. */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs?: Record<string, string | boolean | null | undefined>,
  ...children: Array<Node | string | null | undefined>
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v === false || v === null || v === undefined) continue;
      if (v === true) {
        el.setAttribute(k, "");
      } else {
        el.setAttribute(k, String(v));
      }
    }
  }
  for (const child of children) {
    if (child === null || child === undefined) continue;
    if (typeof child === "string") {
      el.appendChild(document.createTextNode(child));
    } else {
      el.appendChild(child);
    }
  }
  return el;
}

/** Create an SVG element safely with attributes (no innerHTML). */
export function svgEl(
  tag: string,
  attrs?: Record<string, string | number | null | undefined>,
  ...children: Array<Node | string | null | undefined>
): SVGElement {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) {
      if (v === null || v === undefined) continue;
      el.setAttribute(k, String(v));
    }
  }
  for (const child of children) {
    if (child === null || child === undefined) continue;
    if (typeof child === "string") {
      el.appendChild(document.createTextNode(child));
    } else {
      el.appendChild(child);
    }
  }
  return el;
}

/** Remove all child nodes safely without using innerHTML. */
export function clearNode(node: Node): void {
  while (node.firstChild) {
    node.removeChild(node.firstChild);
  }
}

export interface FailureBannerInfo {
  severity: "error" | "warning";
  title: string;
  detail: string;
  runId?: string;
  fix?: string;
}

/**
 * Inspect an ftern envelope for identity failures, breaks, errors, or unverified sources
 * (`confidence_min < 1`) so components ALWAYS render failures before data (ui_components_spec §5.4).
 */
export function extractFailure(env: FternEnvelope | null | undefined): FailureBannerInfo | null {
  if (!env) return null;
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
  const runId =
    (typeof env.cite?.run_id === "string" && env.cite.run_id) ||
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

/** Render a failures-first alert banner (text-only, accessible role="alert"). */
export function renderFailureBanner(info: FailureBannerInfo): HTMLElement {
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

/** Format a citation string for copying a value (ui_components_spec §5.7). */
export function formatCitation(value: string, cite?: Record<string, unknown>, version?: string): string {
  const parts: string[] = [];
  if (cite?.run_id) parts.push(`run_id=${String(cite.run_id)}`);
  if (cite?.query) parts.push(`query=${String(cite.query)}`);
  if (version) parts.push(`version=${version}`);
  if (cite?.model_hash) parts.push(`model=${String(cite.model_hash).slice(0, 12)}`);
  if (cite?.as_recorded) parts.push(`as_recorded=${String(cite.as_recorded)}`);
  return parts.length > 0 ? `${value} [${parts.join("; ")}]` : value;
}

/** Copy text to clipboard if available, silently ignoring restricted environments. */
export async function copyText(text: string): Promise<boolean> {
  try {
    if (globalThis.navigator?.clipboard?.writeText) {
      await globalThis.navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // ignore clipboard errors in headless/sandboxed frames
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

let sharedSheet: CSSStyleSheet | null = null;

/** Attach the shared stylesheet to a ShadowRoot without inline <style> tags (CSP safe). */
export function attachStyles(shadow: ShadowRoot): void {
  if (typeof CSSStyleSheet !== "undefined" && "adoptedStyleSheets" in shadow) {
    if (!sharedSheet) {
      sharedSheet = new CSSStyleSheet();
      sharedSheet.replaceSync(COMPONENT_CSS);
    }
    shadow.adoptedStyleSheets = [sharedSheet];
  }
}

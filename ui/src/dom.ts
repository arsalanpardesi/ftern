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
  font-family: var(--ftern-font, -apple-system, BlinkMacSystemFont, "SF Pro Text", "SF Pro Display", "Helvetica Neue", system-ui, sans-serif);
  font-size: var(--ftern-font-size, 13px);
  color: var(--ftern-text, #1d1d1f);
  background: transparent;
  box-sizing: border-box;
  -webkit-font-smoothing: antialiased;
  -moz-osx-font-smoothing: grayscale;
}
*, *::before, *::after { box-sizing: border-box; }
.ftern-card {
  border: 1px solid var(--ftern-border, rgba(0, 0, 0, 0.07));
  border-radius: var(--ftern-radius, 16px);
  padding: 18px 20px;
  background: var(--ftern-surface, #ffffff);
  box-shadow: var(--ftern-shadow, 0 2px 10px rgba(0, 0, 0, 0.035), 0 1px 2px rgba(0, 0, 0, 0.025));
  transition: box-shadow 0.2s ease, border-color 0.2s ease;
}
.ftern-card:hover {
  box-shadow: var(--ftern-shadow-hover, 0 6px 20px rgba(0, 0, 0, 0.055), 0 1px 3px rgba(0, 0, 0, 0.03));
}
.ftern-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 10px;
  margin-bottom: 12px;
  flex-wrap: wrap;
}
.ftern-title {
  font-family: var(--ftern-font-display, -apple-system, BlinkMacSystemFont, "SF Pro Display", "SF Pro Text", system-ui, sans-serif);
  font-weight: 600;
  font-size: 15px;
  letter-spacing: -0.015em;
  margin: 0;
  color: var(--ftern-text, #1d1d1f);
}
.ftern-subtitle, .ftern-meta {
  font-size: 11.5px;
  color: var(--ftern-muted, #6e6e73);
}
.ftern-notes {
  font-size: 12.5px;
  color: var(--ftern-muted, #6e6e73);
  margin: -4px 0 12px 0;
  line-height: 1.45;
}
.ftern-state {
  padding: 24px 16px;
  text-align: center;
  color: var(--ftern-muted, #6e6e73);
  font-size: 13px;
}
.ftern-banner {
  padding: 12px 14px;
  border-radius: 12px;
  margin-bottom: 14px;
  font-size: 12.5px;
  line-height: 1.45;
}
.ftern-banner-error {
  background: var(--ftern-error-bg, rgba(215, 0, 21, 0.07));
  border: 1px solid var(--ftern-error-border, rgba(215, 0, 21, 0.24));
  color: var(--ftern-error, #b42318);
}
.ftern-banner-warn {
  background: var(--ftern-warn-bg, rgba(201, 52, 0, 0.07));
  border: 1px solid var(--ftern-warn-border, rgba(201, 52, 0, 0.24));
  color: var(--ftern-warn-text, #9a3412);
}
.ftern-banner-meta, .ftern-banner-fix {
  margin-top: 4px;
  font-size: 11.5px;
  opacity: 0.9;
}
.ftern-table-wrap {
  overflow-x: auto;
  max-width: 100%;
  border-radius: 10px;
}
table.ftern-table {
  width: 100%;
  border-collapse: separate;
  border-spacing: 0;
  font-variant-numeric: tabular-nums;
}
table.ftern-table th, table.ftern-table td {
  padding: 9px 12px;
  border-bottom: 1px solid var(--ftern-divider, rgba(60, 60, 67, 0.09));
  text-align: left;
  white-space: nowrap;
}
table.ftern-table tbody tr:last-child td {
  border-bottom: none;
}
table.ftern-table th {
  font-weight: 600;
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  color: var(--ftern-muted, #6e6e73);
  background: var(--ftern-header-bg, rgba(118, 118, 128, 0.06));
  cursor: pointer;
  user-select: none;
}
table.ftern-table th:first-child { border-top-left-radius: 8px; }
table.ftern-table th:last-child { border-top-right-radius: 8px; }
table.ftern-table td.num, table.ftern-table th.num {
  text-align: right;
}
table.ftern-table tbody tr {
  transition: background 0.12s ease;
}
table.ftern-table tbody tr:hover td {
  background: var(--ftern-row-hover, rgba(0, 113, 227, 0.035));
}
table.ftern-table tr.subtotal td {
  font-weight: 600;
  background: var(--ftern-subtotal-bg, rgba(118, 118, 128, 0.065));
  border-top: 1px solid var(--ftern-border-strong, rgba(60, 60, 67, 0.18));
}
table.ftern-table td.clickable {
  cursor: pointer;
  color: var(--ftern-accent, #0071e3);
}
table.ftern-table td.clickable:hover {
  background: var(--ftern-hover-bg, rgba(0, 113, 227, 0.09));
}
.ftern-blank {
  color: var(--ftern-muted, #aeaeb2);
  font-style: italic;
}
.ftern-actual {
  border-bottom: 2px solid var(--ftern-actual, #0071e3);
}
.ftern-forecast {
  border-bottom: 2px dashed var(--ftern-forecast, #248a3d);
}
.ftern-badge {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
}
.ftern-badge-actual {
  background: var(--ftern-actual-bg, rgba(0, 113, 227, 0.11));
  color: var(--ftern-actual, #0071e3);
}
.ftern-badge-forecast {
  background: var(--ftern-forecast-bg, rgba(36, 138, 61, 0.12));
  color: var(--ftern-forecast, #1f7a34);
}
.ftern-badge-ok {
  background: var(--ftern-ok-bg, rgba(36, 138, 61, 0.12));
  color: var(--ftern-positive, #1f7a34);
}
.ftern-badge-fail {
  background: var(--ftern-fail-bg, rgba(215, 0, 21, 0.11));
  color: var(--ftern-negative, #c81e1e);
}
.ftern-badge-warn {
  background: var(--ftern-warn-badge-bg, rgba(201, 52, 0, 0.11));
  color: var(--ftern-warn-text, #b45309);
}
.ftern-positive { color: var(--ftern-positive, #1f7a34); }
.ftern-negative { color: var(--ftern-negative, #c81e1e); }
.ftern-kpi-val {
  font-family: var(--ftern-font-display, -apple-system, BlinkMacSystemFont, "SF Pro Display", system-ui, sans-serif);
  font-size: 32px;
  font-weight: 700;
  letter-spacing: -0.03em;
  font-variant-numeric: tabular-nums;
  line-height: 1.15;
  color: var(--ftern-text, #1d1d1f);
  cursor: pointer;
}
.ftern-kpi-sub {
  margin-top: 8px;
  display: flex;
  gap: 10px;
  align-items: center;
  flex-wrap: wrap;
  font-size: 12.5px;
  color: var(--ftern-muted, #6e6e73);
}
.ftern-btn {
  padding: 6px 13px;
  border-radius: 999px;
  border: 1px solid var(--ftern-border-strong, rgba(60, 60, 67, 0.18));
  background: var(--ftern-surface, #ffffff);
  color: var(--ftern-text, #1d1d1f);
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  transition: background 0.15s ease, transform 0.1s ease, opacity 0.15s ease;
}
.ftern-btn:hover:not(:disabled) {
  background: var(--ftern-header-bg, rgba(118, 118, 128, 0.1));
}
.ftern-btn:active:not(:disabled) {
  transform: scale(0.98);
}
.ftern-btn-primary {
  background: var(--ftern-accent, #0071e3);
  border-color: var(--ftern-accent, #0071e3);
  color: #ffffff;
}
.ftern-btn-primary:hover:not(:disabled) {
  background: var(--ftern-accent-hover, #0077ed);
}
.ftern-btn:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}
.ftern-input {
  width: 100%;
  min-width: 90px;
  padding: 6px 10px;
  border: 1px solid var(--ftern-border-strong, rgba(60, 60, 67, 0.2));
  border-radius: 8px;
  font: inherit;
  font-variant-numeric: tabular-nums;
  text-align: right;
  background: var(--ftern-input-bg, rgba(118, 118, 128, 0.04));
  color: var(--ftern-text, #1d1d1f);
  transition: border-color 0.15s ease, box-shadow 0.15s ease;
}
.ftern-input:focus {
  outline: none;
  border-color: var(--ftern-accent, #0071e3);
  box-shadow: 0 0 0 3px rgba(0, 113, 227, 0.16);
}
.ftern-input-pending {
  border-color: var(--ftern-accent, #0071e3);
  background: var(--ftern-pending-bg, rgba(0, 113, 227, 0.08));
}
.ftern-input-held {
  background: var(--ftern-warn-bg, rgba(201, 52, 0, 0.08));
}
.ftern-toolbar {
  display: flex;
  gap: 8px;
  align-items: center;
  flex-wrap: wrap;
  margin-top: 12px;
}
.ftern-select {
  padding: 5px 10px;
  border: 1px solid var(--ftern-border-strong, rgba(60, 60, 67, 0.18));
  border-radius: 9px;
  font: inherit;
  font-size: 12.5px;
  background: var(--ftern-surface, #ffffff);
  color: var(--ftern-text, #1d1d1f);
  cursor: pointer;
}
.ftern-tree-list {
  list-style: none;
  margin: 0;
  padding-left: 18px;
}
.ftern-tree-root {
  padding-left: 0;
}
.ftern-tree-item {
  padding: 6px 0 6px 10px;
  border-left: 2px solid var(--ftern-divider, rgba(60, 60, 67, 0.12));
  margin-bottom: 4px;
}
.ftern-stamp-bar {
  display: flex;
  gap: 14px;
  flex-wrap: wrap;
  font-size: 11.5px;
  color: var(--ftern-muted, #6e6e73);
  padding: 10px 14px;
  background: var(--ftern-surface, #ffffff);
  border: 1px solid var(--ftern-border, rgba(0, 0, 0, 0.07));
  border-radius: 12px;
  margin-top: 4px;
}
.ftern-view-header {
  margin-bottom: 16px;
}
.ftern-view-params {
  display: flex;
  gap: 14px;
  flex-wrap: wrap;
  align-items: center;
  margin-bottom: 16px;
  padding: 12px 16px;
  background: var(--ftern-surface, #ffffff);
  border: 1px solid var(--ftern-border, rgba(0, 0, 0, 0.07));
  border-radius: 14px;
  box-shadow: var(--ftern-shadow, 0 2px 10px rgba(0, 0, 0, 0.03));
}
.ftern-view-row {
  display: grid;
  gap: 16px;
  margin-bottom: 16px;
}
@media (max-width: 820px) {
  .ftern-view-row {
    grid-template-columns: minmax(0, 1fr) !important;
  }
}
.ftern-drawer {
  margin-top: 16px;
  margin-bottom: 16px;
  padding: 16px 18px;
  border: 1px solid var(--ftern-accent, #0071e3);
  border-radius: 16px;
  background: var(--ftern-surface, #ffffff);
  box-shadow: 0 8px 28px rgba(0, 113, 227, 0.10);
}
.ftern-confirm {
  margin-top: 12px;
  padding: 12px 14px;
  border: 1px solid rgba(0, 113, 227, 0.3);
  border-radius: 12px;
  background: var(--ftern-pending-bg, rgba(0, 113, 227, 0.06));
  font-size: 12.5px;
  line-height: 1.5;
}
.ftern-chart-svg {
  width: 100%;
  height: auto;
  display: block;
}
.ftern-legend {
  display: flex;
  gap: 10px;
  align-items: center;
  font-size: 11px;
  color: var(--ftern-muted, #6e6e73);
  margin-top: 8px;
}
.ftern-stamp-footer { margin-top: 10px; padding-top: 8px; border-top: 1px solid var(--ftern-divider, rgba(60, 60, 67, 0.07)); }
.ftern-audit-badge { margin-bottom: 10px; }
.ftern-picker-label { display: inline-flex; align-items: center; gap: 8px; font-size: 12.5px; font-weight: 500; }
.ftern-view-title { font-size: 24px; font-weight: 700; letter-spacing: -0.025em; }
.ftern-view-desc { font-size: 13.5px; color: var(--ftern-muted, #6e6e73); margin-top: 4px; display: block; }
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

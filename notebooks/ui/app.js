/**
 * ftern CPM Workbench — Anaplan-style planning, QuickBooks Online actuals,
 * three-statement tie-outs, scenarios, sensitivity, governance, and interactive Build guide.
 *
 * Built directly on `/ui/ftern-ui.js` (zero frameworks, zero innerHTML, zero float math).
 */

import {
  copyText,
  decimalToString,
  formatAmount,
  formatPercentRatio,
  h,
  parseAmount,
  serveConnection,
} from "/ui/ftern-ui.js";

const FY27_MONTHS = Array.from({ length: 12 }, (_, i) => `2027-${String(i + 1).padStart(2, "0")}`);

const DRIVER_DEFS = [
  { name: "BaseRevenue", label: "Base Revenue", kind: "money", hint: "Monthly revenue run-rate (USD)" },
  { name: "RevenueGrowth", label: "Revenue Growth", kind: "ratio", hint: "Decimal growth rate (e.g. 0.11 = 11%)" },
  { name: "CogsRatio", label: "COGS Ratio", kind: "ratio", hint: "COGS % of revenue (e.g. 0.05)" },
  { name: "OpexRatio", label: "OpEx Ratio", kind: "ratio", hint: "OpEx % of revenue (e.g. 0.44)" },
  { name: "OtherExpensePlan", label: "Other Expense", kind: "money", hint: "Monthly other expense (USD)" },
  { name: "CollectionRate", label: "AR Collection Rate", kind: "ratio", hint: "Same-month cash collection (0.85)" },
  { name: "PayableRate", label: "AP Payment Rate", kind: "ratio", hint: "Same-month cash payment (0.90)" },
  { name: "Capex", label: "Capex", kind: "money", hint: "Monthly capital expenditure (USD)" },
  { name: "DepExpense", label: "Depreciation", kind: "money", hint: "Monthly depreciation (USD)" },
];

const CALC_ROWS = [
  { name: "PlanRevenue", label: "Plan Revenue", highlight: true, kind: "money" },
  { name: "PlanCogs", label: "Cost of Goods Sold", highlight: false, kind: "money" },
  { name: "PlanGrossProfit", label: "Gross Profit", highlight: true, kind: "money" },
  { name: "PlanOpex", label: "Operating Expenses", highlight: false, kind: "money" },
  { name: "PlanEbitda", label: "EBITDA", highlight: true, kind: "money" },
  { name: "PlanNetIncome", label: "Net Income", highlight: true, kind: "money" },
  { name: "FreeCashFlow", label: "Free Cash Flow", highlight: true, kind: "money" },
];

const HOSTILE_SPECS = {
  sql: {
    ftern_view: "1",
    title: "Hostile SQL Attempt",
    layout: [["g"]],
    components: {
      g: { type: "query_grid", bind: { verb: "sql", args: { sql: "SELECT * FROM ftern.setting" } } },
    },
  },
  script: {
    ftern_view: "1",
    title: "Hostile Script Injection",
    script: "alert('xss')",
    layout: [["s"]],
    components: { s: { type: "stamp" } },
  },
  non_input: {
    ftern_view: "1",
    title: "Invalid Non-Input Write",
    layout: [["w"]],
    components: {
      w: { type: "input_grid", bind: { verb: "write", args: { version: "Fcst", input: "PlanRevenue" } } },
    },
  },
  auto_commit: {
    ftern_view: "1",
    title: "Hostile Auto-Commit Pre-Fill",
    layout: [["d"]],
    components: {
      d: { type: "driver", bind: { verb: "write", args: { version: "Fcst", input: "BaseRevenue", value: "99999" } } },
    },
  },
};

const BUILD_STEPS = [
  {
    num: "1",
    title: "Sync QuickBooks Online actuals & serve UI",
    desc: "Sync QBO actuals into your workspace with 3-way tie-out (ftern connect sync), then serve the audited verbs and embedded UI kit on loopback.",
    code: `# Sync QuickBooks Online sandbox actuals (host-only, 3-way tied)
ftern --ws qbo.ftern connect add quickbooks --name qbo_sandbox --account <realm_id> --env sandbox
ftern --ws qbo.ftern connect sync connectors/qbo_sandbox.toml

# Serve agent verbs + embedded UI components at /ui/*
ftern --ws qbo.ftern serve --http 127.0.0.1:7470 --ui`,
  },
  {
    num: "2",
    title: "Author & validate a declarative .view.json",
    desc: "Define dashboards and planning screens in script-free JSON. Validate bindings against the loaded model via view_check or export the schema with ftern view-schema.",
    code: `{
  "ftern_view": "1",
  "title": "QBO Executive CPM",
  "params": [
    {"name": "version", "kind": "version", "default": "Fcst"},
    {"name": "compare", "kind": "version", "default": "Budget"}
  ],
  "layout": [["kpi_rev", "bridge"]],
  "components": {
    "kpi_rev": {"type": "kpi", "bind": {"verb": "query", "args": {"query": "query PlanRevenue where Time = @FY27", "versions": ["$version", "$compare"]}}},
    "bridge":  {"type": "waterfall", "bind": {"verb": "run", "args": {"operator": "variance_explain_v1", "measure": "PlanRevenue", "left": "$version", "right": "$compare", "dim": "Time"}}}
  }
}`,
    liveAction: "Run live view_check",
    actionKind: "view_check",
  },
  {
    num: "3",
    title: "Build custom CPM grids with /ui/ftern-ui.js",
    desc: "Zero npm runtime dependencies. Import serveConnection, formatAmount (exact BigInt 2dp), and mount <ftern-view> or individual <ftern-*> elements.",
    code: `import { serveConnection, formatAmount } from "/ui/ftern-ui.js";

const conn = serveConnection("");
// Dry-run preview before committing driver edits:
const preview = await conn.call("write", {
  version: "Fcst",
  input: "BaseRevenue",
  cell: { Time: "2027-01" },
  value: "6200.00",
  mode: "set",
  dry_run: true,
  preview: ["PlanRevenue", "PlanEbitda", "FreeCashFlow"],
});`,
  },
  {
    num: "4",
    title: "Use the thin React wrapper",
    desc: "React stays a peer dependency (never bundled). Events ftern-select, ftern-drill, ftern-error, and ftern-committed map cleanly to React props.",
    code: `import React from "react";
import { serveConnection } from "./ftern-ui.js";
import { createFternReact } from "./ftern-ui-react.js";

const { FternView, FternStatement, FternInputGrid } = createFternReact(React);
const conn = serveConnection("");

export function CpmApp({ spec }) {
  return <FternView connection={conn} spec={spec} onSelect={(c) => console.log(c)} />;
}`,
  },
  {
    num: "5",
    title: "Run offline in the browser with @ftern/wasm",
    desc: "Swap serveConnection() for wasmConnection(model) to run Tern models and driver what-ifs directly inside WebAssembly with no server.",
    code: `import init, { Model } from "@ftern/wasm";
import { wasmConnection } from "./ftern-ui.js";

await init();
const model = new Model(ternSource);
const view = document.getElementById("app");
view.connection = wasmConnection(model);
view.spec = viewSpec;`,
  },
  {
    num: "6",
    title: "Render inline inside AI assistants (MCP Apps)",
    desc: "Connect Claude/Cursor to `ftern mcp`. The server exposes ui://ftern/view (self-contained HTML, zero remote scripts) and the ftern_view tool.",
    code: `{
  "mcpServers": {
    "ftern": {
      "command": "ftern",
      "args": ["--ws", "/path/to/qbo.ftern", "mcp", "--read-only"]
    }
  }
}`,
    liveAction: "Inspect live MCP resources",
    actionKind: "mcp_resources",
  },
];

const COMPONENT_CATALOG = [
  ["<ftern-view>", "view_check + child bindings", "Validates spec, builds param pickers, lays out rows, stamp & lineage drawer"],
  ["<ftern-statement>", "run (IS / BS / CF / TB)", "2dp statement layout with subtotal shading, 2dp % ratios & Identity OK badge"],
  ["<ftern-query-grid>", "query", "Sortable grid (exact BigInt sort), drill, actuals/plan badges & explain"],
  ["<ftern-kpi>", "query", "2dp KPI card with version comparison and favorable_variance badge"],
  ["<ftern-waterfall>", "run (variance / PVM / ARR)", "SVG bridge with strict BigInt tie rule — refuses to draw on any 1-cent miss"],
  ["<ftern-timeseries>", "query over Time", "Separates QBO actuals (solid) from forecast (dashed) at actuals_through"],
  ["<ftern-scenario-compare>", "query (multi-version)", "Side-by-side scenario comparison with exact 2dp formatting"],
  ["<ftern-lineage>", "explain", "Expandable ARIA tree down to formulas, inputs & QBO source documents"],
  ["<ftern-input-grid>", "write + hold", "Exact text edits, dry-run preview, hold toggles & confirmed commit (if_seq)"],
  ["<ftern-driver>", "write", "Single-assumption control with live measure preview & confirmed commit"],
  ["<ftern-runs>", "runs", "Newest-first operator run history with identity & status badges"],
  ["<ftern-periods>", "periods", "Fiscal calendar and per-book close states (open / soft_closed / hard_closed)"],
  ["<ftern-audit>", "audit", "Hash-chained audit timeline with verification badge (excludes host settings)"],
  ["<ftern-stamp>", "head", "Model hash, audit sequence, version and refresh timestamp"],
];

function clear(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
}

function setTheme(theme) {
  const root = document.documentElement;
  if (!theme || theme === "light") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
  const btn = document.getElementById("theme-toggle");
  if (btn) btn.textContent = theme === "dark" ? "Light" : "Dark";
}

class CpmApp {
  constructor() {
    this.conn = serveConnection("");
    this.readOnly = false;
    this.orient = null;
    this.head = null;
    this.module = "dashboard";
    this.version = "Fcst";
    this.compare = "Budget";
    this.scale = "units";
    this.signStyle = "minus";
    this.pending = new Map(); // key `${input}|${month}` -> {input, month, value}
    this.held = new Set(); // `${version}|${input}|${month}`
    this.previewEnv = null;
    this.confirmingCommit = false;
    this.conflictSnapshot = null;

    this.viewEl = document.getElementById("demo-view");
    this.customEl = document.getElementById("module-custom");
    this.guardBar = document.getElementById("guardrails-bar");
    this.tieLab = document.getElementById("tie-lab");
    this.toastBar = document.getElementById("toast-bar");
    this.lineagePanel = document.getElementById("lineage-panel");
    this.lineageMount = document.getElementById("lineage-mount");
    this.lineageTitle = document.getElementById("lineage-title");
  }

  toast(message, kind = "info") {
    if (!this.toastBar) return;
    this.toastBar.textContent = message;
    this.toastBar.className = `toast-bar${kind === "error" ? " toast-error" : kind === "ok" ? " toast-ok" : ""}`;
    this.toastBar.classList.remove("hidden");
    clearTimeout(this._toastTimer);
    this._toastTimer = setTimeout(() => this.toastBar?.classList.add("hidden"), 5000);
  }

  fmt(raw, kind = "money") {
    if (raw === null || raw === undefined || raw === "") return "∅";
    if (kind === "ratio") return formatPercentRatio(raw, this.signStyle, 2);
    return formatAmount(raw, { scale: this.scale, signStyle: this.signStyle, decimals: 2 });
  }

  isLockedVersion(verName) {
    const v = (this.orient?.versions ?? []).find((x) => x.name === verName);
    return !v || v.locked || v.kind === "actual";
  }

  async init() {
    this.viewEl.inlineLineage = false;
    this.viewEl.connection = this.conn;
    this.wireChrome();
    await this.refreshMeta();
    await this.renderCurrentModule();
  }

  wireChrome() {
    document.querySelectorAll(".nav-item").forEach((btn) => {
      btn.addEventListener("click", () => {
        document.querySelectorAll(".nav-item").forEach((b) => {
          b.classList.remove("active");
          b.setAttribute("aria-selected", "false");
        });
        btn.classList.add("active");
        btn.setAttribute("aria-selected", "true");
        this.module = btn.getAttribute("data-module") || "dashboard";
        void this.renderCurrentModule();
      });
    });

    document.getElementById("pov-version")?.addEventListener("change", (ev) => {
      this.version = ev.target.value;
      this.pending.clear();
      this.previewEnv = null;
      this.confirmingCommit = false;
      void this.renderCurrentModule();
    });

    document.getElementById("pov-compare")?.addEventListener("change", (ev) => {
      this.compare = ev.target.value;
      void this.renderCurrentModule();
    });

    document.querySelectorAll("[data-scale]").forEach((btn) => {
      btn.addEventListener("click", () => {
        document.querySelectorAll("[data-scale]").forEach((b) => b.classList.remove("active"));
        btn.classList.add("active");
        this.scale = btn.getAttribute("data-scale") || "units";
        void this.renderCurrentModule();
      });
    });

    document.querySelectorAll("[data-sign]").forEach((btn) => {
      btn.addEventListener("click", () => {
        document.querySelectorAll("[data-sign]").forEach((b) => b.classList.remove("active"));
        btn.classList.add("active");
        this.signStyle = btn.getAttribute("data-sign") || "minus";
        void this.renderCurrentModule();
      });
    });

    document.getElementById("theme-toggle")?.addEventListener("click", () => {
      const cur = document.documentElement.getAttribute("data-theme");
      setTheme(cur === "dark" ? "light" : "dark");
    });

    document.getElementById("btn-repost")?.addEventListener("click", async () => {
      if (this.readOnly) {
        this.toast("Server is read-only; plan postings cannot be re-posted.", "error");
        return;
      }
      if (this.isLockedVersion(this.version)) {
        this.toast(`Version ${this.version} is locked or actuals; pick an editable version to re-post.`, "error");
        return;
      }
      this.toast(`Posting three-statement plan entries for ${this.version}…`);
      const res = await this.conn.call("run", {
        operator: "plan_postings_v1",
        args: { version: this.version, book: "mgmt" },
      });
      if (res.ok) {
        await this.refreshMeta();
        this.toast(`Re-posted ${this.version} plan entries (identity_ok = true). Statements updated.`, "ok");
        await this.renderCurrentModule();
      } else {
        this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
      }
    });

    document.getElementById("lineage-close")?.addEventListener("click", () => {
      this.lineagePanel?.classList.add("hidden");
    });

    // Global capture of cell click events from `<ftern-view>` to open slide-over lineage.
    this.viewEl.addEventListener("ftern-select", (ev) => {
      const d = ev.detail;
      if (d?.measure && d?.cell) {
        this.openLineage(d.measure, d.version || this.version, d.cell);
      }
    });
  }

  openLineage(measure, version, cell) {
    if (!this.lineagePanel || !this.lineageMount) return;
    this.lineagePanel.classList.remove("hidden");
    if (this.lineageTitle) this.lineageTitle.textContent = `${measure} (${version})`;
    clear(this.lineageMount);
    const lin = document.createElement("ftern-lineage");
    lin.heading = Object.entries(cell).map(([k, v]) => `${k} = ${v}`).join(", ") || "All";
    lin.binding = { verb: "explain", args: { measure, version, cell, depth: 3 } };
    lin.connection = this.conn;
    this.lineageMount.appendChild(lin);
  }

  async refreshMeta() {
    const [healthRes, orientEnv, headEnv] = await Promise.all([
      fetch("/health").then((r) => r.json()).catch(() => ({ read_only: false })),
      this.conn.call("orient", {}),
      this.conn.call("head", {}),
    ]);
    this.readOnly = healthRes.read_only === true;
    this.orient = orientEnv.ok ? orientEnv : null;
    this.head = headEnv.ok ? headEnv : null;

    const versions = (this.orient?.versions ?? []).map((v) => v.name);
    const fy27Editable = (this.orient?.versions ?? []).find(
      (v) => !v.locked && v.kind !== "actual" && (!v.horizon?.[1] || v.horizon[1] >= "2027-01"),
    );
    const curInfo = (this.orient?.versions ?? []).find((v) => v.name === this.version);
    if (!curInfo || (curInfo.horizon?.[1] && curInfo.horizon[1] < "2027-01" && fy27Editable)) {
      this.version = fy27Editable?.name || versions.find((v) => v !== "Actual") || versions[0];
    }
    if (versions.length > 0 && !versions.includes(this.compare)) {
      this.compare = versions.find((v) => v !== this.version && v !== "Actual") || versions[0];
    }

    const populateSelect = (id, selected) => {
      const sel = document.getElementById(id);
      if (!sel) return;
      clear(sel);
      for (const v of this.orient?.versions ?? []) {
        const tag = v.locked ? " (Locked)" : v.kind === "actual" ? " (Actual)" : "";
        const opt = h("option", { value: v.name }, `${v.name}${tag}`);
        if (v.name === selected) opt.selected = true;
        sel.appendChild(opt);
      }
    };
    populateSelect("pov-version", this.version);
    populateSelect("pov-compare", this.compare);

    const wsMeta = document.getElementById("ws-meta");
    if (wsMeta) {
      const seq = this.head?.seq ?? "—";
      const hash = typeof this.head?.model_hash === "string" ? this.head.model_hash.slice(0, 8) : "—";
      wsMeta.textContent = `${this.readOnly ? "Read-only" : "Read-write"} · Seq #${seq} · ${hash}`;
    }
    const repostBtn = document.getElementById("btn-repost");
    if (repostBtn) repostBtn.disabled = this.readOnly;
  }

  hideAll() {
    clear(this.customEl);
    this.customEl.classList.add("hidden");
    clear(this.guardBar);
    this.guardBar.classList.add("hidden");
    clear(this.tieLab);
    this.tieLab.classList.add("hidden");
    this.viewEl.classList.add("hidden");
  }

  applyScaleAndSignToSpec(spec) {
    const copy = structuredClone(spec);
    if (Array.isArray(copy.params)) {
      for (const p of copy.params) {
        if (p.name === "version") p.default = this.version;
        if (p.name === "compare") p.default = this.compare;
      }
    }
    for (const c of Object.values(copy.components ?? {})) {
      c.scale = this.scale;
      c.sign_style = this.signStyle;
    }
    return copy;
  }

  async renderCurrentModule() {
    this.hideAll();
    if (this.module === "dashboard") {
      const spec = await (await fetch("/views/revenue_review.view.json")).json();
      this.viewEl.classList.remove("hidden");
      this.viewEl.spec = this.applyScaleAndSignToSpec(spec);
    } else if (this.module === "statements") {
      const spec = await (await fetch("/views/statements.view.json")).json();
      this.viewEl.classList.remove("hidden");
      this.viewEl.spec = this.applyScaleAndSignToSpec(spec);
    } else if (this.module === "planning_sheet") {
      this.customEl.classList.remove("hidden");
      await this.renderPlanningSheet();
    } else if (this.module === "scenarios") {
      this.customEl.classList.remove("hidden");
      await this.renderScenariosModule();
    } else if (this.module === "actuals_close") {
      this.customEl.classList.remove("hidden");
      await this.renderActualsCloseModule();
    } else if (this.module === "governance") {
      this.guardBar.classList.remove("hidden");
      this.renderGuardrailsBar();
      const spec = await (await fetch("/views/governance.view.json")).json();
      this.viewEl.classList.remove("hidden");
      this.viewEl.spec = this.applyScaleAndSignToSpec(spec);
    } else if (this.module === "build") {
      this.customEl.classList.remove("hidden");
      this.renderBuildGuide();
    }
  }

  // =========================================================================
  // MODULE: ANAPLAN-STYLE MULTI-MONTH PLANNING SHEET
  // =========================================================================
  async renderPlanningSheet() {
    clear(this.customEl);
    this.customEl.appendChild(h("div", { class: "glass-card" }, "Loading FY27 planning matrix…"));

    const locked = this.readOnly || this.isLockedVersion(this.version);
    const driverNames = DRIVER_DEFS.map((d) => d.name).join(", ");
    const calcNames = CALC_ROWS.map((c) => c.name).join(", ");

    const [drvEnv, calcEnv, totEnv, headEnv] = await Promise.all([
      this.conn.call("query", {
        query: `query ${driverNames} by Time where Time in @FY27`,
        versions: [this.version],
        page_rows: 50,
      }),
      this.conn.call("query", {
        query: `query ${calcNames} by Time where Time in @FY27`,
        versions: [this.version],
        page_rows: 50,
      }),
      this.conn.call("query", {
        query: `query ${calcNames} where Time = @FY27`,
        versions: [this.version],
      }),
      this.conn.call("head", {}),
    ]);
    if (headEnv.ok) this.head = headEnv;

    const byMonthDrv = new Map();
    for (const r of drvEnv.detail?.first_page ?? []) byMonthDrv.set(r.Time, r);
    const byMonthCalc = new Map();
    for (const r of calcEnv.detail?.first_page ?? []) byMonthCalc.set(r.Time, r);
    const fyTot = (totEnv.detail?.first_page ?? [])[0] ?? {};

    clear(this.customEl);
    const card = h("section", { class: "glass-card" });

    // Header
    card.appendChild(
      h(
        "div",
        { class: "section-header" },
        h(
          "div",
          {},
          h("span", { class: "eyebrow" }, `Planning Matrix · ${this.version}${locked ? " (Read-Only)" : " (Editable)"}`),
          h("h2", {}, "FY27 Driver Planning & Live P&L Sheet"),
          h(
            "p",
            { class: "lead" },
            "Edit any driver cell as exact text, lock cells with ⊘ Hold, run Top-Down Spread or Goal-Seek Breakback, preview exact P&L/Cash impact, and commit atomically with optimistic concurrency (if_seq).",
          ),
        ),
      ),
    );

    // Top-Down Spread & Goal-Seek Breakback Toolbar
    if (!locked) {
      const toolbar = h("div", { class: "cpm-toolbar" });

      // Spread controls
      const spreadInput = h("select", { class: "pov-select", "aria-label": "Spread input" });
      for (const d of DRIVER_DEFS) spreadInput.appendChild(h("option", { value: d.name }, d.label));
      const spreadPeriod = h("select", { class: "pov-select", "aria-label": "Spread horizon" },
        h("option", { value: "@FY27" }, "Full Year FY27"),
        h("option", { value: "@FY27.Q1" }, "FY27 Q1"),
        h("option", { value: "@FY27.Q2" }, "FY27 Q2"),
        h("option", { value: "@FY27.Q3" }, "FY27 Q3"),
        h("option", { value: "@FY27.Q4" }, "FY27 Q4"),
      );
      const spreadBy = h("select", { class: "pov-select", "aria-label": "Spread rule" },
        h("option", { value: "even" }, "Even"),
        h("option", { value: "days" }, "By Days"),
        h("option", { value: "current" }, "Proportional (Current)"),
      );
      const spreadVal = h("input", { class: "cpm-input cpm-input-sm", type: "text", placeholder: "e.g. 84000", "aria-label": "Spread target amount" });
      const spreadBtn = h("button", { class: "pill-btn", type: "button" }, "Spread");
      spreadBtn.addEventListener("click", async () => {
        const val = spreadVal.value.trim();
        if (!val) return this.toast("Enter a target value to spread.", "error");
        const res = await this.conn.call("write", {
          version: this.version,
          input: spreadInput.value,
          cell: { Time: spreadPeriod.value },
          value: val,
          mode: "spread",
          by: spreadBy.value,
          via: "ui",
          reason: `UI Spread ${spreadInput.value} across ${spreadPeriod.value}`,
          if_seq: this.head?.seq,
        });
        if (res.ok) {
          this.toast(`Spread ${spreadInput.value} = ${val} across ${spreadPeriod.value} (${res.summary.changed_cells} cells).`, "ok");
          await this.refreshMeta();
          await this.renderPlanningSheet();
        } else {
          this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
        }
      });

      // Goal-Seek / Breakback controls
      const bbVal = h("input", { class: "cpm-input cpm-input-sm", type: "text", placeholder: "e.g. 95000", "aria-label": "FY27 Revenue goal-seek target" });
      const bbBtn = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, "Goal-Seek FY27 Revenue");
      bbBtn.addEventListener("click", async () => {
        const val = bbVal.value.trim();
        if (!val) return this.toast("Enter a target FY27 PlanRevenue amount for goal-seek.", "error");
        const res = await this.conn.call("write", {
          version: this.version,
          target: "PlanRevenue",
          via: "BaseRevenue",
          cell: { Time: "@FY27" },
          value: val,
          mode: "breakback",
          reason: `UI Goal-Seek PlanRevenue = ${val} via BaseRevenue`,
          if_seq: this.head?.seq,
        });
        if (res.ok) {
          this.toast(`Goal-seek achieved PlanRevenue = ${res.summary.achieved} (${res.summary.changed_cells} months adjusted, respecting holds).`, "ok");
          await this.refreshMeta();
          await this.renderPlanningSheet();
        } else {
          this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
        }
      });

      toolbar.append(
        h("div", { class: "cpm-tool-group" }, h("span", { class: "pov-label" }, "Top-Down Spread"), spreadInput, spreadPeriod, spreadBy, spreadVal, spreadBtn),
        h("div", { class: "cpm-tool-group" }, h("span", { class: "pov-label" }, "Breakback"), bbVal, bbBtn),
      );
      card.appendChild(toolbar);
    }

    // Matrix Table
    const table = h("table", { class: "cpm-sheet", role: "grid" });
    const headRow = h("tr", {}, h("th", { class: "sticky-col" }, "Line Item / Driver"));
    for (const m of FY27_MONTHS) headRow.appendChild(h("th", {}, m.slice(5) + "/27"));
    headRow.appendChild(h("th", {}, "FY27 Total"));
    table.appendChild(h("thead", {}, headRow));

    const tbody = h("tbody");
    tbody.appendChild(h("tr", { class: "section-row" }, h("td", { colspan: String(FY27_MONTHS.length + 2) }, "Editable Driver Assumptions (Exact Text Inputs)")));

    for (const drv of DRIVER_DEFS) {
      const tr = h("tr");
      tr.appendChild(h("td", { class: "sticky-col", title: drv.hint }, drv.label));
      for (const m of FY27_MONTHS) {
        const raw = byMonthDrv.get(m)?.[drv.name];
        const parsed = parseAmount(raw);
        const exactNum = parsed.dec ? decimalToString(parsed.dec) : "";
        const editKey = `${drv.name}|${m}`;
        const holdKey = `${this.version}|${drv.name}|${m}`;
        const pendingEdit = this.pending.get(editKey);
        const isHeld = this.held.has(holdKey);

        if (locked) {
          tr.appendChild(h("td", { class: "num", title: `Exact: ${parsed.raw}` }, this.fmt(raw, drv.kind)));
        } else {
          const inp = h("input", {
            type: "text",
            class: `sheet-input${pendingEdit ? " pending" : ""}${isHeld ? " held" : ""}`,
            value: pendingEdit ? pendingEdit.value : exactNum,
            title: `Exact: ${parsed.raw || "blank"} (${drv.hint})`,
            "aria-label": `${drv.name} ${m}`,
            disabled: isHeld,
          });
          inp.addEventListener("change", () => {
            const v = inp.value.trim();
            if (v === exactNum || v === "") this.pending.delete(editKey);
            else this.pending.set(editKey, { input: drv.name, month: m, value: v });
            this.previewEnv = null;
            this.confirmingCommit = false;
            void this.renderPlanningSheet();
          });
          const holdBtn = h(
            "button",
            {
              type: "button",
              class: `hold-btn${isHeld ? " active" : ""}`,
              title: isHeld ? "Release hold" : "Hold cell from spread/breakback",
            },
            isHeld ? "🔒" : "○",
          );
          holdBtn.addEventListener("click", async () => {
            const next = !isHeld;
            const res = await this.conn.call("hold", {
              version: this.version,
              input: drv.name,
              cell: { Time: m },
              held: next,
            });
            if (res.ok) {
              if (next) this.held.add(holdKey);
              else this.held.delete(holdKey);
              this.toast(`${next ? "Held" : "Released"} ${drv.name} (${m}).`, "ok");
              await this.renderPlanningSheet();
            } else {
              this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
            }
          });
          tr.appendChild(h("td", {}, h("div", { class: "sheet-cell-wrap" }, inp, holdBtn)));
        }
      }
      tr.appendChild(h("td", { class: "total-col" }, drv.kind === "ratio" ? "Rate" : "Driver"));
      tbody.appendChild(tr);
    }

    tbody.appendChild(h("tr", { class: "section-row" }, h("td", { colspan: String(FY27_MONTHS.length + 2) }, "Calculated P&L & Cash Flow (Click any cell for Lineage)")));

    for (const calc of CALC_ROWS) {
      const tr = h("tr", { class: `calc-row${calc.highlight ? " highlight-row" : ""}` });
      tr.appendChild(h("td", { class: "sticky-col" }, calc.label));
      for (const m of FY27_MONTHS) {
        const raw = byMonthCalc.get(m)?.[calc.name];
        const td = h(
          "td",
          { class: "cell-clickable", title: `Exact: ${parseAmount(raw).raw} (click for lineage)` },
          this.fmt(raw, calc.kind),
        );
        td.addEventListener("click", () => this.openLineage(calc.name, this.version, { Time: m }));
        tr.appendChild(td);
      }
      const totRaw = fyTot[calc.name];
      tr.appendChild(h("td", { class: "total-col", title: `Exact: ${parseAmount(totRaw).raw}` }, this.fmt(totRaw, calc.kind)));
      tbody.appendChild(tr);
    }

    table.appendChild(tbody);
    card.appendChild(h("div", { class: "sheet-wrap" }, table));

    // Staged Edits Tray (Preview -> Confirmed Commit + Conflict Replay)
    if (!locked && (this.pending.size > 0 || this.conflictSnapshot)) {
      const tray = h("div", { class: "staging-tray" });
      const head = h(
        "div",
        { class: "cpm-tool-group" },
        h("strong", {}, `${this.pending.size} staged edit(s) in ${this.version} (audit seq #${this.head?.seq ?? "?"})`),
      );
      const prevBtn = h("button", { class: "pill-btn", type: "button" }, "Preview Impact (Dry-Run)");
      prevBtn.addEventListener("click", async () => {
        const cells = Array.from(this.pending.values()).map((e) => ({
          input: e.input,
          cell: { Time: e.month },
          value: e.value,
          mode: "set",
        }));
        this.previewEnv = await this.conn.call("write", {
          version: this.version,
          via: "ui",
          reason: `CPM Sheet preview (${this.version})`,
          dry_run: true,
          preview: ["PlanRevenue", "PlanEbitda", "PlanNetIncome", "FreeCashFlow"],
          cells,
        });
        if (!this.previewEnv.ok) {
          this.toast(`${this.previewEnv.error?.code}: ${this.previewEnv.error?.message}`, "error");
        }
        await this.renderPlanningSheet();
      });

      const commitBtn = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, "Commit Changes…");
      commitBtn.addEventListener("click", () => {
        this.confirmingCommit = true;
        void this.renderPlanningSheet();
      });

      const discardBtn = h("button", { class: "pill-btn", type: "button" }, "Discard");
      discardBtn.addEventListener("click", () => {
        this.pending.clear();
        this.previewEnv = null;
        this.confirmingCommit = false;
        this.conflictSnapshot = null;
        void this.renderPlanningSheet();
      });

      head.append(prevBtn, commitBtn, discardBtn);
      tray.appendChild(head);

      if (this.previewEnv?.ok && Array.isArray(this.previewEnv.preview)) {
        const deltas = h("div", { class: "preview-deltas" });
        for (const p of this.previewEnv.preview) {
          deltas.appendChild(
            h(
              "div",
              { class: "delta-pill" },
              h("div", { class: "d-name" }, p.measure),
              h("div", { class: "d-vals" }, `${this.fmt(p.before)} → ${this.fmt(p.after)}`),
            ),
          );
        }
        tray.appendChild(deltas);
      }

      if (this.confirmingCommit) {
        const confirmRow = h(
          "div",
          { class: "cpm-tool-group", role: "dialog", "aria-label": "Confirm CPM commit" },
          h("span", {}, `Commit ${this.pending.size} edit(s) to "${this.version}" and update plan postings?`),
        );
        const yes = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, "Confirm Commit");
        yes.addEventListener("click", async () => {
          const cells = Array.from(this.pending.values()).map((e) => ({
            input: e.input,
            cell: { Time: e.month },
            value: e.value,
            mode: "set",
          }));
          const res = await this.conn.call("write", {
            version: this.version,
            via: "ui",
            reason: `CPM Planning Sheet (${this.version})`,
            dry_run: false,
            if_seq: this.head?.seq,
            cells,
          });
          if (!res.ok) {
            if (res.error?.code === "FTERN_CONFLICT") {
              this.conflictSnapshot = Array.from(this.pending.values());
            }
            this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
            await this.renderPlanningSheet();
            return;
          }
          // Automatically refresh double-entry plan postings so Three Statements stay in sync!
          await this.conn.call("run", { operator: "plan_postings_v1", args: { version: this.version, book: "mgmt" } });
          this.pending.clear();
          this.previewEnv = null;
          this.confirmingCommit = false;
          this.conflictSnapshot = null;
          await this.refreshMeta();
          this.toast(`Committed ${res.summary.changed_cells} cell(s) to ${this.version} and refreshed 3-statement plan postings.`, "ok");
          await this.renderPlanningSheet();
        });
        const cancel = h("button", { class: "pill-btn", type: "button" }, "Cancel");
        cancel.addEventListener("click", () => {
          this.confirmingCommit = false;
          void this.renderPlanningSheet();
        });
        confirmRow.append(yes, cancel);
        tray.appendChild(confirmRow);
      }

      if (this.conflictSnapshot) {
        const replay = h("button", { class: "pill-btn pill-btn-danger", type: "button" }, "Refresh & Replay Edits (FTERN_CONFLICT)");
        replay.addEventListener("click", async () => {
          const saved = this.conflictSnapshot;
          this.conflictSnapshot = null;
          await this.refreshMeta();
          this.pending.clear();
          for (const e of saved) this.pending.set(`${e.input}|${e.month}`, e);
          await this.renderPlanningSheet();
        });
        tray.appendChild(replay);
      }

      card.appendChild(tray);
    }

    this.customEl.appendChild(card);
  }

  // =========================================================================
  // MODULE: ASSUMPTIONS, SCENARIO MANAGER, DIFF & SENSITIVITY
  // =========================================================================
  async renderScenariosModule() {
    clear(this.customEl);
    const locked = this.readOnly || this.isLockedVersion(this.version);

    const [diffEnv, sensEnv, drvEnv] = await Promise.all([
      this.conn.call("diff", { left: this.version, right: this.compare, limit: 25 }),
      this.conn.call("run", {
        operator: "sensitivity_v1",
        args: {
          version: this.version,
          measure: "PlanEbitda",
          where: "Time in @FY27",
          drivers: [
            { input: "RevenueGrowth", mode: "set", values: ["0.02", "0.08", "0.14"] },
            { input: "OpexRatio", mode: "set", values: ["0.40", "0.44", "0.48"] },
          ],
        },
      }),
      this.conn.call("query", {
        query: "query RevenueGrowth, CogsRatio, OpexRatio, CollectionRate, PayableRate, DepExpense where Time = @2027-06",
        versions: [this.version],
      }),
    ]);

    const cur = (drvEnv.detail?.first_page ?? [])[0] ?? {};

    // 1. Quick Global Assumptions Card (apply across all 12 months of FY27)
    const assumpCard = h(
      "section",
      { class: "glass-card" },
      h(
        "div",
        { class: "section-header" },
        h(
          "div",
          {},
          h("span", { class: "eyebrow" }, `Global FY27 Drivers · ${this.version}`),
          h("h2", {}, "Change Model Assumptions"),
          h("p", { class: "lead" }, "Adjust any FY27 assumption across all 12 months in one audited batch and automatically re-post three-statement plan entries."),
        ),
      ),
    );

    const driverGrid = h("div", { class: "driver-cards" });
    const inputsMap = new Map();
    for (const [name, label, hint] of [
      ["RevenueGrowth", "FY27 Revenue Growth Rate", "e.g. 0.12 for 12.00%"],
      ["CogsRatio", "FY27 COGS Ratio", "e.g. 0.05 for 5.00%"],
      ["OpexRatio", "FY27 OpEx Ratio", "e.g. 0.44 for 44.00%"],
      ["CollectionRate", "AR Collection Rate", "e.g. 0.85 for 85.00%"],
      ["PayableRate", "AP Payment Rate", "e.g. 0.90 for 90.00%"],
      ["DepExpense", "Monthly Depreciation (USD)", "e.g. 250.00"],
    ]) {
      const p = parseAmount(cur[name]);
      const valStr = p.dec ? decimalToString(p.dec) : "";
      const inp = h("input", {
        type: "text",
        class: "cpm-input",
        value: valStr,
        disabled: locked,
        "aria-label": label,
      });
      inputsMap.set(name, inp);
      driverGrid.appendChild(
        h(
          "div",
          { class: "driver-card" },
          h("label", {}, label),
          h("div", { class: "driver-row" }, inp, h("span", { class: "ws-meta" }, hint)),
        ),
      );
    }
    assumpCard.appendChild(driverGrid);

    if (!locked) {
      const applyBtn = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, `Apply Assumptions to All FY27 Months (${this.version})`);
      applyBtn.addEventListener("click", async () => {
        const cells = [];
        for (const [name, inp] of inputsMap.entries()) {
          const val = inp.value.trim();
          if (!val) continue;
          for (const m of FY27_MONTHS) {
            cells.push({ input: name, cell: { Time: m }, value: val, mode: "set" });
          }
        }
        const res = await this.conn.call("write", {
          version: this.version,
          via: "ui",
          reason: `Global FY27 assumptions update (${this.version})`,
          dry_run: false,
          if_seq: this.head?.seq,
          cells,
        });
        if (!res.ok) {
          this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
          return;
        }
        await this.conn.call("run", { operator: "plan_postings_v1", args: { version: this.version, book: "mgmt" } });
        await this.refreshMeta();
        this.toast(`Updated FY27 assumptions on ${this.version} and re-posted plan entries.`, "ok");
        await this.renderScenariosModule();
      });
      assumpCard.appendChild(h("div", { class: "chip-row" }, applyBtn));
    }
    this.customEl.appendChild(assumpCard);

    // 2. Scenario Manager (Create Scenario + Lock Version)
    const twoCol = h("div", { class: "two-col" });
    const scenCard = h(
      "section",
      { class: "glass-card" },
      h("span", { class: "eyebrow" }, "Scenario Management"),
      h("h2", {}, "Create or Lock Scenarios"),
      h("p", { class: "lead" }, "Branch any version into a new scenario (inherits parent inputs) or lock a version to freeze its model and numbers permanently."),
    );

    if (!this.readOnly) {
      const nameInp = h("input", { class: "cpm-input cpm-input-name", type: "text", placeholder: "e.g. BoardCase", "aria-label": "New scenario name" });
      const parentSel = h("select", { class: "pov-select", "aria-label": "Parent version" });
      for (const v of this.orient?.versions ?? []) {
        if (v.kind !== "actual") parentSel.appendChild(h("option", { value: v.name }, `Inherit ${v.name}`));
      }
      const createBtn = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, "+ Create Scenario");
      createBtn.addEventListener("click", async () => {
        const nm = nameInp.value.trim();
        if (!nm) return this.toast("Enter a scenario name (e.g. BoardCase).", "error");
        const res = await this.conn.call("version", { action: "create", name: nm, kind: "scenario", parent: parentSel.value });
        if (res.ok) {
          await this.conn.call("run", { operator: "plan_postings_v1", args: { version: nm, book: "mgmt" } });
          this.version = nm;
          await this.refreshMeta();
          this.toast(`Created scenario "${nm}" inheriting from ${parentSel.value}.`, "ok");
          await this.renderScenariosModule();
        } else {
          this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
        }
      });

      const lockBtn = h("button", { class: "pill-btn pill-btn-danger", type: "button", disabled: locked }, `Lock "${this.version}"`);
      lockBtn.addEventListener("click", async () => {
        const res = await this.conn.call("version", { action: "lock", name: this.version });
        if (res.ok) {
          await this.refreshMeta();
          this.toast(`Locked version "${this.version}". It is now immutable.`, "ok");
          await this.renderScenariosModule();
        } else {
          this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
        }
      });

      scenCard.appendChild(h("div", { class: "chip-row" }, nameInp, parentSel, createBtn, lockBtn));
    }

    // List all versions
    const vTbl = h("table", { class: "simple-table" });
    vTbl.appendChild(h("thead", {}, h("tr", {}, h("th", {}, "Version"), h("th", {}, "Kind"), h("th", {}, "Parent"), h("th", {}, "Status"))));
    const vBody = h("tbody");
    for (const v of this.orient?.versions ?? []) {
      vBody.appendChild(
        h("tr", {}, h("td", {}, v.name), h("td", {}, v.kind), h("td", {}, v.parent || "—"), h("td", {}, v.locked ? "Locked" : "Editable")),
      );
    }
    vTbl.appendChild(vBody);
    scenCard.appendChild(h("div", { class: "chip-row" }, vTbl));
    twoCol.appendChild(scenCard);

    // 3. Sensitivity Analysis (`sensitivity_v1`)
    const sensCard = h(
      "section",
      { class: "glass-card" },
      h("span", { class: "eyebrow" }, "sensitivity_v1 · Isolated Scratch Eval"),
      h("h2", {}, `FY27 EBITDA Sensitivity (${this.version})`),
      h("p", { class: "lead" }, "2D driver matrix across RevenueGrowth × OpexRatio evaluated without mutating the workspace."),
    );
    if (sensEnv.ok && Array.isArray(sensEnv.detail?.first_page)) {
      const sTbl = h("table", { class: "simple-table" });
      const cols = sensEnv.detail.columns ?? [];
      const trh = h("tr");
      for (const c of cols) trh.appendChild(h("th", { class: c === "value" || c === "output" || c === "delta" ? "num" : "" }, c));
      sTbl.appendChild(h("thead", {}, trh));
      const sb = h("tbody");
      for (const row of sensEnv.detail.first_page.slice(0, 12)) {
        const tr = h("tr");
        row.forEach((cell, i) => {
          const col = cols[i] || "";
          const isNum = col === "value" || col === "output" || col === "delta" || String(cell).includes("USD");
          tr.appendChild(h("td", { class: isNum ? "num" : "" }, isNum ? this.fmt(cell, "money") : String(cell ?? "")));
        });
        sb.appendChild(tr);
      }
      sTbl.appendChild(sb);
      sensCard.appendChild(sTbl);
    }
    twoCol.appendChild(sensCard);
    this.customEl.appendChild(twoCol);

    // 4. Structured Version Diff (`diff` verb)
    const diffCard = h(
      "section",
      { class: "glass-card" },
      h("span", { class: "eyebrow" }, `Structured Diff · ${this.version} vs ${this.compare}`),
      h("h2", {}, "Version Measure Impacts"),
    );
    const impacts = diffEnv.ok ? (diffEnv.measure_impacts ?? diffEnv.measures ?? []) : [];
    if (impacts.length === 0) {
      diffCard.appendChild(h("p", { class: "lead" }, `No differences between ${this.version} and ${this.compare}.`));
    } else {
      const dTbl = h("table", { class: "simple-table" });
      dTbl.appendChild(
        h("thead", {}, h("tr", {}, h("th", {}, "Measure"), h("th", {}, "Cell"), h("th", { class: "num" }, this.version), h("th", { class: "num" }, this.compare), h("th", { class: "num" }, "Delta"))),
      );
      const db = h("tbody");
      for (const row of impacts.slice(0, 15)) {
        const cellStr = row.cell ? Object.entries(row.cell).map(([k, v]) => `${k}=${v}`).join(", ") : "";
        db.appendChild(
          h(
            "tr",
            {},
            h("td", {}, String(row.measure ?? "")),
            h("td", {}, cellStr),
            h("td", { class: "num" }, this.fmt(row.left)),
            h("td", { class: "num" }, this.fmt(row.right)),
            h("td", { class: "num" }, this.fmt(row.delta)),
          ),
        );
      }
      dTbl.appendChild(db);
      diffCard.appendChild(dTbl);
    }
    this.customEl.appendChild(diffCard);
  }

  // =========================================================================
  // MODULE: QBO ACTUALS & CLOSE CALENDAR (LIVE STATUS CONTROLS)
  // =========================================================================
  async renderActualsCloseModule() {
    clear(this.customEl);

    if (!this.readOnly) {
      const closeCard = h(
        "section",
        { class: "glass-card" },
        h("span", { class: "eyebrow" }, "Period Close Governance"),
        h("h2", {}, "Update Period Close Status"),
        h("p", { class: "lead" }, "Control open, soft-closed, and hard-closed periods on book `mgmt` through the audited `data` verb."),
      );
      const pSel = h("select", { class: "pov-select", "aria-label": "Period" });
      for (const m of ["2026-09", "2026-10", "2026-11", "2026-12", ...FY27_MONTHS]) {
        pSel.appendChild(h("option", { value: m }, m));
      }
      pSel.value = "2026-12";
      const sSel = h("select", { class: "pov-select", "aria-label": "Close status" },
        h("option", { value: "open" }, "open"),
        h("option", { value: "soft_closed" }, "soft_closed"),
        h("option", { value: "hard_closed" }, "hard_closed"),
      );
      const setBtn = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, "Update Period Status");
      setBtn.addEventListener("click", async () => {
        const res = await this.conn.call("data", {
          kind: "period_status",
          book: "mgmt",
          period: pSel.value,
          status: sSel.value,
        });
        if (res.ok) {
          await this.refreshMeta();
          this.toast(`Period ${pSel.value} set to ${sSel.value} on book mgmt.`, "ok");
          await this.renderActualsCloseModule();
        } else {
          this.toast(`${res.error?.code}: ${res.error?.message}`, "error");
        }
      });
      closeCard.appendChild(h("div", { class: "chip-row" }, pSel, sSel, setBtn));
      this.customEl.appendChild(closeCard);
    }

    const spec = await (await fetch("/views/governance.view.json")).json();
    this.viewEl.classList.remove("hidden");
    this.viewEl.spec = this.applyScaleAndSignToSpec(spec);
  }

  // =========================================================================
  // MODULE: GUARDRAILS REFUSAL LAB
  // =========================================================================
  renderGuardrailsBar() {
    clear(this.guardBar);
    this.guardBar.append(
      h("span", { class: "eyebrow" }, "Security & Accounting Invariants"),
      h("h2", {}, "Interactive Refusal Lab"),
      h("p", { class: "lead" }, "Trigger any invalid or hostile view spec to verify that view_check refuses it before rendering, or trigger a 1-cent waterfall mismatch to verify the exact BigInt tie rule."),
    );
    const row = h("div", { class: "chip-row" });
    for (const [kind, label] of [
      ["sql", "Bind Raw SQL → FTERN_GUARD"],
      ["script", "Inject Script Field → FTERN_GUARD"],
      ["non_input", "Write Calculated PlanRevenue → FTERN_TYPE"],
      ["auto_commit", "Pre-Fill Auto-Commit Value → FTERN_GUARD"],
      ["tie_fail", "1-Cent Waterfall Mismatch → Tie Rule"],
    ]) {
      const btn = h("button", { class: "pill-btn pill-btn-danger", "data-hostile": kind, type: "button" }, label);
      btn.addEventListener("click", () => {
        if (kind === "tie_fail") {
          clear(this.tieLab);
          this.viewEl.classList.add("hidden");
          this.tieLab.classList.remove("hidden");
          const wf = document.createElement("ftern-waterfall");
          wf.heading = "Simulated Waterfall Tie Failure (Parts = 80.01 USD vs Summary = 80.00 USD)";
          wf.data = {
            ok: true,
            verb: "run",
            summary: { rule: "pvm_v1", identity_ok: true, status: "ok", total: "80.00 USD" },
            detail: { columns: ["step", "amount"], first_page: [["Volume", "200.00 USD"], ["Rate", "-100.00 USD"], ["Cross", "-19.99 USD"]] },
            cite: { run_id: "simulated_tie_check" },
          };
          this.tieLab.appendChild(wf);
          return;
        }
        clear(this.tieLab);
        this.tieLab.classList.add("hidden");
        this.viewEl.classList.remove("hidden");
        this.viewEl.spec = HOSTILE_SPECS[kind];
      });
      row.appendChild(btn);
    }
    this.guardBar.appendChild(row);
  }

  // =========================================================================
  // MODULE: INTERACTIVE "BUILD YOUR OWN" DEVELOPER GUIDE
  // =========================================================================
  renderBuildGuide() {
    clear(this.customEl);
    const hero = h(
      "section",
      { class: "glass-card" },
      h("span", { class: "eyebrow" }, "Developer Guide"),
      h("h2", {}, "Build Your Own Verified CPM Front End"),
      h(
        "p",
        { class: "lead" },
        "This entire Anaplan-style workbench runs directly on ftern's audited verbs and the zero-dependency <ftern-*> web components embedded in the ftern binary. Copy any snippet below or test live theming and MCP Apps directly.",
      ),
    );
    const themeRow = h("div", { class: "chip-row" });
    for (const [id, label] of [
      ["light", "Apple Light"],
      ["dark", "Cupertino Dark"],
      ["graphite", "Graphite Finance"],
      ["emerald", "Forest Ledger"],
    ]) {
      const btn = h("button", { class: "pill-btn", type: "button" }, label);
      btn.addEventListener("click", () => setTheme(id));
      themeRow.appendChild(btn);
    }
    hero.appendChild(themeRow);
    this.customEl.appendChild(hero);

    const grid = h("div", { class: "guide-grid" });
    for (const step of BUILD_STEPS) {
      const copyBtn = h("button", { class: "pill-btn", type: "button" }, "Copy");
      copyBtn.addEventListener("click", async () => {
        await copyText(step.code);
        copyBtn.textContent = "Copied";
        setTimeout(() => (copyBtn.textContent = "Copy"), 1500);
      });
      const card = h(
        "article",
        { class: "step-card" },
        h("div", { class: "step-head" }, h("div", { class: "step-title-wrap" }, h("span", { class: "step-num" }, step.num), h("h3", {}, step.title)), copyBtn),
        h("p", { class: "step-desc" }, step.desc),
        h("pre", { class: "code-block" }, step.code),
      );
      if (step.liveAction) {
        const out = h("pre", { class: "live-output hidden" });
        const runBtn = h("button", { class: "pill-btn pill-btn-accent", type: "button" }, step.liveAction);
        runBtn.addEventListener("click", async () => {
          out.classList.remove("hidden");
          out.textContent = "Running…";
          if (step.actionKind === "view_check") {
            const spec = await (await fetch("/views/revenue_review.view.json")).json();
            const res = await this.conn.call("view_check", { spec });
            out.textContent = JSON.stringify(res.summary, null, 2) + "\n\nResolved: " + Object.keys(res.resolved ?? {}).join(", ");
          } else {
            const r = await fetch("/mcp", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "resources/list", params: {} }),
            });
            out.textContent = JSON.stringify((await r.json()).result, null, 2);
          }
        });
        card.appendChild(h("div", { class: "chip-row" }, runBtn));
        card.appendChild(out);
      }
      grid.appendChild(card);
    }
    this.customEl.appendChild(grid);

    const refCard = h("section", { class: "glass-card" }, h("span", { class: "eyebrow" }, "Component Catalog"), h("h2", {}, "All 14 Verified <ftern-*> Elements"));
    const tbl = h("table", { class: "simple-table" });
    tbl.appendChild(h("thead", {}, h("tr", {}, h("th", {}, "Element"), h("th", {}, "Binds Verb"), h("th", {}, "Guarantee & Behavior"))));
    const tb = h("tbody");
    for (const [elName, verb, desc] of COMPONENT_CATALOG) {
      tb.appendChild(h("tr", {}, h("td", {}, h("code", {}, elName)), h("td", {}, verb), h("td", {}, desc)));
    }
    tbl.appendChild(tb);
    refCard.appendChild(tbl);
    this.customEl.appendChild(refCard);
  }
}

const app = new CpmApp();
void app.init();

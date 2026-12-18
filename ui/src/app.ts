/**
 * Standalone host shell served at `/ui/index.html` by `ftern serve --ui`
 * (ui_components_spec §8, §9).
 *
 * Security:
 * - Zero inline script or style; loaded strictly via `<script type="module" src="/ui/app.js">`.
 * - Optional bearer token is kept in memory only, never persisted to storage.
 */

import { serveConnection, type FternViewElement, type ViewSpec } from "./index.js";

const DEFAULT_OVERVIEW_SPEC: ViewSpec = {
  ftern_view: "1",
  title: "Workspace Overview",
  layout: [["periods"], ["runs", "audit"]],
  components: {
    periods: { type: "periods", title: "Calendar & Close Status", bind: { verb: "periods", args: { limit: 24 } } },
    runs: { type: "runs", title: "Recent Operator Runs", bind: { verb: "runs", args: { limit: 20 } } },
    audit: { type: "audit", title: "Audit Timeline", bind: { verb: "audit", args: { limit: 20 } } },
  },
};

function boot(): void {
  const viewEl = document.getElementById("ftern-root-view") as FternViewElement | null;
  const specArea = document.getElementById("spec-json") as HTMLTextAreaElement | null;
  const renderBtn = document.getElementById("render-spec") as HTMLButtonElement | null;
  const tokenInput = document.getElementById("bearer-token") as HTMLInputElement | null;
  const errorBox = document.getElementById("parse-error") as HTMLElement | null;
  if (!viewEl || !specArea || !renderBtn) return;

  const conn = serveConnection("") as ReturnType<typeof serveConnection> & { setToken?: (t: string) => void };
  viewEl.connection = conn;

  specArea.value = JSON.stringify(DEFAULT_OVERVIEW_SPEC, null, 2);
  viewEl.spec = DEFAULT_OVERVIEW_SPEC;

  const apply = () => {
    if (errorBox) errorBox.textContent = "";
    if (tokenInput && conn.setToken) {
      conn.setToken(tokenInput.value.trim());
    }
    try {
      const parsed = JSON.parse(specArea.value) as ViewSpec;
      viewEl.spec = parsed;
    } catch (err) {
      if (errorBox) {
        errorBox.textContent = `Invalid JSON: ${err instanceof Error ? err.message : String(err)}`;
      }
    }
  };

  renderBtn.addEventListener("click", apply);
}

if (typeof document !== "undefined") {
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", boot);
  } else {
    boot();
  }
}

import { serveConnection } from "./ftern-ui.js";
const DEFAULT_OVERVIEW_SPEC = {
    ftern_view: "1",
    title: "Workspace Overview",
    layout: [["periods"], ["runs", "audit"]],
    components: {
        periods: { type: "periods", title: "Calendar & Close Status", bind: { verb: "periods", args: { limit: 24 } } },
        runs: { type: "runs", title: "Recent Operator Runs", bind: { verb: "runs", args: { limit: 20 } } },
        audit: { type: "audit", title: "Audit Timeline", bind: { verb: "audit", args: { limit: 20 } } },
    },
};
function boot() {
    const viewEl = document.getElementById("ftern-root-view");
    const specArea = document.getElementById("spec-json");
    const renderBtn = document.getElementById("render-spec");
    const tokenInput = document.getElementById("bearer-token");
    const errorBox = document.getElementById("parse-error");
    if (!viewEl || !specArea || !renderBtn)
        return;
    const conn = serveConnection("");
    viewEl.connection = conn;
    specArea.value = JSON.stringify(DEFAULT_OVERVIEW_SPEC, null, 2);
    viewEl.spec = DEFAULT_OVERVIEW_SPEC;
    const apply = () => {
        if (errorBox)
            errorBox.textContent = "";
        if (tokenInput && conn.setToken) {
            conn.setToken(tokenInput.value.trim());
        }
        try {
            const parsed = JSON.parse(specArea.value);
            viewEl.spec = parsed;
        }
        catch (err) {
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
    }
    else {
        boot();
    }
}

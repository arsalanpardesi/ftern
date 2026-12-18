#!/usr/bin/env node
/**
 * Build script for `ui/` (zero runtime dependencies, uses only `typescript`).
 *
 * Produces `ui/dist/`:
 * - `ftern-ui.js`        — single ES module containing decimal, connections, dom, components
 * - `ftern-ui-react.js`  — thin React peer wrapper importing `./ftern-ui.js`
 * - `app.js`             — standalone shell script for `ftern serve --ui`
 * - `index.html`         — host page for `ftern serve --ui` (strict CSP, zero inline script)
 * - `app.css`            — stylesheet for `ftern serve --ui`
 * - `mcp-app.html`       — single self-contained HTML resource for MCP Apps (`ui://ftern/view`)
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DIR = path.dirname(fileURLToPath(import.meta.url));
const BUILD = path.join(DIR, "build");
const DIST = path.join(DIR, "dist");

function findTsc() {
  const candidates = [
    path.join(DIR, "node_modules", ".bin", "tsc"),
    path.join(DIR, "..", "addin", "node_modules", ".bin", "tsc"),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return "tsc";
}

fs.rmSync(BUILD, { recursive: true, force: true });
fs.mkdirSync(DIST, { recursive: true });

// 1. Compile TypeScript with strict checks.
execFileSync(findTsc(), ["-p", path.join(DIR, "tsconfig.json")], { stdio: "inherit" });

function stripLocalImports(code) {
  return code
    .replace(/^import\s+[\s\S]*?from\s+["']\.\/[^"']+["'];\s*$/gm, "")
    .replace(/^export\s+\*\s+from\s+["']\.\/[^"']+["'];\s*$/gm, "");
}

// 2. Concatenate core modules into a single ES module `dist/ftern-ui.js`.
const coreOrder = ["decimal.js", "connections.js", "dom.js", "components.js"];
const coreParts = [
  "// ftern-ui.js — generated from ui/src/*.ts (zero runtime dependencies)\n",
];
for (const f of coreOrder) {
  const raw = fs.readFileSync(path.join(BUILD, f), "utf8");
  coreParts.push(`// --- ${f} ---\n${stripLocalImports(raw).trim()}\n`);
}
coreParts.push("registerElements();\n");
const fternUiJs = coreParts.join("\n");
fs.writeFileSync(path.join(DIST, "ftern-ui.js"), fternUiJs);

// 3. Thin React wrapper `dist/ftern-ui-react.js` (imports `./ftern-ui.js`, React is peer).
const reactRaw = fs.readFileSync(path.join(BUILD, "react.js"), "utf8");
const reactOut = reactRaw.replace(/from\s+["']\.\/components\.js["']/g, 'from "./ftern-ui.js"');
fs.writeFileSync(path.join(DIST, "ftern-ui-react.js"), reactOut);

// 4. Standalone shell `dist/app.js` (imports `./ftern-ui.js`).
const appRaw = fs.readFileSync(path.join(BUILD, "app.js"), "utf8");
const appOut = appRaw.replace(/from\s+["']\.\/index\.js["']/g, 'from "./ftern-ui.js"');
fs.writeFileSync(path.join(DIST, "app.js"), appOut);

// 5. Copy static host shell assets.
fs.copyFileSync(path.join(DIR, "static", "index.html"), path.join(DIST, "index.html"));
fs.copyFileSync(path.join(DIR, "static", "app.css"), path.join(DIST, "app.css"));

// 6. Generate self-contained MCP Apps resource `dist/mcp-app.html` (no remote script, §7.1).
// Escape `</script` if present in string literals so inline HTML stays safe.
const safeBundle = fternUiJs
  .replace(/^export\s+/gm, "")
  .replace(/<\/script/gi, "<\\/script");
const mcpAppHtml = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>ftern View</title>
</head>
<body>
  <ftern-view id="mcp-view"></ftern-view>
  <script type="module">
${safeBundle}
const view = document.getElementById("mcp-view");
if (view) {
  view.connection = mcpAppConnection();
}
  </script>
</body>
</html>
`;
fs.writeFileSync(path.join(DIST, "mcp-app.html"), mcpAppHtml);

console.log("Built ui/dist:", fs.readdirSync(DIST).sort().join(", "));

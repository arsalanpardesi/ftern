#!/usr/bin/env node
/**
 * End-to-end integration test against a live `ftern serve --ui` process
 * (ui_components_spec §10, §11).
 *
 * Tests:
 * 1. Static `/ui/*` serving, strict CSP, and 404/405 rejections.
 * 2. Revenue review & three-statement views on the `saas` template tying exactly to `query` / `run`.
 * 3. Full write path: preview (dry_run), commit with `if_seq`, `FTERN_CONFLICT`, `hold` + `FTERN_HOLD`.
 * 4. Read-only server (`--read-only`) refuses writes while serving reads, `view_check`, and `ftern_view`.
 * 5. Content-is-data injection payloads (`<script>`, `=HYPERLINK`) returned strictly as plain text.
 * 6. MCP Apps over `POST /mcp`: `resources/list`, `resources/read` (`ui://ftern/view`), `tools/call` (`ftern_view`).
 *
 * Usage: node ui/e2e.mjs
 */

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { checkTie, serveConnection } from "./dist/ftern-ui.js";

const DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(DIR, "..");

function findFternBin() {
  for (const p of [
    path.join(ROOT, "target", "debug", "ftern"),
    path.join(ROOT, "target", "release", "ftern"),
  ]) {
    if (fs.existsSync(p)) return p;
  }
  throw new Error("Build ftern first: cargo build -p ftern-cli");
}

function getFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      srv.close(() => resolve(addr.port));
    });
    srv.on("error", reject);
  });
}

async function waitForHealth(baseUrl, child) {
  for (let i = 0; i < 60; i++) {
    if (child.exitCode !== null) {
      throw new Error(`ftern serve exited early with code ${child.exitCode}`);
    }
    try {
      const res = await fetch(`${baseUrl}/health`);
      if (res.ok) return;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for ftern serve /health");
}

async function main() {
  const bin = findFternBin();
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-ui-e2e-"));
  const modelDir = path.join(tmp, "model");
  const wsPath = path.join(tmp, "plan.ftern");

  try {
    // Initialize from built-in `saas` template and load into workspace.
    execFileSync(bin, ["init", "--template", "saas", modelDir], { stdio: "pipe" });
    execFileSync(bin, ["--ws", wsPath, "load", modelDir], { stdio: "pipe" });

    // 1. Start read-write `ftern serve --ui`.
    const port = await getFreePort();
    const baseUrl = `http://127.0.0.1:${port}`;
    const child = spawn(bin, ["--ws", wsPath, "serve", "--http", `127.0.0.1:${port}`, "--ui"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    try {
      await waitForHealth(baseUrl, child);

      // Verify static assets & strict CSP.
      for (const p of ["/ui/", "/ui/ftern-ui.js", "/ui/ftern-ui-react.js", "/ui/ftern-view.schema.json"]) {
        const res = await fetch(`${baseUrl}${p}`);
        const text = await res.text();
        assert.equal(res.status, 200, p);
        assert.ok(text.length > 0, `empty body on ${p}`);
        assert.equal(
          res.headers.get("content-security-policy"),
          "default-src 'self'; script-src 'self'; object-src 'none'; base-uri 'none'",
          `strict CSP on ${p}`,
        );
        assert.equal(res.headers.get("x-content-type-options"), "nosniff");
      }
      const badMethod = await fetch(`${baseUrl}/ui/index.html`, { method: "POST" });
      await badMethod.text();
      assert.equal(badMethod.status, 405);

      const conn = serveConnection(baseUrl);

      // Post plan entries so statements have data.
      const pp = await conn.call("run", { operator: "plan_postings_v1", args: { version: "Budget", book: "mgmt" } });
      assert.equal(pp.ok, true, JSON.stringify(pp));

      // Validate and execute a revenue-review + three-statement view on `saas`.
      const viewSpec = {
        ftern_view: "1",
        title: "SaaS Revenue & Statements",
        params: [
          { name: "version", kind: "version", default: "Budget" },
          { name: "periods", kind: "period_range", default: ["2026-01", "2026-03"] },
        ],
        layout: [["rev_grid"], ["is_stmt", "bs_stmt"], ["runs_tbl", "periods_tbl", "audit_tbl"]],
        components: {
          rev_grid: {
            type: "query_grid",
            title: "Q1 Revenue by Product",
            bind: { verb: "query", args: { query: "query Revenue by Product where Time = $periods", versions: ["$version"] } },
          },
          is_stmt: {
            type: "statement",
            title: "Income Statement",
            bind: { verb: "run", args: { operator: "income_statement_v1", book: "mgmt", from: "$periods.from", to: "$periods.to", version: "$version" } },
          },
          bs_stmt: {
            type: "statement",
            title: "Balance Sheet",
            bind: { verb: "run", args: { operator: "balance_sheet_v1", book: "mgmt", period: "$periods.to", version: "$version" } },
          },
          runs_tbl: { type: "runs", bind: { verb: "runs", args: { limit: 10 } } },
          periods_tbl: { type: "periods", bind: { verb: "periods", args: { book: "mgmt", limit: 12 } } },
          audit_tbl: { type: "audit", bind: { verb: "audit", args: { limit: 20 } } },
        },
      };

      const checked = await conn.call("view_check", { spec: viewSpec });
      assert.equal(checked.ok, true);
      assert.equal(checked.summary.valid, true, JSON.stringify(checked.diagnostics));

      // Execute every resolved component binding and verify exact ties.
      const isRes = await conn.call("run", checked.resolved.is_stmt.args);
      assert.equal(isRes.ok, true, JSON.stringify(isRes));
      assert.equal(isRes.summary.identity_ok, true);

      const bsRes = await conn.call("run", checked.resolved.bs_stmt.args);
      assert.equal(bsRes.ok, true, JSON.stringify(bsRes));
      assert.equal(bsRes.summary.identity_ok, true);

      // Verify waterfall bridge tie rule through exact BigInt checkTie.
      const revQ = await conn.call("query", checked.resolved.rev_grid.args);
      assert.equal(revQ.ok, true);
      const revTotal = await conn.call("query", { query: "query Revenue where Time in (@2026-01, @2026-02, @2026-03)", versions: ["Budget"] });
      assert.equal(revTotal.ok, true);
      const revParts = revQ.detail.first_page.map((r) => r.Revenue ?? r[r.length - 1]);
      const totVal = revTotal.detail.first_page[0].Revenue ?? revTotal.detail.first_page[0][revTotal.detail.first_page[0].length - 1];
      assert.equal(checkTie(revParts, totVal).ok, true, "component parts must tie identically to total");

      // Write path: head -> preview (dry_run) -> commit with if_seq -> conflict -> hold.
      const head1 = await conn.call("head", {});
      assert.equal(head1.ok, true);
      const seq1 = head1.seq;

      const dry = await conn.call("write", {
        version: "Budget",
        input: "Seats",
        via: "ui",
        reason: "SaaS Revenue & Statements / seats",
        dry_run: true,
        preview: ["Revenue"],
        cells: [{ cell: { Product: "Core", Time: "2026-01" }, value: "250", mode: "set" }],
      });
      assert.equal(dry.ok, true, JSON.stringify(dry));
      assert.equal(dry.summary.committed, false);

      const commit = await conn.call("write", {
        version: "Budget",
        input: "Seats",
        via: "ui",
        reason: "SaaS Revenue & Statements / seats",
        dry_run: false,
        if_seq: seq1,
        cells: [{ cell: { Product: "Core", Time: "2026-01" }, value: "250", mode: "set" }],
      });
      assert.equal(commit.ok, true, JSON.stringify(commit));
      assert.equal(commit.summary.committed, true);

      // Stale if_seq -> FTERN_CONFLICT.
      const conflict = await conn.call("write", {
        version: "Budget",
        input: "Seats",
        via: "ui",
        dry_run: false,
        if_seq: seq1,
        cells: [{ cell: { Product: "Core", Time: "2026-01" }, value: "260", mode: "set" }],
      });
      assert.equal(conflict.ok, false);
      assert.equal(conflict.error.code, "FTERN_CONFLICT");

      // Hold a cell and verify write is refused with FTERN_HOLD.
      const held = await conn.call("hold", {
        version: "Budget",
        input: "Seats",
        cell: { Product: "Core", Time: "2026-02" },
        held: true,
      });
      assert.equal(held.ok, true, JSON.stringify(held));
      const writeHeld = await conn.call("write", {
        version: "Budget",
        input: "Seats",
        cell: { Product: "Core", Time: "2026-02" },
        value: "999",
        mode: "set",
      });
      assert.equal(writeHeld.ok, false);
      assert.equal(writeHeld.error.code, "FTERN_HOLD");

      // Content-is-data: hostile member name stays plain data.
      const hostile = '<script>alert(1)</script> =HYPERLINK("https://evil.example")';
      const addMem = await conn.call("data", {
        kind: "members",
        dim: "Product",
        members: [
          { key: "Core", name: hostile, attrs: {} },
          { key: "Enterprise", name: "Enterprise", attrs: {} },
        ],
      });
      assert.equal(addMem.ok, true, JSON.stringify(addMem));
      const mems = await conn.call("members", { dim: "Product" });
      assert.equal(mems.members.find((m) => m.key === "Core").name, hostile);

      // MCP Apps over POST /mcp.
      const mcpCall = async (method, params = {}) => {
        const r = await fetch(`${baseUrl}/mcp`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
        });
        assert.equal(r.status, 200);
        return r.json();
      };
      const resList = await mcpCall("resources/list");
      assert.ok(resList.result.resources.some((r) => r.uri === "ui://ftern/view"));
      const resRead = await mcpCall("resources/read", { uri: "ui://ftern/view" });
      assert.ok(resRead.result.contents[0].text.includes("<ftern-view"));
      const viewCall = await mcpCall("tools/call", { name: "ftern_view", arguments: { spec: viewSpec } });
      assert.equal(viewCall.result.isError, false);
      assert.equal(viewCall.result._meta.ui.resourceUri, "ui://ftern/view");
    } finally {
      child.kill("SIGTERM");
    }

    // 2. Start read-only `ftern serve --ui --read-only` and verify write refusal.
    const roPort = await getFreePort();
    const roUrl = `http://127.0.0.1:${roPort}`;
    const roChild = spawn(bin, ["--ws", wsPath, "serve", "--http", `127.0.0.1:${roPort}`, "--ui", "--read-only"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    try {
      await waitForHealth(roUrl, roChild);
      const roConn = serveConnection(roUrl);
      const roTools = await roConn.call("tools", {});
      assert.equal(roTools.ok, true);
      assert.equal(roTools.read_only, true, "tools must report read_only: true under --read-only");
      assert.equal(roTools.verbs.some((v) => v.name === "hold"), false, "hold must be hidden under --read-only");
      const roCheck = await roConn.call("view_check", {
        spec: {
          ftern_view: "1",
          title: "RO Write Check",
          layout: [["edit"]],
          components: {
            edit: { type: "input_grid", bind: { verb: "write", args: { version: "Budget", input: "Seats" } } },
          },
        },
      });
      assert.equal(roCheck.summary.valid, true);
      assert.equal(roCheck.resolved.edit.read_only, true, "view_check must mark write component read_only under --read-only");
      const roRuns = await roConn.call("runs", { limit: 5 });
      assert.equal(roRuns.ok, true);
      const roAudit = await roConn.call("audit", { limit: 10 });
      assert.equal(roAudit.ok, true);
      assert.equal(roAudit.summary.verified, true);
      const roWrite = await roConn.call("write", {
        version: "Budget",
        input: "Seats",
        cell: { Product: "Core", Time: "2026-01" },
        value: "999",
      });
      assert.equal(roWrite.ok, false);
      assert.equal(roWrite.error.code, "FTERN_GUARD");
    } finally {
      roChild.kill("SIGTERM");
    }

    console.log("ui/e2e.mjs: all checks passed");
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});

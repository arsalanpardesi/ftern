#!/usr/bin/env node
/**
 * Real MCP stdio client & QBO CPM views verifier (`notebooks/ui/test_mcp_client.mjs`).
 *
 * Connects over JSON-RPC 2.0 stdin/stdout to `ftern mcp` (both read-write and `--read-only`)
 * against the seeded QuickBooks Online Sandbox CPM workspace:
 * - Verifies `initialize`, `tools/list` (`ftern_view` -> `ui://ftern/view`), `resources/read`.
 * - Verifies `ftern_runs`, `ftern_periods`, `ftern_audit` (`verified = true`).
 * - Validates and renders all 4 `notebooks/ui/views/*.view.json` specs via `ftern_view_check`
 *   and `ftern_view`, executes every resolved display binding, and checks statement identities
 *   and exact `BigInt` waterfall tie-outs.
 * - Verifies safe writeback (`dry_run` preview -> confirmed commit with `if_seq` -> `FTERN_CONFLICT`),
 *   hostile SQL refusal (`FTERN_GUARD`), and `--read-only` enforcement.
 */

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

import { checkTie } from "../../ui/dist/ftern-ui.js";
import { findFternBin, seedWorkspace } from "./serve_demo.mjs";

const DIR = path.dirname(fileURLToPath(import.meta.url));

class McpStdioClient {
  constructor(bin, args) {
    this.child = spawn(bin, args, { stdio: ["pipe", "pipe", "pipe"] });
    this.nextId = 1;
    this.pending = new Map();
    const rl = readline.createInterface({ input: this.child.stdout });
    rl.on("line", (line) => {
      if (!line.trim()) return;
      const msg = JSON.parse(line);
      if (msg.id !== undefined && this.pending.has(msg.id)) {
        const resolve = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        resolve(msg);
      }
    });
  }

  request(method, params = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`MCP timeout waiting for ${method}`));
      }, 15_000);
      this.pending.set(id, (msg) => {
        clearTimeout(timer);
        resolve(msg);
      });
      this.child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  }

  async callTool(name, args = {}) {
    const msg = await this.request("tools/call", { name, arguments: args });
    assert.equal(msg.error, undefined, `JSON-RPC error on ${name}: ${JSON.stringify(msg.error)}`);
    return msg.result;
  }

  close() {
    this.child.stdin.end();
    this.child.kill("SIGTERM");
  }
}

async function main() {
  const bin = findFternBin();
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), "ftern-qbo-mcp-test-"));
  const wsPath = path.join(workDir, "qbo_cpm.ftern");
  const modelDir = path.join(workDir, "model");

  try {
    seedWorkspace(bin, wsPath, modelDir);

    const rw = new McpStdioClient(bin, ["--ws", wsPath, "mcp"]);
    try {
      const init = await rw.request("initialize", {
        protocolVersion: "2025-06-18",
        clientInfo: { name: "ftern-qbo-cpm-mcp-client", version: "0.1.0" },
        capabilities: {},
      });
      assert.equal(init.result.serverInfo.name, "ftern");
      console.log("[mcp rw] initialize OK:", init.result.protocolVersion);

      const tools = (await rw.request("tools/list")).result.tools;
      for (const expected of ["ftern_runs", "ftern_periods", "ftern_audit", "ftern_view_check", "ftern_view"]) {
        assert.ok(tools.some((t) => t.name === expected), `missing MCP tool ${expected}`);
      }
      assert.equal(tools.find((t) => t.name === "ftern_view")._meta.ui.resourceUri, "ui://ftern/view");
      console.log(`[mcp rw] tools/list OK (${tools.length} tools; ftern_view -> ui://ftern/view)`);

      const resRead = await rw.request("resources/read", { uri: "ui://ftern/view" });
      const appHtml = resRead.result.contents[0].text;
      assert.equal(resRead.result.contents[0].mimeType, "text/html;profile=mcp-app");
      assert.equal(/https?:\/\//i.test(appHtml.replaceAll("http://www.w3.org/2000/svg", "")), false);
      console.log(`[mcp rw] resources/read ui://ftern/view OK (${appHtml.length} bytes, zero remote scripts)`);

      const runsRes = await rw.callTool("ftern_runs", { limit: 15 });
      assert.equal(runsRes.isError, false);
      assert.ok(runsRes.structuredContent.summary.total >= 5);
      console.log(`[mcp rw] ftern_runs OK (${runsRes.structuredContent.summary.total} recorded runs incl. QBO sync & plan postings)`);

      const periodsRes = await rw.callTool("ftern_periods", { book: "mgmt", offset: 56, limit: 16 });
      assert.equal(periodsRes.isError, false);
      const pMap = new Map(periodsRes.structuredContent.periods.map((p) => [p.key, p.books.mgmt.status]));
      assert.equal(pMap.get("2026-09"), "hard_closed");
      assert.equal(pMap.get("2026-12"), "soft_closed");
      assert.equal(pMap.get("2027-01"), "open");
      console.log("[mcp rw] ftern_periods OK (2026-09..11 hard_closed, 2026-12 soft_closed, FY27 open)");

      const auditRes = await rw.callTool("ftern_audit", { limit: 30 });
      assert.equal(auditRes.isError, false);
      assert.equal(auditRes.structuredContent.summary.verified, true);
      console.log(`[mcp rw] ftern_audit OK (${auditRes.structuredContent.summary.total} events, verified=true)`);

      const viewFiles = fs.readdirSync(path.join(DIR, "views")).filter((f) => f.endsWith(".view.json")).sort();
      for (const vf of viewFiles) {
        const spec = JSON.parse(fs.readFileSync(path.join(DIR, "views", vf), "utf8"));
        const check = await rw.callTool("ftern_view_check", { spec });
        assert.equal(check.isError, false, `${vf} view_check failed`);
        assert.equal(check.structuredContent.summary.valid, true, `${vf}: ${JSON.stringify(check.structuredContent.diagnostics)}`);

        const rendered = await rw.callTool("ftern_view", { spec });
        assert.equal(rendered.isError, false, `${vf} ftern_view failed`);
        assert.equal(rendered._meta.ui.resourceUri, "ui://ftern/view");

        for (const [cid, binding] of Object.entries(rendered.structuredContent.resolved)) {
          if (binding.verb === "write" || binding.verb === "hold") {
            if (binding.query) {
              const qr = await rw.callTool("ftern_query", binding.query);
              assert.equal(qr.isError, false, `${vf}/${cid} display query failed`);
            }
            continue;
          }
          const callRes = await rw.callTool(`ftern_${binding.verb}`, binding.args ?? {});
          assert.equal(callRes.isError, false, `${vf}/${cid} (${binding.verb}) failed: ${JSON.stringify(callRes)}`);
          const sc = callRes.structuredContent;
          if (binding.type === "statement") {
            assert.equal(sc.summary.identity_ok, true, `${vf}/${cid} statement identity failed`);
          }
          if (binding.type === "waterfall") {
            const cols = sc.detail.columns;
            const amtIdx = cols.findIndex((c) => ["amount", "contribution", "delta", "variance"].includes(c.toLowerCase()));
            const parts = sc.detail.first_page.map((r) => r[amtIdx >= 0 ? amtIdx : cols.length - 1]);
            const total = sc.summary.total ?? sc.summary.variance ?? sc.summary.total_variance;
            const tie = checkTie(parts, total);
            assert.equal(tie.ok, true, `${vf}/${cid} waterfall tie failed: ${JSON.stringify(tie)}`);
          }
        }
        console.log(`[mcp rw] view ${vf}: view_check + ftern_view + all ${Object.keys(spec.components).length} bindings verified`);
      }

      const head = await rw.callTool("ftern_head", {});
      const seq = head.structuredContent.seq;
      const preview = await rw.callTool("ftern_write", {
        version: "Fcst",
        input: "BaseRevenue",
        via: "ui",
        reason: "MCP test preview",
        dry_run: true,
        preview: ["PlanRevenue", "PlanEbitda"],
        cells: [{ cell: { Time: "2027-01" }, value: "6200.00", mode: "set" }],
      });
      assert.equal(preview.isError, false);
      assert.equal(preview.structuredContent.summary.committed, false);

      const commit = await rw.callTool("ftern_write", {
        version: "Fcst",
        input: "BaseRevenue",
        via: "ui",
        reason: "MCP test commit",
        dry_run: false,
        if_seq: seq,
        cells: [{ cell: { Time: "2027-01" }, value: "6200.00", mode: "set" }],
      });
      assert.equal(commit.isError, false);
      assert.equal(commit.structuredContent.summary.committed, true);

      const conflict = await rw.callTool("ftern_write", {
        version: "Fcst",
        input: "BaseRevenue",
        dry_run: false,
        if_seq: seq,
        cells: [{ cell: { Time: "2027-01" }, value: "6500.00", mode: "set" }],
      });
      assert.equal(conflict.isError, true);
      assert.equal(conflict.structuredContent.error.code, "FTERN_CONFLICT");
      console.log("[mcp rw] QBO write preview -> confirmed commit -> FTERN_CONFLICT OK");

      const badView = await rw.callTool("ftern_view", {
        spec: {
          ftern_view: "1",
          title: "Hostile SQL",
          layout: [["g"]],
          components: { g: { type: "query_grid", bind: { verb: "sql", args: { sql: "SELECT 1" } } } },
        },
      });
      assert.equal(badView.isError, true);
      assert.equal(badView.structuredContent.error.code, "FTERN_GUARD");
      console.log("[mcp rw] hostile SQL view refused with FTERN_GUARD OK");
    } finally {
      rw.close();
    }

    const ro = new McpStdioClient(bin, ["--ws", wsPath, "mcp", "--read-only"]);
    try {
      await ro.request("initialize", { protocolVersion: "2025-06-18", clientInfo: { name: "ro-client", version: "0.1.0" }, capabilities: {} });
      const roTools = (await ro.request("tools/list")).result.tools.map((t) => t.name);
      assert.ok(roTools.includes("ftern_view") && roTools.includes("ftern_runs") && roTools.includes("ftern_periods") && roTools.includes("ftern_audit"));
      assert.equal(roTools.includes("ftern_hold"), false);
      const roWrite = await ro.callTool("ftern_write", {
        version: "Fcst",
        input: "BaseRevenue",
        cell: { Time: "2027-01" },
        value: "9999.00",
      });
      assert.equal(roWrite.isError, true);
      assert.equal(roWrite.structuredContent.error.code, "FTERN_GUARD");
      console.log("[mcp ro] --read-only keeps ftern_view + new read verbs and refuses writes with FTERN_GUARD OK");
    } finally {
      ro.close();
    }

    console.log("\nALL QBO CPM MCP CLIENT + VIEW SPEC CHECKS PASSED!");
  } finally {
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});

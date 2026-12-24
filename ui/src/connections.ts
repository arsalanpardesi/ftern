/**
 * Connection transports for ftern UI components (ui_components_spec §7):
 * - serveConnection(url?, token?): POST /call/<verb> on `ftern serve`
 * - wasmConnection(model): in-memory `@ftern/wasm` Model
 * - mcpAppConnection(target?): MCP Apps postMessage host bridge
 *
 * Security:
 * - No connection holds or persists credentials in localStorage/sessionStorage/cookies.
 * - Bearer tokens live in memory only.
 * - Every call goes through the same verb contract as `Agent::call`.
 */

export interface FternError {
  code: string;
  message: string;
  fix?: string;
  at?: Record<string, unknown>;
  cells?: unknown[];
}

export interface FternEnvelope {
  ok: boolean;
  verb?: string;
  summary?: Record<string, unknown>;
  detail?: Record<string, unknown>;
  cite?: Record<string, unknown>;
  warnings?: unknown[];
  error?: FternError;
  [key: string]: unknown;
}

export interface FternConnection {
  call(verb: string, args?: Record<string, unknown>): Promise<FternEnvelope>;
  /** Optional listener for host-pushed view specs (MCP Apps tool-result). */
  onViewSpec?: (cb: (spec: Record<string, unknown>) => void) => () => void;
}

export interface ServeConnectionOptions {
  /** Base URL (default: same-origin ""). */
  baseUrl?: string;
  /** Optional bearer token for remote servers, held in memory only. */
  token?: string;
  /** Custom fetch implementation (for tests). */
  fetchImpl?: typeof fetch;
}

/**
 * Connect to `ftern serve` over same-origin HTTP(S) `POST /call/<verb>`.
 */
export function serveConnection(
  baseUrlOrOpts: string | ServeConnectionOptions = "",
  tokenArg?: string,
): FternConnection {
  const opts: ServeConnectionOptions =
    typeof baseUrlOrOpts === "string"
      ? { baseUrl: baseUrlOrOpts, token: tokenArg }
      : baseUrlOrOpts;
  const base = (opts.baseUrl ?? "").replace(/\/+$/, "");
  let token = opts.token ?? "";
  const doFetch = opts.fetchImpl ?? globalThis.fetch.bind(globalThis);

  const conn: FternConnection & { setToken?: (t: string) => void } = {
    setToken(t: string) {
      token = t;
    },
    async call(verb: string, args: Record<string, unknown> = {}): Promise<FternEnvelope> {
      const headers: Record<string, string> = {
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
        const data = (await res.json()) as FternEnvelope;
        return data;
      } catch (err) {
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

/** Minimal interface of `@ftern/wasm`'s `Model` class (`crates/ftern-wasm/src/lib.rs`). */
export interface WasmModelLike {
  query(queryText: string, versionsJson?: string): string;
  explain?(measure: string, cellJson: string, version: string, depth?: number): string;
  write?(argsJson: string): string;
  variance?(measure: string, left: string, right: string, dim: string): string;
  pvm?(volume: string, rate: string, left: string, right: string, mix: string): string;
  nodes?(): string;
  orient?(): string;
  info?(): string;
}

/**
 * Connect directly to an in-memory `@ftern/wasm` Model (no server required).
 * Supports `query`, `explain`, `write`, engine-only `run` operators, `head`, `tools`,
 * and basic `view_check` structural validation in offline/embedded pages.
 */
export function wasmConnection(model: WasmModelLike): FternConnection {
  let seq = 0;
  let runSeq = 0;

  return {
    async call(verb: string, args: Record<string, unknown> = {}): Promise<FternEnvelope> {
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
              read_only: false,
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
            if (model.orient || model.info) {
              const raw = model.orient ? model.orient() : model.info!();
              return { ok: true, verb, ...JSON.parse(raw) };
            }
            if (model.nodes) {
              return { ok: true, verb, model: "wasm-memory", nodes: JSON.parse(model.nodes()) };
            }
            return { ok: true, verb, model: "wasm-memory", nodes: [] };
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
            const raw = JSON.parse(
              model.explain(
                String(args.measure ?? ""),
                JSON.stringify(args.cell ?? {}),
                String(args.version ?? ""),
                typeof args.depth === "number" ? args.depth : 2,
              ),
            );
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
            const cells = Array.isArray(args.cells) ? (args.cells as Record<string, unknown>[]) : [args];
            const changes: unknown[] = [];
            let committed = false;
            let preview: unknown[] = [];
            for (const c of cells) {
              const merged = { ...args, ...c };
              delete merged.cells;
              const out = JSON.parse(model.write(JSON.stringify(merged)));
              if (Array.isArray(out.changes)) changes.push(...out.changes);
              if (out.committed) committed = true;
              if (Array.isArray(out.preview)) preview = out.preview;
            }
            if (committed) seq += 1;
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
            const oa = (args.args as Record<string, unknown>) ?? {};
            let rawStr: string;
            if (op === "variance_explain_v1" && model.variance) {
              rawStr = model.variance(
                String(oa.measure ?? ""),
                String(oa.left ?? ""),
                String(oa.right ?? ""),
                String(oa.dim ?? ""),
              );
            } else if (op === "pvm_v1" && model.pvm) {
              rawStr = model.pvm(
                String(oa.volume ?? ""),
                String(oa.rate ?? ""),
                String(oa.left ?? ""),
                String(oa.right ?? ""),
                String(oa.mix ?? ""),
              );
            } else {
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
              cite: { run_id: `wasm_${++runSeq}`, model_hash: "wasm-memory" },
            };
          }
          case "view_check": {
            const spec = args.spec as Record<string, unknown> | undefined;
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
            const comps = spec.components as Record<string, Record<string, unknown>>;
            const resolved: Record<string, unknown> = {};
            for (const [id, c] of Object.entries(comps)) {
              const bind = (c.bind as Record<string, unknown>) ?? { verb: "head", args: {} };
              const bargs = { ...((bind.args as Record<string, unknown>) ?? {}) };
              if (Array.isArray(c.preview) && !("preview" in bargs)) {
                bargs.preview = c.preview;
              }
              const entry: Record<string, unknown> = { type: c.type, verb: bind.verb, args: bargs };
              if (c.type === "input_grid" || c.type === "driver") {
                const q = c.query as Record<string, unknown> | undefined;
                entry.query = q?.args ?? null;
                entry.read_only = false;
              }
              resolved[id] = entry;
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
      } catch (err) {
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

export interface PostMessageTarget {
  postMessage(message: unknown, targetOrigin: string): void;
}

/**
 * MCP Apps host bridge connection (ui_components_spec §7.1).
 * Sends JSON-RPC 2.0 `tools/call` messages to the host frame and listens for
 * responses plus `ui/notifications/tool-result` view payloads.
 */
export function mcpAppConnection(
  target: PostMessageTarget = globalThis.parent,
  listenOn: EventTarget = globalThis,
): FternConnection {
  let nextId = 1;
  const pending = new Map<number, (env: FternEnvelope) => void>();
  const specListeners = new Set<(spec: Record<string, unknown>) => void>();

  const onMessage = (ev: Event) => {
    const me = ev as MessageEvent;
    const msg = me.data;
    if (!msg || typeof msg !== "object" || msg.jsonrpc !== "2.0") return;

    // Host notification carrying a checked view spec from `ftern_view`.
    if (
      (msg.method === "ui/notifications/tool-result" || msg.method === "ui/notifications/tool-input") &&
      msg.params &&
      typeof msg.params === "object"
    ) {
      const p = msg.params as Record<string, unknown>;
      const sc = p.structuredContent as Record<string, unknown> | undefined;
      const spec = (sc?.spec ?? p.spec ?? (p.arguments as Record<string, unknown> | undefined)?.spec) as
        | Record<string, unknown>
        | undefined;
      if (spec && typeof spec === "object") {
        for (const cb of specListeners) cb(spec);
      }
      return;
    }

    if (typeof msg.id === "number" && pending.has(msg.id)) {
      const resolve = pending.get(msg.id)!;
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
      const res = msg.result as Record<string, unknown> | undefined;
      if (res && typeof res.structuredContent === "object" && res.structuredContent !== null) {
        resolve(res.structuredContent as FternEnvelope);
        return;
      }
      const text =
        res && Array.isArray(res.content) && res.content[0] && typeof res.content[0].text === "string"
          ? res.content[0].text
          : "";
      if (text) {
        try {
          resolve(JSON.parse(text) as FternEnvelope);
          return;
        } catch {
          // fall through
        }
      }
      resolve({ ok: !res?.isError, ...(res ?? {}) });
    }
  };

  listenOn.addEventListener("message", onMessage);

  // Handshake per MCP Apps extension.
  try {
    target.postMessage(
      {
        jsonrpc: "2.0",
        id: nextId++,
        method: "ui/initialize",
        params: {
          appInfo: { name: "ftern-view", version: "0.1.0" },
          appCapabilities: {},
          protocolVersion: "2025-06-18",
        },
      },
      "*",
    );
  } catch {
    // Non-iframe environments ignore postMessage errors.
  }

  return {
    async call(verb: string, args: Record<string, unknown> = {}): Promise<FternEnvelope> {
      const id = nextId++;
      return new Promise<FternEnvelope>((resolve) => {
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
        target.postMessage(
          {
            jsonrpc: "2.0",
            id,
            method: "tools/call",
            params: {
              name: `ftern_${verb}`,
              arguments: args ?? {},
            },
          },
          "*",
        );
      });
    },
    onViewSpec(cb: (spec: Record<string, unknown>) => void) {
      specListeners.add(cb);
      return () => specListeners.delete(cb);
    },
  };
}

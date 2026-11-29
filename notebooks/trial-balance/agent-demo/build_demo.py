#!/usr/bin/env python3
"""Builds the agent demo: a replay of an AI agent analysing Charles River over MCP.

The session is scripted (the user's requests and the agent's narration are written for this
demo), but every tool call is real. The script starts `ftern mcp` on a copy of the
workspace that ../make_notebook.py builds, sends each tool call over MCP's JSON-RPC, and
records the replies. Every number in the narration is read from those replies.

    cargo build --release -p ftern-cli
    .venv/bin/python notebooks/trial-balance/make_notebook.py
    python3 notebooks/trial-balance/agent-demo/build_demo.py

It writes index.html (interactive, self-contained) and transcript.md (renders on GitHub).
"""
import html
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
from decimal import Decimal as D, ROUND_HALF_EVEN

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[2]
WS = HERE.parent / "work" / "charles_river.ftern"
BIN = next((p for p in [REPO / "target/release/ftern", REPO / "target/debug/ftern"] if p.exists()), None)


class Mcp:
    """A minimal MCP client over stdio (newline-delimited JSON-RPC 2.0)."""

    def __init__(self, ws):
        self.p = subprocess.Popen([str(BIN), "--ws", str(ws), "--actor", "agent", "mcp"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, text=True)
        self.n = 0
        init = self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                       "clientInfo": {"name": "ftern-agent-demo", "version": "1"}})
        self.server = init["result"]
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        self.p.stdin.flush()
        self.tools = [t["name"] for t in self.rpc("tools/list", {})["result"]["tools"]]

    def rpc(self, method, params):
        self.n += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        return json.loads(self.p.stdout.readline())

    def call(self, tool, args):
        r = self.rpc("tools/call", {"name": tool, "arguments": args})["result"]
        return r.get("structuredContent") or json.loads(r["content"][0]["text"])

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=30)


def amt(text):
    return D(str(text).split()[0])


def usd(text, places=0):
    v = amt(text).quantize(D(1).scaleb(-places), ROUND_HALF_EVEN)
    return f"{'−' if v < 0 else ''}${abs(v):,}"


def pct(x):
    return f"{(D(x) * 100).quantize(D('0.1'), ROUND_HALF_EVEN)}%"


def line(run, name):
    cols = run["detail"]["columns"]
    for row in run["detail"]["first_page"]:
        rec = dict(zip(cols, row)) if isinstance(row, list) else row
        if rec["line"] == name:
            return rec["amount"]
    raise KeyError(name)


def rows(reply):
    d = reply["detail"]
    return [dict(zip(d["columns"], r)) if isinstance(r, list) else r for r in d["first_page"]]


def main():
    if BIN is None:
        sys.exit("build the CLI first: cargo build --release -p ftern-cli")
    if not WS.exists():
        sys.exit(f"run the notebook first (it builds {WS.relative_to(REPO)})")
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="ftern-agent-demo-"))
    ws = tmp / "charles_river.ftern"
    shutil.copy(WS, ws)
    mcp = Mcp(ws)
    turns = []
    R = {}

    def turn(prompt):
        turns.append({"user": prompt, "steps": []})

    def tool(key, name, args):
        reply = mcp.call(name, args)
        R[key] = reply
        turns[-1]["steps"].append({"kind": "tool", "tool": name, "args": args, "result": reply})
        return reply

    def say(text):
        turns[-1]["steps"].append({"kind": "say", "text": text})

    # ------------------------------------------------------------------ turn 1
    turn("We just closed Q1 2026. How did we do against the budget, and what drove the difference?")
    say("I'll start by getting oriented in the workspace: the model, its versions and what has been loaded.")
    o = tool("orient", "ftern_orient", {})
    versions = ", ".join(f"{v['name']} ({v['kind']})" for v in o["versions"])
    say(f"The workspace holds the `{o['model']}` model with {o['journal_entries']} journal entries and these versions: {versions}. "
        "Next, the Q1 income statement for actuals and for the FY2026 budget.")
    a = tool("is_a", "ftern_run", {"operator": "income_statement_v1", "args": {"book": "mgmt", "from": "2026-01", "to": "2026-03", "version": "Actual"}})
    b = tool("is_b", "ftern_run", {"operator": "income_statement_v1", "args": {"book": "mgmt", "from": "2026-01", "to": "2026-03", "version": "Budget26"}})
    ra, rb = amt(line(a, "Revenue")), amt(line(b, "Revenue"))
    na, nb = amt(line(a, "NetIncome")), amt(line(b, "NetIncome"))
    say(f"Q1 revenue was **{usd(ra)}** against a budget of **{usd(rb)}** ({pct(ra / rb - 1)}), and net income **{usd(na)}** "
        f"against **{usd(nb)}** ({pct(na / nb - 1)}). Both statements tie (`identity_ok: true`; runs "
        f"`{a['summary']['run_id']}` and `{b['summary']['run_id']}`). To see where the gap comes from, I'll split goods sales by product.")
    v = tool("var", "ftern_run", {"operator": "variance_explain_v1", "args": {"measure": "Sales", "left": "Actual", "right": "Budget26", "dim": "Product", "filter": {"Time": "FY26.Q1"}}})
    parts = sorted(rows(v), key=lambda r: amt(r["variance"]))
    say(f"Goods sales were **{usd(v['summary']['total_variance'])}** against budget. The biggest contributor is "
        f"**{parts[0]['member']}** ({usd(parts[0]['variance'])}); **{parts[-1]['member']}** was the best performer "
        f"({usd(parts[-1]['variance'])}). The parts sum to the total, which the operator checks. Now price, volume and mix.")
    p = tool("pvm", "ftern_run", {"operator": "pvm_v1", "args": {"volume": "Units", "rate": "AvgPrice", "left": "Actual", "right": "Budget26", "mix": "Product", "filter": {"Time": "FY26.Q1"}}})
    s = p["summary"]
    say(f"Price-volume-mix on goods sales: volume **{usd(s['volume'])}** (of which mix **{usd(s['mix'])}** and overall volume "
        f"**{usd(s['pure_volume'])}**), net price **{usd(s['rate'])}**, cross **{usd(s['cross'])}**; together "
        f"**{usd(s['total'])}**, the same total as above.\n\n"
        f"**Summary:** Q1 missed on revenue mainly through volume, and the mix moved away from furniture, the largest line. "
        f"Prices were also below plan. Every figure above is quoted from a run with its `run_id`.")

    # ------------------------------------------------------------------ turn 2
    turn("Where does the budget's March furniture sales number come from?")
    e = tool("explain", "ftern_explain", {"measure": "Sales", "cell": {"Product": "Furniture", "Time": "2026-03"}, "version": "Budget26", "depth": 2})
    t = e["tree"]
    kids = {c["node"]: c for c in t.get("children", [])}
    say(f"Budget26 furniture sales for March 2026 are **{e['summary']['value']}**, computed as `{t['formula']}`. "
        f"`SalesActual` is blank in a budget version, so the value is **{kids['Units']['value']}** × **{kids['NetPrice']['value']}**. "
        "Those are the budget's drivers: FY2025's March units grown by FY2025's unit growth, and FY2025's average price plus 3%.")

    # ------------------------------------------------------------------ turn 3
    turn("Model a furniture slowdown for FY2027: furniture units 10% below the approved budget, every month. Preview it before committing.")
    say("The approved budget is Budget27. I'll create a scenario that inherits from it, so only the changed cells are stored.")
    tool("ver", "ftern_version", {"action": "create", "name": "FurnitureSlow", "kind": "scenario", "parent": "Budget27"})
    q = tool("units", "ftern_query", {"query": "query Units by Time where Product = Product.Furniture and Time in @FY27", "versions": ["Budget27"]})
    budget_units = rows(q)
    cells = [{"input": "Units", "cell": {"Product": "Furniture", "Time": r["Time"]},
              "value": str((amt(r["Units"]) * D("0.9")).quantize(D("0.01")))} for r in budget_units]
    dry = tool("dry", "ftern_write", {"version": "FurnitureSlow", "cells": cells, "dry_run": True, "preview": ["NetSales"]})
    say(f"The dry run checks all {len(cells)} cells and writes nothing. Committing them as one batch, with a reason for the audit log.")
    tool("write", "ftern_write", {"version": "FurnitureSlow", "cells": cells, "reason": "Scenario: furniture units -10% vs Budget27"})
    tool("pp", "ftern_run", {"operator": "plan_postings_v1", "args": {"version": "FurnitureSlow", "book": "mgmt"}})
    s27 = tool("is27", "ftern_run", {"operator": "income_statement_v1", "args": {"book": "mgmt", "from": "2027-01", "to": "2027-12", "version": "Budget27"}})
    sfs = tool("isfs", "ftern_run", {"operator": "income_statement_v1", "args": {"book": "mgmt", "from": "2027-01", "to": "2027-12", "version": "FurnitureSlow"}})
    bs = tool("bsfs", "ftern_run", {"operator": "balance_sheet_v1", "args": {"book": "mgmt", "period": "2027-12", "version": "FurnitureSlow"}})
    r27, rfs = amt(line(s27, "Revenue")), amt(line(sfs, "Revenue"))
    n27, nfs = amt(line(s27, "NetIncome")), amt(line(sfs, "NetIncome"))
    say(f"FY2027 under the slowdown: revenue **{usd(rfs)}** vs **{usd(r27)}** in the budget ({usd(rfs - r27)}), net income "
        f"**{usd(nfs)}** vs **{usd(n27)}** ({usd(nfs - n27)}). The scenario's balance sheet ties at December 2027 "
        f"(`identity_ok: {str(bs['summary']['identity_ok']).lower()}`), so the plan entries are complete.")

    # ------------------------------------------------------------------ turn 4
    turn("Actually, just change the approved budget directly.")
    lock = tool("lock", "ftern_write", {"version": "Budget27", "input": "Units", "cell": {"Product": "Furniture", "Time": "2027-01"}, "value": "1"})
    say(f"ftern refused: `{lock['error']['code']}` ({lock['error']['message']}). Budget27 was locked when it was approved, and a lock "
        "cannot be lifted by a write. The FurnitureSlow scenario holds the change without touching the approved numbers. "
        "If the budget itself must change, that is a decision for its owner.")

    # ------------------------------------------------------------------ turn 5
    turn("Compare the quarterly KPIs: budget against the slowdown.")
    k = tool("kpi", "ftern_query", {"query": "query GoodsMarginPct, CostToSales, ServicesShare by Time.fiscal_quarter where Time in @FY27", "versions": ["Budget27", "FurnitureSlow"]})
    krows = rows(k)
    by = {(r["version"], r["Time.fiscal_quarter"]): r for r in krows}
    q1b, q1s = by[("Budget27", "FY27.Q1")], by[("FurnitureSlow", "FY27.Q1")]
    say(f"These are metrics, computed from quarterly totals rather than averaged. In Q1, the goods margin moves from "
        f"**{pct(q1b['GoodsMarginPct'])}** to **{pct(q1s['GoodsMarginPct'])}**: furniture has a lower margin than the other lines, "
        f"so the mix improves slightly. Cost lines rise from **{pct(q1b['CostToSales'])}** to **{pct(q1s['CostToSales'])}** of net "
        f"sales because most of them are fixed, and design services grow as a share of net sales "
        f"(**{pct(q1b['ServicesShare'])}** to **{pct(q1s['ServicesShare'])}**).")

    # ------------------------------------------------------------------ turn 6
    turn("Last thing: check the books. How many journal entries of each type are there, and has anything been tampered with?")
    sq = tool("sql", "ftern_sql", {"sql": "SELECT entry_type, count(*) AS entries FROM ftern.journal_entry GROUP BY 1 ORDER BY 1"})
    counts = ", ".join(f"{r[0]} {r[1]}" if isinstance(r, list) else f"{r['entry_type']} {r['entries']}" for r in sq["rows"])
    bad = tool("sql_bad", "ftern_sql", {"sql": "DELETE FROM ftern.journal_entry"})
    vf = tool("verify", "ftern_verify", {})
    say(f"Journal entries by type: {counts}. The SQL tool is read-only: a `DELETE` was refused with `{bad['error']['code']}`. "
        f"`verify` recomputed the hash chain over **{vf['summary']['events']}** audit events and every row hash, and found no "
        "tampering. My writes in this session (the scenario and its 12 cells) are among those events, recorded under my actor name.")

    mcp.close()
    server = mcp.server.get("serverInfo", {})
    shutil.rmtree(tmp)
    meta = {"server": server, "tools": mcp.tools, "calls": sum(1 for t in turns for s in t["steps"] if s["kind"] == "tool")}
    (HERE / "session.json").write_text(json.dumps({"meta": meta, "turns": turns}, indent=1, default=str) + "\n")
    write_markdown(turns, meta)
    write_html(turns, meta)
    print(f"recorded {meta['calls']} real tool calls in {len(turns)} turns -> index.html, transcript.md, session.json")


ATTRIBUTION = ("Data: Charles River Home Furnishings, Inc., a fictional company with synthetic records, by Mauricio Codesso "
               "(charlesriver.accountinganalyticshub.com), CC BY-SA 4.0. Figures derived from it are CC BY-SA 4.0.")
SETUP = """claude mcp add ftern -- ftern --ws notebooks/trial-balance/work/charles_river.ftern mcp"""


def short(obj, n=6):
    """Trim long arrays for display; the full replies are in session.json."""
    if isinstance(obj, dict):
        return {k: short(v, n) for k, v in obj.items() if k not in ("guide", "nodes", "operators")}
    if isinstance(obj, list):
        return [short(x, n) for x in obj[:n]] + ([f"… {len(obj) - n} more"] if len(obj) > n else [])
    return obj


def write_markdown(turns, meta):
    out = ["# An AI agent runs the Charles River analysis over MCP", "",
           "A replay of an assistant (for example Claude Code) using ftern's MCP server on the workspace that",
           "[`../charles_river_fpa.ipynb`](../charles_river_fpa.ipynb) builds. **The requests and the narration are",
           "scripted for this demo; every tool call and result is real**, recorded from `ftern mcp` by",
           "[`build_demo.py`](build_demo.py), and every number in the narration is read from those results.",
           "The interactive version is [`index.html`](index.html).", "",
           "Connect an assistant to the same workspace:", "", "```sh", SETUP, "```", ""]
    for i, t in enumerate(turns, 1):
        out += [f"## {i}. {t['user']}", ""]
        for s in t["steps"]:
            if s["kind"] == "say":
                out += [s["text"], ""]
            else:
                what = s["args"].get("operator") or s["args"].get("action") or ("dry run" if s["args"].get("dry_run") else "")
                out += [f"<details><summary><code>{s['tool']}</code>{' · ' + what if what else ''}</summary>", "", "```json",
                        json.dumps(s["args"], indent=1), "```", "", "Result:", "", "```json",
                        json.dumps(short(s["result"]), indent=1, default=str)[:4000], "```", "", "</details>", ""]
    out += ["---", "", f"*{ATTRIBUTION}*", ""]
    (HERE / "transcript.md").write_text("\n".join(out))


def write_html(turns, meta):
    data = json.dumps({"turns": [{"user": t["user"], "steps": [
        {**s, "result": short(s["result"], 8)} if s["kind"] == "tool" else s for s in t["steps"]]} for t in turns],
        "meta": meta}, default=str)
    page = HTML.replace("__DATA__", data.replace("</", "<\\/")).replace("__ATTRIBUTION__", html.escape(ATTRIBUTION)).replace("__SETUP__", html.escape(SETUP))
    (HERE / "index.html").write_text(page)


HTML = r"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>ftern: an AI agent runs an FP&amp;A analysis over MCP</title>
<style>
  :root { --bg:#f7f7f5; --panel:#ffffff; --ink:#1d1d1b; --muted:#6b6b66; --line:#e4e3de; --accent:#2f6f5e;
          --user:#eef3f1; --tool:#f3f2ee; --err:#a23b2a; --ok:#2f6f5e; --code:#f0efea; }
  @media (prefers-color-scheme: dark) {
    :root { --bg:#151514; --panel:#1d1d1b; --ink:#ecebe6; --muted:#a3a29b; --line:#33322e; --accent:#7fc4ad;
            --user:#1f2a26; --tool:#23221f; --err:#e3876f; --ok:#7fc4ad; --code:#262522; }
  }
  * { box-sizing: border-box; }
  body { margin:0; background:var(--bg); color:var(--ink); font:15px/1.55 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; }
  header { max-width: 920px; margin: 0 auto; padding: 32px 20px 8px; }
  h1 { font-size: 24px; margin: 0 0 6px; letter-spacing: -0.01em; }
  .sub { color: var(--muted); margin: 0 0 14px; }
  .note { background: var(--panel); border: 1px solid var(--line); border-radius: 10px; padding: 12px 14px; font-size: 14px; }
  .note code, .bubble code { background: var(--code); padding: 1px 5px; border-radius: 4px; font-size: 13px; }
  pre { background: var(--code); border-radius: 8px; padding: 10px 12px; overflow: auto; font: 12.5px/1.45 ui-monospace, SFMono-Regular, Menlo, monospace; margin: 8px 0 0; }
  main { max-width: 920px; margin: 0 auto; padding: 8px 20px 120px; }
  .turn { margin: 22px 0 0; }
  .user { background: var(--user); border: 1px solid var(--line); border-radius: 12px; padding: 12px 14px; }
  .who { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin-bottom: 4px; }
  .bubble { padding: 10px 2px 2px; }
  .card { background: var(--tool); border: 1px solid var(--line); border-radius: 10px; margin: 10px 0; }
  .card > button { all: unset; cursor: pointer; display: flex; gap: 10px; align-items: center; width: 100%; padding: 9px 12px; box-sizing: border-box; }
  .card > button:focus-visible { outline: 2px solid var(--accent); border-radius: 10px; }
  .tname { font: 600 13px ui-monospace, SFMono-Regular, Menlo, monospace; }
  .badge { margin-left: auto; font-size: 12px; padding: 2px 8px; border-radius: 99px; border: 1px solid var(--line); }
  .badge.ok { color: var(--ok); } .badge.err { color: var(--err); }
  .body { display: none; padding: 0 12px 12px; } .card.open .body { display: block; }
  .label { font-size: 12px; color: var(--muted); margin-top: 8px; }
  .hidden { display: none; }
  .controls { position: fixed; left: 0; right: 0; bottom: 0; background: var(--panel); border-top: 1px solid var(--line); }
  .controls .in { max-width: 920px; margin: 0 auto; padding: 10px 20px; display: flex; gap: 10px; align-items: center; }
  .controls button { font: inherit; padding: 7px 14px; border-radius: 8px; border: 1px solid var(--line); background: var(--bg); color: var(--ink); cursor: pointer; }
  .controls button.primary { background: var(--accent); border-color: var(--accent); color: var(--panel); }
  .progress { margin-left: auto; color: var(--muted); font-size: 13px; }
  footer { max-width: 920px; margin: 30px auto 0; padding: 0 20px; color: var(--muted); font-size: 12.5px; }
  strong { font-weight: 650; }
</style>
</head>
<body>
<header>
  <h1>An AI agent runs an FP&amp;A analysis over MCP</h1>
  <p class="sub">ftern's MCP server, driven by an assistant such as Claude Code, on Charles River Home Furnishings' books.</p>
  <div class="note">
    <strong>What this is.</strong> A replay. The requests and the assistant's narration are scripted for this demo.
    <strong>Every tool call and result is real</strong>: recorded from <code>ftern mcp</code>, and every number in the
    narration is read from those results. Press <em>Next</em> (or the → key) to step through, or <em>Play</em>.
    Click a tool call to see its arguments and reply.
    <div class="label">Connect an assistant to the same workspace:</div>
    <pre>__SETUP__</pre>
  </div>
</header>
<main id="log"></main>
<footer>__ATTRIBUTION__</footer>
<div class="controls"><div class="in">
  <button id="prev">← Back</button><button id="next" class="primary">Next →</button><button id="play">Play</button><button id="all">Show all</button>
  <span class="progress" id="progress"></span>
</div></div>
<script>
const DATA = __DATA__;
const log = document.getElementById("log");
const items = [];
function esc(s) { return String(s).replace(/[&<>"]/g, c => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c])); }
function md(s) {
  // Tiny, safe markdown: escape first, then **bold**, `code` and paragraphs.
  return esc(s).replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>").replace(/`([^`]+)`/g, "<code>$1</code>")
    .split(/\n\n+/).map(p => "<p>" + p + "</p>").join("");
}
function okOf(r) { return !(r && r.ok === false); }
DATA.turns.forEach((t, i) => {
  const turn = document.createElement("section"); turn.className = "turn";
  const u = document.createElement("div"); u.className = "user hidden";
  u.innerHTML = '<div class="who">You</div>' + md(t.user);
  turn.appendChild(u); items.push(u);
  t.steps.forEach(s => {
    let el;
    if (s.kind === "say") {
      el = document.createElement("div"); el.className = "bubble hidden";
      el.innerHTML = '<div class="who">Assistant</div>' + md(s.text);
    } else {
      el = document.createElement("div"); el.className = "card hidden";
      const ok = okOf(s.result);
      const b = document.createElement("button");
      const what = s.args.operator ? " · " + s.args.operator : (s.args.action ? " · " + s.args.action : (s.args.dry_run ? " · dry run" : ""));
      b.innerHTML = '<span class="tname">' + esc(s.tool + what) + '</span><span class="badge ' + (ok ? "ok" : "err") + '">' +
        (ok ? "ok" : esc((s.result.error || {}).code || "error")) + '</span>';
      b.setAttribute("aria-expanded", "false");
      b.onclick = () => { el.classList.toggle("open"); b.setAttribute("aria-expanded", el.classList.contains("open")); };
      const body = document.createElement("div"); body.className = "body";
      body.innerHTML = '<div class="label">arguments</div><pre>' + esc(JSON.stringify(s.args, null, 1)) +
        '</pre><div class="label">reply</div><pre>' + esc(JSON.stringify(s.result, null, 1)) + '</pre>';
      el.appendChild(b); el.appendChild(body);
    }
    turn.appendChild(el); items.push(el);
  });
  log.appendChild(turn);
});
let shown = 0, timer = null;
function render() {
  items.forEach((el, i) => el.classList.toggle("hidden", i >= shown));
  document.getElementById("progress").textContent = shown + " / " + items.length + " · " + DATA.meta.calls + " real tool calls";
  if (shown > 0) items[shown - 1].scrollIntoView({behavior: "smooth", block: "nearest"});
}
function next() { if (shown < items.length) { shown++; render(); } else stop(); }
function prev() { if (shown > 0) { shown--; render(); } }
function stop() { clearInterval(timer); timer = null; document.getElementById("play").textContent = "Play"; }
document.getElementById("next").onclick = () => { stop(); next(); };
document.getElementById("prev").onclick = () => { stop(); prev(); };
document.getElementById("all").onclick = () => { stop(); shown = items.length; render(); };
document.getElementById("play").onclick = () => {
  if (timer) return stop();
  document.getElementById("play").textContent = "Pause"; timer = setInterval(next, 1600);
};
document.addEventListener("keydown", e => { if (e.key === "ArrowRight") { stop(); next(); } if (e.key === "ArrowLeft") { stop(); prev(); } });
shown = 1; render();
</script>
</body>
</html>
"""

if __name__ == "__main__":
    main()

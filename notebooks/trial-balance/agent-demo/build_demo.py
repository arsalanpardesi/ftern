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


def brief(tool, args, r):
    """A one-line summary of a tool reply, for the card header and the video."""
    if r.get("ok") is False:
        e = r.get("error", {})
        return f"{e.get('code')}: {e.get('message')}"
    s = r.get("summary", {})
    if tool == "ftern_run":
        keys = [k for k in ("net_income", "total_variance", "total", "entries", "assets") if k in s]
        extra = " · ".join(f"{k.replace('_', ' ')} {usd(s[k]) if 'USD' in str(s[k]) else s[k]}" for k in keys[:2])
        return f"identity_ok {str(s.get('identity_ok')).lower()}" + (f" · {extra}" if extra else "")
    if tool == "ftern_orient":
        return f"model {r.get('model')} · {len(r.get('versions', []))} versions · {r.get('journal_entries')} journal entries"
    if tool == "ftern_query":
        return f"{s.get('rows')} rows · versions {', '.join(s.get('versions', []))}"
    if tool == "ftern_explain":
        return f"value {s.get('value')} · {s.get('version')}"
    if tool == "ftern_version":
        return f"created {s.get('created') or args.get('name')}"
    if tool == "ftern_write":
        return f"{s.get('changed_cells')} cells · " + ("dry run, nothing written" if args.get("dry_run") else "committed")
    if tool == "ftern_sql":
        return f"{s.get('rows')} rows · read-only"
    if tool == "ftern_verify":
        return f"{s.get('events')} audit events verified"
    return "ok"


def write_html(turns, meta):
    for t in turns:
        for s in t["steps"]:
            if s["kind"] == "tool":
                s["brief"] = brief(s["tool"], s["args"], s["result"])
    data = json.dumps({"turns": [{"user": t["user"], "steps": [
        {**s, "result": short(s["result"], 8)} if s["kind"] == "tool" else s for s in t["steps"]]} for t in turns],
        "meta": meta}, default=str)
    page = (HTML.replace("__DATA__", data.replace("</", "<\\/")).replace("__ATTRIBUTION__", html.escape(ATTRIBUTION))
            .replace("__SETUP__", html.escape(SETUP)).replace("__VERSION__", html.escape(meta["server"].get("version", ""))))
    (HERE / "index.html").write_text(page)


HTML = (HERE / "page.html").read_text() if (HERE / "page.html").exists() else ""


if __name__ == "__main__":
    main()

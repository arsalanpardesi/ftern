# An AI agent runs the Charles River analysis over MCP

A replay of an assistant (for example Claude Code) working on the workspace that
[`../charles_river_fpa.ipynb`](../charles_river_fpa.ipynb) builds, through ftern's MCP
server. Over six requests it reviews Q1 against budget, explains a budget number, builds
and previews a scenario, is refused when it tries to change a locked budget, compares
KPIs, and checks the books.

**The requests and the narration are scripted; every tool call and result is real.**
[`build_demo.py`](build_demo.py) starts `ftern mcp` on a copy of the workspace, sends each
tool call over MCP's JSON-RPC, and records the replies. Every number in the narration is
read from those replies.

| File | What it is |
|---|---|
| [`ftern-agent-demo.mp4`](ftern-agent-demo.mp4) | The session as a video (1080p, about 3 minutes) |
| [`transcript.md`](transcript.md) | The session, readable on GitHub |
| [`index.html`](index.html) | The interactive replay: step through it, play it, or expand any tool call to see its arguments and reply. It loads nothing from the internet; the logo comes from the repository's `assets/`. Open it from a clone, or through GitHub Pages. |
| [`session.json`](session.json) | Every tool call and its full reply |
| [`build_demo.py`](build_demo.py) | Records the session over MCP and writes the replay, the transcript and the session file |
| [`page.html`](page.html) | The replay page's template |
| [`render_video.py`](render_video.py) | Renders the replay's video mode to the MP4 with headless Chrome and a bundled ffmpeg |

To connect an assistant to the same workspace yourself:

```sh
claude mcp add ftern -- ftern --ws notebooks/trial-balance/work/charles_river.ftern mcp
```

To rebuild, run the notebook first, then:

```sh
python3 notebooks/trial-balance/agent-demo/build_demo.py
.venv/bin/pip install imageio-ffmpeg
.venv/bin/python notebooks/trial-balance/agent-demo/render_video.py
```

*Data: Charles River Home Furnishings, Inc., a fictional company with synthetic records, by
Mauricio Codesso, [CC BY-SA 4.0](../data/README.md). Figures derived from it are CC BY-SA 4.0.*

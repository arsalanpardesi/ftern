#!/usr/bin/env python3
"""Copy the files that crates embed at compile time into the crates themselves.

`cargo publish` packages only what sits inside a crate's own directory, so an
`include_str!("../../../examples/...")` cannot build from crates.io. The canonical copies
stay where they are; the crates embed these mirrors:

  examples/<sector>/{model,functions}.tern  ->  crates/ftern/templates/<sector>/
  addin/dist/*                              ->  crates/ftern-agent/addin/
  ui/dist/*                                 ->  crates/ftern-agent/ui/
  LICENSE                                   ->  crates/ftern-py/ (a wheel carries its own licence)

Run it after changing a template or rebuilding the add-in. Tests fail while a mirror is stale
(crates/ftern/tests/templates.rs, crates/ftern-agent/tests/addin.rs).

Usage: python3 scripts/sync_embedded.py [--check]
"""
import filecmp
import os
import shutil
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Fixed lists, matching crates/ftern/src/templates.rs and crates/ftern-agent/src/addin.rs.
SECTORS = ["saas", "retail", "manufacturing", "services", "real_estate", "lending", "healthcare", "energy"]
TEMPLATE_FILES = ["model.tern", "functions.tern"]
ADDIN_FILES = [
    "taskpane.html", "functions.html", "taskpane.css", "core.js", "functions.js",
    "taskpane.js", "functions.json", "icon-32.png", "icon-80.png",
]
UI_FILES = [
    "index.html", "app.css", "app.js", "ftern-ui.js", "ftern-ui-react.js",
    "ftern-view.schema.json", "mcp-app.html",
]


def pairs():
    for s in SECTORS:
        for f in TEMPLATE_FILES:
            yield os.path.join("examples", s, f), os.path.join("crates", "ftern", "templates", s, f)
    for f in ADDIN_FILES:
        yield os.path.join("addin", "dist", f), os.path.join("crates", "ftern-agent", "addin", f)
    for f in UI_FILES:
        yield os.path.join("ui", "dist", f), os.path.join("crates", "ftern-agent", "ui", f)
    yield "LICENSE", os.path.join("crates", "ftern-py", "LICENSE")


def main():
    check = "--check" in sys.argv
    stale = []
    for src, dst in pairs():
        s, d = os.path.join(ROOT, src), os.path.join(ROOT, dst)
        if os.path.exists(d) and filecmp.cmp(s, d, shallow=False):
            continue
        stale.append(dst)
        if not check:
            os.makedirs(os.path.dirname(d), exist_ok=True)
            shutil.copyfile(s, d)
    if check and stale:
        print("stale embedded copies (run python3 scripts/sync_embedded.py):")
        for d in stale:
            print("  " + d)
        sys.exit(1)
    print("%s %d file(s)" % ("checked" if check else "synced", len(stale) if not check else len(list(pairs()))))


if __name__ == "__main__":
    main()

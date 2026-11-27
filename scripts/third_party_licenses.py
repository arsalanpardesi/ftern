#!/usr/bin/env python3
"""Write THIRD_PARTY_LICENSES.txt for one binary artifact.

A wheel, an npm addon or a CLI archive statically links its whole Rust dependency graph, the
C/C++ libraries bundled in DuckDB and the Rust standard library. MIT, BSD, ISC, Zlib and
Apache-2.0 require their notices to travel with the binary. This file collects them:

  1. every third-party crate in the package's normal dependency graph for the target
     (cargo metadata --filter-platform; build and dev dependencies never ship). Each one
     contributes the licence files inside its own package, or a text from licenses/crates/;
  2. the C/C++ libraries compiled from the libduckdb-sys bundle (licenses/duckdb-third-party/);
  3. the Rust standard library's notices, from the toolchain that builds the artifact.

It fails rather than leaving a gap: a crate with no licence text, a DuckDB bundle that does
not match licenses/README.md, or a toolchain without its notices. The output is
deterministic: crates are in name/version order, and identical texts are written once.

Usage: python3 scripts/third_party_licenses.py --package <crate> --target <triple> --out <file>
"""
import hashlib
import html
import json
import os
import re
import subprocess
import sys
import tarfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LICENSES = os.path.join(ROOT, "licenses")
LICENSE_FILE = re.compile(r"(?i)^(licen[cs]e|copying|notice|copyright|unlicense|authors)([-_.].*)?$")
# Crates whose package ships no licence file: the text comes from licenses/crates/.
OVERRIDES = {
    "duckdb": "crates/duckdb/LICENSE",
    "napi": "crates/napi-rs/LICENSE",
    "napi-derive": "crates/napi-rs/LICENSE",
    "napi-derive-backend": "crates/napi-rs/LICENSE",
    "napi-sys": "crates/napi-rs/LICENSE",
}
# The libduckdb-sys version whose bundle licenses/duckdb-third-party/ was fetched for.
DUCKDB_BUNDLE = {"libduckdb-sys": "1.20000.2"}


def fail(msg):
    sys.exit("third_party_licenses: " + msg)


def read_text(path):
    with open(path, "rb") as f:
        return f.read().decode("utf-8", errors="replace").replace("\r\n", "\n").strip("\n") + "\n"


def graph(package, target):
    out = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target], cwd=ROOT)
    meta = json.loads(out)
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    roots = [p["id"] for p in meta["packages"] if p["name"] == package and p["source"] is None]
    if not roots:
        fail("no workspace package named %s" % package)
    seen, stack = set(), list(roots)
    while stack:
        pid = stack.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            # Normal dependencies only: build scripts and tests never ship in the binary.
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    third = [pkgs[i] for i in seen if pkgs[i]["source"] is not None]
    return sorted(third, key=lambda p: (p["name"], [int(x) if x.isdigit() else x for x in re.split(r"[.+-]", p["version"])]))


def crate_texts(p):
    d = os.path.dirname(p["manifest_path"])
    files = sorted(f for f in os.listdir(d) if LICENSE_FILE.match(f) and os.path.isfile(os.path.join(d, f)))
    if p.get("license_file"):
        lf = os.path.normpath(os.path.join(d, p["license_file"]))
        if os.path.isfile(lf) and os.path.basename(lf) not in files:
            files.append(os.path.relpath(lf, d))
    texts = [(f, read_text(os.path.join(d, f))) for f in files]
    if not texts and p["name"] in OVERRIDES:
        texts = [(OVERRIDES[p["name"]], read_text(os.path.join(LICENSES, OVERRIDES[p["name"]])))]
    if not texts:
        fail("%s %s (%s) ships no licence file: add its text under licenses/crates/ and to OVERRIDES"
             % (p["name"], p["version"], p.get("license")))
    return texts


def duckdb_bundle(p):
    if p["version"] != DUCKDB_BUNDLE["libduckdb-sys"]:
        fail("libduckdb-sys is %s but licenses/duckdb-third-party/ is for %s: see licenses/README.md"
             % (p["version"], DUCKDB_BUNDLE["libduckdb-sys"]))
    bundle = os.path.join(os.path.dirname(p["manifest_path"]), "duckdb.tar.gz")
    libs = set()
    with tarfile.open(bundle) as t:
        for name in t.getnames():
            parts = name.split("/")
            if len(parts) > 3 and parts[1] == "third_party":
                libs.add(parts[2])
    out = []
    for lib in sorted(libs):
        d = os.path.join(LICENSES, "duckdb-third-party", lib)
        if not os.path.isdir(d):
            fail("the DuckDB bundle compiles third_party/%s, which has no text in licenses/duckdb-third-party/" % lib)
        out.append((lib, [(f, read_text(os.path.join(d, f))) for f in sorted(os.listdir(d))]))
    return out


def rust_std():
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], cwd=ROOT, text=True).strip()
    path = os.path.join(sysroot, "share", "doc", "rust", "COPYRIGHT-library.html")
    if not os.path.exists(path):
        fail("the Rust toolchain has no share/doc/rust/COPYRIGHT-library.html (install the full rustc component)")
    raw = read_text(path)
    raw = re.sub(r"(?is)<(script|style)[^>]*>.*?</\1>", "", raw)
    raw = re.sub(r"(?i)<br\s*/?>|</(p|div|li|h[1-6]|tr|pre)>", "\n", raw)
    text = html.unescape(re.sub(r"<[^>]+>", "", raw))
    lines = [ln.rstrip() for ln in text.split("\n")]
    text = re.sub(r"\n{3,}", "\n\n", "\n".join(ln.strip() if not ln.startswith("    ") else ln for ln in lines))
    version = subprocess.check_output(["rustc", "--version"], cwd=ROOT, text=True).strip()
    return version, text.strip() + "\n"


def main():
    args = sys.argv[1:]

    def opt(name):
        if name not in args:
            fail("missing %s" % name)
        return args[args.index(name) + 1]

    package, target, out = opt("--package"), opt("--target"), opt("--out")
    crates = graph(package, target)
    # Identical texts (most Apache-2.0 copies) are written once and referenced by number.
    texts, order, entries = {}, [], []
    duck = []
    for p in crates:
        ids = []
        for fname, body in crate_texts(p):
            h = hashlib.sha256(body.encode()).hexdigest()
            if h not in texts:
                texts[h] = body
                order.append(h)
            ids.append((fname, order.index(h) + 1))
        entries.append((p, ids))
        if p["name"] == "libduckdb-sys":
            duck = duckdb_bundle(p)
    rust_version, std_text = rust_std()

    w = []
    w.append("Third-party software notices for ftern (%s, %s)\n" % (package, target))
    w.append("=" * 78 + "\n\n")
    w.append("ftern is licensed under Apache-2.0 (see LICENSE). This binary also contains the\n"
             "following third-party software, each under its own licence, reproduced below:\n\n"
             "  Part 1. Rust crates (%d)\n  Part 2. C/C++ libraries bundled in DuckDB (%d)\n"
             "  Part 3. The Rust standard library (%s)\n\n" % (len(entries), len(duck), rust_version))
    w.append("Part 1. Rust crates\n" + "-" * 78 + "\n\n")
    for p, ids in entries:
        w.append("%s %s  (licence: %s)%s\n" % (p["name"], p["version"], p.get("license") or "see text",
                                              ("  " + p["repository"]) if p.get("repository") else ""))
        for fname, n in ids:
            w.append("    %s: text [%d]\n" % (fname, n))
    w.append("\nLicence texts for Part 1\n" + "-" * 78 + "\n")
    for i, h in enumerate(order, 1):
        w.append("\n[%d]\n\n%s" % (i, texts[h]))
    w.append("\n\nPart 2. C/C++ libraries bundled in DuckDB (compiled into libduckdb-sys)\n" + "-" * 78 + "\n")
    for lib, files in duck:
        for fname, body in files:
            w.append("\n%s (%s)\n\n%s" % (lib, fname, body))
    w.append("\n\nPart 3. The Rust standard library (%s)\n" % rust_version + "-" * 78 + "\n\n" + std_text)
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("".join(w))
    print("wrote %s: %d crates, %d licence texts, %d DuckDB libraries" % (os.path.relpath(out, ROOT), len(entries), len(order), len(duck)))


if __name__ == "__main__":
    main()

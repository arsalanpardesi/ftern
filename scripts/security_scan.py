#!/usr/bin/env python3
"""The ftern security gate. Fails (exit 1) on any of:

  1. a known vulnerability or a yanked crate in a locked dependency (RustSec, via cargo-deny),
     unless deny.toml lists it with a reason and an unexpired "expires YYYY-MM-DD"
  2. a locked crate from anywhere but crates.io, or without a checksum
  3. a crate under a licence the product may not carry (deny.toml)
  4. a locked crate version published less than seven days ago (the cooldown), unless
     security/cooldown-exceptions.json names it with a reason and an expiry date
  5. a secret anywhere in the git history (gitleaks; reviewed fixtures in .gitleaksignore)
  6. a new security-relevant construct in the code that is not in security/code-baseline.json
     (unsafe blocks, shelling out, process spawning, disabled TLS checks, raw SQL built from input)
  7. a GitHub Action not pinned to a commit, or a workflow without stated token permissions
  8. the pinned Rust toolchain disagreeing between the files that name it
  9. a lint failure under `cargo clippy -- -D warnings`

It also writes a CycloneDX bill of materials when cargo-cyclonedx is installed (--sbom).

Usage: python3 scripts/security_scan.py [--offline] [--sbom] [--update-baseline]
Tools: python3 scripts/install_tools.py
"""
import datetime
import json
import os
import re
import subprocess
import sys
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOLS = os.path.join(ROOT, ".tools", "bin")
ENV = dict(os.environ, PATH=os.pathsep.join([TOOLS, os.path.expanduser("~/.cargo/bin"), os.environ.get("PATH", "")]))
COOLDOWN_DAYS = 7
failures, notes = [], []


def fail(check, msg):
    failures.append("[%s] %s" % (check, msg))


def run(cmd, **kw):
    return subprocess.run(cmd, cwd=ROOT, env=ENV, capture_output=True, text=True, **kw)


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def lock_packages():
    pkgs, cur = [], {}
    for line in read("Cargo.lock").splitlines():
        if line.strip() == "[[package]]":
            if cur:
                pkgs.append(cur)
            cur = {}
        m = re.match(r'^(name|version|source|checksum) = "(.*)"$', line)
        if m:
            cur[m.group(1)] = m.group(2)
    if cur:
        pkgs.append(cur)
    return pkgs


def check_cargo_deny():
    toml = read("deny.toml")
    today = datetime.date.today()
    block = re.search(r"\[advisories\](.*?)(?=\n\[)", toml, re.S)
    for entry in re.findall(r"\{[^}]*\}", block.group(1) if block else ""):
        m = re.search(r"expires (\d{4}-\d{2}-\d{2})", entry)
        if not m:
            fail("advisories", "an exception in deny.toml has no 'expires YYYY-MM-DD' in its reason: %s" % entry)
        elif datetime.date.fromisoformat(m.group(1)) < today:
            fail("advisories", "an exception in deny.toml has expired: %s" % entry)
    if not os.path.exists(os.path.join(TOOLS, "cargo-deny")):
        return fail("tools", "cargo-deny is not installed (python3 scripts/install_tools.py)")
    args = ["cargo", "deny", "--locked", "check", "advisories", "licenses", "bans", "sources"]
    if "--offline" in sys.argv:
        args.insert(2, "--offline")
        notes.append("advisories were checked against the local copy of the RustSec database")
    res = run(args)
    if res.returncode != 0:
        tail = "\n".join((res.stderr or res.stdout).strip().splitlines()[-40:])
        fail("cargo-deny", "advisories, licences, bans or sources failed:\n" + tail)


def check_lock_sources(pkgs):
    for p in pkgs:
        if p["name"].startswith("ftern") and "source" not in p:
            continue
        if p.get("source") != "registry+https://github.com/rust-lang/crates.io-index":
            fail("sources", "%s %s is locked from %s" % (p["name"], p["version"], p.get("source", "a path")))
        elif not re.fullmatch(r"[0-9a-f]{64}", p.get("checksum", "")):
            fail("sources", "%s %s has no checksum in Cargo.lock" % (p["name"], p["version"]))


def check_cooldown(pkgs):
    if "--offline" in sys.argv:
        return notes.append("cooldown not checked (--offline)")
    cache_path = os.path.join(ROOT, "target", "security", "crate-dates.json")
    os.makedirs(os.path.dirname(cache_path), exist_ok=True)
    cache = json.load(open(cache_path)) if os.path.exists(cache_path) else {}
    exceptions = json.loads(read("security/cooldown-exceptions.json")).get("exceptions", [])
    today = datetime.date.today()
    excused = set()
    for e in exceptions:
        if not e.get("reason") or not e.get("expires"):
            fail("cooldown", "an exception needs a reason and an expiry date: %s" % e)
        elif datetime.date.fromisoformat(e["expires"]) < today:
            fail("cooldown", "exception expired: %s %s" % (e.get("name"), e.get("version")))
        else:
            excused.add((e["name"], e["version"]))
    fetched = 0
    for p in pkgs:
        if "source" not in p:
            continue
        key = "%s@%s" % (p["name"], p["version"])
        if key not in cache:
            url = "https://crates.io/api/v1/crates/%s/%s" % (p["name"], p["version"])
            req = urllib.request.Request(url, headers={"User-Agent": "dependency-cooldown-check"})
            try:
                with urllib.request.urlopen(req, timeout=30) as resp:
                    cache[key] = json.load(resp)["version"]["created_at"][:10]
            except Exception as exc:
                fail("cooldown", "could not read the publish date of %s: %s" % (key, exc))
                continue
            fetched += 1
            if fetched % 25 == 0:
                json.dump(cache, open(cache_path, "w"))
            time.sleep(1.0)  # crates.io asks automated clients for at most one request a second
        age = (today - datetime.date.fromisoformat(cache[key])).days
        if age < COOLDOWN_DAYS and (p["name"], p["version"]) not in excused:
            fail("cooldown", "%s was published %d day(s) ago; the cooldown is %d days" % (key, age, COOLDOWN_DAYS))
    json.dump(cache, open(cache_path, "w"))


def check_secrets():
    if not os.path.exists(os.path.join(TOOLS, "gitleaks")):
        return fail("tools", "gitleaks is not installed (python3 scripts/install_tools.py)")
    has_commits = run(["git", "rev-parse", "--verify", "HEAD"]).returncode == 0
    if has_commits:
        res = run(["gitleaks", "git", "--no-banner", "--redact", "--exit-code", "1", "."])
        if res.returncode != 0:
            fail("secrets", "gitleaks found a secret in the git history:\n" + (res.stdout + res.stderr)[-1500:])
    # the working tree too: what is about to be committed (tracked and untracked, never ignored files)
    listed = run(["git", "ls-files", "-co", "--exclude-standard"]).stdout.split("\n")
    tops = sorted({f.split("/")[0] for f in listed if f})
    for top in tops:
        res = run(["gitleaks", "dir", "--no-banner", "--redact", "--exit-code", "1", top])
        if res.returncode != 0:
            fail("secrets", "gitleaks found a secret under %s:\n%s" % (top, (res.stdout + res.stderr)[-1500:]))
    if not has_commits:
        notes.append("no commits yet: the working tree was scanned for secrets, not the history")


# Constructs that are allowed only where a reviewer has looked. The baseline holds a
# count per file; any new occurrence fails the gate until it is reviewed and recorded.
PATTERNS = {
    "unsafe": r"\bunsafe\b",
    "process_spawn": r"\bCommand::new\(",
    "shell": r'Command::new\("(sh|bash|zsh|cmd|powershell)"',
    "tls_off": r"danger_accept_invalid|NoCertificateVerification|verify_mode\(.*None",
    "sql_format": r'\.(execute|execute_batch|prepare|prepare_cached|query_row|query|exec|q|q1)\(\s*&format!\(',
    # SQL pushdown (sql_pushdown_spec §8.4): every place the compiler turns text into
    # CompiledSql, the one type the pushdown backend executes, is reviewed.
    "compiled_sql": r"CompiledSql::new\(",
    # ftern invariant: no floating point near money. Every f32/f64 is reviewed.
    "float": r"\b(f32|f64)\b",
    "panic_on_input": r"\.unwrap\(\)\s*;\s*//\s*input",
}


def code_findings():
    found = {}
    roots = [os.path.join(ROOT, "crates", c, "src") for c in sorted(os.listdir(os.path.join(ROOT, "crates")))] if os.path.isdir(os.path.join(ROOT, "crates")) else []
    for base, _dirs, files in (w for r in roots for w in os.walk(r)):
        for name in sorted(files):
            if not name.endswith(".rs"):
                continue
            rel = os.path.relpath(os.path.join(base, name), ROOT)
            text = read(rel)
            for key, rx in PATTERNS.items():
                n = len(re.findall(rx, text))
                if n:
                    found["%s:%s" % (rel, key)] = n
    return found


def check_code():
    found = code_findings()
    path = os.path.join(ROOT, "security", "code-baseline.json")
    if "--update-baseline" in sys.argv:
        old = json.load(open(path)) if os.path.exists(path) else {}
        json.dump({"comment": old.get("comment", ""), "reviewed": found, "why": old.get("why", {})}, open(path, "w"), indent=2, sort_keys=True)
        notes.append("code baseline rewritten: review the diff before committing it")
        return
    base = json.load(open(path)).get("reviewed", {})
    for key, n in sorted(found.items()):
        if n > base.get(key, 0):
            fail("code", "%s: %d occurrence(s), %d reviewed. Review it, then record it with --update-baseline." % (key, n, base.get(key, 0)))
    res = run(["cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings"])
    if res.returncode != 0:
        fail("code", "cargo clippy -D warnings failed:\n" + "\n".join(res.stderr.strip().splitlines()[-25:]))


def check_workflows():
    wdir = os.path.join(ROOT, ".github", "workflows")
    for name in sorted(os.listdir(wdir)) if os.path.isdir(wdir) else []:
        text = read(os.path.join(".github", "workflows", name))
        if not re.search(r"^permissions:", text, re.M):
            fail("workflows", "%s does not state its token permissions" % name)
        for use in re.findall(r"uses:\s*(\S+)", text):
            if use.startswith("./"):
                continue
            if not re.search(r"@[0-9a-f]{40}$", use):
                fail("workflows", "%s uses %s, which is not pinned to a commit" % (name, use))
        if re.search(r"pull_request_target", text):
            fail("workflows", "%s uses pull_request_target" % name)


def check_toolchain():
    pin = re.search(r'channel = "([^"]+)"', read("rust-toolchain.toml")).group(1)
    msrv = re.search(r'rust-version = "([^"]+)"', read("Cargo.toml")).group(1)
    if not pin.startswith(msrv):
        fail("toolchain", "rust-toolchain.toml pins %s but Cargo.toml says rust-version %s" % (pin, msrv))
    wdir = os.path.join(ROOT, ".github", "workflows")
    for name in sorted(os.listdir(wdir)) if os.path.isdir(wdir) else []:
        for v in re.findall(r"RUST_TOOLCHAIN:\s*\"?([0-9.]+)", read(os.path.join(".github", "workflows", name))):
            if v != pin:
                fail("toolchain", "%s names Rust %s but rust-toolchain.toml pins %s" % (name, v, pin))


def write_sbom():
    if not os.path.exists(os.path.join(TOOLS, "cargo-cyclonedx")):
        return notes.append("no bill of materials written (python3 scripts/install_tools.py --sbom)")
    res = run(["cargo", "cyclonedx", "--format", "json", "--override-filename", "ftern.cdx"])
    if res.returncode != 0:
        return fail("sbom", "cargo cyclonedx failed: " + res.stderr[-400:])
    # In a workspace, cargo-cyclonedx writes one file beside each crate's manifest.
    dest = os.path.join(ROOT, "target", "security", "sbom")
    os.makedirs(dest, exist_ok=True)
    crates_dir = os.path.join(ROOT, "crates")
    crates = [c for c in sorted(os.listdir(crates_dir)) if os.path.exists(os.path.join(crates_dir, c, "Cargo.toml"))]
    missing = []
    for crate in crates:
        src = os.path.join(crates_dir, crate, "ftern.cdx.json")
        if os.path.exists(src):
            os.replace(src, os.path.join(dest, crate + ".cdx.json"))
        else:
            missing.append(crate)
    if missing:
        return fail("sbom", "cargo cyclonedx wrote no bill of materials for: " + ", ".join(missing))
    notes.append("bills of materials: target/security/sbom/ (%d crates)" % len(crates))


if __name__ == "__main__":
    pkgs = lock_packages()
    check_lock_sources(pkgs)
    check_cargo_deny()
    check_cooldown(pkgs)
    check_secrets()
    check_code()
    check_workflows()
    check_toolchain()
    if "--sbom" in sys.argv:
        write_sbom()
    for n in notes:
        print("note:", n)
    if failures:
        print("\nSECURITY GATE FAILED (%d)" % len(failures))
        for f in failures:
            print(" -", f)
        sys.exit(1)
    print("security gate passed: %d locked crates checked" % sum(1 for p in pkgs if "source" in p))

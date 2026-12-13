#!/usr/bin/env python3
"""Build the ftern release artifacts for one platform. It never publishes anything.

Everything lands in dist/<version>/ (gitignored):

  python/  ftern-<v>-cp39-abi3-<platform>.whl     a wheel for this target
           ftern-<v>.tar.gz                       the sdist (with --sdist; build it once)
  cli/     ftern-v<v>-<triple>.tar.gz | .zip      the CLI binary, LICENSE, THIRD_PARTY_LICENSES.txt, README
  (every binary artifact carries THIRD_PARTY_LICENSES.txt for its target: scripts/third_party_licenses.py)
           manifest.xml                           the Excel add-in manifest
  SHA256SUMS-<triple>.txt

Steps (default: all of them for the host):
  check    the version is the same everywhere and the embedded copies are fresh
  crates   cargo publish --workspace --dry-run (the crates.io packages build from their sources)
  python   maturin wheel (+ sdist)
  cli      the release binary archive

Usage:
  python3 scripts/package_release.py [steps...] [--target <rust triple>] [--sdist]
                                     [--allow-dirty]
npm is not part of this release: the Node binding (crates/ftern-node) is not packaged yet.
Needs: cargo and maturin (python3 scripts/install_tools.py --release-only).
"""
import glob
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tarfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOLS = os.path.join(ROOT, ".tools", "bin")
BINDINGS = ["ftern-py", "ftern-node", "ftern-wasm"]  # never published to crates.io
STEPS = ["check", "crates", "python", "cli"]


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def run(cmd, cwd=ROOT, env=None):
    print("+ " + " ".join(cmd), flush=True)
    subprocess.check_call(cmd, cwd=cwd, env=env)


def tool(name):
    local = os.path.join(TOOLS, name + (".exe" if os.name == "nt" else ""))
    if os.path.exists(local):
        return local
    found = shutil.which(name)
    if not found:
        sys.exit("%s not found (python3 scripts/install_tools.py --release-only)" % name)
    return found


def host_triple():
    out = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, text=True)
    return re.search(r"^host: (\S+)$", out, re.M).group(1)


def version():
    return re.search(r'\[workspace\.package\][^\[]*?\nversion = "([^"]+)"', read("Cargo.toml")).group(1)


def build_env(target):
    env = dict(os.environ)
    if target.endswith("apple-darwin"):
        # Without this a wheel or addon is tagged for the build machine's macOS and refuses to
        # install on older ones. 11.0 is the oldest macOS on Apple silicon.
        env.setdefault("MACOSX_DEPLOYMENT_TARGET", "11.0")
    return env


def step_check(v):
    problems = []
    for name, want in re.findall(r'^(ftern[\w-]*) = \{ path = "crates/[^"]+", version = "=([^"]+)" \}', read("Cargo.toml"), re.M):
        if want != v:
            problems.append("Cargo.toml pins %s at =%s, not =%s" % (name, want, v))
    m = re.search(r"<Version>([^<]+)</Version>", read("addin/manifest.xml"))
    if m and not (m.group(1) == v or m.group(1).startswith(v + ".")):
        problems.append("addin/manifest.xml <Version> is %s" % m.group(1))
    if problems:
        sys.exit("version check failed for %s:\n  %s" % (v, "\n  ".join(problems)))
    run([sys.executable, os.path.join("scripts", "sync_embedded.py"), "--check"])
    print("versions agree: %s" % v)


def clear_stale_dry_run_sources():
    """A dry run packages the crates into a temporary local registry. While the version is
    unchanged, cargo treats an earlier dry run's copy of a sibling crate as current: both
    its unpacked sources (~/.cargo/registry/src/-<hash>/) and its compiled artifacts. A
    crate would then be verified against a stale sibling. So remove those unpacked copies
    (ftern crates in local registries only, whose directory names start with '-'; never
    the crates.io cache), and build each dry run in a fresh target directory."""
    home = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
    src = os.path.join(home, "registry", "src")
    names = {m for m in re.findall(r'^(ftern[\w-]*) = \{ path = ', read("Cargo.toml"), re.M)} | {"ftern-cli"}
    for reg in sorted(os.listdir(src)) if os.path.isdir(src) else []:
        if not reg.startswith("-"):
            continue
        for entry in sorted(os.listdir(os.path.join(src, reg))):
            if entry.rsplit("-", 1)[0] in names:
                shutil.rmtree(os.path.join(src, reg, entry))
                print("removed stale dry-run sources: %s" % os.path.join(reg, entry))


def step_crates(allow_dirty):
    clear_stale_dry_run_sources()
    cmd = ["cargo", "publish", "--workspace", "--dry-run", "--locked"]
    for b in BINDINGS:
        cmd += ["--exclude", b]
    if allow_dirty:
        cmd.append("--allow-dirty")
    # A fresh target directory, removed afterwards (it holds a full DuckDB build).
    tdir = os.path.join(ROOT, "target", "publish-check")
    shutil.rmtree(tdir, ignore_errors=True)
    try:
        run(cmd, env=dict(os.environ, CARGO_TARGET_DIR=tdir))
    finally:
        shutil.rmtree(tdir, ignore_errors=True)
        shutil.rmtree(os.path.join(ROOT, "target", "package"), ignore_errors=True)


def notices(package, target, dest):
    """THIRD_PARTY_LICENSES.txt for the binary being built (scripts/third_party_licenses.py)."""
    run([sys.executable, os.path.join("scripts", "third_party_licenses.py"),
         "--package", package, "--target", target, "--out", dest])


def clean_python_package():
    """Remove what a local `maturin develop` or test run leaves inside the package directory
    (bytecode caches, a locally built extension), so the wheel and sdist carry only sources."""
    pkg = os.path.join(ROOT, "crates", "ftern-py", "python", "ftern")
    for d in glob.glob(os.path.join(pkg, "**", "__pycache__"), recursive=True):
        shutil.rmtree(d)
    for pattern in ("_ftern*.so", "_ftern*.pyd", "*.pyc"):
        for f in glob.glob(os.path.join(pkg, pattern)):
            os.remove(f)


def step_python(out, target, sdist):
    maturin = tool("maturin")
    clean_python_package()
    # Inside the Python package, so the wheel carries it: ftern/THIRD_PARTY_LICENSES.txt.
    notices("ftern-py", target, os.path.join(ROOT, "crates", "ftern-py", "python", "ftern", "THIRD_PARTY_LICENSES.txt"))
    dest = os.path.join(out, "python")
    manifest = os.path.join("crates", "ftern-py", "Cargo.toml")
    if sdist:
        run([maturin, "sdist", "--manifest-path", manifest, "--out", dest])
    run([maturin, "build", "--release", "--locked", "--manifest-path", manifest, "--target", target, "--out", dest],
        env=build_env(target))


def step_cli(out, target, v):
    run(["cargo", "build", "--release", "--locked", "-p", "ftern-cli", "--target", target], env=build_env(target))
    exe = "ftern.exe" if "windows" in target else "ftern"
    dest = os.path.join(out, "cli")
    os.makedirs(dest, exist_ok=True)
    stem = "ftern-v%s-%s" % (v, target)
    tpl = os.path.join(ROOT, "target", target, "THIRD_PARTY_LICENSES.txt")
    notices("ftern-cli", target, tpl)
    files = [(os.path.join(ROOT, "target", target, "release", exe), exe),
             (os.path.join(ROOT, "LICENSE"), "LICENSE"), (tpl, "THIRD_PARTY_LICENSES.txt"),
             (os.path.join(ROOT, "README.md"), "README.md")]
    if "windows" in target:
        with zipfile.ZipFile(os.path.join(dest, stem + ".zip"), "w", zipfile.ZIP_DEFLATED) as z:
            for src, name in files:
                z.write(src, "%s/%s" % (stem, name))
    else:
        with tarfile.open(os.path.join(dest, stem + ".tar.gz"), "w:gz") as t:
            for src, name in files:
                t.add(src, "%s/%s" % (stem, name))
    shutil.copyfile(os.path.join(ROOT, "addin", "manifest.xml"), os.path.join(dest, "manifest.xml"))


def checksums(out, target):
    lines = []
    for path in sorted(glob.glob(os.path.join(out, "*", "*"))):
        with open(path, "rb") as f:
            lines.append("%s  %s" % (hashlib.sha256(f.read()).hexdigest(), os.path.relpath(path, out).replace(os.sep, "/")))
    with open(os.path.join(out, "SHA256SUMS-%s.txt" % target), "w", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


def main():
    args = sys.argv[1:]
    target = host_triple()
    if "--target" in args:
        target = args[args.index("--target") + 1]
    steps = [a for a in args if a in STEPS] or STEPS
    v = version()
    out = os.path.join(ROOT, "dist", v)
    os.makedirs(out, exist_ok=True)
    print("ftern %s for %s: %s -> %s" % (v, target, ", ".join(steps), os.path.relpath(out, ROOT)))
    if "check" in steps:
        step_check(v)
    if "crates" in steps:
        step_crates("--allow-dirty" in args)
    if "python" in steps:
        step_python(out, target, "--sdist" in args)
    if "cli" in steps:
        step_cli(out, target, v)
    checksums(out, target)
    print("done: %s" % os.path.relpath(out, ROOT))


if __name__ == "__main__":
    main()

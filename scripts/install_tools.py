#!/usr/bin/env python3
"""Install the pinned security tools into ./.tools (nothing system-wide).

  gitleaks        downloaded from its release page, sha256 verified against security/tools.lock.json
  cargo-deny      built from crates.io with --locked at the pinned version (Cargo verifies registry checksums)
  cargo-cyclonedx same, only with --sbom
  maturin         same, only with --release (builds the Python wheels; scripts/package_release.py)

Usage: python3 scripts/install_tools.py [--sbom] [--release] [--release-only]
  --release-only installs maturin alone (a release build machine needs no gate tools).
"""
import hashlib
import io
import json
import os
import platform
import subprocess
import sys
import tarfile
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOLS = os.path.join(ROOT, ".tools")
LOCK = json.load(open(os.path.join(ROOT, "security", "tools.lock.json")))


def plat():
    system = {"Darwin": "darwin", "Linux": "linux"}.get(platform.system())
    arch = {"arm64": "arm64", "aarch64": "arm64", "x86_64": "x64", "AMD64": "x64"}.get(platform.machine())
    if not system or not arch:
        sys.exit("unsupported platform: %s %s" % (platform.system(), platform.machine()))
    return "%s_%s" % (system, arch)


def install_gitleaks():
    spec = LOCK["gitleaks"]
    dest = os.path.join(TOOLS, "bin", "gitleaks")
    marker = dest + ".version"
    if os.path.exists(dest) and os.path.exists(marker) and open(marker).read() == spec["version"]:
        return
    p = plat()
    url = spec["url"].format(version=spec["version"], platform=p)
    data = urllib.request.urlopen(url, timeout=120).read()
    digest = hashlib.sha256(data).hexdigest()
    if digest != spec["sha256"][p]:
        sys.exit("gitleaks download does not match its pinned sha256 (%s). Nothing was installed." % digest)
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        member = tar.getmember("gitleaks")
        with open(dest, "wb") as out:
            out.write(tar.extractfile(member).read())
    os.chmod(dest, 0o755)
    open(marker, "w").write(spec["version"])
    print("installed gitleaks", spec["version"])


def install_cargo_tool(name):
    version = LOCK[name]["version"]
    dest = os.path.join(TOOLS, "bin", name + (".exe" if os.name == "nt" else ""))
    marker = dest + ".version"
    if os.path.exists(dest) and os.path.exists(marker) and open(marker).read() == version:
        return
    subprocess.check_call(["cargo", "install", "--locked", "--version", version, "--root", TOOLS, name])
    open(marker, "w").write(version)
    print("installed", name, version)


if __name__ == "__main__":
    if "--release-only" not in sys.argv:
        install_gitleaks()
        install_cargo_tool("cargo-deny")
        if "--sbom" in sys.argv:
            install_cargo_tool("cargo-cyclonedx")
    if "--release" in sys.argv or "--release-only" in sys.argv:
        install_cargo_tool("maturin")

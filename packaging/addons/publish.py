#!/usr/bin/env python3
"""Put the packages from build.py on the repository's addons branch.

    packaging/addons/publish.py          commit them in dist/addons-branch
    packaging/addons/publish.py --push   and push the branch

The branch holds catalog.json, which the app reads, and packages/. New
entries replace old ones with the same id; others are kept.
"""

import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BRANCH = "addons"


def step(msg):
    print(f"==> {msg}", flush=True)


def git(*args, cwd=None, check=True, capture=False):
    r = subprocess.run(
        ["git", *args],
        cwd=cwd,
        check=check,
        text=True,
        capture_output=capture,
    )
    return r.stdout.strip() if capture else r.returncode


def version_key(v):
    return tuple(int(p) if p.isdigit() else 0 for p in v.split("."))


def main():
    push = "--push" in sys.argv
    dist = ROOT / "dist" / "addons"
    work = ROOT / "dist" / "addons-branch"
    catalog_path = dist / "catalog.json"
    if not catalog_path.exists():
        sys.exit(f"{catalog_path} not found. Run packaging/addons/build.py first.")
    fresh = json.loads(catalog_path.read_text())["addons"]
    if not fresh:
        sys.exit("The new catalog has no add-ons.")
    for e in fresh:
        f = dist / "packages" / e["url"].rsplit("/", 1)[1]
        if not f.exists():
            sys.exit(f"{f} is missing.")
        if hashlib.sha256(f.read_bytes()).hexdigest() != e["sha256"]:
            sys.exit(f"{f.name} does not match its checksum in the catalog.")

    url = git("remote", "get-url", "origin", cwd=ROOT, capture=True)
    step(f"Preparing the {BRANCH} branch from {url} in {work}")
    shutil.rmtree(work, ignore_errors=True)
    heads = subprocess.run(
        ["git", "ls-remote", "--heads", url, BRANCH], capture_output=True, text=True, check=True
    ).stdout.strip()
    if heads:
        git("clone", "--quiet", "--branch", BRANCH, "--single-branch", url, str(work))
    else:
        step(f"No {BRANCH} branch yet, starting an orphan one")
        git("init", "--quiet", str(work))
        git("symbolic-ref", "HEAD", f"refs/heads/{BRANCH}", cwd=work)
        git("remote", "add", "origin", url, cwd=work)

    packages = work / "packages"
    packages.mkdir(parents=True, exist_ok=True)
    old_path = work / "catalog.json"
    old = json.loads(old_path.read_text())["addons"] if old_path.exists() else []
    merged = {e["id"]: e for e in old if e.get("id")}
    for e in fresh:
        have = merged.get(e["id"])
        if have and version_key(have["version"]) > version_key(e["version"]):
            print(f"warning: {e['id']} {e['version']} is older than the published {have['version']}")
        merged[e["id"]] = e
        name = e["url"].rsplit("/", 1)[1]
        shutil.copy2(dist / "packages" / name, packages / name)

    keep = {e["url"].rsplit("/", 1)[1] for e in list(merged.values()) + old if e.get("url")}
    for f in packages.iterdir():
        if f.name not in keep:
            step(f"Removing old package {f.name}")
            f.unlink()

    entries = sorted(merged.values(), key=lambda e: e["id"])
    old_path.write_text(json.dumps({"addons": entries}, indent=2) + "\n")
    (work / "README.md").write_text(
        "# SimpleClip add-ons\n\nAdd-on packages for SimpleClip for Linux. "
        "The app reads catalog.json. Do not edit by hand.\n"
    )
    (work / ".gitattributes").write_text("* -text\n")

    git("add", "-A", cwd=work)
    if git("diff", "--cached", "--quiet", cwd=work, check=False) == 0:
        step("Nothing changed, nothing to commit.")
        return
    names = ", ".join(f"{e['id']} {e['version']}" for e in fresh)
    git(
        "-c", "user.name=whoevenisxeno",
        "-c", "user.email=whoevenisxeno@users.noreply.github.com",
        "commit", "--quiet", "-m", f"Add-ons: {names}",
        cwd=work,
    )
    step(f"Committed 'Add-ons: {names}' in {work}")
    if push:
        git("push", "origin", BRANCH, cwd=work)
        step(f"Pushed {BRANCH} to {url}")
    else:
        print(f"Not pushed. Check {work}, then run: git -C {work} push origin {BRANCH}")


if __name__ == "__main__":
    main()

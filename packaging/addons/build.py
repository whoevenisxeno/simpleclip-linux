#!/usr/bin/env python3
"""Build the add-ons and package each as a zip, with a catalog.json for them.

    packaging/addons/build.py                 build and package all of them
    packaging/addons/build.py sc-voice share  only these
    packaging/addons/build.py --no-build      package what is already built

Output goes to dist/addons: packages/<id>-<version>.zip and catalog.json.
The version of each add-on comes from its own Cargo.toml and is written into
the packaged manifest. Then run publish.py to put them on the addons branch.
"""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PREFIX = "https://raw.githubusercontent.com/whoevenisxeno/simpleclip-linux/addons/packages/"
# Built in SimpleClip's workspace.
CRATES = ["sc-events", "sc-voice", "sc-roulette", "sc-meme", "sc-keys"]
# Their own workspaces, under addons/.
OWN = ["share"]


def step(msg):
    print(f"==> {msg}", flush=True)


def version_of(cargo_toml):
    for line in cargo_toml.read_text().splitlines():
        m = re.match(r'^version = "(.+)"', line)
        if m:
            return m.group(1)
    sys.exit(f"{cargo_toml} has no version of its own.")


def target_dir(workspace):
    if os.environ.get("CARGO_TARGET_DIR"):
        return Path(os.environ["CARGO_TARGET_DIR"])
    return workspace / "target"


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    build = "--no-build" not in sys.argv
    out = ROOT / "dist" / "addons"
    wanted_crates = [c for c in CRATES if not args or c in args]
    wanted_own = [o for o in OWN if not args or o in args]
    found = []
    for crate in wanted_crates:
        d = ROOT / "crates" / crate
        if (d / "Cargo.toml").exists() and (d / "manifest.json").exists():
            found.append((d, ROOT))
        else:
            print(f"warning: skipping {crate}, it has no Cargo.toml or manifest.json")
    for own in wanted_own:
        d = ROOT / "addons" / own
        if (d / "Cargo.toml").exists() and (d / "manifest.json").exists():
            found.append((d, d))
    if not found:
        sys.exit("No add-ons to package.")

    if build:
        names = [d.name for d, ws in found if ws == ROOT]
        if names:
            step(f"Building {', '.join(names)}")
            cmd = ["cargo", "build", "--release"]
            for n in names:
                cmd += ["-p", n]
            subprocess.run(cmd, cwd=ROOT, check=True)
        for d, ws in found:
            if ws != ROOT:
                step(f"Building {d.name}")
                subprocess.run(["cargo", "build", "--release"], cwd=d, check=True)

    shutil.rmtree(out, ignore_errors=True)
    packages = out / "packages"
    packages.mkdir(parents=True)
    entries = []
    for d, ws in found:
        version = version_of(d / "Cargo.toml")
        text = (d / "manifest.json").read_text()
        m = json.loads(text)
        aid = m["name"]
        if not re.fullmatch(r"[a-z0-9-]{1,32}", aid):
            sys.exit(f"{d.name} has a bad add-on name {aid!r}.")
        exe = m.get("exe") or f"sc-{aid}"
        if exe.endswith(".exe") or "/" in exe:
            sys.exit(f"{d.name}: the program must be a plain Linux name, not {exe!r}.")
        built = target_dir(ws) / "release" / exe
        if not built.exists():
            sys.exit(f"{built} was not found. Build it first or drop --no-build.")
        text = re.sub(r'"version"\s*:\s*"[^"]*"', f'"version": "{version}"', text, count=1)
        name = f"{aid}-{version}.zip"
        zpath = packages / name
        with zipfile.ZipFile(zpath, "w", zipfile.ZIP_DEFLATED) as z:
            z.writestr("manifest.json", text)
            info = zipfile.ZipInfo(exe)
            info.external_attr = 0o755 << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, built.read_bytes())
        data = zpath.read_bytes()
        entries.append(
            {
                "id": aid,
                "title": m.get("title", ""),
                "about": m.get("about", ""),
                "version": version,
                "min_app": m.get("min_app", ""),
                "url": PREFIX + name,
                "size": len(data),
                "sha256": hashlib.sha256(data).hexdigest(),
            }
        )
        step(f"Packaged {aid} {version} ({len(data)} bytes)")

    catalog = out / "catalog.json"
    catalog.write_text(json.dumps({"addons": entries}, indent=2) + "\n")
    step(f"Wrote {catalog}")


if __name__ == "__main__":
    main()

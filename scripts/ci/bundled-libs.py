#!/usr/bin/env python3
"""A library K2 ships outside the app's bundle is no older than the app's.

Two places ship npm code that bun.lock doesn't describe:

- the widget library (src/renderer/zen-lib): packages pinned in
  scripts/zen-lib/vendor-package.json. Its lock goes to osv-scanner too
  (checks.sh audit), which knows advisories; this check needs no network
  and no advisory;
- prebuilt upstream files (src/renderer/public/vendor), which hold other
  packages' code with no lock at all. Those are found by the version a
  package writes in its own licence comment (BANNERS).

0.47.0 moved the app to dompurify 3.5.0 for an advisory, and the widget
library stayed on 3.4.17 for two releases: nothing compared them.

Rules, each a failure:
  - a package the widget library pins that the app has too, in the same line
    (the major; 0.minor below 1.0), is at least the app's version;
  - the copies the widget library really holds (src/shared/zen-lib.json) are
    the pinned ones;
  - a BANNERS package inside a served file is at least the app's version,
    whatever the line;
  - an ALLOWED copy is there at exactly that version, with a reason and a
    review-by date that hasn't passed and is at most 90 days out.

    python3 -I scripts/ci/bundled-libs.py [--root DIR] [--today YYYY-MM-DD]
"""

import argparse
import datetime as dt
import json
import os
import re
import sys

PINS = "scripts/zen-lib/vendor-package.json"
MANIFEST = "src/shared/zen-lib.json"
SERVED = ("src/renderer/zen-lib", "src/renderer/public")
# npm package -> its name and version in the licence comment it ships.
BANNERS = {"dompurify": re.compile(r"@license DOMPurify (\d+\.\d+\.\d+)")}
MAX_DAYS = 90
# (file, package, version) -> (review by, why it may stay behind).
ALLOWED = {
    ("src/renderer/public/vendor/mermaid.min.js", "dompurify", "3.4.0"): (
        "2027-01-15",
        "inside Mermaid 11.16.1's own build, shipped byte for byte; its newest release (12.4.1) still "
        "inlines 3.4.17. Mermaid passes strings, with no SAFE_FOR_TEMPLATES, IN_PLACE, setConfig or "
        "CUSTOM_ELEMENT_HANDLING, which the advisories between the two need. Goes with the next Mermaid update",
    ),
}


def version(v):
    m = re.match(r"(\d+)\.(\d+)\.(\d+)", v)
    if not m:
        sys.exit(f"bundled-libs: {v!r} is not a version this check reads")
    return tuple(int(x) for x in m.groups())


def line(v):
    major, minor, _ = version(v)
    return (major,) if major else (0, minor)


def app_versions(root):
    """Every version of each npm package bun.lock holds."""
    out = {}
    text = open(os.path.join(root, "bun.lock"), encoding="utf-8").read()
    for name, v in re.findall(r'^    "[^"]+": \["(@?[^"@]+)@([0-9][^"]*)"', text, re.M):
        out.setdefault(name, set()).add(v)
    if not out:
        sys.exit("bundled-libs: read no package from bun.lock (its format changed?)")
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
    ap.add_argument("--today", default=None)
    a = ap.parse_args()
    root = os.path.abspath(a.root)
    today = dt.date.fromisoformat(a.today) if a.today else dt.date.today()
    app = app_versions(root)
    bad = []

    pins = json.load(open(os.path.join(root, PINS), encoding="utf-8"))["dependencies"]
    compared = 0
    for name, pin in sorted(pins.items()):
        same = [v for v in app.get(name, ()) if line(v) == line(pin)]
        if not same:
            continue
        compared += 1
        newest = max(same, key=version)
        if version(pin) < version(newest):
            bad.append(f"{PINS}: {name} {pin}, the app has {newest}. Update it: change the version there and in "
                       "scripts/zen-lib/libs.ts, then scripts/vendor-zen-lib.sh --update-lock and "
                       "python3 scripts/zen-lib/gen-daemon-libs.py")
    for lib in json.load(open(os.path.join(root, MANIFEST), encoding="utf-8"))["libs"]:
        pin = pins.get(lib["id"])
        if pin and lib["version"] != pin:
            bad.append(f"{MANIFEST}: holds {lib['id']} {lib['version']}, pinned {pin}: run scripts/vendor-zen-lib.sh")

    used = set()
    copies = 0
    for top in SERVED:
        for d, _, files in os.walk(os.path.join(root, top)):
            for f in sorted(files):
                if not f.endswith((".js", ".mjs")):
                    continue
                path = os.path.join(d, f)
                rel = os.path.relpath(path, root).replace(os.sep, "/")
                text = open(path, encoding="utf-8", errors="replace").read()
                for name, rx in BANNERS.items():
                    for v in sorted(set(rx.findall(text))):
                        copies += 1
                        if name not in app:
                            bad.append(f"{rel}: holds {name} {v}, and bun.lock has none to compare with")
                            continue
                        newest = max(app[name], key=version)
                        if version(v) >= version(newest):
                            continue
                        if (rel, name, v) in ALLOWED:
                            used.add((rel, name, v))
                            continue
                        bad.append(f"{rel}: holds {name} {v}, the app has {newest}")
    if not copies:
        bad.append(f"no copy of {', '.join(BANNERS)} found under {' or '.join(SERVED)}: the check reads nothing")
    for key, (until, why) in ALLOWED.items():
        rel, name, v = key
        by = dt.date.fromisoformat(until)
        if key not in used:
            bad.append(f"ALLOWED names {name} {v} in {rel}, which isn't there or isn't behind: take the row out")
        elif by < today:
            bad.append(f"{rel}: {name} {v} was allowed until {until}: check it again ({why})")
        elif (by - today).days > MAX_DAYS:
            bad.append(f"{rel}: {name} {v} is allowed until {until}, more than {MAX_DAYS} days out")
    for b in bad:
        print(f"bundled-libs: FAIL {b}", file=sys.stderr)
    if bad:
        return 1
    print(f"bundled-libs: ok ({compared} widget library pins the app has too, {copies} inlined copies read, {len(used)} allowed behind)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

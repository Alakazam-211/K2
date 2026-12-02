#!/usr/bin/env python3
"""audit-ignores.py check — the advisory allow-list rules (prd-security-sweep-0464-v1 SS14).

Two files hold the advisories CI lets through:

  osv-scanner.toml    [[IgnoredVulns]] id / ignoreUntil / reason, read by
                      osv-scanner (bun.lock + Cargo.lock). This file is the
                      ledger: every allowed advisory has its reason and its
                      review-by date (ignoreUntil) here.
  .cargo/audit.toml   [advisories] ignore = [...], read by cargo audit (it
                      looks for .cargo/audit.toml, not a root audit.toml).
                      IDs only; each one must also be in osv-scanner.toml.
  deny.toml           [advisories] ignore = [{ id, reason }], read by the
                      app-wide cargo-deny gate (scripts/ci/cargo-deny.sh).
                      Each entry carries its own reason, and its id must
                      also be in osv-scanner.toml (the review-by date).

Rules, each a failure:
  - every entry has an id, a reason of at least 20 characters, and an
    ignoreUntil date;
  - ignoreUntil is after today (an expired entry fails here, and osv-scanner
    itself stops ignoring it on that date) and at most 90 days out;
  - no id twice;
  - every cargo-audit id is in osv-scanner.toml;
  - every cargo-deny ignore is a table with an id and a reason of at least
    20 characters, no id twice, and the id is in osv-scanner.toml;
  - an ignore whose reason rests on how K2 is built keeps that build true
    (BUILD_GUARDS below). RUSTSEC-2026-0620 (curve25519-dalek 4.x, the
    AVX-512 backend) is allowed because that backend is only picked in a
    nightly build, or one that turns on AVX-512 or forces the backend. So
    while any of the three files ignores it, the check fails if
    rust-toolchain.toml (or a legacy rust-toolchain) is not a pinned stable
    version (such as 1.99.1: never nightly, beta or a bare stable), if
    RUSTUP_TOOLCHAIN names nightly, or if any *RUSTFLAGS variable
    (RUSTFLAGS, CARGO_ENCODED_RUSTFLAGS, CARGO_BUILD_RUSTFLAGS,
    CARGO_TARGET_<triple>_RUSTFLAGS), any .cargo/config(.toml), any build.rs
    or any build or release script (scripts/release*.sh, scripts/build-*,
    scripts/package-*, scripts/lib, scripts/ci, scripts/k2sign,
    .github/workflows) names avx512, target-cpu=native,
    curve25519_dalek_backend, a nightly cfg (`--cfg nightly`, or a build
    script's `rustc-cfg=nightly`: the cfg curve25519-dalek's own build.rs
    sets on a nightly compiler) or a `+nightly` override. Drop the ignore (move
    ed25519-dalek and x25519-dalek to curve25519-dalek 5) before any of
    those is needed.

To renew an entry: re-check reachability, update the reason if it changed,
and move ignoreUntil (at most 90 days). To drop one: bump the dependency and
delete the entry from both files.

  python3 scripts/ci/audit-ignores.py check [--today YYYY-MM-DD] [--osv F] [--cargo F] [--deny F] [--root DIR]

--root is the tree the build guards read (default: this checkout).
"""

import argparse
import datetime as dt
import os
import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MAX_DAYS = 90
MIN_REASON = 20


def as_date(v):
    if isinstance(v, dt.datetime):
        return v.date()
    if isinstance(v, dt.date):
        return v
    return None


# Build settings that would pick curve25519-dalek 4.x's AVX-512 backend.
# Case-insensitive. `+nightly` is a `cargo +nightly` override of the pin.
DALEK_AVX512_FLAGS = [
    (re.compile(r"avx512", re.I), "avx512"),
    (re.compile(r"target[-_]cpu\s*=\s*[\"']?native", re.I), "target-cpu=native"),
    (re.compile(r"curve25519_dalek_backend", re.I), "curve25519_dalek_backend"),
    (re.compile(r"(--cfg[=\s]*|rustc-cfg=)[\"']?nightly\b", re.I), "--cfg nightly"),
]
NIGHTLY_OVERRIDE = (re.compile(r"\+nightly\b", re.I), "+nightly")
SKIP_DIRS = {".git", "target", "node_modules", ".claude", ".k2", ".config"}
SELF = Path(__file__).resolve()


def _rustflags_env(env) -> list[tuple[str, str]]:
    out = []
    for k, v in env.items():
        if k in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS") or (
            k.startswith("CARGO_TARGET_") and k.endswith("_RUSTFLAGS")
        ):
            out.append((k, v))
    return sorted(out)


def _build_files(root: Path) -> list[Path]:
    """Every .cargo/config(.toml) and build.rs under root (deps in vendor/
    and third_party/ included), plus the build and release scripts."""
    files: list[Path] = []
    for d, dirs, names in os.walk(root):
        dirs[:] = [x for x in dirs if x not in SKIP_DIRS and not x.startswith("target")]
        dp = Path(d)
        for n in names:
            if n == "build.rs" or (dp.name == ".cargo" and n in ("config", "config.toml")):
                files.append(dp / n)
    sc = root / "scripts"
    for pat in ("release*.sh", "build-*", "package-*", "lib/*", "ci/*", "k2sign/*"):
        files.extend(x for x in sc.glob(pat) if x.is_file())
    wf = root / ".github" / "workflows"
    files.extend(x for x in wf.glob("*.y*ml") if x.is_file())
    return sorted({f for f in files if f.resolve() != SELF})


# A pinned stable Rust: a version number, never a channel name.
PINNED_STABLE = re.compile(r"^\d+\.\d+(\.\d+)?$")


def _channel_not_pinned_stable(root: Path) -> list[str]:
    errs = []
    t = root / "rust-toolchain.toml"
    if t.is_file():
        ch = str(tomllib.loads(t.read_text()).get("toolchain", {}).get("channel", ""))
        if "nightly" in ch.lower():
            errs.append(f"rust-toolchain.toml: channel {ch!r} is nightly")
        elif not PINNED_STABLE.match(ch.strip()):
            errs.append(f"rust-toolchain.toml: channel {ch!r} is not a pinned stable version")
    legacy = root / "rust-toolchain"
    if legacy.is_file():
        text = legacy.read_text().strip()
        if "nightly" in text.lower():
            errs.append("rust-toolchain: names nightly")
        elif not PINNED_STABLE.match(text):
            errs.append(f"rust-toolchain: {text!r} is not a pinned stable version")
    return errs


def guard_dalek_avx512(root: Path, env) -> list[str]:
    errs = _channel_not_pinned_stable(root)
    tc = env.get("RUSTUP_TOOLCHAIN", "")
    if "nightly" in tc.lower():
        errs.append(f"RUSTUP_TOOLCHAIN={tc!r} is nightly")
    for k, v in _rustflags_env(env):
        for rx, what in DALEK_AVX512_FLAGS:
            if rx.search(v):
                errs.append(f"{k} names {what}")
    for f in _build_files(root):
        try:
            text = f.read_text(errors="replace")
        except OSError as e:
            errs.append(f"{f.relative_to(root)}: can't read ({e})")
            continue
        for rx, what in DALEK_AVX512_FLAGS + [NIGHTLY_OVERRIDE]:
            m = rx.search(text)
            if m:
                line = text.count("\n", 0, m.start()) + 1
                errs.append(f"{f.relative_to(root)}:{line} names {what}")
    return errs


# id -> (what the reason rests on, the guard). The guard runs while the id
# is ignored in any of the three files.
BUILD_GUARDS = {
    "RUSTSEC-2026-0620": (
        "curve25519-dalek 4.x's AVX-512 backend is never picked (stable Rust, no AVX-512 flags)",
        guard_dalek_avx512,
    ),
}


def check_build_guards(ignored: set[str], root: Path, env) -> list[str]:
    errs = []
    for vid, (rests_on, fn) in BUILD_GUARDS.items():
        if vid not in ignored:
            continue
        for e in fn(root, env):
            errs.append(f"{vid} is allowed because {rests_on}, but {e}; drop the ignore (fix the dependency) or undo that")
    return errs


def check(osv_path: Path, cargo_path: Path, deny_path: Path, today: dt.date,
          root: Path = ROOT, env=None) -> list[str]:
    errs: list[str] = []
    osv = tomllib.loads(osv_path.read_text())
    cargo = tomllib.loads(cargo_path.read_text())
    entries = osv.get("IgnoredVulns", [])
    if not isinstance(entries, list):
        return [f"{osv_path.name}: IgnoredVulns must be an array of tables"]
    seen: set[str] = set()
    for n, e in enumerate(entries, 1):
        vid = e.get("id")
        where = f"{osv_path.name} entry {n}" + (f" ({vid})" if vid else "")
        if not isinstance(vid, str) or not vid.strip():
            errs.append(f"{where}: no id")
            continue
        if vid in seen:
            errs.append(f"{where}: listed twice")
        seen.add(vid)
        reason = e.get("reason")
        if not isinstance(reason, str) or len(reason.strip()) < MIN_REASON:
            errs.append(f"{where}: needs a reason (at least {MIN_REASON} characters: why it can't be fixed now and why it isn't reachable)")
        until = as_date(e.get("ignoreUntil"))
        if until is None:
            errs.append(f"{where}: needs ignoreUntil (the review-by date, at most {MAX_DAYS} days out)")
        elif until <= today:
            errs.append(f"{where}: expired on {until}; re-check it and move ignoreUntil, or fix it")
        elif (until - today).days > MAX_DAYS:
            errs.append(f"{where}: ignoreUntil {until} is more than {MAX_DAYS} days out")
    ignore = cargo.get("advisories", {}).get("ignore", [])
    if not isinstance(ignore, list):
        errs.append(f"{cargo_path.name}: advisories.ignore must be a list")
        ignore = []
    cargo_seen: set[str] = set()
    for vid in ignore:
        if vid in cargo_seen:
            errs.append(f"{cargo_path.name}: {vid} listed twice")
        cargo_seen.add(vid)
        if vid not in seen:
            errs.append(f"{cargo_path.name}: {vid} has no entry (reason, ignoreUntil) in {osv_path.name}")
    deny = tomllib.loads(deny_path.read_text())
    deny_ignore = deny.get("advisories", {}).get("ignore", [])
    if not isinstance(deny_ignore, list):
        errs.append(f"{deny_path.name}: advisories.ignore must be a list")
        deny_ignore = []
    deny_seen: set[str] = set()
    for n, e in enumerate(deny_ignore, 1):
        if not isinstance(e, dict):
            errs.append(f"{deny_path.name} ignore {n} ({e!r}): must be {{ id = ..., reason = ... }} (a written reason)")
            continue
        vid = e.get("id")
        if not isinstance(vid, str) or not vid.strip():
            errs.append(f"{deny_path.name} ignore {n}: no id")
            continue
        if vid in deny_seen:
            errs.append(f"{deny_path.name}: {vid} listed twice")
        deny_seen.add(vid)
        reason = e.get("reason")
        if not isinstance(reason, str) or len(reason.strip()) < MIN_REASON:
            errs.append(f"{deny_path.name}: {vid} needs a reason (at least {MIN_REASON} characters)")
        if vid not in seen:
            errs.append(f"{deny_path.name}: {vid} has no entry (reason, ignoreUntil) in {osv_path.name}")
    errs.extend(check_build_guards(seen | cargo_seen | deny_seen, root, os.environ if env is None else env))
    return errs


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["check"])
    ap.add_argument("--today", type=dt.date.fromisoformat, default=dt.datetime.now(dt.timezone.utc).date())
    ap.add_argument("--osv", type=Path, default=ROOT / "osv-scanner.toml")
    ap.add_argument("--cargo", type=Path, default=ROOT / ".cargo" / "audit.toml")
    ap.add_argument("--deny", type=Path, default=ROOT / "deny.toml")
    ap.add_argument("--root", type=Path, default=ROOT)
    a = ap.parse_args()
    errs = check(a.osv, a.cargo, a.deny, a.today, a.root.resolve())
    for e in errs:
        print(f"audit-ignores: {e}", file=sys.stderr)
    if errs:
        return 1
    n = len(tomllib.loads(a.osv.read_text()).get("IgnoredVulns", []))
    print(f"audit-ignores: {n} allowed advisories, each with a reason and a review date within {MAX_DAYS} days")
    return 0


if __name__ == "__main__":
    sys.exit(main())

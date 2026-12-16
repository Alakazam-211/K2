#!/usr/bin/env bash
# affected-targets.sh — map a git diff to targeted tier-0 check/test commands.
#
# Usage:
#   scripts/ci/affected-targets.sh [--working-tree] [--json] [--root DIR] <base-sha>
#
# Inspects `git diff --name-only <base-sha>...HEAD` (and, when --working-tree
# is given, staged, unstaged, and untracked files) and reports:
#   - affected Rust workspace crates (-p <crate> --lib)
#   - affected integration test binaries (--test <bin>, including grouped tests)
#   - affected Vitest test files (direct + sibling *.test.ts(x) / *.spec.ts(x))
#   - affected offline shell tests (tests/packaging/*.sh, tests/cli/*.sh)
#   - signals for dual-brand (brand/ or k2-brand/ changed) and help_native (cli/ changed)
#   - ready-to-run tier-0 commands (using `cargo clippy ... -- -D warnings`,
#     never flipping RUSTFLAGS mid-job).
#
# Offline, zero cargo, safe on Compute checkouts owned by another user.
set -euo pipefail

usage() {
    echo "usage: affected-targets.sh [--working-tree] [--json] [--root DIR] <base-sha>" >&2
    exit 2
}

WORKING_TREE=0
JSON_OUT=0
ROOT=""
BASE=""

while [ $# -gt 0 ]; do
    case "$1" in
        --working-tree) WORKING_TREE=1; shift ;;
        --json) JSON_OUT=1; shift ;;
        --root)
            [ $# -ge 2 ] || usage
            ROOT="$2"
            shift 2
            ;;
        -h|--help)
            usage
            ;;
        -*)
            echo "affected-targets: unknown flag: $1" >&2
            usage
            ;;
        *)
            if [ -n "$BASE" ]; then
                echo "affected-targets: unexpected extra argument: $1" >&2
                usage
            fi
            BASE="$1"
            shift
            ;;
    esac
done

[ -n "$BASE" ] || usage
if [ -z "$ROOT" ]; then
    ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
fi
[ -d "$ROOT" ] || { echo "affected-targets: root directory not found: $ROOT" >&2; exit 2; }

exec python3 -B - "$ROOT" "$BASE" "$WORKING_TREE" "$JSON_OUT" <<'PY'
import json
import os
import subprocess
import sys
import tomllib
from pathlib import Path

root = Path(sys.argv[1]).resolve()
base = sys.argv[2]
working_tree = sys.argv[3] == "1"
json_out = sys.argv[4] == "1"


def git(*args):
    cmd = ["git", "-c", "safe.directory=*", "-C", str(root), *args]
    return subprocess.run(cmd, capture_output=True, text=True)


verify = git("rev-parse", "--verify", f"{base}^{{commit}}")
if verify.returncode != 0:
    err = verify.stderr.strip() or f"invalid commit: {base}"
    print(f"affected-targets: invalid base-sha '{base}': {err}", file=sys.stderr)
    sys.exit(2)
resolved_base = verify.stdout.strip()

diff_res = git("diff", "--name-only", f"{resolved_base}...HEAD")
if diff_res.returncode != 0:
    # Fallback for shallow/unrelated histories where merge-base is absent.
    diff_res = git("diff", "--name-only", f"{resolved_base}..HEAD")
    if diff_res.returncode != 0:
        print(f"affected-targets: git diff failed: {diff_res.stderr.strip()}", file=sys.stderr)
        sys.exit(2)

changed = set(line.strip() for line in diff_res.stdout.splitlines() if line.strip())
if working_tree:
    for args in (
        ("diff", "--cached", "--name-only"),
        ("diff", "--name-only"),
        ("ls-files", "--others", "--exclude-standard"),
    ):
        res = git(*args)
        if res.returncode != 0:
            print(f"affected-targets: git {' '.join(args)} failed: {res.stderr.strip()}", file=sys.stderr)
            sys.exit(2)
        for line in res.stdout.splitlines():
            if line.strip():
                changed.add(line.strip())

changed_files = sorted(changed)

# Discover workspace members (dir -> package name) from root Cargo.toml.
members = []  # list of (rel_dir_posix, pkg_name)
root_cargo = root / "Cargo.toml"
if root_cargo.is_file():
    data = tomllib.loads(root_cargo.read_text(encoding="utf-8"))
    for m in data.get("workspace", {}).get("members", []):
        m_norm = m.strip("/").replace("\\", "/")
        m_toml = root / m_norm / "Cargo.toml"
        if not m_toml.is_file():
            continue
        pkg = tomllib.loads(m_toml.read_text(encoding="utf-8")).get("package", {}).get("name")
        if pkg:
            members.append((m_norm, pkg))
# Longest prefix first so nested paths match their exact member.
members.sort(key=lambda item: (-len(item[0]), item[0]))

crates = set()
integration_tests = set()  # (pkg, test_bin_name)
shared_test_harness_crates = set()
vitest_files = set()
shell_tests = set()

workspace_wide = False
cli_changed = False
brand_changed = False
web_typecheck = False

TEST_EXTS = (".test.ts", ".test.tsx", ".spec.ts", ".spec.tsx")
SRC_EXTS = (".ts", ".tsx", ".mts", ".cts")


def match_member(rel_path):
    for m_dir, pkg in members:
        if rel_path == m_dir or rel_path.startswith(m_dir + "/"):
            sub = rel_path[len(m_dir) + 1 :] if rel_path.startswith(m_dir + "/") else ""
            return m_dir, pkg, sub
    return None


for rel in changed_files:
    if rel in ("Cargo.toml", "Cargo.lock", ".cargo/config.toml", "rust-toolchain.toml") or rel.startswith(
        ("vendor/", "third_party/")
    ):
        workspace_wide = True

    if rel.startswith("cli/") or rel == "scripts/build-cli.sh":
        cli_changed = True

    if (
        rel.startswith(("brand/", "crates/k2-brand/", "crates/k2-release-keys/", "scripts/brand/"))
        or rel in ("scripts/brand.sh", "scripts/brand-values.mjs")
    ):
        brand_changed = True

    if (
        rel.startswith("src/")
        or rel in ("package.json", "bun.lock")
        or rel.startswith(("tsconfig", "vite.config"))
    ):
        web_typecheck = True

    if rel.endswith(TEST_EXTS):
        if (root / rel).is_file():
            vitest_files.add(rel)
    elif rel.startswith("src/") and rel.endswith(SRC_EXTS):
        stem = rel.rsplit(".", 1)[0]
        for ext in TEST_EXTS:
            cand = stem + ext
            if (root / cand).is_file():
                vitest_files.add(cand)

    if (rel.startswith(("tests/packaging/", "tests/cli/")) and rel.endswith(".sh")) and (root / rel).is_file():
        shell_tests.add(rel)

    matched = match_member(rel)
    if matched:
        m_dir, pkg, sub = matched
        crates.add(pkg)
        if sub.startswith("tests/"):
            rest = sub[len("tests/") :]
            parts = rest.split("/")
            if len(parts) == 1 and parts[0].endswith(".rs"):
                stem = parts[0][:-3]
                if stem not in ("common", "support"):
                    integration_tests.add((pkg, stem))
                else:
                    shared_test_harness_crates.add(pkg)
            elif len(parts) >= 2:
                group = parts[0]
                if (root / m_dir / "tests" / group / "main.rs").is_file():
                    integration_tests.add((pkg, group))
                elif group in ("common", "support"):
                    shared_test_harness_crates.add(pkg)

sorted_crates = sorted(crates)
sorted_int_tests = [
    {"crate": pkg, "test": bin_name} for pkg, bin_name in sorted(integration_tests)
]
sorted_shared_harness = sorted(shared_test_harness_crates)
sorted_vitest = sorted(vitest_files)
sorted_shell_tests = sorted(shell_tests)

dual_brand_needed = brand_changed or cli_changed
help_native_needed = cli_changed

tests_by_crate = {}
for pkg, bin_name in sorted(integration_tests):
    tests_by_crate.setdefault(pkg, []).append(bin_name)

# Build recommended tier-0 commands (targeted targets instead of --all-targets
# for single-crate edits, and never flipping RUSTFLAGS mid-job).
commands = {
    "cargo_check": [],
    "cargo_clippy": [],
    "cargo_nextest": [],
    "vitest": None,
    "typecheck": None,
    "shell_tests": [f"bash {p}" for p in sorted_shell_tests],
}

if workspace_wide:
    commands["cargo_check"].append("cargo check --locked --workspace --exclude k2 --all-targets")
    if sorted_crates:
        p_flags = " ".join(f"-p {c}" for c in sorted_crates)
        commands["cargo_clippy"].append(
            f"cargo clippy --locked {p_flags} --all-targets --no-deps -- -D warnings"
        )
    else:
        commands["cargo_clippy"].append(
            "cargo clippy --locked --workspace --exclude k2 --all-targets --no-deps -- -D warnings"
        )
elif sorted_crates:
    for pkg in sorted_crates:
        if pkg in shared_test_harness_crates:
            target_flags = "--all-targets"
        else:
            parts = ["--lib"]
            for bin_name in tests_by_crate.get(pkg, []):
                parts.extend(["--test", bin_name])
            target_flags = " ".join(parts)
        commands["cargo_check"].append(f"cargo check --locked -p {pkg} {target_flags}")
        commands["cargo_clippy"].append(
            f"cargo clippy --locked -p {pkg} {target_flags} --no-deps -- -D warnings"
        )

for pkg in sorted_crates:
    if pkg == "k2":
        # Desktop Tauri crate tests run on macOS; keep lib check targeted.
        continue
    args = ["cargo", "nextest", "run", "--locked", "-p", pkg, "--lib"]
    for bin_name in tests_by_crate.get(pkg, []):
        args.extend(["--test", bin_name])
    commands["cargo_nextest"].append(" ".join(args))

if help_native_needed and "bash tests/cli/help_native.sh" not in commands["shell_tests"]:
    commands["shell_tests"].append("bash tests/cli/help_native.sh")

if sorted_vitest:
    commands["vitest"] = "npx vitest run " + " ".join(sorted_vitest)

if web_typecheck:
    commands["typecheck"] = "npx tsc -p tsconfig.web.json --noEmit"

result = {
    "base": resolved_base,
    "working_tree": working_tree,
    "changed_files": changed_files,
    "crates": sorted_crates,
    "integration_tests": sorted_int_tests,
    "shared_test_harness_crates": sorted_shared_harness,
    "vitest_files": sorted_vitest,
    "shell_tests": sorted_shell_tests,
    "flags": {
        "workspace_wide": workspace_wide,
        "cli_changed": cli_changed,
        "brand_changed": brand_changed,
        "dual_brand_needed": dual_brand_needed,
        "help_native_needed": help_native_needed,
        "web_typecheck": web_typecheck,
    },
    "commands": commands,
}

if json_out:
    print(json.dumps(result, indent=2))
    sys.exit(0)

print(f"Base: {resolved_base[:10]} ({len(changed_files)} changed file(s))")
print("Crates:", ", ".join(sorted_crates) if sorted_crates else "none")
if sorted_int_tests:
    print(
        "Integration tests:",
        ", ".join(f"{t['crate']}:{t['test']}" for t in sorted_int_tests),
    )
if sorted_shared_harness:
    print("Shared test harness touched:", ", ".join(sorted_shared_harness))
if sorted_vitest:
    print("Vitest files:", ", ".join(sorted_vitest))
if sorted_shell_tests:
    print("Shell tests:", ", ".join(sorted_shell_tests))

active_flags = [k for k, v in result["flags"].items() if v]
print("Flags:", ", ".join(active_flags) if active_flags else "none")
print("")
print("Tier-0 commands:")
for cmd in commands["cargo_check"]:
    print(f"  {cmd}")
for cmd in commands["cargo_clippy"]:
    print(f"  {cmd}")
for cmd in commands["cargo_nextest"]:
    print(f"  {cmd}")
if commands["typecheck"]:
    print(f"  {commands['typecheck']}")
if commands["vitest"]:
    print(f"  {commands['vitest']}")
for cmd in commands["shell_tests"]:
    print(f"  {cmd}")
if dual_brand_needed:
    print("  # Dual-brand check recommended: run Rust check/tests under both default brand/k2 and K2_BRAND_DIR=brand/k5")
PY

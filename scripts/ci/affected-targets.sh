#!/usr/bin/env bash
# affected-targets.sh — map a git diff to targeted tier-0 check/test commands.
#
# Usage:
#   scripts/ci/affected-targets.sh [--working-tree] [--json] [--root DIR] <base-sha>
#
# Inspects `git diff --name-only --no-renames <base-sha>...HEAD` (and, when
# --working-tree is given, staged, unstaged, and untracked files) and reports:
#   - affected Rust workspace crates (respecting lib vs bin-only targets)
#   - affected integration test binaries (--test <bin>, including grouped tests)
#   - affected Vitest test files (direct + sibling *.test.ts(x) / *.spec.ts(x))
#   - affected offline shell tests (tests/packaging/*.sh, tests/cli/*.sh)
#   - unclassified files (scripts, workflows, docs, etc.) with fallback notice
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
import shlex
import subprocess
import sys
import tomllib
from pathlib import Path

root = Path(sys.argv[1]).resolve()
base = sys.argv[2]
working_tree = sys.argv[3] == "1"
json_out = sys.argv[4] == "1"


def git(*args):
    cmd = [
        "git",
        "-c",
        "safe.directory=*",
        "-c",
        "core.quotePath=false",
        "-C",
        str(root),
        *args,
    ]
    return subprocess.run(cmd, capture_output=True, text=True)


verify = git("rev-parse", "--verify", f"{base}^{{commit}}")
if verify.returncode != 0:
    err = verify.stderr.strip() or f"invalid commit: {base}"
    print(f"affected-targets: invalid base-sha '{base}': {err}", file=sys.stderr)
    sys.exit(2)
resolved_base = verify.stdout.strip()

diff_res = git("diff", "--name-only", "--no-renames", f"{resolved_base}...HEAD")
if diff_res.returncode != 0:
    # Fallback for shallow/unrelated histories where merge-base is absent.
    diff_res = git("diff", "--name-only", "--no-renames", f"{resolved_base}..HEAD")
    if diff_res.returncode != 0:
        print(f"affected-targets: git diff failed: {diff_res.stderr.strip()}", file=sys.stderr)
        sys.exit(2)

changed = set(line.strip() for line in diff_res.stdout.splitlines() if line.strip())
if working_tree:
    for args in (
        ("diff", "--cached", "--name-only", "--no-renames"),
        ("diff", "--name-only", "--no-renames"),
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


def inspect_member(m_dir):
    """Return target metadata for workspace member at relative directory `m_dir`."""
    m_root = root / m_dir
    m_toml = m_root / "Cargo.toml"
    if not m_toml.is_file():
        return None
    data = tomllib.loads(m_toml.read_text(encoding="utf-8"))
    pkg_tbl = data.get("package", {})
    pkg = pkg_tbl.get("name")
    if not pkg:
        return None

    has_lib = "lib" in data or (m_root / "src/lib.rs").is_file()
    autobins = pkg_tbl.get("autobins", True)

    # Map relative path (under crate root) -> {name, test, required_features}.
    bins_by_path = {}
    bins_by_name = {}
    for b in data.get("bin", []):
        name = b.get("name")
        if not name:
            continue
        raw_path = b.get("path")
        if raw_path:
            b_path = raw_path.lstrip("./").replace("\\", "/")
        elif name == pkg and (m_root / "src/main.rs").is_file():
            b_path = "src/main.rs"
        elif (m_root / f"src/bin/{name}.rs").is_file():
            b_path = f"src/bin/{name}.rs"
        elif (m_root / f"src/bin/{name}/main.rs").is_file():
            b_path = f"src/bin/{name}/main.rs"
        else:
            b_path = f"src/bin/{name}.rs"
        info = {
            "name": name,
            "path": b_path,
            "test": b.get("test", True),
            "required_features": b.get("required-features", []),
        }
        bins_by_path[b_path] = info
        bins_by_name[name] = info

    if autobins:
        if (m_root / "src/main.rs").is_file() and "src/main.rs" not in bins_by_path:
            info = {"name": pkg, "path": "src/main.rs", "test": True, "required_features": []}
            bins_by_path["src/main.rs"] = info
            bins_by_name.setdefault(pkg, info)
        bin_dir = m_root / "src/bin"
        if bin_dir.is_dir():
            for entry in sorted(bin_dir.iterdir()):
                if entry.is_file() and entry.suffix == ".rs":
                    b_path = f"src/bin/{entry.name}"
                    if b_path not in bins_by_path:
                        info = {
                            "name": entry.stem,
                            "path": b_path,
                            "test": True,
                            "required_features": [],
                        }
                        bins_by_path[b_path] = info
                        bins_by_name.setdefault(entry.stem, info)
                elif entry.is_dir() and (entry / "main.rs").is_file():
                    b_path = f"src/bin/{entry.name}/main.rs"
                    if b_path not in bins_by_path:
                        info = {
                            "name": entry.name,
                            "path": b_path,
                            "test": True,
                            "required_features": [],
                        }
                        bins_by_path[b_path] = info
                        bins_by_name.setdefault(entry.name, info)

    tests_by_name = {}
    for t in data.get("test", []):
        name = t.get("name")
        if not name:
            continue
        tests_by_name[name] = {
            "name": name,
            "required_features": t.get("required-features", []),
        }

    return {
        "dir": m_dir,
        "pkg": pkg,
        "has_lib": has_lib,
        "has_bins": bool(bins_by_name),
        "bins_by_path": bins_by_path,
        "bins_by_name": bins_by_name,
        "tests_by_name": tests_by_name,
    }


# Discover workspace members from root Cargo.toml.
members = []  # list of member metadata dicts
members_by_pkg = {}
root_cargo = root / "Cargo.toml"
if root_cargo.is_file():
    data = tomllib.loads(root_cargo.read_text(encoding="utf-8"))
    for m in data.get("workspace", {}).get("members", []):
        m_norm = m.strip("/").replace("\\", "/")
        meta = inspect_member(m_norm)
        if meta:
            members.append(meta)
            members_by_pkg[meta["pkg"]] = meta
# Longest prefix first so nested paths match their exact member.
members.sort(key=lambda item: (-len(item["dir"]), item["dir"]))

crates = set()
lib_touched_crates = set()
bins_touched_by_crate = {}  # pkg -> set of bin names
generic_bin_touched_crates = set()  # pkg where a bin path changed without matching an existing bin
integration_tests = set()  # (pkg, test_bin_name)
shared_test_harness_crates = set()
vitest_files = set()
shell_tests = set()
unclassified_files = set()

workspace_wide = False
cli_changed = False
brand_changed = False
web_typecheck = False

TEST_EXTS = (".test.ts", ".test.tsx", ".spec.ts", ".spec.tsx")
SRC_EXTS = (".ts", ".tsx", ".mts", ".cts")
BRAND_EMBEDDER_CRATES = (
    "k2-brand",
    "k2-release-keys",
    "k2-client",
    "k2-core",
    "k2-root-helper",
    "k5-cli",
)
CLI_EMBEDDER_CRATES = ("k5-cli", "k2-core", "k2-root-helper", "k2-daemon")


def match_member(rel_path):
    for meta in members:
        m_dir = meta["dir"]
        if rel_path == m_dir or rel_path.startswith(m_dir + "/"):
            sub = rel_path[len(m_dir) + 1 :] if rel_path.startswith(m_dir + "/") else ""
            return meta, sub
    return None


def match_bin_subpath(meta, sub):
    """Return matching bin name if `sub` belongs to a crate binary target."""
    if sub in meta["bins_by_path"]:
        return meta["bins_by_path"][sub]["name"]
    if sub.startswith("src/bin/"):
        rest = sub[len("src/bin/") :]
        parts = rest.split("/")
        if len(parts) == 1 and parts[0].endswith(".rs"):
            stem = parts[0][:-3]
            if stem in meta["bins_by_name"]:
                return stem
        elif len(parts) >= 2 and parts[0] in meta["bins_by_name"]:
            return parts[0]
    return None


for rel in changed_files:
    classified = False

    if rel in (
        "Cargo.toml",
        "Cargo.lock",
        ".cargo/config.toml",
        ".config/nextest.toml",
        "rust-toolchain.toml",
    ) or rel.startswith(("vendor/", "third_party/")):
        workspace_wide = True
        classified = True

    if rel.startswith("cli/") or rel == "scripts/build-cli.sh":
        cli_changed = True
        classified = True

    if (
        rel.startswith(("brand/", "crates/k2-brand/", "crates/k2-release-keys/", "scripts/brand/"))
        or rel in ("scripts/brand.sh", "scripts/brand-values.mjs")
    ):
        brand_changed = True
        classified = True

    if (
        rel.startswith("src/")
        or rel in ("package.json", "bun.lock")
        or rel.startswith(("tsconfig", "vite.config"))
    ):
        web_typecheck = True
        classified = True

    if rel.endswith(TEST_EXTS):
        classified = True
        if (root / rel).is_file():
            vitest_files.add(rel)
    elif rel.startswith("src/") and rel.endswith(SRC_EXTS):
        stem = rel.rsplit(".", 1)[0]
        for ext in TEST_EXTS:
            cand = stem + ext
            if (root / cand).is_file():
                vitest_files.add(cand)

    if rel.startswith(("tests/packaging/", "tests/cli/")) and rel.endswith(".sh"):
        classified = True
        if (root / rel).is_file():
            shell_tests.add(rel)

    matched = match_member(rel)
    if matched:
        classified = True
        meta, sub = matched
        m_dir, pkg = meta["dir"], meta["pkg"]
        crates.add(pkg)
        if sub.startswith("tests/"):
            rest = sub[len("tests/") :]
            parts = rest.split("/")
            if len(parts) == 1 and parts[0].endswith(".rs"):
                stem = parts[0][:-3]
                if stem in ("common", "support"):
                    shared_test_harness_crates.add(pkg)
                elif (root / rel).is_file():
                    integration_tests.add((pkg, stem))
            elif len(parts) >= 2:
                group = parts[0]
                if group in ("common", "support"):
                    shared_test_harness_crates.add(pkg)
                elif (root / m_dir / "tests" / group / "main.rs").is_file():
                    integration_tests.add((pkg, group))
        elif sub.startswith(("examples/", "benches/")):
            pass
        else:
            bin_name = match_bin_subpath(meta, sub)
            if bin_name is not None:
                if (root / rel).is_file():
                    bins_touched_by_crate.setdefault(pkg, set()).add(bin_name)
                else:
                    generic_bin_touched_crates.add(pkg)
            elif sub == "src/main.rs" or sub.startswith("src/bin/"):
                generic_bin_touched_crates.add(pkg)
            else:
                lib_touched_crates.add(pkg)

    if not classified:
        unclassified_files.add(rel)

# Brand and CLI edits affect the crates that embed brand.toml / cli/k2.
if brand_changed:
    for pkg in BRAND_EMBEDDER_CRATES:
        if pkg in members_by_pkg:
            crates.add(pkg)
            if members_by_pkg[pkg]["has_lib"]:
                lib_touched_crates.add(pkg)

if cli_changed:
    for pkg in CLI_EMBEDDER_CRATES:
        if pkg in members_by_pkg:
            crates.add(pkg)
            if members_by_pkg[pkg]["has_lib"]:
                lib_touched_crates.add(pkg)

sorted_crates = sorted(crates)
sorted_int_tests = [
    {"crate": pkg, "test": bin_name} for pkg, bin_name in sorted(integration_tests)
]
sorted_shared_harness = sorted(shared_test_harness_crates)
sorted_vitest = sorted(vitest_files)
sorted_shell_tests = sorted(shell_tests)
sorted_unclassified = sorted(unclassified_files)

dual_brand_needed = brand_changed or cli_changed
help_native_needed = cli_changed

tests_by_crate = {}
for pkg, bin_name in sorted(integration_tests):
    tests_by_crate.setdefault(pkg, []).append(bin_name)


def crate_required_features(pkg, for_nextest=False):
    """Collect sorted unique required-features for touched [[bin]]/[[test]] targets."""
    meta = members_by_pkg[pkg]
    feats = set()
    for b in bins_touched_by_crate.get(pkg, set()):
        b_info = meta["bins_by_name"].get(b, {})
        if for_nextest and b_info.get("test") is False:
            continue
        feats.update(b_info.get("required_features", []))
    for t in tests_by_crate.get(pkg, []):
        t_info = meta["tests_by_name"].get(t, {})
        feats.update(t_info.get("required_features", []))
    return sorted(feats)


def crate_target_flags(pkg, for_nextest=False):
    """Build cargo target flags for `pkg`, respecting lib vs bin-only layouts."""
    meta = members_by_pkg[pkg]
    feats = crate_required_features(pkg, for_nextest=for_nextest)
    feat_flags = ["--features", ",".join(feats)] if feats else []

    if pkg in shared_test_harness_crates:
        return ["--all-targets", *feat_flags]

    touched_tests = tests_by_crate.get(pkg, [])
    touched_bins = sorted(bins_touched_by_crate.get(pkg, set()))

    if not meta["has_lib"]:
        parts = []
        if for_nextest:
            # Bin-only crates often keep tests under tests/*.rs (e.g. k5-handover)
            # or have zero tests at all (e.g. test fakes). Run integration tests
            # too and pass --no-tests=pass so zero-test bins don't exit 4.
            bin_or_other_touched = (
                bool(touched_bins)
                or pkg in generic_bin_touched_crates
                or pkg in lib_touched_crates
                or not touched_tests
            )
            if bin_or_other_touched:
                parts.append("--all-targets")
            else:
                for t in touched_tests:
                    parts.extend(["--test", t])
            parts.extend(feat_flags)
            parts.append("--no-tests=pass")
            return parts
        if meta["has_bins"]:
            parts.append("--bins")
        for t in touched_tests:
            parts.extend(["--test", t])
        return (parts or ["--all-targets"]) + feat_flags

    parts = []
    has_bin_selection = False
    want_lib = pkg in lib_touched_crates or (
        not touched_bins and pkg not in generic_bin_touched_crates and not touched_tests
    )
    if for_nextest and (touched_bins or pkg in generic_bin_touched_crates):
        # Include --lib alongside binary targets in dual crates so unit tests
        # in the library run even when the binary shim itself has zero tests.
        want_lib = True
    if want_lib:
        parts.append("--lib")

    if pkg in generic_bin_touched_crates and meta["has_bins"]:
        parts.append("--bins")
        has_bin_selection = True
    else:
        for b in touched_bins:
            b_info = meta["bins_by_name"].get(b, {})
            if for_nextest and b_info.get("test") is False:
                continue
            parts.extend(["--bin", b])
            has_bin_selection = True

    for t in touched_tests:
        parts.extend(["--test", t])

    if not parts:
        parts.append("--lib")
    parts.extend(feat_flags)
    if for_nextest and has_bin_selection:
        parts.append("--no-tests=pass")
    return parts


def fmt_cmd(parts):
    return " ".join(shlex.quote(p) for p in parts)


# Build recommended tier-0 commands (never flipping RUSTFLAGS mid-job).
commands = {
    "cargo_check": [],
    "cargo_clippy": [],
    "cargo_nextest": [],
    "vitest": None,
    "typecheck": None,
    "shell_tests": [f"bash {shlex.quote(p)}" for p in sorted_shell_tests],
}

if workspace_wide:
    commands["cargo_check"].append("cargo check --locked --workspace --exclude k2 --all-targets")
    commands["cargo_clippy"].append(
        "cargo clippy --locked --workspace --exclude k2 --all-targets --no-deps -- -D warnings"
    )
    commands["cargo_nextest"].append("cargo nextest run --locked --workspace --exclude k2")
elif sorted_crates:
    for pkg in sorted_crates:
        flags = crate_target_flags(pkg, for_nextest=False)
        commands["cargo_check"].append(fmt_cmd(["cargo", "check", "--locked", "-p", pkg, *flags]))
        commands["cargo_clippy"].append(
            fmt_cmd(["cargo", "clippy", "--locked", "-p", pkg, *flags, "--no-deps", "--", "-D", "warnings"])
        )
        if pkg == "k2":
            # Desktop Tauri crate tests run on macOS; keep check/clippy only.
            continue
        nx_flags = crate_target_flags(pkg, for_nextest=True)
        commands["cargo_nextest"].append(
            fmt_cmd(["cargo", "nextest", "run", "--locked", "-p", pkg, *nx_flags])
        )

if help_native_needed:
    help_cmd = "bash tests/cli/help_native.sh"
    if help_cmd not in commands["shell_tests"]:
        commands["shell_tests"].append(help_cmd)

if sorted_vitest:
    commands["vitest"] = "npx vitest run " + " ".join(shlex.quote(p) for p in sorted_vitest)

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
    "unclassified_files": sorted_unclassified,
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
if sorted_unclassified:
    print("Unclassified files:", ", ".join(sorted_unclassified))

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
if sorted_unclassified:
    print("  # Unclassified file(s) changed: run the relevant script/CI check or full suite if unsure")
PY

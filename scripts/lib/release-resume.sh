#!/usr/bin/env bash
# release-resume.sh — build-record verification for K2_RELEASE_RESUME=5|6|7
# and pre-run brand-mark gate check (`release.sh --check-bundle`).
#
# Sourced by scripts/release.sh; sets no shell options.
#
# When a release fails at Step 5, 6, or 7 (e.g. a brand-mark check script
# false positive) and only release/check scripts changed, the built, signed,
# and notarized app in target/release/bundle/macos/<App> is still valid.
# Step 4 records a JSON manifest of every file's sha256 inside the .app plus
# the sha256 of the built-input git tree (everything except pure release/
# check scripts, tests, docs, .github, .k2). Resuming at 5, 6, or 7 verifies
# every recorded sha256 and refuses if any built input or app file changed.

K2RR_RECORD_REL="target/release/bundle/.k2-app-build-record.json"

# Deterministic sha256 of the git tree at <ref> covering every built input
# (Rust, renderer, brand/, Cargo.*, package.json, cli/, resources/, NOTICE.md,
# scripts/brand-values.mjs, scripts/lib/build-binaries.sh, scripts/macos-*.sh,
# scripts/lib/release-names.sh, scripts/fetch-*.sh, etc.). Excludes ONLY
# pure check/orchestration scripts, tests, docs, and CI metadata that cannot
# change the bytes of the built macOS .app.
k2_resume_inputs_tree_sha() {
    local root="$1" ref="${2:-HEAD}"
    python3 -I - "$root" "$ref" <<'PY'
import hashlib, subprocess, sys

root, ref = sys.argv[1], sys.argv[2]
EXCLUDED_PREFIXES = (
    "tests/",
    "docs/",
    ".github/",
    ".k2/",
    "scripts/k2sign/",
    "scripts/sign-",
    "scripts/lib/sign-",
    "scripts/windows-",
)
EXCLUDED_EXACT = {
    "scripts/release.sh",
    "scripts/release-lock.sh",
    "scripts/release-timings.sh",
    "scripts/release-add-deferred.sh",
    "scripts/k2-feed.sh",
    "scripts/k5-feed.sh",
    "scripts/linux-sums.sh",
    "scripts/vm-newuser-pair-smoke.sh",
    "scripts/lib/brand-mark-gate.sh",
    "scripts/brand/check-brand-mark.py",
    "scripts/lib/release-gates.sh",
    "scripts/lib/release-line.sh",
    "scripts/lib/release-timer.sh",
    "scripts/lib/release-dry.sh",
    "scripts/lib/release-resume.sh",
    "scripts/lib/release-pin-hashes.sh",
    "scripts/lib/release-mac.sh",
    "scripts/lib/release-repo.sh",
    "scripts/lib/release-source-archives.sh",
    "scripts/lib/compute-release.sh",
    "scripts/lib/release-upload.sh",
    "scripts/lib/ci-client-release.sh",
    "scripts/lib/notary.sh",
    "scripts/lib/wait-progress.sh",
}

def is_built_input(path: str) -> bool:
    if path in EXCLUDED_EXACT:
        return False
    for p in EXCLUDED_PREFIXES:
        if path.startswith(p):
            return False
    return True

out = subprocess.check_output(
    ["git", "-C", root, "ls-tree", "-r", ref],
    text=True,
)
h = hashlib.sha256()
for line in out.splitlines():
    meta, path = line.split("\t", 1)
    if is_built_input(path):
        h.update((meta + "\t" + path + "\n").encode("utf-8"))
print(h.hexdigest())
PY
}

# Write the app build record right after Step 4 (app notarized and stapled).
#   k2_resume_write_record <record> <root> <version> <brand> <app_rel> <base_commit>
k2_resume_write_record() {
    local rec="$1" root="$2" ver="$3" brand="$4" app_rel="$5" base="$6"
    local inputs_sha
    inputs_sha="$(k2_resume_inputs_tree_sha "$root" "$base")" || return 1
    mkdir -p "$(dirname "$rec")" || return 1
    python3 -I - "$rec" "$root" "$ver" "$brand" "$app_rel" "$base" "$inputs_sha" <<'PY'
import hashlib, json, os, sys

rec, root, ver, brand, app_rel, base, inputs_sha = sys.argv[1:8]
app_dir = os.path.join(root, app_rel)
if not os.path.isdir(app_dir):
    sys.exit(f"FATAL: k2_resume_write_record: app dir missing: {app_dir}")

files = {}
for dirpath, dirnames, filenames in os.walk(app_dir):
    dirnames.sort()
    for fn in sorted(filenames):
        full = os.path.join(dirpath, fn)
        rel = os.path.relpath(full, app_dir)
        if os.path.islink(full):
            files[rel] = "symlink:" + os.readlink(full)
        else:
            h = hashlib.sha256()
            with open(full, "rb") as f:
                for chunk in iter(lambda: f.read(65536), b""):
                    h.update(chunk)
            files[rel] = h.hexdigest()

doc = {
    "v": 1,
    "version": ver,
    "brand": brand,
    "app": app_rel,
    "base_commit": base,
    "inputs_tree_sha": inputs_sha,
    "files": files,
}
tmp = rec + ".tmp"
with open(tmp, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
    f.write("\n")
os.replace(tmp, rec)
PY
}

# Update a recorded artifact sha256 in the build record (Step 5 tarball/sigs, Step 6 DMG).
#   k2_resume_record_artifact <record> <field> <file_path>
k2_resume_record_artifact() {
    local rec="$1" field="$2" fpath="$3"
    [ -f "$rec" ] || return 0
    [ -f "$fpath" ] || return 0
    python3 -I - "$rec" "$field" "$fpath" <<'PY'
import hashlib, json, os, sys

rec, field, fpath = sys.argv[1:4]
h = hashlib.sha256()
with open(fpath, "rb") as f:
    for chunk in iter(lambda: f.read(65536), b""):
        h.update(chunk)
doc = json.load(open(rec, "r", encoding="utf-8"))
doc[field] = h.hexdigest()
tmp = rec + ".tmp"
with open(tmp, "w", encoding="utf-8") as f:
    json.dump(doc, f, indent=2, sort_keys=True)
    f.write("\n")
os.replace(tmp, rec)
PY
}

# Verify the build record before resuming at Step 5, 6, or 7.
#   k2_resume_verify <record> <root> <resume_step> <version> <brand> <app_rel> <tarball_rel> <dmg_rel>
k2_resume_verify() {
    local rec="$1" root="$2" rstep="$3" ver="$4" brand="$5" app_rel="$6" tb_rel="$7" dmg_rel="$8"
    local base_ref="HEAD" cur_inputs_sha
    if [ "$(git -C "$root" log -1 --format=%s HEAD 2>/dev/null || true)" = "chore(release): v${ver}" ]; then
        base_ref="HEAD^"
    fi
    if [ ! -f "$rec" ]; then
        echo "ERROR: K2_RELEASE_RESUME=${rstep} requires a build record at $rec (written at the end of Step 4); run a full build first." >&2
        return 1
    fi
    cur_inputs_sha="$(k2_resume_inputs_tree_sha "$root" "$base_ref")" || return 1
    python3 -I - "$rec" "$root" "$rstep" "$ver" "$brand" "$app_rel" "$tb_rel" "$dmg_rel" "$cur_inputs_sha" <<'PY'
import hashlib, json, os, subprocess, sys

rec, root, rstep_s, ver, brand, app_rel, tb_rel, dmg_rel, cur_inputs_sha = sys.argv[1:10]
rstep = int(rstep_s)
doc = json.load(open(rec, "r", encoding="utf-8"))

def fail(msg):
    print(f"ERROR: K2_RELEASE_RESUME={rstep}: {msg}", file=sys.stderr)
    sys.exit(1)

if doc.get("version") != ver:
    fail(f"build record is for version {doc.get('version')}, not {ver} — run a full build")
if doc.get("brand") != brand:
    fail(f"build record is for brand {doc.get('brand')}, not {brand} — run a full build")
if doc.get("app") != app_rel:
    fail(f"build record is for {doc.get('app')}, not {app_rel}")
if doc.get("inputs_tree_sha") != cur_inputs_sha:
    fail(
        f"built inputs changed since the recorded build ({str(doc.get('inputs_tree_sha'))[:12]} -> {cur_inputs_sha[:12]}): "
        "K2_RELEASE_RESUME=5|6|7 only reuses the built app when only release/check scripts changed — run a full build"
    )

# Also refuse if any uncommitted tracked built-input file is dirty in the working tree.
dirty = subprocess.check_output(["git", "-C", root, "diff", "--name-only", "HEAD"], text=True).splitlines()
BUMP_ALLOWED = {
    "package.json", "src-tauri/tauri.conf.json", "cli/k2", "cli/src/prelude.sh",
    "Cargo.lock", "src-tauri/Cargo.toml", "crates/k2-core/Cargo.toml",
    "crates/k2-daemon/Cargo.toml", "crates/k2-menubar/Cargo.toml",
    "crates/k2-client/Cargo.toml", "WHATS_NEW.md", "NOTICE.md",
    "resources/THIRD-PARTY-NOTICES.md",
}
NON_BUILT_PREFIXES = ("tests/", "docs/", ".github/", ".k2/", "scripts/k2sign/", "scripts/sign-", "scripts/lib/sign-", "scripts/windows-")
NON_BUILT_EXACT = {
    "scripts/release.sh", "scripts/release-lock.sh", "scripts/release-timings.sh",
    "scripts/release-add-deferred.sh", "scripts/k2-feed.sh", "scripts/k5-feed.sh",
    "scripts/linux-sums.sh", "scripts/vm-newuser-pair-smoke.sh",
    "scripts/lib/brand-mark-gate.sh", "scripts/brand/check-brand-mark.py",
    "scripts/lib/release-gates.sh", "scripts/lib/release-timer.sh",
    "scripts/lib/release-dry.sh", "scripts/lib/release-resume.sh", "scripts/lib/release-pin-hashes.sh",
    "scripts/lib/release-mac.sh", "scripts/lib/release-repo.sh", "scripts/lib/release-line.sh",
    "scripts/lib/release-source-archives.sh", "scripts/lib/compute-release.sh",
    "scripts/lib/ci-client-release.sh", "scripts/lib/notary.sh", "scripts/lib/wait-progress.sh",
    "scripts/lib/release-upload.sh",
}
bad_dirty = [
    p for p in dirty
    if p and p not in BUMP_ALLOWED and p not in NON_BUILT_EXACT and not any(p.startswith(x) for x in NON_BUILT_PREFIXES)
]
if bad_dirty:
    fail(f"uncommitted changes in built-input file(s): {', '.join(bad_dirty)} — run a full build")

app_dir = os.path.join(root, app_rel)
if not os.path.isdir(app_dir):
    fail(f"missing built app at {app_rel}")

def sha256_file(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

actual = {}
for dirpath, dirnames, filenames in os.walk(app_dir):
    dirnames.sort()
    for fn in sorted(filenames):
        full = os.path.join(dirpath, fn)
        rel = os.path.relpath(full, app_dir)
        actual[rel] = ("symlink:" + os.readlink(full)) if os.path.islink(full) else sha256_file(full)

recorded = doc.get("files") or {}
if not recorded:
    fail("build record has an empty file list")
if actual != recorded:
    missing = sorted(set(recorded) - set(actual))
    extra = sorted(set(actual) - set(recorded))
    changed = sorted(k for k in set(recorded) & set(actual) if recorded[k] != actual[k])
    fail(f"{app_rel} does not match the build record (missing={missing[:5]}, extra={extra[:5]}, changed={changed[:5]})")

if rstep >= 6:
    want = doc.get("tarball_sha256")
    full = os.path.join(root, tb_rel)
    if not want or not os.path.isfile(full):
        fail(f"Step 5 artifact missing or unrecorded ({tb_rel})")
    if sha256_file(full) != want:
        fail(f"Step 5 artifact {tb_rel} does not match recorded tarball_sha256")
    # S1 defers .sig/.sig2 signing until the final signing stage; verify them
    # whenever a build record already carries their digests.
    for field, rel in (
        ("tarball_sig_sha256", tb_rel + ".sig"),
        ("tarball_sig2_sha256", tb_rel + ".sig2"),
    ):
        want = doc.get(field)
        if not want:
            continue
        full = os.path.join(root, rel)
        if not os.path.isfile(full):
            fail(f"Step 5 artifact missing ({rel})")
        if sha256_file(full) != want:
            fail(f"Step 5 artifact {rel} does not match recorded {field}")

if rstep >= 7:
    want = doc.get("dmg_sha256")
    full = os.path.join(root, dmg_rel)
    if not want or not os.path.isfile(full):
        fail(f"Step 6 DMG missing or unrecorded ({dmg_rel})")
    if sha256_file(full) != want:
        fail(f"Step 6 DMG {dmg_rel} does not match recorded dmg_sha256")

print(f"  ✓ Build record verified ({len(recorded)} app file(s), built inputs {cur_inputs_sha[:12]} unchanged); resuming at Step {rstep}.")
PY
}

# Pre-run brand-mark gate check against the last built bundle in target/
# (`./scripts/release.sh --check-bundle [<version>]`). Read-only, no lock,
# no approval, nothing published.
k2_check_last_bundle() {
    local root="$1" ver="${2:-}"
    if [ -z "$ver" ]; then
        ver="$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' "$root/package.json" 2>/dev/null || true)"
    fi
    ver="${ver#v}"
    [[ "$ver" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] \
        || { echo "ERROR: --check-bundle needs a version x.y.z or x.y.z-rc.N (or a readable package.json)" >&2; return 1; }
    # shellcheck source=scripts/lib/release-names.sh
    source "$root/scripts/lib/release-names.sh"
    # shellcheck source=scripts/lib/brand-mark-gate.sh
    source "$root/scripts/lib/brand-mark-gate.sh"
    k2rn_load "$root" "$ver" || return 1
    local brand
    brand="$(k2bm_release_brand "$ver")" || return 1
    if [ -z "$brand" ]; then
        echo "brand-mark gate: does not apply to brand ${K2RN_BRAND_ID} v${ver}."
        return 0
    fi
    local -a apps=() files=()
    local arm_app="$root/target/release/bundle/macos/${K2RN_APP}"
    local x64_app="$root/target/x86_64-apple-darwin/release/bundle/macos/${K2RN_APP}"
    [ -d "$arm_app" ] || { echo "ERROR: no built bundle at $arm_app (build first, or pass the matching K2_BRAND_DIR)" >&2; return 1; }
    apps+=("$arm_app")
    [ -d "$x64_app" ] && apps+=("$x64_app")
    local dist="$root/target/release/daemon-dist" f
    if [ -d "$dist" ]; then
        for f in k2-daemon-macos-aarch64 k2-node-macos-aarch64 k2-daemon-macos-x86_64 k2-node-macos-x86_64 \
            k2-daemon-linux-x86_64 k2-daemon-linux-aarch64 k5-cli-linux-x86_64 k5-cli-linux-aarch64 \
            k2-node-linux-x86_64 k2-node-linux-aarch64 k2-root-helper-linux-x86_64 k2-root-helper-linux-aarch64 \
            k2-app-engine-linux-x86_64 k2-app-engine-linux-aarch64; do
            [ -f "$dist/$f" ] && files+=("$dist/$f")
        done
    fi
    echo "Checking last built bundle for brand $brand (v$ver): ${#apps[@]} app(s), ${#files[@]} standalone binary/binaries..."
    if [ "${#files[@]}" -gt 0 ]; then
        k2bm_release_gate "$brand" "${apps[@]}" -- "${files[@]}"
    else
        k2bm_check_app "$brand" "${K2RN_APP}" "${apps[@]}"
    fi
    echo "  ✓ brand-mark gate passed for last built bundle (brand $brand, v$ver)."
}

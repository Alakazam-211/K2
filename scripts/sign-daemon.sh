#!/usr/bin/env bash
# sign-daemon.sh — sign a release's Linux k2-daemon builds on z3mbpZ and
# publish daemon-latest.json with them (prd-security-sweep-0464-v1 SS1).
# The update key never goes to GitHub: daemon-binaries.yml (or K2 Compute)
# builds the daemons UNSIGNED, and this script signs them here, the same
# way sign-root-helper.sh signs the root helper.
#
#   bash scripts/sign-daemon.sh --preflight [<version>]   # release.sh Step 0.45
#   bash scripts/sign-daemon.sh <version>                 # release.sh Step 10.5
#   bash scripts/sign-daemon.sh <version> --from-dir <dir> --compute-verdict <state-dir>
#                                                         # K2 Compute files
#   bash scripts/sign-daemon.sh <version> --from-dir <dir> --ci-evidence <bundle.json>
#                                                         # the client path (K2_CI_PATH=client):
#                                                         # k2-signer registers the evidence and signs
#   bash scripts/sign-daemon.sh <version> --dry --from-dir <dir> --compute-verdict <state-dir> \
#        --manifest <daemon-latest.json> --out <dir>      # no GitHub at all
#
# For each arch (x86_64, aarch64):
#   1. get k2-daemon-linux-<arch> + .sha256: from --from-dir when it has
#      them (K2 Compute, after compute_release.py checked the receipts),
#      else wait for daemon-binaries.yml to upload them to the release;
#   1b. provenance (security review of SS1): a daemon is signed only when
#      we know where it came from.
#      The tag's commit is taken from THIS checkout (`refs/tags/v<x>`, the
#      source the Mac build came from; release.sh made the tag here), and
#      GitHub's copy of the tag must point at the same commit (tags can be
#      moved; a ruleset also limits who can).
#      GitHub builds: `gh attestation verify` must pass with the exact
#      certificate identity of daemon-binaries.yml at refs/tags/v<x>, and
#      the attestation's source commit must be that local tag commit (the
#      workflow attests each daemon with actions/attest-build-provenance).
#      These two are the real controls. As cheap belts only, the release
#      asset must also be listed once, with github-actions[bot] as uploader,
#      dated after the release: that proves little (any workflow token
#      uploads as the bot, and GitHub never lists two assets with one name).
#      K2 Compute builds (--from-dir): --compute-verdict names the state dir
#      where compute_release.py wrote <label>.verdict.json after checking
#      each job's signed receipt; the daemon's sha256 must be in a verdict
#      with ok:true (and, off --dry, that verdict's tree is the tag's tree:
#      compute builds release.sh's preview commit, which has that tree).
#      That check runs as this user, so under K2_SIGNER=k2sign it is only an
#      early warning: step 1c hands the signing user L1's and V1's
#      node-signed receipts and the built commit object
#      (compute_release.py evidence-bundle), and the signer checks them
#      itself against its pinned node keys (prd-signing-user-v1 S3b).
#      The client path (--ci-evidence, prd-compute-build-attestations-v1
#      S1): k2-signer registers the `k2 ci release` evidence bundle (it
#      checks every receipt against the owner's roster and the node keys a
#      person accepted, the tag, the approved base and the dual build), its
#      verdict must name these exact bytes, and it signs them (U1 and U2);
#   2. check the sha256, then scripts/lib/check-daemon-asset.py (ELF of the
#      right arch, exactly one K2_DAEMON_BUILD marker for this version, no
#      test-keys, k2-ptyd embedded), then the OAuth bake check
#      (assert_daemon_oauth_not_placeholder), then the brand mark gate
#      (0.47.3: the daemon, k5-cli and engine carry the release's brand,
#      K5_BRAND_MARK=k5 from 0.47.0; scripts/lib/brand-mark-gate.sh);
#   3. sign twice (scripts/lib/sign-updater.sh, each verified against the
#      source tree's keys): `.sig` with the retired key U1 (raw minisig,
#      `timestamp:…\tfile:k2-daemon-linux-<arch>`, for installs older than
#      0.46.6) and `.sig2` with U2 (`…\tversion:<v>`, the only one 0.46.6+
#      accepts; SS4/SS5);
#   4. k5-cli-linux-<arch> (the k5 command's program, which install-daemon.sh
#      puts beside the daemon and refuses without this signature): the same
#      fetch, sha256 and provenance as the daemon (it comes from the same
#      build), scripts/lib/check-k5-cli.py (ELF of the right arch, its
#      K5_CLI_VERSION marks this version), then `.sig2` with U2 only
#      (`…\tfile:k5-cli-linux-<arch>\tversion:<v>`; nothing older than 0.46.6
#      fetches it, so no U1 bridge);
# Each arch goes through 1-4 and its upload as soon as its files are there
# (0.47.3): a compute-built x86_64 is signed and published while GitHub's
# aarch64 leg still builds. A refusal stops that arch alone; the run ends
# non-zero naming each arch NOT SIGNED.
# When both arches are there at once (K2 Compute builds both), 1-4 and the
# signature uploads run for both at the same time, then ONE merge and
# upload of daemon-latest.json lists both, then both are checked as
# published at the same time (0.47.6; K2_SIGN_PARALLEL=0: one after the
# other, as before). Same keys, same checks, same order per arch
# (signatures up before the manifest that names them). An arch whose
# published check fails is taken back out of the manifest the others get.
# Per arch: merge it into daemon-latest.json with scripts/merge-daemon-manifest.py
# (the same script CI's old merge job ran: same keys and fields, plus
# `sig2`) and upload the .sig/.sig2 files, THEN the manifest, so the
# manifest never lists a release whose signatures aren't up yet. Finally it
# re-downloads the published manifest, each published daemon and k5-cli
# (its hash must be the one it signed) and the .sig2 files, and checks them
# the way a 0.46.6 install does.
#
# Re-running daemon-binaries.yml by hand: delete the release's
# k2-daemon-linux-<arch> and .sha256 first (no --clobber), then
# `gh workflow run daemon-binaries.yml --ref v<x> -f tag=v<x>`; the --ref
# must be the tag, or the attestation's identity won't match.
#
# What this does NOT fix: a poisoned build. The attestation proves the bytes
# came out of daemon-binaries.yml at the tag's commit, not that the runner
# was clean: a compromised self-hosted runner can still build a bad daemon
# that passes every check here, and this script will sign it. SS1 stops the
# key from being copied off GitHub and stops a swapped release asset. The
# real fix is two independent builds (GitHub + K2 Compute) whose hashes
# must match, which needs reproducible builds: later work, owner K2 (plan
# G12; docs/release/updater-key-ceremony.md "Next: two independent builds").
#
# Environment:
#   K2_RELEASE_REPO           default: scripts/lib/release-repo.sh
#   K2_SIGN_WAIT_MIN          minutes to wait for GitHub's files while GitHub
#                             lists no daemon-binaries.yml run for the tag (or
#                             can't be asked); default 240 (GitHub's aarch64
#                             leg takes 2 h and more). While a run is going the
#                             wait follows it, however long; it stops as soon
#                             as the run has ended without the files
#   K2_SIGN_POLL_SECS         seconds between looks (default 30; tests set 0)
#   K2_SIGN_QUEUE_MIN         how long a daemon-binaries.yml run for the tag may
#                             sit queued (no runner yet) before the wait stops
#                             (default 180: the k2-linux runner takes the
#                             tag's Linux workflows one after another)
#   K2_BRAND_DIR              the release's brand (brand/k5 from 0.47.0): every
#                             daemon, k5-cli and engine must carry its mark
#                             (scripts/lib/brand-mark-gate.sh)
#   K2_SIGN_SOURCE_DIR        the checkout whose refs/tags/v<x> is the release
#                             commit (default: this checkout; tests use a
#                             fixture repo)
#   K2_ALLOW_GH_SIGNING_SECRETS=1  preflight only warns while the old GitHub
#                             secrets TAURI_SIGNING_* still exist (loud)
#   K2_GMAIL_CLIENT_ID / _SECRET (+ K2_MICROSOFT_CLIENT_ID): the OAuth bake
#                             check; release.sh has them from .env. By hand,
#                             they are read from the checkout's .env (only
#                             these names).
#   plus the key settings in scripts/lib/sign-updater.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC_DIR="${K2_SIGN_SOURCE_DIR:-$ROOT}"
# shellcheck source=lib/release-repo.sh
source "$ROOT/scripts/lib/release-repo.sh"
REPO="${K2_RELEASE_REPO:-$K2_RELEASE_REPO_DEFAULT}"
WAIT_MIN="${K2_SIGN_WAIT_MIN:-240}"
POLL_SECS="${K2_SIGN_POLL_SECS:-30}"
QUEUE_MIN="${K2_SIGN_QUEUE_MIN:-180}"
ARCHES=(x86_64 aarch64)
# shellcheck source=lib/sign-updater.sh
source "$ROOT/scripts/lib/sign-updater.sh"
# shellcheck source=lib/wait-progress.sh
source "$ROOT/scripts/lib/wait-progress.sh"
# shellcheck source=lib/brand-mark-gate.sh
source "$ROOT/scripts/lib/brand-mark-gate.sh"

log() { printf '[sign-daemon] %s\n' "$*"; }
die() { printf '[sign-daemon] ERROR: %s\n' "$*" >&2; exit 1; }

sha256_of() { python3 -I -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$1"; }

gh_secrets_check() {
    local names
    if ! names="$(gh secret list -R "$REPO" 2>/dev/null | awk '{print $1}')"; then
        log "WARNING: this gh token can't list $REPO's Actions secrets; check by hand that TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) are deleted (Settings → Secrets and variables → Actions)."
        return 0
    fi
    if printf '%s\n' "$names" | grep -qx 'TAURI_SIGNING_PRIVATE_KEY\(_PASSWORD\)\{0,1\}'; then
        if [ "${K2_ALLOW_GH_SIGNING_SECRETS:-0}" = "1" ]; then
            log "WARNING ⚠⚠: $REPO still has the GitHub secrets TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) (K2_ALLOW_GH_SIGNING_SECRETS=1). Nothing uses them since SS1; delete them: gh secret delete TAURI_SIGNING_PRIVATE_KEY -R $REPO; gh secret delete TAURI_SIGNING_PRIVATE_KEY_PASSWORD -R $REPO"
            return 0
        fi
        die "$REPO still has the GitHub secrets TAURI_SIGNING_PRIVATE_KEY(_PASSWORD). Since SS1 only z3mbpZ signs; delete them (gh secret delete TAURI_SIGNING_PRIVATE_KEY -R $REPO; gh secret delete TAURI_SIGNING_PRIVATE_KEY_PASSWORD -R $REPO), or set K2_ALLOW_GH_SIGNING_SECRETS=1 for this run."
    fi
    log "GitHub has no TAURI_SIGNING_* secrets."
}

# This machine's gh must be able to check provenance the way signing does.
gh_attestation_probe() {
    local help f
    help="$(gh attestation verify --help 2>&1)" || die "this gh has no 'gh attestation verify' (brew upgrade gh); Linux daemons can't be signed without it"
    for f in --cert-identity --source-ref --source-digest; do
        printf '%s\n' "$help" | grep -q -- "$f" || die "this gh's 'attestation verify' has no $f (brew upgrade gh)"
    done
    git -C "$SRC_DIR" rev-parse --git-dir >/dev/null 2>&1 || die "$SRC_DIR is not a git checkout (the release tag is read from it)"
    log "gh attestation verify supports --cert-identity, --source-ref, --source-digest"
}

preflight() {
    local version="$1"
    command -v gh >/dev/null 2>&1 || die "gh is not installed"
    gh_attestation_probe
    k2u_preflight "$version" || die "update-key preflight failed (above)"
    python3 -I -c 'import sys' || die "python3 missing"
    gh_secrets_check
}

if [ "${1:-}" = "--preflight" ]; then
    v="${2:-0.0.0}"; v="${v#v}"
    preflight "$v"
    log "preflight ok"
    exit 0
fi

VERSION="${1:-}"
VERSION="${VERSION#v}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] || die "usage: sign-daemon.sh <x.y.z> [--from-dir DIR] [--dry --manifest FILE --out DIR] | --preflight [<x.y.z>]"
shift
FROM_DIR="" MANIFEST="" OUT="" DRY=0 VERDICTS="" CI_EVIDENCE=""
while [ $# -gt 0 ]; do
    case "$1" in
        --from-dir) FROM_DIR="${2:?--from-dir DIR}"; shift 2 ;;
        --compute-verdict) VERDICTS="${2:?--compute-verdict DIR}"; shift 2 ;;
        --ci-evidence) CI_EVIDENCE="${2:?--ci-evidence BUNDLE}"; shift 2 ;;
        --manifest) MANIFEST="${2:?--manifest FILE}"; shift 2 ;;
        --out) OUT="${2:?--out DIR}"; shift 2 ;;
        --dry) DRY=1; shift ;;
        *) die "unknown argument: $1" ;;
    esac
done
if [ "$DRY" = 1 ]; then
    [ -n "$FROM_DIR" ] && [ -n "$MANIFEST" ] && [ -n "$OUT" ] || die "--dry needs --from-dir, --manifest and --out (it never talks to GitHub)"
else
    command -v gh >/dev/null 2>&1 || die "gh is not installed"
fi
[ -z "$FROM_DIR" ] || [ -d "$FROM_DIR" ] || die "--from-dir $FROM_DIR is not a directory"
# Compute verdicts are written as this user and trust the controller's
# `verified` flag (prd-signing-user-v1 A4): not evidence for the signing
# user. Under k2sign the signer gets the node-signed receipts themselves
# (step 1c below) and checks them against its own pinned node keys (S3b);
# the verdict check here stays as an early warning.
if [ -n "$CI_EVIDENCE" ]; then
    [ -z "$VERDICTS" ] || die "--ci-evidence and --compute-verdict are two paths: give one"
    [ -n "$FROM_DIR" ] || die "--ci-evidence needs --from-dir (the files the evidence lists)"
    [ -s "$CI_EVIDENCE" ] || die "--ci-evidence $CI_EVIDENCE: no bundle there"
    [ "$DRY" = 0 ] || die "--ci-evidence can't be --dry: k2-signer registers the evidence for the real tag"
    [ "$(k2u_backend)" = k2sign ] || die "--ci-evidence needs K2_SIGNER=k2sign (k2-signer works under k2sign's approval session)"
elif [ -n "$FROM_DIR" ]; then
    [ -n "$VERDICTS" ] && [ -d "$VERDICTS" ] || die "--from-dir needs --compute-verdict <state dir> (compute_release.py's receipt checks): no provenance, no signature"
fi
k2u_env_guard || exit 1
# The brand every Linux binary must carry (0.47.3; scripts/lib/brand-mark-gate.sh):
# K2_BRAND_DIR's, from 0.47.0 on (K5). Empty for K2's own older releases.
BRAND="$(k2bm_release_brand "$VERSION")" || die "can't tell which brand $VERSION's binaries must carry (above) — not signing"
[ -n "$BRAND" ] && log "brand mark gate: every Linux binary must carry K5_BRAND_MARK=$BRAND"

# The OAuth bake check needs the real values; take only these names from .env.
if [ -z "${K2_GMAIL_CLIENT_ID:-}" ] && [ -f "$ROOT/.env" ]; then
    eval "$(python3 -I - "$ROOT/.env" <<'PY'
import shlex, sys
for line in open(sys.argv[1]):
    k, sep, v = line.strip().partition("=")
    k = k.removeprefix("export ").strip()
    if sep and k in ("K2_GMAIL_CLIENT_ID", "K2_GMAIL_CLIENT_SECRET", "K2_MICROSOFT_CLIENT_ID"):
        v = v.strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in "'\"":
            v = v[1:-1]
        print("%s=%s" % (k, shlex.quote(v)))
PY
)"
fi

TAG="v$VERSION"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-sign-daemon.XXXXXX")"
# The batch's signing workers (sign_batch) are stopped before $WORK goes.
SIGN_PIDS=""
_sd_kill_tree() { local k; for k in $(pgrep -P "$1" 2>/dev/null); do _sd_kill_tree "$k"; done; kill "$1" 2>/dev/null || true; }
trap 'for _p in $SIGN_PIDS; do _sd_kill_tree "$_p"; done; for _p in $SIGN_PIDS; do wait "$_p" 2>/dev/null || true; done; rm -rf "$WORK"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
ASSETS="$WORK/assets"
mkdir -p "$ASSETS"
[ -z "$OUT" ] || mkdir -p "$OUT"

# Provenance.
TAG_COMMIT=""
if [ "$DRY" = 0 ]; then
    # The release commit is the LOCAL tag (what the Mac build came from), not
    # whatever GitHub's tag points at now; GitHub's must agree.
    TAG_COMMIT="$(git -C "$SRC_DIR" rev-parse --verify --quiet "refs/tags/$TAG^{commit}")" \
        || die "no local tag $TAG in $SRC_DIR: sign from the checkout release.sh tagged"
    [[ "$TAG_COMMIT" =~ ^[0-9a-f]{40}$ ]] || die "local $TAG resolves to '$TAG_COMMIT', not a commit"
    gh_commit="$(gh api "repos/$REPO/commits/$TAG" --jq .sha)" || die "can't read GitHub's $TAG"
    [ "$gh_commit" = "$TAG_COMMIT" ] \
        || die "GitHub's $TAG is $gh_commit but the local tag is $TAG_COMMIT: the tag moved — not signing"
    gh_attestation_probe
fi

check_github_provenance() { # <file> <asset>
    local f="$1" a="$2" name ok="" tried=" "
    # The attestation names the repo as it was called when the workflow ran:
    # Alakazam-211/K2 before the move, AlakazamLabs/K5 after. Either of the
    # repo's names (lib/release-repo.sh), after $REPO (this run's repo).
    : >"$WORK/attest-$a.out"
    for name in $REPO $K2_RELEASE_REPO_NAMES; do
        case "$tried" in *" $name "*) continue ;; esac
        tried="$tried$name "
        if gh attestation verify "$f" -R "$name" \
            --cert-identity "https://github.com/$name/.github/workflows/daemon-binaries.yml@refs/tags/$TAG" \
            --source-ref "refs/tags/$TAG" --source-digest "$TAG_COMMIT" >>"$WORK/attest-$a.out" 2>&1; then
            ok="$name"
            break
        fi
    done
    if [ -z "$ok" ]; then
        sed 's/^/    /' "$WORK/attest-$a.out" >&2
        die "$a: no valid build-provenance attestation from daemon-binaries.yml at $TAG ($TAG_COMMIT) — not signing"
    fi
    # Belts only (see the header): cheap, and they catch a sloppy mistake.
    gh api "repos/$REPO/releases/tags/$TAG" > "$WORK/release-$a.json" || die "can't read the $TAG release"
    python3 -I - "$WORK/release-$a.json" "$a" <<'PY' || die "$a: the release asset's uploader or upload time is wrong — not signing"
import json, sys
rel, name = json.load(open(sys.argv[1])), sys.argv[2]
created = rel["created_at"]
for n in (name, name + ".sha256"):
    hits = [x for x in rel["assets"] if x["name"] == n]
    if len(hits) != 1:
        sys.exit("%s: %d assets with that name" % (n, len(hits)))
    x = hits[0]
    if (x.get("uploader") or {}).get("login") != "github-actions[bot]":
        sys.exit("%s: uploaded by %r, not github-actions[bot]" % (n, (x.get("uploader") or {}).get("login")))
    if x["created_at"] < created:
        sys.exit("%s: uploaded %s, before the release (%s)" % (n, x["created_at"], created))
PY
    log "$a: provenance ok (attested by daemon-binaries.yml at $TAG, uploaded by github-actions[bot])"
}

check_compute_provenance() { # <file> <asset>
    # Compute builds the release PREVIEW commit (release.sh Step 1.6c), made
    # before Step 8.9 commits the same tree under a new commit id. So the
    # verdict must name the tag's TREE (release.sh checks that the two trees
    # agree before it pushes anything).
    local tag_tree=""
    if [ -n "$TAG_COMMIT" ]; then
        tag_tree="$(git -C "$SRC_DIR" rev-parse --verify --quiet "$TAG_COMMIT^{tree}")" \
            || die "can't read the tree of $TAG ($TAG_COMMIT)"
    fi
    python3 -I - "$VERDICTS" "$2" "$(sha256_of "$1")" "$tag_tree" <<'PY' || die "$2: no ok compute verdict lists these bytes — not signing"
import glob, json, os, sys
d, name, sha, tree = sys.argv[1:5]
for p in sorted(glob.glob(os.path.join(d, "*.verdict.json"))):
    v = json.load(open(p))
    if v.get("ok") is not True or v.get("problems"):
        continue
    if tree and v.get("tree") != tree:
        continue
    for k, meta in (v.get("files") or {}).items():
        if k.rsplit("/", 1)[-1] == name and meta.get("sha256") == sha:
            print("%s: in %s (job %s)" % (name, os.path.basename(p), v.get("job")))
            sys.exit(0)
sys.exit(1)
PY
}

# 1. Where each arch's files come from: --from-dir when it has them (K2
# Compute, after compute_release.py checked the receipts), else the GitHub
# release (daemon-binaries.yml uploads them). gh_files_for <arch> prints the
# release assets that arch still needs from GitHub (none in a --dry run:
# a missing file there is fatal at once).
gh_files_for() {
    local arch="$1" f
    for f in "k2-daemon-linux-$arch" "k2-daemon-linux-$arch.sha256" "k5-cli-linux-$arch" "k5-cli-linux-$arch.sha256"; do
        if [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/$f" ]; then continue; fi
        printf '%s\n' "$f"
    done
    # The App engines are listed in the manifest too (their .sig comes from
    # sign-app-engine.sh); merge-daemon-manifest.py hashes them.
    f="k2-app-engine-linux-$arch"
    if { [ -z "$FROM_DIR" ] || [ ! -f "$FROM_DIR/$f" ]; } && [ "$DRY" = 0 ]; then printf '%s\n' "$f"; fi
}
for ARCH in "${ARCHES[@]}"; do
    for f in "k2-daemon-linux-$ARCH" "k5-cli-linux-$ARCH"; do
        if [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/$f" ] && [ -f "$FROM_DIR/$f.sha256" ]; then
            log "$f: from $FROM_DIR"
        elif [ "$DRY" = 1 ]; then
            die "$f (+ .sha256) not in $FROM_DIR"
        else
            log "$f: from the GitHub release $TAG (signed as soon as it is there)"
        fi
    done
done

# fetch_arch <arch>: its files into $ASSETS.
fetch_arch() {
    local arch="$1" f pats=()
    for f in "k2-daemon-linux-$arch" "k2-daemon-linux-$arch.sha256" "k5-cli-linux-$arch" "k5-cli-linux-$arch.sha256" "k2-app-engine-linux-$arch"; do
        if [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/$f" ]; then cp "$FROM_DIR/$f" "$ASSETS/"; fi
    done
    while IFS= read -r f; do [ -n "$f" ] && pats+=(-p "$f"); done < <(gh_files_for "$arch")
    if [ "${#pats[@]}" -gt 0 ]; then
        gh release download "$TAG" -R "$REPO" "${pats[@]}" -D "$ASSETS" --clobber || die "can't download $arch's files from $TAG"
    fi
}

# github_job: what daemon-binaries.yml is doing for this tag, so the wait
# follows the build and not a clock (GitHub's aarch64 leg takes 2 h and
# more): "running <id>" while a run for the tag is in progress, "queued <id>
# <seconds>" while the newest live one still waits for a runner (and how
# long it has), "done <id> <conclusion>" when every run for it has ended
# (the newest first), "none" when GitHub lists none yet, "unknown" when gh
# can't say.
github_job() {
    local out
    out="$(gh run list -R "$REPO" --workflow daemon-binaries.yml --branch "$TAG" -L 20 \
        --json databaseId,status,conclusion,createdAt 2>/dev/null)" || { echo unknown; return 0; }
    python3 -I -c '
import json, sys
try:
    runs = json.loads(sys.argv[1])
except ValueError:
    print("unknown"); sys.exit(0)
if not isinstance(runs, list):
    print("unknown"); sys.exit(0)
if not runs:
    print("none"); sys.exit(0)
live = [r for r in runs if r.get("status") not in ("completed",)]
going = [r for r in live if r.get("status") == "in_progress"]
if going:
    print("running %s" % going[0].get("databaseId")); sys.exit(0)
if live:
    import datetime
    age = 0
    try:
        t = datetime.datetime.fromisoformat(str(live[0].get("createdAt")).replace("Z", "+00:00"))
        age = max(0, int((datetime.datetime.now(datetime.timezone.utc) - t).total_seconds()))
    except ValueError:
        pass
    print("queued %s %d" % (live[0].get("databaseId"), age)); sys.exit(0)
print("done %s %s" % (runs[0].get("databaseId"), runs[0].get("conclusion") or "?"))
' "$out"
}

# 1c. K2 Compute evidence for the signing user (prd-signing-user-v1 S3b):
# L1's and V1's node-signed receipts and the commit L1 built, from the
# audit dir. The signer checks every one of them itself (pinned node keys,
# this Mac's controller, the tag's tree on the approved base, the build
# command, the V1 match) and refuses anything else; then each compute-built
# x86 daemon signs only if its bytes are L1's signed artifact.
# The aarch64 pair (L2, V2) goes in only when the aarch64 daemon came from
# compute too: release.sh staged it and the audit dir has L2's receipt
# (else it takes the GitHub path, and an L2 that fell back must not stop
# the x86 evidence).
if [ -n "$CI_EVIDENCE" ]; then
    # The client path: k2-signer checks and registers the bundle (once per
    # version, never replaced; the GitHub tag must be on the approved base).
    k2s_run evidence k2 "$VERSION" < "$CI_EVIDENCE" > "$WORK/ci-evidence.registered.json" 2> "$WORK/ci-evidence.err" \
        || die "k2-signer refused the evidence for $VERSION: $(sed $'s/\x1b\\[[0-9;]*m//g' "$WORK/ci-evidence.err" | tr '\n' ' ') — not signing"
    sed $'s/\x1b\\[[0-9;]*m//g' "$WORK/ci-evidence.err" | sed 's/^/[sign-daemon] /'
    cp "$WORK/ci-evidence.registered.json" "${CI_EVIDENCE%.json}.registered.json" \
        || log "WARNING: could not copy k2-signer's answer next to $CI_EVIDENCE (audit copy only)"
elif [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/k2-daemon-linux-x86_64" ] && [ "$(k2u_backend)" = k2sign ]; then
    bundle_arches="x86_64"
    [ -f "$FROM_DIR/k2-daemon-linux-aarch64" ] && [ -f "$VERDICTS/L2/receipt.json" ] && bundle_arches="x86_64,aarch64"
    python3 -I "$ROOT/scripts/ci/compute_release.py" evidence-bundle --state "$VERDICTS" --git "$SRC_DIR" --arches "$bundle_arches" \
        > "$WORK/compute-evidence.json" || die "can't build the K2 Compute evidence bundle from $VERDICTS (above) — not signing"
    k2u_compute_evidence "$VERSION" "$WORK/compute-evidence.json" \
        || die "the signing user refused the K2 Compute evidence (above) — not signing"
    cp "$WORK/compute-evidence.registered.json" "$VERDICTS/k2sign-compute-evidence.json" \
        || log "WARNING: could not copy the signer's compute-evidence answer into $VERDICTS (audit copy only)"
fi

# provenance <asset>: its sha256 matches its .sha256, and where it came
# from is proven (k2-signer's verdict, a compute verdict, or GitHub's
# attestation). Sets VIA, the signer that signs it.
provenance() {
    local a="$1" want got
    want="$(awk '{print $1; exit}' "$ASSETS/$a.sha256")"
    got="$(sha256_of "$ASSETS/$a")"
    [ -n "$want" ] && [ "$want" = "$got" ] || die "$a: sha256 differs from its .sha256 ($got vs $want)"
    VIA=k2sign
    if [ -n "$CI_EVIDENCE" ] && [ -f "$FROM_DIR/$a" ]; then
        k2s_verdict "$a" "$VERSION" "$ASSETS/$a" || die "$a: k2-signer's verdict refused these bytes (above) — not signing"
        log "$a: k2-signer's verdict: these are the bytes its registered evidence lists"
        VIA=k2-signer
    elif [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/$a" ]; then
        check_compute_provenance "$ASSETS/$a" "$a"
    else
        check_github_provenance "$ASSETS/$a" "$a"
    fi
}

# The manifest every arch is merged into: the released one (Step 9 published
# it with the macOS entries), or --manifest. Read once; each merge starts
# from it with every arch signed so far, so the last merge writes exactly
# what one merge of both arches wrote before 0.47.3.
if [ -n "$MANIFEST" ]; then
    cp "$MANIFEST" "$WORK/daemon-latest.base.json"
else
    mkdir -p "$WORK/base"
    gh release download "$TAG" -R "$REPO" -p daemon-latest.json -D "$WORK/base" --clobber
    mv "$WORK/base/daemon-latest.json" "$WORK/daemon-latest.base.json"
fi
python3 -I -c 'import json,sys; v=json.load(open(sys.argv[1])).get("version"); sys.exit(0 if v==sys.argv[2] else "daemon-latest.json is for %r, not %s" % (v, sys.argv[2]))' \
    "$WORK/daemon-latest.base.json" "$VERSION"

# merge_manifest <arches,…>: $ASSETS/daemon-latest.json = the base plus those arches.
merge_manifest() {
    cp "$WORK/daemon-latest.base.json" "$ASSETS/daemon-latest.json"
    python3 -I "$ROOT/scripts/merge-daemon-manifest.py" --arches "$1" "$ASSETS/daemon-latest.json" \
        "https://github.com/$REPO/releases/download/$TAG" "$ASSETS"
}

# verify_published <arch>: what a 0.46.6 install sees: the published
# manifest's entry for it, the published daemon and k5-cli (the bytes that
# were signed) and their signatures, verified with the source tree's keys.
verify_published() {
    local ARCH="$1" A K CHECK="$WORK/published-$1"
    A="k2-daemon-linux-$ARCH" K="k5-cli-linux-$ARCH"
    mkdir -p "$CHECK"
    gh release download "$TAG" -R "$REPO" -p daemon-latest.json -D "$CHECK" --clobber
    python3 -I - "$CHECK/daemon-latest.json" "linux-$ARCH" "$(sha256_of "$ASSETS/$A")" "https://github.com/$REPO/releases/download/$TAG/$A.sig2" <<'PY' \
        || die "published daemon-latest.json linux-$ARCH is wrong (sha256 or sig2): no 0.46.6+ Linux install could update"
import json, sys
e = json.load(open(sys.argv[1]))["artifacts"][sys.argv[2]]
sys.exit(0 if e.get("sha256") == sys.argv[3] and e.get("sig2") == sys.argv[4] else 1)
PY
    python3 -I - "$CHECK/daemon-latest.json" "linux-$ARCH" "https://github.com/$REPO/releases/download/$TAG/$A.sig" <<'PY' \
        || die "published daemon-latest.json linux-$ARCH has no (or a wrong) sig: installs on 0.46.5 or older could not update"
import json, sys
e = json.load(open(sys.argv[1]))["artifacts"][sys.argv[2]]
sys.exit(0 if e.get("sig") == sys.argv[3] else 1)
PY
    gh release download "$TAG" -R "$REPO" -p "$A" -p "$A.sig" -p "$A.sig2" -D "$CHECK" --clobber
    [ "$(sha256_of "$CHECK/$A")" = "$(sha256_of "$ASSETS/$A")" ] \
        || die "the published $A is not the binary that was signed (swapped after signing?) — delete its .sig/.sig2 from $TAG now"
    k2u_verify_u2 "$CHECK/$A" "$CHECK/$A.sig2" "$A" "$VERSION" || die "published $A.sig2 does not verify with UPDATER_KEYS"
    # Fail closed on the bridge half too (installs on 0.46.5 or older).
    k2u_verify_u1 "$CHECK/$A" "$CHECK/$A.sig" "$A" || die "published $A.sig (U1) does not verify: installs on 0.46.5 or older could not update"
    # What install-daemon.sh fetches beside the daemon: k5-cli and its .sig2.
    gh release download "$TAG" -R "$REPO" -p "$K" -p "$K.sig2" -D "$CHECK" --clobber
    [ "$(sha256_of "$CHECK/$K")" = "$(sha256_of "$ASSETS/$K")" ] \
        || die "the published $K is not the binary that was signed (swapped after signing?): delete its .sig2 from $TAG now"
    k2u_verify_u2 "$CHECK/$K" "$CHECK/$K.sig2" "$K" "$VERSION" || die "published $K.sig2 does not verify with UPDATER_KEYS: install-daemon.sh refuses this release"
}

# published_ok <arch>: this arch is already on the release exactly as this
# run would publish it: the released manifest lists these daemon bytes with
# their .sig/.sig2, the three signatures are on the release, and what is
# published checks out (verify_published). A re-run then leaves it alone: no
# re-sign, no --clobber, so the manifest never points at a signature that is
# briefly missing while it is replaced.
published_ok() {
    local ARCH="$1" A K names
    A="k2-daemon-linux-$ARCH" K="k5-cli-linux-$ARCH"
    python3 -I - "$WORK/daemon-latest.base.json" "linux-$ARCH" "$(sha256_of "$ASSETS/$A")" "https://github.com/$REPO/releases/download/$TAG/$A" <<'PY' || return 1
import json, sys
e = (json.load(open(sys.argv[1])).get("artifacts") or {}).get(sys.argv[2]) or {}
u = sys.argv[4]
sys.exit(0 if e.get("sha256") == sys.argv[3] and e.get("sig") == u + ".sig" and e.get("sig2") == u + ".sig2" else 1)
PY
    names="$(gh release view "$TAG" -R "$REPO" --json assets -q '.assets[].name' 2>/dev/null || true)"
    for f in "$A.sig" "$A.sig2" "$K.sig2"; do printf '%s\n' "$names" | grep -qxF "$f" || return 1; done
    ( set -e; verify_published "$ARCH" ) >/dev/null 2>&1
}

# sign_arch_prepare <arch>: fetch, 2. check, 3. sign, then (not --dry)
# upload this arch's signatures (and compute-built bytes). Writes
# $WORK/state-<arch>: signed (uploaded; the manifest is next), published
# (already on the release as this run would put it: left alone) or dry.
# Runs in a subshell per arch: a refusal (die) stops that arch alone.
sign_arch_prepare() {
    local ARCH="$1" A K E up=()
    A="k2-daemon-linux-$ARCH" K="k5-cli-linux-$ARCH" E="k2-app-engine-linux-$ARCH"
    rm -f "$WORK/state-$ARCH"
    fetch_arch "$ARCH"
    provenance "$A"
    python3 -I "$ROOT/scripts/lib/check-daemon-asset.py" "$ASSETS/$A" "$ARCH" "$VERSION" || die "$A failed the byte checks (above) — not signing"
    ( # shellcheck source=require-mail-oauth-build-env.sh
      source "$ROOT/scripts/require-mail-oauth-build-env.sh"
      assert_daemon_oauth_not_placeholder "$ASSETS/$A" ) || die "$A: OAuth bake check failed — not signing a placeholder build"
    # 4. k5-cli: U2 only. check-k5-cli.py reads the version from a cli/k2
    # shaped line; the release's version stands in for the script.
    provenance "$K"
    printf 'K2_CLI_VERSION="%s"\n' "$VERSION" > "$WORK/k5-version-$ARCH.sh"
    python3 -I "$ROOT/scripts/lib/check-k5-cli.py" "$ASSETS/$K" "$WORK/k5-version-$ARCH.sh" "linux-$ARCH" || die "$K failed the byte checks (above): not signing"
    # The brand mark gate (0.47.3): the daemon, k5-cli and the engine the
    # manifest lists carry this release's brand alone, before any key signs.
    if [ -n "$BRAND" ]; then
        local marked=("$ASSETS/$A" "$ASSETS/$K")
        [ -f "$ASSETS/$E" ] && marked+=("$ASSETS/$E")
        k2bm_check "$BRAND" "linux-$ARCH" "${marked[@]}" || die "linux-$ARCH: not every binary is brand $BRAND (above) — not signing"
    fi
    if [ "$DRY" = 0 ] && published_ok "$ARCH"; then
        log "linux-$ARCH: already signed and published with these bytes, and it checks out: left as it is (no re-sign, no upload)"
        echo published > "$WORK/state-$ARCH"
        return 0
    fi
    K2U_SIGN_VIA="$VIA" k2u_sign u1 "$ASSETS/$A" "$A" "$VERSION" "$ASSETS/$A.sig" raw || die "$A: U1 signing failed"
    K2U_SIGN_VIA="$VIA" k2u_sign u2 "$ASSETS/$A" "$A" "$VERSION" "$ASSETS/$A.sig2" raw || die "$A: U2 signing failed"
    K2U_SIGN_VIA="$VIA" k2u_sign u2 "$ASSETS/$K" "$K" "$VERSION" "$ASSETS/$K.sig2" raw || die "$K: U2 signing failed"
    if [ "$DRY" = 1 ]; then echo dry > "$WORK/state-$ARCH"; return 0; fi
    # 5. Upload: signatures (and compute-built bytes) first, the manifest last.
    up=("$ASSETS/$A.sig" "$ASSETS/$A.sig2" "$ASSETS/$K.sig2")
    # Files that came from compute aren't on the release yet.
    if [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/$A" ]; then up+=("$ASSETS/$A" "$ASSETS/$A.sha256"); fi
    if [ -n "$FROM_DIR" ] && [ -f "$FROM_DIR/$K" ]; then up+=("$ASSETS/$K" "$ASSETS/$K.sha256"); fi
    gh release upload "$TAG" -R "$REPO" "${up[@]}" --clobber || die "linux-$ARCH: uploading its signatures failed"
    echo signed > "$WORK/state-$ARCH"
}

# publish_manifest <arches,…>: daemon-latest.json with them, uploaded (after
# their signatures are up).
publish_manifest() {
    merge_manifest "$1" || die "merging daemon-latest.json (linux $1) failed"
    gh release upload "$TAG" -R "$REPO" "$ASSETS/daemon-latest.json" --clobber || die "uploading daemon-latest.json (linux $1) failed"
}

# sign_arch <arch> <arches signed so far, comma separated, this one last>:
# sign_arch_prepare, THEN the manifest with every arch signed so far, and
# check what was published. Runs in a subshell per arch.
sign_arch() {
    local ARCH="$1" done_arches="$2"
    sign_arch_prepare "$ARCH"
    [ "$(cat "$WORK/state-$ARCH")" = signed ] || return 0
    publish_manifest "$done_arches"
    # 6. What a 0.46.6 install sees, for this arch.
    verify_published "$ARCH"
    log "linux-$ARCH: signed (U1 + U2, k5-cli U2), published in daemon-latest.json, and the published files check out"
}

# sign_batch <arch>…: the arches whose files are all there now, at the same
# time (see the header). Adds to SIGNED / FAILED / DONE_LIST as the
# one-at-a-time loop does.
sign_batch() {
    local a rc i list ok=() fresh=() pids=() verified=() bad_v=()
    log "signing ${*} at the same time (their logs follow, one arch after the other)"
    for a in "$@"; do
        ( set -e; sign_arch_prepare "$a" ) > "$WORK/sign-$a.log" 2>&1 &
        pids+=("$!")
    done
    SIGN_PIDS="${pids[*]}"
    i=0
    for a in "$@"; do
        rc=0
        wait "${pids[$i]}" || rc=$?
        cat "$WORK/sign-$a.log"
        if [ "$rc" = 0 ]; then
            ok+=("$a")
            [ "$(cat "$WORK/state-$a")" = signed ] && fresh+=("$a")
        else
            FAILED+=("$a") WHY+=("its checks or signing failed (above)")
        fi
        i=$((i + 1))
    done
    [ "${#ok[@]}" -gt 0 ] || return 0
    list="$DONE_LIST"
    for a in "${ok[@]}"; do list="${list:+$list,}$a"; done
    if [ "${#fresh[@]}" -gt 0 ]; then
        # One manifest for all of them, after every signature is up.
        set +e
        ( set -e; publish_manifest "$list" )
        rc=$?
        set -e
        if [ "$rc" != 0 ]; then
            for a in "${fresh[@]}"; do FAILED+=("$a") WHY+=("publishing daemon-latest.json failed (above)"); done
            # The ones left as published still are.
            for a in "${ok[@]}"; do
                case " ${fresh[*]} " in *" $a "*) ;; *) SIGNED+=("$a") DONE_LIST="${DONE_LIST:+$DONE_LIST,}$a" ;; esac
            done
            return 0
        fi
        # 6. What a 0.46.6 install sees, each fresh arch at the same time.
        pids=()
        for a in "${fresh[@]}"; do
            ( set -e; verify_published "$a"; log "linux-$a: signed (U1 + U2, k5-cli U2), published in daemon-latest.json, and the published files check out" ) \
                > "$WORK/verify-$a.log" 2>&1 &
            pids+=("$!")
        done
        SIGN_PIDS="${pids[*]}"
        i=0
        for a in "${fresh[@]}"; do
            rc=0
            wait "${pids[$i]}" || rc=$?
            cat "$WORK/verify-$a.log"
            if [ "$rc" = 0 ]; then verified+=("$a"); else bad_v+=("$a"); FAILED+=("$a") WHY+=("the published files did not check out (above)"); fi
            i=$((i + 1))
        done
    fi
    list="$DONE_LIST"
    for a in "${ok[@]}"; do
        case " ${bad_v[*]-} " in *" $a "*) continue ;; esac
        SIGNED+=("$a") list="${list:+$list,}$a"
    done
    SIGN_PIDS=""
    # No arch at all checks out as published: the release's manifest goes
    # back to what it was before this run (no broken Linux entries).
    if [ "${#bad_v[@]}" -gt 0 ] && [ -z "$list" ]; then
        cp "$WORK/daemon-latest.base.json" "$ASSETS/daemon-latest.json" \
            && gh release upload "$TAG" -R "$REPO" "$ASSETS/daemon-latest.json" --clobber \
            || log "WARNING: could not put daemon-latest.json back as it was: it may list linux-${bad_v[*]} (re-run this script)"
    fi
    # An arch that failed its published check comes back out of the
    # manifest (as the next arch's merge took it out one at a time), and
    # what stays is checked again against that manifest.
    if [ "${#bad_v[@]}" -gt 0 ] && [ -n "$list" ]; then
        set +e
        ( set -e; publish_manifest "$list"; for a in ${verified[@]+"${verified[@]}"}; do verify_published "$a"; done )
        rc=$?
        set -e
        if [ "$rc" != 0 ]; then
            for a in ${verified[@]+"${verified[@]}"}; do FAILED+=("$a") WHY+=("the manifest without linux-${bad_v[*]} did not check out (above)"); done
            local keep=() k
            for k in "${SIGNED[@]}"; do case " ${verified[*]-} " in *" $k "*) ;; *) keep+=("$k") ;; esac; done
            SIGNED=(${keep[@]+"${keep[@]}"})
            list="$DONE_LIST"
        fi
    fi
    DONE_LIST="$list"
}

# 2.–6., each arch as soon as its files are there (0.47.3): a compute-built
# x86_64 signs at once while GitHub's aarch64 leg is still building, and
# the wait follows daemon-binaries.yml (github_job), not a clock: it waits
# as long as a run for the tag is going, stops as soon as that run has ended
# without the files, and stops after K2_SIGN_WAIT_MIN only when GitHub
# lists no run (or can't be asked).
PENDING=("${ARCHES[@]}") SIGNED=() FAILED=() WHY=() DONE_LIST=""
DEADLINE=$(( $(date +%s) + WAIT_MIN * 60 ))
while [ "${#PENDING[@]}" -gt 0 ]; do
    names="" asked=0 still=() landed=0 ready=()
    for ARCH in "${PENDING[@]}"; do
        missing=""
        while IFS= read -r f; do
            [ -n "$f" ] || continue
            if [ "$asked" = 0 ]; then
                names="$(gh release view "$TAG" -R "$REPO" --json assets -q '.assets[].name' 2>/dev/null || true)"
                asked=1
            fi
            printf '%s\n' "$names" | grep -qxF "$f" || missing="$missing $f"
        done < <(gh_files_for "$ARCH")
        if [ -n "$missing" ]; then
            still+=("$ARCH")
            continue
        fi
        ready+=("$ARCH")
    done
    if [ "${#ready[@]}" -gt 1 ] && [ "${K2_SIGN_PARALLEL:-1}" != 0 ]; then
        landed=1
        k2_wait_done
        sign_batch "${ready[@]}"
    else
        for ARCH in ${ready[@]+"${ready[@]}"}; do
            landed=1
            k2_wait_done
            # Its own subshell, errexit on (an `if ( … )` would turn it off):
            # a refusal stops this arch only.
            set +e
            ( set -e; sign_arch "$ARCH" "${DONE_LIST:+$DONE_LIST,}$ARCH" )
            rc=$?
            set -e
            if [ "$rc" = 0 ]; then
                SIGNED+=("$ARCH") DONE_LIST="${DONE_LIST:+$DONE_LIST,}$ARCH"
            else
                FAILED+=("$ARCH") WHY+=("its checks or signing failed (above)")
            fi
        done
    fi
    PENDING=(${still[@]+"${still[@]}"})
    [ "${#PENDING[@]}" -gt 0 ] || break
    [ "$landed" = 1 ] && continue
    job="$(github_job)"
    case "$job" in
        done\ *)
            # One last look: a run uploads before it ends.
            names="$(gh release view "$TAG" -R "$REPO" --json assets -q '.assets[].name' 2>/dev/null || true)"
            gone=1
            for ARCH in "${PENDING[@]}"; do
                while IFS= read -r f; do
                    [ -n "$f" ] || continue
                    printf '%s\n' "$names" | grep -qxF "$f" || { gone=0; break; }
                done < <(gh_files_for "$ARCH")
                [ "$gone" = 1 ] || break
            done
            [ "$gone" = 1 ] && continue
            k2_wait_done
            read -r _ run_id run_end <<<"$job"
            for ARCH in "${PENDING[@]}"; do
                FAILED+=("$ARCH") WHY+=("daemon-binaries.yml's run $run_id for $TAG ended ($run_end) without uploading its files")
            done
            PENDING=()
            break ;;
    esac
    # A run still waiting for a runner has its own deadline (K2_SIGN_QUEUE_MIN).
    case "$job" in
        queued\ *)
            read -r _ run_id run_age <<<"$job"
            if [ "$run_age" -ge $((QUEUE_MIN * 60)) ]; then
                k2_wait_done
                for ARCH in "${PENDING[@]}"; do
                    FAILED+=("$ARCH") WHY+=("daemon-binaries.yml's run $run_id for $TAG has waited $((run_age / 60)) min for a runner (K2_SIGN_QUEUE_MIN=${QUEUE_MIN})")
                done
                PENDING=()
                break
            fi ;;
    esac
    # While the run for the tag is going (or queued, above), the wait follows
    # it (GitHub ends a job at its own timeout); the clock only stops a wait
    # GitHub can't explain.
    if [ "${job%% *}" != running ] && [ "${job%% *}" != queued ] && [ "$(date +%s)" -ge "$DEADLINE" ]; then
        k2_wait_done
        for ARCH in "${PENDING[@]}"; do
            FAILED+=("$ARCH") WHY+=("its files were not on $TAG within ${WAIT_MIN} min (daemon-binaries.yml: $job)")
        done
        PENDING=()
        break
    fi
    k2_wait_tick "[sign-daemon] waiting for daemon-binaries.yml ($job) to upload ${PENDING[*]}…"
    sleep "$POLL_SECS"
done

if [ "$DRY" = 1 ] && [ "${#FAILED[@]}" -eq 0 ]; then
    merge_manifest "$DONE_LIST"
    for ARCH in "${ARCHES[@]}"; do cp "$ASSETS/k2-daemon-linux-$ARCH.sig" "$ASSETS/k2-daemon-linux-$ARCH.sig2" "$ASSETS/k5-cli-linux-$ARCH.sig2" "$OUT/"; done
    cp "$ASSETS/daemon-latest.json" "$OUT/"
    log "dry run: signatures + manifest in $OUT (nothing uploaded)"
    exit 0
fi
# Not --dry: what was signed and published, also in --out. (--dry with a
# refusal leaves nothing there.)
if [ -n "$OUT" ] && [ "$DRY" = 0 ] && [ "${#SIGNED[@]}" -gt 0 ]; then
    for ARCH in "${SIGNED[@]}"; do cp "$ASSETS/k2-daemon-linux-$ARCH.sig" "$ASSETS/k2-daemon-linux-$ARCH.sig2" "$ASSETS/k5-cli-linux-$ARCH.sig2" "$OUT/"; done
    cp "$ASSETS/daemon-latest.json" "$OUT/"
fi
if [ "${#FAILED[@]}" -gt 0 ]; then
    for i in "${!FAILED[@]}"; do
        printf '[sign-daemon] ✗✗ linux-%s NOT SIGNED: %s\n' "${FAILED[$i]}" "${WHY[$i]}" >&2
    done
    [ "${#SIGNED[@]}" -gt 0 ] && log "signed and published: ${SIGNED[*]} (daemon-latest.json lists only those)"
    die "$TAG: linux ${FAILED[*]} NOT SIGNED — fix the cause, then re-run: bash scripts/sign-daemon.sh $VERSION (with the same --from-dir/--compute-verdict)"
fi
log "done: $TAG Linux daemons signed (U1 + U2) and k5-cli (U2), each arch as it landed; daemon-latest.json lists the daemons; the published binaries are the signed ones and their signatures verify"

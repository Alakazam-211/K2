#!/usr/bin/env bash
# ghmove-check.sh — the GitHub move's flip is whole: nothing in the tree
# still defaults to the repo's old name. bash 3.2.
#
# The repo moved from Alakazam-211/K2 to AlakazamLabs/K5 (a transfer and
# rename; GitHub redirects the old name). After the move every default
# names the new repo; the old name stays only where it is kept on purpose.
#
#   bash scripts/ghmove-check.sh
#
# 1. Defaults: each place a release URL, a feed, the signer's repo or an
#    installer's download base is set must say the new name (an exact line
#    in each file below), and scripts/lib/release-repo.sh, sourced, must
#    give the new name as K2_RELEASE_REPO_DEFAULT and keep both names in
#    K2_RELEASE_REPO_NAMES.
# 2. The sweep: every line of a tracked file that still says the old name
#    must match a row of KEPT below (a path glob and a line pattern, with
#    why it stays: a frozen value shipped clients read, a list that takes
#    both names, a test, history, or a public doc the Steward updates).
#    A line no row matches fails, and so does a row that matches no line
#    (the list only shrinks).
#
# Exit 0 whole, 1 something left (each one listed), 2 usage.
# Probe: revert one default, or add the old name to any file, and it fails.
set -euo pipefail

ROOT="${K2_GHMOVE_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
OLD="Alakazam-211/K2"
NEW="AlakazamLabs/K5"
[ $# -eq 0 ] || { echo "usage: bash scripts/ghmove-check.sh" >&2; exit 2; }

bad=0
fail() { echo "  FAIL: $*" >&2; bad=$((bad + 1)); }

echo "== 1. the defaults name $NEW =="
# <file> <the exact line it must have, leading spaces trimmed>
need() {
    local f="$ROOT/$1" want="$2"
    if [ ! -f "$f" ]; then
        fail "$1 is missing"
    elif python3 -I -c 'import sys; w = sys.argv[2]; sys.exit(0 if any(l.strip() == w for l in open(sys.argv[1], encoding="utf-8", errors="replace")) else 1)' "$f" "$want"; then
        echo "  ok: $1: $want"
    else
        fail "$1 lacks the line: $want"
    fi
}
# release_repo!()'s one literal (the macro's body).
mac="$(python3 -I -c 'import re,sys; m=re.search(r"macro_rules! release_repo \{\s*\(\) => \{\s*\"([^\"]*)\"", open(sys.argv[1]).read()); print(m.group(1) if m else "")' "$ROOT/crates/k2-client/src/brand.rs")"
if [ "$mac" = "$NEW" ]; then echo "  ok: crates/k2-client/src/brand.rs: release_repo!() is $NEW"; else fail "crates/k2-client/src/brand.rs: release_repo!() is '$mac', not $NEW"; fi
need src/renderer/lib/brand.ts "export const RELEASE_REPO = '$NEW'"
need src/renderer/lib/brand.generated.ts "export const REPO_URL: string = 'https://github.com/$NEW'"
need cli/src/prelude.sh "_K2_RELEASE_REPO=\"$NEW\""
need cli/k2 "_K2_RELEASE_REPO=\"$NEW\""
need scripts/lib/release-repo.sh "K2_RELEASE_REPO_DEFAULT=\"$NEW\""
need scripts/k2sign/policy "repo = $NEW"
need .k2/signer.toml "repo = \"$NEW\""
need src-tauri/tauri.conf.json "\"https://github.com/$NEW/releases/download/k2-feed/latest.json\""
need brand/k2/brand.toml "update_feed = \"https://github.com/$NEW/releases/download/k2-feed/latest.json\""
need brand/k2/brand.toml "daemon = \"https://github.com/$NEW/releases/download/k2-feed/daemon-latest.json\""
need brand/k2/brand.toml "downloads = \"https://github.com/$NEW/releases/download\""
need brand/k2/brand.toml "repo = \"https://github.com/$NEW\""
need brand/k5/brand.toml "repo = \"https://github.com/$NEW\""
need brand/k5-preview/brand.toml "daemon = \"https://github.com/$NEW/releases/latest/download/daemon-latest.json\""
need brand/k5-preview/brand.toml "downloads = \"https://github.com/$NEW/releases/download\""
need scripts/install-daemon.sh "RELEASE_BASE=\"\${K2_RELEASE_BASE:-https://github.com/$NEW/releases/download}\""
need scripts/install-daemon.sh "DEFAULT_LATEST_URL=\"https://github.com/$NEW/releases/download/k2-feed/daemon-latest.json\""
need scripts/install-root-helper.sh "RELEASE_BASE=\"\${K2_RELEASE_BASE:-https://github.com/$NEW/releases/download}\""
need scripts/install-mail-helper.sh "BASE=\"\${K2_RELEASE_BASE:-https://github.com/$NEW/releases/download}\""
need scripts/provision-k2-server.sh "RAW_BASE=\"https://raw.githubusercontent.com/$NEW/main\""
need scripts/provision-k2-server.sh "K2_FEED_BASE=\"https://github.com/$NEW/releases/download/k2-feed\""
need scripts/bootstrap-k2-dedicated.sh "K2_GH_REPO=\"\${K2_GH_REPO:-$NEW}\""
need scripts/package-dedicated-artifacts.sh "K2_GH_REPO=\"\${K2_GH_REPO:-$NEW}\""
need packaging/omarchy/k2-bin/.omarchy/package.json "\"github\": \"$NEW\","
need templates/distributor/distributor.conf "upstream = https://github.com/$NEW.git"
# The value the release tooling reads, sourced as it is.
got="$(bash -c 'source "$1/scripts/lib/release-repo.sh"; printf "%s|%s" "$K2_RELEASE_REPO_DEFAULT" "$K2_RELEASE_REPO_NAMES"' _ "$ROOT")"
if [ "${got%%|*}" = "$NEW" ]; then echo "  ok: release-repo.sh gives $NEW"; else fail "release-repo.sh gives ${got%%|*}, not $NEW"; fi
case " ${got#*|} " in
    *" $OLD "*) case " ${got#*|} " in
        *" $NEW "*) echo "  ok: release-repo.sh still answers to both names" ;;
        *) fail "K2_RELEASE_REPO_NAMES is '${got#*|}': it must keep $NEW" ;;
    esac ;;
    *) fail "K2_RELEASE_REPO_NAMES is '${got#*|}': it must keep $OLD (old attestations, old links)" ;;
esac

echo "== 2. every line still saying $OLD is kept on purpose =="
# <path glob>	<line regex (Python)>	<why it stays>
KEPT='
scripts/ghmove-check.sh	.	this check: it names the old name to find it
scripts/k2-successor.sh	.	frozen: --base github writes the old path, the only GitHub path the 0.46.x bridge'"'"'s compiled-in allow list takes (GitHub redirects it)
scripts/lib/release-repo.sh	K2_RELEASE_REPO_NAMES=|moved from	both names: old attestations and links stay valid
scripts/k2sign/policy	^repo_names = 	both names: attestations made before the move name the old repo
scripts/k2sign/k2sign.py	.	both names: the attestation identity check and its notes
scripts/sign-daemon.sh	.	both names: the attestation identity check
crates/k2-client/src/brand.rs	RELEASE_REPO_NAMES|moved from|git\+https|evil/|K2SO|xAlakazam|Alakazam-211/K2/tree|"https://github\.com/Alakazam-211/K2(\.git)?",|app_update_url_allowed|\(Alakazam-211/K2 to	both names, and tests that a URL under either name is ours
src/renderer/lib/brand.ts	RELEASE_REPO_NAMES|moved from	both names
cli/src/prelude.sh	moved from|^# Alakazam-211/K2 to	history: the comment that says it moved
cli/k2	^# Alakazam-211/K2 to	history: the comment that says it moved (built from cli/src/prelude.sh)
crates/kessel-attest/*	.	both names (RENAMED_REPOS) and the format docs links (the Steward updates the published crate'"'"'s links at its next publish)
crates/k2-client/src/update_fallback.rs	.	both names, and tests of the fallback under the old name
crates/k2-client/src/update_channel.rs	.	both names, and tests of the beta feed under the old name
crates/k5-cli/src/families/[du]*.rs	^\s*(const GH_|repo: |b"https)	tests: the fallback, update and install paths under the old name (GitHub redirects it)
crates/k5-cli/src/families/daemon/move_k2.rs	^\s*"curl -fsSLO https://[^"]*/k2-feed/install-daemon\.sh",$	test: the study page'"'"'s line that brings a K2 server the last K2
crates/k2-core/src/compute/sync.rs	fetchable_remote\(	tests: a remote under the old name
crates/k2-core/src/sources/*.rs	github-latest-release|api\.github\.com/repos/Alakazam-211/K2/releases/latest	tests: a source preset reading a repo
crates/k2-core/src/app_templates/tests.rs	.	tests: both names
crates/k2-daemon/src/workspace_msg.rs	^// deliver \(GH 	history: an old issue reference
crates/k2-brand/src/brand_text.rs	^\s*"github\.com/Alakazam-211/K2/releases",$	tests: names a program reads stay in a brand'"'"'s text
crates/k2-release-keys/src/tests.rs	.	frozen: the 0.46.x bridge'"'"'s allow list and its tests
crates/k2-signer/*/*.rs	.	tests: a repo that moved, and the policy under the old name
src-tauri/src/commands/updater.rs	.	tests: shipped releases under the old name, and a history note
scripts/garden/brand-gate.py	.	both names: the gate counts either
scripts/brand/prose-allow.txt	.	both names: the allow rows take either
scripts/brand-allowlist.txt	.	history: the kind'"'"'s note
scripts/brand/page_slots.py	.	history: what the slots held before the move
scripts/check-third-party-notices.sh	.	both names: links to K2'"'"'s source under either
scripts/check-omarchy-recipe.sh	.	both names
scripts/ci/post-status.sh	.	history note
scripts/node/spikes/*	.	history: early spikes, never run again
cli/text/*	.	help text: the redirect covers it (the Steward'"'"'s wording pass)
cli/k2	github\.com/Alakazam-211/K2([,)]|/releases/download/k2-feed/install-daemon\.sh$)	help text (built from cli/text)
src/shared/cli-catalog.generated.json	.	help text (built from cli/text)
tests/*	.	tests: shipped behaviour under the old name, redirects, both-name checks
src/renderer/*.test.ts	.	tests
crates/*/src/*_tests.rs	.	tests (a test module in its own file)
resources/THIRD-PARTY-NOTICES.md	.	the Steward'"'"'s public side: links to K2'"'"'s source at a tag (either name passes the notices check)
vendor/*	.	vendored upstream READMEs
*.md	.	docs and history: the Steward'"'"'s public side (README, docs, notices, changelogs); GitHub redirects every link
crates/*/Cargo.toml	.	published crates'"'"' repository field: the Steward moves it at each crate'"'"'s next publish
'
export KEPT OLD
git -C "$ROOT" grep -n -I -F -e "$OLD" -- . >"${TMPDIR:-/tmp}/ghmove-check.$$" || true
python3 -I - "${TMPDIR:-/tmp}/ghmove-check.$$" <<'PY' || bad=$((bad + 1))
import fnmatch, os, re, sys
rows = []
for raw in os.environ["KEPT"].splitlines():
    if not raw.strip():
        continue
    glob, pat, why = raw.split("\t")
    rows.append([glob, re.compile(pat), why, 0])
left = []
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    path, _, rest = line.rstrip("\n").partition(":")
    num, _, text = rest.partition(":")
    for r in rows:
        if fnmatch.fnmatch(path, r[0]) and r[1].search(text):
            r[3] += 1
            break
    else:
        left.append(f"{path}:{num}: {text.strip()[:160]}")
for l in left:
    print(f"  FAIL: still says {os.environ['OLD']} (not a kept line): {l}", file=sys.stderr)
stale = [r for r in rows if r[3] == 0]
for r in stale:
    print(f"  FAIL: a kept row that matches no line any more (drop it): {r[0]}\t{r[1].pattern}", file=sys.stderr)
kept = sum(r[3] for r in rows)
print(f"  {kept} line(s) kept on purpose in {sum(1 for r in rows if r[3])} row(s); {len(left)} left over")
sys.exit(1 if left or stale else 0)
PY
rm -f "${TMPDIR:-/tmp}/ghmove-check.$$"

if [ "$bad" -ne 0 ]; then
    echo "ghmove-check: $bad problem(s): the flip to $NEW is not whole (above)" >&2
    exit 1
fi
echo "ghmove-check: ok: every default names $NEW; the old name stays only where it is kept on purpose"

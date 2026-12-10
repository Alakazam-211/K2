#!/bin/sh
# Fail if any tracked Cargo.lock (the workspace's, the fuzz crate's, a tool crate's: every one)
# holds a crate version the RustSec advisory database names, unless the ignore list beside this
# script names that advisory. cargo-deny's advisories check with every rule on (a vulnerability,
# an unmaintained, unsound or notice advisory, a yanked version): each lock at its exact versions
# (--locked), every feature. The same file in the kit (tools/) and in every pack (scripts/): keep
# them the same; each repo keeps its own ignore list.
#
#   check-advisories.sh [ROOT]       (default: the repo root, this script's folder's parent)
#
# Locks: `git ls-files` when ROOT is a git checkout, else every Cargo.lock under ROOT, `target/`
# and `.git/` left out; none is an error. Each is checked through the Cargo.toml beside it.
# The ignore list, `advisories-ignore.txt` beside this script (ROOT's copy of it when ROOT holds
# this script at the same place): one `ID reason` a line, `#` comments and blank lines skipped;
# each entry is printed every run (`check-advisories: ignored: ID (reason)`), an entry with no
# reason is a usage error, and an entry that matches no advisory in any lock fails the check
# (so the list can't keep an entry after its crate moved on). A yanked version has no ID and is
# never ignored. It fails closed: without cargo-deny, when the advisory database or the
# registry's index can't be read (an index diagnostic), or when cargo-deny fails with no
# diagnostic that says why.
# Exit 0 no advisory but ignored ones, 1 an advisory not ignored (each printed as
# `check-advisories: ADVISORY: LOCK: ID (KIND) NAME VERSION`) or an ignore entry matching
# nothing, 2 usage or the check couldn't run.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "${1:-$HERE/..}" 2>/dev/null && pwd) || { echo "check-advisories: no directory ${1:-}" >&2; exit 2; }
# the ignore list: ROOT's own when it holds this script at the same place (a copy of a tree),
# else the one beside this script
REL=${HERE#"$(cd "$HERE/.." && pwd)"/}
IGNORE=$HERE/advisories-ignore.txt
[ -f "$ROOT/$REL/check-advisories.sh" ] && IGNORE=$ROOT/$REL/advisories-ignore.txt
if ! cargo deny --version > /dev/null 2>&1; then
  echo "check-advisories: cargo-deny isn't installed; install it with: cargo install cargo-deny --locked" >&2
  exit 2
fi
echo "check-advisories: $(cargo deny --version 2>&1)"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
: > "$T/ignore"
if [ -f "$IGNORE" ]; then
  while IFS= read -r l || [ -n "$l" ]; do
    case $l in ''|'#'*) continue ;; esac
    id=${l%%[[:space:]]*}; why=${l#"$id"}; why=$(printf '%s' "$why" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
    [ -n "$why" ] || { echo "check-advisories: $IGNORE: '$id' has no reason (one \`ID reason\` a line)" >&2; exit 2; }
    printf '%s\t%s\n' "$id" "$why" >> "$T/ignore"
    echo "check-advisories: ignored: $id ($why)"
  done < "$IGNORE"
else
  echo "check-advisories: no ignore list ($IGNORE): every advisory fails"
fi
cat > "$T/deny.toml" <<'EOF'
[graph]
all-features = true

[advisories]
yanked = "deny"
unmaintained = "all"
unsound = "all"
EOF
cd "$ROOT"
if git rev-parse --is-inside-work-tree > /dev/null 2>&1; then
  git ls-files -z -- '*Cargo.lock' 'Cargo.lock' | tr '\0' '\n' | sort -u > "$T/locks"
else
  find . -name Cargo.lock -type f ! -path './target/*' ! -path '*/target/*' ! -path './.git/*' | sed 's|^\./||' | sort > "$T/locks"
fi
[ -s "$T/locks" ] || { echo "check-advisories: no Cargo.lock under $ROOT" >&2; exit 2; }
: > "$T/matched"
found=0; broken=0; n=0
while IFS= read -r lock; do
  n=$((n + 1)); d=$(dirname "$lock")
  [ -f "$d/Cargo.toml" ] || { echo "check-advisories: $lock: no Cargo.toml beside it"; broken=1; continue; }
  crates=$(grep -c '^source = "registry+' "$lock" || true)
  r=0
  cargo deny --locked --format json --color never --manifest-path "$d/Cargo.toml" --config "$T/deny.toml" \
    check advisories < /dev/null > "$T/out" 2> "$T/err" || r=$?
  # one JSON object a line; the diagnostics carry a code
  cat "$T/out" "$T/err" | grep '"type":"diagnostic"' > "$T/diag" || true
  la=0; lg=0; li=0; lo=0
  while IFS= read -r line; do
    code=$(printf '%s\n' "$line" | sed -n 's/.*"code":"\([^"]*\)".*/\1/p')
    sev=$(printf '%s\n' "$line" | sed -n 's/.*"severity":"\([^"]*\)".*/\1/p')
    case $code in
      vulnerability|unmaintained|unsound|notice|yanked)
        # the advised crate: the first in the diagnostic's graph (the crates depending on it follow)
        name=$(printf '%s\n' "$line" | awk '{ k = "\"Krate\":{\"name\":\""; i = index($0, k); if (i) { s = substr($0, i + length(k)); print substr(s, 1, index(s, "\"") - 1) } }')
        ver=$(printf '%s\n' "$line" | awk -v n="$name" '{ k = "\"Krate\":{\"name\":\"" n "\",\"version\":\""; i = index($0, k); if (i) { s = substr($0, i + length(k)); print substr(s, 1, index(s, "\"") - 1) } }')
        id=-
        # the advisory's own id (its `"id"` field), else the first id the diagnostic names
        if [ "$code" != yanked ]; then
          id=$(printf '%s\n' "$line" | grep -oE '"id":"(RUSTSEC|GHSA|CVE)-[0-9A-Za-z-]+"' | head -1 | sed 's/^"id":"//; s/"$//')
          [ -n "$id" ] || id=$(printf '%s\n' "$line" | grep -oE '(RUSTSEC|GHSA|CVE)-[0-9A-Za-z-]+' | head -1)
        fi
        [ -n "$id" ] || id=?
        why=$(awk -F '\t' -v i="$id" '$1 == i { print $2; exit }' "$T/ignore")
        if [ "$id" != - ] && [ "$id" != ? ] && [ -n "$why" ]; then
          echo "check-advisories: $lock: ignored: $id ($code) ${name:-?} ${ver:-?} ($why)"
          printf '%s\n' "$id" >> "$T/matched"; lg=$((lg + 1))
        else
          echo "check-advisories: ADVISORY: $lock: $id ($code) ${name:-?} ${ver:-?}"; la=$((la + 1))
        fi ;;
      *index*)
        echo "check-advisories: $lock: the registry's index couldn't be read ($code): fails closed"; li=$((li + 1)) ;;
      *)
        [ "$sev" = error ] && { echo "check-advisories: $lock: cargo-deny error ($code)"; lo=$((lo + 1)); } ;;
    esac
  done < "$T/diag"
  if [ "$li" -gt 0 ] || [ "$lo" -gt 0 ]; then
    broken=1
  elif [ "$r" -ne 0 ] && [ "$la" -eq 0 ] && [ "$lg" -eq 0 ]; then
    # a failure no diagnostic explains: the database or the metadata couldn't be read
    echo "check-advisories: $lock: cargo-deny exited $r with no diagnostic; its last lines:"
    grep -v '"type":"diagnostic"' "$T/err" | tail -5 | sed 's/^/  /'
    broken=1
  elif [ "$la" -gt 0 ]; then
    found=1
  else
    echo "check-advisories: $lock: $crates registry crates, no advisory ($lg ignored)"
  fi
done < "$T/locks"
[ "$broken" -eq 0 ] || { echo "check-advisories: FAILED: the check couldn't run on every lock ($n lock(s)); see above" >&2; exit 2; }
stale=0
while IFS="$(printf '\t')" read -r id why; do
  grep -qxF "$id" "$T/matched" && continue
  echo "check-advisories: STALE IGNORE: $id ($why) matches no advisory in any lock: remove it from $IGNORE"; stale=1
done < "$T/ignore"
[ "$found" -eq 0 ] || { echo "check-advisories: an advisory not ignored in a lock ($n lock(s) checked): move the crate past it, or add \`ID reason\` to $IGNORE" >&2; exit 1; }
[ "$stale" -eq 0 ] || { echo "check-advisories: an ignore entry matches nothing ($n lock(s) checked)" >&2; exit 1; }
echo "check-advisories: ok (no advisory but ignored ones in $n lock(s))"

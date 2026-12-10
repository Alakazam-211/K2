#!/bin/sh
# Fail if any tracked Cargo.lock (the workspace's, the fuzz crate's, a tool crate's: every one)
# pins a version its registry has yanked. cargo-deny's advisories check, with only its yanked
# rule deciding: each lock at its exact versions (--locked), every feature, the registry's index
# read for each crate. The same file in the kit (tools/) and in every pack (scripts/): keep them
# the same.
#
#   check-yanked.sh [ROOT]       (default: the repo root, this script's folder's parent)
#
# Locks: `git ls-files` when ROOT is a git checkout, else every Cargo.lock under ROOT, `target/`
# and `.git/` left out; none is an error. Each is checked through the Cargo.toml beside it.
# cargo-deny's other advisories (a vulnerability, an unmaintained or unsound crate) are printed
# as notes and don't fail this check. It fails closed: without cargo-deny, when the advisory
# database or the registry's index can't be read (an index diagnostic), or when cargo-deny
# fails with no diagnostic that says why, the check fails.
# Exit 0 no yanked crate, 1 a yanked crate (each printed as `check-yanked: YANKED: LOCK: NAME
# VERSION`), 2 usage or the check couldn't run.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=${1:-$(cd "$HERE/.." && pwd)}
[ -d "$ROOT" ] || { echo "check-yanked: no directory $ROOT" >&2; exit 2; }
if ! cargo deny --version > /dev/null 2>&1; then
  echo "check-yanked: cargo-deny isn't installed; install it with: cargo install cargo-deny --locked" >&2
  exit 2
fi
echo "check-yanked: $(cargo deny --version 2>&1)"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
# only the yanked rule fails here; the advisories' other rules are scoped off where they can be
cat > "$T/deny.toml" <<'EOF'
[graph]
all-features = true

[advisories]
yanked = "deny"
unmaintained = "none"
unsound = "none"
EOF
cd "$ROOT"
if git rev-parse --is-inside-work-tree > /dev/null 2>&1; then
  git ls-files -z -- '*Cargo.lock' 'Cargo.lock' | tr '\0' '\n' | sort -u > "$T/locks"
else
  find . -name Cargo.lock -type f ! -path './target/*' ! -path '*/target/*' ! -path './.git/*' | sed 's|^\./||' | sort > "$T/locks"
fi
[ -s "$T/locks" ] || { echo "check-yanked: no Cargo.lock under $ROOT" >&2; exit 2; }
yanked=0; broken=0; n=0
while IFS= read -r lock; do
  n=$((n + 1)); d=$(dirname "$lock")
  [ -f "$d/Cargo.toml" ] || { echo "check-yanked: $lock: no Cargo.toml beside it"; broken=1; continue; }
  crates=$(grep -c '^source = "registry+' "$lock" || true)
  r=0
  cargo deny --locked --format json --color never --manifest-path "$d/Cargo.toml" --config "$T/deny.toml" \
    check advisories < /dev/null > "$T/out" 2> "$T/err" || r=$?
  # one JSON object a line; the diagnostics carry a code
  cat "$T/out" "$T/err" | grep '"type":"diagnostic"' > "$T/diag" || true
  ly=0; ln=0; li=0; lo=0
  while IFS= read -r line; do
    code=$(printf '%s\n' "$line" | sed -n 's/.*"code":"\([^"]*\)".*/\1/p')
    sev=$(printf '%s\n' "$line" | sed -n 's/.*"severity":"\([^"]*\)".*/\1/p')
    case $code in
      yanked)
        # the yanked crate: the one the message names (`cargo update -p NAME`), its version from
        # the diagnostic's graph (which lists the crates depending on it too), else the lock's
        name=$(printf '%s\n' "$line" | sed -n 's/.*cargo update -p \([^`" ]*\).*/\1/p')
        if [ -z "$name" ]; then
          name=$(printf '%s\n' "$line" | awk '{ k = "\"Krate\":{\"name\":\""; i = index($0, k); if (i) { s = substr($0, i + length(k)); print substr(s, 1, index(s, "\"") - 1) } }')
        fi
        ver=$(printf '%s\n' "$line" | awk -v n="$name" '{ k = "\"Krate\":{\"name\":\"" n "\",\"version\":\""; i = index($0, k); if (i) { s = substr($0, i + length(k)); print substr(s, 1, index(s, "\"") - 1) } }')
        [ -n "$ver" ] || ver=$(awk -v n="$name" '$0 == "name = \"" n "\"" { getline v; sub(/^version = "/, "", v); sub(/"$/, "", v); printf "%s%s", s, v; s = "," }' "$lock")
        echo "check-yanked: YANKED: $lock: ${name:-?} ${ver:-?}"; ly=$((ly + 1)) ;;
      vulnerability|unmaintained|unsound|notice)
        id=$(printf '%s\n' "$line" | sed -n 's/.*\(RUSTSEC-[0-9]*-[0-9]*\).*/\1/p')
        echo "check-yanked (note): $lock: advisory ${id:-?} ($code): not this check's rule"; ln=$((ln + 1)) ;;
      *index*)
        echo "check-yanked: $lock: the registry's index couldn't be read ($code): fails closed"; li=$((li + 1)) ;;
      *)
        [ "$sev" = error ] && { echo "check-yanked: $lock: cargo-deny error ($code)"; lo=$((lo + 1)); } ;;
    esac
  done < "$T/diag"
  if [ "$ly" -gt 0 ]; then
    yanked=1
  elif [ "$li" -gt 0 ] || [ "$lo" -gt 0 ]; then
    broken=1
  elif [ "$r" -ne 0 ] && [ "$ln" -eq 0 ]; then
    # a failure no diagnostic explains: the database or the metadata couldn't be read
    echo "check-yanked: $lock: cargo-deny exited $r with no diagnostic; its last lines:"
    grep -v '"type":"diagnostic"' "$T/err" | tail -5 | sed 's/^/  /'
    broken=1
  else
    echo "check-yanked: $lock: $crates registry crates, no yanked version"
  fi
done < "$T/locks"
[ "$broken" -eq 0 ] || { echo "check-yanked: FAILED: the check couldn't run on every lock ($n lock(s)); see above" >&2; exit 2; }
[ "$yanked" -eq 0 ] || { echo "check-yanked: a yanked crate in a lock ($n lock(s) checked): move it with cargo update -p NAME" >&2; exit 1; }
echo "check-yanked: ok (no yanked crate in $n lock(s))"

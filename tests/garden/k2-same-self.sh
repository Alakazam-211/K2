#!/usr/bin/env bash
# Compute only: this suite builds with cargo. Run it on K2 Compute, never on a
# developer's machine (see tests/README.md, "Garden suites that build").
#
# A self-test for scripts/brand/k2-same.sh: it builds the head fresh.
#
# 1. k2-same against HEAD, with one kept target folder: 0 forms differ.
# 2. A byte planted in k2-brand's build script (the contact email in the
#    file it writes gets a "~" in front; the CLI's send-feedback pages
#    print it), with the file's time set long before the first run's
#    builds, so cargo would take a kept build for fresh. k2-same against
#    HEAD again, the same target folder, the base from the cache: it must
#    exit 1 and count forms that differ. Not a name the CLI's prose spells
#    (the product, the zones, the command...): for the default brand
#    k5-cli refuses those unless they are the sources' own
#    (brand_text.rs, Prose::of_this_build), so a plant there stops the
#    build before k2-same can compare anything.
# 3. The build script is put back and compared with HEAD's.
#
# The tree is read-only to git in a compute job, so the build script is
# saved with cp and put back with cp, never with git.
#
# Runs cargo and the CLI (three k5-cli builds): on K2 Compute (Linux) only,
# from a clean tree.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
die() { echo "FAIL: $*" >&2; exit 1; }
[ -z "$(GIT_OPTIONAL_LOCKS=0 git -C "$HERE" status --porcelain --untracked-files=no)" ] \
    || die "the tree has uncommitted changes; k2-same-self runs on a clean tree"

T="$(mktemp -d "${TMPDIR:-/tmp}/k2-same-self.XXXXXX")"
SCRIPT="$HERE/crates/k2-brand/build.rs"
cp "$SCRIPT" "$T/build.rs.saved"
restore() {
    cp "$T/build.rs.saved" "$SCRIPT"
    if ! git -C "$HERE" show HEAD:crates/k2-brand/build.rs | cmp -s - "$SCRIPT"; then
        echo "FAIL: crates/k2-brand/build.rs is not HEAD's after the plant" >&2
        rm -rf "$T"
        exit 1
    fi
    rm -rf "$T"
}
trap restore EXIT
export K2_SAME_TARGET="$T/target" K2_SAME_CACHE="$T/cache"

echo "k2-same-self: 1. HEAD against HEAD"
bash "$HERE/scripts/brand/k2-same.sh" HEAD > "$T/one.log" 2>&1 || { cat "$T/one.log"; die "k2-same HEAD against HEAD exited non-zero"; }
line="$(grep '^k2-same: [0-9]* forms, ' "$T/one.log" | tail -n 1)"
echo "  $line"
case "$line" in
    *" forms, 0 differ;"*) ;;
    *) cat "$T/one.log"; die "HEAD against HEAD: not 0 forms differ" ;;
esac

echo "k2-same-self: 2. a planted byte in k2-brand's build script, its file time old"
# The plant is written to a file of this run's own and moved over the build
# script, so its time can be set (a job may not set the time of a file in
# the checkout it does not own).
python3 -B - "$SCRIPT" "$T/build.rs.planted" <<'PY'
import sys
p, out = sys.argv[1], sys.argv[2]
s = open(p).read()
old = "brand_file::render(&brand)"
new = 'brand_file::render(&brand).replacen("pub const CONTACT_EMAIL: &str = \\"", "pub const CONTACT_EMAIL: &str = \\"~", 1)'
if s.count(old) != 1:
    sys.exit("k2-same-self: the plant's anchor is not in build.rs once")
open(out, "w").write(s.replace(old, new))
PY
touch -d '2000-01-01 00:00:00' "$T/build.rs.planted"
mv -f "$T/build.rs.planted" "$SCRIPT"
cmp -s "$T/build.rs.saved" "$SCRIPT" && die "the plant did not change build.rs (NOT RUN)"
[ "$(date -r "$SCRIPT" +%Y)" = 2000 ] || die "the planted build.rs did not keep its old time (NOT RUN)"
rc=0
bash "$HERE/scripts/brand/k2-same.sh" HEAD > "$T/two.log" 2>&1 || rc=$?
line="$(grep '^k2-same: [0-9]* forms, ' "$T/two.log" | tail -n 1 || true)"
echo "  $line (exit $rc)"
grep -q 'from the cache' "$T/two.log" || { cat "$T/two.log"; die "the second run did not take the base from the cache"; }
[ "$rc" = 1 ] || { cat "$T/two.log"; die "k2-same did not exit 1 on the planted build script (exit $rc)"; }
case "$line" in
    *" forms, 0 differ;"*|"") cat "$T/two.log"; die "k2-same counted no form that differs with the plant in" ;;
esac

echo "k2-same-self: 3. the build script is put back"
echo "k2-same-self: ok (the plant was seen with a kept target folder and an old file time)"

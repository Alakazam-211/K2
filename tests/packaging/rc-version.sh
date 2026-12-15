#!/usr/bin/env bash
# rc-version.sh — release candidates (x.y.z-rc.N, 0.47.5) in the release
# tooling, without release.sh or any signer, gh, network or real install:
#  - scripts/lib/rc-version.sh: the form (x.y.z or x.y.z-rc.N, nothing else),
#    the Debian/RPM and Arch forms, and release.sh's rc rules (always held;
#    K2_RELEASE_HOLD=0, a successor note, a web manifest or Latest refused);
#  - release.sh refuses any other version form before anything is spent;
#  - release-hold.sh holds an rc whatever K2_RELEASE_HOLD says, never Latest,
#    a GitHub prerelease; x.y.z exactly as before;
#  - the release line, the brand-mark gate's compare, release-exceptions.py;
#  - release-promote.sh refuses an rc; k5-feed.sh's stable verbs refuse one
#    (it moves only the beta feed, `k5-feed.sh beta`); web-manifest.sh too;
#  - the Arch pkgver (x.y.zrcN) and the deb's Version (x.y.z~rc.N), so the
#    release installs over the rc; the install scripts' version compares.
# Run with: bash tests/packaging/rc-version.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        ${2:-}" >&2; fail=$((fail + 1)); }
is() { if [ "$2" = "$3" ]; then pass "$1"; else fail "$1" "got '$2', want '$3'"; fi; }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "== rc-version.sh: the form =="
# shellcheck source=scripts/lib/rc-version.sh
source "$ROOT/scripts/lib/rc-version.sh"
for v in 0.47.5 0.47.5-rc.1 0.47.5-rc.12 1.0.0-rc.3; do
    if k2rc_valid "$v"; then pass "valid: $v"; else fail "valid: $v"; fi
done
for v in "" v0.47.5 0.47 0.47.5.1 0.47.5-rc.0 0.47.5-rc.01 0.47.5-rc1 0.47.5-beta.1 0.47.5-RC.1 0.47.5-rc.1.2 "0.47.5-rc.1 " 0.47.5+1; do
    if k2rc_valid "$v"; then fail "refused: '$v'"; else pass "refused: '$v'"; fi
done
k2rc_is_rc 0.47.5-rc.1 && ! k2rc_is_rc 0.47.5 && pass "k2rc_is_rc" || fail "k2rc_is_rc"
is "core of 0.47.5-rc.2" "$(k2rc_core 0.47.5-rc.2)" 0.47.5
is "deb form of 0.47.5-rc.2" "$(k2rc_deb 0.47.5-rc.2)" "0.47.5~rc.2"
is "deb form of 0.47.5" "$(k2rc_deb 0.47.5)" 0.47.5
is "arch form of 0.47.5-rc.12" "$(k2rc_arch 0.47.5-rc.12)" 0.47.5rc12
is "arch form of 0.47.5" "$(k2rc_arch 0.47.5)" 0.47.5

echo "== rc-version.sh: release.sh's rules =="
pre() { # <expect rc> <name> <env...>: k2rc_release_preflight 0.47.5-rc.1 in a clean shell
    local want="$1" name="$2" rc=0
    shift 2
    env -i PATH="$PATH" "$@" bash -c 'source "$1"; k2rc_release_preflight 0.47.5-rc.1 && echo "HOLD=$K2_RELEASE_HOLD"' _ "$ROOT/scripts/lib/rc-version.sh" \
        > "$tmp/pre.out" 2>&1 || rc=$?
    if [ "$rc" = "$want" ]; then pass "$name"; else fail "$name" "exit $rc: $(head -c 300 "$tmp/pre.out")"; fi
}
pre 0 "an rc is held without being asked"
grep -qx "HOLD=1" "$tmp/pre.out" && grep -q "TEST RELEASE" "$tmp/pre.out" && pass "…K2_RELEASE_HOLD=1, the banner says TEST RELEASE" || fail "hold banner" "$(cat "$tmp/pre.out")"
pre 0 "K2_RELEASE_HOLD=1 is fine" K2_RELEASE_HOLD=1
pre 1 "K2_RELEASE_HOLD=0 is refused" K2_RELEASE_HOLD=0
grep -q "always held" "$tmp/pre.out" && pass "…and says it is always held" || fail "hold=0 words" "$(cat "$tmp/pre.out")"
pre 1 "a successor note is refused" K2_SUCCESSOR_JSON=/x/note.json
pre 1 "K2_WEB_MANIFEST_K5=1 is refused" K2_WEB_MANIFEST_K5=1
pre 1 "K2_RELEASE_MAKE_LATEST=1 is refused" K2_RELEASE_MAKE_LATEST=1
out="$(env -i PATH="$PATH" K2_RELEASE_HOLD=0 K2_SUCCESSOR_JSON=/x bash -c 'source "$1"; k2rc_release_preflight 0.47.5 && echo "ok HOLD=${K2_RELEASE_HOLD}"' _ "$ROOT/scripts/lib/rc-version.sh" 2>&1)"
is "x.y.z: nothing changes" "$out" "ok HOLD=0"

echo "== release.sh: the version form is checked first =="
python3 -I - "$ROOT/scripts/release.sh" "$tmp/head.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
i = s.index("# A version is x.y.z, or a release candidate x.y.z-rc.N (0.47.5)")
j = s.index("_rt_init \"$VERSION\"", i)
open(sys.argv[2], "w").write(s[i:j])
PY
for v in 0.47.5 0.47.5-rc.1; do
    if (cd "$ROOT/scripts" && env -i PATH="$PATH" VERSION="$v" bash -c 'set -e; dirname() { echo .; }; source "'"$tmp/head.sh"'"; echo "ok $VERSION"' _) > "$tmp/h.out" 2>&1; then
        pass "release.sh takes $v"
    else
        fail "release.sh takes $v" "$(cat "$tmp/h.out")"
    fi
done
for v in 0.47.5-beta.1 v0.47.5 0.47.5-rc.0 0.47; do
    if (cd "$ROOT/scripts" && env -i PATH="$PATH" VERSION="$v" bash -c 'set -e; dirname() { echo .; }; source "'"$tmp/head.sh"'"; echo "ok $VERSION"' _) > "$tmp/h.out" 2>&1; then
        fail "release.sh refuses $v" "$(cat "$tmp/h.out")"
    else
        grep -q "is not a version" "$tmp/h.out" && pass "release.sh refuses $v" || fail "release.sh refuses $v (words)" "$(cat "$tmp/h.out")"
    fi
done

echo "== release-hold.sh: an rc is held, a prerelease, never Latest =="
hold() { # <version> <K2_RELEASE_HOLD or -> <K2RH_* to print...>
    local v="$1" h="$2"
    env -i PATH="$PATH" HOME="$tmp/home" VERSION="$v" TAG="v$v" K2_RELEASE_AUDIT_DIR="$tmp/audit" RELEASE_BRAND_ID=k5 \
        ${h:+K2_RELEASE_HOLD=$h} PROJECT_DIR="$ROOT" bash -c '
        k2dry_on() { return 1; }
        k2rl_skip_web() { return 1; }
        k2rl_maintenance() { return 1; }
        k2rl_web_app_only() { return 1; }
        GH_LATEST_FLAG=(--latest=false)
        source "$1"
        k2rh_init >/dev/null || exit $?
        echo "hold=$K2RH_HOLD latest=$K2RH_LATEST_INTENT flags=${GH_LATEST_FLAG[*]}"' _ "$ROOT/scripts/lib/release-hold.sh" 2>&1
}
is "0.47.5-rc.1, no switch" "$(hold 0.47.5-rc.1 "")" "hold=1 latest=not-latest flags=--latest=false --prerelease"
is "0.47.5-rc.1, K2_RELEASE_HOLD=1" "$(hold 0.47.5-rc.1 1)" "hold=1 latest=not-latest flags=--latest=false --prerelease"
out="$(hold 0.47.5-rc.1 0 || true)"
case "$out" in *"always held"*) pass "0.47.5-rc.1, K2_RELEASE_HOLD=0: refused" ;; *) fail "0.47.5-rc.1, K2_RELEASE_HOLD=0" "$out" ;; esac
is "0.47.5, no switch: as before (not held)" "$(hold 0.47.5 "")" "hold=0 latest=not-latest flags=--latest=false"
is "0.47.5, K2_RELEASE_HOLD=1: held, no prerelease" "$(hold 0.47.5 1)" "hold=1 latest=not-latest flags=--latest=false"

echo "== the release line, the brand gate's compare, release-exceptions.py =="
# shellcheck source=scripts/lib/release-line.sh
source "$ROOT/scripts/lib/release-line.sh"
is "line of 0.47.5-rc.1" "$(k2rl_line 0.47.5-rc.1)" 0.47
is "line of v0.46.21-rc.2" "$(k2rl_line v0.46.21-rc.2)" 0.46
is "line of 0.47.5-beta.1" "$(k2rl_line 0.47.5-beta.1)" ""
# shellcheck source=scripts/lib/brand-mark-gate.sh
source "$ROOT/scripts/lib/brand-mark-gate.sh"
k2bm_ver_ge 0.47.0-rc.1 0.47.0 && pass "brand gate: 0.47.0-rc.1 is on K5's line" || fail "brand gate 0.47.0-rc.1"
! k2bm_ver_ge 0.46.21-rc.1 0.47.0 && pass "brand gate: 0.46.21-rc.1 is K2's" || fail "brand gate 0.46.21-rc.1"
python3 -I "$ROOT/scripts/release-exceptions.py" shell 0.47.5-rc.1 > "$tmp/x.out" 2>&1 && grep -qx "K2RX_DEFERRED=''" "$tmp/x.out" \
    && pass "release-exceptions.py reads an rc" || fail "release-exceptions rc" "$(cat "$tmp/x.out")"
if python3 -I "$ROOT/scripts/release-exceptions.py" shell 0.47.5-beta.1 > "$tmp/x.out" 2>&1; then fail "release-exceptions.py refuses a beta" "$(cat "$tmp/x.out")"; else pass "release-exceptions.py refuses a beta"; fi

echo "== promote, K5's feeds and the web manifest refuse an rc =="
rc=0; env -i PATH="$PATH" HOME="$tmp/home" bash "$ROOT/scripts/release-promote.sh" 0.47.5-rc.1 --dry-run > "$tmp/p.out" 2>&1 || rc=$?
[ "$rc" = 2 ] && grep -q "never promoted" "$tmp/p.out" && pass "release-promote.sh refuses 0.47.5-rc.1" || fail "promote rc (exit $rc)" "$(cat "$tmp/p.out")"
for c in dl github complete files; do
    rc=0; env -i PATH="$PATH" HOME="$tmp/home" K2_BRAND_DIR=brand/k5 bash "$ROOT/scripts/k5-feed.sh" "$c" 0.47.5-rc.1 --dry-run > "$tmp/f.out" 2>&1 || rc=$?
    [ "$rc" = 1 ] && grep -q "never carry one" "$tmp/f.out" && grep -qF "k5-feed.sh beta 0.47.5-rc.1" "$tmp/f.out" \
        && pass "k5-feed.sh $c refuses 0.47.5-rc.1 (and names the beta feed)" || fail "k5-feed $c rc (exit $rc)" "$(cat "$tmp/f.out")"
done
# The beta feed is the one an rc moves: `beta --dry-run` accepts it. A gh
# stand-in serves v0.47.5-rc.1's two manifests and no k5-beta-feed yet
# (hermetic: no real gh, no network).
mkdir -p "$tmp/gh-bin" "$tmp/gh-rel"
printf '{"version":"0.47.5-rc.1"}\n' > "$tmp/gh-rel/latest.json"
printf '{"version":"0.47.5-rc.1"}\n' > "$tmp/gh-rel/daemon-latest.json"
cat > "$tmp/gh-bin/gh" <<'EOF'
#!/usr/bin/env bash
echo "gh $*" >> "$GH_LOG"
case "$1 $2 $3" in
    "release download v0.47.5-rc.1")
        d=""; while [ $# -gt 0 ]; do [ "$1" = -D ] && d="$2"; shift; done
        mkdir -p "$d"; cp "$GH_REL"/latest.json "$GH_REL"/daemon-latest.json "$d/" ;;
    "release view k5-beta-feed") exit 1 ;;
    *) echo "gh stand-in: unexpected: $*" >&2; exit 2 ;;
esac
EOF
chmod +x "$tmp/gh-bin/gh"
rc=0; env -i PATH="$tmp/gh-bin:$PATH" HOME="$tmp/home" GH_LOG="$tmp/gh.log" GH_REL="$tmp/gh-rel" K2_BRAND_DIR=brand/k5 \
    bash "$ROOT/scripts/k5-feed.sh" beta 0.47.5-rc.1 --dry-run > "$tmp/f.out" 2>&1 || rc=$?
[ "$rc" = 0 ] && grep -q "\[dry\] would put v0.47.5-rc.1's own latest.json daemon-latest.json on k5-beta-feed" "$tmp/f.out" \
    && ! grep -q 'release upload\|release create' "$tmp/gh.log" \
    && pass "k5-feed.sh beta --dry-run accepts 0.47.5-rc.1 (the beta feed only; nothing uploaded)" || fail "k5-feed beta rc (exit $rc)" "$(cat "$tmp/f.out")"
rc=0; bash -c 'source "$1"; k2wm_build k5 0.47.5-rc.1 "$2"' _ "$ROOT/scripts/lib/web-manifest.sh" "$tmp/wm" > "$tmp/w.out" 2>&1 || rc=$?
[ "$rc" != 0 ] && grep -q "signs no web manifest" "$tmp/w.out" && [ ! -e "$tmp/wm" ] && pass "web-manifest.sh builds nothing for an rc" || fail "web manifest rc" "$(cat "$tmp/w.out")"

echo "== Linux packages: the release installs over the rc =="
# shellcheck source=packaging/arch/build-release-pkg.sh
source "$ROOT/packaging/arch/build-release-pkg.sh"
is "pkgver of 0.47.5-rc.1" "$(k2_arch_pkgver 0.47.5-rc.1)" 0.47.5rc1
is "pkgver of 0.47.5" "$(k2_arch_pkgver 0.47.5)" 0.47.5
is "arch resolve 0.47.5-rc.1 (argument)" "$(k2_arch_resolve_version "$ROOT" 0.47.5-rc.1 2>&1)" 0.47.5-rc.1
out="$(k2_arch_resolve_version "$ROOT" 0.47.5-beta.1 2>&1 || true)"
case "$out" in *"illegal characters"*) pass "arch resolve refuses 0.47.5-beta.1" ;; *) fail "arch resolve beta" "$out" ;; esac
grep -q 'sed -i "s/^pkgver=.*/pkgver=${pkgver}/" "$pkgbuild"' "$ROOT/packaging/arch/build-release-pkg.sh" \
    && bash "$ROOT/scripts/check-arch-pkgbuild.sh" > "$tmp/ck.out" 2>&1 && pass "check-arch-pkgbuild.sh still sees the pkgver rewrite" \
    || fail "check-arch-pkgbuild" "$(tail -5 "$tmp/ck.out")"
# A pacman/dpkg-style compare of the forms (the real tools aren't on a Mac):
# vercmp puts letters after a number below the end of the string; dpkg puts ~ below everything.
python3 -I - <<'PY' && pass "the forms sort below their release (vercmp's and dpkg's rules)" || fail "package version order"
import re, sys
def vercmp(a, b):  # pacman's rpmvercmp, enough for x.y.z[rcN]
    sa, sb = re.findall(r"[0-9]+|[A-Za-z]+", a), re.findall(r"[0-9]+|[A-Za-z]+", b)
    for x, y in zip(sa, sb):
        if x.isdigit() and y.isdigit():
            if int(x) != int(y): return -1 if int(x) < int(y) else 1
        elif x.isdigit() != y.isdigit():
            return 1 if x.isdigit() else -1
        elif x != y:
            return -1 if x < y else 1
    if len(sa) == len(sb): return 0
    rest = (sa if len(sa) > len(sb) else sb)[min(len(sa), len(sb))]
    longer_is_a = len(sa) > len(sb)
    older = not rest.isdigit()  # a trailing alpha part makes the longer one older
    return (-1 if older else 1) * (1 if longer_is_a else -1)
assert vercmp("0.47.5rc1", "0.47.5") < 0 and vercmp("0.47.5rc1", "0.47.5rc2") < 0 and vercmp("0.47.4", "0.47.5rc1") < 0
def dorder(c):
    return (0, "") if c == "" else ((-1, c) if c == "~" else ((1, c) if c.isalpha() else (2, c)))
def dcmp_part(a, b):  # dpkg's verrevcmp for the upstream part
    while a or b:
        na = re.match(r"[^0-9]*", a).group(); nb = re.match(r"[^0-9]*", b).group()
        a, b = a[len(na):], b[len(nb):]
        for i in range(max(len(na), len(nb))):
            ca, cb = (na[i] if i < len(na) else ""), (nb[i] if i < len(nb) else "")
            if dorder(ca) != dorder(cb): return -1 if dorder(ca) < dorder(cb) else 1
        da = re.match(r"[0-9]*", a).group(); db = re.match(r"[0-9]*", b).group()
        a, b = a[len(da):], b[len(db):]
        if int(da or 0) != int(db or 0): return -1 if int(da or 0) < int(db or 0) else 1
    return 0
assert dcmp_part("0.47.5~rc.1", "0.47.5") < 0 and dcmp_part("0.47.5~rc.1", "0.47.5~rc.2") < 0
assert dcmp_part("0.47.4", "0.47.5~rc.1") < 0
PY

echo "== deb-set-version.py: only the control Version changes =="
python3 -I - "$tmp/t.deb" <<'PY'
import gzip, io, sys, tarfile
def tar(files):
    b = io.BytesIO()
    with tarfile.open(fileobj=b, mode="w:", format=tarfile.GNU_FORMAT) as t:
        for name, data, mode in files:
            ti = tarfile.TarInfo(name); ti.size = len(data); ti.mode = mode; ti.mtime = 1700000000
            t.addfile(ti, io.BytesIO(data))
    return b.getvalue()
control = b"Package: k5\nVersion: 0.47.5-rc.1\nArchitecture: amd64\nProvides: k2\nDescription: x\n"
ctl = gzip.compress(tar([("./control", control, 0o644), ("./md5sums", b"d41d8cd98f00b204e9800998ecf8427e  usr/bin/k5\n", 0o644),
                        ("./postinst", b"#!/bin/sh\nexit 0\n", 0o755)]), mtime=0)
data = gzip.compress(tar([("./usr/bin/k5", b"\x7fELF fake", 0o755)]), mtime=0)
def member(name, body):
    h = ("%-16s%-12d%-6d%-6d%-8s%-10d" % (name, 1700000000, 0, 0, "100644", len(body))).encode() + b"`\n"
    return h + body + (b"\n" if len(body) % 2 else b"")
open(sys.argv[1], "wb").write(b"!<arch>\n" + member("debian-binary", b"2.0\n") + member("control.tar.gz", ctl) + member("data.tar.gz", data))
open(sys.argv[1] + ".data", "wb").write(data)
PY
python3 -I "$ROOT/scripts/lib/deb-set-version.py" "$tmp/t.deb" 0.47.5-rc.1 "0.47.5~rc.1" > "$tmp/d.out" 2>&1 || fail "deb-set-version" "$(cat "$tmp/d.out")"
python3 -I - "$tmp/t.deb" <<'PY' && pass "Version 0.47.5~rc.1; data.tar.gz byte for byte; md5sums, postinst (0755) kept" || fail "deb rewrite" "$(cat "$tmp/d.out")"
import gzip, io, sys, tarfile
d = open(sys.argv[1], "rb").read()
assert d.startswith(b"!<arch>\n")
i, m = 8, {}
while i < len(d):
    h = d[i:i + 60]; n = h[:16].decode().strip(); s = int(h[48:58]); m[n] = d[i + 60:i + 60 + s]; i += 60 + s + s % 2
assert list(m) == ["debian-binary", "control.tar.gz", "data.tar.gz"], list(m)
assert m["data.tar.gz"] == open(sys.argv[1] + ".data", "rb").read()
t = tarfile.open(fileobj=io.BytesIO(gzip.decompress(m["control.tar.gz"])))
ctl = t.extractfile("./control").read().decode()
assert "\nVersion: 0.47.5~rc.1\n" in ctl and "0.47.5-rc.1" not in ctl, ctl
assert t.getmember("./postinst").mode == 0o755 and t.extractfile("./md5sums").read().startswith(b"d41d8")
PY
rc=0; python3 -I "$ROOT/scripts/lib/deb-set-version.py" "$tmp/t.deb" 0.47.5-rc.1 "0.47.5~rc.1" > "$tmp/d.out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -q "no single 'Version: 0.47.5-rc.1' line" "$tmp/d.out" && pass "a deb without that Version is refused (nothing guessed)" || fail "deb refuse" "$(cat "$tmp/d.out")"
printf 'not a deb' > "$tmp/bad.deb"
rc=0; python3 -I "$ROOT/scripts/lib/deb-set-version.py" "$tmp/bad.deb" 1.0.0 1.0.1 > "$tmp/d.out" 2>&1 || rc=$?
[ "$rc" = 1 ] && pass "not a deb: refused" || fail "not a deb" "$(cat "$tmp/d.out")"
grep -q 'DEB_VERSION="${VERSION%%-\*}~${VERSION#\*-}"' "$ROOT/scripts/package-daemon-deb.sh" && grep -q '^Version: \$DEB_VERSION$' "$ROOT/scripts/package-daemon-deb.sh" \
    && pass "package-daemon-deb.sh writes the daemon deb's Version in the same form" || fail "daemon deb Version"
VERSION=0.47.5-rc.1; is "…which for 0.47.5-rc.1 is" "${VERSION%%-*}~${VERSION#*-}" "0.47.5~rc.1"

echo "== the install scripts' version compares =="
fn() { # <file> <function name>: the function's text
    python3 -I - "$1" "$2" <<'PY'
import re, sys
s = open(sys.argv[1]).read()
m = re.search(r"(?ms)^%s\(\) \{\n.*?^\}\n" % re.escape(sys.argv[2]), s)
print(m.group(0) if m else "false")
PY
}
fn "$ROOT/scripts/install-daemon.sh" version_lt > "$tmp/vl.sh"
fn "$ROOT/scripts/install-root-helper.sh" ver_lt > "$tmp/rl.sh"
lt_cases=(
    "0.47.4 0.47.5-rc.1 0" "0.47.5-rc.1 0.47.5-rc.2 0" "0.47.5-rc.2 0.47.5-rc.10 0" "0.47.5-rc.1 0.47.5 0"
    "0.47.5 0.47.5-rc.1 1" "0.47.5-rc.2 0.47.5-rc.1 1" "0.47.5-rc.1 0.47.5-rc.1 1" "0.47.5 0.47.5 1" "0.46.9 0.46.10 0" "0.47.5-rc.1 0.47.4 1"
)
for c in "${lt_cases[@]}"; do
    set -- $c
    rc=0; bash -c 'source "$1"; version_lt "$2" "$3"' _ "$tmp/vl.sh" "$1" "$2" || rc=$?
    is "install-daemon.sh version_lt $1 $2" "$rc" "$3"
    rc=0; bash -c 'source "$1"; ver_lt "$2" "$3"' _ "$tmp/rl.sh" "$1" "$2" || rc=$?
    is "install-root-helper.sh ver_lt $1 $2" "$rc" "$3"
done
rc=0; bash -c 'source "$1"; version_lt 0.47.5-beta.1 0.46.6' _ "$tmp/vl.sh" || rc=$?
is "install-daemon.sh: another pre-release still counts as older (refused)" "$rc" 0

echo
echo "rc-version.sh: $pass passed, $fail failed"
[ "$fail" -eq 0 ]

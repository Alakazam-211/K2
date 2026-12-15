#!/usr/bin/env bash
# Tests for scripts/brand.sh lint (scripts/brand/lint.py): the table of
# names and their answers (tests/garden/brand-lint-names.tsv), the brands
# this repo holds, a scratch brand's command, aliases, id and product, the
# sign-off for a soft collision, the live host and package checks against
# a stand-in PATH and local index files, the table of the other fields'
# shapes (tests/garden/brand-lint-fields.tsv), the fields a brand that isn't
# ours must set itself, and --hosted. Offline: no network, no CLI, no cargo.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
B="$HERE/scripts/brand.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }
lint() { rc=0; out="$(bash "$B" lint "$@" 2>&1)" || rc=$?; }

# ── the table ──────────────────────────────────────────────────────────
rows=0
while IFS=$'\t' read -r name product want; do
    case "$name" in ''|'#'*|command) continue ;; esac
    if [ "$product" = - ]; then
        got="$(bash "$B" lint --name "$name" 2>/dev/null || true)"
    else
        got="$(bash "$B" lint --name "$name" --product "$product" 2>/dev/null || true)"
    fi
    [ "$got" = "$(printf '%s\t%s' "$name" "$want")" ] || die "the table: $name / $product: want $want, got ${got#*	}"
    rows=$((rows + 1))
done < "$HERE/tests/garden/brand-lint-names.tsv"
[ "$rows" -ge 45 ] || die "the table has only $rows rows"; ok
lint --name q7; [ "$rc" = 0 ] || die "an ok name exits 0: $out"; ok
lint --name cd; [ "$rc" = 1 ] && [[ "$out" == *"hard: posix"* ]] || die "a hard name exits 1 and says why: $out"; ok

# ── the brands we hold ─────────────────────────────────────────────────
for b in k2 k5 xy; do
    lint "$HERE/brand/$b"
    [ "$rc" = 0 ] || die "brand/$b: $out"; ok
done
case "$out" in *"brand lint: xy: command xy, product 'Globex Desk': ok"*) ok ;; *) die "brand/xy: $out" ;; esac
# install.takeover (PRD bridge 18, T24): brand/k5 spells it on; no other
# brand we hold turns it on (left out, it is off).
python3 - "$HERE/brand" <<'PY' || die "install.takeover: on in brand/k5 only"
import os, sys, tomllib
top = sys.argv[1]
for d in sorted(os.listdir(top)):
    f = os.path.join(top, d, "brand.toml")
    if not os.path.isfile(f):
        continue
    with open(f, "rb") as fh:
        on = tomllib.load(fh).get("install", {}).get("takeover", False)
    if on is not (d == "k5"):
        sys.exit(f"brand/{d}: install.takeover is {on}")
PY
ok

# The text rule reads a string escape in our text (JSON goldens, the catalog,
# printf strings) as a separator: "\n2. step" is the step "2.", not the word
# n2, and "\t2" is not t2; a real word is still found, after an escape too.
python3 - "$HERE/scripts/brand/lint.py" <<'PY' || die "the text rule and string escapes"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("lint", sys.argv[1])
lint = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint)
cases = [
    ("n2", r'"text": "SETUP\n2. CONNECT USERS\n3. done"', False),
    ("n2", r"printf 'one\n2. two\n'", False),
    ("n2", r'"a\\n2. b"', False),
    ("n2", "run n2 now", True),
    ("n2", r'"say\nn2 now"', True),
    ("n2", r'"\"n2\" is a word"', True),
    ("t2", r'"col\t2\tcol"', False),
    ("t2", "then t2 runs", True),
    ("t2", r'"a\tt2 b"', True),
    ("u0", r'"\u0041"', False),
]
bad = [(w, line, want) for w, line, want in cases if lint.stands_in(lint.word_rx(w, True), line) != want]
for w, line, want in bad:
    print(f"{w} in {line!r}: want {want}", file=sys.stderr)
sys.exit(1 if bad else 0)
PY
ok
lint --name n2; [ "$rc" = 0 ] || die "n2 (only escaped newlines before numbered steps in our text): $out"; ok

# ── a scratch brand ───────────────────────────────────────────────────
bare() { # bare <folder> <id> <command> <product> [<alias>...]: its names only
    local d="$T/$1" id="$2" cli="$3" product="$4"; shift 4
    mkdir -p "$d"
    local aliases=""
    for a in "$@"; do aliases="$aliases{ name = \"$a\", mode = \"notice\" }, "; done
    printf 'id = "%s"\nschema = 1\n\n[names]\nproduct = "%s"\n\n[cli]\nname = "%s"\naliases = [%s]\n' "$id" "$product" "$cli" "$aliases" > "$d/brand.toml"
}
# The fields a scratch brand (never ours) must set itself, neutral values:
# SETS_ITS_OWN and SETS_ON_PURPOSE in scripts/brand/lint.py.
OWN_NAMES='company = "Initech"
login = "Initech Account"'
OWN_TABLES='
[zones]
label = "box.q8.example.invalid"
app = "app.q8.example.invalid"
nameservers = ["ns1.example.invalid", "ns2.example.invalid"]
edge_keys = [{ kid = "q8-edge-app-test", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]

[control]
relay = "relay.example.invalid"
relay_list = "https://relay-list.example.invalid"
connect = "https://connect.example.invalid"
cert = "https://cert.example.invalid"
push = "https://push.example.invalid"
web_api = "https://web-api.example.invalid"

[feeds]
daemon = "https://updates.example.invalid/q8/daemon-latest.json"
downloads = "https://updates.example.invalid/q8/download"
app_updates = ""

[package]
bundle_id = "invalid.example.q8.app"
update_feed = "https://updates.example.invalid/q8/latest.json"

[machine]
home = ".q8"

[update]
keys = [{ role = "primary", key_id = "25B77D84DA3C24B8", pubkey = "RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m" }]

[links]
site = "https://q8.example.invalid"
support_email = "help@q8.example.invalid"
contact_email = "hello@q8.example.invalid"
repo = "https://q8.example.invalid/source"
dashboard = ""
feedback = ""

[mail]
postal = false

[phone]
bundle_id = "invalid.example.q8"
team_id = "ABCDE12345"
push_topic = "invalid.example.q8"
'
REQUIRED_OWN="package.bundle_id machine.home names.company names.login zones.label zones.app zones.edge_keys links.site links.support_email links.contact_email links.repo links.dashboard links.feedback feeds.daemon feeds.downloads package.update_feed update.keys"
REQUIRED_SET="mail.postal phone.bundle_id phone.team_id phone.push_topic zones.nameservers feeds.app_updates control.connect"
REQUIRED_N=24
brand() { # brand <folder> <id> <command> <product> [<alias>...]: names and the fields above
    bare "$@"
    local f="$T/$1/brand.toml"
    { sed -n '1,/^\[names\]$/p' "$f"; printf '%s\n' "$OWN_NAMES"; sed '1,/^\[names\]$/d' "$f"; printf '%s' "$OWN_TABLES"; } > "$f.new"
    mv "$f.new" "$f"
}
# set_field <file> <table> <key> <TOML value, or - to take the line out>:
# in the table when the file has it, else in a new table at the end.
set_field() {
    python3 -c '
import sys
path, table, key, value = sys.argv[1:]
lines = open(path, encoding="utf-8").read().split("\n")
head = f"[{table}]"
if head in lines:
    at = lines.index(head)
    end = next((i for i in range(at + 1, len(lines)) if lines[i].startswith("[")), len(lines))
    body = [l for l in lines[at + 1:end] if not l.startswith(f"{key} = ")]
    if value != "-":
        body.insert(0, f"{key} = {value}")
    lines = lines[:at + 1] + body + lines[end:]
elif value != "-":
    lines += ["", head, f"{key} = {value}", ""]
open(path, "w", encoding="utf-8").write("\n".join(lines))
' "$@"
}
# drop_table <file> <table>: the whole [table] taken out.
drop_table() {
    python3 -c '
import sys
path, table = sys.argv[1:]
lines = open(path, encoding="utf-8").read().split("\n")
at = lines.index(f"[{table}]")
end = next((i for i in range(at + 1, len(lines)) if lines[i].startswith("[")), len(lines))
open(path, "w", encoding="utf-8").write("\n".join(lines[:at] + lines[end:]))
' "$@"
}
brand good q8 q8 "Initech Hub"
lint "$T/good"; [ "$rc" = 0 ] || die "a good scratch brand: $out"; ok
# The command and the product are checked each on its own rules.
brand mixed q8 cd "K5 Desk"
lint "$T/mixed"
[ "$rc" = 1 ] && [[ "$out" == *"command cd: hard"* ]] && [[ "$out" == *"product K5 Desk: ours"* ]] || die "command and product: $out"; ok
# An alias: no alias of ours, and none another brand holds.
brand alias q8 q8 "Initech Hub" k5 xy
lint "$T/alias"
[ "$rc" = 1 ] && [[ "$out" == *"alias k5: ours"* ]] && [[ "$out" == *"alias xy: unique: brand xy has it as its command"* ]] || die "aliases: $out"; ok
# An id another brand holds, an id that is not a name's shape.
brand ids xy q8 "Initech Hub"
lint "$T/ids"; [ "$rc" = 1 ] && [[ "$out" == *"id xy: unique"* ]] || die "a held id: $out"; ok
brand ids2 Q-8 q8 "Initech Hub"
lint "$T/ids2"; [ "$rc" = 1 ] && [[ "$out" == *"id Q-8: shape"* ]] || die "an id's shape: $out"; ok
# A brand named k2 outside brand/ is not ours.
brand fake k2 k2 "K2"
lint "$T/fake"; [ "$rc" = 1 ] && [[ "$out" == *"command k2: ours"* ]] && [[ "$out" == *"product K2: ours"* ]] || die "a k2 brand outside brand/: $out"; ok
# Another brand's product, in any case.
brand prod q8 q8 "globex desk"
lint "$T/prod"; [ "$rc" = 1 ] && [[ "$out" == *"product globex desk: unique: brand xy has it as its product"* ]] || die "a held product: $out"; ok

# ── a soft collision and its sign-off ─────────────────────────────────
brand soft zf zf "Initech Hub"
lint "$T/soft"; [ "$rc" = 1 ] && [[ "$out" == *"command zf: soft: homebrew"* ]] || die "a soft name: $out"; ok
printf '[[ok]]\nname = "zf"\nk2 = "K2, a message id"\nsteward = "the Steward, a message id"\nwhy = "a little-used formula"\n' > "$T/soft/collision-ok.toml"
lint "$T/soft"; [ "$rc" = 0 ] || die "a signed-off soft name: $out"; ok
printf '[[ok]]\nname = "zf"\nk2 = "K2, a message id"\nwhy = "only one sign-off"\n' > "$T/soft/collision-ok.toml"
lint "$T/soft"; [ "$rc" = 1 ] && [[ "$out" == *"needs name, k2, steward and why"* ]] || die "one sign-off is not enough: $out"; ok
brand hard cd cd "Initech Hub"
printf '[[ok]]\nname = "cd"\nk2 = "x"\nsteward = "y"\nwhy = "z"\n' > "$T/hard/collision-ok.toml"
lint "$T/hard"; [ "$rc" = 1 ] && [[ "$out" == *"command cd: hard"* ]] || die "a hard name can't be signed off: $out"; ok

# ── --live, against a stand-in host and local indexes ─────────────────
mkdir -p "$T/bin"
ln -s "$(command -v bash)" "$T/bin/bash"
if command -v zsh >/dev/null; then ln -s "$(command -v zsh)" "$T/bin/zsh"; fi
printf '#!/bin/sh\nexit 0\n' > "$T/bin/zk"; chmod +x "$T/bin/zk"
printf '[{"name": "abc", "aliases": [], "oldnames": []}, {"name": "qq9", "aliases": ["qq8"], "oldnames": ["qq5"], "executables": ["qq4"]}]' > "$T/brew.json"
printf 'usr/bin/qq7    utils/qq\nusr/share/doc/q9/README    doc/q9\nusr/lib/qq6/bin/qq6 x/y\n' | gzip > "$T/contents.gz"
live() {
    rc=0
    out="$(PATH="$T/bin" BRAND_LINT_BREW_JSON="file://$T/brew.json" \
        BRAND_LINT_DEBIAN_CONTENTS="file://$T/contents.gz" "$(command -v python3)" "$HERE/scripts/brand/lint.py" "$1" --live 2>&1)" || rc=$?
}
brand l-host q8 zk "Initech Hub"
live "$T/l-host"; [ "$rc" = 1 ] && [[ "$out" == *"command zk: host: bash finds it: $T/bin/zk"* ]] || die "a name on the host's PATH: $out"; ok
for n in qq9 qq8 qq5 qq4 qq7; do
    brand "l-$n" q8 "$n" "Initech Hub"
    live "$T/l-$n"; [ "$rc" = 1 ] && [[ "$out" == *"command $n: package:"* ]] || die "a package name $n: $out"; ok
done
brand l-free q8 qq6 "Initech Hub"
live "$T/l-free"; [ "$rc" = 0 ] && [[ "$out" == *"ok (the written lists, the host and the package indexes)"* ]] || die "a free name, live: $out"; ok
printf '[[ok]]\nname = "qq9"\nk2 = "x"\nsteward = "y"\nwhy = "z"\n' > "$T/l-qq9/collision-ok.toml"
live "$T/l-qq9"; [ "$rc" = 0 ] || die "a signed-off package name: $out"; ok
# A source that can't be read fails: a name is never free unchecked.
rc=0
out="$(PATH="$T/bin" BRAND_LINT_BREW_JSON="file://$T/nope.json" "$(command -v python3)" "$HERE/scripts/brand/lint.py" "$T/l-free" --live 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"the package check did not run"* ]] || die "an index that can't be read: $out"; ok
# Ours get no live checks (our own install may be on the host).
live "$HERE/brand/k2"; [ "$rc" = 0 ] || die "brand/k2 --live: $out"; ok

# ── the other fields: the shapes table ───────────────────────────────
rows=0
while IFS=$'\t' read -r field value want; do
    case "$field" in ''|'#'*|field) continue ;; esac
    rows=$((rows + 1))
    table="${field%%.*}"
    brand "f$rows" q8 q8 "Initech Hub"
    # Into the table when the scratch brand has it (it sets the fields a
    # brand that isn't ours must, [control] whole among them), else a new
    # table.
    set_field "$T/f$rows/brand.toml" "$table" "${field#*.}" "$value"
    lint "$T/f$rows"
    if [ "$want" = ok ]; then
        [ "$rc" = 0 ] || die "the fields table: $field = $value: want ok, got: $out"
    else
        [ "$rc" = 1 ] && [[ "$out" == *"field $table"*": $want: "* ]] \
            || die "the fields table: $field = $value: want $want, got: $out"
    fi
done < "$HERE/tests/garden/brand-lint-fields.tsv"
[ "$rows" -ge 60 ] || die "the fields table has only $rows rows"; ok
# The takeover refusal says why, in crates/k2-brand's words.
brand tk q8 q8 "Initech Hub"
set_field "$T/tk/brand.toml" install takeover true
lint "$T/tk"
want_tk="$(python3 -c 'import re,sys; print(re.search(r"const TAKEOVER_REFUSED: &str = \"([^\"]+)\";", open(sys.argv[1]).read()).group(1))' "$HERE/crates/k2-brand/src/brand_file_takeover.rs")"
[ "$rc" = 1 ] && [[ "$out" == *"field install.takeover: takeover: $want_tk"* ]] || die "takeover on in a partner brand: $out"; ok
# With the takeover on, the home is .k2 (the name the move leaves as a
# link): brand/k5's own file with another home is refused, in
# crates/k2-brand's words; as it is, it passes.
python3 - "$HERE/scripts/brand/lint.py" "$HERE/brand/k5/brand.toml" "$HERE/brand/k2/brand.toml" "$HERE/crates/k2-brand/src/brand_file_takeover.rs" <<'PY' || die "takeover home: brand/k5 with another home"
import importlib.util, re, sys, tomllib
spec = importlib.util.spec_from_file_location("lint", sys.argv[1])
lint = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint)
k5 = tomllib.load(open(sys.argv[2], "rb"))
k2 = tomllib.load(open(sys.argv[3], "rb"))
want = re.search(r'const TAKEOVER_HOME_REFUSED: &str = "((?:[^"\\]|\\.)+)";', open(sys.argv[4]).read()).group(1).replace('\\"', '"')
assert lint.TAKEOVER_HOME_REFUSED == want, (lint.TAKEOVER_HOME_REFUSED, want)
rules = lambda doc: [f for f in lint.field_findings(doc, True, False, k2) if f[1] == "takeover"]
assert rules(k5) == [], rules(k5)
for other in (".k5", ".k5-home"):
    k5["machine"]["home"] = other
    assert rules(k5) == [("machine.home", "takeover", want)], (other, rules(k5))
del k5["machine"]["home"]
assert rules(k5) == [], "left out, the home is brand/k2's .k2"
PY
ok

# ── the logo and the tab icons: [look] mark and favicons ─────────────
# icon <folder> <file> <kind> [<size> [<pad>]]: a file the lint reads as
# kind (png: signature and IHDR of size, padded; ico: a header; svg: text).
icon() {
    python3 - "$@" <<'PY'
import struct, sys
path, kind = sys.argv[1], sys.argv[2]
size = int(sys.argv[3]) if len(sys.argv) > 3 else 16
pad = int(sys.argv[4]) if len(sys.argv) > 4 else 0
if kind == "png":
    data = b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR" + struct.pack(">II", size, size) + b"\0" * (9 + pad)
elif kind == "ico":
    data = bytes([0, 0, 1, 0, 1, 0]) + b"\0" * 16
else:
    data = b'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32"/></svg>\n' + b" " * pad
open(path, "wb").write(data)
PY
}
icons() { # icons <folder>: a brand with a good mark and favicons
    brand "$1" q8 q8 "Initech Hub"
    local d="$T/$1"
    mkdir -p "$d/icons/favicons"
    icon "$d/icons/mark.svg" svg
    icon "$d/icons/favicons/favicon.ico" ico
    for s in 16 32; do icon "$d/icons/favicons/favicon-$s.png" png "$s"; done
    icon "$d/icons/favicons/apple-touch-icon.png" png 180
    for s in 192 512; do icon "$d/icons/favicons/icon-$s.png" png "$s"; done
    set_field "$d/brand.toml" look mark '"icons/mark.svg"'
    set_field "$d/brand.toml" look favicons '"icons/favicons"'
    # brand-values reads [package] whole.
    set_field "$d/brand.toml" package desktop_id '"q8"'
    set_field "$d/brand.toml" package gui_binary '"q8-gui"'
}
icons i-good
lint "$T/i-good"; [ "$rc" = 0 ] || die "a good mark and favicons: $out"; ok
icon "$T/i-good/icons/favicons/favicon.svg" svg
lint "$T/i-good"; [ "$rc" = 0 ] || die "favicons with the optional favicon.svg: $out"; ok
icons i-png; icon "$T/i-png/icons/mark.png" png 64; set_field "$T/i-png/brand.toml" look mark '"icons/mark.png"'
lint "$T/i-png"; [ "$rc" = 0 ] || die "a PNG mark: $out"; ok
icons i-gone; rm "$T/i-gone/icons/mark.svg"
lint "$T/i-gone"; [ "$rc" = 1 ] && [[ "$out" == *"look.mark: file: 'icons/mark.svg' is not a file in the brand folder"* ]] || die "a missing mark: $out"; ok
icons i-big; icon "$T/i-big/icons/mark.svg" svg 16 65536
lint "$T/i-big"; [ "$rc" = 1 ] && [[ "$out" == *"look.mark: file: 'icons/mark.svg' is "*" bytes, more than 65536"* ]] || die "an oversized mark: $out"; ok
icons i-script; printf '<svg><script>alert(1)</script></svg>' > "$T/i-script/icons/mark.svg"
lint "$T/i-script"; [ "$rc" = 1 ] && [[ "$out" == *"look.mark: file: 'icons/mark.svg' holds a <script>"* ]] || die "a mark with a script: $out"; ok
icons i-link; printf '<svg><image href="https://x.example/a.png"/></svg>' > "$T/i-link/icons/mark.svg"
lint "$T/i-link"; [ "$rc" = 1 ] && [[ "$out" == *"holds a link out of itself"* ]] || die "a mark that links out: $out"; ok
icons i-fake; printf '<svg/>' > "$T/i-fake/icons/mark.png"; set_field "$T/i-fake/brand.toml" look mark '"icons/mark.png"'
lint "$T/i-fake"; [ "$rc" = 1 ] && [[ "$out" == *"'icons/mark.png' is not a PNG"* ]] || die "a .png that is not one: $out"; ok
icons i-nofav; rm "$T/i-nofav/icons/favicons/apple-touch-icon.png"
lint "$T/i-nofav"; [ "$rc" = 1 ] && [[ "$out" == *"look.favicons: file: 'icons/favicons' has no apple-touch-icon.png"* ]] || die "a favicon missing: $out"; ok
icons i-size; icon "$T/i-size/icons/favicons/favicon-32.png" png 31
lint "$T/i-size"; [ "$rc" = 1 ] && [[ "$out" == *"icons/favicons/favicon-32.png is 31x31, not 32x32"* ]] || die "a favicon of the wrong size: $out"; ok
icons i-favbig; icon "$T/i-favbig/icons/favicons/icon-512.png" png 512 131072
lint "$T/i-favbig"; [ "$rc" = 1 ] && [[ "$out" == *"icons/favicons/icon-512.png is "*" bytes, more than 131072"* ]] || die "an oversized favicon: $out"; ok
icons i-extra; printf 'x' > "$T/i-extra/icons/favicons/notes.txt"
lint "$T/i-extra"; [ "$rc" = 1 ] && [[ "$out" == *"holds notes.txt, which it does not know"* ]] || die "a file the favicons folder does not know: $out"; ok
icons i-ico; icon "$T/i-ico/icons/favicons/favicon.ico" png 32
lint "$T/i-ico"; [ "$rc" = 1 ] && [[ "$out" == *"favicon.ico is not an ICO file"* ]] || die "an .ico that is not one: $out"; ok
# The renderer's reader takes and refuses the same files.
node "$HERE/scripts/brand-values.mjs" renderer --print --brand "$T/i-good" | grep -q "^export const BRAND_MARK: string | null = 'data:image/svg+xml;base64," \
    || die "brand-values reads the good mark"; ok
rc=0; out="$(node "$HERE/scripts/brand-values.mjs" renderer --print --brand "$T/i-big" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" == *"more than 65536"* ]] || die "brand-values refuses the oversized mark: $out"; ok

# ── the anon key's role: made-up tokens, built here (no real key) ─────
tok() {
    python3 -c 'import base64, sys
e = lambda b: base64.urlsafe_b64encode(b).rstrip(b"=").decode()
print(e(b"{\"alg\":\"HS256\",\"typ\":\"JWT\"}") + "." + e(sys.argv[1].encode()) + "." + e(b"made-up-signature"))' "$1"
}
n=0
for c in 'service_role|{"iss":"example","role":"service_role","iat":1}|anonrole' \
    'authenticated|{"role":"authenticated"}|anonrole' 'no role|{"iss":"example","iat":1}|anonrole' \
    'not JSON|role=anon|anonrole' 'nested|{"app":{"role":"anon"}}|anonrole' \
    'a duplicate role, anon first|{"role":"anon","role":"service_role"}|anonrole' \
    'a duplicate role, anon last|{"role":"service_role","role":"anon"}|anonrole' \
    'a key twice in a nested object|{"role":"anon","app":{"a":1,"a":2}}|anonrole' \
    'a role name written with \u|{"role":"anon","r\u006fle":"service_role"}|anonrole' \
    'anon|{"iss":"example","role":"anon","iat":1}|ok'; do
    IFS='|' read -r what payload want <<< "$c"
    n=$((n + 1))
    brand "role$n" q8 q8 "Initech Hub"
    set_field "$T/role$n/brand.toml" control account_db_anon_key "\"$(tok "$payload")\""
    lint "$T/role$n"
    if [ "$want" = ok ]; then
        [ "$rc" = 0 ] || die "the anon key's role, $what: want ok, got: $out"
    else
        [ "$rc" = 1 ] && [[ "$out" == *"field control.account_db_anon_key: anonrole: this is not an anon key; never put a service_role key in a brand file"* ]] \
            || die "the anon key's role, $what: want anonrole, got: $out"
    fi
    ok
done
# Both readers take brand/k2's real key: the lint's role check (above, brand/k2
# lints clean) and here directly, as crates/k2-brand's an_anon_key_must_carry
# _the_anon_role does for the reader.
python3 - "$HERE/scripts/brand/lint.py" "$HERE/brand/k2" <<'PY' || die "the lint's role check refuses brand/k2's real key"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("lint", sys.argv[1])
lint = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint)
key = lint.read_doc(sys.argv[2])["control"]["account_db_anon_key"]
sys.exit(0 if lint.has_anon_role(key) else 1)
PY
ok
# A finding names the field and says what shape it wants.
brand f-why q8 q8 "Initech Hub"
set_field "$T/f-why/brand.toml" links site '"http://example.invalid"'
lint "$T/f-why"
[[ "$out" == *"brand lint: q8: field links.site: shape: must be an https URL"* ]] || die "a shape finding's line: $out"; ok
# A root-helper key is refused with the reason, and only once.
brand f-rh q8 q8 "Initech Hub"
printf '\n[root_helper]\nkeys = []\n' >> "$T/f-rh/brand.toml"
lint "$T/f-rh"
[ "$rc" = 1 ] && [[ "$out" == *"field root_helper: roothelper: the root helper runs as root and is signed only by K5's release keys; partner builds ship ours (a new owner decision is needed if a partner runs its own servers)"* ]] \
    && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "a root-helper table: $out"; ok

# ── --hosted: what a hosted box of a brand needs ──────────────────────
lint "$HERE/brand/xy" --hosted
[ "$rc" = 0 ] && [[ "$out" == *"ok (the written lists, the hosted fields)"* ]] || die "brand/xy --hosted: $out"; ok
# The template is whole but for its test-only update key and edge key:
# --hosted (a release's lint) refuses those two and nothing else.
lint "$HERE/templates/distributor/brand" --hosted
[ "$rc" = 1 ] && [[ "$out" == *"field update.keys: testkey: holds the distributor template's test-only key"* ]] \
    && [[ "$out" == *"field zones.edge_keys: testkey: holds the distributor template's test-only edge key globex-edge-app-test"* ]] \
    && [[ "$out" == *"REFUSED (2 finding(s))"* ]] || die "the template --hosted: $out"; ok
lint "$HERE/templates/distributor/brand"; [ "$rc" = 0 ] || die "the template without --hosted: $out"; ok
# With keys of its own it passes; the same key by its line alone is still refused.
cp -R "$HERE/templates/distributor/brand" "$T/h-own"
tkey="$(sed -n 's/.*key_id = "\([0-9A-F]*\)", pubkey = "\([^"]*\)".*/\1 \2/p' "$HERE/templates/distributor/brand/brand.toml")"
[ -n "$tkey" ] || die "the template has no update key line"
own_id=25B77D84DA3C24B8 own_line=RWS4JDzahH23JaLG/sJZ6ECPc58g2hi5jkdAVvOH/XPJXUPnFf/6A99m
sed -i.bak -e "s#key_id = \"${tkey%% *}\", pubkey = \"${tkey#* }\"#key_id = \"$own_id\", pubkey = \"$own_line\"#" "$T/h-own/brand.toml" && rm -f "$T/h-own/brand.toml.bak"
set_field "$T/h-own/brand.toml" zones edge_keys '[{ kid = "h-own-edge", pubkey = "Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=" }]'
lint "$T/h-own" --hosted
[ "$rc" = 0 ] && [[ "$out" == *"ok (the written lists, the hosted fields)"* ]] || die "the template with its own key --hosted: $out"; ok
# A partner's daemon and k5 carry no shell CLI: --hosted refuses
# cli.no_bash = false for a brand that is not ours, and nothing else; the
# plain lint and our own brands (which spell false) pass.
cp -R "$T/h-own" "$T/h-bash"
sed -i.bak 's#^no_bash = true$#no_bash = false#' "$T/h-bash/brand.toml" && rm -f "$T/h-bash/brand.toml.bak"
grep -qx 'no_bash = false' "$T/h-bash/brand.toml" || die "the template has no no_bash = true line to flip"
lint "$T/h-bash" --hosted
[ "$rc" = 1 ] && [[ "$out" == *"field cli.no_bash: shell: must not be false: a partner's daemon and k5 carry and run no shell CLI"* ]] \
    && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "no_bash = false --hosted: $out"; ok
lint "$T/h-bash"; [ "$rc" = 0 ] || die "no_bash = false without --hosted: $out"; ok
lint "$HERE/brand/k5" --hosted
[ "$rc" = 0 ] || die "brand/k5 (no_bash = false, ours) --hosted: $out"; ok
cp -R "$T/h-own" "$T/h-bashword"
sed -i.bak 's#^no_bash = true$#no_bash = "yes"#' "$T/h-bashword/brand.toml" && rm -f "$T/h-bashword/brand.toml.bak"
lint "$T/h-bashword"
[ "$rc" = 1 ] && [[ "$out" == *"field cli.no_bash: shape:"* ]] || die "no_bash = \"yes\": $out"; ok
# Ours are never a partner's box: --hosted checks their shapes only.
lint "$HERE/brand/k2" --hosted
[ "$rc" = 0 ] && [[ "$out" == *"ok (the written lists)"* ]] || die "brand/k2 --hosted: $out"; ok
# A brand with only its names lacks every field a brand that isn't ours
# must set, each named once; --hosted adds the rest a hosted box needs.
bare h-bare q8 q8 "Initech Hub"
lint "$T/h-bare"
[ "$rc" = 1 ] || die "a bare brand: $out"
for f in $REQUIRED_OWN; do
    [[ "$out" == *"field $f: required: is missing: a brand that isn't ours sets its own (the default brand's would show ours)"* ]] \
        || die "a bare brand names $f: $out"
done
for f in $REQUIRED_SET; do
    [[ "$out" == *"field $f: required: is missing: a brand that isn't ours sets it on purpose (the default brand's is ours)"* ]] \
        || die "a bare brand names $f: $out"
done
[ "$(printf '%s\n' "$out" | grep -c ': required: ')" = "$REQUIRED_N" ] || die "a bare brand: $REQUIRED_N fields: $out"
[[ "$out" != *": hosted: "* ]] || die "without --hosted the hosted fields are not asked for: $out"; ok
lint "$T/h-bare" --hosted
[ "$rc" = 1 ] || die "a bare brand --hosted: $out"
for f in look.icons links.support_url links.terms links.privacy; do
    [[ "$out" == *"field $f: hosted: a hosted box needs it set"* ]] || die "a bare brand --hosted names $f: $out"
done
[ "$(printf '%s\n' "$out" | grep -c ': hosted: ')" = 4 ] || die "a bare brand --hosted: 4 more fields: $out"
[ "$(printf '%s\n' "$out" | grep -c ': required: ')" = "$REQUIRED_N" ] || die "a bare brand --hosted: each required field once: $out"; ok
# System mail has no fleet-wide sender: left out, it is noreply@{server}.
[[ "$out" != *"mail.system_from"* ]] || die "mail.system_from is not asked of a hosted brand: $out"; ok
# A link that may not be none, and a value that is the default brand's own.
cp -R "$HERE/templates/distributor/brand" "$T/h-terms"
sed -i.bak 's#^terms = .*#terms = ""#' "$T/h-terms/brand.toml" && rm -f "$T/h-terms/brand.toml.bak"
lint "$T/h-terms" --hosted
[ "$rc" = 1 ] && [[ "$out" == *"field links.terms: hosted: a hosted box needs a link here"* ]] || die "an empty terms link: $out"; ok
cp -R "$HERE/templates/distributor/brand" "$T/h-ours"
site="$(sed -n 's/^site = //p' "$HERE/brand/k2/brand.toml")"
mail="$(sed -n 's/^support_email = //p' "$HERE/brand/k2/brand.toml")"
[ -n "$site" ] && [ -n "$mail" ] || die "brand/k2 has no links.site or links.support_email"
sed -i.bak -e "s#^site = .*#site = $site#" -e "s#^support_email = .*#support_email = $mail#" "$T/h-ours/brand.toml" && rm -f "$T/h-ours/brand.toml.bak"
lint "$T/h-ours" --hosted
[ "$rc" = 1 ] && [[ "$out" == *"field links.site: ours: is the default brand's own value"* ]] \
    && [[ "$out" == *"field links.support_email: ours:"* ]] || die "the default brand's own values: $out"; ok
lint "$T/h-ours"
[ "$rc" = 1 ] && [[ "$out" == *"field links.site: ours: is the default brand's own value $site: a brand that isn't ours sets its own"* ]] \
    && [[ "$out" == *"field links.support_email: ours: is the default brand's own value $mail"* ]] \
    || die "the default brand's site and support address are refused without --hosted too: $out"; ok

# ── a brand that isn't ours sets the fields that name us ──────────────
# Each one left out is refused, naming it; so is each one set to the
# default brand's own value. The same lists and words as crates/k2-brand.
i=0
for f in $REQUIRED_OWN $REQUIRED_SET; do
    i=$((i + 1))
    brand "n-miss-$i" q8 q8 "Initech Hub"
    if [ "$f" = control.connect ]; then
        # [control] is all six or none: connect goes with its table.
        drop_table "$T/n-miss-$i/brand.toml" control
    else
        set_field "$T/n-miss-$i/brand.toml" "${f%%.*}" "${f#*.}" -
    fi
    lint "$T/n-miss-$i"
    [ "$rc" = 1 ] && [[ "$out" == *"field $f: required: is missing: a brand that isn't ours"* ]] \
        && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "a brand that leaves out $f: $out"
done
ok
k2val() { # k2val <table.key>: brand/k2's value, as TOML (a string or true/false)
    python3 -c '
import json, sys, tomllib
t, k = sys.argv[2].split(".")
v = tomllib.load(open(sys.argv[1], "rb"))[t][k]
print(json.dumps(v) if isinstance(v, (str, bool)) else "")
' "$HERE/brand/k2/brand.toml" "$1"
}
i=0
for f in $REQUIRED_OWN; do
    case "$f" in update.keys|zones.edge_keys) continue ;; esac # lists: below
    i=$((i + 1))
    v="$(k2val "$f")"
    [ -n "$v" ] && [ "$v" != '""' ] || die "brand/k2 has no value of ours for $f"
    brand "n-ours-$i" q8 q8 "Initech Hub"
    set_field "$T/n-ours-$i/brand.toml" "${f%%.*}" "${f#*.}" "$v"
    lint "$T/n-ours-$i"
    # Our bundle id with a home of its own also shares our ids (machine).
    n=1; [ "$f" = package.bundle_id ] && n=2
    # Our app zone is named first by the password rule.
    want="field $f: ours: is the default brand's own value $v: a brand that isn't ours sets its own"
    [ "$f" = zones.app ] && want="field $f: password: is k2.dev or a name under it: a password is typed on the sign-in edge"
    [ "$rc" = 1 ] && [[ "$out" == *"$want"* ]] \
        && [[ "$out" == *"REFUSED ($n finding(s))"* ]] || die "a brand that keeps our $f: $out"
done
ok
# Our edge key, by its key or by its kid, and the rule's words with it.
k2edge="$(sed -n 's/^edge_keys = \[{ kid = "\([^"]*\)", pubkey = "\([^"]*\)" }\]$/\1 \2/p' "$HERE/brand/k2/brand.toml")"
[ -n "$k2edge" ] || die "brand/k2 has no one-line edge_keys"
brand n-edge q8 q8 "Initech Hub"
set_field "$T/n-edge/brand.toml" zones edge_keys "[{ kid = \"q8-edge-2\", pubkey = \"${k2edge#* }\" }]"
lint "$T/n-edge"
[ "$rc" = 1 ] && [[ "$out" == *"field zones.edge_keys: ours: holds the default brand's own edge key ${k2edge%% *} (by its kid or its key): a brand that isn't ours sets its own. zones.edge_keys is the trust root for password logins"* ]] \
    && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "a brand that carries our edge key: $out"; ok
brand n-edge-kid q8 q8 "Initech Hub"
set_field "$T/n-edge-kid/brand.toml" zones edge_keys "[{ kid = \"${k2edge%% *}\", pubkey = \"Zb8VH8+/olXeNGusVxNBY6bOcCn2rH3pjFf5uBNF91Y=\" }]"
lint "$T/n-edge-kid"
[ "$rc" = 1 ] && [[ "$out" == *"field zones.edge_keys: ours: holds the default brand's own edge key ${k2edge%% *}"* ]] \
    || die "a brand that carries our edge kid: $out"; ok
# Every zone has its own key: another brand file's in brand/ is refused,
# though that brand isn't ours.
xyedge="$(sed -n 's/^edge_keys = \[{ kid = "\([^"]*\)", pubkey = "\([^"]*\)" }\]$/\1 \2/p' "$HERE/brand/xy/brand.toml")"
[ -n "$xyedge" ] || die "brand/xy has no one-line edge_keys"
brand n-shared q8 q8 "Initech Hub"
set_field "$T/n-shared/brand.toml" zones edge_keys "[{ kid = \"q8-edge-2\", pubkey = \"${xyedge#* }\" }]"
lint "$T/n-shared"
[ "$rc" = 1 ] && [[ "$out" == *"field zones.edge_keys: shared: holds brand xy's edge key ${xyedge%% *} (by its kid or its key): every zone has its own key"* ]] \
    && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "a brand that carries brand/xy's edge key: $out"; ok

# ── a brand that isn't ours keeps off our zones and apart from its boxes ─
# One scratch brand per rule; each finding names its field and its rule.
zrule() { # zrule <tag> <table> <key> <TOML value> <the finding, in part>
    brand "z-$1" q8 q8 "Initech Hub"
    set_field "$T/z-$1/brand.toml" "$2" "$3" "$4"
    lint "$T/z-$1"
    [ "$rc" = 1 ] && [[ "$out" == *"$5"* ]] && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "zones rule $1: $out"
}
zrule app-k2 zones app '"app.k2.dev"' "field zones.app: password: is k2.dev or a name under it"
zrule app-k5 zones app '"login.k5.dev"' "field zones.app: password: is k5.dev or a name under it"
zrule app-label zones app '"box.q8.example.invalid"' "field zones.app: zones: is zones.label ('box.q8.example.invalid'): the sign-in edge's zone is a zone of its own"
zrule label-k5 zones label '"desk.k5.dev"' "field zones.label: subzone: is k5.dev or a name under it: a brand that isn't ours names its boxes under its own domain"
zrule site-label links site '"https://shop.box.q8.example.invalid"' "field links.site: subzone: its host 'shop.box.q8.example.invalid' is 'shop' under zones.label 'box.q8.example.invalid', a label a server could take: the brand's site and mail are the zone itself, one reserved label under it, or outside it. If the brand already uses 'shop', list it in zones.reserved"
zrule site-deep links site '"https://x.www.box.q8.example.invalid"' "field links.site: subzone: its host 'x.www.box.q8.example.invalid' is more than one label under zones.label 'box.q8.example.invalid', where a server's own names are"
zrule app-taken zones app '"xyz.box.q8.example.invalid"' "field zones.app: subzone: 'xyz.box.q8.example.invalid' is under zones.label 'box.q8.example.invalid' but is not one reserved label under it"
edge_own="a name the control plane writes itself (edge.<zone>, which every server's name points at): never the brand's site, mail or sign-in zone"
zrule edge-site links site '"https://edge.box.q8.example.invalid"' "field links.site: subzone: its host 'edge.box.q8.example.invalid' is 'edge' under zones.label 'box.q8.example.invalid', $edge_own"
zrule edge-app zones app '"edge.box.q8.example.invalid"' "field zones.app: subzone: 'edge.box.q8.example.invalid' is 'edge' under zones.label 'box.q8.example.invalid', $edge_own"
zrule reserved-www zones reserved '["www"]' "field zones.reserved: reserved: zones.reserved[0] 'www' is already reserved"
zrule reserved-edge zones reserved '["edge"]' "field zones.reserved: reserved: zones.reserved[0] 'edge' is a name the control plane writes in every partner zone (edge.<zone>, which every server's name points at): go-live stops"
zrule site-app links site '"https://app.q8.example.invalid/x"' "field links.site: subzone: its host 'app.q8.example.invalid' is zones.app 'app.q8.example.invalid' or a name under it"
zrule site-k5 links site '"https://q8.k5.dev"' "field links.site: subzone: its host 'q8.k5.dev' is k5.dev or a name under it: a brand that isn't ours has its site and mail under its own domain"
zrule mail-label links support_email '"help@box1.box.q8.example.invalid"' "field links.support_email: subzone: its domain 'box1.box.q8.example.invalid' is 'box1' under zones.label"
zrule mail-app links contact_email '"hello@mail.app.q8.example.invalid"' "field links.contact_email: subzone: its domain 'mail.app.q8.example.invalid' is zones.app"
zrule from-label mail system_from '"noreply@x.mail.box.q8.example.invalid"' "field mail.system_from: subzone: its domain 'x.mail.box.q8.example.invalid' is more than one label under zones.label"
zrule feed-k2 feeds app_updates '"https://dl.k2.dev"' "field feeds.app_updates: k2dev: feeds.app_updates 'https://dl.k2.dev' names k2.dev: a brand that isn't ours names k2.dev nowhere in its file"
zrule ns-k2 zones nameservers '["ns1.k5.dev", "ns2.k2.dev"]' "field zones.nameservers: k2dev: zones.nameservers[1] 'ns2.k2.dev' names k2.dev"
zrule control-k2 control push '"https://push.k2.dev"' "field control.push: k2dev: control.push 'https://push.k2.dev' names k2.dev"
zrule name-k2 mail system_from_name '"Hub on K2.dev"' "field mail.system_from_name: k2dev: mail.system_from_name 'Hub on K2.dev' names k2.dev"
ok
# k5.dev stays where it means our shared services, and {server} is each
# box's own name: both pass.
brand z-k5 q8 q8 "Initech Hub"
set_field "$T/z-k5/brand.toml" zones nameservers '["ns1.k5.dev", "ns2.k5.dev"]'
set_field "$T/z-k5/brand.toml" control connect '"https://connect.k5.dev"'
set_field "$T/z-k5/brand.toml" mail system_from '"noreply@{server}"'
set_field "$T/z-k5/brand.toml" links site '"https://k2.devices.example.invalid"'
lint "$T/z-k5"; [ "$rc" = 0 ] || die "k5.dev twins, our nameservers and {server}: $out"; ok
# The brand's own existing names (zones.reserved, imported once from its
# zone before go-live) are never a name the control plane serves for it: a
# brand file that lists a label is refused when its sign-in zone, or a host
# of its nameservers or [control], is that label under the box zone. Not
# listed, the same label is only a label a server could take.
brand r-own q8 q8 "Initech Hub"
set_field "$T/r-own/brand.toml" zones reserved '["shop", "nsi"]'
set_field "$T/r-own/brand.toml" links site '"https://shop.box.q8.example.invalid"'
lint "$T/r-own"; [ "$rc" = 0 ] || die "a listed label as the site: $out"; ok
rown() { # rown <tag> <table> <key> <TOML value> <the finding, in part>
    brand "r-$1" q8 q8 "Initech Hub"
    set_field "$T/r-$1/brand.toml" zones reserved '["shop", "nsi"]'
    set_field "$T/r-$1/brand.toml" "$2" "$3" "$4"
    lint "$T/r-$1"
    [ "$rc" = 1 ] && [[ "$out" == *"$5"* ]] && [[ "$out" == *"REFUSED (1 finding(s))"* ]] || die "a listed label, $1: $out"
}
own="a label zones.reserved lists as the brand's own existing name: the control plane never serves a name the brand already uses"
rown app zones app '"shop.box.q8.example.invalid"' "field zones.app: reserved: 'shop.box.q8.example.invalid' is 'shop' under zones.label, $own"
rown relay control relay '"nsi.box.q8.example.invalid"' "field control.relay: reserved: 'nsi.box.q8.example.invalid' is 'nsi' under zones.label, $own"
rown push control push '"https://nsi.box.q8.example.invalid/push"' "field control.push: reserved: 'nsi.box.q8.example.invalid' is 'nsi' under zones.label"
rown ns zones nameservers '["ns1.example.invalid", "shop.box.q8.example.invalid"]' "field zones.nameservers: reserved: 'shop.box.q8.example.invalid' is 'shop' under zones.label"
ok
brand r-unlisted q8 q8 "Initech Hub"
set_field "$T/r-unlisted/brand.toml" control relay '"nsi.box.q8.example.invalid"'
lint "$T/r-unlisted"; [ "$rc" = 0 ] || die "an unlisted label as the relay host: $out"; ok
# Our brands hold no extras, and the lint's reserved-label rule is the
# control plane's: every reservedLabels entry and every reservedChecks
# answer of the names vectors.
python3 - "$HERE/scripts/brand/lint.py" "$HERE/crates/k2-brand/data/names-vectors.json" <<'PY' || die "the reserved-label rule"
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("lint", sys.argv[1])
lint = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lint)
doc = json.load(open(sys.argv[2], encoding="utf-8"))
bad = [l for l in doc["reservedLabels"] if not lint.label_is_reserved(l)]
bad += [c["label"] for c in doc.get("reservedChecks", []) if lint.label_is_reserved(c["label"]) != c["reserved"]]
for l, want in [("", True), ("@", True), ("_dmarc", True), ("b", True), ("b1", True), ("42", True), ("turn-a", True),
                ("WWW", True), ("turnip", False), ("box1", False), ("shop", False)]:
    if lint.label_is_reserved(l) != want:
        bad.append(l)
if not lint.label_is_reserved("shop", ["shop"]):
    bad.append("shop as an extra")
got = lint.reserved_findings({"zones": {"reserved": ["shop"]}}, True)
if [f[:2] for f in got] != [("zones.reserved", "ours")]:
    bad.append(f"ours: {got}")
for x in bad:
    print(f"reserved rule: {x!r}", file=sys.stderr)
sys.exit(1 if bad else 0)
PY
ok
# Ours keep their own: brand/k2's site is its box zone, and that is ours.
lint "$HERE/brand/k2"; [ "$rc" = 0 ] || die "brand/k2: $out"; ok
# Each of brand/k2's update keys, alone in a brand that isn't ours: every
# primary (one per signing machine) and the backup, so a key added to
# brand/k2 later is checked too.
python3 -c '
import sys, tomllib
for k in tomllib.load(open(sys.argv[1], "rb"))["update"]["keys"]:
    print(k["role"], k["key_id"], k["pubkey"])
' "$HERE/brand/k2/brand.toml" > "$T/k2keys" || die "brand/k2's [update] keys don't read"
for role in primary backup; do
    grep -q "^$role " "$T/k2keys" || die "brand/k2 has no $role update key"
done
n=0
while read -r role id pubkey; do
    n=$((n + 1))
    brand "n-key$n" q8 q8 "Initech Hub"
    # As its primary: the list must start with one.
    set_field "$T/n-key$n/brand.toml" update keys "[{ role = \"primary\", key_id = \"$id\", pubkey = \"$pubkey\" }]"
    lint "$T/n-key$n"
    [ "$rc" = 1 ] && [[ "$out" == *"field update.keys: ours: holds the default brand's own update key $id: a brand that isn't ours sets its own"* ]] \
        || die "a brand that carries our $role update key $id: $out"; ok
done < "$T/k2keys"
[ "$n" = "$(grep -c 'role = "' "$HERE/brand/k2/brand.toml")" ] || die "checked $n of brand/k2's update keys"; ok
# The phone app and Postal may be ours, written on purpose.
brand n-phone q8 q8 "Initech Hub"
for k in bundle_id team_id push_topic; do set_field "$T/n-phone/brand.toml" phone "$k" "$(k2val "phone.$k")"; done
set_field "$T/n-phone/brand.toml" mail postal true
lint "$T/n-phone"; [ "$rc" = 0 ] || die "our phone app and Postal, written on purpose: $out"; ok
# A copy of brand/k2 in a folder named k2 outside the repo's brand/ is
# not ours: it keeps our company and our update keys, and with its login
# line out, that is named too.
mkdir -p "$T/copy/brand/k2"
cp "$HERE/brand/k2/brand.toml" "$T/copy/brand/k2/brand.toml"
lint "$T/copy/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"field names.company: ours: is the default brand's own value $(k2val names.company)"* ]] \
    && [[ "$out" == *"field update.keys: ours: holds the default brand's own update key"* ]] \
    || die "a copy of brand/k2 elsewhere: $out"; ok
grep -v '^login = ' "$HERE/brand/k2/brand.toml" > "$T/copy/brand/k2/brand.toml"
lint "$T/copy/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"field names.login: required: is missing: a brand that isn't ours sets its own"* ]] \
    || die "a copy of brand/k2 elsewhere, its login left out: $out"; ok

# ── [control] on our brands: the bash CLI's copy ──────────────────────
# A stand-in repo: the lint, our brand folders, the template and the bash
# CLI's parts that hold the Connect address and the default account server.
R2="$T/repo"
mkdir -p "$R2/scripts" "$R2/cli/src" "$R2/templates/distributor"
cp -R "$HERE/scripts/brand" "$R2/scripts/brand"
cp -R "$HERE/brand" "$R2/brand"
cp -R "$HERE/templates/distributor/brand" "$R2/templates/distributor/brand"
cp "$HERE/cli/src/connect.sh" "$R2/cli/src/connect.sh"
cp "$HERE/cli/src/connect-account.sh" "$R2/cli/src/connect-account.sh"
rlint() { rc=0; out="$("$(command -v python3)" "$R2/scripts/brand/lint.py" "$@" 2>&1)" || rc=$?; }
where="cli/src/connect.sh:$(grep -n '^_envn_into K2_CONNECT_BASE CONNECT_BASE ' "$R2/cli/src/connect.sh" | cut -d: -f1)"
[ "$where" != "cli/src/connect.sh:" ] || die "cli/src/connect.sh has no _envn_into K2_CONNECT_BASE line"
rlint "$R2/brand/k2"; [ "$rc" = 0 ] || die "brand/k2's [control] matches the bash copy: $out"; ok
sed -i.bak 's#^connect = .*#connect = "https://connect.example.invalid"#' "$R2/brand/k2/brand.toml" && rm -f "$R2/brand/k2/brand.toml.bak"
rlint "$R2/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"field control.connect: bash: "*"is not the bash CLI's copy"*"($where)"* ]] || die "brand/k2's connect off the bash copy: $out"; ok
cp "$HERE/brand/k2/brand.toml" "$R2/brand/k2/brand.toml"
# brand/k2's first account database is the bash CLI's default account server.
dbwhere="cli/src/connect-account.sh:$(grep -n '^_K2_SUPABASE_URL=' "$R2/cli/src/connect-account.sh" | cut -d: -f1)"
dbwhere2="cli/src/connect-account.sh:$(grep -n '^_K2_SUPABASE_ANON_KEY=' "$R2/cli/src/connect-account.sh" | cut -d: -f1)"
[ "$dbwhere" != "cli/src/connect-account.sh:" ] || die "cli/src/connect-account.sh has no _K2_SUPABASE_URL line"
sed -i.bak 's#^account_db = \["[^"]*"#account_db = ["https://db.example.invalid"#' "$R2/brand/k2/brand.toml" && rm -f "$R2/brand/k2/brand.toml.bak"
grep -q '^account_db = \["https://db.example.invalid", ' "$R2/brand/k2/brand.toml" || die "the account_db edit did not apply"
rlint "$R2/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"field control.account_db: bash: "*"is not the bash CLI's default account server"*"($dbwhere)"* ]] \
    || die "brand/k2's first account database off the bash copy: $out"; ok
cp "$HERE/brand/k2/brand.toml" "$R2/brand/k2/brand.toml"
grep -v '^_K2_SUPABASE_URL=' "$HERE/cli/src/connect-account.sh" > "$R2/cli/src/connect-account.sh"
rlint "$R2/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"the check of our [control] against the bash CLI did not run"* ]] || die "no bash account server copy: $out"; ok
cp "$HERE/cli/src/connect-account.sh" "$R2/cli/src/connect-account.sh"
# brand/k2's anon key is the bash CLI's: another key, one that does carry
# the anon role (so the role rule has nothing to say), is refused as off
# the bash copy.
other_key="$(tok '{"iss":"example","role":"anon"}')"
sed -i.bak "s#^account_db_anon_key = .*#account_db_anon_key = \"$other_key\"#" "$R2/brand/k2/brand.toml" && rm -f "$R2/brand/k2/brand.toml.bak"
grep -qF "account_db_anon_key = \"$other_key\"" "$R2/brand/k2/brand.toml" || die "the anon key edit did not apply"
rlint "$R2/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"field control.account_db_anon_key: bash: is not the bash CLI's anon key ($dbwhere2)"* ]] \
    || die "brand/k2's anon key off the bash copy: $out"; ok
cp "$HERE/brand/k2/brand.toml" "$R2/brand/k2/brand.toml"
# Another brand of ours sets [control] only to brand/k2's endpoints with
# k2.dev made k5.dev (brand/k5, 0.47.6): as it is, it passes; any other
# value (brand/k2's own k2.dev one too) is refused, naming the bash copy.
rlint "$R2/brand/k5"; [ "$rc" = 0 ] || die "brand/k5's [control] is brand/k2's under k5.dev: $out"; ok
for kv in 'connect|https://connect.k2.dev' 'relay|relay.example.invalid' 'relay_list|https://k5.dev/api/other' 'web_api|https://www.k5.dev'; do
    k="${kv%%|*}"; v="${kv#*|}"
    sed -i.bak "s#^$k = .*#$k = \"$v\"#" "$R2/brand/k5/brand.toml" && rm -f "$R2/brand/k5/brand.toml.bak"
    grep -qF "$k = \"$v\"" "$R2/brand/k5/brand.toml" || die "the $k edit did not apply"
    rlint "$R2/brand/k5"
    [ "$rc" = 1 ] && [[ "$out" == *"field control.$k: bash: our brand k5 sets [control] only to the default brand's (k2) endpoints under k5.dev"*"$where"* ]] \
        || die "brand/k5's control.$k off brand/k2's under k5.dev: $out"; ok
    cp "$HERE/brand/k5/brand.toml" "$R2/brand/k5/brand.toml"
done
grep -v '^_envn_into K2_CONNECT_BASE' "$HERE/cli/src/connect.sh" > "$R2/cli/src/connect.sh"
rlint "$R2/brand/k2"
[ "$rc" = 1 ] && [[ "$out" == *"the check of our [control] against the bash CLI did not run"* ]] || die "no bash copy: $out"; ok
# A brand not ours may set a whole [control]; the bash rule is not its.
brand c-own q8 q8 "Initech Hub"
drop_table "$T/c-own/brand.toml" control
sed -n '/^\[control\]$/,/^$/p' "$HERE/brand/k2/brand.toml" | grep -v '^account_db' | sed 's#k2\.dev#example.invalid#' >> "$T/c-own/brand.toml"
lint "$T/c-own"; [ "$rc" = 0 ] || die "a whole [control] on a brand not ours: $out"; ok

# ── --registry: the private list of reserved distributor brands ───────
# A stand-in registry with neutral names (the real one never goes in the
# repo): command, product, brand id, tab-separated.
REG="$T/registry.tsv"
printf '# reserved brands\n\nq4\tInitech Hub\tinitech\nq5\tUmbrella Desk\tumbrella\n' > "$REG"
brand r-free hooli q6 "Hooli Works"
lint "$T/r-free" --registry "$REG"
[ "$rc" = 0 ] && [[ "$out" == *"ok (the written lists, the registry (2 brands))"* ]] || die "a free brand, with the registry: $out"; ok
brand r-cmd hooli q4 "Hooli Works"
lint "$T/r-cmd"; [ "$rc" = 0 ] || die "without --registry the registry is not read: $out"; ok
lint "$T/r-cmd" --registry "$REG"
[ "$rc" = 1 ] && [[ "$out" == *"command q4: registry: the reserved brand initech has it as its command"* ]] || die "a reserved command: $out"; ok
brand r-prod hooli q6 "umbrella desk"
lint "$T/r-prod" --registry "$REG"
[ "$rc" = 1 ] && [[ "$out" == *"product umbrella desk: registry: the reserved brand umbrella has it as its product"* ]] || die "a reserved product, any case: $out"; ok
brand r-id initech q6 "Hooli Works"
lint "$T/r-id" --registry "$REG"
[ "$rc" = 0 ] || die "a brand's own reservation is not a collision: $out"; ok
brand r-id2 q5 q6 "Hooli Works"
lint "$T/r-id2" --registry "$REG"
[ "$rc" = 1 ] && [[ "$out" == *"id q5: registry: the reserved brand umbrella has it as its command"* ]] || die "an id that is a reserved command: $out"; ok
brand r-alias hooli q6 "Hooli Works" q5
lint "$T/r-alias" --registry "$REG"
[ "$rc" = 1 ] && [[ "$out" == *"alias q5: registry"* ]] || die "a reserved alias: $out"; ok
got="$(bash "$B" lint --name q4 --product "Hooli Works" --registry "$REG" 2>/dev/null || true)"
[ "$got" = "$(printf 'q4\tregistry')" ] || die "--name with the registry: $got"; ok
got="$(bash "$B" lint --name q6 --product "initech hub" --registry "$REG" 2>/dev/null || true)"
[ "$got" = "$(printf 'q6\tregistry')" ] || die "--product with the registry: $got"; ok
# A missing or malformed registry stops the lint: never free unchecked.
lint "$T/r-free" --registry "$T/nope.tsv"
[ "$rc" = 1 ] && [[ "$out" == *"the registry check did not run"* ]] || die "a missing registry: $out"; ok
printf 'q4 Initech Hub initech\n' > "$T/bad.tsv"
lint "$T/r-free" --registry "$T/bad.tsv"
[ "$rc" = 1 ] && [[ "$out" == *"bad.tsv:1: not <command> <product> <brand id>"* ]] || die "a row that is not tab-separated: $out"; ok
printf 'Q-4\tInitech Hub\tinitech\n' > "$T/bad.tsv"
lint "$T/r-free" --registry "$T/bad.tsv"
[ "$rc" = 1 ] && [[ "$out" == *"must match"* ]] || die "a row whose command is not a name: $out"; ok

# ── usage ─────────────────────────────────────────────────────────────
for args in "" "--name" "--name a b" "$T/nope" "$HERE/brand/xy --nope" "$HERE/brand/xy --registry" \
    "--registry $REG" "--name q7 --hosted" "$HERE/brand/xy --hosted --hosted" "--hosted"; do
    # shellcheck disable=SC2086
    lint $args
    [ "$rc" = 2 ] || die "args '$args': rc $rc: $out"; ok
done
rc=0; bash "$B" nope >/dev/null 2>&1 || rc=$?; [ "$rc" = 2 ] || die "brand.sh nope: rc $rc"; ok

echo "brand lint tests: $pass passed"

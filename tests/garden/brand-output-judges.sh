#!/usr/bin/env bash
# Tests for scripts/brand/output-judges.py on small corpora: a planted
# `k2 msg` fails judges a and b, a name out of its place fails judge c, a
# keep pattern and a debt row let a line through, a stale debt row fails,
# an unfilled {cli}, {product}, {company}, {login}, {contact_email} or
# {repo} slot fails judge d with no way to allow it, and our product
# names in prose (K2, K5, k2.dev, a k5.dev host the brand file doesn't
# name, Kessel, Alakazam) fail judge f in a brand that isn't ours, unless
# a reviewed allow row (for every brand, or for that brand) takes them out;
# so does our home folder (~/.k2) where the brand has its own. A name that
# ends a wrapped line and reads as the command with the next line's verb
# fails judge a; a product at the start of a wrapped prose line passes
# judge c, at the start of a line of its own it fails.
# Text files only: no CLI, no daemon, no cargo.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
J="$HERE/scripts/brand/output-judges.py"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export PYTHONDONTWRITEBYTECODE=1
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }

keep="$T/keep.txt"
printf '# test keep file\nkeep\t(?<![A-Za-z0-9_])\\.k2(?![A-Za-z0-9_])\tthe home folder\nkeep\t\\|k2(?![A-Za-z0-9_])\ta value in a list\nkeep\t(?<![A-Za-z0-9_])k[25]\\.dev(?![A-Za-z0-9_-])\tour zones (judge f reads them)\n' > "$keep"

# The repo's prose allow rows without its debt rows (those match only the
# real corpus, so on these small ones every debt row would be stale).
grep -v "$(printf '^debt\t')" "$HERE/scripts/brand/prose-allow.txt" > "$T/prose-repo"

# run <name> <corpus text...>: the judges on a one-file corpus; sets rc,
# out (stdout) and err (stderr).
run() {
    local c="$T/corpus-$1"
    shift
    rm -rf "$c"
    mkdir -p "$c"
    printf '%s\n' "$@" > "$c/form.out"
    rc=0
    out="$(python3 "$J" --brand "${BRAND:-$HERE/brand/xy}" --keep "$keep" --prose-allow "${PROSE:-$T/prose-repo}" "$c" 2> "$T/err")" || rc=$?
    err="$(cat "$T/err")"
}
hits() { printf '%s\n' "$err" | sed -n "s/^judge $1 ([^)]*): \([0-9]*\) hit(s)$/\1/p"; }

run clean 'Run xy msg <addr> to send.' 'Globex Desk keeps your agents.' 'xy 0.46.17' 'Type `xy` alone.' 'See ~/.globex-desk/inbox.'
[ "$rc" = 0 ] || die "a clean corpus: rc $rc: $err"; ok
case "$out" in *"the six judges pass on 1 files"*) ok ;; *) die "clean: $out" ;; esac

run planted 'Run xy msg <addr>.' 'Run k2 msg k2 hi'
[ "$rc" = 1 ] || die "a planted k2 msg passed: $err"; ok
[ "$(hits a)" = 1 ] || die "judge a on a planted k2 msg: $err"; ok
[ "$(hits b)" = 1 ] || die "judge b on a planted k2 msg: $err"; ok
[ "$(hits c)" = 0 ] || die "judge c on a planted k2 msg: $err"; ok
case "$err" in *"FAILED (a, b)"*) ok ;; *) die "planted: $err" ;; esac

run planted-k5 'Use k5 agent list here.'
[ "$rc" = 1 ] && [ "$(hits a)" = 1 ] && [ "$(hits b)" = 1 ] || die "a planted k5 agent: $err"; ok

# Judge b alone: a bare k2 that is not the command by the rule.
run prose 'where k2 keeps it'
[ "$rc" = 1 ] && [ "$(hits a)" = 0 ] && [ "$(hits b)" = 1 ] || die "a bare k2 in prose: $err"; ok

# Keep patterns take out reviewed identifiers.
run kept 'Data lives in .k2/db and .k2/inbox' '--mode <off|custom|k2>'
[ "$rc" = 0 ] || die "kept identifiers: $err"; ok

# Judge a reads a wrapped line: a name that ends a line is the command when
# the next line starts with a verb (the rule's wraps_to_command).
run wrap-a 'publish its records, then k2' '    hostmail domain check.'
[ "$rc" = 1 ] && [ "$(hits a)" = 1 ] || die "judge a on a wrapped k2: $err"; ok
run wrap-not 'the mail host — k2' '  box: its issuer'
[ "$(hits a)" = 0 ] || die "judge a on a wrapped value: $err"; ok

# Judge c: a product at the start of a line before a verb is prose when the
# line goes on the sentence above it (the same indentation, or a
# description's column); alone, after a heading or a blank line, or in a
# table's first column, it is where a command belongs.
run c-wrapped 'Every saved send counts. Only a person, in the desktop dialog, can ask' \
    'Globex Desk to write back. An agent says its scope.' \
    '  It is checked by the node: no other' \
    '  Globex Desk job, no foreign lock.' \
    '    K2_QUIET_HOST=yes|no   was the host quiet as the job started: no other' \
    '                           Globex Desk job, no foreign lock,'
[ "$rc" = 0 ] || die "judge c on wrapped prose: $err"; ok
for above in '' 'EXAMPLES' 'Run these:' '  xy jobs list       List jobs'; do
    run c-alone "$above" '  Globex Desk logs sales'
    [ "$rc" = 1 ] && [ "$(hits c)" = 1 ] || die "judge c on a product after '$above': $err"; ok
done

# Judge c: the names in their places.
for line in 'XY keeps your agents.' 'Xy is up.' 'Run Globex Desk msg <addr>.' 'Globex Desk --json' 'Type `Globex Desk` alone.' "xy's agents are up" 'Welcome to xy!'; do
    run c "$line"
    [ "$rc" = 1 ] && [ "$(hits c)" = 1 ] && [ "$(hits a)" = 0 ] || die "judge c on $line: $err"; ok
done

# Judge d: an unfilled slot fails, alone, wherever it stands, and no keep
# pattern or debt row lets it through. A word that only starts like a slot
# ({clients}) is not one.
for line in 'Run {cli} app list' 'from a terminal outside {product}' '"hint": "{cli} x"' 'a {cli}{product} b' \
    'Tell {company} about it.' 'a tunnel through {login}' '"description": "{login} Pro"' \
    'email {contact_email} instead' '"description": "curl -fsSL {repo}/releases/x.sh"' \
    '  cli status [--json]   The native `xy` program{k5_cli_help}' '"description": "Answered by the binary. {k5_cli_sentence}"'; do
    run d "$line"
    [ "$rc" = 1 ] && [ "$(hits d)" = 1 ] && [ "$(hits a)" = 0 ] && [ "$(hits b)" = 0 ] && [ "$(hits c)" = 0 ] || die "judge d on $line: $err"; ok
    case "$err" in *"FAILED (d)"*"the slot {"*) ;; *"the slot {"*"FAILED (d)"*) ;; *) die "judge d's line on $line: $err" ;; esac; ok
done
printf 'keep\t\\{cli\\}\ta keep pattern is not read by judge d\ndebt\tb\tRun {cli} now\n' > "$T/keep-d"
c="$T/corpus-d2"; rm -rf "$c"; mkdir -p "$c"; printf 'Run {cli} now\n' > "$c/form.out"
rc=0; python3 "$J" --brand "$HERE/brand/xy" --keep "$T/keep-d" "$c" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 1 ] && grep -q 'judge d (a slot not filled): 1 hit(s)' "$T/err" || die "judge d took a keep or debt row: $(cat "$T/err")"; ok
run d-text 'Run xy app list {id}, {clients} and {products} for {cli_path}, {companyId} and {login_url}.'
[ "$rc" = 0 ] || die "not a slot: $err"; ok

# Judge e: another brand's sign-in name (ours, K2 Connect) fails under xy;
# xy's own (Globex Account) passes, and a debt row for e lets a line through.
# (It says K2, so judge f fails it too.)
run e 'Sign in with K2 Connect first.'
[ "$rc" = 1 ] && [ "$(hits e)" = 1 ] && [ "$(hits f)" = 1 ] && [ "$(hits a)" = 0 ] && [ "$(hits c)" = 0 ] || die "judge e on K2 Connect: $err"; ok
case "$err" in *"FAILED (e, f)"*) ok ;; *) die "judge e's line: $err" ;; esac
printf 'allow\tK2 Connectors\txy\ta test row\n' > "$T/prose-e"
PROSE="$T/prose-e" run e-own 'Sign in with Globex Account first.' 'K2 Connectors are not a name.'
[ "$rc" = 0 ] || die "xy's own sign-in name: $err"; ok
printf 'debt\te\tSign in with K2 Connect first.\n' > "$T/keep-e"
printf 'debt\tf\tSign in with K2 Connect first.\n' > "$T/prose-e2"
c="$T/corpus-e2"; rm -rf "$c"; mkdir -p "$c"; printf 'Sign in with K2 Connect first.\n' > "$c/form.out"
rc=0; python3 "$J" --brand "$HERE/brand/xy" --keep "$T/keep-e" --prose-allow "$T/prose-e2" "$c" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 0 ] || die "a debt row for judge e: $(cat "$T/err")"; ok

# Judge f: our product names in prose fail in a brand that isn't ours, one
# hit per line, judge f alone.
for line in 'Globex Desk is built on K2.' "K2's agents" 'K2-hosted Apps' 'K5 keeps your agents.' 'the K5 Space' \
    'boxes under acme.k2.dev' 'see k2.dev' 'write to me@k2.dev' 'our mail host mx.k5.dev' 'Ask Kessel.' \
    'Write to Alakazam Labs.' 'the repo, github.com/Alakazam-211/K2' 'K2: yes' \
    'Keep it in ~/.k2/zen.' 'its database (~/.k2)' 'it does not stop non-K2 load'; do
    run f "$line"
    [ "$rc" = 1 ] && [ "$(hits f)" = 1 ] && [ "$(hits a)" = 0 ] && [ "$(hits b)" = 0 ] && [ "$(hits c)" = 0 ] || die "judge f on $line: $err"; ok
    case "$err" in *"FAILED (f)"*) ok ;; *) die "judge f's line on $line: $err" ;; esac
done
# Names programs read are not prose, and the hosts xy's brand file names
# (its [control] services and nameservers under k5.dev) are its own.
run f-not-prose 'K2_TOKEN and $K2_HOME, .k2/x, ~/.k2.db, K2SO, X-K2-Brand, /opt/K2/bin, MK2, K2x, anon-K2' \
    'relay.k5.dev, connect.k5.dev, cert.k5.dev, push.k5.dev, ns1.k5.dev and k5.dev'
[ "$rc" = 0 ] || die "names programs read, xy's own hosts: $err"; ok
# The repo's allow rows: our signed root helper's and Sew's release
# addresses and a licence credit pass in every brand.
# Each on the pages its row names (the corpus file's name): there it
# passes; the same line on any other page fails.
helper="  curl -fsSL --proto '=https' --proto-redir '=https' https://github.com/Alakazam-211/K2/releases/download/v<version>/install-root-helper.sh | sudo bash"
sew='         github.com/Alakazam-211/sew-releases into ~/.globex-desk/cache/sew'
stalwart='  source: https://github.com/Alakazam-211/stalwart/tree/v0.16.25 (NOTICE.md).'
licence='Globex Desk is built on K2, which is MIT-licensed open source.'
c="$T/corpus-f-allowed"; rm -rf "$c"; mkdir -p "$c"
printf '%s\n' "$helper" > "$c/hostmail+enable+--help.out"
printf '%s\n' "$sew" > "$c/hostchat+enable+-h.err"
printf '%s\n' "$stalwart" > "$c/study+email-notifications.out"
printf '%s\n' "$licence" > "$c/study+what.out"
rc=0; python3 "$J" --brand "$HERE/brand/xy" --keep "$keep" --prose-allow "$T/prose-repo" "$c" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 0 ] || die "the repo's allow rows on their pages: $(cat "$T/err")"; ok
# After the move the root helper's address names the repo's new name
# (release_repo!()); the same row takes it, on the same pages only.
helper_new="${helper/Alakazam-211\/K2/AlakazamLabs/K5}"
[ "$helper_new" != "$helper" ] || die "the new-name helper line is the old one"
c="$T/corpus-f-allowed-new"; rm -rf "$c"; mkdir -p "$c"
printf '%s\n' "$helper_new" > "$c/hostmail+enable+--help.out"
rc=0; python3 "$J" --brand "$HERE/brand/xy" --keep "$keep" --prose-allow "$T/prose-repo" "$c" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 0 ] || die "the root helper's address under the repo's new name: $(cat "$T/err")"; ok
run f-elsewhere "$helper_new"
[ "$rc" = 1 ] && [ "$(hits f)" = 1 ] || die "the new-name helper line off its pages passed: $err"; ok
for line in "$helper" "$sew" "$stalwart" "$licence"; do
    run f-elsewhere "$line"
    [ "$rc" = 1 ] && [ "$(hits f)" = 1 ] || die "a kept credit off its pages passed: $line: $err"; ok
done
# A row with no files column is for every file; a bad files column is refused.
printf 'allow\t[Pp]owered by K2\txy\tour choice\tstudy+*\n' > "$T/prose-files"
PROSE="$T/prose-files" run f-files 'Globex Desk, powered by K2'
[ "$rc" = 1 ] && [ "$(hits f)" = 1 ] || die "a row for study pages let form.out through: $err"; ok
printf 'allow\t[Pp]owered by K2\txy\tour choice\tform.*\n' > "$T/prose-files"
PROSE="$T/prose-files" run f-files 'Globex Desk, powered by K2'
[ "$rc" = 0 ] || die "a row for form.* on form.out: $err"; ok
printf 'allow\t[Pp]owered by K2\txy\tour choice\t\n' > "$T/prose-files"
PROSE="$T/prose-files" run f-files 'Globex Desk'
[ "$rc" = 1 ] && printf '%s' "$err" | grep -q 'not an allow or debt row' || die "an empty files column: $err"; ok
# A row for another brand doesn't speak for xy; a row naming xy does.
printf 'allow\t[Pp]owered by K2\tsomeone-else\ttheir choice\n' > "$T/prose-other"
PROSE="$T/prose-other" run f-other 'Globex Desk, powered by K2'
[ "$rc" = 1 ] && [ "$(hits f)" = 1 ] || die "another brand's allow row let xy through: $err"; ok
printf 'allow\t[Pp]owered by K2\tsomeone-else,xy\tour choice\n' > "$T/prose-xy"
PROSE="$T/prose-xy" run f-xy 'Globex Desk, powered by K2'
[ "$rc" = 0 ] || die "xy's own allow row: $err"; ok
# A debt row for f lets its line through; one that matches nothing fails.
printf 'debt\tf\tAsk Kessel.\n' > "$T/prose-debt"
PROSE="$T/prose-debt" run f-debt 'Ask Kessel.'
[ "$rc" = 0 ] || die "a debt row for judge f: $err"; ok
PROSE="$T/prose-debt" run f-stale 'Ask Globex.'
[ "$rc" = 1 ] || die "a stale debt row for judge f passed: $err"; ok
case "$err" in *"stale debt row"*"prose-debt"*"judge f: Ask Kessel."*) ok ;; *) die "f stale: $err" ;; esac
# A bad allow row is refused.
printf 'allow\tK2\n' > "$T/prose-bad"
PROSE="$T/prose-bad" run f-bad 'Ask Globex.'
[ "$rc" = 1 ] && printf '%s' "$err" | grep -q 'not an allow or debt row' || die "a bad allow row: $err"; ok
# Our own brands say their own names: no judge f for k2.
BRAND="$HERE/brand/k2" run f-ours 'K2 keeps your agents on k2.dev.'
[ "$rc" = 0 ] || die "judge f ran for brand k2: $err"; ok
case "$out" in *"the five judges pass"*) ok ;; *) die "brand k2: $out" ;; esac
case "$err" in *"judge f"*) die "brand k2 lists judge f: $err" ;; *) ok ;; esac

# A debt row lets its line through; a debt row that matches nothing fails.
printf 'debt\tb\twhere k2 keeps it\n' >> "$keep"
run debt 'where k2 keeps it'
[ "$rc" = 0 ] || die "a debt row: $err"; ok
run stale 'Run xy msg.'
[ "$rc" = 1 ] || die "a stale debt row passed: $err"; ok
case "$err" in *"stale debt row"*"where k2 keeps it"*) ok ;; *) die "stale: $err" ;; esac
# Judge a takes no debt: a debt row for a command use is not read.
printf 'debt\tb\tRun k2 msg\n' >> "$keep"
run a-debt 'where k2 keeps it' 'Run k2 msg'
[ "$rc" = 1 ] && [ "$(hits a)" = 1 ] || die "judge a took a debt row: $err"; ok

# --write-debt prints a row for each hit of b and c, once.
: > "$T/none"; c="$T/corpus-write"; mkdir -p "$c"; printf 'the k5 way\nthe k5 way\nXY here\n' > "$c/a.out"
rc=0; rows="$(python3 "$J" --brand "$HERE/brand/xy" --keep "$T/none" --write-debt "$c" 2>/dev/null)" || rc=$?
[ "$rc" = 1 ] || die "--write-debt with hits: rc $rc"; ok
[ "$rows" = "$(printf 'debt\tb\tthe k5 way\ndebt\tc\tXY here')" ] || die "--write-debt rows: $rows"; ok

# A bad keep row, a missing corpus and bad arguments are refused.
printf 'keep\tx\n' > "$T/bad"
rc=0; python3 "$J" --brand "$HERE/brand/xy" --keep "$T/bad" "$c" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 1 ] && grep -q 'not a keep or debt row' "$T/err" || die "a bad keep row: $(cat "$T/err")"; ok
rc=0; python3 "$J" --brand "$HERE/brand/xy" "$T/nope" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 1 ] && grep -q 'usage:' "$T/err" || die "a missing corpus: $(cat "$T/err")"; ok
mkdir -p "$T/empty"
rc=0; python3 "$J" --brand "$HERE/brand/xy" "$T/empty" >/dev/null 2>"$T/err" || rc=$?
[ "$rc" = 1 ] && grep -q 'holds no files' "$T/err" || die "an empty corpus: $(cat "$T/err")"; ok

# The repo's allow file reads, and its debt rows match the real corpus
# only (here every one is stale, so the line is listed but not malformed).
rc=0; python3 "$J" --brand "$HERE/brand/xy" "$T/corpus-clean" >/dev/null 2>"$T/err" || rc=$?
grep -q 'not an allow or debt row' "$T/err" && die "the repo's allow file: $(cat "$T/err")"; ok

# The repo's keep file reads (every row is a keep or a debt row).
rc=0; python3 "$J" --brand "$HERE/brand/xy" "$T/corpus-clean" >/dev/null 2>"$T/err" || rc=$?
grep -q 'not a keep or debt row' "$T/err" && die "the repo's keep file: $(cat "$T/err")"; ok

echo "brand output judges tests: $pass passed"

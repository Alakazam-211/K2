# The public-cut gate: a commands file for tools/job.sh, run at a release's CUT commit (the
# `release: public cut` commit tools/public-cut.sh makes; its only parent is the previous public
# cut, and the pre-cut release commit it was made from, PRECUT, is not in its history). One part
# per job, chosen by PART (tools/README.md, "The public cut"):
#   k2 compute run <node> --repo <repo> --sha <cut> --needs rust@stable+clippy+rustfmt,cargo-nextest \
#     --cpus 4 --mem 16G --env PART=checker -- sh tools/job.sh tools/tests/public-cut-gate.sh
# A part that copies or names the pre-cut commit (checker-precut, the tree-identity part below,
# tag-line) takes PRECUT, which the job's checkout must hold: a job holds the history of the
# commit it is given, and the pre-cut commit is not in the cut's. Give such a part a gate
# carrier: a commit made only to ship both (never tagged, pushed or merged), with the cut's tree,
# the cut as its first parent and the pre-cut commit as its second:
#   git commit-tree '<cut>^{tree}' -p <cut> -p <pre-cut> -m 'public-cut gate carrier'
# At a carrier the gate checks the cut, the carrier's first parent (GATE_CUT; the working tree is
# the cut's, and nothing is written to the checkout's repository), and takes PRECUT from its
# second parent (a PRECUT given must be that commit).
# Parts:
#   lint base-a1 base-a2 base-b base-c base-d errors spec-undo wire-guard evidence native native-tests plants
#                tools/tests/full.sh's parts, on the cut (evidence includes oss; native and native-tests
#                with the native engine, its replica side left out; plants, the plants the cut keeps)
#   licence      scripts/check-licences.sh, and no engine crate in the kit's or the workspace's tree
#   lockproof    cargo's own resolution (no --locked) leaves the cut's pruned Cargo.lock unchanged
#   checker      tools/check-public-cut.sh: the cut is clean; planted copies of it are blocked,
#                the text rule's each at exactly its finding, with the node's awk (which gates)
#                and every other awk the node has (informational; never fails the part)
#                In groups (CHECKER_GROUPS=N, CHECKER_GROUP=k, 1 <= k <= N): plant i of its list
#                (the order the part runs them in, counted from 1) is group ((i - 1) mod N) + 1,
#                so N jobs, one a group, run the part between them; both unset, one group, every
#                plant. Each plant's line (`=== checker group k/N: plant NAME`) is printed as it
#                starts and `checker group k/N: C plants` at the end. CHECKER_LIST=1 lists the
#                group's plants (`PLANT-LIST k/N NAME`) and runs none of them
#   checker-groups  the checker's grouping holds (CHECKER_GROUPS=N, default 4): the part listed
#                with no groups and in each of the N groups, every plant is in exactly one group
#                and no group is empty, or the part fails naming the plant. The plant
#                CHECKER_GROUPS_PLANT=drop-first leaves the list's first plant out of every group
#   checker-precut  the pre-cut commit (PRECUT) is blocked, naming what the cut removes; public-cut.sh on
#                planted copies of it drops derived engine-only features and stops on a mixed one
#   reproduce    public-cut.sh run here on the pre-cut commit makes exactly the cut's tree (the
#                same git tree hash) with the node's awk, which gates; every other awk the node
#                has is run too, informational only (never fails the part)
#   tag-line     tools/check-tag-line.sh at the cut: from the line's root (TAG_LINE_ROOT, required:
#                never a tag alone; unset, the part fails with rc 2) to the cut, every commit a public cut with one parent, the
#                cut before it; PRECUT, and main's release commit when RELEASE names it, not in the
#                cut's history; and the check's self-test (tools/test-check-tag-line.sh)
# Every part also reruns check-public-cut.sh on the cut (but checker-precut, whose subject must
# fail it), and checks Cargo.lock unchanged and the tree clean after. Every cargo step inside the
# repo gets --locked (a PATH shim; a caller passing --locked or --frozen itself gets nothing
# added). Planted and reproduced trees are `git archive` copies in GATE_TMP (default: beside the
# checkout, in the job's own directory), each with its own `git init` when the script needs one:
# never the checkout or its repository (a copy reads the repository's objects, through an alternate,
# for the history the text rule needs). Env: PART; EXPECT (optional: the sha the job must be at,
# the cut's); PRECUT (the pre-cut commit; from a carrier, or given); RELEASE and TAG_LINE_ROOT
# (tag-line). PUBLIC_CUT_ONTO from the environment is ignored: the parts give the cut's parent.
# The last line is `=== RESULT <part>: GREEN|RED`; the job fails with any step.
echo "=== public-cut gate part ${PART:-none}"
unset PUBLIC_CUT_ONTO
# the cut this gate checks (GATE_CUT): HEAD, or at a gate carrier (above) its first parent, with
# PRECUT from its second
GATE_CUT=$(git rev-parse -q --verify HEAD 2>/dev/null || echo none)
if [ "$(git log -1 --format=%s HEAD 2>/dev/null)" = "public-cut gate carrier" ]; then
  GC=$(git rev-parse HEAD); GC_CUT=$(git rev-parse -q --verify 'HEAD^1' || true)
  GC_PRE=$(git rev-parse -q --verify 'HEAD^2' || true); GC_3=$(git rev-parse -q --verify 'HEAD^3' || true)
  if [ -z "$GC_CUT" ] || [ -z "$GC_PRE" ] || [ -n "$GC_3" ] \
     || [ "$(git rev-parse 'HEAD^{tree}')" != "$(git rev-parse "$GC_CUT^{tree}")" ]; then
    echo "SETUP FAILED: the gate carrier $GC must have two parents, the cut (its tree the carrier's) and the pre-cut commit"; RC=1
  else
    if [ -n "${PRECUT:-}" ] && [ "$(git rev-parse -q --verify "$PRECUT^{commit}" || true)" != "$GC_PRE" ]; then
      echo "SETUP FAILED: PRECUT $PRECUT is not the carrier's second parent $GC_PRE"; RC=1
    fi
    PRECUT=$GC_PRE; GATE_CUT=$GC_CUT
    echo "gate carrier $GC: checking the cut $GC_CUT (the carrier's tree); PRECUT $GC_PRE"
  fi
fi
H=$GATE_CUT
if [ -n "${EXPECT:-}" ]; then
  if [ "$H" = "$EXPECT" ]; then echo "sha ok $H"; else echo "sha MISMATCH: $H, expected $EXPECT"; RC=1; fi
else
  echo "at $H"
fi
REPO=$PWD
GATE_TMP=${GATE_TMP:-$REPO/../public-cut-gate}
settings PART EXPECT PRECUT RELEASE TAG_LINE_ROOT GATE_TMP
mkdir -p "$GATE_TMP"
if [ "$(git log -1 --format=%s "$GATE_CUT" 2>/dev/null)" != "release: public cut" ]; then
  echo "$GATE_CUT is not a public cut (subject: $(git log -1 --format=%s "$GATE_CUT" 2>/dev/null)): run the gate at the cut commit or its carrier"; RC=1
fi
# the previous public cut: the cut's only parent, which the parts give tools/public-cut.sh as --onto
ONTO_PREV=$(git rev-parse -q --verify "$GATE_CUT^1" 2>/dev/null || echo none)
# need_precut: PRECUT is set and this checkout holds it, or say why not
need_precut() {
  if [ -z "${PRECUT:-}" ]; then echo "SETUP FAILED: PRECUT (the pre-cut release commit the cut was made from) is not set"; return 1; fi
  if ! git cat-file -e "$PRECUT^{commit}" 2>/dev/null; then
    echo "SETUP FAILED: the pre-cut commit $PRECUT is not in this checkout: run the part at a gate carrier (this file's header)"; return 1
  fi
}

# The engine's crate prefix and its forms, from the checker (it reads them from the cleared
# crates' names): this file spells none of them. MIX is the prefix in mixed case, for made-up bytes.
PX=$(eval "$(sh tools/check-public-cut.sh --print-config)"; printf '%s' "$ENGINE_PFX")
PC=$(eval "$(sh tools/check-public-cut.sh --print-config)"; printf '%s' "$ENGINE_CAMEL")
EC=$(eval "$(sh tools/check-public-cut.sh --print-config)"; printf '%s' "$ENGINE_CODE")
MIX=$(printf '%s' "$PX" | awk '{ s = ""; for (i = 1; i <= length($0); i++) { c = substr($0, i, 1); s = s (i % 2 == 0 ? toupper(c) : c) } print s }')
[ -n "$PX" ] && [ -n "$PC" ] && [ -n "$EC" ] || { echo "SETUP FAILED: the engine prefix not read from the checker"; RC=1; }
export PX

# cargo: --locked for every build step inside the repo
SHIM=$GATE_TMP/cargo-shim
mkdir -p "$SHIM"
REAL=$(command -v cargo || echo cargo)
cat > "$SHIM/cargo" <<EOS
#!/bin/sh
for a in "\$@"; do case "\$a" in --locked|--frozen) exec "$REAL" "\$@" ;; esac; done
case "\$PWD/" in
  "$REPO"/*)
    case "\$1" in
      build|test|check|clippy|tree|metadata|run|doc|bench) sub=\$1; shift; exec "$REAL" "\$sub" --locked "\$@" ;;
      nextest) if [ "\$2" = run ]; then shift 2; exec "$REAL" nextest run --locked "\$@"; fi ;;
    esac ;;
esac
exec "$REAL" "\$@"
EOS
chmod +x "$SHIM/cargo"
export PATH="$SHIM:$PATH"
# The target dir stays the runner's, as for tools/tests/full.sh: never K2_JOB_CACHE, whatever the
# job's --cache. Parts running side by side in one shared target reuse each other's test binaries,
# which hold the building job's checkout path (env!("CARGO_MANIFEST_DIR")), gone when it ends.
echo "target: ${CARGO_TARGET_DIR:-./target}"

# copy COMMIT DIR [git]: COMMIT's tree into DIR (a git archive), with its own repository and one
# commit on branch `gate`, a child of COMMIT with the same tree, when the third argument is `git`.
# COMMIT's history is read through an alternate, so check-public-cut.sh's text rule runs on it there
# as it does at the cut. Nothing is written to the checkout's repository.
copy() {
  mkdir -p "$2" && git archive "$1" | tar -x -C "$2" || { echo "SETUP FAILED: archive of $1"; return 1; }
  [ "${3:-}" = git ] || return 0
  par=$(git rev-parse --verify "$1^{commit}") && obj=$(cd "$(git rev-parse --git-path objects)" && pwd) \
    || { echo "SETUP FAILED: $1 or the objects directory not found"; return 1; }
  ( cd "$2" && git init -q -b gate && mkdir -p .git/objects/info && echo "$obj" > .git/objects/info/alternates && git add -A \
      && c=$(git -c user.name=gate -c user.email=gate@invalid commit-tree "$(git write-tree)" -p "$par" -m "gate copy") \
      && git update-ref HEAD "$c" ) \
    || { echo "SETUP FAILED: git init in $2"; return 1; }
  [ -z "$(cd "$2" && git status --porcelain)" ] || { echo "SETUP FAILED: $2 not clean"; return 1; }
}
# expect_block LABEL DIR PATTERN...: check-public-cut.sh on DIR exits 1 and names every PATTERN
expect_block() {
  lbl=$1; d=$2; shift 2
  out=$(sh "$d/tools/check-public-cut.sh" "$d" 2>&1); r=$?
  printf '%s\n' "$out" | grep -v '^check-public-cut: sources:' | grep -v "^check-public-cut: paths: vendor/$PX-[a-z]*/" | head -60
  echo "(sources findings: $(printf '%s\n' "$out" | grep -c '^check-public-cut: sources:'); vendor file findings: $(printf '%s\n' "$out" | grep -c "^check-public-cut: paths: vendor/$PX-[a-z]*/"))"
  printf '%s\n' "$out" | tail -1
  [ "$r" -eq 1 ] || { echo "PLANT $lbl: exit $r, expected 1"; return 1; }
  for p in "$@"; do printf '%s\n' "$out" | grep -qF -- "$p" || { echo "PLANT $lbl: not named: $p"; return 1; }; done
  echo "PLANT $lbl: blocked, every expected finding named"
}
# a plant under crates/base/Cargo.toml's [features] (lines separated by |)
under_features() { awk -v ins="$1" '{ print } /^\[features\]/ { n = split(ins, L, "|"); for (i = 1; i <= n; i++) print L[i] }' "$2"; }

# The text and dropped rules' plants. TP is a copy with its own base: commit X, then a commit recording X, so
# the only added lines are a plant's and every plant's finding is the only one. The terms and trees
# are read from the checker: this file must pass both rules too, so it doesn't spell them.
# expect_text LABEL DIR EXIT LINE...: check-public-cut.sh on DIR exits EXIT, and its findings are
# exactly the LINEs (whole lines); with EXIT 0, it says clean.
expect_text() {
  lbl=$1; d=$2; want=$3; shift 3
  out=$(sh "$d/tools/check-public-cut.sh" "$d" 2>&1); r=$?
  printf '%s\n' "$out" | sed "s|^|  [$lbl] |"
  [ "$r" -eq "$want" ] || { echo "PLANT $lbl: exit $r, expected $want"; return 1; }
  n=$(printf '%s\n' "$out" | grep '^check-public-cut: ' | grep -vc '^check-public-cut: \(BLOCKED\|clean\)')
  [ "$n" -eq $# ] || { echo "PLANT $lbl: $n finding(s), expected $#"; return 1; }
  for p in "$@"; do printf '%s\n' "$out" | grep -qxF -- "$p" || { echo "PLANT $lbl: no line: $p"; return 1; }; done
  if [ "$want" -eq 0 ]; then printf '%s\n' "$out" | grep -q '^check-public-cut: clean' || { echo "PLANT $lbl: not clean"; return 1; }; fi
  echo "PLANT $lbl: exit $r, exactly the expected finding(s)"
}
tp_commit() { ( cd "$D" && git add -A && git -c user.name=gate -c user.email=gate@invalid -c commit.gpgsign=false commit -qm "$1" ) || { echo "SETUP FAILED: commit in $D"; return 1; }; }
tp_new() { D=$GATE_TMP/text-$1; rm -rf "$D"; cp -R "$TP" "$D" || { echo "SETUP FAILED: copy to $D"; return 1; }; }
# tp_line FILE TEXT: append a line to FILE; L is its number
tp_line() { printf '%s\n' "$2" >> "$D/$1" && L=$(wc -l < "$D/$1" | tr -d ' '); }
tp_rebase() { printf '%s\n' "$(cd "$D" && git rev-parse HEAD)" > "$D/$TEXT_BASE"; }
# text_reset DIR: DIR (a git copy) made the text plants' base: its exceptions emptied, first-public
# mode off (TEXT_FIRST comments only, whatever the cut sets: tp_first_public turns it on in its own
# copy) and its text base its own commit, so the only added lines are a plant's
text_reset() {
  D=$1
  printf '# none\n' > "$D/$TEXT_EXCEPTIONS"
  printf '# Off in the text plants'"'"' copy (comments only).\n' > "$D/$TEXT_FIRST"
  tp_commit "base" && tp_rebase && tp_commit "base recorded"
}
text_start() {
  TP=$GATE_TMP/text-start; rm -rf "$TP"
  copy "$GATE_CUT" "$TP" git || return 1
  eval "$(sh "$TP/tools/check-public-cut.sh" --print-config)"
  TA=$(printf '%s\n' "$TEXT_TERMS" | tr '|' '\n' | awk 'NF == 1' | sed -n 1p)
  TB=$(printf '%s\n' "$TEXT_TERMS" | tr '|' '\n' | awk 'NF == 1' | sed -n 2p)
  TM=$(printf '%s\n' "$TEXT_TERMS" | tr '|' '\n' | awk 'NF == 2' | sed -n 1p)
  [ -n "$TA" ] && [ -n "$TB" ] && [ -n "$TM" ] || { echo "SETUP FAILED: terms not read from the checker"; return 1; }
  T1=$(printf '%s\n' $DROPPED_TREES | sed -n 1p); T2=$(printf '%s\n' $DROPPED_TREES | sed -n 2p)
  [ -n "$T1" ] && [ -n "$T2" ] && [ "$T1" != "$T2" ] || { echo "SETUP FAILED: two trees not read from the checker"; return 1; }
  text_reset "$TP" || return 1
  expect_text start "$D" 0
}
FIND="check-public-cut: text:"
RECORD="record the previous host release's pre-cut commit (tools/README.md, \"The public cut\")"
UPDATE="update it to the previous host release's pre-cut commit (tools/README.md, \"The public cut\")"
tp_md() { tp_new md && tp_line docs/POSITIONS.md "A planted line with $TA in it." && tp_commit plant && expect_text md "$D" 1 "$FIND docs/POSITIONS.md:$L: $TA"; }
tp_comment() { tp_new comment && tp_line crates/base/src/lib.rs "// a planted comment: $TB" && tp_commit plant && expect_text comment "$D" 1 "$FIND crates/base/src/lib.rs:$L: $TB"; }
tp_test_name() { tp_new test-name && tp_line crates/base/src/lib.rs "fn $(printf '%s' "$TM" | tr ' ' _)_planted() {}" && tp_commit plant && expect_text test-name "$D" 1 "$FIND crates/base/src/lib.rs:$L: $TM"; }
tp_wrap() {
  tp_new wrap && tp_line docs/POSITIONS.md "A planted line ending ${TM%% *}" && tp_line docs/POSITIONS.md "${TM#* } and the next." && tp_commit plant \
    && expect_text wrap "$D" 1 "$FIND docs/POSITIONS.md:$L: $TM"
}
# the same line is blocked while it is added, and passes once the base has it: a line beside it added
tp_not_added() {
  tp_new not-added && tp_line docs/POSITIONS.md "A planted line with $TA in it." && N=$L && tp_commit plant \
    && expect_text not-added-while-added "$D" 1 "$FIND docs/POSITIONS.md:$N: $TA" \
    && tp_rebase && tp_line docs/POSITIONS.md "A plain line beside it." && tp_commit "base moved" \
    && [ "$(sed -n "${N}p" "$D/docs/POSITIONS.md")" = "A planted line with $TA in it." ] \
    && expect_text not-added "$D" 0
}
# an entry passes its own line, and not another line of that file with the same term
tp_exception() {
  tp_new exception && tp_line docs/POSITIONS.md "The reviewed line: $TA." && tp_line docs/POSITIONS.md "Another line: $TA." \
    && printf 'docs/POSITIONS.md: The reviewed line: %s.\n' "$TA" >> "$D/$TEXT_EXCEPTIONS" && tp_commit plant \
    && expect_text exception-other-line "$D" 1 "$FIND docs/POSITIONS.md:$L: $TA" \
    && sed '$d' "$D/docs/POSITIONS.md" > "$D/positions.tmp" && mv "$D/positions.tmp" "$D/docs/POSITIONS.md" && tp_commit "only the reviewed line" \
    && expect_text exception-covered "$D" 0
}
# an entry quoting a vendored line is set aside by the labels rule, as vendor/ is; one quoting a
# kept line is not (both the entry and the line are found)
tp_exception_label() {
  tp_new exception-label-vendor && tp_line vendor/yrs/PLANTED.md "A planted line with $TA, K-AB-1." \
    && printf 'vendor/yrs/PLANTED.md: A planted line with %s, K-AB-1.\n' "$TA" >> "$D/$TEXT_EXCEPTIONS" && tp_commit plant \
    && expect_text exception-label-vendor "$D" 0 \
    && tp_new exception-label-kit && tp_line docs/POSITIONS.md "A planted line with $TA, K-AB-1." && N=$L \
    && tp_line "$TEXT_EXCEPTIONS" "docs/POSITIONS.md: A planted line with $TA, K-AB-1." && tp_commit plant \
    && expect_text exception-label-kit "$D" 1 "check-public-cut: labels: docs/POSITIONS.md:$N: requirement id" \
      "check-public-cut: labels: $TEXT_EXCEPTIONS:$L: requirement id"
}
tp_exception_stale() {
  tp_new exception-stale && tp_line "$TEXT_EXCEPTIONS" "docs/POSITIONS.md: a line nobody added" && tp_commit plant \
    && expect_text exception-stale "$D" 1 "$FIND $TEXT_EXCEPTIONS:$L: no added line with a term matches this entry"
}
# each reviewed line of the checkout's exception list is covered exactly: in its own copy, the
# line is taken out of the base and added back, its entry listed (clean); then the line is
# changed at its end, so the entry blocks as stale and the changed line is found (both, alone)
tp_exceptions_exact() {
  tx_n=0
  while IFS= read -r tx_ent; do
    case $tx_ent in ''|'#'*) continue ;; esac
    tx_n=$((tx_n + 1)); tx_f=${tx_ent%%: *}; tx_t=${tx_ent#*: }
    tp_new "exception-exact-$tx_n" || return 1
    [ -f "$D/$tx_f" ] || { echo "PLANT exception-exact-$tx_n: $tx_f not in the cut"; return 1; }
    tx_l=$(awk -v t="$tx_t" '{ s = $0; sub(/^[ \t]+/, "", s); sub(/[ \t]+$/, "", s) } s == t { print NR; exit }' "$D/$tx_f")
    [ -n "$tx_l" ] || { echo "PLANT exception-exact-$tx_n: no line of $tx_f is the entry's text"; return 1; }
    sed -n "${tx_l}p" "$D/$tx_f" > "$GATE_TMP/tx-line"
    awk -v n="$tx_l" 'NR != n' "$D/$tx_f" > "$GATE_TMP/tx-file" && cat "$GATE_TMP/tx-file" > "$D/$tx_f"
    tp_commit "without the reviewed line" && tp_rebase && tp_commit "base without it" || return 1
    awk -v n="$tx_l" -v f="$GATE_TMP/tx-line" 'NR == n { while ((getline x < f) > 0) print x } { print } END { if (NR < n) while ((getline x < f) > 0) print x }' \
      "$D/$tx_f" > "$GATE_TMP/tx-file" && cat "$GATE_TMP/tx-file" > "$D/$tx_f"
    printf '%s\n' "$tx_ent" >> "$D/$TEXT_EXCEPTIONS"; tx_e=$(wc -l < "$D/$TEXT_EXCEPTIONS" | tr -d ' ')
    tp_commit "the reviewed line back" && expect_text "exception-exact-$tx_n-covered" "$D" 0 || return 1
    sed "${tx_l}s/\$/ x/" "$D/$tx_f" > "$GATE_TMP/tx-file" && cat "$GATE_TMP/tx-file" > "$D/$tx_f" && tp_commit "the line changed" || return 1
    tx_out=$(sh "$D/tools/check-public-cut.sh" "$D" 2>&1); tx_r=$?
    tx_k=$(printf '%s\n' "$tx_out" | grep '^check-public-cut: ' | grep -vc '^check-public-cut: \(BLOCKED\|clean\)')
    if [ "$tx_r" -eq 1 ] && [ "$tx_k" -eq 2 ] \
      && printf '%s\n' "$tx_out" | grep -q "^$FIND $tx_f:$tx_l: " \
      && printf '%s\n' "$tx_out" | grep -qxF "$FIND $TEXT_EXCEPTIONS:$tx_e: no added line with a term matches this entry"; then
      echo "PLANT exception-exact-$tx_n-changed: $tx_f:$tx_l changed, blocked twice (the line, the stale entry)"
    else
      printf '%s\n' "$tx_out" | sed "s|^|  [exception-exact-$tx_n-changed] |"
      echo "PLANT exception-exact-$tx_n-changed: exit $tx_r, $tx_k finding(s); expected exit 1, the line and the stale entry"; return 1
    fi
  done < "$REPO/$TEXT_EXCEPTIONS"
  [ "$tx_n" -gt 0 ] || echo "PLANT exceptions-exact: no reviewed line listed (nothing to check)"
}
# first-public mode: a native file the text base already holds (so the usual scan never sees it)
# is judged whole as added from the previous public cut, so a planted word in it is caught; with
# the mode off (TEXT_FIRST comments only) it isn't, the control
tp_first_public() {
  tp_new first-public && prev=$(cd "$D" && git rev-parse HEAD) \
    && tp_line crates/base/src/planted_native.rs "// a planted native line: the $TK path" && tp_commit "a native file" \
    && tp_rebase && tp_commit "base recorded" && expect_text first-public-off "$D" 0 \
    && printf '%s\n' "$prev" > "$D/$TEXT_FIRST" && tp_commit "first-public mode" \
    && expect_text first-public "$D" 1 "$FIND crates/base/src/planted_native.rs:1: $TK"
}
tp_first_public_bad() {
  tp_new first-public-bad && printf '%s\n' abc123 > "$D/$TEXT_FIRST" && tp_commit plant \
    && expect_text first-public-bad "$D" 1 "$FIND $TEXT_FIRST: not one full commit sha: record the previous host release's public cut (tools/README.md, \"The public cut\")"
}
# a cut in first-public mode, one reviewed line in its exceptions, is clean; the text plants' base
# made from it (text_reset) is clean too, its mode off. With the mode left on there, the base, its
# exceptions emptied, would find the reviewed line, and every text plant one finding too many
tp_start_first_public() {
  X=$GATE_TMP/text-first-cut; rm -rf "$X" "$X-start"
  copy "$GATE_CUT" "$X" git || return 1
  prev=$(cd "$X" && git rev-parse HEAD) && D=$X && tp_line docs/POSITIONS.md "The reviewed line: $TA." \
    && printf 'docs/POSITIONS.md: The reviewed line: %s.\n' "$TA" > "$D/$TEXT_EXCEPTIONS" \
    && printf '%s\n' "$prev" > "$D/$TEXT_FIRST" && tp_commit "a cut in first-public mode" \
    && expect_text start-first-public-cut "$D" 0 \
    && ( cd "$X" && copy HEAD "$X-start" git ) && text_reset "$X-start" \
    && expect_text start-first-public "$D" 0
}
tp_own_script() { tp_new own-script && tp_line tools/check-public-cut.sh "# a planted comment: $TA" && tp_commit plant && expect_text own-script "$D" 1 "$FIND tools/check-public-cut.sh:$L: $TA"; }
tp_base_missing() { tp_new base-missing && rm -f "$D/$TEXT_BASE" && tp_commit plant && expect_text base-missing "$D" 1 "$FIND $TEXT_BASE: missing or not tracked: $RECORD"; }
tp_base_short() { tp_new base-short && printf '%s\n' abc123 > "$D/$TEXT_BASE" && tp_commit plant && expect_text base-short "$D" 1 "$FIND $TEXT_BASE: not one full commit sha: $RECORD"; }
# a commit of this repository that HEAD doesn't descend from
tp_base_foreign() {
  tp_new base-foreign && side=$(cd "$D" && git -c user.name=gate -c user.email=gate@invalid commit-tree 'HEAD^{tree}' -m side) && [ -n "$side" ] \
    && printf '%s\n' "$side" > "$D/$TEXT_BASE" && tp_commit plant \
    && expect_text base-foreign "$D" 1 "$FIND $TEXT_BASE: $side is not an ancestor of HEAD: $UPDATE"
}
# the removed trees: a file under each, and references to them, read from the checker's config
tp_dropped_file() {
  tp_new dropped-file && mkdir -p "$D/$T1" && tp_line "$T1/planted.rs" "// planted" && tp_commit plant \
    && expect_text dropped-file "$D" 1 "check-public-cut: dropped: $T1/planted.rs (under $T1, which the cut removes)"
}
tp_dropped_file2() {
  tp_new dropped-file2 && mkdir -p "$D/$T2" && tp_line "$T2/planted.sh" "# planted" && tp_commit plant \
    && expect_text dropped-file2 "$D" 1 "check-public-cut: dropped: $T2/planted.sh (under $T2, which the cut removes)"
}
tp_dropped_untracked() {
  tp_new dropped-untracked && mkdir -p "$D/$T1" && tp_line "$T1/planted.txt" "planted" \
    && (cd "$D" && git status --porcelain --untracked-files=all | grep -q planted.txt) \
    && expect_text dropped-untracked "$D" 1 "check-public-cut: dropped: $T1 exists (a tree the cut removes)"
}
tp_dropped_ref_doc() { tp_new dropped-ref-doc && tp_line docs/POSITIONS.md "Run sh $T1/planted.sh to see it." && tp_commit plant && expect_text dropped-ref-doc "$D" 1 "check-public-cut: dropped: docs/POSITIONS.md:$L: names a tree the cut removes"; }
tp_dropped_ref_script() { tp_new dropped-ref-script && tp_line tools/test-bundle.sh "python3 \$ROOT/$T2/planted.py" && tp_commit plant && expect_text dropped-ref-script "$D" 1 "check-public-cut: dropped: tools/test-bundle.sh:$L: names a tree the cut removes"; }
tp_dropped_ref_manifest() {
  tp_new dropped-ref-manifest && awk -v t="$T1" '{ print } /^exclude = \[/ { print "  \"" t "\"," }' "$TP/Cargo.toml" > "$D/Cargo.toml" && tp_commit plant \
    && L=$(grep -n "^  \"$T1\",\$" "$D/Cargo.toml" | cut -d: -f1) && [ -n "$L" ] \
    && expect_text dropped-ref-manifest "$D" 1 "check-public-cut: dropped: Cargo.toml:$L: names a tree the cut removes"
}
tp_dropped_ref_changelog() { tp_new dropped-ref-changelog && tp_line CHANGELOG.md "A planted note on $T1/planted.rs." && tp_commit plant && expect_text dropped-ref-changelog "$D" 0; }
tp_marker_left() {
  m="<!-- public-cut: drop-""begin -->"
  tp_new marker-left && tp_line docs/POSITIONS.md "$m" && tp_commit plant \
    && expect_text marker-left "$D" 1 "check-public-cut: tooling: docs/POSITIONS.md:$L:$m (a marker the cut must drop)"
}
# the text rule reads prose: code tokens pass, their words in a comment, a string, a test name or a
# .md block (TK, TO and TU are spelled in pieces, as this file must pass the rule too)
TK=pan''ic; TO=over''flow; TU="us""ed to"; RSF=crates/base/src/lib.rs; TSF=client/src/hunk.ts
tp_code_passes() {
  tp_new code-passes && tp_line "$RSF" "fn planted_call() { $TK!(\"x\"); }" && tp_line "$RSF" "#[should_$TK]" && tp_line "$RSF" "fn planted_path() { let _ = std::$TK::catch_unwind(|| 1u8.${TO}ing_add(1)); }" \
    && tp_line "$RSF" "// a planted comment" && tp_line "$TSF" "const planted = e.style.$TO;" && tp_commit plant && expect_text code-passes "$D" 0
}
tp_code_comment() {
  tp_new code-comment && tp_line "$RSF" "// this $TU $TK" && tp_commit plant \
    && expect_text code-comment "$D" 1 "$FIND $RSF:$L: $TU" "$FIND $RSF:$L: $TK"
}
# the macro's token goes, and what its string says still counts: not the term $TK, the other two
tp_code_string() {
  tp_new code-string && tp_line "$RSF" "fn planted_call() { $TK!(\"this $TU $TB\"); }" && tp_commit plant \
    && expect_text code-string "$D" 1 "$FIND $RSF:$L: $TU" "$FIND $RSF:$L: $TB"
}
tp_code_string_token() { tp_new code-string-token && tp_line "$RSF" "const PLANTED: &str = \"see $TK!(\";" && tp_commit plant && expect_text code-string-token "$D" 1 "$FIND $RSF:$L: $TK"; }
tp_code_ts_string() { tp_new code-ts-string && tp_line "$TSF" "const planted = 'a $TK!( here';" && tp_commit plant && expect_text code-ts-string "$D" 1 "$FIND $TSF:$L: $TK"; }
tp_code_md() { tp_new code-md && tp_line docs/POSITIONS.md "$TK!(\"x\")" && tp_commit plant && expect_text code-md "$D" 1 "$FIND docs/POSITIONS.md:$L: $TK"; }
tp_code_test_name() { tp_new code-test-name && tp_line "$RSF" "fn ${TK}s_on_planted() {}" && tp_commit plant && expect_text code-test-name "$D" 1 "$FIND $RSF:$L: $TK"; }
tp_code_plain_word() { tp_new code-plain-word && tp_line "$RSF" "    and a $TO in a wrapped literal\"," && tp_commit plant && expect_text code-plain-word "$D" 1 "$FIND $RSF:$L: $TO"; }
# the native engine's type and method names in prose (a comment, a code span in it, a Markdown
# line) are refused; the reference model's crates' earlier names (PUBLIC_ENGINE_CRATES_RETIRED)
# stay allowed as text
tp_engine_name() {
  tp_new engine-name && tp_line crates/base/src/lib.rs "// a planted comment: an engine type (\`${PC}Planted::run\`)" && tp_commit plant \
    && expect_text engine-name "$D" 1 "check-public-cut: labels: crates/base/src/lib.rs:$L: engine name in prose" \
      "check-public-cut: prefix: crates/base/src/lib.rs:$L: an engine-prefixed name"
}
tp_engine_name_md() {
  tp_new engine-name-md && tp_line docs/POSITIONS.md "A planted line: the engine's ${PC}Planted keeps its records." && tp_commit plant \
    && expect_text engine-name-md "$D" 1 "check-public-cut: labels: docs/POSITIONS.md:$L: engine name in prose" \
      "check-public-cut: prefix: docs/POSITIONS.md:$L: an engine-prefixed name"
}
tp_engine_model_allowed() {
  r1=${PUBLIC_ENGINE_CRATES_RETIRED%% *}; r3=${PUBLIC_ENGINE_CRATES_RETIRED##* }; r2=${PUBLIC_ENGINE_CRATES_RETIRED#* }; r2=${r2%% *}
  u1=$(printf '%s' "$r1" | tr - _)
  [ -n "$r1" ] && [ "$r1" != "$r3" ] || { echo "SETUP FAILED: no retired names read from the checker"; return 1; }
  tp_new engine-model-allowed && tp_line CHANGELOG.md "- A planted history line: the reference model under its earlier names (\`$u1::Model\`, \`$r2\`, \`$r3\`)." \
    && tp_line crates/base/src/lib.rs "// a planted comment: the kit's \`native_${ENGINE_PROSE_IDENT:-planted}\`" \
    && tp_commit plant && expect_text engine-model-allowed "$D" 0
}
# the prefix rule: no engine prefix in any case form but the cleared crates, a whole engine code
# and the counted literals at their sites. A stray snake_case identifier beside a valid code is
# caught (by the sources rule too, as an engine crate's name; the code passes), as are a stray CamelCase type and a file name; codes alone, in code,
# a doc and a golden's file name (the explain goldens are named so), pass. A counted literal
# copied anywhere else is caught, and so is an extra copy at its own site (the count).
tp_prefix_ident() {
  tp_new prefix-ident && tp_line crates/base/src/lib.rs "pub(crate) fn planted() -> &'static str { let ${PX}_stray = \"${EC}561\"; ${PX}_stray }" && tp_commit plant \
    && expect_text prefix-ident "$D" 1 "check-public-cut: prefix: crates/base/src/lib.rs:$L: an engine-prefixed name" \
      "check-public-cut: sources: crates/base/src/lib.rs:$L: names ${PX}_stray"
}
tp_prefix_type() {
  tp_new prefix-type && tp_line crates/base/src/lib.rs "pub(crate) struct ${PC}Stray;" && tp_commit plant \
    && expect_text prefix-type "$D" 1 "check-public-cut: prefix: crates/base/src/lib.rs:$L: an engine-prefixed name"
}
tp_prefix_file_name() {
  tp_new prefix-file-name && tp_line "docs/$PC.md" "A planted file." && tp_commit plant \
    && expect_text prefix-file-name "$D" 1 "check-public-cut: prefix: docs/$PC.md: an engine-prefixed name in the file name"
}
tp_prefix_code_passes() {
  tp_new prefix-code-passes && tp_line crates/base/src/lib.rs "pub(crate) const PLANTED: &str = \"${EC}561\";" \
    && tp_line docs/POSITIONS.md "A planted line citing ${EC}561, and ${EC}1008 (the engine's codes)." \
    && mkdir -p "$D/crates/base/tests/golden/errors/explain" && tp_line "crates/base/tests/golden/errors/explain/${EC}561.txt" "id: ${EC}561" \
    && tp_commit plant && expect_text prefix-code-passes "$D" 0
}
tp_prefix_counted_elsewhere() {
  tp_new prefix-counted-elsewhere && tp_line crates/base/src/lib.rs "pub(crate) const PLANTED: &str = \"${EC}\";" && tp_commit plant \
    && expect_text prefix-counted-elsewhere "$D" 1 "check-public-cut: prefix: crates/base/src/lib.rs:$L: an engine-prefixed name"
}
tp_prefix_counted_extra() {
  tp_new prefix-counted-extra && tp_line crates/base/src/errors/mod.rs "pub const PLANTED: &str = \"${EC}\";" && tp_commit plant \
    && expect_text prefix-counted-extra "$D" 1 "check-public-cut: prefix: crates/base/src/errors/mod.rs: the counted literal 2 holds 2 time(s), the allowance is 1"
}
tp_prefix_stamp_elsewhere() {
  tp_new prefix-stamp-elsewhere && tp_line crates/base/src/lib.rs "pub(crate) const PLANTED: &str = \"${PX}\";" && tp_commit plant \
    && expect_text prefix-stamp-elsewhere "$D" 1 "check-public-cut: prefix: crates/base/src/lib.rs:$L: an engine-prefixed name"
}
# a vendored tree's prose naming an engine crate outside the allowlist is caught, but for the
# lines VENDOR_PROSE_ALLOWED counts (file and sha256): a new such line is caught, and so is an
# allowed line gone (reworded or removed), so the allowance can't outlive its lines. With no row
# (none today), the new line goes in the first vendored crate's lib.rs, and the gone line is a
# row planted in the copy's checker that names a line no vendored file holds
tp_vendor_prose_new() {
  vf=$(printf '%s\n' "$VENDOR_PROSE_ALLOWED" | sed -n 1p | cut -d'|' -f1)
  [ -n "$vf" ] || vf=$(cd "$TP" && git ls-files 'vendor/*/src/lib.rs' | sed -n 1p)
  tp_new vendor-prose-new && tp_line "$vf" "// a planted comment on $PX-planted" && tp_commit plant \
    && expect_text vendor-prose-new "$D" 1 "check-public-cut: sources: $vf:$L: names $PX-planted"
}
tp_vendor_prose_gone() {
  vf=$(printf '%s\n' "$VENDOR_PROSE_ALLOWED" | sed -n 1p | cut -d'|' -f1); vs=$(printf '%s\n' "$VENDOR_PROSE_ALLOWED" | sed -n 1p | cut -d'|' -f2)
  tp_new vendor-prose-gone || return 1
  if [ -z "$vf" ]; then
    vf=$(cd "$D" && git ls-files 'vendor/*/src/lib.rs' | sed -n 1p); vs=$(printf '%064d' 0)
    grep -qx 'VENDOR_PROSE_ALLOWED=""' "$D/tools/check-public-cut.sh" || { echo "SETUP FAILED: no empty VENDOR_PROSE_ALLOWED in the copy's checker"; return 1; }
    sed "s#^VENDOR_PROSE_ALLOWED=\"\"\$#VENDOR_PROSE_ALLOWED=\"$vf|$vs|1\"#" "$D/tools/check-public-cut.sh" > "$D/vp.tmp" \
      && cat "$D/vp.tmp" > "$D/tools/check-public-cut.sh" && rm -f "$D/vp.tmp" && tp_commit plant \
      && expect_text vendor-prose-gone "$D" 1 "check-public-cut: sources: VENDOR_PROSE_ALLOWED: the allowed line in $vf (sha256 $vs) holds 0 time(s), the allowance is 1: remove the row once the line is reworded"
    return
  fi
  vn=$(grep -nE "$PX[-_][a-z]" "$D/$vf" | grep -vE "$PX[-_](model|order|reg)([^a-z_-]|$)" | sed -n 1p | cut -d: -f1)
  [ -n "$vn" ] || { echo "SETUP FAILED: no allowed line found in $vf"; return 1; }
  sed "${vn}d" "$D/$vf" > "$D/vp.tmp" && mv "$D/vp.tmp" "$D/$vf" && tp_commit plant \
    && expect_text vendor-prose-gone "$D" 1 "check-public-cut: sources: VENDOR_PROSE_ALLOWED: the allowed line in $vf (sha256 $vs) holds 0 time(s), the allowance is 1: remove the row once the line is reworded"
}
# the engine-dep rule: the native engine (REGISTRY_ENGINE, read from the checker) only as an
# optional dependency pinned exactly, enabled by its one feature, none of its features asked for,
# its lock entry from crates.io with a checksum, and never vendored; each plant is caught alone
# tp_engine_dep_line: the line number of the engine's declaration in the copy's kit manifest
tp_engine_dep_line() { grep -n "^$REGISTRY_ENGINE = " "$D/crates/base/Cargo.toml" | cut -d: -f1; }
EDF="check-public-cut: engine-dep:"
tp_engine_dep_not_optional() {
  tp_new engine-dep-not-optional && N=$(tp_engine_dep_line) && [ -n "$N" ] \
    && sed "${N}s/, optional = true//" "$D/crates/base/Cargo.toml" > "$D/ed.tmp" && mv "$D/ed.tmp" "$D/crates/base/Cargo.toml" && tp_commit plant \
    && expect_text engine-dep-not-optional "$D" 1 "$EDF crates/base/Cargo.toml:$N: [dependencies] $REGISTRY_ENGINE: not { version = \"=X.Y.Z\", optional = true }"
}
tp_engine_dep_not_exact() {
  tp_new engine-dep-not-exact && N=$(tp_engine_dep_line) && [ -n "$N" ] \
    && sed "${N}s/version = \"=/version = \"/" "$D/crates/base/Cargo.toml" > "$D/ed.tmp" && mv "$D/ed.tmp" "$D/crates/base/Cargo.toml" && tp_commit plant \
    && expect_text engine-dep-not-exact "$D" 1 "$EDF crates/base/Cargo.toml:$N: [dependencies] $REGISTRY_ENGINE: not { version = \"=X.Y.Z\", optional = true }"
}
tp_engine_dep_refused() {
  rf=${REGISTRY_ENGINE_REFUSED%% *}
  tp_new engine-dep-refused && under_features "planted-x = [\"$REGISTRY_ENGINE_FEATURE\", \"$REGISTRY_ENGINE/$rf\"]" "$TP/crates/base/Cargo.toml" > "$D/crates/base/Cargo.toml" \
    && N=$(grep -n '^planted-x = ' "$D/crates/base/Cargo.toml" | cut -d: -f1) && tp_commit plant \
    && expect_text engine-dep-refused "$D" 1 "$EDF crates/base/Cargo.toml:$N: [features] names $rf, a feature of $REGISTRY_ENGINE the cut never asks for" \
      "$EDF crates/base/Cargo.toml:$N: [features] planted-x: asks for a feature of $REGISTRY_ENGINE"
}
# the last refused feature too (the first is above): the engine's testing-only shortcut checks
tp_engine_dep_refused_last() {
  rf=${REGISTRY_ENGINE_REFUSED##* }
  [ "$rf" != "${REGISTRY_ENGINE_REFUSED%% *}" ] || { echo "SETUP FAILED: one refused feature only ($REGISTRY_ENGINE_REFUSED)"; return 1; }
  tp_new engine-dep-refused-last && under_features "planted-v = [\"$REGISTRY_ENGINE_FEATURE\", \"$REGISTRY_ENGINE/$rf\"]" "$TP/crates/base/Cargo.toml" > "$D/crates/base/Cargo.toml" \
    && N=$(grep -n '^planted-v = ' "$D/crates/base/Cargo.toml" | cut -d: -f1) && tp_commit plant \
    && expect_text engine-dep-refused-last "$D" 1 "$EDF crates/base/Cargo.toml:$N: [features] names $rf, a feature of $REGISTRY_ENGINE the cut never asks for" \
      "$EDF crates/base/Cargo.toml:$N: [features] planted-v: asks for a feature of $REGISTRY_ENGINE"
}
tp_engine_dep_other_feature() {
  tp_new engine-dep-other-feature && under_features "planted-y = [\"dep:$REGISTRY_ENGINE\"]" "$TP/crates/base/Cargo.toml" > "$D/crates/base/Cargo.toml" \
    && N=$(grep -n '^planted-y = ' "$D/crates/base/Cargo.toml" | cut -d: -f1) && tp_commit plant \
    && expect_text engine-dep-other-feature "$D" 1 "$EDF crates/base/Cargo.toml:$N: [features] planted-y: enables $REGISTRY_ENGINE, which only $REGISTRY_ENGINE_FEATURE may"
}
tp_engine_dep_lock_checksum() {
  tp_new engine-dep-lock-checksum || return 1
  pv=$(sed -n "s/^$REGISTRY_ENGINE = { version = \"=\\([0-9.]*\\)\", optional = true }\$/\\1/p" "$D/crates/base/Cargo.toml")
  [ -n "$pv" ] || { echo "SETUP FAILED: no pinned $REGISTRY_ENGINE in the copy's kit manifest"; return 1; }
  awk -v n="name = \"$REGISTRY_ENGINE\"" '$0 == n { e = 1 } /^\[\[package\]\]/ { e = 0 } e && /^checksum = / { next } { print }' "$D/Cargo.lock" > "$D/ed.tmp" \
    && ! cmp -s "$D/ed.tmp" "$D/Cargo.lock" && mv "$D/ed.tmp" "$D/Cargo.lock" && tp_commit plant \
    && expect_text engine-dep-lock-checksum "$D" 1 "$EDF Cargo.lock: $REGISTRY_ENGINE is not $pv from crates.io with a checksum"
}
# a vendor directory of the engine's workspace that PUBLIC_ENGINE_CRATES doesn't name is refused
# (engine-dep), alone
tp_engine_dep_vendored_unlisted() {
  tp_new engine-dep-vendored-unlisted && mkdir -p "$D/vendor/$REGISTRY_ENGINE-planted" && tp_line "vendor/$REGISTRY_ENGINE-planted/README.md" "A planted vendored engine crate." && tp_commit plant \
    && expect_text engine-dep-vendored-unlisted "$D" 1 "$EDF vendor/$REGISTRY_ENGINE-planted exists (an engine crate outside PUBLIC_ENGINE_CRATES)"
}
# a reference model crate's earlier name as a directory is refused (paths: its file and the
# directory), though its name passes as text
tp_retired_name_as_dir() {
  rt=${PUBLIC_ENGINE_CRATES_RETIRED%% *}
  [ -n "$rt" ] || { echo "SETUP FAILED: no retired name read from the checker"; return 1; }
  tp_new retired-name-as-dir && mkdir -p "$D/vendor/$rt" && tp_line "vendor/$rt/README.md" "A planted directory under an earlier name." && tp_commit plant \
    && expect_text retired-name-as-dir "$D" 1 "check-public-cut: paths: vendor/$rt/README.md (engine-only path component $rt)" \
      "check-public-cut: paths: vendor/$rt exists (engine-only vendor directory)"
}
tp_engine_dep_vendored() {
  tp_new engine-dep-vendored && mkdir -p "$D/vendor/$REGISTRY_ENGINE" && tp_line "vendor/$REGISTRY_ENGINE/README.md" "A planted vendored engine." && tp_commit plant \
    && expect_text engine-dep-vendored "$D" 1 "$EDF vendor/$REGISTRY_ENGINE exists (the kit vendors no engine: the cut takes it from crates.io)"
}
# a dropped test module's `mod` line left in its parent (the first .rs file DROPPED_FILES names)
tp_dropped_mod_left() {
  dr=$(printf '%s\n' $DROPPED_FILES | grep '\.rs$' | sed -n 1p); dm=$(basename "$dr" .rs); dp=$(dirname "$dr").rs
  [ -n "$dr" ] && [ -f "$TP/$dp" ] || { echo "SETUP FAILED: no dropped .rs file with a parent DIR.rs in DROPPED_FILES"; return 1; }
  tp_new dropped-mod-left && tp_line "$dp" "mod $dm;" && tp_commit plant \
    && expect_text dropped-mod-left "$D" 1 "check-public-cut: dropped: $dp:$L: declares mod $dm, a file the cut removes"
}
# the engine's method and mechanism words in prose: a method in a comment's code span, and a
# mechanism in a Markdown line, are refused. The words come from outside the tree
# (check-public-cut.sh, ENGINE_PROSE_WORDS); the plants use the first of each kind, so the gate
# never names them. With none (a public cut's own copy, run with no private words) both plants
# are skipped and the clean copy must carry the checker's note that the words are off.
tp_engine_method() {
  if [ "${ENGINE_PROSE_SET:-0}" != 1 ]; then tp_engine_words_off engine-method; return; fi
  tp_new engine-method && tp_line crates/base/src/lib.rs "// a planted comment: an engine method (\`$ENGINE_PROSE_IDENT\`)" && tp_commit plant \
    && expect_text engine-method "$D" 1 "check-public-cut: labels: crates/base/src/lib.rs:$L: engine name in prose"
}
tp_engine_mechanism_md() {
  if [ "${ENGINE_PROSE_SET:-0}" != 1 ]; then tp_engine_words_off engine-mechanism-md; return; fi
  tp_new engine-mechanism-md && tp_line docs/POSITIONS.md "A planted line: the engine's $ENGINE_PROSE_PHRASE guards its state." && tp_commit plant \
    && expect_text engine-mechanism-md "$D" 1 "check-public-cut: labels: docs/POSITIONS.md:$L: engine name in prose"
}
# no words set: the clean copy passes and its run carries the note that the words are off
tp_engine_words_off() {
  out=$(sh "$TP/tools/check-public-cut.sh" "$TP" 2>&1); r=$?
  [ "$r" -eq 0 ] || { echo "PLANT $1: no words set, the clean copy exited $r"; return 1; }
  printf '%s\n' "$out" | grep -q '^check-public-cut (note): no engine prose words set' \
    || { echo "PLANT $1: no words set, and no note that the words are off"; return 1; }
  echo "PLANT $1: skipped: no engine prose words set (a public cut's copy); the checker says so"
}
# text_plants STEP: every plant, each run by STEP LABEL CMD (timed gates, info_step doesn't)
text_plants() {
  "$1" plant_text_md tp_md; "$1" plant_text_comment tp_comment; "$1" plant_text_test_name tp_test_name; "$1" plant_text_wrap tp_wrap
  "$1" plant_text_not_added tp_not_added; "$1" plant_text_exception tp_exception; "$1" plant_text_exception_stale tp_exception_stale
  "$1" plant_text_exception_label tp_exception_label
  "$1" plant_text_first_public tp_first_public; "$1" plant_text_first_public_bad tp_first_public_bad
  "$1" plant_text_start_first_public tp_start_first_public
  "$1" plant_text_own_script tp_own_script; "$1" plant_text_base_missing tp_base_missing; "$1" plant_text_base_short tp_base_short
  "$1" plant_text_base_foreign tp_base_foreign; "$1" plant_text_exceptions_exact tp_exceptions_exact
  "$1" plant_dropped_file tp_dropped_file; "$1" plant_dropped_file2 tp_dropped_file2; "$1" plant_dropped_untracked tp_dropped_untracked
  "$1" plant_dropped_ref_doc tp_dropped_ref_doc; "$1" plant_dropped_ref_script tp_dropped_ref_script; "$1" plant_dropped_ref_manifest tp_dropped_ref_manifest
  "$1" plant_dropped_ref_changelog tp_dropped_ref_changelog; "$1" plant_marker_left tp_marker_left
  "$1" plant_code_passes tp_code_passes; "$1" plant_code_comment tp_code_comment; "$1" plant_code_string tp_code_string
  "$1" plant_code_string_token tp_code_string_token; "$1" plant_code_ts_string tp_code_ts_string; "$1" plant_code_md tp_code_md
  "$1" plant_code_test_name tp_code_test_name; "$1" plant_code_plain_word tp_code_plain_word
  "$1" plant_engine_name tp_engine_name; "$1" plant_engine_name_md tp_engine_name_md; "$1" plant_engine_model_allowed tp_engine_model_allowed
  "$1" plant_engine_method tp_engine_method; "$1" plant_engine_mechanism_md tp_engine_mechanism_md
  "$1" plant_prefix_ident tp_prefix_ident; "$1" plant_prefix_type tp_prefix_type; "$1" plant_prefix_file_name tp_prefix_file_name
  "$1" plant_prefix_code_passes tp_prefix_code_passes; "$1" plant_prefix_counted_elsewhere tp_prefix_counted_elsewhere
  "$1" plant_prefix_counted_extra tp_prefix_counted_extra; "$1" plant_prefix_stamp_elsewhere tp_prefix_stamp_elsewhere
  "$1" plant_vendor_prose_new tp_vendor_prose_new; "$1" plant_vendor_prose_gone tp_vendor_prose_gone
  "$1" plant_engine_dep_not_optional tp_engine_dep_not_optional; "$1" plant_engine_dep_not_exact tp_engine_dep_not_exact
  "$1" plant_engine_dep_refused tp_engine_dep_refused; "$1" plant_engine_dep_refused_last tp_engine_dep_refused_last
  "$1" plant_engine_dep_other_feature tp_engine_dep_other_feature
  "$1" plant_engine_dep_lock_checksum tp_engine_dep_lock_checksum; "$1" plant_engine_dep_vendored tp_engine_dep_vendored
  "$1" plant_engine_dep_vendored_unlisted tp_engine_dep_vendored_unlisted; "$1" plant_retired_name_as_dir tp_retired_name_as_dir
  "$1" plant_dropped_mod_left tp_dropped_mod_left
}
info_step() {
  # the same groups as the gating runs (ck_step): this group's plants only, counted per awk
  IK=$((IK + 1)); [ $(( (IK - 1) % CK_N + 1 )) -eq "$CK_K" ] || return 0
  l=$1; shift
  o=$(set +e; "$@" 2>&1); r=$?
  if [ "$r" -eq 0 ]; then INFO_OK=$((INFO_OK + 1)); else INFO_BAD=$((INFO_BAD + 1)); printf '%s\n' "$o" | tail -20; echo "INFO: $l: exit $r"; fi
}
# every other awk the node has, on the same plants; never gating, and never fatal (an || list
# turns set -e off), one verdict line each
info_text_awks() {
  seen=" $(readlink -f "$(command -v awk)" 2>/dev/null) "
  for alt in gawk mawk original-awk nawk; do
    a=$(command -v "$alt" 2>/dev/null) || continue
    t=$(readlink -f "$a" 2>/dev/null)
    case $seen in *" $t "*) echo "INFO: $alt: $t, a binary already run: skipped"; continue ;; esac
    seen="$seen$t "
    B=$GATE_TMP/text-awk-$alt; rm -rf "$B"; mkdir -p "$B"; ln -s "$a" "$B/awk"
    ( PATH="$B:$PATH"; export PATH; INFO_OK=0; INFO_BAD=0; IK=0; text_plants info_step; echo "INFO: $alt: text plants: $INFO_OK as expected, $INFO_BAD not" )
    rm -rf "$B"
  done
}

# The checker's groups (the header: CHECKER_GROUPS, CHECKER_GROUP, CHECKER_LIST): ck_step LABEL
# CMD... counts a plant and runs it with `timed` when it is this group's (lists it, CHECKER_LIST=1).
CK_N=${CHECKER_GROUPS:-1}; CK_K=${CHECKER_GROUP:-1}; CK_I=0; CK_C=0; CK_NAMES=
[ "${PART:-}" != checker ] || [ -n "${CHECKER_GROUP:-}" ] || [ "$CK_N" -eq 1 ] || { echo "SETUP FAILED: CHECKER_GROUPS=$CK_N with no CHECKER_GROUP"; RC=1; }
[ "${PART:-}" != checker ] || { [ "$CK_K" -ge 1 ] && [ "$CK_K" -le "$CK_N" ]; } 2>/dev/null || { echo "SETUP FAILED: CHECKER_GROUP=$CK_K is not 1 to $CK_N"; RC=1; CK_K=0; }
ck_step() {
  CK_I=$((CK_I + 1))
  [ $(( (CK_I - 1) % CK_N + 1 )) -eq "$CK_K" ] || return 0
  # the plant: the list's first plant in no group (the checker-groups part must catch it)
  if [ "${CHECKER_GROUPS_PLANT:-}" = drop-first ] && [ "$CK_N" -gt 1 ] && [ "$CK_I" -eq 1 ]; then return 0; fi
  CK_C=$((CK_C + 1)); CK_NAMES="$CK_NAMES $1"
  if [ "${CHECKER_LIST:-0}" = 1 ]; then echo "PLANT-LIST $CK_K/$CK_N $1"; return 0; fi
  echo "=== checker group $CK_K/$CK_N: plant $1"
  timed "$@"
}

case ${PART:-none} in
  base-a1|base-a2|base-b|base-c|base-d|errors|spec-undo|wire-guard|evidence|lint|native|native-tests|plants)
    timed lock_locked_metadata sh -c 'cargo metadata --format-version 1 > /dev/null && echo "cargo metadata --locked: the lock resolves as is"'
    . tools/tests/full.sh ;;
  licence)
    timed licences_metadata sh -c 'if cargo metadata --format-version 1 --locked > /dev/null; then echo "cargo metadata --locked: ok"; else echo "cargo metadata --locked FAILED: the licence check cannot run"; exit 1; fi'
    timed licences sh scripts/check-licences.sh
    timed tree_no_engine sh -c 'out=$(cargo tree -p k2-mpc-base -e normal) || exit 1; if printf "%s\n" "$out" | grep -E "$PX[-_]"; then echo "an engine crate in the kit tree"; exit 1; fi; echo "kit normal tree: no engine crate"'
    timed tree_workspace_no_engine sh -c 'out=$(cargo tree --workspace -e all) || exit 1; if printf "%s\n" "$out" | grep -E "$PX[-_]"; then echo "an engine crate in the workspace tree"; exit 1; fi; echo "workspace tree (all edges): no engine crate"' ;;
  lockproof)
    export REAL
    timed lock_cargo_resolves sh -c '"$REAL" metadata --format-version 1 > /dev/null && echo "cargo metadata (no --locked) ran"'
    timed lock_cargo_agrees git diff --exit-code --stat Cargo.lock
    timed lock_packages sh -c 'echo "packages: $(grep -c "^\[\[package\]\]" Cargo.lock)"; grep -E "^name = \"($PX|k2-mpc)" Cargo.lock' ;;
  checker-groups)
    # the checker part listed (CHECKER_LIST=1) with no groups and in each of N groups, each list
    # from its own run of this file; every plant in exactly one group, no group empty
    CKG_N=${CHECKER_GROUPS:-4}; LD=$GATE_TMP/checker-lists
    ck_list() {   # ck_list FILE GROUPS GROUP: the plants the checker part lists for that group
      env PART=checker CHECKER_LIST=1 CHECKER_GROUPS="$2" CHECKER_GROUP="$3" \
        sh tools/job.sh tools/tests/public-cut-gate.sh > "$1.log" 2>&1 || { tail -20 "$1.log"; return 1; }
      sed -n 's/^PLANT-LIST [0-9]*\/[0-9]* //p' "$1.log" > "$1"
      grep '^checker group ' "$1.log"
    }
    ck_groups_check() {
      export LC_ALL=C
      rm -rf "$LD"; mkdir -p "$LD"; f=0; counts=
      ck_list "$LD/all" 1 1 || return 1
      total=$(wc -l < "$LD/all" | tr -d ' ')
      [ "$total" -gt 0 ] || { echo "checker-groups: the part listed no plant"; return 1; }
      d=$(sort "$LD/all" | uniq -d); [ -z "$d" ] || { echo "checker-groups: a name twice in the list: $(echo $d)"; f=1; }
      : > "$LD/groups"; k=1
      while [ "$k" -le "$CKG_N" ]; do
        ck_list "$LD/g$k" "$CKG_N" "$k" || return 1
        c=$(wc -l < "$LD/g$k" | tr -d ' '); counts="$counts $c"
        [ "$c" -gt 0 ] || { echo "checker-groups: group $k/$CKG_N is empty"; f=1; }
        cat "$LD/g$k" >> "$LD/groups"; k=$((k + 1))
      done
      sort "$LD/all" > "$LD/all.s"; sort -u "$LD/groups" > "$LD/groups.s"
      d=$(sort "$LD/groups" | uniq -d); [ -z "$d" ] || { echo "checker-groups: in two groups: $(echo $d)"; f=1; }
      m=$(comm -23 "$LD/all.s" "$LD/groups.s"); [ -z "$m" ] || { echo "checker-groups: in no group: $(echo $m)"; f=1; }
      x=$(comm -13 "$LD/all.s" "$LD/groups.s"); [ -z "$x" ] || { echo "checker-groups: in a group, not in the list: $(echo $x)"; f=1; }
      [ "$f" -ne 0 ] || echo "checker-groups: $CKG_N groups of$counts plants: each of the $total plants in exactly one group"
      return "$f"
    }
    timed checker_groups ck_groups_check
    rm -rf "$LD" ;;
  checker)
    [ "${CHECKER_LIST:-0}" = 1 ] || timed checker_cut sh tools/check-public-cut.sh .
    P=$GATE_TMP/cut; rm -rf "$P"*
    if copy "$GATE_CUT" "$P"; then
      REG=$(sed 's/#.*//' tools/public-cut-regressions.txt | awk 'NF == 1 { print $1; exit }')
      REGF=$(grep -rlE "fn[[:space:]]+$REG[[:space:]]*[(<]" --include='*.rs' "$P" | head -1)
      cp -R "$P" "$P-reg"; sed "s/fn $REG/fn renamed_away/" "$REGF" > "$P-reg${REGF#"$P"}"
      ck_step plant_regression_missing expect_block regression "$P-reg" "regressions: test fn $REG missing"
      cp -R "$P" "$P-lic"; rm -f "$P-lic/LICENSE-MIT"
      ck_step plant_licence_missing expect_block licence "$P-lic" "licence: LICENSE-MIT missing or empty at the root"
      cp -R "$P" "$P-vend"; mkdir -p "$P-vend/vendor/$PX-newthing/src"; printf '[package]\nname = "%s-newthing"\n' "$PX" > "$P-vend/vendor/$PX-newthing/Cargo.toml"
      ck_step plant_new_engine_crate expect_block vendor "$P-vend" "paths: vendor/$PX-newthing exists" "vendor/$PX-newthing/Cargo.toml:2: [package] name: names $PX-newthing"
      # the engine's licence copies, refused by name, and so even when the allowlist names them
      RV=$(eval "$(sh "$P/tools/check-public-cut.sh" --print-config)"; printf '%s' "$REFUSED_VENDOR_DIRS")
      cp -R "$P" "$P-mlic"; mkdir -p "$P-mlic/vendor/$RV"; cp "$P/LICENSE-MIT" "$P/LICENSE-APACHE" "$P-mlic/vendor/$RV/"
      ck_step plant_engine_licences expect_block engine-licences "$P-mlic" "paths: vendor/$RV exists (refused by name: the root licence files cover the vendored crates)"
      cp -R "$P-mlic" "$P-mlal"; sed "s/^PUBLIC_ENGINE_CRATES=\"\\(.*\\)\"\$/PUBLIC_ENGINE_CRATES=\"\\1 $RV\"/" "$P/tools/check-public-cut.sh" > "$P-mlal/tools/check-public-cut.sh"
      ck_step plant_engine_licences_allowed expect_block engine-licences-allowed "$P-mlal" "paths: PUBLIC_ENGINE_CRATES names $RV, which a public cut never carries" "paths: vendor/$RV exists (refused by name: the root licence files cover the vendored crates)"
      cp -R "$P" "$P-dev"; awk -v px="$PX" '{ print } /^\[dev-dependencies\]/ { print px "-planted = { path = \"../../vendor/" px "-planted\", features = [\"verify-shortcuts\"] }" }' "$P/crates/base/Cargo.toml" > "$P-dev/crates/base/Cargo.toml"
      ck_step plant_dev_dependency expect_block dev-dependency "$P-dev" "[dev-dependencies] $PX-planted: names $PX-planted"
      cp -R "$P" "$P-tgt"; printf "\n[target.'cfg(unix)'.dependencies]\n%s-planted = { path = \"../../vendor/%s-planted\" }\n" "$PX" "$PX" >> "$P-tgt/crates/base/Cargo.toml"
      ck_step plant_target_dependency expect_block target-dependency "$P-tgt" "[target.'cfg(unix)'.dependencies] $PX-planted: names $PX-planted"
      cp -R "$P" "$P-fea"; under_features "planted-x = [\"$PX-planted/planted-shortcuts\"]" "$P/crates/base/Cargo.toml" > "$P-fea/crates/base/Cargo.toml"
      ck_step plant_engine_feature_ref expect_block engine-feature "$P-fea" "[features] planted-x: names $PX-planted"
      cp -R "$P" "$P-der"; under_features 'foo = ["planted-shortcuts"]' "$P/crates/base/Cargo.toml" > "$P-der/crates/base/Cargo.toml"
      ck_step plant_derived_feature_left expect_block derived-feature "$P-der" "[features] foo: enables planted-shortcuts, which this manifest does not declare"
      cp -R "$P" "$P-win"; printf 'x\n' > "$P-win/nul.txt"
      ck_step plant_windows_name expect_block windows-name "$P-win" "windows-names: nul.txt: reserved name nul"
      cp -R "$P" "$P-wmi"; rm -f "$P-wmi/tools/check-windows-names.sh"
      ck_step plant_windows_check_missing expect_block windows-missing "$P-wmi" "windows-names: tools/check-windows-names.sh missing"
      DF=$(eval "$(sh "$P/tools/check-public-cut.sh" --print-config)"; printf '%s' "${DROPPED_FILES%% *}")
      cp -R "$P" "$P-dfl"; mkdir -p "$P-dfl/$(dirname "$DF")"; printf '#!/bin/sh\n' > "$P-dfl/$DF"
      ck_step plant_dropped_file_left expect_block dropped-file-left "$P-dfl" "dropped: $DF exists (a file the cut removes)"
      # an unreleased repo's name, built here so this file names none; a hash in test data's prose
      RN="k2-mpc"; RN="$RN-plantedrepo"
      cp -R "$P" "$P-rep"; printf 'see %s\n' "$RN" >> "$P-rep/docs/SESSIONS.md"
      ck_step plant_repo_name expect_block repo-name "$P-rep" "repos: docs/SESSIONS.md:$(wc -l < "$P-rep/docs/SESSIONS.md" | tr -d ' '): $RN"
      TDF=tools/mpc-tools/tests/data/replace-once/replace-once.tsv
      cp -R "$P" "$P-tdh"; printf '# generated from 1a2b3c4d5e\n' >> "$P-tdh/$TDF"
      ck_step plant_testdata_hash expect_block testdata-hash "$P-tdh" "testdata: $TDF:$(wc -l < "$P-tdh/$TDF" | tr -d ' '): a commit-like hash"
    else
      RC=1
    fi
    rm -rf "$P"*
    [ "${CHECKER_LIST:-0}" = 1 ] || timed plant_text_start text_start
    text_plants ck_step
    [ "${CHECKER_LIST:-0}" = 1 ] || info_text_awks || echo "INFO: the informational runs stopped early (rc $?); not gating"
    rm -rf "$GATE_TMP"/text-*
    echo "checker group $CK_K/$CK_N: $CK_C plants:$CK_NAMES"
    [ "$CK_C" -gt 0 ] || { echo "checker group $CK_K/$CK_N: no plant: an empty group"; RC=1; } ;;
  checker-precut)
    # the pre-cut commit must be blocked, naming each engine vendor directory, the engine-only
    # feature and each engine package of its lockfile (all read from that commit)
    P=$GATE_TMP/pre; rm -rf "$P"*
    if need_precut && copy "$PRECUT" "$P"; then
      set --
      eval "$(sh "$P/tools/check-public-cut.sh" --print-config)"
      for d in "$P"/vendor/"$ENGINE_PFX"*; do
        n=${d##*/}; case " $PUBLIC_ENGINE_CRATES " in *" $n "*) continue ;; esac
        [ -d "$d" ] && set -- "$@" "paths: vendor/$n exists"
      done
      for x in $NATIVE_FEATURES; do grep -qE "^$x[[:space:]]*=" "$P/crates/base/Cargo.toml" && set -- "$@" "[features] declares the cut-only feature $x"; done
      # the pre-cut kit asks for the registry engine's multi-writer feature (its replica side): the cut drops it
      grep -q "\"$REGISTRY_ENGINE/" "$P/crates/base/Cargo.toml" && set -- "$@" "asks for a feature of $REGISTRY_ENGINE"
      for n in $(sed -n "s/^name = \"\\($ENGINE_PFX[-_][A-Za-z0-9_-]*\\)\"\$/\\1/p" "$P/Cargo.lock"); do
        case " $PUBLIC_ENGINE_CRATES " in *" $n "*) continue ;; esac
        set -- "$@" "[[package]] name: names $n"
      done
      for t in $DROPPED_TREES; do set -- "$@" "dropped: $(cd "$P" && find "$t" -type f | sort | sed -n 1p) (under $t, which the cut removes)"; done
      for f in $DROPPED_FILES; do [ -e "$P/$f" ] && set -- "$@" "dropped: $f exists (a file the cut removes)"; done
      echo "expected findings: $#"
      [ $# -gt 0 ] || { echo "SETUP FAILED: no expectation read from the pre-cut commit"; RC=1; }
      timed checker_precut_blocks expect_block precut "$P" "$@"
      plant_script() {   # LABEL EXPECT-EXIT PLANT PATTERN...: public-cut.sh --no-commit on a planted copy
        lbl=$1; want=$2; ins=$3; shift 3
        W=$GATE_TMP/script-$lbl; rm -rf "$W"
        copy "$PRECUT" "$W" git || return 1
        under_features "$ins" "$P/crates/base/Cargo.toml" > "$W/crates/base/Cargo.toml"
        out=$(cd "$W" && sh tools/public-cut.sh --no-commit --onto "$ONTO_PREV" 2>&1); r=$?
        printf '%s\n' "$out" | grep -v '^  removed vendor' | grep -v '^check-public-cut: sources' | tail -25
        ok=1
        [ "$r" -eq "$want" ] || { echo "PLANT $lbl: exit $r, expected $want"; ok=0; }
        for p in "$@"; do printf '%s\n' "$out" | grep -qF -- "$p" || { echo "PLANT $lbl: not in the output: $p"; ok=0; }; done
        if [ "$want" -eq 0 ]; then
          if grep -nE '^(foo|planted-shortcuts|native-replicas)[[:space:]]*=' "$W/crates/base/Cargo.toml"; then echo "PLANT $lbl: a derived feature survived the cut"; ok=0; fi
          grep -n '^bar' "$W/crates/base/Cargo.toml"
          grep -qx 'bar = \["differential"\]' "$W/crates/base/Cargo.toml" || { echo "PLANT $lbl: bar did not keep only differential"; ok=0; }
        fi
        rm -rf "$W"
        [ $ok = 1 ] && echo "PLANT $lbl: as expected (its asserted lines reached)"
        [ $ok = 1 ]
      }
      # an engine crate by the cut's prefix rule (the kit depends on none today: its native engine
      # is the registry crate the cut keeps); its replica side (native-replicas) is cut-only
      DEP="$PX-planted"
      timed plant_script_derived_features plant_script derived 0 "planted-shortcuts = [\"native-replicas\", \"$DEP/planted-shortcuts\"]|foo = [\"planted-shortcuts\"]|bar = [\"foo\", \"differential\"]" \
        "k2-mpc-base/native-replicas " "k2-mpc-base/planted-shortcuts " "k2-mpc-base/foo " "check-public-cut: clean"
      # the engine tree guard stays named in DROPPED_FILES: a cut whose list lost it keeps the file,
      # and its engine names refuse that cut
      # (the guard's path read from DROPPED_FILES, its one entry ending -tree-guard.sh)
      plant_guard_kept() {
        W=$GATE_TMP/script-guard; rm -rf "$W"
        copy "$PRECUT" "$W" git || return 1
        GF=$(eval "$(sh "$W/tools/check-public-cut.sh" --print-config)"; printf '%s\n' $DROPPED_FILES | grep -- '-tree-guard\.sh$')
        [ -n "$GF" ] && [ -f "$W/$GF" ] || { echo "PLANT guard-kept: SETUP FAILED: the guard is not in DROPPED_FILES by name"; return 1; }
        sed "s| $GF||" "$W/tools/check-public-cut.sh" > "$W/cpc.tmp" && cat "$W/cpc.tmp" > "$W/tools/check-public-cut.sh" && rm -f "$W/cpc.tmp"
        out=$(cd "$W" && sh tools/public-cut.sh --no-commit --onto "$ONTO_PREV" 2>&1); r=$?
        printf '%s\n' "$out" | grep -E '^check-public-cut: (prefix|BLOCKED)' | head -5
        rm -rf "$W"
        if [ "$r" -ne 0 ] && printf '%s\n' "$out" | grep -qF "check-public-cut: prefix: $GF:"; then echo "PLANT guard-kept: refused, the guard kept and named"; return 0; fi
        echo "PLANT guard-kept: exit $r, the kept guard not refused"; return 1
      }
      timed plant_guard_kept plant_guard_kept
      timed plant_script_mixed_stops plant_script mixed 1 'mix = ["native-replicas", "dep:redb"]' "feature mix mixes engine parts with optional dependencies" "a manifest needs a decision by hand"
    else
      RC=1
    fi
    rm -rf "$P"* ;;
  reproduce)
    need_precut || RC=1
    WANT=$(git rev-parse "$GATE_CUT^{tree}")
    # reproduce_with LABEL AWK-PATH|default: public-cut.sh on a copy of the pre-cut commit with
    # that awk first on PATH; prints `tree <hash>`; 1 on any setup or script failure
    reproduce_with() {
      lbl=$1; impl=$2
      W=$GATE_TMP/repro-$lbl; B=$W.bin; rm -rf "$W" "$B"
      copy "$PRECUT" "$W" git || return 1
      mkdir -p "$B"; [ "$impl" = default ] || ln -s "$impl" "$B/awk"
      echo "REPRO $lbl: awk on PATH = $(PATH="$B:$PATH" command -v awk)"
      out=$(cd "$W" && PATH="$B:$PATH" sh tools/public-cut.sh --no-commit --onto "$ONTO_PREV" 2>&1); r=$?
      printf '%s\n' "$out" | grep -v '^  removed vendor' | tail -4
      if [ "$r" -ne 0 ]; then echo "REPRO $lbl: the script failed (exit $r)"; rm -rf "$W" "$B"; return 1; fi
      TREE=$(cd "$W" && git write-tree)
      if [ "$TREE" != "$WANT" ]; then
        X=$GATE_TMP/cut-tree; rm -rf "$X"; copy "$GATE_CUT" "$X"
        diff -r -x .git "$X" "$W" | head -60; rm -rf "$X"
      fi
      rm -rf "$W" "$B"; echo "tree $TREE"
    }
    # GATE: the node's awk (the build platform's) must make the committed cut exactly
    # the default awk's identity, never fatal (busybox refuses --version): its resolved path and
    # the first line of its version
    awk_id() {
      p=$(readlink -f "$(command -v awk)" 2>/dev/null || command -v awk)
      v=$(awk --version </dev/null 2>/dev/null | head -1)
      [ -n "$v" ] || v=$(awk -W version </dev/null 2>/dev/null | head -1)
      [ -n "$v" ] || v="version unknown"
      echo "$p ($v)"
    }
    gate_awk() {
      o=$(reproduce_with default default); r=$?; printf '%s\n' "$o"
      got=$(printf '%s\n' "$o" | sed -n 's/^tree //p')
      id=$(awk_id)
      if [ "$r" -eq 0 ] && [ "$got" = "$WANT" ]; then echo "GATE: $id tree $got == cut $WANT"; return 0; fi
      echo "GATE: FAILED: $id made tree '${got:-none}', the cut is $WANT"; return 1
    }
    timed reproduce_gate gate_awk
    # INFO: every other awk, once per distinct binary; never gating and never fatal (an || list
    # turns set -e off), one verdict line each
    info_one() {   # NAME AWK-PATH
      o=$(reproduce_with "$1" "$2" 2>&1); r=$?
      got=$(printf '%s\n' "$o" | sed -n 's/^tree //p')
      if [ "$r" -eq 0 ] && [ "$got" = "$WANT" ]; then echo "INFO: $1: tree == cut"
      elif [ "$r" -eq 0 ]; then echo "INFO: $1: DIFFERS (tree $got; $(printf '%s\n' "$o" | grep -c '^diff \|^Only in ') differing paths)"
      else echo "INFO: $1: script failed rc=$r: $(printf '%s\n' "$o" | grep -v '^REPRO ' | grep -m1 -iE 'awk|error|fatal|public-cut:|failed' || printf '%s\n' "$o" | grep -v '^REPRO ' | tail -1)"; fi
    }
    info_awks() {
      seen=" $(readlink -f "$(command -v awk)") "
      for alt in gawk mawk original-awk nawk; do
        a=$(command -v "$alt" 2>/dev/null) || continue
        t=$(readlink -f "$a")
        case $seen in *" $t "*) echo "INFO: $alt: $t, a binary already run: skipped"; continue ;; esac
        seen="$seen$t "
        info_one "$alt" "$a"
      done
      if command -v busybox >/dev/null 2>&1 && [ "$(busybox awk 'BEGIN { print "ok" }' 2>/dev/null)" = ok ]; then
        printf '#!/bin/sh\nexec busybox awk "$@"\n' > "$GATE_TMP/bb-awk"; chmod +x "$GATE_TMP/bb-awk"
        echo "INFO: busybox is $(busybox 2>&1 | head -1)"
        info_one busybox "$GATE_TMP/bb-awk"
      fi
    }
    info_awks || echo "INFO: the informational runs stopped early (rc $?); not gating" ;;
  tag-line)
    # the tag line (tools/check-tag-line.sh): public cuts only from the line's root to this cut,
    # each with one parent, the cut before it; neither the pre-cut commit nor main's release
    # commit (RELEASE, when given) in its history; then the check's self-test, each plant red
    # alone and the honest line green
    # the root is pinned by TAG_LINE_ROOT here, never by a tag alone (a tag that names another
    # commit is refused by the check)
    if [ -z "${TAG_LINE_ROOT:-}" ]; then
      echo "SETUP FAILED: TAG_LINE_ROOT (the tag line's root, the cut the line starts from) is not set: the gate never takes the root from a tag alone"; RC=2
    elif need_precut; then
      timed tag_line sh tools/check-tag-line.sh --root "$TAG_LINE_ROOT" --not "$PRECUT" ${RELEASE:+--not "$RELEASE"} "$GATE_CUT"
    else
      RC=1
    fi
    timed tag_line_selftest sh tools/test-check-tag-line.sh ;;
  *) echo "unknown PART ${PART:-none} (tools/tests/public-cut-gate.sh's header lists the parts)"; RC=2 ;;
esac

[ "${PART:-}" = checker-precut ] || [ "${CHECKER_LIST:-0}" = 1 ] || timed end_checks sh tools/check-public-cut.sh .
timed lock_unchanged git diff --exit-code --stat Cargo.lock
timed tree_clean sh -c 's=$(git status --porcelain --untracked-files=all | grep -v "^?? junit/"); if [ -n "$s" ]; then printf "%s\n" "$s" | head -20; exit 1; fi; echo "tree clean"'
if [ "$RC" -eq 0 ]; then echo "=== RESULT ${PART:-none}: GREEN at $H"; else echo "=== RESULT ${PART:-none}: RED (rc $RC) at $H"; fi

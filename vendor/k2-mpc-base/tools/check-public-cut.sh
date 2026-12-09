#!/bin/sh
# Fail closed unless this tree may be a release's PUBLIC CUT: the tree a host pulls (squashed,
# by git subtree) into a public repo. tools/public-cut.sh makes the cut and calls this last; a
# release gate runs it again on the checked-out cut. POSIX sh, git, grep and awk only.
#
#   tools/check-public-cut.sh [ROOT]          check ROOT (default: the repo root)
#   tools/check-public-cut.sh --print-config  the allowlist below, as shell assignments
#
# Allowlist rules (anything not allowed blocks the tag):
#   licence      every file in LICENCE_FILES is at the root, tracked and not empty.
#   paths        no tracked path has a component named with the engine's crate prefix
#                (ENGINE_PFX, P below: a directory `P-x`, a file `P.rs`, `P_x.rs`...) unless its
#                crate name is in PUBLIC_ENGINE_CRATES, and no directory vendor/P* exists on disk
#                (PUBLIC_ENGINE_CRATES_RETIRED, the crates' earlier names, are refused as
#                directories like any other). A directory in REFUSED_VENDOR_DIRS is refused by
#                name, even if the allowlist ever names it.
#   manifests    no Cargo.toml and no Cargo.lock anywhere in the tree names a `P-*` / `P_*`
#                crate outside PUBLIC_ENGINE_CRATES (dependencies, [patch],
#                [workspace.dependencies], features, lock entries; comments included), each
#                finding naming its table and entry; no Cargo.toml declares or requests a
#                feature in NATIVE_FEATURES, and no feature list enables a feature its
#                manifest doesn't declare (one the cut removed).
#   engine-dep   the native engine, REGISTRY_ENGINE, is only ever a crates.io dependency the cut
#                keeps optional and pinned: every kept Cargo.toml that names it declares it in
#                [dependencies] exactly as `NAME = { version = "=X.Y.Z", optional = true }`;
#                only the feature REGISTRY_ENGINE_FEATURE enables it (`dep:NAME`); no kept
#                manifest asks for a feature of it (`NAME/F`), nor names a feature in
#                REGISTRY_ENGINE_REFUSED; the root Cargo.lock holds it once, at the pinned
#                version, from crates.io with a checksum; and no vendor/NAME directory exists
#                (the kit vendors no engine). Printed as `check-public-cut: engine-dep: WHAT`.
#   sources     no .rs file names an engine crate outside PUBLIC_ENGINE_CRATES and
#                PUBLIC_ENGINE_CRATES_RETIRED (a path
#                `P_x::`, `extern crate P_x`, or the name `P-x` / `P_x` in any form), none has a
#                cfg on a NATIVE_FEATURES feature, and
#                every cfg on a feature names one its crate's Cargo.toml declares.
#   tooling      no shell, Python, TOML, JSON or YAML file outside vendor/ (nor tools/targets.txt,
#                the targets list) names a crate in
#                DROPPED_CRATES (its path or package) or requests a NATIVE_FEATURES feature
#                (`--features F`, `features = [... "F" ...]`), and no `public-cut: drop-begin`
#                marker is left.
#   regressions  every pinned regression in REGRESSIONS exists: `NAME` is a Rust `fn NAME`
#                carrying a test attribute and no #[ignore]; `PATH IDENT` is the word IDENT in
#                the file PATH. A missing or empty list blocks the tag too.
#   dropped      no file is under a tree in DROPPED_TREES, and no kept text file names one
#                (DROPPED_REFS; each hit printed as `check-public-cut: dropped: PATH:LINE: ...`).
#                A CHANGELOG, vendor/ and the two cut scripts may. No file in DROPPED_FILES
#                exists, and no kept text file names one (by its name without `.sh`); a dropped
#                .rs file's parent module (DIR.rs, DIR/mod.rs, DIR/lib.rs or DIR/main.rs, for
#                DIR/NAME.rs) declares no `mod NAME;`.
#   text         no line added since the commit recorded in TEXT_BASE (the previous host release;
#                a file renamed with at least 75% of its text the same counts only its changes;
#                every tracked text file git diffs, vendored trees too) uses a term in
#                TEXT_TERMS, printed as `check-public-cut: text: PATH:LINE: TERM`. Public text
#                is reviewed by this generic scan. A term matches any case, from the start of a
#                word, across `_`, `-`, camelCase and a line wrap. The rule reads prose: in .rs
#                and .ts files, the code tokens in TEXT_CODE_TOKENS are skipped first, outside
#                comments and string literals on that line. TEXT_EXCEPTIONS lists the
#                lines reviewed and kept, one `PATH: TEXT` each (the whole added line, trimmed);
#                an entry that matches no such line blocks too. A TEXT_BASE that is missing,
#                untracked, not one full sha or not an ancestor of HEAD blocks, as does a
#                root with no git history. With PUBLIC_CUT_ONTO set (tools/public-cut.sh
#                --onto: the previous public cut, the cut commit's only parent), TEXT_BASE must
#                be that commit or in its history instead of HEAD's. Exempt: TEXT_EXCEPTIONS
#                and the two lists' own lines.
#                First-public mode: when TEXT_FIRST holds a commit (the previous release's public
#                cut, the tree a host last pulled), the scan diffs from that tree instead, so every
#                line the previous cut didn't publish counts as added, a file or block published
#                for the first time whole; one that isn't one full sha, or not a commit here,
#                blocks. Without one (comments only), the mode is off.
#   labels       no line of a kept text file (vendor/ aside, and TEXT_EXCEPTIONS' entries that
#                quote a vendor/ line; a CHANGELOG included) holds an
#                internal label, each pattern in LABEL_PATTERNS named by its kind: a requirement
#                id (`K-BR-12`) outside the error registry's rule column, an ask label (`K5`), a
#                plan slice, a numbered contract gap, a `KC` item, or a pointer to a PRD. The rule
#                column is read where it is data: the registry's fifth field, the `rule` of a
#                JSON report, the `Rule` lines and table column of docs/ERRORS.md and the explain
#                goldens. In prose only (LABEL_PROSE_PATTERNS: a Markdown line or a code comment,
#                its `code` spans out): a release-line name (`C1e`), an amendment label (`A13`),
#                an unnumbered plan slice, an engine-answer label (`E8`), a plan stage
#                (`stage D`), a parity-row or plan-item label (`P24`; a table row's first
#                cell may hold a parity row's id), a finding label (`F2`), a run label (`V1`);
#                the rule column holds no release-line or amendment label. Anywhere: a
#                branch name (`feat/x`), and an engine code (ENGINE_CODE and digits) with no entry in
#                the public registry (a code alone in a string literal, as code matches it,
#                passes). In prose with its code spans: the native engine's type and method
#                names (an engine type, ENGINE_CAMEL then a capital, a path into an engine crate the cut
#                removes, or one of the engine's method and mechanism words, read from
#                outside the tree: see ENGINE_PROSE_WORDS below), as
#                `engine name in prose`; the reference model's crates
#                (PUBLIC_ENGINE_CRATES, and their earlier names, PUBLIC_ENGINE_CRATES_RETIRED, as
#                text) stay allowed.
#                LABEL_EXEMPT names the files read as data whole. Printed as
#                `check-public-cut: labels: PATH:LINE: KIND`.
#   repos        every k2-mpc name (lowercase, `k2_mpc_` too) in a kept text file (vendor/ and
#                LABEL_EXEMPT aside) names a public repo or crate: NAME is in PUBLIC_REPO_NAMES,
#                or starts with one and `-`. Printed as
#                `check-public-cut: repos: PATH:LINE: k2-mpc-NAME`.
#   testdata     no commit-like hash (7 to 40 hex digits with a digit and a letter, a word of its
#                own) in a test-data folder's (`tests/data/`) prose: a `#` line of a table
#                (.tsv, .txt, .json, .log) and every line of any other file there (a generator,
#                a script, a note). The rows of a table are data. Printed as
#                `check-public-cut: testdata: PATH:LINE: a commit-like hash`.
#   prefix       no kept file's name or text (vendor/ aside; binary files by name only) holds the
#                engine's crate prefix in any case form (`P_x`, the prefix capitalised or upper
#                case, inside a word too) but the allowed ones: the crates in PUBLIC_ENGINE_CRATES
#                and PUBLIC_ENGINE_CRATES_RETIRED (their earlier names, as text),
#                by name or path; an engine code, ENGINE_CODE and digits as a whole token, in
#                code, strings, docs and file names (the explain goldens are named so); and
#                ENGINE_COUNTED, the frozen values each allowed at exactly one counted site (the
#                engine stamp stored with a document; the engine's id prefix the capabilities
#                give hosts, and the two capabilities goldens that print it). A counted literal
#                anywhere else, or another count at its site, is a finding too. No file is left
#                out, these scripts included: they take the prefix from ENGINE_PFX.
#                Printed as `check-public-cut: prefix: PATH:LINE: an engine-prefixed name`
#                (`PATH: an engine-prefixed name in the file name` for a path;
#                `PATH: the counted literal N holds K time(s), the allowance is C` for a site).
#   private      tools/check-private.sh is clean.
#   windows-names  tools/check-windows-names.sh is clean: this tree is what a host's Windows
#                machines check out. The script missing blocks too.
# Each finding is printed as `check-public-cut: RULE: WHAT`, every offending path or entry
# named. Exit 0 clean, 1 findings, 2 usage.
set -eu

# ---- The allowlist: the one place to change it. -------------------------------------------
# The engine's crate prefix (P), the one place this file names it: its private crates' prefix, and
# (upper case) its error codes'. Every prefix rule takes it from here.
ENGINE_PFX=mpce
# Engine crates a public cut may carry (already public): the reference model and the two layers
# it composes (std only, test-only), vendored under their release names. Space-separated crate
# names. Every vendor/kessel-crdt* directory must be one of them (engine-dep).
PUBLIC_ENGINE_CRATES="kessel-crdt-model kessel-crdt-order kessel-crdt-reg"
# The same crates' earlier names, under the prefix: allowed as text (the prefix, labels and
# sources rules: history stays true), refused as directories (the paths rule).
PUBLIC_ENGINE_CRATES_RETIRED="$ENGINE_PFX-model $ENGINE_PFX-order $ENGINE_PFX-reg"
# Vendor directories a public cut never carries, whatever PUBLIC_ENGINE_CRATES says: the engine's
# licence copies (the root LICENSE-MIT and LICENSE-APACHE, byte for byte the engine commit's,
# cover the vendored crates; vendor/README.md says so). The kit vendors no engine crate beyond
# PUBLIC_ENGINE_CRATES, and this guard keeps any other engine tree from coming back by name.
REFUSED_VENDOR_DIRS="$ENGINE_PFX-licences"
# Cargo features a public cut removes with their code (the native engine's replica side and the
# fuzz targets' entry points; the trees below): never declared or requested in a public cut.
# The native engine itself (feature `native`) is in the cut, as REGISTRY_ENGINE below.
NATIVE_FEATURES="native-replicas fuzzing"
# The native engine, a crates.io crate the cut keeps as an optional dependency of the kit: the
# engine-dep rule. REGISTRY_ENGINE_FEATURE is the one feature that may enable it, and
# REGISTRY_ENGINE_REFUSED the features of it no kept manifest may ask for (space-separated): the
# multi-writer side, and the testing-only shortcut checks no build of the kit ever turns on (every
# feature of the repo is held to that too: tools/tests/wire-guard.sh).
REGISTRY_ENGINE=kessel-crdt
REGISTRY_ENGINE_FEATURE=native
REGISTRY_ENGINE_REFUSED="unstable-multi-writer unstable-verify-shortcuts"
# Workspace crates a public cut drops whole, as PATH:PACKAGE.
DROPPED_CRATES="crates/conformance:k2-mpc-conformance"
# Trees a public cut removes whole (tooling no host builds or runs, and the evidence run
# records: docs/evidence/runs, about 16 MB, checked on main), and what names them in a kept
# file: extended regexes, |-separated. DROPPED_REFS has no pattern for the run records: the
# evidence notes the cut keeps name the folder their citations point to.
DROPPED_TREES="fuzz tools/fuzz docs/evidence/runs crates/base/tests/fixtures/native-v0230 crates/base/tests/fixtures/native-v001 crates/base/tests/fixtures/native-v002 tools/n1/consumer-native-newer tools/n1/consumer-switch tools/n1/consumer-switch-table tools/n1/consumer-native-mixed tools/n1/consumer-native-rollback tools/n1/consumer-native-store"
DROPPED_REFS='(^|[^A-Za-z0-9_-])fuzz/|tools/fuzz([^A-Za-z0-9_-]|$)|(^[ \t]*|exclude.*)"fuzz"|cargo[- ]fuzz|k2[-_]mpc[-_]base[-_]fuzz|k2_mpc_base::fuzzing|(^|[^A-Z_])FUZZ_(CPUS|HOME|MAX_JOBS|MEM|NODES|SECS|SHIP|SUMMARY_DIR|TIMEOUT|TZ|USED|WINDOW|WITH|WS)'
# Single files a public cut removes (a check of what the cut takes out), paths from the root. A
# .rs file goes with its `mod` line in its parent module (the test modules that serve only what
# the cut drops: N-1 producers for dropped consumers, a row for a dropped fixture).
DROPPED_FILES="docs/CONFORMANCE.md tools/tests/engine-tree-guard.sh docs/design/person-writer-reuse-r0.md crates/base/src/session/live/engine_switch_n1_tests.rs crates/base/src/session/n1_retired_tests/n1_native_producers.rs crates/base/src/store/native_doc_tests/n1_producers.rs crates/base/src/store/native_tests/n1_producers.rs crates/base/src/store/native_mode_tests/n1_previous_kit.rs crates/base/src/store/native_mode_tests/n1_previous_engine.rs crates/base/src/store/native_mode_tests/n1_engine_v002.rs crates/base/src/store/engine_switch_tests/n1_rows.rs"
# Files a public cut must carry at its root.
LICENCE_FILES="LICENSE-MIT LICENSE-APACHE"
# The pinned regression tests every cut must still have (relative to the root).
REGRESSIONS=tools/public-cut-regressions.txt
# Generic defect language, |-separated, lower case; each term matches from the start of a word.
TEXT_TERMS='no longer|instead of returning|used to|was wrong|before the fix|hotfix|hot fix|an engine fix|crash|panic|overflow|out of bounds|reproduc'
# What the text rule skips in .rs and .ts code, only these shapes (a macro call, a path, a member,
# a std name, the kit's own error variant in the list): extended regexes, |-separated. A test name or a plain word in code still counts.
TEXT_CODE_TOKENS='panic!|::panic|panic::|should_panic|panic_any|panic_handler|Panic(Hook)?Info|DocError::Panic|overflowing_|(::|[.])(overflow|Overflow)'
# The commit the text rule diffs from, and the lines reviewed and kept (tools/README.md).
TEXT_BASE=tools/public-text-base
TEXT_EXCEPTIONS=tools/public-text-exceptions.txt
# First-public mode (the text rule above): the previous host release's PUBLIC CUT commit, the
# tree a host last pulled. When it holds one, the text rule diffs from that tree instead of
# TEXT_BASE, so a file or block the cut publishes for the first time counts whole as added (the
# release that first publishes the native engine's code sets it).
TEXT_FIRST=tools/public-text-first
# Internal labels, KIND=extended regex, one per line; a match anywhere in a kept text file's line
# blocks (the labels rule above). A requirement id stays only in the error registry's rule column.
LABEL_PATTERNS='requirement id=(^|[^A-Za-z0-9_-])[KEX]-[A-Z][A-Z0-9]*-[0-9]
ask label=(^|[^A-Za-z0-9_.-])K([13-9]|1[01])([^A-Za-z0-9_,]|$)
plan slice=(^|[^A-Za-z])[Ss]lices? [0-9]
contract gap=rendering-data contract|contract.s gaps? [0-9]|contract gaps? [0-9]|[(;] ?gaps? [0-9]
KC item=(^|[^A-Za-z0-9_-])KC[0-9]
PRD pointer=(^|[^A-Za-z])PRDs?([^A-Za-z]|$)
branch name=(^|[^A-Za-z0-9_./-])(feat|fix|chore|rel|release|exp|hygiene|bump|probe)/[a-z0-9]'
# Labels read in prose only (a Markdown line, or the comment part of a code line, its `code`
# spans taken out), where a cell reference or an option value can't be meant; the same
# KIND=regex form. Release-line and amendment labels are refused in the rule column too.
LABEL_PROSE_PATTERNS='release-line name=(^|[^A-Za-z0-9_.!:$'"'"'"=/-])C[1-9][0-9]?[a-z]?([^A-Za-z0-9_:'"'"'"]|: |$)
amendment label=(^|[^A-Za-z0-9_.!:$'"'"'"=/-])(A([2-9]|1[0-9])|A1[-–]A[0-9])([^A-Za-z0-9_:'"'"'"]|: |$)
unnumbered plan slice=(^|[^A-Za-z])([Tt]his|[Tt]hat|[Nn]ext|[Ee]arlier|[Ll]ater) slice([^A-Za-z]|$)
engine-answer label=(^|[^A-Za-z0-9_.!:$'"'"'"=/-])E[1-9]([^A-Za-z0-9_:'"'"'"]|: |$)
plan stage=(^|[^A-Za-z])stage [A-Z]([^A-Za-z]|$)
parity or plan item label=(^|[^A-Za-z0-9_.!:$'"'"'"=/-])P[0-9][0-9]?[a-z]?([^A-Za-z0-9_:'"'"'"]|: |$)
finding label=(^|[^A-Za-z0-9_.!:$'"'"'"=/-])F[0-9][0-9]?([^A-Za-z0-9_:'"'"'"]|: |$)
run label=(^|[^A-Za-z0-9_.!:$'"'"'"=/-])V([0-79]|[1-9][0-9])([^A-Za-z0-9_:'"'"'"]|: |$)'
# The native engine's method and mechanism words the labels rule refuses in prose (with its
# engine types and paths into engine crates the cut removes). The words are kept
# outside the tree, never in it, as check-private.sh's patterns are, so the guard doesn't
# publish what it guards: the first of these that is set or exists:
#   MPC_ENGINE_PROSE_WORDS        the words themselves, one per line (or `;` between them)
#   MPC_ENGINE_PROSE_WORDS_FILE   a file of them
#   ~/.config/k2-mpc/engine-prose-words.txt
# Each line (`#` comments, blank lines ignored): `ident NAME`, a method, refused as a whole
# identifier (a kit identifier that only contains it passes), `phrase TEXT`, a mechanism,
# refused wherever its words appear (letters, digits and spaces only), or `crate NAME`, a private
# engine crate the licence check lists apart (tools/mpc-tools licences; not a prose word). With none (a public
# cut's copy: the cut ships no words), that part of the rule is off and every run says so on
# one `check-public-cut (note):` line; the rest of the labels rule runs as always.
# MPC_ENGINE_PROSE_REQUIRED=1 makes none an error (exit 2), as the release gates run it.
# ENGINE_PROSE_WORDS is the regex built from them, ENGINE_PROSE_IDENT and ENGINE_PROSE_PHRASE
# the first of each kind (the gate's plants use them), ENGINE_PROSE_SET 1 when any was read.
epw_clean() { sed -e 's/#.*$//' -e 's/[[:space:]]*$//' -e 's/^[[:space:]]*//' | grep -v '^$' || true; }
EPW_CONF=${HOME:-/nonexistent}/.config/k2-mpc/engine-prose-words.txt
if [ -n "${MPC_ENGINE_PROSE_WORDS:-}" ]; then
  EPW_LINES=$(printf '%s\n' "$MPC_ENGINE_PROSE_WORDS" | tr ';' '\n' | epw_clean)
elif [ -n "${MPC_ENGINE_PROSE_WORDS_FILE:-}" ] && [ -r "$MPC_ENGINE_PROSE_WORDS_FILE" ]; then
  EPW_LINES=$(epw_clean < "$MPC_ENGINE_PROSE_WORDS_FILE")
elif [ -r "$EPW_CONF" ]; then
  EPW_LINES=$(epw_clean < "$EPW_CONF")
else
  EPW_LINES=
fi
ENGINE_PROSE_IDENTS=; ENGINE_PROSE_PHRASES=; ENGINE_PROSE_IDENT=; ENGINE_PROSE_PHRASE=
EPW_BAD=0
EPW_OLD_IFS=$IFS; IFS='
'
for epw in $EPW_LINES; do
  case $epw in
    "ident "*) w=${epw#ident }
      if printf '%s\n' "$w" | grep -qE '^[A-Za-z_][A-Za-z0-9_]*$'; then
        ENGINE_PROSE_IDENTS=${ENGINE_PROSE_IDENTS:+$ENGINE_PROSE_IDENTS|}$w; ENGINE_PROSE_IDENT=${ENGINE_PROSE_IDENT:-$w}
      else EPW_BAD=1; fi ;;
    "crate "*) w=${epw#crate }
      # a private engine crate's name, for the licence check (tools/mpc-tools licences): not a
      # prose word, and never printed
      printf '%s\n' "$w" | grep -qE '^[a-z0-9][a-z0-9_-]*$' || EPW_BAD=1 ;;
    "phrase "*) w=${epw#phrase }
      if printf '%s\n' "$w" | grep -qE '^[A-Za-z0-9]+( [A-Za-z0-9]+)*$'; then
        ENGINE_PROSE_PHRASES=${ENGINE_PROSE_PHRASES:+$ENGINE_PROSE_PHRASES|}$w; ENGINE_PROSE_PHRASE=${ENGINE_PROSE_PHRASE:-$w}
      else EPW_BAD=1; fi ;;
    *) EPW_BAD=1 ;;
  esac
done
IFS=$EPW_OLD_IFS
ENGINE_PROSE_WORDS=
[ -z "$ENGINE_PROSE_IDENTS" ] || ENGINE_PROSE_WORDS="(^|[^A-Za-z0-9_])($ENGINE_PROSE_IDENTS)([^A-Za-z0-9_]|\$)"
[ -z "$ENGINE_PROSE_PHRASES" ] || ENGINE_PROSE_WORDS=${ENGINE_PROSE_WORDS:+$ENGINE_PROSE_WORDS|}$ENGINE_PROSE_PHRASES
ENGINE_PROSE_SET=0; [ -z "$ENGINE_PROSE_WORDS" ] || ENGINE_PROSE_SET=1
# Files the labels rule reads as data whole: this script and the gate, which name the patterns.
LABEL_EXEMPT="tools/check-public-cut.sh tools/tests/public-cut-gate.sh"
# The engine's crate prefix's forms (ENGINE_PFX, above): capitalised, upper case, and the
# engine's error-code prefix.
ENGINE_CAMEL=$(printf '%s' "$ENGINE_PFX" | awk '{ print toupper(substr($0, 1, 1)) substr($0, 2) }')
ENGINE_UPPER=$(printf '%s' "$ENGINE_PFX" | tr '[:lower:]' '[:upper:]')
ENGINE_CODE=$ENGINE_UPPER-E
# The frozen values the prefix rule allows, each at its counted sites only, PATH|LITERAL|COUNT
# one per line: the engine stamp stored with a document (its bytes are the stored format), and
# the engine's id prefix the capabilities give hosts (the constant, and the two goldens that
# print it), and the prefix's own definition in this file. A changed count, a moved site or a
# copy anywhere else is a finding.
ENGINE_COUNTED="crates/base/src/engine/mod.rs|\"$ENGINE_PFX\"|1
crates/base/src/errors/mod.rs|\"$ENGINE_CODE\"|1
crates/base/tests/golden/errors/capabilities.json|\"$ENGINE_CODE\"|1
crates/base/tests/golden/errors/capabilities-file.json|\"$ENGINE_CODE\"|1
tools/check-public-cut.sh|ENGINE_PFX=$ENGINE_PFX|1"
# Lines of a vendored tree the sources rule allows to name an engine crate outside the allowlist,
# PATH|SHA256 OF THE LINE|COUNT one per line (the line without its newline): published comments
# of the cleared crates that name an engine-internal crate, until the engine rewords them
# upstream; at that re-vendor the rows go, and a row whose line is gone fails. None today: the
# reference model's release copies (vendor/kessel-crdt-*) name no engine-internal crate.
VENDOR_PROSE_ALLOWED=""
# The names a kept file may give a repo or crate as k2-mpc-NAME: the kit's own crates and tools,
# and the released packs' repos (the repos rule above). NAME-anything passes too.
PUBLIC_REPO_NAMES="base spec-undo client conformance engine perf timers-check untrusted-wire-ack markdown text csv board psd pptx ooxml opc"
# ---------------------------------------------------------------------------------------------

if [ "${1:-}" = --print-config ]; then
  printf 'PUBLIC_ENGINE_CRATES=%s\nPUBLIC_ENGINE_CRATES_RETIRED=%s\nNATIVE_FEATURES=%s\nDROPPED_CRATES=%s\nDROPPED_TREES=%s\nDROPPED_FILES=%s\nDROPPED_REFS=%s\nTEXT_TERMS=%s\nTEXT_CODE_TOKENS=%s\nTEXT_BASE=%s\nTEXT_EXCEPTIONS=%s\nTEXT_FIRST=%s\nPUBLIC_REPO_NAMES=%s\nENGINE_PFX=%s\nENGINE_CAMEL=%s\nENGINE_CODE=%s\nREFUSED_VENDOR_DIRS=%s\nVENDOR_PROSE_ALLOWED=%s\nREGISTRY_ENGINE=%s\nREGISTRY_ENGINE_FEATURE=%s\nREGISTRY_ENGINE_REFUSED=%s\nENGINE_PROSE_WORDS=%s\nENGINE_PROSE_IDENT=%s\nENGINE_PROSE_PHRASE=%s\nENGINE_PROSE_SET=%s\n' \
    "'$PUBLIC_ENGINE_CRATES'" "'$PUBLIC_ENGINE_CRATES_RETIRED'" "'$NATIVE_FEATURES'" "'$DROPPED_CRATES'" "'$DROPPED_TREES'" "'$DROPPED_FILES'" "'$DROPPED_REFS'" "'$TEXT_TERMS'" "'$TEXT_CODE_TOKENS'" "'$TEXT_BASE'" "'$TEXT_EXCEPTIONS'" "'$TEXT_FIRST'" "'$PUBLIC_REPO_NAMES'" "'$ENGINE_PFX'" "'$ENGINE_CAMEL'" "'$ENGINE_CODE'" "'$REFUSED_VENDOR_DIRS'" "'$VENDOR_PROSE_ALLOWED'" "'$REGISTRY_ENGINE'" "'$REGISTRY_ENGINE_FEATURE'" "'$REGISTRY_ENGINE_REFUSED'" "'$ENGINE_PROSE_WORDS'" "'$ENGINE_PROSE_IDENT'" "'$ENGINE_PROSE_PHRASE'" "'$ENGINE_PROSE_SET'"
  exit 0
fi
case ${1:-} in -*) echo "usage: tools/check-public-cut.sh [ROOT] | --print-config" >&2; exit 2 ;; esac
[ "$EPW_BAD" = 0 ] || { echo "check-public-cut: engine prose words: a line is not \`ident NAME\`, \`phrase TEXT\` (letters, digits, spaces) or \`crate NAME\`; the words aren't printed" >&2; exit 2; }
if [ "$ENGINE_PROSE_SET" = 0 ]; then
  if [ "${MPC_ENGINE_PROSE_REQUIRED:-0}" = 1 ]; then
    echo "check-public-cut: engine prose words: none set and MPC_ENGINE_PROSE_REQUIRED=1: set MPC_ENGINE_PROSE_WORDS (one per line), MPC_ENGINE_PROSE_WORDS_FILE (a file of them), or write ~/.config/k2-mpc/engine-prose-words.txt" >&2
    exit 2
  fi
  echo "check-public-cut (note): no engine prose words set (a public cut ships none): that part of the labels rule is off"
fi
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=${1:-$(cd "$HERE/.." && pwd)}
[ -d "$ROOT" ] || { echo "check-public-cut: no directory $ROOT" >&2; exit 2; }
cd "$ROOT"
export LC_ALL=C

LIST=$(mktemp); OUT=$(mktemp)
trap 'rm -f "$LIST" "$OUT"' EXIT
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  git ls-files -z | tr '\0' '\n' > "$LIST"
else
  find . -type f ! -path './target/*' ! -path './.git/*' | sed 's|^\./||' | sort > "$LIST"
fi
: > "$OUT"
bad() { echo "check-public-cut: $*" >> "$OUT"; }
# the existing files of LIST matching an extended regex
files() { grep -E "$1" "$LIST" | while IFS= read -r f; do [ -f "$f" ] && printf '%s\n' "$f"; done; true; }

# ---- licence --------------------------------------------------------------------------------
for f in $LICENCE_FILES; do
  if [ ! -s "$f" ]; then bad "licence: $f missing or empty at the root"
  elif ! grep -qx "$f" "$LIST"; then bad "licence: $f not tracked"; fi
done

# ---- paths ----------------------------------------------------------------------------------
awk -v allow="$PUBLIC_ENGINE_CRATES" -v pfx="$ENGINE_PFX" '
  BEGIN { n = split(allow, a, " "); for (i = 1; i <= n; i++) ok[a[i]] = 1 }
  {
    p = $0; k = split(p, c, "/")
    if (c[1] == "vendor" && (c[2] in ok)) next
    for (i = 1; i <= k; i++) {
      if (c[i] !~ ("^" pfx "([-_.]|$)")) continue
      name = c[i]; sub(/\.[A-Za-z0-9]+$/, "", name); gsub(/_/, "-", name)
      if (!(name in ok)) { print "check-public-cut: paths: " p " (engine-only path component " c[i] ")"; break }
    }
  }' "$LIST" >> "$OUT"
for r in $REFUSED_VENDOR_DIRS; do
  case " $PUBLIC_ENGINE_CRATES " in *" $r "*) bad "paths: PUBLIC_ENGINE_CRATES names $r, which a public cut never carries" ;; esac
done
for d in vendor/"$ENGINE_PFX"*; do
  [ -e "$d" ] || continue
  n=${d#vendor/}
  case " $REFUSED_VENDOR_DIRS " in
    *" $n "*) bad "paths: $d exists (refused by name: the root licence files cover the vendored crates)"; continue ;;
  esac
  case " $PUBLIC_ENGINE_CRATES " in *" $n "*) ;; *) bad "paths: $d exists (engine-only vendor directory)" ;; esac
done

# ---- manifests and lockfiles ----------------------------------------------------------------
# every engine-prefixed name outside the allowlist, comments included
for f in $(files '(^|/)Cargo\.(toml|lock)$'); do
  awk -v allow="$PUBLIC_ENGINE_CRATES" -v pfx="$ENGINE_PFX" -v f="$f" '
    BEGIN { n = split(allow, a, " "); for (i = 1; i <= n; i++) ok[a[i]] = 1; table = "(top)" }
    /^[ \t]*\[/ { table = $0; sub(/[ \t]*#.*/, "", table); gsub(/^[ \t]*|[ \t]*$/, "", table); key = "" }
    /^[ \t]*"?[A-Za-z0-9_.-]+"?[ \t]*=/ { key = $0; sub(/^[ \t]*/, "", key); sub(/[ \t]*=.*/, "", key); gsub(/"/, "", key) }
    {
      s = $0
      while (match(s, pfx "[-_][A-Za-z0-9_-]*[A-Za-z0-9]")) {
        t = substr(s, RSTART, RLENGTH); s = substr(s, RSTART + RLENGTH)
        u = t; gsub(/_/, "-", u)
        if (!(u in ok)) print "check-public-cut: manifests: " f ":" NR ": " table (key != "" ? " " key : "") ": names " t (($0 ~ /^[ \t]*#/) ? " (in a comment)" : "")
      }
    }' "$f" >> "$OUT"
done
# every plain element of a feature list must be a feature or an optional dependency of the same
# manifest (a removed feature left behind; cargo would refuse it too)
for f in $(files '(^|/)Cargo\.toml$' | grep -v '^vendor/'); do
  awk -v f="$f" '
    function tbl(l) { sub(/[ \t]*#.*/, "", l); gsub(/[ \t\[\]"]/, "", l); return l }
    FNR == NR {
      if ($0 ~ /^[ \t]*\[/) { t = tbl($0); next }
      if ($0 ~ /^[ \t]*#/) next
      if (t == "features" && $0 ~ /^[ \t]*"?[A-Za-z0-9_.-]+"?[ \t]*=/) { k = $0; sub(/^[ \t]*/, "", k); sub(/[ \t]*=.*/, "", k); gsub(/"/, "", k); have[k] = 1 }
      if (t ~ /(^|\.)(dev-|build-)?dependencies$/ && $0 ~ /optional[ \t]*=[ \t]*true/) { k = $0; sub(/^[ \t]*/, "", k); sub(/[ \t]*=.*/, "", k); gsub(/"/, "", k); have[k] = 1 }
      if (t ~ /dependencies\.[^.]+$/ && $0 ~ /^[ \t]*optional[ \t]*=[ \t]*true/) { k = t; sub(/.*\./, "", k); have[k] = 1 }
      next
    }
    /^[ \t]*\[/ { t = tbl($0); inf = 0; next }
    t == "features" && /^[ \t]*"?[A-Za-z0-9_.-]+"?[ \t]*=/ { k = $0; sub(/^[ \t]*/, "", k); sub(/[ \t]*=.*/, "", k); gsub(/"/, "", k); inf = 1 }
    t == "features" && inf {
      s = $0; sub(/#.*/, "", s)
      while (match(s, /"[^"]*"/)) {
        e = substr(s, RSTART + 1, RLENGTH - 2); s = substr(s, RSTART + RLENGTH)
        if (e !~ /[:\/]/ && !(e in have)) print "check-public-cut: manifests: " f ":" FNR ": [features] " k ": enables " e ", which this manifest does not declare"
      }
      if ($0 ~ /\]/) inf = 0
    }' "$f" "$f" >> "$OUT"
done
# native features: declared in [features], or requested by name ("native", "x/native")
for f in $(files '(^|/)Cargo\.toml$'); do
  awk -v feats="$NATIVE_FEATURES" -v f="$f" '
    BEGIN { n = split(feats, a, " ") }
    /^[ \t]*\[/ { t = $0; gsub(/[ \t\[\]]/, "", t) }
    {
      s = $0; sub(/^[ \t]*#.*/, "", s)
      for (i = 1; i <= n; i++) {
        if (t == "features" && s ~ "^[ \t]*\"?" a[i] "\"?[ \t]*=")
          print "check-public-cut: manifests: " f ":" NR ": [" t "] declares the cut-only feature " a[i]
        else if (index(s, "\"" a[i] "\"") || index(s, "/" a[i] "\""))
          print "check-public-cut: manifests: " f ":" NR ": [" t "] requests the cut-only feature " a[i]
      }
    }' "$f" >> "$OUT"
done

# ---- engine-dep -----------------------------------------------------------------------------
# The registry engine in every kept manifest: one exact declaration, enabled by one feature, no
# feature of it asked for; then the lock's entry for the pinned version
RE_PIN=$(mktemp)
for f in $(files '(^|/)Cargo\.toml$' | grep -v '^vendor/'); do
  awk -v f="$f" -v eng="$REGISTRY_ENGINE" -v feat="$REGISTRY_ENGINE_FEATURE" -v refused="$REGISTRY_ENGINE_REFUSED" -v pin="$RE_PIN" '
    function tbl(l) { sub(/[ \t]*#.*/, "", l); gsub(/[ \t\[\]"]/, "", l); return l }
    BEGIN { nr = split(refused, rf, " "); u = eng; gsub(/-/, "_", u) }
    /^[ \t]*\[/ { t = tbl($0); k = ""; next }
    /^[ \t]*#/ { next }
    {
      s = $0; sub(/[ \t]+#[^"]*$/, "", s)
      if (t == "features" && s ~ /^[ \t]*"?[A-Za-z0-9_.-]+"?[ \t]*=/) { k = s; sub(/^[ \t]*/, "", k); sub(/[ \t]*=.*/, "", k); gsub(/"/, "", k) }
      for (i = 1; i <= nr; i++) if (index(s, rf[i])) print "check-public-cut: engine-dep: " f ":" NR ": [" t "] names " rf[i] ", a feature of " eng " the cut never asks for"
      if (!index(s, eng) && !index(s, u)) next
      if (t == "features") {
        if (index(s, "\"" eng "/") || index(s, "\"" eng "?/")) print "check-public-cut: engine-dep: " f ":" NR ": [features] " k ": asks for a feature of " eng
        else if (index(s, "\"dep:" eng "\"") && k != feat) print "check-public-cut: engine-dep: " f ":" NR ": [features] " k ": enables " eng ", which only " feat " may"
      } else if (t == "dependencies" && s ~ ("^" eng "[ \t]*=")) {
        if (s ~ ("^" eng " = [{] version = \"=[0-9]+[.][0-9]+[.][0-9]+\", optional = true [}][ \t]*$")) { v = s; sub(/^[^"]*"=/, "", v); sub(/".*/, "", v); print f "\t" v >> pin }
        else print "check-public-cut: engine-dep: " f ":" NR ": [dependencies] " eng ": not { version = \"=X.Y.Z\", optional = true }"
      } else print "check-public-cut: engine-dep: " f ":" NR ": [" t "] names " eng ", outside [dependencies] and its feature"
    }' "$f" >> "$OUT"
done
RE_N=$(wc -l < "$RE_PIN" | tr -d ' ')
RE_V=$(cut -f2 "$RE_PIN" | sort -u)
if [ "$RE_N" -gt 0 ]; then
  if [ "$(printf '%s\n' "$RE_V" | wc -l | tr -d ' ')" != 1 ]; then
    bad "engine-dep: $REGISTRY_ENGINE is pinned at more than one version: $(echo $RE_V)"
  elif [ ! -f Cargo.lock ]; then
    bad "engine-dep: no Cargo.lock at the root: $REGISTRY_ENGINE's entry can't be checked"
  else
    awk -v eng="$REGISTRY_ENGINE" -v want="$RE_V" '
      /^\[\[package\]\]/ { if (n == eng) e(); n = ""; v = ""; src = ""; sum = ""; next }
      /^name = "/ { n = $0; sub(/^name = "/, "", n); sub(/"$/, "", n) }
      /^version = "/ { v = $0; sub(/^version = "/, "", v); sub(/"$/, "", v) }
      /^source = "/ { src = $0; sub(/^source = "/, "", src); sub(/"$/, "", src) }
      /^checksum = "/ { sum = $0; sub(/^checksum = "/, "", sum); sub(/"$/, "", sum) }
      function e() { c++; ok = (v == want && src == "registry+https://github.com/rust-lang/crates.io-index" && sum ~ /^[0-9a-f]+$/ && length(sum) == 64) }
      END {
        if (n == eng) e()
        if (c != 1) print "check-public-cut: engine-dep: Cargo.lock holds " eng " " c + 0 " time(s), not once"
        else if (!ok) print "check-public-cut: engine-dep: Cargo.lock: " eng " is not " want " from crates.io with a checksum"
      }' Cargo.lock >> "$OUT"
  fi
fi
rm -f "$RE_PIN"
[ ! -e "vendor/$REGISTRY_ENGINE" ] || bad "engine-dep: vendor/$REGISTRY_ENGINE exists (the kit vendors no engine: the cut takes it from crates.io)"
# every other vendor/NAME* directory is a crate of the engine's workspace: one of PUBLIC_ENGINE_CRATES
for d in vendor/"$REGISTRY_ENGINE"*; do
  [ -e "$d" ] || continue
  n=${d#vendor/}
  [ "$n" != "$REGISTRY_ENGINE" ] || continue
  case " $PUBLIC_ENGINE_CRATES " in *" $n "*) ;; *) bad "engine-dep: $d exists (an engine crate outside PUBLIC_ENGINE_CRATES)" ;; esac
done

# ---- sources --------------------------------------------------------------------------------
# A crate-name finding on a line VENDOR_PROSE_ALLOWED names (by its file and its sha256) is the
# allowance's, counted; the row's count must hold, so a reworded or removed line fails too.
VH=$(mktemp)
for f in $(files '\.rs$'); do
  awk -v allow="$PUBLIC_ENGINE_CRATES $PUBLIC_ENGINE_CRATES_RETIRED" -v pfx="$ENGINE_PFX" -v feats="$NATIVE_FEATURES" -v f="$f" '
    BEGIN {
      n = split(allow, a, " "); for (i = 1; i <= n; i++) { u = a[i]; gsub(/-/, "_", u); ok[u] = 1 }
      m = split(feats, nf, " ")
    }
    {
      s = $0
      # an engine crate outside the allowlist, named in any form (one finding a line); in a
      # vendored tree marked for the allowance check below
      r = s
      while (match(r, pfx "[-_][A-Za-z0-9_-]*[A-Za-z0-9]")) {
        t = substr(r, RSTART, RLENGTH); r = substr(r, RSTART + RLENGTH); u = t; gsub(/-/, "_", u)
        if (!(u in ok)) { print (f ~ /^vendor\// ? "VENDOR\t" f "\t" NR "\t" : "") "check-public-cut: sources: " f ":" NR ": names " t; break }
      }
      while (match(s, "(extern[ \t]+crate[ \t]+" pfx "_[A-Za-z0-9_]+|" pfx "_[A-Za-z0-9_]+[ \t]*::)")) {
        t = substr(s, RSTART, RLENGTH); s = substr(s, RSTART + RLENGTH)
        c = t; sub(/^extern[ \t]+crate[ \t]+/, "", c); sub(/[ \t]*::$/, "", c)
        if (!(c in ok)) print "check-public-cut: sources: " f ":" NR ": uses the engine crate " c
      }
      for (i = 1; i <= m; i++)
        if ($0 ~ "feature[ \t]*=[ \t]*\"" nf[i] "\"")
          print "check-public-cut: sources: " f ":" NR ": a cfg on the cut-only feature " nf[i]
    }' "$f" >> "$VH"
done
TAB=$(printf '\t'); grep -v "^VENDOR$TAB" "$VH" >> "$OUT" || true
vp_sha() { if command -v sha256sum > /dev/null 2>&1; then sha256sum | awk '{ print $1 }'; else shasum -a 256 | awk '{ print $1 }'; fi; }
VS=$(mktemp)
grep "^VENDOR$TAB" "$VH" | while IFS='	' read -r _ vf vn vmsg; do
  vs=$(sed -n "${vn}p" "$vf" | tr -d '\n' | vp_sha)
  if printf '%s\n' "$VENDOR_PROSE_ALLOWED" | grep -qxE "$vf\|$vs\|[0-9]+"; then printf '%s|%s\n' "$vf" "$vs" >> "$VS"; else printf '%s\n' "$vmsg" >> "$OUT"; fi
done
printf '%s\n' "$VENDOR_PROSE_ALLOWED" | while IFS='|' read -r ap as ac; do
  [ -n "$ap" ] || continue
  k=$(grep -cxF "$ap|$as" "$VS" || true)
  [ "$k" = "$ac" ] || bad "sources: VENDOR_PROSE_ALLOWED: the allowed line in $ap (sha256 $as) holds $k time(s), the allowance is $ac: remove the row once the line is reworded"
done
rm -f "$VH" "$VS"

# every cfg on a feature names one its crate declares (a feature or an optional dependency):
# a cfg left on a removed feature is unexpected_cfgs, and the builds deny warnings
CR=$(mktemp)
for m in $(files '(^|/)Cargo\.toml$' | grep -v '^vendor/'); do
  grep -q '^\[package\]' "$m" || continue
  d=$(dirname "$m")
  awk -v d="$d" '
    function tbl(l) { sub(/[ \t]*#.*/, "", l); gsub(/[ \t\[\]"]/, "", l); return l }
    /^[ \t]*\[/ { t = tbl($0); next }
    /^[ \t]*#/ { next }
    t == "features" && /^[ \t]*"?[A-Za-z0-9_.-]+"?[ \t]*=/ { k = $0; sub(/^[ \t]*/, "", k); sub(/[ \t]*=.*/, "", k); gsub(/"/, "", k); print d, k }
    t ~ /(^|\.)(dev-|build-)?dependencies$/ && /optional[ \t]*=[ \t]*true/ { k = $0; sub(/^[ \t]*/, "", k); sub(/[ \t]*=.*/, "", k); gsub(/"/, "", k); print d, k }
    END { print d, "" }' "$m" >> "$CR"
done
files '\.rs$' | grep -v '^vendor/' | awk -v cr="$CR" '
  BEGIN { while ((getline l < cr) > 0) { split(l, x, " "); dirs[x[1]] = 1; if (x[2] != "") have[x[1], x[2]] = 1 } }
  {
    f = $0; best = ""
    for (d in dirs) if ((d == "." || index(f, d "/") == 1) && length(d) > length(best)) best = d
    if (best == "") next
    n = 0
    while ((getline line < f) > 0) {
      n++
      if (line ~ /^[ \t]*\/\// || line !~ /cfg/) continue
      s = line
      while (match(s, /feature[ \t]*=[ \t]*"[^"]*"/)) {
        e = substr(s, RSTART, RLENGTH); s = substr(s, RSTART + RLENGTH); sub(/^[^"]*"/, "", e); sub(/"$/, "", e)
        if (!((best, e) in have)) print "check-public-cut: sources: " f ":" n ": a cfg on feature " e ", which " (best == "." ? "" : best "/") "Cargo.toml does not declare"
      }
    }
    close(f)
  }' >> "$OUT"
rm -f "$CR"

# ---- tooling --------------------------------------------------------------------------------
for f in $(files '(\.(sh|py|toml|json|ya?ml)|^tools/targets\.txt)$' | grep -v '^vendor/'); do
  [ "$f" = tools/check-public-cut.sh ] && continue
  [ "$f" = tools/public-cut.sh ] && continue
  # comment lines may name them (docs may); code may not
  for dc in $DROPPED_CRATES; do
    dpath=${dc%%:*}; dpkg=${dc#*:}
    grep -nF -e "$dpath" -e "$dpkg" "$f" | grep -vE '^[0-9]+:[[:space:]]*#' | sed "s|^|check-public-cut: tooling: $f:|; s|\$| (a dropped crate)|" >> "$OUT" || true
  done
  for nf in $NATIVE_FEATURES; do
    grep -nE -e "--features[ =]+[\"']?([a-z0-9_-]+,)*$nf([,\"' ]|\$)" -e "features[[:space:]]*=[[:space:]]*\[[^]]*\"$nf\"" "$f" | grep -vE '^[0-9]+:[[:space:]]*#' | sed "s|^|check-public-cut: tooling: $f:|; s|\$| (a cut-only feature)|" >> "$OUT" || true
  done
  grep -n 'public-cut: drop-begin' "$f" | sed "s|^|check-public-cut: tooling: $f:|; s|\$| (a marker the cut must drop)|" >> "$OUT" || true
done

# a marker block left in a Markdown file
for f in $(files '\.md$' | grep -v '^vendor/'); do
  grep -nE '^[[:space:]]*<!-- public-cut: drop-' "$f" | sed "s|^|check-public-cut: tooling: $f:|; s|\$| (a marker the cut must drop)|" >> "$OUT" || true
done

# ---- dropped --------------------------------------------------------------------------------
for t in $DROPPED_TREES; do
  if grep -q "^$t/" "$LIST"; then
    grep "^$t/" "$LIST" | while IFS= read -r f; do bad "dropped: $f (under $t, which the cut removes)"; done
  elif [ -e "$t" ]; then
    bad "dropped: $t exists (a tree the cut removes)"
  fi
done
for f in $DROPPED_FILES; do
  if grep -qxF "$f" "$LIST" || [ -e "$f" ]; then bad "dropped: $f exists (a file the cut removes)"; fi
  case $f in *.rs) ;; *) continue ;; esac
  # its `mod` line gone from its parent module with it
  dm=$(basename "$f" .rs); dd=$(dirname "$f")
  for pm in "$dd.rs" "$dd/mod.rs" "$dd/lib.rs" "$dd/main.rs"; do
    [ -f "$pm" ] || continue
    grep -nE "^[[:space:]]*(pub(\([a-z: ]+\))?[[:space:]]+)?mod[[:space:]]+$dm[[:space:]]*;" "$pm" | cut -d: -f1 | while IFS= read -r n; do
      bad "dropped: $pm:$n: declares mod $dm, a file the cut removes"
    done
  done
done
grep -Ev '^vendor/|(^|/)CHANGELOG\.md$|^tools/(check-public-cut|public-cut)\.sh$' "$LIST" | awk -v refs="$DROPPED_REFS" -v trees="$DROPPED_TREES" -v dfiles="$DROPPED_FILES" '
  BEGIN {
    nt = split(trees, tree, " ")
    nf = split(dfiles, df, " ")
    for (i = 1; i <= nf; i++) { s = df[i]; sub(/.*\//, "", s); sub(/\.sh$/, "", s); stem[i] = s }
  }
  {
    file = $0
    for (i = 1; i <= nt; i++) if (index(file, tree[i] "/") == 1) next
    for (i = 1; i <= nf; i++) if (file == df[i]) next
    n = 0
    while ((getline line < file) > 0) {
      n++
      if (line ~ refs) print "check-public-cut: dropped: " file ":" n ": names a tree the cut removes"
      for (i = 1; i <= nf; i++) if (index(line, stem[i])) print "check-public-cut: dropped: " file ":" n ": names a file the cut removes"
    }
    close(file)
  }' >> "$OUT"

# ---- regressions ----------------------------------------------------------------------------
if [ ! -s "$REGRESSIONS" ]; then
  bad "regressions: $REGRESSIONS missing or empty"
else
  RS=$(mktemp)
  files '\.rs$' > "$RS"
  awk '
    # pass 1: the list (NAME, or PATH IDENT)
    FNR == NR {
      sub(/#.*/, ""); gsub(/^[ \t]+|[ \t]+$/, "")
      if ($0 == "") next
      if (NF == 1) { fn[$1] = 0; order[++n] = $1 }
      else if (NF == 2) { idp[++m] = $1; idw[m] = $2 }
      else print "check-public-cut: regressions: unreadable line \"" $0 "\""
      next
    }
    # pass 2: the .rs files, one name per line
    {
      file = $0; blk = ""
      while ((getline line < file) > 0) {
        if (line ~ /^[ \t]*(#\[|\/\/)/) { blk = blk "\n" line; continue }
        if (match(line, /fn[ \t]+[A-Za-z0-9_]+[ \t]*[(<]/)) {
          w = substr(line, RSTART, RLENGTH); sub(/^fn[ \t]+/, "", w); sub(/[ \t]*[(<]$/, "", w)
          if (w in fn) {
            if (blk ~ /#\[ignore/) { if (fn[w] < 1) fn[w] = -1 }
            else if (blk ~ /#\[([A-Za-z0-9_]+::)*test(_case)?(\]|\()/) fn[w] = 1
            else if (fn[w] == 0) fn[w] = -2
          }
        }
        blk = ""
      }
      close(file)
    }
    END {
      if (n + m == 0) print "check-public-cut: regressions: the list names no test"
      for (i = 1; i <= n; i++) {
        w = order[i]
        if (fn[w] == 0) print "check-public-cut: regressions: test fn " w " missing"
        else if (fn[w] == -1) print "check-public-cut: regressions: test fn " w " is #[ignore]d"
        else if (fn[w] == -2) print "check-public-cut: regressions: fn " w " is not a test (no test attribute)"
      }
      for (i = 1; i <= m; i++) {
        found = 0
        while ((getline line < idp[i]) > 0)
          if (line ~ ("(^|[^A-Za-z0-9_])" idw[i] "([^A-Za-z0-9_]|$)")) found = 1
        close(idp[i])
        if (!found) print "check-public-cut: regressions: " idw[i] " missing from " idp[i]
      }
    }' "$REGRESSIONS" "$RS" >> "$OUT"
  rm -f "$RS"
fi

# ---- text -----------------------------------------------------------------------------------
# text_base: print the recorded commit, or record why there is none and return 1
text_base() {
  if [ "$(git rev-parse --show-cdup 2>&1 || echo no)" != "" ]; then
    bad "text: no git history at this root: the scan needs it, back to the commit in $TEXT_BASE"; return 1
  fi
  if [ ! -f "$TEXT_BASE" ] || ! grep -qxF "$TEXT_BASE" "$LIST"; then
    bad "text: $TEXT_BASE: missing or not tracked: record the previous host release's pre-cut commit (tools/README.md, \"The public cut\")"; return 1
  fi
  sha=$(awk '!/^[ \t]*(#|$)/ { n++; s = $0 } END { if (n == 1 && length(s) == 40 && s ~ /^[0-9a-f]+$/) print s }' "$TEXT_BASE")
  if [ -z "$sha" ]; then
    bad "text: $TEXT_BASE: not one full commit sha: record the previous host release's pre-cut commit (tools/README.md, \"The public cut\")"; return 1
  fi
  # the history the tree ships with: HEAD's, or, for a cut being made (tools/public-cut.sh
  # --onto), the previous public cut's, which is the cut commit's only parent
  if [ -n "${PUBLIC_CUT_ONTO:-}" ]; then
    if ! onto=$(git rev-parse -q --verify "$PUBLIC_CUT_ONTO^{commit}" 2>/dev/null); then
      bad "text: PUBLIC_CUT_ONTO: $PUBLIC_CUT_ONTO is not a commit here: fetch the previous release's public cut"; return 1
    fi
    if ! git merge-base --is-ancestor "$sha" "$onto" 2>/dev/null; then
      bad "text: $TEXT_BASE: $sha is not the previous public cut $onto or in its history: record the cut a host last pulled (tools/README.md, \"The public cut\")"; return 1
    fi
  elif ! git merge-base --is-ancestor "$sha" HEAD 2>/dev/null; then
    bad "text: $TEXT_BASE: $sha is not an ancestor of HEAD: update it to the previous host release's pre-cut commit (tools/README.md, \"The public cut\")"; return 1
  fi
  # first-public mode: from the previous public cut's own tree, so every line it didn't publish
  # (a file the cut publishes for the first time, a block it dropped then) counts as added
  if [ -f "$TEXT_FIRST" ] && grep -qxF "$TEXT_FIRST" "$LIST"; then
    first=$(awk '!/^[ \t]*(#|$)/ { n++; s = $0 } END { if (n == 0) print "none"; else if (n == 1 && length(s) == 40 && s ~ /^[0-9a-f]+$/) print s }' "$TEXT_FIRST")
    if [ -z "$first" ]; then
      bad "text: $TEXT_FIRST: not one full commit sha: record the previous host release's public cut (tools/README.md, \"The public cut\")"; return 1
    fi
    if [ "$first" != none ]; then
      if ! git cat-file -e "$first^{commit}" 2>/dev/null; then
        bad "text: $TEXT_FIRST: $first is not a commit here: fetch the previous release's public cut"; return 1
      fi
      sha=$first
    fi
  fi
  printf '%s\n' "$sha"
}
if [ -f "$TEXT_EXCEPTIONS" ] && [ -z "$(git ls-files -- "$TEXT_EXCEPTIONS" 2>/dev/null)" ]; then
  bad "text: $TEXT_EXCEPTIONS: not tracked"
fi
TBASE=$(mktemp)
if text_base > "$TBASE"; then
  if [ -f "$TEXT_FIRST" ] && [ "$(cat "$TBASE")" != "$(awk '!/^[ \t]*(#|$)/' "$TEXT_BASE")" ]; then
    echo "check-public-cut (note): the text rule is in first-public mode: every line since the previous public cut $(cat "$TBASE") counts as added"
  fi
  TD=$(mktemp)
  # the tree (the cut, staged or committed) against the base; -U0, so only added lines count.
  # A file moved with most of its text (-M75%) counts only the lines that changed: a rename adds
  # no text. Every option that a user's git config could change is given here.
  if git -c core.quotepath=off diff --no-color --no-ext-diff --no-textconv -M75% -l5000 --no-relative \
       --diff-filter=d --src-prefix=a/ --dst-prefix=b/ -U0 --inter-hunk-context=0 "$(cat "$TBASE")" -- > "$TD" 2>/dev/null; then
    awk -v terms="$TEXT_TERMS" -v tokens="$TEXT_CODE_TOKENS" -v exfile="$TEXT_EXCEPTIONS" \
        -v selfline="TEXT_TERMS='$TEXT_TERMS'" -v selftokens="TEXT_CODE_TOKENS='$TEXT_CODE_TOKENS'" '
      function trim(s) { gsub(/^[ \t\r]+|[ \t\r]+$/, "", s); return s }
      # the words of a line, one space apart, between spaces: camelCase, `_`, `-` and every other
      # non-alphanumeric are word breaks (bytes: LC_ALL=C)
      function words(s) {
        while (match(s, /[a-z][A-Z]/)) s = substr(s, 1, RSTART) " " substr(s, RSTART + 1)
        s = tolower(s); gsub(/[^a-z0-9]+/, " ", s)
        if (substr(s, 1, 1) != " ") s = " " s
        if (substr(s, length(s), 1) != " ") s = s " "
        return s
      }
      function has(s, t) { return index(s, " " t) > 0 }
      function uncoded(s) { gsub(tokens, " ", s); return s }
      # a line of code without its code tokens: a comment (to the end of the line) and each string
      # literal stay whole. One line at a time, no parser: an unclosed literal runs to the end of
      # the line, and whatever is misread is only ever scanned more, as nothing but the tokens goes
      function prose(raw, starts,    out, s, c, p, n) {
        out = ""; s = raw
        while (match(s, starts)) {
          c = substr(s, RSTART, 1); p = RSTART
          out = out uncoded(substr(s, 1, p - 1)); s = substr(s, p)
          if (c == "/") return out " " s
          n = length(s); p = 2
          while (p <= n && substr(s, p, 1) != c) p += (substr(s, p, 1) == "\\" ? 2 : 1)
          if (p > n) return out " " s
          out = out " " substr(s, 1, p) " "; s = substr(s, p + 1)
        }
        return out uncoded(s)
      }
      function added(raw,    cur, key, i) {
        if (file ~ /\.rs$/) cur = words(prose(raw, rs_starts))
        else if (file ~ /\.ts$/) cur = words(prose(raw, ts_starts))
        else cur = words(raw)
        if (file != exfile && !(file == "tools/check-public-cut.sh" && (raw == selfline || raw == selftokens))) {
          key = file ": " trim(raw)
          for (i = 1; i <= nterms; i++) {
            # a phrase may wrap from the added line right above; one wholly above was reported there
            if (has(cur, term[i]) || (index(term[i], " ") && prev != "" && !has(prev, term[i]) && has(prev substr(cur, 2), term[i]))) {
              if (key in exline) used[key] = 1
              else print "check-public-cut: text: " file ":" ln ": " term[i]
            }
          }
        }
        prev = cur
      }
      BEGIN {
        # what starts a comment or a literal; a Rust quote may be a lifetime, a TS one never is
        rs_starts = "//|/[*]|\""
        ts_starts = rs_starts "|`|\047"
        nterms = split(terms, term, "|")
        nex = 0
        while ((getline row < exfile) > 0) {
          nr++
          row = trim(row)
          if (row == "" || substr(row, 1, 1) == "#") continue
          exline[row] = nr; exkey[++nex] = row
        }
        close(exfile)
      }
      rem_old > 0 || rem_new > 0 {
        c = substr($0, 1, 1)
        if (c == "+") { added(substr($0, 2)); ln++; rem_new-- }
        else if (c == "-") rem_old--
        next
      }
      /^\+\+\+ / {
        file = substr($0, 5); sub(/\t$/, "", file)
        if (substr(file, 1, 1) == "\"") { file = substr(file, 2); sub(/"$/, "", file) }
        sub(/^b\//, "", file)
        next
      }
      /^@@ -/ {
        h = $0; sub(/^@@ -/, "", h); split(h, side, " ")
        rem_old = (index(side[1], ",") ? substr(side[1], index(side[1], ",") + 1) : 1) + 0
        rem_new = (index(side[2], ",") ? substr(side[2], index(side[2], ",") + 1) : 1) + 0
        ln = substr(side[2], 2) + 0
        prev = ""
      }
      END {
        for (i = 1; i <= nex; i++)
          if (!(exkey[i] in used))
            print "check-public-cut: text: " exfile ":" exline[exkey[i]] ": no added line with a term matches this entry"
      }' "$TD" >> "$OUT"
  else
    bad "text: git diff from $(cat "$TBASE") failed"
  fi
  rm -f "$TD"
fi
rm -f "$TBASE"

# ---- labels ---------------------------------------------------------------------------------
# Every kept text file but vendor/ and LABEL_EXEMPT (binary files: grep -I). The rule column is
# taken out first where it is data; then each pattern is tried on what is left of the line. An
# entry of TEXT_EXCEPTIONS that quotes a vendored line (`vendor/...: TEXT`) is set aside as that
# line is: a vendored tree is upstream's text, kept byte for byte.
grep -Ev '^vendor/' "$LIST" | while IFS= read -r f; do
  [ -f "$f" ] || continue
  case " $LABEL_EXEMPT " in *" $f "*) continue ;; esac
  grep -Iq . "$f" 2>/dev/null || continue
  printf '%s\n' "$f"
done | LABEL_PATTERNS="$LABEL_PATTERNS" LABEL_PROSE_PATTERNS="$LABEL_PROSE_PATTERNS" ENGINE_PROSE_WORDS="$ENGINE_PROSE_WORDS" \
  ENGINE_CODES="$(grep -oE "e\\(\"$ENGINE_CODE[0-9]+\"" crates/base/src/errors/registry.rs 2>/dev/null | grep -oE "$ENGINE_CODE[0-9]+" | tr '\n' ' ')" \
  ENGINE_PFX="$ENGINE_PFX" ENGINE_CAMEL="$ENGINE_CAMEL" ENGINE_CODE="$ENGINE_CODE" PUBLIC_ENGINE_CRATES="$PUBLIC_ENGINE_CRATES $PUBLIC_ENGINE_CRATES_RETIRED" \
  TEXT_EXCEPTIONS="$TEXT_EXCEPTIONS" awk '
  BEGIN {
    n = split(ENVIRON["LABEL_PATTERNS"], row, "\n"); for (i = 1; i <= n; i++) { k = index(row[i], "="); kind[i] = substr(row[i], 1, k - 1); rx[i] = substr(row[i], k + 1) }
    m = split(ENVIRON["LABEL_PROSE_PATTERNS"], row, "\n"); for (i = 1; i <= m; i++) { k = index(row[i], "="); pkind[i] = substr(row[i], 1, k - 1); prx[i] = substr(row[i], k + 1) }
    split(ENVIRON["ENGINE_CODES"], ec, " "); for (i in ec) known[ec[i]] = 1
    pfx = ENVIRON["ENGINE_PFX"]; camel = ENVIRON["ENGINE_CAMEL"]; code = ENVIRON["ENGINE_CODE"]
    nc = split(ENVIRON["PUBLIC_ENGINE_CRATES"], cr, " "); allowed = ""
    # the allowed crates under the prefix (the others are outside it)
    for (i = 1; i <= nc; i++) { r = cr[i]; if (sub("^" pfx "-", "", r)) allowed = allowed (allowed == "" ? "" : "|") r }
    allowed_rx = (allowed == "") ? "^$." : pfx "[-_](" allowed ")(::[A-Za-z0-9_]+)*"
  }
  {
    file = $0; ln = 0; md = (file ~ /\.md$/); exl = (file == ENVIRON["TEXT_EXCEPTIONS"])
    reg = (file ~ /(^|\/)errors\/registry\.rs$/); errs = (file == "docs/ERRORS.md"); gold = (file ~ /\/golden\/errors\//)
    while ((getline line < file) > 0) {
      ln++
      # a reviewed vendored line, quoted: vendor/ is set aside
      if (exl && line ~ /^vendor\//) continue
      # the registry rule column: no release-line or amendment label
      if (reg && match(line, /e\("MPC-E[0-9]+", *"[a-z0-9_]+", *[A-Za-z]+, *[0-9]+, *"[^"]*"/)) {
        rule = substr(line, RSTART, RLENGTH); sub(/.*, *"/, "", rule); sub(/"$/, "", rule)
        for (i = 1; i <= 2; i++) if (rule ~ prx[i]) print "check-public-cut: labels: " file ":" ln ": " pkind[i] " (rule column)"
      }
      # prose: a Markdown line, or the comment of a code line, its code spans out
      t = ""
      if (md) t = line
      else if (line ~ /^[ \t]*(\/\/|#|\*|\/\*)/) t = line
      else if ((p = index(line, "// ")) > 0) t = substr(line, p)
      # a table row whose first cell is a parity row id keeps that id (the kit prints it)
      if (t ~ /^[ \t]*\| *P[0-9]+[a-z]? *\|/) sub(/\| *P[0-9]+[a-z]? *\|/, "|", t)
      # native engine type and method names in prose, code spans included (an engine type,
      # the prefix capitalised then a capital, or a path into a crate the cut removes): the
      # reference model crates (PUBLIC_ENGINE_CRATES, and their earlier names) are public and stay
      # allowed, with any path
      # into them
      if (t != "") { e = t; gsub(allowed_rx, "", e); if (e ~ (camel "[A-Z][A-Za-z0-9_]*") || e ~ (pfx "[-_][A-Za-z0-9_]+::") || (ENVIRON["ENGINE_PROSE_WORDS"] != "" && e ~ ENVIRON["ENGINE_PROSE_WORDS"])) print "check-public-cut: labels: " file ":" ln ": engine name in prose" }
      if (t != "") { gsub(/`[^`]*`/, "", t); for (i = 1; i <= m; i++) if (t ~ prx[i]) print "check-public-cut: labels: " file ":" ln ": " pkind[i] }
      # an engine code the public registry has no entry for (a code value in a string literal
      # alone, as an adapter matches it, passes)
      u = line; gsub("\"" code "[0-9]+\"", "", u)
      while (match(u, code "[0-9]+")) { c = substr(u, RSTART, RLENGTH); u = substr(u, RSTART + RLENGTH); if (!(c in known)) print "check-public-cut: labels: " file ":" ln ": unregistered engine code " c }
      # the rule column, where it is data
      gsub(/\\?"rule\\?" *: *\\?"[^"\\]*/, "", line)
      if (reg) { sub(/e\("MPC-E[0-9]+", *"[a-z0-9_]+", *[A-Za-z]+, *[0-9]+, *"[^"]*"/, "", line); sub(/^[ \t]*"[^"]*", *(ANY|SYNC|CHANGE|HOST|RUN_TOOL|UNDO|&\[|[A-Z_]+,)/, "", line) }
      if (errs && (line ~ /^\| `MPC-/ || line ~ /^- \*\*Rule:\*\*/)) continue
      if (gold && line ~ /^rule:/) continue
      for (i = 1; i <= n; i++) if (line ~ rx[i]) print "check-public-cut: labels: " file ":" ln ": " kind[i]
    }
    close(file)
  }' >> "$OUT"

# ---- repos and testdata ---------------------------------------------------------------------
# Every kept text file but vendor/ and LABEL_EXEMPT (binary files: grep -I): each k2-mpc-NAME is a
# public name (PUBLIC_REPO_NAMES); in a test-data folder, no commit-like hash in its prose.
grep -Ev '^vendor/' "$LIST" | while IFS= read -r f; do
  [ -f "$f" ] || continue
  case " $LABEL_EXEMPT " in *" $f "*) continue ;; esac
  grep -Iq . "$f" 2>/dev/null || continue
  printf '%s\n' "$f"
done | PUBLIC_REPO_NAMES="$PUBLIC_REPO_NAMES" awk '
  BEGIN { n = split(ENVIRON["PUBLIC_REPO_NAMES"], pub, " ") }
  function public(name,    i) {
    for (i = 1; i <= n; i++) if (name == pub[i] || index(name, pub[i] "-") == 1) return 1
    return 0
  }
  {
    file = $0; ln = 0
    data = (file ~ /(^|\/)tests\/data\//)
    table = (file ~ /\.(tsv|txt|json|log)$/)
    while ((getline line < file) > 0) {
      ln++
      s = line
      while (match(s, /k2[-_]mpc[-_][a-z0-9]+([-_][a-z0-9]+)*/)) {
        name = substr(s, RSTART + 7, RLENGTH - 7); s = substr(s, RSTART + RLENGTH)
        gsub(/_/, "-", name)
        if (!public(name)) print "check-public-cut: repos: " file ":" ln ": k2-mpc-" name
      }
      if (!data || (table && line !~ /^[ \t]*#/)) continue
      k = split(line, tok, /[^0-9A-Za-z]+/)
      for (i = 1; i <= k; i++) {
        t = tok[i]
        if (length(t) >= 7 && length(t) <= 40 && t ~ /^[0-9a-f]+$/ && t ~ /[0-9]/ && t ~ /[a-f]/) {
          print "check-public-cut: testdata: " file ":" ln ": a commit-like hash"; break
        }
      }
    }
    close(file)
  }' >> "$OUT"

# ---- prefix ---------------------------------------------------------------------------------
# Every kept file but vendor/: its path, and the text of a text file (grep -I). The allowed forms
# are taken out of each line first (a cleared crate's name or path, an engine code as a whole
# token, a counted literal at its site, counted); any prefix left, in any case, is a finding.
grep -Ev '^vendor/' "$LIST" | while IFS= read -r f; do
  [ -f "$f" ] || continue
  if grep -Iq . "$f" 2>/dev/null; then printf 'T %s\n' "$f"; else printf 'B %s\n' "$f"; fi
done | PUBLIC_ENGINE_CRATES="$PUBLIC_ENGINE_CRATES $PUBLIC_ENGINE_CRATES_RETIRED" ENGINE_PFX="$ENGINE_PFX" ENGINE_CODE="$ENGINE_CODE" ENGINE_COUNTED="$ENGINE_COUNTED" awk '
  BEGIN {
    pfx = ENVIRON["ENGINE_PFX"]; code = ENVIRON["ENGINE_CODE"]
    n = split(ENVIRON["PUBLIC_ENGINE_CRATES"], c, " "); crates = ""
    # the allowed crates under the prefix (the others are outside it)
    for (i = 1; i <= n; i++) { r = c[i]; if (sub("^" pfx "-", "", r)) crates = crates (crates == "" ? "" : "|") r }
    crate_rx = (crates == "") ? "^$." : pfx "[-_](" crates ")"
    ns = split(ENVIRON["ENGINE_COUNTED"], rows, "\n")
    for (i = 1; i <= ns; i++) {
      split(rows[i], x, "|"); sp[i] = x[1]; sl[i] = x[2]; sc[i] = x[3] + 0; seen[i] = 0
      if (sl[i] == "" || sp[i] == "") bad_rows = 1
    }
  }
  # the line with its allowed forms taken out: a counted literal only at its site (and counted
  # there), a code token touching a word is not one
  function left(s,    i, p) {
    for (i = 1; i <= ns; i++) if (sp[i] == file) while ((p = index(s, sl[i])) > 0) { seen[i]++; s = substr(s, 1, p - 1) " " substr(s, p + length(sl[i])) }
    return codeless(s)
  }
  # a cleared crate (its name or path) and a whole engine code taken out; lower case
  function codeless(s) {
    gsub(crate_rx, "", s)
    while (match(s, code "[0-9]+")) {
      pre = (RSTART > 1) ? substr(s, RSTART - 1, 1) : ""; post = substr(s, RSTART + RLENGTH, 1)
      if (pre ~ /[A-Za-z0-9_]/ || post ~ /[A-Za-z0-9_]/) break
      s = substr(s, 1, RSTART - 1) " " substr(s, RSTART + RLENGTH)
    }
    return tolower(s)
  }
  {
    kind = substr($0, 1, 1); file = substr($0, 3)
    if (index(codeless(file), pfx)) print "check-public-cut: prefix: " file ": an engine-prefixed name in the file name"
    if (kind != "T") next
    ln = 0
    while ((getline line < file) > 0) {
      ln++
      if (index(left(line), pfx)) print "check-public-cut: prefix: " file ":" ln ": an engine-prefixed name"
    }
    close(file)
  }
  END {
    if (bad_rows) print "check-public-cut: prefix: ENGINE_COUNTED: a row is not PATH|LITERAL|COUNT"
    for (i = 1; i <= ns; i++) if (seen[i] != sc[i]) print "check-public-cut: prefix: " sp[i] ": the counted literal " i " holds " seen[i] " time(s), the allowance is " sc[i]
  }' >> "$OUT"

# ---- private --------------------------------------------------------------------------------
if [ -f tools/check-private.sh ]; then
  if ! P=$(sh tools/check-private.sh . 2>&1); then
    printf '%s\n' "$P" | sed 's|^|check-public-cut: private: |' >> "$OUT"
  fi
else
  bad "private: tools/check-private.sh missing"
fi

# ---- windows-names --------------------------------------------------------------------------
if [ -f tools/check-windows-names.sh ]; then
  if ! P=$(sh tools/check-windows-names.sh . 2>&1); then
    printf '%s\n' "$P" | sed '/^check-windows-names: reading names from /d; s|^|check-public-cut: windows-names: |' >> "$OUT"
    bad "windows-names: tools/check-windows-names.sh failed"
  fi
else
  bad "windows-names: tools/check-windows-names.sh missing"
fi

FILES=$(wc -l < "$LIST" | tr -d ' ')
if [ -s "$OUT" ]; then
  cat "$OUT"
  echo "check-public-cut: BLOCKED: $(wc -l < "$OUT" | tr -d ' ') finding(s) ($FILES files checked)" >&2
  exit 1
fi
echo "check-public-cut: clean ($FILES files checked; engine crates allowed: $PUBLIC_ENGINE_CRATES)"

#!/usr/bin/env bash
# The report card CLI's copy rules (build pack §7.7, T-COPY-1 and
# T-COPY-3), over every text `k2 compliance` owns: its help page, its
# study page, its --schema entries, the shell part (its usage lines and
# every line its reader prints) and the k5 binary's twin.
#
#   1. none holds a deny-listed word or phrase (case-insensitive, whole
#      words): compliant, certified, certification, guaranteed, works
#      today, planned, coming, will arrive, arrive, arrives, ships, soon,
#      SOC 2 ready, audit-ready, attest, R0, R1; "SOC 2 readiness" stays
#      allowed; no "Audit" as a name;
#   2. none spells the product's name (K2, K5): the shell part takes it
#      from $_K2_PRODUCT_NAME and the binary from product_name!();
#   3. the pages and entries name no release (a number like 0.47) and use
#      curly apostrophes (’), never straight ones;
#   4. examples use neutral names: server-01 and alex, never a real
#      server or person;
#   5. the help page, as `k2 compliance --help` prints it, passes 1 too.
#
# No daemon. Loud.
# Run with: bash tests/cli/compliance_copy.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"

PAGES=(cli/text/help/compliance.txt cli/text/study/compliance.txt cli/src/schema/compliance.entries)
CODE=(cli/src/compliance.sh cli/src/study-compliance.sh crates/k5-cli/src/families/compliance.rs)
for f in "${PAGES[@]}" "${CODE[@]}"; do
    [ -f "$ROOT/$f" ] || { echo "FAIL: $f is missing" >&2; exit 1; }
done

SCRATCH="$(mktemp -d -t k2-cmp-copy-XXXXXX)"
trap 'rm -rf "$SCRATCH"' EXIT
HELP_OUT="$(env -i HOME="$SCRATCH" PATH="$PATH" "$K2_CLI" compliance --help)"

python3 - "$ROOT" "$HELP_OUT" "${#PAGES[@]}" "${PAGES[@]}" "${CODE[@]}" <<'PY'
import re, sys
root, help_out, npages = sys.argv[1], sys.argv[2], int(sys.argv[3])
files = sys.argv[4:]
pages, code = files[:npages], files[npages:]
DENY = ["compliant", "certified", "certification", "guaranteed", "works today", "planned", "coming",
        "will arrive", "arrive", "arrives", "ships", "soon", "SOC 2 ready", "audit-ready", "attest", "R0", "R1"]
deny = re.compile(r"(?<![\w-])(" + "|".join(re.escape(w).replace(r"\ ", r"\s+") for w in DENY) + r")(?![\w-])", re.I)
bad = []
def scan(name, text, page):
    for n, line in enumerate(text.splitlines(), 1):
        where = "%s:%d" % (name, n)
        for m in deny.finditer(line):
            bad.append("%s: deny-listed %r" % (where, m.group(0)))
        if re.search(r"\bAudit\b", line):
            bad.append("%s: \"Audit\" as a name" % where)
        if re.search(r"(?<![\w$])K[25](?!\w)", line):
            bad.append("%s: the product's name spelled out (use the brand's)" % where)
        if re.search(r"akzm|rosson", line, re.I):
            bad.append("%s: a real server or person in an example" % where)
        if page:
            if re.search(r"(?<![\w.])[0-9]+\.[0-9]+(\.[0-9]+)?(?![\w.])", line):
                bad.append("%s: a release number" % where)
            if "'" in line:
                bad.append("%s: a straight apostrophe (use ’)" % where)
for f in pages:
    scan(f, open(root + "/" + f, encoding="utf-8").read(), True)
for f in code:
    scan(f, open(root + "/" + f, encoding="utf-8").read(), False)
scan("k2 compliance --help", help_out, True)
study = open(root + "/cli/text/study/compliance.txt", encoding="utf-8").read()
for name in ("server-01", "alex"):
    if name not in study:
        bad.append("cli/text/study/compliance.txt: the example names %s" % name)
for b in bad:
    print("  FAIL: " + b, file=sys.stderr)
print("compliance copy: %d files and the help output, %d problems" % (len(files), len(bad)))
sys.exit(1 if bad else 0)
PY

# ── `k2 compliance`: the SOC 2 readiness report card ──
#
# A thin reader of /cli/compliance/* (build pack build-k5-report-card-r0
# §6): the daemon collects the evidence, applies the role filter and
# staleness and owns every status; this prints what it answered.
#
#   report [--area A] [--gaps] [--json]   GET  /cli/compliance/card[?area=&status=gap]
#   check <id> [--json]                   GET  /cli/compliance/check?id=
#   evidence <id> [--raw] [--json]        GET  /cli/compliance/evidence?id=[&raw=1]
#   run [<id>] [--json]                   POST /cli/compliance/run {check?}
#   runs [--limit N] [--json]             GET  /cli/compliance/runs[?limit=]
#   settings [--enable|--disable] [--retention-days N] [--os-patch-days N] [--json]
#                                         POST /cli/compliance/settings (the Owner)
#   purge (--evidence <id>… | --collector <id>) --reason-code <code> [--note <text>]
#                                         POST /cli/compliance/purge, then the
#                                         vault confirm, then {purgeId, confirmToken}
#
# Ids go in the query string: the daemon's route policy matches exact
# paths only. `run` sends no `persist`: while collection is off the daemon
# runs on demand, saves nothing and answers with the card (persisted:
# false), and this says the results weren't saved. --json prints the
# daemon's answer unchanged. Exit: 0 whatever the statuses (a gap is not
# an error), 1 an answer this can't read, 2 bad usage, 3 refused, 4 no
# such check or evidence.
#
# The text is printed by one Python reader ($_CMP_PY), its mode first.
# It reads every field defensively (a field of another type reads as
# empty), so the only failure is an answer that is no JSON object: one
# line, exit 1. The k5 binary's twin is crates/k5-cli/src/families/compliance.rs.

_compliance_usage() {
    cat <<'EOF'
%include cli/text/help/compliance.txt
EOF
}

# The usage line of each verb, and the family's.
_compliance_usage_line() {
    local c="${_K2_CLI_NAME} compliance"
    case "${1:-}" in
        report) echo "usage: $c report [--area <area>] [--gaps] [--json]" ;;
        check) echo "usage: $c check <id> [--json]" ;;
        evidence) echo "usage: $c evidence <id> [--raw] [--json]" ;;
        run) echo "usage: $c run [<id>] [--json]" ;;
        runs) echo "usage: $c runs [--limit <n>] [--json]" ;;
        settings) echo "usage: $c settings [--enable|--disable] [--retention-days <n>] [--os-patch-days <n>] [--json]" ;;
        purge) echo "usage: $c purge (--evidence <id>... | --collector <id>) --reason-code secret_value|typed_password|customer_data|other [--note <text>]" ;;
        *) echo "usage: $c report|check|evidence|run|runs|settings|purge ($c --help)" ;;
    esac
}

_compliance_bad() {
    _compliance_usage_line "$1" >&2
    exit 2
}

# The reader: `python3 -c "$_CMP_PY" <mode> <cli name> <product name>`, the
# answer on stdin. Modes: summary, detail, check, evidence, raw, run, runs,
# settings, purge-asked, purge-id, purge-done.
_CMP_PY='import json, re, sys
mode, cli, product = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    v = json.load(sys.stdin)
except Exception:
    v = None
if not isinstance(v, dict):
    print("compliance: the server’s answer isn’t one this command can read", file=sys.stderr)
    sys.exit(1)
def d(x):
    return x if isinstance(x, dict) else {}
def l(x):
    return x if isinstance(x, list) else []
def s(x):
    return x if isinstance(x, str) else ""
def n(x):
    return x if type(x) is int else 0
def st(x):
    return x if x in ("pass", "gap", "unknown") else "unknown"
def when(x):
    x = s(x)
    if re.match("[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}", x):
        return x[:10] + " " + x[11:16] + " UTC"
    return x
def row(k, name):
    print("  %-8s %-27s %s" % (st(k.get("status")), name, s(k.get("reason"))))
    if st(k.get("status")) != "pass" and s(k.get("fix")):
        print("           Fix: " + s(k.get("fix")))
def areas(c):
    return [d(a) for a in l(c.get("areas"))]
def summary(c):
    print("%s SOC 2 readiness, %s, as of %s" % (product, s(c.get("server")), when(c.get("asOf"))))
    if s(c.get("banner")):
        print(s(c.get("banner")))
    if s(c.get("ownerSplitNote")):
        print(s(c.get("ownerSplitNote")))
    if c.get("enabled") is False:
        print("Collection is off on this server: no evidence is kept, and a run checks now without saving.")
    aa = areas(c)
    print()
    if aa:
        print("%-14s %-9s %s" % ("Area", "Status", "Why"))
        for a in aa:
            print("%-14s %-9s %s" % (s(a.get("title")) or s(a.get("area")), st(a.get("status")), s(a.get("why"))))
    else:
        print("No checks to show.")
    m = d(c.get("summary"))
    labels = sorted(set(s(d(k).get("label")) for a in aa for k in l(a.get("checks")) if s(d(k).get("label"))))
    line = "%d pass, %d gap, %d unknown." % (n(m.get("pass")), n(m.get("gap")), n(m.get("unknown")))
    if labels:
        line += " Evidence: " + ", ".join(labels) + "."
    r = c.get("lastRun")
    if isinstance(r, dict):
        notes = []
        if r.get("state") == "running":
            notes.append("running")
        f = n(r.get("collectorsFailed"))
        if f == 1:
            notes.append("1 collector failed")
        elif f > 1:
            notes.append("%d collectors failed" % f)
        if r.get("persisted") is False:
            notes.append("not saved")
        line += " Last run " + when(r.get("startedAt")) + ((" (" + "; ".join(notes) + ")") if notes else "") + "."
    else:
        line += " No run on record."
    print()
    print(line)
    if isinstance(r, dict):
        for w in l(r.get("warnings")):
            if s(w):
                print("Warning: " + s(w))
    if aa:
        print("Details: %s compliance report --area %s" % (cli, s(aa[0].get("area"))))
if mode == "summary":
    summary(v)
elif mode == "detail":
    aa = areas(v)
    if not aa:
        print("No checks to show.")
    for i, a in enumerate(aa):
        if i:
            print()
        print("%s  %s" % (s(a.get("title")) or s(a.get("area")), st(a.get("status"))))
        for k in l(a.get("checks")):
            row(d(k), s(d(k).get("id")))
elif mode == "check":
    print("%s  %s" % (s(v.get("id")), st(v.get("status"))))
    for f in ("title", "reason"):
        if s(v.get(f)):
            print(s(v.get(f)))
    if st(v.get("status")) != "pass" and s(v.get("fix")):
        print("Fix: " + s(v.get("fix")))
    print()
    ev = s(v.get("evidenceId"))
    if ev:
        print("Evidence  %s (%s compliance evidence %s)" % (ev, cli, ev))
    if s(v.get("collectedAt")):
        print("Collected %s%s" % (when(v.get("collectedAt")), (" by " + s(v.get("collector"))) if s(v.get("collector")) else ""))
    if s(v.get("label")):
        print("Label     " + s(v.get("label")) + (", self-reported" if v.get("selfReported") is True else ""))
    cr = [s(x) for x in l(v.get("criteria")) if s(x)]
    if cr:
        print("Criteria  " + ", ".join(cr))
    if s(v.get("ownerLabel")):
        # A rented server: the provider part names no one (the per-deployment operator fact replaces this in the next report card release).
        print("Owner     " + {"alakazam": "hosting provider"}.get(s(v.get("ownerLabel")), s(v.get("ownerLabel"))))
    items = [d(k) for k in l(v.get("items"))]
    if items:
        print()
    for k in items:
        row(k, s(k.get("subjectName")) or s(k.get("subjectId")))
elif mode == "evidence":
    ev = s(v.get("id"))
    print("%s  %s  collected %s%s" % (ev, s(v.get("collector")), when(v.get("collectedAt")), (", stale after " + when(v.get("staleAfter"))) if s(v.get("staleAfter")) else ""))
    if s(v.get("outcome")) and v.get("outcome") != "ok":
        print("Outcome  " + s(v.get("outcome")) + ((": " + s(v.get("error"))) if s(v.get("error")) else ""))
    src = d(v.get("source"))
    if s(src.get("kind")) or s(src.get("ref")):
        print("Source   %s %s" % (s(src.get("kind")), s(src.get("ref"))))
    if s(v.get("query")):
        print("Query    " + s(v.get("query")))
    if s(v.get("rawSha256")):
        print("Raw      sha256 %s, %d bytes (%s compliance evidence %s --raw)" % (s(v.get("rawSha256")), n(v.get("rawSize")), cli, ev))
    elif s(v.get("rawNote")):
        print("Raw      " + s(v.get("rawNote")))
    if s(v.get("label")):
        print("Label    " + s(v.get("label")) + (", self-reported" if v.get("selfReported") is True else ""))
    rd = [s(x) for x in l(v.get("redactions")) if s(x)]
    if rd:
        print("Redacted " + ", ".join(rd))
    if v.get("facts") is not None:
        print("Facts    %s compliance evidence %s --json" % (cli, ev))
elif mode == "raw":
    r = v.get("raw")
    if not isinstance(r, str):
        print(s(v.get("rawNote")) or "This answer holds no raw evidence.", file=sys.stderr)
        sys.exit(1)
    sys.stdout.write(r)
elif mode == "run":
    c = v.get("card")
    if isinstance(c, dict):
        summary(c)
        print()
    sc = s(v.get("scope"))
    print("Run %s: %s, %s." % (s(v.get("runId")), s(v.get("state")) or "unknown", "every check" if sc in ("", "all") else sc))
    if v.get("persisted") is False:
        print("Not saved: collection is off on this server. The Owner turns it on with %s compliance settings --enable" % cli)
    elif v.get("state") == "running":
        print("It runs in the background: %s compliance runs" % cli)
elif mode == "runs":
    rr = [d(r) for r in l(v.get("runs"))]
    if not rr:
        print("No runs on record.")
    for r in rr:
        sc = s(r.get("scope"))
        print("%s  %-8s %-8s %s  %d ok, %d failed%s" % (s(r.get("runId")), s(r.get("trigger")), s(r.get("state")), when(r.get("startedAt")), n(r.get("collectorsOk")), n(r.get("collectorsFailed")), "" if sc in ("", "all") else "  " + sc))
elif mode == "settings":
    print("Collection: %s." % ("on" if v.get("enabled") is True else "off"))
    print("Retention: %d days. OS patch window: %d days." % (n(v.get("retentionDays")), n(v.get("osPatchDays"))))
    if v.get("changed") is False:
        print("Nothing changed.")
elif mode == "purge-asked":
    print("Purge %s: %s" % (s(v.get("purgeId")), s(v.get("confirmText"))))
    if s(v.get("confirm")):
        print(s(v.get("confirm")))
    if s(v.get("expiresAt")):
        print("It expires at %s." % when(v.get("expiresAt")))
elif mode == "purge-id":
    print(s(v.get("purgeId")))
elif mode == "purge-done":
    c = d(v.get("counts"))
    print("Removed %d evidence items, %d blobs and %d results (purge %s, reason %s)." % (n(c.get("evidence")), n(c.get("blobs")), n(c.get("results")), s(v.get("purgeId")), s(v.get("reasonCode"))))
    for label, key in (("Evidence ids", "evidenceIds"), ("Blob hashes", "blobSha256")):
        xs = [s(x) for x in l(v.get(key)) if s(x)]
        if xs:
            print(label + ": " + ", ".join(xs))
    if s(v.get("collector")):
        print("Collector: " + s(v.get("collector")))
    nr = [s(x) for x in l(v.get("notReached")) if s(x)]
    if nr:
        print("Not reached: " + ", ".join(nr) + ". Check those copies yourself.")
'

# _compliance_show <mode> [json]: the answer in $_CP_BODY, unchanged with
# --json, else as the reader prints it.
_compliance_show() {
    if [ "${2:-0}" = 1 ]; then
        printf '%s\n' "$_CP_BODY"
        return 0
    fi
    printf '%s' "$_CP_BODY" | python3 -c "$_CMP_PY" "$1" "$_K2_CLI_NAME" "$_K2_PRODUCT_NAME"
}

# _compliance_post <path> <json> [tcp]: `_compute_call` for the two POSTs
# whose answer may be 202 (a run that started, a purge waiting for its
# confirm). Any status but 200 and 202 is _compute_fail's line and exit.
_compliance_post() {
    local raw
    raw="$(_compute_send POST "$1" "$2" "${3:-}")"
    _compute_split "$raw"
    case "$_CP_STATUS" in
        200|202) ;;
        *) _compute_fail "$_CP_STATUS" "$_CP_BODY" ;;
    esac
}

cmd_compliance() {
    if _wants_help "$@"; then _compliance_usage; return 0; fi
    local verb="${1:-}"
    case "$verb" in
        ""|help) _compliance_usage; return 0 ;;
    esac
    shift
    local json=0 id="" q=""
    case "$verb" in
        report)
            local area="" gaps=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) json=1; shift ;;
                    --gaps) gaps=1; shift ;;
                    --area) [ $# -ge 2 ] || _compliance_bad report; area="$2"; shift 2 ;;
                    *) _compliance_bad report ;;
                esac
            done
            [ -n "$area" ] && q="area=$(urlencode "$area")"
            [ "$gaps" = 1 ] && q="${q:+$q&}status=gap"
            _compute_call GET /cli/compliance/card "$q"
            if [ -n "$area" ] || [ "$gaps" = 1 ]; then
                _compliance_show detail "$json"
            else
                _compliance_show summary "$json"
            fi
            ;;
        check) _compliance_one check "$@" ;;
        evidence) _compliance_one evidence "$@" ;;
        run)
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) json=1; shift ;;
                    -*) _compliance_bad run ;;
                    *) [ -z "$id" ] || _compliance_bad run; id="$1"; shift ;;
                esac
            done
            _compliance_post /cli/compliance/run "$(_compute_json K2_CJ_check="$id")"
            _compliance_show run "$json"
            ;;
        runs)
            local limit=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) json=1; shift ;;
                    --limit) [ $# -ge 2 ] || _compliance_bad runs; limit="$2"; shift 2 ;;
                    *) _compliance_bad runs ;;
                esac
            done
            if [ -n "$limit" ]; then
                [[ "$limit" =~ ^[0-9]+$ ]] || _compliance_bad runs
                q="limit=$limit"
            fi
            _compute_call GET /cli/compliance/runs "$q"
            _compliance_show runs "$json"
            ;;
        settings)
            local on="" keep="" patch=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) json=1; shift ;;
                    --enable) [ "$on" != 0 ] || _compliance_bad settings; on=1; shift ;;
                    --disable) [ "$on" != 1 ] || _compliance_bad settings; on=0; shift ;;
                    --retention-days|--os-patch-days)
                        [ $# -ge 2 ] && [[ "$2" =~ ^[0-9]+$ ]] || _compliance_bad settings
                        if [ "$1" = --retention-days ]; then keep="$2"; else patch="$2"; fi
                        shift 2 ;;
                    *) _compliance_bad settings ;;
                esac
            done
            [ -n "$on$keep$patch" ] || _compliance_bad settings
            _compute_call POST /cli/compliance/settings "$(_compute_json K2_CJ_enabled_b="$on" K2_CJ_retentionDays_n="$keep" K2_CJ_osPatchDays_n="$patch")"
            _compliance_show settings "$json"
            ;;
        purge)
            _compliance_purge "$@"
            ;;
        *)
            _compliance_bad ""
            ;;
    esac
}

# _compliance_one check|evidence <words>: one check or one evidence item by
# its id (in the query string); exit 4 when the daemon has none by that id
# for this caller.
_compliance_one() {
    local verb="$1" json=0 raw=0 id="" q
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) json=1; shift ;;
            --raw) [ "$verb" = evidence ] || _compliance_bad "$verb"; raw=1; shift ;;
            -*) _compliance_bad "$verb" ;;
            *) [ -z "$id" ] || _compliance_bad "$verb"; id="$1"; shift ;;
        esac
    done
    [ -n "$id" ] || _compliance_bad "$verb"
    q="id=$(urlencode "$id")"
    [ "$raw" = 1 ] && q="$q&raw=1"
    _compute_call_nf 4 GET "/cli/compliance/$verb" "$q"
    if [ "$raw" = 1 ] && [ "$json" = 0 ]; then
        _compliance_show raw
    else
        _compliance_show "$verb" "$json"
    fi
}

# `k2 compliance purge`: the Owner asks, the server stores the purge and
# prints what it will remove (its own text, from the stored purge), the
# Owner confirms in person on the vault socket (`compliance-purge`, bound
# to the purge id), and the confirm call sends only the purge id and the
# token. Both calls go over TCP with this terminal's credential.
_compliance_purge() {
    local ids=() collector="" code="" note=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --evidence) [ $# -ge 2 ] || _compliance_bad purge; ids+=("$2"); shift 2 ;;
            --collector) [ $# -ge 2 ] || _compliance_bad purge; collector="$2"; shift 2 ;;
            --reason-code) [ $# -ge 2 ] || _compliance_bad purge; code="$2"; shift 2 ;;
            --note) [ $# -ge 2 ] || _compliance_bad purge; note="$2"; shift 2 ;;
            *) _compliance_bad purge ;;
        esac
    done
    case "$code" in secret_value|typed_password|customer_data|other) ;; *) _compliance_bad purge ;; esac
    if [ "${#ids[@]}" -gt 0 ]; then
        [ -z "$collector" ] || _compliance_bad purge
    else
        [ -n "$collector" ] || _compliance_bad purge
    fi
    local scope=""
    if [ "${#ids[@]}" -gt 0 ]; then
        scope="$(python3 -c 'import json, sys; print(json.dumps(sys.argv[1:]))' "${ids[@]}")"
    fi
    _compliance_post /cli/compliance/purge "$(_compute_json K2_CJ_evidenceIds_j="$scope" K2_CJ_collector="$collector" K2_CJ_reasonCode="$code" K2_CJ_note="$note")" tcp
    _compliance_show purge-asked
    local pid tok
    pid="$(printf '%s' "$_CP_BODY" | python3 -c "$_CMP_PY" purge-id "$_K2_CLI_NAME" "$_K2_PRODUCT_NAME")"
    [ -n "$pid" ] || { echo "compliance: the server named no purge to confirm; nothing was removed" >&2; exit 1; }
    tok="$(_vault_confirm_token compliance-purge "$pid" "")" || exit 3
    _compliance_post /cli/compliance/purge "$(_compute_json K2_CJ_purgeId="$pid" K2_CJ_confirmToken="$tok")" tcp
    tok=""
    _compliance_show purge-done
}

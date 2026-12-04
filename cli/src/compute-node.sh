cmd_compute_node() {
    local sub="${1:-}"
    shift 2>/dev/null || true
    local body
    case "$sub" in
        add)
            local name="" url="" add_json=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --url) _need_value "$@"; url="${2:-}"; shift 2 ;;
                    --json) add_json=1; shift ;;
                    *) name="$1"; shift ;;
                esac
            done
            [ -n "$name" ] || { echo "usage: k2 compute node add <name> [--url URL] [--json]" >&2; exit 2; }
            body="$(_compute_json K2_CJ_name="$name" K2_CJ_url="$url")"
            _compute_call POST /cli/compute/nodes/enroll-code "$body" tcp
            if [ "$add_json" = "1" ]; then
                # One stable object for scripts (2026-10-28): the CODE.FP
                # string k2-node takes, its expiry, the node and controller.
                printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
print(json.dumps({"code": v["enroll"], "expiresAt": v["expiresAt"], "name": v["name"], "controller": v["controllerUrl"]}))'
            else
                _compute_render enroll
            fi
            ;;
        confirm)
            [ $# -ge 2 ] || { echo "usage: k2 compute node confirm <name> <6-digit code>" >&2; exit 2; }
            body="$(_compute_json K2_CJ_node="$1" K2_CJ_sas="${*:2}")"
            _compute_call POST /cli/compute/nodes/confirm "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s is active. %s" % (v["node"], v["next"]))'
            ;;
        approve|reject)
            # Machines that joined by a join link and wait (0.47.1,
            # prd-compute-join-links-v1 §5). Approve is the owner's alone:
            # an agent, a managing one too, is refused, and with permission
            # cards on that refusal ends with the daemon's Ask with: line
            # (k2 permission request compute.join.approve nodes=<n,…>).
            # Reject: the owner, an Admin or a managing agent.
            # Approving a machine a pre-approved link let in is the owner's
            # confirm: its limits lift (no * secrets or git, no placed jobs
            # until then). --all lists the machines first and asks y/N (or
            # --yes), and approves only those: the server gets the newest
            # join shown (joinedBefore), so a later join still waits.
            # reject --revoke-link also turns off the links they used.
            local ap_all=0 ap_yes=0 ap_revoke="" ap_nodes=()
            local ap_usage="usage: k2 compute node $sub <node>… | --all [--yes]"
            [ "$sub" = "reject" ] && ap_usage="$ap_usage [--revoke-link]"
            while [ $# -gt 0 ]; do
                case "$1" in
                    --all) ap_all=1; shift ;;
                    --yes|-y) ap_yes=1; shift ;;
                    --revoke-link) [ "$sub" = "reject" ] || { echo "$ap_usage" >&2; exit 2; }; ap_revoke=1; shift ;;
                    -*) echo "$ap_usage" >&2; exit 2 ;;
                    *) ap_nodes+=("$1"); shift ;;
                esac
            done
            { [ "$ap_all" = "1" ] || [ ${#ap_nodes[@]} -gt 0 ]; } || { echo "$ap_usage (k2 compute join-link list shows who waits)" >&2; exit 2; }
            if [ "$ap_all" = "1" ] && [ ${#ap_nodes[@]} -gt 0 ]; then echo "$ap_usage: name machines or --all, not both" >&2; exit 2; fi
            if [ "$ap_all" = "1" ]; then
                _compute_call GET /cli/compute/join-links ""
                local ap_before
                ap_before="$(printf '%s' "$_CP_BODY" | K2_AP_SUB="$sub" python3 -c 'import json,os,sys
v = json.load(sys.stdin)
ms = [(n, "waits") for n in v.get("pending") or []] + [(n, "limited until you confirm it") for n in v.get("unconfirmed") or []]
if not ms:
    sys.stderr.write("no machine is waiting\n")
    sys.exit(0)
verb = "Approve" if os.environ["K2_AP_SUB"] == "approve" else "Reject (remove)"
sys.stderr.write("%s these %d machine%s?\n" % (verb, len(ms), "" if len(ms) == 1 else "s"))
for n, st in ms:
    s = n.get("says") or {}
    facts = " ".join(x for x in [s.get("os"), s.get("arch")] if x)
    sys.stderr.write("  %-20s %-14s via %s, %s\n" % (n["name"], facts, n.get("linkLabel") or n.get("linkId") or "?", st))
print(max(int(n["joinedAt"]) for n, _ in ms))')"
                [ -n "$ap_before" ] || exit 0
                if [ "$ap_yes" != "1" ]; then
                    { [ -r /dev/tty ] && [ -t 1 ]; } || { echo "$sub --all asks first; with no terminal to ask, add --yes" >&2; exit 2; }
                    local ap_ans=""
                    printf '[y/N] ' >/dev/tty
                    IFS= read -r ap_ans </dev/tty || ap_ans=""
                    case "$ap_ans" in y|Y|yes|YES) ;; *) echo "nothing changed" >&2; exit 1 ;; esac
                fi
                body="$(_compute_json K2_CJ_all_b=1 K2_CJ_joinedBefore_n="$ap_before" K2_CJ_revokeLink_b="$ap_revoke")"
            else
                body="$(_compute_json K2_CJ_nodes_j="$(printf '%s\n' "${ap_nodes[@]}" | python3 -c 'import json,sys; print(json.dumps([l for l in sys.stdin.read().split("\n") if l]))')" K2_CJ_revokeLink_b="$ap_revoke")"
            fi
            local ap_path=/cli/compute/nodes/approve
            [ "$sub" = "reject" ] && ap_path=/cli/compute/nodes/reject
            _compute_call POST "$ap_path" "$body" tcp
            printf '%s' "$_CP_BODY" | K2_AP_SUB="$sub" python3 -c 'import json,os,sys
v = json.load(sys.stdin)
done = v.get("approved" if os.environ["K2_AP_SUB"] == "approve" else "rejected") or []
verb = "approved" if os.environ["K2_AP_SUB"] == "approve" else "rejected (removed)"
if done: print("%s: %s" % (verb, ", ".join(done)))
for s in v.get("skipped") or []: print("skipped %s: %s" % (s["node"], s["why"]))
if not done and not (v.get("skipped") or []): print("no machine is waiting")
if v.get("autoGranted"): print("granted to: %s" % ", ".join(v["autoGranted"]))
if v.get("revokedLinks"): print("links turned off: %s" % ", ".join(v["revokedLinks"]))'
            ;;
        remove|rm)
            # The owner's alone: the daemon refuses an agent, a managing one
            # too. With permission cards on, that refusal ends with the
            # daemon's Ask with: line (k2 permission request
            # compute.node.remove node=<n>, 0.46.20), printed by
            # _compute_split like every other.
            [ $# -ge 1 ] || { echo "usage: k2 compute node remove <name>" >&2; exit 2; }
            body="$(_compute_json K2_CJ_node="$1")"
            _compute_call POST /cli/compute/nodes/remove "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("removed %s (%d jobs cancelled)" % (v["node"], v["jobsCancelled"]))'
            ;;
        retire)
            [ $# -ge 1 ] || { echo "usage: k2 compute node retire <name>" >&2; exit 2; }
            body="$(_compute_json K2_CJ_node="$1")"
            _compute_call POST /cli/compute/nodes/retire "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s: %s" % (v["node"], "removed" if v["state"] == "revoked" else "draining; removed once its %d running job(s) end" % v.get("running", 0)))'
            ;;
        rename)
            [ $# -ge 2 ] || { echo "usage: k2 compute node rename <old> <new>" >&2; exit 2; }
            body="$(_compute_json K2_CJ_node="$1" K2_CJ_name="$2")"
            _compute_call POST /cli/compute/nodes/rename "$body" tcp
            echo "renamed to $2"
            ;;
        pause|drain|resume)
            [ $# -ge 1 ] || { echo "usage: k2 compute node $sub <name>" >&2; exit 2; }
            body="$(_compute_json K2_CJ_node="$1" K2_CJ_action="$sub")"
            _compute_call POST /cli/compute/nodes/pause "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s: server-side %s. %s" % (v["node"], v.get("controllerPause") or "active", v["note"]))'
            ;;
        pinned-only)
            # On: automatic placement never chooses the node; only a job
            # that names it runs there. The owner or an Admin only: the
            # daemon refuses an agent, a managing one too. With permission
            # cards on, that refusal ends with the daemon's Ask with: line
            # (k2 permission request compute.node.pinned-only node=<n>
            # on=true|false), printed by _compute_split like every other.
            local po_on=""
            case "${2:-}" in on) po_on=1 ;; off) po_on=0 ;; esac
            { [ $# -eq 2 ] && [ -n "$po_on" ]; } || { echo "usage: k2 compute node pinned-only <name> on|off" >&2; exit 2; }
            body="$(_compute_json K2_CJ_node="$1" K2_CJ_on_b="$po_on")"
            _compute_call POST /cli/compute/nodes/pinned-only "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s: pinned-only %s%s. %s." % (v["node"], "on" if v["pinnedOnly"] else "off", "" if v.get("changed") else " (it already was)", v["note"]))'
            ;;
        labels)
            # This server's own labels on its nodes (0.46.18): never sent
            # to the node, never seen by another server using it. Anyone
            # who may list nodes reads them (an agent: its granted nodes).
            local lb_node="" lb_json=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --json) lb_json=1; shift ;;
                    -*) echo "usage: k2 compute node labels [<node>] [--json]" >&2; exit 2 ;;
                    *) [ -z "$lb_node" ] || { echo "usage: k2 compute node labels [<node>] [--json]" >&2; exit 2; }; lb_node="$1"; shift ;;
                esac
            done
            local lb_q=""
            [ -n "$lb_node" ] && lb_q="node=$(urlencode "$lb_node")"
            _compute_call GET /cli/compute/nodes/labels "$lb_q"
            if [ "$lb_json" = "1" ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
rows=v.get("nodes") or []
if not rows: print("no nodes")
for r in rows: print("%s: %s" % (r["node"], ", ".join(r["labels"]) or "(no labels)"))
print("(%s)" % v["note"])'
            ;;
        label)
            # k2 compute node label <node> add|remove <label>... (0.46.18):
            # the owner, an Admin, or an agent with "Allow managing compute
            # nodes". Jobs ask for them with k2 compute run --label <label>.
            local lb_usage="usage: k2 compute node label <node> add|remove <label>..."
            [ $# -ge 3 ] || { echo "$lb_usage" >&2; exit 2; }
            local lb_node="$1" lb_op="$2"; shift 2
            local lb_key
            case "$lb_op" in add) lb_key=add ;; remove|rm) lb_key=remove ;; *) echo "$lb_usage" >&2; exit 2 ;; esac
            local lb_list
            lb_list="$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1:]))' "$@")"
            if [ "$lb_key" = "add" ]; then
                body="$(_compute_json K2_CJ_node="$lb_node" K2_CJ_add_j="$lb_list")"
            else
                body="$(_compute_json K2_CJ_node="$lb_node" K2_CJ_remove_j="$lb_list")"
            fi
            _compute_call POST /cli/compute/nodes/labels/set "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
print("%s: %s%s. %s." % (v["node"], ("labels " + ", ".join(v["labels"])) if v["labels"] else "no labels", "" if v.get("changed") else " (no change)", v["note"]))'
            ;;
        route|routes)
            local op="${1:-}"
            [ $# -ge 3 ] || { echo "usage: k2 compute node route add|rm <name> <url>" >&2; exit 2; }
            case "$op" in
                add) body="$(_compute_json K2_CJ_node="$2" K2_CJ_add="$3")" ;;
                rm|remove) body="$(_compute_json K2_CJ_node="$2" K2_CJ_remove="$3")" ;;
                *) echo "usage: k2 compute node route add|rm <name> <url>" >&2; exit 2 ;;
            esac
            _compute_call POST /cli/compute/nodes/routes "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("routes for %s: %s" % (v["node"], " ".join(v["routes"]) or "(none)"))'
            ;;
        admin) cmd_compute_node_admin "$@" ;;
        servers) cmd_compute_node_servers "$@" ;;
        # Share by offering (0.46.20, prd-compute-share-by-assign-v1).
        share) cmd_compute_node_share "$@" ;;
        shares) cmd_compute_node_shares "$@" ;;
        packages|pkg) cmd_compute_node_packages "$@" ;;
        take-owner)
            # MT36 (0.46.4): a node that says this server owns it now (an
            # owner change on it) is taken over only by the owner, in person.
            # The node's word is only a claim: the person sees the full key,
            # the old owner and what moves here, and types the node's name.
            [ $# -eq 1 ] && [ "${1#-}" = "$1" ] || { echo "usage: k2 compute node take-owner <node>" >&2; exit 2; }
            _compute_call POST /cli/compute/nodes/take-owner "$(_compute_json K2_CJ_node="$1" K2_CJ_preview_j=true)" tcp
            local tname tfp
            tname="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin)["node"])')"
            tfp="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin)["fingerprint"])')"
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
print("Take over %s?" % v["node"])
print("  node key (full): %s" % v["fingerprint"])
print("  owner until now: %s" % (v.get("from") or "another server"))
print("  The node only SAYS this server owns it. Go on only if you changed its owner yourself and that key is the node you know.")
print("  This server becomes its admin (root admin on that machine: updates, policy, servers, approvals).")
print("  Every compute:<workspace>/* secret grant starts sending its secrets to it:")
if not v.get("grantsKnown"):
    print("    " + v["secretGrantsText"])
elif not v.get("secretGrants"):
    print("    none today")
else:
    for g in v["secretGrants"]:
        print("    %s: %s" % (g["workspace"], g["secret"]))' >&2
            [ -r /dev/tty ] || { echo '{"error":"needs_a_person","hint":"take-owner asks you to type the node name: run it in a terminal"}' >&2; exit 3; }
            printf 'Type the node name (%s) to take it over: ' "$tname" >&2
            local typed=""
            IFS= read -r typed </dev/tty || typed=""
            [ "$typed" = "$tname" ] || { echo '{"error":"not_confirmed","hint":"the name did not match; nothing changed"}' >&2; exit 3; }
            local tid
            _compute_call GET /cli/compute/nodes/info "node=$(urlencode "$tname")"
            tid="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')"
            local tok
            tok="$(_vault_confirm_token node-admin "take-owner:$tid" "take over $tname ($tfp)")" || exit 3
            _compute_call POST /cli/compute/nodes/take-owner "$(_compute_json K2_CJ_node="$tid" K2_CJ_confirmToken="$tok")" tcp
            tok=""
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); print("%s is this server'"'"'s now (taken over from %s): its admin, updates, servers and approvals are here." % (v["node"], v.get("from") or "its owner"))'
            ;;
        policy)
            local node="${1:-}" act="${2:-show}"
            [ -n "$node" ] || { echo "usage: k2 compute node policy <node> show|set key=value..." >&2; exit 2; }
            shift 2 2>/dev/null || shift $#
            case "$act" in
                show)
                    _compute_call GET /cli/compute/nodes/policy "node=$(urlencode "$node")"
                    for a in "$@"; do [ "$a" = "--json" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }; done
                    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
print("%s (%s, remote admin %s)" % (v["node"], "online" if v["online"] else "offline", v.get("remoteAdmin") or "unknown"))
p=v.get("policy")
if not p: print("  " + v.get("hint",""))
else:
    for k in sorted(p): print("  %-18s %s" % (k, json.dumps(p[k])))'
                    ;;
                set)
                    local reason="" pairs=()
                    while [ $# -gt 0 ]; do
                        case "$1" in
                            --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                            *=*) pairs+=("$1"); shift ;;
                            *) echo "usage: k2 compute node policy <node> set key=value... [--reason …]" >&2; exit 2 ;;
                        esac
                    done
                    [ ${#pairs[@]} -gt 0 ] || { echo "usage: k2 compute node policy <node> set key=value..." >&2; exit 2; }
                    local set_json
                    set_json="$(_compute_kv_json "${pairs[@]}")" || exit 2
                    _compute_call POST /cli/compute/nodes/policy/set "$(_compute_json K2_CJ_node="$node" K2_CJ_set_j="$set_json" K2_CJ_reason="$reason")"
                    if printf '%s' "$_CP_BODY" | grep -q '"held": *true'; then
                        _compute_admin_held_or_approve
                    fi
                    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s: %s" % (v["node"], v.get("note","ok")))'
                    ;;
                *) echo "usage: k2 compute node policy <node> show|set key=value..." >&2; exit 2 ;;
            esac
            ;;
        health)
            [ -n "${1:-}" ] || { echo "usage: k2 compute node health <node> [--json]" >&2; exit 2; }
            _compute_call GET /cli/compute/nodes/health "node=$(urlencode "$1")"
            for a in "$@"; do [ "$a" = "--json" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }; done
            _compute_render_health
            ;;
        update|rollback)
            local node="" canary=0 now="" all="" batch=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --canary) canary=1; shift ;;
                    --now) now=1; shift ;;
                    --all) all=1; shift ;;
                    --batch)
                        batch="${2:-}"
                        case "$batch" in ''|*[!0-9]*) echo "usage: --batch N (a number of nodes; 0 = all at once)" >&2; exit 2 ;; esac
                        shift 2 ;;
                    -*) echo "usage: k2 compute node $sub <node> [--now]   (update also: --all [--batch N])" >&2; exit 2 ;;
                    *) node="$1"; shift ;;
                esac
            done
            if [ "$all" = "1" ]; then
                [ "$sub" = "update" ] && [ -z "$node" ] || { echo "usage: k2 compute node update --all [--batch N] [--now]   (no node name with --all)" >&2; exit 2; }
                _compute_call POST /cli/compute/nodes/update "$(_compute_json K2_CJ_all_b=1 K2_CJ_now_b="$now" K2_CJ_batch_j="${batch:-0}")"
                _compute_render_rollout 0
                return 0
            fi
            [ -n "$batch" ] && { echo "usage: --batch goes with --all" >&2; exit 2; }
            [ -n "$node" ] || { echo "usage: k2 compute node $sub <node> [--now]" >&2; exit 2; }
            _compute_call POST "/cli/compute/nodes/$sub" "$(_compute_json K2_CJ_node="$node" K2_CJ_canary_b="$canary" K2_CJ_now_b="$now")"
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); u=v.get("update") or {}
print("%s: %s%s. %s" % (v["node"], u.get("state"), (" " + u["version"]) if u.get("version") else "", v.get("note","")))'
            ;;
        rollout)
            local verb="show" as_json=0 id=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    show|pause|resume|stop) verb="$1"; shift ;;
                    --json) as_json=1; shift ;;
                    --id) _need_value "$@"; id="${2:-}"; shift 2 ;;
                    *) echo "usage: k2 compute node rollout [show|pause|resume|stop] [--id ID] [--json]" >&2; exit 2 ;;
                esac
            done
            if [ "$verb" = "show" ]; then
                _compute_call GET /cli/compute/nodes/rollout ""
            else
                _compute_call POST "/cli/compute/nodes/rollout/$verb" "$(_compute_json K2_CJ_id="$id")"
            fi
            _compute_render_rollout "$as_json"
            ;;
        wall)
            # Q5 (0.46.4): turn the Linux job wall on; operate on 0.46.4+ nodes.
            local node="" restart=1 reason=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --no-restart) restart=0; shift ;;
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    -*) echo "usage: k2 compute node wall <node> [--no-restart] [--reason \"…\"]" >&2; exit 2 ;;
                    *) node="$1"; shift ;;
                esac
            done
            [ -n "$node" ] || { echo "usage: k2 compute node wall <node> [--no-restart] [--reason \"…\"]" >&2; exit 2; }
            local restart_j=true
            [ "$restart" = "0" ] && restart_j=false
            _compute_call POST /cli/compute/nodes/wall "$(_compute_json K2_CJ_node="$node" K2_CJ_restart_j="$restart_j" K2_CJ_reason="$reason")"
            if printf '%s' "$_CP_BODY" | grep -q '"held": *true'; then
                _compute_admin_held_or_approve
            fi
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s: %s" % (v["node"], v.get("note","ok")))'
            ;;
        alerts)
            local node="" after="" to="" have_to=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --after) _need_value "$@"; after="${2:-}"; shift 2 ;;
                    --to) _need_value "$@"; to="${2:-}"; have_to=1; shift 2 ;;
                    *) node="$1"; shift ;;
                esac
            done
            [ -n "$node" ] || [ "$have_to" = "1" ] || { echo "usage: k2 compute node alerts <node> [--after 10m|off] | --to <workspace>|none" >&2; exit 2; }
            local after_j=""
            if [ -n "$node" ]; then
                case "$after" in
                    "") after_j="" ;;
                    off|none) after_j='"off"' ;;
                    *) after_j="$(_compute_secs "$after")" ;;
                esac
            fi
            local to_val=""
            [ "$have_to" = "1" ] && to_val="${to:-none}"
            _compute_call POST /cli/compute/nodes/alerts "$(_compute_json K2_CJ_node="$node" K2_CJ_after_j="$after_j" K2_CJ_to="$to_val")" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
if "alertsTo" in v: print("alerts go to: %s" % (v["alertsTo"] or "nobody (unset)"))
if "node" in v:
    a=v.get("alertAfterSecs")
    print("%s: %s" % (v["node"], ("offline alert after %dm" % (a // 60)) if a else "no offline alert"))'
            ;;
        *)
            echo "usage: k2 compute node add|confirm|remove|rename|pause|drain|resume|pinned-only|label|labels|route|health|policy|update|rollout|rollback|wall|alerts|admin|servers|packages …" >&2
            exit 2
            ;;
    esac
}

# A k2-node rollout (§5.10): one line, then each node's place.
_compute_render_rollout() {
    if [ "${1:-0}" = "1" ]; then
        printf '%s\n' "$_CP_BODY"
        return 0
    fi
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); r=v.get("rollout")
if not r:
    print("no rollout yet (k2 compute node update --all starts one)%s" % ("" if v.get("follow", True) else "; auto-follow (compute.nodes.follow) is off"))
    sys.exit(0)
p=r.get("position") or {}
how="all at once" if r.get("now") else "a few per OS/arch at a time" + ((", at most %d in all" % r["batchSize"]) if r.get("batchSize") else "")
print("rollout %s: k2-node %s, %s, %s (%s of %s settled; %s)" % (r["id"][:8], r["toVersion"], r["state"], r["trigger"], p.get("settled"), p.get("total"), how))
if r.get("note"): print("  " + r["note"])
for n in r.get("nodes") or []:
    why=(" " + n["code"]) if n.get("code") else ""
    print("  %-14s %s%s%s" % (n["node"], n["state"], why, (": " + n["detail"]) if n.get("detail") and (n["state"] in ("skipped","failed","refused","timed_out") or (n.get("code") or "").startswith("waiting_")) else ""))
if v.get("note"): print(v["note"])'
}

# A package request held for this server's owner (`pkgHeld`): say so and
# exit 2, like every held change. With permission cards on, the daemon's
# Ask with: line (k2 permission request compute.packages request=<id> …)
# prints last, at exit, and brings the request to the owner as a card.
_compute_pkg_held_exit() {
    printf '%s' "$_CP_BODY" | grep -q '"pkgHeld": *true' || return 0
    local id
    id="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print((json.load(sys.stdin).get("request") or {}).get("id") or "")')"
    echo "held for the owner: package request $id" >&2
    echo "  the owner approves it on the card, in Settings → Cores → Compute → Machine settings → Waiting for you, or outside K2: k2 compute node packages approve $id" >&2
    if _permission_in_body "$_CP_BODY"; then
        echo "  to ask the owner in chat now, run the Ask with: line below: it puts this same request on a card." >&2
    fi
    echo "  you get a [compute] message when it's decided; then run your job again" >&2
    exit 2
}

# `k2 compute node packages …` (0.46.9, prd-compute-self-serve-environments-v1
# §6.3): what a node can install for this server, and asking its owner for
# more. Thin: every rule lives in the daemon (compute_pkg.rs).
_compute_node_packages_usage() {
    cat <<'EOF'
%include cli/text/help/compute/node/packages.txt
EOF
}

cmd_compute_node_packages() {
    local first="${1:-}"
    case "$first" in
        ""|help|--help|-h) _compute_node_packages_usage; return 0 ;;
    esac
    local as_json=0 a
    for a in "$@"; do [ "$a" = "--json" ] && as_json=1; done
    case "$first" in
        request)
            shift
            local nodes="" why="" job="" ask_usage='usage: k2 compute node packages request <node>[,<node>…] <name>[,<name>…] --why "…" [--job ID]'
            local -a names=()
            while [ $# -gt 0 ]; do
                case "$1" in
                    --why) _need_value "$@"; why="${2:-}"; shift 2 ;;
                    --job) _need_value "$@"; job="${2:-}"; shift 2 ;;
                    --json) shift ;;
                    -*) echo "$ask_usage (unknown flag '$1')" >&2; exit 2 ;;
                    *) if [ -z "$nodes" ]; then nodes="$1"; else names+=("$1"); fi; shift ;;
                esac
            done
            [ -n "$nodes" ] && [ "${#names[@]}" -gt 0 ] || { echo "$ask_usage" >&2; exit 2; }
            [ -n "$why" ] || { echo "$ask_usage (--why: one line the owner reads on the card, e.g. \"tauri build needs webkit2gtk\")" >&2; exit 2; }
            local nodes_json names_json
            nodes_json="$(python3 -c 'import json,sys; print(json.dumps([x.strip() for x in sys.argv[1].split(",") if x.strip()]))' "$nodes")"
            names_json="$(python3 -c '
import json, sys
out = []
for a in sys.argv[1:]:
    out += [x.strip() for x in a.split(",") if x.strip()]
print(json.dumps(out))' "${names[@]}")"
            _compute_call POST /cli/compute/nodes/packages/request "$(_compute_json K2_CJ_nodes_j="$nodes_json" K2_CJ_names_j="$names_json" K2_CJ_why="$why" K2_CJ_job="$job" K2_CJ_workspace="$(_compute_ws "")")"
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; _compute_pkg_held_exit; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
r = v.get("request") or {}
print("request %s: %s" % (r.get("id"), r.get("summary") or ""))
for row in r.get("rows") or []:
    d = row.get("dry") or {}
    extra = ""
    if d.get("installs"):
        extra = " · installs %d package(s)%s" % (len(d["installs"]), (", %s MB" % d["size_mb"]) if d.get("size_mb") is not None else "")
    if d.get("refusal"):
        extra += " · would be refused: " + d["refusal"]
    print("  %-14s %-9s %s%s" % (row.get("node"), row.get("state"), " ".join(row.get("names") or []), extra))
for c in v.get("cant") or []:
    print("  not asked: " + c)
if v.get("hint"):
    print(v["hint"])'
            # Held for this server's owner: exit 2 (sent to another
            # server's owner only: exit 0, you hear back by message).
            _compute_pkg_held_exit
            ;;
        requests|list|ls)
            shift
            local q=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --node) _need_value "$@"; q="$q&node=$(urlencode "${2:-}")"; shift 2 ;;
                    --state) _need_value "$@"; q="$q&state=$(urlencode "${2:-}")"; shift 2 ;;
                    --limit) _need_value "$@"; q="$q&limit=$(urlencode "${2:-}")"; shift 2 ;;
                    --json) shift ;;
                    *) echo "usage: k2 compute node packages requests [--node N] [--state pending|approved|installed|denied|failed|expired|all] [--limit N] [--json]" >&2; exit 2 ;;
                esac
            done
            # The owner's view needs no passport: outside K2 it goes over TCP.
            if _compute_in_session; then
                _compute_call GET /cli/compute/nodes/packages/requests "${q#&}"
            else
                _compute_call GET /cli/compute/nodes/packages/requests "${q#&}" tcp
            fi
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c '
import json, sys, time
v = json.load(sys.stdin)
rows = v.get("requests") or []
if not rows:
    print("no package requests")
def ago(t):
    d = max(int(time.time()) - int(t or 0), 0)
    return "now" if d < 60 else ("%dm ago" % (d // 60) if d < 3600 else ("%dh ago" % (d // 3600) if d < 86400 else "%dd ago" % (d // 86400)))
seen = set()
for r in rows:
    origin = {"own": "", "sent": "asked %s" % r.get("server"), "fwd": "from %s" % r.get("server")}.get(r.get("origin"), r.get("origin") or "")
    print("%-21s %-9s %-14s %-8s %s%s" % (r.get("batchId"), r.get("state"), r.get("node"), ago(r.get("createdAt")), " ".join(r.get("names") or []), ("  (" + origin + ")") if origin else ""))
    who = r.get("askedBy") or "?"
    print("%21s asked by %s%s%s" % ("", who, (" for job " + r["jobId"][:8]) if r.get("jobId") else "", (": " + r["why"]) if r.get("why") else ""))
    d = r.get("dry") or {}
    if d.get("installs"):
        print("%21s installs %d package(s)%s" % ("", len(d["installs"]), (", %s MB" % d["size_mb"]) if d.get("size_mb") is not None else ""))
    if d.get("refusal"):
        print("%21s would be refused: %s" % ("", d["refusal"]))
    if r.get("note") or r.get("decidedBy"):
        print("%21s %s%s" % ("", ("by " + r["decidedBy"] + " ") if r.get("decidedBy") else "", r.get("note") or ""))
if v.get("canDecide") and any(r.get("state") == "pending" and r.get("origin") != "sent" for r in rows):
    print("decide: k2 compute node packages approve|deny <request> [--add] [--note \"…\"]")'
            ;;
        approve|deny)
            shift
            local id="" note="" add=0 dec_usage="usage: k2 compute node packages $first <request> [--note \"…\"]"
            [ "$first" = "approve" ] && dec_usage="usage: k2 compute node packages approve <request> [--add] [--note \"…\"]"
            while [ $# -gt 0 ]; do
                case "$1" in
                    --note|--why) _need_value "$@"; note="${2:-}"; shift 2 ;;
                    --add) add=1; shift ;;
                    --json) shift ;;
                    -*) echo "$dec_usage (unknown flag '$1')" >&2; exit 2 ;;
                    *) [ -z "$id" ] || { echo "$dec_usage (one request)" >&2; exit 2; }; id="$1"; shift ;;
                esac
            done
            [ -n "$id" ] || { echo "$dec_usage" >&2; exit 2; }
            [ "$first" = "deny" ] && [ "$add" = "1" ] && { echo "usage: --add goes with approve (it puts the names on the server's approved list)" >&2; exit 2; }
            if _compute_in_session; then
                echo '{"error":"owner_only","hint":"only the owner or an Admin decides package requests, in person: the card in chat, Settings → Cores → Compute → Machine settings → Waiting for you, or this command from a terminal outside K2. An agent can never approve."}' >&2
                exit 3
            fi
            # Show what is decided first: the names, nodes and install set.
            _compute_call GET /cli/compute/nodes/packages/requests "state=pending&limit=500" tcp
            local full
            full="$(printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
want = sys.argv[1]
rows = [r for r in json.load(sys.stdin).get("requests") or [] if r.get("origin") != "sent"]
ids = sorted({r["batchId"] for r in rows if r["batchId"] == want or r["id"] == want or r["batchId"].startswith(want)})
if len(ids) != 1:
    sys.exit(1)
b = ids[0]
print(b)
for r in rows:
    if r["batchId"] != b:
        continue
    d = r.get("dry") or {}
    sys.stderr.write("  %s on %s (%s), for %s%s\n" % (" ".join(r.get("names") or []), r.get("node"), r.get("host") or "?", r.get("askedBy") or "?", (" via " + r["server"]) if r.get("origin") == "fwd" else ""))
    if r.get("why"):
        sys.stderr.write("    why: %s\n" % r["why"])
    if d.get("installs"):
        sys.stderr.write("    installs %d package(s)%s: %s\n" % (len(d["installs"]), (", %s MB" % d["size_mb"]) if d.get("size_mb") is not None else "", " ".join(d["installs"])))
' "$id")" || full="$id"
            local approve_j=false
            [ "$first" = "approve" ] && approve_j=true
            local add_j=""
            [ "$add" = "1" ] && add_j=true
            _compute_call POST /cli/compute/nodes/packages/decide "$(_compute_json K2_CJ_request="$full" K2_CJ_approve_j="$approve_j" K2_CJ_add_j="$add_j" K2_CJ_note="$note")" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
for r in v.get("rows") or []:
    print("%s %s on %s%s" % (r.get("state"), r.get("request"), r.get("node"), (": " + r["note"]) if r.get("note") else ""))'
            ;;
        policy)
            shift
            local node="" server="" reason="" pol_usage='usage: k2 compute node packages policy <node> [<server>] [level=list|profiles|official] [profiles=a,b] [max_install_mb=N] [--reason "…"]'
            local -a pairs=()
            while [ $# -gt 0 ]; do
                case "$1" in
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    --json) shift ;;
                    -*) echo "$pol_usage (unknown flag '$1')" >&2; exit 2 ;;
                    *=*) pairs+=("$1"); shift ;;
                    *)
                        if [ -z "$node" ]; then node="$1"
                        elif [ -z "$server" ]; then server="$1"
                        else echo "$pol_usage" >&2; exit 2
                        fi
                        shift ;;
                esac
            done
            [ -n "$node" ] || { echo "$pol_usage" >&2; exit 2; }
            if [ "${#pairs[@]}" -eq 0 ]; then
                # Show: this server's policy there (the node reports only
                # the caller's; every server's is at the machine).
                _compute_call GET /cli/compute/nodes/packages "node=$(urlencode "$node")"
                [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
                printf '%s' "$_CP_BODY" | K2_CP_SERVER="$server" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
p = v.get("packages")
if not isinstance(p, dict):
    print("%s: %s" % (v.get("node"), v.get("note") or "no package status"))
    sys.exit(0)
print("%s: %s for this server" % (v.get("node"), p.get("policy")))
if os.environ.get("K2_CP_SERVER") not in ("", "own"):
    print("  (a node reports only the asking server'"'"'s policy; every server'"'"'s, at the machine: k2-node packages list)")'
                exit 0
            fi
            local body
            body="$(K2_PP_NODE="$node" K2_PP_SERVER="${server:-own}" K2_PP_REASON="$reason" python3 -c '
import json, os, sys
out = {"node": os.environ["K2_PP_NODE"], "server": os.environ["K2_PP_SERVER"]}
if os.environ.get("K2_PP_REASON"):
    out["reason"] = os.environ["K2_PP_REASON"]
for kv in sys.argv[1:]:
    k, _, v = kv.partition("=")
    if k == "level":
        if v not in ("list", "profiles", "official"):
            sys.stderr.write("usage: level=list|profiles|official\n"); sys.exit(2)
        out["level"] = v
    elif k == "profiles":
        out["profiles"] = [x.strip() for x in v.split(",") if x.strip()]
    elif k == "max_install_mb":
        if not v.isdigit():
            sys.stderr.write("usage: max_install_mb=N (megabytes per request, 1 to 65536)\n"); sys.exit(2)
        out["maxInstallMb"] = int(v)
    else:
        sys.stderr.write("usage: %s: the keys are level, profiles and max_install_mb\n" % k); sys.exit(2)
print(json.dumps(out))' "${pairs[@]}")" || exit 2
            _compute_call POST /cli/compute/nodes/packages/policy "$body"
            if printf '%s' "$_CP_BODY" | grep -q '"held": *true'; then
                _compute_admin_held_or_approve
            fi
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s: %s" % (v.get("node"), v.get("note") or "ok"))'
            ;;
        -*)
            echo "usage: k2 compute node packages <node> | request | requests | approve | deny | policy … (k2 compute node packages --help)" >&2
            exit 2
            ;;
        *)
            # k2 compute node packages <node> [--json]
            local node="$first"
            shift
            for a in "$@"; do
                [ "$a" = "--json" ] || { echo "usage: k2 compute node packages <node> [--json]" >&2; exit 2; }
            done
            _compute_call GET /cli/compute/nodes/packages "node=$(urlencode "$node")"
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c '
import json, sys, time
v = json.load(sys.stdin)
print("%s%s" % (v.get("node"), ("  host: " + v["hostLine"]) if v.get("hostLine") else ""))
p = v.get("packages")
if not isinstance(p, dict):
    print("  " + (v.get("note") or "no package status from this node"))
else:
    print("  manager    %s" % (p.get("manager") or "?"))
    print("  policy     %s (for this server; set by %s)" % (p.get("policy"), v.get("owner") or "its owner"))
    ap = p.get("approved") or []
    print("  approved   %s" % (" ".join(ap) if ap else "(none)"))
    ins = p.get("installed") or []
    print("  installed  %s" % (" ".join(ins) if ins else "(none of those reported)"))
    age = p.get("indexAgeSecs")
    if isinstance(age, (int, float)) and age > 86400:
        print("  index      %dd old (K2 refreshes apt/zypper before an install; an Arch node needs its owner to upgrade first)" % (age // 86400))
    if p.get("openRequests"):
        print("  open       %s request(s) wait for its owner" % p["openRequests"])
if not v.get("takesRequests"):
    print("  requests   this node takes none from K2 (older k2-node, or a Mac): its owner installs at the machine")
rows = v.get("requests") or []
for r in rows:
    print("  %-21s %-9s %s" % (r.get("batchId"), r.get("state"), " ".join(r.get("names") or [])))
print("ask for more: k2 compute node packages request %s <name>[,<name>…] --why \"…\"" % v.get("node"))'
            ;;
    esac
}

# `k2 compute node servers <node> [add|approve|deny|limits|pause|resume|revoke|owner …]`
# (node sharing, 0.46.3: prd-compute-shared-queue-v1 §9; owner, 0.46.4:
# prd-macos-tenant-compute-v1 §6).
cmd_compute_node_servers() {
    local node="${1:-}"
    [ -n "$node" ] && [ "${node#-}" = "$node" ] || { echo "usage: k2 compute node servers <node> [add|approve|deny|limits|pause|resume|revoke|owner …] (k2 compute --help)" >&2; exit 2; }
    shift
    local act="${1:-list}"
    [ "$act" = "--json" ] && act=list
    [ $# -gt 0 ] && [ "$act" != "list" ] && shift
    [ "$act" = "list" ] && [ "${1:-}" = "list" ] && shift
    local as_json=0 a
    for a in "$@"; do [ "$a" = "--json" ] && as_json=1; done
    case "$act" in
        list|ls)
            local q="node=$(urlencode "$node")"
            for a in "$@"; do [ "$a" = "--refresh" ] && q="$q&refresh=1"; done
            _compute_call GET /cli/compute/nodes/servers "$q" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            _compute_render servers
            ;;
        add)
            local url="" code="" code_stdin=0 trust="own" forv="" reason="" pairs=()
            while [ $# -gt 0 ]; do
                case "$1" in
                    --url) _need_value "$@"; url="${2:-}"; shift 2 ;;
                    --code) _need_value "$@"; code="${2:-}"; shift 2 ;;
                    --code-stdin) code_stdin=1; shift ;;
                    --trust) _need_value "$@"; trust="${2:-}"; shift 2 ;;
                    --for) _need_value "$@"; forv="${2:-}"; shift 2 ;;
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    --weight) _need_value "$@"; pairs+=("weight=${2:-}"); shift 2 ;;
                    --max-running) _need_value "$@"; pairs+=("max_running=${2:-}"); shift 2 ;;
                    --max-queued) _need_value "$@"; pairs+=("max_queued=${2:-}"); shift 2 ;;
                    --cpu-hours) _need_value "$@"; pairs+=("cpu_hours_day=${2:-}"); shift 2 ;;
                    --max-time) local mt; mt="$(_compute_secs "${2:-}")" || exit 2; pairs+=("max_job_secs=$mt"); shift 2 ;;
                    --cpus) _need_value "$@"; pairs+=("max_cpus=${2:-}"); shift 2 ;;
                    --mem) _need_value "$@"; local m="${2:-}"; pairs+=("max_mem_gb=${m%[Gg]}"); shift 2 ;;
                    --disk) _need_value "$@"; local d="${2:-}"; pairs+=("disk_gb=${d%[Gg]}"); shift 2 ;;
                    --network) _need_value "$@"; pairs+=("network=\"${2:-}\""); shift 2 ;;
                    --gate) pairs+=("gate=true" "top_class=\"gate\""); shift ;;
                    --exclusive) pairs+=("exclusive=true"); shift ;;
                    --json) shift ;;
                    *) echo "usage: k2 compute node servers <node> add --url URL --code-stdin | --code CODE.FP [--trust own|team] [--for 7d|none] [limits…] (unknown '$1')" >&2; exit 2 ;;
                esac
            done
            # The code off argv (2026-10-28): --code-stdin (or --code -)
            # reads one line from stdin; no --code at all takes
            # $K2_NODE_ENROLL_CODE. A code on the command line is visible
            # to other users on this machine.
            if [ "$code_stdin" = 1 ]; then
                [ -z "$code" ] || { echo "k2 compute node servers add: --code-stdin or --code, not both" >&2; exit 2; }
                _cli_read_secret_stdin "Pairing code: "
                code="${_K2_SECRET%$'\r'}"; _K2_SECRET=""
                [ -n "$code" ] || { echo "k2 compute node servers add: --code-stdin: no code on stdin" >&2; exit 2; }
            elif [ "$code" = "-" ]; then
                IFS= read -r code || true
                code="${code%$'\r'}"
            elif [ -z "$code" ] && _envn_any NODE_ENROLL_CODE; then
                _envn_into code NODE_ENROLL_CODE
            fi
            [ -n "$url" ] && [ -n "$code" ] || { echo "usage: k2 compute node servers <node> add --url URL --code-stdin < code-file (or K2_NODE_ENROLL_CODE) [--trust own|team] [--for 7d|none] (a code on the command line, --code CODE.FP, is visible to other users on this machine)" >&2; exit 2; }
            local for_n=""
            case "$forv" in
                "") for_n="" ;;
                none|never|0) for_n=0 ;;
                *d)
                    # Digits only reach $(( )), as in _compute_secs.
                    [[ "${forv%d}" =~ ^[0-9]+$ ]] || { echo "usage: k2 compute node servers <node> add --url URL --code-stdin [--for 7d|12h|none] (bad --for '$forv')" >&2; exit 2; }
                    for_n=$(( 10#${forv%d} * 86400 )) ;;
                *) for_n="$(_compute_secs "$forv")" || exit 2 ;;
            esac
            local set_json
            set_json="$(_compute_kv_json ${pairs[@]+"${pairs[@]}"})" || exit 2
            _compute_call POST /cli/compute/nodes/servers/add "$(_compute_json K2_CJ_node="$node" K2_CJ_url="$url" K2_CJ_code_s="$code" \
                K2_CJ_trust="$trust" K2_CJ_forSecs_n="$for_n" K2_CJ_set_j="$set_json" K2_CJ_reason="$reason")" tcp
            code=""
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
if v.get("warning"): print("note: " + v["warning"], file=sys.stderr)'
            _compute_admin_held_or_approve
            ;;
        approve) [ -n "${1:-}" ] || { echo "usage: k2 compute node servers <node> approve <request>" >&2; exit 2; }; _compute_admin_approve "$1" ;;
        deny) cmd_compute_node_admin deny "$@" ;;
        limits)
            local server="${1:-}" reason="" forv="" prio="" pairs=()
            [ -n "$server" ] && [ "${server#-}" = "$server" ] || { echo "usage: k2 compute node servers <node> limits <server> [--weight N] [--reason TEXT] key=value…" >&2; exit 2; }
            shift
            while [ $# -gt 0 ]; do
                case "$1" in
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    # Tiers (0.46.5): does this server's --tier priority count
                    # on the node? Its own body key (kept in the node's
                    # queue.toml, never in the share); a 0.46.5 node only.
                    priority=true|priority=yes|priority=1) prio=1; shift ;;
                    priority=false|priority=no|priority=0) prio=0; shift ;;
                    priority=*) echo "usage: priority=true|false" >&2; exit 2 ;;
                    --weight) _need_value "$@"; pairs+=("weight=${2:-}"); shift 2 ;;
                    for=*) forv="${1#for=}"; shift ;;
                    --for) _need_value "$@"; forv="${2:-}"; shift 2 ;;
                    max_job_secs=*h|max_job_secs=*m|max_job_secs=*s) local mt; mt="$(_compute_secs "${1#max_job_secs=}")" || exit 2; pairs+=("max_job_secs=$mt"); shift ;;
                    network=*|top_class=*) pairs+=("${1%%=*}=\"${1#*=}\""); shift ;;
                    *=*) pairs+=("$1"); shift ;;
                    --json) shift ;;
                    *) echo "usage: k2 compute node servers <node> limits <server> key=value… (unknown '$1')" >&2; exit 2 ;;
                esac
            done
            local for_n=""
            case "$forv" in
                "") for_n="" ;;
                none|never|0) for_n=0 ;;
                *d)
                    # Digits only reach $(( )), as in _compute_secs.
                    [[ "${forv%d}" =~ ^[0-9]+$ ]] || { echo "usage: k2 compute node servers <node> limits <server> [for=7d|12h|none] key=value… (bad for '$forv')" >&2; exit 2; }
                    for_n=$(( 10#${forv%d} * 86400 )) ;;
                *) for_n="$(_compute_secs "$forv")" || exit 2 ;;
            esac
            [ ${#pairs[@]} -gt 0 ] || [ -n "$for_n" ] || [ -n "$prio" ] || { echo "usage: k2 compute node servers <node> limits <server> key=value… (at least one)" >&2; exit 2; }
            local set_json
            set_json="$(_compute_kv_json ${pairs[@]+"${pairs[@]}"})" || exit 2
            _compute_call POST /cli/compute/nodes/servers/limits "$(_compute_json K2_CJ_node="$node" K2_CJ_server="$server" K2_CJ_set_j="$set_json" K2_CJ_forSecs_n="$for_n" K2_CJ_reason="$reason" K2_CJ_priority_b="$prio")" tcp
            if printf '%s' "$_CP_BODY" | grep -q '"held": *true'; then
                _compute_admin_held_or_approve
            fi
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s on %s: %s" % (v.get("server"), v["node"], v.get("note","ok")))'
            ;;
        pause|resume)
            [ -n "${1:-}" ] || { echo "usage: k2 compute node servers <node> $act <server>" >&2; exit 2; }
            _compute_call POST /cli/compute/nodes/servers/pause "$(_compute_json K2_CJ_node="$node" K2_CJ_server="$1" K2_CJ_action="$act")" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("%s on %s: %s. %s" % (v["server"], v["node"], v["action"].split(".")[-1] + "d", v["note"]))'
            ;;
        max)
            # The owner's cap on servers (0.46.20): 1-8, or none (no cap).
            # Lowering applies at once; raising or none waits for the owner.
            local mx="${1:-}"
            case "$mx" in
                none) mx="" ;;
                [1-8]) ;;
                *) echo "usage: k2 compute node servers <node> max <1-8|none>" >&2; exit 2 ;;
            esac
            _compute_call POST /cli/compute/nodes/servers/max "$(_compute_json K2_CJ_node="$node" K2_CJ_max_n="$mx")" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            if printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; sys.exit(0 if json.load(sys.stdin).get("held") else 1)'; then
                _compute_admin_held_or_approve
            fi
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("cap on %s: %s" % (sys.argv[1], sys.argv[2] or "none"))' "$node" "${1:-}"
            ;;
        revoke)
            local server="" now=0 wipe=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --now) now=1; shift ;;
                    --wipe) wipe=1; shift ;;
                    --json) shift ;;
                    -*) echo "usage: k2 compute node servers <node> revoke <server> [--now] [--wipe]" >&2; exit 2 ;;
                    *) server="$1"; shift ;;
                esac
            done
            [ -n "$server" ] || { echo "usage: k2 compute node servers <node> revoke <server> [--now] [--wipe]" >&2; exit 2; }
            _compute_call POST /cli/compute/nodes/servers/revoke "$(_compute_json K2_CJ_node="$node" K2_CJ_server="$server" K2_CJ_now_b="$now" K2_CJ_wipe_b="$wipe")" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("revoked %s on %s: %s" % (v["server"], v["node"], v["note"]))'
            ;;
        owner)
            local server="" old="keep" caches="move" now=0 reason=""
            local usage="usage: k2 compute node servers <node> owner <server> [--old keep|revoke] [--caches move|wipe] [--now] [--reason TEXT]"
            while [ $# -gt 0 ]; do
                case "$1" in
                    --old) _need_value "$@"; old="${2:-}"; shift 2 ;;
                    --caches) _need_value "$@"; caches="${2:-}"; shift 2 ;;
                    --now) now=1; shift ;;
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    --json) shift ;;
                    -*) echo "$usage" >&2; exit 2 ;;
                    *) server="$1"; shift ;;
                esac
            done
            [ -n "$server" ] || { echo "$usage" >&2; exit 2; }
            case "$old" in keep|revoke) ;; *) echo "$usage (--old is keep or revoke)" >&2; exit 2 ;; esac
            case "$caches" in move|wipe) ;; *) echo "$usage (--caches is move or wipe)" >&2; exit 2 ;; esac
            _compute_call POST /cli/compute/nodes/servers/owner "$(_compute_json K2_CJ_node="$node" K2_CJ_server="$server" K2_CJ_old="$old" \
                K2_CJ_caches="$caches" K2_CJ_now_b="$now" K2_CJ_reason="$reason")" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
if v.get("note"): print("note: " + v["note"], file=sys.stderr)'
            _compute_admin_held_or_approve
            ;;
        *)
            echo "usage: k2 compute node servers <node> [add|approve|deny|limits|pause|resume|revoke|owner …]" >&2
            exit 2
            ;;
    esac
}

# key=value… → a JSON object. Values parse as JSON when they can (numbers,
# true/false, [lists]); a,b,c for names/labels becomes a list; else string.
_compute_kv_json() {
    python3 -c '
import json, sys
out = {}
for a in sys.argv[1:]:
    k, _, v = a.partition("=")
    k = k.strip()
    if not k:
        print("usage: key=value", file=sys.stderr); sys.exit(2)
    try:
        val = json.loads(v)
    except Exception:
        val = v
    if k in ("names", "labels") and isinstance(val, str):
        val = [x for x in val.split(",") if x]
    out[k] = val
print(json.dumps(out))' "$@"
}

_compute_render_health() {
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys, time
v = json.load(sys.stdin)
f = v.get("facts") or {}
def gb(b): return "%d GB" % (b // (1 << 30)) if isinstance(b, int) else "?"
seen = v.get("lastSeen")
print("%s  %s%s" % (v["node"], "online" if v["online"] else "OFFLINE", "" if v["online"] or not seen else " since " + time.strftime("%H:%M", time.localtime(seen))))
print("  k2-node %s, remote admin %s, pending approvals %s" % (v.get("nodeVersion") or "?", v.get("remoteAdmin") or "unknown", v.get("pendingApprovals", 0)))
if v.get("needsPin"):
    print("  NEEDS ONE-TIME PIN: admin commands are refused until someone runs, at that machine:")
    print("      %s" % (v.get("pinCommand") or "sudo k2-node admin pin"))
if not f:
    print("  no health report yet (needs a k2-node with health)")
else:
    if f.get("uptime_secs") is not None: print("  uptime        %dd %dh" % (f["uptime_secs"] // 86400, f["uptime_secs"] % 86400 // 3600))
    for d in f.get("disks") or []: print("  disk %-8s %s free of %s" % (d.get("path") or d.get("name"), gb(d["free_bytes"]), gb(d["total_bytes"])))
    if f.get("mem_total_bytes"): print("  memory        %s available of %s, pressure %s" % (gb(f.get("mem_available_bytes")), gb(f["mem_total_bytes"]), f.get("memory_pressure") or "?"))
    if f.get("disk_encryption"): print("  FileVault     %s%s" % (f["disk_encryption"], " (a power cut needs someone at the machine)" if f["disk_encryption"] == "on" else ""))
    ar = (f.get("sleep") or {}).get("autorestart")
    if ar is not None: print("  autorestart   %s" % ("on" if ar == 1 else "off"))
    up = f.get("updates") or {}
    if up.get("pending") is not None: print("  updates       %s pending (%s security)" % (up["pending"], up.get("security") or 0))
    if up.get("reboot_required"): print("  reboot        required")
    ex = f.get("executor") or {}
    if ex and not ex.get("reachable"): print("  executor      not answering")
    if ex.get("wall_restart_pending"): print("  wall restart  owed: a restart onto the job wall is owed; run wall.enable again (or approve the held restart): k2 compute node wall %s" % v["node"])
    for s in f.get("stuck_jobs") or []: print("  stuck job     %s (quiet %dm)" % (s["job_id"][:8], s.get("quiet_secs", 0) // 60))
    lo = f.get("leftovers")
    if isinstance(lo, dict):
        # 0.46.16: job-user processes no live job owns (reported, never killed).
        print("  leftovers     %s" % ("none (no job-user process outlives its job)" if not lo.get("count") else "%d process(es) of the job user with no live job (not killed by the check)" % lo["count"]))
        for p in lo.get("procs") or []: print("  leftover      pid %s, %s s old%s: %s" % (p.get("pid"), p.get("age_secs", "?"), (", from job %s" % p["job_id"][:8]) if p.get("job_id") else "", (p.get("cmd") or "")[:100]))
    sec = f.get("security")
    if sec:
        print("  job wall      %s%s" % (sec.get("wall"), (" (jobs run as %s)" % sec["job_user"]) if sec.get("wall") == "job_user" and sec.get("job_user") else ""))
        print("  network none  %s" % ("enforced" if sec.get("network_none") else "not enforced: network = none takes no jobs here"))
        for h in sec.get("open_homes") or []: print("  open home     %s" % h)
        for n in sec.get("notes") or []: print("  WARNING       %s" % n)
    else:
        print("  job wall      none reported (k2-node before 0.46.3: jobs run as the node user and can read its key)")
u = v.get("update")
if u: print("  update        %s %s%s" % (u.get("state"), u.get("version") or "", (" (" + u["reason"] + ")") if u.get("reason") else ""))
a = v.get("alertAfterSecs")
print("  alerts        %s, to %s" % (("offline after %dm" % (a // 60)) if a else "no offline alert", v.get("alertsTo") or "nobody (k2 compute node alerts --to <ws>)"))'
}

# A held request: the owner (outside K2) confirms right away; anyone else
# gets the request id and exit 2.
_compute_admin_held_or_approve() {
    local id
    id="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin)["request"]["id"])')"
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); r=v["request"]
print("held for the owner: %s\n  %s" % (r["id"], r["summary"]))' >&2
    if ! _compute_in_session && [ -t 0 ] && [ "$(_envn NO_APPROVE)" != "1" ]; then
        _compute_admin_approve "$id"
        exit 0
    fi
    echo "  the owner approves it in Settings → Cores → Compute → Machine settings → Waiting for you (or: k2 compute node admin approve $id, outside K2)" >&2
    # 0.46.9: with permission cards on, the daemon's Ask with: line (printed
    # last, at exit) brings this same request to the owner's chat as a card.
    if _permission_in_body "$_CP_BODY"; then
        echo "  to ask the owner in chat now, run the Ask with: line below: it puts this same request on a card." >&2
        echo "  Allow there sends it to the node, as Settings would (don't run your command again); your [permission:] turn says how it went" >&2
    fi
    exit 2
}

# Owner confirm (Touch ID / login or vault password) bound to the request,
# then approve. Never works for an agent: the daemon refuses passports, and
# the confirm needs a person.
_compute_admin_approve() {
    local id="$1"
    if _compute_in_session; then
        echo '{"error":"owner_only","hint":"approve in Settings → Cores → Compute → Machine settings → Waiting for you, or from a terminal outside K2. An agent can never approve."}' >&2
        exit 3
    fi
    _compute_call GET /cli/compute/admin/requests "state=all&limit=500" tcp
    local found full label
    found="$(printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
want = sys.argv[1]
rows = [r for r in json.load(sys.stdin)["requests"] if r["id"] == want or r["id"].startswith(want)]
if len(rows) != 1:
    sys.exit(1)
r = rows[0]
print(r["id"]); print(r["state"]); print(r["summary"][:64])
print("---"); print(r["summary"])
if r.get("reason"): print("reason: " + r["reason"])
for s in (r.get("body") or {}).get("steps") or [r.get("body") or {}]:
    if s.get("verb") == "script":
        print("--- script (%s) ---" % (s.get("args") or {}).get("interpreter", "/bin/sh"))
        print((s.get("args") or {}).get("text", ""))
'  "$id")" || { echo "{\"error\":\"request_not_found\",\"hint\":\"no single request matches '$id' (k2 compute node admin list)\"}" >&2; exit 3; }
    local state
    full="$(printf '%s\n' "$found" | sed -n 1p)"
    state="$(printf '%s\n' "$found" | sed -n 2p)"
    label="$(printf '%s\n' "$found" | sed -n 3p)"
    if [ "$state" != "pending" ]; then
        echo "{\"error\":\"not_pending\",\"hint\":\"$full is $state\"}" >&2
        exit 3
    fi
    printf '%s\n' "$found" | sed -n '5,$p' >&2
    local tok
    tok="$(_vault_confirm_token node-admin "$full" "$label")" || exit 3
    _compute_call POST /cli/compute/admin/approve "$(_compute_json K2_CJ_request="$full" K2_CJ_confirmToken="$tok")" tcp
    tok=""
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); r=v["request"]
print("approved %s: %s\n  %s" % (r["id"], r["summary"], v.get("note","")))'
}

cmd_compute_node_admin() {
    local sub="${1:-}"
    case "$sub" in
        propose|list|ls|approve|deny|withdraw) shift ;;
        ""|help|--help|-h) _compute_usage; return 0 ;;
        *) sub="propose" ;;  # PRD shape: k2 compute node admin <node> <verb> …
    esac
    case "$sub" in
        propose)
            local node="" verb="" reason="" file="" interp="" timeout="" plan="" pairs=()
            while [ $# -gt 0 ]; do
                case "$1" in
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    --file) _need_value "$@"; file="${2:-}"; shift 2 ;;
                    --interpreter) _need_value "$@"; interp="${2:-}"; shift 2 ;;
                    --timeout) timeout="$(_compute_secs "${2:-}")"; shift 2 ;;
                    --plan) _need_value "$@"; plan="${2:-}"; shift 2 ;;
                    *=*) pairs+=("$1"); shift ;;
                    *)
                        if [ -z "$node" ]; then node="$1"
                        elif [ -z "$verb" ]; then verb="$1"
                        else echo "usage: k2 compute node admin propose <node> <verb> [key=value…]" >&2; exit 2
                        fi
                        shift ;;
                esac
            done
            [ -n "$node" ] && { [ -n "$verb" ] || [ -n "$plan" ]; } || { echo "usage: k2 compute node admin propose <node> <verb> [key=value…] --reason \"…\" (or --plan plan.json)" >&2; exit 2; }
            local body
            if [ -n "$plan" ]; then
                [ -f "$plan" ] || { echo "usage: --plan needs a JSON file: {\"steps\": [{\"verb\": …, \"args\": {…}}]}" >&2; exit 2; }
                body="$(python3 -c '
import json, sys
p = json.load(open(sys.argv[1]))
steps = p["steps"] if isinstance(p, dict) else p
print(json.dumps({"node": sys.argv[2], "kind": "plan", "steps": steps, "reason": sys.argv[3] or None}))' "$plan" "$node" "$reason")" || exit 2
            else
                local args_json
                args_json="$(_compute_kv_json ${pairs[@]+"${pairs[@]}"})" || exit 2
                if [ "$verb" = "script" ]; then
                    [ -n "$file" ] && [ -f "$file" ] || { echo "usage: k2 compute node admin propose <node> script --file fix.sh --reason …" >&2; exit 2; }
                    args_json="$(python3 -c '
import json, sys
a = json.loads(sys.argv[1]); a["text"] = open(sys.argv[2]).read()
if sys.argv[3]: a["interpreter"] = sys.argv[3]
if sys.argv[4]: a["timeout_secs"] = int(sys.argv[4])
print(json.dumps(a))' "$args_json" "$file" "$interp" "$timeout")" || exit 2
                fi
                local kind=command
                case "$verb" in svc.*) kind=service ;; esac
                body="$(_compute_json K2_CJ_node="$node" K2_CJ_kind="$kind" K2_CJ_verb="$verb" K2_CJ_args_j="$args_json" K2_CJ_reason="$reason")"
            fi
            _compute_call POST /cli/compute/admin/propose "$body"
            _compute_admin_held_or_approve
            ;;
        list|ls)
            local q="" as_json=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --node) _need_value "$@"; q="$q&node=$(urlencode "${2:-}")"; shift 2 ;;
                    --state) _need_value "$@"; q="$q&state=$(urlencode "${2:-}")"; shift 2 ;;
                    --limit) _need_value "$@"; q="$q&limit=$(urlencode "${2:-}")"; shift 2 ;;
                    --json) as_json=1; shift ;;
                    *) echo "usage: k2 compute node admin list [--node N] [--state open|pending|all] [--limit N] [--json]" >&2; exit 2 ;;
                esac
            done
            _compute_call GET /cli/compute/admin/requests "${q#&}"
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys,time
v=json.load(sys.stdin)
rows=v["requests"]
if not rows: print("no admin requests")
for r in rows:
    print("%-36s %-9s %-10s %s" % (r["id"], r["state"], r.get("node") or "?", r["summary"]))
    if r.get("reason"): print("%36s reason: %s" % ("", r["reason"]))
    if r.get("denyReason"): print("%36s denied: %s" % ("", r["denyReason"]))'
            ;;
        approve)
            [ -n "${1:-}" ] || { echo "usage: k2 compute node admin approve <id>" >&2; exit 2; }
            _compute_admin_approve "$1"
            ;;
        deny)
            local id="" why=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --why) _need_value "$@"; why="${2:-}"; shift 2 ;;
                    *) id="$1"; shift ;;
                esac
            done
            [ -n "$id" ] || { echo "usage: k2 compute node admin deny <id> [--why …]" >&2; exit 2; }
            _compute_call POST /cli/compute/admin/deny "$(_compute_json K2_CJ_request="$id" K2_CJ_why="$why")" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; r=json.load(sys.stdin)["request"]; print("denied %s: %s" % (r["id"], r["summary"]))'
            ;;
        withdraw)
            [ -n "${1:-}" ] || { echo "usage: k2 compute node admin withdraw <id>" >&2; exit 2; }
            _compute_call POST /cli/compute/admin/withdraw "$(_compute_json K2_CJ_request="$1")"
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; r=json.load(sys.stdin)["request"]; print("withdrew %s" % r["id"])'
            ;;
    esac
}


# ── Share a node by offering it (0.46.20, prd-compute-share-by-assign-v1) ──

# `--for` for a share: 7d / 30d / 12h / none → seconds ("" = the default).
_compute_share_for() {
    local forv="$1"
    case "$forv" in
        "") echo "" ;;
        none|never|0) echo 0 ;;
        *d)
            # Digits only reach $(( )), as in _compute_secs.
            [[ "${forv%d}" =~ ^[0-9]+$ ]] || { echo "usage: k2 compute node share <node> --with <host> [--for 7d|30d|none] (bad --for '$forv')" >&2; exit 2; }
            echo $(( 10#${forv%d} * 86400 )) ;;
        *) _compute_secs "$forv" || exit 2 ;;
    esac
}

# k2 compute node share <node> --with <host> [--own] [--for 7d|30d|none]
#   [--jobs N] [--cpus N] [--mem 8G] [--disk 40G] [--network on|no-lan|none]
#   [--cpu-hours N] [--max-time 2h] [--gate] [--exclusive] [--priority]
#   [--reason TEXT]
# k2 compute node share withdraw <offer>
cmd_compute_node_share() {
    local usage="usage: k2 compute node share <node> --with <host> [--own] [--for 7d|30d|none] [--jobs N] [--cpus N] [--mem 8G] [--disk 40G] [--network on|no-lan|none] [--cpu-hours N] [--max-time 2h] [--gate] [--exclusive] [--priority] [--reason TEXT]"
    if [ "${1:-}" = "withdraw" ]; then
        shift
        [ -n "${1:-}" ] && [ "${1#-}" = "$1" ] || { echo "usage: k2 compute node share withdraw <offer>" >&2; exit 2; }
        _compute_call POST /cli/compute/nodes/share/withdraw "$(_compute_json K2_CJ_offer="$1")" tcp
        printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; v=json.load(sys.stdin); print("withdrew offer %s" % v["offer"])'
        return
    fi
    local node="${1:-}"
    [ -n "$node" ] && [ "${node#-}" = "$node" ] || { echo "$usage" >&2; exit 2; }
    shift
    local with="" own=0 forv="" reason="" prio=0 as_json=0 pairs=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --with) _need_value "$@"; with="${2:-}"; shift 2 ;;
            --own) own=1; shift ;;
            --for) _need_value "$@"; forv="${2:-}"; shift 2 ;;
            --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
            --jobs) _need_value "$@"; pairs+=("max_running=${2:-}"); shift 2 ;;
            --cpus) _need_value "$@"; pairs+=("max_cpus=${2:-}"); shift 2 ;;
            --mem) _need_value "$@"; local m="${2:-}"; pairs+=("max_mem_gb=${m%[Gg]}"); shift 2 ;;
            --disk) _need_value "$@"; local d="${2:-}"; pairs+=("disk_gb=${d%[Gg]}"); shift 2 ;;
            --network) _need_value "$@"; pairs+=("network=\"${2:-}\""); shift 2 ;;
            --cpu-hours) _need_value "$@"; pairs+=("cpu_hours_day=${2:-}"); shift 2 ;;
            --max-time) local mt; mt="$(_compute_secs "${2:-}")" || exit 2; pairs+=("max_job_secs=$mt"); shift 2 ;;
            --gate) pairs+=("gate=true" "top_class=\"gate\""); shift ;;
            --exclusive) pairs+=("exclusive=true"); shift ;;
            --priority) prio=1; shift ;;
            --json) as_json=1; shift ;;
            *) echo "$usage (unknown '$1')" >&2; exit 2 ;;
        esac
    done
    [ -n "$with" ] || { echo "$usage" >&2; exit 2; }
    local for_n set_json
    for_n="$(_compute_share_for "$forv")" || exit 2
    set_json="$(_compute_kv_json ${pairs[@]+"${pairs[@]}"})" || exit 2
    _compute_call POST /cli/compute/nodes/share "$(_compute_json K2_CJ_node="$node" K2_CJ_with="$with" K2_CJ_own_b="$own" \
        K2_CJ_forSecs_n="$for_n" K2_CJ_set_j="$set_json" K2_CJ_priority_b="$prio" K2_CJ_reason="$reason")" tcp
    [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); c=v.get("card") or {}
print(c.get("title","")); print(c.get("body",""))' >&2
    _compute_admin_held_or_approve
}

# k2 compute node shares [<node>] [--json]: this server's offers.
cmd_compute_node_shares() {
    local q="" as_json=0 a
    for a in "$@"; do
        case "$a" in
            --json) as_json=1 ;;
            -*) echo "usage: k2 compute node shares [<node>] [--json]" >&2; exit 2 ;;
            *) q="node=$(urlencode "$a")" ;;
        esac
    done
    _compute_call GET /cli/compute/nodes/shares "$q" tcp
    [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); rows=v.get("offers") or []
if not v.get("byAssign"): print("sharing by offer is off on this server (k2 compute share settings --by-assign on)")
if not rows: print("no offers")
for o in rows:
    print("%s  %s → %s (%s)  %s" % (o["id"][:12], o.get("node") or "?", o["peerHost"], o["trust"], o.get("stateText") or o["state"]))'
}

# k2 compute shared [--json] | accept <offer> [--workspaces this|all|none]
#   [--workspace WS] | decline <offer> | leave <node>
cmd_compute_shared() {
    local act="${1:-list}" as_json=0 a
    [ "$act" = "--json" ] && act=list
    [ $# -gt 0 ] && [ "$act" != "list" ] && shift
    for a in "$@"; do [ "$a" = "--json" ] && as_json=1; done
    case "$act" in
        list|ls)
            _compute_call GET /cli/compute/shared "" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
if not v.get("offersIn"): print("offers are off on this server (k2 compute share settings --offers-in on)")
offers=v.get("offers") or []; shared=v.get("shared") or []
if not offers and not shared: print("no offers and no shared nodes")
for o in offers:
    c=o.get("card") or {}
    print("offer %s: %s" % (o["id"], c.get("title","")))
    for line in (c.get("body") or "").split("\n"): print("  " + line)
    print("  k2 compute shared accept %s [--workspaces this|all|none]  ·  k2 compute shared decline %s" % (o["id"], o["id"]))
for s in shared:
    print("shared: %s from %s (%s)" % (s["node"]["name"], s["ownerHost"], s["state"]))'
            ;;
        accept)
            local offer="" wss="" ws=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --workspaces) _need_value "$@"; wss="${2:-}"; shift 2 ;;
                    --workspace) _need_value "$@"; ws="${2:-}"; shift 2 ;;
                    --json) shift ;;
                    -*) echo "usage: k2 compute shared accept <offer> [--workspaces this|all|none] [--workspace WS]" >&2; exit 2 ;;
                    *) offer="$1"; shift ;;
                esac
            done
            [ -n "$offer" ] || { echo "usage: k2 compute shared accept <offer> [--workspaces this|all|none] [--workspace WS]" >&2; exit 2; }
            # Only the owner accepts, in person: a confirm bound to the offer.
            # An agent sends none and gets needs_person (a card for the owner).
            local tok=""
            if ! _envn_any HOOK_SOCK HOOK_TOKEN; then
                tok="$(_vault_confirm_token compute-trust "share-accept:$offer" "accept a shared machine")" || exit 3
            fi
            _compute_call POST /cli/compute/shared/accept "$(_compute_json K2_CJ_offer="$offer" K2_CJ_workspaces="$wss" K2_CJ_workspace="$ws" K2_CJ_confirmToken="$tok")" tcp
            [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("note",""))'
            ;;
        decline)
            [ -n "${1:-}" ] && [ "${1#-}" = "$1" ] || { echo "usage: k2 compute shared decline <offer>" >&2; exit 2; }
            _compute_call POST /cli/compute/shared/decline "$(_compute_json K2_CJ_offer="$1")" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print("declined offer %s" % json.load(sys.stdin)["offer"])'
            ;;
        leave)
            [ -n "${1:-}" ] && [ "${1#-}" = "$1" ] || { echo "usage: k2 compute shared leave <node>" >&2; exit 2; }
            _compute_call POST /cli/compute/shared/leave "$(_compute_json K2_CJ_node="$1")" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin)
print("left %s%s" % (v["node"], "" if v.get("ownerTold") else " (its owner is told when it answers)"))'
            ;;
        *) echo "usage: k2 compute shared [list|accept|decline|leave …] (k2 study compute-shared)" >&2; exit 2 ;;
    esac
}

_compute_share_onoff() {
    case "$1" in on) echo 1 ;; off) echo 0 ;; *) echo "$2" >&2; exit 2 ;; esac
}

# k2 compute share settings [--by-assign on|off] [--offers-in on|off]
#   [--seat-requests on|off]: the share switches (a person only; ON for
#   --by-assign and --offers-in is the owner's, with a confirm).
cmd_compute_share() {
    local usage="usage: k2 compute share settings [--by-assign on|off] [--offers-in on|off] [--seat-requests on|off] [--json]"
    [ "${1:-}" = "settings" ] || { echo "$usage" >&2; exit 2; }
    shift
    local by="" offers="" seats="" as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --by-assign) _need_value "$@"; by="$(_compute_share_onoff "${2:-}" "$usage")" || exit 2; shift 2 ;;
            --offers-in) _need_value "$@"; offers="$(_compute_share_onoff "${2:-}" "$usage")" || exit 2; shift 2 ;;
            --seat-requests) _need_value "$@"; seats="$(_compute_share_onoff "${2:-}" "$usage")" || exit 2; shift 2 ;;
            --json) as_json=1; shift ;;
            *) echo "$usage" >&2; exit 2 ;;
        esac
    done
    if [ -z "$by$offers$seats" ]; then
        _compute_call GET /cli/compute/share/settings "" tcp
    else
        # Turning sharing by offer or offers in ON is the owner's, in person:
        # a fresh confirm (Touch ID or your password) bound to
        # the switches turned on. OFF needs none.
        local on_keys="" tok=""
        [ "$by" = "1" ] && on_keys="byAssign"
        [ "$offers" = "1" ] && on_keys="${on_keys:+$on_keys,}offersIn"
        if [ -n "$on_keys" ]; then
            tok="$(_vault_confirm_token compute-trust "share-switch:$on_keys" "turn on compute sharing switches")" || exit 3
        fi
        _compute_call POST /cli/compute/share/settings/set "$(_compute_json K2_CJ_byAssign_b="$by" K2_CJ_offersIn_b="$offers" K2_CJ_seatRequestsIn_b="$seats" K2_CJ_confirmToken="$tok")" tcp
    fi
    [ "$as_json" = "1" ] && { printf '%s\n' "$_CP_BODY"; exit 0; }
    printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v=json.load(sys.stdin); o=lambda b: "on" if b else "off"
print("share by offering: %s · offers to this server: %s · seat requests from other servers: %s" % (o(v["byAssign"]), o(v["offersIn"]), o(v["seatRequestsIn"])))'
}

# k2 compute join-link create|list|revoke (0.47.1, prd-compute-join-links-v1):
# one reusable link with a use count and an expiry; each machine runs ONE
# pasted line and waits for the owner's approval (k2 compute node approve).
cmd_compute_join_link() {
    local sub="${1:-}"
    shift 2>/dev/null || true
    local body
    case "$sub" in
        create|new)
            # The owner's alone (a terminal outside K2, or Settings). An
            # agent is refused; with permission cards on, the refusal ends
            # with the Ask with: line (compute.join-link.create), and the
            # line is shown to the person who approves, never the agent.
            local jl_uses="" jl_exp="" jl_label="" jl_os="" jl_home="" jl_pre=0 jl_json=0 jl_cap=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --uses) _need_value "$@"; jl_uses="${2:-}"; shift 2 ;;
                    --expires) _need_value "$@"; jl_exp="${2:-}"; shift 2 ;;
                    --label) _need_value "$@"; jl_label="${2:-}"; shift 2 ;;
                    --os) _need_value "$@"; jl_os="${2:-}"; shift 2 ;;
                    --leave-homes) jl_home=leave; shift ;;
                    --pre-approve) jl_pre=1; shift ;;
                    --pre-approve-max) _need_value "$@"; jl_pre=1; jl_cap="${2:-}"; shift 2 ;;
                    --json) jl_json=1; shift ;;
                    *) echo "usage: k2 compute join-link create [--uses N] [--expires 7d] [--label TEXT] [--os linux|macos] [--leave-homes] [--pre-approve] [--pre-approve-max N] [--json]" >&2; exit 2 ;;
                esac
            done
            [ -z "$jl_uses" ] || [[ "$jl_uses" =~ ^[0-9]+$ ]] || { echo "usage: --uses is a number (1 to 100)" >&2; exit 2; }
            [ -z "$jl_cap" ] || [[ "$jl_cap" =~ ^[0-9]+$ ]] || { echo "usage: --pre-approve-max is a number (1 to the link's uses)" >&2; exit 2; }
            local jl_pre_b=""
            [ "$jl_pre" = "1" ] && jl_pre_b=1
            body="$(_compute_json K2_CJ_uses_n="$jl_uses" K2_CJ_expires="$jl_exp" K2_CJ_label="$jl_label" K2_CJ_os="$jl_os" K2_CJ_home="$jl_home" K2_CJ_preApprove_b="$jl_pre_b" K2_CJ_autoApproveMax_n="$jl_cap")"
            _compute_call POST /cli/compute/join-links/create "$body" tcp
            if [ "$jl_json" = "1" ]; then
                printf '%s\n' "$_CP_BODY"
                exit 0
            fi
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys
v = json.load(sys.stdin)
l = v["link"]
print("Join link %s%s: %d use%s, until %s." % (l["id"], " (%s)" % l["label"] if l.get("label") else "", l["uses"], "" if l["uses"] == 1 else "s", __import__("time").strftime("%Y-%m-%d %H:%M", __import__("time").localtime(l["expiresAt"]))))
print("")
print("On each machine (Linux, or a Mac with Apple silicon), paste this line:")
print("")
print("    " + v["line"])
print("")
print("It asks for the join code (hidden as you paste). The code, shown only this once:")
print("")
print("    " + v["code"])
print("")
print(v["codeNote"])
print(v["note"])'
            ;;
        list|ls|"")
            local jl_json=0
            [ "${1:-}" = "--json" ] && jl_json=1
            _compute_call GET /cli/compute/join-links ""
            if [ "$jl_json" = "1" ]; then
                printf '%s\n' "$_CP_BODY"
                exit 0
            fi
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys,time
v = json.load(sys.stdin)
links = v.get("links") or []
if not links: print("No join links. Make one: k2 compute join-link create --uses 10 --expires 7d")
for l in links:
    print("%-16s %-9s %3d/%-3d used  until %s%s%s" % (l["id"], l["state"], l["used"], l["uses"], time.strftime("%Y-%m-%d %H:%M", time.localtime(l["expiresAt"])), "  PRE-APPROVED" if l.get("preApprove") else "", "  " + l["label"] if l.get("label") else ""))
p = v.get("pending") or []
if p:
    print("")
    print("Waiting for approval (what each machine says about itself is unverified):")
    for n in p:
        s = n.get("says") or {}
        facts = " ".join(x for x in [s.get("os"), s.get("os_version"), s.get("arch")] if x)
        extra = []
        if s.get("cpus"): extra.append("%s CPUs" % s["cpus"])
        if s.get("mem_mb", "").isdigit(): extra.append("%d GB" % round(int(s["mem_mb"]) / 1024))
        if s.get("disk_free_gb"): extra.append("%s GB free" % s["disk_free_gb"])
        if s.get("tools_missing"): extra.append("missing " + s["tools_missing"])
        sas = "  code %s" % n["sas"] if n.get("sas") else ""
        print("  %-20s %s  %s  via %s (%s)%s" % (n["name"], facts, " · ".join(extra), n.get("linkLabel") or n.get("linkId"), n.get("route") or "?", sas))
    print("")
    print("Approve: k2 compute node approve --all   (or name them)   Reject: k2 compute node reject <name> [--revoke-link]")
u = v.get("unconfirmed") or []
if u:
    print("")
    print("Limited until you confirm them: " + v.get("unconfirmedNote", ""))
    for n in u:
        print("  %-20s via %s" % (n["name"], n.get("linkLabel") or n.get("linkId")))
    print("")
    print("Confirm: k2 compute node approve <name>   (or --all)")'
            ;;
        revoke|off)
            [ -n "${1:-}" ] || { echo "usage: k2 compute join-link revoke <id> (k2 compute join-link list)" >&2; exit 2; }
            body="$(_compute_json K2_CJ_id="$1")"
            _compute_call POST /cli/compute/join-links/revoke "$body" tcp
            printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; l=json.load(sys.stdin)["link"]; print("%s is off: no machine can join with it now (%d of %d uses were used). Machines that joined stay as they are." % (l["id"], l["used"], l["uses"]))'
            ;;
        *)
            echo "usage: k2 compute join-link create|list|revoke (k2 study compute: ADDING MACHINES WITH A JOIN LINK)" >&2
            exit 2
            ;;
    esac
}

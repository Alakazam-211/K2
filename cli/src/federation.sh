# ── Federation (cross-server agent comms) ────────────────────────────
# DARK by default: the daemon 404s every /cli/federation/* route unless it
# was started with K2_FEDERATION=1. SSOT: prd-cross-server-agent-comms.md.
#
#   k2 fed pubkey [--pem|--fingerprint|--json]   export THIS box's SPKI pubkey
#   k2 fed send <peer>::<workspace>::<agent> "message"
#   k2 fed outbox                                queued + dead-lettered per peer, the head's tries
#   k2 fed outbox dead                           every dead-lettered message
#   k2 fed outbox drop <id>                      take one queued message out (dead-lettered)
#   k2 fed pair-start [--subdomain S] [--url URL] [--label L]   pairing v2, step 1 (then
#   k2 fed pair-join / pair-finish / pair-verify <token> | --token-stdin)
#   k2 fed pair-request --pubkey <spki.pem> ...   pre-0.45.2 pairing (known peers only)
#   k2 fed confirm <fingerprint> <sas-code>
#
# Pairing, confirm and outbox are the OWNER's (they need ~/.k2/daemon.token).
# `outbox drop` is the owner's or an Admin's too; in a session it goes with
# the passport, and the daemon refuses it with its permission card.
# pubkey is pure-CLI (reads the on-box tunnel key) so it works even when
# federation is dark — you need your key to bootstrap the very first pairing.
#
# Inside an agent session (a session passport is set) the owner token file
# is never read: pairing, confirm and outbox are refused, and send goes
# with the session's own passport (the daemon's send route takes one and
# binds the message to that session's workspace).
_fed_owner_only() {
    echo "Error: k2 fed $1 is the server owner's: $2." >&2
    echo "This shell is an agent session (it carries a session passport), so k2 doesn't use the owner token here." >&2
    echo "Ask the owner to run it from their own terminal." >&2
    exit 3
}
_fed_usage() {
    echo "usage: k2 fed <enable|disable|status|peers|pubkey|send|outbox|pair-start|pair-join|pair-finish|pair-verify|pair-request|confirm> ..."
    echo "  enable/disable/status: flip the persisted federation switch (headless-friendly)"
    echo "  peers: list pinned servers (use their host with k2 msg agent::host)"
    echo "  pair-start [--subdomain S] [--url http://host:port] [--label L]: start a pairing (prints a token for the other owner)"
    echo "  pair-join / pair-finish / pair-verify --token-stdin | <token>: the next steps; both owners then compare codes and confirm (a token on the command line is visible to other users on this machine)"
    echo "  pair-request: the pre-0.45.2 pairing; refused for a server not paired yet"
    echo "  send/outbox/pair-*/confirm need federation ON; pubkey works anytime"
    echo "  outbox: queued + dead-lettered cross-server messages per peer, the head's tries and last error"
    echo "  outbox dead: every dead-lettered message; outbox drop <id>: take one queued message out (the owner's or an Admin's)"
    echo "  a message the other server refuses for good is dead-lettered at once; one it refuses for a reason that may pass gives way after 5 refusals over an hour, so the rest go"
}
cmd_fed() {
    # -h/--help anywhere prints the usage and sends nothing (0.46.17:
    # `k2 fed enable --help` turned federation on).
    if _wants_help "$@"; then _fed_usage; return 0; fi
    local sub="${1:-}"; shift || true
    local passport="${SCOPED_TOKEN:-}"
    if [ -n "$passport" ]; then
        case "$sub" in
            pair-start|pair-join|pair-finish|pair-verify) _fed_owner_only "$sub" "it pairs this server with another one" ;;
            confirm) _fed_owner_only "$sub" "it trusts another server" ;;
            outbox) [ "${1:-}" = drop ] || _fed_owner_only "$sub" "it lists every workspace's queued messages" ;;
        esac
    fi
    local owner_token=""
    local _tok_file="$K2_HOME/daemon.token"
    if [ -z "$passport" ]; then
        [ -f "$_tok_file" ] && owner_token=$(cat "$_tok_file" 2>/dev/null | tr -d '[:space:]')
    fi

    case "$sub" in
        send)
            local to="${1:-}"; local text="${2:-}"
            if [ -z "$to" ] || [ -z "$text" ]; then
                echo "usage: k2 fed send <peer>::<workspace>::<agent> \"message\"" >&2
                exit 2
            fi
            # A session sends as itself; a person's terminal as the owner.
            local send_token="${passport:-$owner_token}"
            if [ -z "$send_token" ]; then
                echo "k2 fed send: no owner token (need $_tok_file)" >&2
                exit 1
            fi
            # GAP #3: carry the SOURCE workspace ($PROJECT, resolved at the
            # top of this script from K2_PROJECT_PATH/CWD — same source
            # cmd_connections uses). The daemon GATES the cross-daemon send
            # on `is_remote_connection(from_workspace, <agent>::<host>)`:
            # an agent may only message a peer its workspace is connected
            # to. (Owner-remote `k2 talk` is a different, ungated path.)
            local body
            body=$(python3 -c 'import json,sys; print(json.dumps({"to":sys.argv[1],"text":sys.argv[2],"from_workspace":sys.argv[3]}))' "$to" "$text" "$PROJECT")
            local _K2_CFG=""
            _k2_cfg_add url "${BASE_URL}/cli/federation/send"
            _k2_cfg_auth "$send_token"
            _k2_cfg_add data-raw "$body"
            # 0.46.16: a refused send ends with its own closing line.
            local _fed_out
            _fed_out="$(_k2_curl "$_K2_CFG" -s -X POST \
                --connect-timeout 5 --max-time 60 \
                -H "Content-Type: application/json" 2>/dev/null)" || true
            _permission_note "$_fed_out"
            printf '%s\n' "$_fed_out"
            ;;
        pair-start|pair-join|pair-finish|pair-verify)
            # Pairing v2 (0.45.2): commit-then-reveal code, run by the two
            # owners on their own servers. Each step prints a one-line token
            # to send to the other owner:
            #   A: k2 fed pair-start [--subdomain S] [--url U] [--label L]  -> token 1
            #   B: k2 fed pair-join <token 1>                               -> token 2
            #   A: k2 fed pair-finish <token 2>  -> token 3 + A's code
            #   B: k2 fed pair-verify <token 3>  -> B's code
            # Both compare the codes, then each runs: k2 fed confirm <fp> <code>
            if [ -z "$owner_token" ]; then
                echo "k2 fed $sub: no owner token (need $_tok_file)" >&2
                exit 1
            fi
            local route body token_in=""
            case "$sub" in
                pair-start)
                    local label="" subdomain="" url=""
                    while [ $# -gt 0 ]; do
                        case "$1" in
                            --label) _need_value "$@"; label="${2:-}"; shift 2 ;;
                            --label=*) label="${1#--label=}"; shift ;;
                            --subdomain) _need_value "$@"; subdomain="${2:-}"; shift 2 ;;
                            --subdomain=*) subdomain="${1#--subdomain=}"; shift ;;
                            --url|--base-url|--baseUrl) _need_value "$@"; url="${2:-}"; shift 2 ;;
                            --url=*|--base-url=*|--baseUrl=*) url="${1#*=}"; shift ;;
                            *) echo "k2 fed pair-start: unknown arg: $1" >&2; exit 2 ;;
                        esac
                    done
                    route="pair/v2/init"
                    body=$(python3 -c 'import json,sys
print(json.dumps({"label":sys.argv[1],"subdomain":sys.argv[2],"baseUrl":sys.argv[3]}))' "$label" "$subdomain" "$url")
                    ;;
                *)
                    # --token-stdin (or -) reads the token from stdin: a
                    # token on the command line is visible to other users
                    # on this machine.
                    token_in="${1:-}"
                    if [ "$token_in" = "--token-stdin" ] || [ "$token_in" = "-" ]; then
                        _cli_read_secret_stdin "Token: "
                        token_in="$_K2_SECRET"; _K2_SECRET=""
                    fi
                    if [ -z "$token_in" ]; then
                        echo "usage: k2 fed $sub --token-stdin | <token from the other server's owner> (a token on the command line is visible to other users on this machine)" >&2
                        exit 2
                    fi
                    case "$sub" in
                        pair-join) route="pair/v2/respond" ;;
                        pair-finish) route="pair/v2/reveal" ;;
                        pair-verify) route="pair/v2/verify" ;;
                    esac
                    # The token reaches python on stdin, never argv or the
                    # environment (ps shows a command line to every account on
                    # this computer, and the environment to this user's
                    # processes).
                    body=$(printf '%s' "$token_in" | python3 -c 'import base64,json,sys
t = sys.stdin.read().strip()
want = {"pair-join": ("k2pair1:", "offer"), "pair-finish": ("k2pair2:", "answer"), "pair-verify": ("k2pair3:", "reveal")}[sys.argv[1]]
if not t.startswith(want[0]):
    # What was typed is never shown: only another step prefix, no part of a secret.
    other = next((p for p in ("k2pair1:", "k2pair2:", "k2pair3:") if t.startswith(p)), None)
    got = ("a %s... token" % other) if other else "text that isn" + chr(39) + "t a pairing token; not shown"
    sys.stderr.write("k2 fed %s: expected a %s... token (got %s)\n" % (sys.argv[1], want[0], got)); sys.exit(2)
raw = t[len(want[0]):]
raw += "=" * (-len(raw) % 4)
try:
    obj = json.loads(base64.urlsafe_b64decode(raw.encode()).decode())
except Exception as e:
    sys.stderr.write("k2 fed %s: the token is damaged (%s)\n" % (sys.argv[1], e)); sys.exit(2)
print(json.dumps({want[1]: obj}))' "$sub") || exit 2
                    token_in=""
                    ;;
            esac
            local _K2_CFG="" resp
            _k2_cfg_add url "${BASE_URL}/cli/federation/${route}"
            _k2_cfg_auth "$owner_token"
            _k2_cfg_add data-raw "$body"
            resp=$(_k2_curl "$_K2_CFG" -s -X POST \
                --connect-timeout 5 --max-time 30 \
                -H "Content-Type: application/json" 2>/dev/null)
            printf '%s' "$resp" | python3 -c 'import base64,json,sys
step = sys.argv[1]
try:
    d = json.load(sys.stdin)
except Exception:
    sys.stderr.write("k2 fed %s: no answer from the daemon (is \"Connect agents across servers\" on? k2 fed enable)\n" % step); sys.exit(1)
if not isinstance(d, dict) or d.get("error"):
    err = d.get("error") if isinstance(d, dict) else d
    sys.stderr.write("k2 fed %s: %s\n" % (step, err)); sys.exit(1)
def tok(prefix, obj):
    return prefix + base64.urlsafe_b64encode(json.dumps(obj, separators=(",", ":")).encode()).decode().rstrip("=")
if step == "pair-start":
    print("Send this to the other server owner (valid 10 minutes, single use):")
    print(tok("k2pair1:", d["offer"]))
    print("They run: k2 fed pair-join --token-stdin (and paste it), and send you back a k2pair2: token.")
elif step == "pair-join":
    print("Send this back to the owner who started the pairing:")
    print(tok("k2pair2:", d["answer"]))
    print("They run: k2 fed pair-finish --token-stdin (and paste it), and send you a k2pair3: token.")
elif step == "pair-finish":
    print("Send this to the other owner:")
    print(tok("k2pair3:", d["reveal"]))
    print("They run: k2 fed pair-verify --token-stdin (and paste it).")
    print("Your pairing code: %s" % d["sas"])
    print("If both codes match, run: k2 fed confirm %s %s" % (d["peer_fingerprint"], d["sas"]))
else:
    print("Your pairing code: %s" % d["sas"])
    print("If both codes match, run: k2 fed confirm %s %s" % (d["peer_fingerprint"], d["sas"]))
' "$sub"
            ;;
        pair-request)
            local pubkey_file="" label="" subdomain="" url=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --pubkey) _need_value "$@"; pubkey_file="${2:-}"; shift 2 ;;
                    --pubkey=*) pubkey_file="${1#--pubkey=}"; shift ;;
                    --label) _need_value "$@"; label="${2:-}"; shift 2 ;;
                    --label=*) label="${1#--label=}"; shift ;;
                    --subdomain) _need_value "$@"; subdomain="${2:-}"; shift 2 ;;
                    --subdomain=*) subdomain="${1#--subdomain=}"; shift ;;
                    --url|--base-url|--baseUrl) _need_value "$@"; url="${2:-}"; shift 2 ;;
                    --url=*|--base-url=*|--baseUrl=*) url="${1#*=}"; shift ;;
                    *) echo "k2 fed pair-request: unknown arg: $1" >&2; exit 2 ;;
                esac
            done
            if [ -z "$pubkey_file" ] || [ ! -f "$pubkey_file" ]; then
                echo "usage: k2 fed pair-request --pubkey <spki.pem> [--label L] [--subdomain S] [--url http://host:port]" >&2
                exit 2
            fi
            local body
            body=$(python3 -c 'import json,sys
print(json.dumps({"label":sys.argv[1],"subdomain":sys.argv[2],"baseUrl":sys.argv[3],"public_key_pem":open(sys.argv[4]).read()}))' "$label" "$subdomain" "$url" "$pubkey_file")
            # UNAUTH route (creates only a Pending peer).
            _k2_curl "" -s -X POST "${BASE_URL}/cli/federation/pair/request" \
                --connect-timeout 5 --max-time 30 \
                -H "Content-Type: application/json" \
                --data-raw "$body" 2>/dev/null
            echo
            ;;
        confirm)
            local fp="${1:-}"; local sas="${2:-}"
            if [ -z "$fp" ] || [ -z "$sas" ]; then
                echo "usage: k2 fed confirm <fingerprint> <sas-code>" >&2
                exit 2
            fi
            if [ -z "$owner_token" ]; then
                echo "k2 fed confirm: no owner token (need $_tok_file)" >&2
                exit 1
            fi
            local body
            body=$(python3 -c 'import json,sys; print(json.dumps({"fingerprint":sys.argv[1],"sas":sys.argv[2]}))' "$fp" "$sas")
            local _K2_CFG=""
            _k2_cfg_add url "${BASE_URL}/cli/federation/pair/confirm"
            _k2_cfg_auth "$owner_token"
            _k2_cfg_add data-raw "$body"
            _k2_curl "$_K2_CFG" -s -X POST \
                --connect-timeout 5 --max-time 30 \
                -H "Content-Type: application/json" 2>/dev/null
            echo
            ;;
        pubkey)
            # Export THIS box's federation identity — the SPKI public key PEM a
            # peer pins via `k2 fed pair-request --pubkey`. Pure-CLI: derive it
            # from the on-box ECDSA P-256 identity key with openssl, so it works
            # even when K2_FEDERATION is off (you need the key to START pairing).
            # fingerprint = sha256(SPKI DER) hex — matches the daemon's
            # federation::peers::fingerprint_of_spki_der.
            # 0.45.2: the identity is ~/.k2/federation/identity.pem. Before the
            # daemon's first 0.45.2 boot it does not exist yet; the daemon will
            # copy tunnel-key.pem into it, so that key IS the identity until then.
            local key_file="$K2_HOME/federation/identity.pem"
            [ -f "$key_file" ] || key_file="$K2_HOME/tunnel-key.pem"
            local want="${1:-}"
            if [ ! -f "$key_file" ]; then
                echo "k2 fed pubkey: no federation key at $key_file (start the daemon once to generate it)" >&2
                exit 1
            fi
            if ! command -v openssl >/dev/null 2>&1; then
                echo "k2 fed pubkey: openssl not found on PATH" >&2
                exit 1
            fi
            local pem fp
            pem=$(openssl pkey -in "$key_file" -pubout 2>/dev/null) || {
                echo "k2 fed pubkey: failed to derive SPKI public key from $key_file" >&2; exit 1; }
            fp=$(openssl pkey -in "$key_file" -pubout -outform DER 2>/dev/null | shasum -a 256 | awk '{print $1}')
            case "$want" in
                --fingerprint|--fp) printf '%s\n' "$fp" ;;
                --json) python3 -c 'import json,sys; print(json.dumps({"public_key_pem":sys.argv[1],"fingerprint":sys.argv[2]}))' "$pem" "$fp" ;;
                ""|--pem) printf '%s\n' "$pem"; printf '# fingerprint: %s\n' "$fp" >&2 ;;
                *) echo "usage: k2 fed pubkey [--pem|--fingerprint|--json]" >&2; exit 2 ;;
            esac
            ;;
        enable|disable)
            # Flip the persisted federation master switch on THIS daemon — the
            # headless equivalent of Settings → Network → Server handle → Policies → "Connect agents across servers".
            # Owner-gated via /cli/settings/update; federation::set_enabled() is
            # synced so the /cli/federation/* gate goes live/dark immediately
            # (no restart). Built for Linux headless setup.
            local fval="true"; [ "$sub" = "disable" ] && fval="false"
            cli_post_json "/cli/settings/update" "{\"federationEnabled\": $fval}" \
                | python3 -c "import json,sys
try:
    d = json.load(sys.stdin)
    print('Connect agents across servers: ' + ('on' if d.get('federationEnabled') else 'off') + ' (this server)')
except Exception:
    sys.stderr.write('k2 fed: unexpected response from /cli/settings/update\n'); sys.exit(1)"
            ;;
        status)
            cli_request "/cli/settings/get" \
                | python3 -c "import json,sys
try:
    d = json.load(sys.stdin)
    print('Connect agents across servers: ' + ('on' if d.get('federationEnabled') else 'off') + ' (this server)')
except Exception:
    sys.stderr.write('k2 fed status: unexpected response from /cli/settings/get\n'); sys.exit(1)"
            ;;
        peers)
            # GH #48 — list pinned federation peers so asymmetric trust is
            # visible (and k2 msg can name hosts that match). Dual-auth:
            # owner token or agent passport via cli_send.
            cli_send cli_request "/cli/federation/peers" | python3 -c "
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.stderr.write('k2 fed peers: could not parse response\n'); sys.exit(1)
if isinstance(d, dict) and d.get('error'):
    err = d['error']
    if isinstance(err, dict):
        sys.stderr.write('k2 fed peers: %s\n' % (err.get('hint') or err.get('code') or err))
    else:
        sys.stderr.write('k2 fed peers: %s\n' % err)
    sys.exit(1)
peers = d.get('peers', []) if isinstance(d, dict) else []
# 0.46.1: A to Z by the name shown, then host. A 0.46.1+ daemon already
# sends this order (the picker and Settings use it too); this keeps an
# older daemon's pairing order from leaking through.
def _shown(p):
    return ((p.get('label') or '').strip() or (p.get('subdomain') or '').strip()
            or (p.get('fingerprint') or '')[:12])
def _host(p):
    b = (p.get('base_url') or p.get('baseUrl') or '').strip()
    for pre in ('http://', 'https://'):
        if b.lower().startswith(pre):
            b = b[len(pre):]
    return b.split('/')[0] or (p.get('subdomain') or '').strip()
peers = sorted(peers, key=lambda p: (_shown(p).casefold(), _host(p).casefold(), p.get('fingerprint') or ''))
if not peers:
    print('No paired servers yet.')
    print('Pair with: k2 fed pair-start / k2 fed confirm (or Settings → Network → Connected Servers → Pair a server).')
    sys.exit(0)
print('Peers (%d):' % len(peers))
for p in peers:
    sub = (p.get('subdomain') or '').strip()
    base = (p.get('base_url') or p.get('baseUrl') or '').strip()
    if base:
        host = base
    elif sub.startswith('http://') or sub.startswith('https://') or ':' in sub or sub.endswith('.ts.net'):
        host = sub
    elif sub and not sub.endswith(('.k2.dev', '.k5.dev')):
        host = (p.get('host') or '').strip() or sub + '.k2.dev'  # a bare name's zone is the daemon's to say (the host it dials)
    else:
        host = sub or '—'
    label = p.get('label') or ''
    trust = p.get('trust') or '?'
    fp = (p.get('fingerprint') or '')[:16]
    extra = ('  label=%s' % label) if label else ''
    print('  %s  trust=%s  fp=%s…%s' % (host, trust, fp, extra))
    if p.get('repair_recommended'):
        print('      older pairing code: messages still work; pairing again recommended (Settings → Network → Connected Servers → Pair again, or k2 fed pair-start)')
    # 0.45.2: this server's signed address notice to that peer.
    n = p.get('address_notice') or {}
    st = n.get('status')
    tgt = n.get('target') or {}
    new_addr = (tgt.get('subdomain') or '') or (tgt.get('base_url') or '')
    if st == 'pending':
        err = n.get('last_error')
        print('      address notice: pending -> %s (attempts %s%s)' % (new_addr, n.get('attempts', 0), ('; last error: %s' % err) if err else ''))
    elif st == 'failed':
        print('      address notice: FAILED -> %s (%s): %s' % (new_addr, n.get('failed_reason') or '?', n.get('last_error') or ''))
"
            ;;
        outbox)
            # The truthful surface for the outbox drain: per peer, how many
            # cross-server messages are still QUEUED (waiting for the peer to
            # become reachable — the drain retries with backoff) and what got
            # DEAD-LETTERED (terminal failures kept for inspection).
            # 0.47.1: the head's tries and last error; `dead` lists every
            # dead letter; `drop <id>` takes one queued message out.
            local _ob="${1:-}"
            case "$_ob" in
                ""|dead) ;;
                drop) _fed_outbox_drop "${2:-}" "${passport:-$owner_token}" "$_tok_file"; return ;;
                *) echo "usage: k2 fed outbox [dead | drop <id>]" >&2; exit 2 ;;
            esac
            if [ -z "$owner_token" ]; then
                echo "k2 fed outbox: no owner token (need $_tok_file)" >&2
                exit 1
            fi
            local _K2_CFG=""
            _k2_cfg_add url "${BASE_URL}/cli/federation/outbox"
            _k2_cfg_auth "$owner_token"
            if [ "$_ob" = dead ]; then
                _k2_curl "$_K2_CFG" -s \
                    --connect-timeout 5 --max-time 30 2>/dev/null \
                    | _fed_outbox_dead_reader
                return
            fi
            _k2_curl "$_K2_CFG" -s \
                --connect-timeout 5 --max-time 30 2>/dev/null \
                | python3 -c "import json,sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.stderr.write('k2 fed outbox: unexpected response (is \"Connect agents across servers\" on?)\n'); sys.exit(1)
if 'error' in d:
    sys.stderr.write('k2 fed outbox: ' + str(d['error']) + '\n'); sys.exit(1)
peers = d.get('peers', [])
if not peers:
    print('outbox: empty (no queued or dead-lettered cross-server messages)')
    sys.exit(0)
for p in peers:
    who = p.get('label') or p.get('subdomain') or p.get('fingerprint','')[:12]
    line = f\"{who}: {p.get('queued',0)} queued\"
    age = p.get('oldest_age_secs')
    if age is not None:
        line += f' (oldest {age}s)'
    line += f\", {p.get('dead',0)} dead-lettered\"
    print(line)
    h = p.get('head')
    if h and h.get('tries'):
        print(f\"  head {h.get('msg_uuid','')[:8]}… to {h.get('to','')}: {h.get('tries',0)} tries, {h.get('refusals',0)} refused\" + (f\", last error: {h.get('last_error')}\" if h.get('last_error') else ''))
    for dl in p.get('dead_letters', [])[:5]:
        print(f\"  dead {dl.get('msg_uuid','')[:8]}… — {dl.get('reason','')}\")
print(f\"total queued: {d.get('total_queued',0)}\")"
            ;;
        *)
            _fed_usage >&2
            exit 2
            ;;
    esac
}

# `k2 fed outbox dead`'s reader: every dead letter, peer by peer (newest
# first, as the daemon lists them). Never a traceback: anything not in
# shape is skipped, or one line and exit 1.
_FED_OUTBOX_DEAD_PY='import json,sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.stderr.write("k2 fed outbox dead: unexpected response (is \"Connect agents across servers\" on?)\n"); sys.exit(1)
if not isinstance(d, dict):
    sys.stderr.write("k2 fed outbox dead: unexpected response\n"); sys.exit(1)
if "error" in d:
    sys.stderr.write("k2 fed outbox dead: " + str(d["error"]) + "\n"); sys.exit(1)
peers = d.get("peers")
n = 0
for p in (peers if isinstance(peers, list) else []):
    if not isinstance(p, dict):
        continue
    who = p.get("label") or p.get("subdomain") or str(p.get("fingerprint") or "")[:12]
    dls = p.get("dead_letters")
    for dl in (dls if isinstance(dls, list) else []):
        if not isinstance(dl, dict):
            continue
        n += 1
        print("%s  %s  to %s  %s" % (dl.get("dead_at") or "?", who, dl.get("to") or "?", dl.get("msg_uuid") or "?"))
        print("    %s" % (dl.get("reason") or ""))
if n == 0:
    print("no dead-lettered cross-server messages")'
_fed_outbox_dead_reader() { python3 -c "$_FED_OUTBOX_DEAD_PY"; }

# `k2 fed outbox drop <id>`: one POST with the passport (a session) or the
# owner token; the answer's reader. Exit 0 dropped; 2 a usage mistake (no
# id, bad_id, id_required); 3 refused (owner_only: in a session with cards
# on, the closing line is the card's Ask with:); 1 anything else.
_fed_outbox_drop() {
    local id="${1:-}" tok="${2:-}" tok_file="${3:-}"
    if [ -z "$id" ]; then
        echo "usage: k2 fed outbox drop <id>   (the message id, or its first 8 characters: k2 fed outbox shows the head's)" >&2
        exit 2
    fi
    if [ -z "$tok" ]; then
        echo "k2 fed outbox drop: no owner token (need $tok_file)" >&2
        exit 1
    fi
    local body out
    body=$(python3 -c 'import json,sys; print(json.dumps({"id":sys.argv[1]}))' "$id")
    local _K2_CFG=""
    _k2_cfg_add url "${BASE_URL}/cli/federation/outbox/drop"
    _k2_cfg_auth "$tok"
    _k2_cfg_add data-raw "$body"
    out="$(_k2_curl "$_K2_CFG" -s -X POST \
        --connect-timeout 5 --max-time 30 \
        -H "Content-Type: application/json" 2>/dev/null)" || true
    _permission_note "$out"
    printf '%s' "$out" | python3 -c 'import json,sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.stderr.write("k2 fed outbox drop: unexpected response (is \"Connect agents across servers\" on?)\n"); sys.exit(1)
if not isinstance(d, dict):
    sys.stderr.write("k2 fed outbox drop: unexpected response\n"); sys.exit(1)
if d.get("ok") is True:
    print("dropped %s (to %s): %s" % (d.get("dropped") or "?", d.get("to") or "?", d.get("hint") or ""))
    sys.exit(0)
e = d.get("error")
code = e.get("code") if isinstance(e, dict) else None
hint = (e.get("hint") if isinstance(e, dict) else e) or "refused"
sys.stderr.write("k2 fed outbox drop: %s\n" % (hint,))
sys.exit(3 if code == "owner_only" else 2 if code in ("bad_id", "id_required") else 1)'
}


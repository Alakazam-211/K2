
# `k2 connections unpair|block|unblock <server>` (0.47.2): unpair, block
# or unblock a server paired with this one (the owner or an admin). The
# daemon's POST /cli/federation/peers/<verb> {peer} does the work and the
# audit line; this prints its one-line answer. An agent is refused
# owner_only (exit 3); with its permission cards on, unpair and block end
# with the Ask with: line (the EXIT trap), unblock with "It can't be
# requested." Every other refusal is exit 1, on stderr.
_connections_peer() {
    local verb="$1" target="${2:-}"
    case "$target" in --help|-h) cmd_help_connections; return 0 ;; esac
    if [[ -z "$target" ]]; then
        echo "Usage: k2 connections $verb <server>  (its host, label or fingerprint; k2 fed peers lists them)" >&2
        exit 1
    fi
    local body
    body=$(python3 -c 'import json,sys; print(json.dumps({"peer": sys.argv[1]}))' "$target")
    cli_post_json "/cli/federation/peers/$verb" "$body" | python3 -c "
import json, sys
raw = sys.stdin.read()
try:
    d = json.loads(raw)
except Exception:
    sys.stderr.write('Error: daemon returned an unparseable response: %r\n' % raw[:200])
    sys.exit(1)
err = d.get('error') if isinstance(d, dict) else None
if err is not None:
    code, hint = '', ''
    if isinstance(err, dict):
        code = err.get('code') or ''
        hint = err.get('hint') or json.dumps(err)
    else:
        hint = str(err)
    sys.stderr.write(json.dumps({'error': {'code': code or 'refused', 'hint': hint}}, ensure_ascii=False) + '\n')
    sys.exit(3 if code in ('owner_only', 'role_required', 'forbidden') else 1)
print(d.get('message') or 'Done.')
" || exit $?
}

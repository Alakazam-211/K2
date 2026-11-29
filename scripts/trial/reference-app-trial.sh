#!/usr/bin/env bash
# The reference app's trial on a K2 box: its Supabase project's copy as a
# K2 App, step by step, with a check after each (gap-supabase-compat-
# reference-app-v1, T1-T8). The owner runs it on the trial box, from the
# App's workspace, with the project's own dump and users file. This script
# holds no data, no key and no name of the project: everything comes from
# the flags, and the Storage key from the vault (by name).
#
#   bash scripts/trial/reference-app-trial.sh \
#     --app <app-id> --cluster <name> --db <db> \
#     --dump .k2/db/dumps/<project>.dump --users <users.jsonl> \
#     --storage-from https://<ref>.supabase.co --key-secret <vault name> \
#     [--issuer <iss> --audience <aud> --jwks <https url>] [--go]
#
# Without --go it stops after the dry run (nothing written). Every step is
# safe to run again: what is already done is checked and left as it is.
# It never unsets K2_* variables (the CLI needs them to act as you), never
# touches ~/.k2 itself, and sends no mail.
#
# The same steps run in a test against a synthetic project:
# crates/k2-daemon/src/sql/import_supabase/trial_real_pg.rs.
set -euo pipefail

CLI="${TRIAL_CLI:-k2}"
APP="" CLUSTER="" DB="" DUMP="" USERS="" FROM="" KEY_SECRET="" ISS="" AUD="" JWKS="" GO=false
die() { echo "trial: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
    case "$1" in
        --app) APP="${2:?}"; shift 2 ;;
        --cluster) CLUSTER="${2:?}"; shift 2 ;;
        --db) DB="${2:?}"; shift 2 ;;
        --dump) DUMP="${2:?}"; shift 2 ;;
        --users) USERS="${2:?}"; shift 2 ;;
        --storage-from) FROM="${2:?}"; shift 2 ;;
        --key-secret) KEY_SECRET="${2:?}"; shift 2 ;;
        --issuer) ISS="${2:?}"; shift 2 ;;
        --audience) AUD="${2:?}"; shift 2 ;;
        --jwks) JWKS="${2:?}"; shift 2 ;;
        --go) GO=true; shift ;;
        -h|--help) sed -n '2,21p' "$0"; exit 0 ;;
        *) die "unexpected '$1' (--help)" ;;
    esac
done
for v in APP CLUSTER DB DUMP USERS FROM KEY_SECRET; do
    [ -n "${!v}" ] || die "--$(echo "$v" | tr 'A-Z_' 'a-z-') is required (--help)"
done
if [ -n "$ISS$AUD$JWKS" ] && { [ -z "$ISS" ] || [ -z "$AUD" ] || [ -z "$JWKS" ]; }; then
    die "the phone app's issuer needs --issuer, --audience and --jwks together"
fi
command -v "$CLI" >/dev/null || die "no $CLI on PATH"
command -v python3 >/dev/null || die "python3 is needed to read the JSON answers"
[ -f "$DUMP" ] || die "no dump at $DUMP (workspace-relative, pg_dump -Fc)"
[ -f "$USERS" ] || die "no users file at $USERS"

# jq-free JSON reads: `get <json> <python expression on d>`.
get() { python3 -c 'import json,sys; d=json.loads(sys.argv[1]); print(eval(sys.argv[2]))' "$1" "$2"; }
step() { printf '\n=== %s\n' "$*"; }
ok() { printf '  ok   %s\n' "$*"; }
fail() { printf '  FAIL %s\n' "$*" >&2; exit 1; }
ERRF="$(mktemp "${TMPDIR:-/tmp}/trial-err.XXXXXX")"
trap 'rm -f "$ERRF"' EXIT
# `run <cmd…>`: the CLI's JSON answer on stdout (its stderr kept in $ERRF).
run() { "$CLI" "$@" --json 2>"$ERRF"; }
# The refusal code in a failed call's output (stdout or stderr), if any.
code_of() {
    python3 -c 'import json,sys
for line in (sys.argv[1] + "\n" + open(sys.argv[2]).read()).splitlines():
    try:
        d = json.loads(line)
    except ValueError:
        continue
    e = d.get("error") if isinstance(d, dict) else None
    if isinstance(e, dict) and e.get("code"):
        print(e["code"]); break' "$1" "$ERRF" || true
}
said() { printf '%s %s' "$1" "$(cat "$ERRF")"; }

step "1. the App's own cluster and a fresh database (T1)"
clusters="$(run db clusters)" || fail "db clusters: $(said "$clusters")"
if [ "$(get "$clusters" "any(c.get('name') == '$CLUSTER' for c in d.get('clusters', []))")" = True ]; then
    ok "cluster $CLUSTER exists"
else
    out="$(run db cluster create 17 --name "$CLUSTER")" || fail "db cluster create: $(said "$out")"
    ok "cluster $CLUSTER made (Postgres 17)"
fi
dbs="$(run db list)" || fail "db list: $(said "$dbs")"
if [ "$(get "$dbs" "any(x.get('name') == '$DB' for x in d.get('databases', []))")" = True ]; then
    ok "database $DB exists"
else
    out="$(run db create --cluster "$CLUSTER" --name "$DB")" || fail "db create: $(said "$out")"
    ok "database $DB made in $CLUSTER"
fi

step "2. the dry run: what the import would carry (nothing written)"
if ! dry="$(run db import supabase "$DUMP" --db "$DB" --dry-run)"; then
    [ "$(code_of "$dry")" = import_target_not_empty ] || fail "dry run: $(said "$dry")"
    dry=""
fi
if [ -n "$dry" ]; then
    echo "  people: $(get "$dry" "d['authUsers']")  objects: $(get "$dry" "d['storage']['objects']")  migrations: $(get "$dry" "d['migrations']['count']")"
    echo "  dropped: $(get "$dry" "', '.join(sorted(d['dropped']['schemas']))")"
    echo "  FORCE lifted: $(get "$dry" "', '.join(d['forceLifted']) or 'none'")"
    n="$(get "$dry" "len(d['unresolved'])")"
    [ "$n" = 0 ] || fail "$n reference(s) the copy can't carry: $(get "$dry" "'; '.join(u['object'] + ' -> ' + u['reference'] for u in d['unresolved'])") (change them in the source and dump again)"
    ok "nothing unresolved; supabase_migrations kept: $(get "$dry" "d['migrations'].get('schemaKept')")"
else
    ok "already imported (the database is not empty): on to the people"
fi
if [ "$GO" != true ]; then
    echo; echo "Dry run only. Read the report above, then run again with --go."; exit 0
fi

step "3. the import (T1, T4)"
if [ -n "$dry" ]; then
    rep="$(run db import supabase "$DUMP" --db "$DB")" || fail "import: $(said "$rep")"
    ok "imported: $(get "$rep" "len(d['carried']['tables'])") tables, $(get "$rep" "len(d['carried']['policies'])") policies"
else
    ok "already imported"
fi

step "4. the people, same ids (their passwords keep working)"
out="$(run app user import "$APP" --file "$USERS")" || fail "user import preview: $(said "$out")"
echo "  new: $(get "$out" "d.get('new')")  clashes: $(get "$out" "len(d.get('clashes', []))")"
[ "$(get "$out" "len(d.get('clashes', []))")" = 0 ] || fail "clashing users (above): resolve them first"
out="$(run app user import "$APP" --file "$USERS" --apply)" || fail "user import: $(said "$out")"
ok "users imported"

step "5. the Supabase-compatible layer on (auth.users from the App's people)"
out="$(run app compat on "$APP" --db "$DB")" || fail "compat on: $(said "$out")"
ok "compat on; warnings: $(get "$out" "'; '.join(d.get('warnings', [])) or 'none'")"

if [ -n "$ISS" ]; then
    step "6. the phone app's token issuer (T6)"
    out="$(run app identity issuer add "$APP" --key firebase --issuer "$ISS" --audience "$AUD" --jwks "$JWKS")" || fail "issuer add: $(said "$out")"
    ok "issuer $ISS trusted"
fi

step "7. Storage: buckets and bytes, every object checked (resumable)"
if ! out="$(run app storage import "$APP" --from "$FROM" --key-secret "$KEY_SECRET")"; then
    [ "$(code_of "$out")" = import_running ] || fail "storage import: $(said "$out")"
fi
# The import runs in the daemon; wait for it here. It is resumable: a
# second run copies only what is missing or changed.
while :; do
    st="$(run app storage import-status "$APP")" || fail "import-status: $(said "$st")"
    [ "$(get "$st" "bool(d.get('running'))")" = True ] || break
    echo "  $(get "$st" "'%s of %s copied' % ((d.get('state') or {}).get('copied'), (d.get('state') or {}).get('planned'))")"
    sleep 15
done
echo "  $(get "$st" "'status %s: %s copied, %s failed of %s' % tuple((d.get('state') or {}).get(k) for k in ('status', 'copied', 'failed', 'planned'))")"
[ "$(get "$st" "(d.get('state') or {}).get('failed', -1)")" = 0 ] || fail "objects failed, or no import state ($CLI app storage import-status $APP): run this step again"
ok "storage copied"

step "8. the copy stays quiet: no crons (T3), no mail (T2)"
cr="$(run app cron list "$APP")" || fail "cron list: $(said "$cr")"
[ "$(get "$cr" "len(d['crons'])")" = 0 ] || fail "the copy has App crons: remove them ($CLI app cron rm $APP <id>)"
ok "no App cron (pg_cron was dropped by the import)"
st="$(run app compat status "$APP")" || fail "compat status: $(said "$st")"
ok "compat status read; warnings: $(get "$st" "'; '.join(d.get('warnings', [])) or 'none'")"

step "9. the drill (T8)"
cat <<EOF
  The policy drill compares the copy with a throwaway restore of the same
  dump answering as Supabase (never the live project): every table and
  view as anon, two people, the service role and a phone token. The test
  of the same shape (REALPG_TRIAL=1, scripts/test/supa-compat-drills.sh)
  must be green on this build before the trial starts.
EOF

cat <<EOF

=== by hand, then the trial is ready
  T2 mail: leave the App's mail provider key out of the copy's env (or its
     host off the App's egress list); generateLink hands links back and
     $CLI sends nothing.
  T5 CI: mint the release gate a key ($CLI app key mint $APP --scopes migrate)
     and point its migration step at POST /v1/apps/<app id>/db/migrate
     {version, name, sql}; check one no-op migration lands in both ledgers.
  T6 phone: a device build with the copy's URL and publishable key
     ($CLI app compat status $APP) from remote config; one write per main
     table, one photo upload, and the offline queue's replay answering
     409 23505.
  T7 web: the web app on the App runtime (K2_GATEWAY_URL and the shim), a
     Next.js revalidatePath round trip. It runs on the App runtime: server
     code on another host can't hold a person's session in this release.
EOF

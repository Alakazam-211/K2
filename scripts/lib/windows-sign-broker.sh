#!/usr/bin/env bash
# windows-sign-broker.sh — the Mac side of Authenticode signing during the
# Windows build (prd-windows-authenticode-and-omarchy-listing-v1 §4.4). Sourced by
# scripts/windows-nsis-build.sh. bash 3.2-safe. Sets no shell options.
#
# Authenticode changes a file's bytes and the installer contains the other files,
# so they must be signed while the build runs on the box, and the box must never
# hold a key or connect to this Mac. So this Mac polls over the ssh connection it
# already has:
#
#   box:  scripts/windows/k2-sign-remote.ps1 writes outbox\<id>__<name>.req, waits
#   here: fetch it, sign it (k2wsb_sign), put back inbox\<id>.signed
#         or, on any refusal, inbox\<id>.refused, and stop. The reason stays on this
#         Mac: it can name hashes and checks, and the box is what's being checked.
#
# The box is untrusted. It chooses only the file's name, and the name only picks
# which role to ask for. A name outside the table is refused here, and the signer
# checks every role's evidence itself.
#
#   k2wsb_role <name>                 print the role, or fail
#   k2wsb_loop <version> <stop-file> <fail-file>
#
# Settings (env):
#   K2_WINDOWS_SSH_HOST     the box (default k2-win-ax41)
#   K2_WINDOWS_SIGN_ROOT    default D:\k2sign
#   K2_WIN_SIGN_MAX_MB      largest file accepted, default 600 (0.47.5's k2-daemon.exe is
#                           203 MiB; the signer itself takes up to its policy's max_stdin_mb)
#   K2_WIN_SIGN_POLL_SECS   default 2
#   K2_WIN_SIGN_CMD         tests only (release.sh refuses it): run instead of
#                           the signer, as: <cmd> <role> <version> <name> < in > out
#   K2_WIN_SIGN_HOLD        a file release.sh keeps while its pre-flight gates still
#                           run (the Windows build starts before they end, 0.47.5).
#                           While it exists nothing is fetched or signed (the box's
#                           request waits, up to its hour); "failed" in it refuses
#                           the build. Gone: the gates passed, sign as asked.

_k2wsb_log() { printf '[sign-broker] %s\n' "$*" >&2; }

# The file names Tauri 2.12 and makensis ask to have signed (recorded on K2-WIN-AX41).
# The uninstaller is makensis's temp file, named nst<hex>.tmp; the signer checks that
# it really is an x86 NSIS stub.
k2wsb_role() {
    case "$1" in
        k2.exe|k5-app.exe) echo gui ;;
        k5-cli-x86_64-pc-windows-msvc.exe) echo cli ;;
        k2-daemon-x86_64-pc-windows-msvc.exe) echo daemon ;;
        k2-export-x86_64-pc-windows-msvc.exe|k2-deckrender-x86_64-pc-windows-msvc.exe|k2-scenerender-x86_64-pc-windows-msvc.exe) echo worker ;;
        frpc-x86_64-pc-windows-msvc.exe) echo frpc ;;
        System.dll|nsDialogs.dll|StartMenu.dll|NSISdl.dll|nsis_tauri_utils.dll) echo nsis-plugin ;;
        K2_*_x64-setup.exe|K5_*_x64-setup.exe) echo installer ;;
        nst*.tmp) echo uninstaller ;;
        *) return 1 ;;
    esac
}

# Sign stdin to stdout with the role's rules. Refusals go to stderr.
k2wsb_sign() {
    local role="$1" version="$2" name="$3"
    if [ -n "${K2_WIN_SIGN_CMD:-}" ]; then
        "$K2_WIN_SIGN_CMD" "$role" "$version" "$name"
    else
        k2u_k2sign ac "$role" "$version" "$name"
    fi
}

# ── How the box is reached. The tests replace these four. ────────────────
_k2wsb_ssh() {
    ssh -o BatchMode=yes -o ConnectTimeout=20 -o ServerAliveInterval=30 -o ServerAliveCountMax=8 \
        -o ControlMaster=auto -o ControlPath="${K2WSB_CONTROL:-/tmp/k2wsb-%C}" -o ControlPersist=120 \
        "${K2_WINDOWS_SSH_HOST:-k2-win-ax41}" "$@"
}
_k2wsb_scp() {
    scp -q -o BatchMode=yes -o ConnectTimeout=60 \
        -o ControlMaster=auto -o ControlPath="${K2WSB_CONTROL:-/tmp/k2wsb-%C}" -o ControlPersist=120 "$@"
}
_k2wsb_root_fwd() { local r="${K2_WINDOWS_SIGN_ROOT:-D:\\k2sign}"; printf '%s' "$r" | tr '\\' '/'; }

# Names waiting in the outbox, one per line. Fails when the box can't be asked.
k2wsb_box_list() {
    local out
    out="$(_k2wsb_ssh "cmd /c if exist $(_k2wsb_root_fwd | tr '/' '\\')\\outbox\\*.req dir /b $(_k2wsb_root_fwd | tr '/' '\\')\\outbox\\*.req")" || return 1
    printf '%s\n' "$out" | tr -d '\r'
}
k2wsb_box_fetch() { _k2wsb_scp "${K2_WINDOWS_SSH_HOST:-k2-win-ax41}:$(_k2wsb_root_fwd)/outbox/$1" "$2"; }
# Put <file> in the inbox as <name>: through a .part and a rename, so the box
# never reads half a file.
k2wsb_box_put() {
    local root
    root="$(_k2wsb_root_fwd)"
    _k2wsb_scp "$1" "${K2_WINDOWS_SSH_HOST:-k2-win-ax41}:$root/inbox/$2.part" \
        && _k2wsb_ssh "cmd /c move /y $(printf '%s' "$root" | tr '/' '\\')\\inbox\\$2.part $(printf '%s' "$root" | tr '/' '\\')\\inbox\\$2" >/dev/null
}
k2wsb_box_rm() { _k2wsb_ssh "cmd /c del /q $(_k2wsb_root_fwd | tr '/' '\\')\\outbox\\$1"; }
# A request's size in bytes, asked before fetching it.
k2wsb_box_size() {
    _k2wsb_ssh "powershell -NoProfile -Command \"(Get-Item -LiteralPath '$(_k2wsb_root_fwd | tr '/' '\\')\\outbox\\$1').Length\"" | tr -d '\r '
}

# ── The work ────────────────────────────────────────────────────────────
_k2wsb_size() { wc -c < "$1" | tr -d ' '; }

# Refuse one request: tell the box (its build then fails) and record why here.
_k2wsb_refuse() {
    local fail_file="$1" id="$2" req="$3" msg="$4" work="$5"
    _k2wsb_log "REFUSED: $msg"
    printf '%s\n' "$msg" >> "$fail_file"
    printf 'refused; the reason is on the release Mac\n' > "$work/refused"
    k2wsb_box_put "$work/refused" "$id.refused" || _k2wsb_log "could not tell the box about the refusal (its sign command times out instead)"
    [ -z "$req" ] || k2wsb_box_rm "$req" || _k2wsb_log "could not remove $req from the outbox"
}

# Handle one outbox entry. Returns 0 when signed, 1 when refused (stop the loop).
k2wsb_one() {
    local version="$1" fail_file="$2" work="$3" req="$4" id name role max_mb size
    max_mb="${K2_WIN_SIGN_MAX_MB:-600}"
    # <id>__<name>.req with a plain name. Anything else from the box is refused
    # before its name is used for anything.
    if ! printf '%s\n' "$req" | grep -Eq '^[0-9]{1,24}-[0-9]{1,10}__[A-Za-z0-9._~-]{1,128}\.req$'; then
        id="$(printf '%s' "$req" | sed -n 's/^\([0-9]\{1,24\}-[0-9]\{1,10\}\)__.*/\1/p')"
        printf '%s\n' "refusing a request with a bad name: $(printf '%s' "$req" | tr -cd 'A-Za-z0-9._~-' | cut -c1-80)" >> "$fail_file"
        _k2wsb_log "refusing a request with a bad name"
        if [ -n "$id" ]; then
            printf 'bad request name\n' > "$work/refused"
            k2wsb_box_put "$work/refused" "$id.refused" || true
        fi
        return 1
    fi
    id="${req%%__*}"
    name="${req#*__}"; name="${name%.req}"
    if ! role="$(k2wsb_role "$name")"; then
        _k2wsb_refuse "$fail_file" "$id" "$req" "refusing $name: not a K2 Windows file" "$work"
        return 1
    fi
    size="$(k2wsb_box_size "$req")" || size=""
    case "$size" in
        ''|*[!0-9]*)
            _k2wsb_refuse "$fail_file" "$id" "$req" "could not read the size of $name on the box" "$work"
            return 1
            ;;
    esac
    if [ "$size" -gt $((max_mb * 1024 * 1024)) ]; then
        _k2wsb_refuse "$fail_file" "$id" "$req" "refusing $name: $size bytes is over the ${max_mb} MB limit" "$work"
        return 1
    fi
    if ! k2wsb_box_fetch "$req" "$work/in"; then
        _k2wsb_refuse "$fail_file" "$id" "$req" "could not fetch $name from the box" "$work"
        return 1
    fi
    # The box told us the size; what counts is what arrived.
    size="$(_k2wsb_size "$work/in")"
    if [ "$size" -gt $((max_mb * 1024 * 1024)) ]; then
        _k2wsb_refuse "$fail_file" "$id" "$req" "refusing $name: $size bytes is over the ${max_mb} MB limit" "$work"
        return 1
    fi
    _k2wsb_log "signing $name as $role ($size bytes)"
    if ! k2wsb_sign "$role" "$version" "$name" < "$work/in" > "$work/out" 2> "$work/err"; then
        _k2wsb_refuse "$fail_file" "$id" "$req" "$name ($role): $(tail -1 "$work/err" | sed 's/\x1b\[[0-9;]*m//g')" "$work"
        return 1
    fi
    if ! [ -s "$work/out" ]; then
        _k2wsb_refuse "$fail_file" "$id" "$req" "$name ($role): the signer returned nothing" "$work"
        return 1
    fi
    if ! k2wsb_box_rm "$req"; then
        _k2wsb_refuse "$fail_file" "$id" "" "$name: could not clear the request on the box" "$work"
        return 1
    fi
    if ! k2wsb_box_put "$work/out" "$id.signed"; then
        printf '%s\n' "$name: could not send the signed file back" >> "$fail_file"
        _k2wsb_log "$name: could not send the signed file back"
        return 1
    fi
    _k2wsb_log "$name signed and sent back"
}

# K2_WIN_SIGN_HOLD: 0 = sign as asked (no hold, or the gates passed); 1 = hold
# (the gates still run); 2 = the gates failed, sign nothing.
_k2wsb_hold_state() {
    [ -n "${K2_WIN_SIGN_HOLD:-}" ] && [ -e "$K2_WIN_SIGN_HOLD" ] || return 0
    [ "$(cat "$K2_WIN_SIGN_HOLD" 2>/dev/null)" = failed ] && return 2
    return 1
}

# Poll until <stop-file> exists. On a refusal, write <fail-file> and return 1.
# A box that can't be reached for a while is reported, not fatal: the build's own
# ssh decides whether the box is gone.
k2wsb_loop() {
    local version="$1" stop="$2" fail_file="$3" poll="${K2_WIN_SIGN_POLL_SECS:-2}" work list req missed=0 hold held=0
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-win-broker.XXXXXX")" || return 1
    while [ ! -e "$stop" ]; do
        hold=0
        _k2wsb_hold_state || hold=$?
        if [ "$hold" = 2 ]; then
            printf '%s\n' "the release's pre-flight gates failed: nothing is signed for this build" >> "$fail_file"
            _k2wsb_log "REFUSED: the release's pre-flight gates failed; nothing is signed"
            # Notify any waiting remote sign request immediately so the Windows
            # build box fails right away instead of waiting for TimeoutSec (B8).
            if list="$(k2wsb_box_list)"; then
                printf 'refused; the release pre-flight gates failed on the release Mac\n' > "$work/refused"
                for req in $list; do
                    local _rid
                    _rid="$(printf '%s' "$req" | sed -n 's/^\([0-9]\{1,24\}-[0-9]\{1,10\}\)__.*/\1/p')"
                    if [ -n "$_rid" ]; then
                        k2wsb_box_put "$work/refused" "${_rid}.refused" || true
                    fi
                    k2wsb_box_rm "$req" || true
                done
            fi
            rm -rf "$work"
            return 1
        fi
        if [ "$hold" = 1 ]; then
            [ "$held" = 1 ] || _k2wsb_log "holding: nothing is signed until the release's pre-flight gates pass"
            held=1
            sleep "$poll"
            continue
        fi
        if [ "$held" = 1 ]; then
            _k2wsb_log "the release's pre-flight gates passed: signing as the box asks"
            held=0
        fi
        if list="$(k2wsb_box_list)"; then
            missed=0
            for req in $list; do
                rm -f "$work/in" "$work/out" "$work/err" "$work/refused"
                if ! k2wsb_one "$version" "$fail_file" "$work" "$req"; then
                    rm -rf "$work"
                    return 1
                fi
            done
        else
            missed=$((missed + 1))
            [ $((missed % 15)) != 1 ] || _k2wsb_log "can't list the box's outbox (try $missed); trying again"
        fi
        sleep "$poll"
    done
    rm -rf "$work"
}

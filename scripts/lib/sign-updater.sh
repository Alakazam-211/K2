#!/usr/bin/env bash
# sign-updater.sh — the ONLY place a release reads the update-signing key
# (prd-security-sweep-0464-v1 SS1/SS2, A7). Sourced by release.sh,
# scripts/sign-daemon.sh and scripts/windows-patch-latest-json.sh. Runs on
# z3mbpZ only. Sets no shell options.
#
#   k2u_env_guard                         die if TAURI_SIGNING_* is in the env
#   k2u_preflight <version>               both key files, keychain items,
#                                         minisign, a self-test signature each
#   k2u_sign u1|u2 <file> <asset> <version> <out> raw|b64
#   k2u_verify_u2 <file> <minisig> <asset> <version>
#                                         verify with the SOURCE tree's
#                                         UPDATER_KEYS (file: + version: exact)
#   k2u_verify_u1 <file> <minisig> <asset>
#                                         the bridge signature, as installs
#                                         older than 0.46.6 check it
#   k2u_slot_key_id u2                    the U2 key id (k2_signatures key)
#   k2u_b64 <file>                        one-line base64 of a file
#
# Two backends (prd-signing-user-v1 §4.7), chosen by K2_SIGNER:
#   k2sign    (default) the keys live with the `_k2sign` macOS user
#             (scripts/k2sign/). k2u_sign streams the file to
#             `sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign sign` on
#             stdin and gets the signature on stdout; the signer needs an
#             approved Touch ID session (release.sh Step 1.55,
#             scripts/lib/sign-approve.sh) and checks each file itself. This
#             side still verifies every signature against the source tree's
#             keys (an alarm: the tree belongs to this user) and keeps a COPY
#             of the audit line; the real log is /var/k2sign/audit.
#             K2U_SIGN_VIA=k2-signer (sign-daemon.sh --ci-evidence, the
#             client path): the same, through k2-signer's `sign k2 …`, which
#             signs a daemon only on the k2 ci release evidence it registered
#             (prd-compute-build-attestations-v1 S1).
#   keychain  the stopgap below (key file + login keychain password, read as
#             this user), kept only for rollback until two releases have
#             signed green through k2sign (retirement ledger).
#
# Two keys, every release signed with both (prd-security-sweep-0464-v1
# SS4/SS5, option C, the bridge):
#   U1  the retired key E9111446F65EBB05, for installs older than 0.46.6:
#       the old fields (`signature` in latest.json, `.sig` for daemons),
#       Tauri-signer format, trusted comment "timestamp:…\tfile:<asset>".
#   U2  the new key (scripts/updater-key-ceremony.sh), the only one 0.46.6+
#       trusts (with the offline backup U3): `k2_signatures` in latest.json,
#       `.sig2` for daemons, trusted comment
#       "timestamp:…\tfile:<asset>\tversion:<x.y.z>".
#
# What this stops and what it doesn't (security review, accepted risk for
# 0.46.6 pending Rosson's OK): the key never sits in the environment or argv
# of anything release.sh starts, so builds and packages don't inherit it.
# Any process running as this macOS user can still read the key file and
# ask the unlocked login keychain for its password (no `-T ""`: that would
# break unattended releases). Same model as the root-helper key. The real
# fix is SS2b: a separate `k2sign` user that holds the keys and only signs
# (0.46.6).
#
# How the secret is handled:
#   - The key file is read only inside k2u_sign, through a process
#     substitution (a /dev/fd pipe, never a temp file, never a variable).
#   - The password goes from `security … -w` straight into minisign's stdin
#     (a pipe). It is never in a shell variable, never exported, never on
#     argv (`ps` shows only paths and the keychain service name).
#   - Signing is plain `minisign -S` (no npm package resolved at signing
#     time). U1 is today's key E9111446F65EBB05, a Tauri-format key: base64
#     of a standard minisign secret key, which minisign reads once decoded.
#     The output is the same format the tauri signer wrote: prehashed (ED),
#     untrusted comment "signature from tauri secret key", trusted comment
#     "timestamp:<unix>\tfile:<asset>". `raw` writes the minisig text (the
#     daemon .sig); `b64` writes it base64-wrapped on one line (the Tauri
#     app updater's `signature` in latest.json and the .app.tar.gz.sig).
#   - Every signature is verified with the public key from the SOURCE tree
#     (crates/k2-release-keys/src/lib.rs) before it is kept, and is logged to
#     $K2_RELEASE_AUDIT_DIR/<version>/signatures.tsv.
#
# TODO(vault, Rosson 2026-10-24): the key and its password belong in
# z3mbpZ's K2 vault, handed to this helper only for the sign step. The vault
# can't do that cleanly yet (see k2u_password): its file/env-file delivery
# is for agent sessions only, a person caller must `reveal` with a per-use
# Touch ID confirm (blocks an unattended release), env-file refuses
# multi-line values, and macOS has no memory-backed folder for secret files.
# Until a vault verb exists, the 0.46.6 fallback is the login keychain, the
# same as the root-helper key. Swapping the source is k2u_password and
# k2u_key_text only.
#
# ── One-time setup on z3mbpZ (Rosson, GUI terminal, before 0.46.6) ─────────
# U2: scripts/updater-key-ceremony.sh generate (docs/release/updater-key-ceremony.md).
# U1 (today's key, for the bridge):
#   mkdir -p ~/.k2-updater && chmod 700 ~/.k2-updater
#   cp ~/.tauri/k2-updater.key ~/.k2-updater/k2-updater-u1.key
#   chmod 600 ~/.k2-updater/k2-updater-u1.key
#   security add-generic-password -a "$USER" -s k2-updater-signing-u1 -w
#     (prompts for the key's password; never type it on the command line)
#   Then delete the TAURI_SIGNING_PRIVATE_KEY_PASSWORD line from the release
#   checkout's .env (release.sh refuses to run while it is there), and run
#   `bash scripts/sign-daemon.sh --preflight` to prove the setup.
#   After the first green release: rm ~/.tauri/k2-updater.key ~/.tauri/k2so-updater.key
#
# Settings (env):
#   K2_UPDATER_U1_KEY       default ~/.k2-updater/k2-updater-u1.key
#   K2_UPDATER_U1_KEYCHAIN  default k2-updater-signing-u1 (keychain service)
#   K2_UPDATER_U2_KEY       default ~/.k2-updater/k2-updater-u2.key
#   K2_UPDATER_U2_KEYCHAIN  default k2-updater-signing-u2
#   K2_RELEASE_AUDIT_DIR    default ~/k2-release-audit
#   K2_UPDATER_SRC_ROOT     the source tree public keys are read from
#                           (default: this checkout; tests point it at a
#                           fixture tree)

K2U_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# k2-signer (the client path's signer, beside k2sign as the same role user).
# shellcheck source=scripts/lib/k2-signer.sh
source "$K2U_LIB_DIR/k2-signer.sh"
K2U_SRC_ROOT="${K2_UPDATER_SRC_ROOT:-$(cd "$K2U_LIB_DIR/../.." && pwd)}"

k2u_log() { printf '[sign-updater] %s\n' "$*" >&2; }
k2u_fail() { printf '[sign-updater] ERROR: %s\n' "$*" >&2; return 1; }

k2u_backend() {
    case "${K2_SIGNER:-k2sign}" in
        k2sign|keychain) printf '%s' "${K2_SIGNER:-k2sign}" ;;
        *) k2u_fail "K2_SIGNER must be k2sign or keychain (got '${K2_SIGNER}')"; return 1 ;;
    esac
}

# The signer command (k2sign backend). Tests point K2SIGN_TEST_ROOT at a
# test install; release.sh refuses that variable.
k2u_k2sign() {
    # A rehearsal build (K5_REHEARSAL set, to any value, even empty) is not
    # for anyone and never reaches the signer. sudo's env_reset would drop
    # the variable before the signer saw it, so the caller refuses here;
    # the signer's wrappers and k2sign.py refuse it too when they see it.
    if [ -n "${K5_REHEARSAL+set}" ]; then
        k2u_fail "K5_REHEARSAL is set: a rehearsal build is not for anyone and is never signed. Unset it and build again without it."
        return 1
    fi
    if [ -n "${K2SIGN_TEST_ROOT:-}" ]; then
        "$K2SIGN_TEST_ROOT/usr/local/libexec/k2sign/k2sign" "$@"
    else
        # From /: _k2sign can't read this user's working folder.
        (cd / && /usr/bin/sudo -n -u _k2sign /usr/local/libexec/k2sign/k2sign "$@")
    fi
}

# k2sign backend, K2 Compute builds (prd-signing-user-v1 S3b): hand the
# signer a release's evidence bundle (compute_release.py evidence-bundle:
# L1 + V1 node-signed receipts and the built commit object). The signer
# checks all of it itself and from then on signs that version's
# compute-built x86 daemon only on it.
#   k2u_compute_evidence <version> <bundle.json>
k2u_compute_evidence() {
    local version="$1" bundle="$2" out
    [ "$(k2u_backend)" = k2sign ] || { k2u_fail "k2u_compute_evidence: only the k2sign backend takes compute evidence"; return 1; }
    [ -s "$bundle" ] || { k2u_fail "k2u_compute_evidence: no bundle at $bundle"; return 1; }
    out="$(k2u_k2sign compute-evidence "$version" < "$bundle")" || { k2u_fail "the signer refused the K2 Compute evidence for $version (above)"; return 1; }
    printf '%s\n' "$out" > "${bundle%.json}.registered.json"
    k2u_log "the signer checked and registered the K2 Compute evidence for $version"
}

# The signing user's compute pins as JSON ({"controller", "nodes": [{name, fp}]}).
k2u_compute_pins() {
    [ "$(k2u_backend)" = k2sign ] || { k2u_fail "k2u_compute_pins: k2sign backend only"; return 1; }
    k2u_k2sign compute-pins
}

# The signing key must never reach a build. release.sh calls this right
# after it sources .env, before any build step.
k2u_env_guard() {
    local bad="" n
    for n in TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD; do
        if [ -n "${!n:-}" ]; then bad="$bad $n"; fi
    done
    [ -z "$bad" ] && return 0
    k2u_fail "set in this environment:$bad. Release signing reads the key file and the keychain itself (scripts/lib/sign-updater.sh); an exported key reaches every build script and package in the run. Delete the line(s) from .env (and your shell profile), then run again."
}

k2u_key_path() {
    case "$1" in
        u1) printf '%s' "${K2_UPDATER_U1_KEY:-$HOME/.k2-updater/k2-updater-u1.key}" ;;
        u2) printf '%s' "${K2_UPDATER_U2_KEY:-$HOME/.k2-updater/k2-updater-u2.key}" ;;
        *) return 1 ;;
    esac
}

k2u_keychain_service() {
    case "$1" in
        u1) printf '%s' "${K2_UPDATER_U1_KEYCHAIN:-k2-updater-signing-u1}" ;;
        u2) printf '%s' "${K2_UPDATER_U2_KEYCHAIN:-k2-updater-signing-u2}" ;;
        *) return 1 ;;
    esac
}

# Public keys from the SOURCE tree (crates/k2-release-keys/src/lib.rs),
# so a signature is only kept when what installs trust accepts it.
#   k2u_source_keys legacy   U1 (LEGACY_UPDATER_KEY_B64)
#   k2u_source_keys primary  U2 (the primary in UPDATER_KEYS)
#   k2u_source_keys all      every UPDATER_KEYS line (U2, U3), one per line
k2u_source_keys() {
    python3 -I - "$K2U_SRC_ROOT/crates/k2-release-keys/src/lib.rs" "$1" <<'PY'
import re, sys
src, which = open(sys.argv[1]).read(), sys.argv[2]
if which == "legacy":
    m = re.search(r'pub const LEGACY_UPDATER_KEY_B64: &str = "([^"]+)";', src)
    print(m.group(1)) if m else sys.exit("no LEGACY_UPDATER_KEY_B64")
    sys.exit(0)
block = src[src.index("// BEGIN UPDATER_KEYS"):src.index("// END UPDATER_KEYS")]
keys = re.findall(r'role: "([a-z]+)",\s*key_id: "([0-9A-F]{16})",\s*public_key_b64: "([^"]+)"', block)
if which == "all":
    print("\n".join(k[2] for k in keys))
elif which == "primaries":
    p = [k[2] for k in keys if k[0] == "primary"]
    print("\n".join(p)) if p else sys.exit("UPDATER_KEYS has no primary key: the update-key ceremony (scripts/updater-key-ceremony.sh) has not landed")
elif which == "primary":
    p = [k[2] for k in keys if k[0] == "primary"]
    print(p[0]) if p else sys.exit("UPDATER_KEYS has no primary key: the update-key ceremony (scripts/updater-key-ceremony.sh) has not landed")
else:
    sys.exit("which: legacy|primary|primaries|all")
PY
}

# THIS Mac's primary key. One primary per signing Mac (U2 on z3mbpZ, U2b on
# z3mbp; prd-signing-user-v1, Rosson 2026-10-28): the signing user says which
# one it holds (`k2sign keys`), and it must be one of the source tree's
# primaries. Keychain rollback: K2_UPDATER_U2_PUB names it when the tree has
# more than one.
#
# With a version (`k2u_device_primary <x.y.z>`, as k2u_sign and k2u_preflight
# call it), the key must also be in UPDATER_KEYS at the PREVIOUS published
# tag (the highest vX.Y.Z below it): installs on that release are the ones
# taking this update, and they check it with that release's keys. So a Mac
# whose key (U2b) lands in release N signs from N+1 on; N itself is made on
# z3mbpZ (plan-release-from-m5 C3). K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1
# overrides it (never for a real release).
k2u_device_primary() {
    local mine="" all version="${1:-}"
    all="$(k2u_source_keys primaries)" || return 1
    if [ "$(k2u_backend)" = k2sign ]; then
        mine="$(k2u_k2sign keys | python3 -I -c 'import json,sys; d=json.load(sys.stdin)["u2"]; print(d["line"] if d else "")')" \
            || { k2u_fail "k2sign keys failed (above)"; return 1; }
        [ -n "$mine" ] || { k2u_fail "this Mac's signing user has no primary key pinned (k2sign-admin generate-u2, then install.sh from the public-keys commit)"; return 1; }
    else
        mine="${K2_UPDATER_U2_PUB:-}"
        if [ -z "$mine" ]; then
            [ "$(printf '%s\n' "$all" | grep -c .)" = 1 ] \
                || { k2u_fail "the source tree has several primary keys; set K2_UPDATER_U2_PUB to this Mac's public key line (keychain rollback)"; return 1; }
            mine="$all"
        fi
    fi
    printf '%s\n' "$all" | grep -qxF -- "$mine" \
        || { k2u_fail "this Mac's primary key $(k2u_key_id "$mine") is not one of the source tree's primary keys"; return 1; }
    if [ -n "$version" ]; then k2u_prev_trust_check "$mine" "$version" || return 1; fi
    printf '%s' "$mine"
}

# The git repo whose tags k2u_prev_trust_check reads, or nothing (no check).
# Production (no K2_UPDATER_SRC_ROOT; release.sh refuses that seam): always
# this checkout. A test's fixture tree: only with K2_UPDATER_TAG_REPO.
k2u_prev_trust_repo() {
    if [ -n "${K2_UPDATER_SRC_ROOT:-}" ]; then printf '%s' "${K2_UPDATER_TAG_REPO:-}"; else printf '%s' "$K2U_SRC_ROOT"; fi
}

# k2u_prev_trust_check <key line> <x.y.z>: the key is in UPDATER_KEYS at the
# highest vX.Y.Z tag below <x.y.z> (`git show v<prev>:…/lib.rs`). A release
# candidate x.y.z-rc.N is below x.y.z, so its previous release is the same as
# x.y.z's (rc tags are never a previous release: installs never run one).
k2u_prev_trust_check() {
    local line="$1" version="$2" repo tags prev id src
    repo="$(k2u_prev_trust_repo)"
    [ -n "$repo" ] || return 0
    id="$(k2u_key_id "$line")" || return 1
    tags="$(git -C "$repo" tag -l 'v[0-9]*')" \
        || { k2u_fail "can't list the release tags in $repo (to check that installs on the previous release trust this Mac's key $id)"; return 1; }
    prev="$(printf '%s\n' "$tags" | python3 -I -c '
import re, sys
want = tuple(int(x) for x in sys.argv[1].split("-")[0].split("."))
vs = [tuple(int(x) for x in m.groups()) for m in (re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", t.strip()) for t in sys.stdin) if m]
below = [v for v in vs if v < want]
print(".".join(map(str, max(below)))) if below else sys.exit(1)' "$version")" \
        || { k2u_fail "no release tag below $version in $repo (git fetch --tags): can't tell whether installs on the previous release trust this Mac's key $id"; return 1; }
    src="$(git -C "$repo" show "v$prev:crates/k2-release-keys/src/lib.rs" 2>/dev/null)" \
        || { k2u_fail "can't read crates/k2-release-keys/src/lib.rs at v$prev in $repo"; return 1; }
    if printf '%s' "$src" | python3 -I -c '
import re, sys
src = sys.stdin.read()
a, b = src.find("// BEGIN UPDATER_KEYS"), src.find("// END UPDATER_KEYS")
keys = re.findall(r"public_key_b64: \"([^\"]+)\"", src[a:b]) if 0 <= a < b else []
sys.exit(0 if sys.argv[1] in keys else 1)' "$line"; then
        return 0
    fi
    if [ "${K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY:-0}" = 1 ]; then
        k2u_log "WARNING: installs on $prev don't trust $id yet; signing $version anyway (K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1): installs on $prev will refuse it"
        return 0
    fi
    k2u_fail "installs on $prev don't trust $id yet; release from z3mbpZ (this Mac's primary key $id is not in UPDATER_KEYS at v$prev, so every install on $prev would refuse a $version signed with it; this Mac signs from the release after the one that ships its key. Override, never for a real release: K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1)"
    return 1
}

# The public key (the minisign base64 line) a slot's signatures must verify
# with: U1 from the tree; u2 = this Mac's primary (with a version: one the
# previous release trusts, k2u_device_primary).
k2u_pubkey() {
    case "$1" in
        u1) k2u_source_keys legacy ;;
        u2) k2u_device_primary "${2:-}" ;;
        *) return 1 ;;
    esac
}

# The bridge set (plan-release-from-m5 C2): K2 0.46.20, the last K2, trusts
# only U2 and U3, for ever (it gets no more updates of its own). The
# successor note ("K5 is ready") and the K5 downloads it names must carry a
# signature by one of them; a key added later (U2b) verifies against this
# tree but would never show on 0.46.20. Tests with a fixture tree
# (K2_UPDATER_SRC_ROOT) may add their own ids with K2U_BRIDGE_TEST_IDS.
K2U_BRIDGE_KEY_IDS="76CA14D3B7EE2B69 5101A5781A5102A4"
k2u_bridge_ids() {
    printf '%s' "$K2U_BRIDGE_KEY_IDS"
    if [ -n "${K2_UPDATER_SRC_ROOT:-}" ] && [ -n "${K2U_BRIDGE_TEST_IDS:-}" ]; then printf ' %s' "$K2U_BRIDGE_TEST_IDS"; fi
}

# k2u_bridge_key_ok <key id> <what>: the key is one 0.46.20 trusts.
k2u_bridge_key_ok() {
    case " $(k2u_bridge_ids) " in *" $1 "*) return 0 ;; esac
    k2u_fail "$2 is signed by key $1, which K2 0.46.20 will never trust: its update keys are frozen at U2 76CA14D3B7EE2B69 and U3 5101A5781A5102A4. Successor signing runs on z3mbpZ."
    return 1
}

# k2u_bridge_sig_check <minisig (raw or base64)> <what>: its key is one
# 0.46.20 trusts.
k2u_bridge_sig_check() {
    local id
    id="$(python3 -I - "$1" <<'PY'
import base64, sys
b = open(sys.argv[1], "rb").read().strip()
if not b.startswith(b"untrusted comment:"):
    b = base64.b64decode(b"".join(b.split()))
lines = b.decode().splitlines()
if len(lines) < 2 or not lines[0].startswith("untrusted comment:"):
    sys.exit(1)
print(base64.b64decode(lines[1])[2:10][::-1].hex().upper())
PY
)" || { k2u_fail "$2: $1 is not a minisign signature"; return 1; }
    k2u_bridge_key_ok "$id" "$2"
}

k2u_slot_key_id() { k2u_key_id "$(k2u_pubkey "$1")"; }

k2u_b64() { python3 -I -c 'import base64,sys; sys.stdout.write(base64.b64encode(open(sys.argv[1],"rb").read()).decode())' "$1"; }

# Key id (16 hex, as minisign prints it) of a base64 key or signature line.
k2u_key_id() {
    python3 -I -c 'import base64,sys; b=base64.b64decode(sys.argv[1]); print(b[2:10][::-1].hex().upper())' "$1"
}

# The secret key as plain minisign text on stdout (decodes a Tauri-format
# key). Only ever read through a pipe by k2u_sign.
k2u_key_text() {
    python3 -I - "$1" <<'PY'
import base64, sys
raw = open(sys.argv[1], "rb").read()
if not raw.startswith(b"untrusted comment:"):
    raw = base64.b64decode(b"".join(raw.split()))
if not raw.startswith(b"untrusted comment:"):
    sys.exit("not a minisign or Tauri secret key")
sys.stdout.buffer.write(raw)
PY
}

# The key's password on stdout, for minisign's stdin only.
# TODO(vault): replace with the vault verb once it exists (header).
k2u_password() {
    security find-generic-password -s "$1" -w
}

# GNU stat first: on Linux `stat -f` means file-system status.
k2u_mode() { stat -c '%a' "$1" 2>/dev/null || stat -f '%Lp' "$1"; }

# Append one line per signature: utc time, asset, sha256, key id, trusted
# comment (tabs written as \t), user.
k2u_audit() {
    local version="$1" asset="$2" file="$3" keyid="$4" comment="$5" backend="${6:-keychain}" dir f sha who
    dir="${K2_RELEASE_AUDIT_DIR:-$HOME/k2-release-audit}/$version"
    mkdir -p "$dir" || return 1
    f="$dir/signatures.tsv"
    # The header once, never over a line another signer wrote meanwhile
    # (sign-daemon.sh signs two arches at once): noclobber creates it.
    [ -s "$f" ] || ( set -C; printf 'time\tasset\tsha256\tkey_id\ttrusted_comment\tuser\n' > "$f" ) 2>/dev/null || true
    sha="$(python3 -I -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$file")" || return 1
    who="${USER:-$(id -un)}"
    [ "$backend" = k2sign ] && who="_k2sign (copy; the real log is /var/k2sign/audit/$version)"
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$asset" "$sha" "$keyid" \
        "${comment//$'\t'/\\t}" "$who" >> "$f"
}

# k2u_sign <slot> <file> <asset> <version> <out> raw|b64
k2u_sign() {
    local slot="$1" file="$2" asset="$3" version="$4" out="$5" form="$6"
    local key svc pub want_id tc uc work got algo id backend tcf
    backend="$(k2u_backend)" || return 1
    case "$form" in raw|b64) ;; *) k2u_fail "k2u_sign: form must be raw or b64 (got '$form')"; return 1 ;; esac
    [ -f "$file" ] || { k2u_fail "k2u_sign: no file $file"; return 1; }
    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] || { k2u_fail "k2u_sign: bad version '$version'"; return 1; }
    [[ "$asset" =~ ^[A-Za-z0-9._-]+$ ]] || { k2u_fail "k2u_sign: bad asset name '$asset'"; return 1; }
    # The trusted comment's file: field is the name the file is fetched
    # under: the asset name, except a web-bundle manifest, which the relays
    # fetch as manifest.json (k2sign.py tc_file_name).
    tcf="$asset"
    [[ "$asset" =~ ^web-bundle-manifest-(k2|k5|k5-preview)\.json$ ]] && tcf=manifest.json
    key="$(k2u_key_path "$slot")" && svc="$(k2u_keychain_service "$slot")" \
        || { k2u_fail "k2u_sign: unknown key slot '$slot'"; return 1; }
    if [ "$backend" = keychain ] && [ ! -f "$key" ]; then
        k2u_fail "secret key missing: $key (one-time setup in scripts/lib/sign-updater.sh)"; return 1
    fi
    pub="$(k2u_pubkey "$slot" "$version")" || { k2u_fail "no $slot public key this Mac may sign $version with (above)"; return 1; }
    want_id="$(k2u_key_id "$pub")" || return 1
    case "$slot" in
        u1)
            tc="timestamp:$(date +%s)"$'\t'"file:$tcf"
            uc="signature from tauri secret key"
            ;;
        u2)
            tc="timestamp:$(date +%s)"$'\t'"file:$tcf"$'\t'"version:$version"
            uc="signature from K2 update key"
            ;;
    esac
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2u-sign.XXXXXX")" || return 1
    if [ "$backend" = k2sign ]; then
        # The bytes go to the signer on stdin; it checks them and signs them.
        local -a signer=(k2u_k2sign sign)
        case "${K2U_SIGN_VIA:-k2sign}" in
            k2sign) ;;
            k2-signer) signer=(k2s_run sign k2) ;;
            *) k2u_fail "K2U_SIGN_VIA must be k2sign or k2-signer (got '${K2U_SIGN_VIA}')"; rm -rf "$work"; return 1 ;;
        esac
        if ! "${signer[@]}" "$slot" "$asset" "$version" raw < "$file" > "$work/sig" 2> "$work/err"; then
            k2u_fail "$asset: the signer refused or failed: $(tr '\n' ' ' < "$work/err" | sed $'s/\x1b\\[[0-9;]*m//g' | head -c 400)"
            rm -rf "$work"; return 1
        fi
        # The signer picks the timestamp; the rest of the comment is fixed.
        tc="$(sed -n 3p "$work/sig")"; tc="${tc#trusted comment: }"
        if ! python3 -I -c '
import re, sys
tc, slot, asset, version = sys.argv[1:5]
want = r"timestamp:[0-9]+\tfile:" + re.escape(asset) + (r"\tversion:" + re.escape(version) if slot == "u2" else "")
sys.exit(0 if re.fullmatch(want, tc) else 1)' "$tc" "$slot" "$tcf" "$version"; then
            k2u_fail "$asset: the signer's trusted comment '$tc' is not the expected form"; rm -rf "$work"; return 1
        fi
    elif ! (
        # Subshell: pipefail and the pipe stay local; nothing is exported.
        set -o pipefail
        k2u_password "$svc" \
            | minisign -S -s <(k2u_key_text "$key") -m "$file" -x "$work/sig" -c "$uc" -t "$tc" \
                >"$work/out" 2>"$work/err"
    ); then
        k2u_fail "$asset: minisign could not sign with the $slot key ($(tr '\n' ' ' < "$work/err" | head -c 300))"
        rm -rf "$work"; return 1
    fi
    got="$(minisign -V -P "$pub" -m "$file" -x "$work/sig" -Q 2>"$work/err")" \
        || { k2u_fail "$asset: the new $slot signature does not verify with the source tree's key $want_id"; rm -rf "$work"; return 1; }
    [ "$(printf '%s\n' "$got" | tail -n1)" = "$tc" ] \
        || { k2u_fail "$asset: trusted comment round-trip mismatch: $got"; rm -rf "$work"; return 1; }
    algo="$(sed -n 2p "$work/sig" | python3 -I -c 'import base64,sys; print(base64.b64decode(sys.stdin.read().strip())[:2].decode("latin-1"))')"
    [ "$algo" = "ED" ] || { k2u_fail "$asset: signature is not prehashed (algorithm '$algo'); installs expect ED"; rm -rf "$work"; return 1; }
    id="$(k2u_key_id "$(sed -n 2p "$work/sig")")"
    [ "$id" = "$want_id" ] || { k2u_fail "$asset: signed by key $id, expected $want_id"; rm -rf "$work"; return 1; }
    if [ "$slot" = u2 ] && ! k2u_verify_u2 "$file" "$work/sig" "$tcf" "$version"; then
        k2u_fail "$asset: the new U2 signature fails the installers' check"; rm -rf "$work"; return 1
    fi
    if [ "$form" = "b64" ]; then
        python3 -I -c 'import base64,sys; sys.stdout.write(base64.b64encode(open(sys.argv[1],"rb").read()).decode())' "$work/sig" > "$out.tmp" \
            && mv "$out.tmp" "$out"
    else
        mv "$work/sig" "$out"
    fi || { k2u_fail "$asset: could not write $out"; rm -rf "$work"; return 1; }
    rm -rf "$work"
    k2u_audit "$version" "$asset" "$file" "$id" "$tc" "$backend" || { k2u_fail "$asset: audit log write failed"; return 1; }
    k2u_log "$asset signed with $slot ($id) via $backend, $form → $out"
}

# k2u_verify_u2 <file> <minisig (raw or base64)> <asset> <version>: what a
# 0.46.6+ install checks — a key from the source tree's UPDATER_KEYS, a
# prehashed signature, and a trusted comment with exactly one file:<asset>
# and exactly one version:<version>.
k2u_verify_u2() {
    local file="$1" sigf="$2" asset="$3" version="$4" k tc tmp ok=1
    tmp="$(mktemp "${TMPDIR:-/tmp}/k2u-v.XXXXXX")" || return 1
    python3 -I - "$sigf" > "$tmp" <<'PY' || { rm -f "$tmp"; k2u_fail "$sigf is not a minisign signature"; return 1; }
import base64, sys
b = open(sys.argv[1], "rb").read().strip()
if not b.startswith(b"untrusted comment:"):
    b = base64.b64decode(b"".join(b.split()))
if not b.startswith(b"untrusted comment:"):
    sys.exit(1)
sys.stdout.write(b.decode() + "\n")
PY
    if [ "$(sed -n 2p "$tmp" | python3 -I -c 'import base64,sys; print(base64.b64decode(sys.stdin.read().strip())[:2].decode("latin-1"))')" != "ED" ]; then
        rm -f "$tmp"; k2u_fail "$asset: U2 signature is not prehashed"; return 1
    fi
    while IFS= read -r k; do
        [ -n "$k" ] || continue
        if tc="$(minisign -V -P "$k" -m "$file" -x "$tmp" -Q 2>/dev/null)"; then
            if python3 -I -c '
import sys
f = sys.argv[1].split("\t")
files = [x[5:] for x in f if x.startswith("file:")]
vers = [x[8:] for x in f if x.startswith("version:")]
sys.exit(0 if files == [sys.argv[2]] and vers == [sys.argv[3]] else 1)' "$(printf '%s\n' "$tc" | tail -n1)" "$asset" "$version"; then
                ok=0
            else
                k2u_fail "$asset: U2 trusted comment '$tc' does not name file:$asset and version:$version"
            fi
            break
        fi
    done < <(k2u_source_keys all)
    rm -f "$tmp"
    return "$ok"
}

# k2u_verify_u1 <file> <minisig (raw or base64)> <asset>: what an install
# older than 0.46.6 checks on the bridge signature — the source tree's
# LEGACY_UPDATER_KEY_B64 (U1), a prehashed signature (0.46.5 and older daemons refuse
# legacy ones) and a trusted comment with exactly one file:<asset> and no
# version: field (the Tauri plugin would compare one with the manifest).
# Dual-signing is fail closed both ways: a release without a good U1
# signature strands every install still on 0.46.5 or older.
k2u_verify_u1() {
    local file="$1" sigf="$2" asset="$3" pub tc tmp
    pub="$(k2u_source_keys legacy)" || { k2u_fail "no U1 public key in the source tree"; return 1; }
    [ -s "$sigf" ] || { k2u_fail "$asset: no U1 signature ($sigf missing or empty)"; return 1; }
    tmp="$(mktemp "${TMPDIR:-/tmp}/k2u-v1.XXXXXX")" || return 1
    python3 -I - "$sigf" > "$tmp" <<'PY' || { rm -f "$tmp"; k2u_fail "$asset: $sigf is not a minisign signature"; return 1; }
import base64, sys
b = open(sys.argv[1], "rb").read().strip()
if not b.startswith(b"untrusted comment:"):
    b = base64.b64decode(b"".join(b.split()))
if not b.startswith(b"untrusted comment:"):
    sys.exit(1)
sys.stdout.write(b.decode() + "\n")
PY
    if [ "$(sed -n 2p "$tmp" | python3 -I -c 'import base64,sys; print(base64.b64decode(sys.stdin.read().strip())[:2].decode("latin-1"))')" != "ED" ]; then
        rm -f "$tmp"; k2u_fail "$asset: U1 signature is not prehashed"; return 1
    fi
    if ! tc="$(minisign -V -P "$pub" -m "$file" -x "$tmp" -Q 2>/dev/null)"; then
        rm -f "$tmp"; k2u_fail "$asset: the U1 (bridge) signature does not verify with LEGACY_UPDATER_KEY_B64"; return 1
    fi
    rm -f "$tmp"
    python3 -I -c '
import sys
f = sys.argv[1].split("\t")
files = [x[5:] for x in f if x.startswith("file:")]
vers = [x for x in f if x.startswith("version:")]
sys.exit(0 if files == [sys.argv[2]] and not vers else 1)' "$(printf '%s\n' "$tc" | tail -n1)" "$asset" \
        || { k2u_fail "$asset: U1 trusted comment '$tc' does not name exactly file:$asset (and no version:)"; return 1; }
}

k2u_preflight_slot() {
    local slot="$1" version="$2" key svc dir v tmp
    key="$(k2u_key_path "$slot")"; svc="$(k2u_keychain_service "$slot")"
    [ -f "$key" ] || { k2u_fail "$slot secret key missing: $key (one-time setup in scripts/lib/sign-updater.sh)"; return 1; }
    dir="$(dirname "$key")"
    [ "$(k2u_mode "$key")" = "600" ] || { k2u_fail "$key must be mode 600 (chmod 600 '$key')"; return 1; }
    [ "$(k2u_mode "$dir")" = "700" ] || { k2u_fail "$dir must be mode 700 (chmod 700 '$dir')"; return 1; }
    security find-generic-password -s "$svc" >/dev/null 2>&1 \
        || { k2u_fail "no keychain item for service '$svc' (security add-generic-password -a \"\$USER\" -s $svc -w, from z3mbpZ's GUI session)"; return 1; }
    tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2u-pre.XXXXXX")" || return 1
    printf 'K2 updater signing preflight %s\n' "$version" > "$tmp/k2-preflight-self-test"
    if ! k2u_sign "$slot" "$tmp/k2-preflight-self-test" k2-preflight-self-test "$version" "$tmp/self.sig" raw; then
        rm -rf "$tmp"; k2u_fail "$slot self-test signature failed (wrong password in '$svc', or the key is not the one the source tree trusts)"; return 1
    fi
    rm -rf "$tmp"
    k2u_log "preflight ok: $slot key $(k2u_key_id "$(k2u_pubkey "$slot")") signs and verifies"
}

# k2sign backend: none of the stopgap's secrets may still be reachable from
# this user (prd A16): no key file in ~/.k2-updater, no keychain item, no
# TAURI_SIGNING_* line in the release checkout's .env.
k2u_old_secrets_check() {
    local bad="" f s
    for f in "$HOME"/.k2-updater/*.key; do
        [ -e "$f" ] && bad="$bad $f"
    done
    for s in k2-updater-signing-u1 k2-updater-signing-u2; do
        if security find-generic-password -s "$s" >/dev/null 2>&1; then bad="$bad keychain:$s"; fi
    done
    if [ -f "$K2U_SRC_ROOT/.env" ] && grep -Eq '^[[:space:]]*(export[[:space:]]+)?TAURI_SIGNING_PRIVATE_KEY' "$K2U_SRC_ROOT/.env"; then
        bad="$bad $K2U_SRC_ROOT/.env:TAURI_SIGNING_*"
    fi
    [ -z "$bad" ] && return 0
    k2u_fail "update-key secrets are still reachable as $(id -un):$bad. With the signing user they live only in /var/k2sign; remove these (docs/release/updater-key-ceremony.md, \"The signing user\")."
}

k2u_preflight_k2sign() {
    local version="$1" out want1 want2 got1 got2
    k2u_old_secrets_check || return 1
    out="$(k2u_k2sign preflight "$version")" || { k2u_fail "k2sign preflight failed (above)"; return 1; }
    got1="$(printf '%s' "$out" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["u1"])')" || return 1
    got2="$(printf '%s' "$out" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["u2"])')" || return 1
    want1="$(k2u_slot_key_id u1)" && want2="$(k2u_slot_key_id u2)" || return 1
    [ "$got1" = "$want1" ] || { k2u_fail "the signer's pinned U1 is $got1, this tree's is $want1"; return 1; }
    [ "$got2" = "$want2" ] || { k2u_fail "the signer's pinned U2 is $got2, this tree's is $want2 (re-run scripts/k2sign/install.sh from this commit?)"; return 1; }
    k2u_log "preflight ok: the signing user signs with U1 $got1 and U2 $got2, matching this tree"
}

k2u_preflight() {
    local version="${1:-}" v backend
    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?$ ]] || { k2u_fail "k2u_preflight <x.y.z|x.y.z-rc.N>"; return 1; }
    backend="$(k2u_backend)" || return 1
    k2u_env_guard || return 1
    command -v minisign >/dev/null 2>&1 || { k2u_fail "minisign is not installed (brew install minisign)"; return 1; }
    v="$(minisign -v 2>&1 | sed -n 's/^minisign \([0-9][0-9.]*\).*/\1/p' | head -1)"
    python3 -I -c 'import sys; p=[int(x) for x in sys.argv[1].split(".")]; sys.exit(0 if p >= [0,11] else 1)' "${v:-0}" \
        || { k2u_fail "minisign ${v:-?} is too old; 0.11 or newer signs prehashed by default (brew upgrade minisign)"; return 1; }
    [ -n "$(k2u_source_keys all 2>/dev/null)" ] \
        || { k2u_fail "UPDATER_KEYS in crates/k2-release-keys/src/lib.rs is empty: the update-key ceremony (scripts/updater-key-ceremony.sh) has not landed. A release now would ship installs that can never update."; return 1; }
    # Before anything is built: installs on the previous release must trust
    # this Mac's key (k2u_device_primary <version>).
    if [ -n "$(k2u_prev_trust_repo)" ]; then
        k2u_device_primary "$version" >/dev/null || return 1
    fi
    if [ "$backend" = k2sign ]; then
        k2u_preflight_k2sign "$version"
        return
    fi
    k2u_preflight_slot u1 "$version" || return 1
    k2u_preflight_slot u2 "$version" || return 1
}

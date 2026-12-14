#!/usr/bin/env bash
# release-pin-hashes.sh: check-to-sign SHA-256 pinning for scripts/release.sh.
#
# Under deferred Step 8 signing (S1), an hour or more can pass between when an
# artifact finishes verification/notarization and when Step 8 calls k2u_sign.
# Each verified artifact records its SHA-256 at check time into a persisted
# state file (K2_SIGN_PINS_FILE, beside K2_BUILD_RECORD). Right before Step 8's
# first k2u_sign call, k2_release_verify_pinned_before_sign re-hashes every
# signing target on disk and fails closed unsigned on any mismatch or missing
# pin. Resumed runs (K2_RELEASE_RESUME=6|7|7.5|8) load the persisted pins from
# the earlier run and skip signing any file whose existing signature already
# verifies cleanly against the pinned bytes.
#
# Sourced by scripts/release.sh; bash 3.2-safe; sets no shell options.

K2RP_PINS_REL="target/release/bundle/.k2-release-sign-pins.tsv"

# Compute lowercase hex SHA-256 of a file (macOS shasum or Linux sha256sum).
k2_release_pin_sha256_of() {
    local fpath="$1"
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$fpath" | awk '{print $1}'
    else
        sha256sum "$fpath" | awk '{print $1}'
    fi
}

# Validate a 64-character lowercase hex SHA-256 string.
_k2rp_is_sha256() {
    case "$1" in
        *[!0-9a-f]*) return 1 ;;
    esac
    [ "${#1}" -eq 64 ]
}

# Read the version recorded on line 1 of a pin file, or empty if absent/invalid.
_k2rp_file_version() {
    local pin_file="$1" first=""
    [ -f "$pin_file" ] || return 0
    IFS= read -r first < "$pin_file" || true
    case "$first" in
        "# k2-sign-pins v1 version="*)
            printf '%s' "${first#\# k2-sign-pins v1 version=}"
            ;;
    esac
}

# Map a pin kind to its matching K2_BUILD_RECORD field name (if any).
_k2rp_record_field() {
    case "$1" in
        arm_tarball)  printf '%s' "tarball_sha256" ;;
        x64_tarball)  printf '%s' "x64_tarball_sha256" ;;
        arm_daemon)   printf '%s' "mac_daemon_sha256" ;;
        x64_daemon)   printf '%s' "mac_x64_daemon_sha256" ;;
        arm_dmg)      printf '%s' "dmg_stapled_sha256" ;;
        x64_dmg)      printf '%s' "x64_dmg_sha256" ;;
        web_manifest) printf '%s' "web_manifest_sha256" ;;
        *)            return 1 ;;
    esac
}

# Start a fresh pin file for a non-resumed run (clears any stale version/pins).
#   k2_release_pin_reset [pin_file] [version]
k2_release_pin_reset() {
    local pin_file="${1:-${K2_SIGN_PINS_FILE:-}}" ver="${2:-${VERSION:-}}" dir tmp
    [ -n "$pin_file" ] || { echo "FATAL: k2_release_pin_reset: K2_SIGN_PINS_FILE is unset" >&2; return 1; }
    [ -n "$ver" ] || { echo "FATAL: k2_release_pin_reset: VERSION is unset" >&2; return 1; }
    dir="$(dirname "$pin_file")"
    mkdir -p "$dir" || return 1
    tmp="$(mktemp "$dir/.k2-sign-pins.XXXXXX")" || return 1
    printf '# k2-sign-pins v1 version=%s\n' "$ver" > "$tmp" || { rm -f "$tmp"; return 1; }
    mv -f "$tmp" "$pin_file" || { rm -f "$tmp"; return 1; }
}

# Record kind<TAB>sha256<TAB>path atomically at check/verification time.
#   k2_release_pin_sha256 <kind> <path> [expected_sha]
k2_release_pin_sha256() {
    local kind="${1:-}" fpath="${2:-}" expected="${3:-}"
    local pin_file="${K2_SIGN_PINS_FILE:-}" ver="${VERSION:-}"
    local actual dir tmp fver line k s p rec_field

    [ -n "$pin_file" ] || { echo "FATAL: k2_release_pin_sha256: K2_SIGN_PINS_FILE is unset" >&2; return 1; }
    [ -n "$ver" ] || { echo "FATAL: k2_release_pin_sha256: VERSION is unset" >&2; return 1; }
    case "$kind" in
        ""|*[!a-z0-9_]*)
            echo "FATAL: k2_release_pin_sha256: invalid kind '$kind'" >&2
            return 1
            ;;
    esac
    [ -n "$fpath" ] && [ -s "$fpath" ] || {
        echo "FATAL: k2_release_pin_sha256 ($kind): file missing or empty: $fpath" >&2
        return 1
    }
    actual="$(k2_release_pin_sha256_of "$fpath")" || return 1
    _k2rp_is_sha256 "$actual" || {
        echo "FATAL: k2_release_pin_sha256 ($kind): bad sha256 '$actual' for $fpath" >&2
        return 1
    }
    if [ -n "$expected" ]; then
        _k2rp_is_sha256 "$expected" || {
            echo "FATAL: k2_release_pin_sha256 ($kind): bad expected sha256 '$expected'" >&2
            return 1
        }
        if [ "$actual" != "$expected" ]; then
            echo "FATAL: k2_release_pin_sha256 ($kind): $fpath changed during check (expected $expected, actual $actual)" >&2
            return 1
        fi
    fi

    dir="$(dirname "$pin_file")"
    mkdir -p "$dir" || return 1
    tmp="$(mktemp "$dir/.k2-sign-pins.XXXXXX")" || return 1
    printf '# k2-sign-pins v1 version=%s\n' "$ver" > "$tmp" || { rm -f "$tmp"; return 1; }

    fver="$(_k2rp_file_version "$pin_file")"
    if [ -f "$pin_file" ] && [ "$fver" = "$ver" ]; then
        while IFS=$'\t' read -r k s p; do
            case "$k" in
                ""|"#"*) continue ;;
            esac
            [ "$k" = "$kind" ] && continue
            printf '%s\t%s\t%s\n' "$k" "$s" "$p" >> "$tmp" || { rm -f "$tmp"; return 1; }
        done < "$pin_file"
    fi
    printf '%s\t%s\t%s\n' "$kind" "$actual" "$fpath" >> "$tmp" || { rm -f "$tmp"; return 1; }
    mv -f "$tmp" "$pin_file" || { rm -f "$tmp"; return 1; }

    if [ -n "${K2_BUILD_RECORD:-}" ] && [ -f "$K2_BUILD_RECORD" ] \
        && declare -F k2_resume_record_artifact >/dev/null 2>&1; then
        if rec_field="$(_k2rp_record_field "$kind")"; then
            k2_resume_record_artifact "$K2_BUILD_RECORD" "$rec_field" "$fpath" || return 1
        fi
    fi
}

# Print the pinned SHA-256 for <kind> (matching VERSION), or return 1 if absent.
#   k2_release_pin_get <kind>
k2_release_pin_get() {
    local want="${1:-}" pin_file="${K2_SIGN_PINS_FILE:-}" ver="${VERSION:-}"
    local fver k s p found=""
    [ -n "$want" ] && [ -n "$pin_file" ] && [ -n "$ver" ] && [ -f "$pin_file" ] || return 1
    fver="$(_k2rp_file_version "$pin_file")"
    [ "$fver" = "$ver" ] || return 1
    while IFS=$'\t' read -r k s p; do
        case "$k" in
            ""|"#"*) continue ;;
        esac
        if [ "$k" = "$want" ]; then
            found="$s"
        fi
    done < "$pin_file"
    _k2rp_is_sha256 "$found" || return 1
    printf '%s' "$found"
}

# Return 0 if a valid pin for <kind> exists for the current VERSION.
#   k2_release_pin_has <kind>
k2_release_pin_has() {
    k2_release_pin_get "$1" >/dev/null 2>&1
}

# Verify every signing target against its persisted check-time SHA-256 pin
# right before Step 8's first signature call. Fails closed on ANY missing pin,
# version mismatch, missing file, or SHA-256 difference.
#   k2_release_verify_pinned_before_sign <kind1> <path1> [<kind2> <path2> ...]
k2_release_verify_pinned_before_sign() {
    local pin_file="${K2_SIGN_PINS_FILE:-}" ver="${VERSION:-}"
    local fver kind fpath expected actual count=0 bad=0

    [ -n "$pin_file" ] || { echo "FATAL: check-to-sign pin verification: K2_SIGN_PINS_FILE is unset (stopping unsigned)" >&2; return 1; }
    [ -n "$ver" ] || { echo "FATAL: check-to-sign pin verification: VERSION is unset (stopping unsigned)" >&2; return 1; }
    if [ "$#" -lt 2 ] || [ $(( $# % 2 )) -ne 0 ]; then
        echo "FATAL: k2_release_verify_pinned_before_sign requires one or more <kind> <path> pairs (got $# args)" >&2
        return 1
    fi
    if [ ! -f "$pin_file" ]; then
        echo "FATAL: check-to-sign SHA-256 pin file missing at $pin_file; refusing to sign any artifact for v${ver}" >&2
        return 1
    fi
    fver="$(_k2rp_file_version "$pin_file")"
    if [ "$fver" != "$ver" ]; then
        echo "FATAL: check-to-sign SHA-256 pin file at $pin_file is for version '${fver:-unknown}', expected '${ver}'; refusing to sign any artifact" >&2
        return 1
    fi

    while [ "$#" -ge 2 ]; do
        kind="$1"
        fpath="$2"
        shift 2
        count=$((count + 1))

        expected="$(k2_release_pin_get "$kind" 2>/dev/null || true)"
        if ! _k2rp_is_sha256 "$expected"; then
            echo "FATAL: missing check-time SHA-256 pin for ${kind} (${fpath}); refusing to sign unsigned/unpinned file" >&2
            bad=$((bad + 1))
            continue
        fi
        if [ ! -s "$fpath" ]; then
            echo "FATAL: artifact ${kind} missing or empty on disk (${fpath}; expected sha256 ${expected})" >&2
            bad=$((bad + 1))
            continue
        fi
        actual="$(k2_release_pin_sha256_of "$fpath")" || {
            echo "FATAL: could not hash ${kind} (${fpath})" >&2
            bad=$((bad + 1))
            continue
        }
        if [ "$actual" != "$expected" ]; then
            echo "FATAL: check-to-sign SHA-256 mismatch for ${kind} (${fpath}): checked=${expected}, on-disk=${actual}" >&2
            bad=$((bad + 1))
        fi
    done

    if [ "$bad" -ne 0 ]; then
        echo "FATAL: ${bad} of ${count} release artifact(s) failed check-to-sign SHA-256 verification before Step 8; stopping unsigned (0 signatures created)." >&2
        return 1
    fi
    echo "  ✓ Check-to-sign SHA-256 pins verified for ${count} artifact(s) before signing."
    return 0
}

# Check whether an existing signature file on disk already cryptographically
# verifies against the verified artifact (used on resume so Step 8 never signs
# the same file twice). Always returns 1 during --dry-run so k2dry_evidence_check
# still exercises every signing target.
#   k2_release_sig_valid <u1|u2> <file> <sig_file> <asset> <version>
k2_release_sig_valid() {
    local slot="$1" fpath="$2" sigf="$3" asset="$4" ver="$5" tcf="$4"
    if declare -F k2dry_on >/dev/null 2>&1 && k2dry_on; then
        return 1
    fi
    [ -s "$fpath" ] && [ -s "$sigf" ] || return 1
    case "$asset" in
        web-bundle-manifest-k2.json|web-bundle-manifest-k5.json|web-bundle-manifest-k5-preview.json)
            tcf="manifest.json"
            ;;
    esac
    case "$slot" in
        u1)
            k2u_verify_u1 "$fpath" "$sigf" "$tcf" >/dev/null 2>&1 || return 1
            ;;
        u2)
            k2u_verify_u2 "$fpath" "$sigf" "$tcf" "$ver" >/dev/null 2>&1 || return 1
            ;;
        *)
            return 1
            ;;
    esac
    echo "  Reusing verified ${slot} signature for ${asset} (${sigf}); skipping duplicate sign."
    return 0
}

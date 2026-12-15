# shellcheck shell=bash
# release-preflight.sh - fast pre-approval checks for scripts/release.sh.
# Sourced by release.sh; bash 3.2-safe; sets no shell options.
#
#   k2_release_check_free_space <root_dir> [min_gb]
#   k2_release_check_extra_space <root_dir> <dir> <extra_gb> <what>
#
# Checks available disk space on the filesystem holding <root_dir> (and on
# CARGO_TARGET_DIR when set to a different mount) using `df -Pk`.
# Default minimum: K2_RELEASE_MIN_FREE_GB (45 GB).
# Never deletes anything: when free space is below the minimum, stops non-zero
# and lists the largest rebuildable folders inside target/ so the operator can
# clean them by hand.
#
# Test seams (for offline packaging tests):
#   K2_RELEASE_FREE_KB_OVERRIDE         override available KiB for <root_dir>
#   K2_RELEASE_TARGET_FREE_KB_OVERRIDE  override available KiB for CARGO_TARGET_DIR
#   K2_RELEASE_EXTRA_FREE_KB_OVERRIDE   override available KiB for <dir> (extra)

_k2rp_fmt_kb() {
    awk -v kb="$1" 'BEGIN {
        if (kb >= 1048576) {
            printf "%.1f GB", kb / 1048576.0
        } else if (kb >= 1024) {
            printf "%.1f MB", kb / 1024.0
        } else {
            printf "%d KB", kb
        }
    }'
}

# Print "<avail_kb>\t<mount_point>" for the filesystem holding <dir>
# (walks up to the nearest existing parent when <dir> does not exist yet).
_k2rp_df_info() {
    local probe="$1" parent
    while [ -n "$probe" ] && [ ! -e "$probe" ]; do
        parent="$(dirname "$probe")"
        [ "$parent" != "$probe" ] || break
        probe="$parent"
    done
    [ -e "$probe" ] || return 1
    df -Pk "$probe" | awk 'NR==2 {
        avail = $4
        $1 = $2 = $3 = $4 = $5 = ""
        sub(/^[[:space:]]+/, "")
        print avail "\t" $0
    }'
}

# List candidate rebuildable folders under a cargo target directory.
_k2rp_target_candidates() {
    local tdir="$1" sub d base matched
    [ -d "$tdir" ] || return 0
    for sub in debug/incremental debug release tauri k5-cli compute-dist; do
        [ -d "$tdir/$sub" ] && printf '%s\n' "$tdir/$sub"
    done
    for d in "$tdir"/*; do
        [ -d "$d" ] || continue
        base="$(basename "$d")"
        case "$base" in
            debug|release|tauri|k5-cli|compute-dist|.*|CACHEDIR.TAG) continue ;;
        esac
        matched=0
        for sub in debug/incremental debug release; do
            if [ -d "$d/$sub" ]; then
                printf '%s\n' "$d/$sub"
                matched=1
            fi
        done
        if [ "$matched" = 0 ]; then
            printf '%s\n' "$d"
        fi
    done
}

# Measure candidate folders and emit "<kb>\t<depth>\t<display_path>".
# Kept as a separate function (not inline inside $(...)) for Bash 3.2 safety
# with `case` patterns.
_k2rp_measure_target_dirs() {
    local root_dir="$1" td cand kb disp depth
    shift
    for td in "$@"; do
        _k2rp_target_candidates "$td"
    done | awk '!seen[$0]++' | while IFS= read -r cand; do
        [ -d "$cand" ] || continue
        kb="$(du -sk "$cand" 2>/dev/null | awk '{print $1}')"
        case "$kb" in ''|*[!0-9]*) continue ;; esac
        disp="$cand"
        case "$cand" in
            "$root_dir"/*) disp="${cand#"$root_dir"/}" ;;
        esac
        depth="$(printf '%s' "$disp" | awk -F/ '{print NF}')"
        printf '%s\t%s\t%s\n' "$kb" "$depth" "$disp"
    done
}

# Print the largest rebuildable folders inside target/ (read-only: never deletes).
_k2rp_report_target_folders() {
    local root_dir="$1"
    local -a tdirs=()
    local kb depth disp lines="" tab
    tab="$(printf '\t')"

    [ -d "$root_dir/target" ] && tdirs+=("$root_dir/target")
    if [ -n "${CARGO_TARGET_DIR:-}" ] && [ -d "$CARGO_TARGET_DIR" ]; then
        local norm_root_t="" norm_ctd=""
        [ -d "$root_dir/target" ] && norm_root_t="$(cd "$root_dir/target" && pwd -P)"
        norm_ctd="$(cd "$CARGO_TARGET_DIR" && pwd -P)"
        if [ "$norm_ctd" != "$norm_root_t" ]; then
            tdirs+=("$CARGO_TARGET_DIR")
        fi
    fi

    if [ "${#tdirs[@]}" -eq 0 ]; then
        echo "  (no target/ folder found under $root_dir)" >&2
        return 0
    fi

    lines="$(_k2rp_measure_target_dirs "$root_dir" "${tdirs[@]}" | sort -t "$tab" -k1,1nr -k2,2nr -k3,3 | head -n 10)"

    if [ -z "$lines" ]; then
        echo "  (no rebuildable subfolders found inside target/)" >&2
        return 0
    fi

    echo "  Largest rebuildable folders in target/ (nothing was deleted):" >&2
    while IFS="$tab" read -r kb depth disp; do
        [ -n "$kb" ] || continue
        printf '    %9s  %s\n' "$(_k2rp_fmt_kb "$kb")" "$disp" >&2
    done <<< "$lines"
}

k2_release_check_free_space() {
    local root_dir="${1:?k2_release_check_free_space <root_dir> [min_gb]}"
    local min_gb="${2:-${K2_RELEASE_MIN_FREE_GB:-45}}"
    local min_kb info root_avail root_mount t_info t_avail="" t_mount="" check_target=0
    local failed=0

    case "$min_gb" in
        ''|*[!0-9]*)
            echo "FATAL: K2_RELEASE_MIN_FREE_GB must be a whole number of GB (got '$min_gb')." >&2
            return 1 ;;
    esac
    min_kb=$((min_gb * 1024 * 1024))

    if ! info="$(_k2rp_df_info "$root_dir")"; then
        echo "FATAL: could not read free disk space for $root_dir (df -Pk failed)." >&2
        return 1
    fi
    IFS="$(printf '\t')" read -r root_avail root_mount <<< "$info"
    if [ -n "${K2_RELEASE_FREE_KB_OVERRIDE:-}" ]; then
        case "$K2_RELEASE_FREE_KB_OVERRIDE" in
            *[!0-9]*)
                echo "FATAL: K2_RELEASE_FREE_KB_OVERRIDE must be a whole number of KiB (got '$K2_RELEASE_FREE_KB_OVERRIDE')." >&2
                return 1 ;;
        esac
        root_avail="$K2_RELEASE_FREE_KB_OVERRIDE"
    fi
    case "$root_avail" in
        ''|*[!0-9]*)
            echo "FATAL: could not parse available disk space from df -Pk for $root_dir (got '$root_avail')." >&2
            return 1 ;;
    esac

    if [ -n "${CARGO_TARGET_DIR:-}" ]; then
        if ! t_info="$(_k2rp_df_info "$CARGO_TARGET_DIR")"; then
            echo "FATAL: could not read free disk space for CARGO_TARGET_DIR=$CARGO_TARGET_DIR (df -Pk failed)." >&2
            return 1
        fi
        IFS="$(printf '\t')" read -r t_avail t_mount <<< "$t_info"
        if [ -n "${K2_RELEASE_TARGET_FREE_KB_OVERRIDE:-}" ]; then
            case "$K2_RELEASE_TARGET_FREE_KB_OVERRIDE" in
                *[!0-9]*)
                    echo "FATAL: K2_RELEASE_TARGET_FREE_KB_OVERRIDE must be a whole number of KiB (got '$K2_RELEASE_TARGET_FREE_KB_OVERRIDE')." >&2
                    return 1 ;;
            esac
            t_avail="$K2_RELEASE_TARGET_FREE_KB_OVERRIDE"
        fi
        case "$t_avail" in
            ''|*[!0-9]*)
                echo "FATAL: could not parse available disk space from df -Pk for CARGO_TARGET_DIR=$CARGO_TARGET_DIR (got '$t_avail')." >&2
                return 1 ;;
        esac
        if [ "$t_mount" != "$root_mount" ]; then
            check_target=1
        fi
    fi

    if [ "$root_avail" -lt "$min_kb" ]; then
        echo "FATAL: not enough free disk space on $root_mount ($root_dir): $(_k2rp_fmt_kb "$root_avail") available, need at least ${min_gb} GB." >&2
        failed=1
    fi
    if [ "$check_target" = 1 ] && [ "$t_avail" -lt "$min_kb" ]; then
        echo "FATAL: not enough free disk space on $t_mount (CARGO_TARGET_DIR=$CARGO_TARGET_DIR): $(_k2rp_fmt_kb "$t_avail") available, need at least ${min_gb} GB." >&2
        failed=1
    fi

    if [ "$failed" = 1 ]; then
        _k2rp_report_target_folders "$root_dir"
        echo "  Free disk space by hand (for example: rm -rf target/debug/incremental) and re-run release.sh." >&2
        echo "  Nothing was deleted." >&2
        return 1
    fi

    if [ "$check_target" = 1 ]; then
        echo "  Disk free space OK: $(_k2rp_fmt_kb "$root_avail") on $root_mount, $(_k2rp_fmt_kb "$t_avail") on $t_mount (minimum ${min_gb} GB)."
    else
        echo "  Disk free space OK: $(_k2rp_fmt_kb "$root_avail") available on $root_mount (minimum ${min_gb} GB)."
    fi
    return 0
}

# k2_release_check_extra_space <root_dir> <dir> <extra_gb> <what>: room for
# <what> (<extra_gb> more) in <dir>, beside the release's own minimum
# (K2_RELEASE_MIN_FREE_GB): on <root_dir>'s mount it needs min + extra; on
# another mount, extra there. Never deletes anything (0.47.6: the macOS
# check's own target dir, cold, before its first run).
k2_release_check_extra_space() {
    local root_dir="$1" dir="$2" extra_gb="$3" what="$4"
    local min_gb="${K2_RELEASE_MIN_FREE_GB:-45}" info r_avail r_mount d_avail d_mount need_kb
    case "$extra_gb$min_gb" in ''|*[!0-9]*) echo "FATAL: k2_release_check_extra_space: GB must be whole numbers" >&2; return 1 ;; esac
    info="$(_k2rp_df_info "$root_dir")" || { echo "FATAL: could not read free disk space for $root_dir (df -Pk failed)." >&2; return 1; }
    IFS="$(printf '\t')" read -r r_avail r_mount <<< "$info"
    [ -z "${K2_RELEASE_FREE_KB_OVERRIDE:-}" ] || r_avail="$K2_RELEASE_FREE_KB_OVERRIDE"
    info="$(_k2rp_df_info "$dir")" || { echo "FATAL: could not read free disk space for $dir (df -Pk failed)." >&2; return 1; }
    IFS="$(printf '\t')" read -r d_avail d_mount <<< "$info"
    if [ "$d_mount" = "$r_mount" ]; then
        d_avail="$r_avail"
        need_kb=$(( (min_gb + extra_gb) * 1024 * 1024 ))
    else
        need_kb=$(( extra_gb * 1024 * 1024 ))
    fi
    [ -z "${K2_RELEASE_EXTRA_FREE_KB_OVERRIDE:-}" ] || d_avail="$K2_RELEASE_EXTRA_FREE_KB_OVERRIDE"
    case "$d_avail" in ''|*[!0-9]*) echo "FATAL: could not parse available disk space for $dir (got '$d_avail')." >&2; return 1 ;; esac
    if [ "$d_avail" -lt "$need_kb" ]; then
        echo "FATAL: not enough free disk space on $d_mount for $what ($dir): $(_k2rp_fmt_kb "$d_avail") available, need $(_k2rp_fmt_kb "$need_kb")." >&2
        echo "  Free disk space by hand, or set K2_RELEASE_MAC_CHECK_BG=0 (the check then runs in this checkout's target/). Nothing was deleted." >&2
        return 1
    fi
    echo "  Disk free space OK for $what: $(_k2rp_fmt_kb "$d_avail") on $d_mount (need $(_k2rp_fmt_kb "$need_kb"))."
}

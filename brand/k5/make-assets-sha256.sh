#!/usr/bin/env bash
# Writes ASSETS.sha256: one line per file of this brand folder,
# '<sha256>  <relative path>', sorted by path (byte order). Every file is
# listed except README.md, this script and ASSETS.sha256 itself.
#
#   bash make-assets-sha256.sh           write the list
#   bash make-assets-sha256.sh --check   check it: every hash, and that the
#                                        folder holds no file the list leaves out
#
# A hidden file (.DS_Store and the like) stops it: the folder holds no strays.
set -euo pipefail
cd "$(dirname "$0")"
export LC_ALL=C

if command -v sha256sum >/dev/null 2>&1; then
    hash() { sha256sum -- "$@"; }
    check() { sha256sum --quiet -c ASSETS.sha256; }
else
    hash() { shasum -a 256 -- "$@"; }
    check() { shasum -a 256 --quiet -c ASSETS.sha256; }
fi

hidden="$(find . -name '.*' ! -name '.' -print)"
if [ -n "$hidden" ]; then
    printf 'make-assets-sha256: hidden files in the brand folder, remove them:\n%s\n' "$hidden" >&2
    exit 1
fi

listed() {
    find . -type f ! -path ./README.md ! -path ./make-assets-sha256.sh ! -path ./ASSETS.sha256 \
        | sed 's#^\./##' | sort
}

case "${1:-}" in
    "")
        tmp="$(mktemp)"
        listed | while IFS= read -r f; do hash "$f"; done > "$tmp"
        mv "$tmp" ASSETS.sha256
        chmod 644 ASSETS.sha256
        echo "ASSETS.sha256: $(wc -l < ASSETS.sha256 | tr -d ' ') files"
        ;;
    --check)
        check
        if ! diff <(listed) <(sed 's/^[0-9a-f]\{64\}  //' ASSETS.sha256); then
            echo "make-assets-sha256: the folder's files and the list's paths differ (above)" >&2
            exit 1
        fi
        echo "ASSETS.sha256: ok, $(wc -l < ASSETS.sha256 | tr -d ' ') files"
        ;;
    *)
        echo "usage: bash make-assets-sha256.sh [--check]" >&2
        exit 2
        ;;
esac

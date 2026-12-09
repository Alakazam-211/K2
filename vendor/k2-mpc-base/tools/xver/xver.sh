#!/bin/sh
# The client's cross-version rows (client/WIRE.md, Wire versions; client/test/xver.test.ts): this
# kit's JS client against a reference live host (tools/xver/host) built on an older kit's real
# session, from that kit's tag: v0.20.0 (wire 3) end to end, v0.14.0 (wire 2) refused cleanly
# when the client asks for wire 3, and this tree's own kit as the control.
#
#   tools/xver/xver.sh layout <dir>   no cargo: <dir>/v0.20.0.tar.gz and <dir>/v0.14.0.tar.gz,
#                                     each tag's `git archive` (the tags' commits are release
#                                     cuts, not in main's history, so they travel as archives)
#   tools/xver/xver.sh node <dir>     on a node with Rust and Node (`--needs rust@stable,node@22`),
#                                     from the repo root: lays each kit out beside a copy of the
#                                     host (<dir>/<name>/kit, <dir>/<name>/host; `main` is this
#                                     tree's HEAD), builds the three hosts (`wire2` for v0.14.0),
#                                     then runs the rows with XVER_HOST_V020, XVER_HOST_V014 and
#                                     XVER_HOST_MAIN. XVER_PLANT, when set, is passed on (a plant
#                                     run: the named rows must fail). It prints `XVER OK`.
#
# With a compute runner that ships the checkout, lay out inside it (an untracked dir) and send
# it with the job:
#   tools/xver/xver.sh layout xver-run
#   k2 compute run --repo <repo> --dirty --needs rust@stable,node@22 --cpus 4 --mem 8G \
#     -- sh tools/xver/xver.sh node xver-run
set -eu
MODE=${1:?layout <dir> | node <dir>}
OUT=${2:?dir}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
case $MODE in
  layout)
    rm -rf "$OUT"; mkdir -p "$OUT"
    for tag in v0.20.0 v0.14.0; do
      git -C "$ROOT" archive --format=tar.gz "$tag" > "$OUT/$tag.tar.gz"
    done
    echo "laid out: $OUT (v0.20.0, v0.14.0)"
    ;;
  node)
    OUT=$(cd "$OUT" && pwd)
    # lay_out NAME: <dir>/NAME/kit (its kit, the workspace cut to crates/base) and
    # <dir>/NAME/host (this tree's host, with that kit's lock to resolve from)
    lay_out() {
      rm -rf "$OUT/$1"; mkdir -p "$OUT/$1/kit" "$OUT/$1/host"
      if [ "$1" = main ]; then
        git -C "$ROOT" archive HEAD | tar -x -C "$OUT/$1/kit"
      else
        tar -xzf "$OUT/$1.tar.gz" -C "$OUT/$1/kit"
      fi
      sed -i.bak 's|^members = .*|members = ["crates/base"]|' "$OUT/$1/kit/Cargo.toml"
      rm "$OUT/$1/kit/Cargo.toml.bak"
      cp -R "$ROOT/tools/xver/host/." "$OUT/$1/host/"
      cp "$OUT/$1/kit/Cargo.lock" "$OUT/$1/host/Cargo.lock"
    }
    build() { # build NAME [FEATURES]: the host's binary path on stdout (a target dir per kit)
      t=${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/xver-$1}; t=${t:-$OUT/$1/host/target}
      (cd "$OUT/$1/host" && cargo build -q --release --target-dir "$t" ${2:+--features "$2"} >&2)
      [ -x "$t/release/xver-host" ] || { echo "xver.sh: no host binary for $1 at $t" >&2; exit 1; }
      echo "$t/release/xver-host"
    }
    for n in v0.20.0 v0.14.0 main; do lay_out "$n"; done
    echo "== hosts"
    XVER_HOST_V020=$(build v0.20.0)
    XVER_HOST_V014=$(build v0.14.0 wire2)
    XVER_HOST_MAIN=$(build main)
    for h in "$XVER_HOST_V020" "$XVER_HOST_V014" "$XVER_HOST_MAIN"; do
      echo "host $(echo '{"ctl":"quit"}' | "$h" | head -1): $h"
    done
    export XVER_HOST_V020 XVER_HOST_V014 XVER_HOST_MAIN
    echo "== the rows${XVER_PLANT:+ (plant: $XVER_PLANT)}"
    rc=0
    (cd "$ROOT/client" && npm ci --no-audit --no-fund >/dev/null && XVER=1 npx vitest run test/xver.test.ts) || rc=$?
    [ "$rc" = 0 ] || { echo "xver.sh: the rows failed (exit $rc)"; exit "$rc"; }
    echo "XVER OK"
    ;;
  *) echo "usage: xver.sh layout <dir> | node <dir>" >&2; exit 2 ;;
esac

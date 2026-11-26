#!/bin/sh
# A stand-in for Quint and for Java running Apalache, for the Quint tools' pins (the lint and the
# export check): in record mode it runs the real command and keeps what it printed and wrote; in
# replay mode it gives back what was kept, with no Quint, Node, Java or network.
#
#   REPLAY_MODE=record REPLAY_REAL_QUINT=quint REPLAY_REAL_JAVA=java REPLAY_DIR=DIR sh replay.sh quint ARGS...
#   REPLAY_MODE=replay REPLAY_DIR=DIR sh replay.sh java ARGS...
#
# The tools call it through QUINT="sh replay.sh quint" and JAVA="sh replay.sh java".
#
# A recording's key is the tool and its arguments, with: the argument after -jar as @JAR@; the
# file an --out=, --output= or --source-map= writes by its name only; an argument that names an
# existing file by its name and the sha256 of its contents; then the contents of every .qnt in
# the current folder (what a parse reads through imports). The parent of the current folder is
# @W@ in the key, in every file read for it and in everything kept; replay puts its own back. Kept: the
# exit code, stdout, stderr and every written file, gzipped. Replay with no recording exits 3.
# POSIX sh; sha256sum or shasum; gzip.
set -u
TOOL=${1:?usage: replay.sh quint|java ARGS...}
shift
STORE_ROOT=${REPLAY_DIR:?REPLAY_DIR}
W=$(cd .. && pwd)
esc_re() { printf '%s' "$1" | sed 's#[][\.*^$|/]#\\&#g'; }
esc_rep() { printf '%s' "$1" | sed 's#[\&|/]#\\&#g'; }
W_RE=$(esc_re "$W")
W_REP=$(esc_rep "$W")
to_w() { sed "s/$W_RE/@W@/g"; }
from_w() { sed "s/@W@/$W_REP/g"; }
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -c1-64; }
fsha() { to_w < "$1" | sha; }

KEYTXT=$(mktemp)
OUTS=$(mktemp)
trap 'rm -f "$KEYTXT" "$OUTS"' EXIT
echo "tool $TOOL" >> "$KEYTXT"
jar_next=0
for a in "$@"; do
  if [ $jar_next = 1 ]; then echo "arg @JAR@" >> "$KEYTXT"; jar_next=0; continue; fi
  case $a in
    -jar) jar_next=1; echo "arg -jar" >> "$KEYTXT" ;;
    --out=*|--output=*|--source-map=*)
      opt=${a%%=*}; path=${a#*=}
      echo "arg $opt=$(basename "$path")" >> "$KEYTXT"
      echo "$opt $path" >> "$OUTS" ;;
    --*=*)
      opt=${a%%=*}; v=${a#*=}
      if [ -f "$v" ]; then echo "arg $opt=$(basename "$v"):$(fsha "$v")" >> "$KEYTXT"; else echo "arg $a" >> "$KEYTXT"; fi ;;
    *)
      if [ -f "$a" ]; then echo "arg $(basename "$a"):$(fsha "$a")" >> "$KEYTXT"; else echo "arg $a" >> "$KEYTXT"; fi ;;
  esac
done
for f in ./*.qnt; do
  [ -f "$f" ] && echo "qnt $(basename "$f"):$(fsha "$f")" >> "$KEYTXT"
done
KEY=$(to_w < "$KEYTXT" | sha | cut -c1-32)
STORE=$STORE_ROOT/$KEY
# the stored name of an option's file
oname() { echo "out$1" | tr -d '-'; }

case ${REPLAY_MODE:-replay} in
  record)
    case $TOOL in
      quint) REAL=${REPLAY_REAL_QUINT:-} ;;
      java) REAL=${REPLAY_REAL_JAVA:-} ;;
      *) REAL="" ;;
    esac
    [ -n "$REAL" ] || { echo "replay.sh: record needs REPLAY_REAL_QUINT or REPLAY_REAL_JAVA for $TOOL" >&2; exit 2; }
    mkdir -p "$STORE"
    set +e
    $REAL "$@" > "$STORE/stdout.raw" 2> "$STORE/stderr.raw"
    rc=$?
    set -e
    cat "$STORE/stdout.raw"
    cat "$STORE/stderr.raw" >&2
    for s in stdout stderr; do to_w < "$STORE/$s.raw" | gzip -n -9 > "$STORE/$s.gz"; rm -f "$STORE/$s.raw"; done
    while read -r opt path; do
      [ -f "$path" ] && to_w < "$path" | gzip -n -9 > "$STORE/$(oname "$opt").gz"
    done < "$OUTS"
    echo "$rc" > "$STORE/rc"
    to_w < "$KEYTXT" > "$STORE/key.txt"
    exit $rc
    ;;
  replay)
    [ -f "$STORE/rc" ] || { echo "replay.sh: no recording for $TOOL $* (key $KEY)" >&2; exit 3; }
    while read -r opt path; do
      f=$STORE/$(oname "$opt").gz
      [ -f "$f" ] && gzip -dc "$f" | from_w > "$path"
    done < "$OUTS"
    gzip -dc "$STORE/stdout.gz" | from_w
    gzip -dc "$STORE/stderr.gz" | from_w >&2
    exit "$(cat "$STORE/rc")"
    ;;
  *) echo "replay.sh: REPLAY_MODE is record or replay" >&2; exit 2 ;;
esac

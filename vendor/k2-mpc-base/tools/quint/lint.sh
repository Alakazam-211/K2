#!/bin/sh
# lint.sh: guard against Quint -> TLA+ export bugs (see the export-issue notes in the engine
# repository), with the kit's tools binary (`mpc-tools quint`; tools/README.md, "The Quint
# export guard").
#
#   lint.sh FILE.qnt [FILE.qnt ...]
#       The source lint (`mpc-tools quint lint`; Quint's parser, no Java): fails on every
#       expression the TLA+ printer would emit as a hoisted `LET ... IN` (an inline foldl /
#       select / fold / range, or a user operator called with a lambda) in the right operand
#       of an infix operator with more formula after it.
#
#   lint.sh --export [OPTIONS] FILE.qnt MODULE [MODULE ...]
#       The exact export check (`mpc-tools quint export-check`): compiles MODULE (an instance
#       module with every constant bound) to TLA+, reads it back through Apalache's parser and
#       compares every definition with the Quint IR; every nullary action is exported as a step
#       and every nullary boolean val/def as an invariant. OPTIONS: --keep DIR, --invariants
#       a,b, --steps s1,s2, --roots, --init NAME, --apalache-jar J, --quiet.
#
# Exit status: 0 clean, 1 findings, 2 tool error. Environment: QUINT (default "quint"), JAVA,
# APALACHE_JAR; the tools binary as tools/mpc-tools.sh finds or builds it.
set -e
here=$(cd "$(dirname "$0")" && pwd)
if [ "${1:-}" = "--export" ]; then
  shift
  exec sh "$here/../mpc-tools.sh" quint export-check "$@"
fi
[ $# -gt 0 ] || { sed -n '2,20p' "$0" >&2; exit 2; }
exec sh "$here/../mpc-tools.sh" quint lint "$@"

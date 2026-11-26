#!/bin/sh
# tool.sh NAME ARGS...: a stand-in for a GNU text tool (cat, head, tail, wc, grep, sed, diff,
# patch), for gnu-parity's pin: shell builtins only, the same bytes on every machine. It prints
# its name and arguments, then each argument that names a file with its lines, then stdin's
# lines; `sed -i`/`--in-place` and `patch` append a line to the last argument's file; an
# argument EXIT=N sets the exit code.
n=$1; shift
code=0
printf '%s' "$n"
for a in "$@"; do printf ' [%s]' "$a"; case $a in EXIT=*) code=${a#EXIT=} ;; esac; done
printf '\n'
for a in "$@"; do
  if [ -f "$a" ]; then
    printf '%s:\n' "$a"
    while IFS= read -r l || [ -n "$l" ]; do printf '| %s\n' "$l"; done < "$a"
  fi
done
while IFS= read -r l || [ -n "$l" ]; do printf '< %s\n' "$l"; done
edit=0
case $n in
  patch) edit=1 ;;
  sed) for a in "$@"; do case $a in -i|--in-place*) edit=1 ;; esac; done ;;
esac
if [ $edit = 1 ]; then
  last=""
  for a in "$@"; do last=$a; done
  [ -f "$last" ] && printf 'edited by %s\n' "$n" >> "$last"
fi
exit "$code"

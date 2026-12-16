#!/usr/bin/env bash
# Tests for scripts/garden/zone-gate.py, against a small throwaway tree,
# then the real tree.
# Run: bash tests/garden/zone-gate.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
GATE="$HERE/scripts/garden/zone-gate.py"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
pass=0

# run <want exit> <want text> <args...>: the exit code and the text must both match.
run() {
    local want="$1" text="$2" out code; shift 2
    set +e; out="$(python3 "$GATE" --root "$T" --ceilings "$T/c.txt" "$@" 2>&1)"; code=$?; set -e
    if [ "$code" != "$want" ]; then echo "FAIL: exit $code, wanted $want: $out" >&2; exit 1; fi
    case "$out" in *"$text"*) ;; *) echo "FAIL: output lacks '$text': $out" >&2; exit 1 ;; esac
    pass=$((pass + 1))
}
# lacks <text> <args...>: the output must not have the text.
lacks() {
    local text="$1" out; shift
    out="$(python3 "$GATE" --root "$T" --ceilings "$T/c.txt" "$@" 2>&1 || true)"
    case "$out" in *"$text"*) echo "FAIL: output has '$text': $out" >&2; exit 1 ;; esac
    pass=$((pass + 1))
}

mkdir -p "$T/crates/a/src" "$T/crates/a/tests" "$T/crates/k2-client/src" "$T/src-tauri/src" "$T/crates/a/target"
printf '# a comment\n\n2 crates/a/src/old.rs\n' > "$T/c.txt"
cat > "$T/crates/a/src/old.rs" <<'RS'
// k2.dev in a comment is not counted
/// nor in a doc comment: acme.k2.dev
fn a() -> bool { host.ends_with(".k2.dev") }
fn b() -> String { format!("{l}.k2.dev") } // a note about k2.dev
fn c() {}
#[cfg(test)]
mod tests {
    fn t() { assert_eq!(x, "acme.k2.dev"); }
}
RS
printf 'pub const ZONE: &str = "k2.dev";\n' > "$T/crates/k2-client/src/hosts.rs"
printf 'fn t() { let h = "a.k2.dev"; }\n' > "$T/crates/a/tests/it.rs"
printf 'fn t() { let h = "a.k2.dev"; }\n' > "$T/crates/a/src/old_tests.rs"
printf 'fn t() { let h = "a.k2.dev"; }\n' > "$T/crates/a/target/built.rs"
printf 'fn clean() {}\n' > "$T/src-tauri/src/main.rs"

# Two code lines at a ceiling of two pass. Comments, the test module, test
# files, build output and the hosts module are not counted.
run 0 "zone-gate: ok (2 lines in 1 files still spell out k2.dev)."
run 0 "crates/a/src/old.rs:3: fn a()" --list
run 0 "crates/a/src/old.rs:4: fn b()" --list
lacks "old.rs:1" --list
lacks "old.rs:2" --list
lacks "old.rs:8" --list
lacks "hosts.rs" --list
lacks "it.rs" --list
lacks "old_tests.rs" --list
lacks "built.rs" --list
# A `#[cfg(test)] mod name;` only declares a test file: the code after it
# still counts. A later inline test module is still left out.
printf '#[cfg(test)]\nmod decl_tests;\nfn d() -> &str { "acme.k2.dev" }\n#[cfg(test)]\nmod tests {\n    fn t() { let h = "b.k2.dev"; }\n}\n' > "$T/crates/a/src/decl.rs"
run 0 "crates/a/src/decl.rs:3: fn d()" --list
lacks "decl.rs:6" --list
rm "$T/crates/a/src/decl.rs"
# An inline test module is left out only to the brace that closes it: the
# code after an early one counts again. Inside it, nested braces, a raw
# string with a lone `}`, a char '}' and comments with braces do not end it
# early. A `#[cfg(test)] mod` inside a string is not a test module.
cat > "$T/crates/a/src/early.rs" <<'RS'
#[cfg(test)]
mod early_tests {
    fn t() {
        let s = r#"
}
fn fake() -> &'static str { "fake.k2.dev" }
"#;
        let c = '}';
        // }
        /* } */
        if true { let h = "nested.k2.dev"; }
    }
    fn u() -> &'static str { "after.nested.k2.dev" }
}
fn late() -> &'static str { "cert.k2.dev" }
const SRC: &str = r#"
#[cfg(test)]
mod tests {
"#;
fn later() -> &'static str { "relay.k2.dev" }
#[cfg(all(test, unix))]
mod unix_tests {
    fn t() { let h = "unix.k2.dev"; }
}
RS
run 1 "crates/a/src/early.rs:15 spells out k2.dev and the file is not listed"
run 0 "crates/a/src/early.rs:15: fn late()" --list
run 0 "crates/a/src/early.rs:20: fn later()" --list
for n in 6 11 13 23; do lacks "early.rs:$n:" --list; done
# A test module with no closing brace stops the gate with its line.
printf 'fn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() { let h = "a.k2.dev"; }\n' > "$T/crates/a/src/early.rs"
run 1 "crates/a/src/early.rs:3: no closing '}' for this test module"
rm "$T/crates/a/src/early.rs"

# One more line in a listed file fails and names the file and both counts.
cat "$T/crates/a/src/old.rs" > "$T/keep.rs"
{ printf 'fn d() -> &str { "relay.k2.dev" }\n'; cat "$T/keep.rs"; } > "$T/crates/a/src/old.rs"
run 1 "crates/a/src/old.rs has 3 lines with k2.dev, its ceiling is 2: use k2_core::hosts for the new one."
# --tighten never raises a ceiling, and leaves the file as it was.
run 1 "--tighten never raises one" --tighten
[ "$(cat "$T/c.txt")" = "$(printf '# a comment\n\n2 crates/a/src/old.rs')" ] || { echo "FAIL: --tighten changed the ceilings on a failure" >&2; exit 1; }
pass=$((pass + 1))
cp "$T/keep.rs" "$T/crates/a/src/old.rs"

# A line in a file that is not listed fails and names the line. src-tauri is checked too.
printf 'fn clean() {}\nfn h() -> String { format!("{x}.k2.dev") }\n' > "$T/src-tauri/src/main.rs"
run 1 "src-tauri/src/main.rs:2 spells out k2.dev and the file is not listed: use k2_core::hosts."
printf 'fn clean() {}\n' > "$T/src-tauri/src/main.rs"

# Another zone or a look-alike is not this gate's business.
printf 'fn o() -> &str { "acme.example.com k2xdev k2.devs" }\n' > "$T/crates/a/src/other.rs"
run 1 "crates/a/src/other.rs:1"
printf 'fn o() -> &str { "acme.example.com k2xdev" }\n' > "$T/crates/a/src/other.rs"
run 0 "zone-gate: ok (2 lines"

# A file that got better: the check says so, --tighten lowers the row, and
# a file at zero loses its row.
sed -i.bak '3d' "$T/crates/a/src/old.rs" && rm "$T/crates/a/src/old.rs.bak"
run 0 "1 file(s) are below their ceiling"
run 0 "ceilings tightened: 1 lines in 1 files." --tighten
[ "$(cat "$T/c.txt")" = "$(printf '# a comment\n\n1 crates/a/src/old.rs')" ] || { echo "FAIL: --tighten wrote: $(cat "$T/c.txt")" >&2; exit 1; }
pass=$((pass + 1))
printf 'fn none() {}\n' > "$T/crates/a/src/old.rs"
run 0 "ceilings tightened: 0 lines in 0 files." --tighten
[ "$(cat "$T/c.txt")" = "$(printf '# a comment\n')" ] || { echo "FAIL: an empty list wrote: $(cat "$T/c.txt")" >&2; exit 1; }
pass=$((pass + 1))
run 0 "zone-gate: ok (0 lines in 0 files"

# A bad ceilings file stops the gate with the line.
printf '# c\nmany crates/a/src/old.rs\n' > "$T/c.txt"
run 1 "line 2: want '<lines> <path>'"
printf '# c\n1 crates/a/src/old.rs\n2 crates/a/src/old.rs\n' > "$T/c.txt"
run 1 "line 3: crates/a/src/old.rs is listed twice"
run 1 "unknown argument: --nope" --nope

# ── the renderer area ───────────────────────────────────────────────────
mkdir -p "$T/src/renderer/lib" "$T/src/renderer/components" "$T/src/renderer/__tests__"
printf 'export const ZONE = "k2.dev"\n' > "$T/src/renderer/lib/hosts.ts"
cat > "$T/src/renderer/components/A.tsx" <<'TS'
// k2.dev in a comment is not counted
/** nor in a doc comment: acme.k2.dev */
const url = `https://${sub}.k2.dev`
export function A() {
  return (
    <p>
      {/* k2.dev in a JSX comment is not counted */}
      Your k2.dev account
    </p>
  )
}
TS
printf 'it("x", () => expect(h).toBe("a.k2.dev"))\n' > "$T/src/renderer/components/A.test.tsx"
printf 'export const FAR = "far@other.k2.dev"\n' > "$T/src/renderer/components/a-fixture.ts"
printf 'const h = "a.k2.dev"\n' > "$T/src/renderer/__tests__/b.ts"
printf '# c\n\n2 src/renderer/components/A.tsx\n' > "$T/r.txt"
rrun() {
    local want="$1" text="$2" out code; shift 2
    set +e; out="$(python3 "$GATE" --area renderer --root "$T" --ceilings "$T/r.txt" "$@" 2>&1)"; code=$?; set -e
    if [ "$code" != "$want" ]; then echo "FAIL: renderer exit $code, wanted $want: $out" >&2; exit 1; fi
    case "$out" in *"$text"*) ;; *) echo "FAIL: renderer output lacks '$text': $out" >&2; exit 1 ;; esac
    pass=$((pass + 1))
}
# Code and copy are counted; comments, test files, fixtures, test folders
# and the renderer's hosts module are not. The Rust tree is not looked at.
rrun 0 "zone-gate: ok (2 lines in 1 files still spell out k2.dev)."
rrun 0 'src/renderer/components/A.tsx:3: const url' --list
rrun 0 'src/renderer/components/A.tsx:8: Your k2.dev account' --list
out="$(python3 "$GATE" --area renderer --root "$T" --ceilings "$T/r.txt" --list)"
case "$out" in *A.tsx:1:*|*A.tsx:2:*|*A.tsx:7:*|*A.test.tsx*|*a-fixture*|*__tests__*|*lib/hosts.ts*|*crates/*) echo "FAIL: the renderer list has a line it should not: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
# A new line in an unlisted renderer file fails and names the module to use.
printf 'export const h = `${x}.k2.dev`\n' > "$T/src/renderer/components/B.ts"
rrun 1 "src/renderer/components/B.ts:1 spells out k2.dev and the file is not listed: use @/lib/hosts."
rm "$T/src/renderer/components/B.ts"
# One more line in a listed file fails with both counts.
printf 'const more = "relay.k2.dev"\n' >> "$T/src/renderer/components/A.tsx"
rrun 1 "src/renderer/components/A.tsx has 3 lines with k2.dev, its ceiling is 2: use @/lib/hosts for the new one."
# An unknown area is refused.
set +e; out="$(python3 "$GATE" --area nope 2>&1)"; code=$?; set -e
[ "$code" = 1 ] && case "$out" in *"unknown argument: --area"*) pass=$((pass + 1)) ;; *) echo "FAIL: --area nope: $out" >&2; exit 1 ;; esac

# ── the builders area (multi-zone A2) ──────────────────────────────────
mkdir -p "$T/crates/k2-core/src/tunnel"
cat > "$T/crates/a/src/build.rs" <<'RS'
// box_host( in a comment is not counted
use k2_core::tunnel::config::SUBDOMAIN_HOST;
fn a(l: &str) -> String { k2_core::hosts::box_host(l) }
fn b(l: &str) -> String { format!("{l}{}", k2_core::hosts::ZONE_SUFFIX) } // and box_host( here
fn c(l: &str) -> String { my_box_host(l) + MY_ZONE_SUFFIX_X + SUBDOMAIN_HOSTS }
#[cfg(test)]
mod tests {
    fn t() { assert_eq!(k2_core::hosts::box_host("a"), "a.k2.dev"); }
}
RS
printf 'pub fn primary_host(l: &str) -> String { box_host(l) }\n' > "$T/crates/k2-core/src/tunnel/names.rs"
printf 'pub fn box_host(l: &str) -> String { format!("{l}{ZONE_SUFFIX}") }\n' > "$T/crates/k2-client/src/hosts.rs"
printf '# c\n\n3 crates/a/src/build.rs\n' > "$T/b.txt"
brun() {
    local want="$1" text="$2" out code; shift 2
    set +e; out="$(python3 "$GATE" --area builders --root "$T" --ceilings "$T/b.txt" "$@" 2>&1)"; code=$?; set -e
    if [ "$code" != "$want" ]; then echo "FAIL: builders exit $code, wanted $want: $out" >&2; exit 1; fi
    case "$out" in *"$text"*) ;; *) echo "FAIL: builders output lacks '$text': $out" >&2; exit 1 ;; esac
    pass=$((pass + 1))
}
# The use line and the two builder calls count; comments, look-alike names,
# the test module, the hosts module and the names seam do not.
brun 0 "zone-gate: ok (3 lines in 1 files"
out="$(python3 "$GATE" --area builders --root "$T" --ceilings "$T/b.txt" --list)"
case "$out" in *build.rs:1:*|*build.rs:5:*|*build.rs:8:*|*hosts.rs*|*names.rs*) echo "FAIL: the builders list has a line it should not: $out" >&2; exit 1 ;; esac
case "$out" in *build.rs:2:*) ;; *) echo "FAIL: the builders list lacks the use line: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
# One more builder in a listed file fails and names the seam to use.
{ printf 'fn d(l: &str) -> String { k2_core::hosts::box_host(l) }\n'; cat "$T/crates/a/src/build.rs"; } > "$T/build.rs" && mv "$T/build.rs" "$T/crates/a/src/build.rs"
brun 1 "crates/a/src/build.rs has 4 builder lines, its ceiling is 3: use the box's held names (k2_core::tunnel::own_names::OwnNames::of, or names::primary_host / box_zone) for the new one."
# A builder in a file that is not listed fails and names the line.
printf 'fn e() -> String { format!("x.{}", SUBDOMAIN_HOST) }\n' > "$T/src-tauri/src/main.rs"
brun 1 "src-tauri/src/main.rs:1 spells out a box name builder"
printf 'fn clean() {}\n' > "$T/src-tauri/src/main.rs"
rm "$T/crates/a/src/build.rs"
brun 0 "1 file(s) are below their ceiling"
# The build's zone taken for the box's own (a K5 box that kept k2.dev is
# not under it) counts too: `hosts::ZONE` and the hosts module's name
# builders, but not a longer name, another module's function of the same
# name, the own-names module, or a comment.
mkdir -p "$T/crates/k2-core/src/tunnel"
cat > "$T/crates/a/src/zone.rs" <<'RS'
fn g(l: &str) -> String { format!("{l}.{}", k2_core::hosts::ZONE) }
fn h(l: &str) -> String { k2_core::hosts::app_host(l) + &crate::hosts::voice_host(l) + &hosts::turn_host(l) }
fn i() -> &'static [&'static str] { k2_core::hosts::ZONES } // hosts::ZONE in a comment
fn j(l: &str) -> Option<String> { voice::voice_host(l).or(self.app_host(l)) }
fn k() -> &'static str { k2_core::hosts::ZONE_X }
fn l() -> bool { z == k2_core::hosts::PRIMARY_ZONE || k2_core::hosts::PLATFORM_ZONE.is_some() }
fn m() -> &'static str { k2_core::hosts::APP_ZONE }
fn n(h: &str) -> bool { h.ends_with(k2_core::hosts::WEB_APP_HOST_SUFFIX) }
const O: &str = k2_core::box_zone!();
use k2_core::hosts::{app_host, RELAY_HOST};
fn p(l: &str) -> String { app_host(l) }
fn turn_host(l: &str) -> String { my_app_host(l) + k2_core::hosts::PRIMARY_ZONES[0] }
use k2_core::hosts::{RELAY_HOST, ZONES};
RS
printf 'pub fn of(l: &str) -> String { format!("{l}.{}", crate::hosts::ZONE) }\n' > "$T/crates/k2-core/src/tunnel/own_names.rs"
printf 'pub const INFRA_ZONE: &str = crate::hosts::PRIMARY_ZONE;\n' > "$T/crates/k2-client/src/brand.rs"
out="$(python3 "$GATE" --area builders --root "$T" --ceilings "$T/b.txt" --list)"
for n in 1 2 6 7 8 9 10 11; do
    case "$out" in *zone.rs:$n:*) ;; *) echo "FAIL: the builders list lacks zone.rs:$n: $out" >&2; exit 1 ;; esac
done
for n in 3 4 5 12 13; do
    case "$out" in *zone.rs:$n:*) echo "FAIL: the builders list has zone.rs:$n, which it should not: $out" >&2; exit 1 ;; esac
done
case "$out" in *own_names.rs*|*brand.rs*) echo "FAIL: the builders list has a module: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
brun 1 "crates/a/src/zone.rs:1 spells out a box name builder"
rm "$T/crates/a/src/zone.rs" "$T/crates/k2-core/src/tunnel/own_names.rs" "$T/crates/k2-client/src/brand.rs"
# The builders area never reads the k2.dev ceilings: a k2.dev literal alone is not a builder.
printf 'fn f() -> &str { "relay.k2.dev" }\n' > "$T/crates/a/src/lit.rs"
brun 0 "zone-gate: ok (0 lines in 0 files"
rm "$T/crates/a/src/lit.rs"

# The real tree passes, and the hosts module really holds the zone.
out="$(python3 "$GATE")" || { echo "FAIL: the real tree: $out" >&2; exit 1; }
case "$out" in *"zone-gate: ok ("*) ;; *) echo "FAIL: the real tree: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
# ZONE is the primary zone under its older name, so the value sits on
# PRIMARY_ZONE, which reads the brand file's zones.label (k2.dev in brand/k2).
grep -q '^pub const PRIMARY_ZONE: &str = k2_brand::zones::LABEL;$' "$HERE/crates/k2-client/src/hosts.rs" || { echo "FAIL: crates/k2-client/src/hosts.rs has no PRIMARY_ZONE = k2_brand::zones::LABEL" >&2; exit 1; }
pass=$((pass + 1))
awk '/^\[zones\]$/ { z = 1; next } /^\[/ { z = 0 } z && /^label = "k2\.dev"$/ { found = 1 } END { exit !found }' "$HERE/brand/k2/brand.toml" || { echo "FAIL: brand/k2/brand.toml's zones.label is not k2.dev" >&2; exit 1; }
pass=$((pass + 1))
grep -q '^pub const ZONE: &str = PRIMARY_ZONE;$' "$HERE/crates/k2-client/src/hosts.rs" || { echo "FAIL: crates/k2-client/src/hosts.rs: ZONE is not PRIMARY_ZONE" >&2; exit 1; }
pass=$((pass + 1))
out="$(python3 "$GATE" --area builders)" || { echo "FAIL: the real builders tree: $out" >&2; exit 1; }
case "$out" in *"zone-gate: ok ("*) ;; *) echo "FAIL: the real builders tree: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
out="$(python3 "$GATE" --area renderer)" || { echo "FAIL: the real renderer tree: $out" >&2; exit 1; }
case "$out" in *"zone-gate: ok ("*) ;; *) echo "FAIL: the real renderer tree: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
grep -q "^export const ZONE: string = BOX_ZONE$" "$HERE/src/renderer/lib/hosts.ts" && grep -q "^export const BOX_ZONE: string = 'k2.dev'$" "$HERE/src/renderer/lib/hosts.generated.ts" || { echo "FAIL: src/renderer/lib/hosts.ts has no ZONE from hosts.generated.ts (k2.dev for brand/k2)" >&2; exit 1; }
pass=$((pass + 1))

# The k5 area: our second zone. A k5.dev code line outside the modules is
# refused when its file is not listed; comments, test modules and the hosts
# module are not counted; a listed file holds to its ceiling.
K5="$T/k5"
mkdir -p "$K5/crates/a/src" "$K5/crates/k2-client/src"
printf '# k5\n\n' > "$K5/c.txt"
printf 'pub const OURS: [&str; 1] = ["k5.dev"];\n' > "$K5/crates/k2-client/src/hosts.rs"
printf '// k5.dev in a comment\nfn a() -> String { format!("{l}.k5.dev") }\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = "acme.k5.dev"; }\n}\n' > "$K5/crates/a/src/new.rs"
set +e; out="$(python3 "$GATE" --root "$K5" --ceilings "$K5/c.txt" --area k5 2>&1)"; code=$?; set -e
[ "$code" = 1 ] || { echo "FAIL: a new k5.dev line passed the k5 area: $out" >&2; exit 1; }
case "$out" in *"crates/a/src/new.rs:2 spells out k5.dev and the file is not listed"*) ;; *) echo "FAIL: k5 area: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
printf '# k5\n\n1 crates/a/src/new.rs\n' > "$K5/c.txt"
out="$(python3 "$GATE" --root "$K5" --ceilings "$K5/c.txt" --area k5)" || { echo "FAIL: k5 area at its ceiling: $out" >&2; exit 1; }
case "$out" in *"zone-gate: ok (1 lines in 1 files still spell out k5.dev)."*) ;; *) echo "FAIL: k5 area: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
# A second code line, before the test module (its body does not count).
printf '// k5.dev in a comment\nfn a() -> String { format!("{l}.k5.dev") }\nfn b() -> bool { h.ends_with(".k5.dev") }\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = "acme.k5.dev"; }\n}\n' > "$K5/crates/a/src/new.rs"
set +e; out="$(python3 "$GATE" --root "$K5" --ceilings "$K5/c.txt" --area k5 2>&1)"; code=$?; set -e
[ "$code" = 1 ] || { echo "FAIL: k5 area over its ceiling passed: $out" >&2; exit 1; }
case "$out" in *"crates/a/src/new.rs has 2 lines with k5.dev, its ceiling is 1"*) ;; *) echo "FAIL: k5 area: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
out="$(python3 "$GATE" --area k5)" || { echo "FAIL: the real k5 tree: $out" >&2; exit 1; }
case "$out" in *"zone-gate: ok ("*) ;; *) echo "FAIL: the real k5 tree: $out" >&2; exit 1 ;; esac
pass=$((pass + 1))
awk '/^\[zones\]$/ { z = 1; next } /^\[/ { z = 0 } z && /^label = "k5\.dev"$/ { found = 1 } END { exit !found }' "$HERE/brand/k5/brand.toml" || { echo "FAIL: brand/k5/brand.toml's zones.label is not k5.dev" >&2; exit 1; }
pass=$((pass + 1))

echo "zone-gate tests: $pass passed"

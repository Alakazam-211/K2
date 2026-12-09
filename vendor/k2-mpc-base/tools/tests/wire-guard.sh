# the build-time guard (crates/base/src/lib.rs): the `untrusted-wire` feature doesn't build
# without `--cfg k2_mpc_untrusted_wire_ack`. Sourced by tools/tests/full.sh (PART=wire-guard),
# at the repo root, after `timed`. Each step passes when the build does what it must:
#   - in the repo with RUSTFLAGS set (it replaces .cargo/config.toml): the feature alone is
#     refused with the guard's message; with the cfg it builds; without the feature it builds;
#   - as a host builds it (a crate outside the repo depending on the kit by path, so the
#     repo's cargo config is never read): the same three;
#   - the conformance hook (`conformance::replica::{check_from, deliver_from}`, the suite's
#     way into the one client check) can't leak: the `conformance` feature builds without the
#     cfg, and a host build without the features has no way to hand the kit client bytes:
#     calling `apply_client_update` or the hook fails to compile, and with `conformance` alone
#     `apply_client_update` still doesn't exist.
#   - the native engine (feature `native`, the crates.io crate kessel-crdt) is absent unless
#     asked for: without the feature, the kit's normal dependency tree has no kessel-crdt, in
#     the repo and as a host builds it; with it (the positive control), kessel-crdt is there, a
#     host's build compiles, and it has no way to reach the conformance feature's test hooks
#     (hardening's forced apply error) or the store's unsynced switch; and the engine's
#     multi-writer feature (`unstable-multi-writer`) is off with `native`, in the repo and as a
#     host builds it.
#   - no feature of the repo turns on the engine's testing-only `unstable-verify-shortcuts`
#     (slow shortcut checks, no API or format promise): with every feature of every workspace
#     member on at once, the engine is in the tree (with `unstable-multi-writer` on where
#     `native-replicas` exists, the control that the features reached it) and
#     `unstable-verify-shortcuts` off. The public cut's check refuses the feature in any kept
#     manifest too (tools/check-public-cut.sh, engine-dep).
# Needs Rust and crates.io (the host crate resolves its own lock).
refused() {
  out=$("$@" 2>&1); rc=$?
  printf '%s\n' "$out" | grep -E '^(error|warning: unused)' | head -3
  if [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q 'k2_mpc_untrusted_wire_ack'; then
    echo "refused, as it must be"
    return 0
  fi
  echo "NOT refused by the guard (exit $rc)"
  return 1
}
# `$@` must fail to build, with an error naming `$1` (the missing item).
no_api() {
  item=$1; shift
  out=$("$@" 2>&1); rc=$?
  printf '%s\n' "$out" | grep -E '^error' | head -3
  if [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -E '^error' | grep -q "$item"; then
    echo "no $item in this build, as it must be"
    return 0
  fi
  echo "$item is reachable (exit $rc)"
  return 1
}
# `$@` (a `cargo tree`) must succeed and list no kessel-crdt.
no_engine() {
  out=$("$@" 2>&1); rc=$?
  if [ "$rc" -ne 0 ]; then
    printf '%s\n' "$out" | tail -3
    echo "cargo tree failed (exit $rc)"
    return 1
  fi
  if printf '%s\n' "$out" | grep -q 'kessel-crdt'; then
    printf '%s\n' "$out" | grep 'kessel-crdt' | head -3
    echo "the native engine is in this build"
    return 1
  fi
  echo "no native engine crate, as it must be"
  return 0
}
# `$@` (a `cargo tree`) must succeed and list kessel-crdt (the positive control).
has_engine() {
  out=$("$@" 2>&1); rc=$?
  if [ "$rc" -eq 0 ] && printf '%s\n' "$out" | grep -q 'kessel-crdt'; then
    echo "kessel-crdt is in this build, as asked"
    return 0
  fi
  printf '%s\n' "$out" | tail -3
  echo "kessel-crdt missing with the feature (exit $rc)"
  return 1
}
# `$@` (a `cargo tree -e features -i kessel-crdt`) must succeed; `$1` (0 or 1) says whether
# the engine's `unstable-multi-writer` may be on.
multi_writer() {
  want=$1; shift
  out=$("$@" 2>&1); rc=$?
  if [ "$rc" -ne 0 ]; then printf '%s\n' "$out" | tail -3; echo "cargo tree failed (exit $rc)"; return 1; fi
  got=0; printf '%s\n' "$out" | grep -q 'unstable-multi-writer' && got=1
  if [ "$got" = "$want" ]; then echo "unstable-multi-writer on: $got, as it must be"; return 0; fi
  echo "unstable-multi-writer on: $got, want $want"; return 1
}
# `$@` (a `cargo tree -e features -i kessel-crdt` with every feature on) must succeed, show the
# engine, with `unstable-multi-writer` on where the kit declares `native-replicas` (every feature
# reached the engine; a public cut has no such feature), and never `unstable-verify-shortcuts`.
no_verify_shortcuts() {
  out=$("$@" 2>&1); rc=$?
  if [ "$rc" -ne 0 ]; then printf '%s\n' "$out" | tail -3; echo "cargo tree failed (exit $rc)"; return 1; fi
  if ! printf '%s\n' "$out" | grep -q '^kessel-crdt v'; then
    printf '%s\n' "$out" | tail -3; echo "no kessel-crdt in the tree with every feature on"; return 1
  fi
  if grep -q '^native-replicas = ' crates/base/Cargo.toml && ! printf '%s\n' "$out" | grep -q 'unstable-multi-writer'; then
    printf '%s\n' "$out" | tail -3; echo "unstable-multi-writer not on with every feature: the query reached no engine feature"; return 1
  fi
  if printf '%s\n' "$out" | grep -q 'unstable-verify-shortcuts'; then
    printf '%s\n' "$out" | grep -B2 -A8 'unstable-verify-shortcuts' | head -24
    echo "unstable-verify-shortcuts is on: a feature of the repo turns it on"; return 1
  fi
  echo "unstable-verify-shortcuts off with every feature on, as it must be"
}
ACK="--cfg k2_mpc_untrusted_wire_ack"
timed repo_feature_alone_refused refused env RUSTFLAGS= cargo check -p k2-mpc-base --features untrusted-wire
timed repo_feature_with_ack env RUSTFLAGS="$ACK" cargo check -p k2-mpc-base --features untrusted-wire
timed repo_no_feature env RUSTFLAGS= cargo check -p k2-mpc-base
timed repo_conformance_without_ack env RUSTFLAGS= cargo check -p k2-mpc-base --features conformance
# the native engine: absent without its feature; with it, there, and its multi-writer side off
timed repo_tree_no_native no_engine env RUSTFLAGS= cargo tree -p k2-mpc-base -e normal
timed repo_tree_native has_engine env RUSTFLAGS= cargo tree -p k2-mpc-base -e normal --features native
timed repo_native_no_multi_writer multi_writer 0 env RUSTFLAGS= cargo tree -p k2-mpc-base -e features --features native -i kessel-crdt
# every feature of every workspace member at once: the engine's shortcut checks never on
timed repo_all_features_no_verify_shortcuts no_verify_shortcuts env RUSTFLAGS= cargo tree --workspace --all-features -e features -i kessel-crdt
# a host's build, outside the repo
HOST=$(mktemp -d)
KIT_DIR=$(pwd)/crates/base
mkdir -p "$HOST/src"
echo 'fn main() {}' > "$HOST/src/main.rs"
host_manifest() {
  cat > "$HOST/Cargo.toml" <<EOT
[package]
name = "wire-guard-host"
version = "0.0.0"
edition = "2021"
publish = false

[dependencies]
k2-mpc-base = { path = "$KIT_DIR"$1 }

[workspace]
EOT
}
host_manifest ', features = ["untrusted-wire"]'
timed host_feature_alone_refused refused sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
timed host_feature_with_ack sh -c "cd '$HOST' && RUSTFLAGS='$ACK' cargo check"
host_manifest ''
timed host_no_feature sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
# no client bytes reach a plain build, through the API or the conformance hook
host_main() {
  cat > "$HOST/src/main.rs" <<EOT
fn main() {
    let schema = k2_mpc_base::Schema { name: "guard", roots: &[("t", k2_mpc_base::Kind::Text)] };
    let mut doc = k2_mpc_base::Doc::new(schema).unwrap();
    let _ = $1;
}
EOT
}
host_main 'doc.apply_client_update(&[], 7)'
timed host_plain_no_client_api no_api apply_client_update sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
host_main 'k2_mpc_base::conformance::replica::deliver_from(&mut doc, &[], 7)'
timed host_plain_no_hook no_api replica sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
# no store commit in a plain build can skip its sync to disk: redb's Durability::None is set in
# one place (DocStore::begin_write), behind the test-only unsynced_for_tests switch
host_main 'k2_mpc_base::store::DocStore::open("guard.redb").unwrap().unsynced_for_tests()'
timed host_plain_no_unsynced_switch no_api unsynced_for_tests sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
host_manifest ', features = ["conformance"]'
host_main 'doc.apply_client_update(&[], 7)'
timed host_conformance_no_client_api no_api apply_client_update sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
host_main 'k2_mpc_base::conformance::replica::deliver_from(&mut doc, &[], 7)'
timed host_conformance_hook_builds sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
# the native engine as a host builds it: absent without the feature; asked for, it is in the
# tree with its multi-writer side off, a host's build compiles, and neither hardening's test hook
# (the forced apply error, the conformance feature's) nor the store's unsynced switch is reachable
host_manifest ''
timed host_tree_no_native no_engine sh -c "cd '$HOST' && env -u RUSTFLAGS cargo tree -e normal"
host_manifest ', features = ["native"]'
timed host_tree_native has_engine sh -c "cd '$HOST' && env -u RUSTFLAGS cargo tree -e normal"
timed host_native_no_multi_writer multi_writer 0 sh -c "cd '$HOST' && env -u RUSTFLAGS cargo tree -e features -i kessel-crdt"
host_main 'doc.text("t")'
timed host_native_builds sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
host_main 'k2_mpc_base::conformance::replica::fail_next_apply(&mut doc)'
timed host_native_no_apply_hook no_api replica sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
host_main 'k2_mpc_base::store::DocStore::open("guard.redb").unwrap().unsynced_for_tests()'
timed host_native_no_unsynced_switch no_api unsynced_for_tests sh -c "cd '$HOST' && env -u RUSTFLAGS cargo check"
rm -rf "$HOST"

#!/usr/bin/env bash
# K2 installs Podman 5 (0.46.1 lane P) on a throwaway Lima VM, from a dev
# Mac:
#
#   bash tests/linux/run_apps_podman5_lima.sh [ubuntu-24.04|debian-12] [--keep] [--bite-aa1]
#
# 1. a fresh VM k2-podman5-<template>-<stamp> (Lima template; it mounts
#    only this run's work folder, never $HOME);
# 2. builds this checkout's daemon (dev profile), test-keys root helper
#    + signer and engine inside it (its own target dir), never on the Mac;
# 3. fetches the pinned podman-static tarball for the VM's arch and checks
#    it against k2-root-proto's pin;
# 4. runs tests/linux/apps_e2e_podman5.sh as root in a fresh boot of it;
# 5. --bite-aa1 (off by default), after a green run: the first VM is
#    stopped and a second fresh VM (no build: it reuses step 2's binaries)
#    runs a scratch copy of the suite whose namespace check reads hello's
#    namespace twice. It must fail at that check. The copy is then
#    restored and compared with HEAD's;
# 6. deletes the VMs (--keep leaves them for a look; delete them yourself).
#
# The defaults fit a 12 GiB VM (at opt-level 1, 12 GiB ran out of memory):
#   VM_MEM=12 VM_CPUS=6         the build VM's memory (GiB) and CPUs
#   BITE_VM_MEM=12              the bite VM's memory (GiB; the main VM's size, since
#                               systemd-logind timed out enabling linger at 6)
#   OPT_LEVEL=0 DEBUG=0 JOBS=2  the daemon's dev-profile build (debug
#                               assertions stay on, so it trusts the TEST key)
#   DAEMON_MIN_STACK=16777216   RUST_MIN_STACK for the daemon, in bytes
#                               (std ignores a value like 16M; empty: unset)
# An unoptimised daemon's frames are several times larger, so its threads
# that take the default 2 MiB stack (the tokio workers, and the PTY reader,
# which keeps a 1 MiB read buffer on its stack) get 16 MiB. It is set only
# on the daemon's unit, never for the build (rustc reads it too).
#
# Never touches k2-dev or any VM it didn't make, the real ~/.k2, the
# keychain or the production daemon. Logs: ./target-it-logs/podman5-<stamp>/.
set -euo pipefail

TEMPLATE=ubuntu-24.04
KEEP=0
BITE=0
for a in "$@"; do
	case "$a" in
		ubuntu-24.04 | debian-12) TEMPLATE="$a" ;;
		--keep) KEEP=1 ;;
		--bite-aa1) BITE=1 ;;
		*) echo "usage: $0 [ubuntu-24.04|debian-12] [--keep] [--bite-aa1]" >&2; exit 2 ;;
	esac
done
VM_MEM="${VM_MEM:-12}"
VM_CPUS="${VM_CPUS:-6}"
BITE_VM_MEM="${BITE_VM_MEM:-12}"
OPT_LEVEL="${OPT_LEVEL:-0}"
DEBUG="${DEBUG:-0}"
JOBS="${JOBS:-2}"
DAEMON_MIN_STACK="${DAEMON_MIN_STACK-16777216}"
# Plain numbers only (a DEBUG left in the shell for another tool would
# otherwise reach cargo).
for v in VM_MEM VM_CPUS BITE_VM_MEM OPT_LEVEL DEBUG JOBS; do
	case "${!v}" in "" | *[!0-9]*) echo "$v is a number, not '${!v}'" >&2; exit 2 ;; esac
done
if [ -n "$DAEMON_MIN_STACK" ]; then
	case "$DAEMON_MIN_STACK" in *[!0-9]*) echo "DAEMON_MIN_STACK is a byte count; std ignores '$DAEMON_MIN_STACK'" >&2; exit 2 ;; esac
fi
command -v limactl >/dev/null || { echo "limactl is required (brew install lima)" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
STAMP="$(date +%Y%m%d%H%M%S)"
VM="k2-podman5-${TEMPLATE%%.*}-$STAMP"
VM="${VM//./}"
VMB="$VM-bite"
LOGS="$ROOT/target-it-logs/podman5-$STAMP"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-podman5-XXXXXX")"
mkdir -p "$LOGS" "$WORK/it"
cleanup() {
	if [ "$KEEP" = 0 ]; then
		limactl delete -f "$VM" >/dev/null 2>&1 || true
		limactl delete -f "$VMB" >/dev/null 2>&1 || true
		rm -rf "$WORK"
	else echo "kept VM $VM (and $VMB if it was made) and $WORK"; fi
}
trap cleanup EXIT

# new_vm <name> <GiB>: a fresh VM of $TEMPLATE that mounts only $WORK.
new_vm() {
	limactl create --name "$1" --tty=false --cpus "$VM_CPUS" --memory "$2" --disk 40 \
		--set ".mounts=[{\"location\":\"$WORK\",\"writable\":true}]" "template:$TEMPLATE" >>"$LOGS/create.log" 2>&1
	# The first boot runs cloud-init and apt; Lima's 10-minute default is too short.
	limactl start --timeout "${VM_START_TIMEOUT:-30m}" "$1" >>"$LOGS/create.log" 2>&1
}

git -C "$ROOT" archive -o "$WORK/src.tar" HEAD
echo "== VM $VM ($TEMPLATE, $VM_MEM GiB, $VM_CPUS CPUs; daemon build opt-level $OPT_LEVEL, debug $DEBUG, -j$JOBS) =="
new_vm "$VM" "$VM_MEM"

cat >"$WORK/build.sh" <<'BUILD'
#!/bin/bash
set -euo pipefail
W="$(cd "$(dirname "$0")" && pwd)"
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -q >/dev/null
sudo apt-get install -y -q --no-install-recommends build-essential pkg-config libssl-dev libdbus-1-dev cmake clang git python3 curl ca-certificates file minisign >/dev/null
[ -x "$HOME/.cargo/bin/cargo" ] || curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal >/dev/null
export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="$HOME/k2target"
rm -rf "$HOME/k2src" && mkdir -p "$HOME/k2src" && tar -xf "$W/src.tar" -C "$HOME/k2src" && cd "$HOME/k2src"
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
unset RUST_MIN_STACK
# Dev profile for daemon and engine (the release helper build below does not read these).
export CARGO_PROFILE_DEV_OPT_LEVEL="${OPT_LEVEL:?}" CARGO_PROFILE_DEV_DEBUG="${DEBUG:?}"
# build <log name> <cargo args>: the whole cargo log goes to the work
# folder; its last line here, or its last 40 if it fails.
build() {
	local log="$W/cargo-$1.log"
	shift
	cargo build "$@" >"$log" 2>&1 || { tail -n 40 "$log"; echo "FATAL: cargo build $*" >&2; exit 1; }
	tail -n 1 "$log"
}
build daemon -j "${JOBS:?}" -p k2-daemon --bin k2-daemon
# release-why: parity with the stripped release k2-root-helper binary and its < 8 MiB size cap
build helper --release -j "$JOBS" -p k2-root-helper --features test-keys --bin k2-root-helper --example k2-root-helper-testsign
build engine -j "$JOBS" -p k2-app-engine
IT="$W/it"
mkdir -p "$IT/bin" "$IT/cli" "$IT/scripts" "$IT/tests" "$IT/podman"
cp "$CARGO_TARGET_DIR/debug/k2-daemon" "$IT/bin/k2-daemon"
cp "$CARGO_TARGET_DIR/release/k2-root-helper" "$IT/bin/k2-root-helper-cur"
cp "$CARGO_TARGET_DIR/release/examples/k2-root-helper-testsign" "$IT/bin/testsign"
cp "$CARGO_TARGET_DIR/debug/k2-app-engine" "$IT/bin/k2-app-engine"
cp cli/k2 "$IT/cli/k2"
cp scripts/install-root-helper.sh "$IT/scripts/"
cp -r tests/linux/guarded-fixture tests/linux/engine_client.py tests/linux/apps_e2e_podman5.sh "$IT/tests/"
# The helper protocol this checkout builds (the suite checks the installed helper reports it).
sed -n 's/^pub const PROTOCOL: u32 = \([0-9][0-9]*\);$/\1/p' crates/k2-root-proto/src/version.rs >"$IT/protocol"
[ -s "$IT/protocol" ] || { echo "FATAL: no PROTOCOL in crates/k2-root-proto/src/version.rs" >&2; exit 1; }
# The pinned tarball and its sha256, straight from k2-root-proto.
case "$(uname -m)" in x86_64) A=amd64 ;; aarch64) A=arm64 ;; esac
P=crates/k2-root-proto/src/podman.rs
V="$(sed -n 's/^pub const BUNDLE_VERSION: &str = "\(.*\)";/\1/p' "$P")"
SHA="$(grep -A3 "asset: \"podman-linux-$A.tar.gz\"" "$P" | sed -n 's/.*sha256: "\([0-9a-f]*\)".*/\1/p')"
curl -sSfL -o "$IT/podman/podman-linux-$A.tar.gz" "https://github.com/mgoltzsche/podman-static/releases/download/v$V/podman-linux-$A.tar.gz"
echo "$SHA  $IT/podman/podman-linux-$A.tar.gz" | sha256sum -c -
# Its K2 signature, from K2's mirrors in the order the daemon tries them
# (<base>/<dir>/v<version>/<asset>.minisig), checked with minisign against
# the release keys k2-root-proto pins, over the exact trusted comment,
# before the run. No mirror or no good signature: no run.
K=crates/k2-root-proto/src/keys.rs
BASES="$(sed -n 's/^pub const MIRROR_BASES_OURS: &\[&str\] = &\[\(.*\)\];$/\1/p' "$P" | tr -d '" ' | tr ',' ' ')"
MDIR="$(sed -n 's/^pub const MIRROR_PODMAN_DIR: &str = "\(.*\)";/\1/p' "$P")"
KEYS="$(sed -n '/^pub const RELEASE_KEYS/,/^];/s/.*public_key_b64: "\(.*\)",/\1/p' "$K")"
[ -n "$BASES" ] && [ -n "$MDIR" ] && [ -n "$KEYS" ] || { echo "FATAL: no mirror bases, folder or release keys in k2-root-proto" >&2; exit 1; }
SIGF="$IT/podman/podman-linux-$A.tar.gz.minisig"
got=""
for b in $BASES; do
	if curl -sSfL -o "$SIGF" "${b%/}/$MDIR/v$V/podman-linux-$A.tar.gz.minisig"; then got="${b%/}"; break; fi
done
[ -n "$got" ] || { echo "FATAL: no mirror gave podman-linux-$A.tar.gz.minisig ($BASES)" >&2; exit 1; }
WANT="Trusted comment: file:podman-linux-$A.tar.gz version:$V sha256:$SHA"
key=""
for k in $KEYS; do
	if out="$(minisign -V -P "$k" -m "$IT/podman/podman-linux-$A.tar.gz" -x "$SIGF" 2>&1)" && grep -qxF "$WANT" <<<"$out"; then key="$k"; break; fi
done
[ -n "$key" ] || { echo "FATAL: $SIGF from $got is not a release-key signature over '$WANT'" >&2; exit 1; }
echo "podman-linux-$A.tar.gz.minisig from $got: release key $key; $WANT"
file "$IT/bin/"*
BUILD
echo "== build in the VM =="
limactl shell "$VM" -- env OPT_LEVEL="$OPT_LEVEL" DEBUG="$DEBUG" JOBS="$JOBS" bash "$WORK/build.sh" 2>&1 | tee "$LOGS/build.log"
cp "$WORK"/cargo-*.log "$LOGS/"
# The daemon's extra environment (the suite puts it on the daemon's unit).
if [ -n "$DAEMON_MIN_STACK" ]; then echo "RUST_MIN_STACK=$DAEMON_MIN_STACK"; fi >"$WORK/it/daemon.env"
echo "== fresh boot, then the e2e as root =="
limactl stop "$VM" >/dev/null 2>&1 && limactl start --timeout "${VM_START_TIMEOUT:-30m}" "$VM" >/dev/null 2>&1
SUITE="$WORK/it/tests/apps_e2e_podman5.sh"
set +e
limactl shell "$VM" -- sudo bash "$SUITE" "$WORK/it" 2>&1 | tee "$LOGS/e2e.log"
rc=${PIPESTATUS[0]}
set -e
echo "e2e exit $rc (logs: $LOGS)"
[ "$rc" = 0 ] && [ "$BITE" = 1 ] || exit "$rc"

# The AA-1 bite: other's namespace is read from hello's pid, so the two
# "share" one; the suite must fail at that check, and nowhere earlier.
echo "== bite AA-1: hello's namespace compared with itself, in a fresh VM =="
limactl stop "$VM" >/dev/null 2>&1
HEAD_SUITE="$WORK/apps_e2e_podman5.sh.head"
git -C "$ROOT" show HEAD:tests/linux/apps_e2e_podman5.sh >"$HEAD_SUITE"
ORIG="$WORK/apps_e2e_podman5.sh.orig"
cp "$SUITE" "$ORIG"
cmp -s "$ORIG" "$HEAD_SUITE" || { echo "BITE AA-1: NOT RUN (the suite copy isn't HEAD's)"; exit 1; }
[ "$(grep -cF 'NO="$(readlink "/proc/$PO/ns/$ns")"' "$SUITE")" = 1 ] || { echo "BITE AA-1: NOT RUN (the namespace line isn't there once)"; exit 1; }
sed -i '' 's|NO="$(readlink "/proc/$PO/ns/$ns")"|NO="$(readlink "/proc/$PH/ns/$ns")"|' "$SUITE"
if ! grep -qF 'NO="$(readlink "/proc/$PH/ns/$ns")"' "$SUITE" || cmp -s "$SUITE" "$ORIG"; then
	cp "$ORIG" "$SUITE"
	echo "BITE AA-1: NOT RUN (the patch didn't apply)"
	exit 1
fi
diff "$ORIG" "$SUITE" | sed 's/^/    bite: /' || true
new_vm "$VMB" "$BITE_VM_MEM"
limactl shell "$VMB" -- sudo env DEBIAN_FRONTEND=noninteractive bash -c 'apt-get update -q >/dev/null && apt-get install -y -q --no-install-recommends python3 curl ca-certificates >/dev/null'
set +e
limactl shell "$VMB" -- sudo bash "$SUITE" "$WORK/it" 2>&1 | tee "$LOGS/bite-aa1.log"
brc=${PIPESTATUS[0]}
set -e
cp "$ORIG" "$SUITE"
cmp "$SUITE" "$HEAD_SUITE" || { echo "BITE AA-1: the suite copy was not restored"; exit 1; }
echo "bite: the suite copy is restored and equal to HEAD's"
if [ "$brc" != 0 ] && grep -q '^FAIL: hello and other share one pid namespace' "$LOGS/bite-aa1.log"; then
	echo "BITE AA-1: bit (exit $brc): $(grep -m1 '^FAIL: ' "$LOGS/bite-aa1.log")"
	exit 0
fi
echo "BITE AA-1: NOT BITTEN (exit $brc; first FAIL: $(grep -m1 '^FAIL: ' "$LOGS/bite-aa1.log" || echo none))"
exit 1

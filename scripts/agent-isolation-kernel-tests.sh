#!/usr/bin/env bash
# Agent Isolation M1: run the real-kernel tests
# (crates/k2-daemon/tests/agent_isolation_kernel_integration.rs) on THIS
# Linux box, inside a delegated systemd system unit (Delegate=yes,
# DelegateSubgroup=daemon), the shape box prep gives the daemon.
#
# Needs: Linux, cgroup v2, systemd 254+ (DelegateSubgroup), Landlock, sudo
# (to start the transient unit and turn lingering on; the tests run as you),
# curl, git, bash, tmux.
#
# The Unix-socket block tests need a user manager and the owner's tmux, as
# agent-isolation-b4-prerows.sh sets them up: lingering is turned on for
# this user (and put back as it was at the end), an owner tmux server runs
# at /tmp/tmux-<uid>/default for the run (killed at the end), and the unit
# gets K2_ISO_USER_BUS and K2_ISO_TMUX_SOCK.
#
# It lists the tests it will run first ("kernel tests to run: N") and
# passes only when the run ends "test result: ok. N passed; 0 failed;
# 0 ignored" with N above zero.
#
# usage: scripts/agent-isolation-kernel-tests.sh <artifact-dir> [test-filter]
#   <artifact-dir> holds: agent_isolation_kernel_integration (the test
#   binary), k2-daemon, k2-ptyd, k2-ptyd-test-agent, k2 (cli/k2), all built
#   for this box (debug profile: the daemon reads K2_PTYD_BIN only there).
# env: K2_ISO_TOOLCHAIN_HOME=<a home with .cargo and .rustup> turns on the
#   "cargo build inside the fence" step (default: $HOME when it has them).
set -euo pipefail
dir="$(cd "${1:?usage: $0 <artifact-dir> [filter]}" && pwd)"
filter="${2:-}"
for f in agent_isolation_kernel_integration k2-daemon k2-ptyd k2-ptyd-test-agent k2; do
    [ -x "$dir/$f" ] || { echo "missing or not executable: $dir/$f" >&2; exit 2; }
done
[ "$(uname -s)" = Linux ] || { echo "Linux only" >&2; exit 2; }
for t in loginctl tmux; do
    command -v "$t" >/dev/null || { echo "missing: $t (the Unix-socket block tests need it)" >&2; exit 2; }
done
grep -q landlock /sys/kernel/security/lsm || { echo "Landlock is not on in this kernel (lsm=)" >&2; exit 2; }
tc="${K2_ISO_TOOLCHAIN_HOME:-}"
if [ -z "$tc" ] && [ -d "$HOME/.cargo" ] && [ -d "$HOME/.rustup" ]; then tc="$HOME"; fi
path="/usr/local/bin:/usr/bin:/bin"
[ -n "$tc" ] && path="$tc/.cargo/bin:$path"
echo "box: $(hostname) · $(. /etc/os-release && echo "$PRETTY_NAME") · kernel $(uname -r) · $(systemctl --version | head -1)"
echo "LSMs: $(cat /sys/kernel/security/lsm)"
# What the kernel checks have loaded on this box (the experimental pack,
# protocol 23): printed before and after the run, so a log shows whether
# the run had them. From the kernel (bpftool, when installed) and the pins;
# the helper's own record says which programs it loaded.
kernel_checks_line() {
    local when="$1" pins progs="" devs="" rec
    # Nothing pinned (the checks off) or no k2b_* program is a normal answer,
    # not a failure: pipefail would otherwise end the run here (exit 2, silent).
    pins="$(sudo ls /sys/fs/bpf/k2 2>/dev/null | tr '\n' ' ' || true)"
    if command -v bpftool >/dev/null; then
        progs="$(sudo bpftool prog show 2>/dev/null | grep -oE 'name k2b_[a-z_]+' | sed 's/^name //' | sort | tr '\n' ' ' || true)"
        devs="$(sudo bpftool cgroup tree /sys/fs/cgroup/k2agents.slice 2>/dev/null | grep -c 'k2b_dev' || true)"
    fi
    rec="$(sudo cat /var/lib/k2-root-helper/agentbadge 2>/dev/null | python3 -c 'import json,sys
try:
    s = json.load(sys.stdin)
except Exception:
    print("no record"); sys.exit()
l = s.get("loaded") or {}
print("on" if s.get("on") else "off", "· loaded:", " ".join(sorted(l.get("links", {}))) + (" k2b_dev" if l.get("dev_tag") else "") if l else "none", "· enrolled scopes:", len(s.get("scopes") or {}))' 2>/dev/null || echo "no record")"
    echo "kernel checks ($when): pins: ${pins:-none} · programs in the kernel: ${progs:-${pins:+(no bpftool)}${pins:-none} } · k2b_dev on cgroups under k2agents.slice: ${devs:-n/a} · helper record: $rec"
}
kernel_checks_line "before the run"
# The M1b test runs against the persistent unit (agent-isolation-m1b-kernel-tests.sh);
# the B4 pre-rows test runs from agent-isolation-b4-prerows.sh.
args=(--ignored --test-threads=1 --nocapture --skip root_owned_agent_cgroups_refuse_a_sibling --skip b4_prerows_from_a_fenced_session --skip a2_fenced_regression_rows)
[ -n "$filter" ] && args=("$filter" "${args[@]}")
# The tests this run will run, from the binary itself (the same filter and
# skips): the pass line must name exactly this many.
want="$("$dir/agent_isolation_kernel_integration" --list "${args[@]}" 2>/dev/null | grep -c ': test$' || true)"
[ "$want" -gt 0 ] || { echo "no kernel tests to run (filter: ${filter:-none})" >&2; exit 2; }
echo "kernel tests to run: $want"
# The user manager and the owner's tmux for the Unix-socket block tests,
# as agent-isolation-b4-prerows.sh does, and put back at the end.
user="$(id -un)"; uid="$(id -u)"
tsock="/tmp/tmux-$uid/default"
linger_was="$(loginctl show-user "$user" -p Linger --value 2>/dev/null || echo no)"
log="$(mktemp)"
undo() {
    tmux -S "$tsock" kill-server 2>/dev/null || true
    if [ "$linger_was" = yes ]; then sudo loginctl enable-linger "$user"; else sudo loginctl disable-linger "$user"; fi
    rm -f "$log"
}
trap undo EXIT
sudo loginctl enable-linger "$user"
for _ in $(seq 1 50); do [ -S "/run/user/$uid/bus" ] && break; sleep 0.1; done
[ -S "/run/user/$uid/bus" ] || { echo "no user bus at /run/user/$uid/bus after enable-linger" >&2; exit 1; }
tmux -S "$tsock" kill-server 2>/dev/null || true
mkdir -p "/tmp/tmux-$uid" && chmod 700 "/tmp/tmux-$uid"
tmux -S "$tsock" new-session -d -s owner 'sleep 3600'
# One test (review T1) narrows the ephemeral port range for a moment and
# puts it back; the range must be the same after the run.
range_before="$(cat /proc/sys/net/ipv4/ip_local_port_range)"
set +e
sudo systemd-run --uid="$(id -u)" --gid="$(id -g)" \
    -p Delegate=yes -p DelegateSubgroup=daemon -p KillMode=process \
    --wait --pipe --collect --quiet \
    --setenv=HOME="$HOME" --setenv=USER="$(id -un)" --setenv=PATH="$path" \
    --setenv=K2_ISO_DAEMON_BIN="$dir/k2-daemon" \
    --setenv=K2_PTYD_BIN="$dir/k2-ptyd" \
    --setenv=K2_PTYD_TEST_AGENT="$dir/k2-ptyd-test-agent" \
    --setenv=K2_ISO_CLI="$dir/k2" \
    --setenv=K2_ISO_TOOLCHAIN_HOME="$tc" \
    --setenv=K2_ISO_USER_BUS="/run/user/$uid/bus" \
    --setenv=K2_ISO_TMUX_SOCK="$tsock" \
    --setenv=RUST_BACKTRACE=1 \
    "$dir/agent_isolation_kernel_integration" "${args[@]}" 2>&1 | tee "$log"
rc="${PIPESTATUS[0]}"
set -e
range_after="$(cat /proc/sys/net/ipv4/ip_local_port_range)"
kernel_checks_line "after the run"
if [ "$range_after" != "$range_before" ]; then
    echo "FAIL: the ephemeral port range changed: $range_before -> $range_after (putting it back)" >&2
    sudo sysctl -q -w "net.ipv4.ip_local_port_range=$range_before"
    exit 1
fi
[ "$rc" -eq 0 ] || exit "$rc"
if ! grep -Eq "^test result: ok\. $want passed; 0 failed; 0 ignored" "$log"; then
    echo "FAIL: expected $want kernel tests to pass: $(grep '^test result' "$log" || echo 'no test result line')" >&2
    exit 1
fi
exit 0

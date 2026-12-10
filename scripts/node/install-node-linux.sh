#!/usr/bin/env bash
# Turn this Linux machine into a K2 compute node (prd-k2-compute-nodes-v1 §8.3).
#
#   sudo k2-node setup [--private-home | --no-private-home] [--human USER]
#        [--allow-packages "libssl-dev pkg-config"] [--package-policy list|profiles|official] [--tools "node@22 rust@stable"]
#        [--remote-admin off|policy|full] [--no-job-wall]
#        [--vm-data-dir /srv/jailer]   (a microVM pool host: the root
#        executor waits for that volume's mount at boot, Wants= + After=)
#        [--controller https://you.k2.dev --enroll - --name NAME < code-file]
#        (--enroll - reads the code from stdin; K2_NODE_ENROLL_CODE works too)
#   (or: sudo scripts/node/install-node-linux.sh --binary ./k2-node …)
#
# Root is needed once: it creates the system user `k2node` (no login, no
# sudo), the group `k2nodectl` (the
# humans who may pause the node and edit its policy), the home
# /var/lib/k2node, the config dir /etc/k2-node, and the systemd unit
# `k2-node.service` (Delegate=yes for cgroup caps).
#
# Enrolling is optional here: without --enroll the node starts unenrolled
# and the machine's K2 (`k2 compute local enable`, Settings → Compute)
# or `k2-node request` enrolls it later, as the node user.
#
# Remote installs (SSH): one sudo call with the password on stdin, never
# in argv:  ssh host 'sudo -S -p "" /path/k2-node setup --no-private-home …' < pwfile
#
# It never touches the human's files, logins or keys (the private-home
# step is shown and asked, or set with a flag), and refuses when the node
# user's home holds K2 daemon files (someone runs K2 as that user).
set -euo pipefail
# Every step runs from / : started inside a home this script makes
# private, child processes running as k2node couldn't read their cwd.
# A relative --binary is the caller's: remember where they ran us from.
CALLER_DIR="$PWD"
cd /

NODE_USER="k2node"
JOB_USER="k2job"
HOME_DIR="/var/lib/k2node"
CONFIG_DIR="/etc/k2-node"
LIBEXEC="/usr/local/libexec"
UNIT="/etc/systemd/system/k2-node.service"
PKG_PATH_UNIT="/etc/systemd/system/k2-node-packages.path"
PKG_SERVICE_UNIT="/etc/systemd/system/k2-node-packages.service"
BINARY=""
CONTROLLER=""
ENROLL=""
NAME=""
HUMAN="${SUDO_USER:-}"
REENROLL=0
PRIVATE_HOME=""
ALLOW_PACKAGES=""
PACKAGE_POLICY=""
PACKAGE_RULE=1
TOOLS=""
REMOTE_ADMIN=""
NO_JOB_WALL=0
VM_DATA_DIR=""
ADMIN_STATE="/var/lib/k2-node-admin"
ADMIN_SOCKET="/run/k2-node-admin.sock"
ADMIN_SOCKET_UNIT="/etc/systemd/system/k2-node-admin.socket"
ADMIN_SERVICE_UNIT="/etc/systemd/system/k2-node-admin.service"
LABELS=()

die() { echo "install-node-linux: $*" >&2; exit 1; }
usage() { sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

while [ $# -gt 0 ]; do
    case "$1" in
        --binary) BINARY="${2:-}"; shift 2 ;;
        --controller) CONTROLLER="${2:-}"; shift 2 ;;
        --enroll) ENROLL="${2:-}"; shift 2 ;;
        --name) NAME="${2:-}"; shift 2 ;;
        --human) HUMAN="${2:-}"; shift 2 ;;
        --label) LABELS+=("--label" "${2:-}"); shift 2 ;;
        --reenroll) REENROLL=1; shift ;;
        --private-home) PRIVATE_HOME=1; shift ;;
        --no-private-home) PRIVATE_HOME=0; shift ;;
        --allow-packages) ALLOW_PACKAGES="${2:-}"; shift 2 ;;
        --package-policy) PACKAGE_POLICY="${2:-}"; shift 2 ;;
        --no-package-installs) PACKAGE_RULE=0; shift ;;
        --tools) TOOLS="${2:-}"; shift 2 ;;
        --remote-admin) REMOTE_ADMIN="${2:-}"; shift 2 ;;
        --no-job-wall) NO_JOB_WALL=1; shift ;;
        --vm-data-dir) VM_DATA_DIR="${2:-}"; shift 2 ;;
        -h|--help) usage ;;
        *) die "unknown argument: $1 (see --help)" ;;
    esac
done
case "$BINARY" in
    "" | /*) ;;
    *) BINARY="$CALLER_DIR/$BINARY" ;;
esac

# The enroll code off argv (2026-10-28; ps shows argv to every user):
# --enroll - reads one line from stdin; with no --enroll, a --controller
# install takes $K2_NODE_ENROLL_CODE. After reading it, stdin goes back to
# the terminal when there is one, so the questions below still get asked.
if [ "$ENROLL" = "-" ]; then
    IFS= read -r ENROLL || true
    ENROLL="${ENROLL%$'\r'}"
    [ -n "$ENROLL" ] || die "--enroll -: stdin was empty (pipe the code in: --enroll - < code-file)"
    if (exec </dev/tty) 2>/dev/null; then exec </dev/tty; fi
elif [ -z "$ENROLL" ] && [ -n "$CONTROLLER" ] && [ -n "${K2_NODE_ENROLL_CODE:-}" ]; then
    ENROLL="$K2_NODE_ENROLL_CODE"
fi
[ "$(uname -s)" = "Linux" ] || die "this is the Linux installer; on a Mac use install-node-macos.sh"
[ "$(id -u)" = "0" ] || die "run as root (sudo); root is needed once to create the node user and service.
  Over SSH: ssh host 'sudo -S -p \"\" $0 …' < password-file (the password never goes in argv)"
[ -n "$BINARY" ] && [ -x "$BINARY" ] || die "--binary must point at an executable k2-node"
"$BINARY" version >/dev/null || die "$BINARY doesn't run on this machine (wrong architecture? this is $(uname -m))"
command -v systemctl >/dev/null || die "systemd is required (no systemctl found)"
[ "$HUMAN" != "$NODE_USER" ] || die "--human must be a person's account, not $NODE_USER"
if [ -n "$HUMAN" ]; then
    id -u "$HUMAN" >/dev/null 2>&1 || die "--human $HUMAN is not a user here"
fi
case "$REMOTE_ADMIN" in ""|off|policy|full) ;; *) die "--remote-admin must be off, policy or full" ;; esac
if [ -n "$ENROLL" ] || [ -n "$CONTROLLER" ]; then
    [ -n "$ENROLL" ] && [ -n "$CONTROLLER" ] && [ -n "$NAME" ] || die "--enroll needs --controller and --name (mint a code with \`k2 compute node add <name>\` on the controller)"
fi

# CN25: never reuse an account that runs K2 itself.
if id -u "$NODE_USER" >/dev/null 2>&1; then
    existing_home="$(getent passwd "$NODE_USER" | cut -d: -f6)"
    [ -n "$existing_home" ] && "$BINARY" check-home "$existing_home"
fi

# ── the human's home: shown and asked, never silent ──────────────────
HOME_STATUS="not checked (no --human)"
if [ -n "$HUMAN" ]; then
    human_home="$(getent passwd "$HUMAN" | cut -d: -f6)"
    if [ -d "$human_home" ]; then
        mode="$(stat -c %a "$human_home")"
        other=$(( 8#$mode & 8#005 ))
        if [ "$other" = "0" ]; then
            HOME_STATUS="$human_home is already private (mode $mode)"
        else
            echo "== $human_home is readable by other users (mode $mode)"
            echo "   Jobs run as $NODE_USER and could read anything there that is readable by everyone, e.g.:"
            for spot in .ssh .k2 .env .config .aws DevProjects projects src code; do
                [ -e "$human_home/$spot" ] && echo "     $human_home/$spot"
            done
            if [ -z "$PRIVATE_HOME" ]; then
                if [ -t 0 ]; then
                    printf "   Make %s private (chmod 700)? [Y/n] " "$human_home"
                    read -r answer
                    case "$answer" in n|N|no|NO) PRIVATE_HOME=0 ;; *) PRIVATE_HOME=1 ;; esac
                else
                    die "$human_home is readable by others: pass --private-home (chmod 700) or --no-private-home (leave it). Not a terminal, so I can't ask."
                fi
            fi
            if [ "$PRIVATE_HOME" = "1" ]; then
                chmod 700 "$human_home"
                HOME_STATUS="$human_home made private (was $mode, now 700)"
            else
                HOME_STATUS="$human_home left readable by others (mode $mode): jobs can read files there that are readable by everyone"
            fi
        fi
    fi
fi

run_as_node() {
    if command -v runuser >/dev/null; then
        (cd / && runuser -u "$NODE_USER" -- env -i HOME="$HOME_DIR" PATH=/usr/bin:/bin "$@")
    else
        (cd / && sudo -u "$NODE_USER" -H env -i HOME="$HOME_DIR" PATH=/usr/bin:/bin "$@")
    fi
}

NOLOGIN="$(command -v nologin || echo /usr/sbin/nologin)"

echo "== group k2nodectl and user $NODE_USER"
getent group k2nodectl >/dev/null || groupadd --system k2nodectl
if ! id -u "$NODE_USER" >/dev/null 2>&1; then
    useradd --system --user-group --home-dir "$HOME_DIR" --no-create-home \
        --shell "$NOLOGIN" --comment "K2 compute node" "$NODE_USER"
fi
if id -nG "$NODE_USER" | tr ' ' '\n' | grep -qx k2nodectl; then
    die "$NODE_USER must not be in k2nodectl (it would let jobs edit the owner's policy)"
fi
[ -n "$HUMAN" ] && usermod -aG k2nodectl "$HUMAN"

# The job wall (0.46.3): jobs run as $JOB_USER (no login, no home, its own
# group) in a sandboxed systemd unit the root executor starts, so a job
# can't read the node's key or state, /home or /root.
echo "== job user $JOB_USER"
if ! id -u "$JOB_USER" >/dev/null 2>&1; then
    useradd --system --user-group --home-dir /nonexistent --no-create-home \
        --shell "$NOLOGIN" --comment "K2 compute jobs" "$JOB_USER"
fi
for g in $(id -nG "$JOB_USER"); do
    case "$g" in
        "$JOB_USER") ;;
        *) die "$JOB_USER must be in no group but its own (it is in $g)" ;;
    esac
done

echo "== files"
install -d -m 0750 -o "$NODE_USER" -g k2nodectl "$HOME_DIR"
install -d -m 0755 -o "$NODE_USER" -g "$NODE_USER" "$HOME_DIR/log"
install -d -m 0755 "$LIBEXEC"
if [ "$(readlink -f "$BINARY")" != "$LIBEXEC/k2-node" ]; then
    install -m 0755 -o root -g root "$BINARY" "$LIBEXEC/k2-node.new"
    mv -f "$LIBEXEC/k2-node.new" "$LIBEXEC/k2-node"
fi
BIN="$LIBEXEC/k2-node"
# On PATH (0.46.6): `sudo k2-node …` failed with the binary only in
# libexec. A link, so it always runs what a node update swapped into
# libexec. A file there that isn't a link (a package's) is left alone.
PATH_LINK="/usr/local/bin/k2-node"
install -d -m 0755 /usr/local/bin
if [ -L "$PATH_LINK" ] || [ ! -e "$PATH_LINK" ]; then
    ln -sfn "$BIN" "$PATH_LINK"
else
    echo "  note: $PATH_LINK exists and is not a link; left alone (use $BIN)" >&2
fi
# A hand install starts the update history over: no stale `.prev` a
# remote rollback could go back to, no refused versions, no gate in
# flight from before (security reviews A-M2 / B-L4).
rm -f "$LIBEXEC/k2-node.prev" "$LIBEXEC/k2-node.bad" "$LIBEXEC/k2-node.new" "$ADMIN_STATE/update.json"
# 0.46.3 kept the restart mark in the group-writable config dir; it lives
# in /run/k2-node-admin now (root's).
rm -f "$CONFIG_DIR/node-update.json"
install -d -m 0700 -o root -g root "$ADMIN_STATE"
install -d -m 2775 -o root -g k2nodectl "$CONFIG_DIR"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
"$BIN" install-files --os linux --binary "$BIN" --home "$HOME_DIR" --config-dir "$CONFIG_DIR" \
    --user "$NODE_USER" --group "$NODE_USER" --out "$tmp" >/dev/null
for f in policy.toml control.toml; do
    [ -f "$CONFIG_DIR/$f" ] || install -m 0664 -o root -g k2nodectl "$tmp/$f" "$CONFIG_DIR/$f"
done
install -m 0644 -o root -g root "$tmp/k2-node.service" "$UNIT"

# The job user enters the node home (traverse only, an ACL; the home stays
# 0750 to everyone else) and jobs.toml turns the wall on. The executor
# checks systemd (≥ 245) itself; without it jobs run as $NODE_USER.
# On by default (Rosson 2026-10-24, Q5): setfacl comes from the acl
# package, installed here when missing; --no-job-wall is the explicit way out.
install_acl() {
    if command -v apt-get >/dev/null; then
        DEBIAN_FRONTEND=noninteractive apt-get install -y -q acl >/dev/null 2>&1 \
            || { apt-get update -q >/dev/null 2>&1 && DEBIAN_FRONTEND=noninteractive apt-get install -y -q acl >/dev/null 2>&1; }
    elif command -v dnf >/dev/null; then dnf install -y -q acl >/dev/null 2>&1
    elif command -v yum >/dev/null; then yum install -y -q acl >/dev/null 2>&1
    elif command -v pacman >/dev/null; then pacman -S --noconfirm --needed acl >/dev/null 2>&1
    elif command -v zypper >/dev/null; then zypper --non-interactive install acl >/dev/null 2>&1
    elif command -v apk >/dev/null; then apk add -q acl >/dev/null 2>&1
    fi
}
if [ "$NO_JOB_WALL" = "1" ]; then
    rm -f "$CONFIG_DIR/jobs.toml"
    # The owner's choice, where only root writes: an agent's wall.enable
    # then needs the owner's approval (A-L2 / B-L8).
    : > "$ADMIN_STATE/job-wall-off"
    WALL_STATUS="OFF (--no-job-wall): jobs run as $NODE_USER and can read its key; turn it on later: sudo k2-node setup, or k2 compute node wall <node> from your K2"
else
    if ! command -v setfacl >/dev/null; then
        echo "== installing the acl package (setfacl) for the job wall"
        install_acl || true
    fi
    command -v setfacl >/dev/null || die "the job wall needs setfacl (the acl package), and it couldn't be installed here. Install it and rerun, or pass --no-job-wall (jobs then run as $NODE_USER and can read its key)"
    setfacl -m "u:$JOB_USER:x" "$HOME_DIR" || die "setfacl on $HOME_DIR failed (does this filesystem support ACLs?). Fix it and rerun, or pass --no-job-wall"
    "$BIN" admin job-user "$JOB_USER" --config-dir "$CONFIG_DIR" >/dev/null
    rm -f "$ADMIN_STATE/job-wall-off"
    chown root:root "$CONFIG_DIR/jobs.toml"
    chmod 0644 "$CONFIG_DIR/jobs.toml"
    WALL_STATUS="on: jobs run as $JOB_USER in a sandboxed systemd unit (no node key or state, no /home or /root; network = none works)"
fi

# The human's K2 must reach the node now, not after a new login (group
# membership only applies to new logins): per-user ACLs on the config dir
# (pause, policy, enroll requests) and on the node home (status).
ACCESS_STATUS="no --human: only root can pause the node or edit its policy"
if [ -n "$HUMAN" ]; then
    if command -v setfacl >/dev/null && setfacl -m "u:$HUMAN:rwx" "$CONFIG_DIR" 2>/dev/null; then
        setfacl -m "u:$HUMAN:x" "$HOME_DIR"
        for f in policy.toml control.toml; do setfacl -m "u:$HUMAN:rw" "$CONFIG_DIR/$f"; done
        ACCESS_STATUS="$HUMAN can pause, edit policy and enroll from K2 now (ACLs; also in k2nodectl)"
    else
        ACCESS_STATUS="$HUMAN is in k2nodectl; K2 on this machine can manage the node after $HUMAN logs in again (no setfacl here)"
    fi
fi

# ── system packages: the owner's approved list + a root path unit ─────
# The node runs under NoNewPrivileges (no sudo, no setuid). A job that
# needs `sys:<name>` makes k2-node drop a request in
# $HOME_DIR/run/pkg-requests/; the root unit below installs only names on
# the root-owned /etc/k2-node-packages.toml and answers in
# /run/k2-node-packages/. k2node has no sudo at all.
PKG_STATUS="jobs can't install system packages (--no-package-installs)"
if [ "$PACKAGE_RULE" = "1" ]; then
    if [ -n "$ALLOW_PACKAGES" ]; then
        # shellcheck disable=SC2086
        "$BIN" packages allow $ALLOW_PACKAGES >/dev/null
    fi
    # The owner's package policy for this node's own server (protocol 7):
    # --package-policy sets it; a first enrol with none written yet gets
    # `official` (the distro's signed repos minus K2's deny list). A re-run
    # on an upgraded node changes nothing.
    if [ -n "$PACKAGE_POLICY" ]; then
        "$BIN" packages policy own "level=$PACKAGE_POLICY" >/dev/null
    elif [ -n "$CONTROLLER" ] && [ ! -e /etc/k2-node-package-policy.toml ]; then
        "$BIN" packages policy own level=official >/dev/null
    fi
    install -d -m 0755 -o "$NODE_USER" -g "$NODE_USER" "$HOME_DIR/run"
    install -d -m 0700 -o "$NODE_USER" -g "$NODE_USER" "$HOME_DIR/run/pkg-requests"
    cat > "$PKG_PATH_UNIT" <<EOF
# K2 compute node: install owner-approved system packages for jobs.
[Unit]
Description=K2 compute node package requests

[Path]
DirectoryNotEmpty=$HOME_DIR/run/pkg-requests

[Install]
WantedBy=paths.target
EOF
    cat > "$PKG_SERVICE_UNIT" <<EOF
# K2 compute node: answers package requests from k2node. Installs only
# names on /etc/k2-node-packages.toml (root-owned), never anything else.
[Unit]
Description=K2 compute node package installer (owner-approved list only)

[Service]
Type=oneshot
ExecStart=$BIN packages serve --home $HOME_DIR
RuntimeDirectory=k2-node-packages
RuntimeDirectoryMode=0755
RuntimeDirectoryPreserve=yes
EOF
    chmod 0644 "$PKG_PATH_UNIT" "$PKG_SERVICE_UNIT"
    approved="$("$BIN" packages list | sed -n 's/^approved: //p' | tr '\n' ' ')"
    PKG_STATUS="approved: ${approved:-(none)} — jobs install these on demand (k2-node-packages.path); approve more with: sudo $BIN packages allow <name>"
else
    rm -f "$PKG_PATH_UNIT" "$PKG_SERVICE_UNIT"
fi

# ── remote admin: the root executor (prd-k2-node-admin-v1) ───────────
# Your K2 server's agents can then look after this machine without SSH:
#   policy = (default) K2 keeps it updated and healthy: newer signed
#            k2-node builds, roll back, limits (widening needs your
#            approval), pause, the job wall
#   off    = they can only narrow limits (and read health)
#   full   = also owner-approved root actions, each one approved by you
# Raising it needs the machine's owner: here, or the owner's own K2 on
# this machine (Settings → Compute, also over K2 Connect); never an agent.
CURRENT_ADMIN=""
if [ -f "$CONFIG_DIR/admin.toml" ]; then
    CURRENT_ADMIN="$(sed -n 's/^remote_admin *= *"\(.*\)"/\1/p' "$CONFIG_DIR/admin.toml" | head -n 1)"
fi
if [ -z "$REMOTE_ADMIN" ] && [ -z "$CURRENT_ADMIN" ]; then
    # A first install: ask, `policy` preselected (Q4). A rerun keeps the
    # owner's earlier choice, `off` included (never a silent raise); pass
    # --remote-admin to change it.
    if [ -t 0 ]; then
        echo "== remote admin for this node"
        echo "   policy = K2 keeps this node updated and healthy: signed k2-node updates and"
        echo "            rollbacks, limits (widening needs your approval), pause, the job wall"
        echo "   off    = K2 can only narrow limits and read health; you update k2-node by hand"
        echo "   full   = also root actions, each approved by you (Touch ID / password) on your K2"
        while [ -z "$REMOTE_ADMIN" ]; do
            printf "   Remote admin level? [policy/off/full] (policy) "
            read -r answer || answer=""
            case "$answer" in
                "") REMOTE_ADMIN="policy" ;;
                policy|off|full) REMOTE_ADMIN="$answer" ;;
                *) echo "   type policy, off or full (or press Enter for policy)" ;;
            esac
        done
    else
        # Not a terminal, no flag, a first install: policy (Rosson
        # 2026-10-24). --remote-admin off opts out.
        REMOTE_ADMIN="policy"
    fi
fi
install -d -m 0700 -o root -g root "$ADMIN_STATE"
level_args=()
[ -n "$REMOTE_ADMIN" ] && level_args=(--level "$REMOTE_ADMIN")
vm_args=()
[ -n "$VM_DATA_DIR" ] && vm_args=(--vm-data-dir "$VM_DATA_DIR")
"$BIN" admin init --config-dir "$CONFIG_DIR" --home "$HOME_DIR" ${level_args[@]+"${level_args[@]}"} >/dev/null
chown root:root "$CONFIG_DIR/admin.toml"
chmod 0644 "$CONFIG_DIR/admin.toml"
"$BIN" admin install-files --os linux --binary "$BIN" --home "$HOME_DIR" --config-dir "$CONFIG_DIR" \
    --state-dir "$ADMIN_STATE" --socket "$ADMIN_SOCKET" --group "$NODE_USER" ${vm_args[@]+"${vm_args[@]}"} --out "$tmp" >/dev/null
install -m 0644 -o root -g root "$tmp/k2-node-admin.socket" "$ADMIN_SOCKET_UNIT"
install -m 0644 -o root -g root "$tmp/k2-node-admin.service" "$ADMIN_SERVICE_UNIT"

echo "== service"
systemctl daemon-reload
systemctl enable k2-node.service >/dev/null
systemctl enable k2-node-admin.socket >/dev/null
systemctl restart k2-node-admin.socket
systemctl stop k2-node-admin.service >/dev/null 2>&1 || true
if [ -f "$PKG_PATH_UNIT" ]; then
    systemctl enable --now k2-node-packages.path >/dev/null
else
    systemctl disable --now k2-node-packages.path >/dev/null 2>&1 || true
fi

if [ -n "$ENROLL" ]; then
    echo "== enroll"
    force=()
    [ "$REENROLL" = "1" ] && force=(--force)
    # The code goes to k2-node on stdin, never in its argv.
    run_as_node "$BIN" enroll --controller "$CONTROLLER" --enroll - --name "$NAME" \
        --home "$HOME_DIR" ${LABELS[@]+"${LABELS[@]}"} ${force[@]+"${force[@]}"} <<<"$ENROLL"
fi
# Enrolled now: let root pin the controller key it will check commands against.
if [ -f "$HOME_DIR/state/controller.json" ]; then
    "$BIN" admin pin --config-dir "$CONFIG_DIR" --home "$HOME_DIR" >/dev/null || true
fi
systemctl restart k2-node.service
sleep 2
systemctl --no-pager --lines=0 status k2-node.service >/dev/null 2>&1 || die "k2-node.service didn't start: journalctl -u k2-node -n 50"

# Everyone else's home (V16): shown, and made private only when asked.
open_homes="$("$BIN" admin homes --json 2>/dev/null || echo '[]')"
if [ "$open_homes" != "[]" ]; then
    echo "== home folders other users can read"
    "$BIN" admin homes || true
    if [ "$PRIVATE_HOME" != "0" ] && [ -t 0 ]; then
        printf "   Make these private too (chmod 700)? [y/N] "
        read -r answer
        case "$answer" in y|Y|yes) "$BIN" admin homes --fix --yes ;; esac
    fi
fi
open_homes="$("$BIN" admin homes --json 2>/dev/null || echo '[]')"
if [ "$open_homes" = "[]" ]; then
    HOMES_STATUS="every home under /home is private"
else
    HOMES_STATUS="some homes are readable by others: $BIN admin homes (fix: sudo $BIN admin homes --fix)"
fi

TOOLS_STATUS="none preinstalled (jobs install what they declare on demand)"
if [ -n "$TOOLS" ]; then
    echo "== toolchains: $TOOLS"
    # shellcheck disable=SC2086
    if run_as_node "$BIN" tools install --home "$HOME_DIR" $TOOLS; then
        TOOLS_STATUS="installed: $TOOLS"
    else
        TOOLS_STATUS="FAILED to install: $TOOLS (see above; retry: sudo -u $NODE_USER $BIN tools install $TOOLS)"
    fi
fi

if [ -f "$HOME_DIR/state/controller.json" ]; then
    ENROLL_STATUS="enrolled (confirm the code above on the controller if you haven't)"
else
    ENROLL_STATUS="not enrolled yet: k2 compute local enable --controller URL --enroll CODE --name NAME (as $HUMAN), or sudo -u $NODE_USER $BIN enroll …"
fi
cat <<EOF

Done.
  service:     k2-node.service (running as $NODE_USER)
  enrollment:  $ENROLL_STATUS
  home folder: $HOME_STATUS
  other homes: $HOMES_STATUS
  job wall:    $WALL_STATUS
  your access: $ACCESS_STATUS
  packages:    $PKG_STATUS
  toolchains:  $TOOLS_STATUS
  remote admin: $("$BIN" admin init --config-dir "$CONFIG_DIR" --home "$HOME_DIR" 2>&1) (k2-node-admin.socket)
  status:  $BIN status --home $HOME_DIR
  pause:   $BIN pause [--now]      (you are in k2nodectl after a new login; or use sudo)
  policy:  $BIN policy show | set cpu_cap_percent=50
  remove:  sudo $BIN uninstall
  admin:   sudo $BIN admin level off|policy|full   |   sudo $BIN admin audit
EOF

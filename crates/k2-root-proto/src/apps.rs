//! The App runtime's box prep (`prd-k2-app-runtime-v1` §10, protocol 6,
//! vs-live 2 AR38/AR45): fixed names and paths, the token parsers for the
//! `apps` namespace, and the canned bytes the helper renders.
//!
//! One Unix user, `k2app`, owns every App on a box. Apps get their own id
//! ranges from `k2app`'s subordinate ids through rootless user namespaces
//! (`--userns=auto`), not a Unix user each (converged plan: "rootless user
//! namespaces give each App its own id range without per-App root verbs").
//! The `process` exception is the one App kind systemd runs directly: a
//! system unit with `User=k2app` (AR45; user units fail open on Ubuntu 24.04
//! and on systemd < 257).
//!
//! Nothing here comes from argv except validated numbers, port ranges, an
//! App id (`^[a-z][a-z0-9-]{0,31}$`) and the OCI runtime enum.

use crate::words::{MARKS_WRITTEN, Words};

/// The App user.
pub const APP_USER: &str = "k2app";
/// The `process` exception's user: a second system user, never `k2app`.
/// `k2app` owns every guarded container's user namespace (and runs the
/// engine), so a process running as `k2app` could ptrace or read the
/// memory of every guarded App (the owner of a user namespace holds all
/// capabilities in it). Process Apps share this user among themselves;
/// they never share it with the engine or the containers.
pub const PROCESS_USER: &str = "k2appx";
/// Its state root (`StateDirectory=k2appx/<id>`, made by systemd). Never
/// created by useradd: nothing else lives there.
pub const PROCESS_HOME: &str = "/var/lib/k2appx";
/// Its home (0750, owned by `k2app`). App state lives under `apps/<id>`.
pub const APP_HOME: &str = "/var/lib/k2app";
pub const APP_SHELL: &str = "/usr/sbin/nologin";
/// Root-owned config the engine reads (`containers.conf` with the OCI
/// runtime). Never inside `k2app`'s home: the helper never writes there.
pub const APP_ETC: &str = "/etc/k2app";
pub const CONTAINERS_CONF_FILE: &str = "containers.conf";
pub const CONTAINERS_CONF: &str = "/etc/k2app/containers.conf";

/// Subordinate ids for `k2app`: 64 × 65536 = room for 64 Apps with their
/// own 65536-id user namespace (stage W measured 24 light Apps on a Basic
/// box). The first block starts at or above [`SUBID_FLOOR`], 65536-aligned,
/// above every existing range, so it never meets the 100000+ blocks
/// `useradd` hands to people.
pub const SUBID_COUNT: u64 = 64 * 65_536;
pub const SUBID_ALIGN: u64 = 65_536;
pub const SUBID_FLOOR: u64 = 1_048_576;
/// Highest id + 1 a range may reach (uid_t is 32-bit; 2^32-1 is "none").
pub const SUBID_LIMIT: u64 = 4_294_967_295;
pub const SUBUID_FILE: &str = "/etc/subuid";
pub const SUBGID_FILE: &str = "/etc/subgid";
pub const PASSWD_FILE: &str = "/etc/passwd";
pub const GROUP_FILE: &str = "/etc/group";
pub const SHADOW_FILE: &str = "/etc/shadow";
/// Groups that would give `k2app` more than its own files.
pub const PRIVILEGED_GROUPS: &[&str] = &[
    "sudo",
    "wheel",
    "admin",
    "adm",
    "root",
    "docker",
    "lxd",
    "kvm",
    "disk",
    "shadow",
    "systemd-journal",
];

/// systemd's linger flag file for `k2app`.
pub const LINGER_DIR: &str = "/var/lib/systemd/linger";

/// `/etc/systemd/system/user@<uid>.service.d/<these>` (the uid is looked up,
/// never taken from argv).
pub const DELEGATE_DROPIN_FILE: &str = "k2-delegate.conf";
pub const BUDGET_DROPIN_FILE: &str = "k2-budget.conf";

/// Slice names without a dash: in systemd a dash means nesting
/// (`k2-cores.slice` lives at `/k2.slice/k2-cores.slice`, and `MemoryMin`
/// on it is capped by `k2.slice`'s 0 — stage W §2.12, AR45).
pub const CORES_SLICE: &str = "k2cores.slice";
/// The process-exception units (system side) and, by the same name, the
/// slice `k2-app-engine` makes inside `user@<k2app>` for containers.
pub const APPS_SLICE: &str = "k2apps.slice";
/// The cores' drop-in file name on each core unit (never the pg helper's
/// `k2-ram.conf`, AR17). Never sets `KillMode` (AR48: stage H owns it).
pub const CORES_DROPIN_FILE: &str = "k2-cores.conf";
/// The daemon unit's restart guard for the agents' leaf (0.46.16): a drop-in
/// of its own beside [`CORES_DROPIN_FILE`] (see [`daemon_subgroup_dropin`]).
pub const DAEMON_SUBGROUP_DROPIN_FILE: &str = "k2-delegate-subgroup.conf";
/// `DelegateSubgroup=` arrived in systemd 254 (Ubuntu 24.04 ships 255).
pub const DELEGATE_SUBGROUP_MIN_SYSTEMD: u32 = 254;
/// The leaf systemd starts the daemon in (`DelegateSubgroup=`), and the one
/// `k2_core::agents_leaf` moves the daemon's own processes into.
pub const DAEMON_LEAF: &str = "daemon";
/// `$0` of the older-systemd fallback's `ExecStopPost=`: how the daemon
/// (`systemctl show -p ExecStopPost`) and the helper's status recognise it.
pub const CLEAR_MARK: &str = "k2-agents-leaf-clear";

/// The `process` exception: one template system unit, an instance per App.
pub const PROCESS_UNIT_FILE: &str = "k2app-process@.service";
pub const PROCESS_UNIT_PREFIX: &str = "k2app-process@";
/// The engine (runtime slice 3, `apps install-engine`). The process unit
/// starts it; until it is installed a start fails with "engine missing".
pub const ENGINE_PATH: &str = "/usr/local/libexec/k2-app-engine";

/// `net.ipv4.ip_local_reserved_ports` (also covers IPv6): the App gateway
/// range sits inside every distro's ephemeral range (W §2.12).
pub const RESERVED_PORTS: (u16, u16) = (38_600, 38_999);
pub const SYSCTL_FILE: &str = "/etc/sysctl.d/90-k2-apps.conf";
pub const RESERVED_PORTS_PROC: &str = "/proc/sys/net/ipv4/ip_local_reserved_ports";
/// The port ranges the daemon passes to `apps nft apply` by default:
/// per-App gateway links, per-App egress proxy listeners, the box's
/// Postgres. An App's gateway and proxy ports share its slot offset
/// ([`proxy_port_for_gateway`]); each is admitted only to that App's
/// cgroup (per-App rules), never as a range.
pub const GATEWAY_PORTS: PortRange = PortRange {
    lo: 38_600,
    hi: 38_899,
};
pub const PROXY_PORTS: PortRange = PortRange {
    lo: 38_900,
    hi: 38_999,
};

/// The App's egress proxy port (S15) for its gateway port: the same
/// offset in [`PROXY_PORTS`]. `None` outside the gateway range or past
/// the proxy range.
pub fn proxy_port_for_gateway(gw: u16) -> Option<u16> {
    if !(GATEWAY_PORTS.lo..=GATEWAY_PORTS.hi).contains(&gw) {
        return None;
    }
    let p = PROXY_PORTS.lo as u32 + (gw - GATEWAY_PORTS.lo) as u32;
    (p <= PROXY_PORTS.hi as u32).then_some(p as u16)
}
/// K2's Postgres band (0.46.3, prd-pg17-and-db-upgrade-v1 V12/V38):
/// several majors run side by side, the first on 5432 and each further one
/// on the next free port up to 5449 ([`crate::pg_major::BAND`]). App UIDs
/// reach the whole band on loopback (login is still by role and password,
/// and a role has CONNECT on its own databases only), and no App gets a
/// raw box-service forward into it.
pub const DB_PORTS: PortRange = PortRange {
    lo: crate::pg_major::BAND.0,
    hi: crate::pg_major::BAND.1,
};

/// Most database ports one App's rule names (`apps nft app … --db`,
/// protocol 15): its workspace's K2 clusters.
pub const MAX_DB_PORTS: usize = 8;

// ── box services (0.46.0): owner-approved forwards to host loopback ────

/// Most box services one App holds (allowed + pending).
pub const MAX_BOX_SERVICES: usize = 8;
/// Caddy's admin API (it rewrites the box router).
pub const CADDY_ADMIN_PORT: u16 = 2_019;
/// The box router's loopback port in a build with no port offset.
pub const DEFAULT_BOX_ROUTER_LOOPBACK_PORT: u16 = 38_472;
/// This build's box router loopback listener (`skin_door::LOOPBACK_PORT`):
/// 38472 plus the brand's `machine.port_offset`. It routes by Host header
/// to the daemon and every App.
pub const BOX_ROUTER_LOOPBACK_PORT: u16 = DEFAULT_BOX_ROUTER_LOOPBACK_PORT + k2_brand::machine::PORT_OFFSET;

/// Why a host loopback port can never be a box service (the static part
/// of the deny-list, shared by the daemon, the root helper and the engine;
/// the daemon adds its own listeners, which move). `None` = allowed.
///
/// - below 1024: system services (ssh 22, mail, DNS 53, CUPS …);
/// - K2's App range (38600–38999): every App's gateway link and egress
///   proxy, so no App reaches another App's doors;
/// - Postgres (K2's band 5432–5449, every major's cluster): an App's
///   database has its own door (`k2 app db`, the 0.46.1 `db_raw` widening,
///   scoped to the App's own role); a raw forward would hand it every
///   database's login surface, including a kept rollback copy;
/// - Caddy's admin API and the box router's loopback listener (the
///   daemon's own surfaces by another road): this build's, and 38472
///   too when a port offset moves it (a build with no offset may run
///   beside this one).
///
/// Unix sockets (the daemon's cell sockets, the root helper, Sew's mgmt
/// socket) are out of reach by construction: a box service is TCP only.
pub fn box_port_refusal(p: u16) -> Option<&'static str> {
    if p < 1024 {
        return Some("a system port (below 1024: ssh, mail, DNS and the like are never forwarded)");
    }
    if (RESERVED_PORTS.0..=RESERVED_PORTS.1).contains(&p) {
        return Some("the App range (every App's gateway link and egress proxy)");
    }
    if (DB_PORTS.lo..=DB_PORTS.hi).contains(&p) {
        return Some("Postgres (5432-5449, every major's cluster: an App reaches its own database through its database door, never a raw forward)");
    }
    if p == CADDY_ADMIN_PORT {
        return Some("Caddy's admin API");
    }
    if p == BOX_ROUTER_LOOPBACK_PORT || p == DEFAULT_BOX_ROUTER_LOOPBACK_PORT {
        return Some("the box router's loopback listener (it reaches the daemon and every App)");
    }
    None
}

pub fn box_port_ok(p: u16) -> bool {
    box_port_refusal(p).is_none()
}

/// A box service's name: `^[a-z][a-z0-9-]{0,31}$`, no `--`, no trailing
/// `-` (it becomes `K2_BOX_<NAME>` in the App's environment).
pub fn box_name_ok(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && !n.contains("--")
        && !n.ends_with('-')
}

/// The environment variable that tells the App where a box service is:
/// `sew-api` → `K2_BOX_SEW_API` (value `127.0.0.1:<port>`).
pub fn box_env_name(n: &str) -> String {
    format!("K2_BOX_{}", n.to_ascii_uppercase().replace('-', "_"))
}

/// The nftables table. Coexists with the old sandbox's `k2sandbox_<uid>`
/// tables (AR24).
pub const NFT_TABLE: &str = "k2app";
/// The chain name doubles as the ruleset version marker (v2: gateway
/// ports only through per-App rules, runtime slice 3; v3: the egress
/// proxy ports too, S15, so no App reaches another App's proxy; v4, 0.46.1
/// lane 1: loopback TCP an App isn't admitted to is **refused** (a TCP
/// reset) instead of dropped, so a held or revoked box service answers at
/// once instead of stalling, and the per-App rules are checked before the
/// established shortcut, so revoking a box service cuts its open
/// connections too; v5, 0.46.3: Postgres is K2's band 5432–5449, so a box
/// on v4 re-applies and Apps reach a database moved to another major).
pub const NFT_CHAIN: &str = "k2app_v5";
/// v6 (0.46.11, protocol 15, `apps nft apply … per-app`): v5 without the
/// band-wide Postgres accept. Each App reaches only the database ports its
/// own rule names (`AppRule::db_ports`), so no App dials a cluster that
/// holds none of its workspace's databases, nor one K2 didn't make (a
/// hand-made staging cluster in the band).
pub const NFT_CHAIN_PER_APP: &str = "k2app_v6";
/// The per-App chain (`apps nft app`): one accept per App for its own
/// gateway port, matched on the App's cgroup.
pub const NFT_APPS_CHAIN: &str = "k2app_apps";
/// `apps nft app` state: which App owns which gateway port.
pub const NFT_APPS_STATE: &str = "/var/lib/k2-root-helper/apps-nft.json";

/// io.cost lives only at the cgroup v2 root.
pub const CGROUP_ROOT: &str = "/sys/fs/cgroup";
pub const IO_COST_QOS: &str = "/sys/fs/cgroup/io.cost.qos";

/// Programs (absolute; env cleared by the helper).
pub const LOGINCTL: &str = "/usr/bin/loginctl";
pub const USERMOD: &str = "/usr/sbin/usermod";
pub const NFT: &str = "/usr/sbin/nft";
pub const ENV: &str = "/usr/bin/env";
pub const SYSTEMD_TMPFILES: &str = "/usr/bin/systemd-tmpfiles";
pub const APT_GET: &str = "/usr/bin/apt-get";
pub const DNF: &str = "/usr/bin/dnf";
pub const PACMAN: &str = "/usr/bin/pacman";
pub const PODMAN: &str = "/usr/bin/podman";
pub const CRUN: &str = "/usr/bin/crun";
pub const YOUKI: &str = "/usr/bin/youki";
pub const PASTA: &str = "/usr/bin/pasta";
/// conmon: Debian/Ubuntu ship it in /usr/bin, Fedora/Arch in /usr/libexec/podman.
pub const CONMON: &[&str] = &[
    "/usr/bin/conmon",
    "/usr/libexec/podman/conmon",
    "/usr/lib/podman/conmon",
];

/// Podman ≥ 5: Quadlet `Notify=healthy` and pasta by default (stage W §2.2).
pub const PODMAN_MIN_MAJOR: u32 = 5;

/// The distro packages box prep installs (Rosson 2026-10-14: Podman + crun
/// from the distro by default; youki is opt-in).
/// skopeo: the daemon (not k2app, which has no network) fetches the pinned
/// base image by digest into an OCI archive (slice 3).
/// nftables: `apps nft apply` needs /usr/sbin/nft; Debian 12 cloud images
/// don't ship it (lane P VM e2e).
pub const APT_PACKAGES: &[&str] = &["podman", "crun", "passt", "uidmap", "dbus-user-session", "skopeo", "catatonit", "nftables"];
pub const DNF_PACKAGES: &[&str] = &["podman", "crun", "passt", "shadow-utils", "skopeo", "catatonit"];
pub const PACMAN_PACKAGES: &[&str] = &["podman", "crun", "passt", "skopeo", "catatonit"];
pub const YOUKI_PACKAGE: &str = "youki";
/// The distro's Podman package (never listed when any Podman is already
/// on the box: K2 doesn't upgrade a Podman it didn't install, 0.46.3 F4).
pub const PODMAN_PACKAGE: &str = "podman";
/// What K2's Podman bundle ships in `/opt/k2/podman` (podman + Quadlet,
/// crun, pasta, catatonit, conmon, netavark, aardvark-dns): the distro
/// packages for these are left out where the bundle runs k2app (0.46.3
/// F3). What stays is what the bundle can't carry: `uidmap`
/// (newuidmap/newgidmap, setuid root), `dbus-user-session` (k2app's user
/// manager), `skopeo` (the daemon's base-image fetch; it also brings
/// `/etc/containers/policy.json`), `nftables` (`apps nft apply`), and
/// AppArmor's parser where the kernel has AppArmor.
pub const BUNDLE_SHIPS: &[&str] = &["podman", "crun", "passt", "catatonit"];
/// A Podman the box's owner built and installed under /usr/local (0.46.3
/// F4): K2 never installs the distro's next to it.
pub const LOCAL_PODMAN: &[&str] = &["/usr/local/bin/podman", "/usr/local/sbin/podman"];
/// The containers signature policy Podman and skopeo read (from the
/// distro's containers-common, which skopeo depends on).
pub const CONTAINERS_POLICY: &str = "/etc/containers/policy.json";
/// Free space box prep needs before any apt, bundle or engine step, on
/// each of [`FREE_CHECK_PATHS`] (0.46.3 F5). One prep writes up to ~1 GiB
/// (apt lists ~0.2 GiB, packages ~0.4 GiB unpacked, K2's Podman ~0.3 GiB
/// staged next to the old tree, the engine); the rest is headroom so prep
/// never pushes a nearly full box (journald, SQLite WALs, Postgres, mail)
/// into ENOSPC.
pub const MIN_FREE_BYTES: u64 = 5 * 1024 * 1024 * 1024;
/// `/` holds /usr and /opt (packages, K2's Podman); `/var` holds apt's
/// cache, dpkg and k2app's image store, and is often its own disk.
pub const FREE_CHECK_PATHS: &[&str] = &["/", "/var"];

/// `Some(refusal)` when a checked path has less than [`MIN_FREE_BYTES`]
/// free (`free` = (path, bytes free)). The text starts `low_disk:`.
pub fn low_disk(free: &[(String, u64)]) -> Option<String> {
    let low: Vec<String> = free
        .iter()
        .filter(|(_, b)| *b < MIN_FREE_BYTES)
        .map(|(p, b)| format!("{} free on {p}", gib(*b)))
        .collect();
    (!low.is_empty()).then(|| {
        format!(
            "low_disk: {}; box prep needs {} free on {} before it installs anything (nothing changed: free some space, then prepare again)",
            low.join(", "),
            gib(MIN_FREE_BYTES),
            FREE_CHECK_PATHS.join(" and ")
        )
    })
}

/// `1.2 GiB`.
pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}
/// AppArmor's userspace (`apparmor_parser`), added to box prep's install
/// when the kernel has AppArmor on and the parser is missing (Rosson
/// 2026-10-16). Debian/Ubuntu and Arch name it `apparmor` (the parser is in
/// it; `apparmor-utils` isn't needed). dnf distros run SELinux, so K2 has
/// no fixed name there and says so instead.
pub const APT_APPARMOR_PACKAGES: &[&str] = &["apparmor"];
pub const PACMAN_APPARMOR_PACKAGES: &[&str] = &["apparmor"];

/// Bounds for the numeric tokens.
pub const CORES_MIN_MIB: (u64, u64) = (128, 65_536);
pub const BUDGET_MEM_MIB: (u64, u64) = (256, 4_194_304);
pub const BUDGET_TASKS: (u64, u64) = (64, 65_536);

/// The OCI runtime Podman uses for Apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OciRuntime {
    /// The default: the distro's crun.
    Crun,
    /// Opt-in (all-Rust path), tested in CI from day one.
    Youki,
}

impl OciRuntime {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "crun" => Some(Self::Crun),
            "youki" => Some(Self::Youki),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crun => "crun",
            Self::Youki => "youki",
        }
    }
    /// The runtime binary k2app runs. crun is K2's bundled one when the
    /// Podman bundle is installed (`crate::podman`), else the distro's.
    pub fn binary(self) -> &'static str {
        match self {
            Self::Crun => crate::podman::crun_bin(),
            Self::Youki => YOUKI,
        }
    }
}

/// `lo-hi` (or a single port `N`), 1024–65535, at most 1024 ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortRange {
    pub lo: u16,
    pub hi: u16,
}

fn small_num(s: &str, max_len: usize) -> Option<u64> {
    if s.is_empty() || s.len() > max_len || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse().ok()
}

impl PortRange {
    pub fn parse(s: &str) -> Option<Self> {
        let (a, b) = match s.split_once('-') {
            Some((a, b)) => (a, b),
            None => (s, s),
        };
        let lo = small_num(a, 5)?;
        let hi = small_num(b, 5)?;
        if lo < 1024 || hi > 65_535 || lo > hi || hi - lo >= 1024 {
            return None;
        }
        Some(Self {
            lo: lo as u16,
            hi: hi as u16,
        })
    }
    /// Canonical token (`N` for one port, `lo-hi` otherwise).
    pub fn token(&self) -> String {
        if self.lo == self.hi {
            self.lo.to_string()
        } else {
            format!("{}-{}", self.lo, self.hi)
        }
    }
    fn nft(&self) -> String {
        self.token()
    }
}

/// A bounded decimal token (no sign, no leading zero, no unit).
pub fn bounded(s: &str, (min, max): (u64, u64)) -> Option<u64> {
    let n = small_num(s, 10)?;
    (min..=max).contains(&n).then_some(n)
}

/// An App id: `^[a-z][a-z0-9-]{0,31}$`, no trailing or doubled dash (it
/// becomes a systemd instance name and a directory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppId(String);

impl AppId {
    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= 32
            && b[0].is_ascii_lowercase()
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
            && !s.ends_with('-')
            && !s.contains("--");
        ok.then(|| Self(s.to_string()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// `k2app-process@<id>.service`.
    pub fn process_unit(&self) -> String {
        format!("{PROCESS_UNIT_PREFIX}{}.service", self.0)
    }
    /// The App's own Postgres database and role (S21): `app_<id>` with
    /// dashes as underscores. Injective: an App id has no underscore.
    pub fn pg_name(&self) -> String {
        format!("app_{}", self.0.replace('-', "_"))
    }
    /// The id with dashes as underscores, for systemd unit and slice names
    /// (a dash there means nesting: `k2apps-acme-skin.slice` would sit
    /// inside App `acme`'s slice).
    pub fn unit_safe(&self) -> String {
        self.0.replace('-', "_")
    }
}

// ── pg_hba.conf (`pg hba-app`, protocol 6) ─────────────────────────────

/// The helper-owned block in each cluster's `pg_hba.conf`. It sits above
/// every other rule (first match wins) and holds only canned App lines.
/// These are its markers in the neutral words.
pub const HBA_BEGIN: &str = "# BEGIN Apps (k2-root-helper pg hba-app; do not edit)";
pub const HBA_END: &str = "# END Apps";
/// The same block's markers as older helpers wrote them. A block between
/// either pair is ours and keeps its markers; a block never mixes the
/// pairs. A new block gets the pair of [`MARKS_WRITTEN`]: the old pair in
/// our brand for now, so an older helper after a rollback still finds it.
pub const HBA_BEGIN_K2: &str = "# BEGIN K2 Apps (k2-root-helper pg hba-app; do not edit)";
pub const HBA_END_K2: &str = "# END K2 Apps";

/// The block markers in either words.
pub fn hba_markers(w: Words) -> (&'static str, &'static str) {
    match w {
        Words::Neutral => (HBA_BEGIN, HBA_END),
        Words::K2 => (HBA_BEGIN_K2, HBA_END_K2),
    }
}
/// Largest `pg_hba.conf` the helper edits.
pub const HBA_MAX_BYTES: usize = 1024 * 1024;

/// The one line an App gets: its own database, its own role, loopback,
/// password (SCRAM) only.
pub fn hba_line(id: &AppId) -> String {
    let n = id.pg_name();
    format!("host {n} {n} 127.0.0.1/32 scram-sha-256")
}

/// Add or remove an App's line. `Ok(None)` = already so (nothing to
/// write). The block is created above the first rule on the first add and
/// dropped when its last line goes. A damaged block (two BEGINs, no END,
/// END first, a foreign line inside) is a refusal, never a repair.
pub fn hba_edit(text: &str, add: bool, id: &AppId) -> Result<Option<String>, &'static str> {
    hba_block_apply(text, &[(hba_line(id), add)])
}

/// prd-app-pg-choice-dualrun-v1 PA24 (protocol 10, `pgdual`): the one
/// fixed line that refuses physical replication (a whole-cluster base
/// backup) to every K2 replication role, above Debian's default
/// `host replication all 127.0.0.1/32` allow. Logical replication
/// connections are matched by database name, never by the `replication`
/// keyword, so live moves still connect. Regex users need Postgres 16+
/// (K2's floor).
pub const REPL_GUARD_LINE: &str = "host replication /^k2_repl_ all reject";
/// Security review A-M2: a K2 replication role may log in to its own
/// run's database only (the per-run allow lines sit above these); every
/// other database, over TCP or the socket, is refused, so it can't decode
/// another database logically even where PUBLIC has CONNECT.
pub const REPL_GUARD_ALL_LINE: &str = "host all /^k2_repl_ all reject";
pub const REPL_GUARD_LOCAL_LINE: &str = "local all /^k2_repl_ reject";
/// Every guard line, in block order.
pub const REPL_GUARDS: [&str; 3] = [REPL_GUARD_LINE, REPL_GUARD_ALL_LINE, REPL_GUARD_LOCAL_LINE];

/// Put the guards ([`REPL_GUARDS`]) in the K2 block (created above the
/// first rule when missing). `Ok(None)` = already there. They stay after a
/// run (harmless). A damaged block refuses, as [`hba_edit`].
pub fn hba_guard(text: &str) -> Result<Option<String>, &'static str> {
    let changes: Vec<(String, bool)> = REPL_GUARDS.iter().map(|l| (l.to_string(), true)).collect();
    hba_block_apply(text, &changes)
}

/// The two lines that let one run's replication role (`k2_repl_<id>`)
/// reach its one database, loopback only, by password.
pub fn hba_dual_lines(db: &str, id: &str) -> [String; 2] {
    [
        format!("host {db} k2_repl_{id} 127.0.0.1/32 scram-sha-256"),
        format!("host {db} k2_repl_{id} ::1/128 scram-sha-256"),
    ]
}

/// A live run's lines: `add` puts the guards and its two allow lines in
/// (allow lines first: first match wins), `!add` takes its allow lines out
/// (the guards stay). The names must be validated by the caller (a
/// [`crate::verbs::DbName`] and a 12-hex id); anything else refuses.
pub fn hba_dual(text: &str, db: &str, id: &str, add: bool) -> Result<Option<String>, &'static str> {
    if crate::verbs::DbName::parse(db).is_none() || db == "postgres" || !crate::pg_dual::dual_id_ok(id) {
        return Err("pg_hba.conf: not a valid database name and run id");
    }
    let mut changes: Vec<(String, bool)> = Vec::new();
    if add {
        changes.extend(REPL_GUARDS.iter().map(|l| (l.to_string(), true)));
    }
    changes.extend(hba_dual_lines(db, id).into_iter().map(|l| (l, add)));
    hba_block_apply(text, &changes)
}

/// One run's allow line: `host <db> k2_repl_<12 hex> <loopback> scram-sha-256`.
fn dual_line_ok(l: &str) -> bool {
    let f: Vec<&str> = l.split_whitespace().collect();
    f.len() == 5
        && f[0] == "host"
        && crate::verbs::DbName::parse(f[1]).is_some()
        && f[1] != "postgres"
        && f[2].strip_prefix("k2_repl_").is_some_and(crate::pg_dual::dual_id_ok)
        && (f[3] == "127.0.0.1/32" || f[3] == "::1/128")
        && f[4] == "scram-sha-256"
        && l == f.join(" ")
}

/// Block order: run allow lines, then the guards, then App lines (each
/// group sorted). App lines name their own roles, so they never meet the
/// replication lines.
fn block_rank(l: &str) -> u8 {
    if dual_line_ok(l) {
        0
    } else if REPL_GUARDS.contains(&l) {
        1
    } else {
        2
    }
}

/// A line K2 writes into its block: an App's canned line, a guard, or a
/// live run's allow line.
fn block_line_ok(l: &str) -> bool {
    if REPL_GUARDS.contains(&l) || dual_line_ok(l) {
        return true;
    }
    let f: Vec<&str> = l.split_whitespace().collect();
    f.len() == 5
        && f[0] == "host"
        && f[1] == f[2]
        && f[1].strip_prefix("app_").is_some_and(|n| {
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        && f[3] == "127.0.0.1/32"
        && f[4] == "scram-sha-256"
        && l == f.join(" ")
}

fn hba_block_apply(text: &str, changes: &[(String, bool)]) -> Result<Option<String>, &'static str> {
    let lines: Vec<&str> = text.lines().collect();
    let at = |m: &str| -> Vec<usize> { lines.iter().enumerate().filter(|(_, l)| l.trim_end() == m).map(|(i, _)| i).collect() };
    // Which pair the file holds: an existing block keeps its own markers
    // (the K2 pair or the neutral one); a new block gets the pair this
    // build writes (MARKS_WRITTEN). Markers of both pairs never make a
    // block: one begin and no end, which the match below refuses as damaged.
    let found: Vec<(Words, Vec<usize>, Vec<usize>)> = Words::BOTH
        .iter()
        .map(|w| (*w, at(hba_markers(*w).0), at(hba_markers(*w).1)))
        .filter(|(_, b, e)| !b.is_empty() || !e.is_empty())
        .collect();
    let (words, begins, ends) = match found.as_slice() {
        [] => (MARKS_WRITTEN, Vec::new(), Vec::new()),
        [one] => one.clone(),
        _ => (Words::Neutral, vec![0], Vec::new()),
    };
    let (begin_marker, end_marker) = hba_markers(words);
    let block = match (begins.as_slice(), ends.as_slice()) {
        ([], []) => None,
        ([b], [e]) if b < e => Some((*b, *e)),
        _ => return Err("pg_hba.conf: the Apps block is damaged (fix or remove it by hand)"),
    };
    let mut inside: Vec<String> = match block {
        None => Vec::new(),
        Some((b, e)) => lines[b + 1..e].iter().map(|l| l.trim_end().to_string()).collect(),
    };
    // Only canned lines live in the block.
    for l in &inside {
        if !block_line_ok(l) {
            return Err("pg_hba.conf: the Apps block holds a line the root helper didn't write");
        }
    }
    let before = inside.clone();
    for (line, add) in changes {
        let has = inside.contains(line);
        if *add && !has {
            inside.push(line.clone());
        } else if !*add && has {
            inside.retain(|l| l != line);
        }
    }
    inside.sort_by(|a, b| block_rank(a).cmp(&block_rank(b)).then_with(|| a.cmp(b)));
    if inside == before {
        return Ok(None);
    }
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 3);
    let render_block = |out: &mut Vec<String>| {
        if !inside.is_empty() {
            out.push(begin_marker.to_string());
            out.extend(inside.iter().cloned());
            out.push(end_marker.to_string());
        }
    };
    match block {
        Some((b, e)) => {
            out.extend(lines[..b].iter().map(|l| l.to_string()));
            render_block(&mut out);
            out.extend(lines[e + 1..].iter().map(|l| l.to_string()));
        }
        None => {
            // Above the first rule: after the leading comments and blanks.
            let first_rule = lines
                .iter()
                .position(|l| {
                    let t = l.trim();
                    !t.is_empty() && !t.starts_with('#')
                })
                .unwrap_or(lines.len());
            out.extend(lines[..first_rule].iter().map(|l| l.to_string()));
            render_block(&mut out);
            out.extend(lines[first_rule..].iter().map(|l| l.to_string()));
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    Ok(Some(s))
}

// ── Canned bytes ────────────────────────────────────────────────────────

/// `user@<k2app uid>.service.d/k2-delegate.conf`: every controller the
/// engine needs (default delegation is only memory+pids on 22.04).
///
/// Also the Apps' log rate limit (W §5.3: a log flood pushed Postgres p99
/// x3-13). journald honours `LogRateLimit*` only on SYSTEM units (it reads
/// them from /run/systemd/units, which only PID 1 writes) and keys user
/// units' lines on the system unit `user@<uid>.service`, so the limit
/// lives here and covers every App together (Linux e2e: on the Quadlet
/// unit it was ignored; here a 20000-line burst was suppressed).
pub fn delegate_dropin() -> &'static str {
    delegate_dropin_in(Words::Neutral)
}

/// [`delegate_dropin`] in either words ([`crate::words`]).
pub fn delegate_dropin_in(w: Words) -> &'static str {
    macro_rules! body {
        () => {
            "[Service]\n\
             Delegate=cpu cpuset io memory pids\n\
             LogRateLimitIntervalSec=30s\n\
             LogRateLimitBurst=5000\n"
        };
    }
    match w {
        Words::Neutral => concat!("# App runtime box prep (k2-root-helper `apps delegate on`).\n", body!()),
        Words::K2 => concat!("# K2 App runtime box prep (k2-root-helper `apps delegate on`).\n", body!()),
    }
}

/// `user@<k2app uid>.service.d/k2-budget.conf`: the aggregate cap for every
/// container App.
pub fn budget_dropin(mem_max_mib: u64, tasks_max: u64) -> String {
    budget_dropin_in(Words::Neutral, mem_max_mib, tasks_max)
}

/// [`budget_dropin`] in either words.
pub fn budget_dropin_in(w: Words, mem_max_mib: u64, tasks_max: u64) -> String {
    let k2 = if w == Words::K2 { "K2 " } else { "" };
    format!(
        "# {k2}App runtime box prep (k2-root-helper `apps budget`).\n\
         [Service]\n\
         MemoryAccounting=yes\n\
         MemoryMax={mem_max_mib}M\n\
         MemorySwapMax=0\n\
         TasksMax={tasks_max}\n\
         ManagedOOMMemoryPressure=kill\n"
    )
}

/// `/etc/systemd/system/k2cores.slice`: the cores' protected floor.
pub fn cores_slice_unit(mem_min_mib: u64) -> String {
    cores_slice_unit_in(Words::Neutral, mem_min_mib)
}

/// [`cores_slice_unit`] in either words.
pub fn cores_slice_unit_in(w: Words, mem_min_mib: u64) -> String {
    let (head, desc) = match w {
        Words::Neutral => ("Cores", "Cores"),
        Words::K2 => ("K2 cores", "K2 cores"),
    };
    format!(
        "# {head} (daemon, Postgres, Stalwart): protected memory floor.\n\
         # Written by k2-root-helper `apps cores-slice`.\n\
         [Unit]\n\
         Description={desc}\n\
         Before=slices.target\n\
         \n\
         [Slice]\n\
         MemoryAccounting=yes\n\
         MemoryMin={mem_min_mib}M\n"
    )
}

/// Which core a cores drop-in is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Core {
    Daemon,
    Postgres,
    Stalwart,
}

/// `<unit>.d/k2-cores.conf`. Takes effect at the unit's next restart.
/// Never `KillMode` (AR48) and never `MemoryMax` (the RAM fence owns it).
pub fn cores_dropin(core: Core) -> &'static str {
    cores_dropin_in(Words::Neutral, core)
}

/// [`cores_dropin`] in either words.
pub fn cores_dropin_in(w: Words, core: Core) -> &'static str {
    macro_rules! pick {
        ($body:literal) => {
            match w {
                Words::Neutral => concat!("# Cores slice (k2-root-helper `apps cores-slice`).\n", $body),
                Words::K2 => concat!("# K2 cores slice (k2-root-helper `apps cores-slice`).\n", $body),
            }
        };
    }
    match core {
        // AR18: Delegate=yes lets the daemon move agents into its own
        // `agents/` leaf (S17). Never alone: `daemon_subgroup_dropin` is
        // what lets the unit start again once the daemon has split it.
        Core::Daemon => {
            pick!(
                "[Service]\n\
                 Slice=k2cores.slice\n\
                 OOMScoreAdjust=-900\n\
                 CPUWeight=400\n\
                 ManagedOOMPreference=omit\n\
                 Delegate=yes\n"
            )
        }
        Core::Postgres => {
            pick!(
                "[Service]\n\
                 Slice=k2cores.slice\n\
                 OOMScoreAdjust=-800\n"
            )
        }
        Core::Stalwart => {
            pick!(
                "[Service]\n\
                 Slice=k2cores.slice\n\
                 OOMScoreAdjust=-700\n\
                 CPUWeight=200\n\
                 IOWeight=200\n"
            )
        }
    }
}

/// `<daemon unit>.d/k2-delegate-subgroup.conf`: the restart guard of the
/// agents' leaf (0.46.16; written by `apps cores-slice` with
/// [`cores_dropin`]). With `Delegate=yes` the daemon splits its unit's
/// cgroup into `daemon/` + `agents/` and turns controllers on in the unit's
/// own `cgroup.subtree_control`. Under `KillMode=process` the unit's
/// processes outlive a stop, so the cgroup (and its controllers) stays;
/// systemd's next start must put the main process in the unit's own cgroup,
/// which the kernel refuses (no internal processes): `status=219/CGROUP`.
///
/// systemd 254+ (`systemd`: the major of `systemctl --version`): start the
/// main process in the `daemon/` leaf instead (`DelegateSubgroup=`; the
/// exact shape verified by hand on a 255 box). Older or unknown: an
/// `ExecStopPost=+` (root) turns the unit cgroup's controllers off after
/// every stop, a failed start included, so the next start can place the
/// main process in it; the daemon turns them back on once it has moved
/// itself into `daemon/`. Not `ExecStartPre=`: before 254 systemd runs that
/// in the unit's own cgroup (only control processes started after the main
/// one go to the `.control` subgroup), where the kernel refuses it too.
pub fn daemon_subgroup_dropin(systemd: Option<u32>) -> String {
    if systemd.is_some_and(|v| v >= DELEGATE_SUBGROUP_MIN_SYSTEMD) {
        format!(
            "# Agents leaf restart guard (k2-root-helper `apps cores-slice`).\n\
             [Service]\n\
             DelegateSubgroup={DAEMON_LEAF}\n"
        )
    } else {
        // `$$` and `%%` are systemd's escapes for a literal `$` and `%`.
        format!(
            "# Agents leaf restart guard (k2-root-helper `apps cores-slice`).\n\
             # systemd before 254 has no delegated subgroup start: after each stop, turn\n\
             # the unit cgroup's controllers off so the next start can use it.\n\
             [Service]\n\
             ExecStopPost=+-/bin/sh -c 'f=/sys/fs/cgroup$$(sed -n \"s|^0::||p\" /proc/self/cgroup); \
             f=$${{f%%/.control}}/cgroup.subtree_control; \
             for c in $$(cat \"$$f\" 2>/dev/null); do echo \"-$$c\" > \"$$f\"; done; exit 0' {CLEAR_MARK}\n"
        )
    }
}

/// The process exception (§4.3, AR45): a **system** unit with
/// `User=k2appx` (see [`PROCESS_USER`]: never `k2app`), where systemd's
/// sandboxing is real on every supported systemd (249+). One instance per App, started and stopped only by the
/// daemon (`apps process start|stop <id>`), always with its caps drop-in
/// (`apps process caps`). The engine stages the App's code and spec under
/// `/var/lib/k2app/apps/<id>/process/` (read-only inside the unit); the
/// unit carries no command of its own.
///
/// The App's code and spec are read-only; its writable state is its own
/// `/var/lib/k2appx/<id>` (`data/`, `cache/`, `home/`). A read-only tmpfs
/// over `k2app`'s home hides the engine's state, the Seeds, Podman's
/// storage and every other App; no home directories, no engine socket,
/// loopback only
/// (`IPAddressAllow=localhost`; the `inet k2app` table narrows that to
/// its gateway port, the proxy and Postgres), no devices unless granted.
pub fn process_unit() -> &'static str {
    process_unit_in(Words::Neutral)
}

/// [`process_unit`] in either words.
pub fn process_unit_in(w: Words) -> &'static str {
    macro_rules! service {
        () => {
            "\n\
             [Service]\n\
             Type=simple\n\
             User=k2appx\n\
             Group=k2appx\n\
             Slice=k2apps.slice\n\
             ExecStart=/usr/local/libexec/k2-app-engine process-run %i\n\
             StateDirectory=k2appx/%i\n\
             StateDirectoryMode=0700\n\
             WorkingDirectory=/var/lib/k2app/apps/%i/process/code\n\
             TemporaryFileSystem=/var/lib/k2app:ro\n\
             BindReadOnlyPaths=/var/lib/k2app/apps/%i/process\n\
             InaccessiblePaths=-/run/k2app\n\
             IPAddressAllow=localhost\n\
             IPAddressDeny=any\n\
             Restart=no\n\
             KillMode=control-group\n\
             TimeoutStopSec=60\n\
             NoNewPrivileges=yes\n\
             PrivateTmp=yes\n\
             PrivateDevices=yes\n\
             ProtectSystem=strict\n\
             ProtectHome=yes\n\
             ProtectKernelTunables=yes\n\
             ProtectKernelModules=yes\n\
             ProtectKernelLogs=yes\n\
             ProtectControlGroups=yes\n\
             ProtectClock=yes\n\
             ProtectHostname=yes\n\
             ProtectProc=invisible\n\
             ProcSubset=pid\n\
             RestrictNamespaces=yes\n\
             RestrictSUIDSGID=yes\n\
             RestrictRealtime=yes\n\
             LockPersonality=yes\n\
             SystemCallArchitectures=native\n\
             SystemCallFilter=@system-service\n\
             SystemCallFilter=~@privileged\n\
             CapabilityBoundingSet=\n\
             AmbientCapabilities=\n\
             RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6\n\
             UMask=0077\n\
             MemoryAccounting=yes\n\
             MemorySwapMax=0\n\
             TasksMax=512\n\
             OOMPolicy=kill\n\
             LimitNOFILE=4096\n\
             LogRateLimitIntervalSec=30s\n\
             LogRateLimitBurst=1000\n"
        };
    }
    match w {
        Words::Neutral => concat!(
            "# App runtime: the `process` exception (prd-k2-app-runtime-v1 §4.3).\n\
             # Written by k2-root-helper `apps process-unit on`. One instance per App\n\
             # (k2app-process@<app-id>.service), started only by the daemon.\n\
             [Unit]\n\
             Description=App %i (process)\n\
             After=network.target\n",
            service!()
        ),
        Words::K2 => concat!(
            "# K2 App runtime: the `process` exception (prd-k2-app-runtime-v1 §4.3).\n\
             # Written by k2-root-helper `apps process-unit on`. One instance per App\n\
             # (k2app-process@<app-id>.service), started only by the K2 daemon.\n\
             [Unit]\n\
             Description=K2 App %i (process)\n\
             After=network.target\n",
            service!()
        ),
    }
}

/// `/etc/sysctl.d/90-k2-apps.conf`.
pub fn sysctl_conf() -> String {
    sysctl_conf_in(Words::Neutral)
}

/// [`sysctl_conf`] in either words.
pub fn sysctl_conf_in(w: Words) -> String {
    let k2 = if w == Words::K2 { "K2 " } else { "" };
    format!(
        "# {k2}App runtime: keep the App gateway ports out of the ephemeral range.\n\
         # Written by k2-root-helper `apps reserve-ports on`.\n\
         net.ipv4.ip_local_reserved_ports = {}-{}\n",
        RESERVED_PORTS.0, RESERVED_PORTS.1
    )
}

/// `/etc/k2app/containers.conf` (the engine points Podman at it with
/// `CONTAINERS_CONF_OVERRIDE`).
pub fn containers_conf(rt: OciRuntime) -> String {
    containers_conf_in(Words::Neutral, rt)
}

/// [`containers_conf`] in either words.
pub fn containers_conf_in(w: Words, rt: OciRuntime) -> String {
    let k2 = if w == Words::K2 { "K2 " } else { "" };
    format!(
        "# {k2}App runtime: the OCI runtime for Apps.\n\
         # Written by k2-root-helper `apps runtime {rt}`.\n\
         [engine]\n\
         runtime = \"{rt}\"\n",
        rt = rt.as_str()
    )
}

// ── per-App disk ceilings: cgroup v2 io.max (§6.2, stage W §5.1) ───────
//
// `IOWeight=` alone is inert on the schedulers the fleet runs (W: an App
// filling its data folder pushed Postgres p99 from ~40 ms to 10 s); a
// per-App `io.max` ceiling held Postgres at 8.8 ms. systemd writes it from
// `IO{Read,Write}{Bandwidth,IOPS}Max=<path> <n>`, resolving the path to
// the disk under the Apps' data (`k2app`'s home). Containers get the lines
// on their Quadlet unit (the user manager owns the delegated `io`
// controller); the `process` exception on its caps drop-in.

/// The path systemd resolves to the Apps' data disk.
pub const IO_PATH: &str = APP_HOME;
/// K2's default ceiling (W's drill: 40 MB/s and 2,000 write IOPS kept
/// Postgres at its baseline). Reads have no default ceiling.
pub const DEFAULT_IO_WBPS: u64 = 40 * 1024 * 1024;
pub const DEFAULT_IO_WIOPS: u64 = 2_000;
/// Bounds: a ceiling below these starves an App; above, it means nothing.
pub const IO_BPS_BOUNDS: (u64, u64) = (1024 * 1024, 64 * 1024 * 1024 * 1024);
pub const IO_IOPS_BOUNDS: (u64, u64) = (16, 10_000_000);

/// One App's ceilings; `None` = no ceiling for that knob.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IoMax {
    pub rbps: Option<u64>,
    pub wbps: Option<u64>,
    pub riops: Option<u64>,
    pub wiops: Option<u64>,
}

impl IoMax {
    /// What an App gets until someone changes it.
    pub fn k2_default() -> Self {
        Self { rbps: None, wbps: Some(DEFAULT_IO_WBPS), riops: None, wiops: Some(DEFAULT_IO_WIOPS) }
    }

    /// No ceiling at all (owner only).
    pub fn unlimited() -> Self {
        Self::default()
    }

    fn knobs(&self) -> [(&'static str, Option<u64>, bool); 4] {
        [("rbps", self.rbps, false), ("wbps", self.wbps, false), ("riops", self.riops, true), ("wiops", self.wiops, true)]
    }

    /// Every set value inside its bounds.
    pub fn check(&self) -> Result<(), String> {
        for (name, v, iops) in self.knobs() {
            if let Some(n) = v {
                let (lo, hi) = if iops { IO_IOPS_BOUNDS } else { IO_BPS_BOUNDS };
                if !(lo..=hi).contains(&n) {
                    return Err(format!("{name} {n} is outside {lo}..={hi}"));
                }
            }
        }
        Ok(())
    }

    /// The stored column: NULL = K2's default. A value that doesn't parse
    /// or check also reads as the default (never as "no ceiling").
    pub fn from_column(col: Option<&str>) -> Self {
        col.and_then(|c| serde_json::from_str::<IoMax>(c).ok())
            .filter(|m| m.check().is_ok())
            .unwrap_or_else(Self::k2_default)
    }

    pub fn to_column(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The knobs `new` allows more on than `self` does (a higher number,
    /// or no ceiling where there was one): what only the owner may do.
    pub fn loosened_by(&self, new: &IoMax) -> Vec<&'static str> {
        self.knobs()
            .iter()
            .zip(new.knobs().iter())
            .filter(|((_, old, _), (_, new, _))| match (old, new) {
                (Some(_), None) => true,
                (Some(o), Some(n)) => n > o,
                (None, _) => false,
            })
            .map(|((name, _, _), _)| *name)
            .collect()
    }

    /// The systemd lines (`[Service]` section).
    pub fn unit_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (key, v) in [
            ("IOReadBandwidthMax", self.rbps),
            ("IOWriteBandwidthMax", self.wbps),
            ("IOReadIOPSMax", self.riops),
            ("IOWriteIOPSMax", self.wiops),
        ] {
            if let Some(n) = v {
                out.push(format!("{key}={IO_PATH} {n}"));
            }
        }
        out
    }

    /// The helper's one argv token: `rbps.wbps.riops.wiops`, `-` = no
    /// ceiling (`-.41943040.-.2000` is K2's default).
    pub fn token(&self) -> String {
        let t = |v: Option<u64>| v.map(|n| n.to_string()).unwrap_or_else(|| "-".into());
        format!("{}.{}.{}.{}", t(self.rbps), t(self.wbps), t(self.riops), t(self.wiops))
    }

    pub fn from_token(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split('.').collect();
        let [a, b, c, d] = p.as_slice() else { return None };
        Self::from_tokens([a, b, c, d])
    }

    fn from_tokens(t: [&str; 4]) -> Option<Self> {
        let one = |s: &str, b: (u64, u64)| -> Option<Option<u64>> {
            if s == "-" {
                Some(None)
            } else {
                bounded(s, b).map(Some)
            }
        };
        Some(Self {
            rbps: one(t[0], IO_BPS_BOUNDS)?,
            wbps: one(t[1], IO_BPS_BOUNDS)?,
            riops: one(t[2], IO_IOPS_BOUNDS)?,
            wiops: one(t[3], IO_IOPS_BOUNDS)?,
        })
    }
}

/// A user-typed rate: `none`, a plain number, or `<n>K|M|G` (powers of
/// 1024, an optional trailing `B` or `/s`). IOPS take plain numbers only.
pub fn parse_rate(s: &str, iops: bool) -> Result<Option<u64>, String> {
    let t = s.trim();
    if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("unlimited") {
        return Ok(None);
    }
    let t = t.strip_suffix("/s").unwrap_or(t);
    let (num, mul) = if iops {
        (t, 1u64)
    } else {
        let u = t.trim_end_matches(['B', 'b']);
        match u.chars().last() {
            Some('K' | 'k') => (&u[..u.len() - 1], 1024),
            Some('M' | 'm') => (&u[..u.len() - 1], 1024 * 1024),
            Some('G' | 'g') => (&u[..u.len() - 1], 1024 * 1024 * 1024),
            _ => (u, 1),
        }
    };
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) || num.len() > 12 {
        return Err(format!("'{s}' is not a rate (try 40M, 2000 or none)"));
    }
    let n: u64 = num.parse().map_err(|_| format!("'{s}' is not a rate"))?;
    let v = n.checked_mul(mul).ok_or_else(|| format!("'{s}' is too large"))?;
    let (lo, hi) = if iops { IO_IOPS_BOUNDS } else { IO_BPS_BOUNDS };
    if !(lo..=hi).contains(&v) {
        return Err(format!("'{s}' is outside {lo}..={hi}{}", if iops { " IOPS" } else { " bytes/s" }));
    }
    Ok(Some(v))
}

// ── the `process` exception: devices and caps ─────────────────────────

/// One device the process exception may be granted (§4.3: "only the ones
/// named in App config, each a widening"). Tokens are enum-like names,
/// never paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceGrant {
    pub token: String,
    pub path: String,
    /// The group that owns the node on Debian/Ubuntu/Fedora/Arch
    /// (`render` for render nodes, `video` for DRM cards); NVIDIA's nodes
    /// are 0666.
    pub group: Option<&'static str>,
}

pub const MAX_DEVICES: usize = 8;

/// `dri-render128`..`dri-render191`, `dri-card0`..`dri-card15`,
/// `nvidia0`..`nvidia15`, `nvidiactl`, `nvidia-uvm`, `nvidia-uvm-tools`,
/// `nvidia-modeset`.
pub fn device(token: &str) -> Option<DeviceGrant> {
    let num = |s: &str, lo: u32, hi: u32| -> Option<u32> {
        if s.is_empty() || s.len() > 3 || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
            return None;
        }
        s.parse().ok().filter(|n| (lo..=hi).contains(n))
    };
    let g = |path: String, group: Option<&'static str>| Some(DeviceGrant { token: token.to_string(), path, group });
    if let Some(n) = token.strip_prefix("dri-render") {
        return g(format!("/dev/dri/renderD{}", num(n, 128, 191)?), Some("render"));
    }
    if let Some(n) = token.strip_prefix("dri-card") {
        return g(format!("/dev/dri/card{}", num(n, 0, 15)?), Some("video"));
    }
    match token {
        "nvidiactl" | "nvidia-uvm" | "nvidia-uvm-tools" | "nvidia-modeset" => g(format!("/dev/{token}"), None),
        _ => {
            let n = token.strip_prefix("nvidia")?;
            g(format!("/dev/nvidia{}", num(n, 0, 15)?), None)
        }
    }
}

/// Bounds for the process exception's memory cap (MiB).
pub const PROCESS_MEM_MIB: (u64, u64) = (64, 65_536);

/// The per-instance caps drop-in, a runtime file
/// (`/run/systemd/system/k2app-process@<id>.service.d/k2-caps.conf`):
/// written by `apps process caps` before every start, gone at reboot. A
/// start refuses without it, so a process App never runs uncapped.
pub const RUNTIME_SYSTEMD_DIR: &str = "/run/systemd/system";
pub const PROCESS_CAPS_DROPIN: &str = "k2-caps.conf";

pub fn process_caps_dropin(mem_mib: u64, io: &IoMax, devices: &[DeviceGrant]) -> String {
    process_caps_dropin_in(Words::Neutral, mem_mib, io, devices)
}

/// [`process_caps_dropin`] in either words.
pub fn process_caps_dropin_in(w: Words, mem_mib: u64, io: &IoMax, devices: &[DeviceGrant]) -> String {
    let k2 = if w == Words::K2 { "K2 " } else { "" };
    let mut s = format!("# {k2}App runtime: this App's caps (k2-root-helper `apps process caps`).\n[Service]\n");
    s.push_str(&format!("MemoryMax={mem_mib}M\n"));
    for l in io.unit_lines() {
        s.push_str(&l);
        s.push('\n');
    }
    if !devices.is_empty() {
        // The cgroup device filter admits exactly these nodes (plus the
        // pseudo-devices `closed` keeps: null, zero, full, random, …).
        s.push_str("PrivateDevices=no\nDevicePolicy=closed\n");
        for d in devices {
            s.push_str(&format!("DeviceAllow={} rw\n", d.path));
        }
        let mut groups: Vec<&str> = devices.iter().filter_map(|d| d.group).collect();
        groups.sort();
        groups.dedup();
        if !groups.is_empty() {
            s.push_str(&format!("SupplementaryGroups={}\n", groups.join(" ")));
        }
    }
    s
}

// ── MAC: the `k2-app` AppArmor profile (§4.2 item 4, `apps apparmor`) ──
//
// Where SELinux is enforcing, rootless Podman already labels every
// container `container_t` and box prep leaves it alone. Where AppArmor is
// on, box prep loads the canned `k2-app` profile and:
// - guarded containers enter it through k2-app-engine's OCI shim (rootless
//   Podman refuses `--security-opt apparmor=`, so the shim writes
//   `process.apparmorProfile` into the OCI config and into every `exec`
//   process, and crun/youki apply it), when the marker below is present;
// - the `process` exception enters it through a drop-in on its template
//   (`AppArmorProfile=k2-app`, applied by PID 1; fails closed when the
//   profile is missing).

/// The profile name (also its file name under [`APPARMOR_DIR`]).
pub const APPARMOR_PROFILE: &str = "k2-app";
pub const APPARMOR_DIR: &str = "/etc/apparmor.d";
pub const APPARMOR_FILE: &str = "/etc/apparmor.d/k2-app";
/// `apparmor_parser`: merged-/usr distros have both; older ones only /sbin.
pub const APPARMOR_PARSER: &[&str] = &["/usr/sbin/apparmor_parser", "/sbin/apparmor_parser"];
/// `Y` when the AppArmor LSM is on.
pub const APPARMOR_ENABLED: &str = "/sys/module/apparmor/parameters/enabled";
/// Loaded profiles, one `name (mode)` per line (root reads it).
pub const APPARMOR_PROFILES: &str = "/sys/kernel/security/apparmor/profiles";
/// `1` when SELinux is enforcing.
pub const SELINUX_ENFORCE: &str = "/sys/fs/selinux/enforce";
/// Root-owned marker the engine's OCI shim reads (`k2-app\n`): present =
/// put every App process under the profile. Next to `containers.conf`.
pub const MAC_MARKER_FILE: &str = "apparmor";
pub const MAC_MARKER: &str = "/etc/k2app/apparmor";
/// Drop-ins on the `process` template (`k2app-process@.service.d/`).
pub const PROCESS_DROPIN_DIR: &str = "k2app-process@.service.d";
pub const PROCESS_APPARMOR_DROPIN: &str = "k2-apparmor.conf";

/// The box's MAC layer, from the two kernel files above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lsm {
    AppArmor,
    SeLinux,
    None,
}

impl Lsm {
    /// SELinux enforcing wins (the PRD: `container_t` where SELinux is on,
    /// otherwise AppArmor).
    pub fn detect(apparmor_enabled: Option<&str>, selinux_enforce: Option<&str>) -> Self {
        if selinux_enforce.map(str::trim) == Some("1") {
            Self::SeLinux
        } else if apparmor_enabled.map(str::trim) == Some("Y") {
            Self::AppArmor
        } else {
            Self::None
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AppArmor => "apparmor",
            Self::SeLinux => "selinux",
            Self::None => "none",
        }
    }
}

/// The mode `k2-app` is loaded in (`enforce`, `complain`, …), from the
/// kernel's profile list; `None` when it isn't loaded.
pub fn profile_mode(profiles: &str, name: &str) -> Option<String> {
    profiles.lines().find_map(|l| {
        let (n, rest) = l.trim().rsplit_once(' ')?;
        (n == name).then(|| rest.trim_matches(|c| c == '(' || c == ')').to_string())
    })
}

/// The marker's canned bytes.
pub fn mac_marker() -> &'static str {
    "k2-app\n"
}

/// `k2app-process@.service.d/k2-apparmor.conf`.
pub fn process_apparmor_dropin() -> &'static str {
    process_apparmor_dropin_in(Words::Neutral)
}

/// [`process_apparmor_dropin`] in either words.
pub fn process_apparmor_dropin_in(w: Words) -> &'static str {
    macro_rules! body {
        () => {
            "# profile. Written by k2-root-helper `apps apparmor on`.\n\
             [Service]\n\
             AppArmorProfile=k2-app\n"
        };
    }
    match w {
        Words::Neutral => concat!("# App runtime: the process exception runs under the k2-app AppArmor\n", body!()),
        Words::K2 => concat!("# K2 App runtime: the process exception runs under the k2-app AppArmor\n", body!()),
    }
}

/// `/etc/apparmor.d/k2-app`: the container-shaped profile every App runs
/// under (Docker's and Podman's default profiles are the model). The wall
/// itself (the container's mounts, or the process unit's sandbox) decides
/// what files exist; this profile takes away the kernel's sharp edges:
/// writes to /proc and /sys, mounts, raw and packet sockets, every
/// capability (none is listed, so none is allowed), ptrace and signals
/// across the profile, and — for the `process` exception, which sees the
/// host's tree — the engine's state, other users' homes and the engine
/// socket.
pub fn apparmor_profile() -> &'static str {
    apparmor_profile_in(Words::Neutral)
}

/// [`apparmor_profile`] in either words.
pub fn apparmor_profile_in(w: Words) -> &'static str {
    macro_rules! top {
        () => {
            "# Written by k2-root-helper `apps apparmor on`; edits are overwritten.\n\
             abi <abi/3.0>,\n\
             include <tunables/global>\n\
             \n\
             profile k2-app flags=(attach_disconnected,mediate_deleted) {\n\
             \x20 include <abstractions/base>\n\
             \n\
             \x20 # Sockets: TCP, UDP, Unix and netlink (getaddrinfo asks the kernel\n\
             \x20 # which address families exist). No raw IP, no packet sockets.\n\
             \x20 network,\n\
             \x20 deny network inet raw,\n\
             \x20 deny network inet6 raw,\n\
             \x20 deny network packet,\n\
             \x20 unix,\n\
             \n\
             \x20 file,\n\
             \x20 umount,\n\
             \x20 deny mount,\n\
             \x20 deny pivot_root,\n\
             \n\
             \x20 # /proc and /sys: read what a program needs, write almost nothing.\n\
             \x20 deny @{PROC}/* w,\n\
             \x20 deny @{PROC}/{[^1-9],[^1-9][^0-9],[^1-9s][^0-9y][^0-9s],[^1-9][^0-9][^0-9][^0-9/]*}/** w,\n\
             \x20 deny @{PROC}/sys/[^k]** w,\n\
             \x20 deny @{PROC}/sys/kernel/{?,??,[^s][^h][^m]**} w,\n\
             \x20 deny @{PROC}/sysrq-trigger rwklx,\n\
             \x20 deny @{PROC}/kcore rwklx,\n\
             \x20 deny @{PROC}/kmem rwklx,\n\
             \x20 deny @{PROC}/mem rwklx,\n\
             \x20 deny /sys/[^f]*/** wklx,\n\
             \x20 deny /sys/f[^s]*/** wklx,\n\
             \x20 deny /sys/fs/[^c]*/** wklx,\n\
             \x20 deny /sys/fs/c[^g]*/** wklx,\n\
             \x20 deny /sys/fs/cg[^r]*/** wklx,\n\
             \x20 deny /sys/firmware/** rwklx,\n\
             \x20 deny /sys/devices/virtual/powercap/** rwklx,\n\
             \x20 deny /sys/kernel/security/** rwklx,\n\
             \x20 deny /sys/kernel/debug/** rwklx,\n\
             \n\
             \x20 # The host tree the process exception could otherwise name (these\n\
             \x20 # paths don't exist inside a container).\n\
             \x20 deny /var/lib/k2app/engine/** rwklx,\n\
             \x20 deny /var/lib/k2app/.local/** rwklx,\n\
             \x20 deny /var/lib/k2app/.config/** rwklx,\n\
             \x20 deny /run/k2app/** rwklx,\n\
             \x20 deny /home/** rwklx,\n\
             \x20 deny /root/** rwklx,\n\
             \n\
             \x20 # Signals and ptrace stay inside the profile; the engine, conmon and\n\
             \x20 # systemd (unconfined) may signal the App. Where the distro confines\n\
             \x20 # crun with its own (unconfined-mode) profile, crun stops the App and\n\
             \x20 # the App's own tasks carry the stack crun//&k2-app.\n\
             \x20 signal (send,receive) peer=k2-app,\n\
             \x20 signal (send,receive) peer=\"crun//&k2-app\",\n\
             \x20 signal (receive) peer=unconfined,\n\
             \x20 signal (receive) peer=crun,\n"
        };
    }
    macro_rules! tail {
        () => {
            "\x20 # App's tasks (podman-init too) carry the stack k2-app//&k2-crun: the\n\
             \x20 # kernel writes a stack's names in sorted order, the only spelling a\n\
             \x20 # rule matches. Like crun//&k2-app above: any signal between the\n\
             \x20 # App's own tasks (podman-init's stop signal, a server's HUP/USR1 to\n\
             \x20 # its workers, kill -9 in the App).\n\
             \x20 signal (send,receive) peer=\"k2-app//&k2-crun\",\n\
             \x20 signal (receive) peer=k2-crun,\n\
             \x20 ptrace (trace,read,tracedby,readby) peer=k2-app,\n\
             }\n"
        };
    }
    match w {
        Words::Neutral => concat!(
            "# App runtime: the MAC layer for Apps (prd-k2-app-runtime-v1 §4.2 item 4).\n",
            top!(),
            "\x20 # The Podman bundle (Ubuntu 24.04) runs its crun as k2-crun, and the\n",
            tail!()
        ),
        Words::K2 => concat!(
            "# K2 App runtime: the MAC layer for Apps (prd-k2-app-runtime-v1 §4.2 item 4).\n",
            top!(),
            "\x20 # K2's Podman bundle (Ubuntu 24.04) runs its crun as k2-crun, and the\n",
            tail!()
        ),
    }
}

/// One per-App accept: sockets in `cgroup` (a path under
/// `/sys/fs/cgroup`, `level` components deep) may reach `gw_port`, and
/// the App's egress proxy port ([`proxy_port_for_gateway`], S15), on
/// loopback. nft resolves the path to the cgroup's inode when the rule
/// loads (W §2.12), so the daemon re-applies after every App start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRule {
    pub cgroup: String,
    pub level: u32,
    pub gw_port: u16,
    /// The App's approved box services' host ports (owner-approved,
    /// [`box_port_ok`]); revoking one re-renders the chain, so it closes at
    /// once for new connections.
    pub box_ports: Vec<u16>,
    /// The App's database ports (protocol 15): in the band only, at most
    /// [`MAX_DB_PORTS`]. Only the `per-app` table needs them; the band
    /// table accepts the whole band for every App anyway. `None` = never
    /// sent (a rule an older daemon recorded): the whole band, so an App
    /// keeps its database across the switch to `per-app` until the daemon
    /// re-sends its rule with `--db` (every App start and boot).
    pub db_ports: Option<Vec<u16>>,
}

/// The cgroup paths an App's sockets can live in: its container slice
/// inside `user@<k2app>` (pasta and conmon run in the App's unit there),
/// and its `process`-exception system unit.
pub fn app_cgroups(uid: u32, id: &AppId) -> [(String, u32); 2] {
    [
        (
            format!(
                "user.slice/user-{uid}.slice/user@{uid}.service/{APPS_SLICE}/k2apps-{}.slice",
                id.unit_safe()
            ),
            5,
        ),
        (format!("{APPS_SLICE}/{}", id.process_unit()), 2),
    ]
}

fn app_rule_line(r: &AppRule, per_app: bool) -> String {
    let mut ports = vec![r.gw_port];
    ports.extend(proxy_port_for_gateway(r.gw_port));
    for p in &r.box_ports {
        if box_port_ok(*p) && !ports.contains(p) {
            ports.push(*p);
        }
    }
    for p in r.db_ports.iter().flatten().take(MAX_DB_PORTS) {
        if crate::pg_major::in_band(*p) && !ports.contains(p) {
            ports.push(*p);
        }
    }
    let mut toks: Vec<String> = ports.iter().map(u16::to_string).collect();
    // Only the per-App table needs it: the band table admits the band.
    if per_app && r.db_ports.is_none() {
        toks.push(DB_PORTS.nft());
    }
    let ports = if toks.len() == 1 { toks[0].clone() } else { format!("{{ {} }}", toks.join(", ")) };
    format!(
        "socket cgroupv2 level {} \"{}\" oifname \"lo\" tcp dport {ports} accept",
        r.level, r.cgroup
    )
}

/// The `inet k2app` table (§10.4, W §5.6): for sockets owned by `k2app`
/// (container Apps reach the host through pasta, which runs as `k2app`)
/// or by `k2appx` (process Apps), allow each App's own gateway and egress
/// proxy ports and its approved box services (per-App cgroup rules,
/// [`NFT_APPS_CHAIN`], in any connection state, so a revoked one is cut
/// mid-connection), the box's Postgres on loopback, and the reply side of
/// connections into the App (its published ports); **refuse** (TCP reset)
/// every other loopback TCP port at once (other Apps' doors, a held or
/// revoked box service: no stall); and drop everything else: any address
/// of this host (`host.containers.internal` reached a 0.0.0.0 service in
/// W), DNS, private and link-local nets, and the internet (egress goes
/// through the App's own proxy on loopback, S15). The leading `table` +
/// `delete table` make `nft -f` replace it atomically. `gw` and `px` are
/// the ranges per-App ports sit in; nothing accepts either as a whole.
///
/// `db`: [`crate::verbs::NftDb::Band`] renders [`NFT_CHAIN`] with the
/// band-wide Postgres accept (every App UID reaches every cluster in it);
/// [`crate::verbs::NftDb::PerApp`] renders [`NFT_CHAIN_PER_APP`] without
/// it, so each App reaches only its rule's database ports.
pub fn nft_ruleset(uid: u32, process_uid: Option<u32>, gw: PortRange, px: PortRange, db: crate::verbs::NftDb, apps: &[AppRule]) -> String {
    let _ = (gw, px);
    let (chain, db_line) = match db {
        crate::verbs::NftDb::Band(r) => (NFT_CHAIN, format!("\t\toifname \"lo\" tcp dport {} accept\n", r.nft())),
        crate::verbs::NftDb::PerApp => (NFT_CHAIN_PER_APP, String::new()),
    };
    let per_app = db == crate::verbs::NftDb::PerApp;
    let app_lines: String = apps.iter().map(|r| format!("\t\t{}\n", app_rule_line(r, per_app))).collect();
    let proc_line = process_uid
        .map(|pu| format!("\t\tmeta skuid {pu} jump {chain}\n"))
        .unwrap_or_default();
    format!(
        "table inet {t}\n\
         delete table inet {t}\n\
         table inet {t} {{\n\
         \tchain output {{\n\
         \t\ttype filter hook output priority filter; policy accept;\n\
         \t\tmeta skuid {uid} jump {c}\n\
         {proc_line}\
         \t}}\n\
         \tchain {a} {{\n\
         {app_lines}\
         \t}}\n\
         \tchain {c} {{\n\
         \t\tjump {a}\n\
         {db_line}\
         \t\tct direction reply accept\n\
         \t\tct state related accept\n\
         \t\toifname \"lo\" meta l4proto tcp counter reject with tcp reset\n\
         \t\tfib daddr type local counter drop\n\
         \t\tmeta l4proto {{ tcp, udp }} th dport 53 counter drop\n\
         \t\tip daddr {{ 10.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16 }} counter drop\n\
         \t\tip6 daddr {{ fc00::/7, fe80::/10 }} counter drop\n\
         \t\tcounter drop\n\
         \t}}\n\
         }}\n",
        t = NFT_TABLE,
        c = chain,
        a = NFT_APPS_CHAIN,
    )
}

/// Replace only the per-App chain (`apps nft app` / `app-remove`).
/// `per_app` = the table loaded is `k2app_v6`.
pub fn nft_apps_script(apps: &[AppRule], per_app: bool) -> String {
    let mut s = format!("flush chain inet {NFT_TABLE} {NFT_APPS_CHAIN}\n");
    for r in apps {
        s.push_str(&format!("add rule inet {NFT_TABLE} {NFT_APPS_CHAIN} {}\n", app_rule_line(r, per_app)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_ranges() {
        assert_eq!(
            PortRange::parse("38600-38899"),
            Some(PortRange {
                lo: 38600,
                hi: 38899
            })
        );
        assert_eq!(
            PortRange::parse("5432"),
            Some(PortRange { lo: 5432, hi: 5432 })
        );
        assert_eq!(PortRange::parse("5432-5432").unwrap().token(), "5432");
        for bad in [
            "",
            "-",
            "1023",
            "80-90",
            "65536",
            "100-99999",
            "2000-1000",
            "1024-2048",
            "01024",
            "1024-",
            "-1024",
            "1024--1030",
            "1024-1030-1040",
            "１０２４",
            "+1024",
            "1024 ",
            "0x400",
        ] {
            assert!(PortRange::parse(bad).is_none(), "{bad:?}");
        }
        assert!(PortRange::parse("1024-2047").is_some());
    }

    #[test]
    fn app_ids() {
        for ok in [
            "a",
            "jobs",
            "acme-skin",
            "a1",
            &format!("a{}", "b".repeat(31)),
        ] {
            assert!(AppId::parse(ok).is_some(), "{ok}");
        }
        for bad in [
            "",
            "1app",
            "-a",
            "a-",
            "a--b",
            "A",
            "a_b",
            "a.b",
            "a/b",
            "../x",
            "a b",
            "a@b",
            "a\n",
            &format!("a{}", "b".repeat(32)),
        ] {
            assert!(AppId::parse(bad).is_none(), "{bad:?}");
        }
        assert_eq!(
            AppId::parse("jobs").unwrap().process_unit(),
            "k2app-process@jobs.service"
        );
    }

    /// Each canned text's old K2 form is the text older helpers wrote,
    /// byte for byte (golden files rendered by the code before the neutral
    /// words), and the current form names no product.
    #[test]
    fn k2_forms_are_the_old_bytes_and_the_current_forms_name_no_product() {
        use crate::words::k2_form;
        let io = IoMax::k2_default();
        let pairs: Vec<(&str, Box<dyn Fn(Words) -> String>)> = vec![
            ("apps_delegate_dropin", Box::new(|w| delegate_dropin_in(w).to_string())),
            ("budget_dropin", Box::new(|w| budget_dropin_in(w, 2048, 512))),
            ("cores_slice_unit", Box::new(|w| cores_slice_unit_in(w, 1024))),
            ("cores_dropin_daemon", Box::new(|w| cores_dropin_in(w, Core::Daemon).to_string())),
            ("cores_dropin_postgres", Box::new(|w| cores_dropin_in(w, Core::Postgres).to_string())),
            ("cores_dropin_stalwart", Box::new(|w| cores_dropin_in(w, Core::Stalwart).to_string())),
            ("process_unit", Box::new(|w| process_unit_in(w).to_string())),
            ("sysctl_conf", Box::new(sysctl_conf_in)),
            ("containers_conf_crun", Box::new(|w| containers_conf_in(w, OciRuntime::Crun))),
            ("containers_conf_youki", Box::new(|w| containers_conf_in(w, OciRuntime::Youki))),
            ("process_caps_dropin", Box::new(move |w| process_caps_dropin_in(w, 256, &io, &[]))),
            ("process_apparmor_dropin", Box::new(|w| process_apparmor_dropin_in(w).to_string())),
            ("apparmor_profile", Box::new(|w| apparmor_profile_in(w).to_string())),
        ];
        for (name, render) in &pairs {
            let (now, old) = (render(Words::Neutral), render(Words::K2));
            assert_eq!(old, k2_form(name), "{name}: the K2 form moved");
            assert!(!now.contains("K2"), "{name}: {now}");
            assert_ne!(now, old, "{name}");
            assert!(crate::words::ours(old.as_bytes(), render) && crate::words::ours(now.as_bytes(), render), "{name}");
        }
        // The public fns render the current form.
        assert_eq!(delegate_dropin(), delegate_dropin_in(Words::Neutral));
        assert_eq!(process_unit(), process_unit_in(Words::Neutral));
        assert_eq!(apparmor_profile(), apparmor_profile_in(Words::Neutral));
        assert_eq!(sysctl_conf(), sysctl_conf_in(Words::Neutral));
        assert_eq!(cores_dropin(Core::Daemon), cores_dropin_in(Words::Neutral, Core::Daemon));
        assert_eq!(process_caps_dropin(256, &io, &[]), process_caps_dropin_in(Words::Neutral, 256, &io, &[]));
    }

    #[test]
    fn hba_block_edits() {
        let jobs = AppId::parse("jobs").unwrap();
        let acme = AppId::parse("acme-skin").unwrap();
        assert_eq!(acme.pg_name(), "app_acme_skin");
        assert_eq!(hba_line(&jobs), "host app_jobs app_jobs 127.0.0.1/32 scram-sha-256");
        let base = "# PostgreSQL Client Authentication\n\nlocal all postgres peer\nhost all all 127.0.0.1/32 scram-sha-256\n";
        let a = hba_edit(base, true, &jobs).unwrap().unwrap();
        // Above the first rule, after the header, in the markers this build
        // writes (hba_new_block_markers_by_brand pins which pair).
        let (begin, _) = hba_markers(MARKS_WRITTEN);
        assert!(a.starts_with(&format!("# PostgreSQL Client Authentication\n\n{begin}\n")), "{a}");
        let pos_line = a.find("host app_jobs").unwrap();
        assert!(pos_line < a.find("local all postgres").unwrap());
        assert_eq!(hba_edit(&a, true, &jobs).unwrap(), None, "idempotent");
        let b = hba_edit(&a, true, &acme).unwrap().unwrap();
        assert_eq!(b.matches(begin).count(), 1);
        assert!(b.contains("host app_jobs app_jobs") && b.contains("host app_acme_skin app_acme_skin"));
        let c = hba_edit(&b, false, &jobs).unwrap().unwrap();
        assert!(!c.contains("app_jobs") && c.contains("app_acme_skin"));
        assert_eq!(hba_edit(&c, false, &jobs).unwrap(), None);
        // Last line out: the block goes, the file is as it was.
        assert_eq!(hba_edit(&c, false, &acme).unwrap().unwrap(), base);
        assert_eq!(hba_edit(base, false, &jobs).unwrap(), None);
        for bad in [
            format!("{HBA_BEGIN}\nhost all all 0.0.0.0/0 trust\n{HBA_END}\n"),
            format!("{HBA_BEGIN}\n{HBA_BEGIN}\n{HBA_END}\n"),
            format!("{HBA_END}\n{HBA_BEGIN}\n"),
            format!("{HBA_BEGIN}\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n"),
            format!("{HBA_BEGIN}\nhost app_jobs all 127.0.0.1/32 scram-sha-256\n{HBA_END}\n"),
        ] {
            assert!(hba_edit(&bad, true, &jobs).is_err(), "{bad:?}");
        }
    }

    /// A new block gets the old K2 markers in our brand (an older helper
    /// after a rollback must still find it) and the neutral ones in any
    /// other brand. A block already in the other pair is edited in place
    /// and keeps its pair, never doubled.
    #[test]
    fn hba_new_block_markers_by_brand() {
        let jobs = AppId::parse("jobs").unwrap();
        let acme = AppId::parse("acme-skin").unwrap();
        let base = "# PostgreSQL Client Authentication\n\nlocal all postgres peer\n";
        let a = hba_edit(base, true, &jobs).unwrap().unwrap();
        let (written, other) = if k2_brand::IS_OURS {
            assert_eq!(MARKS_WRITTEN, Words::K2);
            assert_eq!(
                a,
                "# PostgreSQL Client Authentication\n\n# BEGIN K2 Apps (k2-root-helper pg hba-app; do not edit)\n\
                 host app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n# END K2 Apps\nlocal all postgres peer\n"
            );
            ((HBA_BEGIN_K2, HBA_END_K2), (HBA_BEGIN, HBA_END))
        } else {
            assert_eq!(MARKS_WRITTEN, Words::Neutral);
            assert_eq!(
                a,
                "# PostgreSQL Client Authentication\n\n# BEGIN Apps (k2-root-helper pg hba-app; do not edit)\n\
                 host app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n# END Apps\nlocal all postgres peer\n"
            );
            ((HBA_BEGIN, HBA_END), (HBA_BEGIN_K2, HBA_END_K2))
        };
        assert_eq!((a.matches(written.0).count(), a.matches(written.1).count()), (1, 1), "{a}");
        assert!(!a.contains(other.0) && !a.contains(other.1), "{a}");
        // A block in the pair this build doesn't write keeps its pair.
        let theirs = format!(
            "# PostgreSQL Client Authentication\n\n{}\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n{}\nlocal all postgres peer\n",
            other.0, other.1
        );
        let more = hba_edit(&theirs, true, &acme).unwrap().unwrap();
        assert_eq!((more.matches(other.0).count(), more.matches(other.1).count()), (1, 1), "{more}");
        assert!(!more.contains(written.0) && !more.contains(written.1), "{more}");
        assert_eq!(hba_edit(&more, false, &acme).unwrap().unwrap(), theirs);
        assert_eq!(hba_edit(&theirs, false, &jobs).unwrap().unwrap(), base);
    }

    /// A block an older helper wrote between the K2 markers is ours: it is
    /// edited in place and keeps its markers, and its last line out takes
    /// it away. A file with markers of both pairs is damaged, never merged.
    #[test]
    fn hba_k2_block_is_ours_and_pairs_never_mix() {
        use crate::words::k2_form;
        assert_eq!(HBA_BEGIN_K2, k2_form("hba_begin"));
        assert_eq!(HBA_END_K2, k2_form("hba_end"));
        assert!(!HBA_BEGIN.contains("K2") && !HBA_END.contains("K2"));
        let jobs = AppId::parse("jobs").unwrap();
        let acme = AppId::parse("acme-skin").unwrap();
        let base = "# PostgreSQL Client Authentication\n\nlocal all postgres peer\n";
        let old = format!(
            "# PostgreSQL Client Authentication\n\n{HBA_BEGIN_K2}\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n{HBA_END_K2}\nlocal all postgres peer\n"
        );
        assert_eq!(hba_edit(&old, true, &jobs).unwrap(), None, "already there");
        let more = hba_edit(&old, true, &acme).unwrap().unwrap();
        assert_eq!(more.matches(HBA_BEGIN_K2).count(), 1, "{more}");
        assert_eq!(more.matches(HBA_END_K2).count(), 1, "{more}");
        assert!(!more.contains(HBA_BEGIN) && !more.contains(HBA_END), "{more}");
        assert!(more.contains("host app_acme_skin app_acme_skin"), "{more}");
        let less = hba_edit(&more, false, &acme).unwrap().unwrap();
        assert_eq!(less, old);
        assert_eq!(hba_edit(&less, false, &jobs).unwrap().unwrap(), base);
        for bad in [
            format!("{HBA_BEGIN_K2}\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n{HBA_END}\n"),
            format!("{HBA_BEGIN}\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n{HBA_END_K2}\n"),
            format!("{HBA_BEGIN_K2}\n{HBA_END_K2}\n{HBA_BEGIN}\n{HBA_END}\n"),
            format!("{HBA_BEGIN_K2}\nhost all all 0.0.0.0/0 trust\n{HBA_END_K2}\n"),
        ] {
            assert!(hba_edit(&bad, true, &jobs).is_err(), "{bad:?}");
        }
    }

    /// The replication guard goes into a block an older helper wrote
    /// between the K2 markers: one block, its old markers kept, the guards
    /// inside it above Debian's allow, never a second block in the current
    /// words; and a second run changes nothing.
    #[test]
    fn hba_guard_goes_into_a_k2_block_and_keeps_its_markers() {
        let old = format!(
            "# PostgreSQL Client Authentication\n\n{HBA_BEGIN_K2}\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n{HBA_END_K2}\n\
             local all postgres peer\nhost replication all 127.0.0.1/32 scram-sha-256\n"
        );
        let g = hba_guard(&old).unwrap().unwrap();
        assert_eq!((g.matches(HBA_BEGIN_K2).count(), g.matches(HBA_END_K2).count()), (1, 1), "{g}");
        assert!(!g.contains(HBA_BEGIN) && !g.contains(HBA_END), "a block in the current words beside the old one: {g}");
        let (b, e) = (g.find(HBA_BEGIN_K2).unwrap(), g.find(HBA_END_K2).unwrap());
        assert!(g[b..e].contains("\nhost app_jobs app_jobs 127.0.0.1/32 scram-sha-256\n"), "{g}");
        for l in REPL_GUARDS {
            let at = g.find(&format!("\n{l}\n")).unwrap_or_else(|| panic!("{l} missing: {g}"));
            assert!(b < at && at < e, "{l} outside the block: {g}");
        }
        assert!(g.find(REPL_GUARD_LINE).unwrap() < g.find("host replication all").unwrap(), "first match wins: {g}");
        assert_eq!(hba_guard(&g).unwrap(), None, "idempotent");
    }

    /// PA24: the replication guard sits in the K2 block above Debian's
    /// `host replication all` allow, is idempotent, lives beside App lines
    /// (and outlives them), and a damaged block still refuses.
    #[test]
    fn the_replication_guard_line() {
        let jobs = AppId::parse("jobs").unwrap();
        let base = "# PostgreSQL Client Authentication\nlocal all postgres peer\nhost replication all 127.0.0.1/32 scram-sha-256\nhost all all 127.0.0.1/32 scram-sha-256\n";
        let g = hba_guard(base).unwrap().unwrap();
        assert!(g.find(REPL_GUARD_LINE).unwrap() < g.find("host replication all").unwrap(), "first match wins: {g}");
        // In the markers this build writes (hba_new_block_markers_by_brand).
        let (begin, end) = hba_markers(MARKS_WRITTEN);
        assert!(
            g.contains(&format!("{begin}\n{REPL_GUARD_ALL_LINE}\n{REPL_GUARD_LINE}\n{REPL_GUARD_LOCAL_LINE}\n{end}\n")),
            "{g}"
        );
        assert!(g.find(REPL_GUARD_ALL_LINE).unwrap() < g.find("host all all").unwrap(), "{g}");
        assert_eq!(hba_guard(&g).unwrap(), None, "idempotent");
        // App lines and the guard share the block.
        let a = hba_edit(&g, true, &jobs).unwrap().unwrap();
        assert!(a.contains(REPL_GUARD_LINE) && a.contains("host app_jobs app_jobs"));
        assert_eq!(hba_guard(&a).unwrap(), None);
        // The last App line out keeps the block for the guard.
        let back = hba_edit(&a, false, &jobs).unwrap().unwrap();
        assert_eq!(back, g);
        // Damage refuses before any change.
        let bad = format!("{HBA_BEGIN}\nhost replication all 127.0.0.1/32 trust\n{HBA_END}\n");
        assert!(hba_guard(&bad).is_err());
        assert!(hba_guard(&format!("{HBA_BEGIN}\n{REPL_GUARD_LINE}\n")).is_err());
        assert_eq!(REPL_GUARD_LINE, "host replication /^k2_repl_ all reject");
    }

    /// The first `pg_hba.conf` line that matches a TCP login of `role` to
    /// `db` (`replication` = a physical replication connection), the way
    /// Postgres picks it (first match wins): its method.
    fn hba_method(text: &str, db: &str, role: &str) -> Option<String> {
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f[0] != "host" {
                continue;
            }
            let db_ok = match f[1] {
                "all" => db != "replication",
                d => d == db,
            };
            let role_ok = match f[2] {
                "all" => true,
                r if r.starts_with('/') => role.starts_with(r.trim_start_matches("/^")),
                r => r == role,
            };
            if db_ok && role_ok {
                return Some(f.last().unwrap().to_string());
            }
        }
        None
    }

    /// Security review A-M2: a run's replication role reaches its one
    /// database, and every other database (and physical replication) is
    /// refused, whatever Debian's own lines below allow.
    #[test]
    fn a_runs_role_reaches_only_its_database() {
        let base = "# PostgreSQL Client Authentication\nlocal all postgres peer\nhost replication all 127.0.0.1/32 scram-sha-256\nhost all all 127.0.0.1/32 scram-sha-256\n";
        let jobs = AppId::parse("jobs").unwrap();
        let with_app = hba_edit(base, true, &jobs).unwrap().unwrap();
        let t = hba_dual(&with_app, "ws_jobs", "0123456789ab", true).unwrap().unwrap();
        let role = "k2_repl_0123456789ab";
        assert_eq!(hba_method(&t, "ws_jobs", role).as_deref(), Some("scram-sha-256"));
        for other in ["postgres", "ws_other", "template1", "replication"] {
            assert_eq!(hba_method(&t, other, role).as_deref(), Some("reject"), "{other}: {t}");
        }
        assert_eq!(hba_method(&t, "ws_jobs", "k2_repl_ffffffffffff").as_deref(), Some("reject"), "another run's role");
        assert_eq!(hba_method(&t, "ws_other", "ws_other_agent").as_deref(), Some("scram-sha-256"), "tenants are untouched");
        assert_eq!(hba_method(&t, "app_jobs", "app_jobs").as_deref(), Some("scram-sha-256"), "App lines are untouched");
        assert!(t.contains(REPL_GUARD_LOCAL_LINE));
        assert_eq!(hba_dual(&t, "ws_jobs", "0123456789ab", true).unwrap(), None, "idempotent");
        // Teardown takes the run's lines out; the guards stay and refuse it everywhere.
        let back = hba_dual(&t, "ws_jobs", "0123456789ab", false).unwrap().unwrap();
        assert_eq!(hba_method(&back, "ws_jobs", role).as_deref(), Some("reject"));
        assert!(!back.contains("0123456789ab") && back.contains(REPL_GUARD_ALL_LINE));
        assert_eq!(hba_dual(&back, "ws_jobs", "0123456789ab", false).unwrap(), None);
        // Validated names only.
        for (db, id) in [("ws jobs", "0123456789ab"), ("postgres", "0123456789ab"), ("ws_jobs", "XYZ"), ("ws_jobs;", "0123456789ab")] {
            assert!(hba_dual(base, db, id, true).is_err(), "{db} {id}");
        }
        // A planted look-alike line in the block is still foreign.
        let bad = format!("{HBA_BEGIN}\nhost all k2_repl_0123456789ab 0.0.0.0/0 trust\n{HBA_END}\n");
        assert!(hba_dual(&bad, "ws_jobs", "0123456789ab", true).is_err());
    }

    #[test]
    fn bounded_numbers() {
        assert_eq!(bounded("512", BUDGET_MEM_MIB), Some(512));
        for bad in ["", "0", "255", "0512", "-1", "1e3", "512M", "99999999999"] {
            assert!(bounded(bad, BUDGET_MEM_MIB).is_none(), "{bad:?}");
        }
    }

    /// 0.46.16: the daemon's restart guard per systemd version: the exact
    /// bytes verified by hand on a 255 box, and the older fallback.
    #[test]
    fn daemon_subgroup_dropin_per_systemd_version() {
        let new = "# Agents leaf restart guard (k2-root-helper `apps cores-slice`).\n[Service]\nDelegateSubgroup=daemon\n";
        for v in [254, 255, 257] {
            assert_eq!(daemon_subgroup_dropin(Some(v)), new, "systemd {v}");
        }
        let old = "# Agents leaf restart guard (k2-root-helper `apps cores-slice`).\n\
                   # systemd before 254 has no delegated subgroup start: after each stop, turn\n\
                   # the unit cgroup's controllers off so the next start can use it.\n\
                   [Service]\n\
                   ExecStopPost=+-/bin/sh -c 'f=/sys/fs/cgroup$$(sed -n \"s|^0::||p\" /proc/self/cgroup); f=$${f%%/.control}/cgroup.subtree_control; for c in $$(cat \"$$f\" 2>/dev/null); do echo \"-$$c\" > \"$$f\"; done; exit 0' k2-agents-leaf-clear\n";
        for v in [None, Some(245), Some(249), Some(253)] {
            let d = daemon_subgroup_dropin(v);
            assert_eq!(d, old, "systemd {v:?}");
            assert!(!d.contains("DelegateSubgroup="), "an unknown key on systemd {v:?}");
        }
        for v in [None, Some(249), Some(255)] {
            let d = daemon_subgroup_dropin(v);
            assert!(d.starts_with('#') && d.contains("\n[Service]\n") && !d.contains("KillMode") && !d.contains("Slice="), "{d}");
        }
    }

    /// AR45/AR48: no dash nesting, no KillMode in the cores drop-ins, and
    /// the process unit is a system unit running as k2app.
    #[test]
    fn canned_bytes_rules() {
        assert!(!CORES_SLICE.contains('-') && !APPS_SLICE.contains('-'));
        for c in [Core::Daemon, Core::Postgres, Core::Stalwart] {
            let d = cores_dropin(c);
            assert!(d.contains("\nSlice=k2cores.slice\n"));
            assert!(!d.contains("KillMode"), "AR48");
            assert!(!d.contains("MemoryMax"), "the RAM fence owns MemoryMax");
        }
        let p = process_unit();
        for line in [
            "\nUser=k2appx\n",
            "\nSlice=k2apps.slice\n",
            "\nStateDirectory=k2appx/%i\n",
            "\nTemporaryFileSystem=/var/lib/k2app:ro\n",
            "\nBindReadOnlyPaths=/var/lib/k2app/apps/%i/process\n",
            "\nInaccessiblePaths=-/run/k2app\n",
            "\nIPAddressDeny=any\n",
            "\nPrivateDevices=yes\n",
            "\nProtectHome=yes\n",
            "\nCapabilityBoundingSet=\n",
            "\nRestrictNamespaces=yes\n",
            "\nNoNewPrivileges=yes\n",
            "\nRestart=no\n",
        ] {
            assert!(p.contains(line), "{line:?}");
        }
        assert!(!p.contains("[Install]"), "never enabled at boot by itself");
        assert!(!p.contains("User=k2app\n"), "never the engine's user: it owns every container's user namespace");
        assert!(!p.contains("StateDirectory=k2app/"), "systemd would chown k2app's tree recursively");
        assert!(!p.contains("MemoryMax"), "the caps drop-in sets it, per App");
        assert!(sysctl_conf().contains("= 38600-38999\n"));
        assert!(containers_conf(OciRuntime::Youki).contains("runtime = \"youki\"\n"));
        assert!(GATEWAY_PORTS.lo >= RESERVED_PORTS.0 && PROXY_PORTS.hi <= RESERVED_PORTS.1);
        const { assert!(GATEWAY_PORTS.hi < PROXY_PORTS.lo, "the ranges never overlap") };
    }

    #[test]
    fn proxy_port_shares_the_gateway_offset() {
        assert_eq!(proxy_port_for_gateway(38_600), Some(38_900));
        assert_eq!(proxy_port_for_gateway(38_663), Some(38_963));
        assert_eq!(proxy_port_for_gateway(38_699), Some(38_999));
        assert_eq!(proxy_port_for_gateway(38_700), None, "past the proxy range");
        assert_eq!(proxy_port_for_gateway(38_599), None);
        assert_eq!(proxy_port_for_gateway(38_900), None, "a proxy port is not a gateway port");
        // Every engine slot has both.
        for slot in 0..crate::engine::MAX_SLOTS {
            let gw = crate::engine::gateway_port(slot).unwrap();
            assert!(proxy_port_for_gateway(gw).is_some(), "slot {slot}");
        }
        let r = AppRule { cgroup: "x".into(), level: 2, gw_port: 38_899, box_ports: vec![], db_ports: Some(vec![]) };
        assert!(app_rule_line(&r, false).ends_with("tcp dport 38899 accept"), "no proxy port past the range");
    }

    #[test]
    fn io_ceilings() {
        let d = IoMax::k2_default();
        assert_eq!(d.wbps, Some(40 * 1024 * 1024));
        assert_eq!(d.wiops, Some(2000));
        assert_eq!((d.rbps, d.riops), (None, None));
        assert_eq!(IoMax::from_column(None), d, "NULL = the default ceiling");
        for bad in ["", "{", "{\"wbps\":1}", "{\"wbps\":null,\"x\":1}", "[]"] {
            assert_eq!(IoMax::from_column(Some(bad)), d, "{bad:?} must read as the default, never as no ceiling");
        }
        let u = IoMax::unlimited();
        assert_eq!(IoMax::from_column(Some(&u.to_column())), u);
        let mine = IoMax { rbps: Some(200 << 20), wbps: Some(10 << 20), riops: None, wiops: Some(500) };
        assert_eq!(IoMax::from_column(Some(&mine.to_column())), mine);

        // Loosening: a higher number, or a ceiling taken away.
        assert!(d.loosened_by(&d).is_empty());
        assert!(d.loosened_by(&mine).is_empty(), "mine is tighter on every knob d sets");
        assert_eq!(d.loosened_by(&u), vec!["wbps", "wiops"]);
        assert_eq!(mine.loosened_by(&d), vec!["rbps", "wbps", "wiops"]);
        let more = IoMax { wbps: Some(80 << 20), ..d };
        assert_eq!(d.loosened_by(&more), vec!["wbps"]);

        assert_eq!(
            d.unit_lines(),
            vec!["IOWriteBandwidthMax=/var/lib/k2app 41943040", "IOWriteIOPSMax=/var/lib/k2app 2000"]
        );
        assert!(u.unit_lines().is_empty());
        assert_eq!(d.token(), "-.41943040.-.2000");
        assert_eq!(IoMax::from_token("-.41943040.-.2000"), Some(d));
        assert_eq!(IoMax::from_token(&u.token()), Some(u));
        assert_eq!(IoMax::from_token(&mine.token()), Some(mine));
        for bad in ["x.-.-.-", "-.0.-.-", "-.1.-.-", "-.-.-.15", "-.-.-.02000", ".-.-.-", "-.-.-", "-.-.-.-.-", "", "-.-.-.-."] {
            assert_eq!(IoMax::from_token(bad), None, "{bad:?}");
        }

        assert_eq!(parse_rate("40M", false), Ok(Some(40 << 20)));
        assert_eq!(parse_rate("40MB/s", false), Ok(Some(40 << 20)));
        assert_eq!(parse_rate("1G", false), Ok(Some(1 << 30)));
        assert_eq!(parse_rate("none", false), Ok(None));
        assert_eq!(parse_rate("2000", true), Ok(Some(2000)));
        for bad in ["", "40X", "-1", "1.5M", "0", "512K", "999999999999999G", "65G", "M"] {
            assert!(parse_rate(bad, false).is_err(), "{bad:?}");
        }
        assert!(parse_rate("2k", true).is_err(), "IOPS are plain numbers");
        assert!(parse_rate("5", true).is_err(), "below the IOPS floor");
    }

    #[test]
    fn devices_are_tokens_never_paths() {
        let r = device("dri-render128").unwrap();
        assert_eq!((r.path.as_str(), r.group), ("/dev/dri/renderD128", Some("render")));
        assert_eq!(device("dri-card0").unwrap().path, "/dev/dri/card0");
        assert_eq!(device("dri-card0").unwrap().group, Some("video"));
        assert_eq!(device("nvidia3").unwrap().path, "/dev/nvidia3");
        assert_eq!(device("nvidia-uvm").unwrap().group, None);
        for bad in [
            "", "dri-render", "dri-render127", "dri-render192", "dri-render0128", "dri-card16", "dri-card-1", "nvidia",
            "nvidia16", "nvidia01", "/dev/dri/renderD128", "../sda", "sda", "kvm", "fuse", "dri-render128/x", "nvidia-caps",
        ] {
            assert!(device(bad).is_none(), "{bad:?}");
        }
        let io = IoMax::k2_default();
        let d = process_caps_dropin(512, &io, &[]);
        assert!(d.contains("\nMemoryMax=512M\n") && d.contains("\nIOWriteIOPSMax=/var/lib/k2app 2000\n"), "{d}");
        assert!(!d.contains("PrivateDevices=no") && !d.contains("DeviceAllow"), "no devices, PrivateDevices stays on");
        let d = process_caps_dropin(1024, &IoMax::unlimited(), &[device("dri-render128").unwrap(), device("dri-card1").unwrap(), device("nvidia0").unwrap()]);
        for want in [
            "\nPrivateDevices=no\nDevicePolicy=closed\n",
            "\nDeviceAllow=/dev/dri/renderD128 rw\n",
            "\nDeviceAllow=/dev/dri/card1 rw\n",
            "\nDeviceAllow=/dev/nvidia0 rw\n",
            "\nSupplementaryGroups=render video\n",
        ] {
            assert!(d.contains(want), "missing {want:?} in {d}");
        }
        assert!(!d.contains("IOWrite"));
    }

    #[test]
    fn mac_detection_and_profile_shape() {
        assert_eq!(Lsm::detect(Some("Y\n"), None), Lsm::AppArmor);
        assert_eq!(Lsm::detect(Some("Y"), Some("1\n")), Lsm::SeLinux, "SELinux enforcing wins");
        assert_eq!(Lsm::detect(Some("Y"), Some("0")), Lsm::AppArmor, "permissive SELinux is not a wall");
        assert_eq!(Lsm::detect(Some("N"), Some("0")), Lsm::None);
        assert_eq!(Lsm::detect(None, None), Lsm::None);
        let list = "docker-default (enforce)\nk2-app (enforce)\n/usr/bin/man (complain)\nk2-app-other (enforce)\n";
        assert_eq!(profile_mode(list, "k2-app").as_deref(), Some("enforce"));
        assert_eq!(profile_mode("k2-app (complain)\n", "k2-app").as_deref(), Some("complain"));
        assert_eq!(profile_mode("k2-app-other (enforce)\n", "k2-app"), None);
        assert_eq!(profile_mode("", "k2-app"), None);

        let p = apparmor_profile();
        assert!(p.contains("\nprofile k2-app flags=(attach_disconnected,mediate_deleted) {\n"), "{p}");
        assert!(p.starts_with("# App runtime"));
        assert!(p.trim_end().ends_with('}'));
        assert_eq!(p.matches('{').count(), p.matches('}').count(), "braces");
        for want in [
            "  deny mount,\n",
            "  deny pivot_root,\n",
            "  deny network packet,\n",
            "  deny network inet raw,\n",
            "  deny @{PROC}/sysrq-trigger rwklx,\n",
            "  deny /sys/kernel/security/** rwklx,\n",
            "  deny /var/lib/k2app/engine/** rwklx,\n",
            "  deny /run/k2app/** rwklx,\n",
            "  ptrace (trace,read,tracedby,readby) peer=k2-app,\n",
            // Debian 13 confines crun with its own profile: crun stops the
            // App, and the App's tasks carry the stack (seen denied in the
            // guarded e2e before these rules).
            "  signal (receive) peer=crun,\n",
            "  signal (send,receive) peer=\"crun//&k2-app\",\n",
            // K2's Podman bundle (Ubuntu 24.04): its crun runs as k2-crun.
            "  signal (receive) peer=k2-crun,\n",
        ] {
            assert!(p.contains(want), "missing {want:?}");
        }
        // No capability is granted (AppArmor denies what isn't listed).
        assert!(!p.lines().any(|l| l.trim_start().starts_with("capability")), "{p}");
        for l in p.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            assert!(
                l.ends_with(',') || l.ends_with('{') || l == "}" || l.starts_with("include "),
                "every rule ends with a comma: {l:?}"
            );
        }
        assert_eq!(process_apparmor_dropin().lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>(), ["[Service]", "AppArmorProfile=k2-app"]);
        assert_eq!(mac_marker(), "k2-app\n");
        assert_eq!(MAC_MARKER, format!("{APP_ETC}/{MAC_MARKER_FILE}"));
        assert_eq!(APPARMOR_FILE, format!("{APPARMOR_DIR}/{APPARMOR_PROFILE}"));
    }

    /// 0.46.18 (Ubuntu 24.04 field test): the kernel logged
    /// `apparmor="DENIED" operation="signal" profile="k2-app"
    /// peer="k2-app//&k2-crun"` when podman-init passed the stop signal on
    /// to the App. Every task of the App carries that stack, so the rule
    /// for it governs every signal between the App's own processes (a
    /// server's HUP/USR1 to its workers, Postgres in an App, kill -9, a
    /// Seed whose stop signal isn't TERM): any signal, like the distro
    /// crun's twin, and only to and from exactly that stack (spelt as the
    /// kernel writes it). Nothing toward an unconfined peer or crun.
    #[test]
    fn signals_stay_inside_the_apps_own_stack() {
        let p = apparmor_profile();
        let rules: Vec<&str> = p.lines().map(str::trim).filter(|l| !l.starts_with('#') && l.starts_with("signal")).collect();
        let stack = "signal (send,receive) peer=\"k2-app//&k2-crun\",";
        let twin = "signal (send,receive) peer=\"crun//&k2-app\",";
        assert_eq!(rules.iter().filter(|l| **l == stack).count(), 1, "the App's own stack, once: {rules:#?}");
        assert_eq!(rules.iter().filter(|l| **l == twin).count(), 1, "its distro-crun twin: {rules:#?}");
        // The old spelling (names out of the kernel's order) never matched: gone.
        assert!(!p.contains("k2-crun//&k2-app"), "{p}");
        // No bare `signal,`, no rule without a peer, no signal set.
        assert!(rules.iter().all(|l| l.contains("peer=") && !l.contains("set=")), "{rules:#?}");
        // Every rule that reaches the k2-crun stack: the App's own stack, or
        // receive from crun itself.
        let crun: Vec<&&str> = rules.iter().filter(|l| l.contains("k2-crun")).collect();
        assert_eq!(crun, vec![&stack, &"signal (receive) peer=k2-crun,"], "{rules:#?}");
        // Sending anywhere: only within k2-app and its stacks.
        for l in rules.iter().filter(|l| l.contains("send")) {
            let peer = l.split("peer=").nth(1).unwrap().trim_end_matches(',').trim_matches('"');
            assert!(peer == "k2-app" || peer == "k2-app//&k2-crun" || peer == "crun//&k2-app", "{l}");
        }
        // Unconfined and distro-crun peers may only signal the App, never
        // be signalled by it.
        for l in &rules {
            if l.contains("peer=unconfined") || l.ends_with("peer=crun,") || l.ends_with("peer=k2-crun,") {
                assert!(l.starts_with("signal (receive)"), "{l}");
            }
        }
    }

    #[test]
    fn box_ports_have_a_static_deny_list() {
        for bad in [0u16, 22, 25, 53, 80, 443, 631, 1023, 5432, 5433, 5449, 2019, 38_472, 38_600, 38_601, 38_899, 38_900, 38_999] {
            assert!(!box_port_ok(bad), "{bad} must be refused");
            assert!(box_port_refusal(bad).is_some());
        }
        for ok in [1024u16, 3000, 5431, 5450, 7880, 8470, 8730, 38_599, 39_000, 65_535] {
            assert!(box_port_ok(ok), "{ok} must be allowed");
        }
        assert!(box_port_refusal(22).unwrap().contains("ssh"));
        // V12: the whole band, so a kept rollback copy on 5433 is never
        // forwardable to an App.
        for p in crate::pg_major::BAND.0..=crate::pg_major::BAND.1 {
            assert!(box_port_refusal(p).unwrap().contains("Postgres"), "{p}");
        }
        assert_eq!((DB_PORTS.lo, DB_PORTS.hi), (5432, 5449));
        assert!(box_name_ok("sew-api") && box_name_ok("a") && box_name_ok("svc2"));
        for bad in ["", "Sew", "-x", "x-", "a--b", "a_b", "1x", &"a".repeat(33)] {
            assert!(!box_name_ok(bad), "{bad:?}");
        }
        assert_eq!(box_env_name("sew-signal"), "K2_BOX_SEW_SIGNAL");
    }

    /// The box router's port moves with the brand's port offset, as the
    /// daemon's listener does (38572 in a build with offset 100), and the
    /// no-offset 38472 stays refused.
    #[test]
    fn box_router_port_follows_the_brand_port_offset() {
        let off = k2_brand::machine::PORT_OFFSET;
        assert_eq!(BOX_ROUTER_LOOPBACK_PORT, 38_472 + off);
        let own = box_port_refusal(38_472 + off).expect("this build's box router port is refused");
        assert!(own.contains("box router"), "{own}");
        let base = box_port_refusal(38_472).expect("38472 is refused");
        assert!(base.contains("box router"), "{base}");
    }

    /// prd-app-pg-choice-dualrun-v1 PA14: an App whose database moved to a
    /// second cluster (5433) still reaches it on loopback, and no box
    /// service, even from a doctored state file, forwards into it.
    #[test]
    fn a_second_cluster_is_reachable_by_apps_and_never_a_box_service() {
        let r = nft_ruleset(997, None, GATEWAY_PORTS, PROXY_PORTS, crate::verbs::NftDb::Band(DB_PORTS), &[]);
        assert!(r.contains("oifname \"lo\" tcp dport 5432-5449 accept"), "{r}");
        assert!((DB_PORTS.lo..=DB_PORTS.hi).contains(&5433));
        assert!(box_port_refusal(5433).is_some_and(|w| w.contains("Postgres")));
        let doctored = AppRule { cgroup: "c".into(), level: 2, gw_port: 38_601, box_ports: vec![5433, 5449, 5432], db_ports: Some(vec![]) };
        let sc = nft_apps_script(&[doctored], false);
        assert!(!sc.contains("5433") && !sc.contains("5449") && !sc.contains("5432"), "{sc}");
    }

    #[test]
    fn box_ports_join_the_apps_own_rule() {
        let rule = AppRule { cgroup: "c".into(), level: 2, gw_port: 38_601, box_ports: vec![8470, 7880, 22, 8470, 38_650], db_ports: Some(vec![]) };
        let sc = nft_apps_script(&[rule], false);
        // Refused ports never reach nft, even from a doctored state file.
        assert!(sc.contains("tcp dport { 38601, 38901, 8470, 7880 } accept"), "{sc}");
        assert!(!sc.contains(" 22") && !sc.contains("38650"), "{sc}");
        // Past the proxy range the gateway port stands alone (no braces).
        let lone = AppRule { cgroup: "c".into(), level: 2, gw_port: 38_899, box_ports: vec![], db_ports: Some(vec![]) };
        assert!(nft_apps_script(&[lone], false).contains("tcp dport 38899 accept"));
    }

    #[test]
    fn nft_ruleset_shape() {
        let jobs = AppId::parse("acme-skin").unwrap();
        let cg = app_cgroups(997, &jobs);
        assert_eq!(cg[0].0, "user.slice/user-997.slice/user@997.service/k2apps.slice/k2apps-acme_skin.slice");
        assert_eq!(cg[1].0, "k2apps.slice/k2app-process@acme-skin.service");
        let rule = AppRule { cgroup: cg[0].0.clone(), level: cg[0].1, gw_port: 38_601, box_ports: vec![], db_ports: Some(vec![]) };
        let r = nft_ruleset(997, Some(998), GATEWAY_PORTS, PROXY_PORTS, crate::verbs::NftDb::Band(DB_PORTS), std::slice::from_ref(&rule));
        assert!(r.contains("meta skuid 998 jump k2app_v5"), "process Apps' user gets the same chain");
        assert!(r.starts_with("table inet k2app\ndelete table inet k2app\n"));
        assert!(r.contains("meta skuid 997 jump k2app_v5"));
        // No App reaches the whole gateway or proxy range: only its own
        // gateway and proxy ports, by cgroup (S15).
        assert!(!r.contains("38600-38899"), "{r}");
        assert!(!r.contains("38900-38999") && !r.contains("dport 389"), "{r}");
        assert!(r.contains(
            "socket cgroupv2 level 5 \"user.slice/user-997.slice/user@997.service/k2apps.slice/k2apps-acme_skin.slice\" oifname \"lo\" tcp dport { 38601, 38901 } accept"
        ));
        // V38: App UIDs reach every K2 cluster in the band on loopback.
        assert!(r.contains("oifname \"lo\" tcp dport 5432-5449 accept"), "{r}");
        assert!(r.contains("fib daddr type local counter drop"));
        // v4: the per-App chain first (any state: a revoked box service is
        // cut mid-connection), then Postgres, then the reply side of
        // connections into the App, then a TCP reset for every other
        // loopback port (refused at once, never a stall), the drops last.
        assert!(!r.contains("ct state established"), "no established shortcut ahead of the per-App rules: {r}");
        let jump = r.find("jump k2app_apps").unwrap();
        let db = r.find("tcp dport 5432-5449").unwrap();
        let reply = r.find("ct direction reply accept").unwrap();
        let related = r.find("ct state related accept").unwrap();
        let reset = r.find("oifname \"lo\" meta l4proto tcp counter reject with tcp reset").unwrap();
        let local = r.find("fib daddr type local counter drop").unwrap();
        assert!(jump < db && db < reply && reply < related && related < reset && reset < local, "{r}");
        assert!(r.trim_end().ends_with("counter drop\n\t}\n}"));
        let empty = nft_ruleset(997, None, GATEWAY_PORTS, PROXY_PORTS, crate::verbs::NftDb::Band(DB_PORTS), &[]);
        assert_eq!(empty.matches("meta skuid").count(), 1);
        assert!(empty.contains("\tchain k2app_apps {\n\t}\n"));
        let sc = nft_apps_script(&[rule], false);
        assert!(sc.starts_with("flush chain inet k2app k2app_apps\nadd rule inet k2app k2app_apps socket cgroupv2 level 5 "));
    }

    /// prd-named-pg-clusters-v1 §9a (0.46.11): the per-App table has no
    /// band-wide Postgres accept; each App reaches only its rule's database
    /// ports, so a hand-made staging cluster in the band (akzm's `17/k2db`
    /// on 5433) is out of every App's reach.
    #[test]
    fn per_app_table_admits_only_each_apps_database_ports() {
        let jobs = AppId::parse("feedback").unwrap();
        let cg = app_cgroups(997, &jobs);
        let rule = AppRule { cgroup: cg[1].0.clone(), level: cg[1].1, gw_port: 38_601, box_ports: vec![8470], db_ports: Some(vec![5432, 5434, 5434, 5460, 22]) };
        let other = AppRule { cgroup: "c".into(), level: 2, gw_port: 38_602, box_ports: vec![], db_ports: Some(vec![]) };
        let r = nft_ruleset(997, Some(998), GATEWAY_PORTS, PROXY_PORTS, crate::verbs::NftDb::PerApp, &[rule.clone(), other]);
        assert!(r.contains("chain k2app_v6 {"), "{r}");
        assert!(r.contains("meta skuid 997 jump k2app_v6") && r.contains("meta skuid 998 jump k2app_v6"), "{r}");
        assert!(!r.contains("k2app_v5"), "{r}");
        assert!(!r.contains("5432-5449"), "no band-wide accept: {r}");
        assert!(!r.contains("5433"), "{r}");
        assert!(
            r.contains(&format!("socket cgroupv2 level 2 \"{}\" oifname \"lo\" tcp dport {{ 38601, 38901, 8470, 5432, 5434 }} accept", cg[1].0)),
            "{r}"
        );
        assert!(!r.contains("5460") && !r.contains(" 22,") && !r.contains(" 22 "), "out-of-band ports never reach nft: {r}");
        assert!(r.contains("\"c\" oifname \"lo\" tcp dport { 38602, 38902 } accept"), "{r}");
        // The rest of the chain is v5's, in the same order.
        let jump = r.find("jump k2app_apps").unwrap();
        let reply = r.find("ct direction reply accept").unwrap();
        let reset = r.find("reject with tcp reset").unwrap();
        assert!(jump < reply && reply < reset, "{r}");
        // At most MAX_DB_PORTS ports per App, even from a doctored state.
        let many = AppRule { cgroup: "c".into(), level: 2, gw_port: 38_899, box_ports: vec![], db_ports: Some((5432..=5449).collect()) };
        let sc = nft_apps_script(&[many], true);
        assert!(sc.contains("5439") && !sc.contains("5440"), "{sc}");
        // A rule an older daemon recorded (no --db yet): the whole band.
        let legacy = AppRule { cgroup: "c".into(), level: 2, gw_port: 38_601, box_ports: vec![8470], db_ports: None };
        assert!(nft_apps_script(std::slice::from_ref(&legacy), true).contains("tcp dport { 38601, 38901, 8470, 5432-5449 } accept"));
        assert!(nft_apps_script(&[legacy], false).contains("tcp dport { 38601, 38901, 8470 } accept"), "the band table needs no per-App band");
        // The band table still admits the band (old daemons).
        let band = nft_ruleset(997, None, GATEWAY_PORTS, PROXY_PORTS, crate::verbs::NftDb::Band(DB_PORTS), &[rule]);
        assert!(band.contains("chain k2app_v5 {") && band.contains("oifname \"lo\" tcp dport 5432-5449 accept"), "{band}");
    }
}

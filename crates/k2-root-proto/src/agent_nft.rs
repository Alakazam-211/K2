//! Agent Isolation M2 (protocol 20, `namespaces.agentnft`): the per-agent
//! nftables table, stage 1 (log-only). Design rev 3.1
//! (`design-agent-isolation-m2-b4-nftables`, "nftables (rev 3.1)") with the
//! A2 ruling (`ruling-agent-isolation-a2-user-manager`).
//!
//! One table per daemon, `inet k2agents_<uid>` (the daemon user's uid: two
//! K2 daemons on one box never touch each other's table or record), written
//! only by the root helper (`agents nft apply|remove|status`, daemon class).
//! It matches sockets of **that daemon user's uid only** (`meta skuid`), new
//! connections only (`ct state new`, so loading it turns on conntrack for
//! the box's traffic),
//! TCP and UDP only, and names cgroups with `socket cgroupv2 level <n>
//! "<path>"`. nft resolves each path to the cgroup's inode when the table
//! loads, so the helper records those inodes and `status` says when the
//! live ones differ (`stale`).
//!
//! **Stage 1 drops nothing.** Every connection the enforce stage would
//! refuse is counted (a named counter per line), logged with a line that
//! starts `k2agents: ` (at most 2 lines a second per line, a burst of 5:
//! [`LOG_RATE`]) and accepted.
//! Lines that are allowed in both stages are counted only. The words after
//! `k2agents: ` say which line it was ([`LogLine`]).
//!
//! ```text
//! out (hook output): meta skuid <k2 uid> ct state new meta l4proto { tcp, udp } jump k2uid_s1
//! k2uid_s1:  to one of K2's own ports on this box → k2_local
//!            from the fenced slice, anywhere else → k2_fenced
//! k2_local:  the daemon's unit (counted)            · each App's own ports from its cgroup (counted)
//!            k2apps.slice, other ports (logged)     · the K2 user's manager (counted: the helper serves system units only)
//!            user.slice: the owner's logins (counted) · the open slice (counted)
//!            the fenced slice to the daemon's port (logged: C1, refused once row 8 passes)
//!            the fenced slice to any other K2 port (logged) · anything else: unlisted (logged)
//! k2_fenced: DNS on this box (counted) · another port on this box (logged)
//!            a LAN, broadcast or multicast address (logged) · the internet (counted only:
//!            the plan keeps it open, so logging it decides nothing; review F2)
//! ```
//!
//! **For the enforce stage** (review of stage 1, 2026-11-25; not built here):
//! - the lan line refuses by default, with the owner's per-agent allow by
//!   address and port; the cloud metadata address 169.254.169.254 is always
//!   refused; container bridge networks count as lan (no reaching an App's
//!   container around the gateway rules); the box's own resolvers
//!   (`/etc/resolv.conf`) stay allowed on 53;
//! - fenced to the daemon's port keeps its log line until row 8 passes;
//! - the slices are pinned and a session start checks the recorded inode
//!   first (a stale fenced-slice match fails open); nothing but the daemon
//!   sits in the daemon's cgroup (a row); an unsettled load refuses;
//! - a new table shape deletes the old one in the same transaction (the
//!   declarations only add, so `k2uid_s1` would stay behind);
//! - the root-level apply (C3, `ExecStartPre=+`) comes with enforce; per-
//!   scope port rules must handle staleness at every session start;
//! - the heartbeat port comes from the daemon's memory, not the
//!   `heartbeat.port` file; box row 4a runs on a real App; a pre-existing
//!   `inet k2agents_<uid>` table K2 didn't make is refused, or adopted only
//!   with care; and `ct state new` turns conntrack on for the box (said in
//!   the docs);
//! - each log line names its daemon (a per-uid prefix such as
//!   `k2agents_<uid>: `, or nft's `flags skuid`), with the P5 watcher
//!   matching it: today two daemon users' lines share `k2agents: `.
//!
//! Everything here is pure: the layout the helper reads off the box
//! ([`NftLayout`]), the table's text ([`ruleset`]), the cgroups it names
//! ([`NftLayout::cgroups`]) and the verbs' argv ([`NftVerb`]). The helper
//! side is `k2-root-helper/src/agents_nft.rs`.

use crate::agent_scope::{FENCED_SLICE, OPEN_SLICE, TOP_SLICE};

/// The table's name before the daemon user's uid (`inet k2agents_<uid>`):
/// its own, beside `inet k2app` and the cell tables. A packet passes only
/// when no base chain drops it, so this table can't loosen theirs, theirs
/// can't loosen it, and one daemon's can't loosen another's.
pub const TABLE_PREFIX: &str = "k2agents_";

/// `k2agents_<uid>`: one table per daemon user.
pub fn table_name(uid: u32) -> String {
    format!("{TABLE_PREFIX}{uid}")
}
/// The jump chain; its name doubles as the stage-1 marker `status` looks
/// for (a later shape of the table gets a new name).
pub const MARK_CHAIN: &str = "k2uid_s1";
pub const BASE_CHAIN: &str = "out";
pub const LOCAL_CHAIN: &str = "k2_local";
pub const FENCED_CHAIN: &str = "k2_fenced";
pub const K2_PORTS_SET: &str = "k2_ports";
pub const FENCED_PORTS_SET: &str = "fenced_ports";
/// Every log line starts with this (the P5 watcher,
/// `scripts/agent-isolation-p5-watch.sh`, follows it).
pub const LOG_PREFIX: &str = "k2agents: ";
/// At most this many log lines a second per line, with a small burst (the
/// counters count every connection; the log only needs samples, and a
/// fenced agent holding one line at its limit hides little; review F2).
pub const LOG_RATE: &str = "2/second burst 5 packets";
/// The folder of what `agents nft apply` loaded, one record per daemon
/// user ([`state_file`]).
pub const STATE_DIR: &str = "/var/lib/k2-root-helper";

/// `/var/lib/k2-root-helper/agents-nft-<uid>.json`: what this daemon user's
/// apply loaded: the ports, every cgroup the table names with its inode at
/// load, and the text (`status` compares them).
pub fn state_file(uid: u32) -> String {
    format!("{STATE_DIR}/agents-nft-{uid}.json")
}
/// The mode the table is in. Stage 1 has one; the enforce stage adds the
/// owner's switch.
pub const MODE: &str = "log";
/// How many times `apply` loads again when a cgroup was re-made during the
/// load (stat, load, stat again).
pub const APPLY_TRIES: u32 = 3;
/// Most daemon ports `apply` takes (its main port, and its heartbeat port
/// when that differs).
pub const MAX_DAEMON_PORTS: usize = 2;

/// K2's own ports other than the daemon's (which move between boots and
/// come from the daemon): Caddy's admin API, the TURN-TLS loopback port
/// (sew-media behind the :443 front), K2's Postgres band, sew-media's
/// loopback signalling, Stalwart's HTTPS behind the front, Sew's client
/// API, the box router's loopback listener, the App gateway and egress
/// proxy ranges. Sorted, no overlap.
pub const FIXED_K2_PORTS: &[(u16, u16)] = &[
    (crate::apps::CADDY_ADMIN_PORT, crate::apps::CADDY_ADMIN_PORT),
    (crate::sew::SEW_TURN_TLS_PORT, crate::sew::SEW_TURN_TLS_PORT),
    (crate::pg_major::BAND.0, crate::pg_major::BAND.1),
    (crate::sew::SEW_MEDIA_LOOPBACK_PORT, crate::sew::SEW_MEDIA_LOOPBACK_PORT),
    (STALWART_FRONT_PORT, STALWART_FRONT_PORT),
    (crate::sew::SEW_CLIENT_PORT, crate::sew::SEW_CLIENT_PORT),
    (crate::apps::BOX_ROUTER_LOOPBACK_PORT, crate::apps::BOX_ROUTER_LOOPBACK_PORT),
    (crate::apps::GATEWAY_PORTS.lo, crate::apps::GATEWAY_PORTS.hi),
    (crate::apps::PROXY_PORTS.lo, crate::apps::PROXY_PORTS.hi),
];
/// Stalwart's HTTPS listener behind the box's :443 front (`skin_door`).
pub const STALWART_FRONT_PORT: u16 = 8443;

/// The private and link-local nets a fenced session's `lan` line names
/// (the same nets the `k2app` table keeps Apps off).
pub const LAN_V4: &str = "10.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16";
pub const LAN_V6: &str = "fc00::/7, fe80::/10";

/// Every named counter the table declares, in the order the lines use them.
pub const COUNTERS: &[&str] = &[
    "daemon",
    "app_own",
    "app_other",
    "manager",
    "user",
    "open",
    "fenced_daemon",
    "fenced_k2",
    "unlisted",
    "fenced_dns",
    "fenced_local",
    "fenced_lan",
    "fenced_internet",
];

/// The lines that log, each with its own words after [`LOG_PREFIX`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLine {
    /// The K2 user reached one of K2's ports from a cgroup on no line.
    /// Enforce: refused.
    Unlisted,
    /// A process in `k2apps.slice` (system, or the K2 user's manager's)
    /// reached a K2 port that isn't its App's own (A2 ruling 4). Enforce:
    /// refused.
    AppOther,
    /// A fenced session reached the daemon's TCP port (C1: refused once row
    /// 8 proves hooks and `k2` calls use the session socket).
    FencedDaemon,
    /// A fenced session reached another of K2's ports (an App's, Postgres,
    /// Sew…). Enforce: refused (its own databases' ports come with the
    /// scope's port allows, a later part).
    FencedK2,
    /// A fenced session reached another port on this box (another agent's
    /// dev server). Enforce: refused (the plan: its own ports only).
    FencedLocal,
    /// A fenced session reached a private, link-local, broadcast or
    /// multicast address (container bridges, the cloud metadata address and
    /// office LANs among them). Enforce: refused by default, with the
    /// owner's per-agent allow by address and port; the metadata address
    /// always refused; the box's own resolvers on 53 allowed (review Q1).
    FencedLan,
}

impl LogLine {
    pub const ALL: [LogLine; 6] = [
        LogLine::Unlisted,
        LogLine::AppOther,
        LogLine::FencedDaemon,
        LogLine::FencedK2,
        LogLine::FencedLocal,
        LogLine::FencedLan,
    ];
    /// The whole prefix (`k2agents: <words> `), as the kernel log shows it.
    pub fn prefix(self) -> &'static str {
        match self {
            LogLine::Unlisted => "k2agents: unlisted ",
            LogLine::AppOther => "k2agents: app other-port ",
            LogLine::FencedDaemon => "k2agents: fenced daemon-port ",
            LogLine::FencedK2 => "k2agents: fenced k2-port ",
            LogLine::FencedLocal => "k2agents: fenced local ",
            LogLine::FencedLan => "k2agents: fenced lan ",
        }
    }
    /// What the enforce stage does with it, in words (docs, `status`).
    pub fn enforce(self) -> &'static str {
        match self {
            LogLine::FencedLan => "refused unless the owner allows the address and port for that agent",
            LogLine::FencedDaemon => "refused once row 8 passes (C1)",
            _ => "refused",
        }
    }
}

/// One App's own line: its cgroup and its own gateway and proxy ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLine {
    /// Relative to the cgroup root, no leading `/`.
    pub path: String,
    pub ports: Vec<u16>,
}

/// What the helper read off the box for one apply. Paths are relative to
/// the cgroup root (no leading `/`); an optional one is `None` when that
/// cgroup doesn't exist now (nft refuses a path that isn't there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NftLayout {
    /// The K2 user's uid (the daemon's user from `daemon.toml`).
    pub uid: u32,
    /// The daemon's own ports (from the daemon), 1 or 2, distinct.
    pub daemon_ports: Vec<u16>,
    /// The daemon's unit, from the caller's own main process
    /// (`k2cores.slice/k2-daemon.service` on a prepared box).
    pub daemon_cgroup: String,
    pub apps: Vec<AppLine>,
    /// `k2apps.slice` (system) exists.
    pub apps_slice: bool,
    /// `user.slice/user-<uid>.slice/user@<uid>.service`, when it runs.
    pub manager: Option<String>,
    /// The manager's `k2apps.slice`, when it exists.
    pub manager_apps: Option<String>,
    /// `user.slice` exists (someone logged in since boot).
    pub user_slice: bool,
}

/// One cgroup the table names: its path, its level, and the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub path: String,
    pub level: u32,
    pub line: &'static str,
}

/// A cgroup path nft may name: relative (no leading `/`), components of
/// `[A-Za-z0-9_.:@-]` (a scope's `:`, a unit's `@`), never `.` or `..`, no
/// quote, backslash or space (it goes inside `"…"`), at most 16 deep.
pub fn cgroup_path_ok(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 512
        && !p.starts_with('/')
        && !p.ends_with('/')
        && p.split('/').count() <= 16
        && p.split('/').all(|c| {
            !c.is_empty() && c != "." && c != ".." && c.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'@' | b'-'))
        })
}

/// `socket cgroupv2 level` for a path: its number of components.
pub fn level_of(p: &str) -> u32 {
    p.split('/').count() as u32
}

/// The K2 user's manager: `user.slice/user-<uid>.slice/user@<uid>.service`.
pub fn manager_cgroup(uid: u32) -> String {
    format!("user.slice/user-{uid}.slice/user@{uid}.service")
}

/// The open and fenced slices' cgroups (relative).
pub fn open_cgroup() -> String {
    format!("{TOP_SLICE}/{OPEN_SLICE}")
}
pub fn fenced_cgroup() -> String {
    format!("{TOP_SLICE}/{FENCED_SLICE}")
}

/// A daemon port `apply` takes: digits only, no leading zero, 1024-65535.
pub fn daemon_port_ok(t: &str) -> Option<u16> {
    if t.is_empty() || t.len() > 5 || t.starts_with('0') || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = t.parse().ok()?;
    (1024..=65535).contains(&n).then_some(n as u16)
}

fn span_token((lo, hi): (u16, u16)) -> String {
    if lo == hi {
        lo.to_string()
    } else {
        format!("{lo}-{hi}")
    }
}

/// `k2_ports`' elements: [`FIXED_K2_PORTS`] and the daemon's ports, sorted,
/// a daemon port inside a fixed span left out (an interval set refuses
/// overlapping elements).
pub fn k2_port_spans(daemon: &[u16]) -> Vec<(u16, u16)> {
    let mut v: Vec<(u16, u16)> = FIXED_K2_PORTS.to_vec();
    for p in daemon {
        if !v.iter().any(|(lo, hi)| (*lo..=*hi).contains(p)) {
            v.push((*p, *p));
        }
    }
    v.sort_unstable();
    v
}

impl NftLayout {
    /// The layout's own checks: a uid that isn't root's, 1-2 distinct
    /// daemon ports, every path one nft may name, every App line with 1-2
    /// ports and a path that isn't the daemon's or a slice's.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.uid == 0 {
            return Err("the server's user is root");
        }
        if self.daemon_ports.is_empty() || self.daemon_ports.len() > MAX_DAEMON_PORTS {
            return Err("one or two daemon ports");
        }
        if self.daemon_ports.len() == 2 && self.daemon_ports[0] == self.daemon_ports[1] {
            return Err("the daemon ports repeat");
        }
        if self.daemon_ports.iter().any(|p| *p < 1024) {
            return Err("a daemon port below 1024");
        }
        let mut paths: Vec<&str> = vec![self.daemon_cgroup.as_str()];
        paths.extend(self.manager.as_deref());
        paths.extend(self.manager_apps.as_deref());
        for a in &self.apps {
            if a.ports.is_empty() || a.ports.len() > 2 {
                return Err("an App line names one or two ports");
            }
            paths.push(&a.path);
        }
        if !paths.iter().all(|p| cgroup_path_ok(p)) {
            return Err("a cgroup path nft can't name");
        }
        if self.daemon_cgroup.starts_with(TOP_SLICE) || self.daemon_cgroup == "user.slice" {
            return Err("the daemon's unit is an agents slice or user.slice");
        }
        Ok(())
    }

    /// Every cgroup the table names, in rule order (each once).
    pub fn cgroups(&self) -> Vec<Named> {
        let mut v = vec![Named { path: self.daemon_cgroup.clone(), level: level_of(&self.daemon_cgroup), line: "daemon" }];
        for a in &self.apps {
            v.push(Named { path: a.path.clone(), level: level_of(&a.path), line: "app_own" });
        }
        if self.apps_slice {
            v.push(Named { path: "k2apps.slice".into(), level: 1, line: "app_other" });
        }
        if let Some(m) = &self.manager_apps {
            v.push(Named { path: m.clone(), level: level_of(m), line: "app_other" });
        }
        if let Some(m) = &self.manager {
            v.push(Named { path: m.clone(), level: level_of(m), line: "manager" });
        }
        if self.user_slice {
            v.push(Named { path: "user.slice".into(), level: 1, line: "user" });
        }
        v.push(Named { path: open_cgroup(), level: 2, line: "open" });
        v.push(Named { path: fenced_cgroup(), level: 2, line: "fenced" });
        let mut seen: Vec<String> = Vec::new();
        v.retain(|n| {
            let fresh = !seen.contains(&n.path);
            seen.push(n.path.clone());
            fresh
        });
        v
    }
}

/// The protocol context every `th dport` match carries (the base chain
/// already keeps to TCP and UDP; nft wants it on the rule too).
const L4: &str = "meta l4proto { tcp, udp }";

fn sock(path: &str) -> String {
    format!("socket cgroupv2 level {} \"{path}\"", level_of(path))
}

/// `<match> counter name "<c>" limit … log prefix "…" level info accept`,
/// then `<match> accept` for what the limit lets past: every connection is
/// counted and accepted, at most [`LOG_RATE`] of them logged.
fn logged(out: &mut String, m: &str, counter: &str, line: LogLine) {
    out.push_str(&format!(
        "\t\t{m} counter name \"{counter}\" limit rate {LOG_RATE} log prefix \"{}\" level info accept\n",
        line.prefix()
    ));
    out.push_str(&format!("\t\t{m} accept\n"));
}

fn counted(out: &mut String, m: &str, counter: &str) {
    out.push_str(&format!("\t\t{m} counter name \"{counter}\" accept\n"));
}

/// The declarations: every counter, both sets and every chain, empty. With
/// `table` (add) semantics this creates what is missing and changes
/// nothing that exists.
fn skeleton(table: &str) -> String {
    let mut s = format!("table inet {table} {{\n");
    for c in COUNTERS {
        s.push_str(&format!("\tcounter {c} {{\n\t}}\n"));
    }
    for set in [K2_PORTS_SET, FENCED_PORTS_SET] {
        s.push_str(&format!("\tset {set} {{\n\t\ttype inet_service\n\t\tflags interval\n\t}}\n"));
    }
    s.push_str(&format!("\tchain {BASE_CHAIN} {{\n\t\ttype filter hook output priority filter; policy accept;\n\t}}\n"));
    for c in [MARK_CHAIN, LOCAL_CHAIN, FENCED_CHAIN] {
        s.push_str(&format!("\tchain {c} {{\n\t}}\n"));
    }
    s.push_str("}\n");
    s
}

/// The whole `nft -f` file: the declarations, then `flush table` (every
/// rule) and both sets, then the table's rules and elements. One
/// transaction: it loads whole or not at all, and the named counters keep
/// their counts across a re-apply. `Err` when the layout fails its checks.
pub fn ruleset(l: &NftLayout) -> Result<String, &'static str> {
    l.check()?;
    let uid = l.uid;
    let k2_ports: Vec<String> = k2_port_spans(&l.daemon_ports).into_iter().map(span_token).collect();
    let mut fenced_ports: Vec<u16> = l.daemon_ports.clone();
    fenced_ports.sort_unstable();
    let fenced_ports: Vec<String> = fenced_ports.iter().map(u16::to_string).collect();
    let open = open_cgroup();
    let fenced = fenced_cgroup();

    let mut local = String::new();
    // A2 ruling 1: the daemon's own cgroup, by name, first.
    counted(&mut local, &sock(&l.daemon_cgroup), "daemon");
    // A2 ruling 4: each App's own gateway and proxy ports, on its own cgroup.
    for a in &l.apps {
        let ports: Vec<String> = a.ports.iter().map(u16::to_string).collect();
        let ports = if ports.len() == 1 { ports[0].clone() } else { format!("{{ {} }}", ports.join(", ")) };
        counted(&mut local, &format!("{} {L4} th dport {ports}", sock(&a.path)), "app_own");
    }
    // ...and nothing else from k2apps.slice.
    if l.apps_slice {
        logged(&mut local, &sock("k2apps.slice"), "app_other", LogLine::AppOther);
    }
    if let Some(m) = &l.manager_apps {
        logged(&mut local, &sock(m), "app_other", LogLine::AppOther);
    }
    // A2 ruling 3: the K2 user's manager tree, before the owner's line. The
    // helper serves system-unit daemons only (a server), so it gets the open
    // agents' policy: counted. (A desktop's log-only line comes with a
    // helper that serves user units, if ever.)
    if let Some(m) = &l.manager {
        counted(&mut local, &sock(m), "manager");
    }
    // A2 ruling 2: the owner's logins (a boundary for fenced sessions only).
    if l.user_slice {
        counted(&mut local, &sock("user.slice"), "user");
    }
    // Open agents keep all of K2's ports (A1 inventory).
    counted(&mut local, &sock(&open), "open");
    // C1: the fenced slice to the daemon's port, logged until row 8 passes.
    logged(&mut local, &format!("{} {L4} th dport @{FENCED_PORTS_SET}", sock(&fenced)), "fenced_daemon", LogLine::FencedDaemon);
    logged(&mut local, &sock(&fenced), "fenced_k2", LogLine::FencedK2);
    // Stage 1: log and accept (the log is the inventory).
    local.push_str(&format!(
        "\t\tcounter name \"unlisted\" limit rate {LOG_RATE} log prefix \"{}\" level info accept\n\t\taccept\n",
        LogLine::Unlisted.prefix()
    ));

    let mut fen = String::new();
    counted(&mut fen, &format!("fib daddr type local {L4} th dport 53"), "fenced_dns");
    logged(&mut fen, "fib daddr type local", "fenced_local", LogLine::FencedLocal);
    // Review F3: broadcast and multicast (mDNS, SSDP, 255.255.255.255) are
    // the LAN's, not the internet's.
    logged(&mut fen, "fib daddr type { broadcast, multicast }", "fenced_lan", LogLine::FencedLan);
    logged(&mut fen, &format!("ip daddr {{ {LAN_V4} }}"), "fenced_lan", LogLine::FencedLan);
    logged(&mut fen, &format!("ip6 daddr {{ {LAN_V6} }}"), "fenced_lan", LogLine::FencedLan);
    // Review F2: the internet is counted, never logged (enforce keeps it
    // open; the log would record where agents connect for nothing).
    fen.push_str("\t\tcounter name \"fenced_internet\" accept\n");

    let table = table_name(uid);
    let mut s = skeleton(&table);
    s.push_str(&format!("flush table inet {table}\n"));
    for set in [K2_PORTS_SET, FENCED_PORTS_SET] {
        s.push_str(&format!("flush set inet {table} {set}\n"));
    }
    s.push_str(&format!(
        "table inet {table} {{\n\
         \tset {K2_PORTS_SET} {{\n\
         \t\ttype inet_service\n\
         \t\tflags interval\n\
         \t\telements = {{ {k2} }}\n\
         \t}}\n\
         \tset {FENCED_PORTS_SET} {{\n\
         \t\ttype inet_service\n\
         \t\tflags interval\n\
         \t\telements = {{ {fp} }}\n\
         \t}}\n\
         \tchain {BASE_CHAIN} {{\n\
         \t\ttype filter hook output priority filter; policy accept;\n\
         \t\tmeta skuid {uid} ct state new meta l4proto {{ tcp, udp }} jump {MARK_CHAIN}\n\
         \t}}\n\
         \tchain {MARK_CHAIN} {{\n\
         \t\tfib daddr type local {L4} th dport @{K2_PORTS_SET} jump {LOCAL_CHAIN}\n\
         \t\t{fsock} jump {FENCED_CHAIN}\n\
         \t}}\n\
         \tchain {LOCAL_CHAIN} {{\n\
         {local}\
         \t}}\n\
         \tchain {FENCED_CHAIN} {{\n\
         {fen}\
         \t}}\n\
         }}\n",
        k2 = k2_ports.join(", "),
        fp = fenced_ports.join(", "),
        fsock = sock(&fenced),
    ));
    Ok(s)
}

/// `agents nft remove`'s file for this daemon user's table only: `delete
/// table` behind a `table` (add), so it never fails on a box without it.
pub fn remove_script(uid: u32) -> String {
    let t = table_name(uid);
    format!("table inet {t}\ndelete table inet {t}\n")
}

/// The words of `nft list table inet k2agents_<uid>` with the counts taken out
/// (`packets N bytes M`) and the spacing folded: what the box rows compare
/// to see that two applies gave the same table.
pub fn listing_shape(listed: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in listed.lines() {
        let mut words: Vec<&str> = Vec::new();
        let mut it = line.split_whitespace().peekable();
        while let Some(w) = it.next() {
            if (w == "packets" || w == "bytes") && it.peek().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) {
                it.next();
                continue;
            }
            words.push(w);
        }
        if !words.is_empty() {
            out.push(words.join(" "));
        }
    }
    out.join("\n")
}

/// Whether a listing is this stage's table (its marker chain is there).
pub fn listing_is_stage1(listed: &str) -> bool {
    listed.lines().any(|l| l.trim() == format!("chain {MARK_CHAIN} {{"))
}

// ── verbs (`agents nft …`, protocol 20) ─────────────────────────────────

/// `agents nft apply <daemon port> [<heartbeat port>]`, `agents nft
/// remove`, `agents nft status`. All daemon class, with `agents setup`'s
/// caller check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NftVerb {
    Apply { ports: Vec<u16> },
    Remove,
    Status,
}

impl NftVerb {
    /// The argv after `agents nft`.
    pub fn parse(rest: &[&str]) -> Option<Self> {
        Some(match rest {
            ["apply", ports @ ..] => {
                if ports.is_empty() || ports.len() > MAX_DAEMON_PORTS {
                    return None;
                }
                let v: Vec<u16> = ports.iter().map(|p| daemon_port_ok(p)).collect::<Option<_>>()?;
                if v.len() == 2 && v[0] == v[1] {
                    return None;
                }
                NftVerb::Apply { ports: v }
            }
            ["remove"] => NftVerb::Remove,
            ["status"] => NftVerb::Status,
            _ => return None,
        })
    }

    /// The argv after `agents nft` (`parse(tail())` round-trips).
    pub fn tail(&self) -> Vec<String> {
        match self {
            NftVerb::Apply { ports } => {
                let mut v = vec!["apply".to_string()];
                v.extend(ports.iter().map(u16::to_string));
                v
            }
            NftVerb::Remove => vec!["remove".into()],
            NftVerb::Status => vec!["status".into()],
        }
    }

    /// The daemon's alone, like `agents setup`: the table names the
    /// daemon's own unit and says what each agent may reach.
    pub fn class(&self) -> crate::verbs::Class {
        crate::verbs::Class::Daemon
    }

    /// `status` changes nothing.
    pub fn reads_only(&self) -> bool {
        matches!(self, NftVerb::Status)
    }

    /// One of each (tests, docs).
    pub fn catalog() -> Vec<Self> {
        vec![NftVerb::Apply { ports: vec![41234] }, NftVerb::Apply { ports: vec![41234, 41235] }, NftVerb::Remove, NftVerb::Status]
    }
}

#[cfg(test)]
#[path = "agent_nft_tests.rs"]
mod tests;

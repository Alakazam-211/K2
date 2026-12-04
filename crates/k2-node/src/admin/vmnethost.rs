//! The microVM's network, root wiring (pool PRD §7.4, S3; step 8f; the
//! Steward's go, m_rLYWGacwrr, on the list in m_TYZ77uQHVX). The rules
//! themselves are [`super::vmnet`] (pure, golden-tested); this loads,
//! refreshes and removes them, makes each VM's tap, and turns forwarding
//! on and off.
//!
//! **Order, always.** The host table ([`HOST_TABLE`], the forward hook's
//! default drop) is loaded at root start, before any forwarding. A VM's
//! network comes up as: its tap (owned by the VM's VMM uid and gid), the
//! tap's sysctls, the gateway address, link up, its table, then
//! forwarding: the uplink's, then the tap's. It goes down in the reverse
//! order, and once no VM tap is left the uplink's forwarding goes off
//! again. Forwarding is per interface (`net.ipv4.conf.<if>.forwarding`;
//! the kernel forwards what arrives on an interface with it on), never
//! the global `ip_forward`, which stays 0.
//!
//! **Fail closed.** If a table of ours disappears while forwarding is on
//! (a `flush ruleset`: Ubuntu's own `nftables.service` starts with one), a
//! VM's packets would meet no rules of ours. The watch ([`NetEvents`],
//! [`refresh`]) wakes on every nftables table change and every address
//! change (netlink), and every [`WATCH_SECS`] regardless: a missing table
//! turns forwarding off on the uplink and every VM tap first, says so
//! loudly, reloads the tables, then turns forwarding back on. A changed
//! host address re-renders every VM table (each an atomic replace).
//!
//! **Ready** ([`net_ready`]) offers `public` only with a valid
//! `[microvm.net]` (infra required, the pinned pool home inside it), the
//! uplink there, the egress IP on the host, `nf_conntrack_max` enough for
//! every VM's flow cap plus [`CONNTRACK_RESERVE`], IPv6 forwarding off,
//! the host table loaded, and no forward drop K2 doesn't own (Docker's
//! iptables `FORWARD` policy drop is reported plainly; a foreign chain's
//! drop *rules* under an accept policy are not read). No DNAT, ever: no
//! rule here or in [`super::vmnet`] opens anything inbound.
//!
//! Only fixed argv (`ip`, `nft -f -`), never a shell; every name is
//! checked ([`valid_ifname`], [`is_vm_table`]) before it reaches a command
//! or a `/proc/sys` path.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::vm::{tap_name, VmUids};
use super::vmnet::{
    host_table, is_vm_table, remove_vm_table, valid_ifname, vm_addrs, vm_table, Cidr, Egress, VmNet, BLOCKED_V4, FLOWS_MAX, FLOWS_MIN, HOST_TABLE,
    NEW_BURST_MAX, NEW_PER_SEC_MAX,
};

/// Conntrack entries kept for the host itself beside every VM's cap.
pub const CONNTRACK_RESERVE: u64 = 65_536;
/// The watch looks at least this often, events or not.
pub const WATCH_SECS: u64 = 5;
/// Where root notes the uplink it turned forwarding on for (so it can be
/// turned off after a restart, even if the config changed).
pub const UPLINK_FILE: &str = "vm-uplink";

/// Ranges a `vm_range` may come from (always blocked as a destination).
const PRIVATE_V4: [&str; 4] = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10"];

/// Root's `[microvm.net]`. Absent: VMs get network `none` only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmNetConfig {
    /// The interface VM traffic leaves by (the default route's).
    pub uplink: String,
    /// The private range the VMs' /30s come from, by lease index.
    pub vm_range: String,
    /// The pool home, every K2 server this box talks to, the other pool
    /// nodes: never reachable from a guest. Required.
    pub infra: Vec<String>,
    /// The pool home's addresses, resolved and pinned when this file was
    /// written. Each must be inside `infra`, or no VM gets `public`.
    pub pool_home: Vec<IpAddr>,
    /// The host's extra IP for VMs (SNAT). Absent: masquerade behind the
    /// uplink's address (phase 1).
    #[serde(default)]
    pub egress_ip: Option<Ipv4Addr>,
    /// New flows (TCP and UDP) per second per VM, and the burst over it.
    #[serde(default = "default_per_sec")]
    pub new_per_sec: u32,
    #[serde(default = "default_burst")]
    pub new_burst: u32,
    /// Live flows per VM.
    #[serde(default = "default_flows")]
    pub max_flows: u32,
}

fn default_per_sec() -> u32 {
    50
}
fn default_burst() -> u32 {
    100
}
fn default_flows() -> u32 {
    4096
}

/// A checked `[microvm.net]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetPlan {
    pub uplink: String,
    pub vm_range: Cidr,
    pub infra: Vec<Cidr>,
    pub egress: Egress,
    pub new_per_sec: u32,
    pub new_burst: u32,
    pub max_flows: u32,
    /// VMs at once (the id range's slots): the conntrack sizing.
    pub slots: u32,
}

/// Is `inner` wholly inside `outer`?
fn within(outer: &Cidr, inner: &Cidr) -> bool {
    outer.len <= inner.len && outer.contains(inner.addr)
}

fn v4_blocked(ip: Ipv4Addr) -> bool {
    BLOCKED_V4
        .iter()
        .any(|c| Cidr::parse(c).expect("a valid built-in range").contains(IpAddr::V4(ip)))
}

impl VmNetConfig {
    /// Check it for an id range of `slots` VMs.
    pub fn check(&self, slots: u32) -> Result<NetPlan, String> {
        let e = |m: String| format!("[microvm.net] {m}");
        if !valid_ifname(&self.uplink) || self.uplink.starts_with("k2v") {
            return Err(e(format!(
                "uplink {:?}: an interface name (1-15 of A-Z a-z 0-9 . _ -), not a VM tap",
                self.uplink
            )));
        }
        let vm_range = Cidr::parse(&self.vm_range).map_err(e)?;
        if !PRIVATE_V4.iter().any(|p| within(&Cidr::parse(p).expect("a valid built-in range"), &vm_range)) {
            return Err(e(format!(
                "vm_range {vm_range}: inside 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 or 100.64.0.0/10"
            )));
        }
        if slots == 0 {
            return Err(e("no VM ids".into()));
        }
        vm_addrs(vm_range, slots - 1).map_err(|m| e(format!("{m} (the id range has {slots} slots)")))?;
        if self.infra.is_empty() {
            return Err(e("infra: required (the pool home and every K2 server and pool node)".into()));
        }
        let infra = self
            .infra
            .iter()
            .map(|c| Cidr::parse(c).map_err(|m| e(format!("infra: {m}"))))
            .collect::<Result<Vec<_>, _>>()?;
        if self.pool_home.is_empty() {
            return Err(e("pool_home: required (its addresses, pinned)".into()));
        }
        for a in &self.pool_home {
            if !infra.iter().any(|c| c.contains(*a)) {
                return Err(e(format!("pool_home {a} is not inside infra")));
            }
        }
        if !(1..=NEW_PER_SEC_MAX).contains(&self.new_per_sec) || !(1..=NEW_BURST_MAX).contains(&self.new_burst) {
            return Err(e(format!("new flows: 1-{NEW_PER_SEC_MAX}/s, burst 1-{NEW_BURST_MAX}")));
        }
        if !(FLOWS_MIN..=FLOWS_MAX).contains(&self.max_flows) {
            return Err(e(format!("max_flows: {FLOWS_MIN}-{FLOWS_MAX}")));
        }
        let egress = match self.egress_ip {
            Some(ip) if v4_blocked(ip) => return Err(e(format!("egress_ip {ip}: not a public address"))),
            Some(ip) => Egress::Ip(ip),
            None => Egress::Masquerade,
        };
        Ok(NetPlan {
            uplink: self.uplink.clone(),
            vm_range,
            infra,
            egress,
            new_per_sec: self.new_per_sec,
            new_burst: self.new_burst,
            max_flows: self.max_flows,
            slots,
        })
    }
}

impl NetPlan {
    /// VM `key`'s rules at lease `index`, blocking `host_addrs`.
    pub fn vm(&self, key: &str, index: u32, host_addrs: Vec<IpAddr>) -> VmNet {
        VmNet {
            key: key.to_string(),
            vm_range: self.vm_range,
            index,
            host_addrs,
            infra: self.infra.clone(),
            egress: self.egress,
            new_per_sec: self.new_per_sec,
            new_burst: self.new_burst,
            max_flows: self.max_flows,
        }
    }

    /// Conntrack entries every VM's cap plus the host's reserve need.
    pub fn conntrack_needed(&self) -> u64 {
        u64::from(self.max_flows) * u64::from(self.slots) + CONNTRACK_RESERVE
    }
}

/// What Ready reads off the machine for the network.
#[derive(Debug, Clone)]
pub struct NetFacts {
    pub conntrack_max: Result<u64, String>,
    /// `net.ipv6.conf.all.forwarding`.
    pub ipv6_forwarding: Result<bool, String>,
    /// Forward drops K2 doesn't own ([`foreign_forward_drops`]).
    pub foreign_forward: Result<Vec<String>, String>,
    /// The inet tables loaded.
    pub tables: Result<BTreeSet<String>, String>,
    /// The interfaces.
    pub links: BTreeSet<String>,
    pub host_addrs: Vec<IpAddr>,
}

/// May VMs here get `public`? The checked plan, or why not. Pure.
pub fn net_ready(net: Option<&VmNetConfig>, slots: u32, f: &NetFacts) -> Result<NetPlan, String> {
    let net = net.ok_or("no [microvm.net]: VMs get network none only")?;
    let p = net.check(slots)?;
    let mut why = Vec::new();
    if !f.links.contains(&p.uplink) {
        why.push(format!("the uplink {} isn't here", p.uplink));
    }
    if let Egress::Ip(ip) = p.egress {
        if !f.host_addrs.contains(&IpAddr::V4(ip)) {
            why.push(format!("egress_ip {ip} isn't an address of this host"));
        }
    }
    match &f.conntrack_max {
        Ok(n) if *n < p.conntrack_needed() => why.push(format!(
            "nf_conntrack_max {n} is below {} ({} flows x {} VMs + {CONNTRACK_RESERVE} for the host)",
            p.conntrack_needed(),
            p.max_flows,
            p.slots
        )),
        Ok(_) => {}
        Err(e) => why.push(format!("nf_conntrack_max: {e}")),
    }
    match &f.ipv6_forwarding {
        Ok(false) => {}
        Ok(true) => why.push("IPv6 forwarding is on (net.ipv6.conf.all.forwarding=1); VMs get no IPv6 and the host must not route it".into()),
        Err(e) => why.push(format!("IPv6 forwarding: {e}")),
    }
    match &f.foreign_forward {
        Ok(d) if d.is_empty() => {}
        Ok(d) => why.push(format!("a forward drop K2 doesn't own would drop VM traffic: {}", d.join("; "))),
        Err(e) => why.push(format!("the forward chains: {e}")),
    }
    match &f.tables {
        Ok(t) if t.contains(HOST_TABLE) => {}
        Ok(_) => why.push(format!(
            "the {HOST_TABLE} table isn't loaded (root loads it at start, before any forwarding; see its log)"
        )),
        Err(e) => why.push(format!("nft: {e}")),
    }
    if why.is_empty() {
        Ok(p)
    } else {
        Err(why.join("; "))
    }
}

/// The forward base chains with policy drop that aren't K2's, from
/// `nft -j list chains`. Pure.
pub fn foreign_forward_drops(json: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j: {e}"))?;
    let items = v["nftables"].as_array().ok_or("nft -j: no nftables array")?;
    let mut out = Vec::new();
    for c in items.iter().filter_map(|i| i.get("chain")) {
        let (fam, table, name) = (
            c["family"].as_str().unwrap_or("?"),
            c["table"].as_str().unwrap_or("?"),
            c["name"].as_str().unwrap_or("?"),
        );
        let ours = fam == "inet" && (table == HOST_TABLE || is_vm_table(table));
        if c["hook"] == "forward" && c["policy"] == "drop" && !ours {
            out.push(format!("{fam} {table} chain {name} (policy drop)"));
        }
    }
    Ok(out)
}

/// The inet tables in `nft -j list tables`. Pure.
pub fn inet_tables(json: &str) -> Result<BTreeSet<String>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j: {e}"))?;
    let items = v["nftables"].as_array().ok_or("nft -j: no nftables array")?;
    Ok(items
        .iter()
        .filter_map(|i| i.get("table"))
        .filter(|t| t["family"] == "inet")
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect())
}

fn strs(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// `ip` argv: a persistent tap the VM's VMM (uid and gid) may attach to.
pub fn tap_argvs(tap: &str, uids: VmUids) -> Vec<Vec<String>> {
    let (u, g) = (uids.vmm.to_string(), uids.gid.to_string());
    vec![strs(&["tuntap", "add", "dev", tap, "mode", "tap", "user", &u, "group", &g])]
}

/// `ip` argv: the tap's gateway address (its /30), then link up.
pub fn addr_argvs(tap: &str, gateway: Ipv4Addr) -> Vec<Vec<String>> {
    vec![
        strs(&["addr", "add", &format!("{gateway}/30"), "dev", tap]),
        strs(&["link", "set", "dev", tap, "up"]),
    ]
}

/// `ip` argv: the tap gone.
pub fn del_argv(tap: &str) -> Vec<String> {
    strs(&["link", "del", "dev", tap])
}

/// `/proc/sys` path of an interface's setting.
fn conf(v: &str, ifname: &str, what: &str) -> PathBuf {
    Path::new("/proc/sys/net").join(v).join("conf").join(ifname).join(what)
}

/// The tap's sysctls, set before its address and link up (the Steward's
/// point 4): no IPv6 on it at all (so no link-local address either), no
/// proxy ARP, no redirects either way, no source routes. Its forwarding
/// is turned on last, after its table.
pub fn tap_sysctls(tap: &str) -> Vec<(PathBuf, &'static str)> {
    vec![
        (conf("ipv6", tap, "disable_ipv6"), "1"),
        (conf("ipv4", tap, "proxy_arp"), "0"),
        (conf("ipv4", tap, "accept_redirects"), "0"),
        (conf("ipv4", tap, "send_redirects"), "0"),
        (conf("ipv4", tap, "accept_source_route"), "0"),
        (conf("ipv4", tap, "forwarding"), "0"),
    ]
}

/// An interface's IPv4 forwarding setting.
pub fn forwarding_path(ifname: &str) -> PathBuf {
    conf("ipv4", ifname, "forwarding")
}

/// What root runs for the network; tests record it instead.
pub trait VmNetHost {
    /// Bring VM `key`'s network up at lease `index` for `uids` (see the
    /// module doc for the order). All or nothing: a failure takes down what
    /// was made.
    fn up(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String>;
    /// Take VM `key`'s network down (fine if it has none): its forwarding,
    /// its tap, its table; the uplink's forwarding once no VM tap is left.
    fn down(&self, key: &str) -> Result<(), String>;
    /// Remove every VM table and tap whose key isn't in `live`. Lines to log.
    fn sweep(&self, live: &[String]) -> Vec<String>;
}

/// Makes a VM's link: a tap in root; a veth in the root proof.
pub type LinkFn = fn(&str, VmUids) -> Vec<Vec<String>>;

/// The machine.
pub struct SystemNet {
    /// The checked `[microvm.net]`, if it is valid.
    pub plan: Option<NetPlan>,
    /// Root's state dir ([`UPLINK_FILE`]).
    pub state_dir: PathBuf,
    pub link: LinkFn,
}

fn find_prog(name: &str) -> Option<PathBuf> {
    ["/usr/sbin", "/sbin", "/usr/bin", "/bin"]
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

fn run(name: &str, args: &[String], stdin: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    let prog = find_prog(name).ok_or_else(|| format!("{name} not found"))?;
    let mut child = std::process::Command::new(prog)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name}: {e}"))?;
    if let Some(s) = stdin {
        child.stdin.take().expect("piped").write_all(s.as_bytes()).map_err(|e| format!("{name}: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("{name}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("{name} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn ip(args: &[String]) -> Result<(), String> {
    run("ip", args, None).map(|_| ())
}

/// One atomic `nft -f -`.
pub fn nft_load(script: &str) -> Result<(), String> {
    run("nft", &strs(&["-f", "-"]), Some(script)).map(|_| ())
}

/// The inet tables loaded now.
pub fn tables_now() -> Result<BTreeSet<String>, String> {
    inet_tables(&run("nft", &strs(&["-j", "list", "tables"]), None)?)
}

/// The forward drops K2 doesn't own: nft's, and a legacy iptables
/// `filter` table if one is loaded (its policy isn't read here).
pub fn foreign_forward_now() -> Result<Vec<String>, String> {
    let mut d = foreign_forward_drops(&run("nft", &strs(&["-j", "list", "chains"]), None)?)?;
    if let Ok(t) = std::fs::read_to_string("/proc/net/ip_tables_names") {
        if t.lines().any(|l| l.trim() == "filter") {
            d.push("a legacy iptables filter table is loaded (its FORWARD policy isn't read here)".into());
        }
    }
    Ok(d)
}

fn write_sysctl(p: &Path, v: &str) -> Result<(), String> {
    std::fs::write(p, v).map_err(|e| format!("{}: {e}", p.display()))
}

fn read_sysctl(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p)
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// The interfaces now.
pub fn links_now() -> BTreeSet<String> {
    std::fs::read_dir("/sys/class/net")
        .map(|d| d.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()).collect())
        .unwrap_or_default()
}

fn vm_taps_now() -> BTreeSet<String> {
    links_now().into_iter().filter(|l| is_vm_table(l)).collect()
}

/// Every address on every interface now.
#[cfg(target_os = "linux")]
pub fn host_addrs_now() -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list we free with freeifaddrs; we only
    // read each node's address as the family it says it is.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut p = head;
        while !p.is_null() {
            let a = (*p).ifa_addr;
            if !a.is_null() {
                match i32::from((*a).sa_family) {
                    libc::AF_INET => {
                        let s = &*(a as *const libc::sockaddr_in);
                        out.push(IpAddr::V4(Ipv4Addr::from(u32::from_be(s.sin_addr.s_addr))));
                    }
                    libc::AF_INET6 => {
                        let s = &*(a as *const libc::sockaddr_in6);
                        out.push(IpAddr::V6(s.sin6_addr.s6_addr.into()));
                    }
                    _ => {}
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(head);
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(not(target_os = "linux"))]
pub fn host_addrs_now() -> Vec<IpAddr> {
    vec![]
}

/// Ready's facts, read now.
pub fn facts_now() -> NetFacts {
    NetFacts {
        conntrack_max: read_sysctl(Path::new("/proc/sys/net/netfilter/nf_conntrack_max"))
            .and_then(|s| s.parse().map_err(|_| format!("nf_conntrack_max: {s:?}")))
            .map_err(|e| {
                if e.contains("No such file") {
                    "nf_conntrack isn't loaded".to_string()
                } else {
                    e
                }
            }),
        ipv6_forwarding: read_sysctl(Path::new("/proc/sys/net/ipv6/conf/all/forwarding")).map(|s| s != "0"),
        foreign_forward: foreign_forward_now(),
        tables: tables_now(),
        links: links_now(),
        host_addrs: host_addrs_now(),
    }
}

/// At root start: load the host table for `uplink` (before any
/// forwarding), unless something else already routes here (`ip_forward`
/// on) or drops forwards (it would break, or break VMs). Lines to log.
pub fn at_root_start(uplink: &str) -> Vec<String> {
    let global = read_sysctl(Path::new("/proc/sys/net/ipv4/ip_forward"));
    if global.as_deref() != Ok("0") {
        return vec![format!(
            "VM network: ip_forward is {global:?}: something else routes on this box; {HOST_TABLE} not loaded, VMs get network none"
        )];
    }
    match foreign_forward_now() {
        Ok(d) if !d.is_empty() => return vec![format!("VM network: a forward drop K2 doesn't own: {}; VMs get network none", d.join("; "))],
        Err(e) => return vec![format!("VM network: the forward chains: {e}; VMs get network none")],
        Ok(_) => {}
    }
    match host_table(uplink).and_then(|s| nft_load(&s)) {
        Ok(()) => vec![format!("VM network: {HOST_TABLE} loaded (forward policy drop; only k2v* <-> {uplink})")],
        Err(e) => vec![format!("VM network: {HOST_TABLE}: {e}; VMs get network none")],
    }
}

impl SystemNet {
    fn uplink_file(&self) -> PathBuf {
        self.state_dir.join(UPLINK_FILE)
    }

    fn plan(&self) -> Result<&NetPlan, String> {
        self.plan.as_ref().ok_or_else(|| "no valid [microvm.net]".to_string())
    }

    /// The uplink's forwarding on: noted first, so a restart can turn it
    /// off. Only after the host table is there.
    fn uplink_on(&self, uplink: &str) -> Result<(), String> {
        if !tables_now()?.contains(HOST_TABLE) {
            nft_load(&host_table(uplink)?)?;
        }
        std::fs::write(self.uplink_file(), uplink).map_err(|e| format!("{}: {e}", self.uplink_file().display()))?;
        write_sysctl(&forwarding_path(uplink), "1")
    }

    /// The uplink's forwarding off (the noted one and the config's), once
    /// no VM tap is left.
    fn uplink_off_if_idle(&self) -> Result<(), String> {
        if !vm_taps_now().is_empty() {
            return Ok(());
        }
        let mut ups = BTreeSet::new();
        if let Ok(u) = std::fs::read_to_string(self.uplink_file()) {
            ups.insert(u.trim().to_string());
        }
        if let Some(p) = &self.plan {
            ups.insert(p.uplink.clone());
        }
        let mut errs = Vec::new();
        for u in ups.iter().filter(|u| valid_ifname(u) && !u.starts_with("k2v")) {
            if forwarding_path(u).exists() {
                if let Err(e) = write_sysctl(&forwarding_path(u), "0") {
                    errs.push(e);
                }
            }
        }
        if errs.is_empty() {
            let _ = std::fs::remove_file(self.uplink_file());
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }

    fn up_steps(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String> {
        let p = self.plan()?;
        let n = p.vm(key, index, host_addrs_now());
        let names = n.names()?;
        let script = vm_table(&n)?;
        if links_now().contains(&names.tap) {
            return Err(format!("{} already exists", names.tap));
        }
        for a in (self.link)(&names.tap, uids) {
            ip(&a)?;
        }
        for (path, v) in tap_sysctls(&names.tap) {
            write_sysctl(&path, v)?;
        }
        for a in addr_argvs(&names.tap, names.gateway) {
            ip(&a)?;
        }
        nft_load(&script)?;
        self.uplink_on(&p.uplink)?;
        write_sysctl(&forwarding_path(&names.tap), "1")
    }
}

impl VmNetHost for SystemNet {
    fn up(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String> {
        self.up_steps(key, index, uids).inspect_err(|_| {
            if let Err(d) = self.down(key) {
                crate::nlog!("admin executor: VM {key}: undo its network: {d}");
            }
        })
    }

    fn down(&self, key: &str) -> Result<(), String> {
        let tap = tap_name(key);
        let mut errs = Vec::new();
        if links_now().contains(&tap) {
            let _ = write_sysctl(&forwarding_path(&tap), "0");
            if let Err(e) = ip(&del_argv(&tap)) {
                errs.push(e);
            }
        }
        if let Err(e) = remove_vm_table(key).and_then(|s| nft_load(&s)) {
            errs.push(e);
        }
        if let Err(e) = self.uplink_off_if_idle() {
            errs.push(e);
        }
        if errs.is_empty() {
            Ok(())
        } else {
            Err(errs.join("; "))
        }
    }

    fn sweep(&self, live: &[String]) -> Vec<String> {
        let keep: BTreeSet<String> = live.iter().map(|k| tap_name(k)).collect();
        let mut out = Vec::new();
        for tap in vm_taps_now().difference(&keep) {
            let _ = write_sysctl(&forwarding_path(tap), "0");
            match ip(&del_argv(tap)) {
                Ok(()) => out.push(format!("VM network: tap {tap} had no live VM; removed")),
                Err(e) => out.push(format!("VM network: tap {tap}: {e}")),
            }
        }
        match tables_now() {
            Ok(t) => {
                for table in t.iter().filter(|t| is_vm_table(t) && !keep.contains(*t)) {
                    let s = format!("add table inet {table}\ndelete table inet {table}\n");
                    match nft_load(&s) {
                        Ok(()) => out.push(format!("VM network: table {table} had no live VM; removed")),
                        Err(e) => out.push(format!("VM network: table {table}: {e}")),
                    }
                }
            }
            Err(e) => out.push(format!("VM network: {e}")),
        }
        if let Err(e) = self.uplink_off_if_idle() {
            out.push(format!("VM network: the uplink's forwarding: {e}"));
        }
        out
    }
}

/// The addresses the VM tables were last rendered with.
fn rendered() -> &'static Mutex<Option<Vec<IpAddr>>> {
    static R: OnceLock<Mutex<Option<Vec<IpAddr>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// What the watch must do. Pure.
#[derive(Debug, PartialEq, Eq)]
pub enum Fix {
    Nothing,
    /// A table is gone: forwarding off first, reload, forwarding on.
    Reload {
        missing: Vec<String>,
    },
    /// The host's addresses changed: re-render the VM tables.
    Rerender,
}

/// `taps`: the live VMs' taps that exist; `tables`: the inet tables now.
pub fn fix_for(taps: &[String], tables: &BTreeSet<String>, addrs_changed: bool) -> Fix {
    if taps.is_empty() {
        return Fix::Nothing;
    }
    let mut missing: Vec<String> = std::iter::once(HOST_TABLE.to_string())
        .chain(taps.iter().cloned())
        .filter(|t| !tables.contains(t))
        .collect();
    missing.sort();
    if !missing.is_empty() {
        Fix::Reload { missing }
    } else if addrs_changed {
        Fix::Rerender
    } else {
        Fix::Nothing
    }
}

/// The watch's tick (under the VM lock): `live` is every live lease's key
/// and index. Lines to log.
pub fn refresh(net: &SystemNet, live: &[(String, u32)]) -> Vec<String> {
    let Some(p) = &net.plan else { return vec![] };
    let links = links_now();
    let vms: Vec<(String, u32, String)> = live
        .iter()
        .map(|(k, i)| (k.clone(), *i, tap_name(k)))
        .filter(|(_, _, t)| links.contains(t))
        .collect();
    if vms.is_empty() {
        return match net.uplink_off_if_idle() {
            Ok(()) => vec![],
            Err(e) => vec![format!("VM network: the uplink's forwarding: {e}")],
        };
    }
    let addrs = host_addrs_now();
    let changed = rendered().lock().unwrap_or_else(|e| e.into_inner()).as_ref() != Some(&addrs);
    let tables = match tables_now() {
        Ok(t) => t,
        Err(e) => return vec![format!("VM network: {e}")],
    };
    let taps: Vec<String> = vms.iter().map(|v| v.2.clone()).collect();
    let mut out = Vec::new();
    let load_all = |out: &mut Vec<String>| {
        let mut ok = true;
        for (k, i, _) in &vms {
            if let Err(e) = vm_table(&p.vm(k, *i, addrs.clone())).and_then(|s| nft_load(&s)) {
                out.push(format!("VM network: VM {k}: reload its table: {e}"));
                ok = false;
            }
        }
        ok
    };
    match fix_for(&taps, &tables, changed) {
        Fix::Nothing => {}
        Fix::Rerender => {
            if load_all(&mut out) {
                *rendered().lock().unwrap_or_else(|e| e.into_inner()) = Some(addrs.clone());
                out.push(format!("VM network: the host's addresses changed; {} VM table(s) re-rendered", vms.len()));
            }
        }
        Fix::Reload { missing } => {
            // Forwarding off first: until the tables are back, nothing routes.
            for t in std::iter::once(p.uplink.as_str()).chain(taps.iter().map(String::as_str)) {
                let _ = write_sysctl(&forwarding_path(t), "0");
            }
            out.push(format!(
                "VM network: LOST: table(s) {} disappeared while forwarding was on (a flush ruleset?); forwarding is off on {} and every VM tap until they are reloaded",
                missing.join(", "),
                p.uplink
            ));
            let host = host_table(&p.uplink).and_then(|s| nft_load(&s));
            if let Err(e) = &host {
                out.push(format!("VM network: reload {HOST_TABLE}: {e}; forwarding stays off"));
            } else if load_all(&mut out) {
                *rendered().lock().unwrap_or_else(|e| e.into_inner()) = Some(addrs.clone());
                let on = write_sysctl(&forwarding_path(&p.uplink), "1").and_then(|()| taps.iter().try_for_each(|t| write_sysctl(&forwarding_path(t), "1")));
                match on {
                    Ok(()) => out.push("VM network: tables reloaded; forwarding back on".into()),
                    Err(e) => out.push(format!("VM network: forwarding back on: {e}")),
                }
            } else {
                out.push("VM network: a VM table didn't reload; forwarding stays off".into());
            }
        }
    }
    out
}

/// Note the addresses VM tables were rendered with at a start.
pub fn note_rendered(addrs: Vec<IpAddr>) {
    *rendered().lock().unwrap_or_else(|e| e.into_inner()) = Some(addrs);
}

/// Wakes the watch on nftables table changes and address changes
/// (netlink multicast). Best effort: without it the watch still looks
/// every [`WATCH_SECS`].
pub struct NetEvents {
    #[cfg(target_os = "linux")]
    fds: Vec<std::os::fd::OwnedFd>,
}

#[cfg(target_os = "linux")]
fn netlink(proto: i32, groups: u32) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: a fresh socket we own; bind with a zeroed sockaddr_nl we fill.
    unsafe {
        let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, proto);
        if fd < 0 {
            return None;
        }
        let fd = std::os::fd::OwnedFd::from_raw_fd(fd);
        let mut sa: libc::sockaddr_nl = std::mem::zeroed();
        sa.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        sa.nl_groups = groups;
        let r = libc::bind(
            std::os::fd::AsRawFd::as_raw_fd(&fd),
            &sa as *const libc::sockaddr_nl as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        );
        (r == 0).then_some(fd)
    }
}

impl NetEvents {
    #[cfg(target_os = "linux")]
    pub fn open() -> Self {
        // NFNLGRP_NFTABLES is group 7 of NETLINK_NETFILTER.
        const NFNLGRP_NFTABLES: u32 = 7;
        let route = (libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV6_IFADDR | libc::RTMGRP_LINK) as u32;
        let fds = [
            netlink(libc::NETLINK_ROUTE, route),
            netlink(libc::NETLINK_NETFILTER, 1 << (NFNLGRP_NFTABLES - 1)),
        ]
        .into_iter()
        .flatten()
        .collect();
        NetEvents { fds }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open() -> Self {
        NetEvents {}
    }

    /// Wait for an event or `max`, then read every pending message (a
    /// change of any kind means look again).
    #[cfg(target_os = "linux")]
    pub fn wait(&self, max: Duration) {
        use std::os::fd::AsRawFd;
        if self.fds.is_empty() {
            std::thread::sleep(max);
            return;
        }
        let mut p: Vec<libc::pollfd> = self
            .fds
            .iter()
            .map(|f| libc::pollfd {
                fd: f.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // SAFETY: poll on fds we own, then non-blocking reads into a buffer we own.
        unsafe {
            libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, max.as_millis().min(i32::MAX as u128) as i32);
            let mut buf = [0u8; 16384];
            for f in &self.fds {
                while libc::recv(f.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) > 0 {}
            }
        }
        // Let a burst of changes settle into one look.
        std::thread::sleep(Duration::from_millis(50));
    }

    #[cfg(not(target_os = "linux"))]
    pub fn wait(&self, max: Duration) {
        std::thread::sleep(max);
    }
}

/// Tests' stand-in: records what root would do.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    pub struct RecordedNet {
        pub log: RefCell<Vec<String>>,
        pub fail_up: RefCell<bool>,
        pub fail_down: RefCell<bool>,
    }

    impl VmNetHost for RecordedNet {
        fn up(&self, key: &str, index: u32, uids: VmUids) -> Result<(), String> {
            self.log.borrow_mut().push(format!("up {} {index} {}:{}", tap_name(key), uids.vmm, uids.gid));
            if *self.fail_up.borrow() {
                return Err("planted up failure".into());
            }
            Ok(())
        }
        fn down(&self, key: &str) -> Result<(), String> {
            self.log.borrow_mut().push(format!("down {}", tap_name(key)));
            if *self.fail_down.borrow() {
                return Err("planted down failure".into());
            }
            Ok(())
        }
        fn sweep(&self, live: &[String]) -> Vec<String> {
            self.log
                .borrow_mut()
                .push(format!("sweep {}", live.iter().map(|k| tap_name(k)).collect::<Vec<_>>().join(",")));
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The guest's namespace in the root proof (the veth's far end).
    const PROOF_GUEST_NS: &str = "k2vproofg";

    fn proof_veth(tap: &str, _u: VmUids) -> Vec<Vec<String>> {
        vec![strs(&["link", "add", tap, "type", "veth", "peer", "name", "eth0", "netns", PROOF_GUEST_NS])]
    }

    /// The 8f proof on a pool host (root; the script makes the namespaces and
    /// probes): one step of the real wiring per run, by `K2_VMNET_PROOF`.
    /// Nothing without it.
    #[test]
    fn as_root_the_vm_network_proof_step() {
        let Ok(step) = std::env::var("K2_VMNET_PROOF") else { return };
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
        let cfg: VmNetConfig = toml::from_str(&std::fs::read_to_string(env("K2_VMNET_TOML")).unwrap()).unwrap();
        let slots = 16;
        let plan = cfg.check(slots).unwrap();
        let key = env("K2_VMNET_KEY");
        let index: u32 = env("K2_VMNET_INDEX").parse().unwrap();
        let link: LinkFn = if env("K2_VMNET_LINK") == "tap" { tap_argvs } else { proof_veth };
        let net = SystemNet {
            plan: Some(plan.clone()),
            state_dir: env("K2_VMNET_STATE").into(),
            link,
        };
        let uids = VmUids {
            vmm: 2_000_000_001,
            worker: 2_000_000_002,
            gid: 2_000_000_000,
        };
        let out: Vec<String> = match step.as_str() {
            "start" => at_root_start(&plan.uplink),
            "up" => vec![format!("{:?}", net.up(&key, index, uids))],
            "table" => vec![format!("{:?}", vm_table(&plan.vm(&key, index, host_addrs_now())).and_then(|s| nft_load(&s)))],
            "down" => vec![format!("{:?}", net.down(&key))],
            "sweep" => net.sweep(
                &std::env::var("K2_VMNET_LIVE")
                    .map(|l| l.split(',').filter(|k| !k.is_empty()).map(String::from).collect::<Vec<_>>())
                    .unwrap_or_default(),
            ),
            "refresh" => refresh(&net, &[(key.clone(), index)]),
            "ready" => vec![format!("{:?}", net_ready(Some(&cfg), slots, &facts_now()).map(|_| "public offered"))],
            "wake" => {
                let ev = NetEvents::open();
                let t = std::time::Instant::now();
                ev.wait(Duration::from_secs(30));
                vec![format!("woke after {} ms", t.elapsed().as_millis())]
            }
            other => panic!("step {other}"),
        };
        for l in out {
            println!("K2VMNET {step}: {l}");
        }
    }

    fn cfg() -> VmNetConfig {
        VmNetConfig {
            uplink: "eno1".into(),
            vm_range: "10.213.0.0/16".into(),
            infra: vec!["198.51.100.10".into(), "203.0.113.128/25".into()],
            pool_home: vec!["198.51.100.10".parse().unwrap()],
            egress_ip: None,
            new_per_sec: 50,
            new_burst: 100,
            max_flows: 4096,
        }
    }

    fn facts() -> NetFacts {
        NetFacts {
            conntrack_max: Ok(262_144),
            ipv6_forwarding: Ok(false),
            foreign_forward: Ok(vec![]),
            tables: Ok(["k2_host_fw", HOST_TABLE].iter().map(|s| s.to_string()).collect()),
            links: ["lo", "eno1"].iter().map(|s| s.to_string()).collect(),
            host_addrs: vec!["203.0.113.154".parse().unwrap()],
        }
    }

    #[test]
    fn the_config_is_checked() {
        let p = cfg().check(16).unwrap();
        assert_eq!(p.egress, Egress::Masquerade);
        assert_eq!(p.conntrack_needed(), 4096 * 16 + CONNTRACK_RESERVE);
        let toml = "uplink = \"eno1\"\nvm_range = \"10.213.0.0/16\"\ninfra = [\"198.51.100.10\"]\npool_home = [\"198.51.100.10\"]\n";
        let c: VmNetConfig = toml::from_str(toml).unwrap();
        assert_eq!((c.new_per_sec, c.new_burst, c.max_flows, c.egress_ip), (50, 100, 4096, None));
        assert!(
            toml::from_str::<VmNetConfig>(&format!("{toml}dnat = true\n")).is_err(),
            "unknown fields refused"
        );
        let bad: Vec<(VmNetConfig, &str)> = vec![
            (
                VmNetConfig {
                    uplink: "k2vf29c4549775c".into(),
                    ..cfg()
                },
                "uplink",
            ),
            (
                VmNetConfig {
                    uplink: "eno1*".into(),
                    ..cfg()
                },
                "uplink",
            ),
            (
                VmNetConfig {
                    vm_range: "8.8.0.0/16".into(),
                    ..cfg()
                },
                "inside 10.0.0.0/8",
            ),
            (
                VmNetConfig {
                    vm_range: "10.213.0.0/29".into(),
                    ..cfg()
                },
                "slots",
            ),
            (VmNetConfig { infra: vec![], ..cfg() }, "infra: required"),
            (
                VmNetConfig {
                    infra: vec!["198.51.100.10/8".into()],
                    ..cfg()
                },
                "host bits",
            ),
            (VmNetConfig { pool_home: vec![], ..cfg() }, "pool_home: required"),
            (
                VmNetConfig {
                    pool_home: vec!["198.51.100.11".parse().unwrap()],
                    ..cfg()
                },
                "not inside infra",
            ),
            (
                VmNetConfig {
                    egress_ip: Some("10.0.0.5".parse().unwrap()),
                    ..cfg()
                },
                "not a public address",
            ),
            (VmNetConfig { new_per_sec: 0, ..cfg() }, "new flows"),
            (VmNetConfig { max_flows: 70_000, ..cfg() }, "max_flows"),
        ];
        for (c, want) in bad {
            let e = c.check(16).unwrap_err();
            assert!(e.contains(want), "{e} (wanted {want})");
        }
    }

    #[test]
    fn public_is_offered_only_when_every_check_holds() {
        assert!(net_ready(Some(&cfg()), 16, &facts()).is_ok());
        assert!(net_ready(None, 16, &facts()).unwrap_err().contains("network none only"));
        let cases: Vec<(NetFacts, &str)> = vec![
            (
                NetFacts {
                    conntrack_max: Ok(100_000),
                    ..facts()
                },
                "nf_conntrack_max 100000 is below 131072",
            ),
            (
                NetFacts {
                    conntrack_max: Err("nf_conntrack isn't loaded".into()),
                    ..facts()
                },
                "isn't loaded",
            ),
            (
                NetFacts {
                    ipv6_forwarding: Ok(true),
                    ..facts()
                },
                "IPv6 forwarding is on",
            ),
            (
                NetFacts {
                    foreign_forward: Ok(vec!["ip filter chain FORWARD (policy drop)".into()]),
                    ..facts()
                },
                "ip filter chain FORWARD",
            ),
            (
                NetFacts {
                    tables: Ok(BTreeSet::new()),
                    ..facts()
                },
                "k2vm_host table isn't loaded",
            ),
            (
                NetFacts {
                    links: BTreeSet::new(),
                    ..facts()
                },
                "uplink eno1 isn't here",
            ),
        ];
        for (f, want) in cases {
            let e = net_ready(Some(&cfg()), 16, &f).unwrap_err();
            assert!(e.contains(want), "{e} (wanted {want})");
        }
        let snat = VmNetConfig {
            egress_ip: Some("1.2.3.4".parse().unwrap()),
            ..cfg()
        };
        assert!(net_ready(Some(&snat), 16, &facts()).unwrap_err().contains("isn't an address of this host"));
    }

    #[test]
    fn foreign_forward_drops_are_found_and_ours_are_not() {
        let j = r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},
            {"chain":{"family":"inet","table":"k2_host_fw","name":"input","hook":"input","prio":10,"policy":"drop"}},
            {"chain":{"family":"inet","table":"k2vm_host","name":"forward","hook":"forward","prio":0,"policy":"drop"}},
            {"chain":{"family":"inet","table":"k2vf29c4549775c","name":"forward","hook":"forward","prio":0,"policy":"accept"}},
            {"chain":{"family":"inet","table":"k2vf29c4549775c","name":"from_vm"}},
            {"chain":{"family":"ip","table":"filter","name":"FORWARD","hook":"forward","prio":0,"policy":"drop"}},
            {"chain":{"family":"ip","table":"filter","name":"DOCKER-USER"}}]}"#;
        assert_eq!(foreign_forward_drops(j).unwrap(), vec!["ip filter chain FORWARD (policy drop)".to_string()]);
        assert!(foreign_forward_drops("nope").is_err());
        let t = r#"{"nftables":[{"metainfo":{}},{"table":{"family":"inet","name":"k2_host_fw"}},{"table":{"family":"ip","name":"filter"}},{"table":{"family":"inet","name":"k2vm_host"}}]}"#;
        assert_eq!(inet_tables(t).unwrap(), ["k2_host_fw", "k2vm_host"].iter().map(|s| s.to_string()).collect());
    }

    #[test]
    fn root_runs_exactly_these_commands() {
        let u = VmUids {
            vmm: 2_000_000_001,
            worker: 2_000_000_002,
            gid: 2_000_000_000,
        };
        assert_eq!(
            tap_argvs("k2vf29c4549775c", u),
            vec![strs(&[
                "tuntap",
                "add",
                "dev",
                "k2vf29c4549775c",
                "mode",
                "tap",
                "user",
                "2000000001",
                "group",
                "2000000000"
            ])]
        );
        assert_eq!(
            addr_argvs("k2vf29c4549775c", "10.213.0.21".parse().unwrap()),
            vec![
                strs(&["addr", "add", "10.213.0.21/30", "dev", "k2vf29c4549775c"]),
                strs(&["link", "set", "dev", "k2vf29c4549775c", "up"])
            ]
        );
        assert_eq!(del_argv("k2vf29c4549775c"), strs(&["link", "del", "dev", "k2vf29c4549775c"]));
        let s: Vec<String> = tap_sysctls("k2vf29c4549775c").iter().map(|(p, v)| format!("{}={v}", p.display())).collect();
        assert_eq!(
            s,
            [
                "/proc/sys/net/ipv6/conf/k2vf29c4549775c/disable_ipv6=1",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/proxy_arp=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/accept_redirects=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/send_redirects=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/accept_source_route=0",
                "/proc/sys/net/ipv4/conf/k2vf29c4549775c/forwarding=0",
            ]
        );
        assert_eq!(forwarding_path("eno1"), Path::new("/proc/sys/net/ipv4/conf/eno1/forwarding"));
    }

    #[test]
    fn a_lost_table_turns_forwarding_off_before_anything_else() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let taps = vec!["k2vf29c4549775c".to_string()];
        assert_eq!(fix_for(&[], &t(&[]), true), Fix::Nothing, "no VM: nothing to guard");
        assert_eq!(fix_for(&taps, &t(&[HOST_TABLE, "k2vf29c4549775c"]), false), Fix::Nothing);
        assert_eq!(fix_for(&taps, &t(&[HOST_TABLE, "k2vf29c4549775c"]), true), Fix::Rerender);
        assert_eq!(
            fix_for(&taps, &t(&["k2_host_fw"]), false),
            Fix::Reload {
                missing: vec!["k2vf29c4549775c".into(), HOST_TABLE.into()]
            }
        );
        assert_eq!(
            fix_for(&taps, &t(&["k2vf29c4549775c"]), true),
            Fix::Reload {
                missing: vec![HOST_TABLE.into()]
            }
        );
    }
}

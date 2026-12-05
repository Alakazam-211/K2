//! The microVM's network rules, root side (pool PRD §7.4, S3; step 8f;
//! the Steward's rulings m_D1yuyuxV5v). Pure: the text for one atomic
//! `nft -f -` per VM, and the host's own table, golden-tested. Loading,
//! refreshing and removing them, the tap and Ready are root wiring (the
//! next step).
//!
//! **Shape.** A routed tap per VM, no bridge: each VM has a /30 from
//! `vm_range` by its lease index (gateway .1, guest .2), so it has no L2
//! neighbours. One table per VM, named as its tap (`k2v` + 12 hex, 15
//! characters, IFNAMSIZ):
//! - `forward`, from the tap ([`FROM_VM`]): all IPv6 dropped (T5: v6 isn't
//!   offered); a source other than the guest's dropped; destinations in
//!   the blocked set dropped (private, link-local with the metadata
//!   address, CGNAT, TEST-NETs, multicast, broadcast, reserved, every
//!   address of the host, the infra ranges, the VM range); mail ports
//!   25/465/587 dropped; new flows (TCP and UDP) over a per-VM rate, and
//!   more live flows than a per-VM cap, dropped and logged with the tap
//!   name, which the lease maps back to the job (rate-limited logs); the
//!   rest accepted.
//! - `forward`, to the tap: only established and related flows. No
//!   inbound, no DNAT.
//! - `input`, from the tap: everything dropped (the host, any address of
//!   it). The host resolver (a later S3 step) will open 53 to the gateway
//!   only. Until then a guest reaches public resolvers on 53 like any
//!   other host (phase 1).
//! - `postrouting`: SNAT to the egress address, or masquerade while
//!   there's no extra IP (phase 1: every VM behind the host's address,
//!   traced by the logged trips and the abuse log).
//!
//! The host table ([`HOST_TABLE`], [`host_table`]) carries the forward
//! hook's default drop: only a VM tap out of the uplink, and replies back,
//! pass. Root loads it before any forwarding is on, so the host never
//! routes anything else.
//!
//! netfilter runs every base chain at a hook: a drop in any table wins,
//! and an accept in one never overrides another's drop. So these tables
//! only ever narrow what other tables (the host firewall's) allow.
//!
//! Every input is typed or checked here: names derive from the key, the
//! addresses are `Ipv4Addr`/[`Cidr`], the limits are bounded. No job data
//! reaches the text (PRD point 15).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};

use super::vm::{tap_name, valid_fresh_key};

/// The host's own table.
pub const HOST_TABLE: &str = "k2vm_host";
/// Linux interface names: at most 15 bytes (IFNAMSIZ 16 with the NUL).
pub const IFNAME_MAX: usize = 15;
/// The VM's chain for what its tap sends.
pub const FROM_VM: &str = "from_vm";
/// Mail ports, closed (G7).
pub const MAIL_PORTS: [u16; 3] = [25, 465, 587];

/// Always blocked from a guest (T5; the Steward's list, 12-04).
pub const BLOCKED_V4: [&str; 15] = [
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "255.255.255.255/32",
];

/// Bounds on the per-VM limits.
pub const NEW_PER_SEC_MAX: u32 = 1000;
pub const NEW_BURST_MAX: u32 = 10_000;
pub const FLOWS_MIN: u32 = 16;
pub const FLOWS_MAX: u32 = 65_536;

/// An address range (`a.b.c.d/n`, or a bare address for /32 or /128).
/// Host bits must be zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cidr {
    pub addr: IpAddr,
    pub len: u8,
}

impl Cidr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let (a, l) = match s.split_once('/') {
            Some((a, l)) => (a, Some(l)),
            None => (s, None),
        };
        let addr: IpAddr = a.parse().map_err(|_| format!("{s:?}: not an address range"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let len = match l {
            None => max,
            Some(l) => l.parse::<u8>().ok().filter(|n| *n <= max).ok_or_else(|| format!("{s:?}: bad prefix length"))?,
        };
        let c = Cidr { addr, len };
        if c.network() != addr {
            return Err(format!("{s:?}: host bits set (the range is {})", Cidr { addr: c.network(), len }));
        }
        Ok(c)
    }

    /// The address with the host bits cleared.
    pub fn network(&self) -> IpAddr {
        match self.addr {
            IpAddr::V4(a) => {
                let m = if self.len == 0 { 0 } else { u32::MAX << (32 - self.len) };
                IpAddr::V4(Ipv4Addr::from(u32::from(a) & m))
            }
            IpAddr::V6(a) => {
                let m = if self.len == 0 { 0 } else { u128::MAX << (128 - self.len) };
                IpAddr::V6((u128::from(a) & m).into())
            }
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        Cidr { addr: ip, len: self.len }.network() == self.addr && ip.is_ipv4() == self.addr.is_ipv4()
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.len)
    }
}

/// The gateway and guest addresses of lease `index` in `range`: the
/// index-th /30 (gateway .1, guest .2).
pub fn vm_addrs(range: Cidr, index: u32) -> Result<(Ipv4Addr, Ipv4Addr), String> {
    let IpAddr::V4(base) = range.addr else {
        return Err(format!("vm_range {range}: IPv4 only"));
    };
    if range.len > 30 {
        return Err(format!("vm_range {range}: at most /30"));
    }
    let slots = 1u64 << (32 - range.len - 2);
    if u64::from(index) >= slots {
        return Err(format!("vm_range {range}: {slots} VMs, index {index} is past it"));
    }
    let net = u32::from(base) + index * 4;
    Ok((Ipv4Addr::from(net + 1), Ipv4Addr::from(net + 2)))
}

/// Where a VM's traffic leaves the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Egress {
    /// The host's extra IP for VMs (SNAT).
    Ip(Ipv4Addr),
    /// No extra IP (phase 1): the outgoing interface's own address.
    Masquerade,
}

/// Everything a VM's table is made from.
#[derive(Clone, Debug)]
pub struct VmNet {
    /// The VM's key (the table and tap derive from it; it marks the logs).
    pub key: String,
    /// The pool range the VM /30s come from (blocked as a destination).
    pub vm_range: Cidr,
    /// The VM's lease index in that range.
    pub index: u32,
    /// Every address on every interface of the host, read at load.
    pub host_addrs: Vec<IpAddr>,
    /// The pool home, every K2/K5 server the box talks to, the other pool
    /// nodes: never reachable from a guest. Required.
    pub infra: Vec<Cidr>,
    pub egress: Egress,
    /// New flows (TCP and UDP) per second, and the burst over it.
    pub new_per_sec: u32,
    pub new_burst: u32,
    /// Live flows at once (so one VM can't fill the host's conntrack).
    pub max_flows: u32,
}

/// What a VM's table needs that [`VmNet`] gives: the names and addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmNetNames {
    pub table: String,
    pub tap: String,
    pub gateway: Ipv4Addr,
    pub guest: Ipv4Addr,
}

impl VmNet {
    /// Check the inputs; the names and addresses.
    pub fn names(&self) -> Result<VmNetNames, String> {
        if !valid_fresh_key(&self.key) {
            return Err("not a VM key".into());
        }
        let tap = tap_name(&self.key);
        if tap.len() > IFNAME_MAX || !tap.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
            return Err(format!("tap name {tap:?}"));
        }
        if self.infra.is_empty() {
            return Err("no infra ranges: a guest could reach the pool home".into());
        }
        if !(1..=NEW_PER_SEC_MAX).contains(&self.new_per_sec) || !(1..=NEW_BURST_MAX).contains(&self.new_burst) {
            return Err(format!("new flows: 1-{NEW_PER_SEC_MAX}/s, burst 1-{NEW_BURST_MAX}"));
        }
        if !(FLOWS_MIN..=FLOWS_MAX).contains(&self.max_flows) {
            return Err(format!("max flows: {FLOWS_MIN}-{FLOWS_MAX}"));
        }
        let (gateway, guest) = vm_addrs(self.vm_range, self.index)?;
        Ok(VmNetNames {
            table: tap.clone(),
            tap,
            gateway,
            guest,
        })
    }

    /// The v4 destinations a guest never reaches, sorted and deduplicated
    /// (nft's `auto-merge` joins overlaps).
    pub fn blocked_v4(&self) -> Vec<String> {
        let mut v: Vec<Cidr> = BLOCKED_V4.iter().map(|c| Cidr::parse(c).expect("a valid built-in range")).collect();
        v.push(self.vm_range);
        v.extend(self.infra.iter().filter(|c| c.addr.is_ipv4()).copied());
        v.extend(self.host_addrs.iter().filter(|a| a.is_ipv4()).map(|a| Cidr { addr: *a, len: 32 }));
        v.sort();
        v.dedup();
        v.iter().map(|c| c.to_string()).collect()
    }
}

/// The nft log prefix for a VM's trips (the Steward's point 8): its tap
/// name, never the key (the kernel log reaches the journal and the `adm`
/// group, and the key is what VmStatus takes; m_cZJ0Fq1Tfg). The tap name
/// is a hash of the key: unique among live VMs ([`name_taken`]), and the
/// lease record maps it back (`tap_name(lease.key)`), so a report still
/// traces to a job.
fn log_prefix(tap: &str, what: &str) -> String {
    format!("k2vm {tap} {what}: ")
}

fn set_lines(name: &str, ty: &str, elems: &[String]) -> String {
    let mut s = format!("\tset {name} {{\n\t\ttype {ty}\n\t\tflags interval\n\t\tauto-merge\n");
    if !elems.is_empty() {
        s.push_str("\t\telements = {\n");
        for (i, e) in elems.iter().enumerate() {
            let sep = if i + 1 == elems.len() { "" } else { "," };
            s.push_str(&format!("\t\t\t{e}{sep}\n"));
        }
        s.push_str("\t\t}\n");
    }
    s.push_str("\t}\n");
    s
}

/// The script that replaces VM `n`'s table atomically (`add`; `delete`;
/// the whole table), for one `nft -f -`.
pub fn vm_table(n: &VmNet) -> Result<String, String> {
    let VmNetNames { table, tap, guest, .. } = n.names()?;
    let mail = MAIL_PORTS.map(|p| p.to_string()).join(", ");
    let nat = match n.egress {
        Egress::Ip(ip) => format!("ip saddr {guest} snat ip to {ip}"),
        Egress::Masquerade => format!("ip saddr {guest} masquerade"),
    };
    let mut s = format!("add table inet {table}\ndelete table inet {table}\ntable inet {table} {{\n");
    s.push_str(&set_lines("blocked4", "ipv4_addr", &n.blocked_v4()));
    s.push_str(&format!(
        "\tchain forward {{\n\
         \t\ttype filter hook forward priority filter; policy accept;\n\
         \t\tiifname \"{tap}\" jump {FROM_VM}\n\
         \t\toifname \"{tap}\" jump to_vm\n\
         \t}}\n\
         \tchain input {{\n\
         \t\ttype filter hook input priority filter; policy accept;\n\
         \t\tiifname \"{tap}\" jump to_host\n\
         \t}}\n\
         \tchain {FROM_VM} {{\n\
         \t\tmeta nfproto ipv6 drop\n\
         \t\tip saddr != {guest} drop\n\
         \t\tip daddr @blocked4 drop\n\
         \t\ttcp dport {{ {mail} }} drop\n\
         \t\tct state new limit rate over {per}/second burst {burst} packets jump new_over\n\
         \t\tct state new ct count over {flows} jump flows_over\n\
         \t\taccept\n\
         \t}}\n\
         \tchain new_over {{\n\
         \t\tlimit rate 6/minute burst 1 packets log prefix \"{p_new}\" level warn\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain flows_over {{\n\
         \t\tlimit rate 6/minute burst 1 packets log prefix \"{p_flows}\" level warn\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain to_vm {{\n\
         \t\tmeta nfproto ipv6 drop\n\
         \t\tct state established,related accept\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain to_host {{\n\
         \t\tdrop\n\
         \t}}\n\
         \tchain postrouting {{\n\
         \t\ttype nat hook postrouting priority srcnat; policy accept;\n\
         \t\t{nat}\n\
         \t}}\n\
         }}\n",
        per = n.new_per_sec,
        burst = n.new_burst,
        flows = n.max_flows,
        p_new = log_prefix(&tap, "new flows over"),
        p_flows = log_prefix(&tap, "flows over"),
    ));
    Ok(s)
}

/// The script that removes VM `key`'s table (fine if it's gone).
pub fn remove_vm_table(key: &str) -> Result<String, String> {
    if !valid_fresh_key(key) {
        return Err("not a VM key".into());
    }
    let t = tap_name(key);
    Ok(format!("add table inet {t}\ndelete table inet {t}\n"))
}

/// Is `name` an interface name the rules can carry as is: 1 to 15 of
/// `a-z A-Z 0-9 . _ -`, no wildcard, and not a name `/proc/sys/net/*/conf`
/// keeps for something else (`all` would turn on every interface's
/// forwarding; `.` and `..` are paths).
pub fn valid_ifname(name: &str) -> bool {
    (1..=IFNAME_MAX).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && ![".", "..", "all", "default"].contains(&name)
}

/// The host's own table (K2 Web and the Steward, m_aUi3sXAQtf,
/// m_Ff10oSMWHM): the forward hook's default drop, which no other table
/// carries (k2_host_fw has no forward chain; today's gate is
/// ip_forward=0). Only a VM tap out of the uplink, and replies back to a
/// tap, pass it; each VM's own table narrows those further. Root loads it
/// before any forwarding is turned on, so a box with forwarding on routes
/// nothing else.
pub fn host_table(uplink: &str) -> Result<String, String> {
    if !valid_ifname(uplink) || uplink.starts_with("k2v") {
        return Err(format!("uplink {uplink:?}: not an interface name"));
    }
    Ok(format!(
        "add table inet {HOST_TABLE}\n\
         delete table inet {HOST_TABLE}\n\
         table inet {HOST_TABLE} {{\n\
         \tchain forward {{\n\
         \t\ttype filter hook forward priority filter; policy drop;\n\
         \t\tiifname \"k2v*\" oifname \"{uplink}\" accept\n\
         \t\tiifname \"{uplink}\" oifname \"k2v*\" ct state established,related accept\n\
         \t}}\n\
         }}\n"
    ))
}

/// Is `table` a VM's table name (`k2v` + 12 hex), for the sweep of
/// tables with no live lease?
pub fn is_vm_table(table: &str) -> bool {
    table.len() == IFNAME_MAX && table.starts_with("k2v") && table[3..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Another live VM whose tap (and table) name is `key`'s: the start is
/// refused rather than replacing that table (the Steward's point 6).
pub fn name_taken<'a>(key: &str, live: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let t = tap_name(key);
    live.into_iter().find(|k| *k != key && tap_name(k) == t)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1";

    fn golden(name: &str) -> String {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read golden {}: {e}", p.display()))
    }

    fn check_golden(name: &str, got: &str) {
        if std::env::var_os("K2_VM_GOLDEN_PRINT").is_some() {
            println!("===== {name}\n{got}===== end");
            return;
        }
        assert_eq!(got, golden(name), "golden {name}");
    }

    fn net() -> VmNet {
        VmNet {
            key: KEY.into(),
            vm_range: Cidr::parse("10.213.0.0/16").unwrap(),
            index: 5,
            host_addrs: vec![
                "203.0.113.154".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
                "10.213.0.21".parse().unwrap(),
                "2001:db8::1".parse().unwrap(),
            ],
            infra: vec![Cidr::parse("198.51.100.10").unwrap(), Cidr::parse("203.0.113.128/25").unwrap()],
            egress: Egress::Masquerade,
            new_per_sec: 50,
            new_burst: 100,
            max_flows: 4096,
        }
    }

    #[test]
    fn the_vm_table_matches_its_goldens() {
        check_golden("vm-net-masquerade.nft", &vm_table(&net()).unwrap());
        let snat = VmNet {
            egress: Egress::Ip("198.51.100.20".parse().unwrap()),
            ..net()
        };
        check_golden("vm-net-snat.nft", &vm_table(&snat).unwrap());
        check_golden("vm-net-host.nft", &host_table("eno1").unwrap());
        check_golden("vm-net-remove.nft", &remove_vm_table(KEY).unwrap());
    }

    #[test]
    fn names_fit_ifnamsiz_and_addresses_follow_the_index() {
        let n = net().names().unwrap();
        assert_eq!(n.table, n.tap);
        assert!(n.tap.len() <= IFNAME_MAX && HOST_TABLE.len() <= IFNAME_MAX);
        assert!(is_vm_table(&n.table) && !is_vm_table(HOST_TABLE) && !is_vm_table("k2vm_host"));
        assert_eq!((n.gateway, n.guest), ("10.213.0.21".parse().unwrap(), "10.213.0.22".parse().unwrap()));
        assert_eq!(
            vm_addrs(Cidr::parse("10.213.0.0/16").unwrap(), 0).unwrap(),
            ("10.213.0.1".parse().unwrap(), "10.213.0.2".parse().unwrap())
        );
        assert!(vm_addrs(Cidr::parse("10.213.0.0/16").unwrap(), 16384).is_err());
        assert!(vm_addrs(Cidr::parse("10.213.0.0/31").unwrap(), 0).is_err());
        assert!(vm_addrs(Cidr::parse("fd00::/64").unwrap(), 0).is_err());
    }

    #[test]
    fn everything_the_steward_listed_is_blocked() {
        let b = net().blocked_v4();
        for r in BLOCKED_V4 {
            assert!(b.contains(&r.to_string()), "{r}");
        }
        for r in [
            "192.0.2.0/24",
            "198.51.100.0/24",
            "203.0.113.0/24",
            "255.255.255.255/32",
            "169.254.0.0/16",
            "100.64.0.0/10",
        ] {
            assert!(b.contains(&r.to_string()), "{r}");
        }
        // Every host address, the VM range and the infra ranges.
        for r in [
            "203.0.113.154/32",
            "127.0.0.1/32",
            "10.213.0.21/32",
            "10.213.0.0/16",
            "198.51.100.10/32",
            "203.0.113.128/25",
        ] {
            assert!(b.contains(&r.to_string()), "{r}");
        }
        let t = vm_table(&net()).unwrap();
        assert!(t.contains("meta nfproto ipv6 drop"), "v6 is never offered");
        assert!(t.contains("tcp dport { 25, 465, 587 } drop"));
        let tap = tap_name(KEY);
        assert!(t.contains(&format!("log prefix \"k2vm {tap} new flows over: \"")), "trips name the tap");
        assert!(!t.contains(KEY) && !t.contains(&KEY[..16]), "never the key (the kernel log is readable by adm)");
        assert!(!t.contains("dnat") && !t.contains("redirect"), "nothing reaches in");
    }

    #[test]
    fn inputs_are_checked() {
        assert!(VmNet { infra: vec![], ..net() }.names().unwrap_err().contains("infra"));
        assert!(VmNet {
            key: "x; drop".into(),
            ..net()
        }
        .names()
        .is_err());
        assert!(VmNet { new_per_sec: 0, ..net() }.names().is_err());
        assert!(VmNet { max_flows: 1 << 20, ..net() }.names().is_err());
        assert!(remove_vm_table("../x").is_err());
        for bad in [
            "",
            "k2v*",
            "eno1\" accept",
            "a-very-long-ifname",
            "k2vf29c4549775c",
            ".",
            "..",
            "all",
            "default",
        ] {
            assert!(host_table(bad).is_err(), "{bad:?}");
        }
        let h = host_table("eno1").unwrap();
        assert!(h.contains("policy drop;") && !h.contains("dnat"), "{h}");
        assert!(Cidr::parse("10.0.0.1/8").unwrap_err().contains("host bits"));
        assert!(Cidr::parse("10.0.0.0/33").is_err());
        assert!(Cidr::parse("x").is_err());
        assert_eq!(Cidr::parse("1.2.3.4").unwrap().to_string(), "1.2.3.4/32");
        assert!(Cidr::parse("10.0.0.0/8").unwrap().contains("10.9.8.7".parse().unwrap()));
        assert!(!Cidr::parse("10.0.0.0/8").unwrap().contains("11.0.0.1".parse().unwrap()));
    }

    #[test]
    fn a_name_clash_with_a_live_vm_is_found() {
        assert_eq!(name_taken(KEY, [KEY]), None, "itself isn't a clash");
        let other = format!("{}-g2", "bb".repeat(16));
        assert_eq!(name_taken(KEY, [other.as_str()]), None);
    }
}

//! B-11 Encryption, stretch (pack §4.6): `host.disk_encryption` →
//! `encryption.disk`, and `net.firewall` → `encryption.firewall`.
//!
//! TSC: C1.1 (protect confidential information), CC6.6 (boundary
//! protection).
//!
//! - Disk: macOS `fdesetup status`; Linux `lsblk` (is the filesystem
//!   holding the K2 folder on a `crypt` device?), both as the daemon user.
//! - Firewall, Linux: the root helper's `compliance nft-input-policy`
//!   (§4.12) and the provider record (`~/.k2/firewall.json` with the
//!   current view hash, read in-daemon, R-10). Pass only when there is an
//!   input base chain and every one, in every family, has policy `drop`,
//!   and both IPv4 and IPv6 are covered (IPv4 alone when IPv6 is turned
//!   off on the host: `/proc/sys/net/ipv6/conf/all/disable_ipv6` is 1;
//!   Steward 11-26); K2's own `inet k2app` table never
//!   counts; iptables-legacy-only hosts read unknown; a provider-applied
//!   firewall is self-reported and never passes (K2 Q31; Steward 11-25).
//! - Firewall, macOS: `socketfilterfw --getglobalstate` as the daemon
//!   user. The app firewall isn't a packet filter, so it never passes: on
//!   reads unknown, off reads gap.
//!
//! Pass reasons say "policy only; rules not checked" (C-e).

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use super::common::{allow, collected, day_of, fence_facts_from_db, s, DaemonReads, FIREWALL_ALLOW, NFT_ALLOW};
use super::os_reads::{
    read_kind, read_reason, under, NftFailure, NftRead, FDESETUP_STATUS, LSBLK_DEPENDENCIES, NFT_INPUT_POLICY_ARGV,
    SOCKETFILTERFW_STATE,
};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, Platform};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};
use crate::product_name;

pub const DISK_COLLECTOR: &str = "host.disk_encryption";
pub const FIREWALL_COLLECTOR: &str = "net.firewall";
/// K2's own nft table (`k2_root_proto::apps::NFT_TABLE`): an output chain
/// only, never an input firewall (K2 Q31).
pub const K2_NFT_TABLE: &str = "k2app";
/// The families whose input chains count.
const FAMILIES: &[&str] = &["ip", "ip6", "inet"];

pub const DISK: CheckDef = CheckDef {
    id: "encryption.disk",
    area: Area::Encryption,
    group: None,
    title: concat!("The disk holding ", product_name!(), "'s data is encrypted"),
    criteria: &["C1.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: concat!("Turn on FileVault (macOS) or move ", product_name!(), "'s data to an encrypted volume (Linux)."),
};
pub const FIREWALL: CheckDef = CheckDef {
    id: "encryption.firewall",
    area: Area::Encryption,
    group: None,
    title: "A default-deny input firewall is on",
    criteria: &["CC6.6"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Turn on a default-deny input firewall.",
};
/// The fix line of the self-reported provider item (Steward 11-25).
pub const PROVIDER_FIX: &str = "Keep the provider's own record of the firewall rules.";

static DISK_CHECKS: [CheckDef; 1] = [DISK];
static FIREWALL_CHECKS: [CheckDef; 1] = [FIREWALL];

// ── host.disk_encryption ─────────────────────────────────────────────

/// `host.disk_encryption@1`
pub struct DiskEncryption {
    reads: Arc<dyn DaemonReads>,
}

impl DiskEncryption {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for DiskEncryption {
    fn id(&self) -> &'static str {
        DISK_COLLECTOR
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Encryption
    }
    fn checks(&self) -> &'static [CheckDef] {
        &DISK_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let (facts, query) = match ctx.platform {
            Platform::MacOs => (filevault(self.reads.as_ref()), "cmd /usr/bin/fdesetup status (as the daemon user)"),
            Platform::Linux => (
                linux_disk(self.reads.as_ref(), &self.reads.system_root(), &ctx.k2_home),
                "cmd /usr/bin/lsblk -J -p -s -o NAME,KNAME,TYPE (as the daemon user); /proc/self/mountinfo (the mount holding the data folder)",
            ),
            p => (json!({"platform": p.as_str(), "supported": false}), "no command (unsupported OS)"),
        };
        Ok(collected(
            facts,
            query,
            SourceKind::Command,
            "fdesetup status / lsblk",
            vec![
                "lsblk: device names, mount points and every device not under the data folder's filesystem".into(),
                "mountinfo: every field except the data folder's filesystem type".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![disk_rule(facts)]
    }
}

fn filevault(reads: &dyn DaemonReads) -> Value {
    let r = reads.os_command(&FDESETUP_STATUS);
    let kind = read_kind(&r);
    let mut facts = json!({"platform": "macos", "read": kind});
    if kind != "ok" {
        return facts;
    }
    let out = r.map(|o| o.stdout).unwrap_or_default();
    let first = out.lines().next().unwrap_or("").trim();
    let state = if first.starts_with("FileVault is On") {
        "on"
    } else if first.starts_with("FileVault is Off") {
        "off"
    } else {
        facts["read"] = json!("parse");
        return facts;
    };
    let progress = if out.contains("Decryption in progress") {
        Some("decrypting")
    } else if out.contains("Encryption in progress") {
        Some("encrypting")
    } else {
        None
    };
    facts["fileVault"] = json!(state);
    facts["inProgress"] = json!(progress);
    facts
}

/// One line of `/proc/self/mountinfo`: the mount point, the filesystem's
/// device number and type, and its source.
struct Mount {
    dev: String,
    point: String,
    fstype: String,
    source: String,
}

/// `\040` and the other octal escapes mountinfo uses.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_mountinfo(text: &str) -> Vec<Mount> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let l: Vec<&str> = left.split(' ').collect();
        let r: Vec<&str> = right.split(' ').collect();
        if l.len() < 5 || r.len() < 2 {
            continue;
        }
        out.push(Mount { dev: l[2].to_string(), point: unescape(l[4]), fstype: r[0].to_string(), source: unescape(r[1]) });
    }
    out
}

/// The mount holding `path`: among mounts with `path`'s device number, the
/// one whose mount point is the longest whole-component prefix; with none,
/// the longest prefix of any (later mounts shadow earlier ones).
fn mount_of<'a>(mounts: &'a [Mount], path: &Path, dev: Option<&str>) -> Option<&'a Mount> {
    let best = |only_dev: bool| {
        let mut best: Option<(usize, &Mount)> = None;
        for m in mounts {
            if only_dev && Some(m.dev.as_str()) != dev {
                continue;
            }
            let p = Path::new(&m.point);
            if !path.starts_with(p) {
                continue;
            }
            let len = p.components().count();
            if best.is_none_or(|(b, _)| len >= b) {
                best = Some((len, m));
            }
        }
        best.map(|(_, m)| m)
    };
    best(true).or_else(|| best(false))
}

/// `major:minor` of the filesystem holding `path`.
#[cfg(target_os = "linux")]
fn dev_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let d = std::fs::metadata(path).ok()?.dev();
    Some(format!("{}:{}", libc::major(d), libc::minor(d)))
}
#[cfg(not(target_os = "linux"))]
fn dev_of(_path: &Path) -> Option<String> {
    None
}

/// Find `names` in lsblk's inverse tree; the types of that device and
/// everything it is built on.
fn chain_types(nodes: &[Value], names: &[String]) -> Option<Vec<String>> {
    for n in nodes {
        let is = ["name", "kname"].iter().any(|k| n.get(*k).and_then(Value::as_str).is_some_and(|v| names.iter().any(|x| x == v)));
        if is {
            let mut types = Vec::new();
            collect_types(n, &mut types, 0);
            return Some(types);
        }
        if let Some(found) = n.get("children").and_then(Value::as_array).and_then(|c| chain_types(c, names)) {
            return Some(found);
        }
    }
    None
}

fn collect_types(n: &Value, out: &mut Vec<String>, depth: usize) {
    if depth > 16 || out.len() > 32 {
        return;
    }
    if let Some(t) = n.get("type").and_then(Value::as_str) {
        let t: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect();
        out.push(t);
    }
    for c in n.get("children").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        collect_types(c, out, depth + 1);
    }
}

fn linux_disk(reads: &dyn DaemonReads, root: &Path, k2_home: &Path) -> Value {
    let home = std::fs::canonicalize(k2_home).unwrap_or_else(|_| k2_home.to_path_buf());
    let mountinfo = std::fs::read(under(root, "/proc/self/mountinfo")).map(|b| String::from_utf8_lossy(&b).into_owned());
    let mounts = parse_mountinfo(&mountinfo.unwrap_or_default());
    let Some(m) = mount_of(&mounts, &home, dev_of(&home).as_deref()) else {
        return json!({"platform": "linux", "read": "ok", "found": false, "why": "no_mount"});
    };
    let r = reads.os_command(&LSBLK_DEPENDENCIES);
    let kind = read_kind(&r);
    let mut facts = json!({"platform": "linux", "read": kind, "fsType": m.fstype.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '.').take(16).collect::<String>()});
    if kind != "ok" {
        return facts;
    }
    let Ok(tree) = serde_json::from_str::<Value>(&r.map(|o| o.stdout).unwrap_or_default()) else {
        facts["read"] = json!("parse");
        return facts;
    };
    let Some(nodes) = tree.get("blockdevices").and_then(Value::as_array) else {
        facts["read"] = json!("parse");
        return facts;
    };
    // The mount's source as given, and with links resolved
    // (`/dev/mapper/x` → `/dev/dm-0`, lsblk's KNAME).
    let mut names = vec![m.source.clone()];
    if m.source.starts_with("/dev/") {
        let croot = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        if let Ok(real) = std::fs::canonicalize(under(root, &m.source)) {
            if let Ok(rel) = real.strip_prefix(&croot) {
                names.push(format!("/{}", rel.to_string_lossy()));
            }
        }
    }
    match chain_types(nodes, &names) {
        Some(types) => {
            facts["found"] = json!(true);
            facts["encrypted"] = json!(types.iter().any(|t| t == "crypt"));
            facts["types"] = json!(types);
        }
        None => {
            facts["found"] = json!(false);
            facts["why"] = json!("no_device");
        }
    }
    facts
}

fn disk_rule(facts: &Value) -> CheckResult {
    let id = DISK.id;
    let r = |st: Status, why: String| CheckResult::server(id, st, why);
    if facts.get("supported").and_then(Value::as_bool) == Some(false) {
        return r(Status::Unknown, "This check isn't built for this OS.".into());
    }
    let kind = s(facts, "read").unwrap_or("failed");
    if s(facts, "platform") == Some("macos") {
        if kind != "ok" {
            return r(Status::Unknown, read_reason("FileVault's status", kind));
        }
        return match (s(facts, "fileVault"), s(facts, "inProgress")) {
            (Some("on"), Some("decrypting")) => r(Status::Gap, "FileVault is being turned off (decryption in progress).".into()),
            (Some("on"), Some("encrypting")) => r(Status::Unknown, "FileVault is on, but encryption is still in progress.".into()),
            (Some("on"), _) => r(Status::Pass, "FileVault is on.".into()),
            (Some("off"), _) => r(Status::Gap, "FileVault is off.".into()),
            _ => r(Status::Unknown, "FileVault's status couldn't be read.".into()),
        };
    }
    if kind != "ok" {
        return r(Status::Unknown, read_reason("The disk layout", kind));
    }
    let folder = concat!(product_name!(), "'s data folder");
    match (facts.get("found").and_then(Value::as_bool), facts.get("encrypted").and_then(Value::as_bool)) {
        (Some(true), Some(true)) => r(Status::Pass, format!("The filesystem holding {folder} is on an encrypted (dm-crypt) device.")),
        (Some(true), Some(false)) => r(Status::Gap, format!("The filesystem holding {folder} isn't on an encrypted device.")),
        _ => r(Status::Unknown, format!("Which disk holds {folder} couldn't be told, so its encryption can't be checked.")),
    }
}

// ── net.firewall ─────────────────────────────────────────────────────

/// `net.firewall@1`
pub struct Firewall {
    reads: Arc<dyn DaemonReads>,
}

impl Firewall {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for Firewall {
    fn id(&self) -> &'static str {
        FIREWALL_COLLECTOR
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Encryption
    }
    fn checks(&self) -> &'static [CheckDef] {
        &FIREWALL_CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        match ctx.platform {
            Platform::MacOs => Ok(collected(
                app_firewall(self.reads.as_ref()),
                "cmd /usr/libexec/ApplicationFirewall/socketfilterfw --getglobalstate (as the daemon user)",
                SourceKind::Command,
                "socketfilterfw",
                vec!["socketfilterfw: everything but the on/off state".into()],
                None,
            )),
            Platform::Linux => {
                let (facts, redactions) = linux_firewall(self.reads.as_ref(), ctx);
                Ok(collected(
                    facts,
                    format!(
                        "root helper `{}` (/usr/sbin/nft -j list chains; /proc/net/ip_tables_names, /proc/net/ip6_tables_names); {} (as the daemon user); fn firewall view managedBy, upstream, viewHash (~/.k2/firewall.json); live fence state",
                        NFT_INPUT_POLICY_ARGV.join(" "),
                        DISABLE_IPV6
                    ),
                    SourceKind::Command,
                    "k2-root-helper compliance nft-input-policy; ~/.k2/firewall.json",
                    redactions,
                    None,
                ))
            }
            p => Ok(collected(
                json!({"platform": p.as_str(), "supported": false}),
                "no command (unsupported OS)",
                SourceKind::Constant,
                "none",
                Vec::new(),
                None,
            )),
        }
    }

    fn evaluate(&self, facts: &Value, _ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![firewall_rule(facts)]
    }
}

fn app_firewall(reads: &dyn DaemonReads) -> Value {
    let r = reads.os_command(&SOCKETFILTERFW_STATE);
    let kind = read_kind(&r);
    let mut facts = json!({"platform": "macos", "read": kind});
    if kind != "ok" {
        return facts;
    }
    let out = r.map(|o| o.stdout).unwrap_or_default();
    let state = if out.contains("(State = 0)") || out.contains("Firewall is disabled") {
        "off"
    } else if out.contains("(State = 1)") || out.contains("(State = 2)") || out.contains("Firewall is enabled") || out.contains("blocking all") {
        "on"
    } else {
        facts["read"] = json!("parse");
        return facts;
    };
    facts["appFirewall"] = json!(state);
    facts
}

/// A name from the helper's reply as kept: an nft identifier, else a
/// placeholder.
fn name_token(v: Option<&Value>) -> String {
    match v.and_then(Value::as_str) {
        Some(s) if !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/')) => {
            s.to_string()
        }
        _ => "(name not shown)".to_string(),
    }
}

fn short(v: Option<&Value>, max: usize, extra: &str) -> Option<String> {
    let s: String = v?.as_str()?.chars().filter(|c| c.is_ascii_alphanumeric() || extra.contains(*c)).take(max).collect();
    (!s.is_empty()).then_some(s)
}

/// Where Linux says IPv6 is off on every interface (`1`). Readable
/// without root.
pub const DISABLE_IPV6: &str = "/proc/sys/net/ipv6/conf/all/disable_ipv6";

/// IPv6 is turned off on the host: [`DISABLE_IPV6`] under `root` reads
/// `1`. A missing or unreadable file counts as on.
fn ipv6_disabled(root: &Path) -> bool {
    std::fs::read_to_string(under(root, DISABLE_IPV6)).is_ok_and(|v| v.trim() == "1")
}

fn linux_firewall(reads: &dyn DaemonReads, ctx: &CollectCtx) -> (Value, Vec<String>) {
    let mut redactions = Vec::new();
    let nft = match reads.nft_input_policy() {
        // A reply without the chain list isn't the op's: never "no chain".
        NftRead::Reply(body) if !body.get("chains").is_some_and(Value::is_array) => {
            json!({"read": "failed", "failure": NftFailure::Unreadable.as_str()})
        }
        NftRead::Reply(body) => {
            let (kept, dropped) = allow("nft-input-policy", &body, NFT_ALLOW);
            redactions.extend(dropped);
            let chains: Vec<Value> = kept
                .get("chains")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or(&[])
                .iter()
                .filter_map(|c| {
                    let family = s(c, "family").filter(|f| FAMILIES.contains(f))?;
                    if s(c, "hook") != Some("input") {
                        return None;
                    }
                    let policy = match s(c, "policy") {
                        Some("drop") => "drop",
                        Some("accept") => "accept",
                        _ => "other",
                    };
                    Some(json!({
                        "family": family,
                        "table": name_token(c.get("table")),
                        "chain": name_token(c.get("chain")),
                        "policy": policy,
                    }))
                })
                .take(256)
                .collect();
            let names = |fam: &str| -> Vec<String> {
                kept.pointer(&format!("/legacy/{fam}"))
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|n| short(Some(n), 32, "_"))
                            .filter(|n| n.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                            .take(16)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            json!({
                "read": "ok",
                "chains": chains,
                "legacy": {"ipv4": names("ipv4"), "ipv6": names("ipv6")},
                "bytes": kept.get("bytes").and_then(Value::as_u64),
            })
        }
        NftRead::NoHelper => json!({"read": "no_helper"}),
        NftRead::HelperTooOld => json!({"read": "helper_old"}),
        NftRead::Unavailable => json!({"read": "unavailable"}),
        NftRead::Failed(f) => json!({"read": "failed", "failure": f.as_str()}),
    };
    let provider = match reads.firewall_view() {
        Ok(body) => {
            let (kept, dropped) = allow("firewall-view", &body, FIREWALL_ALLOW);
            redactions.extend(dropped);
            // Read the way firewall.json's own rule reads it: the provider
            // applies the list only for its one stored value; anything else
            // is the owner's.
            let cfg = crate::firewall::FirewallConfig { managed_by: s(&kept, "managedBy").map(str::to_string), ..Default::default() };
            let managed_by = cfg.managed_by();
            let by_provider = managed_by != crate::firewall::FirewallConfig::default().managed_by();
            let ack_hash = kept.pointer("/upstream/hash").and_then(Value::as_str).unwrap_or("");
            let view_hash = s(&kept, "viewHash").unwrap_or("");
            let has_ack = kept.get("upstream").is_some_and(Value::is_object);
            json!({
                "readable": true,
                "managedBy": managed_by,
                "ack": has_ack,
                "ackMatches": by_provider && has_ack && !ack_hash.is_empty() && ack_hash == view_hash,
                "provider": short(kept.pointer("/upstream/provider"), 40, "-_. "),
                "appliedAtMs": kept.pointer("/upstream/appliedAt").and_then(Value::as_i64).map(|t| t.saturating_mul(1000)),
                "recordedAtMs": kept.pointer("/upstream/recordedAt").and_then(Value::as_i64).map(|t| t.saturating_mul(1000)),
                "by": short(kept.pointer("/upstream/by"), 64, ":_-.@"),
            })
        }
        Err(_) => json!({"readable": false}),
    };
    let fence = fence_facts_from_db(ctx);
    (
        json!({
            "platform": "linux",
            "nft": nft,
            "ipv6Disabled": ipv6_disabled(&reads.system_root()),
            "provider": provider,
            "anyAgentUnfenced": fence["anyAgentUnfenced"],
            "fenceReadable": fence["fenceReadable"],
        }),
        redactions,
    )
}

fn firewall_rule(facts: &Value) -> CheckResult {
    let id = FIREWALL.id;
    let r = |st: Status, why: String| CheckResult::server(id, st, why);
    if facts.get("supported").and_then(Value::as_bool) == Some(false) {
        return r(Status::Unknown, "This check isn't built for this OS.".into());
    }
    if s(facts, "platform") == Some("macos") {
        let kind = s(facts, "read").unwrap_or("failed");
        if kind != "ok" {
            return r(Status::Unknown, read_reason("The macOS firewall state", kind));
        }
        // Never pass: the app firewall filters apps, not ports.
        return match s(facts, "appFirewall") {
            Some("on") => r(
                Status::Unknown,
                "The macOS app firewall is on. It filters apps, not ports, so it doesn't show a default-deny firewall.".into(),
            ),
            Some("off") => r(Status::Gap, "The macOS app firewall is off.".into()),
            _ => r(Status::Unknown, "The macOS firewall state couldn't be read.".into()),
        };
    }
    let nft = facts.get("nft").cloned().unwrap_or(Value::Null);
    match s(&nft, "read") {
        Some("ok") => {}
        Some("helper_old") => return r(Status::Unknown, "The root helper on this server is older than this check.".into()),
        Some("no_helper") => {
            return r(Status::Unknown, "The root helper isn't installed on this server, so its firewall can't be read.".into())
        }
        Some("failed") => {
            let why = match s(&nft, "failure") {
                Some(f) if f == NftFailure::Truncated.as_str() => {
                    "The firewall's chain list is over the 64 KiB read limit, so it couldn't be read.".to_string()
                }
                Some(f) if f == NftFailure::Timeout.as_str() => "Reading the firewall timed out.".to_string(),
                Some(f) if f == NftFailure::NftMissing.as_str() => {
                    "nft isn't installed on this server, so its firewall can't be read.".to_string()
                }
                Some(f) if f == NftFailure::NotDaemon.as_str() => {
                    "The root helper refused the firewall read (this daemon isn't the one it serves).".to_string()
                }
                _ => "The firewall couldn't be read.".to_string(),
            };
            return r(Status::Unknown, why);
        }
        _ => return r(Status::Unknown, "The firewall read isn't available on this build.".into()),
    }
    let legacy = |fam: &str| {
        nft.pointer(&format!("/legacy/{fam}"))
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|t| t.as_str() == Some("filter")))
    };
    let counted: Vec<&Value> = nft
        .get("chains")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|c| !(s(c, "family") == Some("inet") && s(c, "table") == Some(K2_NFT_TABLE))).collect())
        .unwrap_or_default();
    if !counted.is_empty() {
        return host_chains(&counted, &legacy, facts.get("ipv6Disabled").and_then(Value::as_bool) == Some(true));
    }
    // No input base chain on the host (K2 Q31; Steward 11-25).
    let provider = facts.get("provider").cloned().unwrap_or(Value::Null);
    if provider.get("readable").and_then(Value::as_bool) != Some(true) {
        return r(
            Status::Unknown,
            "No input firewall was found on this server, and the provider firewall record couldn't be read.".into(),
        );
    }
    if provider.get("ackMatches").and_then(Value::as_bool) == Some(true) {
        return provider_item(facts, &provider);
    }
    if legacy("ipv4") || legacy("ipv6") {
        return r(Status::Unknown, "This server has iptables-legacy rules, which this check can't read.".into());
    }
    r(Status::Gap, "No input firewall found on this server.".into())
}

/// The host has input base chains: every one must be `drop`, and both
/// IPv4 and IPv6 covered (an IPv4 drop next to an IPv6 accept never
/// passes). With IPv6 turned off on the host, a missing IPv6 chain is
/// excused (an accepting one still isn't). Rules aren't read.
fn host_chains(counted: &[&Value], legacy: &dyn Fn(&str) -> bool, ipv6_off: bool) -> CheckResult {
    let id = FIREWALL.id;
    let name = |c: &Value| {
        format!(
            "`{}` (table `{}`, chain `{}`)",
            s(c, "family").unwrap_or("?"),
            s(c, "table").unwrap_or("?"),
            s(c, "chain").unwrap_or("?")
        )
    };
    let accepts: Vec<String> = counted.iter().filter(|c| s(c, "policy") == Some("accept")).map(|c| name(*c)).collect();
    if !accepts.is_empty() {
        return CheckResult::server(
            id,
            Status::Gap,
            format!("The input chain's default policy is accept in {}.", accepts.join(", ")),
        );
    }
    if counted.iter().any(|c| s(c, "policy") != Some("drop")) {
        return CheckResult::server(id, Status::Unknown, "An input chain has a default policy this check can't read.");
    }
    let has = |fams: &[&str]| counted.iter().any(|c| s(c, "family").is_some_and(|f| fams.contains(&f)));
    let mut note = "";
    for (label, fams, legacy_fam) in [("IPv4", &["ip", "inet"][..], "ipv4"), ("IPv6", &["ip6", "inet"][..], "ipv6")] {
        if !has(fams) && label == "IPv6" && ipv6_off {
            note = " IPv6 is turned off on this host.";
            continue;
        }
        if !has(fams) {
            if legacy(legacy_fam) {
                return CheckResult::server(
                    id,
                    Status::Unknown,
                    format!("{label} has no nftables input chain, and this server has iptables-legacy rules, which this check can't read."),
                );
            }
            return CheckResult::server(
                id,
                Status::Gap,
                format!("No {label} input chain: only the other family has a default-deny policy, so {label} traffic isn't filtered."),
            );
        }
    }
    CheckResult::server(id, Status::Pass, format!("Default-deny input policy found (policy only; rules not checked).{note}"))
}

/// A provider-applied firewall the server can't observe: self-reported by
/// the Owner, never pass (Steward 11-25, Q31; Steward final, 11-25).
fn provider_item(facts: &Value, provider: &Value) -> CheckResult {
    let id = FIREWALL.id;
    let name = s(provider, "provider").unwrap_or("unknown");
    let by = s(provider, "by").unwrap_or("unknown");
    let day = |k: &str| provider.get(k).and_then(Value::as_i64).map(day_of).unwrap_or_else(|| "unknown date".to_string());
    let who = format!("Self-reported by the Owner (`{by}`, {}).", day("recordedAtMs"));
    let unfenced = facts.get("anyAgentUnfenced").and_then(Value::as_bool).unwrap_or(true);
    let reason = if unfenced {
        format!(
            "Firewall applied at the provider (`{name}`), recorded by {} Web; not checked from this server. {who}",
            crate::brand::PRODUCT_NAME
        )
    } else {
        format!(
            "Recorded at the provider; not checked from this server. Ask the provider for its own evidence. Applied at `{name}` on {}. {who}",
            day("appliedAtMs")
        )
    };
    CheckResult::server(id, Status::Unknown, reason).with_self_reported(true).with_fix(PROVIDER_FIX)
}

//! B-11 Patching, stretch (pack §4.5): `patch.os` → `patching.os_updates`.
//!
//! TSC: CC7.1 (detect and fix vulnerabilities and configuration changes).
//!
//! Cached metadata only; never a refresh (Steward 11-25; exact commands
//! and cache-age sources from K2 Q28, [`super::os_reads`]):
//! - macOS: no command but `plutil` over
//!   `/Library/Preferences/com.apple.SoftwareUpdate.plist`
//!   (`LastSuccessfulDate`, `RecommendedUpdates`, `FirstOfferDateDictionary`).
//!   Never `softwareupdate -l`.
//! - Debian / Ubuntu: `apt-get -s -o Debug::NoLocking=1 dist-upgrade`; cache
//!   age = newest `/var/lib/apt/lists/` `InRelease` / `_Release` (or the
//!   periodic update stamp).
//! - Fedora / RHEL: `dnf -C -q updateinfo list --security` (dnf4) or `dnf
//!   -C -q advisory list --security --updates` (dnf5); cache age = newest
//!   `repodata/repomd.xml` under `/var/cache/dnf` or `/var/cache/libdnf5`.
//! - Arch: `pacman -Qu`; always unknown (no security labels), with the
//!   pending count and cache age in facts.
//!
//! A cache older than 7 days reads unknown. apt, dnf and pacman have no
//! first-seen date, so it is kept in facts across runs (read back from this
//! collector's last ok evidence); macOS gives its own.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use super::common::{collected, parse_ts_ms, s, DaemonReads, DAY_MS};
use super::os_reads::{
    newest_in_subdirs_ms, newest_mtime_ms, read_kind, read_reason, under, OsCommand, APT_SIMULATE, DNF4_SECURITY,
    DNF5_SECURITY, PACMAN_PENDING, PLUTIL_SOFTWARE_UPDATE,
};
use super::patching::MAX_CHECK_AGE_DAYS;
use super::plist_xml::{self, PlistValue};
use crate::compliance::framework::{CheckDef, CheckResult, CollectCtx, CollectError, Collected, Collector, EvalCtx, Platform};
use crate::compliance::{Area, OwnerLabel, SourceKind, Status};

pub const COLLECTOR_ID: &str = "patch.os";
/// At most this many pending items are listed in facts (the count is
/// always whole).
const MAX_ITEMS: usize = 200;

pub const OS_UPDATES: CheckDef = CheckDef {
    id: "patching.os_updates",
    area: Area::Patching,
    group: None,
    title: "No OS security update left pending too long",
    criteria: &["CC7.1"],
    owner_self: OwnerLabel::Platform,
    owner_hosted: OwnerLabel::Alakazam,
    fix: "Install pending OS security updates.",
};

static CHECKS: [CheckDef; 1] = [OS_UPDATES];

/// `patch.os@1`
pub struct OsUpdates {
    reads: Arc<dyn DaemonReads>,
}

impl OsUpdates {
    pub fn new(reads: Arc<dyn DaemonReads>) -> Self {
        Self { reads }
    }
}

impl Collector for OsUpdates {
    fn id(&self) -> &'static str {
        COLLECTOR_ID
    }
    fn version(&self) -> u32 {
        1
    }
    fn area(&self) -> Area {
        Area::Patching
    }
    fn checks(&self) -> &'static [CheckDef] {
        &CHECKS
    }

    fn collect(&self, ctx: &CollectCtx) -> Result<Collected, CollectError> {
        let prev = previous_first_seen(ctx);
        let (facts, cmd) = match ctx.platform {
            Platform::MacOs => (macos(self.reads.as_ref(), ctx.now_ms, &prev), Some(PLUTIL_SOFTWARE_UPDATE)),
            Platform::Linux => linux(self.reads.as_ref(), &self.reads.system_root(), ctx.now_ms, &prev),
            p => (json!({"platform": p.as_str(), "supported": false}), None),
        };
        let query = match &cmd {
            Some(c) => format!("cmd {} {} (LC_ALL=C, as the daemon user, cache only)", c.program, c.args.join(" ")),
            None => "no command (no supported OS update tool)".to_string(),
        };
        let source_ref = match ctx.platform {
            Platform::MacOs => "/Library/Preferences/com.apple.SoftwareUpdate.plist",
            Platform::Linux => "package manager cache (apt lists, dnf repodata, pacman sync)",
            _ => "none",
        };
        Ok(collected(
            facts,
            query,
            SourceKind::Command,
            source_ref,
            vec![
                "command output: every line except pending package names, their suites or advisory ids".into(),
                "SoftwareUpdate.plist: every key except LastSuccessfulDate, RecommendedUpdates names and product keys, FirstOfferDateDictionary".into(),
            ],
            None,
        ))
    }

    fn evaluate(&self, facts: &Value, ctx: &EvalCtx) -> Vec<CheckResult> {
        vec![rule(facts, ctx.now_ms, i64::from(ctx.settings.compliance.os_patch_days))]
    }
}

// ── collect ──────────────────────────────────────────────────────────

/// First-seen dates (unix ms) this collector kept on its last ok run, by
/// package or product key. Empty on a first run or when the store can't
/// be read.
fn previous_first_seen(ctx: &CollectCtx) -> BTreeMap<String, i64> {
    let path = ctx.k2_home.join(crate::compliance::DIR_NAME).join(crate::compliance::store::DB_FILE);
    let Ok(conn) = ctx.open_db_ro(&path) else {
        return BTreeMap::new();
    };
    let facts: Option<String> = conn
        .query_row(
            "SELECT facts_json FROM compliance_evidence WHERE collector_id = ?1 AND outcome = 'ok' ORDER BY collected_at DESC, id DESC LIMIT 1",
            [COLLECTOR_ID],
            |r| r.get(0),
        )
        .ok();
    let Some(v) = facts.and_then(|f| serde_json::from_str::<Value>(&f).ok()) else {
        return BTreeMap::new();
    };
    v.get("firstSeen")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_i64().map(|ms| (k.clone(), ms))).collect())
        .unwrap_or_default()
}

/// A name kept in facts: printable, short.
fn clean(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || " +._-:()~".contains(*c))
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// One pending security update.
struct Pending {
    /// What first-seen is kept by (package name; product key on macOS).
    key: String,
    /// What the reason names.
    name: String,
    advisory: Option<String>,
    /// From the OS (macOS), else from this check's own record.
    os_first_seen: Option<i64>,
}

/// Pending items and the first-seen map, as facts.
fn pending_facts(items: Vec<Pending>, now_ms: i64, prev: &BTreeMap<String, i64>) -> (Value, Value) {
    let mut seen: BTreeMap<String, i64> = BTreeMap::new();
    let mut list: Vec<(i64, Value)> = Vec::new();
    for p in items {
        if p.key.is_empty() || seen.contains_key(&p.key) {
            continue;
        }
        let (first, from) = match p.os_first_seen {
            Some(ms) => (ms, "os"),
            None => (prev.get(&p.key).copied().unwrap_or(now_ms), "check"),
        };
        seen.insert(p.key.clone(), first);
        let mut item = json!({"name": p.name, "firstSeenMs": first, "firstSeenFrom": from});
        if let Some(a) = p.advisory {
            item["advisory"] = json!(a);
        }
        list.push((first, item));
    }
    list.sort_by_key(|(first, _)| *first);
    let list: Vec<Value> = list.into_iter().take(MAX_ITEMS).map(|(_, v)| v).collect();
    let map: Map<String, Value> = seen.into_iter().map(|(k, v)| (k, json!(v))).collect();
    (Value::Array(list), Value::Object(map))
}

fn macos(reads: &dyn DaemonReads, now_ms: i64, prev: &BTreeMap<String, i64>) -> Value {
    let r = reads.os_command(&PLUTIL_SOFTWARE_UPDATE);
    let mut kind = read_kind(&r);
    let mut facts = json!({"platform": "macos", "manager": "softwareupdate", "command": "plutil", "read": kind});
    if kind != "ok" {
        return facts;
    }
    let Ok(plist) = r.as_ref().map(|o| plist_xml::parse(&o.stdout)).unwrap_or(Err(())) else {
        kind = "parse";
        facts["read"] = json!(kind);
        return facts;
    };
    let refreshed = plist.get("LastSuccessfulDate").and_then(PlistValue::as_date).and_then(parse_ts_ms);
    let major = plist.get("LastRecommendedMajorOSBundleIdentifier").and_then(PlistValue::as_str).unwrap_or("");
    let offers = plist.get("FirstOfferDateDictionary");
    let mut items = Vec::new();
    for u in plist.get("RecommendedUpdates").and_then(PlistValue::as_array).unwrap_or(&[]) {
        let ident = u.get("Identifier").and_then(PlistValue::as_str).unwrap_or("");
        if !major.is_empty() && ident == major {
            continue;
        }
        let product = u.get("Product Key").and_then(PlistValue::as_str).unwrap_or(ident);
        let display = u.get("Display Name").and_then(PlistValue::as_str).unwrap_or(product);
        let version = u.get("Display Version").and_then(PlistValue::as_str).unwrap_or("");
        let name = if version.is_empty() || display.contains(version) { display.to_string() } else { format!("{display} {version}") };
        let os_first_seen = offers.and_then(|o| o.get(product)).and_then(PlistValue::as_date).and_then(parse_ts_ms);
        items.push(Pending { key: clean(product, 120), name: clean(&name, 100), advisory: None, os_first_seen });
    }
    let total = items.len();
    let (list, map) = pending_facts(items, now_ms, prev);
    facts["cacheRefreshedAtMs"] = json!(refreshed);
    facts["pendingCount"] = json!(total);
    facts["securityCount"] = json!(total);
    facts["securityLabels"] = json!(true);
    facts["security"] = list;
    facts["firstSeen"] = map;
    facts
}

fn linux(reads: &dyn DaemonReads, root: &Path, now_ms: i64, prev: &BTreeMap<String, i64>) -> (Value, Option<OsCommand>) {
    let is_file = |abs: &str| under(root, abs).is_file();
    let (manager, cmd, refreshed) = if is_file("/usr/bin/apt-get") {
        let lists = under(root, "/var/lib/apt/lists");
        let stamp = under(root, "/var/lib/apt/periodic/update-success-stamp");
        ("apt", APT_SIMULATE, newest_mtime_ms(&lists, &["InRelease", "_Release"], &[stamp]))
    } else if is_file("/usr/bin/dnf") {
        if dnf5(root) {
            ("dnf5", DNF5_SECURITY, newest_in_subdirs_ms(&under(root, "/var/cache/libdnf5"), "repodata/repomd.xml"))
        } else {
            ("dnf4", DNF4_SECURITY, newest_in_subdirs_ms(&under(root, "/var/cache/dnf"), "repodata/repomd.xml"))
        }
    } else if is_file("/usr/bin/pacman") {
        ("pacman", PACMAN_PENDING, newest_mtime_ms(&under(root, "/var/lib/pacman/sync"), &["core.db", "extra.db"], &[]))
    } else {
        return (json!({"platform": "linux", "manager": null}), None);
    };
    let r = reads.os_command(&cmd);
    let mut kind = read_kind(&r);
    // `pacman -Qu` exits 1 when nothing is pending.
    if manager == "pacman" && kind == "failed" {
        if let Ok(o) = &r {
            if o.exit_code == Some(1) && o.stdout.trim().is_empty() {
                kind = "ok";
            }
        }
    }
    let mut facts = json!({
        "platform": "linux",
        "manager": manager,
        "command": format!("{} {}", cmd.program, cmd.args.join(" ")),
        "read": kind,
        "cacheRefreshedAtMs": refreshed,
    });
    if kind != "ok" {
        return (facts, Some(cmd));
    }
    let out = r.map(|o| o.stdout).unwrap_or_default();
    let parsed = match manager {
        "apt" => parse_apt(&out),
        "pacman" => Ok((out.lines().filter(|l| !l.trim().is_empty()).count(), Vec::new())),
        _ => parse_dnf(&out),
    };
    let Ok((total, items)) = parsed else {
        facts["read"] = json!("parse");
        return (facts, Some(cmd));
    };
    let security = items.len();
    let (list, map) = pending_facts(items, now_ms, prev);
    facts["pendingCount"] = json!(total);
    facts["securityLabels"] = json!(manager != "pacman");
    if manager != "pacman" {
        facts["securityCount"] = json!(security);
        facts["security"] = list;
        facts["firstSeen"] = map;
    }
    (facts, Some(cmd))
}

/// `/usr/bin/dnf` is dnf5 on Fedora 41+ (a link to `dnf5`); dnf4 links to
/// `dnf-3`.
fn dnf5(root: &Path) -> bool {
    std::fs::read_link(under(root, "/usr/bin/dnf"))
        .ok()
        .and_then(|t| t.file_name().map(|n| n.to_string_lossy().starts_with("dnf5")))
        .unwrap_or(false)
}

/// `apt-get -s dist-upgrade`: `Inst <pkg> [<old>] (<new> <suite>[, <suite>…] [<arch>])`.
/// Security when a suite ends `-security` or is `Debian-Security:*`. The
/// summary line must be there, else the output isn't one this reads.
fn parse_apt(out: &str) -> Result<(usize, Vec<Pending>), ()> {
    let mut total = 0;
    let mut items = Vec::new();
    let mut summary = false;
    for line in out.lines() {
        if line.contains(" upgraded, ") && line.contains(" newly installed") {
            summary = true;
        }
        let Some(rest) = line.strip_prefix("Inst ") else { continue };
        total += 1;
        let name = rest.split_whitespace().next().ok_or(())?;
        let open = rest.find('(').ok_or(())?;
        let close = rest.rfind(')').ok_or(())?;
        if close <= open {
            return Err(());
        }
        let mut inner = &rest[open + 1..close];
        if inner.ends_with(']') {
            if let Some(i) = inner.rfind(" [") {
                inner = &inner[..i];
            }
        }
        let (_new, suites) = inner.split_once(' ').ok_or(())?;
        let security = suites.split(", ").any(|suite| {
            let suite = suite.trim();
            suite.starts_with("Debian-Security:") || suite.rsplit('/').next().is_some_and(|a| a.ends_with("-security"))
        });
        if security {
            let n = clean(name, 100);
            items.push(Pending { key: n.clone(), name: n, advisory: None, os_first_seen: None });
        }
    }
    if !summary {
        return Err(());
    }
    Ok((total, items))
}

/// dnf4 `updateinfo list --security`: `<advisory> <severity>/Sec. <nevra>`;
/// dnf5 `advisory list --security --updates`: `<advisory> security
/// <severity> <nevra> <issued>`. Any other non-empty line (but dnf5's
/// header) means the output isn't one this reads.
fn parse_dnf(out: &str) -> Result<(usize, Vec<Pending>), ()> {
    let mut items = Vec::new();
    for line in out.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.is_empty() || (t[0] == "Name" && t.get(1) == Some(&"Type")) {
            continue;
        }
        let (advisory, nevra) = if t.len() == 3 && (t[1].ends_with("/Sec.") || t[1] == "security") {
            (t[0], t[2])
        } else if t.len() >= 4 && t[1] == "security" {
            (t[0], t[3])
        } else {
            return Err(());
        };
        let n = clean(package_name(nevra), 100);
        items.push(Pending { key: n.clone(), name: n, advisory: Some(clean(advisory, 64)), os_first_seen: None });
    }
    Ok((items.len(), items))
}

/// The package name of an rpm NEVRA (`openssl-libs-1:3.0.9-2.fc38.x86_64`
/// → `openssl-libs`).
fn package_name(nevra: &str) -> &str {
    const ARCHES: &[&str] = &["x86_64", "aarch64", "noarch", "i686", "i386", "ppc64le", "s390x", "armv7hl", "src"];
    let base = match nevra.rsplit_once('.') {
        Some((b, arch)) if ARCHES.contains(&arch) => b,
        _ => nevra,
    };
    let mut parts = base.rsplitn(3, '-');
    let (_rel, _ver, name) = (parts.next(), parts.next(), parts.next());
    name.unwrap_or(base)
}

// ── evaluate ─────────────────────────────────────────────────────────

fn rule(facts: &Value, now_ms: i64, limit_days: i64) -> CheckResult {
    let id = OS_UPDATES.id;
    let unknown = |why: String| CheckResult::server(id, Status::Unknown, why);
    if facts.get("supported").and_then(Value::as_bool) == Some(false) {
        return unknown("This check isn't built for this OS.".into());
    }
    let Some(manager) = s(facts, "manager") else {
        return unknown("No supported package manager (apt, dnf or pacman) was found on this server.".into());
    };
    let kind = s(facts, "read").unwrap_or("failed");
    if kind != "ok" {
        return unknown(read_reason("The OS update list", kind));
    }
    let Some(at) = facts.get("cacheRefreshedAtMs").and_then(Value::as_i64) else {
        return unknown("No cached OS update list was found on this server, so pending updates can't be told.".into());
    };
    if now_ms - at > MAX_CHECK_AGE_DAYS * DAY_MS {
        let days = (now_ms - at).max(0) / DAY_MS;
        return unknown(format!("The OS update list was last refreshed {days} days ago, so pending updates can't be told."));
    }
    if manager == "pacman" || facts.get("securityLabels").and_then(Value::as_bool) != Some(true) {
        return unknown("Arch's package lists don't mark security updates.".into());
    }
    let count = facts.get("securityCount").and_then(Value::as_u64).unwrap_or(0);
    let oldest = facts
        .get("security")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().filter_map(|i| i.get("firstSeenMs").and_then(Value::as_i64).map(|f| (f, i))).min_by_key(|(f, _)| *f));
    let Some((first, item)) = oldest else {
        if count > 0 {
            return unknown("Pending OS security updates were found, but not which.".into());
        }
        return CheckResult::server(id, Status::Pass, "No OS security updates are pending.");
    };
    let days = (now_ms - first).max(0) / DAY_MS;
    let plural = |n: u64| if n == 1 { "" } else { "s" };
    if now_ms - first > limit_days * DAY_MS {
        let name = s(item, "name").unwrap_or("An update");
        let more = if count > 1 { format!(" {count} OS security updates are pending.") } else { String::new() };
        return CheckResult::server(
            id,
            Status::Gap,
            format!("`{name}` has been pending for {days} days, longer than {limit_days}.{more}"),
        );
    }
    CheckResult::server(
        id,
        Status::Pass,
        format!("{count} OS security update{} pending, none for longer than {limit_days} days.", plural(count)),
    )
}

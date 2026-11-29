//! Share a compute node by assigning it (prd-compute-share-by-assign-v1,
//! 0.46.20): the two stores (migration 0345) and the words on the cards.
//!
//! - **Owner side** (`compute_share_offers`): the node owner's offers to
//!   paired servers. An offer is filed (held for the owner's in-person
//!   approval), signed when approved, sent, then answered. Inbound messages
//!   only ever move an existing offer's state: nothing a peer sends creates
//!   an offer row (§5.5, §7.1).
//! - **Partner side** (`compute_share_inbox`): offers made to this server,
//!   from paired, trusted peers only, capped per peer.
//! - **Words** ([`approval_card`], [`offer_card`], notices): built here from
//!   checked fields only (a node name, an OS and distro from a closed list,
//!   numbers). Nothing a peer types reaches a card (Q9).

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::proto::share::{Network, ShareLimits, Trust};

/// The feature switch (Settings → Cores → Compute → "Share machines by
/// offering them (Beta)"): off by default in the first build (§8).
pub const SETTING_BY_ASSIGN: &str = "share_by_assign";
/// The partner's "Let other servers offer you machines" (on by default).
pub const SETTING_OFFERS_IN: &str = "share_offers_in";
/// Inbound CI seat requests (`compute-seat-request/1`) while sharing by
/// offer is on: off unless the owner turns them back on (Q3).
pub const SETTING_SEAT_REQUESTS_IN: &str = "seat_requests_in";

/// Open offers one peer may have here at once (`too_many_offers`).
pub const MAX_OPEN_OFFERS_PER_PEER: i64 = 5;
/// How many times the owner server asks for a fresh code and sends the
/// assign before it gives up on an accepted offer.
pub const MAX_TRIES: i64 = 6;
/// An enrol code minted for an accepted offer lives this long.
pub const CODE_SECS: i64 = 600;

pub mod codes {
    pub const SHARE_OFF: &str = "share_off";
    pub const OFFERS_OFF: &str = "offers_off";
    pub const TOO_MANY_OFFERS: &str = "too_many_offers";
    pub const NO_OPEN_OFFER: &str = "no_open_offer";
    pub const KEY_CHANGED: &str = "key_changed";
    pub const NOT_PAIRED: &str = "not_paired";
    pub const PEER_TOO_OLD: &str = "peer_too_old";
    pub const NEEDS_PERSON: &str = "needs_person";
    pub const OFFER_NOT_FOUND: &str = "offer_not_found";
    pub const RATE_LIMITED: &str = "rate_limited";
}

/// Is sharing by offer on here?
pub fn by_assign_on(conn: &Connection) -> bool {
    super::admin::setting(conn, SETTING_BY_ASSIGN).as_deref() == Some("on")
}

/// May other servers offer machines here? (On unless turned off.)
pub fn offers_in_on(conn: &Connection) -> bool {
    super::admin::setting(conn, SETTING_OFFERS_IN).as_deref() != Some("off")
}

/// Are inbound CI seat requests taken? While sharing by offer is on they
/// are off unless the owner turned them back on (Q3); with it off, today's
/// rule (the CI preview gate) alone decides.
pub fn seat_requests_in_on(conn: &Connection) -> bool {
    !by_assign_on(conn) || super::admin::setting(conn, SETTING_SEAT_REQUESTS_IN).as_deref() == Some("on")
}

// ── the node facts an offer carries ──────────────────────────────────

/// What the partner's card says about the machine. Every field is checked
/// on arrival ([`NodeFacts::check`]): a name in the node-name alphabet, an
/// OS, arch and distro from closed lists, numbers in range. Nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NodeFacts {
    pub name: String,
    pub fp: String,
    /// `linux` | `macos`.
    pub os: String,
    /// `x86_64` | `aarch64` | `arm64`.
    pub arch: String,
    /// A distro id from [`DISTROS`], or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distro: Option<String>,
    /// Digits and dots only (`24.04`), or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distro_version: Option<String>,
    pub cpus: u32,
    pub mem_gb: u32,
    #[serde(default)]
    pub gpu: bool,
}

/// Distro ids a card names, and how.
pub const DISTROS: &[(&str, &str)] = &[
    ("ubuntu", "Ubuntu"),
    ("debian", "Debian"),
    ("fedora", "Fedora"),
    ("arch", "Arch Linux"),
    ("rhel", "Red Hat Enterprise Linux"),
    ("rocky", "Rocky Linux"),
    ("almalinux", "AlmaLinux"),
    ("opensuse", "openSUSE"),
    ("nixos", "NixOS"),
    ("macos", "macOS"),
];

impl NodeFacts {
    pub fn check(&self) -> Result<(), String> {
        if !super::enroll::valid_name(&self.name) {
            return Err("node.name is a node name (a-z, 0-9, -)".into());
        }
        if !super::proto::share::valid_fp(&self.fp) {
            return Err("node.fp is the node's full 64-hex key".into());
        }
        if !matches!(self.os.as_str(), "linux" | "macos") {
            return Err("node.os is linux or macos".into());
        }
        if !matches!(self.arch.as_str(), "x86_64" | "aarch64" | "arm64") {
            return Err("node.arch is x86_64, aarch64 or arm64".into());
        }
        if self.distro.as_deref().is_some_and(|d| !DISTROS.iter().any(|(id, _)| *id == d)) {
            return Err("node.distro is a known distro id".into());
        }
        if self.distro_version.as_deref().is_some_and(|v| v.is_empty() || v.len() > 12 || !v.bytes().all(|b| b.is_ascii_digit() || b == b'.')) {
            return Err("node.distroVersion is digits and dots".into());
        }
        if !(1..=4096).contains(&self.cpus) || !(1..=65536).contains(&self.mem_gb) {
            return Err("node.cpus and node.memGb are out of range".into());
        }
        Ok(())
    }

    /// "Ubuntu 24.04, x86_64, 16 CPUs, 64 GB memory".
    pub fn spec_words(&self) -> String {
        let distro = self.distro.as_deref().and_then(|d| DISTROS.iter().find(|(id, _)| *id == d)).map(|(_, n)| *n);
        let mut parts = Vec::new();
        match (distro, self.distro_version.as_deref()) {
            (Some(d), Some(v)) => parts.push(format!("{d} {v}")),
            (Some(d), None) => parts.push(d.to_string()),
            _ => {}
        }
        parts.push(self.arch.clone());
        parts.push(format!("{} CPU{}", self.cpus, if self.cpus == 1 { "" } else { "s" }));
        parts.push(format!("{} GB memory", self.mem_gb));
        if self.gpu {
            parts.push("a GPU".into());
        }
        parts.join(", ")
    }

    fn os_words(&self) -> &'static str {
        if self.os == "macos" {
            "Mac"
        } else {
            "Linux machine"
        }
    }
}

// ── words ────────────────────────────────────────────────────────────

/// "Dec 6".
pub fn day(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map(|d| d.format("%b %-d").to_string()).unwrap_or_default()
}

/// ", until Dec 6" / ", with no end date", from `for_secs` counted from `now`.
pub fn until_words(for_secs: i64, now: i64) -> String {
    if for_secs <= 0 {
        ", with no end date".into()
    } else {
        format!(", until {}", day(now + for_secs))
    }
}

/// "up to 2 jobs at once" / "1 job at a time".
pub fn jobs_words(n: u32) -> String {
    if n == 1 {
        "1 job at a time".into()
    } else {
        format!("up to {n} jobs at once")
    }
}

/// The network, from the side of the machine's owner (`your`) or the
/// partner (`their`).
pub fn network_words(n: Network, whose: &str) -> String {
    match n {
        Network::NoLan => format!("on the internet but not {whose} local network"),
        Network::None => "with no network".into(),
        Network::On => format!("with full network access (it reaches every device on {whose} network)"),
    }
}

fn amounts(l: &ShareLimits) -> String {
    format!("{} CPUs, {} GB of memory and {} GB of disk", l.max_cpus, l.max_mem_gb, l.disk_gb)
}

/// The owner's approval card (§5.6): title and body.
pub fn approval_card(node: &str, host: &str, trust: Trust, l: &ShareLimits, for_secs: i64, priority: bool, now: i64) -> (String, String) {
    let title = format!("Share {node} with {host}?");
    let first = format!(
        "{host} gets its own user and folders on {node} and can run {}, with {}, {}{}.",
        jobs_words(l.max_running),
        amounts(l),
        network_words(l.network, "your"),
        until_words(for_secs, now)
    );
    let wall = match trust {
        Trust::Own => format!("{host} is one of your servers."),
        Trust::Team => "Its jobs can't read your files or other servers' jobs.".to_string(),
    };
    let queue = if priority || l.gate {
        "Its Priority jobs count here: they can go ahead of your Normal jobs."
    } else {
        "Its Priority and CI jobs don't jump your queue."
    };
    let body = format!("{first}\n{wall} They share the machine's CPU and disk with yours. {queue}\nYou can narrow, pause or stop this at any time.");
    (title, body)
}

/// The partner's offer card (§5.6): title and body. `owner_host` is the
/// host this server paired the owner as, never a name the owner sent.
pub fn offer_card(owner_host: &str, n: &NodeFacts, l: &ShareLimits, for_secs: i64, now: i64) -> (String, String) {
    let title = format!("{owner_host} offers you a computer");
    let body = format!(
        "{owner_host} shares {} with this server: a {} ({}) for builds and tests.\n\
         Your share: {}, {}, {}{}.\n\
         {owner_host}'s admins can see everything your jobs put on that machine. Don't send it anything you wouldn't give them.",
        n.name,
        n.os_words(),
        n.spec_words(),
        jobs_words(l.max_running),
        amounts(l),
        network_words(l.network, "their"),
        until_words(for_secs, now)
    );
    (title, body)
}

/// The partner's notice for a change (§5.6), from fields only.
pub fn change_words(owner_host: &str, node: &str, what: &str, l: Option<&ShareLimits>) -> Option<String> {
    Some(match what {
        "limits" => {
            let l = l?;
            format!("{owner_host} changed your share of {node}: {}, {} CPUs.", jobs_words(l.max_running), l.max_cpus)
        }
        "paused" => format!("{owner_host} paused your share of {node}. Queued jobs wait; running jobs finish."),
        "resumed" => format!("{owner_host} resumed your share of {node}."),
        "revoked" => format!("{owner_host} stopped sharing {node} with you."),
        "expired" => format!("Your share of {node} from {owner_host} has ended."),
        _ => return None,
    })
}

// ── the owner's offers ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferRow {
    pub id: String,
    pub node_id: String,
    pub peer_fp: String,
    pub peer_host: String,
    pub trust: String,
    pub limits: ShareLimits,
    pub for_secs: i64,
    pub priority: bool,
    pub partner_controller_fp: String,
    #[serde(skip)]
    pub statement: Option<Value>,
    #[serde(skip)]
    pub sig: Option<String>,
    pub state: String,
    pub request_id: Option<String>,
    pub tries: i64,
    pub next_try_at: Option<i64>,
    pub last_error: Option<String>,
    #[serde(skip)]
    pub notice: Option<Value>,
    pub created_by: String,
    pub created_at: i64,
    pub decided_at: Option<i64>,
    pub accepted_by: Option<String>,
    pub assigned_at: Option<i64>,
    pub expires_at: i64,
    pub updated_at: i64,
}

impl OfferRow {
    /// Still waiting on someone (not ended one way or another).
    pub fn is_open(&self) -> bool {
        matches!(self.state.as_str(), "waiting_approval" | "sent" | "accepted" | "connecting")
    }
}

const OFFER_COLS: &str = "id, node_id, peer_fp, peer_host, trust, limits_json, for_secs, priority, partner_controller_fp, statement_json, sig, \
    state, request_id, tries, next_try_at, last_error, notice_json, created_by, created_at, decided_at, accepted_by, assigned_at, expires_at, updated_at";

fn offer_from(r: &Row<'_>) -> rusqlite::Result<OfferRow> {
    let limits: String = r.get(5)?;
    let statement: Option<String> = r.get(9)?;
    let notice: Option<String> = r.get(16)?;
    Ok(OfferRow {
        id: r.get(0)?,
        node_id: r.get(1)?,
        peer_fp: r.get(2)?,
        peer_host: r.get(3)?,
        trust: r.get(4)?,
        limits: serde_json::from_str(&limits).map_err(|e| rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e)))?,
        for_secs: r.get(6)?,
        priority: r.get::<_, i64>(7)? != 0,
        partner_controller_fp: r.get(8)?,
        statement: statement.and_then(|s| serde_json::from_str(&s).ok()),
        sig: r.get(10)?,
        state: r.get(11)?,
        request_id: r.get(12)?,
        tries: r.get(13)?,
        next_try_at: r.get(14)?,
        last_error: r.get(15)?,
        notice: notice.and_then(|s| serde_json::from_str(&s).ok()),
        created_by: r.get(17)?,
        created_at: r.get(18)?,
        decided_at: r.get(19)?,
        accepted_by: r.get(20)?,
        assigned_at: r.get(21)?,
        expires_at: r.get(22)?,
        updated_at: r.get(23)?,
    })
}

pub struct NewOffer<'a> {
    pub id: &'a str,
    pub node_id: &'a str,
    pub peer_fp: &'a str,
    pub peer_host: &'a str,
    pub trust: Trust,
    pub limits: &'a ShareLimits,
    pub for_secs: i64,
    pub priority: bool,
    pub partner_controller_fp: &'a str,
    pub request_id: &'a str,
    pub created_by: &'a str,
    pub now: i64,
    pub expires_at: i64,
}

pub fn insert_offer(conn: &Connection, n: &NewOffer<'_>) -> Result<OfferRow, String> {
    conn.execute(
        "INSERT INTO compute_share_offers (id, node_id, peer_fp, peer_host, trust, limits_json, for_secs, priority, partner_controller_fp, \
         state, request_id, created_by, created_at, expires_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'waiting_approval', ?10, ?11, ?12, ?13, ?12)",
        params![
            n.id,
            n.node_id,
            n.peer_fp,
            n.peer_host,
            n.trust.as_str(),
            serde_json::to_string(n.limits).map_err(|e| e.to_string())?,
            n.for_secs,
            n.priority as i64,
            n.partner_controller_fp,
            n.request_id,
            n.created_by,
            n.now,
            n.expires_at
        ],
    )
    .map_err(|e| e.to_string())?;
    offer(conn, n.id).ok_or_else(|| "offer vanished after insert".into())
}

pub fn offer(conn: &Connection, id: &str) -> Option<OfferRow> {
    conn.query_row(&format!("SELECT {OFFER_COLS} FROM compute_share_offers WHERE id = ?1"), params![id], offer_from).optional().ok().flatten()
}

pub fn offer_by_request(conn: &Connection, request_id: &str) -> Option<OfferRow> {
    conn.query_row(&format!("SELECT {OFFER_COLS} FROM compute_share_offers WHERE request_id = ?1"), params![request_id], offer_from)
        .optional()
        .ok()
        .flatten()
}

/// Offers, newest first; `node_id` narrows to one node.
pub fn offers(conn: &Connection, node_id: Option<&str>) -> Vec<OfferRow> {
    let sql = format!("SELECT {OFFER_COLS} FROM compute_share_offers WHERE (?1 IS NULL OR node_id = ?1) ORDER BY created_at DESC LIMIT 500");
    let Ok(mut st) = conn.prepare(&sql) else { return Vec::new() };
    st.query_map(params![node_id], offer_from).map(|it| it.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// The open offer `id` made to the peer `peer_fp` (the "answers only" rule:
/// an answer must name an offer this server sent to that same peer).
pub fn offer_to_peer(conn: &Connection, id: &str, peer_fp: &str) -> Option<OfferRow> {
    offer(conn, id).filter(|o| o.peer_fp == peer_fp)
}

/// The active (or connecting) offer of node key `node_fp` to `peer_fp`.
pub fn live_offer_for_node(conn: &Connection, node_fp: &str, peer_fp: &str) -> Option<OfferRow> {
    let sql = format!(
        "SELECT {OFFER_COLS} FROM compute_share_offers o WHERE o.peer_fp = ?1 AND o.state IN ('accepted', 'connecting', 'active') \
         AND o.node_id IN (SELECT id FROM compute_nodes WHERE fingerprint = ?2) ORDER BY o.created_at DESC LIMIT 1"
    );
    conn.query_row(&sql, params![peer_fp, node_fp], offer_from).optional().ok().flatten()
}

/// Move an offer's state (and the time it was decided).
pub fn set_offer_state(conn: &Connection, id: &str, state: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_offers SET state = ?2, updated_at = ?3, decided_at = CASE WHEN ?2 IN ('accepted', 'declined', 'withdrawn', 'denied') THEN ?3 ELSE decided_at END WHERE id = ?1",
        params![id, state, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The owner signed it: the statement, its signature, and `sent` (or the
/// caller moves it on).
pub fn set_offer_signed(conn: &Connection, id: &str, statement: &Value, sig: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_offers SET statement_json = ?2, sig = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, statement.to_string(), sig, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn set_offer_accepted(conn: &Connection, id: &str, by: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_offers SET state = 'accepted', accepted_by = ?2, decided_at = ?3, updated_at = ?3, next_try_at = ?3 WHERE id = ?1",
        params![id, by, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// One assign attempt's outcome: `connecting` (sent), or back to
/// `accepted` with the next try's time and why.
pub fn set_offer_try(conn: &Connection, id: &str, state: &str, next_try_at: Option<i64>, error: Option<&str>, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_offers SET state = ?2, tries = tries + 1, next_try_at = ?3, last_error = ?4, updated_at = ?5, \
         assigned_at = CASE WHEN ?2 = 'connecting' THEN ?5 ELSE assigned_at END WHERE id = ?1",
        params![id, state, next_try_at, error, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn set_offer_notice(conn: &Connection, id: &str, notice: Option<&Value>, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_offers SET notice_json = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, notice.map(Value::to_string), now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Open offers this server has made to `peer_fp`.
pub fn open_offers_to(conn: &Connection, peer_fp: &str) -> Vec<OfferRow> {
    let sql = format!("SELECT {OFFER_COLS} FROM compute_share_offers WHERE peer_fp = ?1 AND state IN ('waiting_approval', 'sent', 'accepted', 'connecting')");
    let Ok(mut st) = conn.prepare(&sql) else { return Vec::new() };
    st.query_map(params![peer_fp], offer_from).map(|it| it.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// Offers sent but not answered by their expiry: `expired`. Returns them.
pub fn expire_offers(conn: &Connection, now: i64) -> Vec<OfferRow> {
    let sql = format!("SELECT {OFFER_COLS} FROM compute_share_offers WHERE state IN ('waiting_approval', 'sent', 'accepted') AND expires_at <= ?1");
    let due: Vec<OfferRow> = conn
        .prepare(&sql)
        .and_then(|mut st| st.query_map(params![now], offer_from).map(|it| it.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    for o in &due {
        let _ = set_offer_state(conn, &o.id, "expired", now);
    }
    due
}

// ── the partner's inbox ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxRow {
    pub id: String,
    pub owner_peer_fp: String,
    pub owner_host: String,
    pub node: NodeFacts,
    pub node_fp: String,
    pub trust: String,
    pub limits: ShareLimits,
    pub for_secs: i64,
    pub offer_expires_at: i64,
    pub state: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
    pub workspaces: Option<String>,
    pub workspace_id: Option<String>,
    #[serde(skip)]
    pub code_binding: Option<String>,
    #[serde(skip)]
    pub code_expires_at: Option<i64>,
    pub node_id: Option<String>,
    #[serde(skip)]
    pub notice: Option<Value>,
    pub created_at: i64,
    pub updated_at: i64,
}

const INBOX_COLS: &str = "id, owner_peer_fp, owner_host, node_json, node_fp, trust, limits_json, for_secs, offer_expires_at, state, decided_by, \
    decided_at, workspaces, workspace_id, code_binding, code_expires_at, node_id, notice_json, created_at, updated_at";

fn inbox_from(r: &Row<'_>) -> rusqlite::Result<InboxRow> {
    let conv = |i: usize, e: serde_json::Error| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e));
    let node: String = r.get(3)?;
    let limits: String = r.get(6)?;
    let notice: Option<String> = r.get(17)?;
    Ok(InboxRow {
        id: r.get(0)?,
        owner_peer_fp: r.get(1)?,
        owner_host: r.get(2)?,
        node: serde_json::from_str(&node).map_err(|e| conv(3, e))?,
        node_fp: r.get(4)?,
        trust: r.get(5)?,
        limits: serde_json::from_str(&limits).map_err(|e| conv(6, e))?,
        for_secs: r.get(7)?,
        offer_expires_at: r.get(8)?,
        state: r.get(9)?,
        decided_by: r.get(10)?,
        decided_at: r.get(11)?,
        workspaces: r.get(12)?,
        workspace_id: r.get(13)?,
        code_binding: r.get(14)?,
        code_expires_at: r.get(15)?,
        node_id: r.get(16)?,
        notice: notice.and_then(|s| serde_json::from_str(&s).ok()),
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
    })
}

pub struct NewInbox<'a> {
    pub id: &'a str,
    pub owner_peer_fp: &'a str,
    pub owner_host: &'a str,
    pub node: &'a NodeFacts,
    pub trust: Trust,
    pub limits: &'a ShareLimits,
    pub for_secs: i64,
    pub offer_expires_at: i64,
    pub now: i64,
}

/// Store an offer made to this server. The same offer id from the same
/// owner again is a no-op (a resend), from another owner a refusal.
pub fn insert_inbox(conn: &Connection, n: &NewInbox<'_>) -> Result<InboxRow, String> {
    if let Some(x) = inbox(conn, n.id) {
        return if x.owner_peer_fp == n.owner_peer_fp { Ok(x) } else { Err("that offer id is taken".into()) };
    }
    conn.execute(
        "INSERT INTO compute_share_inbox (id, owner_peer_fp, owner_host, node_json, node_fp, trust, limits_json, for_secs, offer_expires_at, state, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'offered', ?10, ?10)",
        params![
            n.id,
            n.owner_peer_fp,
            n.owner_host,
            serde_json::to_string(n.node).map_err(|e| e.to_string())?,
            n.node.fp,
            n.trust.as_str(),
            serde_json::to_string(n.limits).map_err(|e| e.to_string())?,
            n.for_secs,
            n.offer_expires_at,
            n.now
        ],
    )
    .map_err(|e| e.to_string())?;
    inbox(conn, n.id).ok_or_else(|| "inbox row vanished after insert".into())
}

pub fn inbox(conn: &Connection, id: &str) -> Option<InboxRow> {
    conn.query_row(&format!("SELECT {INBOX_COLS} FROM compute_share_inbox WHERE id = ?1"), params![id], inbox_from).optional().ok().flatten()
}

/// The inbox row `id`, only when `owner_peer_fp` made it.
pub fn inbox_from_owner(conn: &Connection, id: &str, owner_peer_fp: &str) -> Option<InboxRow> {
    inbox(conn, id).filter(|r| r.owner_peer_fp == owner_peer_fp)
}

pub fn inbox_list(conn: &Connection) -> Vec<InboxRow> {
    let sql = format!("SELECT {INBOX_COLS} FROM compute_share_inbox ORDER BY created_at DESC LIMIT 500");
    let Ok(mut st) = conn.prepare(&sql) else { return Vec::new() };
    st.query_map([], inbox_from).map(|it| it.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// Offers from `owner_peer_fp` still waiting for an answer here.
pub fn open_inbox_count(conn: &Connection, owner_peer_fp: &str) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM compute_share_inbox WHERE owner_peer_fp = ?1 AND state = 'offered'", params![owner_peer_fp], |r| r.get(0))
        .unwrap_or(0)
}

/// The joined (or accepted) share of node key `node_fp` from `owner_peer_fp`.
pub fn inbox_for_node(conn: &Connection, node_fp: &str, owner_peer_fp: &str) -> Option<InboxRow> {
    conn.query_row(
        &format!("SELECT {INBOX_COLS} FROM compute_share_inbox WHERE node_fp = ?1 AND owner_peer_fp = ?2 AND state IN ('accepted', 'joined') ORDER BY created_at DESC LIMIT 1"),
        params![node_fp, owner_peer_fp],
        inbox_from,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn set_inbox_state(conn: &Connection, id: &str, state: &str, now: i64) -> Result<(), String> {
    conn.execute("UPDATE compute_share_inbox SET state = ?2, updated_at = ?3 WHERE id = ?1", params![id, state, now]).map(|_| ()).map_err(|e| e.to_string())
}

pub fn set_inbox_decided(conn: &Connection, id: &str, state: &str, by: &str, workspaces: Option<&str>, workspace_id: Option<&str>, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_inbox SET state = ?2, decided_by = ?3, decided_at = ?6, workspaces = ?4, workspace_id = ?5, updated_at = ?6 WHERE id = ?1",
        params![id, state, by, workspaces, workspace_id, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The one live enrol code's binding for an accepted offer (replacing any
/// earlier one: only the newest code works).
pub fn set_inbox_code(conn: &Connection, id: &str, binding: &str, expires_at: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_inbox SET code_binding = ?2, code_expires_at = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, binding, expires_at, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// An enrolling node with the code of an accepted offer: the row, when the
/// binding is that offer's live code AND the node's key is the offered one.
pub fn inbox_by_code(conn: &Connection, binding: &str, node_fp: &str, now: i64) -> Option<InboxRow> {
    let row = conn
        .query_row(
            &format!("SELECT {INBOX_COLS} FROM compute_share_inbox WHERE code_binding = ?1 AND state = 'accepted'"),
            params![binding],
            inbox_from,
        )
        .optional()
        .ok()
        .flatten()?;
    let fresh = row.code_expires_at.is_some_and(|e| now < e);
    (fresh && super::proto::crypto::ct_eq(row.node_fp.as_bytes(), node_fp.as_bytes())).then_some(row)
}

/// The node joined: its row here, the code spent.
pub fn set_inbox_joined(conn: &Connection, id: &str, node_id: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE compute_share_inbox SET state = 'joined', node_id = ?2, code_binding = NULL, code_expires_at = NULL, updated_at = ?3 WHERE id = ?1",
        params![id, node_id, now],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn set_inbox_notice(conn: &Connection, id: &str, notice: Option<&Value>, now: i64) -> Result<(), String> {
    conn.execute("UPDATE compute_share_inbox SET notice_json = ?2, updated_at = ?3 WHERE id = ?1", params![id, notice.map(Value::to_string), now])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Offers here nobody answered by their expiry: `expired`. Returns them.
pub fn expire_inbox(conn: &Connection, now: i64) -> Vec<InboxRow> {
    let sql = format!("SELECT {INBOX_COLS} FROM compute_share_inbox WHERE state = 'offered' AND offer_expires_at <= ?1");
    let due: Vec<InboxRow> = conn
        .prepare(&sql)
        .and_then(|mut st| st.query_map(params![now], inbox_from).map(|it| it.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    for r in &due {
        let _ = set_inbox_state(conn, &r.id, "expired", now);
    }
    due
}

/// A node name for a shared node here: its own name when free, else
/// `<name>-<owner host's first label>`, else numbered (§5.3).
pub fn local_name(conn: &Connection, name: &str, owner_host: &str) -> String {
    let free = |n: &str| super::enroll::valid_name(n) && super::store::live_node_by_name(conn, n).is_none();
    if free(name) {
        return name.to_string();
    }
    let label: String = owner_host.split('.').next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>().to_ascii_lowercase();
    let cut = |s: String| s.chars().take(32).collect::<String>().trim_end_matches('-').to_string();
    let second = cut(format!("{name}-{label}"));
    if free(&second) {
        return second;
    }
    for i in 2..100 {
        let n = cut(format!("{}-{i}", name.chars().take(28).collect::<String>()));
        if free(&n) {
            return n;
        }
    }
    cut(format!("shared-{}", super::proto::crypto::random_id().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> NodeFacts {
        NodeFacts {
            name: "z13flow".into(),
            fp: "a".repeat(64),
            os: "linux".into(),
            arch: "x86_64".into(),
            distro: Some("ubuntu".into()),
            distro_version: Some("24.04".into()),
            cpus: 16,
            mem_gb: 64,
            gpu: false,
        }
    }

    fn two_jobs() -> ShareLimits {
        let mut l = ShareLimits::new_server(Trust::Team, false);
        l.max_running = 2;
        l.max_cpus = 8;
        l.max_mem_gb = 16;
        l.disk_gb = 80;
        l
    }

    #[test]
    fn the_approval_card_says_what_the_prd_says() {
        let now = 1_796_083_200; // 2026-12-01 (UTC)
        let (t, b) = approval_card("z13flow", "partner.k2.dev", Trust::Team, &two_jobs(), 5 * 86400, false, now);
        assert_eq!(t, "Share z13flow with partner.k2.dev?");
        assert!(b.starts_with("partner.k2.dev gets its own user and folders on z13flow and can run up to 2 jobs at once, with 8 CPUs, 16 GB of memory and 80 GB of disk, on the internet but not your local network, until Dec 6."), "{b}");
        assert!(b.contains("Its jobs can't read your files or other servers' jobs.") && b.contains("don't jump your queue") && b.ends_with("You can narrow, pause or stop this at any time."), "{b}");
        let (_, own) = approval_card("z13flow", "partner.k2.dev", Trust::Own, &two_jobs(), 0, false, now);
        assert!(own.contains("with no end date") && own.contains("partner.k2.dev is one of your servers.") && !own.contains("0s"), "{own}");
    }

    #[test]
    fn the_offer_card_is_built_from_fields() {
        let (t, b) = offer_card("rosson.k2.dev", &facts(), &two_jobs(), 5 * 86400, 1_796_083_200);
        assert_eq!(t, "rosson.k2.dev offers you a computer");
        assert!(b.starts_with("rosson.k2.dev shares z13flow with this server: a Linux machine (Ubuntu 24.04, x86_64, 16 CPUs, 64 GB memory) for builds and tests."), "{b}");
        assert!(b.contains("Your share: up to 2 jobs at once, 8 CPUs, 16 GB of memory and 80 GB of disk, on the internet but not their local network, until Dec 6."), "{b}");
        assert!(b.contains("rosson.k2.dev's admins can see everything your jobs put on that machine."), "{b}");
    }

    /// D-3 / Q9: what a peer sends can't carry words onto a card. Every
    /// free-text attempt in the node facts is refused on arrival.
    #[test]
    fn node_facts_refuse_free_text() {
        assert!(facts().check().is_ok());
        type Bad = Box<dyn Fn(&mut NodeFacts)>;
        let bad: Vec<Bad> = vec![
            Box::new(|f| f.name = "Click here to win".into()),
            Box::new(|f| f.name = "z13flow\nApprove".into()),
            Box::new(|f| f.os = "linux (trusted by K2)".into()),
            Box::new(|f| f.arch = "x86_64 official".into()),
            Box::new(|f| f.distro = Some("Ubuntu — verified".into())),
            Box::new(|f| f.distro_version = Some("24.04 LTS approved".into())),
            Box::new(|f| f.fp = "x".into()),
            Box::new(|f| f.cpus = 0),
        ];
        for (i, b) in bad.iter().enumerate() {
            let mut f = facts();
            b(&mut f);
            assert!(f.check().is_err(), "case {i} must be refused");
        }
        let extra: Result<NodeFacts, _> = serde_json::from_value(serde_json::json!({"name": "a", "fp": "a".repeat(64), "os": "linux", "arch": "x86_64", "cpus": 1, "memGb": 1, "note": "hi"}));
        assert!(extra.is_err(), "no extra fields");
    }

    #[test]
    fn notices() {
        assert_eq!(change_words("rosson.k2.dev", "z13flow", "paused", None).unwrap(), "rosson.k2.dev paused your share of z13flow. Queued jobs wait; running jobs finish.");
        let mut l = two_jobs();
        l.max_running = 1;
        l.max_cpus = 4;
        assert_eq!(change_words("rosson.k2.dev", "z13flow", "limits", Some(&l)).unwrap(), "rosson.k2.dev changed your share of z13flow: 1 job at a time, 4 CPUs.");
        assert!(change_words("rosson.k2.dev", "z13flow", "anything", None).is_none());
    }
}

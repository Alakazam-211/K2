//! Compute join links (prd-compute-join-links-v1, migration 0353): one
//! reusable link many machines join with, each with one pasted line, all
//! approved on one card.
//!
//! - **The code** is an ordinary enroll string (`XXXXX-XXXXX.<fp16>`), so
//!   every shipped k2-node takes it and pins this server's key as it does
//!   for a one-time code. The node sends only `pairing::code_binding`.
//! - **Keyed at rest** ([`at_rest`]): the table holds neither the code
//!   nor the binding (the binding is what the enroll socket takes, so
//!   storing it would be storing the credential), only an HMAC-SHA256 of
//!   the binding under [`pepper`], a key derived from the controller key
//!   (`tunnel-key.pem`, 0600), never kept in k2.db: a copy of the database
//!   alone can't be searched for the code (Steward S1). The code is shown
//!   once.
//! - **Limited**: a use count, an expiry, revoke. One use is taken
//!   atomically per machine that joins ([`take_use`]); a join that can't
//!   finish gives it back ([`give_back`]).
//! - **Throttled**: wrong codes are counted per source ([`note_miss`]: the
//!   address the K2 edge or the socket itself reports, never a forwarded
//!   header); past [`THROTTLE_MAX_MISSES`] in [`THROTTLE_WINDOW_SECS`] that
//!   source's joins are refused until its window drains, and past
//!   [`THROTTLE_GLOBAL_MAX_MISSES`] from everyone, every join is (Steward
//!   S2: one noisy source no longer turns everyone away).
//! - **Facts**: the join script sends what the machine says about itself
//!   as `join.*` labels; [`split_facts`] moves them out of the node's
//!   labels into the use row, so they never become placement labels.
//!
//! The daemon owns the routes and the enroll socket
//! (`compute_join_links`, `compute_ws::serve_enroll`).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use super::proto::{crypto, pairing};

/// Domain of [`at_rest`].
pub const AT_REST_DOMAIN: &str = "k2-compute-join-link-at-rest-v2";
/// Domain of [`pepper`]'s derivation from the controller key.
pub const PEPPER_DOMAIN: &str = "k2-compute-join-link-pepper-v1";
/// Uses when the owner names none.
pub const DEFAULT_USES: u32 = 10;
pub const MAX_USES: u32 = 100;
/// Expiry when the owner names none: 7 days.
pub const DEFAULT_TTL_SECS: i64 = 7 * 86_400;
pub const MIN_TTL_SECS: i64 = 600;
pub const MAX_TTL_SECS: i64 = 30 * 86_400;
/// Live links (not revoked, not expired, uses left) at once.
pub const MAX_LIVE_LINKS: usize = 20;
/// Machines that joined by a link and wait for approval, at once.
pub const MAX_PENDING_BY_LINK: usize = 50;
pub const LABEL_MAX: usize = 64;
/// Labels the join script sends (what the machine says about itself).
pub const FACT_PREFIX: &str = "join.";
/// At most this many facts from one machine.
pub const FACTS_MAX: usize = 16;
/// The throttle on wrong codes (links and one-time codes together): per
/// source, and a higher ceiling for the whole server.
pub const THROTTLE_WINDOW_SECS: i64 = 600;
pub const THROTTLE_MAX_MISSES: usize = 60;
pub const THROTTLE_GLOBAL_MAX_MISSES: usize = 600;
/// Sources the throttle remembers at once (the oldest go first).
const THROTTLE_MAX_SOURCES: usize = 4096;
/// `enrolled_by` of a node that joined by a link: `link:<id>`.
pub const ENROLLED_BY_PREFIX: &str = "link:";

/// The setup's home question, answered on the link (`curl … | sudo sh`
/// has no terminal to ask on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Home {
    /// `k2-node setup --private-home` (chmod 700 the human's home).
    Private,
    /// `k2-node setup --no-private-home`.
    Leave,
}

impl Home {
    pub fn as_str(self) -> &'static str {
        match self {
            Home::Private => "private",
            Home::Leave => "leave",
        }
    }
    pub fn parse(s: &str) -> Option<Home> {
        match s.trim() {
            "private" => Some(Home::Private),
            "leave" => Some(Home::Leave),
            _ => None,
        }
    }
    /// The `k2-node setup` flag.
    pub fn setup_flag(self) -> &'static str {
        match self {
            Home::Private => "--private-home",
            Home::Leave => "--no-private-home",
        }
    }
}

/// What the owner asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLink {
    pub uses: u32,
    pub ttl_secs: i64,
    pub label: Option<String>,
    /// `linux` | `macos`, or any.
    pub os: Option<String>,
    pub pre_approve: bool,
    pub home: Home,
    /// With `pre_approve`: at most this many machines become active at
    /// once; the rest join and wait (the owner's open question, 12-03: built
    /// as an option, off by default). `None` = every use.
    pub auto_approve_max: Option<u32>,
}

impl Default for NewLink {
    fn default() -> Self {
        NewLink {
            uses: DEFAULT_USES,
            ttl_secs: DEFAULT_TTL_SECS,
            label: None,
            os: None,
            pre_approve: false,
            home: Home::Private,
            auto_approve_max: None,
        }
    }
}

/// A link's row (never its code).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRow {
    pub id: String,
    pub label: Option<String>,
    pub os: Option<String>,
    pub uses: u32,
    pub used: u32,
    pub pre_approve: bool,
    pub home: String,
    /// The cap on a pre-approved link, and how many it approved so far.
    pub auto_approve_max: Option<u32>,
    pub auto_approved: u32,
    pub created_by: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub revoked_by: Option<String>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Live,
    UsedUp,
    Expired,
    Revoked,
}

impl LinkState {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkState::Live => "live",
            LinkState::UsedUp => "used_up",
            LinkState::Expired => "expired",
            LinkState::Revoked => "revoked",
        }
    }
}

impl LinkRow {
    /// Revoked first, then expired, then used up.
    pub fn state(&self, now: i64) -> LinkState {
        if self.revoked_at.is_some() {
            LinkState::Revoked
        } else if self.expires_at <= now {
            LinkState::Expired
        } else if self.used >= self.uses {
            LinkState::UsedUp
        } else {
            LinkState::Live
        }
    }
    pub fn uses_left(&self) -> u32 {
        self.uses.saturating_sub(self.used)
    }
    /// When it stopped taking machines (revoked, expired, or its last use
    /// at `last_use`), or `None` while live.
    pub fn ended_at(&self, now: i64, last_use: Option<i64>) -> Option<i64> {
        match self.state(now) {
            LinkState::Live => None,
            LinkState::Revoked => self.revoked_at,
            LinkState::Expired => Some(self.expires_at),
            LinkState::UsedUp => Some(last_use.unwrap_or(self.created_at)),
        }
    }
    /// The row for a list or a response, with its state.
    pub fn view(&self, now: i64) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["state"] = serde_json::json!(self.state(now).as_str());
        v["usesLeft"] = serde_json::json!(self.uses_left());
        v
    }
}

/// Why a join with a link that matched was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinRefusal {
    UsedUp { uses: u32 },
    Expired { at: i64 },
    Revoked,
}

impl JoinRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            JoinRefusal::UsedUp { .. } => "join_link_used_up",
            JoinRefusal::Expired { .. } => "join_link_expired",
            JoinRefusal::Revoked => "join_link_revoked",
        }
    }
    pub fn message(&self) -> String {
        match self {
            JoinRefusal::UsedUp { uses } => format!(
                "this join link has been used {uses} time{}, its limit; ask the owner for a new link",
                if *uses == 1 { "" } else { "s" }
            ),
            JoinRefusal::Expired { at } => format!("this join link expired on {}; ask the owner for a new link", fmt_day(*at)),
            JoinRefusal::Revoked => "this join link was turned off by the owner; ask for a new link".into(),
        }
    }
}

/// `2026-12-10 14:00 UTC`.
pub fn fmt_day(at: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(at, 0)
        .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| at.to_string())
}

/// What the table keeps for a code: HMAC-SHA256 under `pepper` of its
/// binding (domain-separated), never the code or the binding.
pub fn at_rest(pepper: &[u8], binding: &str) -> String {
    use aws_lc_rs::hmac;
    let b = binding.trim().to_ascii_lowercase();
    let key = hmac::Key::new(hmac::HMAC_SHA256, pepper);
    crypto::hex(hmac::sign(&key, &crypto::signed_bytes(AT_REST_DOMAIN, &[b.as_bytes()])).as_ref())
}

/// The key [`at_rest`] is keyed with: derived from this server's controller
/// key (`tunnel-key.pem`, 0600, beside k2.db but never in it), so a copy of
/// the database alone can't test guesses. Made with the key when there is
/// none yet (as making a link does anyway). A new controller key ends every
/// link (their codes pin the old key too).
pub fn pepper() -> Result<Vec<u8>, String> {
    let kp = crate::tunnel::tls::load_or_generate_keypair()?;
    Ok(crypto::sha256(&crypto::signed_bytes(PEPPER_DOMAIN, &[&kp.serialize_der()])).to_vec())
}

/// `30m`, `24h`, `7d`, `2w`, or plain seconds.
pub fn parse_ttl(s: &str) -> Result<i64, String> {
    let t = s.trim().to_ascii_lowercase();
    let (num, mult) = match t.chars().last() {
        Some('m') => (&t[..t.len() - 1], 60),
        Some('h') => (&t[..t.len() - 1], 3_600),
        Some('d') => (&t[..t.len() - 1], 86_400),
        Some('w') => (&t[..t.len() - 1], 7 * 86_400),
        Some(c) if c.is_ascii_digit() => (t.as_str(), 1),
        _ => return Err(format!("--expires {s:?}: say how long, e.g. 30m, 24h or 7d")),
    };
    let n: i64 = num.parse().map_err(|_| format!("--expires {s:?}: say how long, e.g. 30m, 24h or 7d"))?;
    n.checked_mul(mult).ok_or_else(|| format!("--expires {s:?} is too long"))
}

/// Check what the owner asked for.
pub fn validate(n: &NewLink) -> Result<(), String> {
    if n.uses == 0 || n.uses > MAX_USES {
        return Err(format!("uses is 1 to {MAX_USES}"));
    }
    if n.ttl_secs < MIN_TTL_SECS || n.ttl_secs > MAX_TTL_SECS {
        return Err("a join link lasts from 10 minutes to 30 days (--expires 10m … 30d)".into());
    }
    if let Some(l) = &n.label {
        if l.chars().count() > LABEL_MAX || l.chars().any(|c| c.is_control()) {
            return Err(format!("the label is at most {LABEL_MAX} printable characters"));
        }
    }
    if let Some(os) = &n.os {
        if os != "linux" && os != "macos" {
            return Err("os is linux or macos (or leave it out for any)".into());
        }
    }
    if let Some(m) = n.auto_approve_max {
        if !n.pre_approve {
            return Err("a cap on automatic approval needs automatic approval (--pre-approve)".into());
        }
        if m == 0 || m > n.uses {
            return Err(format!("the cap on automatic approval is 1 to the link's uses ({})", n.uses));
        }
    }
    Ok(())
}

/// A pre-approved link's join: may this machine become active at once?
/// Counts it when yes. A link with no cap always says yes; at the cap the
/// machine joins and waits for the owner.
pub fn take_auto_approve(conn: &Connection, id: &str) -> bool {
    conn.execute(
        "UPDATE compute_join_links SET auto_approved = auto_approved + 1 \
         WHERE id = ?1 AND pre_approve = 1 AND (auto_approve_max IS NULL OR auto_approved < auto_approve_max)",
        params![id],
    )
    .map(|n| n == 1)
    .unwrap_or(false)
}

const COLS: &str =
    "id, label, os, uses, used, pre_approve, home, created_by, created_at, expires_at, revoked_by, revoked_at, auto_approve_max, auto_approved";

fn from_row(r: &Row<'_>) -> rusqlite::Result<LinkRow> {
    Ok(LinkRow {
        id: r.get(0)?,
        label: r.get(1)?,
        os: r.get(2)?,
        uses: r.get::<_, i64>(3)?.max(0) as u32,
        used: r.get::<_, i64>(4)?.max(0) as u32,
        pre_approve: r.get::<_, i64>(5)? != 0,
        home: r.get(6)?,
        created_by: r.get(7)?,
        created_at: r.get(8)?,
        expires_at: r.get(9)?,
        revoked_by: r.get(10)?,
        revoked_at: r.get(11)?,
        auto_approve_max: r.get::<_, Option<i64>>(12)?.map(|m| m.max(0) as u32),
        auto_approved: r.get::<_, i64>(13)?.max(0) as u32,
    })
}

pub fn get(conn: &Connection, id: &str) -> Option<LinkRow> {
    conn.query_row(&format!("SELECT {COLS} FROM compute_join_links WHERE id = ?1"), params![id.trim()], from_row)
        .optional()
        .ok()
        .flatten()
}

/// Every link, newest first.
pub fn list(conn: &Connection) -> Vec<LinkRow> {
    let Ok(mut stmt) = conn.prepare(&format!("SELECT {COLS} FROM compute_join_links ORDER BY created_at DESC, id")) else {
        return Vec::new();
    };
    stmt.query_map([], from_row).map(|rows| rows.filter_map(Result::ok).collect()).unwrap_or_default()
}

pub fn live_count(conn: &Connection, now: i64) -> usize {
    list(conn).iter().filter(|l| l.state(now) == LinkState::Live).count()
}

/// Make a link. Returns the display code (`XXXXX-XXXXX`, shown once; the
/// caller adds the controller pin) and the row.
pub fn create(conn: &Connection, pepper: &[u8], n: &NewLink, by: &str, now: i64) -> Result<(String, LinkRow), String> {
    validate(n)?;
    if live_count(conn, now) >= MAX_LIVE_LINKS {
        return Err(format!("{MAX_LIVE_LINKS} join links are live already; revoke one first"));
    }
    let code = pairing::new_code()?;
    let normalized = pairing::normalize_code(&code).ok_or("minted code didn't normalize")?;
    let id = format!("jl-{}", &crypto::hex(&crypto::random_bytes(6)?));
    conn.execute(
        "INSERT INTO compute_join_links (id, at_rest, label, os, uses, used, pre_approve, home, created_by, created_at, expires_at, auto_approve_max) \
         VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id,
            at_rest(pepper, &pairing::code_binding(&normalized)),
            n.label.as_deref().map(str::trim).filter(|l| !l.is_empty()),
            n.os,
            n.uses as i64,
            n.pre_approve as i64,
            n.home.as_str(),
            by,
            now,
            now + n.ttl_secs,
            n.auto_approve_max.map(i64::from)
        ],
    )
    .map_err(|e| e.to_string())?;
    let row = get(conn, &id).ok_or("link vanished after insert")?;
    Ok((code, row))
}

/// Turn a link off. Already revoked → error.
pub fn revoke(conn: &Connection, id: &str, by: &str, now: i64) -> Result<LinkRow, String> {
    let n = conn
        .execute(
            "UPDATE compute_join_links SET revoked_by = ?2, revoked_at = ?3 WHERE id = ?1 AND revoked_at IS NULL",
            params![id.trim(), by, now],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return match get(conn, id) {
            Some(_) => Err(format!("join link {} is already revoked", id.trim())),
            None => Err(format!("no join link {}", id.trim())),
        };
    }
    get(conn, id).ok_or_else(|| "link vanished".into())
}

/// The link whose code has this binding, if any.
pub fn lookup(conn: &Connection, pepper: &[u8], binding: &str) -> Option<LinkRow> {
    let h = at_rest(pepper, binding);
    let (id, stored): (String, String) = conn
        .query_row("SELECT id, at_rest FROM compute_join_links WHERE at_rest = ?1", params![h], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .ok()
        .flatten()?;
    // The index found it; check once more in constant time.
    if !crypto::ct_eq(stored.as_bytes(), h.as_bytes()) {
        return None;
    }
    get(conn, &id)
}

/// Take one use of the link this binding names. `None`: no link has
/// this code (the caller tries the one-time code book). `Some(Err)`: the
/// link matched but is used up, expired or revoked.
pub fn take_use(conn: &Connection, pepper: &[u8], binding: &str, now: i64) -> Option<Result<LinkRow, JoinRefusal>> {
    let link = lookup(conn, pepper, binding)?;
    let n = conn
        .execute(
            "UPDATE compute_join_links SET used = used + 1 \
             WHERE id = ?1 AND revoked_at IS NULL AND expires_at > ?2 AND used < uses",
            params![link.id, now],
        )
        .unwrap_or(0);
    if n == 1 {
        return Some(get(conn, &link.id).ok_or(JoinRefusal::Revoked));
    }
    let now_row = get(conn, &link.id).unwrap_or(link);
    Some(Err(match now_row.state(now) {
        LinkState::Revoked => JoinRefusal::Revoked,
        LinkState::Expired => JoinRefusal::Expired { at: now_row.expires_at },
        // UsedUp, or Live after a racing give-back: report the limit.
        LinkState::UsedUp | LinkState::Live => JoinRefusal::UsedUp { uses: now_row.uses },
    }))
}

/// Give back a use a join couldn't finish with (never below zero).
pub fn give_back(conn: &Connection, id: &str) {
    let _ = conn.execute("UPDATE compute_join_links SET used = used - 1 WHERE id = ?1 AND used > 0", params![id]);
}

/// The link id a node joined by (`enrolled_by = link:<id>`).
pub fn link_of(enrolled_by: Option<&str>) -> Option<&str> {
    enrolled_by.and_then(|b| b.strip_prefix(ENROLLED_BY_PREFIX)).filter(|id| !id.is_empty())
}

/// Machines that joined by a link and still wait for approval.
pub fn pending_by_link_count(conn: &Connection) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM compute_nodes WHERE state = 'pending' AND enrolled_by LIKE 'link:%'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n.max(0) as usize)
    .unwrap_or(0)
}

// ── uses ─────────────────────────────────────────────────────────────

/// One machine that joined by a link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UseRow {
    pub link_id: String,
    pub node_id: String,
    pub name: String,
    /// What the machine said about itself (`join.` stripped). Unverified.
    pub facts: BTreeMap<String, String>,
    /// `relay` | `lan` | `loopback`, as the server saw it.
    pub route: String,
    pub node_version: Option<String>,
    pub joined_at: i64,
    pub decision: Option<String>,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
}

#[allow(clippy::too_many_arguments)]
pub fn record_use(
    conn: &Connection,
    link_id: &str,
    node_id: &str,
    name: &str,
    facts: &BTreeMap<String, String>,
    route: &str,
    node_version: &str,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO compute_join_uses (link_id, node_id, name, facts_json, route, node_version, joined_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![link_id, node_id, name, serde_json::to_string(facts).map_err(|e| e.to_string())?, route, node_version, now],
    )
    .map_err(|e| e.to_string())
    .map(|_| ())
}

const USE_COLS: &str = "link_id, node_id, name, facts_json, route, node_version, joined_at, decision, decided_by, decided_at";

fn use_from_row(r: &Row<'_>) -> rusqlite::Result<UseRow> {
    let facts: String = r.get(3)?;
    Ok(UseRow {
        link_id: r.get(0)?,
        node_id: r.get(1)?,
        name: r.get(2)?,
        facts: serde_json::from_str(&facts).unwrap_or_default(),
        route: r.get(4)?,
        node_version: r.get(5)?,
        joined_at: r.get(6)?,
        decision: r.get(7)?,
        decided_by: r.get(8)?,
        decided_at: r.get(9)?,
    })
}

pub fn use_for_node(conn: &Connection, node_id: &str) -> Option<UseRow> {
    conn.query_row(
        &format!("SELECT {USE_COLS} FROM compute_join_uses WHERE node_id = ?1 ORDER BY id DESC LIMIT 1"),
        params![node_id],
        use_from_row,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn uses_of_link(conn: &Connection, link_id: &str) -> Vec<UseRow> {
    let Ok(mut stmt) = conn.prepare(&format!("SELECT {USE_COLS} FROM compute_join_uses WHERE link_id = ?1 ORDER BY id")) else {
        return Vec::new();
    };
    stmt.query_map(params![link_id], use_from_row).map(|rows| rows.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// `approved` | `rejected`, once.
pub fn decide_use(conn: &Connection, node_id: &str, decision: &str, by: &str, now: i64) {
    let _ = conn.execute(
        "UPDATE compute_join_uses SET decision = ?2, decided_by = ?3, decided_at = ?4 WHERE node_id = ?1 AND decision IS NULL",
        params![node_id, decision, by, now],
    );
}

// ── facts and names ──────────────────────────────────────────────────

pub fn is_fact_label(key: &str) -> bool {
    key.starts_with(FACT_PREFIX)
}

/// Split a node's labels into the ones it keeps and the join facts
/// (`join.` stripped from their keys).
pub fn split_facts(labels: &BTreeMap<String, String>) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut keep = BTreeMap::new();
    let mut facts = BTreeMap::new();
    for (k, v) in labels {
        match k.strip_prefix(FACT_PREFIX) {
            // Bounded like node labels: a machine's own words, never a way
            // to fill the table (at most FACTS_MAX, key 32 of a-z 0-9 _ . -,
            // value 64 with no control characters).
            Some(f) if !f.is_empty() => {
                if facts.len() < FACTS_MAX && f.len() <= 32 && f.chars().all(fact_key_char) {
                    facts.insert(f.to_string(), v.chars().filter(|c| !c.is_control()).take(64).collect());
                }
            }
            Some(_) => {}
            None => {
                keep.insert(k.clone(), v.clone());
            }
        }
    }
    (keep, facts)
}

/// A fact key's characters: `a-z 0-9 _ . -` (never a control character).
fn fact_key_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-')
}

/// What a machine asked to be called, as kept beside its facts: at most
/// 64 characters, no control characters.
pub fn asked_name(proposed: &str) -> String {
    proposed.chars().filter(|c| !c.is_control()).take(64).collect()
}

/// A node name from what the machine proposed (its hostname, or what
/// `join.sh` / k2-node made of it): [`names::from_hostname`] (the domain
/// part dropped as `hostname -s` does; lowercase; `_ space` to `-`; the
/// rest dropped; at most 32), `node-<fp8>` when
/// nothing is left. A taken name gets a short suffix, `-2`, `-3`…, the
/// base cut so the whole stays within 32 (`None` after 99).
///
/// [`names::from_hostname`]: k2_node_proto::names::from_hostname
pub fn pick_name(proposed: &str, node_fp: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    use k2_node_proto::names;
    let base = names::from_hostname(proposed);
    let base = if base.is_empty() { format!("node-{}", node_fp.get(..8).unwrap_or("x")) } else { base };
    if !taken(&base) && super::enroll::valid_name(&base) {
        return Some(base);
    }
    (2..=99)
        .map(|i| {
            let suffix = format!("-{i}");
            format!("{}{suffix}", names::fit(&base, names::NAME_MAX - suffix.len()))
        })
        .find(|n| super::enroll::valid_name(n) && !taken(n))
}

// ── the throttle ─────────────────────────────────────────────────────

/// Wrong codes in the last [`THROTTLE_WINDOW_SECS`]: per source, and all
/// of them.
#[derive(Debug, Default)]
pub struct Throttle {
    by_source: std::collections::HashMap<String, VecDeque<i64>>,
    all: VecDeque<i64>,
}

fn sweep_q(q: &mut VecDeque<i64>, now: i64) {
    while q.front().is_some_and(|t| *t <= now - THROTTLE_WINDOW_SECS) {
        q.pop_front();
    }
}

/// When enough of `q`'s misses age out to go under `max` again.
fn until_q(q: &VecDeque<i64>, max: usize) -> Option<i64> {
    if q.len() < max {
        return None;
    }
    let k = q.len() + 1 - max;
    q.get(k - 1).map(|t| t + THROTTLE_WINDOW_SECS)
}

impl Throttle {
    fn sweep(&mut self, now: i64) {
        sweep_q(&mut self.all, now);
        self.by_source.retain(|_, q| {
            sweep_q(q, now);
            !q.is_empty()
        });
    }
    pub fn note_miss(&mut self, source: &str, now: i64) {
        self.sweep(now);
        if !self.by_source.contains_key(source) && self.by_source.len() >= THROTTLE_MAX_SOURCES {
            // The source whose last miss is oldest goes.
            if let Some(old) = self.by_source.iter().min_by_key(|(_, q)| q.back().copied().unwrap_or(0)).map(|(k, _)| k.clone()) {
                self.by_source.remove(&old);
            }
        }
        self.by_source.entry(source.to_string()).or_default().push_back(now);
        self.all.push_back(now);
    }
    /// Too many wrong codes from `source`, or from everyone.
    pub fn throttled(&mut self, source: &str, now: i64) -> bool {
        self.sweep(now);
        self.all.len() >= THROTTLE_GLOBAL_MAX_MISSES || self.by_source.get(source).is_some_and(|q| q.len() >= THROTTLE_MAX_MISSES)
    }
    /// While the whole server is throttled: when it lets joins in again.
    pub fn until(&mut self, now: i64) -> Option<i64> {
        self.sweep(now);
        until_q(&self.all, THROTTLE_GLOBAL_MAX_MISSES)
    }
    /// While `source` is throttled (its own or the server's): when it may
    /// try again.
    pub fn until_for(&mut self, source: &str, now: i64) -> Option<i64> {
        self.sweep(now);
        let own = self.by_source.get(source).and_then(|q| until_q(q, THROTTLE_MAX_MISSES));
        own.into_iter().chain(until_q(&self.all, THROTTLE_GLOBAL_MAX_MISSES)).max()
    }
}

static THROTTLE: Mutex<Option<Throttle>> = Mutex::new(None);

fn with_throttle<T>(f: impl FnOnce(&mut Throttle) -> T) -> T {
    let mut g = THROTTLE.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(Throttle::default))
}

/// A wrong code from `source` (the address the edge or the socket
/// reported; never a forwarded header).
pub fn note_miss(source: &str) {
    with_throttle(|t| t.note_miss(source, super::now()))
}

pub fn throttled(source: &str) -> bool {
    with_throttle(|t| t.throttled(source, super::now()))
}

/// While the whole server is throttled: when the window lets joins in
/// again (one source past its own limit doesn't show here).
pub fn throttled_until() -> Option<i64> {
    with_throttle(|t| t.until(super::now()))
}

/// The words a machine sees for a link that is for the other system.
pub fn os_word(os: &str) -> &str {
    match os {
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}

/// How long an ended link stays in the list (K2 Design G2).
pub const ENDED_SHOWN_SECS: i64 = 7 * 86_400;

/// Tests: start from no misses.
#[cfg(any(test, feature = "test-util"))]
pub fn reset_throttle() {
    with_throttle(|t| *t = Throttle::default())
}

#[cfg(test)]
#[path = "join_links_tests.rs"]
mod tests;

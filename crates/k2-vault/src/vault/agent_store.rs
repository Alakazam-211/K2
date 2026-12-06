//! vault.db side of `agent` delivery (prd-vault-gaps-v1 item 3): which
//! ssh keys a requester's agent socket lists, signing with one, the
//! per-secret agent settings (rate limits, forwarded signing), and the
//! daemon's own record of each agent socket.
//!
//! - [`LocalVault::agent_identities`]: the requester's `agent` items (the
//!   same grant rules as spawn delivery), each as a public key. Public
//!   blobs are cached by (secret, version) and parsed outside the vault
//!   locks. No value leaves the crate and nothing is audited (a listing
//!   isn't a use).
//! - [`LocalVault::agent_sign`]: resolve the secret for `Use::Agent` (grant,
//!   status, expiry checked again on every signature), check that its
//!   current key is the one asked for, sign, and roll up one `sign` audit
//!   entry per signature. The private key never leaves this crate.
//! - `agent_policy` (R4): an additive, MAC'd table (H22: `user_version`
//!   stays 1). No row = the defaults. Raising a limit or allowing
//!   forwarded signing is loosening (`can_loosen`, as `set_policy`). A row
//!   is bound to the audit entry that wrote it (its `audit_seq`), and that
//!   entry must be the latest agent-policy entry for the secret: deleting
//!   or replaying a row (to undo a tightening) fails closed.
//! - `agent_socket`: one MAC'd row per live agent socket, written by the
//!   daemon when it starts one (tag, workspace, secrets dir, socket path,
//!   short-path root) and bound, once k2-ptyd has spawned the session, to
//!   that ptyd instance and process (ptyd boot id, pid, start time). A
//!   restarted daemon re-serves a socket, and the boot sweep removes one,
//!   only from this record; nothing in the (same-user writable) secrets
//!   dir or the ptyd meta is trusted for that, and a replayed record can't
//!   match a different process.
//! - Policy freshness also checks the audit log's tail against the MAC'd
//!   header (no gap, nothing missing), so deleting a newer audit entry
//!   can't revive an older row.

use std::collections::HashMap;

use super::*;
use crate::ssh_agent::AgentKey;

/// Default burst: signatures per second per (session, secret).
pub const DEFAULT_BURST: u32 = 60;
/// Default signatures per minute per (session, secret).
pub const DEFAULT_PER_MINUTE: u32 = 240;
pub const BURST_MAX: u32 = 600;
pub const PER_MINUTE_MAX: u32 = 6000;

/// Walk audit rows with `seq >= from` in order: contiguous from `from`,
/// each row's MAC good. With `prev` (the MAC row `from - 1` must link to),
/// each row's `prev_mac` must chain; `None` checks `from`'s own MAC only
/// against its stored `prev_mac`. Returns (rows walked, last seq, last
/// MAC), or `None` on any break.
fn walk_audit(conn: &Connection, keys: &Keys, from: i64, prev: Option<Vec<u8>>) -> rusqlite::Result<Option<(u64, i64, Vec<u8>)>> {
    walk_audit_at(conn, keys, from, prev).map(|r| r.ok())
}

/// [`walk_audit`], saying where it broke: `Err(seq)` is the first row that
/// is missing or doesn't verify.
fn walk_audit_at(
    conn: &Connection,
    keys: &Keys,
    from: i64,
    prev: Option<Vec<u8>>,
) -> rusqlite::Result<std::result::Result<(u64, i64, Vec<u8>), i64>> {
    let mut st = conn.prepare(
        "SELECT seq, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac
         FROM audit WHERE seq >= ?1 ORDER BY seq",
    )?;
    let mut rows = st.query(params![from])?;
    let mut prev = prev;
    let mut expect = from;
    let mut walked = 0u64;
    let mut last = (from - 1, Vec::new());
    while let Some(r) = rows.next()? {
        let seq: i64 = r.get(0)?;
        if seq != expect {
            return Ok(Err(expect));
        }
        let e = Entry {
            secret_id: r.get(2)?,
            version: r.get(3)?,
            action: r.get(4)?,
            actor: r.get(5)?,
            consumer: r.get(6)?,
            target_host: r.get(7)?,
            outcome: r.get(8)?,
            count: r.get::<_, i64>(9)? as u64,
        };
        let t: String = r.get(1)?;
        let p: Vec<u8> = r.get(10)?;
        let m: Vec<u8> = r.get(11)?;
        if prev.as_ref().is_some_and(|x| x != &p) || audit::row_mac(&keys.audit, seq as u64, &t, &e, &p).as_slice() != m.as_slice() {
            return Ok(Err(seq));
        }
        walked += 1;
        prev = Some(m.clone());
        last = (seq, m);
        expect += 1;
    }
    Ok(Ok((walked, last.0, last.1)))
}

/// The settings a secret falls back to when its row can't be trusted.
fn strictest() -> AgentPolicy {
    AgentPolicy { burst: 1, per_minute: 1, allow_forwarded: false, updated_by: None, updated_at: None }
}

/// A secret's agent settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPolicy {
    pub burst: u32,
    pub per_minute: u32,
    /// Sign over a forwarded agent (a session bind with `is_forwarding`).
    pub allow_forwarded: bool,
    /// `None` = no row: the defaults.
    pub updated_by: Option<String>,
    pub updated_at: Option<String>,
}

impl Default for AgentPolicy {
    fn default() -> Self {
        AgentPolicy { burst: DEFAULT_BURST, per_minute: DEFAULT_PER_MINUTE, allow_forwarded: false, updated_by: None, updated_at: None }
    }
}

/// What `k2 vault agent-limit` changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentPolicyPatch {
    pub burst: Option<u32>,
    pub per_minute: Option<u32>,
    pub allow_forwarded: Option<bool>,
}

/// One key on a requester's agent socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    pub secret_id: String,
    pub name: String,
    /// The public key blob (wire form).
    pub public_blob: Vec<u8>,
}

/// The daemon's record of one agent socket.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentSocket {
    /// The session id (or `k2 job` run id) the socket serves.
    pub tag: String,
    /// `session` or `job`.
    pub kind: String,
    pub workspace_id: String,
    pub secrets_dir: String,
    pub sock_path: String,
    /// The short-path root the socket was made under (empty: the socket is
    /// in `secrets_dir`). Validation uses this, never the current env.
    pub short_root: String,
    pub created_at: String,
    /// The k2-ptyd instance and process the session runs in (empty / 0:
    /// not spawned under ptyd, never re-served).
    pub ptyd_boot: String,
    pub pid: i64,
    pub started_at: i64,
    /// The kernel's exact start key for `pid`, read by the daemon when
    /// ptyd spawned it (Linux: `/proc/<pid>/stat` starttime ticks since
    /// boot, which a wall-clock step doesn't move; macOS: the start
    /// timeval in microseconds). 0: not bound.
    pub proc_start: i64,
}

/// What would break if this vault were opened by 0.46.3 (`k2 vault
/// doctor`): rows whose enum text that daemon doesn't know (and so fails
/// every list and spawn on), or whose meaning it ignores.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DowngradeBlockers {
    /// Secrets or grants with `agent` delivery.
    pub agent: u64,
    /// Grants to a `k2 job`.
    pub job_grants: u64,
    /// Signed-fetch secrets (0.46.3 would send the value as Bearer).
    pub signed: u64,
}

impl DowngradeBlockers {
    pub fn any(&self) -> bool {
        self.agent + self.job_grants + self.signed > 0
    }
}

/// `agent` delivery is for ssh keys, and the value must be a key the agent
/// can serve (`delivery_not_for_kind`, `bad_value`, `ssh_key_encrypted`).
/// Only checks when one of `deliveries` is `agent`.
pub(super) fn check_agent_delivery(kind: Kind, deliveries: &[Delivery], value: Option<&[u8]>) -> Result<()> {
    if !deliveries.contains(&Delivery::Agent) {
        return Ok(());
    }
    if kind != Kind::SshKey {
        return Err(VaultError::bad_request("delivery_not_for_kind", "agent delivery is for ssh keys (--kind ssh_key)"));
    }
    match value {
        Some(v) => crate::ssh_agent::check_value(v),
        None => Ok(()),
    }
}

fn policy_mac_input(secret_id: &str, p: &AgentPolicy, audit_seq: i64) -> Vec<u8> {
    let mut e = Enc::new("agent_policy");
    e.str(secret_id)
        .i64(i64::from(p.burst))
        .i64(i64::from(p.per_minute))
        .i64(i64::from(p.allow_forwarded))
        .opt_str(p.updated_by.as_deref())
        .opt_str(p.updated_at.as_deref())
        .i64(audit_seq);
    e.finish().to_vec()
}

/// The audit outcome a policy write records (without `:widened`).
fn policy_outcome(p: &AgentPolicy) -> String {
    format!("ok:agent burst={} per_minute={} forwarded={}", p.burst, p.per_minute, if p.allow_forwarded { "allow" } else { "refuse" })
}

fn read_policy(r: &Row<'_>) -> rusqlite::Result<(AgentPolicy, i64, Vec<u8>)> {
    let p = AgentPolicy {
        burst: r.get::<_, i64>("burst")?.clamp(1, i64::from(BURST_MAX)) as u32,
        per_minute: r.get::<_, i64>("per_minute")?.clamp(1, i64::from(PER_MINUTE_MAX)) as u32,
        allow_forwarded: r.get::<_, i64>("allow_forwarded")? != 0,
        updated_by: Some(r.get("updated_by")?),
        updated_at: Some(r.get("updated_at")?),
    };
    Ok((p, r.get("audit_seq")?, r.get("row_mac")?))
}

/// The hosts an ssh key signs for (vault-ssh-passport, item 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "hosts")]
pub enum HostBinding {
    /// No binding: any host (the default; see `set_agent_hosts`).
    Any,
    /// Only hosts these patterns match ([`crate::ssh_agent::host_allowed`]).
    Only(Vec<String>),
    /// A binding was set but its row can't be trusted (removed or changed
    /// outside K2): the key signs for no host until a person sets it again.
    Untrusted,
}

/// Most patterns one key may carry.
pub const HOSTS_MAX: usize = 32;

fn hosts_mac_input(secret_id: &str, hosts: &str, by: &str, at: &str, audit_seq: i64) -> Vec<u8> {
    let mut e = Enc::new("agent_hosts");
    e.str(secret_id).str(hosts).str(by).str(at).i64(audit_seq);
    e.finish().to_vec()
}

/// The audit outcome a binding write records (without `:widened`).
fn hosts_outcome(hosts: &[String]) -> String {
    if hosts.is_empty() {
        "ok:hosts any".into()
    } else {
        format!("ok:hosts {}", hosts.join(","))
    }
}

fn socket_mac_input(s: &AgentSocket) -> Vec<u8> {
    let mut e = Enc::new("agent_socket");
    e.str(&s.tag)
        .str(&s.kind)
        .str(&s.workspace_id)
        .str(&s.secrets_dir)
        .str(&s.sock_path)
        .str(&s.short_root)
        .str(&s.created_at)
        .str(&s.ptyd_boot)
        .i64(s.pid)
        .i64(s.started_at)
        .i64(s.proc_start);
    e.finish().to_vec()
}

fn read_socket(r: &Row<'_>) -> rusqlite::Result<(AgentSocket, Vec<u8>)> {
    Ok((
        AgentSocket {
            tag: r.get("tag")?,
            kind: r.get("kind")?,
            workspace_id: r.get("workspace_id")?,
            secrets_dir: r.get("secrets_dir")?,
            sock_path: r.get("sock_path")?,
            short_root: r.get("short_root")?,
            created_at: r.get("created_at")?,
            ptyd_boot: r.get("ptyd_boot")?,
            pid: r.get("pid")?,
            started_at: r.get("started_at")?,
            proc_start: r.get("proc_start")?,
        },
        r.get("row_mac")?,
    ))
}

fn socket_params(s: &AgentSocket, mac: &[u8]) -> [Box<dyn rusqlite::ToSql>; 12] {
    [
        Box::new(s.tag.clone()),
        Box::new(s.kind.clone()),
        Box::new(s.workspace_id.clone()),
        Box::new(s.secrets_dir.clone()),
        Box::new(s.sock_path.clone()),
        Box::new(s.short_root.clone()),
        Box::new(s.created_at.clone()),
        Box::new(s.ptyd_boot.clone()),
        Box::new(s.pid),
        Box::new(s.started_at),
        Box::new(s.proc_start),
        Box::new(mac.to_vec()),
    ]
}

const SOCKET_UPSERT: &str = "INSERT OR REPLACE INTO agent_socket
    (tag, kind, workspace_id, secrets_dir, sock_path, short_root, created_at, ptyd_boot, pid, started_at, proc_start, row_mac)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";


/// Parsed public blobs by (secret id, version); `None` = not a key the
/// agent serves. A version's value never changes, so entries never go
/// stale. Public data only.
type BlobCache = parking_lot::Mutex<HashMap<(String, u32), Option<Vec<u8>>>>;
static BLOBS: std::sync::OnceLock<BlobCache> = std::sync::OnceLock::new();
const BLOB_CACHE_MAX: usize = 1024;

fn blobs() -> &'static BlobCache {
    BLOBS.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

impl LocalVault {
    /// The latest agent-policy audit entry for `secret_id`, MAC-checked:
    /// `Some((seq, outcome))`, `None` when there is none. An entry whose
    /// MAC fails is `Err` (tamper).
    fn latest_policy_audit(&self, conn: &Connection, keys: &Keys, secret_id: &str) -> Result<Option<(i64, String)>> {
        let row = conn
            .query_row(
                "SELECT seq, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac
                 FROM audit WHERE secret_id = ?1 AND action = 'policy' AND outcome LIKE 'ok:agent %' ORDER BY seq DESC LIMIT 1",
                params![secret_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        Entry {
                            secret_id: r.get(2)?,
                            version: r.get(3)?,
                            action: r.get(4)?,
                            actor: r.get(5)?,
                            consumer: r.get(6)?,
                            target_host: r.get(7)?,
                            outcome: r.get(8)?,
                            count: r.get::<_, i64>(9)? as u64,
                        },
                        r.get::<_, Vec<u8>>(10)?,
                        r.get::<_, Vec<u8>>(11)?,
                    ))
                },
            )
            .optional()?;
        let Some((seq, t, e, prev, mac)) = row else { return Ok(None) };
        if audit::row_mac(&keys.audit, seq as u64, &t, &e, &prev).as_slice() != mac.as_slice() {
            return Err(VaultError::tamper("agent policy audit entry"));
        }
        Ok(Some((seq, e.outcome)))
    }

    /// Walk the whole audit chain (open and the minute tick, never the sign
    /// path): rows 1..=header seq, every MAC and `prev_mac` link, ending at
    /// the MAC'd header's `audit_mac`. Sets the mark; a failure is tamper.
    /// Records when it started and what it found ([`FullAuditCheck`], read
    /// by the report card, S-1): the first bad row, 0 for the header.
    pub(super) fn verify_audit_full(&self) {
        // Before any lock and any read: every row this check reads is read
        // after this instant.
        let started = Instant::now();
        let keys = self.keys.read();
        let conn = self.conn.lock();
        let found = (|| -> std::result::Result<AuditMark, FullAuditOutcome> {
            let (h, mac) = match load_header(&conn) {
                Ok(Some(x)) => x,
                Ok(None) => return Err(FullAuditOutcome::Tamper { seq: 0 }),
                Err(_) => return Err(FullAuditOutcome::Failed),
            };
            if !hmac_verify(&keys.header, &h.mac_input(), &mac) {
                return Err(FullAuditOutcome::Tamper { seq: 0 });
            }
            let dv = conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)).map_err(|_| FullAuditOutcome::Failed)?;
            let (walked, last, lmac) = walk_audit_at(&conn, &keys, 1, Some(vec![0u8; 32]))
                .map_err(|_| FullAuditOutcome::Failed)?
                .map_err(|seq| FullAuditOutcome::Tamper { seq })?;
            self.audit_checks.rows_verified.fetch_add(walked, std::sync::atomic::Ordering::Relaxed);
            let head = h.audit_seq as i64;
            if last < head {
                // The newest rows are missing.
                return Err(FullAuditOutcome::Tamper { seq: last + 1 });
            }
            if last > head {
                return Err(FullAuditOutcome::Tamper { seq: head + 1 });
            }
            if h.audit_seq != 0 && lmac != h.audit_mac {
                return Err(FullAuditOutcome::Tamper { seq: head });
            }
            Ok(AuditMark::Good { seq: h.audit_seq, mac: lmac, dv })
        })();
        let (mark, outcome) = match found {
            Ok(m) => (m, FullAuditOutcome::Clean),
            Err(o) => (AuditMark::Bad, o),
        };
        if mark == AuditMark::Bad {
            self.tamper_once("the audit log failed its full check; agent policies fall back to the strictest".into());
        }
        *self.audit_mark.lock() = mark;
        drop(conn);
        drop(keys);
        self.audit_checks.record_full(FullAuditCheck { started, outcome });
    }

    /// Is the audit log whole against its MAC'd header (the row count and
    /// range, the marked row, the tail's MACs and links, ending at the
    /// header's `audit_mac`)? Unlike [`Self::verify_audit_chain`], which
    /// walks only the rows that are there, a tail cut fails here. The card
    /// answer record checks it before it trusts its anchors.
    pub fn audit_log_checked(&self) -> bool {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        self.audit_log_whole(&conn, &keys)
    }

    /// [`Self::audit_note`] that also moves the vault's generation, and so
    /// the box's anchor (VS8): a `vault.db` restored from before this note
    /// opens in rollback ([`Self::in_rollback`]). The card answer record
    /// anchors its head this way (prd-permission-card-tiers-v1 §15, the
    /// Steward's F1), so a restored older vault can't pass its check.
    pub fn anchored_note(&self, action: &str, actor: &Actor, consumer: &str) -> Result<()> {
        let e = Entry::new(action, &actor.stamp(), "ok").consumer(consumer.to_string());
        self.mutate(true, |_, _| Ok(((), vec![e])))
    }

    /// Tests: how many audit rows the checks have MAC-verified.
    #[cfg(any(test, feature = "test-util"))]
    pub fn audit_rows_verified_for_tests(&self) -> u64 {
        self.audit_checks.rows_verified.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The sign path's check that the audit log is whole: incremental from
    /// the last good mark. When the header seq or `PRAGMA data_version`
    /// moved, it checks the row count/min/max against the MAC'd header,
    /// that the marked row is unchanged (its MAC), and every row after it
    /// (MAC and `prev_mac` link) up to the header's seq and `audit_mac`.
    /// Cost: the new rows only. An old row edited in place is caught by the
    /// full walk at the next open or minute tick ([`Self::verify_audit_full`]).
    fn audit_log_whole(&self, conn: &Connection, keys: &Keys) -> bool {
        let Ok(Some((h, mac))) = load_header(conn) else { return false };
        if !hmac_verify(&keys.header, &h.mac_input(), &mac) {
            return false;
        }
        let Ok(dv) = conn.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)) else { return false };
        let mark = self.audit_mark.lock().clone();
        let next = match mark {
            AuditMark::Bad => return false,
            AuditMark::Good { seq, dv: d0, .. } if seq == h.audit_seq && d0 == dv => return true,
            AuditMark::Good { seq, mac: mmac, .. } => {
                let tail = (|| -> Option<AuditMark> {
                    if h.audit_seq < seq {
                        return None;
                    }
                    let (n, lo, hi): (i64, i64, i64) = conn
                        .query_row("SELECT COUNT(*), COALESCE(MIN(seq), 1), COALESCE(MAX(seq), 0) FROM audit", [], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                        })
                        .ok()?;
                    if lo != 1 || hi != h.audit_seq as i64 || n != hi {
                        return None;
                    }
                    if h.audit_seq == 0 {
                        return Some(AuditMark::Good { seq: 0, mac: vec![], dv });
                    }
                    // The marked row (its own MAC, unchanged) and the tail.
                    let from = seq.max(1) as i64;
                    let link = (seq == 0).then(|| vec![0u8; 32]);
                    let (walked, last, lmac) = walk_audit(conn, keys, from, link).ok()??;
                    self.audit_checks.rows_verified.fetch_add(walked, std::sync::atomic::Ordering::Relaxed);
                    let marked_ok = seq == 0 || {
                        let m: Option<Vec<u8>> =
                            conn.query_row("SELECT row_mac FROM audit WHERE seq = ?1", params![seq as i64], |r| r.get(0)).ok();
                        m.as_deref() == Some(mmac.as_slice())
                    };
                    (marked_ok && last == h.audit_seq as i64 && lmac == h.audit_mac).then_some(AuditMark::Good { seq: h.audit_seq, mac: lmac, dv })
                })();
                tail.unwrap_or(AuditMark::Bad)
            }
            AuditMark::Unknown => {
                // Only before the open-time walk (never in a daemon).
                let (walked, last, lmac) = match walk_audit(conn, keys, 1, Some(vec![0u8; 32])) {
                    Ok(Some(x)) => x,
                    _ => return false,
                };
                self.audit_checks.rows_verified.fetch_add(walked, std::sync::atomic::Ordering::Relaxed);
                if last == h.audit_seq as i64 && (h.audit_seq == 0 || lmac == h.audit_mac) {
                    AuditMark::Good { seq: h.audit_seq, mac: lmac, dv }
                } else {
                    AuditMark::Bad
                }
            }
        };
        let ok = next != AuditMark::Bad;
        *self.audit_mark.lock() = next;
        ok
    }

    fn agent_policy_in(&self, conn: &Connection, keys: &Keys, secret_id: &str) -> Result<AgentPolicy> {
        if !self.audit_log_whole(conn, keys) {
            // An audit entry is missing (or added) outside K2: no row's
            // freshness can be shown, so no row (and no "no row") is trusted.
            self.tamper_once("the audit log has a gap or doesn't match its header; agent policies fall back to the strictest".into());
            return Ok(strictest());
        }
        let row = conn
            .query_row("SELECT * FROM agent_policy WHERE secret_id = ?1", params![secret_id], read_policy)
            .optional()?;
        let latest = match self.latest_policy_audit(conn, keys, secret_id) {
            Ok(l) => l,
            Err(_) => {
                self.tamper_once(format!("the audit entry for the agent policy of {secret_id} failed its integrity check"));
                return Ok(strictest());
            }
        };
        match (row, latest) {
            (None, None) => Ok(AgentPolicy::default()),
            (None, Some((seq, _))) => {
                // The audit log says a policy was set; the row is gone. An
                // upgrade from a pre-release build rebuilt the table (info);
                // anything else removed it outside K2 (tamper). Either way
                // the strictest settings until a person sets it again.
                let reset_at: Option<i64> = conn
                    .query_row("SELECT value FROM agent_meta WHERE key = 'policies_reset_seq'", [], |r| r.get::<_, String>(0))
                    .optional()
                    .ok()
                    .flatten()
                    .and_then(|v| v.parse().ok());
                if reset_at.is_some_and(|r| seq <= r) {
                    self.info_once(format!(
                        "the agent policy of {secret_id} was reset by an upgrade from a pre-release build; set it again with k2 vault agent-limit (until then: the strictest limits)"
                    ));
                } else {
                    self.tamper_once(format!("the agent policy of {secret_id} was removed outside K2; set it again with k2 vault agent-limit"));
                }
                Ok(strictest())
            }
            (Some((p, seq, mac)), latest) => {
                if !hmac_verify(&keys.row, &policy_mac_input(secret_id, &p, seq), &mac) {
                    self.tamper_once(format!("agent policy of {secret_id} failed its integrity check"));
                    return Ok(strictest());
                }
                let want = policy_outcome(&p);
                let fresh = latest.is_some_and(|(s, out)| s == seq && (out == want || out == format!("{want}:widened")));
                if !fresh {
                    // An older row put back, or one with no audit entry.
                    self.tamper_once(format!("agent policy of {secret_id} isn't the latest one K2 wrote"));
                    return Ok(strictest());
                }
                Ok(p)
            }
        }
    }

    /// The agent settings of one secret (the defaults when none are set;
    /// the strictest when its row can't be trusted).
    pub fn agent_policy(&self, secret_id: &str) -> Result<AgentPolicy> {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        self.agent_policy_in(&conn, &keys, secret_id)
    }

    /// `k2 vault agent-limit`: change a secret's burst, per-minute limit or
    /// forwarded signing. Raising either limit, or allowing forwarded
    /// signing, is loosening (an agent can't loosen a person's secret).
    pub fn set_agent_policy(&self, sel: &Selector, patch: AgentPolicyPatch, actor: &Actor) -> Result<(SecretMeta, AgentPolicy)> {
        let stamp = actor.stamp();
        if let Some(b) = patch.burst {
            if !(1..=BURST_MAX).contains(&b) {
                return Err(VaultError::bad_request("bad_limit", format!("--burst is 1 to {BURST_MAX} signatures a second")));
            }
        }
        if let Some(m) = patch.per_minute {
            if !(1..=PER_MINUTE_MAX).contains(&m) {
                return Err(VaultError::bad_request("bad_limit", format!("--per-minute is 1 to {PER_MINUTE_MAX} signatures a minute")));
            }
        }
        let (row, facts_ok, old) = {
            let keys = self.keys.read();
            let conn = self.conn.lock();
            let row = self.find_row(&conn, &keys, sel)?;
            let f = self.facts_for(&conn, &keys, &row.meta, actor)?;
            let granted = self.granted_to_actor(&conn, &keys, &row.meta, actor)?;
            if !policy::can_see(actor, &f, granted) {
                return Err(VaultError::not_found("no such secret"));
            }
            let old = self.agent_policy_in(&conn, &keys, &row.meta.id)?;
            let mut new = old.clone();
            if let Some(b) = patch.burst {
                new.burst = b;
            }
            if let Some(m) = patch.per_minute {
                new.per_minute = m;
            }
            if let Some(a) = patch.allow_forwarded {
                new.allow_forwarded = a;
            }
            let loosens = new.burst > old.burst || new.per_minute > old.per_minute || (new.allow_forwarded && !old.allow_forwarded);
            let check = if loosens { policy::can_loosen(actor, &f) } else { policy::can_manage(actor, &f) };
            (row.clone(), check.map(|_| (new, loosens)), old)
        };
        let m = row.meta;
        if m.kind != Kind::SshKey {
            return Err(VaultError::bad_request("agent_policy_not_for_kind", "agent limits are for ssh keys"));
        }
        if m.status == SecretStatus::Destroyed {
            return Err(VaultError::conflict("secret_destroyed", "that secret was destroyed"));
        }
        let (mut new, loosens) = match facts_ok {
            Ok(x) => x,
            Err(e) => return Err(self.deny(Entry::new("policy", &stamp, "deny").secret(&m.id, None), e)),
        };
        if new.burst == old.burst && new.per_minute == old.per_minute && new.allow_forwarded == old.allow_forwarded && old.updated_by.is_some() {
            return Ok((m, old));
        }
        new.updated_by = Some(stamp.clone());
        new.updated_at = Some(ts(now()));
        let outcome = format!("{}{}", policy_outcome(&new), if loosens { ":widened" } else { "" });
        let (id, p2) = (m.id.clone(), new.clone());
        self.mutate(true, |tx, keys| {
            // The one entry this mutation appends gets the next sequence
            // number: the row is bound to it.
            let seq = load_header(tx)?.ok_or_else(|| VaultError::internal("header missing"))?.0.audit_seq as i64 + 1;
            let mac = hmac(&keys.row, &policy_mac_input(&id, &p2, seq));
            tx.execute(
                "INSERT INTO agent_policy (secret_id, burst, per_minute, allow_forwarded, updated_by, updated_at, audit_seq, row_mac)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(secret_id) DO UPDATE SET burst = ?2, per_minute = ?3, allow_forwarded = ?4,
                    updated_by = ?5, updated_at = ?6, audit_seq = ?7, row_mac = ?8",
                params![
                    id,
                    i64::from(p2.burst),
                    i64::from(p2.per_minute),
                    i64::from(p2.allow_forwarded),
                    p2.updated_by,
                    p2.updated_at,
                    seq,
                    mac.to_vec()
                ],
            )?;
            Ok(((), vec![Entry::new("policy", &stamp, &outcome).secret(&id, None)]))
        })?;
        Ok((m, new))
    }

    /// The hosts `secret_id` signs for. A row must hold its MAC and be
    /// bound to the latest `ok:hosts` audit entry for the secret, and the
    /// audit log must be whole; else [`HostBinding::Untrusted`] (never
    /// "any": a binding someone removed outside K2 fails closed).
    pub fn agent_hosts(&self, secret_id: &str) -> Result<HostBinding> {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        if !self.audit_log_whole(&conn, &keys) {
            self.tamper_once("the audit log has a gap or doesn't match its header; ssh host bindings sign for no host".into());
            return Ok(HostBinding::Untrusted);
        }
        let row: Option<(String, String, String, i64, Vec<u8>)> = conn
            .query_row(
                "SELECT hosts, updated_by, updated_at, audit_seq, row_mac FROM agent_hosts WHERE secret_id = ?1",
                params![secret_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let latest = conn
            .query_row(
                "SELECT seq, ts, secret_id, version, action, actor, consumer, target_host, outcome, count, prev_mac, row_mac
                 FROM audit WHERE secret_id = ?1 AND action = 'policy' AND outcome LIKE 'ok:hosts %' ORDER BY seq DESC LIMIT 1",
                params![secret_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        Entry {
                            secret_id: r.get(2)?,
                            version: r.get(3)?,
                            action: r.get(4)?,
                            actor: r.get(5)?,
                            consumer: r.get(6)?,
                            target_host: r.get(7)?,
                            outcome: r.get(8)?,
                            count: r.get::<_, i64>(9)? as u64,
                        },
                        r.get::<_, Vec<u8>>(10)?,
                        r.get::<_, Vec<u8>>(11)?,
                    ))
                },
            )
            .optional()?;
        let latest = match latest {
            None => None,
            Some((seq, t, e, prev, mac)) => {
                if audit::row_mac(&keys.audit, seq as u64, &t, &e, &prev).as_slice() != mac.as_slice() {
                    self.tamper_once(format!("the audit entry for the ssh host binding of {secret_id} failed its integrity check"));
                    return Ok(HostBinding::Untrusted);
                }
                Some((seq, e.outcome))
            }
        };
        match (row, latest) {
            (None, None) => Ok(HostBinding::Any),
            (None, Some(_)) => {
                self.tamper_once(format!("the ssh host binding of {secret_id} was removed outside {}; set it again with {} vault ssh-key bind", k2_brand::PRODUCT_NAME, k2_brand::CLI_NAME));
                Ok(HostBinding::Untrusted)
            }
            (Some((hosts, by, at, seq, mac)), latest) => {
                if !hmac_verify(&keys.row, &hosts_mac_input(secret_id, &hosts, &by, &at, seq), &mac) {
                    self.tamper_once(format!("the ssh host binding of {secret_id} failed its integrity check"));
                    return Ok(HostBinding::Untrusted);
                }
                let list: Vec<String> = hosts.split(',').filter(|h| !h.is_empty()).map(String::from).collect();
                let want = hosts_outcome(&list);
                let fresh = latest.is_some_and(|(s, out)| s == seq && (out == want || out == format!("{want}:widened")));
                if !fresh {
                    self.tamper_once(format!("the ssh host binding of {secret_id} isn't the latest one {} wrote", k2_brand::PRODUCT_NAME));
                    return Ok(HostBinding::Untrusted);
                }
                Ok(if list.is_empty() { HostBinding::Any } else { HostBinding::Only(list) })
            }
        }
    }

    /// `k2 vault ssh-key bind NAME --hosts …|--any`: the hosts an ssh key
    /// signs for. Narrowing (a first binding, or a subset of the current
    /// one) is managing; anything wider (more patterns, or back to any
    /// host) is loosening (an agent can't loosen a person's key).
    pub fn set_agent_hosts(&self, sel: &Selector, hosts: Vec<String>, actor: &Actor) -> Result<(SecretMeta, HostBinding)> {
        let stamp = actor.stamp();
        let mut new: Vec<String> = vec![];
        for h in hosts {
            let h = crate::ssh_agent::normalize_host_pattern(&h)?;
            if !new.contains(&h) {
                new.push(h);
            }
        }
        if new.len() > HOSTS_MAX {
            return Err(VaultError::bad_request("too_many_hosts", format!("at most {HOSTS_MAX} host patterns per key")));
        }
        let (m, old, check) = {
            let keys = self.keys.read();
            let conn = self.conn.lock();
            let row = self.find_row(&conn, &keys, sel)?;
            let f = self.facts_for(&conn, &keys, &row.meta, actor)?;
            let granted = self.granted_to_actor(&conn, &keys, &row.meta, actor)?;
            if !policy::can_see(actor, &f, granted) {
                return Err(VaultError::not_found("no such secret"));
            }
            drop(conn);
            drop(keys);
            let old = self.agent_hosts(&row.meta.id)?;
            let narrows = match &old {
                _ if new.is_empty() => matches!(old, HostBinding::Any),
                HostBinding::Any | HostBinding::Untrusted => true,
                HostBinding::Only(o) => new.iter().all(|h| o.contains(h)),
            };
            let keys = self.keys.read();
            let conn = self.conn.lock();
            let f = self.facts_for(&conn, &keys, &row.meta, actor)?;
            let check = if narrows { policy::can_manage(actor, &f) } else { policy::can_loosen(actor, &f) }.map(|_| !narrows);
            (row.meta, old, check)
        };
        if m.kind != Kind::SshKey {
            return Err(VaultError::bad_request("hosts_not_for_kind", "host bindings are for ssh keys"));
        }
        if m.status == SecretStatus::Destroyed {
            return Err(VaultError::conflict("secret_destroyed", "that secret was destroyed"));
        }
        let widened = match check {
            Ok(w) => w,
            Err(e) => return Err(self.deny(Entry::new("policy", &stamp, "deny").secret(&m.id, None), e)),
        };
        let want = if new.is_empty() { HostBinding::Any } else { HostBinding::Only(new.clone()) };
        if old == want {
            return Ok((m, old));
        }
        let outcome = format!("{}{}", hosts_outcome(&new), if widened { ":widened" } else { "" });
        let (id, joined, at) = (m.id.clone(), new.join(","), ts(now()));
        let by = stamp.clone();
        self.mutate(true, |tx, keys| {
            let seq = load_header(tx)?.ok_or_else(|| VaultError::internal("header missing"))?.0.audit_seq as i64 + 1;
            let mac = hmac(&keys.row, &hosts_mac_input(&id, &joined, &by, &at, seq));
            tx.execute(
                "INSERT INTO agent_hosts (secret_id, hosts, updated_by, updated_at, audit_seq, row_mac) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(secret_id) DO UPDATE SET hosts = ?2, updated_by = ?3, updated_at = ?4, audit_seq = ?5, row_mac = ?6",
                params![id, joined, by, at, seq, mac.to_vec()],
            )?;
            Ok(((), vec![Entry::new("policy", &stamp, &outcome).secret(&id, None)]))
        })?;
        Ok((m, want))
    }

    /// Rekey: verify, then re-MAC, every agent policy and agent socket row
    /// under the new row key. Any row that fails stops the rekey.
    pub(super) fn rekey_agent_tables(&self, tx: &Transaction<'_>, old: &Keys, new: &Keys) -> Result<()> {
        let rows: Vec<(String, AgentPolicy, i64, Vec<u8>)> = {
            let mut st = tx.prepare("SELECT * FROM agent_policy")?;
            let it = st.query_map([], |r| {
                let id: String = r.get("secret_id")?;
                let (p, seq, mac) = read_policy(r)?;
                Ok((id, p, seq, mac))
            })?;
            it.collect::<std::result::Result<_, _>>()?
        };
        for (id, p, seq, mac) in rows {
            if !hmac_verify(&old.row, &policy_mac_input(&id, &p, seq), &mac) {
                return Err(VaultError::tamper(format!("agent policy of {id} failed its integrity check; rekey stopped")));
            }
            let m2 = hmac(&new.row, &policy_mac_input(&id, &p, seq));
            tx.execute("UPDATE agent_policy SET row_mac = ?2 WHERE secret_id = ?1", params![id, m2.to_vec()])?;
        }
        let hosts: Vec<(String, String, String, String, i64, Vec<u8>)> = {
            let mut st = tx.prepare("SELECT secret_id, hosts, updated_by, updated_at, audit_seq, row_mac FROM agent_hosts")?;
            let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
            it.collect::<std::result::Result<_, _>>()?
        };
        for (id, h, by, at, seq, mac) in hosts {
            if !hmac_verify(&old.row, &hosts_mac_input(&id, &h, &by, &at, seq), &mac) {
                return Err(VaultError::tamper(format!("ssh host binding of {id} failed its integrity check; rekey stopped")));
            }
            let m2 = hmac(&new.row, &hosts_mac_input(&id, &h, &by, &at, seq));
            tx.execute("UPDATE agent_hosts SET row_mac = ?2 WHERE secret_id = ?1", params![id, m2.to_vec()])?;
        }
        let socks: Vec<(AgentSocket, Vec<u8>)> = {
            let mut st = tx.prepare("SELECT * FROM agent_socket")?;
            let it = st.query_map([], read_socket)?;
            it.collect::<std::result::Result<_, _>>()?
        };
        for (s, mac) in socks {
            if !hmac_verify(&old.row, &socket_mac_input(&s), &mac) {
                return Err(VaultError::tamper(format!("agent socket record {} failed its integrity check; rekey stopped", s.tag)));
            }
            let m2 = hmac(&new.row, &socket_mac_input(&s));
            tx.execute("UPDATE agent_socket SET row_mac = ?2 WHERE tag = ?1", params![s.tag, m2.to_vec()])?;
        }
        Ok(())
    }

    // ── the daemon's agent socket records ──────────────────────────────

    /// Record (or replace) the socket the daemon just started for `s.tag`.
    pub fn agent_socket_put(&self, s: &AgentSocket) -> Result<()> {
        if !matches!(s.kind.as_str(), "session" | "job") || s.tag.is_empty() || s.secrets_dir.is_empty() || s.sock_path.is_empty() {
            return Err(VaultError::bad_request("bad_agent_socket", "agent socket record"));
        }
        // A new socket is never bound yet: the binding comes from ptyd.
        let s2 = AgentSocket { ptyd_boot: String::new(), pid: 0, started_at: 0, proc_start: 0, ..s.clone() };
        self.mutate_frozen_ok(false, |tx, keys| {
            let mac = hmac(&keys.row, &socket_mac_input(&s2));
            tx.execute(SOCKET_UPSERT, rusqlite::params_from_iter(socket_params(&s2, &mac).iter().map(|b| b.as_ref())))?;
            Ok(((), vec![]))
        })
    }

    /// k2-ptyd spawned session `tag`: bind its record (if it has one, and
    /// it isn't bound yet) to that ptyd instance and process (`proc_start`:
    /// the kernel's start key for `pid`, see [`AgentSocket::proc_start`]).
    /// A restarted daemon re-serves the socket only to that same process.
    pub fn agent_socket_bind(&self, tag: &str, ptyd_boot: &str, pid: i64, started_at: i64, proc_start: i64) -> Result<bool> {
        if ptyd_boot.is_empty() || pid <= 0 || started_at <= 0 || proc_start <= 0 {
            return Err(VaultError::bad_request("bad_agent_socket", "ptyd binding"));
        }
        let Some(rec) = self.agent_socket_get(tag)? else { return Ok(false) };
        if !rec.ptyd_boot.is_empty() {
            // Bound once, for the life of the session.
            return Ok(rec.ptyd_boot == ptyd_boot && rec.pid == pid && rec.started_at == started_at && rec.proc_start == proc_start);
        }
        let s2 = AgentSocket { ptyd_boot: ptyd_boot.to_string(), pid, started_at, proc_start, ..rec };
        self.mutate_frozen_ok(false, |tx, keys| {
            let mac = hmac(&keys.row, &socket_mac_input(&s2));
            tx.execute(SOCKET_UPSERT, rusqlite::params_from_iter(socket_params(&s2, &mac).iter().map(|b| b.as_ref())))?;
            Ok(((), vec![]))
        })?;
        Ok(true)
    }

    /// Every agent socket record whose MAC holds. A row that fails is left
    /// out (and noted once): it is never re-served or followed.
    pub fn agent_sockets(&self) -> Result<Vec<AgentSocket>> {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        let mut st = conn.prepare("SELECT * FROM agent_socket ORDER BY tag LIMIT 10000")?;
        let it = st.query_map([], read_socket)?;
        let mut out = vec![];
        for r in it {
            let (s, mac) = r?;
            if hmac_verify(&keys.row, &socket_mac_input(&s), &mac) {
                out.push(s);
            } else {
                self.tamper_once(format!("agent socket record {} failed its integrity check", s.tag));
            }
        }
        Ok(out)
    }

    /// One record by tag (MAC-checked).
    pub fn agent_socket_get(&self, tag: &str) -> Result<Option<AgentSocket>> {
        Ok(self.agent_sockets()?.into_iter().find(|s| s.tag == tag))
    }

    /// Drop a record (the socket is gone).
    pub fn agent_socket_remove(&self, tag: &str) -> Result<()> {
        let t = tag.to_string();
        self.mutate_frozen_ok(false, |tx, _| {
            tx.execute("DELETE FROM agent_socket WHERE tag = ?1", params![t])?;
            Ok(((), vec![]))
        })
    }

    /// Tests: write a record row as-is (forged or inconsistent), MAC'd.
    #[cfg(any(test, feature = "test-util"))]
    pub fn agent_socket_put_unchecked_for_tests(&self, s: &AgentSocket) -> Result<()> {
        let s2 = s.clone();
        self.mutate(false, |tx, keys| {
            let mac = hmac(&keys.row, &socket_mac_input(&s2));
            tx.execute(SOCKET_UPSERT, rusqlite::params_from_iter(socket_params(&s2, &mac).iter().map(|b| b.as_ref())))?;
            Ok(((), vec![]))
        })
    }

    /// `k2 vault doctor`: rows a 0.46.3 daemon would choke on or misread.
    pub fn downgrade_blockers(&self) -> Result<DowngradeBlockers> {
        let conn = self.conn.lock();
        let count = |sql: &str| -> Result<u64> { Ok(conn.query_row(sql, [], |r| r.get::<_, i64>(0))?.max(0) as u64) };
        Ok(DowngradeBlockers {
            // Destroyed rows still carry the text 0.46.3 can't parse.
            agent: count("SELECT COUNT(*) FROM secret WHERE default_delivery = 'agent' OR delivery_ceiling = 'agent'")?
                + count("SELECT COUNT(*) FROM grants WHERE delivery = 'agent'")?,
            job_grants: count("SELECT COUNT(*) FROM grants WHERE consumer_kind = 'job'")?,
            signed: count("SELECT COUNT(*) FROM secret WHERE status != 'destroyed' AND inject LIKE '%\"sign\"%'")?,
        })
    }

    /// A count that moves on every committed vault change (each write goes
    /// through `mutate_inner`, and a rekey): a cached view of secrets or
    /// grants (the ssh agent's listing) is stale once it differs.
    pub fn change_generation(&self) -> u64 {
        self.redactor_gen.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The keys `who`'s agent socket lists: its `agent` items (highest
    /// delivery wins, as at spawn), each as its public key. Values are
    /// decrypted only for (secret, version) pairs not seen before, and
    /// parsed after the vault locks are released. A value that isn't a key
    /// the agent serves is left out.
    pub fn agent_identities(&self, who: &Requester) -> Result<Vec<AgentIdentity>> {
        self.agent_identities_where(who, |d| d == Delivery::Agent)
    }

    /// The keys the passport agent lists for `who` (vault-ssh-passport):
    /// every ssh key whose delivery to `who` is at least `agent` (its own
    /// workspace's keys at their default delivery, and keys granted to it).
    /// A key `who` could take as a file or env can certainly be signed
    /// with, so this is never wider than what `who` already holds; unlike
    /// [`Self::agent_identities`] (the per-session socket, `agent` items
    /// only), a key delivered as a file is listed too.
    pub fn agent_identities_at_least(&self, who: &Requester) -> Result<Vec<AgentIdentity>> {
        self.agent_identities_where(who, |d| d.level() >= Delivery::Agent.level())
    }

    fn agent_identities_where(&self, who: &Requester, keep: impl Fn(Delivery) -> bool) -> Result<Vec<AgentIdentity>> {
        let items: Vec<SpawnItem> = self.spawn_items(who)?.into_iter().filter(|i| keep(i.delivery)).collect();
        if items.is_empty() {
            return Ok(vec![]);
        }
        let mut known: Vec<(SpawnItem, u32, Option<Option<Vec<u8>>>)> = vec![];
        let mut fresh: Vec<(usize, SecretBytes)> = vec![];
        {
            let keys = self.keys.read();
            let conn = self.conn.lock();
            for it in items {
                let Ok(row) = self.find_row(&conn, &keys, &Selector::Id(it.secret_id.clone())) else { continue };
                if row.meta.kind != Kind::SshKey {
                    continue;
                }
                let version = row.meta.latest_version;
                let cached = blobs().lock().get(&(it.secret_id.clone(), version)).cloned();
                if cached.is_none() {
                    let Ok(v) = self.decrypt_version(&conn, &keys, &row.meta, version) else { continue };
                    fresh.push((known.len(), v));
                }
                known.push((it, version, cached));
            }
        }
        for (i, v) in fresh {
            let blob = AgentKey::parse(v.expose()).ok().map(|k| k.public_blob());
            drop(v);
            let (it, version, slot) = &mut known[i];
            let mut c = blobs().lock();
            if c.len() >= BLOB_CACHE_MAX {
                c.clear();
            }
            c.insert((it.secret_id.clone(), *version), blob.clone());
            *slot = Some(blob);
        }
        Ok(known
            .into_iter()
            .filter_map(|(it, _, b)| b.flatten().map(|public_blob| AgentIdentity { secret_id: it.secret_id, name: it.name, public_blob }))
            .collect())
    }

    /// Sign `data` with secret `secret_id` for `who`. The grant, status and
    /// expiry are checked again (`Use::Agent`), and the current key must be
    /// the one asked for (`key_changed` after a rotation). One `sign`
    /// audit entry per signature, rolled up, with `ssh:<host-key fp>` when
    /// the connection sent a session bind (advisory: the fingerprint is
    /// what the client says it bound to).
    pub fn agent_sign(&self, secret_id: &str, who: &Requester, key_blob: &[u8], data: &[u8], flags: u32, host_fp: Option<&str>) -> Result<Vec<u8>> {
        self.agent_sign_as(secret_id, who, &who.label(), key_blob, data, flags, host_fp)
    }

    /// [`Self::agent_sign`] with the agent's audit entries naming `label`
    /// (the passport agent: the session or job run that asked, when the
    /// key is held at the workspace level). The grant check is `who`'s,
    /// never `label`'s.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_sign_as(
        &self,
        secret_id: &str,
        who: &Requester,
        label: &str,
        key_blob: &[u8],
        data: &[u8],
        flags: u32,
        host_fp: Option<&str>,
    ) -> Result<Vec<u8>> {
        let r = match self.resolve_inner(&Selector::Id(secret_id.to_string()), Use::Agent(host_fp), who) {
            Ok(r) => r,
            Err(e) => {
                // resolve_inner's own deny row names `who`; this one names
                // the connection that asked.
                if label != who.label() {
                    self.agent_note_as(label, Some(secret_id), None, &format!("deny:{}", e.code), host_fp);
                }
                return Err(e);
            }
        };
        let v = Some(r.version);
        if r.meta.kind != Kind::SshKey {
            return Err(self.agent_refused(secret_id, v, label, "delivery_not_for_kind", host_fp));
        }
        let parsed = AgentKey::parse(r.value.expose());
        drop(r);
        let key = match parsed {
            Ok(k) => k,
            Err(e) => {
                self.agent_note_as(label, Some(secret_id), v, &format!("deny:{}", e.code), host_fp);
                return Err(e);
            }
        };
        if key.public_blob() != key_blob {
            return Err(self.agent_refused(secret_id, v, label, "key_changed", host_fp));
        }
        match key.sign(data, flags) {
            Ok(sig) => {
                self.agent_note_as(label, Some(secret_id), v, "ok", host_fp);
                Ok(sig)
            }
            Err(e) => {
                self.agent_note_as(label, Some(secret_id), v, &format!("deny:{}", e.code), host_fp);
                Err(e)
            }
        }
    }

    fn agent_refused(&self, secret_id: &str, version: Option<u32>, label: &str, code: &'static str, host_fp: Option<&str>) -> VaultError {
        self.agent_note_as(label, Some(secret_id), version, &format!("deny:{code}"), host_fp);
        VaultError::forbidden(code, "the agent won't sign with that key")
    }

    /// One agent audit entry, rolled up (so a client hammering a refusal
    /// can't flood the audit chain; the roll-up itself caps its distinct
    /// keys): action `sign`, outcome `ok` or `deny:<code>` (`forwarded`,
    /// `rate_limited`, `not_granted`, …), the session as consumer,
    /// `ssh:<host-key fp>` as host when known.
    pub fn agent_note(&self, secret_id: Option<&str>, version: Option<u32>, who: &Requester, outcome: &str, host_fp: Option<&str>) {
        self.agent_note_as(&who.label(), secret_id, version, outcome, host_fp)
    }

    /// [`Self::agent_note`] under the caller's label (the passport agent's
    /// connection: `session:<ws>/<sid>`, `job:<ws>/<name>`, or
    /// `ssh-agent:no-identity` for a process that is no agent's).
    pub fn agent_note_as(&self, label: &str, secret_id: Option<&str>, version: Option<u32>, outcome: &str, host_fp: Option<&str>) {
        let label = label.to_string();
        let mut e = Entry::new("sign", &label, outcome).consumer(label.clone());
        if let Some(id) = secret_id {
            e = e.secret(id, version);
        }
        if let Some(fp) = host_fp {
            e = e.host(format!("ssh:{fp}"));
        }
        self.rollups.lock().add(&e);
    }

    /// Every active ssh key's public half (the managed ssh config's
    /// `IdentityFile` stubs): (secret id, public blob). Public data only;
    /// blobs come from the cache, values are decrypted only for a (secret,
    /// version) not seen before; nothing is audited (no key is used).
    pub fn ssh_public_blobs(&self) -> Result<Vec<(String, Vec<u8>)>> {
        // (secret id, version, cached blob: None = not read yet).
        type Known = (String, u32, Option<Option<Vec<u8>>>);
        let mut known: Vec<Known> = vec![];
        let mut fresh: Vec<(usize, SecretBytes)> = vec![];
        {
            let keys = self.keys.read();
            let conn = self.conn.lock();
            let rows: Vec<(SecretRow, Vec<u8>)> = {
                let mut st = conn.prepare("SELECT * FROM secret WHERE namespace = 'user' AND status = 'active' AND kind = 'ssh_key'")?;
                let it = st.query_map([], |r| Ok(read_secret_raw(r)))?;
                let mut v = vec![];
                for r in it {
                    v.extend(tolerate(r)?);
                }
                v
            };
            for (row, mac) in rows {
                if !row_mac_ok(&keys.row, &row, &mac) {
                    continue;
                }
                let m = &row.meta;
                let version = m.latest_version;
                let cached = blobs().lock().get(&(m.id.clone(), version)).cloned();
                if cached.is_none() {
                    let Ok(v) = self.decrypt_version(&conn, &keys, m, version) else { continue };
                    fresh.push((known.len(), v));
                }
                known.push((m.id.clone(), version, cached));
            }
        }
        for (i, v) in fresh {
            let blob = AgentKey::parse(v.expose()).ok().map(|k| k.public_blob());
            drop(v);
            let (id, version, slot) = &mut known[i];
            let mut c = blobs().lock();
            if c.len() >= BLOB_CACHE_MAX {
                c.clear();
            }
            c.insert((id.clone(), *version), blob.clone());
            *slot = Some(blob);
        }
        Ok(known.into_iter().filter_map(|(id, _, b)| b.flatten().map(|b| (id, b))).collect())
    }

    /// The last signature an ssh key made (`k2 vault ssh-key list`): when,
    /// for whom, and the host key when the client said it. Signatures are
    /// rolled up and written within a minute; `None`: never.
    pub fn agent_last_sign(&self, secret_id: &str) -> Result<Option<(String, String, Option<String>)>> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT ts, actor, target_host FROM audit WHERE secret_id = ?1 AND action = 'sign' AND outcome = 'ok' ORDER BY seq DESC LIMIT 1",
                params![secret_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    /// `k2 vault public-key NAME`: the `.pub` line of an ssh key `actor`
    /// can see, and its `SHA256:` fingerprint. Works for any OpenSSH key
    /// (a passphrase key's public half is stored in the clear) and RSA PEM.
    pub fn agent_public_key(&self, sel: &Selector, actor: &Actor) -> Result<(SecretMeta, String, String)> {
        let m = self.meta_inner(sel, actor)?;
        if m.kind != Kind::SshKey {
            return Err(VaultError::bad_request("not_an_ssh_key", "public-key is for ssh keys (--kind ssh_key)"));
        }
        if m.status == SecretStatus::Destroyed {
            return Err(VaultError::conflict("secret_destroyed", "that secret was destroyed"));
        }
        let v = {
            let keys = self.keys.read();
            let conn = self.conn.lock();
            self.decrypt_version(&conn, &keys, &m, m.latest_version)?
        };
        let (line, fp) = crate::ssh_agent::public_of(v.expose(), &m.name)?;
        drop(v);
        self.rollups.lock().add(&Entry::new("public_key", &actor.stamp(), "ok").secret(&m.id, Some(m.latest_version)));
        Ok((m, line, fp))
    }
}

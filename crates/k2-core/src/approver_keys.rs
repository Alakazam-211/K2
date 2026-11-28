//! Phone approver keys and ON from a phone (agent-access-signed-on-v1,
//! 0.46.20; migration 0344).
//!
//! A person imports their paired phone's two Secure Enclave keys at their
//! own desktop login (k2-daemon `agent_access::keys`): the Face ID key
//! (`biometric`) and the passcode key (`credential`). Only a biometric key
//! ever approves turning one of an agent's permissions ON from that phone.
//!
//! A key lives only while all of these hold ([`still_live`]):
//! - its person is still the same login (the stable id, not the name);
//! - that login is an enabled Owner or Admin (a Member turns nothing on);
//! - the phone it came from is still paired (a live device session with
//!   that install id).
//!
//! [`prune`] deletes every key that no longer passes. It runs whenever a
//! login's sessions end (`connect_users::logins_ended`: unpair, removal,
//! a role change, a disable, a password change), and again before any key
//! is listed or used, so a key never outlives its phone or its person.
//!
//! The daemon is the relying party for kind `k2.agent.access`: it issues
//! the payload, keeps the request here ([`OnRequest`]) beside the carrier's
//! `approval_requests` row, and applies the change only after it verified
//! the signature itself. Nonces are burned here ([`burn_nonce`]).

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;

pub const KIND_BIOMETRIC: &str = "biometric";
pub const KIND_CREDENTIAL: &str = "credential";

/// One enrolled key. `spki` is the public key's DER.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproverKey {
    pub key_id: String,
    pub person_id: String,
    pub person_login: String,
    pub device_id: String,
    pub kind: String,
    #[serde(skip)]
    pub spki: Vec<u8>,
    pub attest_format: String,
    pub attest_env: String,
    pub attested_at: i64,
    pub added_at: i64,
}

const KEY_COLS: &str = "key_id, person_id, person_login, device_id, kind, spki, attest_format, attest_env, attested_at, added_at";

fn key_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ApproverKey> {
    Ok(ApproverKey {
        key_id: r.get(0)?,
        person_id: r.get(1)?,
        person_login: r.get(2)?,
        device_id: r.get(3)?,
        kind: r.get(4)?,
        spki: r.get(5)?,
        attest_format: r.get(6)?,
        attest_env: r.get(7)?,
        attested_at: r.get(8)?,
        added_at: r.get(9)?,
    })
}

fn db(e: impl std::fmt::Display) -> String {
    format!("approver key store: {e}")
}

/// Store a phone's keys (one enrolment), all or none. A key already
/// enrolled (by anyone) is refused: `Err` starts `key_already_enrolled`.
/// The same phone enrolling again replaces its earlier keys.
pub fn add(conn: &Connection, keys: &[ApproverKey]) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(db)?;
    for k in keys {
        tx.execute("DELETE FROM approver_keys WHERE person_id = ?1 AND device_id = ?2", params![k.person_id, k.device_id])
            .map_err(db)?;
    }
    for k in keys {
        let taken: Option<String> =
            tx.query_row("SELECT person_login FROM approver_keys WHERE key_id = ?1", params![k.key_id], |r| r.get(0)).optional().map_err(db)?;
        if taken.is_some() {
            return Err(format!("key_already_enrolled: key {} is already enrolled", k.key_id));
        }
        tx.execute(
            &format!("INSERT INTO approver_keys ({KEY_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"),
            params![k.key_id, k.person_id, k.person_login, k.device_id, k.kind, k.spki, k.attest_format, k.attest_env, k.attested_at, k.added_at],
        )
        .map_err(db)?;
    }
    tx.commit().map_err(db)
}

/// Every key, by person then device.
pub fn all(conn: &Connection) -> Result<Vec<ApproverKey>, String> {
    let mut st = conn.prepare(&format!("SELECT {KEY_COLS} FROM approver_keys ORDER BY person_login, device_id, kind")).map_err(db)?;
    let rows = st.query_map([], key_row).map_err(db)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
}

/// One person's keys.
pub fn for_person(conn: &Connection, person_id: &str) -> Result<Vec<ApproverKey>, String> {
    let mut st = conn.prepare(&format!("SELECT {KEY_COLS} FROM approver_keys WHERE person_id = ?1 ORDER BY device_id, kind")).map_err(db)?;
    let rows = st.query_map(params![person_id], key_row).map_err(db)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
}

/// The biometric keys a person enrolled from one phone: the only keys an
/// ON asked from that phone accepts (never a passcode key).
pub fn biometric_keys(conn: &Connection, person_id: &str, device_id: &str) -> Result<Vec<ApproverKey>, String> {
    let mut st = conn
        .prepare(&format!("SELECT {KEY_COLS} FROM approver_keys WHERE person_id = ?1 AND device_id = ?2 AND kind = 'biometric' ORDER BY key_id"))
        .map_err(db)?;
    let rows = st.query_map(params![person_id, device_id], key_row).map_err(db)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db)
}

pub fn get(conn: &Connection, key_id: &str) -> Result<Option<ApproverKey>, String> {
    conn.query_row(&format!("SELECT {KEY_COLS} FROM approver_keys WHERE key_id = ?1"), params![key_id], key_row).optional().map_err(db)
}

/// Remove one key and its phone's other key with it (a phone enrols as a
/// pair). Returns how many rows went.
pub fn remove(conn: &Connection, key_id: &str) -> Result<usize, String> {
    let Some(k) = get(conn, key_id)? else { return Ok(0) };
    let n = conn.execute("DELETE FROM approver_keys WHERE person_id = ?1 AND device_id = ?2", params![k.person_id, k.device_id]).map_err(db)?;
    cancel_pending(conn, &k.person_id, &k.device_id, now_secs())?;
    Ok(n)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A phone's keys are gone: its waiting ON requests end (`refused`) and
/// the carrier's rows turn `cancelled`, so the phone stops showing them.
/// Returns how many requests ended.
pub fn cancel_pending(conn: &Connection, person_id: &str, device_id: &str, now: i64) -> Result<usize, String> {
    conn.execute(
        "UPDATE approval_requests SET state = 'cancelled', answered_at = ?3 WHERE state = 'waiting' AND id IN \
         (SELECT request_id FROM agent_access_on_requests WHERE person_id = ?1 AND device_id = ?2 AND state = 'waiting')",
        params![person_id, device_id, now],
    )
    .map_err(db)?;
    conn.execute(
        "UPDATE agent_access_on_requests SET state = 'refused', finished_at = ?3 WHERE person_id = ?1 AND device_id = ?2 AND state = 'waiting'",
        params![person_id, device_id, now],
    )
    .map_err(db)
}

/// Delete every key `keep` says no to. Returns the deleted keys.
pub fn prune_with(conn: &Connection, keep: &mut dyn FnMut(&ApproverKey) -> bool) -> Result<Vec<ApproverKey>, String> {
    let mut gone = Vec::new();
    for k in all(conn)? {
        if !keep(&k) {
            conn.execute("DELETE FROM approver_keys WHERE key_id = ?1", params![k.key_id]).map_err(db)?;
            cancel_pending(conn, &k.person_id, &k.device_id, now_secs())?;
            gone.push(k);
        }
    }
    Ok(gone)
}

/// The live facts about one login a key depends on.
struct LoginFacts {
    id: Option<String>,
    admin: bool,
    devices: Vec<String>,
}

fn facts(login: &str) -> LoginFacts {
    let id = crate::connect_users::user_uuid(login).ok().flatten();
    let admin = crate::connect_users::is_active_owner_or_admin(login);
    let devices = crate::connect_users::device_sessions(Some(login))
        .map(|v| v.into_iter().map(|d| d.device_id).collect())
        .unwrap_or_default();
    LoginFacts { id, admin, devices }
}

/// Does this key still pass (the module doc's three rules)?
pub fn still_live(k: &ApproverKey) -> bool {
    let f = facts(&k.person_login);
    f.id.as_deref() == Some(k.person_id.as_str()) && f.admin && f.devices.iter().any(|d| d == &k.device_id)
}

/// Delete every key whose person, role or phone is gone (the module doc).
pub fn prune(conn: &Connection) -> Result<Vec<ApproverKey>, String> {
    let mut seen: HashMap<String, LoginFacts> = HashMap::new();
    prune_with(conn, &mut |k| {
        let f = seen.entry(k.person_login.clone()).or_insert_with(|| facts(&k.person_login));
        f.id.as_deref() == Some(k.person_id.as_str()) && f.admin && f.devices.iter().any(|d| d == &k.device_id)
    })
}

/// [`prune`] on the shared database, from `connect_users` when a login's
/// sessions end. Waits at most a few seconds for the database (a caller
/// that already holds it is never deadlocked: the next read prunes).
pub fn prune_now() {
    let Some(shared) = crate::db::try_shared() else { return };
    let Some(conn) = shared.try_lock_for(std::time::Duration::from_secs(5)) else {
        crate::log_debug!("[approver_keys] prune skipped: the database is busy (the next read prunes)");
        return;
    };
    match prune(&conn) {
        Ok(gone) if !gone.is_empty() => {
            for k in &gone {
                crate::auth_audit::record(&crate::auth_audit::AuditEvent::new(
                    "approver-key-deleted",
                    &format!("login:{}", k.person_login),
                    format!("key {} ({}) of device {}: its phone, login or role is gone", k.key_id, k.kind, k.device_id),
                    "-",
                    "-",
                    "daemon",
                ));
            }
        }
        Ok(_) => {}
        Err(e) => crate::log_debug!("[approver_keys] prune: {e}"),
    }
}

// ── ON requests (the daemon as relying party) ──────────────────────

/// Where an ON request stands.
pub mod state {
    pub const WAITING: &str = "waiting";
    pub const APPLIED: &str = "applied";
    pub const REFUSED: &str = "refused";
    pub const DECLINED: &str = "declined";
    pub const EXPIRED: &str = "expired";
}

/// One ON request the daemon issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnRequest {
    pub request_id: String,
    pub person_id: String,
    pub person_login: String,
    pub device_id: String,
    pub workspace_id: String,
    pub toggle: String,
    pub core: Option<String>,
    pub nonce: String,
    pub state: String,
    pub key_id: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

const REQ_COLS: &str = "request_id, person_id, person_login, device_id, workspace_id, toggle, core, nonce, state, key_id, created_at, finished_at";

fn req_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OnRequest> {
    Ok(OnRequest {
        request_id: r.get(0)?,
        person_id: r.get(1)?,
        person_login: r.get(2)?,
        device_id: r.get(3)?,
        workspace_id: r.get(4)?,
        toggle: r.get(5)?,
        core: r.get(6)?,
        nonce: r.get(7)?,
        state: r.get(8)?,
        key_id: r.get(9)?,
        created_at: r.get(10)?,
        finished_at: r.get(11)?,
    })
}

pub fn insert_request(conn: &Connection, r: &OnRequest) -> Result<(), String> {
    conn.execute(
        &format!("INSERT INTO agent_access_on_requests ({REQ_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'waiting', NULL, ?9, NULL)"),
        params![r.request_id, r.person_id, r.person_login, r.device_id, r.workspace_id, r.toggle, r.core, r.nonce, r.created_at],
    )
    .map_err(db)?;
    Ok(())
}

pub fn get_request(conn: &Connection, request_id: &str) -> Result<Option<OnRequest>, String> {
    conn.query_row(&format!("SELECT {REQ_COLS} FROM agent_access_on_requests WHERE request_id = ?1"), params![request_id], req_row)
        .optional()
        .map_err(db)
}

/// Turn a waiting request final (compare-and-set on `waiting`). False when
/// it already was final.
pub fn finish_request(conn: &Connection, request_id: &str, to: &str, key_id: Option<&str>, now: i64) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE agent_access_on_requests SET state = ?2, key_id = ?3, finished_at = ?4 WHERE request_id = ?1 AND state = 'waiting'",
            params![request_id, to, key_id, now],
        )
        .map_err(db)?;
    Ok(n == 1)
}

/// Burn a nonce. False when it was already burned.
pub fn burn_nonce(conn: &Connection, nonce: &str, request_id: &str, now: i64) -> Result<bool, String> {
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO agent_access_used_nonces (nonce, request_id, used_at) VALUES (?1, ?2, ?3)",
            params![nonce, request_id, now],
        )
        .map_err(db)?;
    Ok(n == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str, person: &str, device: &str, kind: &str) -> ApproverKey {
        ApproverKey {
            key_id: id.to_string(),
            person_id: format!("id-{person}"),
            person_login: person.to_string(),
            device_id: device.to_string(),
            kind: kind.to_string(),
            spki: vec![1, 2, 3],
            attest_format: "apple-app-attest".into(),
            attest_env: "production".into(),
            attested_at: 10,
            added_at: 11,
        }
    }

    fn conn() -> Connection {
        let c = Connection::open_in_memory().expect("db");
        crate::db::run_migrations(&c).expect("migrations");
        c
    }

    #[test]
    fn a_phone_enrols_as_a_pair_and_again_replaces_it() {
        let c = conn();
        add(&c, &[key("a1", "ann", "d1", KIND_BIOMETRIC), key("a2", "ann", "d1", KIND_CREDENTIAL)]).expect("add");
        assert_eq!(for_person(&c, "id-ann").expect("list").len(), 2);
        assert_eq!(biometric_keys(&c, "id-ann", "d1").expect("bio").iter().map(|k| k.key_id.as_str()).collect::<Vec<_>>(), ["a1"]);
        // Never the passcode key, and never another phone's.
        assert!(biometric_keys(&c, "id-ann", "d2").expect("bio").is_empty());
        add(&c, &[key("b1", "ann", "d1", KIND_BIOMETRIC), key("b2", "ann", "d1", KIND_CREDENTIAL)]).expect("again");
        let ids: Vec<String> = for_person(&c, "id-ann").expect("list").into_iter().map(|k| k.key_id).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"b1".to_string()) && ids.contains(&"b2".to_string()), "{ids:?}");
    }

    #[test]
    fn a_key_someone_else_enrolled_is_refused_and_nothing_is_stored() {
        let c = conn();
        add(&c, &[key("k1", "ann", "d1", KIND_BIOMETRIC)]).expect("add");
        let e = add(&c, &[key("k9", "bob", "d7", KIND_CREDENTIAL), key("k1", "bob", "d7", KIND_BIOMETRIC)]).expect_err("taken");
        assert!(e.starts_with("key_already_enrolled"), "{e}");
        assert!(for_person(&c, "id-bob").expect("list").is_empty(), "all or none");
    }

    #[test]
    fn remove_takes_the_phone_pair_and_prune_deletes_what_keep_refuses() {
        let c = conn();
        add(&c, &[key("a1", "ann", "d1", KIND_BIOMETRIC), key("a2", "ann", "d1", KIND_CREDENTIAL)]).expect("add");
        add(&c, &[key("c1", "cat", "d3", KIND_BIOMETRIC)]).expect("add");
        assert_eq!(remove(&c, "a2").expect("remove"), 2);
        assert_eq!(remove(&c, "a2").expect("again"), 0);
        let gone = prune_with(&c, &mut |k| k.person_login != "cat").expect("prune");
        assert_eq!(gone.iter().map(|k| k.key_id.as_str()).collect::<Vec<_>>(), ["c1"]);
        assert!(all(&c).expect("all").is_empty());
    }

    #[test]
    fn removing_a_phones_keys_ends_its_waiting_requests() {
        let c = conn();
        add(&c, &[key("a1", "ann", "d1", KIND_BIOMETRIC), key("a2", "ann", "d1", KIND_CREDENTIAL)]).expect("add");
        let r = OnRequest {
            request_id: "ap_00000000000000aa".into(),
            person_id: "id-ann".into(),
            person_login: "ann".into(),
            device_id: "d1".into(),
            workspace_id: "w1".into(),
            toggle: "agents_hire".into(),
            core: None,
            nonce: "000000000000000000000000000000aa".into(),
            state: state::WAITING.into(),
            key_id: None,
            created_at: 5,
            finished_at: None,
        };
        insert_request(&c, &r).expect("insert");
        assert_eq!(remove(&c, "a1").expect("remove"), 2);
        assert_eq!(get_request(&c, &r.request_id).expect("get").expect("row").state, state::REFUSED);
    }

    #[test]
    fn a_request_finishes_once_and_a_nonce_burns_once() {
        let c = conn();
        let r = OnRequest {
            request_id: "ap_0123456789abcdef".into(),
            person_id: "id-ann".into(),
            person_login: "ann".into(),
            device_id: "d1".into(),
            workspace_id: "w1".into(),
            toggle: "agents_hire".into(),
            core: None,
            nonce: "00112233445566778899aabbccddeeff".into(),
            state: state::WAITING.into(),
            key_id: None,
            created_at: 5,
            finished_at: None,
        };
        insert_request(&c, &r).expect("insert");
        assert_eq!(get_request(&c, &r.request_id).expect("get").expect("row"), r);
        assert!(finish_request(&c, &r.request_id, state::APPLIED, Some("a1"), 9).expect("finish"));
        assert!(!finish_request(&c, &r.request_id, state::APPLIED, Some("a1"), 9).expect("again"), "final once");
        assert!(burn_nonce(&c, &r.nonce, &r.request_id, 9).expect("burn"));
        // A phone's keys going ends its waiting requests (this one is final).
        assert_eq!(cancel_pending(&c, "id-ann", "d1", 10).expect("cancel"), 0);
        assert!(!burn_nonce(&c, &r.nonce, &r.request_id, 9).expect("burn again"), "a nonce burns once");
    }
}

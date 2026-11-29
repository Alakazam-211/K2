//! The user store's side of the Supabase-compatible data layer
//! (prd-app-supabase-compat-v1 §5.3, §5.4, §6.1; lane A).
//!
//! - **Metadata.** Two JSON objects per App user: `app_metadata` (the
//!   owner, the App's agent or the server key set it; never the user) and
//!   `user_metadata` (the user may set it). 16 KiB each. Both go into the
//!   claims and into `auth.users`. `app_metadata` is each App's own (table
//!   `app_user_metadata`, one row per App and person): what one App wrote
//!   never reaches another App's claims, since an App's row rules may trust
//!   it (`app_metadata.role`). `user_metadata` is the person's (a column on
//!   `principals`), the same in every App they belong to.
//! - **The App's users, as `auth.users` sees them** ([`app_users`]): every
//!   principal with a grant for the App, enabled or not (a disabled one is
//!   banned), with its email, metadata, App role and last sign-in.
//! - **Identity links** (§6.1): the pair (issuer, `sub`) a third-party token
//!   carried the first time it was matched to a user of an App. A later
//!   mismatch is refused; `k2 app identity unlink` clears it.
//!
//! The store stays the source of truth (R1): Postgres gets a projection.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most a metadata object may hold, serialized (16 KiB, §5.3).
pub const METADATA_MAX_BYTES: usize = 16 * 1024;

pub(super) fn ensure_schema(conn: &Connection) -> Result<(), String> {
    // Additive, like `full_name`: an older K2 ignores the columns.
    let _ = conn.execute("ALTER TABLE principals ADD COLUMN app_metadata TEXT", []);
    let _ = conn.execute("ALTER TABLE principals ADD COLUMN user_metadata TEXT", []);
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS identity_links (
            app_service TEXT NOT NULL,
            issuer TEXT NOT NULL,
            sub TEXT NOT NULL,
            principal_id TEXT NOT NULL REFERENCES principals(id) ON DELETE CASCADE,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (app_service, issuer, sub),
            UNIQUE (app_service, issuer, principal_id)
         );",
    )
    .map_err(|e| format!("skin.db identity_links: {e}"))?;
    ensure_app_metadata_table(conn)
}

/// `app_user_metadata`: each App's `app_metadata` for one person. Made
/// once. At that moment the per-person object 0.46.18 kept
/// (`principals.app_metadata`, no longer read) moves to the person's App
/// only when they belong to exactly one App: there it was that App's. For
/// someone in more than one App, nobody can tell which App wrote it, so it
/// moves nowhere (it never spreads from one App to another); those App and
/// person pairs are kept in `app_metadata_not_moved` for a one-time owner
/// notice ([`unmoved_metadata_to_notice`]). A person who joins an App later
/// starts with none there. Additive: an older K2 ignores both tables and
/// reads the column as before.
fn ensure_app_metadata_table(conn: &Connection) -> Result<(), String> {
    let had = conn
        .query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'app_user_metadata'", [], |_| Ok(()))
        .optional()
        .map_err(|e| format!("skin.db app_user_metadata: {e}"))?
        .is_some();
    if had {
        return Ok(());
    }
    let made = conn.execute_batch(
        "SAVEPOINT app_user_metadata_made;
         CREATE TABLE IF NOT EXISTS app_user_metadata (
            app_service TEXT NOT NULL,
            principal_id TEXT NOT NULL REFERENCES principals(id) ON DELETE CASCADE,
            app_metadata TEXT NOT NULL,
            PRIMARY KEY (app_service, principal_id)
         );
         CREATE TABLE IF NOT EXISTS app_metadata_not_moved (
            app_service TEXT NOT NULL,
            principal_id TEXT NOT NULL REFERENCES principals(id) ON DELETE CASCADE,
            noticed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (app_service, principal_id)
         );
         INSERT OR IGNORE INTO app_user_metadata (app_service, principal_id, app_metadata)
            SELECT g.target_id, p.id, p.app_metadata
              FROM grants g JOIN principals p ON p.id = g.subject_id
             WHERE g.subject_kind = 'principal' AND g.kind = 'app'
               AND p.app_metadata IS NOT NULL AND trim(p.app_metadata) NOT IN ('', '{}')
               AND (SELECT count(DISTINCT g2.target_id) FROM grants g2
                     WHERE g2.subject_kind = 'principal' AND g2.subject_id = p.id AND g2.kind = 'app') = 1;
         INSERT OR IGNORE INTO app_metadata_not_moved (app_service, principal_id)
            SELECT g.target_id, p.id
              FROM grants g JOIN principals p ON p.id = g.subject_id
             WHERE g.subject_kind = 'principal' AND g.kind = 'app'
               AND p.app_metadata IS NOT NULL AND trim(p.app_metadata) NOT IN ('', '{}')
               AND (SELECT count(DISTINCT g2.target_id) FROM grants g2
                     WHERE g2.subject_kind = 'principal' AND g2.subject_id = p.id AND g2.kind = 'app') > 1;
         RELEASE app_user_metadata_made;",
    );
    if let Err(e) = made {
        let _ = conn.execute_batch("ROLLBACK TO app_user_metadata_made; RELEASE app_user_metadata_made;");
        return Err(format!("skin.db app_user_metadata: {e}"));
    }
    Ok(())
}

/// One App and person whose 0.46.18 `app_metadata` wasn't moved (they
/// belong to more than one App) and whose owner hasn't been told yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmovedMetadata {
    pub app_service: String,
    pub principal_id: String,
    pub username: String,
}

/// The pairs the owner hasn't been told about yet, by App then username.
pub fn unmoved_metadata_to_notice() -> Result<Vec<UnmovedMetadata>, String> {
    super::with_conn(|c| {
        let mut st = c
            .prepare(
                "SELECT n.app_service, n.principal_id, p.username FROM app_metadata_not_moved n
                   JOIN principals p ON p.id = n.principal_id
                  WHERE n.noticed = 0 ORDER BY n.app_service, p.username",
            )
            .map_err(|e| format!("app_metadata_not_moved: {e}"))?;
        let rows = st
            .query_map([], |r| Ok(UnmovedMetadata { app_service: r.get(0)?, principal_id: r.get(1)?, username: r.get(2)? }))
            .map_err(|e| format!("app_metadata_not_moved: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("app_metadata_not_moved: {e}"))
    })
}

/// The owner was told about these pairs: never again.
pub fn mark_unmoved_metadata_noticed(pairs: &[UnmovedMetadata]) -> Result<(), String> {
    super::with_conn(|c| {
        for p in pairs {
            c.execute(
                "UPDATE app_metadata_not_moved SET noticed = 1 WHERE app_service = ?1 AND principal_id = ?2",
                params![p.app_service, p.principal_id],
            )
            .map_err(|e| format!("app_metadata_not_moved: {e}"))?;
        }
        Ok(())
    })
}

/// Tests: a pair as the one-time move records it.
#[doc(hidden)]
pub fn record_unmoved_metadata_for_tests(app_service: &str, principal_id: &str) -> Result<(), String> {
    super::with_conn(|c| {
        c.execute("INSERT OR IGNORE INTO app_metadata_not_moved (app_service, principal_id) VALUES (?1, ?2)", params![app_service, principal_id])
            .map(|_| ())
            .map_err(|e| format!("app_metadata_not_moved: {e}"))
    })
}

/// One user of one App, as the claims and `auth.users` see them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUser {
    pub id: String,
    pub username: String,
    pub email: Option<String>,
    pub full_name: Option<String>,
    /// The App grant is enabled (a disabled user is banned in `auth.users`
    /// and refused on every door).
    pub enabled: bool,
    pub created_at: i64,
    /// The newest session the user signed in with (any App), if any.
    pub last_sign_in_at: Option<i64>,
    /// The App role's name, if the grant has one.
    pub role_name: Option<String>,
    pub app_metadata: Value,
    pub user_metadata: Value,
}

fn json_object(raw: Option<String>) -> Value {
    raw.and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

const APP_USER_SELECT: &str = "SELECT p.id, p.username, p.email, p.full_name, g.enabled, p.created_at,
        (SELECT max(t.created_at) FROM tokens t WHERE t.principal_id = p.id AND t.session = 1),
        r.name,
        (SELECT m.app_metadata FROM app_user_metadata m WHERE m.app_service = g.target_id AND m.principal_id = p.id),
        p.user_metadata
     FROM grants g
     JOIN principals p ON p.id = g.subject_id
     LEFT JOIN roles r ON r.id = g.role_id
     WHERE g.subject_kind = 'principal' AND g.kind = 'app' AND g.target_id = ?1";

fn app_user_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AppUser> {
    Ok(AppUser {
        id: r.get(0)?,
        username: r.get(1)?,
        email: r.get::<_, Option<String>>(2)?.filter(|e| !e.trim().is_empty()),
        full_name: r.get(3)?,
        enabled: r.get::<_, i64>(4)? != 0,
        created_at: r.get(5)?,
        last_sign_in_at: r.get(6)?,
        role_name: r.get(7)?,
        app_metadata: json_object(r.get(8)?),
        user_metadata: json_object(r.get(9)?),
    })
}

/// Every user of the App whose published service is `service_id` (its
/// grant's target), enabled or not, by id.
pub fn app_users(service_id: &str) -> Result<Vec<AppUser>, String> {
    super::with_conn(|c| app_users_in(c, service_id))
}

pub fn app_users_in(c: &Connection, service_id: &str) -> Result<Vec<AppUser>, String> {
    let mut st = c.prepare(&format!("{APP_USER_SELECT} ORDER BY p.id")).map_err(|e| format!("app users: {e}"))?;
    let rows = st.query_map(params![service_id], app_user_row).map_err(|e| format!("app users: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("app users: {e}"))
}

/// The App user with this id, if the principal has a grant for the App.
pub fn app_user(service_id: &str, principal_id: &str) -> Result<Option<AppUser>, String> {
    super::with_conn(|c| {
        c.query_row(&format!("{APP_USER_SELECT} AND p.id = ?2"), params![service_id, principal_id], app_user_row)
            .optional()
            .map_err(|e| format!("app user: {e}"))
    })
}

/// The App user whose email is `email` (lower-cased match, §6.1).
pub fn app_user_by_email(service_id: &str, email: &str) -> Result<Option<AppUser>, String> {
    let e = email.trim().to_lowercase();
    if e.is_empty() {
        return Ok(None);
    }
    super::with_conn(|c| {
        c.query_row(&format!("{APP_USER_SELECT} AND lower(trim(p.email)) = ?2"), params![service_id, e], app_user_row)
            .optional()
            .map_err(|e| format!("app user: {e}"))
    })
}

/// Check one metadata object: a JSON object, at most [`METADATA_MAX_BYTES`].
pub fn metadata_problem(v: &Value) -> Option<String> {
    if !v.is_object() {
        return Some("metadata must be a JSON object".into());
    }
    let n = serde_json::to_string(v).map(|s| s.len()).unwrap_or(usize::MAX);
    (n > METADATA_MAX_BYTES).then(|| format!("metadata is {n} bytes; at most {METADATA_MAX_BYTES}"))
}

/// Replace a user's `app_metadata` for the App whose service is
/// `service_id` (that App's only) and/or their `user_metadata` (each `None`
/// = keep). Refuses a value that isn't an object or is too big. Returns
/// whether the user exists.
pub fn set_metadata(service_id: &str, principal_id: &str, app: Option<&Value>, user: Option<&Value>) -> Result<bool, String> {
    for v in [app, user].into_iter().flatten() {
        if let Some(p) = metadata_problem(v) {
            return Err(p);
        }
    }
    super::with_conn(|c| {
        let exists = c
            .query_row("SELECT 1 FROM principals WHERE id = ?1", params![principal_id], |_| Ok(()))
            .optional()
            .map_err(|e| format!("metadata: {e}"))?
            .is_some();
        if !exists {
            return Ok(false);
        }
        if let Some(v) = app {
            if service_id.trim().is_empty() {
                return Err("app_metadata belongs to one App: name it".into());
            }
            set_app_metadata_in(c, service_id, principal_id, &v.to_string())?;
        }
        if let Some(v) = user {
            c.execute("UPDATE principals SET user_metadata = ?2 WHERE id = ?1", params![principal_id, v.to_string()])
                .map_err(|e| format!("metadata: {e}"))?;
        }
        Ok(true)
    })
}

/// Write one App's `app_metadata` for a person (the row is replaced):
/// `json` is the object's text, already checked.
pub(crate) fn set_app_metadata_in(c: &Connection, service_id: &str, principal_id: &str, json: &str) -> Result<(), String> {
    c.execute(
        "INSERT INTO app_user_metadata (app_service, principal_id, app_metadata) VALUES (?1, ?2, ?3)
         ON CONFLICT (app_service, principal_id) DO UPDATE SET app_metadata = excluded.app_metadata",
        params![service_id, principal_id, json],
    )
    .map(|_| ())
    .map_err(|e| format!("metadata: {e}"))
}

/// One App's `app_metadata` for a person, as stored (`None`: none yet).
pub(crate) fn app_metadata_text_in(c: &Connection, service_id: &str, principal_id: &str) -> Result<Option<String>, String> {
    c.query_row("SELECT app_metadata FROM app_user_metadata WHERE app_service = ?1 AND principal_id = ?2", params![service_id, principal_id], |r| r.get(0))
        .optional()
        .map_err(|e| format!("metadata: {e}"))
}

/// What [`match_identity`] decided for a third-party token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkOutcome {
    /// Matched and (on a first match) recorded.
    Ok { first: bool },
    /// The `sub` is recorded for another user of this App, or this user
    /// already has another `sub` from this issuer (§6.1).
    Changed { recorded_principal: Option<String>, recorded_sub: Option<String> },
}

/// §6.1: the token's (issuer, `sub`) against the user its email mapped to.
/// First match: recorded. Later: must be the same pair.
pub fn match_identity(service_id: &str, issuer: &str, sub: &str, principal_id: &str, now: i64) -> Result<LinkOutcome, String> {
    super::with_conn(|c| {
        let by_sub: Option<String> = c
            .query_row(
                "SELECT principal_id FROM identity_links WHERE app_service = ?1 AND issuer = ?2 AND sub = ?3",
                params![service_id, issuer, sub],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("identity link: {e}"))?;
        let by_user: Option<String> = c
            .query_row(
                "SELECT sub FROM identity_links WHERE app_service = ?1 AND issuer = ?2 AND principal_id = ?3",
                params![service_id, issuer, principal_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("identity link: {e}"))?;
        match (by_sub, by_user) {
            (Some(p), Some(s)) if p == principal_id && s == sub => Ok(LinkOutcome::Ok { first: false }),
            (None, None) => {
                c.execute(
                    "INSERT INTO identity_links (app_service, issuer, sub, principal_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![service_id, issuer, sub, principal_id, now],
                )
                .map_err(|e| format!("identity link: {e}"))?;
                Ok(LinkOutcome::Ok { first: true })
            }
            (p, s) => Ok(LinkOutcome::Changed { recorded_principal: p, recorded_sub: s }),
        }
    })
}

/// The App a session pass was minted for (`tokens.app_service_id`).
pub fn pass_app_service(token_id: &str) -> Result<Option<String>, String> {
    super::with_conn(|c| {
        c.query_row("SELECT app_service_id FROM tokens WHERE id = ?1", params![token_id], |r| r.get::<_, Option<String>>(0))
            .optional()
            .map(Option::flatten)
            .map_err(|e| format!("pass app: {e}"))
    })
}

/// `k2 app identity unlink <app> <user>`: forget the user's recorded
/// pairs for this App (every issuer). Returns how many.
pub fn unlink(service_id: &str, principal_id: &str) -> Result<usize, String> {
    super::with_conn(|c| {
        c.execute("DELETE FROM identity_links WHERE app_service = ?1 AND principal_id = ?2", params![service_id, principal_id])
            .map_err(|e| format!("identity unlink: {e}"))
    })
}

/// The user's recorded `sub` from `issuer` on this App, if any.
pub fn linked_sub(service_id: &str, issuer: &str, principal_id: &str) -> Result<Option<String>, String> {
    super::with_conn(|c| {
        c.query_row(
            "SELECT sub FROM identity_links WHERE app_service = ?1 AND issuer = ?2 AND principal_id = ?3",
            params![service_id, issuer, principal_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("identity link: {e}"))
    })
}

/// A principal's two metadata objects as the App whose service is
/// `service_id` sees them: that App's own `app_metadata` (`{}` when it
/// wrote none) and the person's `user_metadata`. `None` when there is no
/// such principal.
pub fn metadata_of(service_id: &str, principal_id: &str) -> Result<Option<(Value, Value)>, String> {
    super::with_conn(|c| {
        let user = c
            .query_row("SELECT user_metadata FROM principals WHERE id = ?1", params![principal_id], |r| r.get::<_, Option<String>>(0))
            .optional()
            .map_err(|e| format!("metadata: {e}"))?;
        let Some(user) = user else { return Ok(None) };
        let app = app_metadata_text_in(c, service_id, principal_id)?;
        Ok(Some((json_object(app), json_object(user))))
    })
}

/// GoTrue's metadata update (`UpdateUserMetaData` / `UpdateAppMetaData`):
/// each key of `patch` is set, and a key whose value is `null` is removed.
/// Keys `patch` doesn't name stay as they were.
pub fn merge_metadata(base: &Value, patch: &serde_json::Map<String, Value>) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    for (k, v) in patch {
        if v.is_null() {
            out.remove(k);
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

/// One live session of an App user as `auth.sessions` shows it
/// (prd-app-supabase-compat-v1 §5.4; gap item 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppSession {
    /// `auth.sessions.id`: the session pass's id, which is the claims'
    /// `session_id` (`auth.jwt() ->> 'session_id'`). A device sign-in shows
    /// the pass it last minted (its own id when it has none yet).
    pub id: String,
    pub user_id: String,
    /// `browser` (a login session no device sign-in owns) or `device`.
    #[serde(skip)]
    pub kind: &'static str,
    /// What ends it: the token id (browser) or the device sign-in id.
    #[serde(skip)]
    pub key: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// When it ends (`not_after`).
    pub not_after: Option<i64>,
    /// A device sign-in's last refresh.
    pub refreshed_at: Option<i64>,
    pub user_agent: Option<String>,
}

/// Every live session of the App whose service is `service_id`, of its
/// users only (a principal with a grant for the App), by id. The box login
/// and other Apps' sessions never show.
pub fn app_sessions(service_id: &str) -> Result<Vec<AppSession>, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    super::with_conn(|c| {
        let mut out = Vec::new();
        let mut st = c
            .prepare(
                "SELECT t.id, t.principal_id, t.created_at, t.expires_at, m.client_label
                   FROM tokens t LEFT JOIN session_meta m ON m.token_id = t.id
                  WHERE t.session = 1 AND t.revoked_at IS NULL AND (t.expires_at IS NULL OR t.expires_at > ?2)
                    AND t.app_service_id = ?1 AND t.principal_id IS NOT NULL
                    AND EXISTS (SELECT 1 FROM grants g WHERE g.subject_kind = 'principal' AND g.subject_id = t.principal_id
                                  AND g.kind = 'app' AND g.target_id = ?1)
                    AND NOT EXISTS (SELECT 1 FROM device_logins d WHERE d.session_token_id = t.id AND d.revoked_at IS NULL)
                  ORDER BY t.id",
            )
            .map_err(|e| format!("app sessions: {e}"))?;
        let rows = st
            .query_map(params![service_id, now], |r| {
                Ok(AppSession {
                    id: r.get(0)?,
                    key: r.get(0)?,
                    user_id: r.get(1)?,
                    kind: "browser",
                    created_at: r.get(2)?,
                    updated_at: r.get(2)?,
                    not_after: r.get(3)?,
                    refreshed_at: None,
                    user_agent: r.get(4)?,
                })
            })
            .map_err(|e| format!("app sessions: {e}"))?;
        for row in rows {
            out.push(row.map_err(|e| format!("app sessions: {e}"))?);
        }
        let mut st = c
            .prepare(
                "SELECT d.id, d.principal_id, d.created_at, d.last_used_at, d.expires_at, d.device_name, d.session_token_id
                   FROM device_logins d
                  WHERE d.app_id = ?1 AND d.revoked_at IS NULL AND d.expires_at > ?2
                    AND EXISTS (SELECT 1 FROM grants g WHERE g.subject_kind = 'principal' AND g.subject_id = d.principal_id
                                  AND g.kind = 'app' AND g.target_id = ?1)
                  ORDER BY d.id",
            )
            .map_err(|e| format!("app sessions: {e}"))?;
        let rows = st
            .query_map(params![service_id, now], |r| {
                let id: String = r.get(0)?;
                let pass: Option<String> = r.get(6)?;
                Ok(AppSession {
                    id: pass.filter(|p| !p.is_empty()).unwrap_or_else(|| id.clone()),
                    key: id,
                    user_id: r.get(1)?,
                    kind: "device",
                    created_at: r.get(2)?,
                    updated_at: r.get(3)?,
                    not_after: r.get(4)?,
                    refreshed_at: r.get(3)?,
                    user_agent: r.get(5)?,
                })
            })
            .map_err(|e| format!("app sessions: {e}"))?;
        for row in rows {
            out.push(row.map_err(|e| format!("app sessions: {e}"))?);
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn app_user_fixture(app: &str) -> (String, String) {
        let p = super::super::add_principal_with_email("meta-ann", Some("Ann@Example.com")).expect("principal");
        super::super::with_conn(|c| {
            c.execute(
                "INSERT INTO grants (id, subject_kind, subject_id, kind, target_id, role_id, scope, created_at, enabled)
                 VALUES (?1, 'principal', ?2, 'app', ?3, NULL, '[]', 1, 1)",
                params![uuid::Uuid::new_v4().to_string(), p.id, app],
            )
            .map_err(|e| e.to_string())
        })
        .expect("grant");
        (p.id, p.username)
    }

    #[test]
    fn metadata_is_an_object_of_at_most_16_kib_and_reaches_the_app_user() {
        let _home = crate::test_env::TempHome::new();
        let (id, _) = app_user_fixture("svc-meta");
        assert!(set_metadata("svc-meta", &id, Some(&json!([1])), None).unwrap_err().contains("object"));
        let big = json!({ "x": "y".repeat(METADATA_MAX_BYTES) });
        assert!(set_metadata("svc-meta", &id, None, Some(&big)).unwrap_err().contains("at most"));
        assert!(set_metadata("svc-meta", &id, Some(&json!({"plan": "pro"})), Some(&json!({"theme": "dark"}))).unwrap());
        assert!(!set_metadata("svc-meta", "nobody", Some(&json!({})), None).unwrap());
        let u = app_user_by_email("svc-meta", "  ann@EXAMPLE.com ").unwrap().expect("by email");
        assert_eq!(u.id, id);
        assert_eq!(u.app_metadata, json!({"plan": "pro"}));
        assert_eq!(u.user_metadata, json!({"theme": "dark"}));
        assert!(u.enabled);
        assert!(app_user_by_email("svc-other", "ann@example.com").unwrap().is_none(), "another App's user is not this App's");
        assert_eq!(app_users("svc-meta").unwrap().len(), 1);
    }

    #[test]
    fn an_identity_link_is_recorded_once_and_a_change_is_refused() {
        let _home = crate::test_env::TempHome::new();
        let (id, _) = app_user_fixture("svc-link");
        let other = super::super::add_principal_with_email("meta-bob", Some("bob@example.com")).expect("bob");
        let iss = "https://issuer.example";
        assert_eq!(match_identity("svc-link", iss, "fb-1", &id, 10).unwrap(), LinkOutcome::Ok { first: true });
        assert_eq!(match_identity("svc-link", iss, "fb-1", &id, 11).unwrap(), LinkOutcome::Ok { first: false });
        assert!(matches!(match_identity("svc-link", iss, "fb-2", &id, 12).unwrap(), LinkOutcome::Changed { recorded_sub: Some(s), .. } if s == "fb-1"));
        assert!(matches!(match_identity("svc-link", iss, "fb-1", &other.id, 13).unwrap(), LinkOutcome::Changed { recorded_principal: Some(p), .. } if p == id));
        assert_eq!(linked_sub("svc-link", iss, &id).unwrap().as_deref(), Some("fb-1"));
        assert_eq!(unlink("svc-link", &id).unwrap(), 1);
        assert_eq!(match_identity("svc-link", iss, "fb-2", &id, 14).unwrap(), LinkOutcome::Ok { first: true });
    }
    #[test]
    fn metadata_merges_as_gotrue_does_and_reads_back() {
        let base = json!({"plan": "pro", "theme": "dark"});
        let patch = json!({"theme": "light", "plan": null, "lang": "fr"});
        assert_eq!(merge_metadata(&base, patch.as_object().unwrap()), json!({"theme": "light", "lang": "fr"}));
        assert_eq!(merge_metadata(&json!(null), json!({"a": 1}).as_object().unwrap()), json!({"a": 1}));
        let _home = crate::test_env::TempHome::new();
        let (id, _) = app_user_fixture("svc-meta-of");
        assert_eq!(metadata_of("svc-meta-of", &id).unwrap(), Some((json!({}), json!({}))));
        set_metadata("svc-meta-of", &id, Some(&json!({"tier": "gold"})), Some(&json!({"theme": "dark"}))).unwrap();
        assert_eq!(metadata_of("svc-meta-of", &id).unwrap(), Some((json!({"tier": "gold"}), json!({"theme": "dark"}))));
        assert_eq!(metadata_of("svc-meta-of", "nobody").unwrap(), None);
    }

    fn join(principal_id: &str, app: &str) {
        super::super::with_conn(|c| {
            c.execute(
                "INSERT INTO grants (id, subject_kind, subject_id, kind, target_id, role_id, scope, created_at, enabled)
                 VALUES (?1, 'principal', ?2, 'app', ?3, NULL, '[]', 1, 1)",
                params![uuid::Uuid::new_v4().to_string(), principal_id, app],
            )
            .map_err(|e| e.to_string())
        })
        .expect("grant");
    }

    /// `app_metadata` is each App's own: what App A wrote (a role its row
    /// rules may trust) never reaches App B's user, claims or
    /// `auth.users`, whether the person joins B before or after; B's own
    /// write never reaches A. `user_metadata` is the person's, in both.
    #[test]
    fn app_metadata_is_each_apps_own() {
        let _home = crate::test_env::TempHome::new();
        let (id, _) = app_user_fixture("svc-a");
        assert!(set_metadata("svc-a", &id, Some(&json!({"role": "admin"})), Some(&json!({"theme": "dark"}))).unwrap());
        join(&id, "svc-b");
        let b = app_user("svc-b", &id).unwrap().expect("a user of B");
        assert_eq!(b.app_metadata, json!({}), "A's role is not B's");
        assert_eq!(b.user_metadata, json!({"theme": "dark"}), "the person's own is the same everywhere");
        assert_eq!(metadata_of("svc-b", &id).unwrap(), Some((json!({}), json!({"theme": "dark"}))));
        assert_eq!(app_users("svc-b").unwrap()[0].app_metadata, json!({}));
        assert!(set_metadata("svc-b", &id, Some(&json!({"role": "viewer"})), None).unwrap());
        assert_eq!(app_user("svc-a", &id).unwrap().unwrap().app_metadata, json!({"role": "admin"}), "B's write stays B's");
        assert_eq!(app_user("svc-b", &id).unwrap().unwrap().app_metadata, json!({"role": "viewer"}));
        assert!(set_metadata("", &id, Some(&json!({"x": 1})), None).unwrap_err().contains("one App"));
    }

    /// The table is made once. 0.46.18's per-person object moves only to
    /// the one App of someone in exactly one App (p4, p5: a host login
    /// beside it doesn't count); for someone in two Apps (p1) it moves to
    /// neither, never from one App to the other, and the pairs wait for the
    /// owner's notice. An empty object (p2) and someone in no App (p3) move
    /// nowhere; a later run moves nothing again.
    #[test]
    fn app_metadata_moves_only_for_people_in_one_app_once() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE principals (id TEXT PRIMARY KEY);
             CREATE TABLE grants (id TEXT PRIMARY KEY, subject_kind TEXT, subject_id TEXT, kind TEXT, target_id TEXT);",
        )
        .unwrap();
        let _ = c.execute("ALTER TABLE principals ADD COLUMN app_metadata TEXT", []);
        c.execute_batch(
            r#"INSERT INTO principals (id, app_metadata) VALUES ('p1', '{"role":"admin"}'), ('p2', '{}'), ('p3', '{"x":1}'),
                                                            ('p4', '{"tier":"gold"}'), ('p5', '{"role":"staff"}');
               INSERT INTO grants VALUES ('g1', 'principal', 'p1', 'app', 'svc-a'), ('g2', 'principal', 'p1', 'app', 'svc-b'),
                                        ('g3', 'principal', 'p2', 'app', 'svc-a'), ('g4', 'principal', 'p1', 'host', 'host'),
                                        ('g5', 'principal', 'p4', 'app', 'svc-a'), ('g6', 'principal', 'p5', 'app', 'svc-b'),
                                        ('g7', 'principal', 'p5', 'host', 'host');"#,
        )
        .unwrap();
        ensure_schema(&c).unwrap();
        let rows = |c: &Connection| -> Vec<(String, String, String)> {
            let mut st = c.prepare("SELECT app_service, principal_id, app_metadata FROM app_user_metadata ORDER BY 1, 2").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
        };
        let not_moved = |c: &Connection| -> Vec<(String, String, i64)> {
            let mut st = c.prepare("SELECT app_service, principal_id, noticed FROM app_metadata_not_moved ORDER BY 1, 2").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
        };
        let want = vec![
            ("svc-a".to_string(), "p4".to_string(), r#"{"tier":"gold"}"#.to_string()),
            ("svc-b".to_string(), "p5".to_string(), r#"{"role":"staff"}"#.to_string()),
        ];
        assert_eq!(rows(&c), want, "only people in exactly one App");
        let waiting = vec![("svc-a".to_string(), "p1".to_string(), 0), ("svc-b".to_string(), "p1".to_string(), 0)];
        assert_eq!(not_moved(&c), waiting, "the two-App person's pairs wait for the owner's notice");
        c.execute("UPDATE principals SET app_metadata = '{\"role\":\"owner\"}' WHERE id = 'p2'", []).unwrap();
        ensure_schema(&c).unwrap();
        assert_eq!(rows(&c), want, "once only");
        assert_eq!(not_moved(&c), waiting, "once only");
    }

    /// The owner hears about the pairs once.
    #[test]
    fn unmoved_metadata_is_noticed_once() {
        let _home = crate::test_env::TempHome::new();
        let (id, username) = app_user_fixture("svc-a");
        record_unmoved_metadata_for_tests("svc-b", &id).unwrap();
        record_unmoved_metadata_for_tests("svc-a", &id).unwrap();
        let pairs = unmoved_metadata_to_notice().unwrap();
        assert_eq!(pairs.iter().map(|p| (p.app_service.as_str(), p.username.as_str())).collect::<Vec<_>>(), vec![("svc-a", username.as_str()), ("svc-b", username.as_str())]);
        mark_unmoved_metadata_noticed(&pairs).unwrap();
        assert!(unmoved_metadata_to_notice().unwrap().is_empty());
    }

    #[test]
    fn app_sessions_lists_this_apps_live_sessions_only() {
        let _home = crate::test_env::TempHome::new();
        let (id, username) = app_user_fixture("svc-sess");
        assert!(app_sessions("svc-sess").unwrap().is_empty());
        let a = super::super::create_app_session_token(&username, "svc-sess").expect("session a");
        let b = super::super::create_app_session_token(&username, "svc-sess").expect("session b");
        let got = app_sessions("svc-sess").unwrap();
        let mut want = vec![a.meta.id.clone(), b.meta.id.clone()];
        want.sort();
        assert_eq!(got.iter().map(|s| s.id.clone()).collect::<Vec<_>>(), want, "{got:?}");
        assert!(got.iter().all(|s| s.user_id == id && s.kind == "browser" && s.key == s.id), "{got:?}");
        assert!(app_sessions("svc-other").unwrap().is_empty(), "another App sees none of them");
        assert!(super::super::revoke_token(&a.meta.id).unwrap());
        let got = app_sessions("svc-sess").unwrap();
        assert_eq!(got.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec![b.meta.id.as_str()], "an ended session leaves the list");
    }

}

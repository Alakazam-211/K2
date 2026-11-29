//! `auth.sessions` and `auth.refresh_tokens`: the daemon-written list of an
//! App's live sessions, and the sign-outs a DELETE on them queues
//! (prd-app-supabase-compat-v1 §5.4; the reference app's
//! `revoke_user_sessions()`, gap item 4).
//!
//! - **The list.** `k2.auth_sessions` holds one row per live session of a
//!   user of a compat App on the database: a browser session (its pass id,
//!   which is the claims' `session_id`) or a device sign-in (the pass it
//!   last minted). Both views read it. The daemon writes it, as the
//!   migrator, whenever it differs from the user store (checked every 2 s
//!   by the users watcher, and at every `auth.users` sync). The store stays
//!   the truth: a row never makes a session.
//! - **A DELETE signs out.** The views' INSTEAD OF trigger (SECURITY
//!   DEFINER, the migrator's) removes the row and queues `(user, session)`
//!   in `k2.signout_queue`; when a user's last listed row goes, it queues
//!   the whole user, so a session that started after the last write ends
//!   too. Only a role that may DELETE on the views (the migrator, so the
//!   App's own SECURITY DEFINER functions) queues anything; no App role can
//!   write the queue. A rolled-back DELETE queues nothing.
//! - **The drain** ([`drain`], every 2 s): each queued sign-out ends the
//!   user's sessions (or the one session) in the compat Apps of *that*
//!   database only, the user's other Apps and box login untouched, through
//!   the same revoke the owner's `k2 app user sessions --revoke-all` uses.
//!   A row is forgotten only after its revoke worked. Every door request
//!   resolves its pass live, so the next request with an ended pass is
//!   refused: within about 2 s of the commit (Supabase's own access JWTs
//!   keep working until they expire).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};

use k2_core::skin::{self, compat::AppSession};
use serde_json::json;

use crate::sql::compat_ops::{self, Signout, UsersWrite};

/// The compat Apps on `db`: (runtime App id, published service id), and
/// the workspace that owns the database.
fn apps_on(db: &str) -> Result<(Vec<(String, String)>, String), String> {
    let mut apps = Vec::new();
    let mut project = String::new();
    for s in super::door_config::for_database(db)? {
        let app = {
            let h = k2_core::db::shared();
            let c = h.lock();
            k2_core::deploy::store::get_app(&c, &s.config.app_id).map_err(|e| e.to_string())?
        };
        let Some(app) = app else { continue };
        project = app.owner_workspace.clone();
        apps.push((s.config.app_id.clone(), app.service_id.clone()));
    }
    Ok((apps, project))
}

/// The rows `db`'s `k2.auth_sessions` should hold. Users and sessions whose
/// ids aren't uuids can't be rows (as for `auth.users`): skipped.
pub(crate) fn wanted(db: &str) -> Result<(Vec<AppSession>, String), String> {
    let (apps, project) = apps_on(db)?;
    let mut rows: Vec<AppSession> = Vec::new();
    for (_, svc) in &apps {
        for s in skin::compat::app_sessions(svc)? {
            if uuid::Uuid::parse_str(&s.user_id).is_err() || uuid::Uuid::parse_str(&s.id).is_err() {
                continue;
            }
            if !rows.iter().any(|r| r.id == s.id) {
                rows.push(s);
            }
        }
    }
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((rows, project))
}

fn last_written() -> &'static Mutex<HashMap<String, u64>> {
    static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

fn digest(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Write `db`'s session list when it differs from what this daemon last
/// wrote (`force`: always). `None`: nothing to write.
pub(crate) fn write(db: &str, force: bool) -> Result<Option<UsersWrite>, String> {
    let (rows, project) = wanted(db)?;
    if project.is_empty() {
        return Ok(None);
    }
    let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
    let d = digest(&json);
    if !force && last_written().lock().unwrap_or_else(|e| e.into_inner()).get(db) == Some(&d) {
        return Ok(None);
    }
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let w = compat_ops::write_sessions(crate::sql::routes::current_ops(), &secrets, &project, db, &json).map_err(|e| e.hint().to_string())?;
    last_written().lock().unwrap_or_else(|e| e.into_inner()).insert(db.to_string(), d);
    Ok(Some(w))
}

/// What one drain pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Drained {
    /// Queued sign-outs carried out (and forgotten).
    pub signouts: usize,
    /// Sessions and device sign-ins they ended.
    pub ended: usize,
}

/// Carry out one queued sign-out in the given Apps (this database's).
/// A user who isn't a user of an App is skipped there.
pub(crate) fn carry_out(apps: &[(String, String)], s: &Signout) -> Result<usize, String> {
    let mut ended = 0;
    for (_, svc) in apps {
        if skin::compat::app_user(svc, &s.user_id)?.is_none() {
            continue;
        }
        let n = match &s.session_id {
            None => skin::profile::sign_out_others(&s.user_id, svc, "")?,
            Some(sid) => {
                let one = skin::compat::app_sessions(svc)?.into_iter().find(|x| x.user_id == s.user_id && x.id.eq_ignore_ascii_case(sid));
                match one {
                    Some(x) if x.kind == "device" => usize::from(skin::app_login::revoke_own(&s.user_id, svc, &x.key)?),
                    Some(x) => usize::from(skin::profile::revoke_browser_session(&s.user_id, svc, &x.key)?),
                    // Already ended.
                    None => 0,
                }
            }
        };
        ended += n;
        skin::guest_rooms::audit_user_event(
            svc,
            "app_user_sessions_ended",
            &format!("compat:auth.sessions:{}", s.queued_by),
            json!({ "user": s.user_id, "session": s.session_id, "ended": n }),
        );
    }
    Ok(ended)
}

/// Carry out `db`'s queued sign-outs, oldest first. Stops at the first
/// that fails (it stays queued for the next pass); the ones before it are
/// forgotten. The list is rewritten after.
pub(crate) fn drain(db: &str) -> Result<Drained, String> {
    let (apps, project) = apps_on(db)?;
    if project.is_empty() {
        return Ok(Drained::default());
    }
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let ops = crate::sql::routes::current_ops();
    let queued = compat_ops::read_signouts(ops, &secrets, &project, db).map_err(|e| e.hint().to_string())?;
    if queued.is_empty() {
        return Ok(Drained::default());
    }
    let mut out = Drained::default();
    let mut upto = None;
    let mut failed = None;
    for s in &queued {
        match carry_out(&apps, s) {
            Ok(n) => {
                out.signouts += 1;
                out.ended += n;
                upto = Some(s.seq);
            }
            Err(e) => {
                failed = Some(format!("sign-out {} of user {}: {e}", s.seq, s.user_id));
                break;
            }
        }
    }
    if let Some(seq) = upto {
        compat_ops::done_signouts(ops, &secrets, &project, db, seq).map_err(|e| format!("{} (the sign-outs were carried out; they run again, harmlessly)", e.hint()))?;
    }
    if let Err(e) = write(db, true) {
        eprintln!("[compat] {db}: auth.sessions not rewritten after sign-outs: {e}");
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

/// The last error logged per database (the watcher logs a change, not
/// every tick).
fn last_error() -> &'static Mutex<HashMap<String, String>> {
    static M: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

fn log_once(db: &str, what: Option<String>) {
    let mut g = last_error().lock().unwrap_or_else(|e| e.into_inner());
    match what {
        Some(e) if g.get(db) != Some(&e) => {
            eprintln!("[compat] {db}: {e}");
            g.insert(db.to_string(), e);
        }
        Some(_) => {}
        None => {
            g.remove(db);
        }
    }
}

/// A database whose layer an older K2 turned on has no `k2.auth_sessions`
/// yet: its schema is put in again, once per daemon run.
fn upgrade_once(db: &str, login: &str, err: &str) -> bool {
    static DONE: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    if !(err.contains("auth_sessions") || err.contains("signout_queue")) || !err.contains("does not exist") {
        return false;
    }
    if !DONE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(db.to_string()) {
        return false;
    }
    match compat_ops::reinstall_auth_schema(crate::sql::routes::current_ops(), db, login) {
        Ok(()) => {
            eprintln!("[compat] {db}: the auth schema was from an older version; put in again (auth.sessions is now the live session list)");
            true
        }
        Err(e) => {
            eprintln!("[compat] {db}: the auth schema could not be brought up to date: {}", e.hint());
            false
        }
    }
}

/// One watcher pass: every compat database's sign-outs, then its list.
pub(crate) fn tick() {
    let mut dbs: Vec<(String, String)> = match super::door_config::all() {
        Ok(a) => a.into_iter().map(|s| (s.config.database, s.config.authenticator)).collect(),
        Err(e) => return eprintln!("[compat] sessions: {e}"),
    };
    dbs.sort();
    dbs.dedup_by(|a, b| a.0 == b.0);
    for (db, login) in dbs {
        let mut err = None;
        match drain(&db) {
            Ok(d) if d.signouts > 0 => eprintln!("[compat] {db}: {} queued sign-out(s) carried out, {} session(s) ended", d.signouts, d.ended),
            Ok(_) => {}
            Err(e) => err = Some(format!("sign-outs from auth.sessions NOT carried out: {e}")),
        }
        if err.is_none() {
            if let Err(e) = write(&db, false) {
                err = Some(format!("auth.sessions NOT written: {e}"));
            }
        }
        if err.as_deref().is_some_and(|e| upgrade_once(&db, &login, e)) {
            err = None;
        }
        log_once(&db, err);
    }
}

#[cfg(test)]
mod tests {
    use super::super::door::tests::fx;
    use super::*;

    fn sig(user: &str, session: Option<&str>) -> Signout {
        Signout { seq: 1, user_id: user.into(), session_id: session.map(str::to_string), queued_by: "ws_migrator".into() }
    }

    fn live(pass: &str) -> bool {
        skin::resolve_skin_token(pass).is_some()
    }

    #[test]
    fn a_queued_user_sign_out_ends_every_session_in_this_apps_only() {
        let f = fx("sess_all");
        let apps = vec![(f.app.clone(), f.svc.clone())];
        // Ann has a web session and a device sign-in on this App; Bo's pass is another App's.
        assert!(live(&f.web) && live(&f.device) && live(&f.other_app_pass));
        let listed = skin::compat::app_sessions(&f.svc).unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert_eq!(listed.iter().filter(|s| s.kind == "device").count(), 1, "{listed:?}");
        let web_id = skin::resolve_skin_token(&f.web).unwrap().id;
        assert!(listed.iter().any(|s| s.id == web_id && s.kind == "browser"), "a browser row's id is the claims' session_id: {listed:?}");
        // Someone not a user of this App: nothing happens here.
        let bo = skin::resolve_skin_token(&f.other_app_pass).unwrap().principal_id.unwrap();
        assert_eq!(carry_out(&apps, &sig(&bo, None)).unwrap(), 0);
        assert!(live(&f.other_app_pass), "another App's session never ends from this database");
        let n = carry_out(&apps, &sig(&f.ann_id, None)).unwrap();
        assert!(n >= 2, "the web session and the device sign-in: {n}");
        assert!(!live(&f.web) && !live(&f.device), "both of Ann's sessions ended");
        // The device's refresh token ends with it: no new pass from it.
        match skin::app_login::refresh(&f.device_refresh, Some(&f.svc)).unwrap() {
            skin::app_login::Refresh::Ok(d) => panic!("a signed-out device refreshed into {}", d.session.raw),
            skin::app_login::Refresh::Invalid | skin::app_login::Refresh::Reused => {}
        }
        assert!(live(&f.other_app_pass));
        assert!(skin::compat::app_sessions(&f.svc).unwrap().is_empty());
    }

    #[test]
    fn a_queued_session_sign_out_ends_only_that_session() {
        let f = fx("sess_one");
        let apps = vec![(f.app.clone(), f.svc.clone())];
        let listed = skin::compat::app_sessions(&f.svc).unwrap();
        let device = listed.iter().find(|s| s.kind == "device").expect("device row").clone();
        assert_eq!(device.id, skin::resolve_skin_token(&f.device).unwrap().id, "a device row shows the pass it minted");
        assert_eq!(carry_out(&apps, &sig(&f.ann_id, Some(&device.id.to_uppercase()))).unwrap(), 1);
        assert!(!live(&f.device), "the device sign-in ended");
        assert!(live(&f.web), "the web session stays");
        let web_id = skin::resolve_skin_token(&f.web).unwrap().id;
        assert_eq!(carry_out(&apps, &sig(&f.ann_id, Some(&web_id))).unwrap(), 1);
        assert!(!live(&f.web));
        assert_eq!(carry_out(&apps, &sig(&f.ann_id, Some(&web_id))).unwrap(), 0, "an ended session: nothing, no error");
    }
}

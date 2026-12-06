//! App-governed Spaces on the daemon side (prd-app-governed-spaces-k2-v1
//! S4 + S5; Sew 0.6.0, flag `app_governed_spaces`). The decisions live in
//! [`k2_core::tool_hook::governed`]; this module only reads what lives in
//! the main DB and serves the routes.
//!
//! - [`refresh_facts`] (every reconcile sweep, before the plan): each bound
//!   App's live manifest `chat` block, its own workspace, and the handles
//!   the block names resolved to workspace ids.
//! - `POST /cli/sew/app-spaces/governance {app, spaceId, governance,
//!   confirmToken}` ([`governance`]): the owner or an Admin login, in
//!   person, with a fresh vault confirm (action [`CONFIRM_GOVERNANCE`],
//!   bound to `<app>:<space>:<governance>`). "Manage Sew" alone is not
//!   enough (AG-7). An agent gets `person_only`, naming the command a
//!   person runs; with permission cards on, that refusal is the
//!   `sew.space-governance` card's wall (`permission::actions::chat_cards`),
//!   whose Allow runs this route as the person who clicked.
//! - `GET /cli/sew/app-chat?app=<app>` ([`view`]): `k2 app chat <app>`,
//!   read-only.

use std::collections::{BTreeMap, BTreeSet};

use k2_core::tool_hook::{self as hook, governed, GovernanceRefusal};
use serde_json::{json, Value};

use super::routes::Who;
use super::supervisor::{no, R};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// Vault confirm action of the governance switch (both directions).
pub const CONFIRM_GOVERNANCE: &str = "chat-governance";

/// The id a governance confirm is bound to.
pub fn governance_secret_id(app: &str, space: &str, governance: &str) -> String {
    format!("{app}:{space}:{governance}")
}

/// Record every bound App's chat facts before the sweep plans the sync.
pub fn refresh_facts() {
    let apps: BTreeSet<String> = match hook::app_spaces() {
        Ok(v) => v.into_iter().map(|s| s.binding.app_id).collect(),
        Err(e) => {
            k2_core::log_debug!("[sew] governed facts: {e}");
            return;
        }
    };
    let facts: Vec<governed::AppFacts> = apps.into_iter().filter_map(|a| facts_for(&a)).collect();
    if let Err(e) = hook::note_app_chat_facts(&facts) {
        k2_core::log_debug!("[sew] governed facts: {e}");
    }
}

/// One App's facts from the main DB. `None`: no runtime App row (a
/// published service without a manifest): nothing to read, and what K2
/// noted before stays. A runtime App with no live Seed has no block.
pub fn facts_for(app_id: &str) -> Option<governed::AppFacts> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut f = governed::AppFacts { app_id: app_id.to_string(), ..Default::default() };
    let row = k2_core::deploy::store::get_app_by_service(&conn, app_id).ok().flatten()?;
    f.owner_workspace = Some(row.owner_workspace.clone()).filter(|w| !w.trim().is_empty());
    let Some(seed) = row.live_seed.as_deref() else { return Some(f) };
    let Ok(Some(seed)) = k2_core::deploy::store::get_seed(&conn, seed) else { return Some(f) };
    let block: Option<k2_core::deploy::manifest::ChatBlock> =
        seed.manifest.get("chat").cloned().and_then(|c| serde_json::from_value(c).ok());
    let mut handles = BTreeMap::new();
    if let Some(b) = &block {
        let names: BTreeSet<String> =
            b.channels.iter().flat_map(|c| c.rooms.iter().chain(c.agents.iter())).map(|h| h.trim().to_ascii_lowercase()).collect();
        for h in names {
            let id: Option<String> = conn
                .query_row("SELECT id FROM projects WHERE lower(trim(handle)) = ?1", rusqlite::params![h], |r| r.get(0))
                .ok();
            if let Some(id) = id {
                handles.insert(h, id);
            }
        }
    }
    f.block = block;
    f.handles = handles;
    Some(f)
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).map(str::trim)
}

/// `POST /cli/sew/app-spaces/governance`.
pub fn governance(who: &Who, v: &Value) -> R<Value> {
    let app_in = s(v, "app").filter(|a| !a.is_empty()).ok_or_else(|| no("bad_request", 400, "name the App (app)"))?;
    let space = s(v, "spaceId").filter(|a| !a.is_empty()).ok_or_else(|| no("bad_request", 400, "name the Space (spaceId)"))?.to_string();
    let to = s(v, "governance").unwrap_or("");
    if to != "app" && to != "sew" {
        return Err(no("bad_request", 400, "governance is app or sew"));
    }
    let app = super::home::resolve_app(app_in).map(|r| r.0).unwrap_or_else(|_| app_in.to_ascii_lowercase());
    if who.passport().is_some() {
        // AG-7: "Manage Sew" is not enough to hand an App a Space.
        return Err(no(
            "person_only",
            403,
            format!(
                "nothing changed: only the server's owner or an admin switches who governs a Space, in person with a confirm \
                 (Manage chat and voice does not cover it). Ask them to run, from a terminal outside {PRODUCT_NAME}: \
                 {CLI_NAME} hostchat app-space governance {app} {space} {to}"
            ),
        ));
    }
    // §7: the install's home client (Hearth) never governs a Space; said
    // before a confirm is spent, and only to a caller who may switch at all
    // (a Member login still gets the floor's own refusal).
    let may_switch = matches!(
        who,
        Who::Owner | Who::Login { role: k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin, .. }
    );
    if to == "app" && may_switch && is_home_client(&app)? {
        return Err(no(
            "home_client_cannot_govern",
            409,
            format!("App '{app}' is this install's home client (it sees every Space a person is in), so it never governs a Space; govern with another App"),
        ));
    }
    // 0.47.0 (Rosson 12-05): the owner's or an Admin's role decides; no
    // confirm.
    let _ = (v, governance_secret_id(&app, &space, to));
    let method = super::routes::need_person_role(who, super::routes::PersonFloor::Admin)?;
    let changed = hook::set_space_governance(&app, &space, to, &who.label()).map_err(|r| match r {
        GovernanceRefusal::SpaceUnbound => no("space_unbound", 409, format!("Space {space} is bound to no App here: {CLI_NAME} hostchat app-space bind <app> {space} first")),
        GovernanceRefusal::AppMismatch(a) => no("app_mismatch", 409, format!("Space {space} belongs to App '{a}', not '{app}'")),
        GovernanceRefusal::ChatKeyRequired => no(
            "chat_key_required",
            409,
            format!("an App governs its Spaces only with a chat key: {CLI_NAME} app grant {app} --kind chat-key (the owner, in person)"),
        ),
        GovernanceRefusal::FeatureMissing => {
            let mut f = no("sew_feature_missing", 409, "this box's Sew can't do App-governed Spaces yet (it needs Sew 0.6.0: app_governed_spaces)");
            f.extra = Some(json!({"feature": hook::features::APP_GOVERNED_SPACES}));
            f
        }
        GovernanceRefusal::Usage(e) => no("bad_request", 400, e),
        GovernanceRefusal::Store(e) => no("db_error", 500, e),
    })?;
    crate::vault::auth_audit(CONFIRM_GOVERNANCE, &who.label(), &format!("space={space} app={app} governance={to} method={method}"), "cli");
    super::s32::emit("app-space");
    let hint = if to == "app" {
        concat!("Sew makes the App's service owner the Space's owner; box users in the Space leave first (", cli_name!(), " app chat shows them), \
         and their messages stay. ", product_name!(), " then keeps every App user's private channels in step with their role.")
    } else {
        "Back to Sew's own rules: people manage the Space in chat; private channels and levels stay as they are."
    };
    Ok(json!({"ok": true, "app": app, "spaceId": space, "governance": to, "changed": changed, "hint": hint}))
}

/// Is `app` (a service id) the install's home client?
fn is_home_client(app: &str) -> R<bool> {
    let rows = hook::home_settings().map_err(|e| no("db_error", 500, e))?;
    Ok(rows.iter().any(|r| r.subject == hook::home::HOME_SUBJECT && r.body.get("app_id").and_then(Value::as_str) == Some(app)))
}

/// `GET /cli/sew/app-chat?app=<app>`, for a person and the App's own agent:
/// its Spaces, usernames and channels, and its steps toward Sew (each Space's
/// `sync`: the current step, Sew's last answer, a blocked row, what `k2 app
/// grant hooks` shows the owner for the whole box). Another workspace's agent
/// is refused (re-review 2026-11-02).
pub fn view(who: &Who, app_in: &str) -> R<Value> {
    if app_in.trim().is_empty() {
        return Err(no("bad_request", 400, "name the App (app=<app>)"));
    }
    let (app, name) = super::home::resolve_app(app_in)?;
    if let Who::Agent { project_id, .. } = who {
        if k2_core::skin::ties::app_workspace(&app).as_deref() != Some(project_id.as_str()) {
            return Err(no("forbidden", 403, format!("{name} is another workspace's App: only its own agent or a person reads its chat setup")));
        }
    }
    let v = hook::governed_view(&app).map_err(|e| no("db_error", 500, e))?;
    Ok(json!({"ok": true, "name": name, "chat": v}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::connect_users::Role;

    const APP: &str = "7d4e2a10-1111-4222-8333-444455556666";

    fn body(to: &str) -> Value {
        json!({"app": APP, "spaceId": "5101", "governance": to})
    }

    /// `k2 app chat`'s steps toward Sew: a person and the App's own agent,
    /// never another workspace's agent (0.46.8).
    #[test]
    fn the_apps_sync_steps_go_to_its_own_agent_and_a_person_only() {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let svc = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('w-own', 'Own', '/tmp/k2-gv-own', 'own')", []).expect("workspace");
            k2_core::published_services::insert(&conn, "w-own", "jobs", "node s.js", "/tmp", 47_531, "local", "stopped", "cmd", "").expect("App").id
        };
        hook::app_space_bind(&svc, "spc_sync", "owner-token").expect("bind");
        rusqlite::Connection::open(k2_core::paths::k2_home().join("skin.db"))
            .expect("skin.db")
            .execute(
                "INSERT INTO tool_outbox (id, tool, op, subject_key, payload, idem_key, cause, actor, state, attempts, next_attempt_at, last_status, last_error, created_at, updated_at)
                 VALUES ('b1', 'chat', 'space_settings', 'space:spc_sync', '{}', 'b1', 'governance_switch', 'owner-token', 'blocked', 1, 1, 409, 'app_mismatch', 1, 1)",
                [],
            )
            .expect("a blocked row");
        let steps = |who: &Who| -> usize {
            let v = view(who, &svc).expect("view");
            v["chat"]["spaces"][0]["sync"].as_array().expect("sync").len()
        };
        assert_eq!(steps(&Who::Owner), 1);
        assert_eq!(steps(&Who::Agent { project_id: "w-own".into(), session_id: "s".into() }), 1, "the App's own agent");
        let refused = view(&Who::Agent { project_id: "w-else".into(), session_id: "s".into() }, &svc).expect_err("another workspace's agent");
        assert_eq!((refused.code, refused.status), ("forbidden", 403));
    }

    /// AG-7: "Manage Sew" is never enough; an agent asks on the card.
    #[test]
    fn an_agent_is_refused_person_only_with_the_card_it_asks_on() {
        let _db = k2_core::db::scoped_for_test();
        for who in [
            Who::Agent { project_id: "w-it".into(), session_id: "s1".into() },
            Who::Shell { project_id: "w-it".into(), session_id: "s2".into() },
        ] {
            let f = governance(&who, &body("app")).expect_err("an agent never switches governance");
            assert_eq!((f.code, f.status), ("person_only", 403));
            assert!(f.hint.contains(&format!("{CLI_NAME} hostchat app-space governance {APP} 5101 app")), "{}", f.hint);
        }
    }

    #[test]
    /// 0.47.0 (Rosson 12-05): a Member is refused by role; the owner and an
    /// Admin need no confirm (the switch goes on to the Space's own checks:
    /// here the Space is bound to no App).
    fn a_member_login_is_refused_and_the_owner_needs_no_confirm() {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let f = governance(&Who::Login { username: "ana".into(), role: Role::Member }, &body("app")).expect_err("member");
        assert_eq!((f.code, f.status), ("owner_only", 403));
        for who in [Who::Owner, Who::Login { username: "ada".into(), role: Role::Admin }] {
            let f = governance(&who, &body("sew")).expect_err("an unbound Space");
            assert_ne!(f.code, "owner_confirm_required", "{who:?}: no confirm since 0.47.0");
            assert_ne!(f.status, 403, "{who:?}: the role passed: {}", f.hint);
        }
        let f = governance(&Who::Owner, &body("maybe")).expect_err("bad value");
        assert_eq!((f.code, f.status), ("bad_request", 400));
        assert_eq!(governance_secret_id(APP, "5101", "app"), format!("{APP}:5101:app"));
    }

    /// §7: the home client (Hearth) never governs a Space: refused before
    /// a confirm is asked; switching back to sew is not a governance grab.
    #[test]
    fn the_home_client_never_governs_a_space() {
        // Its own App id: the module's other tests use APP and must never
        // see a home client this test sets.
        const HEARTH: &str = "9a8b7c6d-1111-4222-8333-444455556666";
        let hearth = |to: &str| json!({"app": HEARTH, "spaceId": "5101", "governance": to});
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        assert!(hook::set_home_client(Some(HEARTH), "owner").expect("home client"));
        for who in [Who::Owner, Who::Login { username: "ada".into(), role: Role::Admin }] {
            let f = governance(&who, &hearth("app")).expect_err("the home client");
            assert_eq!((f.code, f.status), ("home_client_cannot_govern", 409), "{who:?}");
        }
        let f = governance(&Who::Login { username: "ana".into(), role: Role::Member }, &hearth("app")).expect_err("member");
        assert_eq!((f.code, f.status), ("owner_only", 403), "a Member gets the floor's refusal, not the home-client fact");
        let f = governance(&Who::Owner, &hearth("sew")).expect_err("an unbound Space");
        assert_ne!(f.code, "home_client_cannot_govern", "sew is not refused for the home client");
        assert_ne!(f.status, 403, "no confirm since 0.47.0: {}", f.hint);
        assert!(hook::set_home_client(None, "owner").expect("clear"));
        let f = governance(&Who::Owner, &hearth("app")).expect_err("an unbound Space");
        assert_ne!(f.code, "home_client_cannot_govern", "another App goes on to the Space's own checks");
        assert_ne!(f.status, 403, "{}", f.hint);
    }
}

//! The two switches (PRD §2; vs-live C1, C8). Owned by lane B after P0.
//!
//! - **Global**, "Permission cards" (Beta): the owner-only server setting
//!   `permissionCards` (`AppSettings::permission_cards`), or
//!   `K2_PERMISSION_CARDS=1` in the daemon's environment. The setting
//!   defaults ON from 0.46.11 (`k2_daemon::permission_default`); this
//!   process switch starts off until the daemon's boot syncs it, so tests
//!   that never boot a daemon see it off unless they turn it on.
//! - **Per agent**, "Can ask for permission cards":
//!   `projects.agents_can_request_permissions` (migration 0218). Default
//!   OFF. Read here with a dedicated query; it is deliberately **not** a
//!   field of `Project`, which serializes every switch column (C8).
//!
//! An agent may ask only when both are on: [`enabled_for`]. With the global
//! switch off, the route tables skip `/cli/permission/` (C1, lane B), so
//! the family answers exactly as an unknown route does today.
//!
//! Wired (lane B): the daemon syncs the setting into [`set_server_switch`]
//! at boot and on every settings update and reset
//! (`settings_routes::sync_permission_cards`, which publishes the flip);
//! the route tables read [`route_live`] (`route_policy::live_row`) and
//! [`agent_verb_gated`] (`session_token::is_agent_verb`); `/boot-status`
//! lists [`super::FEATURE_KEY`] while [`server_on`].

use std::sync::atomic::{AtomicBool, Ordering};

static SERVER_SETTING: AtomicBool = AtomicBool::new(false);

/// Sync the persisted `permissionCards` setting into this process (boot and
/// every settings update/reset — lane B).
pub fn set_server_switch(on: bool) {
    SERVER_SETTING.store(on, Ordering::Relaxed);
}

/// The in-process setting alone (no env force), for `test_env`'s per-test
/// snapshot of process switches.
#[cfg(any(test, feature = "test-util"))]
pub(crate) fn setting_raw() -> bool {
    SERVER_SETTING.load(Ordering::Relaxed)
}

/// The env force-on: `K2_PERMISSION_CARDS` = `1`/`true`/`yes`/`on`.
fn env_forced_on() -> bool {
    std::env::var(super::ENV_FORCE_ON)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

/// The global switch: env force-on OR the persisted setting (synced at
/// boot; the setting defaults on from 0.46.11).
pub fn server_on() -> bool {
    env_forced_on() || SERVER_SETTING.load(Ordering::Relaxed)
}

/// The per-agent switch for one workspace id. Unknown workspace, a missing
/// column (a database before 0218) or any read error → `false` (fail
/// closed).
pub fn agent_switch_on(workspace_id: &str) -> bool {
    let Some(db) = crate::db::try_shared() else { return false };
    let conn = db.lock();
    conn.query_row(
        "SELECT agents_can_request_permissions FROM projects WHERE id = ?1",
        rusqlite::params![workspace_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|v| v == 1)
    .unwrap_or(false)
}

/// Both switches on for this workspace: the one rule every surface calls
/// (routes, the refusal wrapper, the skill writer, the CLI probe).
pub fn enabled_for(workspace_id: &str) -> bool {
    server_on() && agent_switch_on(workspace_id)
}

// ── Card tiers (prd-permission-card-tiers-v1 §3) ─────────────────────
//
// The admin tier is exactly the pair above. The general tier (an agent
// asks its own person about the person's own things) has its own pair:
// the server's `generalCards` (default on) and each agent's
// `projects.agents_can_ask_person` (0339, default 1). Both are read only
// while the `cardTiers` build switch is on; off, every general ask passes
// as before the tiers ([`general_ask_allowed`]).

static TIERS_SETTING: AtomicBool = AtomicBool::new(false);
/// `generalCards` defaults on, so a process that never synced reads on.
static GENERAL_SETTING: AtomicBool = AtomicBool::new(true);

/// Sync the persisted `cardTiers` setting (boot and every settings
/// update/reset).
pub fn set_tiers_switch(on: bool) {
    TIERS_SETTING.store(on, Ordering::Relaxed);
}

/// Sync the persisted `generalCards` setting (boot and every settings
/// update/reset).
pub fn set_general_switch(on: bool) {
    GENERAL_SETTING.store(on, Ordering::Relaxed);
}

#[cfg(any(test, feature = "test-util"))]
pub(crate) fn tiers_setting_raw() -> bool {
    TIERS_SETTING.load(Ordering::Relaxed)
}

#[cfg(any(test, feature = "test-util"))]
pub(crate) fn general_setting_raw() -> bool {
    GENERAL_SETTING.load(Ordering::Relaxed)
}

/// The tiers switch: `K2_CARD_TIERS` = `1`/`true`/`yes`/`on`, or the
/// persisted `cardTiers` setting (default on from 0.46.20; this process
/// switch starts off until the daemon's boot syncs it, so tests that never
/// boot a daemon see it off unless they turn it on).
pub fn tiers_on() -> bool {
    let env = std::env::var(super::ENV_TIERS_FORCE_ON)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    env || TIERS_SETTING.load(Ordering::Relaxed)
}

/// The server's general-tier switch (`generalCards`, default on).
pub fn general_server_on() -> bool {
    GENERAL_SETTING.load(Ordering::Relaxed)
}

/// One agent's general-tier switch (`projects.agents_can_ask_person`,
/// 0339, default 1). Unknown workspace, a database before 0339 or any read
/// error → `false` (fail closed).
pub fn general_agent_on(workspace_id: &str) -> bool {
    let Some(db) = crate::db::try_shared() else { return false };
    let conn = db.lock();
    general_agent_on_conn(&conn, workspace_id)
}

/// [`general_agent_on`] on a connection the caller already holds.
pub fn general_agent_on_conn(conn: &rusqlite::Connection, workspace_id: &str) -> bool {
    conn.query_row(
        "SELECT agents_can_ask_person FROM projects WHERE id = ?1",
        rusqlite::params![workspace_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|v| v == 1)
    .unwrap_or(false)
}

/// Both general switches on for this workspace.
pub fn general_enabled_for(workspace_id: &str) -> bool {
    general_server_on() && general_agent_on(workspace_id)
}

// ── Cards for one person (prd-permission-card-tiers-v1 §5, §15) ──────
//
// `k2 thread ask --for` and `k2 thread secret --person`: the owner's
// `cardForPreview` (default off), read only while the tiers are on. A
// preview until the Steward's R3/R4/R5/R9 land (0.47.x).

static CARD_FOR_SETTING: AtomicBool = AtomicBool::new(false);

/// Sync the persisted `cardForPreview` setting (boot and every settings
/// update/reset).
pub fn set_card_for_switch(on: bool) {
    CARD_FOR_SETTING.store(on, Ordering::Relaxed);
}

#[cfg(any(test, feature = "test-util"))]
pub(crate) fn card_for_setting_raw() -> bool {
    CARD_FOR_SETTING.load(Ordering::Relaxed)
}

/// A card for one person may be asked: the tiers on and the owner's
/// `cardForPreview` on.
pub fn card_for_on() -> bool {
    tiers_on() && CARD_FOR_SETTING.load(Ordering::Relaxed)
}

/// Whether an agent's general ask (`k2 thread ask|secret`, a signature to
/// its own person) may go out: always while the tiers are off (as before
/// the tiers), else [`general_enabled_for`]. People's own asks are never
/// tier-gated; callers check this for agent passports only.
pub fn general_ask_allowed(workspace_id: &str) -> bool {
    !tiers_on() || general_enabled_for(workspace_id)
}

/// The feature's own routes (PRD §2.4, vs-live C1): the `/cli/permission/`
/// family plus the two Thread routes that exist only for permission cards
/// (the asker's note and "Turn off again"). While the global switch is off
/// the route tables skip every one of them, so each answers exactly as an
/// unknown route does today. The bare `/cli/permission` is not one: it was
/// never a route and stays an unknown one in every state.
pub fn route_gated(path: &str) -> bool {
    path.starts_with(super::ROUTE_PREFIX) || path == super::NOTE_ROUTE || path == super::UNDO_ROUTE
}

/// [`route_live`] with the global switch given (for tests and for callers
/// that already read [`server_on`] once). The two Thread routes K2's own
/// permission cards use (the note and "Turn off again") are also live
/// while Garden access lists are on (`zen::garden_access::enabled`,
/// prd-garden-access-v1 G16): K2 presents its `garden.access` /
/// `garden.delete` cards without the Beta. Both switches off: today.
pub fn route_live_when(path: &str, server_on: bool) -> bool {
    server_on || !route_gated(path) || (k2_card_route(path) && crate::zen::garden_access::enabled())
}

/// The Thread routes of a card K2 presents itself (not `/cli/permission/*`,
/// which stays the Beta's).
pub fn k2_card_route(path: &str) -> bool {
    path == super::NOTE_ROUTE || path == super::UNDO_ROUTE
}

/// Whether the route tables may answer `path` now: every route that isn't
/// [`route_gated`], and the gated ones only while the global switch is on.
pub fn route_live(path: &str) -> bool {
    route_live_when(path, server_on())
}

/// The family an agent's passport may reach as an agent verb
/// (`session_token::is_agent_verb`), only while the global switch is on.
/// The person verbs under the prefix refuse a passport in their handlers;
/// with the agent's own switch off the handler answers that agent with
/// today's unknown-route body (PRD §2.4, "server on, agent off").
pub fn agent_verb_gated(path: &str) -> bool {
    path.starts_with(super::ROUTE_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_switch_defaults_off_and_env_or_setting_turns_it_on() {
        let _env = crate::test_env::lock();
        let _unset = crate::test_env::EnvVar::remove(super::super::ENV_FORCE_ON);
        set_server_switch(false);
        assert!(!server_on(), "the process switch starts off until the boot sync");
        {
            let _on = crate::test_env::EnvVar::set(super::super::ENV_FORCE_ON, "1");
            assert!(server_on());
        }
        {
            let _off = crate::test_env::EnvVar::set(super::super::ENV_FORCE_ON, "off");
            assert!(!server_on());
        }
        set_server_switch(true);
        assert!(server_on(), "the setting turns it on");
        set_server_switch(false);
        assert!(!server_on());
    }

    #[test]
    fn tiers_default_off_and_general_defaults_on() {
        let _env = crate::test_env::lock();
        let _unset = crate::test_env::EnvVar::remove(super::super::ENV_TIERS_FORCE_ON);
        assert!(!tiers_on(), "the build switch starts off");
        assert!(general_server_on(), "generalCards defaults on");
        {
            let _on = crate::test_env::EnvVar::set(super::super::ENV_TIERS_FORCE_ON, "1");
            assert!(tiers_on(), "the env forces it on");
        }
        set_tiers_switch(true);
        assert!(tiers_on());
        set_tiers_switch(false);
        assert!(!tiers_on());
    }

    /// T-GATE-2's core (bite: "let the admin switch also gate general
    /// verbs"): general reads only its own pair, and only with tiers on.
    #[test]
    fn general_ask_follows_both_general_switches_only_with_tiers_on() {
        let _env = crate::test_env::lock();
        let _unset = crate::test_env::EnvVar::remove(super::super::ENV_TIERS_FORCE_ON);
        let _unset2 = crate::test_env::EnvVar::remove(super::super::ENV_FORCE_ON);
        let _ = crate::db::init_for_tests();
        let id = uuid::Uuid::new_v4().to_string();
        {
            let db = crate::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, 'pc-general', ?2)",
                rusqlite::params![id, format!("/tmp/pc-general-{id}")],
            )
            .expect("insert project");
        }
        assert!(general_agent_on(&id), "0339 default is ON");
        assert!(!general_agent_on("no-such-workspace"), "unknown workspace fails closed");
        // The admin pair is off: general does not read it.
        assert!(!enabled_for(&id));
        set_tiers_switch(true);
        assert!(general_ask_allowed(&id), "general on, admin off: the agent may ask its person");
        set_general_switch(false);
        assert!(!general_ask_allowed(&id), "server general off refuses");
        set_general_switch(true);
        {
            let db = crate::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE projects SET agents_can_ask_person = 0 WHERE id = ?1", rusqlite::params![id]).expect("set");
        }
        assert!(!general_ask_allowed(&id), "agent general off refuses");
        set_tiers_switch(false);
        assert!(general_ask_allowed(&id), "tiers off: as before the tiers, every general ask passes");
    }

    #[test]
    fn k2_cards_open_only_the_two_thread_card_routes() {
        let _env = crate::test_env::lock();
        assert!(!crate::zen::garden_access::enabled(), "Garden access lists default OFF");
        crate::zen::garden_access::set_switch(true);
        let note = route_live_when(super::super::NOTE_ROUTE, false);
        let undo = route_live_when(super::super::UNDO_ROUTE, false);
        let family = route_live_when("/cli/permission/request", false);
        crate::zen::garden_access::set_switch(false);
        assert!(note && undo, "note and Turn off again are live for K2's own cards");
        assert!(!family, "/cli/permission/* stays the Beta's");
        assert!(!route_live_when(super::super::UNDO_ROUTE, false), "off again");
    }

    #[test]
    fn per_agent_switch_defaults_off_and_needs_both() {
        let _env = crate::test_env::lock();
        let _unset = crate::test_env::EnvVar::remove(super::super::ENV_FORCE_ON);
        let _ = crate::db::init_for_tests();
        let id = uuid::Uuid::new_v4().to_string();
        {
            let db = crate::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, 'pc-gate', ?2)",
                rusqlite::params![id, format!("/tmp/pc-gate-{id}")],
            )
            .expect("insert project");
        }
        assert!(!agent_switch_on(&id), "0218 default is OFF");
        assert!(!agent_switch_on("no-such-workspace"), "unknown workspace fails closed");
        set_server_switch(true);
        assert!(!enabled_for(&id), "global on, agent off → off");
        {
            let db = crate::db::shared();
            let conn = db.lock();
            conn.execute("UPDATE projects SET agents_can_request_permissions = 1 WHERE id = ?1", rusqlite::params![id])
                .expect("set column");
        }
        assert!(agent_switch_on(&id));
        assert!(enabled_for(&id), "both on → on");
        set_server_switch(false);
        assert!(!enabled_for(&id), "global off, agent on → off");
    }

    #[test]
    fn gated_routes_are_the_family_and_the_two_card_thread_routes() {
        // Garden access lists also open the two Thread routes; hold the
        // lock the switch's tests flip it under.
        let _env = crate::test_env::lock();
        for p in [
            "/cli/permission/request",
            "/cli/permission/enabled",
            "/cli/permission/approve",
            "/cli/permission/note",
            "/cli/permission/",
            "/cli/thread/permission-note",
            "/cli/thread/permission-undo",
        ] {
            assert!(route_gated(p), "{p} must be gated");
            assert!(!route_live_when(p, false), "{p} is skipped while the server switch is off");
            assert!(route_live_when(p, true), "{p} is live while the server switch is on");
        }
        for p in [
            "/cli/permission",
            "/cli/permissions/request",
            "/cli/thread/answer",
            "/cli/thread/void",
            "/cli/thread/permission-notes",
            "/cli/agent-access/set",
            "/cli/settings/get",
        ] {
            assert!(!route_gated(p), "{p} must not be gated");
            assert!(route_live_when(p, false), "{p} is live in every state");
            assert!(route_live_when(p, true));
        }
        assert!(agent_verb_gated("/cli/permission/request"));
        assert!(!agent_verb_gated("/cli/permission"));
        assert!(!agent_verb_gated("/cli/thread/permission-note"), "the note route is people and guests only");
    }

    #[test]
    fn route_live_follows_the_server_switch() {
        let _env = crate::test_env::lock();
        let _unset = crate::test_env::EnvVar::remove(super::super::ENV_FORCE_ON);
        set_server_switch(false);
        assert!(!route_live("/cli/permission/request"));
        assert!(route_live("/cli/thread/answer"));
        set_server_switch(true);
        assert!(route_live("/cli/permission/request"));
        set_server_switch(false);
        {
            let _on = crate::test_env::EnvVar::set(super::super::ENV_FORCE_ON, "1");
            assert!(route_live("/cli/thread/permission-note"), "the env force-on opens the routes too");
        }
        assert!(!route_live("/cli/thread/permission-note"));
    }
}

//! The guard core: the prerequisite stubs, the fail-closed switch reads,
//! the writer table and `may`, the ordinary-verb check and the lineage
//! walk, and the migration that leaves every existing row as it was.

use super::*;
use rusqlite::Connection;

fn db() -> Connection {
    let conn = Connection::open(":memory:").expect("memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("fk");
    crate::db::run_migrations(&conn).expect("migrate");
    conn
}

fn ws(conn: &Connection, id: &str) {
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", params![id, format!("/tmp/aa-{id}")])
        .expect("seed project");
}

fn hire(conn: &Connection, hirer: &str, ws: &str) {
    let inst = format!("inst-{ws}");
    conn.execute(
        "INSERT INTO agent_instances (id, request_hash, actor, status) VALUES (?1, 'h', ?2, 'active')",
        params![inst, hirer],
    )
    .expect("instance");
    conn.execute(
        "INSERT INTO agent_instance_members (instance_id, workspace_id, role, handle, path) VALUES (?1, ?2, 'agent', ?2, ?3)",
        params![inst, ws, format!("/tmp/aa-{ws}")],
    )
    .expect("member");
}

// ── L-1: the rules the switch needs ─────────────────────────────────

/// T-L1 (unit): in this build both rules are stubs that say `false`, so
/// the feature reads off. Bite: make a stub `true` and this goes red (and
/// T-L1a's turn-on stops answering 409 `admin_agents_not_available`).
#[test]
fn both_prerequisite_stubs_are_false_in_this_build() {
    assert!(!prereqs::owner_only_verbs_refuse_in_sessions(), "C-0.4 is not in this build");
    assert!(!prereqs::fenced_hirer_rule(), "C-0.3 is not in this build");
    assert!(!prereqs::met(), "the switch can't be turned on in this build");
}

/// Stored on is still off while the rules are missing; the env var named
/// in the PRD is never read (C-10.2, T-L1c).
#[test]
fn a_stored_on_reads_off_without_the_rules_and_no_env_turns_it_on() {
    let conn = db();
    set_server(&conn, true, "test", 1).expect("write");
    assert!(stored_server_on(&conn).expect("read"), "stored on");
    assert!(!server_on_with(&conn), "off: the rules aren't in this build");
    let _env = crate::test_env::EnvVar::set("K2_ADMIN_AGENTS", "1");
    set_server(&conn, false, "test", 2).expect("write");
    assert!(!server_on_with(&conn), "the env var has no effect");
    let _on = prereqs::forced::set(true);
    assert!(!server_on_with(&conn), "stored off stays off with the env var set");
    set_server(&conn, true, "test", 3).expect("write");
    assert!(server_on_with(&conn), "with the rules present, stored on is on");
}

/// C-10.3 / C-10.4: an unreadable switch is off for the server and for an
/// actor, and on for a target.
#[test]
fn unreadable_switches_fail_closed_each_way() {
    let _on = prereqs::forced::set(true);
    let conn = db();
    ws(&conn, "a");
    ws(&conn, "b");
    set_server(&conn, true, "test", 1).expect("server");
    set_agent(&conn, "a", true, "test", 1, &[]).expect("a on");
    assert!(actor_is_admin_with(&conn, "a"));
    assert!(touches_admin_agent_with(&conn, "a", "a"), "itself is an admin agent");
    assert!(!touches_admin_agent_with(&conn, "a", "b"), "b is managed");
    conn.execute_batch("DROP TABLE admin_agents;").expect("break the table");
    assert!(!actor_is_admin_with(&conn, "a"), "actor read error: not admin");
    assert!(target_is_admin_with(&conn, "b"), "target read error: admin");
    assert!(server_on_with(&conn), "the server switch is its own table");
    conn.execute_batch("DROP TABLE admin_agent_server;").expect("break the server table");
    assert!(!server_on_with(&conn), "unreadable server switch: off");
    assert!(!any_admin_agent_with(&conn), "server off: no admin agent");
}

/// A corrupt value (not 1) reads off.
#[test]
fn a_corrupt_server_value_reads_off() {
    let _on = prereqs::forced::set(true);
    let conn = db();
    conn.execute_batch("PRAGMA ignore_check_constraints = ON; INSERT INTO admin_agent_server (id, enabled) VALUES (1, 7);").expect("corrupt");
    assert!(!server_on_with(&conn), "7 is not on");
}

/// The server switch off means no actor is an admin agent, whatever its
/// own switch says, and the ordinary verbs are unchanged.
#[test]
fn with_the_server_off_no_agent_acts_as_an_admin_agent() {
    let _on = prereqs::forced::set(true);
    let conn = db();
    ws(&conn, "a");
    set_agent(&conn, "a", true, "test", 1, &[]).expect("a on");
    assert!(!actor_is_admin_with(&conn, "a"));
    assert!(!touches_admin_agent_with(&conn, "a", "a"));
    assert!(!any_admin_agent_with(&conn));
}

// ── C-2: the writer table ───────────────────────────────────────────

#[test]
fn the_table_has_one_row_per_writer() {
    let mut seen = std::collections::HashSet::new();
    for r in TABLE {
        assert!(seen.insert(r.writer), "{} is listed twice", r.writer);
    }
}

/// A writer not in the table is person only (C-2).
#[test]
fn an_unlisted_writer_is_person_only_both_ways() {
    for dir in [Dir::On, Dir::Off] {
        assert_eq!(class_of("access:a_switch_added_later", dir), Class::PersonOnly);
        assert_eq!(may("access:a_switch_added_later", dir, Target::Managed, &[]), Decision::PersonOnly);
    }
}

/// T-C1: every §3.3 row is person only (both ways for the switches).
#[test]
fn the_person_only_list_is_person_only() {
    let both = [
        "access:apps_build",
        "access:apps_manage_full",
        "access:app_users",
        "access:app_core",
        "access:compute_manage",
        "access:org_chart_manage",
        "access:voice_transcripts",
        "access:chat_manage",
        "access:vault_manage",
        "access:apps_manage",
        "access:apps_open",
        "access:app_review",
        "access:db_upgrade",
        "dns-manage",
        "mail-manage",
        "mail-send-mode:on",
        "agent.retire-force",
        "connection.self",
        "workspace.skip-permissions",
        "workspace.api-keys",
        "agents-manage-skin",
        "agent.principal",
        "agent.folder-grants",
        "agent.it-tier",
        "agent.port-grants",
        "workspace.remote-instruct",
        "mail.bcc",
        "mail.address-caps",
        "agent.quotas",
        "db.caps",
        "dns.manage-server",
        "agent.instructions",
        "agent.admin-agent",
    ];
    for w in both {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(may(w, dir, Target::Managed, &[w.to_string()]), Decision::PersonOnly, "{w} {dir:?}");
        }
    }
    assert_eq!(may("access:general_cards", Dir::On, Target::Managed, &[]), Decision::PersonOnly, "general cards on");
    assert_eq!(may("access:fence", Dir::Off, Target::Managed, &[]), Decision::PersonOnly, "fence off");
}

/// T-C1: every §3.2 loosening is a card in the default mode; the matching
/// tightenings are direct.
#[test]
fn every_loosening_is_a_card_by_default_and_every_tightening_is_direct() {
    let loosen = [
        "access:permission_cards",
        "access:compute",
        "access:sim",
        "access:desktop",
        "access:chat_refresh",
        "access:agents_manage",
        "heartbeat.resume-other",
        "agent.harness-switch",
        "connection.two-managed",
        "access:agents_hire",
        "access:projects_manage",
        "access:gardens_manage",
        "db-agent-access",
        "access:compute_operate",
        "agents-create-connections",
        "mail-send-mode",
        "card.allow",
        "card.always",
        "card.deny",
    ];
    for w in loosen {
        assert_eq!(may(w, Dir::On, Target::Managed, &[]), Decision::Card, "{w}");
    }
    for w in ["access:permission_cards", "access:general_cards", "access:compute", "access:agents_hire", "mail-send-mode", "db-agent-access"] {
        assert_eq!(may(w, Dir::Off, Target::Managed, &[]), Decision::Apply, "{w} off");
    }
    for w in ["access:fence", "heartbeat.pause", "session.stop", "agent.retire", "agent.hire", "chat.refresh-other"] {
        assert_eq!(may(w, Dir::On, Target::Managed, &[]), Decision::Apply, "{w}");
    }
}

/// C-6.14: the ask switch is never direct, whatever is ticked; nothing is
/// tickable until the Steward clears it (D-6).
#[test]
fn the_ask_switch_is_never_direct_and_nothing_is_tickable_yet() {
    let all: Vec<String> = TABLE.iter().map(|r| r.writer.to_string()).collect();
    assert_eq!(may("access:permission_cards", Dir::On, Target::Managed, &all), Decision::Card);
    for r in TABLE {
        assert!(!tickable(r.writer), "{} is tickable before the Steward cleared it", r.writer);
    }
    assert_eq!(may("access:compute", Dir::On, Target::Managed, &all), Decision::Card, "a tick that isn't cleared does nothing");
}

/// C-7.2 / D-4: the only exclusions are itself and other admin agents.
#[test]
fn itself_and_admin_agents_are_never_managed() {
    for r in TABLE {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(may(r.writer, dir, Target::Itself, &[]), Decision::PersonOnly, "{} on itself", r.writer);
            assert_eq!(may(r.writer, dir, Target::AdminAgent, &[]), Decision::TargetIsAdmin, "{} on an admin agent", r.writer);
        }
    }
}

/// C-1.3 (names): no direct or card writer is named for money.
#[test]
fn no_direct_or_card_writer_is_named_for_money() {
    for r in TABLE.iter().filter(|r| r.on != Class::PersonOnly || r.off != Class::PersonOnly) {
        assert_eq!(money_hit(r.writer), None, "{}", r.writer);
    }
    assert_eq!(money_hit("Your Compute BUDGET"), Some("budget"));
}

// ── C-8.3: self by path ─────────────────────────────────────────────

#[test]
fn nested_paths_both_ways_are_self() {
    let p = std::path::Path::new;
    assert!(same_or_nested(p("/srv/k2/kessel"), p("/srv/k2/kessel")));
    assert!(same_or_nested(p("/srv/k2/kessel"), p("/srv/k2/kessel/sub")));
    assert!(same_or_nested(p("/srv/k2/kessel/sub"), p("/srv/k2/kessel")));
    assert!(!same_or_nested(p("/srv/k2/kessel"), p("/srv/k2/kessel-two")));
    assert!(!same_or_nested(p("/srv/k2/a"), p("/srv/k2/b")));
}

// ── C-7: who hired whom ─────────────────────────────────────────────

#[test]
fn the_lineage_walks_hires_at_any_depth() {
    let conn = db();
    for w in ["k", "c1", "c2", "x"] {
        ws(&conn, w);
    }
    hire(&conn, "agent:k", "c1");
    hire(&conn, "agent:c1", "c2");
    hire(&conn, "owner-token", "x");
    assert!(in_lineage_with(&conn, "k", "c1"));
    assert!(in_lineage_with(&conn, "k", "c2"), "a hire's hire");
    assert!(!in_lineage_with(&conn, "k", "x"));
    assert!(!in_lineage_with(&conn, "c1", "k"), "never upwards");
    assert_eq!(hirer_of(&conn, "x").expect("read").as_deref(), Some("owner-token"));
    assert_eq!(hirer_of(&conn, "k").expect("read"), None, "no ledger row (C-7.3)");
    assert!(!is_members_agent_with(&conn, "x"), "the owner token's hire");
    assert!(!is_members_agent_with(&conn, "k"), "no ledger row: no Member to tell");
}

// ── L-4: the migration changes no existing row ──────────────────────

fn dump(conn: &Connection) -> std::collections::BTreeMap<String, Vec<String>> {
    let tables: Vec<String> = {
        let mut st = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name").expect("tables");
        let rows = st.query_map([], |r| r.get::<_, String>(0)).expect("rows");
        rows.collect::<Result<_, _>>().expect("names")
    };
    let mut out = std::collections::BTreeMap::new();
    for t in tables {
        let cols: Vec<String> = {
            let mut st = conn.prepare(&format!("PRAGMA table_info(\"{t}\")")).expect("info");
            let rows = st.query_map([], |r| r.get::<_, String>(1)).expect("cols");
            rows.collect::<Result<_, _>>().expect("col names")
        };
        let select = cols.iter().map(|c| format!("quote(\"{c}\")")).collect::<Vec<_>>().join(" || '|' || ");
        let mut st = conn.prepare(&format!("SELECT {select} FROM \"{t}\" ORDER BY 1")).expect("select");
        let rows = st.query_map([], |r| r.get::<_, String>(0)).expect("rows");
        let mut v: Vec<String> = rows.collect::<Result<_, _>>().expect("values");
        v.insert(0, cols.join("|"));
        out.insert(t, v);
    }
    out
}

/// T-L4: a real-shaped database (projects with switches set, a hire, a
/// card answer table) upgraded through 0341 keeps every table and every
/// row byte for byte; the only change is three new, empty tables.
#[test]
fn migration_0341_changes_no_existing_row() {
    let conn = Connection::open(":memory:").expect("memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("fk");
    crate::db::run_migrations_through(&conn, Some("0339_card_tiers")).expect("through 0339");
    for (id, fence) in [("w1", "fence"), ("w2", "off")] {
        conn.execute(
            "INSERT INTO projects (id, name, path, handle, isolation_mode, agents_can_request_permissions, agents_can_manage_org_chart) VALUES (?1, ?1, ?2, ?1, ?3, 1, 1)",
            params![id, format!("/tmp/l4-{id}"), fence],
        )
        .expect("project");
    }
    hire(&conn, "user:member1", "w2");
    let before = dump(&conn);
    crate::db::run_migrations(&conn).expect("through 0341");
    let mut after = dump(&conn);
    for t in ["admin_agent_server", "admin_agents", "admin_agent_reserved_names"] {
        let rows = after.remove(t).unwrap_or_else(|| panic!("{t} made"));
        assert_eq!(rows.len(), 1, "{t} starts empty (header only): {rows:?}");
        assert!(!before.contains_key(t), "{t} is new");
    }
    // The migration list itself: exactly one new name (its applied-at
    // stamps are the runner's own, not data).
    let names = |d: &std::collections::BTreeMap<String, Vec<String>>| -> std::collections::BTreeSet<String> {
        d["_migrations"].iter().skip(1).map(|r| r.split('|').nth(1).expect("name").to_string()).collect()
    };
    let added: Vec<String> = names(&after).difference(&names(&before)).cloned().collect();
    assert_eq!(added, vec!["'0341_admin_agents'".to_string()], "only 0341 is new");
    let mut before = before;
    before.remove("_migrations");
    after.remove("_migrations");
    assert_eq!(before, after, "every pre-existing table and row is byte-identical");
}

// ── teaching: the skill and the AGENTS.md pointer ───────────────────

/// Only an admin agent, only while the server switch reads on, gets the
/// pointer and the `k2-admin-agent` skill; off (this build) adds nothing
/// and the skill goes when the switch does. The skill and `k2 study
/// admin-agent` are one file. Bite: drop `admin_agent_on_for`'s server
/// check and the off half goes red.
#[test]
fn only_an_admin_agent_is_taught_and_only_while_on() {
    use crate::workspace::skill_regen::{
        admin_agent_on_for, compose_agents_md_public, sync_admin_agent_teaching, ADMIN_AGENT_SKILL_DIR,
        AGENTS_MD_ADMIN_AGENT_POINTER,
    };
    let _db = crate::db::scoped_for_test();
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let dir = home.path().join("kessel");
    std::fs::create_dir_all(dir.join(".k2")).expect("workspace");
    let path = dir.to_string_lossy().to_string();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES ('w-kes', 'kessel', ?1)", params![path]).expect("project");
        set_server(&conn, true, "test", 1).expect("server");
        set_agent(&conn, "w-kes", true, "test", 1, &[]).expect("agent");
    }
    let heading = "## You are an admin agent";
    assert!(AGENTS_MD_ADMIN_AGENT_POINTER.starts_with(heading));
    let skill = dir.join(".k2/skills").join(ADMIN_AGENT_SKILL_DIR).join("SKILL.md");
    // The rules missing (this build): nothing, whatever is stored.
    assert!(!admin_agent_on_for(&path));
    assert!(!compose_agents_md_public(&path).contains(heading));
    sync_admin_agent_teaching(&path);
    assert!(!skill.exists(), "no skill while off");
    {
        let _on = prereqs::forced::set(true);
        assert!(admin_agent_on_for(&path));
        assert!(compose_agents_md_public(&path).contains(heading), "the pointer while on");
        sync_admin_agent_teaching(&path);
        let text = std::fs::read_to_string(&skill).expect("the skill while on");
        assert!(text.contains("WHAT ONLY A PERSON DOES"), "{text}");
        assert!(text.contains("On a Mac, agents aren't fenced yet"), "{text}");
        let db = crate::db::shared();
        set_agent(&db.lock(), "w-kes", false, "test", 2, &[]).expect("off");
    }
    let _on = prereqs::forced::set(true);
    assert!(!compose_agents_md_public(&path).contains(heading), "not for an agent whose switch is off");
    sync_admin_agent_teaching(&path);
    assert!(!skill.exists(), "the skill goes with the switch");
}

/// C-3.3 / C-5.5 / C-12.3: the page says the Mac line once, that it can
/// still message agents that hold secrets, and "self-reported unless the
/// agent is fenced"; never "tamper-proof", and no release numbers.
#[test]
fn the_study_page_says_what_it_must_once() {
    let page = crate::skills::content::K2_ADMIN_AGENT_SKILL_BODY;
    let flat = page.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(flat.matches("On a Mac, agents aren't fenced yet, so these limits are kept by").count(), 1);
    assert!(flat.contains("It can still message agents that hold secrets."), "{flat}");
    assert!(flat.contains("self-reported unless the agent is fenced"), "{flat}");
    assert!(!flat.to_lowercase().contains("tamper-proof"));
    assert!(!flat.contains("0.46"), "no release numbers");
}

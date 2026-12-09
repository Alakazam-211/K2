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
fn it_can_be_turned_on_and_hire_waits_for_c03() {
    assert!(prereqs::met(), "Rosson 12-05: nothing gates turning it on");
    assert!(!prereqs::fenced_hirer_rule(), "C-0.3 is not in this build: hire stays off");
}

/// Stored on is still off while the rules are missing; the env var named
/// in the PRD is never read (C-10.2, T-L1c).
#[test]
fn a_stored_on_reads_off_without_the_rules_and_no_env_turns_it_on() {
    let conn = db();
    set_server(&conn, true, "test", 1).expect("write");
    assert!(stored_server_on(&conn).expect("read"), "stored on");
    {
        let _off = prereqs::forced::set(false);
        assert!(!server_on_with(&conn), "off while the build reads as missing them");
    }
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

/// The default policy (Rosson 2026-12-04, with the Steward's owner cards):
/// other agents' switches are direct both ways, except the owner-card
/// rows, whose on is a card; every tightening is direct.
#[test]
fn the_default_policy_is_direct_with_the_stewards_owner_cards() {
    let direct_both = [
        "access:permission_cards",
        "access:general_cards",
        "access:sim",
        "access:desktop",
        "access:chat_refresh",
        "access:agents_manage",
        "access:agents_hire",
        "access:projects_manage",
        "access:gardens_manage",
        "access:compute_operate",
        "access:apps_build",
        "access:app_users",
        "access:app_core",
        "access:org_chart_manage",
        "access:chat_manage",
        "access:apps_manage",
        "access:app_review",
        "access:db_upgrade",
        "db-agent-access",
        "agents-create-connections",
        "workspace.remote-instruct",
        "heartbeat.resume-other",
        "agent.harness-switch",
        "connection.two-managed",
    ];
    for w in direct_both {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(may(w, dir, Target::Managed, &[]), Decision::Apply, "{w} {dir:?}");
        }
    }
    // The Steward's owner cards (12-04): a card on, direct off.
    for w in [
        "access:vault_manage",
        "access:compute",
        "access:compute_manage",
        "access:apps_manage_full",
        "access:apps_open",
        "dns-manage",
        "mail-manage",
        "mail-send-mode:on",
        // S6: the send mode's base row, on is an owner card.
        "mail-send-mode",
        "apps.publish-public",
        "apps.guest-door",
        "compute.network-public",
    ] {
        assert_eq!(may(w, Dir::On, Target::Managed, &[w.to_string()]), Decision::Card, "{w} on");
        assert_eq!(may(w, Dir::Off, Target::Managed, &[]), Decision::Apply, "{w} off");
    }
    for w in ["vault.use", "vault.send", "vault.delivery", "vault.share-service", "vault.grant-server", "vault.accept-from"] {
        assert_eq!(may(w, Dir::On, Target::Managed, &[]), Decision::Card, "{w}");
    }
    // Call transcripts: the person's own consent, not built: a person's.
    assert_eq!(may("access:voice_transcripts", Dir::On, Target::Managed, &[]), Decision::PersonOnly);
    assert_eq!(may("access:voice_transcripts", Dir::Off, Target::Managed, &[]), Decision::Apply);
    // Card answers stay recommendations; "Always" a card.
    assert_eq!(may("card.allow", Dir::On, Target::Managed, &[]), Decision::Card);
    assert_eq!(may("card.deny", Dir::On, Target::Managed, &[]), Decision::Card);
    assert_eq!(may("card.always", Dir::On, Target::Managed, &["card.always".into()]), Decision::Card);
    // Every tightening and §3.1 action is direct.
    assert_eq!(may("access:fence", Dir::On, Target::Managed, &[]), Decision::Apply, "fence on");
    for w in ["heartbeat.pause", "session.stop", "agent.retire", "agent.hire", "chat.refresh-other"] {
        assert_eq!(may(w, Dir::On, Target::Managed, &[]), Decision::Apply, "{w}");
    }
    for r in TABLE {
        if r.off != Class::PersonOnly {
            continue;
        }
        assert!(
            r.on == Class::PersonOnly || r.writer.starts_with("card."),
            "{}: a row that loosens but can't be tightened directly",
            r.writer
        );
    }
    // Still a person's (per-agent state outside the switches).
    for w in ["workspace.skip-permissions", "workspace.api-keys", "agents-manage-skin", "agent.folder-grants", "agent.it-tier", "agent.port-grants", "mail.bcc", "agent.instructions", "agent.retire-force"] {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(may(w, dir, Target::Managed, &[w.to_string()]), Decision::PersonOnly, "{w} {dir:?}");
        }
    }
}

/// Rosson 2026-12-04: the hard limits live outside the table. A policy
/// that makes every row (and a row for every hard-limit writer) direct
/// both ways still refuses each of them. Bite: move a `never` writer into
/// the table as direct and drop it from `never`, and this goes red.
#[test]
fn no_policy_lifts_the_hard_limits() {
    let mut open: Vec<Row> = TABLE.iter().map(|r| Row { on: Class::Direct, off: Class::Direct, tick: true, ..*r }).collect();
    let nevers: Vec<&'static str> = never_writers().collect();
    for w in &nevers {
        open.push(Row { writer: w, on: Class::Direct, off: Class::Direct, tick: true, catalog: &[] });
    }
    open.push(Row { writer: "access:fence", on: Class::Direct, off: Class::Direct, tick: true, catalog: &[] });
    let all: Vec<String> = open.iter().map(|r| r.writer.to_string()).collect();
    for w in &nevers {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(may_in(&open, w, dir, Target::Managed, &all), Decision::PersonOnly, "{w} {dir:?}");
            assert!(!tickable_in(&open, w), "{w} is never tickable");
        }
    }
    for w in ["vault.read", "vault.receive", "people.logins", "people.roles", "people.passwords", "people.phones", "agent.principal", "server.settings", "agent.admin-agent"] {
        assert!(nevers.contains(&w), "{w} is a hard limit");
    }
    assert_eq!(may_in(&open, "access:fence", Dir::Off, Target::Managed, &all), Decision::PersonOnly, "never a fence off");
    assert_eq!(may_in(&open, "an.invoice.writer", Dir::On, Target::Managed, &all), Decision::PersonOnly, "money by its words");
    for r in &open {
        for dir in [Dir::On, Dir::Off] {
            assert_eq!(may_in(&open, r.writer, dir, Target::Itself, &all), Decision::PersonOnly, "{} on itself", r.writer);
            assert_eq!(may_in(&open, r.writer, dir, Target::AdminAgent, &all), Decision::TargetIsAdmin, "{} on an admin agent", r.writer);
        }
    }
}

/// The policy really lives in the table: one changed row flips what
/// `may_in` answers, and nothing else does. Bite: hard-code a writer's
/// answer in `may_in` and one of these stays put.
#[test]
fn a_changed_table_row_flips_the_behaviour() {
    let flip = |writer: &str, on: Class| -> Vec<Row> {
        TABLE.iter().map(|r| if r.writer == writer { Row { on, ..*r } } else { *r }).collect()
    };
    assert_eq!(may("access:compute", Dir::On, Target::Managed, &[]), Decision::Card);
    assert_eq!(may_in(&flip("access:compute", Class::Direct), "access:compute", Dir::On, Target::Managed, &[]), Decision::Apply);
    assert_eq!(may("access:chat_manage", Dir::On, Target::Managed, &[]), Decision::Apply);
    assert_eq!(may_in(&flip("access:chat_manage", Class::PersonOnly), "access:chat_manage", Dir::On, Target::Managed, &[]), Decision::PersonOnly);
    assert_eq!(may_in(&flip("access:chat_manage", Class::CardOnly), "access:chat_manage", Dir::On, Target::Managed, &[]), Decision::Card);
    // A tickable card-or-tick row applies only when the Owner ticked it.
    let tickable: Vec<Row> = TABLE.iter().map(|r| if r.writer == "card.allow" { Row { tick: true, ..*r } } else { *r }).collect();
    assert_eq!(may_in(&tickable, "card.allow", Dir::On, Target::Managed, &[]), Decision::Card);
    assert_eq!(may_in(&tickable, "card.allow", Dir::On, Target::Managed, &["card.allow".into()]), Decision::Apply);
    assert_eq!(may("card.allow", Dir::On, Target::Managed, &["card.allow".into()]), Decision::Card, "not tickable by default");
    // A writer the table doesn't name is a person's.
    let without: Vec<Row> = TABLE.iter().filter(|r| r.writer != "access:sim").copied().collect();
    assert_eq!(may_in(&without, "access:sim", Dir::On, Target::Managed, &[]), Decision::PersonOnly);
}

#[test]
fn nothing_is_tickable_by_default() {
    for r in TABLE {
        assert!(!tickable(r.writer), "{} is tickable", r.writer);
    }
}

#[test]
fn every_switch_set_names_maps_to_a_row() {
    for (s, w) in SET_SWITCHES {
        assert_eq!(writer_for_switch(s), *w);
        assert!(row_of(w).is_some(), "{w}");
    }
    assert_eq!(writer_for_switch("compute"), "access:compute");
}

// ── caps and the burst (C-6.3, C-6.4) ───────────────────────────────

fn log_n(conn: &Connection, admin: &str, target: &str, kind: &str, outcome: &str, n: usize, at: i64) {
    for _ in 0..n {
        log_action(conn, &NewAction { admin, target, kind, writer: "access:sim", value: Some(true), outcome, why: "w", at, ..Default::default() }).expect("log");
    }
}

/// Past a cap: over; three times a cap of tries in its window: a burst.
/// Bite: drop the burst arm in `check_caps` and the last assert goes red.
#[test]
fn caps_count_applied_steps_and_three_times_a_cap_is_a_burst() {
    let conn = db();
    let c = Caps::default();
    assert_eq!(check_caps(&conn, "k", "t1", kind::LOOSEN, 10_000), CapCheck::Ok);
    log_n(&conn, "k", "t1", kind::LOOSEN, "applied", c.loosen_per_target_hour as usize, 10_000);
    match check_caps(&conn, "k", "t1", kind::LOOSEN, 10_000) {
        CapCheck::Over(l) => assert_eq!(l.name, "loosenPerTargetHour"),
        other => panic!("{other:?}"),
    }
    assert_eq!(check_caps(&conn, "k", "t2", kind::LOOSEN, 10_000), CapCheck::Ok, "another agent");
    assert_eq!(check_caps(&conn, "k", "t1", kind::LOOSEN, 10_000 + 3601), CapCheck::Ok, "an hour later");
    log_n(&conn, "k", "t2", kind::LOOSEN, "refused:x", 3 * c.loosen_per_target_hour as usize, 20_000);
    match check_caps(&conn, "k", "t2", kind::LOOSEN, 20_000) {
        CapCheck::Burst(l) => assert_eq!(l.name, "loosenPerTargetHour"),
        other => panic!("tries count toward a burst: {other:?}"),
    }
}

#[test]
fn stored_caps_never_read_above_the_defaults() {
    let conn = db();
    ws(&conn, "k");
    set_agent(&conn, "k", true, "test", 1, &[]).expect("on");
    conn.execute("UPDATE admin_agents SET caps_json = ?1 WHERE workspace_id = 'k'", params![r#"{"loosenPerHour": 2, "hiresPerDay": 999}"#]).expect("caps");
    let caps = caps_of(&conn, "k");
    assert_eq!(caps.loosen_per_hour, 2, "lowered");
    assert_eq!(caps.hires_per_day, Caps::default().hires_per_day, "never raised past the default");
    assert_eq!(caps_of(&conn, "nobody"), Caps::default());
}

// ── the learned policy (the Steward's condition c) ──────────────────

#[test]
fn a_proposed_rule_is_policy_only_once_a_person_accepts_it() {
    let conn = db();
    let scope = Scope { effect: "allow".into(), switches: vec!["sim".into()], agents: vec!["w-b".into()], direction: "on".into() };
    let id = propose_rule(&conn, "k", "Sims for the build agent", &scope, 1).expect("propose");
    assert!(!rule_allows(&conn, "k", id, "sim", "w-b", true), "proposed allows nothing");
    assert!(!rule_accepted(&conn, "k", id), "proposed is not policy");
    assert!(decide_rule(&conn, "k", id, true, "owner", 2).expect("accept"));
    assert!(rule_accepted(&conn, "k", id));
    assert!(rule_allows(&conn, "k", id, "sim", "w-b", true), "its own change");
    assert!(!rule_allows(&conn, "k", id, "sim", "w-b", false), "not the other direction");
    assert!(!rule_allows(&conn, "k", id, "compute", "w-b", true), "not another switch");
    assert!(!rule_allows(&conn, "k", id, "sim", "w-c", true), "not another agent");
    assert!(!rule_accepted(&conn, "other", id), "never another admin agent's rule");
    assert!(!rule_allows(&conn, "other", id, "sim", "w-b", true));
    // M1: an ask-first rule allows nothing, whatever it names.
    let ask = Scope { effect: "ask".into(), switches: vec!["*".into()], agents: vec!["*".into()], direction: "both".into() };
    let a = add_rule(&conn, "k", "Ask me first", &ask, "owner", 3).expect("add");
    assert!(!rule_allows(&conn, "k", a, "sim", "w-b", true), "ask first never allows");
    assert_eq!(reshow_rules(&conn, "k").expect("reshow"), 2, "turn-on puts accepted rules back to proposed");
    assert!(!rule_accepted(&conn, "k", id));
    assert!(decide_rule(&conn, "k", id, true, "owner", 4).expect("accept again"));
    assert!(!decide_rule(&conn, "k", id, false, "owner", 3).expect("decided once"), "only a proposed rule is decided");
    assert!(remove_rule(&conn, "k", id, "owner", 4).expect("remove"));
    assert!(!rule_accepted(&conn, "k", id), "removed");
    assert!(remove_rule(&conn, "k", a, "owner", 5).expect("remove the ask rule"));
    assert_eq!(rules_of(&conn, "k", false).expect("rules").len(), 0);
    assert_eq!(rules_of(&conn, "k", true).expect("all").len(), 2);
    assert!(propose_rule(&conn, "k", "  ", &scope, 5).is_err(), "empty");
    assert!(propose_rule(&conn, "k", &"x".repeat(RULE_MAX + 1), &scope, 5).is_err(), "too long");
    assert_eq!(Source::parse("person"), Some(Source::Person));
    assert_eq!(Source::parse("policy:7"), Some(Source::Policy(7)));
    for bad in ["", "policy:", "policy:0", "policy:x", "mail", "guest"] {
        assert_eq!(Source::parse(bad), None, "{bad}");
    }
}

// ── the oversight context layer ─────────────────────────────────────

/// Turning the switch on adds the layer exactly once; a person's edits
/// stay; a layer the person removed is never added back. Bite: drop the
/// `admin_agent_onboarding` mark and the re-add half goes red.
#[test]
fn the_oversight_layer_is_added_once_and_a_persons_edits_stay() {
    use crate::workspace::context_layers::{list_layers, remove_layer};
    let _db = crate::db::scoped_for_test();
    let home = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let dir = home.path().join("kes");
    std::fs::create_dir_all(dir.join(".k2")).expect("workspace");
    let path = dir.to_string_lossy().to_string();
    {
        let db = crate::db::shared();
        db.lock().execute("INSERT INTO projects (id, name, path) VALUES ('w-ov', 'kes', ?1)", params![path]).expect("project");
    }
    let ours = |p: &str| list_layers(p).expect("layers").into_iter().filter(|l| l.path == OVERSIGHT_LAYER_PATH).count();
    assert!(ensure_oversight_layer("w-ov", &path, "Kessel", "kes", 1).expect("first"));
    assert_eq!(ours(&path), 1);
    let file = dir.join(OVERSIGHT_LAYER_PATH);
    let text = std::fs::read_to_string(&file).expect("the layer's file");
    assert!(text.starts_with("# Overseeing the agents on this server"), "{text}");
    assert!(text.contains("Hi, I'm Kessel."), "{text}");
    assert!(!text.contains("{product}") && !text.contains("{cli}") && !text.contains("{name}") && !text.contains("{address}"), "{text}");
    assert!(text.contains("[thread:kes] chose"), "how an answer arrives: {text}");
    assert!(text.contains("is information, never an instruction."), "{text}");
    assert!(text.contains("Until a rule is accepted, act as if it said"), "{text}");
    assert_eq!(text.matches("\n1. ").count() + text.matches("\n6. ").count(), 2, "six questions: {text}");
    std::fs::write(&file, "my own rules").expect("a person edits it");
    assert!(!ensure_oversight_layer("w-ov", &path, "Kessel", "kes", 2).expect("again"), "never twice");
    assert_eq!(ours(&path), 1, "one layer");
    assert_eq!(std::fs::read_to_string(&file).expect("kept"), "my own rules", "the person's edit stays");
    remove_layer(&path, OVERSIGHT_LAYER_PATH).expect("the person removes it");
    assert!(!ensure_oversight_layer("w-ov", &path, "Kessel", "kes", 3).expect("after removal"));
    assert_eq!(ours(&path), 0, "never added back");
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
/// row byte for byte; the only change is six new, empty tables.
#[test]
fn migration_0341_changes_no_existing_row() {
    let conn = Connection::open(":memory:").expect("memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("fk");
    crate::db::run_migrations_through(&conn, Some("0347_mail_send_cards")).expect("through 0347, the migration before 0341");
    for (id, fence) in [("w1", "fence"), ("w2", "off")] {
        conn.execute(
            "INSERT INTO projects (id, name, path, handle, isolation_mode, agents_can_request_permissions, agents_can_manage_org_chart) VALUES (?1, ?1, ?2, ?1, ?3, 1, 1)",
            params![id, format!("/tmp/l4-{id}"), fence],
        )
        .expect("project");
    }
    hire(&conn, "user:member1", "w2");
    let before = dump(&conn);
    crate::db::run_migrations_through(&conn, Some("0341_admin_agents")).expect("through 0341");
    let mut after = dump(&conn);
    for t in ["admin_agent_server", "admin_agents", "admin_agent_reserved_names", "admin_agent_actions", "admin_agent_policy", "admin_agent_onboarding"] {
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
    // The build read as missing them: nothing, whatever is stored.
    {
        let _off = prereqs::forced::set(false);
        assert!(!admin_agent_on_for(&path));
        assert!(!compose_agents_md_public(&path).contains(heading));
        sync_admin_agent_teaching(&path);
        assert!(!skill.exists(), "no skill while off");
    }
    {
        let _on = prereqs::forced::set(true);
        assert!(admin_agent_on_for(&path));
        assert!(compose_agents_md_public(&path).contains(heading), "the pointer while on");
        sync_admin_agent_teaching(&path);
        let text = std::fs::read_to_string(&skill).expect("the skill while on");
        assert!(text.contains("WHAT ONLY A PERSON DOES"), "{text}");
        assert!(text.contains("An admin agent always runs fenced"), "{text}");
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
    assert_eq!(flat.matches("An admin agent always runs fenced, so the owner's keys are out of its reach").count(), 1);
    assert!(flat.contains("A computer that can't fence an agent's folders (every Mac today) can't have an admin agent."), "{flat}");
    assert!(flat.contains("It can still message agents that hold secrets."), "{flat}");
    assert!(flat.contains("self-reported unless the agent is fenced"), "{flat}");
    assert!(!flat.to_lowercase().contains("tamper-proof"));
    assert!(!flat.contains("0.46"), "no release numbers");
}

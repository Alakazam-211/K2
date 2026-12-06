//! `publish.open` (0.46.20, Rosson): an agent's `publish open <site>` on one
//! of its own private sites is refused with no person's yes, and the refusal
//! asks for this card. A person's Allow records a one-shot grant for THAT
//! agent session and site, 10 minutes; the agent's next `publish open`
//! spends it and gets a one-time link that signs it in as the approver for
//! an hour. The approver is checked again when the grant is spent; the Allow
//! and the use are audited with the agent and the approver.
//!
//! Test DB, temp HOME; no network, no real agent is woken.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Floor, Grant, Proof, Undo, WallCoverage, WallMatch};
use serde_json::{json, Value};

use super::super::held::tests::{agent, answer_as, ask_ok, ask_refused, below_floor, card_of, last_turn, login, seed, view, Ws};
use super::*;
use crate::compute_routes::Who;

/// A box with a public address (`rosson`), as the open route needs.
fn with_address(_home: &crate::test_support::TempHome) {
    // The brand's home, as the code reads it (`~/.k5` in brand k5).
    std::fs::write(
        k2_core::paths::k2_home().join("tunnel.json"),
        json!({ "token": "tok_test", "subdomain": "rosson", "e2e": true }).to_string(),
    )
    .expect("tunnel.json");
    k2_core::tunnel::subdomains::store(k2_core::tunnel::subdomains::SubdomainMap { primary: "rosson".into(), ..Default::default() });
}

/// A private site of `ws`.
fn site_of(ws: &Ws, tag: &str) -> String {
    let label = format!("po{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::published_services::insert(&conn, &ws.id, &label, "true", &format!("/tmp/{}", ws.id), 41902, "tunnel", "stopped", "cmd", "").expect("service");
    label
}

fn open_as(who: &Who, label: &str) -> (String, Value) {
    let mut p = HashMap::new();
    p.insert("label".to_string(), label.to_string());
    let r = crate::publish_site_routes::handle_open(&p, who);
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn code_of(v: &Value) -> String {
    v["error"].as_object().and_then(|e| e.get("code")).or_else(|| v.get("code")).and_then(|c| c.as_str()).unwrap_or_default().to_string()
}

fn audit_lines(event: &str) -> Vec<Value> {
    k2_core::auth_audit::tail(200).expect("audit tail").into_iter().filter(|e| e["event"] == event).collect()
}

#[test]
fn the_card_is_an_admins_one_time_answer_walled_on_the_agents_refusal() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(OPEN).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant, r.spec.direction), (Floor::Admin, Proof::Click, Grant::OneTime, Direction::Loosen));
    assert!(matches!(r.spec.undo, Undo::None));
    assert_eq!(r.spec.coverage, WallCoverage::Code);
    assert_eq!(r.spec.walls.iter().map(|w| w.matches).collect::<Vec<_>>(), vec![WallMatch::Code { status: 403, code: "agent_open_needs_person" }]);
    assert_eq!(r.spec.params.iter().map(|p| p.key).collect::<Vec<_>>(), vec!["label"]);
    assert_eq!((r.spec.expiry.default_secs, r.spec.expiry.max_secs), (3600, 3600), "the card lapses in an hour");
    let floor = crate::routes::route_policy::lookup(OPEN_ROUTE).and_then(|x| x.post).expect("the open route has a POST floor");
    assert!(floor.admits(Role::Admin) && floor.admits(Role::Owner) && !floor.admits(Role::Member));
    assert!(crate::permission::walls::V1_ACTIONS.contains(&OPEN));
}

/// The report: refused, asked, a Member can't answer, an Admin's Allow lets
/// THAT session open THAT site once; the link signs in as the Admin for an
/// hour; both the Allow and the use are audited naming agent and approver.
#[test]
fn an_admins_allow_lets_that_session_open_that_site_once() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    with_address(&home);
    let me = seed("po");
    let l = site_of(&me, "a");

    let (s, v) = open_as(&agent(&me), &l);
    assert_eq!((s.as_str(), code_of(&v).as_str()), ("403 Forbidden", "agent_open_needs_person"), "{v}");
    assert_eq!(v["label"], json!(l), "{v}");

    let card = card_of(&ask_ok(&me, OPEN, json!({ "label": l })));
    let vw = view(&me, &card);
    let what = vw["whatChanges"].as_str().expect("whatChanges");
    assert_eq!(what, format!("Let {} open {l} once. It gets a one-time link that signs it in to that site as you for up to 1 hour.", me.handle), "{vw}");

    let member = login("pom", Role::Member);
    below_floor(answer_as(&member, &me, &card, json!({ "answer": "Allow" })), "admin");
    assert_eq!(code_of(&open_as(&agent(&me), &l).1), "agent_open_needs_person", "nothing granted before the Allow");

    let admin = login("poa", Role::Admin);
    let (s, a) = answer_as(&admin, &me, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    let turn = last_turn(&me);
    assert!(turn.contains("run your command again") && turn.contains(&l), "{turn}");

    // Another session of the same workspace, a shell tab, and another
    // workspace's agent: still refused, and the grant isn't spent.
    let other_session = Who::Agent { project_id: me.id.clone(), session_id: "another-session".into() };
    assert_eq!(code_of(&open_as(&other_session, &l).1), "agent_open_needs_person");
    let shell = Who::Shell { project_id: me.id.clone(), session_id: format!("sess-{}", &me.id[..8]) };
    assert_eq!(code_of(&open_as(&shell, &l).1), "person_only", "a shell tab never gets the card's grant");
    let them = seed("pox");
    assert_eq!(open_as(&agent(&them), &l).0, "404 Not Found", "another workspace's agent can't tell the site from nothing");

    // The asking session: one link, signed in as the Admin, for an hour.
    let (s, v) = open_as(&agent(&me), &l);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((v["oneTime"].as_bool(), v["sessionSecs"].as_i64()), (Some(true), Some(3600)), "{v}");
    let url = v["url"].as_str().expect("url");
    assert!(url.starts_with(&format!("https://{l}.")) && url.contains("/_k2/site/open?code="), "{url}");
    // Once.
    assert_eq!(code_of(&open_as(&agent(&me), &l).1), "agent_open_needs_person", "the yes is spent");

    let code = url.rsplit('=').next().expect("code");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let r = k2_core::site_visibility::redeem_open_code(&conn, &l, code).expect("redeem").expect("the link works");
        assert_eq!((r.user.as_str(), r.via.as_deref()), (admin.as_str(), Some(format!("agent:{}", me.id).as_str())));
        let s = k2_core::site_visibility::create_session_via(&conn, &l, k2_core::site_visibility::SessionKind::Open, &r.user, r.via.as_deref()).expect("session");
        assert_eq!(s.max_age, 3600, "an agent's session lasts an hour");
    }

    let grant = audit_lines("site-open-grant");
    let g = grant.iter().find(|e| e["outcome"].as_str().is_some_and(|o| o.contains(&format!("label={l} ")))).unwrap_or_else(|| panic!("no grant audit for {l}: {grant:?}"));
    assert_eq!(g["user"], format!("connect:{admin}"), "the approver: {g}");
    assert!(g["outcome"].as_str().expect("outcome").contains(&format!("agent={}", me.handle)), "the agent: {g}");
    let used = audit_lines("site-open-link");
    let u = used.iter().find(|e| e["outcome"].as_str().is_some_and(|o| o.contains(&format!("label={l} ")) && o.contains("minted via=agent:"))).unwrap_or_else(|| panic!("no use audit for {l}: {used:?}"));
    assert!(u["user"].as_str().expect("user").starts_with("agent:"), "the agent: {u}");
    assert!(u["outcome"].as_str().expect("outcome").contains(&format!("approver=connect:{admin}")), "the approver: {u}");
}

/// An approver who loses the Admin role between the Allow and the use:
/// the yes is spent and no link is minted.
#[test]
fn an_approver_who_is_no_longer_an_admin_opens_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    with_address(&home);
    let me = seed("pl");
    let l = site_of(&me, "l");
    let card = card_of(&ask_ok(&me, OPEN, json!({ "label": l })));
    let admin = login("pla", Role::Admin);
    let (s, a) = answer_as(&admin, &me, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    k2_core::connect_users::set_role(&admin, Role::Member).expect("demote");
    let (s, v) = open_as(&agent(&me), &l);
    assert_eq!((s.as_str(), code_of(&v).as_str()), ("403 Forbidden", "approver_lost_access"), "{v}");
    assert_eq!(code_of(&open_as(&agent(&me), &l).1), "agent_open_needs_person", "spent: ask again");
}

/// Only the agent's own sites, and a public one needs no card.
#[test]
fn another_workspaces_site_or_a_public_one_is_not_asked() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    with_address(&home);
    let me = seed("pf");
    let them = seed("pg");
    let theirs = site_of(&them, "t");
    let hint = ask_refused(&me, OPEN, json!({ "label": theirs }));
    assert!(hint.contains(&format!("isn't a site of {}", me.handle)), "{hint}");
    let mine = site_of(&me, "p");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::site_visibility::set_public(&conn, &mine, "launch", k2_core::site_visibility::SET_BY_UPGRADE).expect("public");
    }
    let hint = ask_refused(&me, OPEN, json!({ "label": mine }));
    assert!(hint.contains("is public"), "{hint}");
}

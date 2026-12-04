//! Join links (prd-compute-join-links-v1): the store, the hash at rest,
//! the limits, the throttle, the facts and the names.

use super::*;
use std::collections::BTreeMap;

fn conn() -> Connection {
    crate::db::isolated_test_connection()
}

fn binding_of(code: &str) -> String {
    pairing::code_binding(&pairing::normalize_code(code).expect("code normalizes"))
}

fn new(uses: u32) -> NewLink {
    NewLink { uses, ..NewLink::default() }
}

/// Every text value in the table, every column.
fn every_value(c: &Connection) -> Vec<String> {
    let mut stmt = c.prepare("SELECT * FROM compute_join_links").unwrap();
    let cols = stmt.column_count();
    let rows = stmt
        .query_map([], |r| {
            let mut out = Vec::new();
            for i in 0..cols {
                let v: rusqlite::types::Value = r.get(i)?;
                out.push(match v {
                    rusqlite::types::Value::Text(t) => t,
                    rusqlite::types::Value::Integer(n) => n.to_string(),
                    other => format!("{other:?}"),
                });
            }
            Ok(out)
        })
        .unwrap();
    rows.map(Result::unwrap).flatten().collect()
}

/// The table holds neither the code nor the binding the enroll socket
/// takes (a copy of the database can't join), only the at-rest hash.
#[test]
fn the_code_and_its_binding_are_never_stored() {
    let c = conn();
    let (code, row) = create(&c, &new(3), "owner", 1_000).unwrap();
    let normalized = pairing::normalize_code(&code).unwrap();
    let binding = binding_of(&code);
    let values = every_value(&c);
    for v in &values {
        assert!(!v.contains(&normalized) && !v.contains(&code), "the code is stored: {v}");
        assert!(!v.contains(&binding), "the binding is stored: {v}");
    }
    assert!(values.contains(&at_rest(&binding)), "the at-rest hash is what's kept: {values:?}");
    assert_ne!(at_rest(&binding), binding, "the hash is not the binding");
    assert_eq!(lookup(&c, &binding).expect("found by its binding").id, row.id);
    assert_eq!(lookup(&c, &at_rest(&binding)), None, "the stored hash itself is not a credential");
}

#[test]
fn each_join_takes_one_use_until_the_limit() {
    let c = conn();
    let (code, row) = create(&c, &new(2), "owner", 1_000).unwrap();
    let b = binding_of(&code);
    assert_eq!(row.uses_left(), 2);
    assert_eq!(take_use(&c, &b, 1_001).unwrap().unwrap().used, 1);
    assert_eq!(take_use(&c, &b, 1_002).unwrap().unwrap().used, 2);
    let r = take_use(&c, &b, 1_003).unwrap().unwrap_err();
    assert_eq!(r, JoinRefusal::UsedUp { uses: 2 });
    assert_eq!(r.code(), "join_link_used_up");
    assert!(r.message().contains("used 2 times, its limit"), "{}", r.message());
    assert_eq!(get(&c, &row.id).unwrap().used, 2, "a refused join takes nothing");
    assert_eq!(get(&c, &row.id).unwrap().state(1_003), LinkState::UsedUp);
    // A join that couldn't finish gives its use back.
    give_back(&c, &row.id);
    assert_eq!(take_use(&c, &b, 1_004).unwrap().unwrap().used, 2);
    give_back(&c, &row.id);
    give_back(&c, &row.id);
    give_back(&c, &row.id);
    assert_eq!(get(&c, &row.id).unwrap().used, 0, "never below zero");
}

#[test]
fn a_link_stops_at_its_expiry() {
    let c = conn();
    let n = NewLink { ttl_secs: 3_600, ..new(5) };
    let (code, row) = create(&c, &n, "owner", 1_000).unwrap();
    assert_eq!(row.expires_at, 4_600);
    let b = binding_of(&code);
    assert!(take_use(&c, &b, 4_599).unwrap().is_ok(), "good one second before");
    let r = take_use(&c, &b, 4_600).unwrap().unwrap_err();
    assert_eq!(r, JoinRefusal::Expired { at: 4_600 });
    assert_eq!(r.code(), "join_link_expired");
    assert!(r.message().starts_with("this join link expired on 1970-01-01 01:16 UTC"), "{}", r.message());
    assert_eq!(get(&c, &row.id).unwrap().used, 1, "the expired try took nothing");
}

#[test]
fn a_revoked_link_refuses_every_join() {
    let c = conn();
    let (code, row) = create(&c, &new(5), "owner", 1_000).unwrap();
    let b = binding_of(&code);
    let r = revoke(&c, &row.id, "login:ann", 1_100).unwrap();
    assert_eq!((r.revoked_by.as_deref(), r.revoked_at), (Some("login:ann"), Some(1_100)));
    assert_eq!(r.state(1_100), LinkState::Revoked);
    let refusal = take_use(&c, &b, 1_101).unwrap().unwrap_err();
    assert_eq!(refusal, JoinRefusal::Revoked);
    assert_eq!(refusal.code(), "join_link_revoked");
    assert_eq!(get(&c, &row.id).unwrap().used, 0);
    assert!(revoke(&c, &row.id, "owner", 1_200).unwrap_err().contains("already revoked"));
    assert!(revoke(&c, "jl-nope", "owner", 1_200).unwrap_err().contains("no join link jl-nope"));
}

#[test]
fn an_unknown_code_is_no_link() {
    let c = conn();
    create(&c, &new(5), "owner", 1_000).unwrap();
    let other = pairing::new_code().unwrap();
    assert!(take_use(&c, &binding_of(&other), 1_001).is_none(), "falls through to the one-time code book");
}

#[test]
fn limits_on_what_the_owner_asks() {
    let c = conn();
    for (n, want) in [
        (new(0), "uses is 1 to 100"),
        (new(101), "uses is 1 to 100"),
        (NewLink { ttl_secs: 599, ..new(1) }, "10 minutes to 30 days"),
        (NewLink { ttl_secs: MAX_TTL_SECS + 1, ..new(1) }, "10 minutes to 30 days"),
        (NewLink { label: Some("x".repeat(65)), ..new(1) }, "at most 64"),
        (NewLink { label: Some("a\nb".into()), ..new(1) }, "printable"),
        (NewLink { os: Some("windows".into()), ..new(1) }, "linux or macos"),
        (NewLink { auto_approve_max: Some(2), ..new(5) }, "needs automatic approval"),
        (NewLink { pre_approve: true, auto_approve_max: Some(0), ..new(5) }, "1 to the link's uses (5)"),
        (NewLink { pre_approve: true, auto_approve_max: Some(6), ..new(5) }, "1 to the link's uses (5)"),
    ] {
        let e = create(&c, &n, "owner", 1_000).unwrap_err();
        assert!(e.contains(want), "{n:?}: {e}");
    }
    assert_eq!(list(&c).len(), 0, "nothing was made");
    for i in 0..MAX_LIVE_LINKS {
        create(&c, &new(1), "owner", 1_000 + i as i64).unwrap();
    }
    let e = create(&c, &new(1), "owner", 2_000).unwrap_err();
    assert!(e.contains("20 join links are live already"), "{e}");
    // A revoked one frees a place.
    let first = list(&c).pop().unwrap();
    revoke(&c, &first.id, "owner", 2_001).unwrap();
    create(&c, &new(1), "owner", 2_002).unwrap();
}

#[test]
fn ttl_words() {
    assert_eq!(parse_ttl("30m").unwrap(), 1_800);
    assert_eq!(parse_ttl("24h").unwrap(), 86_400);
    assert_eq!(parse_ttl("7d").unwrap(), 604_800);
    assert_eq!(parse_ttl("2w").unwrap(), 1_209_600);
    assert_eq!(parse_ttl("900").unwrap(), 900);
    assert!(parse_ttl("soon").unwrap_err().contains("e.g. 30m, 24h or 7d"));
    assert!(parse_ttl("d").is_err());
}

#[test]
fn the_view_says_state_and_uses_left() {
    let c = conn();
    let (_, row) = create(&c, &NewLink { label: Some("ryzen pool".into()), os: Some("linux".into()), pre_approve: true, home: Home::Leave, ..new(4) }, "owner", 1_000).unwrap();
    let v = row.view(1_001);
    assert_eq!(v["state"], "live");
    assert_eq!(v["usesLeft"], 4);
    assert_eq!(v["label"], "ryzen pool");
    assert_eq!(v["os"], "linux");
    assert_eq!(v["preApprove"], true);
    assert_eq!(v["home"], "leave");
    assert!(v.get("atRest").is_none() && !v.to_string().contains("at_rest"), "no hash in a view: {v}");
}

#[test]
fn join_facts_leave_the_labels() {
    let labels = BTreeMap::from([
        ("join.hostname".to_string(), "box-1.lan".to_string()),
        ("join.cpus".to_string(), "16".to_string()),
        ("join.".to_string(), "dropped".to_string()),
        ("pool".to_string(), "ryzen".to_string()),
    ]);
    let (keep, facts) = split_facts(&labels);
    assert_eq!(keep, BTreeMap::from([("pool".to_string(), "ryzen".to_string())]));
    assert_eq!(facts, BTreeMap::from([("hostname".to_string(), "box-1.lan".to_string()), ("cpus".to_string(), "16".to_string())]));
    assert!(is_fact_label("join.os") && !is_fact_label("os"));
    // Bounded: 16 facts, keys up to 32, values cut to 64 with no control
    // characters.
    let mut many: BTreeMap<String, String> = (0..40).map(|i| (format!("join.f{i:02}"), "x".repeat(100))).collect();
    many.insert(format!("join.{}", "k".repeat(33)), "long key".into());
    many.insert("join.a".into(), "two\nlines".into());
    let (_, facts) = split_facts(&many);
    assert_eq!(facts.len(), FACTS_MAX);
    assert_eq!(facts["a"], "twolines");
    assert!(facts.values().all(|v| v.chars().count() <= 64), "{facts:?}");
    assert!(facts.keys().all(|k| k.len() <= 32));
}

#[test]
fn names_from_hostnames() {
    let fp = "abcdef0123456789".repeat(4);
    let none = |_: &str| false;
    assert_eq!(pick_name("NODE7-Vin", &fp, none).unwrap(), "node7-vin");
    assert_eq!(pick_name("Box_A", &fp, none).unwrap(), "box-a");
    assert_eq!(pick_name("box_1.local", &fp, none).unwrap(), "box-1");
    assert_eq!(pick_name("Box_A.local", &fp, none).unwrap(), pick_name("Box_A", &fp, none).unwrap());
    assert_eq!(pick_name("Alexs-MacBook_Pro.local", &fp, none).unwrap(), "alexs-macbook-pro");
    assert_eq!(pick_name("DESKTOP-AB12CD", &fp, none).unwrap(), "desktop-ab12cd");
    assert_eq!(pick_name("Alex's MacBook Pro", &fp, none).unwrap(), "alexs-macbook-pro");
    // Empty after stripping: the key's first 8.
    assert_eq!(pick_name("--", &fp, none).unwrap(), "node-abcdef01");
    assert_eq!(pick_name("!!!", &fp, none).unwrap(), "node-abcdef01");
    assert_eq!(pick_name("日本", &fp, none).unwrap(), "node-abcdef01");
    assert_eq!(pick_name(&"a".repeat(40), &fp, none).unwrap(), "a".repeat(32));
    // Collisions: a short suffix, and the whole stays within 32.
    let taken = |n: &str| n == "mini" || n == "mini-2";
    assert_eq!(pick_name("mini", &fp, taken).unwrap(), "mini-3");
    assert_eq!(pick_name("Box_A", &fp, |n: &str| n == "box-a").unwrap(), "box-a-2");
    let long = "a".repeat(32);
    let got = pick_name(&long, &fp, |n: &str| n == long).unwrap();
    assert_eq!(got, format!("{}-2", "a".repeat(30)));
    assert!(got.len() <= 32 && crate::compute::enroll::valid_name(&got), "{got}");
    let edge = format!("{}-bc", "a".repeat(29));
    assert_eq!(pick_name(&edge, &fp, |n: &str| n == edge).unwrap(), format!("{}-2", "a".repeat(29)), "no '--' when the cut lands on a dash");
    assert_eq!(pick_name("--", &fp, |n: &str| n == "node-abcdef01").unwrap(), "node-abcdef01-2");
    assert_eq!(pick_name("mini", &fp, |_| true), None);
    assert_eq!(link_of(Some("link:jl-1")), Some("jl-1"));
    assert_eq!(link_of(Some("owner")), None);
    assert_eq!(link_of(Some("link:")), None);
}

#[test]
fn the_throttle_counts_misses_in_a_window() {
    let mut t = Throttle::default();
    for i in 0..(THROTTLE_MAX_MISSES as i64 - 1) {
        t.note_miss(1_000 + i);
    }
    assert!(!t.throttled(1_100));
    t.note_miss(1_100);
    assert!(t.throttled(1_100), "the 60th miss in 10 minutes throttles");
    assert!(t.throttled(1_000 + THROTTLE_WINDOW_SECS - 1));
    assert!(!t.throttled(1_000 + THROTTLE_WINDOW_SECS), "the oldest left the window");
}

/// While throttled, `until` says when the oldest miss leaves the window.
#[test]
fn the_throttle_says_when_it_lets_joins_in() {
    let mut t = Throttle::default();
    assert_eq!(t.until(1_000), None);
    for i in 0..THROTTLE_MAX_MISSES as i64 {
        t.note_miss(1_000 + i);
    }
    assert_eq!(t.until(1_100), Some(1_000 + THROTTLE_WINDOW_SECS));
    // Two more: the third-oldest must leave.
    t.note_miss(1_101);
    t.note_miss(1_102);
    assert_eq!(t.until(1_102), Some(1_002 + THROTTLE_WINDOW_SECS));
    assert_eq!(t.until(1_002 + THROTTLE_WINDOW_SECS), None, "let in at exactly that time");
}

/// When a link stopped taking machines, for the list's 7-day window.
#[test]
fn a_link_says_when_it_ended() {
    let c = conn();
    let (_, l) = create(&c, &new(1), "owner", 1_000).unwrap();
    assert_eq!(l.ended_at(1_500, None), None, "live");
    let mut used = l.clone();
    used.used = 1;
    assert_eq!(used.ended_at(1_500, Some(1_200)), Some(1_200), "used up at its last use");
    assert_eq!(l.ended_at(l.expires_at, None), Some(l.expires_at), "expired");
    let r = revoke(&c, &l.id, "owner", 1_300).unwrap();
    assert_eq!(r.ended_at(1_500, None), Some(1_300), "revoked");
    assert_eq!(os_word("macos"), "macOS");
}

/// Two joins racing for the last use: one gets it.
#[test]
fn the_last_use_goes_once() {
    let c = conn();
    let (code, _) = create(&c, &new(1), "owner", 1_000).unwrap();
    let b = binding_of(&code);
    let got: Vec<bool> = (0..3).map(|_| take_use(&c, &b, 1_001).unwrap().is_ok()).collect();
    assert_eq!(got, vec![true, false, false]);
}

/// 0353 is safe to run twice.
#[test]
fn migration_0353_runs_twice() {
    let c = conn();
    let sql = include_str!("../../drizzle_sql/0353_compute_join_links.sql");
    for part in sql.split("--> statement-breakpoint") {
        c.execute_batch(part).expect("0353 again is a no-op");
    }
    create(&c, &new(1), "owner", 1).unwrap();
}

#[test]
fn uses_record_facts_and_decisions() {
    let c = conn();
    let facts = BTreeMap::from([("os".to_string(), "linux".to_string())]);
    record_use(&c, "jl-1", "n-1", "box-1", &facts, "relay", "0.47.1", 50).unwrap();
    let u = use_for_node(&c, "n-1").unwrap();
    assert_eq!((u.link_id.as_str(), u.name.as_str(), u.route.as_str(), u.joined_at), ("jl-1", "box-1", "relay", 50));
    assert_eq!(u.facts, facts);
    decide_use(&c, "n-1", "approved", "owner", 60);
    decide_use(&c, "n-1", "rejected", "owner", 70);
    let u = use_for_node(&c, "n-1").unwrap();
    assert_eq!((u.decision.as_deref(), u.decided_at), (Some("approved"), Some(60)), "decided once");
    assert_eq!(uses_of_link(&c, "jl-1").len(), 1);
}

/// An optional cap on automatic approval (off by default): a pre-approved
/// link approves at most that many; the rest join and wait for the owner.
#[test]
fn a_capped_auto_approve_link_approves_only_up_to_its_cap() {
    let c = conn();
    let (_, open) = create(&c, &NewLink { pre_approve: true, ..new(5) }, "owner", 1_000).unwrap();
    assert_eq!(open.auto_approve_max, None, "no cap by default");
    for _ in 0..5 {
        assert!(take_auto_approve(&c, &open.id), "an uncapped auto-approve link approves every use");
    }
    let (_, capped) = create(&c, &NewLink { pre_approve: true, auto_approve_max: Some(2), ..new(5) }, "owner", 1_000).unwrap();
    assert_eq!(capped.auto_approve_max, Some(2));
    assert!(take_auto_approve(&c, &capped.id));
    assert!(take_auto_approve(&c, &capped.id));
    assert!(!take_auto_approve(&c, &capped.id), "the third waits for the owner");
    assert_eq!(get(&c, &capped.id).unwrap().auto_approved, 2);
    let (_, plain) = create(&c, &new(5), "owner", 1_000).unwrap();
    assert!(!take_auto_approve(&c, &plain.id), "a link without automatic approval never approves");
    assert_eq!(plain.view(1_001)["autoApproveMax"], serde_json::Value::Null);
    assert_eq!(get(&c, &capped.id).unwrap().view(1_001)["autoApproveMax"], 2);
}

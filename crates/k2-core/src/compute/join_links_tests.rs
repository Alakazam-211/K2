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

/// The tests' key for [`at_rest`] (the daemon's is [`pepper`]).
const PEP: &[u8] = b"test-pepper-0123456789abcdef-0123";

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
    let (code, row) = create(&c, PEP, &new(3), "owner", 1_000).unwrap();
    let normalized = pairing::normalize_code(&code).unwrap();
    let binding = binding_of(&code);
    let values = every_value(&c);
    for v in &values {
        assert!(!v.contains(&normalized) && !v.contains(&code), "the code is stored: {v}");
        assert!(!v.contains(&binding), "the binding is stored: {v}");
    }
    assert!(values.contains(&at_rest(PEP, &binding)), "the at-rest hash is what's kept: {values:?}");
    assert_ne!(at_rest(PEP, &binding), binding, "the hash is not the binding");
    assert_eq!(lookup(&c, PEP, &binding).expect("found by its binding").id, row.id);
    assert_eq!(lookup(&c, PEP, &at_rest(PEP, &binding)), None, "the stored hash itself is not a credential");
}

/// The stored value is keyed (Steward S1): without the key, which lives
/// outside the database, a copy of the table can't test guesses.
#[test]
fn the_stored_hash_is_keyed_outside_the_database() {
    let c = conn();
    let (code, row) = create(&c, PEP, &new(3), "owner", 1_000).unwrap();
    let binding = binding_of(&code);
    let other: &[u8] = b"another-servers-pepper-0123456789";
    assert_ne!(at_rest(PEP, &binding), at_rest(other, &binding), "the key changes the stored value");
    let unkeyed = crypto::hex(&crypto::sha256(&crypto::signed_bytes(AT_REST_DOMAIN, &[binding.as_bytes()])));
    assert_ne!(at_rest(PEP, &binding), unkeyed, "never a plain hash anyone can recompute");
    assert!(!every_value(&c).contains(&unkeyed), "the table has no unkeyed hash");
    assert_eq!(lookup(&c, other, &binding), None, "the wrong key finds nothing");
    assert_eq!(lookup(&c, PEP, &binding).expect("the right key finds it").id, row.id);
    assert!(take_use(&c, other, &binding, 1_001).is_none(), "nor takes a use");
}

#[test]
fn each_join_takes_one_use_until_the_limit() {
    let c = conn();
    let (code, row) = create(&c, PEP, &new(2), "owner", 1_000).unwrap();
    let b = binding_of(&code);
    assert_eq!(row.uses_left(), 2);
    assert_eq!(take_use(&c, PEP, &b, 1_001).unwrap().unwrap().used, 1);
    assert_eq!(take_use(&c, PEP, &b, 1_002).unwrap().unwrap().used, 2);
    let r = take_use(&c, PEP, &b, 1_003).unwrap().unwrap_err();
    assert_eq!(r, JoinRefusal::UsedUp { uses: 2 });
    assert_eq!(r.code(), "join_link_used_up");
    assert!(r.message().contains("used 2 times, its limit"), "{}", r.message());
    assert_eq!(get(&c, &row.id).unwrap().used, 2, "a refused join takes nothing");
    assert_eq!(get(&c, &row.id).unwrap().state(1_003), LinkState::UsedUp);
    // A join that couldn't finish gives its use back.
    give_back(&c, &row.id);
    assert_eq!(take_use(&c, PEP, &b, 1_004).unwrap().unwrap().used, 2);
    give_back(&c, &row.id);
    give_back(&c, &row.id);
    give_back(&c, &row.id);
    assert_eq!(get(&c, &row.id).unwrap().used, 0, "never below zero");
}

#[test]
fn a_link_stops_at_its_expiry() {
    let c = conn();
    let n = NewLink { ttl_secs: 3_600, ..new(5) };
    let (code, row) = create(&c, PEP, &n, "owner", 1_000).unwrap();
    assert_eq!(row.expires_at, 4_600);
    let b = binding_of(&code);
    assert!(take_use(&c, PEP, &b, 4_599).unwrap().is_ok(), "good one second before");
    let r = take_use(&c, PEP, &b, 4_600).unwrap().unwrap_err();
    assert_eq!(r, JoinRefusal::Expired { at: 4_600 });
    assert_eq!(r.code(), "join_link_expired");
    assert!(r.message().starts_with("this join link expired on 1970-01-01 01:16 UTC"), "{}", r.message());
    assert_eq!(get(&c, &row.id).unwrap().used, 1, "the expired try took nothing");
}

#[test]
fn a_revoked_link_refuses_every_join() {
    let c = conn();
    let (code, row) = create(&c, PEP, &new(5), "owner", 1_000).unwrap();
    let b = binding_of(&code);
    let r = revoke(&c, &row.id, "login:ann", 1_100).unwrap();
    assert_eq!((r.revoked_by.as_deref(), r.revoked_at), (Some("login:ann"), Some(1_100)));
    assert_eq!(r.state(1_100), LinkState::Revoked);
    let refusal = take_use(&c, PEP, &b, 1_101).unwrap().unwrap_err();
    assert_eq!(refusal, JoinRefusal::Revoked);
    assert_eq!(refusal.code(), "join_link_revoked");
    assert_eq!(get(&c, &row.id).unwrap().used, 0);
    assert!(revoke(&c, &row.id, "owner", 1_200).unwrap_err().contains("already revoked"));
    assert!(revoke(&c, "jl-nope", "owner", 1_200).unwrap_err().contains("no join link jl-nope"));
}

#[test]
fn an_unknown_code_is_no_link() {
    let c = conn();
    create(&c, PEP, &new(5), "owner", 1_000).unwrap();
    let other = pairing::new_code().unwrap();
    assert!(take_use(&c, PEP, &binding_of(&other), 1_001).is_none(), "falls through to the one-time code book");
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
        let e = create(&c, PEP, &n, "owner", 1_000).unwrap_err();
        assert!(e.contains(want), "{n:?}: {e}");
    }
    assert_eq!(list(&c).len(), 0, "nothing was made");
    for i in 0..MAX_LIVE_LINKS {
        create(&c, PEP, &new(1), "owner", 1_000 + i as i64).unwrap();
    }
    let e = create(&c, PEP, &new(1), "owner", 2_000).unwrap_err();
    assert!(e.contains("20 join links are live already"), "{e}");
    // A revoked one frees a place.
    let first = list(&c).pop().unwrap();
    revoke(&c, &first.id, "owner", 2_001).unwrap();
    create(&c, PEP, &new(1), "owner", 2_002).unwrap();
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
    let (_, row) = create(&c, PEP, &NewLink { label: Some("ryzen pool".into()), os: Some("linux".into()), pre_approve: true, home: Home::Leave, ..new(4) }, "owner", 1_000).unwrap();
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
    // Keys: a-z 0-9 _ . - only (no control characters, no other bytes).
    let odd = BTreeMap::from([
        ("join.os\u{7}".to_string(), "bell".to_string()),
        ("join.os\nname".to_string(), "newline".to_string()),
        ("join.OS".to_string(), "upper".to_string()),
        ("join.mem_mb".to_string(), "8192".to_string()),
    ]);
    let (_, facts) = split_facts(&odd);
    assert_eq!(facts, BTreeMap::from([("mem_mb".to_string(), "8192".to_string())]), "only the clean key stays");
    // The name a machine asked for: no control characters, at most 64.
    assert_eq!(asked_name("box\u{1b}[2Ja\nb"), "box[2Jab");
    assert_eq!(asked_name(&"x".repeat(100)).len(), 64);
}

#[test]
fn names_from_hostnames() {
    let fp = "abcdef0123456789".repeat(4);
    let none = |_: &str| false;
    assert_eq!(pick_name("BUILD07-Vin", &fp, none).unwrap(), "build07-vin");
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
        t.note_miss("peer:10.0.0.9", 1_000 + i);
    }
    assert!(!t.throttled("peer:10.0.0.9", 1_100));
    t.note_miss("peer:10.0.0.9", 1_100);
    assert!(t.throttled("peer:10.0.0.9", 1_100), "the 60th miss in 10 minutes throttles that source");
    assert!(t.throttled("peer:10.0.0.9", 1_000 + THROTTLE_WINDOW_SECS - 1));
    assert!(!t.throttled("peer:10.0.0.9", 1_000 + THROTTLE_WINDOW_SECS), "the oldest left the window");
}

/// One noisy source turns only itself away (Steward S2); everyone's
/// misses together hit the server's higher ceiling.
#[test]
fn the_throttle_is_per_source_with_a_server_ceiling() {
    let mut t = Throttle::default();
    for i in 0..THROTTLE_MAX_MISSES as i64 {
        t.note_miss("relay:203.0.113.7", 1_000 + i);
    }
    assert!(t.throttled("relay:203.0.113.7", 1_100), "the noisy source is turned away");
    assert!(!t.throttled("relay:198.51.100.4", 1_100), "another source still joins");
    assert!(!t.throttled("peer:192.168.1.20", 1_100), "a machine on the LAN still joins");
    assert_eq!(t.until(1_100), None, "the server as a whole isn't throttled");
    assert_eq!(t.until_for("relay:203.0.113.7", 1_100), Some(1_000 + THROTTLE_WINDOW_SECS));
    // Many sources, each under its own limit, together past the ceiling.
    let mut t = Throttle::default();
    for i in 0..THROTTLE_GLOBAL_MAX_MISSES {
        t.note_miss(&format!("relay:10.1.{}.{}", i / 250, i % 250), 2_000);
    }
    assert!(t.throttled("peer:192.168.1.20", 2_001), "past the server's ceiling every join waits");
    assert_eq!(t.until(2_001), Some(2_000 + THROTTLE_WINDOW_SECS));
    assert!(THROTTLE_GLOBAL_MAX_MISSES > THROTTLE_MAX_MISSES);
}

/// While throttled, `until` says when the oldest miss leaves the window.
#[test]
fn the_throttle_says_when_it_lets_joins_in() {
    let mut t = Throttle::default();
    assert_eq!(t.until_for("peer:a", 1_000), None);
    for i in 0..THROTTLE_MAX_MISSES as i64 {
        t.note_miss("peer:a", 1_000 + i);
    }
    assert_eq!(t.until_for("peer:a", 1_100), Some(1_000 + THROTTLE_WINDOW_SECS));
    // Two more: the third-oldest must leave.
    t.note_miss("peer:a", 1_101);
    t.note_miss("peer:a", 1_102);
    assert_eq!(t.until_for("peer:a", 1_102), Some(1_002 + THROTTLE_WINDOW_SECS));
    assert_eq!(t.until_for("peer:a", 1_002 + THROTTLE_WINDOW_SECS), None, "let in at exactly that time");
}

/// When a link stopped taking machines, for the list's 7-day window.
#[test]
fn a_link_says_when_it_ended() {
    let c = conn();
    let (_, l) = create(&c, PEP, &new(1), "owner", 1_000).unwrap();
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
    let (code, _) = create(&c, PEP, &new(1), "owner", 1_000).unwrap();
    let b = binding_of(&code);
    let got: Vec<bool> = (0..3).map(|_| take_use(&c, PEP, &b, 1_001).unwrap().is_ok()).collect();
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
    create(&c, PEP, &new(1), "owner", 1).unwrap();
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
    let (_, open) = create(&c, PEP, &NewLink { pre_approve: true, ..new(5) }, "owner", 1_000).unwrap();
    assert_eq!(open.auto_approve_max, None, "no cap by default");
    for _ in 0..5 {
        assert!(take_auto_approve(&c, &open.id), "an uncapped auto-approve link approves every use");
    }
    let (_, capped) = create(&c, PEP, &NewLink { pre_approve: true, auto_approve_max: Some(2), ..new(5) }, "owner", 1_000).unwrap();
    assert_eq!(capped.auto_approve_max, Some(2));
    assert!(take_auto_approve(&c, &capped.id));
    assert!(take_auto_approve(&c, &capped.id));
    assert!(!take_auto_approve(&c, &capped.id), "the third waits for the owner");
    assert_eq!(get(&c, &capped.id).unwrap().auto_approved, 2);
    let (_, plain) = create(&c, PEP, &new(5), "owner", 1_000).unwrap();
    assert!(!take_auto_approve(&c, &plain.id), "a link without automatic approval never approves");
    assert_eq!(plain.view(1_001)["autoApproveMax"], serde_json::Value::Null);
    assert_eq!(get(&c, &capped.id).unwrap().view(1_001)["autoApproveMax"], 2);
}

/// A machine a pre-approved link approved is limited until the owner
/// confirms it (Steward S4): `compute:<ws>/*` secrets and git access don't
/// cover it; the owner's confirm lifts that.
#[test]
fn a_pre_approved_machine_waits_for_the_owners_confirm() {
    use crate::compute::store;
    let c = conn();
    store::insert_pending_node(&c, "n1", "box-1", "fp1", "pem", &BTreeMap::new(), "link:jl-1", "123456", 1).unwrap();
    store::confirm_node(&c, "n1", "link:jl-1 (pre-approved)", 2).unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    assert_eq!(n.state, "active");
    assert!(n.awaits_owner_confirm() && n.owned_for_secrets() && !n.covered_by_star(), "active, but * doesn't cover it");
    let star = crate::compute::git::GrantRow {
        workspace_id: "w".into(),
        repo: "o/r".into(),
        nodes: crate::compute::git::ALL_NODES.into(),
        shared: false,
        granted_by: "owner".into(),
        granted_at: 1,
    };
    assert!(!crate::compute::git::covers(&star, &n), "no git access for every machine yet");
    // The owner's confirm.
    store::owner_confirm_node(&c, "n1", "owner", 3).unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    assert!(!n.awaits_owner_confirm() && n.covered_by_star(), "confirmed: * covers it");
    assert!(crate::compute::git::covers(&star, &n));
    assert!(store::owner_confirm_node(&c, "n1", "owner", 4).is_err(), "once");
    // A machine the owner approved was never limited.
    store::insert_pending_node(&c, "n2", "box-2", "fp2", "pem", &BTreeMap::new(), "link:jl-1", "123456", 1).unwrap();
    store::confirm_node(&c, "n2", "owner", 2).unwrap();
    assert!(!store::node_by_id(&c, "n2").unwrap().awaits_owner_confirm());
}

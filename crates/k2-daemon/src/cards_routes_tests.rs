//! `/cli/cards/answers*` (prd-permission-card-tiers-v1 §7.5): people only,
//! GET only, the schema-1 shape.

use super::*;
use k2_core::connect_users::Role;
use serde_json::Value;

fn call(path: &str, who: &Who, is_post: bool, q: &[(&str, &str)]) -> (u16, Value) {
    let params: HashMap<String, String> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let r = handle(path, who, is_post, &params);
    let code: u16 = r.status.split_whitespace().next().and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("status {}", r.status));
    (code, serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json ({e}): {}", r.body)))
}

fn row(i: i64, tier: &str, ws: &str) -> k2_core::card_answers::NewRow {
    k2_core::card_answers::NewRow {
        event: "answered".into(),
        at: 1_790_000_000 + i,
        tier: tier.into(),
        kind: if tier == "admin" { "permission".into() } else { "choose".into() },
        asked_by_kind: "agent".into(),
        asked_by_workspace_id: Some(ws.into()),
        on_behalf_of_source: "owner_default".into(),
        approver_kind: "owner_token".into(),
        approver_id: "owner".into(),
        auth_method: "owner_token".into(),
        proof: "click".into(),
        surface: "cli".into(),
        surface_source: "observed".into(),
        place: "cli".into(),
        decision: "answered".into(),
        shown_sha256: k2_core::card_answers::sha256_hex(b"x"),
        scope_kind: "thing".into(),
        grant: "none".into(),
        outcome: "none".into(),
        ..Default::default()
    }
}

#[test]
fn the_record_is_read_by_people_at_admin_only_and_never_written_here() {
    let _home = k2_core::test_env::TempHome::new();
    // Its own DB: it counts the whole record, and in a run of every test in
    // one process other tests append to the shared one.
    let _db = k2_core::db::scoped_for_test();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for i in 1..=3 {
            k2_core::card_answers::append(&conn, &row(i, if i == 2 { "admin" } else { "general" }, "ws-a")).expect("append");
        }
        k2_core::card_answers::append(&conn, &row(4, "general", "ws-b")).expect("append");
    }
    let owner = Who::Owner;
    let admin = Who::Login { username: "ad".into(), role: Role::Admin };
    let (st, v) = call(ANSWERS, &owner, false, &[]);
    assert_eq!(st, 200, "{v}");
    let rows = v["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 4);
    // Every schema-1 column, snake_case.
    for (name, _, _) in k2_core::card_answers::COLUMNS {
        assert!(rows[0].get(*name).is_some(), "column {name} missing: {}", rows[0]);
    }
    let (st, v) = call(ANSWERS, &admin, false, &[("tier", "admin")]);
    assert_eq!((st, v["rows"].as_array().map(Vec::len)), (200, Some(1)), "{v}");
    let (_, v) = call(ANSWERS, &admin, false, &[("workspace", "ws-b")]);
    assert_eq!(v["rows"].as_array().map(Vec::len), Some(1), "{v}");
    let (_, v) = call(ANSWERS, &admin, false, &[("limit", "2")]);
    assert_eq!((v["rows"].as_array().map(Vec::len), v["next_after_seq"].as_i64()), (Some(2), Some(2)), "{v}");
    let (_, v) = call(ANSWERS, &admin, false, &[("after_seq", "2")]);
    assert_eq!(v["rows"][0]["seq"], 3, "{v}");
    let (st, v) = call(ANSWERS, &admin, false, &[("tier", "gold")]);
    assert_eq!((st, v["error"]["code"].as_str()), (400, Some("bad_tier")));
    let (st, v) = call(VERIFY, &owner, false, &[]);
    assert_eq!((st, v["kind"].as_str(), v["total"].as_u64()), (200, Some("ok"), Some(4)), "{v}");

    // 0.47.2 (C-155): an agent reads its own workspace's answers only;
    // naming another workspace is refused. Its pending list stays people's.
    for who in [Who::Agent { project_id: "ws-a".into(), session_id: "s".into() }, Who::Shell { project_id: "ws-a".into(), session_id: "s".into() }] {
        let (st, v) = call(ANSWERS, &who, false, &[]);
        assert_eq!(st, 200, "{who:?}: {v}");
        let rows = v["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 3, "its own three, never ws-b's: {v}");
        assert!(rows.iter().all(|r| r["asked_by_workspace_id"] == "ws-a"), "{v}");
        let (st, v) = call(ANSWERS, &who, false, &[("workspace", "ws-b")]);
        assert_eq!((st, v["error"]["code"].as_str()), (403, Some("own_workspace_only")), "{v}");
        let (st, v) = call(AGENTS, &who, false, &[("workspace", "ws-b")]);
        assert_eq!(st, 403, "{v}");
        let (st, v) = call(VERIFY, &who, false, &[]);
        assert_eq!(st, 200, "{v}");
        let (st, v) = call(PENDING, &who, false, &[]);
        assert_eq!((st, v["error"]["code"].as_str()), (403, Some(CODE_PEOPLE_ONLY)), "{v}");
    }
    for who in [
        Who::Login { username: "m".into(), role: Role::Member },
        Who::Wrong,
        Who::Invalid,
    ] {
        for p in ROUTES {
            let (st, v) = call(p, &who, false, &[]);
            assert_eq!((st, v["error"]["code"].as_str()), (403, Some(CODE_PEOPLE_ONLY)), "{p} {who:?}: {v}");
        }
    }
    for p in ROUTES {
        let (st, _) = call(p, &owner, true, &[]);
        assert_eq!(st, 405, "{p}: read-only");
    }
}

//! `k2 msg log` / `k2 msg show` (0.47.5): an agent reads its own
//! workspace's messages only (another workspace is a 403, another
//! workspace's message a 404), the filters, a federated row either way,
//! the text from its Chatter doc, and a missing id.

use super::*;
use k2_core::hire::deliveries::{new_id, record, Delivery};
use rusqlite::params;
use serde_json::Value;

fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn call(path: &str, who: &Who, pairs: &[(&str, &str)]) -> (String, Value) {
    let r = handle(path, who, false, &q(pairs));
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json {e}: {}", r.body)))
}

fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.to_string(), session_id: "s".into() }
}

/// A workspace with a unique handle: `(id, handle)`.
fn workspace(name: &str) -> (String, String) {
    k2_core::db::init_for_tests();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{name}-{}", &id[..8]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, format!("/tmp/msg-log-{handle}")],
    )
    .expect("seed project");
    (id, handle)
}

fn seed(d: &Delivery) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    record(&conn, d).expect("record");
}

fn msg(from: Option<&str>, to: Option<&str>, target: &str, at: i64) -> Delivery {
    Delivery {
        id: new_id(),
        sender_workspace_id: from.map(str::to_string),
        sender_label: Some("sender".into()),
        via: "passport".into(),
        actor: Some("agent:sender".into()),
        target_workspace_id: to.map(str::to_string),
        target: target.into(),
        delivered: true,
        at,
        summary: Some(format!("line at {at}")),
        state: Some("typed_in".into()),
        attempts: Some(1),
        ..Default::default()
    }
}

fn ids(v: &Value) -> Vec<String> {
    v["items"].as_array().unwrap_or_else(|| panic!("items: {v}")).iter().map(|i| i["id"].as_str().unwrap().to_string()).collect()
}

#[test]
fn an_agent_reads_its_own_workspace_only() {
    let (me, me_h) = workspace("me");
    let (ops, ops_h) = workspace("ops");
    let (other, _) = workspace("other");
    let out = msg(Some(&me), Some(&ops), &ops_h, 1_800_000_100);
    let inn = Delivery { sender_label: Some(ops_h.clone()), ..msg(Some(&ops), Some(&me), &me_h, 1_800_000_200) };
    let theirs = msg(Some(&other), Some(&ops), &ops_h, 1_800_000_300);
    for d in [&out, &inn, &theirs] {
        seed(d);
    }
    let (s, v) = call(LOG_PATH, &agent(&me), &[]);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(ids(&v), [inn.id.clone(), out.id.clone()], "newest first, never another workspace's: {v}");
    assert_eq!(v["workspace"]["handle"], me_h.as_str());
    let first = &v["items"][0];
    assert_eq!((first["dir"].as_str(), first["peer"].as_str()), (Some("in"), Some(ops_h.as_str())), "{v}");
    assert_eq!((first["state"].as_str(), first["summary"].as_str()), (Some("typed_in"), Some("line at 1800000200")));
    assert_eq!(first["time"], "2027-01-15 08:03:20Z");
    assert_eq!((v["items"][1]["dir"].as_str(), v["items"][1]["peer"].as_str()), (Some("out"), Some(ops_h.as_str())));

    // Naming its own workspace is fine; naming another is refused, by
    // handle or by id, and never reads it.
    let (s, v) = call(LOG_PATH, &agent(&me), &[("workspace", &me_h)]);
    assert_eq!((s.as_str(), ids(&v).len()), ("200 OK", 2), "{v}");
    for other_ws in [ops_h.as_str(), ops.as_str(), "no-such-workspace"] {
        let (s, v) = call(LOG_PATH, &agent(&me), &[("workspace", other_ws)]);
        assert_eq!(s, "403 Forbidden", "{other_ws}: {v}");
        assert_eq!(v["error"]["code"], "forbidden");
        let (s, _) = call(SHOW_PATH, &agent(&me), &[("workspace", other_ws), ("id", &theirs.id)]);
        assert_eq!(s, "403 Forbidden");
    }
    // Another workspace's message is not there for this passport.
    let (s, v) = call(SHOW_PATH, &agent(&me), &[("id", &theirs.id)]);
    assert_eq!(s, "404 Not Found", "{v}");
    let (s, v) = call(SHOW_PATH, &agent(&me), &[("id", &out.id)]);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((v["dir"].as_str(), v["state"].as_str(), v["attempts"].as_i64()), (Some("out"), Some("typed_in"), Some(1)));

    // People: the owner names a workspace; a login below Admin is refused.
    let (s, v) = call(LOG_PATH, &Who::Owner, &[("workspace", &ops_h)]);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(ids(&v), [theirs.id.clone(), inn.id.clone(), out.id.clone()]);
    let (s, v) = call(LOG_PATH, &Who::Owner, &[]);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
    // A person's default is the CLI's folder; an agent's never is.
    let ops_folder = format!("/tmp/msg-log-{ops_h}");
    let (_, v) = call(LOG_PATH, &Who::Owner, &[("project", &ops_folder)]);
    assert_eq!(ids(&v), [theirs.id.clone(), inn.id.clone(), out.id.clone()], "{v}");
    let (_, v) = call(LOG_PATH, &agent(&me), &[("project", &ops_folder)]);
    assert_eq!(ids(&v), [inn.id.clone(), out.id.clone()], "{v}");
    let (s, _) = call(LOG_PATH, &Who::Owner, &[("project", "/tmp/not-a-workspace-folder")]);
    assert_eq!(s, "400 Bad Request");
    let member = Who::Login { username: "pat".into(), role: k2_core::connect_users::Role::Member };
    let (s, _) = call(LOG_PATH, &member, &[("workspace", &ops_h)]);
    assert_eq!(s, "403 Forbidden");
    assert_eq!(handle(LOG_PATH, &agent(&me), true, &q(&[])).status, "405 Method Not Allowed");
}

#[test]
fn log_filters_by_peer_time_and_direction() {
    let (me, me_h) = workspace("me");
    let (ops, ops_h) = workspace("ops");
    let (qa, qa_h) = workspace("qa");
    let a = msg(Some(&me), Some(&ops), &ops_h, 1_800_001_000);
    let b = msg(Some(&ops), Some(&me), &me_h, 1_800_002_000);
    let c = msg(Some(&me), Some(&qa), &qa_h, 1_800_003_000);
    let d = msg(Some(&qa), Some(&me), &me_h, 1_800_004_000);
    for x in [&a, &b, &c, &d] {
        seed(x);
    }
    let me_a = agent(&me);
    let (_, v) = call(LOG_PATH, &me_a, &[("with", &ops_h)]);
    assert_eq!(ids(&v), [b.id.clone(), a.id.clone()], "{v}");
    let (_, v) = call(LOG_PATH, &me_a, &[("with", &ops_h), ("dir", "in")]);
    assert_eq!(ids(&v), vec![b.id.clone()]);
    let (_, v) = call(LOG_PATH, &me_a, &[("dir", "out")]);
    assert_eq!(ids(&v), [c.id.clone(), a.id.clone()]);
    let (_, v) = call(LOG_PATH, &me_a, &[("since", "2027-01-15T08:40:00Z")]);
    assert_eq!(ids(&v), [d.id.clone(), c.id.clone()], "{v}");
    let (_, v) = call(LOG_PATH, &me_a, &[("since", "1800003000")]);
    assert_eq!(ids(&v), [d.id.clone(), c.id.clone()]);
    let (_, v) = call(LOG_PATH, &me_a, &[("limit", "1")]);
    assert_eq!((ids(&v), v["more"].as_bool()), (vec![d.id.clone()], Some(true)));
    let (_, v) = call(LOG_PATH, &me_a, &[("limit", "10")]);
    assert_eq!(v["more"], false);
    for (k, bad) in [("dir", "sideways"), ("limit", "0"), ("limit", "501"), ("since", "yesterday-ish")] {
        let (s, v) = call(LOG_PATH, &me_a, &[(k, bad)]);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{k}={bad}: {v}");
    }
    let (s, v) = call(LOG_PATH, &me_a, &[("with", "no-such-workspace")]);
    assert_eq!(s, "404 Not Found", "{v}");
}

#[test]
fn federated_messages_count_both_ways() {
    let (me, me_h) = workspace("me");
    let inbound = Delivery {
        id: new_id(),
        sender_label: Some("ada::box.example".into()),
        via: "federation".into(),
        actor: Some("federation:ada::box.example".into()),
        target_workspace_id: Some(me.clone()),
        target: me_h.clone(),
        delivered: true,
        at: 1_800_010_000,
        sender_address: Some("ada::box.example".into()),
        sender_fingerprint: Some("fp-peer".into()),
        state: Some("typed_in".into()),
        ..Default::default()
    };
    let outbound = Delivery {
        id: new_id(),
        sender_workspace_id: Some(me.clone()),
        sender_label: Some(me_h.clone()),
        via: "passport".into(),
        target: "ada::box.example".into(),
        delivered: false,
        at: 1_800_011_000,
        state: Some("queued_remote".into()),
        reason: Some("the send step got no delivery".into()),
        remote_peer: Some("fp-peer".into()),
        remote_msg_uuid: Some("env-1".into()),
        ..Default::default()
    };
    seed(&inbound);
    seed(&outbound);
    let (_, v) = call(LOG_PATH, &agent(&me), &[("with", "Ada::box.example")]);
    assert_eq!(ids(&v), [outbound.id.clone(), inbound.id.clone()], "{v}");
    assert_eq!(
        (v["items"][0]["dir"].as_str(), v["items"][0]["peer"].as_str(), v["items"][0]["state"].as_str(), v["items"][0]["federated"].as_bool()),
        (Some("out"), Some("ada::box.example"), Some("queued_remote"), Some(true))
    );
    assert_eq!((v["items"][1]["dir"].as_str(), v["items"][1]["federated"].as_bool()), (Some("in"), Some(true)));
    let (s, v) = call(SHOW_PATH, &agent(&me), &[("id", &outbound.id)]);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((v["remote"]["peer"].as_str(), v["remote"]["msgUuid"].as_str()), (Some("fp-peer"), Some("env-1")));
    assert_eq!(v["text"], Value::Null);
    assert_eq!(v["textNote"], "kept by the other server only");
    let (_, v) = call(SHOW_PATH, &agent(&me), &[("id", &inbound.id)]);
    assert_eq!((v["dir"].as_str(), v["senderFingerprint"].as_str()), (Some("in"), Some("fp-peer")), "{v}");
}

#[test]
fn show_prints_the_text_and_the_delivery_record() {
    let (me, me_h) = workspace("me");
    let (ops, ops_h) = workspace("ops");
    let id = new_id();
    let body = "Can you review hold/x?\nSecond line";
    let doc_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let (doc, _) = k2_core::overlay::record_chatter(
            &conn,
            &format!("conv-{ops}"),
            &ops,
            None,
            &me_h,
            &ops_h,
            body,
            "msg",
            "accepted",
            Some(&id),
        )
        .expect("chatter");
        doc.id
    };
    seed(&Delivery {
        id: id.clone(),
        woke: Some(true),
        wake_ms: Some(2400),
        target_session_id: Some("sess-ops".into()),
        branch: Some("resume_and_fire".into()),
        recipient_busy: Some(true),
        state: Some("typed_in_busy".into()),
        chatter_doc_id: Some(doc_id),
        ..msg(Some(&me), Some(&ops), &ops_h, 1_800_020_000)
    });
    let (s, v) = call(SHOW_PATH, &agent(&me), &[("id", &id)]);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["text"], body);
    assert_eq!(v["textNote"], Value::Null);
    assert_eq!((v["state"].as_str(), v["recipientBusy"].as_bool(), v["woke"].as_bool()), (Some("typed_in_busy"), Some(true), Some(true)));
    let view: Vec<(String, String)> = v["view"]
        .as_array()
        .expect("view")
        .iter()
        .map(|r| (r[0].as_str().unwrap().to_string(), r[1].as_str().unwrap().to_string()))
        .collect();
    let row = |k: &str| view.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_else(|| panic!("no {k} in {view:?}"));
    assert!(row("state").starts_with("typed_in_busy: typed in with Enter while the agent was mid-turn"), "{view:?}");
    assert_eq!((row("session"), row("woke"), row("path")), ("sess-ops".into(), "yes (2400 ms)".into(), "resume_and_fire".into()));
    assert!(view.iter().all(|(k, _)| k != "error" && k != "text"), "{view:?}");
    // The recipient reads the same message.
    let (s, v) = call(SHOW_PATH, &agent(&ops), &[("id", &id)]);
    assert_eq!((s.as_str(), v["dir"].as_str(), v["text"].as_str()), ("200 OK", Some("in"), Some(body)));
}

#[test]
fn show_of_a_missing_id_is_not_found() {
    let (me, _) = workspace("me");
    for id in ["m_NOSUCHMSG0", "not-an-id", "p_3f9a0c41d27be6058a1c"] {
        let (s, v) = call(SHOW_PATH, &agent(&me), &[("id", id)]);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("404 Not Found", Some("not_found")), "{id}: {v}");
    }
    let (s, v) = call(SHOW_PATH, &agent(&me), &[]);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("400 Bad Request", Some("usage")), "{v}");
    // An older record: what it has, and no text.
    let old = Delivery { state: None, summary: None, attempts: None, ..msg(Some(&me), None, "ops", 1_700_000_000) };
    seed(&old);
    let (_, v) = call(SHOW_PATH, &agent(&me), &[("id", &old.id)]);
    assert_eq!((v["state"].as_str(), v["textNote"].as_str()), (Some("delivered"), Some("not linked: the record is older than msg show (0.47.5)")), "{v}");
}

#[test]
fn since_reads_utc_times_ages_and_seconds() {
    let now = 1_800_000_000;
    assert_eq!(parse_since("2027-01-15T08:00:00Z", now), Some(1_800_000_000));
    assert_eq!(parse_since("2027-01-15 08:00", now), Some(1_800_000_000));
    assert_eq!(parse_since("2027-01-15T08:00:00+00:00", now), Some(1_800_000_000));
    assert_eq!(parse_since("2027-01-15T10:00:00+02:00", now), Some(1_800_000_000));
    assert_eq!(parse_since("2027-01-15 08:00:00 UTC", now), Some(1_800_000_000));
    assert_eq!(parse_since("2027-01-15", now), Some(1_799_971_200));
    assert_eq!(parse_since("1800000000", now), Some(1_800_000_000));
    assert_eq!(parse_since("30m", now), Some(now - 1800));
    assert_eq!(parse_since("2h", now), Some(now - 7200));
    assert_eq!(parse_since("1d", now), Some(now - 86_400));
    for bad in ["", "soon", "2027-13-01", "2027-01-15T25:00", "27-01-15", "5y", "2027-01-15T08", "é"] {
        assert_eq!(parse_since(bad, now), None, "{bad}");
    }
    assert_eq!(utc_time(1_800_000_000), "2027-01-15 08:00:00Z");
    assert_eq!(utc_time(0), "1970-01-01 00:00:00Z");
}

/// What a send's answer writes on its record: idle, mid-turn, not looked
/// at, failed.
#[test]
fn a_sends_answer_sets_its_state() {
    use crate::workspace_msg::{MsgReason, MsgResponse};
    use k2_core::hire::deliveries::State;
    let mut r = MsgResponse::fail(MsgReason::PtyDied);
    let o = crate::hire_routes::delivery_outcome(&r);
    assert_eq!((o.delivered, o.state, o.reason.as_deref()), (false, Some(State::Failed), Some("pty_died")));
    r.success = true;
    r.reason = None;
    r.hint = None;
    r.target_session_id = Some("sess".into());
    for (busy, want) in [(Some(true), State::TypedInBusy), (Some(false), State::TypedIn), (None, State::TypedIn)] {
        r.recipient_busy = busy;
        let o = crate::hire_routes::delivery_outcome(&r);
        assert_eq!((o.delivered, o.state, o.recipient_busy, o.target_session_id.as_deref()), (true, Some(want), busy, Some("sess")));
    }
}

/// A held message (0.47.5): the log says held, `show` says why in plain
/// words and calls nothing an error, and each end says where it is now.
#[test]
fn a_held_message_says_why_it_waits_and_where_it_went() {
    use k2_core::msg_hold::{Landed, HELD_AT_PROMPT, HELD_TOO_LONG, MOVING_REASON};
    let (me, _) = workspace("me");
    let (ops, ops_h) = workspace("ops");
    let m = Delivery { delivered: false, state: Some("pending".into()), ..msg(Some(&me), Some(&ops), &ops_h, 1_800_030_000) };
    let id = m.id.clone();
    seed(&m);
    let db = k2_core::db::shared();
    let shown = |who: &str| {
        let (_, v) = call(SHOW_PATH, &agent(who), &[("id", &id)]);
        let rows: Vec<(String, String)> = v["view"].as_array().expect("view").iter().map(|r| (r[0].as_str().unwrap().into(), r[1].as_str().unwrap().into())).collect();
        (v, rows)
    };
    let get = |rows: &[(String, String)], k: &str| rows.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());

    deliveries::hold_at_prompt(&db.lock(), &id, Some("sess-ops"), HELD_AT_PROMPT, Some(1)).expect("hold");
    for who in [&me, &ops] {
        let (_, v) = call(LOG_PATH, &agent(who), &[]);
        assert_eq!((v["items"][0]["state"].as_str(), v["items"][0]["delivered"].as_bool()), (Some("held_at_prompt"), Some(false)), "{v}");
        let (_, rows) = shown(who);
        assert_eq!(get(&rows, "state").as_deref(), Some("held_at_prompt: waiting for a permission prompt to be answered"));
        assert_eq!((get(&rows, "error"), get(&rows, "why")), (None, None), "said once: {rows:?}");
    }
    deliveries::hold_at_prompt(&db.lock(), &id, None, MOVING_REASON, None).expect("moving");
    let (_, rows) = shown(&me);
    assert_eq!(get(&rows, "why").as_deref(), Some(MOVING_REASON));
    assert_eq!(get(&rows, "session").as_deref(), Some("sess-ops"), "kept");

    deliveries::finish_held(&db.lock(), &id, HELD_TOO_LONG, Landed::Inbox).expect("outcome");
    let (v, rows) = shown(&me);
    assert_eq!(v["state"], "failed");
    assert_eq!(
        get(&rows, "error").as_deref(),
        Some("held over 24 hours and never taken by the agent; the message is in the recipient's inbox, so it needn't be sent again")
    );
}

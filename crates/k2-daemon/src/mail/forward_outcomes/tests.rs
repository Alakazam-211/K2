//! Outside-forward outcomes, caps, auto-pause and the box brake against the
//! fake mail server (no Stalwart, no mail). The events are the shapes
//! Stalwart 0.16.25's webhook posts (span keys merged into `data`).

use k2_core::brand::CLI_NAME;
use std::cell::RefCell;

use k2_core::mail_forward as store;
use serde_json::{json, Value as J};

use super::*;
use crate::email_notify::webhook;
use crate::mail::defaults;
use crate::mail::forward_sync::tests::{install, seed_mailbox, uninstall, verified_row, FakeSieve};

struct Guard(#[allow(dead_code)] k2_core::db::TestDbGuard);
impl Drop for Guard {
    fn drop(&mut self) {
        uninstall();
        webhook::set_test_key(None);
        crate::email_notify::set_test_switch(None);
        let _ = take_notices();
    }
}

fn setup() -> (Guard, std::rc::Rc<FakeSieve>) {
    let g = Guard(k2_core::db::scoped_for_test());
    let io = install(false);
    let _ = take_notices();
    (g, io)
}

fn now() -> i64 {
    forward_sync::ctx().now
}

fn account(addr: &str) -> String {
    format!("acc-{}", addr.split('@').next().expect("local"))
}

/// An active outside forward, created at `at` (its window starts there),
/// with its guarded block written.
fn active(addr: &str, dest: &str, at: i64) -> Forward {
    let aid = seed_mailbox(addr, "direct");
    let v = verified_row(addr, dest);
    let f = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::create(
            &conn,
            &store::NewForward {
                address_id: &aid,
                address: addr,
                dest,
                dest_kind: store::KIND_EXTERNAL,
                keep: true,
                set_by: "owner",
                state: store::ST_ACTIVE,
                verified_address_id: Some(&v),
            },
            at,
        )
        .expect("create")
    };
    forward_sync::sync_mailbox(&aid, forward_sync::Why::Change).expect("sync");
    f
}

fn row(id: &str) -> Forward {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::get(&conn, id).expect("get").expect("row")
}

fn events(list: J) -> Vec<HookEvent> {
    webhook::parse_events(json!({ "events": list }).to_string().as_bytes()).expect("parsed")
}

fn queued(qid: u64, from: &str, to: &str) -> J {
    json!({"id": format!("q{qid}"), "createdAt": "2026-10-30T00:00:00Z", "type": AUTOGEN_QUEUED,
           "data": {"queueId": qid, "from": from, "to": [to], "size": 900, "total": 1}})
}

/// A `delivery.dsn-perm-fail` as Stalwart writes it (no `code`; the
/// failure in `details`, enhanced status included).
fn perm_fail(qid: u64, from: &str, to: &str, code: u16, esc: &str, msg: &str) -> J {
    json!({"id": format!("p{qid}"), "type": DSN_PERM_FAIL, "data": {
        "to": to, "hostname": "mx.outside.test",
        "details": format!("Unexpected response for RCPT TO:<{to}>: Code: {code}, Enhanced code: {esc}, Message: {msg}"),
        "total": 1, "queueId": qid, "queueName": "default", "from": from}})
}

fn delivered(qid: u64, to: &str) -> J {
    json!({"id": format!("d{qid}"), "type": DELIVERED, "data": {"queueId": qid, "to": to, "code": 250, "details": "OK queued"}})
}

/// Record `n` queued outcomes for `f` directly (queue ids from `base`), at `at`.
fn seed_queued(f: &Forward, base: u64, n: u64, at: i64) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for i in 0..n {
        let q = (base + i).to_string();
        store::link_queue(&conn, &q, &f.id, at).expect("link");
        assert!(store::record_outcome(&conn, &f.id, Some(&q), store::O_QUEUED, None, at).expect("queued"));
    }
}

// ── classifying ─────────────────────────────────────────────────────

#[test]
fn the_dsn_details_carry_the_enhanced_status_and_classify_user_vs_policy() {
    let r = |d: &str| refusal(d).0;
    let st = parse_status("Unexpected response for RCPT TO:<x@outside.test>: Code: 550, Enhanced code: 5.1.1, Message: The account does not exist");
    assert_eq!(st, Status { code: Some(550), enhanced: Some((5, 1, 1)) });
    assert_eq!(st.label().as_deref(), Some("550 5.1.1"));
    assert_eq!(r("Unexpected response for RCPT TO:<x@o.test>: Code: 550, Enhanced code: 5.1.1, Message: no"), store::O_REFUSED_USER);
    assert_eq!(r("Unexpected response for RCPT TO:<x@o.test>: Code: 550, Enhanced code: 5.2.1, Message: disabled"), store::O_REFUSED_USER);
    assert_eq!(r("Unexpected response for DATA: Code: 550, Enhanced code: 5.7.1, Message: rejected"), store::O_REFUSED_POLICY);
    assert_eq!(r("Unexpected response for DATA: Code: 554, Enhanced code: 5.7.26, Message: DMARC"), store::O_REFUSED_POLICY);
    // A full mailbox, a bad message: refused, but neither gone nor policy.
    assert_eq!(r("Unexpected response for DATA: Code: 552, Enhanced code: 5.2.2, Message: over quota"), store::O_FAILED);
    // Stalwart's own refusal for a domain it hosts (seen live, probe X12).
    assert_eq!(r("Unexpected response for RCPT TO:<x@o.test>: Code: 550, Enhanced code: 5.5.0, Message: Mailbox not found."), store::O_REFUSED_USER);
    assert_eq!(r("Unexpected response for DATA: Code: 550, Enhanced code: 5.5.0, Message: syntax"), store::O_FAILED);
    // No enhanced code (0.0.0): the text decides; policy words win.
    assert_eq!(parse_status("Code: 550, Enhanced code: 0.0.0, Message: x").enhanced, None);
    assert_eq!(r("Unexpected response for RCPT TO:<x@o.test>: Code: 550, Enhanced code: 0.0.0, Message: User unknown"), store::O_REFUSED_USER);
    assert_eq!(r("Unexpected response for DATA: Code: 550, Enhanced code: 0.0.0, Message: Message rejected as spam"), store::O_REFUSED_POLICY);
    assert_eq!(
        r("Unexpected response for RCPT TO:<x@o.test>: Code: 550, Enhanced code: 0.0.0, Message: user unknown or blocked by policy"),
        store::O_REFUSED_POLICY,
        "a policy refusal never reads as a gone mailbox"
    );
    assert_eq!(r("Unexpected response for RCPT TO:<x@o.test>: Code: 550, Enhanced code: 0.0.0, Message: mailbox unavailable"), store::O_FAILED);
    // Retries ran out on a temporary failure, or the host never answered.
    assert_eq!(r("Unexpected response for RCPT TO:<x@o.test>: Code: 451, Enhanced code: 4.7.1, Message: greylisted"), store::O_FAILED);
    assert_eq!(r("Connection failed: connection refused"), store::O_FAILED);
    assert_eq!(r("Rate limited"), store::O_FAILED);
    // A raw reply line (another server version's wording).
    assert_eq!(parse_status("550 5.1.1 <x@o.test>: Recipient address rejected"), Status { code: Some(550), enhanced: Some((5, 1, 1)) });
    assert_eq!(r("550-5.7.1 Our system has detected"), store::O_REFUSED_POLICY);
    // Which events count: rcpt-to-rejected never (the same refusal comes
    // back on dsn-perm-fail, with its enhanced code).
    let ev = events(json!([
        perm_fail(1, "a@b.test", "x@o.test", 550, "5.7.1", "spam"),
        delivered(1, "x@o.test"),
        {"type": "delivery.rcpt-to-rejected", "data": {"queueId": 1, "to": "x@o.test", "code": 550, "details": "No such user"}},
        {"type": FAILED, "data": {"queueId": 1, "to": "x@o.test", "reason": {"type": "x"}}},
    ]));
    assert_eq!(classify(&ev[0]), Some((store::O_REFUSED_POLICY, Some("550 5.7.1".to_string()))));
    assert_eq!(classify(&ev[1]), Some((store::O_DELIVERED, Some("250".to_string()))));
    assert_eq!(classify(&ev[2]), None);
    assert_eq!(classify(&ev[3]), Some((store::O_FAILED, None)));
}

#[test]
fn the_trip_rules_match_the_prd() {
    let c = |queued, refused_user, refused_policy, failed| Counts { queued, delivered: 0, refused_user, refused_policy, failed };
    assert_eq!(forward_trip(&c(3, 3, 0, 0), 3, store::DAILY_CAP), Some(store::P_DEST_GONE));
    assert_eq!(forward_trip(&c(3, 2, 0, 0), 2, store::DAILY_CAP), None);
    assert_eq!(forward_trip(&c(10, 0, 3, 0), 0, store::DAILY_CAP), Some(store::P_REFUSED), "30% of 10");
    assert_eq!(forward_trip(&c(10, 0, 2, 0), 0, store::DAILY_CAP), None, "exactly 20% is not more than 20%");
    assert_eq!(forward_trip(&c(9, 0, 9, 0), 0, store::DAILY_CAP), None, "under 10 forwards");
    assert_eq!(forward_trip(&c(10, 0, 0, 9), 0, store::DAILY_CAP), None, "failures aren't policy refusals");
    assert_eq!(forward_trip(&c(500, 0, 0, 0), 0, store::DAILY_CAP), Some(store::P_DAILY_CAP));
    assert_eq!(forward_trip(&c(499, 0, 0, 0), 0, store::DAILY_CAP), None);
    // Email Notifications' hard-bounce rate, per destination: over 5% of at
    // least 50, even with deliveries breaking up the run.
    assert_eq!(forward_trip(&c(50, 3, 0, 0), 1, store::DAILY_CAP), Some(store::P_DEST_GONE), "6% of 50");
    assert_eq!(forward_trip(&c(50, 2, 0, 0), 1, store::DAILY_CAP), None, "4% of 50");
    assert_eq!(forward_trip(&c(49, 3, 0, 0), 1, store::DAILY_CAP), None, "under 50");
    assert!(brake_trip(&c(50, 2, 2, 2)), "12% of 50");
    assert!(!brake_trip(&c(50, 5, 0, 0)), "exactly 10%");
    assert!(!brake_trip(&c(49, 10, 10, 10)), "under 50");
}

// ── the webhook join and the pauses ─────────────────────────────────

#[test]
fn three_gone_refusals_in_a_row_pause_the_forward_once_and_tell_the_owner_and_person() {
    let (_g, io) = setup();
    let (addr, dest) = ("sales@brand.test", "me@outside.test");
    let t = now() - 1000;
    let f = active(addr, dest, t);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::set_person_principal(&conn, &f.address_id, Some("pat")).expect("link");
    }
    assert!(io.forward(&account(addr)).is_some(), "forwarding");
    // Two refusals, a delivery (breaks the run), two refusals: no pause.
    let batch = json!([
        queued(11, addr, dest), queued(12, addr, dest), queued(13, addr, dest), queued(14, addr, dest), queued(15, addr, dest),
        // Another mailbox's redirect and a bounce are not this forward's.
        queued(90, "other@brand.test", dest), queued(91, "", dest),
        perm_fail(11, addr, dest, 550, "5.1.1", "no such user"),
        perm_fail(12, addr, dest, 550, "5.1.1", "no such user"),
        delivered(13, dest),
        perm_fail(14, addr, dest, 550, "5.1.1", "no such user"),
        perm_fail(15, addr, dest, 550, "5.2.1", "disabled"),
    ]);
    let a = apply(&events(batch.clone()), t + 10);
    assert_eq!((a.linked, a.recorded), (5, 10), "{a:?}");
    assert!(a.paused.is_empty(), "{a:?}");
    assert_eq!(row(&f.id).state, store::ST_ACTIVE);
    // The mail server sends the batch again: nothing new.
    let a = apply(&events(batch), t + 11);
    assert_eq!((a.linked, a.recorded, a.paused.len()), (0, 0, 0));
    // The third in a row pauses it: keep-only at once.
    let a = apply(&events(json!([queued(16, addr, dest), perm_fail(16, addr, dest, 550, "5.1.1", "gone")])), t + 20);
    assert_eq!(a.paused, vec![(f.id.clone(), store::P_DEST_GONE)]);
    let r = row(&f.id);
    assert_eq!((r.state.as_str(), r.pause_reason.as_deref()), (store::ST_PAUSED, Some(store::P_DEST_GONE)));
    assert_eq!(io.forward(&account(addr)), None, "paused = keep-only");
    let n = take_notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].0, format!("Forwarding from {addr} is paused"));
    assert!(n[0].1.contains(&format!("said {dest} doesn't exist or is disabled, 3 times in a row")), "{}", n[0].1);
    assert!(n[0].1.contains(&format!("{CLI_NAME} hostmail forward resume {addr}")), "{}", n[0].1);
    assert_eq!(n[0].2, vec!["pat".to_string()], "the mailbox's person hears too");
    // The audit row carries counts, not addresses.
    let db = k2_core::db::shared();
    let conn = db.lock();
    let ev = store::events_for_address(&conn, &f.address_id, 5).expect("events");
    assert_eq!((ev[0].event.as_str(), ev[0].actor.as_str()), (store::E_PAUSED, forward_sync::ACTOR_K2));
    assert_eq!(ev[0].detail["inARow"], 3);
    assert!(!ev[0].detail.to_string().contains('@'), "{}", ev[0].detail);
    // The code is kept, the reply text (which names the address) isn't.
    let code: String = conn
        .query_row("SELECT code FROM mail_forward_outcomes WHERE queue_id = '16' AND kind = 'refused_user'", [], |r| r.get(0))
        .expect("outcome");
    assert_eq!(code, "550 5.1.1");
    drop(conn);
    // More refusals after the pause: no second pause, no second notice.
    let a = apply(&events(json!([perm_fail(16, addr, dest, 550, "5.1.1", "gone")])), t + 30);
    assert!(a.paused.is_empty());
    assert!(take_notices().is_empty());
}

#[test]
fn a_resumed_forward_counts_from_its_resume() {
    let (_g, io) = setup();
    let (addr, dest) = ("ops@brand.test", "ops@outside.test");
    let t = now() - 5000;
    let f = active(addr, dest, t);
    let mut list = Vec::new();
    for q in 21..24 {
        list.push(queued(q, addr, dest));
        list.push(perm_fail(q, addr, dest, 550, "5.1.1", "gone"));
    }
    assert_eq!(apply(&events(J::Array(list)), t + 10).paused, vec![(f.id.clone(), store::P_DEST_GONE)]);
    let _ = take_notices();
    forward_sync::resume(&f.id, "owner").expect("resume");
    assert!(io.forward(&account(addr)).is_some());
    // One more refusal after the resume is one in a row, not four.
    let a = apply(&events(json!([queued(24, addr, dest), perm_fail(24, addr, dest, 550, "5.1.1", "gone")])), now());
    assert!(a.paused.is_empty(), "{a:?}");
    assert_eq!(row(&f.id).state, store::ST_ACTIVE);
}

#[test]
fn policy_refusals_over_a_fifth_pause_it_but_only_from_ten_forwards() {
    let (_g, io) = setup();
    let (addr, dest) = ("news@brand.test", "list@outside.test");
    let t = now() - 1000;
    let f = active(addr, dest, t);
    let mut list: Vec<J> = (31..40).map(|q| queued(q, addr, dest)).collect();
    for q in 31..34 {
        list.push(perm_fail(q, addr, dest, 550, "5.7.1", "message looks like spam"));
    }
    let a = apply(&events(J::Array(list)), t + 10);
    assert!(a.paused.is_empty(), "9 forwards is under the minimum: {a:?}");
    let a = apply(&events(json!([queued(40, addr, dest)])), t + 20);
    assert_eq!(a.paused, vec![(f.id.clone(), store::P_REFUSED)]);
    assert_eq!(io.forward(&account(addr)), None);
    let n = take_notices();
    assert_eq!(n.len(), 1);
    assert!(n[0].1.contains("refused 3 of the 10 messages forwarded in the last 24 hours as spam or against its policy"), "{}", n[0].1);
    assert!(n[0].2.is_empty(), "no person linked: owner and Admins only");
}

#[test]
fn the_daily_cap_pauses_at_500_forwards() {
    let (_g, io) = setup();
    let (addr, dest) = ("busy@brand.test", "busy@outside.test");
    let t = now() - 1000;
    let f = active(addr, dest, t);
    seed_queued(&f, 1000, 499, t + 5);
    assert_eq!(evaluate(&f.id, t + 6), None, "499 is under the cap");
    let a = apply(&events(json!([queued(5000, addr, dest)])), t + 10);
    assert_eq!(a.paused, vec![(f.id.clone(), store::P_DAILY_CAP)]);
    assert_eq!(io.forward(&account(addr)), None);
    let n = take_notices();
    assert!(n[0].1.contains("forwarded 500 messages in the last 24 hours, the daily limit of 500"), "{}", n[0].1);
    // Older than 24 hours doesn't count.
    let (addr2, dest2) = ("old@brand.test", "old@outside.test");
    let t2 = now() - 3 * 86_400;
    let g = active(addr2, dest2, t2);
    seed_queued(&g, 20_000, 499, t2 + 5);
    assert!(apply(&events(json!([queued(30_000, addr2, dest2)])), now()).paused.is_empty());
}

#[test]
fn the_box_brake_pauses_every_outside_forward_with_one_notice_until_the_owner_resumes() {
    let (_g, io) = setup();
    let t = now() - 1000;
    let a = active("a@brand.test", "a@outside.test", t);
    let b = active("b@brand.test", "b@outside.test", t);
    // A same-box forward is never braked.
    let internal_aid = seed_mailbox("team@brand.test", "direct");
    seed_mailbox("lead@brand.test", "direct");
    let internal = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::create(
            &conn,
            &store::NewForward {
                address_id: &internal_aid,
                address: "team@brand.test",
                dest: "lead@brand.test",
                dest_kind: store::KIND_INTERNAL,
                keep: true,
                set_by: "owner",
                state: store::ST_ACTIVE,
                verified_address_id: None,
            },
            t,
        )
        .expect("internal")
    };
    // 50 forwards, from A and from B; 5 refused for policy across both, then a
    // 6th: 12% box-wide (A alone is under its own 20%, and B has under 10, with
    // enough of its own that this is the box's problem).
    seed_queued(&a, 100, 47, t + 5);
    seed_queued(&b, 300, 3, t + 5);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for q in 100..102 {
            store::record_outcome(&conn, &a.id, Some(&q.to_string()), store::O_REFUSED_POLICY, Some("550 5.7.1"), t + 5).expect("refused");
        }
        for q in 300..303 {
            store::record_outcome(&conn, &b.id, Some(&q.to_string()), store::O_REFUSED_POLICY, Some("550 5.7.1"), t + 5).expect("refused");
        }
    }
    let out = apply(&events(json!([perm_fail(105, "a@brand.test", "a@outside.test", 550, "5.7.1", "policy")])), t + 10);
    let mut paused = out.paused.clone();
    paused.sort();
    let mut want = vec![(a.id.clone(), store::P_BOX_BRAKE), (b.id.clone(), store::P_BOX_BRAKE)];
    want.sort();
    assert_eq!(paused, want, "{out:?}");
    assert_eq!(io.forward("acc-a"), None);
    assert_eq!(io.forward("acc-b"), None);
    assert_eq!(row(&internal.id).state, store::ST_ACTIVE);
    let n = take_notices();
    assert_eq!(n.len(), 1, "one notice for the brake: {n:?}");
    assert_eq!(n[0].0, "Forwarding to outside addresses is paused on this server");
    assert!(n[0].1.contains("refused 6 of the 50 messages") && n[0].1.contains("paused all 2 outside forwards"), "{}", n[0].1);
    assert!(n[0].1.contains("Only the owner or an Admin can resume them"), "{}", n[0].1);
    // A forward confirmed while the brake holds is paused with the rest,
    // without another notice.
    let c_aid = seed_mailbox("c@brand.test", "direct");
    let v = verified_row("c@brand.test", "c@outside.test");
    let c = forward_sync::change_and_sync(&c_aid, |conn, now| {
        store::create(
            conn,
            &store::NewForward {
                address_id: &c_aid,
                address: "c@brand.test",
                dest: "c@outside.test",
                dest_kind: store::KIND_EXTERNAL,
                keep: true,
                set_by: "owner",
                state: store::ST_ACTIVE,
                verified_address_id: Some(&v),
            },
            now,
        )
        .map_err(store::TransitionError::Db)
    })
    .expect("set");
    let c = row(&c.id);
    assert_eq!((c.state.as_str(), c.pause_reason.as_deref()), (store::ST_PAUSED, Some(store::P_BOX_BRAKE)));
    assert!(take_notices().is_empty(), "the brake already told the owner");
    // The owner resumes B: the brake's window starts again, B stays on.
    forward_sync::resume(&b.id, "owner").expect("resume");
    assert_eq!(row(&b.id).state, store::ST_ACTIVE);
    assert!(io.forward("acc-b").is_some());
    let out = apply(&events(json!([queued(200, "b@brand.test", "b@outside.test")])), now());
    assert!(out.paused.is_empty(), "{out:?}");
    assert_eq!(row(&a.id).state, store::ST_PAUSED, "the others wait for their own resume");
}

// ── the webhook stays on ────────────────────────────────────────────

fn hook(key: &str, body: &[u8]) -> crate::cli_response::CliResponse {
    let head = format!("POST /cli/email/events HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Signature: {}\r\n\r\n", webhook::sign(key, body));
    webhook::handle(true, &head, body)
}

fn status(r: &crate::cli_response::CliResponse) -> u16 {
    r.status.split_whitespace().next().expect("status").parse().expect("number")
}

#[test]
fn the_webhook_stays_on_while_an_outside_forward_is_live_with_email_notify_off() {
    let (_g, io) = setup();
    webhook::set_test_key(Some(Some("hook-key".into())));
    crate::email_notify::set_test_switch(Some(false));
    assert!(!webhook_wanted());
    assert!(!webhook::wanted());
    let body = json!({ "events": [] }).to_string().into_bytes();
    assert_eq!(status(&hook("hook-key", &body)), 404, "switch off, no outside forward: unknown route");
    let (addr, dest) = ("solo@brand.test", "solo@outside.test");
    let f = active(addr, dest, now() - 100);
    assert!(webhook_wanted() && webhook::wanted());
    let body = json!({ "events": [queued(7, addr, dest), delivered(7, dest)] }).to_string().into_bytes();
    let r = hook("hook-key", &body);
    assert_eq!(status(&r), 200, "{}", r.body);
    let v: J = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["forwards"], 2, "{v}");
    assert_eq!(status(&hook("other-key", &body)), 401, "still signed");
    let _ = io;
    forward_sync::transition_and_sync(&f.id, store::ST_REMOVED, &store::Change { actor: "owner", ..Default::default() }).expect("removed");
    assert!(!webhook::wanted());
    assert_eq!(status(&hook("hook-key", &body)), 404);
}

// ── the throttles ───────────────────────────────────────────────────

#[derive(Default)]
pub(crate) struct FakeThrottles {
    pub objs: RefCell<Vec<J>>,
    pub calls: RefCell<Vec<String>>,
    pub write_fails: RefCell<bool>,
}

impl defaults::ThrottleApi for FakeThrottles {
    fn throttles(&self) -> Result<Vec<J>, String> {
        Ok(self.objs.borrow().clone())
    }
    fn throttle_create(&self, mut body: J) -> Result<String, String> {
        let id = format!("t{}", self.objs.borrow().len() + 1);
        self.calls.borrow_mut().push(format!("create {id}"));
        body["id"] = json!(id);
        // The registry gives the expression back with an empty match list.
        body["match"]["match"] = json!({});
        self.objs.borrow_mut().push(body);
        Ok(id)
    }
    fn throttle_update(&self, id: &str, mut body: J) -> Result<(), String> {
        if *self.write_fails.borrow() {
            return Err("fake: the mail server refused it".into());
        }
        self.calls.borrow_mut().push(format!("update {id}"));
        body["id"] = json!(id);
        let mut o = self.objs.borrow_mut();
        let slot = o.iter_mut().find(|x| x["id"] == json!(id)).expect("exists");
        *slot = body;
        Ok(())
    }
    fn throttle_destroy(&self, id: &str) -> Result<(), String> {
        self.calls.borrow_mut().push(format!("destroy {id}"));
        self.objs.borrow_mut().retain(|x| x["id"] != json!(id));
        Ok(())
    }
    fn reload_settings(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("reload".into());
        Ok(())
    }
}

#[test]
fn the_two_throttles_match_the_probe_file_and_are_written_once() {
    // The loopback probe (X9) posts this file verbatim.
    let file: J = serde_json::from_str(include_str!("../../../../../tests/mail/forward-throttles.json")).expect("json");
    assert_eq!(J::Array(defaults::forward_throttles()), file, "tests/mail/forward-throttles.json is what K2 writes");
    for t in defaults::forward_throttles() {
        assert_eq!(t["match"]["else"], "source == 'autogenerated'");
        assert!(defaults::unknown_functions(&t, &defaults::known_functions((0, 16, 25))).is_empty(), "{t}");
        assert!(t["description"].as_str().expect("description").starts_with(defaults::FORWARD_THROTTLE_PREFIX));
    }
    assert_eq!(file[0]["key"], json!({"sender": true}));
    assert_eq!(file[0]["rate"], json!({"count": store::HOURLY_CAP, "period": 3_600_000}));
    assert_eq!(file[1]["key"], json!({"localIp": true}));
    assert_eq!(file[1]["rate"], json!({"count": store::BOX_HOURLY_CAP, "period": 3_600_000}));

    let api = FakeThrottles::default();
    // Someone else's throttle is never touched.
    api.objs.borrow_mut().push(json!({"id": "mine", "description": "relay limit", "enable": true, "key": {"rcptDomain": true},
                                      "match": {"else": "true", "match": {}}, "rate": {"count": 5, "period": 1000}}));
    let report = defaults::reconcile_forward_throttles(&api, store::HOURLY_CAP);
    assert_eq!(*api.calls.borrow(), vec!["create t2", "create t3", "reload"], "{report:?}");
    assert_eq!(report.problem, None);
    api.calls.borrow_mut().clear();
    assert!(defaults::reconcile_forward_throttles(&api, store::HOURLY_CAP).lines.is_empty(), "idempotent");
    assert!(api.calls.borrow().is_empty());
    // Someone changed one of K2's; an older K2 left a duplicate.
    api.objs.borrow_mut()[1]["rate"]["count"] = json!(5000);
    let mut dup = api.objs.borrow()[2].clone();
    dup["id"] = json!("t9");
    api.objs.borrow_mut().push(dup);
    defaults::reconcile_forward_throttles(&api, store::HOURLY_CAP);
    assert_eq!(*api.calls.borrow(), vec!["update t2", "destroy t9", "reload"]);
    let objs = api.objs.borrow();
    assert_eq!(objs.len(), 3);
    assert_eq!(objs[0]["id"], "mine");
    assert_eq!(objs[0]["rate"]["count"], 5, "untouched");
    assert_eq!(objs[1]["rate"]["count"], store::HOURLY_CAP);
}

/// A box from before the setting has K2's throttles with the old words. A new
/// number is an update in place: the same ids, one write, one reload. A create
/// and a destroy could leave a mailbox with no throttle if one of them failed.
#[test]
fn a_new_hourly_number_updates_the_existing_throttle_in_place() {
    let api = FakeThrottles::default();
    defaults::reconcile_forward_throttles(&api, store::HOURLY_CAP);
    api.calls.borrow_mut().clear();
    let report = defaults::reconcile_forward_throttles(&api, 250);
    assert_eq!(*api.calls.borrow(), vec!["update t1", "reload"], "{report:?}");
    let objs = api.objs.borrow().clone();
    assert_eq!((objs.len(), objs[0]["id"].clone(), objs[0]["rate"]["count"].clone()), (2, json!("t1"), json!(250)));
    assert_eq!(objs[0]["description"], "K2 outside forwards: per mailbox, 250 an hour");
    assert_eq!(objs[0]["key"], json!({"sender": true}));
    assert_eq!(objs[1]["rate"]["count"], store::BOX_HOURLY_CAP, "the whole box's isn't the owner's to move");
    api.calls.borrow_mut().clear();
    assert!(defaults::reconcile_forward_throttles(&api, 250).lines.is_empty(), "idempotent");
    assert!(api.calls.borrow().is_empty());
    // Someone put the old number back: repaired, in place.
    api.objs.borrow_mut()[0]["rate"]["count"] = json!(100);
    defaults::reconcile_forward_throttles(&api, 250);
    assert_eq!(*api.calls.borrow(), vec!["update t1", "reload"]);
    // A refused write says so, and the old throttle is still there.
    api.calls.borrow_mut().clear();
    *api.write_fails.borrow_mut() = true;
    let report = defaults::reconcile_forward_throttles(&api, 400);
    assert!(report.problem.as_deref().is_some_and(|p| p.contains("refused")), "{report:?}");
    assert_eq!(api.objs.borrow().len(), 2, "nothing was removed");
    assert_eq!(api.objs.borrow()[0]["rate"]["count"], 250);
}

/// Boot, the hourly pass and the owner's change share this: it takes the box's
/// number, so an existing box gets it from any of them.
#[test]
fn the_reconcile_writes_the_number_this_box_is_set_to() {
    let (_g, _io) = setup();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT OR REPLACE INTO mail_server (id, status, pinned_version, updated_at) VALUES (1, 'running', '0.16.25', 1)", []).expect("server");
    }
    let api = FakeThrottles::default();
    defaults::reconcile_configured_throttles(&api);
    assert_eq!(api.objs.borrow()[0]["rate"]["count"], store::HOURLY_CAP, "the default until it's set");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(store::set_copies_per_hour(&conn, 700).expect("set"));
    }
    defaults::reconcile_configured_throttles(&api);
    assert_eq!(api.objs.borrow()[0]["rate"]["count"], 700);
}

/// A raised daily limit: past the old 500 nothing pauses, at the new number it
/// does, and the notice names the setting.
#[test]
fn a_raised_daily_limit_holds_and_the_notice_names_the_setting() {
    let (_g, io) = setup();
    let (addr, dest) = ("raised@brand.test", "raised@outside.test");
    let t = now() - 1000;
    let f = active(addr, dest, t);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT OR REPLACE INTO mail_server (id, status, pinned_version, updated_at) VALUES (1, 'running', '0.16.25', 1)", []).expect("server");
        assert!(store::set_copies_per_day(&conn, 800).expect("set"));
    }
    let queued = |queued| Counts { queued, delivered: 0, refused_user: 0, refused_policy: 0, failed: 0 };
    assert_eq!(forward_trip(&queued(500), 0, 800), None);
    assert_eq!(forward_trip(&queued(800), 0, 800), Some(store::P_DAILY_CAP));
    seed_queued(&f, 1000, 799, t + 5);
    assert_eq!(evaluate(&f.id, t + 6), None, "799 is past the old 500, under the new 800");
    assert_eq!(row(&f.id).state, store::ST_ACTIVE);
    assert!(io.forward(&account(addr)).is_some(), "still forwarding");
    seed_queued(&f, 2000, 1, t + 7);
    assert_eq!(evaluate(&f.id, t + 8), Some(store::P_DAILY_CAP));
    assert_eq!(io.forward(&account(addr)), None);
    let n = take_notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].1.contains("forwarded 800 messages in the last 24 hours, the daily limit of 800"), "{}", n[0].1);
    assert!(n[0].1.contains(&format!("{CLI_NAME} hostmail config --forward-copies-per-day <n>")), "{}", n[0].1);
    assert!(n[0].1.contains(&format!("up to {}", store::DAILY_CAP_MAX)), "{}", n[0].1);
    assert!(n[0].1.contains(&format!("{CLI_NAME} hostmail forward resume raised@brand.test")), "{}", n[0].1);
    // Lowered under what's been counted: the next look pauses.
    let (addr2, dest2) = ("low@brand.test", "low@outside.test");
    let g = active(addr2, dest2, t);
    seed_queued(&g, 3000, 100, t + 5);
    assert_eq!(evaluate(&g.id, t + 6), None);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(store::set_copies_per_day(&conn, 50).expect("set"));
    }
    assert_eq!(evaluate(&g.id, t + 7), Some(store::P_DAILY_CAP));
}

/// Driven by tests/mail/stalwart-forward-volume-e2e.py: the webhook batches a
/// real Stalwart signed and posted for real forwards, played into K2's real route
/// and pass, and the pause written to that real Stalwart. Under a raised daily
/// limit the old 500 goes by and K2 pauses at the new number.
#[test]
#[ignore = "live: tests/mail/stalwart-forward-volume-e2e.py runs this against a throwaway Stalwart"]
fn live_a_raised_daily_limit_on_real_webhook_batches() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is unset"));
    let (_g, _fake) = setup();
    let addr = env("FW_LIVE_MAILBOX");
    let cap: i64 = env("FW_LIVE_CAP").parse().expect("cap");
    let live: std::rc::Rc<crate::mail::jmap::StalwartClient> = std::rc::Rc::new(crate::mail::jmap::StalwartClient::new(env("FW_LIVE_URL"), env("FW_LIVE_KEY")));
    crate::mail::forward_sync::set_test_io(Some(live.clone()));
    crate::mail::forward_sync::set_test_ctx(Some(crate::mail::forward_sync::Ctx { host: Some(env("FW_LIVE_HOST")), airgap: false, now: 0 }));
    webhook::set_test_key(Some(Some(env("FW_LIVE_HOOK_KEY"))));
    let aid = seed_mailbox(&addr, "direct");
    let dests: Vec<String> = env("FW_LIVE_DESTS").split(',').map(str::to_string).collect();
    let verified: Vec<String> = dests.iter().map(|d| verified_row(&addr, d)).collect();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT OR REPLACE INTO mail_server (id, status, pinned_version, updated_at) VALUES (1, 'running', '0.16.25', 1)", []).expect("server");
        assert!(store::set_copies_per_day(&conn, cap).expect("set"));
        conn.execute("UPDATE mail_addresses SET stalwart_account_id = ?1 WHERE id = ?2", rusqlite::params![env("FW_LIVE_ACCOUNT"), aid]).expect("account");
        for (d, v) in dests.iter().zip(&verified) {
            store::add(
                &conn,
                &store::NewForward { address_id: &aid, address: &addr, dest: d, dest_kind: store::KIND_EXTERNAL, keep: true, set_by: "owner", state: store::ST_ACTIVE, verified_address_id: Some(v) },
                now() - 3600,
            )
            .expect("row");
        }
    }
    let copies = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::mailbox_queued(&conn, &aid, 0).expect("count")
    };
    let paused = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::live_rows(&conn, &aid).expect("rows").iter().filter(|f| f.pause_reason.as_deref() == Some(store::P_DAILY_CAP)).count()
    };
    let mut names: Vec<std::path::PathBuf> = std::fs::read_dir(env("FW_LIVE_SPOOL")).expect("spool").map(|e| e.expect("entry").path()).filter(|p| p.extension().is_some_and(|x| x == "body")).collect();
    names.sort();
    let (mut unpaused_at, mut paused_at) = (0, None);
    for name in &names {
        let body = std::fs::read(name).expect("body");
        let sig = std::fs::read_to_string(name.with_extension("sig")).expect("signature");
        let head = format!("POST /cli/email/events HTTP/1.1\r\nX-Signature: {}\r\n\r\n", sig.trim());
        let r = webhook::handle(true, &head, &body);
        assert_eq!(status(&r), 200, "{}", r.body);
        if paused() > 0 {
            paused_at = Some(copies());
            break;
        }
        unpaused_at = copies();
    }
    println!("FW_LIVE batches {} unpaused_at {unpaused_at} paused_at {paused_at:?} rows_paused {} of {}", names.len(), paused(), dests.len());
    assert!(unpaused_at >= store::DAILY_CAP, "the old limit went by with nothing paused: only reached {unpaused_at}");
    let at = paused_at.expect("K2 never paused");
    assert!(at >= cap, "paused at {at}, under the raised {cap}");
    assert_eq!(paused(), dests.len(), "the whole mailbox stops");
    // K2 wrote that to the real mail server.
    let current = crate::mail::forward_sync::SieveIo::read(live.as_ref(), &env("FW_LIVE_ACCOUNT")).expect("read");
    assert_eq!(current.sieve.forward, None, "the real script has no forward left: {:?}", current.k2_src);
    let n = take_notices();
    assert!(n.iter().any(|(_, body, _)| body.contains("--forward-copies-per-day")), "{n:?}");
    println!("FW_LIVE notice {}", n[0].1.replace('\n', " "));
}

// ── several destinations: every copy counts ─────────────────────────

fn add_active(addr: &str, dest: &str, at: i64) -> Forward {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let aid: String = conn.query_row("SELECT id FROM mail_addresses WHERE address = ?1", rusqlite::params![addr], |r| r.get(0)).expect("mailbox");
    drop(conn);
    let v = verified_row(addr, dest);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let f = store::add(
        &conn,
        &store::NewForward { address_id: &aid, address: addr, dest, dest_kind: store::KIND_EXTERNAL, keep: true, set_by: "owner", state: store::ST_ACTIVE, verified_address_id: Some(&v) },
        at,
    )
    .expect("add");
    drop(conn);
    forward_sync::sync_mailbox(&aid, forward_sync::Why::Change).expect("sync");
    f
}

/// Each redirect is its own queue id, and the webhook joins it to its own
/// destination.
#[test]
fn each_copy_joins_its_own_destination() {
    let (_g, _io) = setup();
    let t = now();
    let addr = "two@brand.test";
    let a = active(addr, "a@outside.test", t - 100);
    let b = add_active(addr, "b@outside.test", t - 100);
    let batch = events(json!([queued(1, addr, "a@outside.test"), queued(2, addr, "b@outside.test"), delivered(1, "a@outside.test"),
        perm_fail(2, addr, "b@outside.test", 550, "5.1.1", "no such user")]));
    let got = apply(&batch, t);
    assert_eq!((got.linked, got.recorded), (2, 4), "{got:?}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (ca, cb) = (store::counts(&conn, &a.id, 0).expect("a"), store::counts(&conn, &b.id, 0).expect("b"));
    assert_eq!((ca.queued, ca.delivered, ca.refused_user), (1, 1, 0));
    assert_eq!((cb.queued, cb.delivered, cb.refused_user), (1, 0, 1));
}

/// Refusals are per destination: three gone refusals from one pause that one,
/// and the other keeps forwarding.
#[test]
fn a_destination_refusing_pauses_only_that_destination() {
    let (_g, io) = setup();
    let t = now();
    let addr = "split@brand.test";
    let good = active(addr, "good@outside.test", t - 100);
    let bad = add_active(addr, "bad@outside.test", t - 100);
    assert_eq!(io.forward("acc-split").expect("both").more, vec!["bad@outside.test".to_string()]);
    for (i, q) in [11u64, 12, 13].iter().enumerate() {
        let batch = events(json!([queued(*q, addr, "bad@outside.test"), perm_fail(*q, addr, "bad@outside.test", 550, "5.1.1", "no such user")]));
        let got = apply(&batch, t + i as i64);
        assert_eq!(got.paused.len(), usize::from(i == 2), "{got:?}");
    }
    assert_eq!(row(&bad.id).pause_reason.as_deref(), Some(store::P_DEST_GONE));
    assert_eq!(row(&good.id).state, store::ST_ACTIVE, "the other destination is untouched");
    let fwd = io.forward("acc-split").expect("still forwarding");
    assert_eq!((fwd.dest.as_str(), fwd.more.len()), ("good@outside.test", 0));
    let n = take_notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].1.contains("bad@outside.test") && n[0].1.contains("--to bad@outside.test"), "{}", n[0].1);
}

/// The daily cap is the mailbox's and counts every outgoing copy: two
/// destinations reach it at half the mail, and both pause, with one notice.
#[test]
fn the_daily_cap_counts_every_copy_across_destinations() {
    let (_g, io) = setup();
    let t = now();
    let addr = "cap@brand.test";
    let a = active(addr, "a@outside.test", t - 1000);
    let b = add_active(addr, "b@outside.test", t - 1000);
    seed_queued(&a, 1000, 250, t - 900);
    seed_queued(&b, 2000, 249, t - 900);
    assert_eq!(evaluate(&a.id, t), None, "499 copies");
    assert_eq!(row(&b.id).state, store::ST_ACTIVE);
    seed_queued(&b, 3000, 1, t - 800);
    assert_eq!(evaluate(&b.id, t), Some(store::P_DAILY_CAP), "500 copies, though neither row alone is near 500");
    assert_eq!(row(&a.id).pause_reason.as_deref(), Some(store::P_DAILY_CAP), "the whole mailbox stops");
    assert_eq!(row(&b.id).pause_reason.as_deref(), Some(store::P_DAILY_CAP));
    assert_eq!(io.forward("acc-cap"), None);
    let n = take_notices();
    assert_eq!(n.len(), 1, "one notice for the mailbox: {n:?}");
    assert!(n[0].1.contains("forwarded 500 messages") && n[0].1.contains("all its outside addresses"), "{}", n[0].1);
    // A resumed row counts from its resume; the cap doesn't refire on old copies.
    forward_sync::resume(&a.id, "owner").expect("resume");
    assert_eq!(evaluate(&a.id, t + 1), None);
    assert_eq!(row(&b.id).state, store::ST_PAUSED, "resuming one leaves the other");
}

/// The box brake still counts every copy from every destination, and pauses
/// that mailbox's whole list when the refusals are all its own.
#[test]
fn the_brake_counts_each_destination_s_refusals() {
    let (_g, _io) = setup();
    let t = now();
    let addr = "brk@brand.test";
    let a = active(addr, "a@outside.test", t - 1000);
    let b = add_active(addr, "b@outside.test", t - 1000);
    seed_queued(&a, 5000, 25, t - 900);
    seed_queued(&b, 6000, 25, t - 900);
    let db = k2_core::db::shared();
    let conn = db.lock();
    for i in 0..6u64 {
        store::record_outcome(&conn, &b.id, Some(&(6000 + i).to_string()), store::O_FAILED, None, t - 800).expect("outcome");
    }
    drop(conn);
    let paused = evaluate_box(t);
    assert_eq!(paused.len(), 2, "6 of 50 copies refused, split across destinations: {paused:?}");
}

/// Review finding 13: one mailbox's refusals stop that mailbox, not the box.
#[test]
fn one_mailbox_can_t_trip_the_whole_box_brake() {
    let (_g, io) = setup();
    let t = now();
    let a = active("one@brand.test", "a@outside.test", t - 1000);
    let b = active("other@brand.test", "b@outside.test", t - 1000);
    seed_queued(&a, 7000, 30, t - 900);
    seed_queued(&b, 8000, 30, t - 900);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for i in 0..7u64 {
            store::record_outcome(&conn, &a.id, Some(&(7000 + i).to_string()), store::O_FAILED, None, t - 800).expect("outcome");
        }
    }
    let paused = evaluate_box(t);
    assert_eq!(paused, vec![a.id.clone()], "only that mailbox");
    assert_eq!(row(&a.id).pause_reason.as_deref(), Some(store::P_REFUSED));
    assert_eq!(row(&b.id).state, store::ST_ACTIVE, "the other mailbox carries on");
    assert!(io.forward("acc-other").is_some());
    let n = take_notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].1.contains("other mailboxes keep forwarding"), "{}", n[0].1);
    // A stray failure on a second mailbox isn't the box's problem.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::record_outcome(&conn, &b.id, Some("8000"), store::O_FAILED, None, t - 700).expect("outcome");
    }
    assert!(evaluate_box(t).is_empty());
    assert_eq!(row(&b.id).state, store::ST_ACTIVE);
    // Real refusals from it are.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for q in ["8001", "8002", "8003"] {
            store::record_outcome(&conn, &b.id, Some(q), store::O_REFUSED_POLICY, None, t - 700).expect("outcome");
        }
    }
    assert_eq!(evaluate_box(t), vec![b.id.clone()], "the brake pauses what's left");
    assert_eq!(row(&b.id).pause_reason.as_deref(), Some(store::P_BOX_BRAKE));
}

/// Review finding 11: a notice K2 sent from the mailbox itself bouncing corrects
/// the row and tells the owner, who was told it went.
#[test]
fn a_notice_that_bounces_stops_reading_as_sent() {
    let (_g, _io) = setup();
    let t = now();
    let f = active("nb@brand.test", "a@outside.test", t - 100);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::set_notice(&conn, &f.id, store::N_SENT, t - 50).expect("sent");
    }
    let got = apply(&events(json!([perm_fail(99, "nb@brand.test", "a@outside.test", 550, "5.1.1", "no such user")])), t);
    assert_eq!(got.recorded, 0, "not a forwarded copy: {got:?}");
    assert_eq!(row(&f.id).notice_state.as_deref(), Some(store::N_FAILED));
    let n = take_notices();
    assert!(n[0].0.contains("bounced") && n[0].1.contains("a@outside.test"), "{n:?}");
}

/// Review finding 12: when delivery reports stop, the owner hears once.
#[test]
fn the_owner_hears_when_delivery_reports_break() {
    let (_g, _io) = setup();
    let t = now();
    active("wh@brand.test", "a@outside.test", t - 100);
    let db = k2_core::db::shared();
    db.lock().execute("INSERT OR REPLACE INTO mail_server (id, status, pinned_version, updated_at) VALUES (1, 'running', '0.16.25', 1)", []).expect("server");
    webhook_health(Some("no management client"));
    let n = take_notices();
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].1.contains("no management client"), "{}", n[0].1);
    webhook_health(Some("still no client"));
    assert!(take_notices().is_empty(), "told once");
    webhook_health(None);
    assert_eq!(take_notices().len(), 1, "and when it's back");
    webhook_health(None);
    assert!(take_notices().is_empty());
}

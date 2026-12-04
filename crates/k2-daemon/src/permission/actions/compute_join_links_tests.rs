//! The join-link cards (0.47.1) end to end on the real routes: the create
//! card is read alone (never under "Allow all", nothing joins it), never
//! makes a pre-approved link, and shows its line only to an approver on a
//! screen (`reveal_needs_screen` for the phone, a terminal, an old client).
//! Temp HOME and test DB; compute on for this thread only.

use serde_json::{json, Value};

use super::super::compute::test_seams::COMPUTE_ON;
use super::super::held::tests::{answer_as, ask_ok, card_of, id_of, row, seed};
use super::*;

/// Compute on for this thread; restored on drop.
struct ComputeOn;
impl ComputeOn {
    fn set() -> ComputeOn {
        COMPUTE_ON.with(|c| c.set(Some(true)));
        ComputeOn
    }
}
impl Drop for ComputeOn {
    fn drop(&mut self) {
        COMPUTE_ON.with(|c| c.set(None));
    }
}

fn allow(body: Value) -> Value {
    let mut b = json!({ "answer": "Allow" });
    for (k, v) in body.as_object().expect("object") {
        b[k] = v.clone();
    }
    b
}

fn links() -> Vec<jl::LinkRow> {
    let db = k2_core::db::shared();
    let c = db.lock();
    jl::list(&c)
}

/// One secret per answer: the create card is never under "Allow all" and
/// no other request joins its card. The approve card may batch.
#[test]
fn the_create_card_is_read_alone() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(JOIN_LINK_CREATE.id).expect("registered");
    assert!(!crate::permission::present::batchable(&r), "never under Allow all");
    assert!(super::super::box_login_grant::never_batched(r.spec.id), "nothing joins its card");
    assert!(never_batched(JOIN_LINK_CREATE.id));
    assert!(!never_batched(JOIN_APPROVE.id), "approving machines may sit with other asks");
}

/// The card never makes a pre-approved link, whatever the ask says.
#[test]
fn the_create_card_never_pre_approves() {
    let _db = k2_core::db::scoped_for_test();
    let e = crate::compute_join_links::create_card(&crate::compute_routes::Who::Owner, br#"{"uses":2,"preApprove":true}"#, "agent:x").unwrap_err();
    assert_eq!((e.code, e.status), (k2_core::compute::codes::BAD_REQUEST, 400), "{}", e.hint);
    assert!(e.hint.contains("never on a card"), "{}", e.hint);
    assert!(links().is_empty(), "no link was made");
}

/// The line is shown only to an approver on a screen: the phone, a
/// terminal, a client that can't reveal, all refused before anything is
/// decided; a screen gets the line and the code once, not pre-approved.
#[test]
fn the_line_needs_a_screen() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _on = ComputeOn::set();
    let ws = seed("jlr");
    let v = ask_ok(&ws, JOIN_LINK_CREATE.id, json!({ "uses": "3", "expires": "24h" }));
    let (id, card) = (id_of(&v), card_of(&v));
    for body in [json!({}), json!({ "reveal": 1, "client": "phone" }), json!({ "reveal": "1", "client": "terminal" }), json!({ "client": "desktop" })] {
        let (s, a) = answer_as("owner", &ws, &card, allow(body.clone()));
        assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!(super::super::password_reset::REVEAL_NEEDS_SCREEN)), "{body}: {a}");
        assert!(a.get("forYou").is_none(), "{body}: {a}");
        assert!(row(&id).is_answerable(), "{body}: still open");
        assert!(links().is_empty(), "{body}: no link was made");
    }
    let (s, a) = answer_as("owner", &ws, &card, allow(json!({ "reveal": 1, "client": "desktop" })));
    assert_eq!(s, "200 OK", "{a}");
    let line = a["forYou"]["line"].as_str().unwrap_or_else(|| panic!("the line, for the approver: {a}"));
    let code = a["forYou"]["code"].as_str().unwrap_or_else(|| panic!("the code, for the approver: {a}"));
    assert!(!line.contains(code), "the line never holds the code: {line}");
    let made = links();
    assert_eq!(made.len(), 1);
    assert!(!made[0].pre_approve, "a card's link is never pre-approved");
    assert_eq!(made[0].uses, 3);
}

//! The `cards=3` view (T-APP-2's stub bytes, canAnswer, the tier fields).

use super::*;
use k2_core::overlay::CardAction;

fn permission_card() -> OverlayDoc {
    let mut d = OverlayDoc::choice(
        "card-1".into(),
        "secret-agent-name".into(),
        "secret-agent-name".into(),
        "Let secret-agent-name use compute nodes? Why: build the release".into(),
        vec!["Allow".into(), "Deny".into()],
        false,
    );
    d.created_at = 1_790_000_000;
    let c = d.choice.as_mut().expect("choice");
    c.action = Some(CardAction {
        id: k2_core::permission::CARD_ACTION_PERMISSION.into(),
        params: serde_json::json!({ "setting": "compute.use" }),
        dedupe: "d".into(),
        result: None,
        view: Some(serde_json::json!({ "v": 1, "agent": "secret-agent-name" })),
    });
    c.expires_at = Some(i64::MAX / 2);
    d
}

/// T-APP-2: the stub is exactly these bytes: no prompt, why, values,
/// names or options (bite: "serve the admin card's prompt to a guest").
#[test]
fn the_admin_stub_names_nothing() {
    let d = permission_card();
    let s = stub(&d).to_string();
    assert_eq!(
        s,
        r#"{"canAnswer":false,"canAnswerWhy":"admin_only","cardTier":"admin","createdAt":1790000000,"id":"card-1","kind":"card_stub","required":"admin","state":"waiting","text":"Waiting on an administrator."}"#
    );
    for leak in ["secret-agent-name", "compute", "release", "Allow", "Deny"] {
        assert!(!s.contains(leak), "the stub leaks {leak}: {s}");
    }
    let mut closed = d.clone();
    closed.choice.as_mut().expect("choice").status = "answered".into();
    assert_eq!(stub(&closed)["state"], "done");
    assert_eq!(stub(&closed)["text"], STUB_DONE);
}

/// Who gets the stub and who may answer (Companion's ruling 4: a person
/// below Admin gets the stub too; App roles never answer admin cards).
#[test]
fn stub_and_can_answer_by_looker() {
    let d = permission_card();
    let owner = Viewer::OwnerToken;
    let admin = Viewer::Login { user: "a".into(), role: "admin".into() };
    let member = Viewer::Login { user: "m".into(), role: "member".into() };
    assert!(!stubbed(&d, Looker::Person(&owner)));
    assert!(!stubbed(&d, Looker::Person(&admin)));
    assert!(stubbed(&d, Looker::Person(&member)));
    assert_eq!(can_answer(&d, "admin", "permission", Looker::Person(&admin)), (true, None));
    assert_eq!(can_answer(&d, "admin", "permission", Looker::Person(&member)), (false, Some("admin_only")));
    let mut out = serde_json::to_value(&d).expect("json");
    decorate(&mut out, &d, Looker::Person(&owner));
    assert_eq!((out["cardTier"].as_str(), out["cardKind"].as_str(), out["canAnswer"].as_bool()), (Some("admin"), Some("permission"), Some(true)));
    assert_eq!(out["choice"]["action"]["view"]["tier"], "admin");
    assert!(out["cardFor"].is_null());

    let plain = OverlayDoc::choice("c2".into(), "a".into(), "a".into(), "Lunch?".into(), vec!["Yes".into()], false);
    assert_eq!(tier_kind(&plain), Some(("general", "choose".to_string())));
    assert!(!stubbed(&plain, Looker::Person(&member)));
    let mut out = serde_json::to_value(&plain).expect("json");
    decorate(&mut out, &plain, Looker::Person(&member));
    assert_eq!((out["cardTier"].as_str(), out["canAnswer"].as_bool()), (Some("general"), Some(true)));
    assert_eq!(out["shownSha256"].as_str().map(str::len), Some(64));
    let text = OverlayDoc::text("t".into(), "a".into(), "b".into(), "hi".into(), "thread");
    assert_eq!(tier_kind(&text), None, "a post is not a card");
}

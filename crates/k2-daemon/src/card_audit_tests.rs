//! The answer record's writers: `shown_sha256` per kind (T-AUD-6's
//! goldens: the canonical object is pinned, so a silent change fails),
//! and how the approver signed in (T-AUD-11).

use super::*;
use k2_core::connect_users::{self as cu, Role};
use k2_core::overlay::doc::{ChoiceOption, SecretBody};

fn choice() -> ChoiceBody {
    let mut c = OverlayDoc::choice("c1".into(), "a".into(), "b".into(), "Ship it?".into(), vec!["Ship".into(), "Wait".into()], true)
        .choice
        .expect("choice");
    c.options.push(ChoiceOption { label: "Later".into() });
    c
}

/// The canonical objects, written out by hand: each kind's hash is the
/// sha256 of exactly these bytes (keys sorted, no whitespace).
#[test]
fn shown_hashes_are_the_canonical_objects() {
    let c = choice();
    assert_eq!(
        shown_choice(&c),
        store::sha256_hex(br#"{"allow_custom":true,"meta":null,"options":["Ship","Wait","Later"],"prompt":"Ship it?","v":1}"#)
    );
    let s = SecretBody {
        name: "API_KEY".into(),
        status: "pending".into(),
        prompt: Some("Paste it".into()),
        scope: Some("workspace".into()),
        hosts: vec!["api.example.com".into()],
        delivery: Some("fetch".into()),
        secret_kind: None,
        reference: Some("ref-not-shown".into()),
        answered_by: None,
        answered_at: None,
        expires_at: Some(1),
        inject: None,
        env_name: None,
        replaces: false,
        once: false,
        closed_as: None,
        close_reason: None,
        card_for: None,
    };
    assert_eq!(
        shown_secret(&s),
        store::sha256_hex(
            br#"{"delivery":"fetch","env_name":null,"hosts":["api.example.com"],"inject":null,"name":"API_KEY","prompt":"Paste it","scope":"workspace","secret_kind":null,"v":1}"#
        )
    );
    assert_eq!(shown_signature("ab12"), store::sha256_hex(br#"{"payload_sha256":"ab12","v":1}"#));
    let action = k2_core::overlay::CardAction {
        id: "folder.trust".into(),
        params: serde_json::json!({ "path": "/x" }),
        dedupe: "d".into(),
        result: None,
        view: None,
    };
    assert_eq!(
        shown_k2_card(&c, &action),
        store::sha256_hex(br#"{"action_id":"folder.trust","options":["Ship","Wait","Later"],"params":{"path":"/x"},"prompt":"Ship it?","v":1}"#)
    );
    assert_eq!(shown_handoff_record("TOKEN", "k2::a.example"), store::sha256_hex(br#"{"from":"k2::a.example","name":"TOKEN","v":1}"#));
}

/// The echo: absent → 0, equal (any case) → 1, different → 409
/// `card_changed` with the current hash.
#[test]
fn the_echo_confirms_or_refuses() {
    let none = HashMap::new();
    assert_eq!(check_echo(&none, "abc", None).ok(), Some(0));
    let same: HashMap<String, String> = [("shownSha256".to_string(), "ABC".to_string())].into();
    assert_eq!(check_echo(&same, "abc", None).ok(), Some(1));
    let other: HashMap<String, String> = [("shownSha256".to_string(), "abd".to_string())].into();
    let r = check_echo(&other, "abc", None).expect_err("a mismatch refuses");
    assert_eq!(r.status, "409 Conflict");
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!((v["error"]["code"].as_str(), v["error"]["shownSha256"].as_str()), (Some("card_changed"), Some("abc")));
}

/// T-AUD-11: the owner token, a password login, a paired phone (paired by
/// the owner token, or by the person themselves) and an App user.
#[test]
fn t_aud_11_how_the_approver_signed_in() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let o = Approver::owner_token();
    assert_eq!((o.kind, o.auth_method, surface(None, &o)), ("owner_token", "owner_token", ("desktop".to_string(), "claimed")));

    cu::add_user("dana", "correct-horse-battery-staple-1").expect("add");
    cu::set_role("dana", Role::Admin).expect("role");
    let id = cu::user_uuid("dana").expect("id").expect("an id");
    let password = cu::create_session("dana");
    let a = with_presented_token(Some(password.as_str()), || Approver::login("dana"));
    assert_eq!((a.kind, a.id.as_str(), a.auth_method, a.role.as_deref()), ("login", id.as_str(), "password", Some("admin")));
    assert_eq!(a.session_minted_by, None);
    assert_eq!(surface(None, &a), ("web".to_string(), "claimed"));

    let epoch = cu::live_user_epoch("dana").expect("live");
    let phone = cu::create_device_session("dana", epoch, "ios-1", "Phone", "owner-token", true).expect("pair");
    let p = with_presented_token(Some(phone.as_str()), || Approver::login("dana"));
    assert_eq!((p.auth_method, p.session_minted_by.as_deref()), ("device_pair", Some("owner_token")));
    assert_eq!(surface(None, &p), ("phone".to_string(), "observed"));
    let own = cu::create_device_session("dana", epoch, "ios-2", "Phone 2", "user:dana", true).expect("pair");
    let p2 = with_presented_token(Some(own.as_str()), || Approver::login("dana"));
    assert_eq!(p2.session_minted_by.as_deref(), Some("self"));
    // Outside the bound request, a login reads as a password sign-in.
    assert_eq!(Approver::login("dana").auth_method, "password");

    let pass = k2_core::skin::SkinPass {
        id: "pass-1".into(),
        principal_id: Some("p-77".into()),
        username: "guest-name".into(),
        caps: vec![],
        rooms: vec![],
        session: true,
        room_policy: Default::default(),
        app: "shop".into(),
        room_paths: Default::default(),
        expires_at: None,
        chat: false,
    };
    let g = Approver::guest(&pass);
    assert_eq!((g.kind, g.id.as_str(), g.name.as_deref(), g.auth_method), ("app_user", "app:shop:p-77", None, "app_session"));
    assert_eq!(surface(None, &g), ("app".to_string(), "observed"));

    // A direct switch change by a login: `password` with its bound
    // session, `unknown` without one (never a guessed `password`).
    let ws = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'swauth', '/tmp/swauth', 'swauth')", rusqlite::params![ws]).expect("seed");
    }
    let caller = crate::sidecar_routes::Caller::Login { username: "dana".into() };
    let body = serde_json::json!({ "workspace": ws, "toggle": "chat_refresh", "value": true }).to_string();
    let last = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::card_answers::page(&conn, &k2_core::card_answers::Filter { limit: 500, workspace: Some(ws.clone()), ..Default::default() }).expect("page").pop().expect("a row").data
    };
    switch_set_directly(&caller, body.as_bytes(), &HashMap::new());
    assert_eq!((last().event.as_str(), last().auth_method.as_str()), ("set_directly", "unknown"));
    with_presented_token(Some(password.as_str()), || switch_set_directly(&caller, body.as_bytes(), &HashMap::new()));
    assert_eq!(last().auth_method, "password");
}

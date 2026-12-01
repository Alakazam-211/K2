//! The Postal brand namespace in the daemon: a partner brand's box has the
//! address `handle::label.code.postal.bot`, named by the plane's session
//! (`label`, `code`, `host`; an older plane answers the label only). Its
//! handles are compared by the whole host, its approval token is kept
//! under the whole host name, and a brand code the network doesn't have
//! for it is said. Against the shared stub plane; `zz9` is the test code.

use k2_core::postal::store;

use super::plane::{code_mismatch, session_host, PostalHost};
use super::test_kit::PostalKit;

fn host(label: &str, code: Option<&str>) -> PostalHost {
    PostalHost { label: label.into(), code: code.map(str::to_string) }
}

#[test]
fn the_session_names_the_whole_host_and_the_old_shape_is_plain() {
    // An older plane: the label only.
    assert_eq!(session_host("initech", None, None), Ok(host("initech", None)));
    // K2 Web's answer for a plain box, and for a partner's.
    assert_eq!(session_host("initech", None, Some("initech.postal.bot")), Ok(host("initech", None)));
    let p = session_host("X7Q2", Some("zz9"), Some("x7q2.zz9.postal.bot")).expect("a partner's session");
    assert_eq!((p.name(), p.host()), ("x7q2.zz9".to_string(), "x7q2.zz9.postal.bot".to_string()));
    // A host that isn't its label and code, or a code the SDK refuses.
    for (l, c, h) in [
        ("x7q2", Some("zz9"), Some("x7q2.postal.bot")),
        ("x7q2", None, Some("x7q2.zz9.postal.bot")),
        ("x7q2", Some("zz9"), Some("other.zz9.postal.bot")),
        ("x7q2", Some("k5"), None),
        ("x7q2", Some("z"), None),
        ("", None, None),
    ] {
        assert!(session_host(l, c, h).is_err(), "{l:?} {c:?} {h:?} is refused");
    }
}

#[test]
fn a_code_the_brand_file_doesnt_have_is_said_with_the_whole_address() {
    let brand = k2_core::postal::brand_code();
    let ours = host("x7q2", brand);
    assert_eq!(code_mismatch(&ours), None, "the brand's own code (or none) is no mismatch");
    let other = host("x7q2", Some(if brand == Some("zz9") { "yy8" } else { "zz9" }));
    let why = code_mismatch(&other).expect("a code this build doesn't have");
    assert!(why.contains(&other.host()), "the whole address: {why}");
    assert!(why.contains("this build's Postal code is"), "{why}");
}

/// Seed a workspace and claim `address` for it (kept here, `local`).
fn claimed(tag: &str, address: &str) -> store::Handle {
    let ws_id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![ws_id, tag, format!("/tmp/k2-postal-ns-{tag}")],
    )
    .expect("workspace");
    store::claim(&conn, &ws_id, &k2_core::postal::parse_address(address).expect("an address"), "owner").expect("claim")
}

/// Bite: register_handles compared the label alone, so the same label
/// under no code (or another code) registered as this box's.
#[test]
fn only_handles_under_the_whole_host_register_and_the_rest_are_said() {
    let kit = PostalKit::connected("initech");
    kit.stub.partner_session("x7q2", "zz9");
    let mine = claimed("scout", "scout::x7q2.zz9.postal.bot");
    let bare = claimed("ops", "ops::x7q2.postal.bot");
    let other_code = claimed("rae", "rae::x7q2.yy8.postal.bot");
    let net = super::net().expect("the kit's plane");
    super::pairing::register_handles(&net).expect("registers");
    let status = |h: &store::Handle| k2_core::db::read(|c| store::handle(c, &h.id)).expect("handle").status;
    assert_eq!((status(&mine), status(&bare), status(&other_code)), ("claimed".into(), "local".into(), "local".into()));
    // The SDK took the 3-part address: the plane registers it whole.
    let puts = kit.stub.bodies_of("/me");
    assert_eq!(puts.len(), 1, "{puts:?}");
    assert_eq!(puts[0]["addr"], "scout::x7q2.zz9.postal.bot", "{}", puts[0]);
    // Not skipped silently: each one says where it is and where this server is.
    assert_eq!(super::pairing::elsewhere(&mine.address), None);
    for (h, under) in [(&bare, "x7q2.postal.bot"), (&other_code, "x7q2.yy8.postal.bot")] {
        let why = super::pairing::elsewhere(&h.address).expect("said");
        assert!(why.starts_with(&format!("{} is under {under}, which isn't this server's Postal address (x7q2.zz9.postal.bot)", h.address)), "{why}");
    }
    assert_eq!(super::server_host(), Some(host("x7q2", Some("zz9"))));
    assert_eq!(kit.stub.sessions(), 1, "one session named the address");
}

/// Bite: confirm looked the approval token up by the label alone
/// (`postal.decide.x7q2`), so a partner box answered "not linked" with its
/// token right there under `x7q2.zz9`.
#[test]
fn a_confirm_finds_the_token_under_the_whole_host_name() {
    let kit = PostalKit::connected("initech");
    kit.stub.partner_session("x7q2", "zz9");
    let h = claimed("scout2", "scout2::x7q2.zz9.postal.bot");
    let f = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let peer = k2_core::postal::parse_address("ops::globex.yy8.postal.bot").expect("a partner peer");
        let f = match store::record_incoming(&conn, &h, &peer, None, None, None, None).expect("request") {
            store::Incoming::New(f) | store::Incoming::Known(f) => f,
        };
        store::set_pair_id(&conn, &f.id, "01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("pair id");
        store::friend(&conn, &f.id).expect("friend")
    };
    assert_eq!(f.peer_address, "ops::globex.yy8.postal.bot", "the peer is kept whole");
    let net = super::net().expect("the kit's plane");
    // No token: not linked, named by the whole host name.
    let e = super::pairing::confirm(&net, &f, "123456", "owner").expect_err("not linked");
    assert_eq!((e.code(), e.hint().contains("x7q2.zz9")), ("postal_owner_link_missing".to_string(), true), "{}", e.hint());
    // Under the whole host name: found (the code check is what's missing here).
    k2_core::postal::keys::set_decide_token("x7q2.zz9", "k2c_pd_0123456789abcdef0123456789abcdef").expect("stored");
    let e = super::pairing::confirm(&net, &f, "123456", "owner").expect_err("no handshake in this test");
    assert_eq!(e.code(), "postal_no_connect", "past the token check: {}", e.hint());
    assert!(e.hint().contains("isn't waiting any more"), "{}", e.hint());
}

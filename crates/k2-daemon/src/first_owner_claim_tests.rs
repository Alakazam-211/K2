//! The claim door's own check ([`admit`]) for every ingress, brand and
//! marker state, the marker's own rules ([`marker_ok`]), and the claim
//! itself ([`handle`]) against the login store, its burn included. The
//! dispatcher path (real HTTP on loopback and the tunnel) is in
//! `tests/connect_login_edge_integration.rs`.

use super::*;
use k2_core::edge_attest::{random_nonce, EdgeSigner};

const SUB: &str = "box-a";
const BODY: &[u8] = br#"{"username":"alice","password":"claimed-pass-123"}"#;
const OPEN: Opener = Opener { ours: true, marker: Ok(()) };

fn signed(signer: &EdgeSigner, sub: &str, body: &[u8]) -> String {
    signer.header("POST", PATH, sub, k2_core::edge_attest::now_unix(), &random_nonce(), "-", body)
}

fn admit_with(opener: &Opener, ingress: Ingress, is_post: bool, header: Option<&str>, body: &[u8]) -> Result<String, String> {
    admit(ingress, is_post, opener, header, PATH, body, SUB, k2_core::edge_attest::now_unix()).map(|a| a.kid)
}

fn admit_now(ingress: Ingress, is_post: bool, header: Option<&str>, body: &[u8]) -> Result<String, String> {
    admit_with(&OPEN, ingress, is_post, header, body)
}

/// Only the tunnel: loopback (the CLI, agents, the owner token), LAN and an
/// App's gateway link are refused before the signature is even looked at,
/// a valid dashboard signature included. Every variant is named here, so a
/// new ingress has to be decided on.
#[test]
fn only_the_tunnel_with_a_dashboard_signature_is_admitted() {
    let _home = k2_core::test_env::TempHome::new();
    let dash = EdgeSigner::generate("k2-edge-dash-unit").expect("key");
    dash.install_trust_file().expect("trust");
    for ingress in [Ingress::Loopback, Ingress::Lan, Ingress::App, Ingress::TUNNEL_UPSTREAM, Ingress::TUNNEL_DAEMON_TLS] {
        let h = signed(&dash, SUB, BODY);
        let got = admit_now(ingress, true, Some(&h), BODY);
        match ingress {
            Ingress::Tunnel { .. } => assert_eq!(got, Ok("k2-edge-dash-unit".to_string()), "the tunnel with the dashboard's signature"),
            Ingress::Loopback | Ingress::Lan | Ingress::App => assert_eq!(got, Err("off_tunnel".to_string()), "{ingress:?}"),
        }
    }
    let h = signed(&dash, SUB, BODY);
    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, false, Some(&h), BODY), Err("not_post".to_string()));
}

/// Another brand's build, or a box without a trusted marker, is closed
/// before any signature is looked at: a valid dashboard signature on the
/// tunnel still gets the plain 404. Another brand's build goes through its
/// own door (first_owner_claim_partner_tests.rs), which this build (ours,
/// no claim keys) shuts first.
#[test]
fn another_brand_or_no_trusted_marker_closes_the_door_even_signed() {
    let _home = k2_core::test_env::TempHome::new();
    let dash = EdgeSigner::generate("k2-edge-dash-unit").expect("key");
    dash.install_trust_file().expect("trust");
    let other_brand = Opener { ours: false, marker: Ok(()) };
    let h = signed(&dash, SUB, BODY);
    assert_eq!(admit_with(&other_brand, Ingress::TUNNEL_UPSTREAM, true, Some(&h), BODY), Err("no_claim_keys".to_string()));
    for reason in ["no_marker", "marker_owner", "marker_mode", "marker_not_file", "marker_dir", "marker_unreadable"] {
        let closed = Opener { ours: true, marker: Err(reason) };
        let h = signed(&dash, SUB, BODY);
        assert_eq!(admit_with(&closed, Ingress::TUNNEL_UPSTREAM, true, Some(&h), BODY), Err(reason.to_string()), "{reason}");
    }
}

#[test]
fn a_missing_unknown_app_or_wrong_server_signature_is_refused() {
    let _home = k2_core::test_env::TempHome::new();
    let dash = EdgeSigner::generate("k2-edge-dash-unit").expect("key");
    let app = EdgeSigner::generate("k2-edge-app-unit").expect("key");
    let unbaked = EdgeSigner::generate("k2-edge-dash-unbaked").expect("key");
    let trust = serde_json::json!({"keys": [
        {"kid": dash.kid(), "pub": dash.public_key_b64()},
        {"kid": app.kid(), "pub": app.public_key_b64()},
    ]});
    std::fs::write(k2_core::edge_attest::override_path(), trust.to_string()).expect("edge-keys.json");

    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, true, None, BODY), Err("bad_attest:missing".to_string()));
    let h = signed(&unbaked, SUB, BODY);
    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, true, Some(&h), BODY), Err("bad_attest:unknown_kid".to_string()), "a dashboard kid nobody trusts");
    let h = signed(&app, SUB, BODY);
    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, true, Some(&h), BODY), Err("bad_attest:unknown_kid".to_string()), "the app Worker is not the dashboard");
    let h = signed(&dash, "someone-else", BODY);
    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, true, Some(&h), BODY), Err("bad_attest:bad_sig".to_string()), "signed for another server");
    let h = signed(&dash, SUB, BODY);
    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, true, Some(&h), br#"{"username":"mallory","password":"x"}"#), Err("bad_attest:bad_sig".to_string()), "another body");
    assert_eq!(
        admit(Ingress::TUNNEL_UPSTREAM, true, &OPEN, Some(&signed(&dash, SUB, BODY)), PATH, BODY, "", k2_core::edge_attest::now_unix()).map(|a| a.kid),
        Err("bad_attest:no_subdomain".to_string()),
        "a server with no tunnel subdomain can't be claimed"
    );
    assert_eq!(admit_now(Ingress::TUNNEL_UPSTREAM, true, Some("v1;garbage"), BODY), Err("bad_attest:malformed".to_string()));
}

#[cfg(unix)]
fn chmod(p: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

/// The marker's rules: a regular 0600 file owned by the required user, in
/// a folder of that user that no group or other can write. Anything else
/// keeps the door shut.
#[cfg(unix)]
#[test]
fn the_marker_must_be_a_0600_file_of_the_required_owner_in_a_safe_folder() {
    let _home = k2_core::test_env::TempHome::new();
    let me = current_uid();
    let dir = k2_core::paths::k2_home().join("marker-rules");
    std::fs::create_dir_all(&dir).expect("mkdir");
    chmod(&dir, 0o755);
    let marker = dir.join("hosted-claim");
    assert_eq!(marker_ok(&marker, me), Err("no_marker"));
    std::fs::write(&marker, b"k2 hosted claim\n").expect("write");
    chmod(&marker, 0o600);
    assert_eq!(marker_ok(&marker, me), Ok(()));
    assert_eq!(marker_ok(&marker, me + 1), Err("marker_owner"), "owned by someone else (root, in a release build)");
    chmod(&marker, 0o644);
    assert_eq!(marker_ok(&marker, me), Err("marker_mode"));
    chmod(&marker, 0o400);
    assert_eq!(marker_ok(&marker, me), Err("marker_mode"));
    chmod(&marker, 0o600);
    chmod(&dir, 0o775);
    assert_eq!(marker_ok(&marker, me), Err("marker_dir"), "a group-writable folder");
    chmod(&dir, 0o757);
    assert_eq!(marker_ok(&marker, me), Err("marker_dir"), "an other-writable folder");
    chmod(&dir, 0o755);
    assert_eq!(marker_ok(&marker, me), Ok(()));
    // A link to a good marker is not a marker.
    let link = dir.join("hosted-claim-link");
    std::os::unix::fs::symlink(&marker, &link).expect("symlink");
    assert_eq!(marker_ok(&link, me), Err("marker_not_file"));
    // A folder in its place is not a marker either.
    std::fs::remove_file(&marker).expect("rm");
    std::fs::create_dir(&marker).expect("mkdir in place");
    chmod(&marker, 0o600);
    assert_eq!(marker_ok(&marker, me), Err("marker_not_file"));
}

/// This build's own opener: the test-build marker place, our brand.
#[cfg(unix)]
#[test]
fn the_opener_here_follows_the_marker() {
    let _home = k2_core::test_env::TempHome::new();
    assert!(k2_core::brand::IS_OURS, "the tests build our own brand");
    let (path, uid) = marker_location();
    assert_eq!(uid, current_uid());
    assert_eq!(Opener::here().marker, Err("no_marker"));
    write_test_marker();
    assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("hosted-claim"));
    assert_eq!(Opener::here().marker, Ok(()));
}

/// Writes this test build's marker as the provisioner would (0600 in a
/// 0755 folder).
#[cfg(unix)]
fn write_test_marker() {
    let (path, _) = marker_location();
    let dir = path.parent().expect("parent");
    std::fs::create_dir_all(dir).expect("mkdir");
    chmod(dir, 0o755);
    std::fs::write(&path, b"k2 hosted claim\n").expect("write");
    chmod(&path, 0o600);
}

fn status(r: &CliResponse) -> &str {
    r.status
}

fn code(r: &CliResponse) -> String {
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("JSON body");
    v["error"]["code"].as_str().expect("error.code").to_string()
}

#[test]
fn the_claim_makes_the_first_owner_once_and_never_with_an_owner_present() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let r = handle(br#"{"username":"Alice","password":"claimed-pass-123","k2Account":"acct-7"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    assert_eq!(connect_users::role_for_user("alice"), Some(Role::Owner));
    assert!(!connect_users::must_change_password_usernames().expect("flags").contains("alice"), "the person's own password, not temporary");
    let rec = connect_users::first_owner_claimed().expect("store").expect("the claim is recorded");
    assert!(rec.contains("user=alice") && rec.contains("account=acct-7"), "{rec}");
    assert!(!rec.contains("claimed-pass-123"), "no password in the record: {rec}");
    let r = handle(br#"{"username":"bob","password":"claimed-pass-123"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "409 Conflict");
    assert_eq!(code(&r), "already_claimed");
    assert!(connect_users::role_for_user("bob").is_none());
}

/// F2: removing every owner login (or demoting them) never reopens the
/// claim; the burn record stays.
#[test]
fn removing_every_owner_never_reopens_the_claim() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let r = handle(br#"{"username":"buyer","password":"initial-pass-123","opsUsername":"k2cloud"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    connect_users::set_role("k2cloud", Role::Member).expect("demote");
    connect_users::remove_user("buyer").expect("remove");
    connect_users::remove_user("k2cloud").expect("remove");
    assert!(connect_users::list_users().expect("list").is_empty(), "no login left at all");
    let r = handle(br#"{"username":"mallory","password":"mallory-pass-123","opsUsername":"k2cloud"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "409 Conflict", "{}", r.body);
    assert_eq!(code(&r), "already_claimed");
    assert!(connect_users::role_for_user("mallory").is_none());
    assert!(!r.body.contains("opsPassword"));
    assert!(connect_users::first_owner_claimed().expect("store").is_some(), "the record survives");
    assert!(connect_users::record_first_owner_claimed("again").is_err(), "it is set once");
}

#[test]
fn a_disabled_owner_still_counts() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    connect_users::add_user("old", "password123").expect("add");
    connect_users::set_role("old", Role::Owner).expect("role");
    connect_users::set_disabled("old", true).expect("disable");
    let r = handle(BODY, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "409 Conflict", "{}", r.body);
    assert_eq!(code(&r), "owner_exists");
    assert!(connect_users::role_for_user("alice").is_none());
    assert!(connect_users::first_owner_claimed().expect("store").is_none(), "a refusal burns nothing");
}

#[test]
fn an_existing_login_is_never_promoted_and_a_weak_password_is_refused() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    connect_users::add_user("alice", "member-pass-123").expect("add");
    let r = handle(BODY, "edge:k2-edge-dash-unit");
    assert_eq!(code(&r), "username_taken");
    assert_eq!(connect_users::role_for_user("alice"), Some(Role::Member));
    let r = handle(br#"{"username":"carol","password":""}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "400 Bad Request", "{}", r.body);
    assert!(connect_users::role_for_user("carol").is_none());
    let r = handle(b"not json", "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "400 Bad Request");
    assert!(connect_users::first_owner_claimed().expect("store").is_none(), "refusals burn nothing");
}

#[test]
fn the_ops_login_is_made_with_the_owner_or_nothing_is() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    // The same name twice: refused, nothing made.
    let r = handle(br#"{"username":"buyer","password":"initial-pass-123","opsUsername":"Buyer"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "400 Bad Request", "{}", r.body);
    assert!(connect_users::role_for_user("buyer").is_none());
    // An ops name that exists: 409 naming it, and the buyer isn't made.
    connect_users::add_user("k2cloud", "old-ops-pass-1").expect("add");
    let r = handle(br#"{"username":"buyer","password":"initial-pass-123","opsUsername":"k2cloud"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(code(&r), "username_taken", "{}", r.body);
    assert!(r.body.contains("k2cloud"), "{}", r.body);
    assert!(connect_users::role_for_user("buyer").is_none(), "nothing made");
    assert_eq!(connect_users::role_for_user("k2cloud"), Some(Role::Member), "never promoted");
    connect_users::remove_user("k2cloud").expect("remove");
    // Both, in one claim: two owners, k2cloud's password returned once.
    let r = handle(br#"{"username":"buyer","password":"initial-pass-123","opsUsername":"k2cloud"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("JSON");
    let pw = v["opsPassword"].as_str().expect("opsPassword");
    assert_eq!(connect_users::role_for_user("k2cloud"), Some(Role::Owner));
    assert_eq!(connect_users::role_for_user("buyer"), Some(Role::Owner));
    assert!(connect_users::verify("k2cloud", pw), "the returned password is k2cloud's");
    assert!(connect_users::verify("buyer", "initial-pass-123"));
    let rec = connect_users::first_owner_claimed().expect("store").expect("recorded");
    assert!(!rec.contains(pw), "no password in the record: {rec}");
}

#[test]
fn a_claim_without_an_ops_name_returns_no_ops_fields() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let r = handle(br#"{"username":"solo","password":"initial-pass-123"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    assert!(!r.body.contains("ops"), "{}", r.body);
}

// ── The marker after a claim (0.46.19) ──────────────────────────────────

#[cfg(unix)]
/// The door (as the dispatcher runs it: this box's opener, the tunnel, the
/// dashboard's signature) and then the claim. `Err` is the door's refusal.
fn door_and_claim(signer: &EdgeSigner, body: &[u8]) -> Result<CliResponse, String> {
    let h = signed(signer, SUB, body);
    admit(Ingress::TUNNEL_UPSTREAM, true, &Opener::here(), Some(&h), PATH, body, SUB, k2_core::edge_attest::now_unix())
        .map(|att| handle(body, &format!("edge:{}", att.kid)))
}

#[cfg(unix)]
/// Takes the burn record out of the login store by hand (nothing in K2
/// clears it), to see what else keeps the door shut.
fn forget_burn_record() {
    let p = connect_users::store_path();
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).expect("read store")).expect("store JSON");
    v.as_object_mut().expect("store object").remove("first_owner_claimed").expect("the burn record was there");
    std::fs::write(&p, v.to_string()).expect("write store");
}

/// The steward's case: claim, then remove every owner login AND the burn
/// record. Everything the daemon's own store says is back to "never
/// claimed", and the door still refuses, because the claim removed the
/// marker.
#[cfg(unix)]
#[test]
fn a_second_claim_with_every_owner_and_the_burn_record_gone_is_refused_because_the_marker_is_gone() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let dash = EdgeSigner::generate("k2-edge-dash-unit").expect("key");
    dash.install_trust_file().expect("trust");
    write_test_marker();
    let (marker, _) = marker_location();

    let r = door_and_claim(&dash, br#"{"username":"buyer","password":"initial-pass-123","opsUsername":"k2cloud","k2Account":"acct-7"}"#)
        .expect("the door opens on a marked box");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    let rec = connect_users::first_owner_claimed().expect("store").expect("burned");
    assert!(rec.contains("user=buyer"), "the burn record names the buyer's login: {rec}");
    assert!(std::fs::symlink_metadata(&marker).is_err(), "the claim removed the marker");

    connect_users::remove_user("buyer").expect("remove");
    connect_users::remove_user("k2cloud").expect("remove");
    forget_burn_record();
    assert!(connect_users::list_users().expect("list").is_empty(), "no login left");
    assert!(connect_users::first_owner_claimed().expect("store").is_none(), "no burn record left");

    let again = br#"{"username":"mallory","password":"mallory-pass-123","opsUsername":"k2cloud","k2Account":"acct-9"}"#;
    match door_and_claim(&dash, again) {
        Err(reason) => assert_eq!(reason, "no_marker"),
        Ok(r) => panic!("the door opened again without the marker: {} {}", r.status, r.body),
    }
    assert!(connect_users::role_for_user("mallory").is_none(), "nothing made");
    assert!(connect_users::role_for_user("k2cloud").is_none(), "nothing made");
}

fn helper_state(protocol: u32, flag: bool) -> crate::root_helper::RootHelperState {
    crate::root_helper::RootHelperState {
        kind: crate::root_helper::Kind::Root,
        version: Some("0.46.19".into()),
        protocol,
        path: k2_root_proto::paths::HELPER_PATH.into(),
        package_owned: false,
        version_json: Some(serde_json::json!({"protocol": protocol, "namespaces": {"hostedclaim": flag}})),
        error: None,
    }
}

/// Only a helper at protocol 20 with `namespaces.hostedclaim` is asked,
/// with the verb alone; its answer is read, not trusted blindly.
#[test]
fn the_root_helper_is_asked_only_when_it_serves_the_verb_and_with_no_path() {
    for st in [helper_state(19, true), helper_state(20, false), crate::root_helper::RootHelperState::missing()] {
        let e = remove_marker_with(&st, |_| panic!("a helper without the verb is never asked")).expect_err("can't");
        assert!(e.contains("can't remove it") && e.contains("protocol 20"), "{e}");
    }
    let mut seen = None;
    let got = remove_marker_with(&helper_state(20, true), |argv| {
        seen = Some(argv.to_vec());
        Ok(br#"{"result":"removed"}"#.to_vec())
    });
    assert_eq!(got, Ok("removed".to_string()));
    let argv = seen.expect("asked");
    assert_eq!(argv, ["helper", "hosted-claim-remove"]);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let v = k2_root_proto::verbs::Verb::parse(&refs).expect("the helper's catalog has it");
    assert_eq!(v.class(), k2_root_proto::verbs::Class::Daemon);
    assert_eq!(v.stdin_cap(), None, "no stdin");
    assert_eq!(remove_marker_with(&helper_state(21, true), |_| Ok(b"{\"result\":\"absent\"}\n".to_vec())), Ok("absent".to_string()));
    let e = remove_marker_with(&helper_state(20, true), |_| Err("root helper helper hosted-claim-remove: exit 3: refused: marker is a symlink".into()))
        .expect_err("refused");
    assert!(e.contains("symlink"), "{e}");
    for garbage in [&b"not json"[..], br#"{"result":"kept"}"#, b"{}"] {
        assert!(remove_marker_with(&helper_state(20, true), |_| Ok(garbage.to_vec())).is_err(), "{:?}", String::from_utf8_lossy(garbage));
    }
}

/// A helper that can't remove the marker (too old, none, or it fails): the
/// claim stands (owners exist, the burn record is written), and one owner
/// notice says the marker must go. A helper that removes it: no notice.
#[test]
fn a_helper_that_cant_remove_the_marker_files_an_owner_notice_and_the_claim_stands() {
    type Remove = Box<dyn Fn() -> Result<String, String>>;
    let cases: Vec<(&str, Remove, bool)> = vec![
        ("an old helper (19)", Box::new(|| remove_marker_with(&helper_state(19, true), |_| panic!("never asked"))), true),
        ("no helper", Box::new(|| remove_marker_with(&crate::root_helper::RootHelperState::missing(), |_| panic!("never asked"))), true),
        (
            "the helper fails",
            Box::new(|| remove_marker_with(&helper_state(20, true), |_| Err("root helper helper hosted-claim-remove: exit 74: remove marker: busy".into()))),
            true,
        ),
        ("the helper removes it", Box::new(|| remove_marker_with(&helper_state(20, true), |_| Ok(br#"{"result":"removed"}"#.to_vec()))), false),
    ];
    for (label, remove, want_notice) in cases {
        let _home = k2_core::test_env::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let notices: std::cell::RefCell<Vec<(String, String)>> = std::cell::RefCell::new(Vec::new());
        let notice = |t: &str, b: &str| notices.borrow_mut().push((t.to_string(), b.to_string()));
        let r = handle_with(
            br#"{"username":"buyer","password":"initial-pass-123","k2Account":"acct-7"}"#,
            "edge:k2-edge-dash-unit",
            &AfterClaim { remove_marker: &*remove, owner_notice: &notice },
        );
        assert_eq!(status(&r), "200 OK", "{label}: {}", r.body);
        assert_eq!(connect_users::role_for_user("buyer"), Some(Role::Owner), "{label}");
        assert!(connect_users::first_owner_claimed().expect("store").is_some(), "{label}: burned");
        let n = notices.borrow();
        if want_notice {
            assert_eq!(n.len(), 1, "{label}: {n:?}");
            let (title, body) = &n[0];
            assert!(title.contains("hosted-claim marker"), "{label}: {title}");
            assert!(body.contains(MARKER_PATH), "{label}: {body}");
            assert!(!body.contains("initial-pass-123"), "{label}: no password in the notice");
        } else {
            assert!(n.is_empty(), "{label}: {n:?}");
        }
    }
}

/// The test build's stand-in for the helper keeps the helper's rules.
#[cfg(unix)]
#[test]
fn the_test_builds_removal_keeps_the_helpers_rules() {
    let _home = k2_core::test_env::TempHome::new();
    let me = current_uid();
    write_test_marker();
    let (marker, _) = marker_location();
    // Another owner's file is refused and left.
    assert!(remove_marker_at(&marker, me + 1).is_err());
    assert!(marker.is_file());
    assert_eq!(remove_marker_at(&marker, me), Ok("removed".to_string()));
    assert!(!marker.exists());
    assert_eq!(remove_marker_at(&marker, me), Ok("absent".to_string()));
    // A link in its place: refused; neither the link nor its target goes.
    let target = marker.with_file_name("victim");
    std::fs::write(&target, b"keep\n").expect("write");
    std::os::unix::fs::symlink(&target, &marker).expect("symlink");
    assert!(remove_marker_at(&marker, me).expect_err("link").contains("symlink"));
    assert!(std::fs::symlink_metadata(&marker).expect("link stays").file_type().is_symlink());
    assert_eq!(std::fs::read(&target).expect("target"), b"keep\n");
    std::fs::remove_file(&marker).expect("rm link");
    // A folder in its place: refused.
    std::fs::create_dir(&marker).expect("mkdir");
    assert!(remove_marker_at(&marker, me).expect_err("dir").contains("not a regular file"));
    assert!(marker.is_dir());
}

/// Our claim body reads only `k2Account`, as before the partner door: an
/// `account` field beside it is ignored (no 400), and `account` alone
/// names no account.
#[test]
fn our_claim_reads_k2_account_only() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let r = handle(br#"{"username":"alice","password":"claimed-pass-123","k2Account":"acct-7","account":"acct-9"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    let rec = connect_users::first_owner_claimed().expect("store").expect("the claim is recorded");
    assert!(rec.contains("account=acct-7") && !rec.contains("acct-9"), "{rec}");
    drop(_home);
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let r = handle(br#"{"username":"alice","password":"claimed-pass-123","account":"acct-9"}"#, "edge:k2-edge-dash-unit");
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    let rec = connect_users::first_owner_claimed().expect("store").expect("the claim is recorded");
    assert!(rec.contains("account=-") && !rec.contains("acct-9"), "{rec}");
}

// ── A kept marker is retried (0.46.19) ──────────────────────────────────

#[cfg(unix)]
/// A protocol-19 helper: never asked, the marker stays.
fn old_helper_remove() -> Result<String, String> {
    remove_marker_with(&helper_state(19, true), |_| panic!("a protocol 19 helper is never asked"))
}

/// A protocol-20 helper that removes the test build's marker by the
/// helper's rules.
#[cfg(unix)]
fn new_helper_remove() -> Result<String, String> {
    remove_marker_with(&helper_state(20, true), |argv| {
        assert_eq!(argv, REMOVE_ARGV.map(str::to_string), "the verb alone");
        let (path, uid) = marker_location();
        remove_marker_at(&path, uid).map(|r| format!("{{\"result\":\"{r}\"}}").into_bytes())
    })
}

/// The Steward's case: a claim made while the helper is protocol 19 keeps
/// the marker, notes it and says which protocol it needs; the next start
/// with the same helper tries again and keeps it; the start after the
/// helper is protocol 20 removes it and the note clears. The claim never
/// opens again at any point.
#[cfg(unix)]
#[test]
fn a_kept_marker_is_retried_at_every_start_until_a_protocol_20_helper_removes_it() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    write_test_marker();
    let (marker, _) = marker_location();
    let notice = |_: &str, _: &str| {};

    let r = handle_with(
        br#"{"username":"buyer","password":"initial-pass-123","k2Account":"acct-7"}"#,
        "edge:k2-edge-dash-unit",
        &AfterClaim { remove_marker: &old_helper_remove, owner_notice: &notice },
    );
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    assert!(marker.is_file(), "a protocol 19 helper can't remove it");
    let note = connect_users::first_owner_marker_kept().expect("store").expect("the kept marker is noted");
    assert!(note.contains("protocol 19") && note.contains("protocol 20"), "{note}");
    assert!(!note.contains("buyer") && !note.contains("acct-7") && !note.contains("initial-pass-123"), "no names in the note: {note}");

    // The next start, still on the old helper: tried, kept, the same note.
    match retry_kept_marker_with(marker_present(), &old_helper_remove).expect("retry") {
        MarkerRetry::Kept(why) => assert!(why.contains("it needs protocol 20"), "{why}"),
        other => panic!("expected Kept, got {other:?}"),
    }
    assert!(marker.is_file());
    assert_eq!(connect_users::first_owner_marker_kept().expect("store").as_deref(), Some(note.as_str()), "the note says since when");

    // With the marker still there, the claim stays shut.
    let again = handle_with(
        br#"{"username":"mallory","password":"mallory-pass-123"}"#,
        "edge:k2-edge-dash-unit",
        &AfterClaim { remove_marker: &|| panic!("a refused claim removes nothing"), owner_notice: &notice },
    );
    assert_eq!(code(&again), "already_claimed");

    // The start after the helper reached protocol 20: removed, note gone.
    assert_eq!(retry_kept_marker_with(marker_present(), &new_helper_remove), Ok(MarkerRetry::Removed("removed".into())));
    assert!(std::fs::symlink_metadata(&marker).is_err(), "the marker is gone");
    assert_eq!(connect_users::first_owner_marker_kept().expect("store"), None, "the note cleared");
    assert!(connect_users::first_owner_claimed().expect("store").is_some(), "the burn record stays");

    // Every later start: nothing to do, the helper is never asked.
    assert_eq!(retry_kept_marker_with(marker_present(), &|| panic!("nothing pending")), Ok(MarkerRetry::Clean));
    assert!(Opener::here().marker.is_err(), "the door is shut by the marker's absence too");
    assert!(connect_users::role_for_user("mallory").is_none());
}

/// A server still waiting for its claim keeps its marker: a retry never
/// touches it. A server claimed by an older daemon (the burn record, the
/// marker, no note) is retried like any other, and a marker removed by
/// hand clears the note.
#[cfg(unix)]
#[test]
fn a_retry_never_touches_an_unclaimed_servers_marker_and_cleans_an_older_claim() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    write_test_marker();
    let (marker, _) = marker_location();
    assert_eq!(retry_kept_marker_with(marker_present(), &|| panic!("an unclaimed server is never touched")), Ok(MarkerRetry::NotClaimed));
    assert!(marker.is_file());
    assert_eq!(Opener::here().marker, Ok(()), "still claimable");

    // As a 0.46.18 claim left it: the burn record, no note, the marker.
    connect_users::record_first_owner_claimed("at=1 user=buyer account=acct-7").expect("burn");
    assert_eq!(connect_users::first_owner_marker_kept().expect("store"), None);
    match retry_kept_marker_with(marker_present(), &old_helper_remove).expect("retry") {
        MarkerRetry::Kept(_) => {}
        other => panic!("expected Kept, got {other:?}"),
    }
    assert!(connect_users::first_owner_marker_kept().expect("store").is_some(), "noted on the first failed retry");
    // Then removed by hand as root: the next start drops the note without
    // asking the helper.
    std::fs::remove_file(&marker).expect("rm marker");
    assert_eq!(
        retry_kept_marker_with(marker_present(), &|| panic!("nothing to remove")),
        Ok(MarkerRetry::Removed("absent".into()))
    );
    assert_eq!(connect_users::first_owner_marker_kept().expect("store"), None);
    assert_eq!(retry_kept_marker_with(marker_present(), &|| panic!("nothing pending")), Ok(MarkerRetry::Clean));
}

/// The fleet check's read: claimed + marker kept, with no login names or
/// account, and whether the helper can remove it.
#[cfg(unix)]
#[test]
fn the_fleet_read_says_claimed_and_marker_kept_without_names() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let v = status_value(&helper_state(19, true));
    assert_eq!(v["claimed"], false, "{v}");
    assert_eq!(v["markerPresent"], false, "{v}");
    assert_eq!(v["markerKept"], false, "{v}");
    write_test_marker();
    let notice = |_: &str, _: &str| {};
    let r = handle_with(
        br#"{"username":"buyer","password":"initial-pass-123","k2Account":"acct-7"}"#,
        "edge:k2-edge-dash-unit",
        &AfterClaim { remove_marker: &old_helper_remove, owner_notice: &notice },
    );
    assert_eq!(status(&r), "200 OK", "{}", r.body);
    let v = status_value(&helper_state(19, true));
    assert_eq!(v["claimed"], true, "{v}");
    assert_eq!(v["markerPresent"], true, "{v}");
    assert_eq!(v["markerKept"], true, "{v}");
    assert_eq!(v["helperCanRemove"], false, "{v}");
    assert_eq!(v["needsProtocol"], k2_root_proto::version::HOSTED_CLAIM_MIN_PROTOCOL, "{v}");
    assert!(v["keptNote"].as_str().expect("keptNote").contains("protocol 19"), "{v}");
    assert!(v["error"].is_null(), "{v}");
    let text = v.to_string();
    assert!(!text.contains("buyer") && !text.contains("acct-7") && !text.contains("initial-pass-123"), "{text}");
    assert_eq!(status_value(&helper_state(20, true))["helperCanRemove"], true);
    assert_eq!(retry_kept_marker_with(marker_present(), &new_helper_remove), Ok(MarkerRetry::Removed("removed".into())));
    let v = status_value(&helper_state(20, true));
    assert_eq!(v["claimed"], true, "{v}");
    assert_eq!(v["markerPresent"], false, "{v}");
    assert_eq!(v["markerKept"], false, "{v}");
    assert!(v["keptNote"].is_null(), "{v}");
}

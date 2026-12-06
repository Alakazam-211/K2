//! K7 unit tests: pass claims (incl. the optional caps ceiling), identity
//! per caller type and the Owner-role Connect ruling (both settings), the
//! mint handler's gates and order, rate limits, the live install id, owner handoff
//! (person confirm, single use, 60 s, ≤ 5 outstanding), and no secret in
//! the audit. Each HOME-touching test runs under `TempHome`; the keyring is
//! a temp vault (fake key store).

use std::sync::Arc;

use k2_core::tool_hook::{ConnectChatGate, KeyedChatGate};
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::{Actor, AgentActor, KeyStore, LocalVault, Role, VaultError};
use serde_json::{json, Value};

use super::handoff::{self, RedeemError};
use super::identity::{self, Provenance, SewRole};
use super::keyring::{Keyring, PASS_ENGINE};
use super::link::{self, SewStatus};
use super::mint::{self, Deps, PassRequest};
use super::ratelimit::{Limiter, PER_DAEMON, PER_SID};
use super::{verify_with_jwks, ChatPassClaims, KeyError, CHAT_CAPS};
use crate::test_support::TempHome;
use crate::vault::actor::{Channel, VaultCaller};

const T0: i64 = 1_790_510_400;
const OWNER: &str = "0123456789abcdef0123456789abcdef";
const INSTALL: &str = "123456789";
const AUD: &str = "sew:123456789";

struct Ring {
    _dir: k2_vault::fsutil::TestDir,
    ring: Keyring,
}

fn ring(tag: &str) -> Ring {
    let dir = k2_vault::fsutil::TestDir::new(tag);
    let ks = Arc::new(FakeKeyStore::new());
    let vault = Arc::new(
        LocalVault::open(&dir.path().join("vault"), ks as Arc<dyn KeyStore>, k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor })
            .expect("open temp vault"),
    );
    Ring { _dir: dir, ring: Keyring::new(vault, PASS_ENGINE) }
}

struct FixedStatus(Result<String, String>);
impl SewStatus for FixedStatus {
    fn install_id(&self) -> Result<String, String> {
        self.0.clone()
    }
}

fn body(r: &mint::Reply) -> Value {
    serde_json::from_str(&r.response.body).unwrap_or_else(|e| panic!("json body ({e}): {}", r.response.body))
}

fn code(r: &mint::Reply) -> String {
    body(r)["error"]["code"].as_str().unwrap_or_else(|| panic!("no error code: {}", r.response.body)).to_string()
}

/// The Connect member gate as "already delivered" (tests of other gates).
fn ready_gate(_: &str, _: &str) -> Result<ConnectChatGate, String> {
    Ok(ConnectChatGate::Ready)
}

/// The keyed-App gate for a keyless App (tests of other gates).
fn not_keyed(_: &str, _: &str, _: &str) -> Result<KeyedChatGate, String> {
    Ok(KeyedChatGate::NotKeyed)
}

fn req<'a>(bearer: Option<&'a str>, body: &'a [u8]) -> PassRequest<'a> {
    PassRequest { ingress: "loopback", ip: "127.0.0.1", browser: false, bearer, owner_token: OWNER, body, link: None }
}

/// Runs `f` with deps over a fresh ring/limiter/code store and a fixed
/// install id.
fn with_deps<R>(r: &Ring, now: i64, flip: bool, f: impl FnOnce(&Deps<'_>) -> R) -> R {
    let status = FixedStatus(Ok(INSTALL.into()));
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, now);
    f(&Deps { now, owner_connect_is_k2_owner: flip, status: &status, sign: &sign, limiter: &limiter, codes: &codes, connect_gate: &ready_gate, keyed_gate: &not_keyed })
}

fn audit_text() -> String {
    std::fs::read_to_string(k2_core::auth_audit::path()).unwrap_or_default()
}

// ── claims ──────────────────────────────────────────────────────────

#[test]
fn caps_claim_is_optional_closed_and_verifies() {
    let r = ring("k7-caps");
    let plain = ChatPassClaims::new(INSTALL, "k2:owner", "own_ab", T0).expect("claims");
    let v = serde_json::to_value(&plain).expect("ser");
    assert!(v.get("caps").is_none(), "no caps → no claim: {v}");
    let with = plain.clone().with_caps(vec!["chat:read".into(), "voice:join".into()]).expect("caps");
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    let tok = r.ring.sign(&with, T0).expect("sign");
    let got = verify_with_jwks(&tok, &jwks, AUD, T0).expect("verifies");
    assert_eq!(got.caps.as_deref(), Some(&["chat:read".to_string(), "voice:join".to_string()][..]));
    let tok = r.ring.sign(&plain, T0).expect("sign");
    assert_eq!(verify_with_jwks(&tok, &jwks, AUD, T0).expect("verifies").caps, None);
    // Empty caps → no claim; an unknown cap is refused.
    assert_eq!(plain.clone().with_caps(vec![]).expect("empty").caps, None);
    assert!(plain.clone().with_caps(vec!["thread:read".into()]).is_err());
    assert!(plain.clone().with_caps(vec!["admin".into()]).is_err());
    assert_eq!(CHAT_CAPS, ["chat:read", "chat:post", "chat:respond", "voice:join", "voice:video", "voice:record"]);
    // A12: voice:video rides the claim (Sew 0.4.1 reads it; an older Sew
    // ignores the unknown, well-formed cap).
    let video = plain.clone().with_caps(vec!["voice:video".into(), "voice:join".into()]).expect("video");
    assert_eq!(
        video.caps.as_deref(),
        Some(&["chat:read".to_string(), "voice:join".to_string(), "voice:video".to_string()][..])
    );
    let got = verify_with_jwks(&r.ring.sign(&video, T0).expect("sign"), &jwks, AUD, T0).expect("verifies");
    assert_eq!(got.caps, video.caps);
}

#[test]
fn present_caps_always_carry_chat_read() {
    let r = ring("k7-sw3");
    let plain = ChatPassClaims::new(INSTALL, "k2:principal:0f8fad5b-d9cb-469f-a165-70867728950e", "skn_x", T0).expect("claims");
    // with_caps adds chat:read to any non-empty set (a voice-only role).
    let voice = plain.clone().with_caps(vec!["voice:join".into()]).expect("voice only");
    assert_eq!(voice.caps.as_deref(), Some(&["chat:read".to_string(), "voice:join".to_string()][..]));
    let post = plain.clone().with_caps(vec!["chat:post".into(), "chat:post".into()]).expect("dup");
    assert_eq!(post.caps.as_deref(), Some(&["chat:read".to_string(), "chat:post".to_string()][..]));
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    let got = verify_with_jwks(&r.ring.sign(&voice, T0).expect("sign"), &jwks, AUD, T0).expect("verifies");
    assert!(got.caps.expect("caps").iter().any(|c| c == "chat:read"));
    // validate refuses a present caps without chat:read (built by hand) …
    let mut bad = plain.clone();
    bad.caps = Some(vec!["voice:join".into()]);
    let e = bad.validate().expect_err("no chat:read");
    assert!(e.contains("chat:read"), "{e}");
    // … so the keyring never signs one, and the verifier refuses one.
    assert!(r.ring.sign(&bad, T0).is_err(), "signing re-validates");
    bad.caps = Some(vec![]);
    assert!(bad.validate().is_err(), "present but empty");
    // Empty input → no claim (Sew's omitted-caps form).
    assert_eq!(plain.with_caps(vec![]).expect("none").caps, None);
}

#[test]
fn app_role_caps_pass_through_only_chat_caps() {
    let snap = vec!["thread:read".to_string(), "chat:post".into(), "voice:join".into(), "files:read".into()];
    assert_eq!(identity::chat_caps_of(&snap), vec!["chat:post".to_string(), "voice:join".into()]);
    assert!(identity::chat_caps_of(&["thread:read".to_string(), "thread:post".into()]).is_empty());
    let snap = vec!["voice:video".to_string(), "voice:join".into()];
    assert_eq!(identity::chat_caps_of(&snap), vec!["voice:join".to_string(), "voice:video".into()], "in CHAT_CAPS order");
}

/// A1: the App's manifest ceiling narrows a role's chat caps, never widens
/// them; an App that declares chat caps refuses a role left with none.
#[test]
fn app_ceiling_narrows_role_chat_caps_a1() {
    use identity::{narrow_to_app, AppChatCeiling};
    let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let role = v(&["chat:post", "voice:join", "voice:video"]);
    // No manifest (a published --cmd App, the box login) or a manifest
    // that names no chat cap: the role's own chat caps (legacy, unchanged).
    assert_eq!(narrow_to_app(&role, &AppChatCeiling::NotManaged), Ok(role.clone()));
    assert_eq!(narrow_to_app(&role, &AppChatCeiling::NotDeclared), Ok(role.clone()));
    assert_eq!(narrow_to_app(&[], &AppChatCeiling::NotDeclared), Ok(vec![]));
    // A declared ceiling: role ∩ ceiling.
    let c = AppChatCeiling::Declared(v(&["chat:read", "chat:post", "voice:join"]));
    assert_eq!(narrow_to_app(&role, &c), Ok(v(&["chat:post", "voice:join"])), "voice:video isn't in the App's ceiling");
    // Nothing left, or the owner approved none yet: refused, never an
    // uncapped pass.
    assert_eq!(narrow_to_app(&v(&["chat:respond"]), &c), Err(()));
    assert_eq!(narrow_to_app(&[], &c), Err(()), "a role with no chat cap on a chat App");
    assert_eq!(narrow_to_app(&role, &AppChatCeiling::Declared(vec![])), Err(()));
}

// ── identity ────────────────────────────────────────────────────────

#[test]
fn owner_role_connect_is_its_own_admin_member_by_ruling() {
    // The decided ruling (Rosson 2026-10-15) is pinned.
    const { assert!(!identity::OWNER_CONNECT_GETS_K2_OWNER) };
    let uuid = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let tok = "a".repeat(64);
    let own = identity::connect_identity("olga", k2_core::connect_users::Role::Owner, uuid, &tok, false);
    assert_eq!(own.sub, format!("k2:connect:{uuid}"));
    assert_eq!(own.sew_role, SewRole::Member, "Connect Owner is server control, not Sew admin");
    assert_eq!(own.sew_role.as_str(), "member");
    assert_eq!(own.provenance, Provenance::ConnectLogin);
    assert_eq!(own.sid, k2_core::connect_users::session_sid(&tok));
    assert!(own.sid.starts_with("cu_") && own.sid.len() == 35);
    assert_eq!(own.actor, "user:olga");
    // Flipped: the same login becomes k2:owner, same cu_ sid.
    let flipped = identity::connect_identity("olga", k2_core::connect_users::Role::Owner, uuid, &tok, true);
    assert_eq!(flipped.sub, "k2:owner");
    assert_eq!(flipped.sew_role, SewRole::InstallOwner);
    assert_eq!(flipped.sid, own.sid);
    // Admin and Member roles are plain members either way.
    for flip in [false, true] {
        for role in [k2_core::connect_users::Role::Admin, k2_core::connect_users::Role::Member] {
            let i = identity::connect_identity("m", role, uuid, &tok, flip);
            assert_eq!(i.sub, format!("k2:connect:{uuid}"), "{role:?} flip={flip}");
            assert_eq!(i.sew_role, SewRole::Member);
        }
    }
}

#[test]
fn owner_token_and_refused_credentials_classify() {
    let _home = TempHome::new();
    let i = identity::classify(OWNER, OWNER).expect("owner");
    assert_eq!(i.sub, "k2:owner");
    assert_eq!(i.sid, identity::owner_sid(OWNER));
    assert!(i.sid.starts_with("own_") && i.sid.len() == 36 && !i.sid.contains(&OWNER[..8]));
    assert_eq!(i.provenance.as_str(), "owner-token");
    assert!(matches!(identity::classify("k2sk_abcdef", OWNER), Err(identity::Refusal::NotAllowed { .. })));
    assert_eq!(identity::classify("k2skn_unknownunknownunknown", OWNER), Err(identity::Refusal::Unauthenticated));
    assert_eq!(identity::classify("not-a-thing", OWNER), Err(identity::Refusal::Unauthenticated));
    assert_eq!(identity::classify("", OWNER), Err(identity::Refusal::Unauthenticated));
}

// ── the mint handler ────────────────────────────────────────────────

#[test]
fn pass_gates_run_in_order_and_owner_pass_is_marked_owner_token() {
    let _home = TempHome::new();
    let r = ring("k7-gates");
    with_deps(&r, T0, false, |d| {
        let mut q = req(Some(OWNER), b"{}");
        q.ingress = "tunnel";
        let x = mint::handle_pass_with(&q, d);
        assert_eq!((x.response.status, code(&x).as_str()), ("403 Forbidden", "loopback_only"));
        let mut q = req(Some(OWNER), b"{}");
        q.browser = true;
        assert_eq!(code(&mint::handle_pass_with(&q, d)), "browser_not_allowed");
        let x = mint::handle_pass_with(&req(Some(OWNER), br#"{"x":1}"#), d);
        assert_eq!(x.response.status, "400 Bad Request");
        assert!(body(&x)["error"]["hint"].as_str().expect("hint").contains("unknown field x"));
        let x = mint::handle_pass_with(&req(None, b""), d);
        assert_eq!((x.response.status, code(&x).as_str()), ("401 Unauthorized", "unauthenticated"));

        let ok = mint::handle_pass_with(&req(Some(OWNER), b""), d);
        assert_eq!(ok.response.status, "200 OK", "{}", ok.response.body);
        let b = body(&ok);
        assert_eq!(b["sub"], "k2:owner");
        assert_eq!(b["provenance"], "owner-token");
        assert_eq!(b["personProof"], false);
        assert_eq!(b["sewRole"], "install-owner");
        assert_eq!(b["expiresInMs"], 60_000);
        assert!(b.get("caps").is_none());
        let jwks = r.ring.public_jwks(T0).expect("jwks");
        let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("verifies");
        assert_eq!((c.sub.as_str(), c.sid.as_str(), c.jti.as_str()), ("k2:owner", b["sid"].as_str().unwrap(), b["jti"].as_str().unwrap()));
        assert_eq!(c.exp - c.iat, 60);
        assert_eq!(c.app, None, "the owner's pass names no App");
        assert!(verify_with_jwks(b["pass"].as_str().unwrap(), &jwks, "sew:999", T0).is_err(), "wrong aud");
        assert!(verify_with_jwks(b["pass"].as_str().unwrap(), &jwks, AUD, T0 + 60 + 31).is_err(), "expired");
    });
    let audit = audit_text();
    assert!(audit.contains("\"chat-pass\"") && audit.contains("ok:"), "{audit}");
    assert!(audit.contains("loopback_only") && audit.contains("browser_not_allowed"), "{audit}");
    assert!(!audit.contains("eyJ"), "no pass in the audit");
    assert!(!audit.contains(OWNER), "no owner token in the audit");
}

#[test]
fn rate_limit_per_sid_and_per_daemon() {
    let l = Limiter::new(PER_SID, PER_DAEMON);
    for _ in 0..10 {
        l.check_and_record("own_a", T0).expect("under the sid limit");
    }
    let ms = l.check_and_record("own_a", T0 + 5).expect_err("11th in 60 s");
    assert_eq!(ms, 55_000);
    l.check_and_record("own_a", T0 + 60).expect("the window slid");
    let g = Limiter::new(PER_SID, PER_DAEMON);
    for i in 0..600 {
        g.check_and_record(&format!("sid{i}"), T0).expect("under the daemon limit");
    }
    assert!(g.check_and_record("fresh", T0).is_err(), "daemon bucket full");
    assert!(g.tracked_keys() <= super::ratelimit::MAX_KEYS);

    // Through the handler: 11th mint → 429 with retry_after_ms + Retry-After.
    let _home = TempHome::new();
    let r = ring("k7-rate");
    with_deps(&r, T0, false, |d| {
        for _ in 0..10 {
            assert_eq!(mint::handle_pass_with(&req(Some(OWNER), b""), d).response.status, "200 OK");
        }
        let x = mint::handle_pass_with(&req(Some(OWNER), b""), d);
        assert_eq!((x.response.status, code(&x).as_str()), ("429 Too Many Requests", "rate_limited"));
        assert_eq!(body(&x)["error"]["details"]["retry_after_ms"], 60_000);
        assert_eq!(x.retry_after_secs, Some(60));
    });
    assert!(audit_text().contains("rate_limited"));
}

/// Sew not ready (S32 Q2 / Sew 0.3.1 health): the gate's refusal.
struct NotReady(serde_json::Value);
impl SewStatus for NotReady {
    fn install_id(&self) -> Result<String, String> {
        Ok(INSTALL.into())
    }
    fn ready_gate(&self) -> Result<(), Value> {
        Err(self.0.clone())
    }
}

#[test]
fn a_sew_that_is_not_ready_refuses_the_mint_with_its_state() {
    let _home = TempHome::new();
    let r = ring("k7-ready");
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let stopping = NotReady(serde_json::json!({
        "state": "stopping", "since": null, "retryAfterMs": 15000,
        "hint": crate::sew::health::hint("stopping"),
    }));
    let d = Deps { now: T0, owner_connect_is_k2_owner: false, status: &stopping, sign: &sign, limiter: &limiter, codes: &codes, connect_gate: &ready_gate, keyed_gate: &not_keyed };
    let x = mint::handle_pass_with(&req(Some(OWNER), b""), &d);
    assert_eq!((x.response.status, code(&x).as_str()), ("503 Service Unavailable", "sew_unavailable"));
    let b = body(&x);
    assert_eq!(b["error"]["details"]["state"], "stopping", "{b}");
    assert_eq!(b["error"]["details"]["retryAfterMs"], 15000, "{b}");
    assert!(b["error"]["hint"].as_str().expect("hint").contains("won't wait"), "{b}");
    // Ready (the default gate): the same request mints.
    let live = FixedStatus(Ok(INSTALL.into()));
    let d = Deps { status: &live, ..d };
    let x = mint::handle_pass_with(&req(Some(OWNER), b""), &d);
    assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
}

#[test]
fn install_id_is_asked_every_mint_validated_and_missing_is_503() {
    let _home = TempHome::new();
    let dead = FixedStatus(Err("down".into()));
    assert_eq!(link::install_id_for_mint(&dead).unwrap_err(), "down");
    assert_eq!(link::install_id_for_mint(&FixedStatus(Ok("4242".into()))).expect("live"), "4242");
    // No cache: the next answer is what the next mint uses.
    assert_eq!(link::install_id_for_mint(&FixedStatus(Ok("777".into()))).expect("moved"), "777");
    assert!(link::install_id_for_mint(&dead).is_err(), "nothing stale to fall back to");
    for bad in ["0", "abc", "0123", "12345678901234567890", ""] {
        assert!(link::install_id_for_mint(&FixedStatus(Ok(bad.into()))).is_err(), "{bad} refused");
    }
    // The handler: no install id → 503 chat_unavailable.
    let r = ring("k7-503");
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let d = Deps { now: T0, owner_connect_is_k2_owner: false, status: &dead, sign: &sign, limiter: &limiter, codes: &codes, connect_gate: &ready_gate, keyed_gate: &not_keyed };
    let x = mint::handle_pass_with(&req(Some(OWNER), b""), &d);
    assert_eq!((x.response.status, code(&x).as_str()), ("503 Service Unavailable", "chat_unavailable"));
    // Keys unavailable → 503 too.
    let live = FixedStatus(Ok(INSTALL.into()));
    let broken = |_: &ChatPassClaims| -> Result<String, KeyError> { Err(KeyError::Corrupt("x".into())) };
    let d = Deps { sign: &broken, status: &live, ..d };
    assert_eq!(code(&mint::handle_pass_with(&req(Some(OWNER), b""), &d)), "chat_unavailable");
    // The client URL file stays 0600 under ~/.k2.
    link::set_client_url("http://127.0.0.1:38472").expect("client url");
    let p = link::path();
    assert_eq!(p, k2_core::paths::k2_home().join("sew-link.json"), "in the brand's home (~/.k2, brand k5's ~/.k5)");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).expect("link file").permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn sew_row_admits_only_a_linked_k2_identity_install() {
    use crate::sew::store::Row;
    let not = link::install_id_from_row(None).unwrap_err();
    assert!(not.contains("not installed"), "{not}");
    let mut row = Row::new("0.1.2", T0);
    let pending = link::install_id_from_row(Some(&row)).unwrap_err();
    assert!(pending.contains("no install id yet"), "{pending}");
    row.install_id = Some("52566463487148032".into());
    for st in ["installing", "running", "degraded", "stopped", "error", "upgrading"] {
        row.status = st.into();
        assert_eq!(link::install_id_from_row(Some(&row)).expect(st), "52566463487148032", "{st}");
    }
    for st in ["removed", "disabled"] {
        row.status = st.into();
        assert!(link::install_id_from_row(Some(&row)).is_err(), "{st} refused");
    }
    row.status = "running".into();
    row.install_id = Some("0123".into());
    assert!(link::install_id_from_row(Some(&row)).unwrap_err().contains("malformed"));
    row.install_id = Some("52566463487148032".into());
    row.enable_progress = Some(serde_json::json!({"provider": "standalone"}));
    assert!(link::install_id_from_row(Some(&row)).unwrap_err().contains("standalone"));
    row.enable_progress = Some(serde_json::json!({"provider": "k2"}));
    assert_eq!(link::install_id_from_row(Some(&row)).expect("k2"), "52566463487148032");
}

/// 0.46.1 box test: a daemon that was up before `hostchat enable` answered
/// every mint 503 "no install id: Sew is not configured on this box"
/// (restart or not), while `hostchat status` showed the install id. The
/// live mint source (`link::SewRow`) now reads the row status reads: the
/// mint works right after enable, with or without voice, through an
/// upgrade, and refuses again after uninstall and purge.
// Server-only: Sew chat hosting runs on Linux boxes (its staged --tarball is a `/` path); not on Windows.
#[cfg(unix)]
mod live_row {
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use super::*;
    use crate::sew::ops::fake::{FakeOps, INSTALL_ID};
    use crate::sew::secrets::MemSecrets;
    use crate::sew::supervisor::{self as sup, EnableRequest, Env, UpgradeRequest};
    use crate::sew::{store, voice};

    const TARBALL: &str = "/home/k2/sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz";
    const MEDIA: &str = "/home/k2/sew-media-0.0.2-x86_64-unknown-linux-gnu.tar.gz";

    fn fixture(name: &str) -> Vec<u8> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-root-proto/testdata/sew").join(name);
        std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    struct Box_ {
        ops: FakeOps,
        secrets: MemSecrets,
        latch: AtomicBool,
        token: Mutex<Option<String>>,
        _db: k2_core::db::TestDbGuard,
        _home: TempHome,
    }

    fn fresh_box() -> Box_ {
        let home = TempHome::new();
        let ops = FakeOps::new();
        ops.files.lock().unwrap().insert(TARBALL.into(), fixture("sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
        ops.files.lock().unwrap().insert(MEDIA.into(), fixture("sew-media-0.0.2-x86_64-unknown-linux-gnu.tar.gz"));
        Box_ {
            ops,
            secrets: MemSecrets::default(),
            latch: AtomicBool::new(false),
            token: Mutex::new(None),
            _db: k2_core::db::scoped_for_test(),
            _home: home,
        }
    }

    impl Box_ {
        fn env(&self) -> Env<'_> {
            Env { ops: &self.ops, secrets: &self.secrets, latch: &self.latch, token: &self.token }
        }
        /// What `POST /cli/sew/enable` runs: the chat machine, then voice
        /// when asked (`--voice`).
        fn enable(&self, with_voice: bool) {
            let env = self.env();
            let req = EnableRequest {
                tarball_path: Some(TARBALL.into()),
                voice: with_voice.then(voice::InstallRequest::default),
                ..Default::default()
            };
            let latch = match sup::enable_begin(&env, &req) {
                Ok(Ok(l)) => l,
                Ok(Err(v)) => panic!("answered without a machine: {v}"),
                Err(f) => panic!("{}: {}", f.code, f.hint),
            };
            sup::enable_machine(&env, &req).expect("enable");
            drop(latch);
            if with_voice {
                let vr = voice::InstallRequest { tarball_path: Some(MEDIA.into()), ..Default::default() };
                let l = voice::install_begin(&env, &vr).expect("voice begin");
                voice::install_machine(&env, &vr).expect("voice install");
                drop(l);
            }
            assert_eq!(store::load().expect("row").install_id.as_deref(), Some(INSTALL_ID));
        }
        /// One mint through the handler with the PRODUCTION source; a fresh
        /// limiter each time so only the install id decides.
        fn mint(&self, r: &Ring) -> mint::Reply {
            let limiter = Limiter::new(PER_SID, PER_DAEMON);
            let codes = handoff::Store::default();
            let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
            let d = Deps {
                now: T0,
                owner_connect_is_k2_owner: false,
                status: &link::SewRow,
                sign: &sign,
                limiter: &limiter,
                codes: &codes,
                connect_gate: &ready_gate,
                keyed_gate: &not_keyed,
            };
            mint::handle_pass_with(&req(Some(OWNER), b""), &d)
        }
        fn assert_refused(&self, r: &Ring, why: &str) {
            let x = self.mint(r);
            assert_eq!((x.response.status, code(&x).as_str()), ("503 Service Unavailable", "chat_unavailable"), "{why}");
        }
        fn assert_mints(&self, r: &Ring, why: &str) {
            let x = self.mint(r);
            assert_eq!(x.response.status, "200 OK", "{why}: {}", x.response.body);
            let pass = body(&x)["pass"].as_str().expect("pass").to_string();
            let jwks = r.ring.public_jwks(T0).expect("jwks");
            let aud = format!("sew:{INSTALL_ID}");
            let got = verify_with_jwks(&pass, &jwks, &aud, T0).unwrap_or_else(|e| panic!("{why}: aud {aud}: {e}"));
            assert_eq!(got.aud, aud, "{why}");
        }
    }

    fn enable_then_mint_then_purge(with_voice: bool) {
        let b = fresh_box();
        let r = ring(if with_voice { "k7-live-voice" } else { "k7-live-chat" });
        b.assert_refused(&r, "daemon up, Sew never enabled");
        b.enable(with_voice);
        // Same process, no restart, no extra setter: the mint follows the row.
        b.assert_mints(&r, "right after enable");
        let purged = sup::purge(&b.env(), "lumon", false).expect("purge");
        assert_eq!(purged["purged"], true);
        b.assert_refused(&r, "after purge");
        // Re-enable after a purge works again without a restart.
        b.ops.clear();
        b.enable(with_voice);
        b.assert_mints(&r, "re-enable after purge");
    }

    #[test]
    fn mint_follows_enable_and_purge_without_a_restart_chat_only() {
        enable_then_mint_then_purge(false);
    }

    #[test]
    fn mint_follows_enable_and_purge_without_a_restart_with_voice() {
        enable_then_mint_then_purge(true);
    }

    #[test]
    fn mint_survives_upgrade_and_refuses_after_disable_and_uninstall() {
        let b = fresh_box();
        let r = ring("k7-live-upgrade");
        b.enable(false);
        *b.ops.on_disk.lock().unwrap() = Some("0.0.1".into());
        store::update(1, |row| row.installed_version = Some("0.0.1".into())).expect("old release");
        b.ops.clear();
        let env = b.env();
        let ureq = UpgradeRequest { tarball_path: Some(TARBALL.into()), ..Default::default() };
        let (l, from) = sup::upgrade_begin(&env, &ureq).expect("upgrade begin").expect("not current");
        assert_eq!(sup::upgrade_machine(&env, &ureq, &from)["result"], "done");
        drop(l);
        b.assert_mints(&r, "after upgrade");
        sup::disable(&env).expect("disable");
        b.assert_refused(&r, "after disable");
        sup::uninstall(&env, false).expect("uninstall");
        b.assert_refused(&r, "after uninstall");
    }
}

// ── owner handoff ───────────────────────────────────────────────────

fn owner_caller() -> Result<VaultCaller, VaultError> {
    Ok(VaultCaller { actor: Actor::Owner, channel: Channel::Plain, session_id: None })
}

fn login_caller(role: Role) -> Result<VaultCaller, VaultError> {
    Ok(VaultCaller { actor: Actor::Login { username: "pat".into(), role }, channel: Channel::Login, session_id: None })
}

fn agent_caller() -> Result<VaultCaller, VaultError> {
    Ok(VaultCaller {
        actor: Actor::Agent(AgentActor { workspace_id: "ws1".into(), session_id: Some("s1".into()), shell: false, vault_manage: true }),
        channel: Channel::Plain,
        session_id: Some("s1".into()),
    })
}

#[test]
fn handoff_mint_needs_the_owner_tier_and_no_confirm() {
    let _home = TempHome::new();
    let limiter = Limiter::new(10, 10);
    let codes = handoff::Store::default();
    let ok = |_t: &str, _s: &str| -> Result<String, VaultError> { Ok("local-auth".into()) };
    // 0.47.0 (Rosson 12-05): no confirm; the owner's role decides. A take
    // that would refuse is never asked (bite: put the take back in `mint`
    // and the owner's calls below answer vault_confirm_required).
    let no = |_t: &str, _s: &str| -> Result<String, VaultError> { Err(VaultError::forbidden("vault_confirm_required", "confirm again")) };
    let tok = br#"{"confirmToken":"k2vc_x"}"#;
    macro_rules! call {
        ($ing:expr, $c:expr, $b:expr, $take:expr) => {
            mint::handle_owner_handoff_with($ing, $c, $b, T0, $take, &limiter, &codes)
        };
    }

    assert_eq!(code(&call!("tunnel", owner_caller(), tok, &ok)), "loopback_only");
    assert_eq!(code(&call!("loopback", agent_caller(), tok, &ok)), "owner_only", "agents never get install-owner");
    assert_eq!(code(&call!("loopback", login_caller(Role::Admin), tok, &ok)), "owner_only");
    assert_eq!(code(&call!("loopback", login_caller(Role::Member), tok, &ok)), "owner_only");
    assert_eq!(codes.outstanding(T0), 0, "nothing minted by a refusal");

    let r = call!("loopback", owner_caller(), b"{}", &no);
    assert_eq!(r.response.status, "200 OK", "{}", r.response.body);
    let c = body(&r)["code"].as_str().expect("code").to_string();
    assert!(handoff::is_code_shape(&c), "{c}");
    assert_eq!(body(&r)["expiresInMs"], 60_000);
    let r = call!("loopback", login_caller(Role::Owner), b"{}", &no);
    assert_eq!(r.response.status, "200 OK", "an Owner-role Connect login may open Sew as owner: {}", r.response.body);
    let audit = audit_text();
    assert!(audit.contains("chat-handoff") && audit.contains(&format!("minted:{}", handoff::audit_handle(&c))), "{audit}");
    assert!(!audit.contains(&c), "never the code");
}

#[test]
fn handoff_redeem_single_use_expiry_cap_and_bearer_exclusive() {
    let _home = TempHome::new();
    let r = ring("k7-handoff");
    let status = FixedStatus(Ok(INSTALL.into()));
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let d = Deps { now: T0, owner_connect_is_k2_owner: false, status: &status, sign: &sign, limiter: &limiter, codes: &codes, connect_gate: &ready_gate, keyed_gate: &not_keyed };

    let c = codes.mint(T0, "owner-token").expect("mint");
    let b = serde_json::json!({ "handoff": c }).to_string();
    let x = mint::handle_pass_with(&req(Some(OWNER), b.as_bytes()), &d);
    assert_eq!(x.response.status, "400 Bad Request");
    assert!(body(&x)["error"]["hint"].as_str().unwrap().contains("exclusive"));
    let x = mint::handle_pass_with(&req(None, b.as_bytes()), &d);
    assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
    let v = body(&x);
    assert_eq!(v["sub"], "k2:owner");
    assert_eq!(v["sid"], handoff::sid_for(&c));
    assert_eq!(v["provenance"], "owner-handoff");
    assert_eq!(v["personProof"], false);
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    verify_with_jwks(v["pass"].as_str().unwrap(), &jwks, AUD, T0).expect("verifies");
    // K2 records the owner session it opened (sid, minter, times; no code).
    let recorded = super::owner_sessions::list(T0).expect("owner sessions");
    assert_eq!(
        recorded,
        vec![super::owner_sessions::Entry {
            sid: handoff::sid_for(&c),
            minted_by: "owner-token".into(),
            minted_at: T0,
            redeemed_at: T0,
            end: None,
        }]
    );
    assert!(!std::fs::read_to_string(super::owner_sessions::path()).expect("record").contains(&c), "never the code");
    // Single use.
    let x = mint::handle_pass_with(&req(None, b.as_bytes()), &d);
    assert_eq!((x.response.status, code(&x).as_str()), ("401 Unauthorized", "handoff_invalid"));
    assert_eq!(super::owner_sessions::list(T0).expect("owner sessions").len(), 1, "a refused redeem records nothing");
    // Browser headers still refused for a handoff.
    let c2 = codes.mint(T0, "owner-token").expect("mint");
    let b2 = serde_json::json!({ "handoff": c2 }).to_string();
    let mut q = req(None, b2.as_bytes());
    q.browser = true;
    assert_eq!(code(&mint::handle_pass_with(&q, &d)), "browser_not_allowed");
    // 60 s expiry.
    assert_eq!(codes.redeem(&c2, T0 + 60), Err(RedeemError::Expired));
    let c3 = codes.mint(T0, "owner-token").expect("mint");
    assert_eq!(codes.redeem(&c3, T0 + 59).map(|_| ()), Ok(()));
    assert_eq!(codes.redeem(&c3, T0 + 59), Err(RedeemError::Used));
    assert_eq!(codes.redeem("k2sho_nope", T0), Err(RedeemError::Unknown));
    // At most 5 outstanding: the oldest goes.
    let s = handoff::Store::default();
    let first = s.mint(T0, "o").expect("mint");
    for i in 1..=5 {
        s.mint(T0 + i, "o").expect("mint");
    }
    assert_eq!(s.outstanding(T0 + 5), 5);
    assert_eq!(s.redeem(&first, T0 + 6), Err(RedeemError::Unknown), "oldest evicted");
    let audit = audit_text();
    assert!(audit.contains("handoff_invalid:used") && audit.contains("redeemed:"), "{audit}");
    assert!(!audit.contains(&c) && !audit.contains("eyJ"), "{audit}");
}

// ── K-M4: two Apps on one box (Hearth + Meet) ───────────────────────

const HEARTH_SVC: &str = "svc-hearth-1111";
const MEET_SVC: &str = "svc-meet-2222";

fn app_grant(principal_id: &str, svc: &str) {
    k2_core::skin::create_grant(&k2_core::skin::SkinGrantWrite {
        subject_kind: "principal".into(),
        subject_id: principal_id.into(),
        kind: "app".into(),
        target_id: svc.into(),
        role: None,
        scope: Some("[]".into()),
        created_by: None,
    })
    .expect("app grant");
}

/// A guest with a chat grant and App grants for `apps`; returns its id.
fn app_guest(name: &str, apps: &[&str]) -> String {
    let p = k2_core::skin::add_principal(name).expect("principal");
    k2_core::skin::set_principal_password(name, Some("s3cret-horse-battery")).expect("pw");
    k2_core::skin::insert_chat_grant_for_tests(&p.id).expect("chat grant");
    for a in apps {
        app_grant(&p.id, a);
    }
    p.id
}

/// K-M4: Meet signs its users in with K2 next to Hearth, through S28 on
/// each App's own link. Nothing assumes one Sew App per box: each App's
/// guest sessions mint on that App's link only, every pass names the
/// person and that App session (`sid`, `app`), the audience is the box's
/// one Sew install for both, and rate limits are per session.
#[test]
fn two_apps_on_one_box_each_mint_for_their_own_guests_k_m4() {
    let _home = TempHome::new();
    let r = ring("k-m4");
    let ada = app_guest("ada", &[HEARTH_SVC, MEET_SVC]);
    let bo = app_guest("bo", &[MEET_SVC]);
    let ada_h = k2_core::skin::create_app_session_token("ada", HEARTH_SVC).expect("ada → Hearth");
    let ada_m = k2_core::skin::create_app_session_token("ada", MEET_SVC).expect("ada → Meet");
    let bo_m = k2_core::skin::create_app_session_token("bo", MEET_SVC).expect("bo → Meet");
    assert_eq!(
        k2_core::skin::create_app_session_token("bo", HEARTH_SVC).expect_err("no Hearth grant"),
        k2_core::skin::HOST_LOGIN_DENIED,
        "an App login needs that App's own grant"
    );
    let meet_pass = k2_core::skin::link::mint_link_pass(MEET_SVC, "meet", "gw:38602", &["thread:read".into()], &["ws-meet".into()])
        .expect("Meet's link pass");
    let hearth = mint::OnLink { app_id: "hearth", service_id: HEARTH_SVC, link_id: "gw:38601" };
    let meet = mint::OnLink { app_id: "meet", service_id: MEET_SVC, link_id: "gw:38602" };
    let jwks = r.ring.public_jwks(T0).expect("jwks");

    with_deps(&r, T0, false, |d| {
        let call = |bearer: &str, body: &[u8], link: Option<mint::OnLink<'_>>| {
            let mut q = req(Some(bearer), body);
            if link.is_some() {
                q.ingress = "app-link";
            }
            q.link = link;
            mint::handle_pass_with(&q, d)
        };
        let minted = |x: &mint::Reply, sid: &str, app: &str, sub: &str| {
            assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
            let b = body(x);
            assert_eq!((b["sub"].as_str(), b["sid"].as_str(), b["app"].as_str()), (Some(sub), Some(sid), Some(app)));
            assert_eq!(b["provenance"], "app-session");
            let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("one Sew install: one audience");
            assert_eq!((c.sub.as_str(), c.sid.as_str()), (sub, sid));
            // Spec v1.3: the JWS names the App, the same string as `app`.
            assert_eq!(c.app.as_deref(), Some(app), "the pass's app claim");
        };
        let ada_sub = format!("k2:principal:{ada}");
        let bo_sub = format!("k2:principal:{bo}");
        let sid = |id: &str| format!("skn_{id}");

        // Each App's guests mint on that App's link.
        minted(&call(&ada_h.raw, b"{}", Some(hearth)), &sid(&ada_h.meta.id), HEARTH_SVC, &ada_sub);
        minted(&call(&ada_m.raw, b"{}", Some(meet)), &sid(&ada_m.meta.id), MEET_SVC, &ada_sub);
        minted(&call(&bo_m.raw, b"{}", Some(meet)), &sid(&bo_m.meta.id), MEET_SVC, &bo_sub);
        assert_ne!(ada_h.meta.id, ada_m.meta.id, "one person, one session per App");

        // Another App's session, the owner token, the App's own link pass
        // and a handoff code are refused on a link.
        assert_eq!(code(&call(&ada_h.raw, b"{}", Some(meet))), "pass_wrong_link", "a Hearth session on Meet's link");
        assert_eq!(code(&call(&bo_m.raw, b"{}", Some(hearth))), "pass_wrong_link", "a Meet session on Hearth's link");
        assert_eq!(code(&call(OWNER, b"{}", Some(meet))), "pass_wrong_link", "the owner token names no App guest");
        let x = call(&meet_pass.raw, b"{}", Some(meet));
        assert_eq!((x.response.status, code(&x).as_str()), ("403 Forbidden", "credential_not_allowed"), "the App's own pass names no person");
        let mut q = req(None, br#"{"handoff":"k2sho_x"}"#);
        q.link = Some(meet);
        assert_eq!(mint::handle_pass_with(&q, d).response.status, "400 Bad Request");

        // Off a link (a legacy --cmd BFF on loopback) both sessions mint.
        minted(&call(&ada_m.raw, b"{}", None), &sid(&ada_m.meta.id), MEET_SVC, &ada_sub);

        // Limits are per session: Hearth's session runs out, Meet's doesn't.
        let mut limited = false;
        for _ in 0..super::ratelimit::PER_SID {
            let x = call(&ada_h.raw, b"{}", Some(hearth));
            if x.response.status.starts_with("429") {
                limited = true;
                break;
            }
            assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
        }
        assert!(limited, "Hearth's session hit its own limit");
        minted(&call(&ada_m.raw, b"{}", Some(meet)), &sid(&ada_m.meta.id), MEET_SVC, &ada_sub);
    });

    // The pure rule.
    let i = identity::PassIdentity {
        sub: "k2:principal:x".into(),
        sid: "skn_x".into(),
        actor: "principal:x".into(),
        provenance: Provenance::AppSession,
        sew_role: SewRole::Member,
        caps: Vec::new(),
        app: Some(MEET_SVC.into()),
    };
    assert!(mint::link_admits(&i, meet));
    assert!(!mint::link_admits(&i, hearth));
    let host = identity::PassIdentity { app: Some(k2_core::skin::HOST_APP_ID.into()), ..i.clone() };
    assert!(!mint::link_admits(&host, meet), "a box login is no App's guest");
    let connect = identity::PassIdentity { provenance: Provenance::ConnectLogin, app: None, ..i };
    assert!(!mint::link_admits(&connect, meet));
}

/// Sew for Apps A1: an App role's chat caps (on any of its room lines)
/// ride the person's pass as its `caps` ceiling, with `chat:read` added.
/// Sew 0.5.0: no App pass mints without a `caps` claim (no claim = no
/// ceiling): a role without chat caps gets `["chat:read"]`, so a role
/// without `voice:video` mints a pass whose caps lack it.
#[test]
fn app_role_chat_caps_ride_the_pass_a1() {
    let _home = TempHome::new();
    let r = ring("a1-role");
    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert("room-a".into(), vec!["thread:read".into(), "chat:post".into()]);
    policy.insert("room-b".into(), vec!["voice:join".into(), "voice:video".into()]);
    k2_core::skin::create_role("crew", &policy).expect("role with chat caps");
    let cy = k2_core::skin::add_principal("cy").expect("principal");
    k2_core::skin::insert_chat_grant_for_tests(&cy.id).expect("chat grant");
    k2_core::skin::create_grant(&k2_core::skin::SkinGrantWrite {
        subject_kind: "principal".into(),
        subject_id: cy.id.clone(),
        kind: "app".into(),
        target_id: HEARTH_SVC.into(),
        role: Some("crew".into()),
        scope: None,
        created_by: None,
    })
    .expect("app grant with the role");
    let cy_h = k2_core::skin::create_app_session_token("cy", HEARTH_SVC).expect("cy → Hearth");
    let plain = app_guest("dee", &[HEARTH_SVC]);
    let dee_h = k2_core::skin::create_app_session_token("dee", HEARTH_SVC).expect("dee → Hearth");
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    with_deps(&r, T0, false, |d| {
        let x = mint::handle_pass_with(&req(Some(&cy_h.raw), b"{}"), d);
        assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
        let b = body(&x);
        let want = json!(["chat:read", "chat:post", "voice:join", "voice:video"]);
        assert_eq!(b["caps"], want, "the role's chat caps, chat:read first: {b}");
        let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("verifies");
        assert_eq!(serde_json::to_value(&c.caps).unwrap(), want, "the JWS carries the same ceiling");
        assert_eq!(c.app.as_deref(), Some(HEARTH_SVC));
        // No chat cap on the role, no manifest: the floor, never no claim.
        let x = mint::handle_pass_with(&req(Some(&dee_h.raw), b"{}"), d);
        assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
        let b = body(&x);
        assert_eq!(b["caps"], json!(["chat:read"]), "an App pass always carries caps: {b}");
        let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("verifies");
        assert_eq!((c.caps.as_deref(), c.app.as_deref()), (Some(&["chat:read".to_string()][..]), Some(HEARTH_SVC)));
        assert!(!c.caps.unwrap().iter().any(|x| x == "voice:video" || x == "voice:join"), "no voice: a real ceiling");
    });
    assert!(!plain.is_empty());
}

/// Sew 0.9.0 (K-b, PRD §8 "mint"): a role holding `voice:record` mints a
/// pass without it while Sew lacks `voice_record_cap` (Sew 0.8.x refuses a
/// pass with an unknown cap), and with it once Sew reports the flag. The
/// rest of the ceiling is the same either way.
#[test]
fn voice_record_rides_a_pass_only_to_a_sew_with_voice_record_cap() {
    struct Flagged(bool);
    impl SewStatus for Flagged {
        fn install_id(&self) -> Result<String, String> {
            Ok(INSTALL.into())
        }
        fn voice_record_cap(&self) -> bool {
            self.0
        }
    }
    let _home = TempHome::new();
    k2_core::recording::set_for_tests(true, false);
    let r = ring("k-b-record");
    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert("room-a".into(), vec!["thread:read".into(), "voice:join".into(), "voice:record".into()]);
    k2_core::skin::create_role("hosts", &policy).expect("a role with voice:record (the pin's const on)");
    let ho = k2_core::skin::add_principal("ho").expect("principal");
    k2_core::skin::insert_chat_grant_for_tests(&ho.id).expect("chat grant");
    k2_core::skin::create_grant(&k2_core::skin::SkinGrantWrite {
        subject_kind: "principal".into(),
        subject_id: ho.id.clone(),
        kind: "app".into(),
        target_id: HEARTH_SVC.into(),
        role: Some("hosts".into()),
        scope: None,
        created_by: None,
    })
    .expect("app grant with the role");
    let tok = k2_core::skin::create_app_session_token("ho", HEARTH_SVC).expect("ho → Hearth");
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    for (flag, want) in [(false, json!(["chat:read", "voice:join"])), (true, json!(["chat:read", "voice:join", "voice:record"]))] {
        let status = Flagged(flag);
        let d = Deps { now: T0, owner_connect_is_k2_owner: false, status: &status, sign: &sign, limiter: &limiter, codes: &codes, connect_gate: &ready_gate, keyed_gate: &not_keyed };
        let x = mint::handle_pass_with(&req(Some(&tok.raw), b"{}"), &d);
        assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
        let b = body(&x);
        assert_eq!(b["caps"], want, "voice_record_cap={flag}: {b}");
        let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("verifies");
        assert_eq!(serde_json::to_value(&c.caps).unwrap(), want, "the JWS carries the same ceiling");
    }
    assert_eq!(super::record_cap_gate(vec!["voice:join".into(), "voice:record".into()], false), vec!["voice:join".to_string()]);
    k2_core::recording::set_for_tests(false, false);
}

/// Sew 0.5.0: an App role without `voice:video` mints a pass whose caps
/// lack it, and no App pass can be built or signed without a caps claim.
#[test]
fn app_passes_always_carry_caps_and_video_is_a_ceiling() {
    let r = ring("sew050-caps");
    let svc = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let base = || ChatPassClaims::new(INSTALL, "k2:principal:p", "skn_1", T0).unwrap();
    // The floor for an App pass, untouched for a non-App one.
    assert_eq!(super::app_pass_caps(vec![], Some(svc)), vec!["chat:read".to_string()]);
    assert_eq!(super::app_pass_caps(vec![], None), Vec::<String>::new(), "old non-App passes keep no claim");
    let voice = vec!["voice:join".to_string()];
    assert_eq!(super::app_pass_caps(voice.clone(), Some(svc)), voice);
    // A voice role without video: its pass names voice:join, never voice:video.
    let c = base().with_caps(super::app_pass_caps(voice, Some(svc))).unwrap().with_app(Some(svc)).unwrap();
    assert_eq!(c.caps.as_deref(), Some(&["chat:read".to_string(), "voice:join".to_string()][..]));
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    let got = verify_with_jwks(&r.ring.sign(&c, T0).expect("sign"), &jwks, AUD, T0).expect("verifies");
    assert!(!got.caps.expect("caps").iter().any(|x| x == "voice:video"));
    // No caps claim on an App pass: refused when built, and never signed.
    let e = base().with_app(Some(svc)).expect_err("an App pass without caps");
    assert!(e.contains("always carries caps"), "{e}");
    let mut bad = base();
    bad.app = Some(svc.to_string());
    assert!(r.ring.sign(&bad, T0).is_err(), "signing re-validates");
    // A non-App pass may still omit caps.
    assert!(base().with_app(None).is_ok());
}

/// Spec v1.3's `app` claim: App sessions only, in Sew's grammar; K2's
/// service ids (lowercase UUIDs) always fit.
#[test]
fn app_claim_is_for_app_sessions_only_and_fits_sews_grammar() {
    let app_session = identity::PassIdentity {
        sub: "k2:principal:x".into(),
        sid: "skn_x".into(),
        actor: "principal:x".into(),
        provenance: Provenance::AppSession,
        sew_role: SewRole::Member,
        caps: Vec::new(),
        app: Some(MEET_SVC.into()),
    };
    assert_eq!(mint::app_claim(&app_session).as_deref(), Some(MEET_SVC));
    let uuid = uuid::Uuid::new_v4().to_string();
    let i = identity::PassIdentity { app: Some(uuid.clone()), ..app_session.clone() };
    assert_eq!(mint::app_claim(&i), Some(uuid.clone()), "a real service id fits");
    assert!(super::app_claim_ok(&uuid) && uuid.len() <= super::MAX_APP_CLAIM);
    let host = identity::PassIdentity { app: Some(k2_core::skin::HOST_APP_ID.into()), ..app_session.clone() };
    assert_eq!(mint::app_claim(&host), None, "a box login is no App");
    let odd = identity::PassIdentity { app: Some("Svc With Spaces".into()), ..app_session.clone() };
    assert_eq!(mint::app_claim(&odd), None, "outside Sew's grammar: no claim …");
    assert!(mint::app_claim_refused(&odd), "… so the mint refuses it (decision 13: an App session always carries app)");
    assert!(!mint::app_claim_refused(&app_session) && !mint::app_claim_refused(&host));
    for p in [Provenance::OwnerToken, Provenance::ConnectLogin, Provenance::OwnerHandoff] {
        let i = identity::PassIdentity { provenance: p, ..app_session.clone() };
        assert_eq!(mint::app_claim(&i), None, "{p:?}");
    }
    // Sew 0.5.0's grammar: 1–64 of [a-z0-9][a-z0-9._-]* (else 401 bad_app).
    assert!(!super::app_claim_ok("") && !super::app_claim_ok(&"a".repeat(65)) && super::app_claim_ok(&"a".repeat(64)));
    for bad in ["a:b", "_ab", ".ab", "-ab", "Ab"] {
        assert!(!super::app_claim_ok(bad), "{bad}");
    }
    assert!(super::app_claim_ok("0a._-z"));
    // Signed and verified, and refused by validate when malformed.
    let r = ring("k7-app");
    let c = ChatPassClaims::new(INSTALL, "k2:principal:p", "skn_1", T0)
        .unwrap()
        .with_caps(super::app_pass_caps(vec![], Some(&uuid)))
        .unwrap()
        .with_app(Some(&uuid))
        .unwrap();
    let got = verify_with_jwks(&r.ring.sign(&c, T0).unwrap(), &r.ring.public_jwks(T0).unwrap(), AUD, T0).unwrap();
    assert_eq!(got.app.as_deref(), Some(uuid.as_str()));
    assert!(ChatPassClaims::new(INSTALL, "k2:principal:p", "skn_1", T0).unwrap().with_app(Some("UPPER")).is_err());
    let none = serde_json::to_value(ChatPassClaims::new(INSTALL, "k2:owner", "own_1", T0).unwrap()).unwrap();
    assert!(none.get("app").is_none(), "absent, never null: {none}");
}

#[test]
fn browser_header_detection() {
    let head = "POST /cli/sew/pass HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer y\r\n\r\n";
    assert!(!mint::has_browser_headers(head));
    assert!(mint::has_browser_headers("POST / HTTP/1.1\r\norigin: https://x\r\n\r\n"));
    // A browser's fetch (Chrome/Firefox/Safari shape).
    assert!(mint::has_browser_headers(
        "POST / HTTP/1.1\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Mode: cors\r\nSec-Fetch-Dest: empty\r\n\r\n"
    ));
    for one in ["Sec-Fetch-Site: cross-site", "sec-fetch-dest: document", "Sec-Fetch-User: ?1", "Sec-Fetch-Mode: navigate", "Sec-Fetch-Mode: no-cors"] {
        assert!(mint::has_browser_headers(&format!("POST / HTTP/1.1\r\n{one}\r\n\r\n")), "{one}");
    }
    // Node's fetch (undici) on a BFF: exactly this, and it is a server.
    let node = "POST /cli/sew/pass HTTP/1.1\r\nhost: 127.0.0.1:8730\r\nconnection: keep-alive\r\ncontent-type: application/json\r\naccept: */*\r\naccept-language: *\r\nsec-fetch-mode: cors\r\nuser-agent: node\r\naccept-encoding: gzip, deflate\r\ncontent-length: 2\r\n\r\n";
    assert!(!mint::has_browser_headers(node), "@k2/server's fetch is not a browser");
    // Only the head counts, never the body.
    assert!(!mint::has_browser_headers("POST / HTTP/1.1\r\nHost: x\r\n\r\nOrigin: https://x\r\n"));
}

/// The owner's linked Connect login: `k2:owner` with its own `cu_` sid,
/// provenance connect-login, no caps widening, no App.
#[test]
fn owner_linked_identity_names_k2_owner_with_the_connect_sid() {
    let tok = "k2cu_owner_linked_session_token_for_tests";
    let i = identity::owner_linked_identity("zoe", tok);
    assert_eq!(i.sub, identity::OWNER_SUB);
    assert_eq!(i.sid, k2_core::connect_users::session_sid(tok));
    assert!(i.sid.starts_with("cu_"), "{}", i.sid);
    assert_eq!(i.actor, "user:zoe");
    assert_eq!(i.provenance, Provenance::ConnectLogin);
    assert_eq!(i.sew_role, SewRole::InstallOwner);
    assert!(i.caps.is_empty());
    assert_eq!(i.app, None);
}

// ── SW2: a Connect login mints only once its member is delivered ─────

/// Sew never invents members (a pass whose `sub` has no member gets 403
/// `not_provisioned`), so a Connect login's mint asks the member gate
/// first: queued → 503 `chat_member_pending` + `Retry-After`, never a
/// pass; blocked → 503; grant off → 403 `no_chat_grant`; Sew off → 503.
/// Retries do not spend the BFF's mint budget. The owner token never
/// reaches the gate.
#[test]
fn connect_login_mints_only_after_its_member_is_delivered() {
    let _home = TempHome::new();
    let r = ring("k7-connect-gate");
    k2_core::connect_users::add_user("mia", "password-for-tests-1").expect("add login");
    let tok = k2_core::connect_users::create_session("mia");
    let uuid = k2_core::connect_users::user_uuid("mia").expect("uuid").expect("exists");
    let status = FixedStatus(Ok(INSTALL.into()));
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let seen = std::sync::Mutex::new(Vec::<(String, String)>::new());
    let state = std::sync::Mutex::new(ConnectChatGate::Pending);
    let gate = |id: &str, login: &str| -> Result<ConnectChatGate, String> {
        seen.lock().unwrap().push((id.to_string(), login.to_string()));
        Ok(state.lock().unwrap().clone())
    };
    let d = Deps {
        now: T0,
        owner_connect_is_k2_owner: false,
        status: &status,
        sign: &sign,
        limiter: &limiter,
        codes: &codes,
        connect_gate: &gate,
        keyed_gate: &not_keyed,
    };
    let mint = || mint::handle_pass_with(&req(Some(&tok), b"{}"), &d);

    // Queued: more retries than the per-sid budget, none of them a pass.
    for _ in 0..PER_SID + 2 {
        let x = mint();
        assert_eq!((x.response.status, code(&x).as_str()), ("503 Service Unavailable", "chat_member_pending"));
        assert_eq!(x.retry_after_secs, Some(mint::MEMBER_PENDING_RETRY_SECS));
        assert_eq!(body(&x)["error"]["details"]["retry_after_ms"], 2000);
        assert!(!x.response.body.contains("\"pass\""), "{}", x.response.body);
    }
    assert_eq!(seen.lock().unwrap()[0], (uuid.clone(), "mia".to_string()), "gate gets the id and the login");

    *state.lock().unwrap() = ConnectChatGate::Blocked("username 'mia-1a2b' is taken in chat".into());
    let x = mint();
    assert_eq!((x.response.status, code(&x).as_str()), ("503 Service Unavailable", "chat_member_blocked"));
    assert!(x.response.body.contains("is taken in chat"), "{}", x.response.body);
    *state.lock().unwrap() = ConnectChatGate::Disabled;
    let x = mint();
    assert_eq!((x.response.status, code(&x).as_str()), ("403 Forbidden", "no_chat_grant"));
    *state.lock().unwrap() = ConnectChatGate::Off;
    assert_eq!(code(&mint()), "chat_unavailable");

    // Delivered: the pass names the login's own member. The pending
    // retries above spent nothing of the per-sid budget.
    *state.lock().unwrap() = ConnectChatGate::Ready;
    let x = mint();
    assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
    assert_eq!(body(&x)["sub"], format!("k2:connect:{uuid}"));

    // The owner token never asks the Connect gate.
    let before = seen.lock().unwrap().len();
    let x = mint::handle_pass_with(&req(Some(OWNER), b"{}"), &d);
    assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
    assert_eq!(seen.lock().unwrap().len(), before);
    let audit = audit_text();
    assert!(audit.contains("chat_member_pending") && audit.contains("chat_member_blocked"), "{audit}");
}

/// AG-5: an App login the owner marked as an agent's (`k2 app user
/// agent`) is an agent, never a person: no person pass, chat grant or not
/// (403 `agent_subject`), whether or not a tie came with the mark. A plain
/// App user with the same grants still mints.
#[test]
fn an_agent_marked_app_login_gets_no_person_pass_ag5() {
    let _home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let r = ring("ag5");
    let ws = "11111111-2222-4333-8444-555555555555";
    // The agent's own App (its workspace's): a tied login's session stays
    // live only inside its workspace's Apps.
    let ops_app = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'ops', '/tmp/k2-ag5-ops', 'ops-ag5')", rusqlite::params![ws])
            .expect("workspace");
        k2_core::published_services::insert(&conn, ws, "ops-board", "node s.js", "/tmp", 4610, "local", "running", "cmd", "").expect("App").id
    };
    let ana = app_guest("ana", &[HEARTH_SVC]);
    let bot = app_guest("bot", &[ops_app.as_str()]);
    let raw = app_guest("raw", &[HEARTH_SVC]);
    // Signed in before the mark (live sessions keep working after it).
    let ana_s = k2_core::skin::create_app_session_token("ana", HEARTH_SVC).expect("ana → Hearth");
    let bot_s = k2_core::skin::create_app_session_token("bot", &ops_app).expect("bot → its own App");
    let raw_s = k2_core::skin::create_app_session_token("raw", HEARTH_SVC).expect("raw → Hearth");
    // The owner's mark (`k2 app user agent bot ops-ag5`): it ties the login too.
    k2_core::skin::set_principal_agent("bot", Some("ops-ag5")).expect("mark");
    // A mark with no tie beside it (a row the tie never covered).
    rusqlite::Connection::open(k2_core::paths::k2_home().join("skin.db"))
        .expect("skin.db")
        .execute("UPDATE principals SET agent_workspace = ?1 WHERE id = ?2", rusqlite::params![ws, raw])
        .expect("raw mark");
    assert!(k2_core::skin::ties::get(&raw).expect("tie read").is_none(), "this one has the mark only");
    for id in [&bot, &raw] {
        assert!(k2_core::skin::principal_has_chat_grant(id).expect("grant"), "it holds a chat grant");
        assert_eq!(k2_core::skin::principal_agent_workspace(id).expect("mark").as_deref(), Some(ws));
    }

    for (s, who) in [(&bot_s.raw, "bot"), (&raw_s.raw, "raw")] {
        assert!(k2_core::skin::resolve_skin_token(s).is_some(), "{who}: the session is still live after the mark");
    }
    with_deps(&r, T0, false, |d| {
        for (s, who) in [(&bot_s.raw, "bot"), (&raw_s.raw, "raw")] {
            let x = mint::handle_pass_with(&req(Some(s), b"{}"), d);
            assert_eq!((x.response.status, code(&x).as_str()), ("403 Forbidden", "agent_subject"), "{who}: {}", x.response.body);
            assert!(!x.response.body.contains("\"pass\""), "{who}: {}", x.response.body);
        }
        // A person with the same grants still gets their pass.
        let x = mint::handle_pass_with(&req(Some(&ana_s.raw), b"{}"), d);
        assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
        assert_eq!(body(&x)["sub"], format!("k2:principal:{ana}"));
    });
    assert!(audit_text().contains("agent_subject"), "the refusal is audited");
}

/// App-governed Spaces S0 (security). App users named like the owner's
/// linked login and like an Admin's login are separate accounts: on the
/// App's link each mints as its own `k2:principal:<id>`, a plain member
/// (`sewRole: member`, never `k2:owner`, never install powers), scoped to
/// the App. The box users themselves (the owner token, the owner's Connect
/// login, an Admin's Connect login) never mint on an App's link.
#[test]
fn s0_box_logins_never_mint_through_an_app_and_a_same_name_app_user_is_itself() {
    use k2_core::connect_users::{self as cu, Role as CRole};
    let _home = TempHome::new();
    let r = ring("s0-box-logins");
    cu::add_user("zoe", "pw-owner-long-1").expect("owner login");
    cu::set_role("zoe", CRole::Owner).expect("owner role");
    k2_core::app_settings::update(json!({ "ownerAccounts": ["zoe"] })).expect("link the owner");
    cu::add_user("ada", "pw-admin-long-1").expect("admin login");
    cu::set_role("ada", CRole::Admin).expect("admin role");
    let owner_login = cu::create_session("zoe");
    let admin_login = cu::create_session("ada");
    // App users with the same names (their own principals and passwords).
    let z = app_guest("zoe", &[MEET_SVC]);
    let a = app_guest("ada", &[MEET_SVC]);
    let z_s = k2_core::skin::create_app_session_token("zoe", MEET_SVC).expect("App user zoe signs in");
    let a_s = k2_core::skin::create_app_session_token("ada", MEET_SVC).expect("App user ada signs in");
    let meet = mint::OnLink { app_id: "meet", service_id: MEET_SVC, link_id: "gw:38602" };
    let jwks = r.ring.public_jwks(T0).expect("jwks");

    with_deps(&r, T0, false, |d| {
        let on_link = |bearer: &str| {
            let mut q = req(Some(bearer), b"{}");
            q.ingress = "app-link";
            q.link = Some(meet);
            mint::handle_pass_with(&q, d)
        };
        // The box users: refused on the App's link, every one.
        for (bearer, who) in [(OWNER, "the owner token"), (owner_login.as_str(), "the owner's Connect login"), (admin_login.as_str(), "an Admin's Connect login")] {
            let x = on_link(bearer);
            assert_eq!((x.response.status, code(&x).as_str()), ("403 Forbidden", "pass_wrong_link"), "{who}");
            assert!(!x.response.body.contains("\"pass\""), "{who}: {}", x.response.body);
        }
        // The App users: their own principals, plain members, App-scoped.
        for (s, id, name) in [(&z_s, &z, "zoe"), (&a_s, &a, "ada")] {
            let x = on_link(&s.raw);
            assert_eq!(x.response.status, "200 OK", "{name}: {}", x.response.body);
            let b = body(&x);
            let sub = format!("k2:principal:{id}");
            assert_eq!(b["sub"].as_str(), Some(sub.as_str()), "{name}");
            assert_eq!(b["sewRole"], "member", "{name}: no install powers through an App");
            assert_eq!(b["app"].as_str(), Some(MEET_SVC), "{name}");
            let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("verifies");
            assert_eq!(c.sub, sub, "{name}");
            assert_ne!(c.sub, identity::OWNER_SUB, "{name} is never the owner");
            assert!(!c.sub.starts_with("k2:connect:"), "{name} is never a Connect member");
            assert_eq!(c.app.as_deref(), Some(MEET_SVC));
        }
    });
    // The same names off a link stay the box users (unchanged; no `app`).
    let owner_ident = identity::classify(&owner_login, OWNER).expect("owner login classifies");
    assert_eq!((owner_ident.sub.as_str(), owner_ident.app.as_deref()), (identity::OWNER_SUB, None));
    let admin_ident = identity::classify(&admin_login, OWNER).expect("admin login classifies");
    assert!(admin_ident.sub.starts_with("k2:connect:") && admin_ident.app.is_none(), "{admin_ident:?}");
    let z_ident = identity::classify(&z_s.raw, OWNER).expect("App user classifies");
    assert_eq!(z_ident.sew_role, SewRole::Member);
    assert_eq!(z_ident.provenance, Provenance::AppSession);
}

// ── App-governed Spaces S2: a keyed App's people ─────────────────────

const KEYED_SVC: &str = "svc-keyed-3333";

fn key_on(svc: &str, caps: &[&str], max: u32) {
    let w = k2_core::skin::app_chat_key::Want {
        caps: caps.iter().map(|c| c.to_string()).collect(),
        max_level: k2_core::skin::app_chat_key::Level::Moderator,
        uploads: true,
        max_members: max,
    };
    k2_core::skin::app_chat_key::set(svc, &w, "owner").expect("chat key on");
}

/// A K2 App user of `svc` only (no box login) with NO chat grant of their
/// own; returns its id. (`add_principal` alone would give a box login.)
fn keyed_guest(name: &str, svc: &str) -> String {
    let p = k2_core::skin::add_principal_for_app(name, None, svc, None, "test").expect("principal");
    k2_core::skin::set_principal_password(name, Some("s3cret-horse-battery")).expect("pw");
    p.id
}

/// S2 (§3.4, §5.3, §5.5): a keyed App's person needs no chat grant; the
/// mint asks the keyed gate (before the rate limit) and answers "retry
/// shortly" until Sew confirmed the member; the pass names the person
/// (`k2:principal:<id>`, never a box identity) with the `app` claim and the
/// key's caps (chat:read always in), never the role's.
#[test]
fn a_keyed_apps_person_mints_through_the_gate_with_the_keys_caps() {
    let _home = TempHome::new();
    let r = ring("s2-keyed");
    let kim = keyed_guest("kim", KEYED_SVC);
    let kim_s = k2_core::skin::create_app_session_token("kim", KEYED_SVC).expect("kim → keyed App");
    let status = FixedStatus(Ok(INSTALL.into()));
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let seen = std::sync::Mutex::new(Vec::<(String, String, String)>::new());
    let state = std::sync::Mutex::new(KeyedChatGate::Pending);
    let gate = |pid: &str, svc: &str, user: &str| -> Result<KeyedChatGate, String> {
        seen.lock().unwrap().push((pid.to_string(), svc.to_string(), user.to_string()));
        Ok(state.lock().unwrap().clone())
    };
    let d = Deps {
        now: T0,
        owner_connect_is_k2_owner: false,
        status: &status,
        sign: &sign,
        limiter: &limiter,
        codes: &codes,
        connect_gate: &ready_gate,
        keyed_gate: &gate,
    };
    let mint = || mint::handle_pass_with(&req(Some(&kim_s.raw), b"{}"), &d);

    // No key: today's rule, no chat grant → refused, the gate never asked
    // about a grant it could write.
    assert_eq!(code(&mint()), "no_chat_grant");
    assert!(seen.lock().unwrap().is_empty(), "classify refused before the gate");

    key_on(KEYED_SVC, &["chat:post", "voice:join"], 50);
    for _ in 0..PER_SID + 2 {
        let x = mint();
        assert_eq!((x.response.status, code(&x).as_str()), ("503 Service Unavailable", "chat_member_pending"));
        assert_eq!(x.retry_after_secs, Some(mint::MEMBER_PENDING_RETRY_SECS));
        assert!(!x.response.body.contains("\"pass\""), "{}", x.response.body);
    }
    assert_eq!(seen.lock().unwrap()[0], (kim.clone(), KEYED_SVC.to_string(), "kim".to_string()));
    for (g, st, c) in [
        (KeyedChatGate::Blocked("stuck".into()), "503 Service Unavailable", "chat_member_blocked"),
        (KeyedChatGate::Disabled, "403 Forbidden", "no_chat_grant"),
        (KeyedChatGate::NoGrant, "403 Forbidden", "no_chat_grant"),
        (KeyedChatGate::Limit(50), "403 Forbidden", "chat_limit"),
        (KeyedChatGate::Off, "503 Service Unavailable", "chat_unavailable"),
    ] {
        *state.lock().unwrap() = g.clone();
        let x = mint();
        assert_eq!((x.response.status, code(&x).as_str()), (st, c), "{g:?}: {}", x.response.body);
    }
    *state.lock().unwrap() = KeyedChatGate::Limit(50);
    assert_eq!(body(&mint())["error"]["details"]["maxMembers"], 50);

    // Confirmed: the pass, with the key's caps and chat:read.
    *state.lock().unwrap() = KeyedChatGate::Ready;
    let x = mint();
    assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
    let b = body(&x);
    assert_eq!(b["sub"], format!("k2:principal:{kim}"));
    assert_eq!((b["app"].as_str(), b["provenance"].as_str(), b["sewRole"].as_str()), (Some(KEYED_SVC), Some("app-session"), Some("member")));
    assert_eq!(b["caps"], json!(["chat:read", "chat:post", "voice:join"]));
    let jwks = r.ring.public_jwks(T0).expect("jwks");
    let c = verify_with_jwks(b["pass"].as_str().expect("pass"), &jwks, AUD, T0).expect("verifies");
    assert_eq!((c.app.as_deref(), c.sub.as_str()), (Some(KEYED_SVC), format!("k2:principal:{kim}").as_str()));

    // Revoked: the person is back to today's rule (no grant of their own).
    k2_core::skin::app_chat_key::revoke(KEYED_SVC, "owner").expect("revoke");
    let n = seen.lock().unwrap().len();
    assert_eq!(code(&mint()), "no_chat_grant");
    assert_eq!(seen.lock().unwrap().len(), n, "a keyless App's person without chat never reaches the gate");
}

/// S2 security: the key never gives a person pass to a login marked as an
/// agent's, nor to a principal who also holds the box login, nor through a
/// grant a revoked key made; on the App's link no box credential (owner
/// token, a Connect login) ever gets a pass.
#[test]
fn the_key_never_makes_agents_or_box_users_people_of_an_app() {
    let _home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    // The agent's own workspace and its App (an agent's login is tied to
    // its workspace, so it signs in only to that workspace's Apps).
    let bot_svc = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('ws-bot', 'ws-bot', '/tmp/ws-bot', 'ws-bot')", []).expect("a workspace");
        k2_core::published_services::insert(&conn, "ws-bot", "botapp", "node s.js", "/tmp", 4790, "local", "running", "cmd", "").expect("its App").id
    };
    let r = ring("s2-refusals");
    key_on(KEYED_SVC, &["chat:read"], 50);
    let gate_calls = std::sync::Mutex::new(0usize);
    let gate = |_: &str, _: &str, _: &str| -> Result<KeyedChatGate, String> {
        *gate_calls.lock().unwrap() += 1;
        Ok(KeyedChatGate::Ready)
    };
    let status = FixedStatus(Ok(INSTALL.into()));
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let d = Deps { now: T0, owner_connect_is_k2_owner: false, status: &status, sign: &sign, limiter: &limiter, codes: &codes, connect_gate: &ready_gate, keyed_gate: &gate };

    // An agent's login (`k2 app user agent`) of a keyed App in its own
    // workspace, signed in with a live session: authenticated, an App user
    // of that App, no chat grant; the key never makes it a person.
    key_on(&bot_svc, &["chat:read"], 50);
    let bot = keyed_guest("bot", &bot_svc);
    k2_core::skin::set_principal_agent("bot", Some("ws-bot")).expect("mark as agent");
    assert_eq!(k2_core::skin::principal_agent_workspace(&bot).expect("mark"), Some("ws-bot".to_string()));
    let bot_s = k2_core::skin::create_app_session_token("bot", &bot_svc).expect("bot → its own workspace's keyed App");
    assert!(k2_core::skin::resolve_skin_token(&bot_s.raw).is_some(), "a live, authenticated session");
    // AG-5 runs first: an agent's login is refused as an agent (403
    // `agent_subject`), key or not; never a person's pass.
    assert_eq!(code(&mint::handle_pass_with(&req(Some(&bot_s.raw), b"{}"), &d)), "agent_subject");
    // A person who also holds the box login (a `host` grant).
    let both = keyed_guest("both", KEYED_SVC);
    app_grant(&both, k2_core::skin::HOST_APP_ID);
    let both_s = k2_core::skin::create_app_session_token("both", KEYED_SVC).expect("both → keyed App");
    assert_eq!(code(&mint::handle_pass_with(&req(Some(&both_s.raw), b"{}"), &d)), "no_chat_grant");
    // A grant another (now revoked) key made counts for nothing.
    let other = "svc-other-4444";
    key_on(other, &["chat:read"], 5);
    let eli = keyed_guest("eli", other);
    // A chat grant goes through the grant hook: chat must be on.
    k2_core::tool_hook::allow_target_off_linux_for_tests(true);
    k2_core::tool_hook::set_target(k2_core::tool_hook::CHAT_KIND, true, Some("/tmp/k2-s2-sew.sock"), Some("/tmp/k2-s2-sew.token"), "owner-token")
        .expect("enable chat");
    k2_core::skin::create_grant(&k2_core::skin::SkinGrantWrite {
        subject_kind: "principal".into(),
        subject_id: eli.clone(),
        kind: "chat".into(),
        target_id: String::new(),
        role: None,
        scope: Some("member".into()),
        created_by: Some(k2_core::skin::app_chat_key::marker(other)),
    })
    .expect("the other key's grant");
    k2_core::skin::app_chat_key::revoke(other, "owner").expect("revoke the other key");
    let eli_s = k2_core::skin::create_app_session_token("eli", other).expect("eli → other");
    assert_eq!(code(&mint::handle_pass_with(&req(Some(&eli_s.raw), b"{}"), &d)), "no_chat_grant");
    assert_eq!(*gate_calls.lock().unwrap(), 0, "none of them reached the keyed gate");

    // On the keyed App's link: only its own guest sessions mint.
    k2_core::connect_users::add_user("adm", "password-for-tests-1").expect("add login");
    let adm = k2_core::connect_users::create_session("adm");
    let link = mint::OnLink { app_id: "keyed", service_id: KEYED_SVC, link_id: "gw:38609" };
    for (bearer, who) in [(OWNER.to_string(), "the owner token"), (adm, "a Connect login")] {
        let mut q = req(Some(&bearer), b"{}");
        q.ingress = "app-link";
        q.link = Some(link);
        let x = mint::handle_pass_with(&q, &d);
        assert_eq!((x.response.status, code(&x).as_str()), ("403 Forbidden", "pass_wrong_link"), "{who}");
    }
}

/// §7: a keyless App's session (Hearth) mints exactly today's pass with the
/// LIVE keyed gate: the same fields, the role's caps, no gate refusal; a
/// key on ANOTHER App changes nothing for it.
#[test]
fn a_keyless_apps_pass_is_unchanged_by_the_live_keyed_gate() {
    let _home = TempHome::new();
    let r = ring("s2-hearth");
    app_guest("hana", &[HEARTH_SVC]);
    let hana_h = k2_core::skin::create_app_session_token("hana", HEARTH_SVC).expect("hana → Hearth");
    key_on(KEYED_SVC, &["chat:read", "chat:post", "voice:join", "voice:video"], 50);
    let status = FixedStatus(Ok(INSTALL.into()));
    let limiter = Limiter::new(PER_SID, PER_DAEMON);
    let codes = handoff::Store::default();
    let sign = |c: &ChatPassClaims| r.ring.sign(c, T0);
    let d = Deps {
        now: T0,
        owner_connect_is_k2_owner: false,
        status: &status,
        sign: &sign,
        limiter: &limiter,
        codes: &codes,
        connect_gate: &ready_gate,
        keyed_gate: &k2_core::tool_hook::keyed_chat_gate,
    };
    let x = mint::handle_pass_with(&req(Some(&hana_h.raw), b"{}"), &d);
    assert_eq!(x.response.status, "200 OK", "{}", x.response.body);
    let b = body(&x);
    let mut keys: Vec<&str> = b.as_object().expect("object").keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["app", "caps", "expiresAt", "expiresInMs", "jti", "ok", "pass", "personProof", "provenance", "sewRole", "sid", "sub"],
        "today's answer, field for field"
    );
    assert_eq!(b["caps"], json!(["chat:read"]), "the role's caps (none: the floor), never another App's key");
    assert_eq!(b["app"], HEARTH_SVC);
}

#[test]
fn keyed_caps_are_the_key_under_the_apps_approved_manifest() {
    use identity::AppChatCeiling as C;
    let v = |c: &[&str]| c.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(identity::keyed_caps(&v(&["voice:join"]), &C::NotManaged), Ok(v(&["chat:read", "voice:join"])));
    assert_eq!(identity::keyed_caps(&v(&["chat:post", "voice:join"]), &C::NotDeclared), Ok(v(&["chat:read", "chat:post", "voice:join"])));
    assert_eq!(
        identity::keyed_caps(&v(&["chat:read", "chat:post", "voice:join", "voice:video"]), &C::Declared(v(&["chat:read", "voice:join"]))),
        Ok(v(&["chat:read", "voice:join"])),
        "the manifest as the owner approved it binds"
    );
    assert_eq!(identity::keyed_caps(&v(&["voice:video"]), &C::Declared(v(&["chat:read"]))), Err(()), "nothing shared: refuse");
    assert_eq!(identity::keyed_caps(&v(&["chat:read"]), &C::Declared(vec![])), Err(()), "a suspended App: refuse");
    assert_eq!(identity::keyed_caps(&[], &C::NotManaged), Err(()));
}

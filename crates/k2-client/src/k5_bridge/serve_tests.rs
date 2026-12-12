//! The serve over a real socket with made-up peers: T8 (no secret in the
//! JSON; the app only ever gets counts and a hash), T30b and T50 (each verb
//! from its one identity, refusals audited), the floor and the recheck, the
//! retire secret (V1) and the records (6.8, S2).

use std::collections::VecDeque;
use std::sync::Mutex;

use super::*;
use crate::k5_bridge::keychain::{KcError, MemKeychain};
use crate::k5_bridge::peer::{cs, PeerFacts, K2_APP_ID, RECEIVER_ID};
use crate::k5_bridge::version::Version;

const UID: u32 = 501;
const K5: &str = "/Applications/K5.app";
const KEK: &[u8] = b"0123456789abcdef0123456789abcdef";
const ANCHOR: &[u8] = br#"{"vaultId":"v-1","gen":5}"#;
const SESSION: &[u8] = br#"{"refresh_token":"rt-abc","email":"a@b.c"}"#;
const TOKEN_A: &[u8] = b"token-for-host-a-0001";
const PASS_A: &[u8] = b"password-for-host-a";

fn app_facts() -> PeerFacts {
    PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(K2_APP_ID.into()),
        cs_status: cs::VALID | cs::RUNTIME,
        brand_mark: Some("k2".into()),
        ..Default::default()
    }
}

fn receiver_facts() -> PeerFacts {
    PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(RECEIVER_ID.into()),
        cs_status: cs::VALID | cs::HARD | cs::KILL | cs::RUNTIME,
        signed_version: Some("0.47.0".into()),
        running_cdhash: Some(vec![9; 20]),
        static_cdhash: Some(vec![9; 20]),
        brand_mark: Some("k5".into()),
        executable: Some(format!("{K5}/Contents/Helpers/K5 Handover.app/Contents/MacOS/k5-handover").into()),
        ..Default::default()
    }
}

struct Peer {
    facts: PeerFacts,
    recheck_ok: bool,
}
impl CapturedPeer for Peer {
    fn facts(&mut self, _who: &Identity) -> Result<PeerFacts, String> {
        Ok(self.facts.clone())
    }
    fn recheck(&self, _who: &Identity) -> Result<(), String> {
        if self.recheck_ok {
            Ok(())
        } else {
            Err("changed".into())
        }
    }
}

/// Hands out the next queued peer for each connection.
#[derive(Default)]
struct Peers(Mutex<VecDeque<(PeerFacts, bool)>>);
impl Peers {
    fn push(&self, f: PeerFacts) {
        self.0.lock().unwrap().push_back((f, true));
    }
    fn push_changing(&self, f: PeerFacts) {
        self.0.lock().unwrap().push_back((f, false));
    }
}
impl PeerInspector for Peers {
    fn capture(&self, _s: &UnixStream) -> Result<Box<dyn CapturedPeer>, String> {
        let (facts, recheck_ok) = self.0.lock().unwrap().pop_front().ok_or("no peer queued")?;
        Ok(Box::new(Peer { facts, recheck_ok }))
    }
}

struct World {
    peers: Peers,
    kc: MemKeychain,
    /// Make `put_checked` find the item squatted.
    squat: std::sync::atomic::AtomicBool,
    audits: Mutex<Vec<String>>,
    events: Mutex<Vec<Event>>,
}

/// The world's keychain, which can find a hash item squatted.
struct Kc<'a>(&'a World);
impl Keychain for Kc<'_> {
    fn read_into(&self, s: &str, a: &str, b: &mut SecretBuf) -> Result<bool, KcError> {
        self.0.kc.read_into(s, a, b)
    }
    fn accounts(&self, s: &str) -> Result<Vec<String>, KcError> {
        self.0.kc.accounts(s)
    }
    fn delete(&self, s: &str, a: &str) -> Result<bool, KcError> {
        self.0.kc.delete(s, a)
    }
    fn put_checked(&self, s: &str, a: &str, d: &[u8]) -> Result<(), KcError> {
        if self.0.squat.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KcError::squatted(s, a));
        }
        self.0.kc.put_checked(s, a, d)
    }
    fn access_is_ours(&self, s: &str, a: &str) -> Result<bool, KcError> {
        self.0.kc.access_is_ours(s, a)
    }
}

impl World {
    fn new() -> World {
        let kc = MemKeychain::new();
        kc.put_own("dev.k2.vault", "kek", KEK);
        kc.put_own("dev.k2.vault", "anchor", ANCHOR);
        World { peers: Peers::default(), kc, squat: Default::default(), audits: Mutex::new(vec![]), events: Mutex::new(vec![]) }
    }
}

fn with_deps<R>(w: &World, f: impl FnOnce(&Deps) -> R) -> R {
    let read_connect = |buf: &mut SecretBuf| -> Result<Option<Range<usize>>, String> { Ok(Some(buf.push(SESSION).map_err(|e| e.to_string())?)) };
    let random32 = |b: &mut [u8; 32]| -> Result<(), String> {
        *b = [0x5a; 32];
        Ok(())
    };
    let audit = |code: &str, detail: &str| w.audits.lock().unwrap().push(format!("{code}: {detail}"));
    let record = |e: Event| w.events.lock().unwrap().push(e);
    let kc = Kc(w);
    let deps = Deps {
        inspector: &w.peers,
        keychain: &kc,
        own_uid: UID,
        floor: Version::parse("0.47.0").unwrap(),
        k5_app: K5.into(),
        from_version: crate::takeover_marker::bridge_version().into(),
        vault_service: "dev.k2.vault".into(),
        connect_service: "dev.k2.connect.account".into(),
        read_connect: &read_connect,
        random32: &random32,
        audit_refused: &audit,
        record: &record,
    };
    f(&deps)
}

fn hosts() -> Value {
    json!([{"hostId": "host-a", "origin": "https://box-a.example:8443", "secure": true, "serverId": "0123456789abcdef"}])
}

fn app_items() -> Vec<(SecretEntry, &'static [u8])> {
    vec![
        (frame::entry(tag::HOST_TOKEN, "dev.k2.connect.host-token", "host-a", Some("https://box-a.example:8443")), TOKEN_A),
        (frame::entry(tag::HOST_PASSWORD, "dev.k2.connect.host-password", "host-a", Some("https://box-a.example:8443")), PASS_A),
    ]
}

/// Run `client` against one handled connection; returns what the client
/// got and how the serve ended.
fn one<C: FnOnce(UnixStream) -> T + Send + 'static, T: Send + 'static>(w: &World, arm: &mut Arm, client: C) -> (T, End) {
    let (server, cl) = UnixStream::pair().unwrap();
    let t = std::thread::spawn(move || client(cl));
    let end = with_deps(w, |d| handle(server, d, arm));
    (t.join().unwrap(), end)
}

fn send_app_set_client(s: UnixStream) -> Result<serde_json::Map<String, Value>, String> {
    let mut s = s;
    let items = app_items();
    send_app_set(&mut s, hosts(), &items)
}

fn receive_client(ack: &'static str) -> impl FnOnce(UnixStream) -> Result<(Frame, Vec<u8>), String> {
    move |mut s: UnixStream| {
        write_header(&mut s, json!({"v": 1, "verb": "receive"})).map_err(|e| e.to_string())?;
        // Keep the raw bytes to scan the header for secrets.
        let mut raw = Vec::new();
        let f = {
            let mut tee = Tee { inner: &mut s, copy: &mut raw };
            read_frame(&mut tee).map_err(|e| e.to_string())?
        };
        write_header(&mut s, json!({"v": 1, "result": ack, "counts": {}})).map_err(|e| e.to_string())?;
        Ok((f, raw))
    }
}

struct Tee<'a> {
    inner: &'a mut UnixStream,
    copy: &'a mut Vec<u8>,
}
impl std::io::Read for Tee<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = std::io::Read::read(self.inner, buf)?;
        self.copy.extend_from_slice(&buf[..n]);
        Ok(n)
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn the_whole_serve_app_set_then_receive() {
    let w = World::new();
    let mut arm = Arm::new();
    w.peers.push(app_facts());
    let (reply, end) = one(&w, &mut arm, send_app_set_client);
    let reply = reply.unwrap();
    assert_eq!(end, End::AppSet { items: 2 });
    assert_eq!(reply["result"], "ok");
    assert_eq!(reply["counts"]["hostTokens"], 1);
    // T8c's daemon half: the app gets counts and the retire hash, nothing else.
    let hash = reply["retireHash"].as_str().unwrap();
    assert_eq!(hash, digest(&[0x5a; 32]).iter().map(|b| format!("{b:02x}")).collect::<String>());
    let text = serde_json::to_string(&reply).unwrap();
    assert!(!text.contains("token-for-host-a") && !text.contains("password-for-host-a"));
    // V1: only the hash is kept, in an item this program made.
    assert_eq!(w.kc.get("dev.k2.vault", "k5-retire").unwrap(), digest(&[0x5a; 32]));

    w.peers.push(receiver_facts());
    let (got, end) = one(&w, &mut arm, receive_client("stored"));
    let (bundle, raw) = got.unwrap();
    assert_eq!(end, End::Served { ack: "stored".into() });
    assert!(arm.served());
    // Every secret is there, raw, once; the JSON header holds none.
    let by_tag = |t: u8| bundle.entries.iter().position(|(e, _)| e.tag == t).map(|i| bundle.secret(i).to_vec());
    assert_eq!(by_tag(tag::VAULT_KEK).unwrap(), KEK);
    assert_eq!(by_tag(tag::VAULT_ANCHOR).unwrap(), ANCHOR);
    assert_eq!(by_tag(tag::CONNECT_ACCOUNT).unwrap(), SESSION);
    assert_eq!(by_tag(tag::HOST_TOKEN).unwrap(), TOKEN_A);
    assert_eq!(by_tag(tag::HOST_PASSWORD).unwrap(), PASS_A);
    assert_eq!(by_tag(tag::RETIRE_SECRET).unwrap(), [0x5a; 32]);
    assert_eq!(by_tag(tag::VAULT_KEK_NEXT), None);
    let hlen = u32::from_be_bytes(raw[..4].try_into().unwrap()) as usize;
    let header = &raw[4..4 + hlen];
    for s in [KEK, SESSION, TOKEN_A, PASS_A, &[0x5a; 32][..]] {
        assert!(!contains(header, s), "a secret in the header");
    }
    // The sign-in is bound to its exact saved origin, from the header.
    let tok = bundle.entries.iter().find(|(e, _)| e.tag == tag::HOST_TOKEN).unwrap();
    assert_eq!(tok.0.origin.as_deref(), Some("https://box-a.example:8443"));
    assert_eq!(bundle.header["hosts"], hosts());
    assert_eq!(bundle.str_field("fromVersion"), Some(crate::takeover_marker::bridge_version()));
    // The record: serving (with the freeze) before the ack.
    let ev = w.events.lock().unwrap().clone();
    match &ev[0] {
        Event::Serving { peer_identifier, peer_version, frozen_session_sha256, items, .. } => {
            assert_eq!(peer_identifier, RECEIVER_ID);
            assert_eq!(peer_version, "0.47.0");
            assert_eq!(frozen_session_sha256.as_deref(), Some(session_sha256(SESSION).as_str()));
            assert!(items.iter().all(|i| !i.contains("rt-abc")), "names only");
        }
        e => panic!("{e:?}"),
    }
    assert_eq!(ev[1], Event::Ack { result: "stored".into(), reason: None });
    assert!(w.audits.lock().unwrap().is_empty());
}

/// T50 / T30b: app-set from the receiver, receive from K2's app, or either
/// from anyone else: refused and audited, nothing sent.
#[test]
fn t50_t30b_each_verb_has_its_one_identity() {
    let w = World::new();
    let mut arm = Arm::new();
    w.peers.push(receiver_facts());
    let (reply, end) = one(&w, &mut arm, send_app_set_client);
    assert!(matches!(end, End::Refused(_)), "{end:?}");
    assert_eq!(reply.unwrap()["result"], "refused");
    assert!(!w.kc.has("dev.k2.vault", "k5-retire"));

    let mut stranger = app_facts();
    stranger.identifier = Some("com.example.other".into());
    w.peers.push(stranger);
    let (_, end) = one(&w, &mut arm, send_app_set_client);
    assert!(matches!(end, End::Refused(_)));

    // A good app set, then a receive from K2's app: refused.
    w.peers.push(app_facts());
    let (_, end) = one(&w, &mut arm, send_app_set_client);
    assert_eq!(end, End::AppSet { items: 2 });
    w.peers.push(app_facts());
    let (got, end) = one(&w, &mut arm, receive_client("stored"));
    assert!(matches!(end, End::Refused(_)));
    assert!(got.is_err() || got.unwrap().0.entries.is_empty(), "nothing secret to the app");
    assert!(!arm.served());

    // Unknown verbs: refused.
    w.peers.push(app_facts());
    let (_, end) = one(&w, &mut arm, |mut s: UnixStream| write_header(&mut s, json!({"v": 1, "verb": "get"})).map_err(|e| e.to_string()));
    assert!(matches!(end, End::Refused(Refusal { code: "verb-not-allowed", .. })));

    let audits = w.audits.lock().unwrap().clone();
    assert_eq!(audits.len(), 4, "{audits:?}");
}

#[test]
fn receive_before_app_set_and_twice_are_refused() {
    let w = World::new();
    let mut arm = Arm::new();
    w.peers.push(receiver_facts());
    let (_, end) = one(&w, &mut arm, receive_client("stored"));
    assert!(matches!(end, End::Refused(Refusal { code: "no-app-set", .. })));
    w.peers.push(app_facts());
    let _ = one(&w, &mut arm, send_app_set_client);
    w.peers.push(app_facts());
    let (_, end) = one(&w, &mut arm, send_app_set_client);
    assert!(matches!(end, End::Refused(Refusal { code: "app-set-again", .. })));
    w.peers.push(receiver_facts());
    let (_, end) = one(&w, &mut arm, receive_client("stored"));
    assert!(matches!(end, End::Served { .. }));
    w.peers.push(receiver_facts());
    let (_, end) = one(&w, &mut arm, receive_client("stored"));
    assert!(matches!(end, End::Refused(Refusal { code: "already-served", .. })));
}

/// T48 / T2: below the floor, nothing goes out; T2b's recheck: a peer whose
/// code changed after the check gets nothing.
#[test]
fn a_helper_below_the_floor_or_that_changed_gets_nothing() {
    for (name, facts, changes) in [
        ("below the floor", {
            let mut f = receiver_facts();
            f.signed_version = Some("0.47.0-rc.3".into());
            f
        }, false),
        ("changed before the write", receiver_facts(), true),
    ] {
        let w = World::new();
        let mut arm = Arm::new();
        w.peers.push(app_facts());
        let _ = one(&w, &mut arm, send_app_set_client);
        if changes {
            w.peers.push_changing(facts);
        } else {
            w.peers.push(facts);
        }
        let (got, end) = one(&w, &mut arm, receive_client("stored"));
        assert!(matches!(end, End::Refused(_)), "{name}: {end:?}");
        let got = got.map(|(f, _)| f.entries.len());
        assert!(got.is_err() || got == Ok(0), "{name}: no secret went out");
        // Nothing went out, so no serve and no freeze is recorded (Steward
        // M1 SHOULD 2).
        assert!(w.events.lock().unwrap().is_empty(), "{name}: {:?}", w.events.lock().unwrap());
    }
}

/// An app set whose sign-in isn't bound to its host's saved origin, or that
/// carries a kind the app doesn't own, is refused.
#[test]
fn an_app_set_must_bind_each_sign_in_to_its_origin() {
    let w = World::new();
    let mut arm = Arm::new();
    w.peers.push(app_facts());
    let (_, end) = one(&w, &mut arm, |mut s: UnixStream| {
        let items = vec![(frame::entry(tag::HOST_TOKEN, "dev.k2.connect.host-token", "host-a", Some("https://elsewhere.example:443")), TOKEN_A)];
        send_app_set(&mut s, hosts(), &items)
    });
    assert!(matches!(end, End::Refused(Refusal { code: "bad-app-set", .. })));
    w.peers.push(app_facts());
    let (_, end) = one(&w, &mut arm, |mut s: UnixStream| {
        let items = vec![(frame::entry(tag::VAULT_KEK, "dev.k2.vault", "kek", None), KEK)];
        send_app_set(&mut s, hosts(), &items)
    });
    assert!(matches!(end, End::Refused(Refusal { code: "bad-app-set", .. })));
    assert!(plain_origin("https://a.b:1") && !plain_origin("https://a.b") && !plain_origin("https://a.b:1/x") && !plain_origin("ftp://a:1"));
    assert!(!plain_origin("https://a\n.b:1") && !plain_origin("https://a\u{7f}b:1") && !plain_origin("https://a.b:1\r"), "control characters");
}

/// M3 / V1: if the retire hash item can't be made exactly ours, the app set
/// is refused and nothing is kept.
#[test]
fn a_squatted_hash_item_refuses_the_app_set() {
    let w = World::new();
    w.squat.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut arm = Arm::new();
    w.peers.push(app_facts());
    let (reply, end) = one(&w, &mut arm, send_app_set_client);
    assert!(matches!(end, End::Refused(Refusal { code: "keychain-item-squatted", .. })), "{end:?}");
    assert_eq!(reply.unwrap()["result"], "refused");
    assert!(!w.kc.has("dev.k2.vault", "k5-retire"));
    // And a receive after it finds no app set.
    w.peers.push(receiver_facts());
    let (_, end) = one(&w, &mut arm, receive_client("stored"));
    assert!(matches!(end, End::Refused(Refusal { code: "no-app-set", .. })));
}

/// The app's side (a Steward-agreed addition): it sends nothing unless the
/// socket's listener is K2's own daemon. A program that took the path, or
/// K5's daemon, gets no byte.
#[test]
fn the_app_sends_only_to_k2s_own_daemon() {
    use std::io::Read;
    let k2_daemon = PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(crate::k5_bridge::peer::K2_DAEMON_ID.into()),
        cs_status: cs::VALID | cs::RUNTIME,
        brand_mark: Some("k2".into()),
        ..Default::default()
    };
    let mut squatter = k2_daemon.clone();
    squatter.satisfies_requirement = false;
    let mut k5_daemon = k2_daemon.clone();
    k5_daemon.identifier = Some(crate::k5_bridge::peer::K5_DAEMON_ID.into());
    k5_daemon.brand_mark = Some("k5".into());
    for (name, facts) in [("a program on the path", squatter), ("K5's daemon", k5_daemon)] {
        let peers = Peers::default();
        peers.push(facts);
        let (mut app, mut listener) = UnixStream::pair().unwrap();
        let items = app_items();
        let r = send_app_set_to_k2_daemon(&mut app, &peers, UID, hosts(), &items);
        assert!(r.unwrap_err().contains("isn't K2's daemon"), "{name}");
        drop(app);
        let mut got = Vec::new();
        listener.read_to_end(&mut got).unwrap();
        assert!(got.is_empty(), "{name}: {} bytes reached the listener", got.len());
    }
    // K2's daemon gets the frame (answered here by hand).
    let peers = Peers::default();
    peers.push(k2_daemon);
    let (mut app, mut listener) = UnixStream::pair().unwrap();
    let t = std::thread::spawn(move || {
        let f = read_frame(&mut listener).unwrap();
        assert_eq!(f.entries.len(), 2);
        write_header(&mut listener, json!({"v": 1, "result": "ok", "items": 2})).unwrap();
    });
    let items = app_items();
    let reply = send_app_set_to_k2_daemon(&mut app, &peers, UID, hosts(), &items).unwrap();
    assert_eq!(reply["result"], "ok");
    t.join().unwrap();
}

/// T17c (K2's half): an id from the compat or public view, which answer
/// anyone, isn't counted; only the full view's.
#[test]
fn t17c_ids_only_from_the_full_view() {
    assert_eq!(server_id_from_boot_status(r#"{"view":"full","serverId":"0123456789abcdef"}"#).as_deref(), Some("0123456789abcdef"));
    assert_eq!(server_id_from_boot_status(r#"{"view":"compat","serverId":"0123456789abcdef"}"#), None);
    assert_eq!(server_id_from_boot_status(r#"{"view":"public","serverId":"0123456789abcdef"}"#), None);
    assert_eq!(server_id_from_boot_status(r#"{"serverId":"0123456789abcdef"}"#), None);
    assert_eq!(server_id_from_boot_status(r#"{"view":"full","serverId":"not hex!"}"#), None);
    assert_eq!(server_id_from_boot_status("garbage"), None);
}

/// The loop: one connection at a time, it ends when served, and an expired
/// arm serves nothing.
#[test]
fn the_loop_ends_when_served_or_expired() {
    let dir = std::path::PathBuf::from("/tmp").join(format!("k5-serve-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let w = World::new();
    let mut arm = Arm::new();
    w.peers.push(app_facts());
    w.peers.push(receiver_facts());
    let p = path.clone();
    let client = std::thread::spawn(move || {
        let mut s = UnixStream::connect(&p).unwrap();
        let items = app_items();
        send_app_set(&mut s, hosts(), &items).unwrap();
        let s = UnixStream::connect(&p).unwrap();
        receive_client("stored")(s).unwrap()
    });
    let stop = AtomicBool::new(false);
    let end = with_deps(&w, |d| serve_until(&listener, d, &mut arm, Instant::now() + Duration::from_secs(20), &stop));
    client.join().unwrap();
    assert_eq!(end, Some(End::Served { ack: "stored".into() }));
    // Expired: nothing accepted.
    let mut arm = Arm::new();
    let end = with_deps(&w, |d| serve_until(&listener, d, &mut arm, Instant::now(), &stop));
    assert_eq!(end, None);
}

#[cfg(target_os = "macos")]
#[test]
fn the_connect_account_is_account_sessions() {
    assert_eq!(CONNECT_ACCOUNT, crate::account_session::ACCOUNT_SESSION_BLOB_KEY);
}

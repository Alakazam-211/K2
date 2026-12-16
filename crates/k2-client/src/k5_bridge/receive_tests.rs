//! K5's handover helper over a real socket, with made-up peers and an
//! in-memory keychain (`keychain_exact::fake`): the bundle checks, the
//! delete-add-check writes (T33), the listener check (T4b), the K2 floor,
//! `write-vault`'s rules (T49), the undo (12.1, 12.3.7 item 3), the control
//! pipe (T8d), and the whole handover against K2's own serve code.

use std::collections::VecDeque;
use std::io::BufReader;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::control;
use super::*;
use crate::k5_bridge::frame::{entry, write_frame, SecretEntry};
use crate::k5_bridge::peer::{cs, PeerFacts, K2_DAEMON_ID};
use crate::keychain_exact::fake::{exact_acl, open_acl, FakeItems};
use crate::keychain_exact::{check_exact, PinnedReader, TrustedApp};

const UID: u32 = 501;
const KEK: &[u8] = b"0123456789abcdef0123456789abcdef";
const KEK_NEXT: &[u8] = b"fedcba9876543210fedcba9876543210";
const ANCHOR: &[u8] = br#"{"vaultId":"v-1","gen":5}"#;
const SESSION: &[u8] = br#"{"refresh_token":"rt-abc","email":"a@b.c"}"#;
const TOKEN_A: &[u8] = b"token-for-host-a-0001";
const PASS_A: &[u8] = b"password-for-host-a";
const VOICE: &[u8] = b"voice-device-key-material";
const RETIRE: [u8; 32] = [0x5a; 32];
const ORIGIN_A: &str = "https://box-a.example:8443";

fn names() -> K5Names {
    K5Names {
        vault: "dev.k5.vault".into(),
        connect: "dev.k5.connect.account".into(),
        host_token: "dev.k5.connect.host-token".into(),
        host_password: "dev.k5.connect.host-password".into(),
        voice: "dev.k5.voice.device".into(),
    }
}

const APP: &str = "/Applications/K5.app/Contents/MacOS/k2";
const DAEMON: &str = "/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon";

fn readers() -> Readers {
    use crate::k5_bridge::peer::{designated_requirement, K5_APP_ID, K5_DAEMON_ID};
    Readers {
        app: PinnedReader { path: APP.into(), requirement: designated_requirement(K5_APP_ID) },
        daemon: PinnedReader { path: DAEMON.into(), requirement: designated_requirement(K5_DAEMON_ID) },
    }
}

/// The paths a reader kind trusts.
fn reader_paths(r: Reader) -> Vec<PathBuf> {
    readers().pinned(r).into_iter().map(|p| p.path).collect()
}

fn k2_facts() -> PeerFacts {
    PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(K2_DAEMON_ID.into()),
        cs_status: cs::VALID | cs::RUNTIME,
        // K2's daemon keeps this one (it loads plugins).
        entitlements: vec![crate::k5_bridge::peer::DISABLE_LIBRARY_VALIDATION.into()],
        signed_version: Some(crate::takeover_marker::bridge_version().into()),
        running_cdhash: Some(vec![3; 20]),
        static_cdhash: Some(vec![3; 20]),
        brand_mark: Some("k2".into()),
        executable: Some("/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon".into()),
        translocated: false,
    }
}

// ── The made-up system ───────────────────────────────────────────────

struct Peer {
    facts: PeerFacts,
    alive: Arc<AtomicBool>,
}
impl CapturedPeer for Peer {
    fn facts(&mut self, _who: &Identity) -> Result<PeerFacts, String> {
        Ok(self.facts.clone())
    }
    fn recheck(&self, _who: &Identity) -> Result<(), String> {
        Ok(())
    }
    fn running(&self) -> Result<bool, String> {
        Ok(self.alive.load(Ordering::SeqCst))
    }
}

struct Insp {
    facts: Mutex<PeerFacts>,
    alive: Arc<AtomicBool>,
    captured: AtomicBool,
}
impl PeerInspector for Insp {
    fn capture(&self, _s: &UnixStream) -> Result<Box<dyn CapturedPeer>, String> {
        self.captured.store(true, Ordering::SeqCst);
        Ok(Box::new(Peer { facts: self.facts.lock().unwrap().clone(), alive: self.alive.clone() }))
    }
}

struct TestEnv {
    conns: Mutex<VecDeque<UnixStream>>,
    insp: Insp,
    items: FakeItems,
    readers: Readers,
    names: K5Names,
    committed: AtomicBool,
}

impl TestEnv {
    fn new() -> TestEnv {
        let items = FakeItems::new();
        {
            let mut signed = items.signed.lock().unwrap();
            let r = readers();
            signed.insert(APP.into(), r.app.requirement.clone());
            signed.insert(DAEMON.into(), r.daemon.requirement.clone());
        }
        TestEnv {
            conns: Mutex::new(VecDeque::new()),
            insp: Insp { facts: Mutex::new(k2_facts()), alive: Arc::new(AtomicBool::new(true)), captured: AtomicBool::new(false) },
            items,
            readers: readers(),
            names: names(),
            committed: AtomicBool::new(false),
        }
    }
    fn k2_stops(&self) {
        self.insp.alive.store(false, Ordering::SeqCst);
    }
    fn item(&self, service: &str, account: &str) -> Option<Vec<u8>> {
        self.items.get(service, account).map(|i| i.data)
    }
    /// The item's list is exactly `paths`' (as the fake names them).
    fn trusts_exactly(&self, service: &str, account: &str, paths: &[PathBuf]) -> bool {
        let it = self.items.get(service, account).expect("item");
        let want: Vec<TrustedApp> = self.items.trusted(paths).unwrap();
        check_exact(&it.acl, &want).is_ok()
    }
}

impl Env for TestEnv {
    fn connect(&self) -> std::io::Result<UnixStream> {
        self.conns.lock().unwrap().pop_front().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no socket"))
    }
    fn inspector(&self) -> &dyn PeerInspector {
        &self.insp
    }
    fn items(&self) -> &dyn ExactItems {
        &self.items
    }
    fn uid(&self) -> u32 {
        UID
    }
    fn readers(&self) -> &Readers {
        &self.readers
    }
    fn names(&self) -> &K5Names {
        &self.names
    }
    fn committed(&self) -> bool {
        self.committed.load(Ordering::SeqCst)
    }
}

// ── A made-up K2 daemon on the other end ─────────────────────────────

fn hosts() -> Value {
    json!([
        {"hostId": "host-a", "origin": ORIGIN_A, "secure": true, "serverId": "0123456789ABCDEF"},
        {"hostId": "host-b", "origin": "http://10.0.0.5:7300", "secure": false, "serverId": "fedcba9876543210"}
    ])
}

fn good_items() -> Vec<(SecretEntry, Vec<u8>)> {
    vec![
        (entry(tag::VAULT_ANCHOR, "dev.k2.vault", "anchor", None), ANCHOR.to_vec()),
        (entry(tag::VAULT_KEK_NEXT, "dev.k2.vault", "kek.next", None), KEK_NEXT.to_vec()),
        (entry(tag::VAULT_KEK, "dev.k2.vault", "kek", None), KEK.to_vec()),
        (entry(tag::CONNECT_ACCOUNT, "dev.k2.connect.account", "session", None), SESSION.to_vec()),
        (entry(tag::HOST_TOKEN, "dev.k2.connect.host-token", "host-a", Some(ORIGIN_A)), TOKEN_A.to_vec()),
        (entry(tag::HOST_PASSWORD, "dev.k2.connect.host-password", "host-a", Some(ORIGIN_A)), PASS_A.to_vec()),
        (entry(tag::VOICE_DEVICE, "dev.k2.voice.device", "device-1", None), VOICE.to_vec()),
        (entry(tag::RETIRE_SECRET, "k5-handover", "retire", None), RETIRE.to_vec()),
    ]
}

fn good_header() -> Value {
    json!({"v": 1, "handover": 1, "fromVersion": crate::takeover_marker::bridge_version(), "hosts": hosts(), "counts": {}})
}

/// What the made-up K2 saw: the request, and the ack (`None`: the helper
/// closed without one).
#[derive(Debug, Default)]
struct K2Saw {
    request: Option<serde_json::Map<String, Value>>,
    ack: Option<serde_json::Map<String, Value>>,
}

/// A K2 that serves `header` and `items` to one request, then waits for an
/// ack. Its socket end is queued for the helper's connect.
fn k2_serves(env: &TestEnv, header: Value, items: Vec<(SecretEntry, Vec<u8>)>) -> std::thread::JoinHandle<K2Saw> {
    let (k2, helper) = UnixStream::pair().unwrap();
    env.conns.lock().unwrap().push_back(helper);
    std::thread::spawn(move || {
        let mut k2 = k2;
        let mut saw = K2Saw::default();
        let Ok(req) = read_frame(&mut k2) else { return saw };
        saw.request = Some(req.header.clone());
        let refs: Vec<(SecretEntry, &[u8])> = items.iter().map(|(e, b)| (e.clone(), b.as_slice())).collect();
        if write_frame(&mut k2, header, &refs).is_err() {
            return saw;
        }
        if let Ok(ack) = read_frame(&mut k2) {
            assert!(ack.entries.is_empty(), "an ack carries nothing secret");
            saw.ack = Some(ack.header);
        }
        saw
    })
}

fn tok_paths() -> Vec<PathBuf> {
    reader_paths(Reader::App)
}

// ── start, write-vault ───────────────────────────────────────────────

#[test]
fn the_whole_handover_writes_k5s_items_by_delete_add_check() {
    let env = TestEnv::new();
    // Something of another program's is already at two of K5's names
    // (T33): both are replaced, never written into.
    env.items.put("dev.k5.connect.account", "session", b"planted", open_acl());
    env.items.put("dev.k5.vault", "kek", b"planted", open_acl());
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    let got = r.start().expect("start");
    // Step 2: the non-vault items only, each under K5's name, data intact,
    // trusting exactly its readers.
    assert_eq!(env.item("dev.k5.connect.account", "session").unwrap(), SESSION);
    assert!(env.trusts_exactly("dev.k5.connect.account", "session", &reader_paths(Reader::AppAndDaemon)));
    // A server sign-in carries its bound origin inside its own data.
    assert_eq!(env.item("dev.k5.connect.host-token", "host-a").unwrap(), bound_secret(ORIGIN_A, TOKEN_A).as_slice());
    assert_eq!(env.item("dev.k5.connect.host-token", "host-a").unwrap(), [b"k5o1\n".as_slice(), ORIGIN_A.as_bytes(), b"\n", TOKEN_A].concat());
    assert!(env.trusts_exactly("dev.k5.connect.host-token", "host-a", &tok_paths()));
    assert_eq!(env.item("dev.k5.connect.host-password", "host-a").unwrap(), bound_secret(ORIGIN_A, PASS_A).as_slice());
    assert_eq!(env.item("dev.k5.voice.device", "device-1").unwrap(), VOICE);
    assert!(env.trusts_exactly("dev.k5.voice.device", "device-1", &tok_paths()));
    // The vault key is still only in memory; the planted kek is untouched.
    assert_eq!(env.item("dev.k5.vault", "kek").unwrap(), b"planted");
    assert!(env.item("dev.k5.vault", "anchor").is_none());
    // The answer: names, the server list, the session's hash, no secret.
    assert!(got.vault);
    assert_eq!(got.from_version, crate::takeover_marker::bridge_version());
    assert_eq!(got.k2_version, crate::takeover_marker::bridge_version());
    assert_eq!(got.session_sha256.as_deref(), Some(crate::k5_bridge::records::session_sha256(SESSION).as_str()));
    assert_eq!(got.hosts.len(), 2);
    assert_eq!(got.hosts[0].origin, ORIGIN_A);
    assert_eq!(got.hosts[0].server_id.as_deref(), Some("0123456789abcdef"), "lower-cased");
    assert!(got.hosts[0].has_token && got.hosts[0].has_password);
    assert_eq!(got.hosts[1].server_id, None, "an id from an insecure host never joins anything (T17c)");
    let text = serde_json::to_string(&got).unwrap();
    for s in [SESSION, TOKEN_A, PASS_A, VOICE, KEK, ANCHOR] {
        assert!(!text.contains(std::str::from_utf8(s).unwrap()), "a secret in the answer");
    }
    // T49: not while K2's daemon runs; then once.
    let e = r.write_vault().expect_err("K2 still runs");
    assert_eq!(e.reason, "k2-still-running");
    assert_eq!(env.item("dev.k5.vault", "kek").unwrap(), b"planted");
    env.k2_stops();
    let w = r.write_vault().expect("write-vault");
    assert_eq!(w.written, ["dev.k5.vault/k2-retire", "dev.k5.vault/anchor", "dev.k5.vault/kek.next", "dev.k5.vault/kek"]);
    assert_eq!(env.item("dev.k5.vault", "kek").unwrap(), KEK);
    assert_eq!(env.item("dev.k5.vault", "kek.next").unwrap(), KEK_NEXT);
    assert_eq!(env.item("dev.k5.vault", "anchor").unwrap(), ANCHOR);
    assert_eq!(env.item("dev.k5.vault", "k2-retire").unwrap(), RETIRE);
    for a in ["k2-retire", "anchor", "kek.next", "kek"] {
        assert!(env.trusts_exactly("dev.k5.vault", a, &reader_paths(Reader::Daemon)), "{a} trusts K5's daemon only");
    }
    // `kek` is the last vault item added.
    let calls = env.items.calls.lock().unwrap().clone();
    let adds: Vec<&String> = calls.iter().filter(|c| c.starts_with("add ")).collect();
    assert_eq!(adds.last().map(|s| s.as_str()), Some("add kek"));
    assert_eq!(r.write_vault().expect_err("once").reason, "write-vault-again");
    assert!(r.done());
    drop(r);
    // K2 got no ack: its freeze holds and a new arm stays possible.
    let saw = k2.join().unwrap();
    assert_eq!(saw.request.unwrap().get("verb").and_then(Value::as_str), Some("receive"));
    assert!(saw.ack.is_none(), "{:?}", saw.ack);
}

/// The sign-in item lands under this build's label (the brand's sign-in
/// name), so nothing has to relabel it later; the other items carry none.
#[test]
fn guard_the_handover_writes_the_sign_in_under_the_new_label() {
    let env = TestEnv::new();
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    r.start().expect("start");
    assert_eq!(env.items.label_of("dev.k5.connect.account", "session").as_deref(), Some(crate::account_session::ACCOUNT_KEYCHAIN_LABEL));
    for (service, account) in [("dev.k5.connect.host-token", "host-a"), ("dev.k5.connect.host-password", "host-a"), ("dev.k5.voice.device", "device-1")] {
        assert_eq!(env.items.label_of(service, account), None, "{service}/{account}");
    }
    drop(r);
    k2.join().unwrap();
}

#[test]
fn a_bundle_with_no_vault_key_writes_only_the_retire_secret() {
    let env = TestEnv::new();
    let items: Vec<_> = good_items().into_iter().filter(|(e, _)| !matches!(e.tag, tag::VAULT_KEK | tag::VAULT_KEK_NEXT | tag::VAULT_ANCHOR)).collect();
    let k2 = k2_serves(&env, good_header(), items);
    let mut r = Receiver::new(&env);
    assert!(!r.start().unwrap().vault);
    env.k2_stops();
    assert_eq!(r.write_vault().unwrap().written, ["dev.k5.vault/k2-retire"]);
    drop(r);
    k2.join().unwrap();
}

/// T4b: a program that took the socket's path (or a K2 that isn't the
/// bridge) is asked nothing.
#[test]
fn t4b_the_listener_must_be_k2s_bridge_daemon() {
    type Change = Box<dyn Fn(&mut PeerFacts)>;
    let cases: Vec<(&str, Change, &str)> = vec![
        ("ad hoc or another team", Box::new(|f| f.satisfies_requirement = false), "peer-check:requirement"),
        ("K5's own receiver", Box::new(|f| f.identifier = Some(crate::k5_bridge::peer::RECEIVER_ID.into())), "peer-check:identifier"),
        ("K2 below the bridge", Box::new(|f| f.signed_version = Some("0.46.19".into())), "k2-too-old"),
        ("no signed version", Box::new(|f| f.signed_version = None), "k2-too-old"),
        ("debugger attached", Box::new(|f| f.cs_status |= cs::DEBUGGED), "peer-check:flags"),
        ("no hardened runtime", Box::new(|f| f.cs_status &= !cs::RUNTIME), "peer-check:flags"),
        ("get-task-allow", Box::new(|f| f.entitlements.push("com.apple.security.get-task-allow".into())), "peer-check:entitlement"),
        ("version read from other code", Box::new(|f| f.static_cdhash = Some(vec![4; 20])), "peer-check:cdhash"),
        ("brand k5's mark", Box::new(|f| f.brand_mark = Some("k5".into())), "peer-check:brand"),
        ("another user", Box::new(|f| f.uid = UID + 1), "peer-check:uid"),
    ];
    for (what, change, code) in cases {
        let env = TestEnv::new();
        change(&mut env.insp.facts.lock().unwrap());
        let k2 = k2_serves(&env, good_header(), good_items());
        let mut r = Receiver::new(&env);
        let e = r.start().expect_err(what);
        assert_eq!(e.reason, code, "{what}: {e:?}");
        drop(r);
        let saw = k2.join().unwrap();
        assert!(saw.request.is_none(), "{what}: nothing was asked of a listener that failed");
        assert!(env.items.items.lock().unwrap().is_empty(), "{what}: nothing written");
    }
}

/// M1: the helper writes only for K5's own signed app and daemon. A
/// genuine helper copied into some other folder, with other programs (or
/// unsigned files, or another team's) beside it, asks K2 nothing and
/// writes nothing.
#[test]
fn m1_readers_must_be_our_signed_k5() {
    type Change = Box<dyn Fn(&FakeItems)>;
    let cases: Vec<(&str, Change)> = vec![
        ("an unsigned daemon beside it", Box::new(|i| {
            i.signed.lock().unwrap().remove(DAEMON);
        })),
        ("another team's app", Box::new(|i| {
            i.signed.lock().unwrap().insert(APP.into(), crate::k5_bridge::peer::designated_requirement(crate::k5_bridge::peer::K5_APP_ID).replace("36B8R93HXV", "AAAAAAAAAA"));
        })),
        ("our team, another program", Box::new(|i| {
            i.signed.lock().unwrap().insert(DAEMON.into(), crate::k5_bridge::peer::designated_requirement("dev.k5.app.screen"));
        })),
        ("the right declared text, a signature that doesn't check", Box::new(|i| {
            i.bad_signature.lock().unwrap().push(DAEMON.into());
        })),
        ("the app and the daemon swapped", Box::new(|i| {
            let mut s = i.signed.lock().unwrap();
            let (a, d) = (s[APP].clone(), s[DAEMON].clone());
            s.insert(APP.into(), d);
            s.insert(DAEMON.into(), a);
        })),
    ];
    for (what, change) in cases {
        let env = TestEnv::new();
        change(&env.items);
        let k2 = k2_serves(&env, good_header(), good_items());
        let mut r = Receiver::new(&env);
        let e = r.start().expect_err(what);
        assert_eq!(e.reason, READERS_NOT_OURS, "{what}: {e:?}");
        drop(r);
        drop(env.conns.lock().unwrap().drain(..).collect::<Vec<_>>());
        let saw = k2.join().unwrap();
        assert!(saw.request.is_none(), "{what}: K2 was asked nothing");
        assert!(env.items.items.lock().unwrap().is_empty(), "{what}: nothing written");
    }
}

/// The bundle's rules: each bite is one rule dropped.
#[test]
fn the_bundle_is_held_to_k2s_exact_names() {
    type Change = Box<dyn Fn(&mut Value, &mut Vec<(SecretEntry, Vec<u8>)>)>;
    let set = |tag_: u8, f: fn(&mut SecretEntry, &mut Vec<u8>)| -> Change {
        Box::new(move |_h, items| {
            for (e, b) in items.iter_mut() {
                if e.tag == tag_ {
                    f(e, b);
                }
            }
        })
    };
    let cases: Vec<(&str, Change, &str)> = vec![
        ("a sign-in bound to another origin (M4)", set(tag::HOST_TOKEN, |e, _| e.origin = Some("https://evil.example:8443".into())), "bad-bundle"),
        ("a sign-in with no origin", set(tag::HOST_PASSWORD, |e, _| e.origin = None), "bad-bundle"),
        ("a sign-in for a host not in the list", set(tag::HOST_TOKEN, |e, _| e.account = "host-z".into()), "bad-bundle"),
        ("a host token under another service", set(tag::HOST_TOKEN, |e, _| e.service = "dev.k5.connect.host-token".into()), "bad-bundle"),
        ("a vault key under another service", set(tag::VAULT_KEK, |e, _| e.service = "dev.k5.vault".into()), "bad-bundle"),
        ("kek under kek.next's name", set(tag::VAULT_KEK, |e, _| e.account = "kek.next".into()), "bad-bundle"),
        ("a short vault key", set(tag::VAULT_KEK, |_, b| b.truncate(16)), "bad-bundle"),
        ("the Connect sign-in under another account", set(tag::CONNECT_ACCOUNT, |e, _| e.account = "session-refresh-token".into()), "bad-bundle"),
        ("a voice key with an origin", set(tag::VOICE_DEVICE, |e, _| e.origin = Some(ORIGIN_A.into())), "bad-bundle"),
        ("a retire secret of 31 bytes", set(tag::RETIRE_SECRET, |_, b| b.truncate(31)), "bad-bundle"),
        ("an empty item", set(tag::VOICE_DEVICE, |_, b| b.clear()), "bad-bundle"),
        ("no retire secret", Box::new(|_h, items| items.retain(|(e, _)| e.tag != tag::RETIRE_SECRET)), "bad-bundle"),
        ("anchor without kek", Box::new(|_h, items| items.retain(|(e, _)| e.tag != tag::VAULT_KEK)), "bad-bundle"),
        ("kek twice", Box::new(|_h, items| items.push((entry(tag::VAULT_KEK, "dev.k2.vault", "kek", None), KEK.to_vec()))), "bad-bundle"),
        ("a token twice", Box::new(|_h, items| items.push((entry(tag::HOST_TOKEN, "dev.k2.connect.host-token", "host-a", Some(ORIGIN_A)), TOKEN_A.to_vec()))), "bad-bundle"),
        ("K2 below the bridge", Box::new(|h, _| h["fromVersion"] = json!("0.46.19")), "k2-too-old"),
        ("not handover v1", Box::new(|h, _| h["handover"] = json!(2)), "bad-bundle"),
        ("a host twice", Box::new(|h, _| h["hosts"] = json!([{"hostId": "host-a", "origin": ORIGIN_A, "secure": true}, {"hostId": "host-a", "origin": ORIGIN_A, "secure": true}])), "bad-bundle"),
        ("a host with a path", Box::new(|h, _| h["hosts"][0]["origin"] = json!("https://box-a.example:8443/x")), "bad-bundle"),
        ("secure flag off on https", Box::new(|h, _| h["hosts"][0]["secure"] = json!(false)), "bad-bundle"),
    ];
    for (what, change, code) in cases {
        let env = TestEnv::new();
        let (mut h, mut items) = (good_header(), good_items());
        change(&mut h, &mut items);
        let k2 = k2_serves(&env, h, items);
        let mut r = Receiver::new(&env);
        let e = r.start().expect_err(what);
        assert_eq!(e.reason, code, "{what}: {e:?}");
        drop(r);
        let saw = k2.join().unwrap();
        let ack = saw.ack.unwrap_or_else(|| panic!("{what}: K2 gets an ack"));
        assert_eq!(ack.get("result").and_then(Value::as_str), Some("refused"), "{what}");
        assert!(env.items.items.lock().unwrap().is_empty(), "{what}: nothing written");
    }
}

/// T33: an item that keeps coming back with an open list, or a keychain
/// that doesn't keep the list asked for: nothing secret goes into it, what
/// this run wrote is deleted, K2 gets `refused`.
#[test]
fn t33_a_squatted_name_stops_the_handover() {
    // A program re-creates the token's item right after the delete.
    let env = TestEnv::new();
    env.items.squat.lock().unwrap().push("host-a".into());
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    let e = r.start().expect_err("squatted");
    assert_eq!(e.reason, "keychain-item-squatted");
    assert!(env.item("dev.k5.connect.account", "session").is_none(), "the item written before it was deleted again");
    assert_eq!(env.item("dev.k5.connect.host-token", "host-a").unwrap(), b"squatter", "the token never went into their item");
    drop(r);
    assert_eq!(k2.join().unwrap().ack.unwrap().get("reason").and_then(Value::as_str), Some("keychain-item-squatted"));

    // The keychain stores an open list instead of the one asked for.
    let env = TestEnv::new();
    *env.items.add_stores.lock().unwrap() = Some(open_acl());
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    assert_eq!(r.start().expect_err("open list").reason, "keychain-item-squatted");
    assert!(env.items.items.lock().unwrap().is_empty(), "the item with the wrong list is deleted");
    drop(r);
    k2.join().unwrap();

    // The same at write-vault: the vault items written so far go again.
    let env = TestEnv::new();
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    r.start().unwrap();
    env.k2_stops();
    env.items.squat.lock().unwrap().push("kek".into());
    let e = r.write_vault().expect_err("kek squatted");
    assert_eq!(e.reason, "keychain-item-squatted");
    for a in ["k2-retire", "anchor", "kek.next"] {
        assert!(env.item("dev.k5.vault", a).is_none(), "{a} deleted again");
    }
    assert_eq!(env.item("dev.k5.vault", "kek").unwrap(), b"squatter");
    assert_eq!(r.write_vault().expect_err("the run ended").reason, "write-vault-before-bundle");
    drop(r);
    k2.join().unwrap();
}

/// T49 and the order rules.
#[test]
fn t49_write_vault_rules() {
    // Before a bundle.
    let env = TestEnv::new();
    let mut r = Receiver::new(&env);
    env.k2_stops();
    assert_eq!(r.write_vault().expect_err("no bundle").reason, "write-vault-before-bundle");
    // A start that failed leaves nothing to write.
    assert_eq!(r.start().expect_err("no K2").reason, "k2-not-armed");
    assert_eq!(r.write_vault().expect_err("no bundle").reason, "write-vault-before-bundle");
    assert_eq!(r.start().expect_err("once").reason, "start-again");

    // After a commit.
    let env = TestEnv::new();
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    r.start().unwrap();
    env.k2_stops();
    env.committed.store(true, Ordering::SeqCst);
    assert_eq!(r.write_vault().expect_err("committed").reason, "already-committed");
    assert!(env.item("dev.k5.vault", "kek").is_none());
    drop(r);
    k2.join().unwrap();

    // A commit already there: no start at all.
    let env = TestEnv::new();
    env.committed.store(true, Ordering::SeqCst);
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    assert_eq!(r.start().expect_err("committed").reason, "already-committed");
    assert!(!env.insp.captured.load(Ordering::SeqCst));
    drop(r);
    drop(env);
    assert!(k2.join().unwrap().request.is_none());
}

/// 12.1 / 12.3.7 item 3: the undo deletes what this run wrote, vault items
/// first, and tells K2 `rolled-back` while it still listens.
#[test]
fn abort_undoes_this_runs_items_vault_first() {
    let env = TestEnv::new();
    // An item of K5's from before this run at another name stays.
    env.items.put("dev.k5.connect.host-token", "older-host", b"keep", exact_acl(&env.items.trusted(&tok_paths()).unwrap()));
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    r.start().unwrap();
    let a = r.abort();
    assert!(a.acked);
    assert!(a.left.is_empty());
    assert_eq!(a.deleted.len(), 4);
    assert!(env.item("dev.k5.connect.account", "session").is_none());
    assert!(env.item("dev.k5.connect.host-token", "host-a").is_none());
    assert_eq!(env.item("dev.k5.connect.host-token", "older-host").unwrap(), b"keep");
    assert_eq!(r.write_vault().expect_err("aborted").reason, "write-vault-before-bundle");
    drop(r);
    let ack = k2.join().unwrap().ack.unwrap();
    assert_eq!(ack.get("result").and_then(Value::as_str), Some("rolled-back"));

    // After write-vault, an abort deletes the vault items first.
    let env = TestEnv::new();
    let k2 = k2_serves(&env, good_header(), good_items());
    let mut r = Receiver::new(&env);
    r.start().unwrap();
    env.k2_stops();
    r.write_vault().unwrap();
    env.items.calls.lock().unwrap().clear();
    let a = r.abort();
    assert_eq!(a.deleted.len(), 8);
    let calls = env.items.calls.lock().unwrap().clone();
    assert_eq!(&calls[..4], ["delete kek", "delete kek.next", "delete anchor", "delete k2-retire"]);
    assert!(env.items.items.lock().unwrap().is_empty());
    drop(r);
    k2.join().unwrap();
}

// ── The control pipe (T8d) ───────────────────────────────────────────

#[test]
fn t8d_the_control_pipe_takes_three_verbs_and_no_payload() {
    assert_eq!(control::parse("{\"verb\":\"start\"}\n").unwrap(), "start");
    assert_eq!(control::parse("{\"verb\":\"write-vault\"}").unwrap(), "write-vault");
    assert_eq!(control::parse("{\"verb\":\"abort\"}").unwrap(), "abort");
    assert_eq!(control::parse("{\"verb\":\"get\"}").unwrap_err().reason, "verb-not-allowed");
    assert_eq!(control::parse("{\"verb\":\"read-vault\"}").unwrap_err().reason, "verb-not-allowed");
    assert_eq!(control::parse("{\"verb\":\"write-vault\",\"key\":\"00\"}").unwrap_err().reason, "payload-not-allowed");
    assert_eq!(control::parse("{\"verb\":\"start\",\"home\":\"/tmp/x\"}").unwrap_err().reason, "payload-not-allowed");
    assert_eq!(control::parse("start").unwrap_err().reason, "bad-request");
    assert_eq!(control::parse("[\"start\"]").unwrap_err().reason, "bad-request");
}

fn pipe(env: &TestEnv, input: &str) -> (i32, Vec<Value>, String) {
    let mut r = Receiver::new(env);
    let mut out = Vec::new();
    let code = control::serve(&mut r, &mut BufReader::new(input.as_bytes()), &mut out);
    let text = String::from_utf8(out).unwrap();
    let lines = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    (code, lines, text)
}

#[test]
fn the_control_pipe_runs_a_handover_and_never_answers_a_secret() {
    let env = TestEnv::new();
    let k2 = k2_serves(&env, good_header(), good_items());
    // K2 stops while the app waits; here it has stopped before the second
    // write-vault (the inspector reads it at each ask).
    let alive = env.insp.alive.clone();
    let input = "{\"verb\":\"get\"}\n{\"verb\":\"start\"}\n{\"verb\":\"write-vault\",\"key\":\"x\"}\n{\"verb\":\"write-vault\"}\n";
    // First run: K2 still runs at write-vault, then the pipe closes: undone.
    let (code, lines, text) = pipe(&env, input);
    assert_eq!(code, 1);
    assert_eq!(lines[0]["reason"], "verb-not-allowed");
    assert_eq!(lines[1]["ok"], true);
    assert_eq!(lines[1]["received"]["hosts"][0]["hostId"], "host-a");
    assert_eq!(lines[2]["reason"], "payload-not-allowed");
    assert_eq!(lines[3]["reason"], "k2-still-running");
    for s in [SESSION, TOKEN_A, PASS_A, VOICE, KEK, ANCHOR] {
        assert!(!text.contains(std::str::from_utf8(s).unwrap()), "a secret on the pipe");
    }
    assert!(env.items.items.lock().unwrap().is_empty(), "the pipe closed early: undone");
    assert_eq!(k2.join().unwrap().ack.unwrap().get("result").and_then(Value::as_str), Some("rolled-back"));

    // Second run: K2 has stopped: write-vault works and the helper ends.
    let k2 = k2_serves(&env, good_header(), good_items());
    alive.store(false, Ordering::SeqCst);
    let (code, lines, _) = pipe(&env, "{\"verb\":\"start\"}\n{\"verb\":\"write-vault\"}\n{\"verb\":\"abort\"}\n");
    assert_eq!(code, 0);
    assert_eq!(lines.len(), 2, "the helper ends after write-vault");
    assert_eq!(lines[1]["vault"]["written"][3], "dev.k5.vault/kek");
    assert_eq!(env.item("dev.k5.vault", "kek").unwrap(), KEK, "a finished run keeps what it wrote");
    assert!(k2.join().unwrap().ack.is_none());

    // An overlong line is refused and skipped.
    let env = TestEnv::new();
    let long = format!("{{\"verb\":\"{}\"}}\n{{\"verb\":\"abort\"}}\n", "x".repeat(400));
    let (code, lines, _) = pipe(&env, &long);
    assert_eq!(code, 0);
    assert_eq!(lines[0]["reason"], "line-too-long");
    assert_eq!(lines[1]["ok"], true);

    // A line past the skip limit ends the run (nothing after it is read).
    let env = TestEnv::new();
    let endless = format!("{{\"verb\":\"{}\"}}\n{{\"verb\":\"abort\"}}\n", "x".repeat(control::MAX_SKIP as usize + 1024));
    let (code, lines, _) = pipe(&env, &endless);
    assert_eq!(code, 1);
    assert_eq!(lines.len(), 1, "only the refusal: {lines:?}");
    assert_eq!(lines[0]["reason"], "line-too-long");
}

/// A write-vault that fails for good ends the helper, and the run takes
/// back the sign-ins it saved at start (the engine's undo finds nothing
/// of this run's left).
#[test]
fn a_failed_write_vault_on_the_pipe_takes_back_the_whole_run() {
    let env = TestEnv::new();
    let k2 = k2_serves(&env, good_header(), good_items());
    env.k2_stops();
    env.items.squat.lock().unwrap().push("kek".into());
    let (code, lines, _) = pipe(&env, "{\"verb\":\"start\"}\n{\"verb\":\"write-vault\"}\n{\"verb\":\"abort\"}\n");
    assert_eq!(code, 1);
    assert_eq!(lines.len(), 2, "the helper ends at the refusal");
    assert_eq!(lines[1]["reason"], "keychain-item-squatted");
    let left: Vec<(String, String)> = env.items.items.lock().unwrap().keys().cloned().collect();
    assert_eq!(left, [("dev.k5.vault".to_string(), "kek".to_string())], "only the squatter's own item is left");
    k2.join().unwrap();
}

// ── The whole handover against K2's own serve code ───────────────────

#[cfg(k2_bridge_serve)]
mod against_k2s_serve {
    use super::*;
    use crate::k5_bridge::keychain::{Keychain, MemKeychain};
    use crate::k5_bridge::peer::{K2_APP_ID, RECEIVER_ID};
    use crate::k5_bridge::secret_buf::SecretBuf;
    use crate::k5_bridge::serve::{handle, Arm, Deps, End, Event};

    struct K2Peers(Mutex<VecDeque<PeerFacts>>);
    struct Fixed(PeerFacts);
    impl CapturedPeer for Fixed {
        fn facts(&mut self, _who: &Identity) -> Result<PeerFacts, String> {
            Ok(self.0.clone())
        }
        fn recheck(&self, _who: &Identity) -> Result<(), String> {
            Ok(())
        }
    }
    impl PeerInspector for K2Peers {
        fn capture(&self, _s: &UnixStream) -> Result<Box<dyn CapturedPeer>, String> {
            Ok(Box::new(Fixed(self.0.lock().unwrap().pop_front().ok_or("no peer")?)))
        }
    }

    fn app_facts() -> PeerFacts {
        PeerFacts { uid: UID, satisfies_requirement: true, identifier: Some(K2_APP_ID.into()), cs_status: cs::VALID | cs::RUNTIME, brand_mark: Some("k2".into()), ..Default::default() }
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
            executable: Some("/Applications/K5.app/Contents/Helpers/K5 Handover.app/Contents/MacOS/k5-handover".into()),
            ..Default::default()
        }
    }

    /// K2 0.46.20's serve (the real code) hands its items to the helper
    /// (the real code): K5 ends with byte-equal items under its own names,
    /// K2 records the serve with its freeze and no `stored`.
    #[test]
    fn k2s_serve_to_k5s_helper() {
        let kc = MemKeychain::new();
        kc.put_own("dev.k2.vault", "kek", KEK);
        kc.put_own("dev.k2.vault", "anchor", ANCHOR);
        let peers = K2Peers(Mutex::new(VecDeque::from([app_facts(), receiver_facts()])));
        let events = Mutex::new(Vec::new());
        let audits = Mutex::new(Vec::new());
        let read_connect = |buf: &mut SecretBuf| -> Result<Option<std::ops::Range<usize>>, String> { Ok(Some(buf.push(SESSION).map_err(|e| e.to_string())?)) };
        let random32 = |b: &mut [u8; 32]| -> Result<(), String> {
            *b = RETIRE;
            Ok(())
        };
        let audit = |c: &str, d: &str| audits.lock().unwrap().push(format!("{c}: {d}"));
        let record = |e: Event| events.lock().unwrap().push(e);
        let deps = Deps {
            inspector: &peers,
            keychain: &kc,
            own_uid: UID,
            floor: Version::parse("0.47.0").unwrap(),
            k5_app: "/Applications/K5.app".into(),
            from_version: crate::takeover_marker::bridge_version().into(),
            vault_service: "dev.k2.vault".into(),
            connect_service: "dev.k2.connect.account".into(),
            read_connect: &read_connect,
            random32: &random32,
            audit_refused: &audit,
            record: &record,
        };
        let mut arm = Arm::new();
        // K2's app hands its items to its daemon.
        let (server, mut app) = UnixStream::pair().unwrap();
        let t = std::thread::spawn(move || {
            let items = [
                (entry(tag::HOST_TOKEN, "dev.k2.connect.host-token", "host-a", Some(ORIGIN_A)), TOKEN_A),
                (entry(tag::HOST_PASSWORD, "dev.k2.connect.host-password", "host-a", Some(ORIGIN_A)), PASS_A),
                (entry(tag::VOICE_DEVICE, "dev.k2.voice.device", "device-1", None), VOICE),
            ];
            write_frame(&mut app, json!({"v": 1, "verb": "app-set", "hosts": [{"hostId": "host-a", "origin": ORIGIN_A, "secure": true, "serverId": "00ff"}]}), &items).unwrap();
            read_frame(&mut app).unwrap().header
        });
        assert_eq!(handle(server, &deps, &mut arm), End::AppSet { items: 3 });
        assert_eq!(t.join().unwrap()["result"], "ok");
        // K5's helper receives.
        let env = TestEnv::new();
        let (server, helper) = UnixStream::pair().unwrap();
        env.conns.lock().unwrap().push_back(helper);
        std::thread::scope(|s| {
            let k2 = s.spawn(|| handle(server, &deps, &mut arm));
            let mut r = Receiver::new(&env);
            let got = r.start().expect("start against K2's serve");
            assert_eq!(got.hosts[0].server_id.as_deref(), Some("00ff"));
            assert_eq!(got.session_sha256.as_deref(), Some(crate::k5_bridge::records::session_sha256(SESSION).as_str()));
            env.k2_stops();
            r.write_vault().expect("write-vault");
            drop(r);
            // The helper closed with no ack: K2 records none (its freeze holds).
            assert_eq!(k2.join().unwrap(), End::Served { ack: "none".into() });
        });
        for (svc, acct, want) in [
            ("dev.k5.vault", "kek", KEK),
            ("dev.k5.vault", "anchor", ANCHOR),
            ("dev.k5.vault", "k2-retire", &RETIRE[..]),
            ("dev.k5.connect.account", "session", SESSION),
            ("dev.k5.connect.host-token", "host-a", &bound_secret(ORIGIN_A, TOKEN_A)[..]),
            ("dev.k5.connect.host-password", "host-a", &bound_secret(ORIGIN_A, PASS_A)[..]),
            ("dev.k5.voice.device", "device-1", VOICE),
        ] {
            assert_eq!(env.item(svc, acct).as_deref(), Some(want), "{svc}/{acct}");
        }
        assert!(env.item("dev.k5.vault", "kek.next").is_none());
        // K2's own items are untouched (K5 never deletes them before its
        // commit; the retire modes do, later).
        assert_eq!(kc.get("dev.k2.vault", "kek").unwrap(), KEK);
        assert!(kc.accounts("dev.k2.vault").unwrap().contains(&"k5-retire".to_string()));
        let ev = events.lock().unwrap().clone();
        assert!(matches!(&ev[0], Event::Serving { peer_identifier, .. } if peer_identifier == RECEIVER_ID));
        assert!(matches!(&ev[1], Event::Ack { result, .. } if result == "none"));
        assert!(audits.lock().unwrap().is_empty());
    }
}

// ── The undo: every item the handover wrote under K5's names ─────────

#[test]
fn the_undo_removes_the_connect_session_tokens_and_vault() {
    use crate::k5_bridge::keychain::MemKeychain;
    let n = names();
    let kc = MemKeychain::new();
    kc.put_own(&n.vault, "kek", KEK);
    kc.put_own(&n.vault, "kek.next", KEK);
    kc.put_own(&n.connect, "session", SESSION);
    kc.put_own(&n.host_token, "a", b"t");
    kc.put_own(&n.host_password, "a", b"p");
    kc.put_own(&n.voice, "phone", VOICE);
    kc.put_own("dev.k2.vault", "kek", KEK);
    kc.put_own("dev.k2.connect.host-token", "a", b"k2's own");
    // Once committed nothing is touched.
    assert!(delete_k5_handover_items(&kc, &n, true).is_err());
    assert_eq!(kc.len(), 8);
    let gone = delete_k5_handover_items(&kc, &n, false).unwrap();
    assert_eq!(gone.len(), 6, "{gone:?}");
    // The vault's go first.
    assert!(gone[0].starts_with("dev.k5.vault/") && gone[1].starts_with("dev.k5.vault/"), "{gone:?}");
    // K2's items stay.
    assert_eq!(kc.len(), 2);
    assert!(kc.has("dev.k2.vault", "kek") && kc.has("dev.k2.connect.host-token", "a"));
}

/// PRD 6.5: the helper turns core dumps off for good before anything.
#[cfg(unix)]
#[test]
fn no_core_dumps_for_good() {
    control::no_core_dumps().expect("core dumps off");
    let mut now = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
    // SAFETY: a valid out pointer.
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut now) }, 0);
    assert_eq!((now.rlim_cur, now.rlim_max), (0, 0), "the ceiling too");
    // Nothing can raise it again.
    let back = libc::rlimit { rlim_cur: 1 << 20, rlim_max: 1 << 20 };
    // SAFETY: a valid rlimit.
    assert_ne!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &back) }, 0, "raised again");
}

/// An origin with a control character is never one a sign-in binds to.
#[test]
fn an_origin_with_a_control_character_isnt_plain() {
    assert!(plain_origin("https://lab.k2.dev:443"));
    for o in ["https://lab\n.k2.dev:443", "https://lab.k2.dev\u{0}:443", "https://lab.k2.dev:443\n", "https://lab\u{1b}[2J:443", "https://lab\u{202e}ved.2k:443", "https://lаb.k2.dev:443"] {
        assert!(!plain_origin(o), "{o:?}");
    }
}

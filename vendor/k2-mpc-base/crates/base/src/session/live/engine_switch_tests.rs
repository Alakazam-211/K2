//! The engine switch's session rows (`engine_switch.rs`), through real sessions and the
//! manager's verbs: round trips both ways (plain, Unicode with a BOM and CRLF, many authors),
//! identity, the checks before and after the commit and their restores, busy and live sessions
//! (the lock held through the check), the gate and the limits, the native engine's row at the
//! head, the old copy (revert, carry, confirm), erasure while a switch is pending and after it
//! is confirmed, and an open's restore of a switch that wasn't verified.
//!
//! Each row's own asserts say `row:`; a plant (`MPC_BETA_PLANT`) fails the rows
//! `tools/tests/full.sh` names, each at such an assert.

// a build without the native engine runs one row of these (the switch needs the engine), so
// some helpers and imports serve the native build alone
#![allow(dead_code, unused_imports)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
#[cfg(feature = "native")]
use crate::session::NativeKeysFor;
use crate::session::{
    DocEngine, LogQuery, Participant, ParticipantKind, SessionManager, Stay, SwitchOptions,
    Switched, TextFilePack,
};
use crate::store::{DocKey, DocStore};

/// The text pack, its file limit above the native engine's live-text cap (so the cap, not the
/// pack, is what a doc meets).
const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

struct H {
    now: AtomicU64,
    events: Mutex<Vec<AuditEvent>>,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        self.events.lock().unwrap().push(e.clone());
    }
}

/// The host's keys: per doc, from its native id under a fixed master; every ask noted.
#[cfg(feature = "native")]
#[derive(Default)]
struct Keys {
    asked: Mutex<Vec<crate::NativeDocId>>,
    /// Have no keys for any doc (a host whose key service has none for it).
    none: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "native")]
fn key_bytes(label: &[u8], id: &crate::NativeDocId) -> [u8; 32] {
    let mut m = b"engine switch rows master ".to_vec();
    m.extend_from_slice(label);
    m.extend_from_slice(&id.bytes());
    crate::hash::sha256(&m)
}

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        self.asked.lock().unwrap().push(*id);
        if self.none.load(Ordering::SeqCst) {
            return None;
        }
        Some(crate::NativeKeys::new(
            key_bytes(b"digest", id),
            key_bytes(b"secret", id),
        ))
    }
}

struct Fx {
    dir: std::path::PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    #[cfg(feature = "native")]
    keys: Arc<Keys>,
    mgr: Option<SessionManager>,
    beta: bool,
    with_keys: bool,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(m) = self.mgr.take() {
            let _ = m.release();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn config(beta: bool) -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: beta,
        ..Config::default()
    }
}

impl Fx {
    fn new(tag: &str) -> Fx {
        Fx::with(tag, true, true)
    }

    fn with(tag: &str, beta: bool, with_keys: bool) -> Fx {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "k2mb-switch-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let host = Arc::new(H {
            now: AtomicU64::new(1_900_000_000_000),
            events: Mutex::new(Vec::new()),
        });
        let mut fx = Fx {
            dir,
            store,
            host,
            #[cfg(feature = "native")]
            keys: Arc::new(Keys::default()),
            mgr: None,
            beta,
            with_keys,
        };
        fx.restart();
        fx
    }

    /// Close every session and open the store with a new manager (a restart).
    fn restart(&mut self) {
        if let Some(m) = self.mgr.take() {
            let _ = m.release();
        }
        let m = SessionManager::new(self.store.clone(), self.host.clone(), config(self.beta));
        #[cfg(feature = "native")]
        let m = match self.with_keys {
            true => m.with_native_keys(self.keys.clone()),
            false => m,
        };
        self.mgr = Some(m);
    }

    fn m(&self) -> &SessionManager {
        self.mgr.as_ref().expect("a manager")
    }

    fn make(&self, k: &DocKey, bytes: &[u8], native: bool) -> Arc<Session> {
        #[cfg(feature = "native")]
        let opts = crate::session::OpenOptions::new().engine(engine(native));
        #[cfg(not(feature = "native"))]
        let opts = {
            assert!(!native);
            crate::session::OpenOptions::new()
        };
        let s = self
            .m()
            .open_with(Arc::new(MD), k, Some(bytes), &opts)
            .unwrap();
        assert_eq!(s.is_native_for_tests().unwrap(), native, "its engine");
        s
    }

    fn open(&self, k: &DocKey) -> Arc<Session> {
        self.m().open(Arc::new(MD), k, None).unwrap()
    }

    fn id(&self, k: &DocKey) -> DocId {
        self.store.find(k).unwrap().expect("the doc is stored")
    }

    /// The store file's bytes, hashed: "nothing written" compares them.
    fn file_sha(&self) -> [u8; 32] {
        crate::hash::sha256(&std::fs::read(self.dir.join("docs.redb")).unwrap())
    }

    fn events(&self) -> Vec<AuditEvent> {
        self.host.events.lock().unwrap().clone()
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn who(pid: &str, kind: ParticipantKind) -> Participant {
    Participant::new(pid, pid, "#123456", kind, "tab")
}

fn join(s: &Session, pid: &str, kind: ParticipantKind) -> ConnId {
    s.join(who(pid, kind), Stay::Held).unwrap().conn
}

fn native_bit(s: &DocStore) -> bool {
    s.required_features().unwrap() & crate::store::FEATURE_NATIVE != 0
}

fn engine(native: bool) -> DocEngine {
    #[cfg(feature = "native")]
    if native {
        return DocEngine::Native;
    }
    assert!(!native);
    DocEngine::Standard
}

/// Switch doc `k` to `to_native`'s engine, by `ada`.
fn switch(fx: &Fx, k: &DocKey, to_native: bool) -> Result<Switched> {
    let opts = SwitchOptions::new();
    if to_native {
        return fx.m().switch_to_native(Arc::new(MD), k, "ada", &opts);
    }
    fx.m().switch_to_standard(Arc::new(MD), k, "ada", &opts)
}

/// A doc as people read it, through a reader's connection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct View {
    texts: Vec<(String, String)>,
    file: Vec<u8>,
    porcelain: String,
    lines: Vec<String>,
    /// The log (changes and versions), the switch's own version left out.
    log: Vec<String>,
    approvals: Vec<String>,
    version: Seq,
}

fn view(s: &Session, reader: ConnId) -> View {
    let r = s.read(reader).unwrap();
    let blame = s.blame(reader, ROOT, None).unwrap();
    let log = s
        .log(reader, &LogQuery::default())
        .unwrap()
        .into_iter()
        .map(|i| format!("{i:?}"))
        .filter(|i| !i.contains(crate::store::SWITCH_VERSION_NAME))
        .collect();
    View {
        texts: r.text_by_root.clone(),
        file: r.bytes.clone(),
        porcelain: blame.porcelain(),
        lines: blame.lines.iter().map(unnumbered).collect(),
        log,
        approvals: s
            .approvals(reader)
            .unwrap()
            .into_iter()
            .map(|a| format!("{a:?}"))
            .collect(),
        version: r.version,
    }
}

/// A blame line without its number (an edit above it moves it).
fn unnumbered(l: &crate::session::BlameLine) -> String {
    let mut l = l.clone();
    l.line = 0;
    format!("{l:?}")
}

type Script = fn(&Session, &dyn Fn(&str, ParticipantKind) -> ConnId);

/// A doc made on `native`'s engine from `first`, worked by `script` through a session.
fn worked(fx: &Fx, k: &DocKey, native: bool, first: &str, script: Script) {
    let s = fx.make(k, first.as_bytes(), native);
    let j = |pid: &str, kind: ParticipantKind| join(&s, pid, kind);
    script(&s, &j);
}

/// Doc `k` through a switch to the other engine and back, each hop through the manager's
/// verbs and real sessions: at each, the text and the file equal, blame's porcelain equal,
/// the log, versions and approvals equal, the head unchanged; then the next edit is at the head
/// plus one and blames only its own line. Each hop's switch is confirmed before the next.
fn round_trip(fx: &Fx, k: &DocKey, what: &str) -> u64 {
    let start = fx.open(k).is_native_for_tests().unwrap();
    let mut hops = 0;
    for to in [!start, start] {
        let s = fx.open(k);
        let r = join(&s, "reader", ParticipantKind::Person);
        let before = view(&s, r);
        assert!(
            before.lines.len() > 2 && before.version > 2,
            "{what}: a worked doc (the vacuous-pass guard)"
        );
        let sw = switch(fx, k, to)
            .unwrap_or_else(|e| panic!("row: {what}: hop {hops}: the switch failed: {e:?}"));
        assert!(
            !sw.already,
            "row: {what}: hop {hops}: a switch, not a no-op"
        );
        assert_eq!(sw.to, engine(to), "row: {what}: hop {hops}: its target");
        println!(
            "{what}: hop {hops} to {:?}: runs {}, clients {}, roots live {} stand-in {} cleared {}, \
             parked rows {} bytes {}, lock {} ms",
            sw.to,
            sw.runs,
            sw.clients_minted,
            sw.roots_live,
            sw.roots_stand_in,
            sw.roots_cleared,
            sw.parked_rows,
            sw.parked_bytes,
            sw.lock_ms
        );
        drop(s);
        let s = fx.open(k);
        assert_eq!(
            s.is_native_for_tests().unwrap(),
            to,
            "row: {what}: hop {hops}: the reopened doc is on the new engine"
        );
        let r = join(&s, "reader", ParticipantKind::Person);
        let after = view(&s, r);
        assert_eq!(
            after.texts, before.texts,
            "row: {what}: hop {hops}: the text"
        );
        assert_eq!(
            after.file, before.file,
            "row: {what}: hop {hops}: the file bytes"
        );
        assert_eq!(
            after.porcelain, before.porcelain,
            "row: {what}: hop {hops}: blame's porcelain"
        );
        assert_eq!(after.log, before.log, "row: {what}: hop {hops}: the log");
        assert_eq!(
            after.approvals, before.approvals,
            "row: {what}: hop {hops}: the approvals"
        );
        assert_eq!(
            after.version, before.version,
            "row: {what}: hop {hops}: the head (seqs unchanged)"
        );
        // the next edit: at the head plus one, and blamed alone
        let p = join(&s, "nia", ParticipantKind::Person);
        let e = s
            .edit(
                p,
                vec![Edit::Text {
                    root: ROOT.into(),
                    hunks: vec![Hunk {
                        start: 0,
                        end: 0,
                        insert: "the next line\n".into(),
                    }],
                }],
                None,
            )
            .unwrap();
        assert_eq!(
            e.version,
            before.version + 1,
            "row: {what}: hop {hops}: the next edit is at the head plus one"
        );
        let b = s.blame(r, ROOT, None).unwrap();
        assert_eq!(
            (b.lines[0].change, b.lines[0].author.as_str()),
            (Some(before.version + 1), "nia"),
            "row: {what}: hop {hops}: the next edit's line blames it"
        );
        let rest: Vec<String> = b.lines[1..].iter().map(unnumbered).collect();
        assert_eq!(
            rest, before.lines,
            "row: {what}: hop {hops}: every other line blames as before"
        );
        fx.m().confirm_switch(k, "ada").unwrap();
        hops += 1;
    }
    hops
}

fn round_trips(tag: &str, first: &str, script: Script) {
    for native in [false, true] {
        let fx = Fx::new(tag);
        let k = key("d.md");
        worked(&fx, &k, native, first, script);
        let what = format!("{tag} from {:?}", engine(native));
        let hops = round_trip(&fx, &k, &what);
        assert_eq!(hops, 2, "row: {what}: both hops ran");
        println!("{what}: round trip equal at both hops");
    }
}

// ------------------------------------------------------------------------------- round trips

/// Plain text, both ways (the standard engine to the native engine and back, and the native
/// engine to the standard engine and back). `switch-skips-commit` fails at the reopen.
#[cfg(feature = "native")]
#[test]
fn switch_round_trip_plain() {
    round_trips(
        "plain",
        "# Plan\n\nfirst\n",
        super::remint_tests::plain_script,
    );
}

/// Astral emoji, ZWJ sequences, combining marks, CJK and RTL text, in a file with a BOM and
/// CRLF line endings (the codec), both ways.
#[cfg(feature = "native")]
#[test]
fn switch_round_trip_unicode() {
    round_trips(
        "unicode",
        "\u{feff}# Plan\r\n\r\nfirst\r\n",
        super::remint_tests::unicode_script,
    );
}

/// Many authors interleaved (many runs), both ways.
#[cfg(feature = "native")]
#[test]
fn switch_round_trip_many_authors() {
    round_trips(
        "authors",
        "# Plan\n\nfirst\n",
        super::remint_tests::large_script,
    );
}

/// The doc's id, key, hash key, codec and native doc id are the same after each switch, and
/// back on the native engine it runs under the same keys.
#[cfg(feature = "native")]
#[test]
fn switch_keeps_identity() {
    let fx = Fx::new("identity");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        true,
        "\u{feff}# T\r\nfirst\r\n",
        super::remint_tests::plain_script,
    );
    let id = fx.id(&k);
    let ident = |fx: &Fx| {
        let m = fx.store.meta(id).unwrap();
        (
            fx.store.find(&k).unwrap(),
            m.key.clone(),
            fx.store.doc_key(id).unwrap(),
            m.codec.clone(),
            crate::NativeDocId::new(fx.store.native_salt().unwrap(), id),
        )
    };
    let before = ident(&fx);
    fx.keys.asked.lock().unwrap().clear();
    for (n, to) in [false, true].into_iter().enumerate() {
        switch(&fx, &k, to).expect("row: the switch");
        fx.m().confirm_switch(&k, "ada").expect("row: the confirm");
        assert_eq!(ident(&fx), before, "row: hop {n}: the doc's identity");
        assert_eq!(
            fx.open(&k).is_native_for_tests().unwrap(),
            to,
            "row: hop {n}: the engine"
        );
    }
    let asked = fx.keys.asked.lock().unwrap().clone();
    assert!(!asked.is_empty(), "row: the keys were asked for");
    assert!(
        asked.iter().all(|a| *a == before.4),
        "row: every ask names the doc's own native id (the same keys)"
    );
}

/// The keys never reach the store: a byte scan after a switch, a confirm and a revert finds
/// neither.
#[cfg(feature = "native")]
#[test]
fn switch_keys_never_in_store() {
    let fx = Fx::new("keys");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let nid = crate::NativeDocId::new(fx.store.native_salt().unwrap(), fx.id(&k));
    let (d, s) = (key_bytes(b"digest", &nid), key_bytes(b"secret", &nid));
    let scan = |what: &str| {
        let found = fx.store.scan_for(&[&d, &s]).unwrap();
        assert!(found.is_empty(), "row: after {what}: a key in the store");
    };
    switch(&fx, &k, true).expect("row: the switch");
    scan("the switch");
    fx.m()
        .revert_switch(Arc::new(MD), &k, "ada")
        .expect("row: the revert");
    scan("the revert");
    switch(&fx, &k, true).expect("row: the switch");
    fx.m().confirm_switch(&k, "ada").expect("row: the confirm");
    scan("the confirm");
}

// ------------------------------------------------------------------------------ the checks

/// A test fixture drops the target's last character: refused `MPC-E192` `check: text` before
/// anything is written (the store file unchanged), and the session still open.
/// `switch-verify-skipped` (the corrupted target commits) fails at the file.
#[cfg(feature = "native")]
#[test]
fn switch_verifies_before_commit() {
    for native in [false, true] {
        let fx = Fx::new("verify");
        let k = key("d.md");
        worked(
            &fx,
            &k,
            native,
            "# T\nfirst\n",
            super::remint_tests::plain_script,
        );
        let s = fx.open(&k);
        let p = join(&s, "ada", ParticipantKind::Person);
        // the store's salt for native doc ids is minted at its first ask (a store-wide value)
        fx.store.native_salt().unwrap();
        let sha = fx.file_sha();
        SWITCH_CORRUPT.with(|c| c.set(Some(Corrupt::DropLastChar)));
        let e = switch(&fx, &k, !native).expect_err("row: refused");
        SWITCH_CORRUPT.with(|c| c.set(None));
        assert_eq!(
            e,
            SessionError::EngineSwitchMismatch {
                check: crate::store::SwitchCheck::Text,
                root: Some(ROOT.into())
            },
            "row: from {native}: refused E192 text"
        );
        assert_eq!(e.report().id(), "MPC-E192");
        assert_eq!(
            fx.file_sha(),
            sha,
            "row: from {native}: the store file unchanged"
        );
        let t = s.read(p).unwrap().text_by_root[0].1.clone();
        s.replace_text(p, ROOT, &format!("{t}still open\n"))
            .expect("row: the session is still open");
        assert_eq!(s.is_native_for_tests().unwrap(), native);
    }
}

/// The rows read back after the commit differ from the plan (a byte changed in its write):
/// refused `MPC-E192` `check: commit`, the doc restored byte for byte on its old engine (the
/// switch's version aside), no old copy left. And blame differing after the commit (two fresh
/// clients' owners swapped by a fixture): `check: blame`, restored the same way.
#[cfg(feature = "native")]
#[test]
fn switch_post_commit_mismatch_restores() {
    use crate::store::engine_switch_tests::{dump, has_switch_table, less_version};
    let mut seen = 0;
    for native in [false, true] {
        for (case, check) in [
            ("commit", crate::store::SwitchCheck::Commit),
            ("blame", crate::store::SwitchCheck::Blame),
        ] {
            let fx = Fx::new("post-commit");
            let k = key("d.md");
            worked(
                &fx,
                &k,
                native,
                "# T\nfirst\n",
                super::remint_tests::plain_script,
            );
            let id = fx.id(&k);
            let _s = fx.open(&k);
            let before = dump(&fx.store, id);
            match case {
                "commit" => crate::store::SWITCH_FLIP_ROW.with(|c| c.set(true)),
                _ => SWITCH_CORRUPT.with(|c| c.set(Some(Corrupt::SwapOwners))),
            }
            let e = switch(&fx, &k, !native).expect_err("row: refused");
            SWITCH_CORRUPT.with(|c| c.set(None));
            crate::store::SWITCH_FLIP_ROW.with(|c| c.set(false));
            assert!(
                matches!(&e, SessionError::EngineSwitchMismatch { check: c, .. } if *c == check),
                "row: {case} from {native}: refused E192 {check:?}: {e:?}"
            );
            let vid = fx
                .store
                .version_infos(id)
                .unwrap()
                .last()
                .map(|v| v.id)
                .unwrap();
            assert_eq!(
                less_version(dump(&fx.store, id), id, vid),
                before,
                "row: {case} from {native}: every row byte-equal to before (the version aside)"
            );
            assert!(
                !has_switch_table(&fx.store),
                "row: {case}: no old copy left"
            );
            assert_eq!(
                fx.open(&k).is_native_for_tests().unwrap(),
                native,
                "row: the old engine"
            );
            seen += 1;
        }
    }
    assert_eq!(seen, 4);
}

// ------------------------------------------------------------------------- busy and live

/// Busy, each refused `MPC-E191` with nothing changed and the session open: another live
/// instance holds the native doc (its cut or purge may run there), and the file can't be
/// written at the head. `switch-open-check-skipped` fails at the first.
#[cfg(feature = "native")]
#[test]
fn switch_refused_while_busy() {
    // another live instance of the native doc
    let fx = Fx::new("busy");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        true,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let s = fx.open(&k);
    let p = join(&s, "ada", ParticipantKind::Person);
    let other = fx.store.hold_native(fx.id(&k));
    let sha = fx.file_sha();
    let e = switch(&fx, &k, false);
    assert!(
        matches!(e, Err(SessionError::EngineSwitchBusy { .. })),
        "row: another instance: refused E191: {e:?}"
    );
    assert_eq!(fx.file_sha(), sha, "row: another instance: nothing written");
    drop(other);
    s.replace_text(p, ROOT, "# T\nafter the refusal\n")
        .expect("row: another instance: the session is open");
    // the file can't be written: it became a folder
    let fx = Fx::new("busy-file");
    let k = key("f.md");
    let path = fx.dir.join("ws").join("f.md");
    std::fs::write(&path, "# T\nfirst\n").unwrap();
    let s = fx
        .m()
        .open_file(Arc::new(MD), &k, &path, &fx.dir.join("ws"))
        .unwrap();
    let p = join(&s, "ada", ParticipantKind::Person);
    s.replace_text(p, ROOT, "# T\nedited, not yet written\n")
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let e = switch(&fx, &k, true);
    assert!(
        matches!(e, Err(SessionError::EngineSwitchBusy { .. })),
        "row: the file: refused E191: {e:?}"
    );
    assert!(!s.is_native_for_tests().unwrap());
    assert_eq!(
        s.read(p).unwrap().text_by_root[0].1,
        "# T\nedited, not yet written\n",
        "row: the file: the doc as it was, its session open"
    );
}

/// A person and an agent joined (the agent holding a claim): after the switch each roster
/// subscription ends with `Closed { engine_switched }` (the claim ended `left` before it), later
/// calls get `MPC-E519`, and the rejoin is on the new engine with the text equal.
/// `switch-keeps-session` fails at the later call.
#[cfg(feature = "native")]
#[test]
fn switch_closes_the_session() {
    let fx = Fx::new("closes");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let s = fx.open(&k);
    let p = join(&s, "ada", ParticipantKind::Person);
    let a = join(&s, "agent-a", ParticipantKind::Agent);
    let rp = s.subscribe_roster(p).unwrap();
    let ra = s.subscribe_roster(a).unwrap();
    s.claim(
        a,
        crate::session::LineRange {
            root: ROOT.into(),
            first: 1,
            last: 1,
        },
        None,
        None,
        false,
    )
    .unwrap();
    let text = s.read(p).unwrap().text_by_root[0].1.clone();
    let sw = switch(&fx, &k, true).expect("row: the switch");
    let conns: Vec<ConnId> = sw.connections.iter().map(|(c, _)| *c).collect();
    assert!(
        conns.contains(&p) && conns.contains(&a),
        "row: the closed session's members: {:?}",
        sw.connections
    );
    for (who, rx) in [("ada", rp), ("agent-a", ra)] {
        let evs: Vec<RosterEvent> = rx.try_iter().collect();
        assert_eq!(
            evs.last(),
            Some(&RosterEvent::Closed {
                reason: ENGINE_SWITCHED
            }),
            "row: {who}'s roster ends Closed engine_switched"
        );
        assert!(
            evs.iter().any(|e| matches!(
                e,
                RosterEvent::ClaimEnded {
                    how: awareness::ClaimEnd::Left,
                    ..
                }
            )),
            "row: {who}'s roster: the claim ended left"
        );
    }
    let e = s.replace_text(p, ROOT, "# T\nlate\n").unwrap_err();
    assert_eq!(
        e,
        SessionError::Closed {
            reason: ENGINE_SWITCHED
        },
        "row: a later call gets E519"
    );
    assert_eq!(e.report().id(), "MPC-E519", "row: E519");
    assert!(
        fx.events().iter().any(|e| matches!(
            e,
            AuditEvent::EngineSwitched { by, .. } if by == "ada"
        )),
        "row: the host heard the switch"
    );
    let s = fx.open(&k);
    assert!(s.is_native_for_tests().unwrap(), "row: the rejoin's engine");
    let p = join(&s, "ada", ParticipantKind::Person);
    assert_eq!(s.read(p).unwrap().text_by_root[0].1, text, "row: the text");
}

/// A verb on another thread while the switch holds the doc's lock, once in the build window
/// and once after the commit (before its check marks it verified): it waits, then gets
/// `MPC-E519`; it never lands in the old engine and never sees the switch unverified.
/// `switch-unlocked-build` fails at the first window's verb.
#[cfg(feature = "native")]
#[test]
fn switch_waits_then_closes() {
    for (n, at) in [SwitchPoint::Build, SwitchPoint::Committed]
        .into_iter()
        .enumerate()
    {
        let fx = Fx::new("waits");
        let k = key("d.md");
        worked(
            &fx,
            &k,
            false,
            "# T\nfirst\n",
            super::remint_tests::plain_script,
        );
        let s = fx.open(&k);
        let p = join(&s, "ada", ParticipantKind::Person);
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<EditResult>>();
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let other = {
            let s = s.clone();
            let finished = finished.clone();
            std::thread::spawn(move || {
                // the switch may end without reaching the window: nothing to do then
                if go_rx.recv().is_err() {
                    return;
                }
                let r = s.replace_text(p, ROOT, "# T\nfrom the other thread\n");
                finished.store(true, Ordering::SeqCst);
                let _ = done_tx.send(r);
            })
        };
        let watched = s.clone();
        let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reached_in = reached.clone();
        SWITCH_HOOK.with(|h| {
            *h.borrow_mut() = Some(Box::new(move |point| {
                if point == at {
                    reached_in.store(true, Ordering::SeqCst);
                    go_tx.send(()).unwrap();
                    // until the verb waits on the doc's lock (or has run)
                    let t0 = std::time::Instant::now();
                    while watched.lock_snapshot_for_tests().1 == 0
                        && !finished.load(Ordering::SeqCst)
                        && t0.elapsed() < std::time::Duration::from_secs(20)
                    {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
                false
            }));
        });
        let sw = switch(&fx, &k, true);
        SWITCH_HOOK.with(|h| *h.borrow_mut() = None);
        assert!(
            reached.load(Ordering::SeqCst),
            "row: {at:?}: the window was reached"
        );
        let got = done_rx.recv().unwrap();
        other.join().unwrap();
        assert_eq!(
            got.err(),
            Some(SessionError::Closed {
                reason: ENGINE_SWITCHED
            }),
            "row: window {n} ({at:?}): the waiting verb got E519"
        );
        sw.expect("row: the switch went through");
        let s = fx.open(&k);
        let r = join(&s, "reader", ParticipantKind::Person);
        assert!(
            !s.read(r).unwrap().text_by_root[0]
                .1
                .contains("from the other thread"),
            "row: window {n}: nothing landed"
        );
    }
}

/// An agent's `write --base V` with V the head at the switch merges after the rejoin (the
/// switch's version is at the head); a base at an older position that isn't a version is
/// refused `MPC-E112` (exit 8: reload).
#[cfg(feature = "native")]
#[test]
fn switch_base_after_switch() {
    let fx = Fx::new("base");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let s = fx.open(&k);
    let a = join(&s, "agent-a", ParticipantKind::Agent);
    let r = s.read(a).unwrap();
    let (head, text) = (r.version, r.text_by_root[0].1.clone());
    let id = fx.id(&k);
    let versions: Vec<Seq> = fx
        .store
        .version_infos(id)
        .unwrap()
        .iter()
        .map(|v| v.seq)
        .collect();
    let old = (1..head)
        .rev()
        .find(|q| !versions.contains(q))
        .expect("a position that isn't a version");
    switch(&fx, &k, true).expect("row: the switch");
    let s = fx.open(&k);
    let a = join(&s, "agent-a", ParticipantKind::Agent);
    let out = s
        .write_base(a, ROOT, head, &format!("{text}by the agent's base\n"))
        .expect("row: a write at the switch's head");
    assert_eq!(
        out.exit(),
        0,
        "row: a write at the switch's head merges: {out:?}"
    );
    let out = s
        .write_base(a, ROOT, old, &format!("{text}from an old base\n"))
        .expect("row: a write at an old base");
    let refused = out.refusal(old).map(|r| r.id());
    assert_eq!(
        (refused, out.exit()),
        (Some("MPC-E112"), 8),
        "row: an older base is refused base_expired: {out:?}"
    );
}

/// An outside save waiting at the switch is merged first (by the kit's external participant),
/// then switched: the doc on the new engine holds it, and the file equals the doc.
#[cfg(feature = "native")]
#[test]
fn switch_takes_outside_save_first() {
    let fx = Fx::new("outside");
    let k = key("f.md");
    let ws = fx.dir.join("ws");
    let path = ws.join("f.md");
    std::fs::write(&path, "# T\nfirst\n").unwrap();
    let s = fx.m().open_file(Arc::new(MD), &k, &path, &ws).unwrap();
    let p = join(&s, "ada", ParticipantKind::Person);
    s.replace_text(p, ROOT, "# T\nfirst\nada's line\n").unwrap();
    s.flush(p).unwrap();
    std::fs::write(&path, "# T\nfirst\nada's line\nsaved from outside\n").unwrap();
    switch(&fx, &k, true).expect("row: the switch");
    let s = fx.m().open_file(Arc::new(MD), &k, &path, &ws).unwrap();
    assert!(
        s.is_native_for_tests().unwrap(),
        "row: the doc is on the native engine"
    );
    let r = join(&s, "reader", ParticipantKind::Person);
    let read = s.read(r).unwrap();
    assert_eq!(
        read.text_by_root[0].1, "# T\nfirst\nada's line\nsaved from outside\n",
        "row: the outside save was taken in before the switch"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        read.bytes,
        "row: the file equals the doc"
    );
    let log = s.log(r, &LogQuery::default()).unwrap();
    assert!(
        log.iter()
            .any(|i| format!("{i:?}").contains(crate::session::EXTERNAL_PID)),
        "row: the outside save is an ordinary change"
    );
}

/// A pack with a structured root beside its text (the native engine takes text roots only).
struct Mixed;

impl Pack for Mixed {
    fn schema(&self) -> Schema {
        Schema {
            name: "mixed",
            roots: &[("body", Kind::Text), ("meta", Kind::Map)],
        }
    }
    fn decode(&self, b: &[u8]) -> std::result::Result<crate::session::PackContent, Declined> {
        Ok(crate::session::PackContent {
            roots: vec![
                (
                    "body".into(),
                    Neutral::Text(String::from_utf8_lossy(b).into_owned()),
                ),
                ("meta".into(), Neutral::Map(Default::default())),
            ],
            codec: Vec::new(),
        })
    }
    fn encode(&self, c: &[(String, Neutral)], _: &[u8]) -> std::result::Result<Vec<u8>, PackError> {
        match &c[0].1 {
            Neutral::Text(t) => Ok(t.clone().into_bytes()),
            _ => Ok(Vec::new()),
        }
    }
}

/// To the native engine: with the Beta off `MPC-E196`; a structured root `MPC-E162`; a live
/// text over the native cap `MPC-E909`; no keys `MPCE-E566`. Each with nothing written.
/// `switch-gate-ignored` fails at the Beta.
#[cfg(feature = "native")]
#[test]
fn switch_to_native_gate_and_limits() {
    let opts = SwitchOptions::new();
    let id_of = |r: Result<Switched>| r.map(|_| ()).expect_err("row: refused").report().id();
    // the Beta off
    let fx = Fx::with("gate", false, true);
    let k = key("d.md");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let sha = fx.file_sha();
    assert_eq!(
        id_of(fx.m().switch_to_native(Arc::new(MD), &k, "ada", &opts)),
        "MPC-E196",
        "row: the Beta off"
    );
    assert_eq!(fx.file_sha(), sha, "row: the Beta off: nothing written");
    // back to the standard engine is never gated: a no-op here
    assert!(
        fx.m()
            .switch_to_standard(Arc::new(MD), &k, "ada", &opts)
            .unwrap()
            .already
    );
    // a structured root
    let fx = Fx::new("gate-mixed");
    let k = key("m.mixed");
    fx.m()
        .open(Arc::new(Mixed), &k, Some(b"body text"))
        .unwrap();
    let sha = fx.file_sha();
    assert_eq!(
        id_of(fx.m().switch_to_native(Arc::new(Mixed), &k, "ada", &opts)),
        "MPC-E162",
        "row: a structured root"
    );
    assert_eq!(
        fx.file_sha(),
        sha,
        "row: a structured root: nothing written"
    );
    // over the cap
    let fx = Fx::new("gate-cap");
    let k = key("big.md");
    let big = "a long line of text to fill the doc past the cap\n".repeat(90_000);
    assert!(big.len() > 4 << 20);
    fx.make(&k, big.as_bytes(), false);
    fx.store.native_salt().unwrap();
    let sha = fx.file_sha();
    assert_eq!(
        id_of(switch(&fx, &k, true)),
        "MPC-E909",
        "row: over the cap"
    );
    assert_eq!(fx.file_sha(), sha, "row: over the cap: nothing written");
    // no keys
    let fx = Fx::with("gate-keys", true, false);
    let k = key("d.md");
    fx.make(&k, b"# T\nfirst\n", false);
    fx.store.native_salt().unwrap();
    let sha = fx.file_sha();
    assert_eq!(id_of(switch(&fx, &k, true)), "MPCE-E566", "row: no keys");
    assert_eq!(fx.file_sha(), sha, "row: no keys: nothing written");
}

/// After a switch to the native engine its version is the head (its row at the head),
/// the next edit is at the head plus one, and a cut keeps the head's row.
#[cfg(feature = "native")]
#[test]
fn switch_to_native_head_row() {
    let fx = Fx::new("head-row");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let id = fx.id(&k);
    let head = fx.store.switch_head(id).unwrap();
    switch(&fx, &k, true).expect("row: the switch");
    let row = fx.store.switch_head_entry(id, head).unwrap();
    assert!(
        matches!(row.as_ref().map(|e| &e.body), Some(EntryBody::Native(_))),
        "row: a native row at the head"
    );
    let s = fx.open(&k);
    let p = join(&s, "ada", ParticipantKind::Person);
    assert_eq!(
        s.read(p).unwrap().version,
        head,
        "row: the version is the head"
    );
    let t = s.read(p).unwrap().text_by_root[0].1.clone();
    let e = s.replace_text(p, ROOT, &format!("{t}next\n")).unwrap();
    assert_eq!(
        e.version,
        head + 1,
        "row: the next edit at the head plus one"
    );
    assert!(
        matches!(s.cut_now(), super::CutRun::Cut { .. }),
        "the cut ran"
    );
    assert!(
        fx.store.switch_head_entry(id, head).unwrap().is_some(),
        "row: the cut kept the head's row"
    );
}

// ------------------------------------------------------- refused means nothing written

/// The store file is byte for byte what it was (`sha`): a refused call wrote nothing.
#[track_caller]
fn unchanged(fx: &Fx, sha: [u8; 32], what: &str) {
    assert!(
        fx.file_sha() == sha,
        "row: {what}: refused, and the store file changed"
    );
}

/// The id of a refused call's error.
#[track_caller]
fn refused_id<T: std::fmt::Debug>(r: Result<T>, what: &str) -> &'static str {
    match r {
        Ok(v) => panic!("row: {what}: not refused: {v:?}"),
        Err(e) => e.report().id(),
    }
}

/// The host's key service wasn't asked: a refusal before the keys leaves the host alone too.
#[cfg(feature = "native")]
#[track_caller]
fn no_keys_asked(fx: &Fx, what: &str) {
    assert!(
        fx.keys.asked.lock().unwrap().is_empty(),
        "row: {what}: refused, and the host was asked for the doc's keys"
    );
}

/// Doc `name` made on `native`'s engine through its file in the fixture's `ws` (from `first`).
fn make_file(fx: &Fx, name: &str, native: bool, first: &str) -> Arc<Session> {
    let ws = fx.dir.join("ws");
    std::fs::write(ws.join(name), first).unwrap();
    let opts = crate::session::OpenOptions::new().engine(engine(native));
    let s = fx
        .m()
        .open_file_with(Arc::new(MD), &key(name), &ws.join(name), &ws, &opts)
        .unwrap();
    assert_eq!(s.is_native_for_tests().unwrap(), native);
    s
}

/// Stored doc `name` through its file in the fixture's `ws`.
fn open_file(fx: &Fx, name: &str) -> Arc<Session> {
    let ws = fx.dir.join("ws");
    fx.m()
        .open_file(Arc::new(MD), &key(name), &ws.join(name), &ws)
        .unwrap()
}

/// Doc `k`'s switch is pending (the setup of a revert's row formed).
#[track_caller]
fn pending(fx: &Fx, k: &DocKey) {
    assert!(
        fx.m().engine_info(k).unwrap().pending.is_some(),
        "row: the switch is pending"
    );
}

/// An edit through `s` that its file doesn't have yet (the write-back hasn't run).
fn unwritten_edit(s: &Session, line: &str) {
    let p = join(s, "ed", ParticipantKind::Person);
    let t = s.read(p).unwrap().text_by_root[0].1.clone();
    s.replace_text(p, ROOT, &format!("{t}{line}\n")).unwrap();
}

/// The cap a switch checks before it asks for keys is the cap a new native doc has.
#[cfg(feature = "native")]
#[test]
fn new_native_text_cap_is_a_new_docs_cap() {
    let keys = crate::NativeKeys::new([7; 32], [9; 32]);
    let (d, _) = Doc::new_native_detached(Pack::schema(&MD), keys).unwrap();
    assert_eq!(
        super::text_cap::text_cap(&d),
        Some(super::text_cap::new_native_text_cap()),
        "row: the keyless cap is a new native doc's"
    );
    assert_eq!(
        super::text_cap::new_native_text_cap(),
        4 << 20,
        "row: the native engine's per-change string limit"
    );
}

/// To the native engine on a store with no native doc yet (so no salt), each refusal writes
/// nothing, the doc unloaded first (the switch's own open included): the Beta off (`MPC-E196`),
/// over the cap (`MPC-E909`), no keys (`MPCE-E566`), a structured root (`MPC-E162`), someone
/// joined with `alone_only` (`MPC-E191`), and no such doc (`NotFound`, every verb); and each
/// refusal before the keys asks the host for none. `switch-cap-after-keys` fails at the cap's;
/// `switch-busy-after-keys` at `alone_only`'s.
#[cfg(feature = "native")]
#[test]
fn refused_to_native_on_a_fresh_store_writes_nothing() {
    let k = key("d.md");
    // the Beta off
    let mut fx = Fx::with("fresh-beta", false, true);
    fx.make(&k, b"# T\nfirst\n", false);
    fx.restart();
    let sha = fx.file_sha();
    assert_eq!(refused_id(switch(&fx, &k, true), "E196"), "MPC-E196");
    unchanged(&fx, sha, "the Beta off (MPC-E196)");
    no_keys_asked(&fx, "the Beta off (MPC-E196)");
    // over the cap
    let mut fx = Fx::new("fresh-cap");
    let big = "a long line of text to fill the doc past the cap\n".repeat(90_000);
    fx.make(&k, big.as_bytes(), false);
    fx.restart();
    let sha = fx.file_sha();
    assert_eq!(refused_id(switch(&fx, &k, true), "E909"), "MPC-E909");
    unchanged(&fx, sha, "over the cap (MPC-E909)");
    no_keys_asked(&fx, "over the cap (MPC-E909)");
    // no keys
    let mut fx = Fx::with("fresh-keys", true, false);
    fx.make(&k, b"# T\nfirst\n", false);
    fx.restart();
    let sha = fx.file_sha();
    assert_eq!(refused_id(switch(&fx, &k, true), "E566"), "MPCE-E566");
    unchanged(&fx, sha, "no keys (MPCE-E566)");
    // a structured root
    let mut fx = Fx::new("fresh-mixed");
    let km = key("m.mixed");
    fx.m().open(Arc::new(Mixed), &km, Some(b"body")).unwrap();
    fx.restart();
    let sha = fx.file_sha();
    let r = fx
        .m()
        .switch_to_native(Arc::new(Mixed), &km, "ada", &SwitchOptions::new());
    assert_eq!(refused_id(r, "E162"), "MPC-E162");
    unchanged(&fx, sha, "a structured root (MPC-E162)");
    no_keys_asked(&fx, "a structured root (MPC-E162)");
    // someone joined, alone_only
    let fx = Fx::new("fresh-alone");
    let s = fx.make(&k, b"# T\nfirst\n", false);
    join(&s, "bo", ParticipantKind::Person);
    let sha = fx.file_sha();
    let mut opts = SwitchOptions::new();
    opts.alone_only = true;
    let r = fx.m().switch_to_native(Arc::new(MD), &k, "ada", &opts);
    assert_eq!(refused_id(r, "alone"), "MPC-E191");
    unchanged(&fx, sha, "someone joined, alone_only (MPC-E191)");
    no_keys_asked(&fx, "someone joined, alone_only (MPC-E191)");
    // no such doc
    let fx = Fx::new("fresh-none");
    let sha = fx.file_sha();
    let none = key("none.md");
    assert!(matches!(
        switch(&fx, &none, true),
        Err(SessionError::NotFound(_))
    ));
    assert!(matches!(
        switch(&fx, &none, false),
        Err(SessionError::NotFound(_))
    ));
    assert!(matches!(
        fx.m().revert_switch(Arc::new(MD), &none, "ada"),
        Err(SessionError::NotFound(_))
    ));
    assert!(matches!(
        fx.m().confirm_switch(&none, "ada"),
        Err(SessionError::NotFound(_))
    ));
    unchanged(&fx, sha, "no such doc (NotFound)");
}

/// Every other refusal of a switch writes nothing: a switch while one is pending
/// (`MPC-E193`), a tier-0 doc (`not_text`), each with the doc unloaded first; a file that
/// can't be written (`MPC-E191`); and the check before the commit (`MPC-E192`, a fixture's corrupted target) of a doc whose file has an edit
/// not yet written, both ways: the write-back comes after that check.
/// `switch-check-after-write-back` fails at the check's case.
#[cfg(feature = "native")]
#[test]
fn refused_switch_writes_nothing() {
    let k = key("d.md");
    // a switch while one is pending
    let mut fx = Fx::new("refused-pending");
    worked(
        &fx,
        &k,
        true,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    switch(&fx, &k, false).expect("row: the switch");
    fx.restart();
    let sha = fx.file_sha();
    assert_eq!(refused_id(switch(&fx, &k, true), "E193"), "MPC-E193");
    unchanged(&fx, sha, "a switch while one is pending (MPC-E193)");
    // a tier-0 doc
    let mut fx = Fx::new("refused-tier0");
    let h = fx.host.clone();
    let blobs = crate::blob::BlobStore::open(
        fx.store.clone(),
        fx.dir.join("blobs"),
        crate::blob::BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    let m = fx.mgr.take().unwrap().with_blob_store(Arc::new(blobs));
    fx.mgr = Some(m);
    let kb = key("b.bin");
    let mut bytes: &[u8] = b"some bytes";
    fx.m()
        .open_blob(Arc::new(crate::session::AnyFile), &kb, Some(&mut bytes))
        .unwrap();
    let sha = fx.file_sha();
    match fx
        .m()
        .switch_to_standard(Arc::new(MD), &kb, "ada", &SwitchOptions::new())
    {
        Err(SessionError::Declined(d)) => assert_eq!(d.code, "not_text", "row: tier 0"),
        r => panic!("row: a tier-0 doc: declined not_text, not {r:?}"),
    }
    unchanged(&fx, sha, "a tier-0 doc (not_text)");
    // the file can't be written (it became a folder), an edit not yet in it
    let fx = Fx::new("refused-file");
    let s = make_file(&fx, "f.md", true, "# T\nfirst\n");
    unwritten_edit(&s, "an edit the file doesn't have yet");
    let path = fx.dir.join("ws").join("f.md");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let sha = fx.file_sha();
    assert_eq!(
        refused_id(switch(&fx, &key("f.md"), false), "file"),
        "MPC-E191"
    );
    unchanged(&fx, sha, "its file can't be written (MPC-E191)");
    // the check before the commit, an edit not yet in the file
    for native in [true, false] {
        let fx = Fx::new("refused-check");
        let s = make_file(&fx, "f.md", native, "# T\nfirst\n");
        unwritten_edit(&s, "an edit the file doesn't have yet");
        let sha = fx.file_sha();
        SWITCH_CORRUPT.with(|c| c.set(Some(Corrupt::DropLastChar)));
        let r = switch(&fx, &key("f.md"), !native);
        SWITCH_CORRUPT.with(|c| c.set(None));
        assert_eq!(refused_id(r, "E192"), "MPC-E192");
        unchanged(
            &fx,
            sha,
            &format!("from native {native}: the check before the commit (MPC-E192)"),
        );
    }
}

/// The salt the race's hook made, and the store file's hash right after it.
type Made = Arc<Mutex<Option<([u8; 16], [u8; 32])>>>;

/// A switch to the native engine on a store with no salt yet makes the salt for the doc's keys
/// in memory and writes it in its own commit: a refusal before the commit leaves none. Each
/// refusal leaves the store file as it was and no salt: the file can't be written
/// (`MPC-E191`), the host has no keys for the doc (`MPCE-E566`), and a salt made meanwhile by
/// another path (`MPC-E191`, the store file as that path left it), whose retry then switches
/// under that salt. A switch that commits writes the salt it asked the keys under, and the doc
/// opens again under the same keys. `switch-salt-before-commit` (the salt written at the ask)
/// fails at the first case's file.
#[cfg(feature = "native")]
#[test]
fn a_fresh_stores_salt_is_written_by_the_switch_alone() {
    // the file can't be written
    let fx = Fx::new("salt-file");
    let s = make_file(&fx, "f.md", false, "# T\nfirst\n");
    unwritten_edit(&s, "an edit the file doesn't have yet");
    let path = fx.dir.join("ws").join("f.md");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let sha = fx.file_sha();
    assert_eq!(
        refused_id(switch(&fx, &key("f.md"), true), "file"),
        "MPC-E191"
    );
    unchanged(
        &fx,
        sha,
        "a fresh store, its file can't be written (MPC-E191)",
    );
    assert_eq!(fx.store.native_salt_stored().unwrap(), None, "row: no salt");
    // the host has no keys for the doc
    let mut fx = Fx::new("salt-keys");
    let k = key("d.md");
    fx.make(&k, b"# T\nfirst\n", false);
    fx.restart();
    fx.keys.none.store(true, Ordering::SeqCst);
    let sha = fx.file_sha();
    assert_eq!(refused_id(switch(&fx, &k, true), "E566"), "MPCE-E566");
    unchanged(&fx, sha, "a fresh store, no keys for the doc (MPCE-E566)");
    assert_eq!(fx.store.native_salt_stored().unwrap(), None, "row: no salt");
    assert!(
        !fx.keys.asked.lock().unwrap().is_empty(),
        "row: the host was asked (the case formed)"
    );
    // a salt made meanwhile, between the keys' ask and the commit
    let fx = Fx::new("salt-race");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let made: Made = Arc::new(Mutex::new(None));
    {
        let (store, path, made) = (fx.store.clone(), fx.dir.join("docs.redb"), made.clone());
        SWITCH_HOOK.with(|h| {
            *h.borrow_mut() = Some(Box::new(move |p| {
                if p == SwitchPoint::Build {
                    // another doc's first native open makes the salt here
                    let salt = store.native_salt().unwrap();
                    let sha = crate::hash::sha256(&std::fs::read(&path).unwrap());
                    *made.lock().unwrap() = Some((salt, sha));
                }
                false
            }));
        });
    }
    let e = switch(&fx, &k, true);
    SWITCH_HOOK.with(|h| *h.borrow_mut() = None);
    let got = *made.lock().unwrap();
    let (salt, sha) = got.expect("row: the hook made the salt (the race formed)");
    match e {
        Err(SessionError::EngineSwitchBusy { why }) => {
            assert_eq!(why, crate::errors::SALT_MADE_WHY, "row: the race: its why")
        }
        r => panic!("row: the race: refused MPC-E191, not {:?}", r.map(|_| ())),
    }
    unchanged(&fx, sha, "the race (MPC-E191)");
    assert_eq!(fx.store.native_salt_stored().unwrap(), Some(salt));
    assert!(
        fx.store.switch_marker(fx.id(&k)).unwrap().is_none(),
        "row: the race: nothing pending"
    );
    switch(&fx, &k, true).unwrap_or_else(|e| panic!("row: the race: the retry switches: {e:?}"));
    assert_eq!(
        fx.store.native_salt_stored().unwrap(),
        Some(salt),
        "row: the salt kept"
    );
    assert!(fx.open(&k).is_native_for_tests().unwrap());
    // a switch that commits: the salt it asked the keys under, once; the doc opens again
    let mut fx = Fx::new("salt-commit");
    worked(
        &fx,
        &k,
        false,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let before = {
        let s = fx.open(&k);
        let r = join(&s, "reader", ParticipantKind::Person);
        s.read(r).unwrap().text_by_root[0].1.clone()
    };
    assert_eq!(fx.store.native_salt_stored().unwrap(), None);
    fx.keys.asked.lock().unwrap().clear();
    switch(&fx, &k, true).expect("row: the switch");
    let salt = fx
        .store
        .native_salt_stored()
        .unwrap()
        .expect("row: the switch wrote the salt");
    let id = crate::NativeDocId::new(salt, fx.id(&k));
    let asked = fx.keys.asked.lock().unwrap().clone();
    assert!(
        !asked.is_empty() && asked.iter().all(|a| *a == id),
        "row: every ask names the salt the switch wrote"
    );
    fx.restart();
    let s = fx.open(&k);
    assert!(
        s.is_native_for_tests().unwrap(),
        "row: it opens on the native engine"
    );
    let r = join(&s, "reader", ParticipantKind::Person);
    assert_eq!(
        s.read(r).unwrap().text_by_root[0].1,
        before,
        "row: under the same keys"
    );
}

/// A revert's refusals write nothing: nothing pending (`MPC-E194`, the doc unloaded first);
/// back to the native engine without keys (`MPCE-E566`, nothing changed since the switch: only
/// the check after the commit would read the old copy, so the keys are asked first), and the
/// check of its carry before the commit (`MPC-E192`, a fixture's corrupted carry, of a doc whose
/// file has an edit not yet written: checked before the write-back).
/// `revert-keys-after-flush` fails at the keys' case, `revert-check-after-write-back` at the
/// check's.
#[cfg(feature = "native")]
#[test]
fn refused_revert_writes_nothing() {
    let k = key("f.md");
    // nothing pending
    let mut fx = Fx::new("revert-none");
    fx.make(&key("d.md"), b"# T\nfirst\n", false);
    fx.restart();
    let sha = fx.file_sha();
    let r = fx.m().revert_switch(Arc::new(MD), &key("d.md"), "ada");
    assert_eq!(refused_id(r, "E194"), "MPC-E194");
    unchanged(&fx, sha, "nothing pending (MPC-E194)");
    // back to the native engine, no keys, nothing changed since the switch (the old copy goes
    // back byte for byte, and only the check after the commit would read it)
    let mut fx = Fx::new("revert-keys");
    worked(
        &fx,
        &k,
        true,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    switch(&fx, &k, false).expect("row: the switch");
    pending(&fx, &k);
    fx.with_keys = false;
    fx.restart();
    let sha = fx.file_sha();
    let r = fx.m().revert_switch(Arc::new(MD), &k, "ada");
    assert_eq!(refused_id(r, "E566"), "MPCE-E566");
    unchanged(&fx, sha, "back to the native engine, no keys (MPCE-E566)");
    // the carry's check before the commit, both ways
    for native in [true, false] {
        let fx = Fx::new("revert-check");
        drop(make_file(&fx, "f.md", native, "# T\nfirst\n"));
        switch(&fx, &k, !native).expect("row: the switch");
        pending(&fx, &k);
        let s = open_file(&fx, "f.md");
        unwritten_edit(&s, "an edit the file doesn't have yet");
        let sha = fx.file_sha();
        SWITCH_CORRUPT.with(|c| c.set(Some(Corrupt::DropLastChar)));
        let r = fx.m().revert_switch(Arc::new(MD), &k, "ada");
        SWITCH_CORRUPT.with(|c| c.set(None));
        assert_eq!(refused_id(r, "revert E192"), "MPC-E192");
        unchanged(
            &fx,
            sha,
            &format!("from native {native}: the carry's check before the commit (MPC-E192)"),
        );
    }
}

/// Without the native engine, a revert of a switch from it (`MPC-E195`) writes nothing, the
/// doc unloaded first.
#[cfg(not(feature = "native"))]
#[test]
fn revert_needs_the_engine_writes_nothing() {
    let mut fx = Fx::new("needs-engine");
    let k = key("d.md");
    fx.make(&k, b"# T\nfirst\n", false);
    let id = fx.id(&k);
    let head = fx.store.switch_head(id).unwrap();
    crate::store::engine_switch_tests::put_native_marker(&fx.store, id, head);
    fx.restart();
    let sha = fx.file_sha();
    let r = fx.m().revert_switch(Arc::new(MD), &k, "ada");
    assert_eq!(refused_id(r, "E195"), "MPC-E195");
    unchanged(&fx, sha, "a switch from the native engine (MPC-E195)");
}

// --------------------------------------------------------------------- the lock-time sweep

/// A seeded generator (xorshift): the sweep's docs are the same on every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// Words of the sweep's text: mostly ASCII, some accented, Greek, Cyrillic, CJK, Hangul, RTL
/// and emoji (a ZWJ sequence among them), so bytes, scalars and UTF-16 units all differ.
const SWEEP_WORDS: &[&str] = &[
    "the", "plan", "for", "review", "section", "draft", "notes", "team", "update", "budget",
    "design", "client", "meeting", "schedule", "item", "agreed", "follow", "next", "steps", "data",
    "report", "summary", "change", "with", "from", "about", "and", "to", "of", "a",
];
const SWEEP_WIDE: &[&str] = &[
    "café",
    "naïve",
    "Zürich",
    "façade",
    "São",
    "Ελληνικά",
    "Привет",
    "日本語",
    "漢字かな",
    "한국어",
    "مرحبا",
    "שלום",
    "👍",
    "🎉",
    "👩\u{200d}👩\u{200d}👧",
    "—",
    "…",
    "Straße",
];

/// About `chars` chars of the sweep's text (lines of words, some headings and bullets).
fn sweep_text(rng: &mut Rng, chars: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut in_line = 0;
    while n < chars {
        if in_line == 0 {
            let lead = match rng.below(12) {
                0 => "# ",
                1 | 2 => "- ",
                _ => "",
            };
            out.push_str(lead);
            n += lead.len();
        }
        let w = match rng.below(12) {
            0 => SWEEP_WIDE[rng.below(SWEEP_WIDE.len())],
            _ => SWEEP_WORDS[rng.below(SWEEP_WORDS.len())],
        };
        out.push_str(w);
        n += w.chars().count();
        in_line += 1;
        if in_line >= 6 + rng.below(10) {
            out.push('\n');
            in_line = 0;
        } else {
            out.push(' ');
        }
        n += 1;
    }
    out
}

/// The first char boundary at or after `at` in `s`.
fn boundary(s: &str, mut at: usize) -> usize {
    while at < s.len() && !s.is_char_boundary(at) {
        at += 1;
    }
    at.min(s.len())
}

/// `s` cut to at most `bytes` bytes, on a char boundary.
fn cut_to(s: &mut String, bytes: usize) {
    let mut at = bytes.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    s.truncate(at);
}

/// How big a sweep doc grows: to about this many chars, or to just under this many bytes.
#[derive(Debug, Clone, Copy)]
enum SweepSize {
    Chars(usize),
    Bytes(usize),
}

/// A sweep doc at `k` on `native`'s engine, through its file: `initial_pct` of its size
/// imported from the file, the rest typed by six writers (four people, two agents) in `edits`
/// changes at seeded places, about one in seven of them a deletion, so runs interleave. Returns
/// the doc's text (checked against the doc) and how long it took to make.
fn sweep_doc(
    fx: &Fx,
    k: &DocKey,
    native: bool,
    size: SweepSize,
    edits: usize,
    initial_pct: usize,
) -> (String, u128) {
    let started = std::time::Instant::now();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    // the text's bytes per char, for a size in bytes
    let goal = match size {
        SweepSize::Chars(c) => c,
        SweepSize::Bytes(b) => b * 10 / 12,
    };
    let mut text = sweep_text(&mut rng, goal * initial_pct / 100);
    if let SweepSize::Bytes(b) = size {
        cut_to(&mut text, b);
    }
    let ws = fx.dir.join("ws");
    let path = ws.join(&k.path);
    std::fs::write(&path, &text).unwrap();
    let opts = crate::session::OpenOptions::new().engine(engine(native));
    let s = fx
        .m()
        .open_file_with(Arc::new(MD), k, &path, &ws, &opts)
        .unwrap();
    assert_eq!(s.is_native_for_tests().unwrap(), native);
    let writers: Vec<ConnId> = (0..6)
        .map(|i| {
            let kind = match i % 3 {
                2 => ParticipantKind::Agent,
                _ => ParticipantKind::Person,
            };
            join(&s, &format!("writer-{i}"), kind)
        })
        .collect();
    let inserts = edits - edits / 7;
    let mut inserted = 0usize;
    for step in 0..edits {
        let c = writers[rng.below(writers.len())];
        let hunk = if step % 7 == 6 && text.len() > 200 {
            let start = boundary(&text, rng.below(text.len() - 80));
            let end = boundary(&text, start + 5 + rng.below(55));
            Hunk {
                start,
                end,
                insert: String::new(),
            }
        } else {
            let chars = text.chars().count();
            let left = inserts.saturating_sub(inserted).max(1);
            let want = match size {
                SweepSize::Chars(g) => g.saturating_sub(chars) / left,
                SweepSize::Bytes(b) => b.saturating_sub(text.len()) * 10 / 12 / left,
            };
            inserted += 1;
            let mut chunk = sweep_text(&mut rng, want.max(4));
            if let SweepSize::Bytes(b) = size {
                cut_to(&mut chunk, b.saturating_sub(text.len()));
            }
            if chunk.is_empty() {
                continue;
            }
            // at a word's start: after the next space or line end from a seeded place
            let at = boundary(&text, rng.below(text.len() + 1));
            let at = text[at..]
                .find([' ', '\n'])
                .filter(|d| *d < 64)
                .map_or(at, |d| at + d + 1);
            Hunk {
                start: at,
                end: at,
                insert: chunk,
            }
        };
        text.replace_range(hunk.start..hunk.end, &hunk.insert);
        s.edit(
            c,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![hunk],
            }],
            None,
        )
        .unwrap();
    }
    let r = join(&s, "reader", ParticipantKind::Person);
    assert_eq!(
        s.read(r).unwrap().text_by_root[0].1,
        text,
        "the sweep doc's text"
    );
    (text, started.elapsed().as_millis())
}

/// The lock-time sweep: how long a switch holds the doc's lock, from its start to
/// its `verified: true` (`Switched::lock_ms`), in both directions, at about 10k, 100k and 1M
/// chars and at the largest live text the native engine holds (4,000,000 bytes: its cap,
/// `text_cap.rs`, is the engine's `string_bytes_per_op`, 4,194,304 bytes, so this stays 194,304
/// bytes under it), plus one doc of about 100k chars with 3,000 changes; and a doc of 5M chars
/// on the standard engine, whose switch to the native engine is refused `MPC-E909` with the
/// store file unchanged. One `SWEEP` line per point. Timed: run alone, in release, on a
/// quiet machine.
#[cfg(feature = "native")]
#[test]
#[ignore = "the lock-time sweep, timed: in release on one node; run by name: crates/base/src/session/live/engine_switch_tests.rs"]
fn switch_lock_time_sweep() {
    let points: [(&str, SweepSize, usize, usize); 5] = [
        ("10k", SweepSize::Chars(10_000), 60, 50),
        ("100k", SweepSize::Chars(100_000), 200, 50),
        ("1M", SweepSize::Chars(1_000_000), 400, 50),
        ("top", SweepSize::Bytes(4_000_000), 400, 50),
        ("long-history", SweepSize::Chars(100_000), 3_000, 10),
    ];
    println!(
        "SWEEP build: {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    let mut lines = 0;
    for (name, size, edits, initial_pct) in points {
        for to_native in [true, false] {
            let fx = Fx::new("sweep");
            let k = key("sweep.md");
            let (text, build_ms) = sweep_doc(&fx, &k, !to_native, size, edits, initial_pct);
            let head = {
                let s = fx.open(&k);
                let r = join(&s, "reader", ParticipantKind::Person);
                s.read(r).unwrap().version
            };
            let sw = switch(&fx, &k, to_native)
                .unwrap_or_else(|e| panic!("row: sweep {name} to native {to_native}: {e:?}"));
            assert!(
                !sw.already && sw.runs > 1,
                "row: sweep {name}: a switch of many runs"
            );
            let s = fx.open(&k);
            assert_eq!(s.is_native_for_tests().unwrap(), to_native);
            let r = join(&s, "reader", ParticipantKind::Person);
            assert_eq!(
                s.read(r).unwrap().text_by_root[0].1,
                text,
                "row: sweep {name}: the text after the switch"
            );
            println!(
                "SWEEP point={name} direction={} chars={} bytes={} changes={head} edits={edits} runs={} \
                 lock_ms={} parked_bytes={} parked_rows={} build_ms={build_ms}",
                if to_native { "to-native" } else { "to-standard" },
                text.chars().count(),
                text.len(),
                sw.runs,
                sw.lock_ms,
                sw.parked_bytes,
                sw.parked_rows,
            );
            lines += 1;
        }
    }
    // 5M chars: the standard engine only; its switch to the native engine refused, nothing written
    let fx = Fx::new("sweep-5m");
    let k = key("sweep.md");
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let text = sweep_text(&mut rng, 5_000_000);
    let s = fx.make(&k, text.as_bytes(), false);
    let p = join(&s, "writer-0", ParticipantKind::Person);
    s.edit(
        p,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks: vec![Hunk {
                start: 0,
                end: 0,
                insert: "# 5M\n".into(),
            }],
        }],
        None,
    )
    .unwrap();
    let text = s.read(p).unwrap().text_by_root[0].1.clone();
    drop(s);
    let sha = fx.file_sha();
    let e = switch(&fx, &k, true)
        .map(|_| ())
        .expect_err("row: sweep 5M: refused");
    let (limit, would_be) = match &e {
        SessionError::NativeTextCap { limit, would_be } => (*limit, *would_be),
        e => panic!("row: sweep 5M: refused for the cap, not {e:?}"),
    };
    assert_eq!(e.report().id(), "MPC-E909", "row: sweep 5M: the cap's id");
    let unchanged = fx.file_sha() == sha;
    assert!(unchanged, "row: sweep 5M: nothing written");
    assert!(!fx.open(&k).is_native_for_tests().unwrap());
    println!(
        "SWEEP point=5M direction=to-native chars={} bytes={} refused={} cap_bytes={limit} live_bytes={would_be} store_unchanged={unchanged}",
        text.chars().count(),
        text.len(),
        e.report().id(),
    );
    lines += 1;
    assert_eq!(lines, 11, "row: every point ran");
    println!("SWEEP OK: {lines} points");
}

// --------------------------------------------------------------------------- the old copy

/// A switch then a revert with no edit since: every one of the doc's rows byte-equal to before
/// the switch (its version aside), the native bit as before, the switch's table gone.
#[cfg(feature = "native")]
#[test]
fn revert_before_confirm_restores_rows() {
    use crate::store::engine_switch_tests::{dump, has_switch_table, less_version};
    for native in [false, true] {
        let fx = Fx::new("revert-rows");
        let k = key("d.md");
        worked(
            &fx,
            &k,
            native,
            "# T\nfirst\n",
            super::remint_tests::plain_script,
        );
        let id = fx.id(&k);
        let _ = fx.open(&k);
        let before = dump(&fx.store, id);
        let bit = native_bit(&fx.store);
        let sw = switch(&fx, &k, !native).expect("row: the switch");
        let rv = fx
            .m()
            .revert_switch(Arc::new(MD), &k, "ada")
            .expect("row: the revert");
        assert_eq!(rv.carried_changes, 0, "row: nothing to carry");
        assert_eq!(
            less_version(dump(&fx.store, id), id, sw.version),
            before,
            "row: from {native}: every row byte-equal to before"
        );
        assert_eq!(native_bit(&fx.store), bit, "row: the native bit");
        assert!(!has_switch_table(&fx.store), "row: the table is gone");
        assert_eq!(
            fx.open(&k).is_native_for_tests().unwrap(),
            native,
            "row: the old engine"
        );
    }
}

/// A switch, edits by a person and an agent on the new engine, then a revert: the old engine,
/// the text current, blame equal to before the revert, the changes since kept in the log.
/// `revert-drops-edits` fails at the revert.
#[cfg(feature = "native")]
#[test]
fn revert_carries_edits_since() {
    for native in [false, true] {
        let fx = Fx::new("revert-carry");
        let k = key("d.md");
        worked(
            &fx,
            &k,
            native,
            "# T\nfirst\n",
            super::remint_tests::plain_script,
        );
        switch(&fx, &k, !native).expect("row: the switch");
        let s = fx.open(&k);
        let p = join(&s, "cy", ParticipantKind::Person);
        let a = join(&s, "agent-d", ParticipantKind::Agent);
        let t = s.read(p).unwrap().text_by_root[0].1.clone();
        s.replace_text(p, ROOT, &format!("cy's top line\n{t}"))
            .unwrap();
        let t = s.read(a).unwrap().text_by_root[0].1.clone();
        let cut = t.find("alpha").expect("the plain script's text");
        s.replace_text(
            a,
            ROOT,
            &format!("{}{}agent's tail\n", &t[..cut], &t[cut + 6..]),
        )
        .unwrap();
        let r = join(&s, "reader", ParticipantKind::Person);
        let before = view(&s, r);
        drop(s);
        let rv = fx
            .m()
            .revert_switch(Arc::new(MD), &k, "ada")
            .unwrap_or_else(|e| panic!("row: from {native}: the revert failed: {e:?}"));
        assert_eq!(rv.carried_changes, 2, "row: two changes carried");
        let s = fx.open(&k);
        assert_eq!(
            s.is_native_for_tests().unwrap(),
            native,
            "row: back on the old engine"
        );
        let r = join(&s, "reader", ParticipantKind::Person);
        let after = view(&s, r);
        assert_eq!(
            after.texts, before.texts,
            "row: from {native}: the text is current"
        );
        assert_eq!(
            after.porcelain, before.porcelain,
            "row: from {native}: blame as before the revert"
        );
        assert_eq!(after.log, before.log, "row: from {native}: the log kept");
    }
}

/// Confirm needs no load and no keys: on a doc nobody has open (after a restart, a manager
/// without keys) and on a doc edited since the switch. After it nothing is pending, the
/// switch's table is gone, and a revert is refused `MPC-E194`.
#[cfg(feature = "native")]
#[test]
fn confirm_unopened_and_edited() {
    use crate::store::engine_switch_tests::has_switch_table;
    for edited in [false, true] {
        let mut fx = Fx::new("confirm");
        let k = key("d.md");
        worked(
            &fx,
            &k,
            true,
            "# T\nfirst\n",
            super::remint_tests::plain_script,
        );
        switch(&fx, &k, false).expect("row: the switch");
        if edited {
            let s = fx.open(&k);
            let p = join(&s, "ada", ParticipantKind::Person);
            s.replace_text(p, ROOT, "# T\nedited since\n").unwrap();
        }
        fx.with_keys = false;
        fx.restart();
        let info = fx.m().engine_info(&k).unwrap();
        assert!(info.pending.is_some(), "row: pending before the confirm");
        assert_eq!(fx.m().pending_switches().unwrap(), vec![k.clone()]);
        let c = fx.m().confirm_switch(&k, "ada").expect("row: the confirm");
        assert!(
            !c.already && c.dropped_rows > 0,
            "row: edited {edited}: dropped"
        );
        assert_eq!(fx.m().engine_info(&k).unwrap().pending, None);
        assert!(!has_switch_table(&fx.store), "row: the table is gone");
        assert!(fx.m().confirm_switch(&k, "ada").unwrap().already);
        let e = fx
            .m()
            .revert_switch(Arc::new(MD), &k, "ada")
            .expect_err("row: refused");
        assert_eq!(
            e.report().id(),
            "MPC-E194",
            "row: a revert after the confirm"
        );
    }
}

/// A second switch while one is pending, and a demotion while one is pending (a doc switched
/// to the standard engine): each refused `MPC-E193`, nothing written.
#[cfg(feature = "native")]
#[test]
fn second_switch_and_demote_while_pending() {
    let mut fx = Fx::new("pending");
    let h = fx.host.clone();
    let blobs = crate::blob::BlobStore::open(
        fx.store.clone(),
        fx.dir.join("blobs"),
        crate::blob::BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    fx.restart();
    let m = fx.mgr.take().unwrap().with_blob_store(Arc::new(blobs));
    fx.mgr = Some(m);
    let k = key("d.md");
    worked(
        &fx,
        &k,
        true,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    switch(&fx, &k, false).expect("row: the switch");
    let _ = fx.open(&k);
    let sha = fx.file_sha();
    let e = switch(&fx, &k, true).expect_err("row: refused");
    assert_eq!(e, SessionError::EngineSwitchPending, "row: a second switch");
    assert_eq!(e.report().id(), "MPC-E193");
    assert_eq!(fx.file_sha(), sha, "row: a second switch: nothing written");
    let e = fx
        .m()
        .demote_text(Arc::new(MD), Arc::new(crate::session::AnyFile), &k)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e, SessionError::EngineSwitchPending, "row: a demotion");
    assert_eq!(fx.file_sha(), sha, "row: a demotion: nothing written");
}

// ------------------------------------------------------------------------------ erasure

/// The strong form, while a switch is pending and after it is confirmed, both ways: two runs
/// typed then deleted before the switch (their roots stand-ins after it) are purged by text,
/// and their author is erased; then the whole store file holds neither run's text nor the
/// erased name. `erasure-keeps-old-copy` fails at the pending case's scan.
#[cfg(feature = "native")]
#[test]
fn erasure_strong_form_reaches_every_copy() {
    const RUN_A: &str = "QZXJ alpha secret run 7071\n";
    const RUN_B: &str = "WKVP bravo purged run 8082\n";
    const ERIN: &str = "erin-erased-participant-9093";
    let mut seen = 0;
    for native in [false, true] {
        for confirmed in [false, true] {
            let fx = Fx::new("erasure");
            let k = key("d.md");
            let s = fx.make(&k, b"# Plan\n\nkept intro\n", native);
            let e = join(&s, ERIN, ParticipantKind::Person);
            let bo = join(&s, "bo", ParticipantKind::Person);
            s.replace_text(e, ROOT, &format!("# Plan\n\n{RUN_A}kept intro\n"))
                .unwrap();
            s.replace_text(bo, ROOT, &format!("# Plan\n\n{RUN_A}kept intro\n{RUN_B}"))
                .unwrap();
            s.replace_text(e, ROOT, "# Plan\n\nkept intro\nerin's live line\n")
                .unwrap();
            drop(s);
            let sw = switch(&fx, &k, !native).expect("row: the switch");
            assert!(
                sw.roots_stand_in > 0,
                "the deleted runs' roots are stand-ins"
            );
            if confirmed {
                fx.m().confirm_switch(&k, "ada").expect("row: the confirm");
            }
            let s = fx.open(&k);
            let own = join(&s, "own", ParticipantKind::Person);
            let mut dropped = false;
            for run in [RUN_A, RUN_B] {
                let out = s
                    .purge(
                        own,
                        PurgeRequest::new(PurgeScope::Text(run.trim_end().into())),
                    )
                    .unwrap();
                dropped |= out.counts.old_copy_dropped();
            }
            s.purge(
                own,
                PurgeRequest::new(PurgeScope::Participant {
                    pid: ERIN.into(),
                    pseudonym: "p-1".into(),
                }),
            )
            .unwrap();
            assert_eq!(
                dropped, !confirmed,
                "row: native {native} confirmed {confirmed}: the old copy dropped by the erasure"
            );
            let needles: [&[u8]; 3] = [
                RUN_A.trim_end().as_bytes(),
                RUN_B.trim_end().as_bytes(),
                ERIN.as_bytes(),
            ];
            let found = fx.store.scan_for(&needles).unwrap();
            assert!(
                found.is_empty(),
                "row: native {native} confirmed {confirmed}: the store file still holds {:?}",
                found
                    .iter()
                    .map(|f| ["run A", "run B", "the erased name"][f.needle])
                    .collect::<Vec<_>>()
            );
            seen += 1;
        }
    }
    assert_eq!(seen, 4);
}

// ------------------------------------------------------------------------ restore on open

/// An abrupt stop between the commit and the check (a test hook stops the switch there), then an
/// open on this build: the doc is restored before it is served, on its old engine, every row
/// byte-equal to before the switch (its version aside), with nothing pending.
/// `switch-unverified-served` fails at the engine.
#[cfg(feature = "native")]
#[test]
fn restore_on_open_after_an_abrupt_stop() {
    use crate::store::engine_switch_tests::{dump, has_switch_table, less_version};
    for native in [false, true] {
        let mut fx = Fx::new("restore");
        let k = key("d.md");
        worked(
            &fx,
            &k,
            native,
            "# T\nfirst\n",
            super::remint_tests::plain_script,
        );
        let id = fx.id(&k);
        let _ = fx.open(&k);
        let before = dump(&fx.store, id);
        SWITCH_HOOK.with(|h| {
            *h.borrow_mut() = Some(Box::new(|p| p == SwitchPoint::Committed));
        });
        let e = switch(&fx, &k, !native);
        SWITCH_HOOK.with(|h| *h.borrow_mut() = None);
        assert!(e.is_err(), "row: the switch stopped after its commit");
        let m = fx.store.switch_marker(id).unwrap().expect("row: a marker");
        assert!(
            !m.verified,
            "row: the abrupt stop left the switch unverified"
        );
        fx.restart();
        let s = fx.open(&k);
        assert_eq!(
            s.is_native_for_tests().unwrap(),
            native,
            "row: from {native}: restored on the old engine before it was served"
        );
        drop(s);
        assert_eq!(
            less_version(dump(&fx.store, id), id, m.version),
            before,
            "row: from {native}: every row byte-equal to before the switch"
        );
        assert!(!has_switch_table(&fx.store), "row: nothing pending");
        assert!(fx.events().iter().any(|e| matches!(
            e,
            AuditEvent::EngineSwitchReverted { by, .. } if by == SWITCH_RESTORE_PID
        )));
    }
}

/// The older kit's edit, in one build: an abrupt stop between the commit and the check of a switch to
/// the standard engine; then an older kit, which doesn't know the marker ([`AS_OLDER_KIT`]: no
/// restore on its opens), opens the doc on the standard engine and edits it; then an open on
/// this build restores it on the native engine with that edit present, its blame kept, and
/// nothing pending. `switch-unverified-restore-drops-edits` fails at the restoring open.
/// (On the kit's own tree, the N-1 harness runs the same with the previous release itself.)
#[cfg(feature = "native")]
#[test]
fn restore_on_open_carries_an_older_kits_edit() {
    let mut fx = Fx::new("restore-older");
    let k = key("d.md");
    worked(
        &fx,
        &k,
        true,
        "# T\nfirst\n",
        super::remint_tests::plain_script,
    );
    let id = fx.id(&k);
    let _ = fx.open(&k);
    SWITCH_HOOK.with(|h| {
        *h.borrow_mut() = Some(Box::new(|p| p == SwitchPoint::Committed));
    });
    let e = switch(&fx, &k, false);
    SWITCH_HOOK.with(|h| *h.borrow_mut() = None);
    assert!(e.is_err(), "row: the switch stopped after its commit");
    assert!(
        !fx.store
            .switch_marker(id)
            .unwrap()
            .expect("a marker")
            .verified,
        "row: the abrupt stop left the switch unverified"
    );
    fx.restart();
    // the older kit: the doc as the store holds it, on the standard engine, edited
    AS_OLDER_KIT.with(|o| o.set(true));
    let (edited, older_view) = {
        let s = match fx.m().open(Arc::new(MD), &k, None) {
            Ok(s) => s,
            Err(e) => panic!("row: the older kit opens the doc as the switch committed it: {e:?}"),
        };
        assert!(!s.is_native_for_tests().unwrap(), "the older kit's open");
        let p = join(&s, "older-kit-user", ParticipantKind::Person);
        let t = s.read(p).unwrap().text_by_root[0].1.clone();
        let edited = format!("{t}edited by an older kit\n");
        s.replace_text(p, ROOT, &edited).unwrap();
        let r = join(&s, "reader", ParticipantKind::Person);
        (edited, view(&s, r))
    };
    fx.restart();
    AS_OLDER_KIT.with(|o| o.set(false));
    let s = match fx.m().open(Arc::new(MD), &k, None) {
        Ok(s) => s,
        Err(e) => panic!("row: the open's restore of the doc the older kit edited: {e:?}"),
    };
    assert!(
        s.is_native_for_tests().unwrap(),
        "row: restored on the old engine before it was served"
    );
    let r = join(&s, "reader", ParticipantKind::Person);
    let after = view(&s, r);
    assert_eq!(
        after.texts[0].1, edited,
        "row: the older kit's edit is present"
    );
    assert_eq!(
        after.porcelain, older_view.porcelain,
        "row: blame kept (the older kit's)"
    );
    assert_eq!(after.log, older_view.log, "row: the log kept");
    assert!(
        fx.store.switch_marker(id).unwrap().is_none(),
        "row: nothing pending"
    );
    assert!(fx.events().iter().any(|e| matches!(
        e,
        AuditEvent::EngineSwitchReverted { by, carried_changes: 1, .. } if by == SWITCH_RESTORE_PID
    )));
}

/// Without the native engine: a switch to the standard engine is a no-op, a revert with
/// nothing pending `MPC-E194`, a confirm a no-op, and the engine info the standard engine.
#[cfg(not(feature = "native"))]
#[test]
fn switch_without_the_native_engine() {
    let fx = Fx::new("no-native");
    let k = key("d.md");
    fx.make(&k, b"# T\nfirst\n", false);
    assert!(switch(&fx, &k, false).unwrap().already, "row: a no-op");
    let e = fx
        .m()
        .revert_switch(Arc::new(MD), &k, "ada")
        .expect_err("row: refused");
    assert_eq!(e.report().id(), "MPC-E194", "row: nothing to revert");
    assert!(fx.m().confirm_switch(&k, "ada").unwrap().already);
    let info = fx.m().engine_info(&k).unwrap();
    assert_eq!(info.engine, Some(DocEngine::Standard), "row: the engine");
    assert_eq!(info.pending, None);
    assert!(fx.m().pending_switches().unwrap().is_empty());
    let e = switch(&fx, &k, true).expect_err("row: refused");
    assert_eq!(
        e.report().id(),
        "MPC-E196",
        "row: no native engine: its Beta is off"
    );
}

//! The native engine (a Beta) in sessions: a host chooses the engine when it makes a doc, the
//! Beta switch gates that choice (`MPC-E167`), and a doc on the native engine is one replica,
//! the host's, that people and agents edit together through the session's verbs, as on Yrs.
//!
//! Every row that has a Yrs twin runs the same body on both engines (the columns, [`cols`]),
//! so the native engine can't lose a behaviour unnoticed; a row is green only when each column
//! exercised its steps (the counts it asserts). The rows that need the engine's single-replica
//! mode (S at the head, the cut) are `#[ignore]`d with that reason.
//!
//! Plants (`MPC_BETA_PLANT`, `crate::beta_plant`), one per run, each caught at its row's assert:
//! `beta-gate-open`, `create-ignores-engine`, `native-commit-drops-writers`,
//! `replica-stores-engine-state`, `text-cap-off`, `beta-limits-changed`, `sync-path-open`,
//! `yjs-decoded-as-native`, `copy-via-yrs`, `erasure-stale-member-index`,
//! `native-commit-skips-recover`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore, EntryBody};
use crate::text::diff::Hunk;
use crate::tools::session_exit;

struct H {
    now: AtomicU64,
    /// Every audit event the sessions raised, in order.
    events: std::sync::Mutex<Vec<AuditEvent>>,
}

impl Host for H {
    fn rights(&self, who: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(who.pid == "own")
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, ev: &AuditEvent) {
        self.events.lock().unwrap().push(ev.clone());
    }
}

/// The text pack, with a file limit above the native engine's live-text cap, so the cap (not
/// the pack) is what a native doc meets.
const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The host's keys: per document, two distinct values derived from the doc's [`NativeDocId`]
/// (its store's salt and its id) under a master of the host's, never the same for two
/// documents (a stand-in for a host's key service). Every ask is noted.
#[cfg(feature = "native")]
#[derive(Default)]
struct Keys {
    asked: std::sync::Mutex<Vec<(DocKey, crate::NativeDocId)>>,
}

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, doc: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        self.asked.lock().unwrap().push((doc.clone(), *id));
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

/// An engine column: the same row on each engine a doc can be made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
    #[cfg(feature = "native")]
    Native,
}

/// Every column this build has: Yrs, and with feature `native` the native engine.
fn cols() -> Vec<Col> {
    let yrs = [Col::Yrs];
    #[cfg(feature = "native")]
    return yrs.into_iter().chain([Col::Native]).collect();
    #[cfg(not(feature = "native"))]
    yrs.to_vec()
}

impl Col {
    fn opts(self) -> OpenOptions {
        #[cfg(feature = "native")]
        if self == Col::Native {
            return OpenOptions::new().engine(DocEngine::Native);
        }
        OpenOptions::new()
    }

    fn native(self) -> bool {
        self != Col::Yrs
    }
}

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    mgr: SessionManager,
    config: Config,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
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

fn manager(store: &Arc<DocStore>, host: &Arc<H>, c: Config) -> SessionManager {
    with_test_keys(SessionManager::new(store.clone(), host.clone(), c))
}

/// The manager with the tests' key service (a build with the native engine).
#[cfg(feature = "native")]
fn with_test_keys(m: SessionManager) -> SessionManager {
    m.with_native_keys(Arc::new(Keys::default()))
}

/// The manager as it is: a build without the native engine has no key service to give it.
#[cfg(not(feature = "native"))]
fn with_test_keys(m: SessionManager) -> SessionManager {
    m
}

/// [`manager`] with the host's key service `keys`, to read what it was asked.
#[cfg(feature = "native")]
fn manager_with(
    store: &Arc<DocStore>,
    host: &Arc<H>,
    c: Config,
    keys: Arc<Keys>,
) -> SessionManager {
    SessionManager::new(store.clone(), host.clone(), c).with_native_keys(keys)
}

fn fx(tag: &str, c: Config) -> Fx {
    fx_with(tag, c, false)
}

/// [`fx`] whose manager has a blob store (tier 0: demote and promote).
fn fx_blobs(tag: &str, c: Config) -> Fx {
    fx_with(tag, c, true)
}

fn fx_with(tag: &str, c: Config, blobs: bool) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-beta-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
        events: std::sync::Mutex::new(Vec::new()),
    });
    let mut mgr = manager(&store, &host, c.clone());
    if blobs {
        let h = host.clone();
        let b = crate::blob::BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            crate::blob::BlobConfig::default(),
            Arc::new(move || h.now_ms()),
        )
        .unwrap();
        mgr = mgr.with_blob_store(Arc::new(b));
    }
    Fx {
        dir,
        store,
        host,
        mgr,
        config: c,
    }
}

impl Fx {
    /// Close every session and open the store with a new manager under `c` (a restart).
    fn restart(&mut self, c: Config) {
        let _ = self.mgr.release();
        self.mgr = manager(&self.store, &self.host, c.clone());
        self.config = c;
    }

    fn advance(&self, ms: u64) {
        self.host.now.fetch_add(ms, Ordering::SeqCst);
    }

    fn id(&self, k: &DocKey) -> u64 {
        self.store.find(k).unwrap().expect("the doc is stored")
    }

    fn engine_of(&self, k: &DocKey) -> String {
        self.store.meta(self.id(k)).unwrap().engine
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join("ws").join(name)
    }

    fn open_file(&self, k: &DocKey, name: &str, opts: &OpenOptions) -> Arc<Session> {
        self.mgr
            .open_file_with(
                Arc::new(MD),
                k,
                &self.file(name),
                &self.dir.join("ws"),
                opts,
            )
            .unwrap()
    }

    /// Make doc `k` from `bytes` on `col`'s engine; the doc is stamped with it and runs on it.
    fn make(&self, k: &DocKey, bytes: &[u8], col: Col) -> Arc<Session> {
        let s = self
            .mgr
            .open_with(Arc::new(MD), k, Some(bytes), &col.opts())
            .unwrap();
        self.made_on(k, &s, col);
        s
    }

    /// Make doc `k` from file `name` on `col`'s engine, as [`Fx::make`].
    fn make_file(&self, k: &DocKey, name: &str, col: Col) -> Arc<Session> {
        let s = self.open_file(k, name, &col.opts());
        self.made_on(k, &s, col);
        s
    }

    fn made_on(&self, k: &DocKey, s: &Session, col: Col) {
        assert_eq!(
            family_of(&self.engine_of(k)),
            family(col),
            "row {col:?}: the doc is stamped with the engine asked for at its create"
        );
        assert_eq!(
            s.is_native_for_tests().unwrap(),
            col.native(),
            "row {col:?}: the session holds the doc on that engine"
        );
    }
}

fn key(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn agent(pid: &str) -> Participant {
    Participant::new(pid, pid, "#654321", ParticipantKind::Agent, "cli")
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

fn ins(at: usize, t: &str) -> Hunk {
    Hunk {
        start: at,
        end: at,
        insert: t.into(),
    }
}

fn edit(s: &Session, c: ConnId, hunks: Vec<Hunk>) -> EditResult {
    s.edit(
        c,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks,
        }],
        None,
    )
    .unwrap()
}

/// The stamp family a column's docs carry.
fn family(col: Col) -> &'static str {
    if col.native() {
        crate::engine::NATIVE_ENGINE_NAME
    } else {
        crate::engine::ENGINE_FAMILY
    }
}

fn family_of(engine: &str) -> &str {
    engine.split_once('-').map_or(engine, |(f, _)| f)
}

// ---------------------------------------------------------------------------------------------
// The switch and the choice

/// With the Beta off (the default), a host's create on the native engine is refused,
/// `MPC-E167` (exit 2), before anything is read or made: through `open_with` and through
/// `open_file_with` (the file untouched). The same creates on the standard engine work.
#[cfg(feature = "native")]
#[test]
fn beta_off_refuses_a_native_create_e167() {
    let f = fx("off", config(false));
    assert!(
        !Config::default().native_beta,
        "row: the Beta is off by default"
    );
    let native = OpenOptions::new().engine(DocEngine::Native);
    let k = key("a.md");
    let r = f.mgr.open_with(Arc::new(MD), &k, Some(b"one\n"), &native);
    let e = match r {
        Err(e) => e,
        Ok(_) => panic!("row: a native create with the Beta off is refused"),
    };
    assert!(matches!(e, SessionError::NativeBetaOff), "row: {e:?}");
    assert_eq!(crate::errors::Refusal::report(&e).id(), "MPC-E167");
    assert_eq!(session_exit(&e), 2, "row: exit 2");
    assert_eq!(f.store.find(&k).unwrap(), None, "row: nothing was made");
    fs::write(f.file("b.md"), "two\n").unwrap();
    let r = f.mgr.open_file_with(
        Arc::new(MD),
        &key("b.md"),
        &f.file("b.md"),
        &f.dir.join("ws"),
        &native,
    );
    assert!(
        matches!(r, Err(SessionError::NativeBetaOff)),
        "row: the file path too"
    );
    assert_eq!(f.store.find(&key("b.md")).unwrap(), None);
    assert_eq!(fs::read_to_string(f.file("b.md")).unwrap(), "two\n");
    // the standard engine's creates are untouched by the switch
    let s = f
        .mgr
        .open_with(Arc::new(MD), &k, Some(b"one\n"), &OpenOptions::new())
        .unwrap();
    assert_eq!(family_of(&f.engine_of(&k)), crate::engine::ENGINE_FAMILY);
    drop(s);
}

/// A doc's engine is chosen when it is made and only then: each column's create stamps its
/// engine, and opening the doc again asking for the other engine loads it on its own (stamp
/// and text unchanged). A native doc opens, edits and saves under a manager with the Beta
/// off.
#[test]
fn the_engine_is_chosen_only_at_create() {
    let mut exercised = 0;
    for col in cols() {
        let mut f = fx("choose", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"one\n", col);
        drop(s);
        // open again, asking for the other engine: the stored doc's own engine
        let other = cols()
            .into_iter()
            .find(|c| *c != col)
            .unwrap_or(Col::Yrs)
            .opts();
        f.restart(config(true));
        let s = f.mgr.open_with(Arc::new(MD), &k, None, &other).unwrap();
        assert_eq!(family_of(&f.engine_of(&k)), family(col), "row {col:?}");
        assert_eq!(s.is_native_for_tests().unwrap(), col.native());
        drop(s);
        // the Beta off: a doc already made opens, edits and saves on its engine
        f.restart(config(false));
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let c = s.join(person("own"), Stay::Held).unwrap().conn;
        edit(&s, c, vec![ins(4, "two\n")]);
        drop(s);
        f.restart(config(false));
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let c = s.join(person("own"), Stay::Held).unwrap().conn;
        assert_eq!(text(&s, c), "one\ntwo\n", "row {col:?}: the edit was kept");
        assert_eq!(s.is_native_for_tests().unwrap(), col.native());
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "row: every column ran");
}

/// Native docs are made and opened under the engine's default limits: the kit never changes
/// them (the live-text cap is read from them).
#[cfg(feature = "native")]
#[test]
fn native_docs_open_with_the_engines_default_limits() {
    let mut f = fx("limits", config(true));
    let k = key("a.md");
    let s = f.make(&k, b"one\n", Col::Native);
    assert_eq!(
        s.native_limits_for_tests().unwrap(),
        Some(kessel_crdt::DEFAULT_LIMITS),
        "row: a new native doc runs on the engine's default limits"
    );
    drop(s);
    f.restart(config(true));
    let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
    assert_eq!(
        s.native_limits_for_tests().unwrap(),
        Some(kessel_crdt::DEFAULT_LIMITS),
        "row: and opens on them"
    );
}

// ---------------------------------------------------------------------------------------------
// One replica, several participants

/// A person and an agent on one doc: each its own writer (distinct client IDs, each recorded as
/// its own pid's), each change logged with its author (a native doc's rows name the engine's
/// change by position), and blame names each line's writer, before and after a restart.
#[test]
fn a_person_and_an_agent_write_one_replica() {
    let mut exercised = 0;
    for col in cols() {
        let mut f = fx("two", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"one\n", col);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        assert_ne!(
            p.client, a.client,
            "row {col:?}: one writer per participant"
        );
        let base = s.read(p.conn).unwrap().version;
        edit(&s, a.conn, vec![ins(4, "bot line\n")]);
        // the person types at the version they saw: rebased past the agent's change
        let r = s
            .edit_at_base(
                p.conn,
                ROOT,
                base,
                vec![ins(0, "ann line\n")],
                &EditOptions::new(),
            )
            .unwrap();
        assert!(r.result.version > base);
        edit(&s, a.conn, vec![ins(0, "x")]);
        let want = "xann line\none\nbot line\n";
        assert_eq!(text(&s, p.conn), want, "row {col:?}");
        let id = f.id(&k);
        let owners = f.store.clients_of(id).unwrap();
        for (c, pid) in [(p.client, "ann"), (a.client, "bot")] {
            assert!(
                owners.iter().any(|(x, o)| *x == c && o == pid),
                "row {col:?}: client {c} recorded as {pid}: {owners:?}"
            );
        }
        let log = f.store.load(id).unwrap().updates;
        assert_eq!(log.len(), 4, "row {col:?}: the import and three changes");
        for (seq, e) in &log {
            assert_eq!(
                matches!(e.body, EntryBody::Native(_)),
                col.native(),
                "row {col:?}: entry {seq}'s body is its engine's"
            );
        }
        let authors: Vec<&str> = log[1..].iter().map(|(_, e)| e.author.as_str()).collect();
        assert_eq!(authors, ["bot", "ann", "bot"], "row {col:?}");
        let blamed = |s: &Session, c| -> Vec<String> {
            s.blame(c, ROOT, None)
                .unwrap()
                .lines
                .into_iter()
                .map(|l| l.author)
                .collect()
        };
        // line 1 holds the agent's "x" and the person's line: blame names its last writer
        let before = blamed(&s, p.conn);
        assert_eq!(before.len(), 3, "row {col:?}");
        assert_eq!(&before[1..], [IMPORT_PID, "bot"], "row {col:?}: {before:?}");
        drop(s);
        f.restart(config(true));
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let c = s.join(person("ann"), Stay::Held).unwrap().conn;
        assert_eq!(text(&s, c), want, "row {col:?}: after a restart");
        assert_eq!(blamed(&s, c), before, "row {col:?}: blame after a restart");
        exercised += log.len();
    }
    assert!(
        exercised >= 4 * cols().len(),
        "row: every column logged its changes"
    );
}

/// Person-writer reuse: a person's device writer row rides the change's commit on both engines
/// (a native commit too) and is there after a restart.
#[test]
fn person_writer_rows_ride_the_commit() {
    let mut exercised = 0;
    for col in cols() {
        let c = Config {
            reuse_person_writers: true,
            ..config(true)
        };
        let mut f = fx("writers", c.clone());
        let k = key("a.md");
        let s = f.make(&k, b"one\n", col);
        let j = s
            .join_with(
                person("ann"),
                Stay::Held,
                &JoinOptions::new().device("dev-1"),
            )
            .unwrap();
        assert!(
            j.lease.is_some(),
            "row {col:?}: a device join holds a lease"
        );
        edit(&s, j.conn, vec![ins(0, "a")]);
        let rows = f.store.person_writers(f.id(&k)).unwrap();
        assert!(
            rows.iter()
                .any(|(c, pid, _)| *c == j.client && pid == "ann"),
            "row {col:?}: the writer's row landed with its first change: {rows:?}"
        );
        drop(s);
        f.restart(c);
        let rows = f.store.person_writers(f.id(&k)).unwrap();
        assert!(rows.iter().any(|(c, _, _)| *c == j.client), "row {col:?}");
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// The verbs a host uses, with a person and an agent on one doc, end at the same text on both
/// engines: live edits at a base (rebased past the other's), an agent's `write --base` merged
/// with a person's edit since, undo per participant (each undoes only its own change), redo, a
/// revert by the change's author, a restore of a version, and a reader's change events, which
/// rebuild the text exactly.
#[test]
fn the_verbs_end_alike_on_both_engines() {
    let mut finals = Vec::new();
    for col in cols() {
        let f = fx("verbs", config(true));
        let k = key("a.md");
        let start = "alpha\nbeta\ngamma\n";
        let s = f.make(&k, start.as_bytes(), col);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        let reader = s.join(person("rex"), Stay::Held).unwrap();
        let events = s.subscribe(reader.conn).unwrap();
        let v0 = s.read(a.conn).unwrap().version;
        // the person's live edits, one at the base they saw
        let ann = edit(&s, p.conn, vec![ins(0, "ANN ")]).version;
        let r = s
            .edit_at_base(p.conn, ROOT, v0, vec![ins(5, "!")], &EditOptions::new())
            .unwrap();
        assert!(!r.hunks.is_empty(), "row {col:?}: the live edit applied");
        // the agent's whole-file write from the version it read: merged with the person's
        let mine = "alpha\nbeta\nGAMMA\ndelta\n";
        match s.write_base(a.conn, ROOT, v0, mine).unwrap() {
            WriteOutcome::Applied(_) => {}
            o => panic!("row {col:?}: the write merged: {o:?}"),
        }
        let merged = text(&s, p.conn);
        assert_eq!(
            merged, "ANN alpha!\nbeta\nGAMMA\ndelta\n",
            "row {col:?}: the write merged with the person's edits"
        );
        // undo is per participant: the person's undoes only the person's last change
        let before = text(&s, p.conn);
        match s.undo(p.conn, 1).unwrap() {
            UndoOutcome::Applied { steps: 1, .. } => {}
            o => panic!("row {col:?}: the person's undo: {o:?}"),
        }
        let after = text(&s, p.conn);
        assert_ne!(before, after, "row {col:?}");
        assert!(
            after.contains("GAMMA\ndelta\n"),
            "row {col:?}: the agent's kept"
        );
        match s.undo(a.conn, 1).unwrap() {
            UndoOutcome::Applied { steps: 1, .. } => {}
            o => panic!("row {col:?}: the agent's undo: {o:?}"),
        }
        assert!(
            text(&s, p.conn).starts_with("ANN "),
            "row {col:?}: the person's kept"
        );
        match s.redo(a.conn, 1).unwrap() {
            UndoOutcome::Applied { steps: 1, .. } => {}
            o => panic!("row {col:?}: the agent's redo: {o:?}"),
        }
        assert_eq!(
            text(&s, p.conn),
            "ANN alpha\nbeta\nGAMMA\ndelta\n",
            "row {col:?}"
        );
        // a revert of the person's first change, by its author, long after it
        match s.revert(p.conn, ann, false).unwrap() {
            UndoOutcome::Applied { .. } => {}
            o => panic!("row {col:?}: the revert: {o:?}"),
        }
        assert_eq!(
            text(&s, p.conn),
            "alpha\nbeta\nGAMMA\ndelta\n",
            "row {col:?}"
        );
        // a restore of the import's version, as a new change
        let import = s
            .versions(p.conn)
            .unwrap()
            .into_iter()
            .find(|v| v.reason == crate::store::VersionReason::Import)
            .expect("the import's version");
        s.restore(p.conn, import.id).unwrap();
        let end = text(&s, p.conn);
        assert_eq!(end, start, "row {col:?}: restored");
        // the reader's events rebuild the text from the start
        let mut rebuilt = start.to_owned();
        let mut n = 0;
        while let Ok(ev) = events.try_recv() {
            rebuilt = crate::text::diff::apply(&rebuilt, &ev.hunks);
            n += 1;
        }
        assert!(n >= 8, "row {col:?}: the reader saw every change ({n})");
        assert_eq!(rebuilt, end, "row {col:?}: the events rebuild the text");
        finals.push((col, end));
    }
    let want = &finals[0].1;
    for (col, t) in &finals {
        assert_eq!(t, want, "row: {col:?} ends where Yrs does");
    }
    assert_eq!(finals.len(), cols().len());
}

/// Blame's sampled check (every blame, here) runs on a copy of the doc on its own engine, off
/// the session's lock, and finds the kept map sound. A native doc's copy is its records loaded
/// again by the engine, in the single-writer mode (v0.25: no relay, no admission).
#[test]
fn the_blame_check_copies_on_the_docs_engine() {
    for col in cols() {
        let f = fx("blame", every_blame_checked());
        let k = key("a.md");
        let s = f.make(&k, b"one\ntwo\n", col);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        edit(&s, a.conn, vec![ins(4, "bot\n")]);
        edit(&s, p.conn, vec![ins(0, "ann ")]);
        let loads = copy_loads();
        for _ in 0..3 {
            let b = s.blame(p.conn, ROOT, None);
            assert!(b.is_ok(), "row {col:?}: a sampled blame: {b:?}");
        }
        let checks = s.blame_checks_for_tests().unwrap();
        assert!(checks >= 2, "row {col:?}: the check ran ({checks})");
        if col.native() {
            assert_eq!(
                copy_loads() - loads,
                checks,
                "row {col:?}: each check loaded a copy from the records"
            );
        }
        assert!(f.audit(is_blame_check_event).is_empty(), "row {col:?}");
    }
}

/// Every blame sampled for the check.
fn every_blame_checked() -> Config {
    Config {
        blame_check_every: 1,
        ..config(true)
    }
}

/// Blame's check events: a mismatch, or a copy the check couldn't make.
fn is_blame_check_event(ev: &AuditEvent) -> bool {
    matches!(
        ev,
        AuditEvent::ProvenanceMismatch { .. } | AuditEvent::BlameCheckRefused { .. }
    )
}

impl Fx {
    /// The audit events raised so far that `keep` keeps.
    fn audit(&self, keep: impl Fn(&AuditEvent) -> bool) -> Vec<AuditEvent> {
        let all = self.host.events.lock().unwrap();
        all.iter().filter(|e| keep(e)).cloned().collect()
    }
}

/// Copies of native docs loaded on this thread for blame's check (0 without the engine).
fn copy_loads() -> u64 {
    #[cfg(feature = "native")]
    return crate::engine::adapter_plant::copy_loads();
    #[cfg(not(feature = "native"))]
    0
}

/// A planted blame divergence on every engine (restored-as-restorer: the kept map names the
/// restorer as the restored text's root): the sampled check reports it
/// ([`AuditEvent::ProvenanceMismatch`]) and serves the rebuild, on the native engine as on Yrs.
#[test]
fn the_blame_check_catches_a_planted_divergence() {
    use crate::differential::{with_prov_mutant, ProvMutant};
    for col in cols() {
        let f = fx("blame-mutant", every_blame_checked());
        let k = key("a.md");
        let s = f.make(&k, b"", col);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        with_prov_mutant(ProvMutant::RestoredAsRestorer, || {
            edit(&s, p.conn, vec![ins(0, "ann wrote this\n")]);
            // the first blame builds the map (cold): exact, and not sampled
            let b1 = s.blame(p.conn, ROOT, None).unwrap();
            assert_eq!(b1.lines[0].author, "ann", "row {col:?}");
            let end = text(&s, p.conn).find('\n').unwrap() + 1;
            edit(
                &s,
                p.conn,
                vec![Hunk {
                    start: 0,
                    end,
                    insert: String::new(),
                }],
            );
            s.undo(p.conn, 1).unwrap();
            // sampled: the planted map is found and the rebuild served
            let b2 = s.blame(p.conn, ROOT, None).unwrap();
            assert_eq!(
                b2.lines[0].restored_by.as_deref(),
                Some("ann"),
                "row {col:?}: the rebuild is served"
            );
            assert_eq!(b2, s.blame_rebuilt_for_tests(ROOT, None).unwrap());
        });
        let m = f.audit(|e| matches!(e, AuditEvent::ProvenanceMismatch { .. }));
        assert_eq!(
            m.len(),
            1,
            "row {col:?}: the planted divergence is reported: {m:?}"
        );
        assert!(f
            .audit(|e| matches!(e, AuditEvent::BlameCheckRefused { .. }))
            .is_empty());
    }
}

/// The check's copy of a native doc is independent of the live doc's memory: the live replica
/// takes a change its records never get (the text rewritten by the agent, the record dropped),
/// and the kept map is rebuilt from that memory. The sampled check, whose copy is the records
/// loaded again, finds the two apart and serves the blame the store holds.
/// `MPC_ADAPTER_PLANT=copy-as-twin` (the copy the live doc's twin, sharing its memory) misses it
/// and fails at "the copy found".
#[cfg(feature = "native")]
#[test]
fn the_blame_checks_copy_is_independent_of_the_live_doc() {
    use crate::engine::adapter_plant::{under, AdapterPlant};
    under(AdapterPlant::CopyAsTwin, || {
        let f = fx("blame-indep", every_blame_checked());
        let k = key("a.md");
        let s = f.make(&k, b"one\ntwo\n", Col::Native);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        edit(&s, a.conn, vec![ins(4, "bot\n")]);
        edit(&s, p.conn, vec![ins(0, "ann ")]);
        let before = s.blame(p.conn, ROOT, None).unwrap();
        assert_eq!(before.lines[0].author, "ann");
        s.rewrite_unrecorded_for_tests(a.conn, ROOT).unwrap();
        // the kept map, rebuilt (cold, not sampled) from the live memory: every line the agent's
        let live = s.blame(p.conn, ROOT, None).unwrap();
        assert!(
            live.lines.iter().all(|l| l.author == "bot"),
            "the live memory holds the rewrite: {live:?}"
        );
        // sampled: the copy from the records
        let checked = s.blame(p.conn, ROOT, None).unwrap();
        let m = f.audit(|e| matches!(e, AuditEvent::ProvenanceMismatch { .. }));
        assert_eq!(
            m.len(),
            1,
            "the copy found the live memory apart from the store: {m:?}"
        );
        assert_eq!(
            checked.lines[0].author, "ann",
            "the blame served is the store's"
        );
        assert_eq!(checked.lines[1].author, "bot");
    });
}

/// A copy the engine refuses (blame's copy under keys that aren't the doc's: another store
/// secret, none, another digest key) is reported as the check's own event
/// ([`AuditEvent::BlameCheckRefused`], with the refusal's code) and counted, its error returned:
/// never a mismatch, never a blame served unchecked, the kept map left as it was. With the doc's
/// keys again, the next check runs clean.
#[cfg(feature = "native")]
#[test]
fn a_copy_the_engine_refuses_is_reported_not_a_mismatch() {
    use crate::engine::adapter_plant::{with_copy_keys, CopyKeys};
    for keys in [
        CopyKeys::WrongSecret,
        CopyKeys::NoSecret,
        CopyKeys::WrongDigestKey,
    ] {
        let f = fx("blame-keys", every_blame_checked());
        let k = key("a.md");
        let s = f.make(&k, b"one\ntwo\n", Col::Native);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        edit(&s, p.conn, vec![ins(0, "ann ")]);
        // cold: builds the map, no copy
        let want = s.blame(p.conn, ROOT, None).unwrap();
        let loads = copy_loads();
        let refused = with_copy_keys(keys, || s.blame(p.conn, ROOT, None));
        let e = match refused {
            Err(e) => e,
            Ok(b) => panic!("{keys:?}: a blame served on a copy the keys can't open: {b:?}"),
        };
        let report = crate::errors::Refusal::report(&e);
        let code = match &e {
            SessionError::Doc(crate::doc::DocError::Engine { code, .. }) => Some(*code),
            _ => None,
        };
        eprintln!("{keys:?}: refused {} ({code:?})", report.id());
        assert!(
            code.is_some_and(|c| c.starts_with(crate::errors::ENGINE_PREFIX)),
            "{keys:?}: the engine's refusal, typed: {e:?}"
        );
        assert_eq!(copy_loads(), loads, "{keys:?}: no copy was loaded");
        let refusals = f.audit(|e| matches!(e, AuditEvent::BlameCheckRefused { .. }));
        assert_eq!(refusals.len(), 1, "{keys:?}: reported once: {refusals:?}");
        match &refusals[0] {
            AuditEvent::BlameCheckRefused { code, .. } => assert_eq!(*code, report.id()),
            other => panic!("{other:?}"),
        }
        assert_eq!(s.blame_check_refusals_for_tests().unwrap(), 1, "{keys:?}");
        assert!(
            f.audit(|e| matches!(e, AuditEvent::ProvenanceMismatch { .. }))
                .is_empty(),
            "{keys:?}: never a mismatch"
        );
        // the doc's keys again: checked clean, the same blame
        let b = s.blame(p.conn, ROOT, None).unwrap();
        assert_eq!(b, want, "{keys:?}");
        assert_eq!(
            copy_loads(),
            loads + 1,
            "{keys:?}: the next check loaded its copy"
        );
        assert!(
            f.audit(|e| matches!(e, AuditEvent::ProvenanceMismatch { .. }))
                .is_empty(),
            "{keys:?}"
        );
    }
}

/// Measurement (run by name with `--ignored`; never a gate): one sampled blame check's cost on
/// a native doc, by part (under the session's lock: the records read through one store
/// snapshot; off it: the copy's load and the provenance rebuild on it), on a doc of about
/// 100,000 characters with a short history and on a doc of 20,000 changes, three checks each.
/// With feature `native-replicas`, the relay copy the check made before (the state encoded
/// under the lock, then relayed) is timed beside it. One `BLAME-CHECK-COST` line per check.
#[cfg(feature = "native")]
#[test]
#[ignore = "a measurement, never a gate; run by name: crates/base/src/session/native_beta_tests.rs"]
fn blame_check_cost() {
    use std::fmt::Write as _;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1e3;
    println!(
        "BLAME-CHECK-RATE every={} every_large={} large_at={}",
        DEFAULT_BLAME_CHECK_EVERY, DEFAULT_BLAME_CHECK_EVERY_LARGE, DEFAULT_BLAME_CHECK_LARGE_AT
    );
    for shape in ["100k-chars", "20k-changes"] {
        let f = fx("blame-cost", config(true));
        let k = key("a.md");
        let mut body = String::new();
        // 43 characters a line: 2,326 lines are 100,018 characters
        let lines = if shape == "100k-chars" { 2_326 } else { 10 };
        for i in 0..lines {
            let _ = writeln!(body, "line {i:05} of the measured document, words");
        }
        let s = f.make(&k, body.as_bytes(), Col::Native);
        let p = s.join(person("ann"), Stay::Held).unwrap();
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        let changes = if shape == "100k-chars" { 10 } else { 20_000 };
        let started = std::time::Instant::now();
        for i in 0..changes {
            // every byte of this text is ASCII: any offset is a boundary
            let len = text(&s, p.conn).len();
            let at = (i * 7919) % (len + 1);
            let who = if i % 2 == 0 { p.conn } else { a.conn };
            edit(
                &s,
                who,
                vec![ins(at, if i % 40 == 39 { "\n" } else { "x" })],
            );
        }
        let built = started.elapsed();
        s.blame(p.conn, ROOT, None).unwrap();
        let chars = text(&s, p.conn).chars().count();
        let rows = f.store.native_records_for_tests(f.id(&k)).unwrap();
        let bytes: usize = rows.iter().map(|r| r.2.len()).sum();
        for n in 0..3 {
            let c = s.blame_check_cost_for_tests().unwrap();
            let reference = String::new();
            println!(
                "BLAME-CHECK-COST shape={shape} check={n} chars={chars} changes={changes} \
                 records={} record_bytes={bytes} build_s={:.1} lock_ms={:.2} load_ms={:.2} \
                 rebuild_ms={:.2}{reference}",
                rows.len(),
                built.as_secs_f64(),
                ms(c.under_lock),
                ms(c.load),
                ms(c.rebuild)
            );
        }
    }
}

/// Blame's check writes nothing: every engine record the store holds for the doc is the same,
/// byte for byte, before and after sampled checks, and the live doc's next commit (an edit,
/// then a reopen from the store) goes through after them.
#[cfg(feature = "native")]
#[test]
fn the_blame_check_leaves_the_store_as_it_was() {
    let mut f = fx("blame-store", every_blame_checked());
    let k = key("a.md");
    let s = f.make(&k, b"one\ntwo\n", Col::Native);
    let p = s.join(person("ann"), Stay::Held).unwrap();
    edit(&s, p.conn, vec![ins(0, "ann ")]);
    let id = f.id(&k);
    let records = |f: &Fx| f.store.native_records_for_tests(id).unwrap();
    let before = records(&f);
    assert!(before.len() >= 2, "the doc has records ({})", before.len());
    let loads = copy_loads();
    for _ in 0..3 {
        s.blame(p.conn, ROOT, None).unwrap();
    }
    assert!(copy_loads() - loads >= 2, "the check ran");
    assert_eq!(records(&f), before, "the store's records are unchanged");
    // the live doc's next commit
    edit(&s, p.conn, vec![ins(0, "next ")]);
    s.leave(p.conn).unwrap();
    drop(s);
    f.restart(f.config.clone());
    let after = records(&f);
    assert!(after.len() > before.len(), "the next commit was written");
    assert_eq!(&after[..before.len()], &before[..], "and only appended");
    let s = f
        .mgr
        .open_with(Arc::new(MD), &k, None, &Col::Native.opts())
        .unwrap();
    let r = s.join(person("rex"), Stay::Held).unwrap();
    assert_eq!(text(&s, r.conn), "next ann one\ntwo\n");
    assert!(f.audit(is_blame_check_event).is_empty());
}

// ---------------------------------------------------------------------------------------------
// The disk replica

/// A file-backed doc: edits are written back, and an outside save is merged as the outside
/// editor's change. A native doc's disk replica is the file's texts: its stored synced state is
/// the kit's text form, never engine bytes, and it reopens and merges again after a restart.
#[test]
fn outside_saves_merge_through_a_text_replica() {
    let mut exercised = 0;
    for col in cols() {
        let mut f = fx("disk", config(true));
        let k = key("a.md");
        fs::write(f.file("a.md"), "one\ntwo\n").unwrap();
        let s = f.make_file(&k, "a.md", col);
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        edit(&s, a.conn, vec![ins(0, "bot\n")]);
        s.flush(a.conn).unwrap();
        assert_eq!(
            fs::read_to_string(f.file("a.md")).unwrap(),
            "bot\none\ntwo\n"
        );
        let state = |f: &Fx| {
            f.store
                .sync_states(f.id(&k))
                .unwrap()
                .0
                .expect("a synced state")
                .state
        };
        let synced = state(&f);
        assert_eq!(
            super::live::is_text_replica_for_tests(&synced),
            col.native(),
            "row {col:?}: a native doc's synced state is its texts, a Yrs doc's its state"
        );
        // an outside save while the agent's edit since isn't written: merged
        edit(&s, a.conn, vec![ins(0, "x")]);
        f.advance(10);
        fs::write(f.file("a.md"), "bot\none\ntwo\nthree\n").unwrap();
        match s.check_disk().unwrap() {
            DiskCheck::Ingested { .. } => {}
            o => panic!("row {col:?}: the save was merged: {o:?}"),
        }
        assert_eq!(text(&s, a.conn), "xbot\none\ntwo\nthree\n", "row {col:?}");
        let log = f.store.load(f.id(&k)).unwrap().updates;
        let (_, last) = log.last().unwrap();
        assert_eq!(last.author, EXTERNAL_PID, "row {col:?}");
        assert_eq!(matches!(last.body, EntryBody::Native(_)), col.native());
        s.flush(a.conn).unwrap();
        assert_eq!(
            fs::read_to_string(f.file("a.md")).unwrap(),
            "xbot\none\ntwo\nthree\n"
        );
        assert_eq!(
            super::live::is_text_replica_for_tests(&state(&f)),
            col.native(),
            "row {col:?}: after a merge and a write-back"
        );
        drop(s);
        // a restart: the stored replica opens, and the next outside save merges
        f.restart(config(true));
        fs::write(f.file("a.md"), "xbot\none\ntwo\nthree\nfour\n").unwrap();
        let s = f.open_file(&k, "a.md", &OpenOptions::new());
        let c = s.join(person("ann"), Stay::Held).unwrap().conn;
        assert_eq!(text(&s, c), "xbot\none\ntwo\nthree\nfour\n", "row {col:?}");
        assert!(
            s.audit_disk_sync().unwrap().is_empty(),
            "row {col:?}: in sync"
        );
        exercised += log.len();
    }
    assert!(exercised >= 4 * cols().len());
}

// ---------------------------------------------------------------------------------------------
// The live-text cap

/// A native doc's live text stays within the engine's `string_bytes_per_op` (4 MiB at its
/// defaults): an edit that would grow it past is refused with the cap's own code,
/// `NativeTextCap` (`MPC-E909` `native_text_cap`, exit 2, as the standard engine's size limits)
/// with nothing applied, an edit that shrinks it isn't, and an outside save that would grow it past is
/// declined (`too_large`), the doc as it was. The Yrs twin takes the same edit: the cap is the
/// native engine's alone.
#[test]
fn a_native_docs_live_text_is_capped() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("cap", config(true));
        let k = key("a.md");
        fs::write(f.file("a.md"), "one\n").unwrap();
        let s = f.make_file(&k, "a.md", col);
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        let cap = 4 << 20;
        let big = "y".repeat(cap);
        let v = s.read(a.conn).unwrap().version;
        let r = s.edit(
            a.conn,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![ins(0, &big)],
            }],
            None,
        );
        if col.native() {
            let e = match r {
                Err(e) => e,
                Ok(_) => panic!("row {col:?}: an edit past the cap is refused"),
            };
            assert!(
                matches!(
                    e,
                    SessionError::NativeTextCap {
                        limit,
                        would_be,
                    } if limit == cap && would_be == cap + 4
                ),
                "row {col:?}: the cap's own refusal: {e:?}"
            );
            assert_eq!(e.report().id(), "MPC-E909", "row: native_text_cap");
            assert_eq!(session_exit(&e), 2, "row: exit 2");
            assert_eq!(s.read(a.conn).unwrap().version, v, "row: nothing applied");
            assert_eq!(text(&s, a.conn), "one\n", "row: nothing dropped");
            // a shrinking edit still applies
            edit(
                &s,
                a.conn,
                vec![Hunk {
                    start: 0,
                    end: 4,
                    insert: String::new(),
                }],
            );
            assert_eq!(text(&s, a.conn), "");
            edit(&s, a.conn, vec![ins(0, "one\n")]);
            // an outside save past the cap: declined, the doc as it was
            let mut file = String::from("one\n");
            file.push_str(&big);
            fs::write(f.file("a.md"), &file).unwrap();
            match s.check_disk().unwrap() {
                DiskCheck::Declined(d) => assert_eq!(d.code, "too_large", "row {col:?}"),
                o => panic!("row {col:?}: a save past the cap is declined: {o:?}"),
            }
            assert_eq!(text(&s, a.conn), "one\n", "row {col:?}: the doc as it was");
        } else {
            assert!(r.is_ok(), "row {col:?}: Yrs takes it: {r:?}");
            assert_eq!(text(&s, a.conn).len(), cap + 4);
        }
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// The cut cadence, a host setting

/// The cut cadence is a host setting (`Config::native_cut_cadence`), on every build: by default
/// the Beta's, `min(200, max(100, n / 30))`, listed among the settings in effect; a host's own
/// is checked by `CutCadence::new`, which refuses a floor of 0, a floor over the ceiling, a
/// ceiling past `CEILING_MOST` and a divisor of 0, and takes the bounds themselves.
/// `MPC_BETA_PLANT=cadence-unchecked` fails at the first refusal's assert.
#[test]
fn the_cut_cadence_is_checked_and_defaults_to_the_betas() {
    let d = Config::default().native_cut_cadence;
    assert_eq!(
        (d.floor(), d.ceiling(), d.divisor()),
        (100, 200, 30),
        "row: the default is the Beta's"
    );
    assert_eq!(d, CutCadence::BETA);
    let mut rows = 0;
    for (n, want) in [
        (0, 100),
        (2_999, 100),
        (3_000, 100),
        (3_030, 101),
        (6_000, 200),
        (6_030, 200),
        (1_000_000, 200),
    ] {
        assert_eq!(d.every(n), want, "row: the threshold at {n} changes");
        rows += 1;
    }
    assert_eq!(d.live_cut_most(), 400, "row: twice the ceiling");
    assert_eq!(
        CutCadence::new(100, 200, 30, 30_000, 40),
        Ok(CutCadence::BETA)
    );
    for (f, c, v, want) in [
        (0, 500, 30, CadenceError::FloorZero),
        (
            600,
            500,
            30,
            CadenceError::FloorOverCeiling {
                floor: 600,
                ceiling: 500,
            },
        ),
        (
            100,
            CutCadence::CEILING_MOST + 1,
            30,
            CadenceError::CeilingTooHigh {
                ceiling: CutCadence::CEILING_MOST + 1,
                most: CutCadence::CEILING_MOST,
            },
        ),
        (100, 500, 0, CadenceError::DivisorZero),
    ] {
        assert_eq!(
            CutCadence::new(f, c, v, 30_000, 40),
            Err(want),
            "row: ({f}, {c}, {v}) is refused"
        );
        rows += 1;
    }
    let edge = CutCadence::new(1, CutCadence::CEILING_MOST, 1, 1, 1);
    assert!(edge.is_ok(), "row: the bounds themselves: {edge:?}");
    let listed = Config::default().limits();
    for (name, want) in [
        ("native_cut_floor", 100),
        ("native_cut_ceiling", 200),
        ("native_cut_divisor", 30),
    ] {
        assert!(
            listed.contains(&(name, want)),
            "row: {name} listed among the settings"
        );
    }
    println!("CADENCE rows={rows}");
}

/// Up to `bytes_from_changes` (30,000) changes in total, the cadence is the T rule as landed:
/// at n = 3,000, 29,999 and 30,000 a doc is due at `T(n)` changes since its last cut whatever
/// its tail's bytes (none, one, and far below a fortieth of the checkpoint's), not one change
/// before; forced at `2·T(n)`; past the large-uncut bound beyond twice the ceiling; and the T
/// rule up to a host's own byte threshold.
/// `MPC_BETA_PLANT=bytes-rule-below-30k` (the byte rule at any n) fails at the first cell's due.
#[test]
fn the_cadence_below_30k_is_the_t_rule() {
    const CHECKPOINT: u64 = 4_000_000;
    let c = CutCadence::BETA;
    let mut cells = 0;
    for n in [3_000, 29_999, 30_000] {
        let t = c.every(n);
        for tail_bytes in [0, 1, CHECKPOINT / 400] {
            assert_eq!(
                c.due(n, t - 1, tail_bytes, CHECKPOINT),
                None,
                "row: n={n}: not due one change before T(n)={t} (tail {tail_bytes} bytes)"
            );
            assert_eq!(
                c.due(n, t, tail_bytes, CHECKPOINT),
                Some(CutDue::Cadence),
                "row: n={n}: due at T(n)={t} whatever the tail's bytes ({tail_bytes} of a \
                 {CHECKPOINT}-byte checkpoint)"
            );
            assert_eq!(
                c.due(n, 2 * t, tail_bytes, CHECKPOINT),
                Some(CutDue::Forced),
                "row: n={n}: forced at 2T(n)={}",
                2 * t
            );
            assert_eq!(
                c.due(n, c.live_cut_most() + 1, tail_bytes, CHECKPOINT),
                Some(CutDue::LargeUncut),
                "row: n={n}: past the large-uncut bound beyond {} changes",
                c.live_cut_most()
            );
            cells += 1;
        }
    }
    // a host's own byte rule, from 1,000 changes: the T rule up to its threshold
    let own = CutCadence::new(100, 200, 30, 1_000, 10).unwrap();
    assert_eq!(
        own.due(1_000, 100, 0, 1_000),
        Some(CutDue::Cadence),
        "row: at a host's own threshold (1,000 changes), due at T(n) whatever the bytes"
    );
    cells += 1;
    assert_eq!(cells, 10, "control: every cell ran");
    println!("CADENCE-BELOW-30K cells={cells}");
}

/// Above `bytes_from_changes` (30,000) changes in total, a cut also waits for the bytes: at
/// n = 30,001 and 100,000, with a checkpoint of 4,000,000 bytes, a tail of `T(n)` changes is not
/// due at checkpoint/40 − 1 bytes and is due at checkpoint/40; never before `T(n)` changes, even
/// with the tail at checkpoint/10; forced at `2·T(n)` changes and checkpoint/20 bytes, not one
/// change or one byte short of either; above a host's own byte threshold, its own divisor. (The
/// large-uncut bound above 30,000 is the next row's.)
/// `MPC_BETA_PLANT=bytes-rule-ignored` (the change rule alone) fails at the first cell's
/// checkpoint/40 − 1 assert; `MPC_BETA_PLANT=bytes-before-t` (the byte rule alone) at its
/// never-before-T assert.
#[test]
fn the_cadence_above_30k_waits_for_the_bytes() {
    const CHECKPOINT: u64 = 4_000_000;
    let c = CutCadence::BETA;
    let (b40, b20, b10) = (CHECKPOINT / 40, CHECKPOINT / 20, CHECKPOINT / 10);
    let mut cells = 0;
    for n in [30_001, 100_000] {
        let t = c.every(n);
        assert_eq!(t, 200, "control: T({n}) is the ceiling");
        assert_eq!(
            c.due(n, t, b40 - 1, CHECKPOINT),
            None,
            "row: n={n}: not due at T(n)={t} changes with the tail at checkpoint/40 - 1 bytes"
        );
        assert_eq!(
            c.due(n, t, b40, CHECKPOINT),
            Some(CutDue::Cadence),
            "row: n={n}: due at T(n)={t} changes with the tail at checkpoint/40 bytes"
        );
        assert_eq!(
            c.due(n, t - 1, b10, CHECKPOINT),
            None,
            "row: n={n}: never due before T(n)={t} changes, even at checkpoint/10 bytes"
        );
        assert_eq!(
            c.due(n, 2 * t, b20, CHECKPOINT),
            Some(CutDue::Forced),
            "row: n={n}: forced at 2T(n) changes and checkpoint/20 bytes"
        );
        assert_eq!(
            c.due(n, 2 * t, b20 - 1, CHECKPOINT),
            Some(CutDue::Cadence),
            "row: n={n}: not forced one byte short of checkpoint/20"
        );
        assert_eq!(
            c.due(n, 2 * t - 1, b20, CHECKPOINT),
            Some(CutDue::Cadence),
            "row: n={n}: not forced one change short of 2T(n)"
        );
        let most = c.live_cut_most();
        assert_eq!(
            c.due(n, most + 1, b40, CHECKPOINT),
            Some(CutDue::Cadence),
            "row: n={n}: beyond {most} changes but under checkpoint/20 bytes: due, not forced"
        );
        cells += 1;
    }
    // a host's own byte rule: above 1,000 changes, a tenth of the checkpoint
    let own = CutCadence::new(100, 200, 30, 1_000, 10).unwrap();
    assert_eq!(
        own.due(1_001, 100, 99, 1_000),
        None,
        "row: above a host's own threshold, its divisor: not due at 99 bytes < 1,000 / 10"
    );
    assert_eq!(
        own.due(1_001, 100, 100, 1_000),
        Some(CutDue::Cadence),
        "row: above a host's own threshold, due at 1,000 / 10 bytes"
    );
    cells += 1;
    assert_eq!(cells, 3, "control: every cell ran");
    println!("CADENCE-ABOVE-30K cells={cells}");
}

/// Above 30,000 changes in total, forced stays live: the large-uncut bound is twice the forced
/// threshold in both figures, more than `4·T(n)` changes AND more than checkpoint/10 bytes. At
/// n = 100,000 (`T(n)` = 200) with a checkpoint of 4,000,000 bytes, a doc of small edits whose
/// tail crosses checkpoint/20 bytes after 1,600 changes is forced (cut while editing goes on),
/// not left for the idle slot; so is one at checkpoint/10 bytes, and one past checkpoint/10 at
/// `4·T(n)` changes; only past both (more than checkpoint/10 bytes and more than `4·T(n)`
/// changes) is it a large uncut doc, left for the idle slot.
/// `MPC_BETA_PLANT=forced-dead-above-30k` (the bound at twice the ceiling and checkpoint/20, which
/// shadowed forced) fails at the first cell.
#[test]
fn forced_stays_live_above_30k() {
    const CHECKPOINT: u64 = 4_000_000;
    let c = CutCadence::BETA;
    let (b20, b10) = (CHECKPOINT / 20, CHECKPOINT / 10);
    let n = 100_000;
    let t = c.every(n);
    assert_eq!(t, 200, "control: T({n}) is the ceiling");
    let mut cells = 0;
    for (changes, bytes, want, what) in [
        (
            1_600,
            b20 + 1,
            CutDue::Forced,
            "small edits crossing checkpoint/20: forced",
        ),
        (
            1_600,
            b10,
            CutDue::Forced,
            "at checkpoint/10 bytes: still forced",
        ),
        (
            4 * t,
            b10 + 1,
            CutDue::Forced,
            "past checkpoint/10 at 4T(n) changes: still forced",
        ),
        (
            4 * t + 1,
            b10 + 1,
            CutDue::LargeUncut,
            "past both: left for the idle slot",
        ),
        (
            1_600,
            b10 + 1,
            CutDue::LargeUncut,
            "small edits past both: left for the idle slot",
        ),
    ] {
        assert_eq!(
            c.due(n, changes, bytes, CHECKPOINT),
            Some(want),
            "row: n={n}, {changes} changes, {bytes} tail bytes: {what}"
        );
        cells += 1;
    }
    assert_eq!(cells, 5, "control: every cell ran");
    println!("CADENCE-FORCED-ABOVE-30K cells={cells}");
}

/// The byte rule's settings: by default from 30,000 changes in total and a fortieth of the
/// checkpoint, listed among the settings in effect (`native_cut_bytes_from_changes`,
/// `native_cut_bytes_divisor`); `CutCadence::new` refuses a byte rule from 0 changes and a byte
/// divisor of 0, and takes the bounds themselves (a host's own byte settings are the rule `due`
/// applies: the cells in the two rows above).
/// `MPC_BETA_PLANT=cadence-unchecked` fails at the first refusal's assert.
#[test]
fn the_cadence_byte_settings_are_checked_and_listed() {
    let d = CutCadence::BETA;
    assert_eq!(
        (d.bytes_from_changes(), d.bytes_divisor()),
        (30_000, 40),
        "row: the defaults"
    );
    assert_eq!(
        CutCadence::new(100, 200, 30, 0, 40),
        Err(CadenceError::BytesFromZero),
        "row: a byte rule from 0 changes is refused"
    );
    assert_eq!(
        CutCadence::new(100, 200, 30, 30_000, 0),
        Err(CadenceError::BytesDivisorZero),
        "row: a byte divisor of 0 is refused"
    );
    let edge = CutCadence::new(100, 200, 30, 1, 1);
    assert!(edge.is_ok(), "row: the bounds themselves: {edge:?}");
    let listed = Config::default().limits();
    for (name, want) in [
        ("native_cut_bytes_from_changes", 30_000),
        ("native_cut_bytes_divisor", 40),
    ] {
        assert!(
            listed.contains(&(name, want)),
            "row: {name} listed among the settings"
        );
    }
    println!("CADENCE-BYTE-SETTINGS ok");
}

/// A host's cadence reaches its native docs: a doc made under it runs under it, and after a
/// restart under another cadence the reopened doc runs under the new one (a doc takes the
/// setting at its next open). The Yrs twin has no cadence.
/// `MPC_BETA_PLANT=cadence-not-taken` fails at the made doc's assert.
#[test]
fn a_hosts_cut_cadence_reaches_its_native_docs() {
    let mut exercised = 0;
    for col in cols() {
        let first = CutCadence::new(10, 20, 5, 30_000, 40).unwrap();
        let mut f = fx(
            "cadence",
            Config {
                native_cut_cadence: first,
                ..config(true)
            },
        );
        let k = key("a.md");
        let s = f.make(&k, b"one\n", col);
        #[cfg(feature = "native")]
        {
            let want = col.native().then_some(first);
            assert_eq!(
                s.native_cut_cadence_for_tests().unwrap(),
                want,
                "row {col:?}: the made doc runs under the host's cadence"
            );
        }
        drop(s);
        let second = CutCadence::new(50, 60, 2, 1_000, 10).unwrap();
        f.restart(Config {
            native_cut_cadence: second,
            ..config(true)
        });
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        #[cfg(feature = "native")]
        {
            let want = col.native().then_some(second);
            assert_eq!(
                s.native_cut_cadence_for_tests().unwrap(),
                want,
                "row {col:?}: the reopened doc runs under the new cadence"
            );
        }
        drop(s);
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// Keys: by the store's salt and the doc's id

/// A host is asked a native doc's keys by its `NativeDocId`: its store's salt and its id there.
/// Two docs of one store are asked with the one salt and their own ids; a reopen after a
/// restart, and after a rename (`rekey`), asks the same id, and the doc opens under the keys
/// derived from it; a second store has its own salt, so its first doc (the same id as the
/// first store's) is asked with another `NativeDocId`, and its keys differ.
/// `MPC_BETA_PLANT=salt-per-call` (no salt kept) fails at the one-salt assert.
#[cfg(feature = "native")]
#[test]
fn a_hosts_keys_follow_the_doc_by_its_store_salt_and_id() {
    let ids = |keys: &Keys| -> Vec<(String, crate::NativeDocId)> {
        keys.asked
            .lock()
            .unwrap()
            .iter()
            .map(|(k, id)| (k.path.clone(), *id))
            .collect()
    };
    let mut f = fx("salt", config(true));
    let keys = Arc::new(Keys::default());
    f.mgr = manager_with(&f.store, &f.host, config(true), keys.clone());
    let (a, b) = (key("a.md"), key("b.md"));
    drop(f.make(&a, b"one\n", Col::Native));
    drop(f.make(&b, b"two\n", Col::Native));
    let asked = ids(&keys);
    assert_eq!(asked.len(), 2, "control: asked once per create: {asked:?}");
    let (ia, ib) = (asked[0].1, asked[1].1);
    assert_eq!(
        ia.store_salt(),
        ib.store_salt(),
        "row: one salt for the store's docs"
    );
    assert_ne!(ia.store_salt(), [0; 16], "row: a salt was minted");
    assert_eq!(
        (ia.doc(), ib.doc()),
        (f.id(&a), f.id(&b)),
        "row: each doc asked by its own id"
    );
    // a restart, then a rename: the same id, and the doc opens under its keys
    let _ = f.mgr.release();
    let keys = Arc::new(Keys::default());
    f.mgr = manager_with(&f.store, &f.host, config(true), keys.clone());
    let c = key("c.md");
    f.mgr.rekey(&a, c.clone()).unwrap();
    let s = f.mgr.open(Arc::new(MD), &c, None).unwrap();
    let r = s.join(agent("reader"), Stay::Held).unwrap();
    assert_eq!(text(&s, r.conn), "one\n", "row: the renamed doc opens");
    assert_eq!(
        ids(&keys),
        vec![("c.md".to_owned(), ia)],
        "row: asked by the same id after a restart and a rename"
    );
    drop(s);
    // a second store: its own salt
    let g = fx("salt-2", config(true));
    let keys2 = Arc::new(Keys::default());
    let mut g = g;
    g.mgr = manager_with(&g.store, &g.host, config(true), keys2.clone());
    drop(g.make(&a, b"one\n", Col::Native));
    let other = ids(&keys2)[0].1;
    assert_eq!(
        other.doc(),
        ia.doc(),
        "control: the same first id in each store"
    );
    assert_ne!(
        other.store_salt(),
        ia.store_salt(),
        "row: each store has its own salt"
    );
    assert_ne!(
        other.bytes(),
        ia.bytes(),
        "row: so the docs are asked apart"
    );
}

// ---------------------------------------------------------------------------------------------
// Purge

/// Whether any of `records` holds `needle`'s bytes.
#[cfg(feature = "native")]
fn held(records: &[Vec<u8>], needle: &str) -> bool {
    records
        .iter()
        .any(|r| r.windows(needle.len()).any(|w| w == needle.as_bytes()))
}

/// An owner's purge of a native doc's history runs as on Yrs: the live text stays, and the
/// text a change inserted and another deleted is gone from everything the kit holds, the
/// doc's own engine records included (each held it before: the control). The native engine's
/// purge is one change, logged as a change of no text by the owner (the version moves by one;
/// on Yrs it doesn't), and the doc reopens after a restart with its live text. A second purge,
/// with nothing deleted since, adds no change.
/// `MPC_ADAPTER_PLANT=purge-leaves-deleted` (the engine erases no deleted element) fails at the
/// records' assert.
#[test]
fn an_owners_purge_erases_a_native_docs_history() {
    #[cfg(feature = "native")]
    use crate::engine::adapter_plant::{under, AdapterPlant};
    #[cfg(not(feature = "native"))]
    fn under<R>(_: (), f: impl FnOnce() -> R) -> R {
        f()
    }
    #[cfg(feature = "native")]
    let plant = AdapterPlant::PurgeLeavesDeleted;
    #[cfg(not(feature = "native"))]
    let plant = ();
    const SECRET: &str = "a secret line, typed then deleted\n";
    under(plant, || {
        let mut exercised = 0;
        for col in cols() {
            let mut f = fx("purge", config(true));
            let k = key("a.md");
            let s = f.make(&k, b"keep\n", col);
            let own = s.join(person("own"), Stay::Held).unwrap();
            let bot = s.join(agent("bot"), Stay::Held).unwrap();
            edit(&s, bot.conn, vec![ins(5, SECRET)]);
            edit(
                &s,
                bot.conn,
                vec![Hunk {
                    start: 5,
                    end: 5 + SECRET.len(),
                    insert: String::new(),
                }],
            );
            #[cfg(feature = "native")]
            if col.native() {
                let before = s.native_records_for_tests().unwrap().unwrap();
                assert!(
                    held(&before, SECRET),
                    "control: the records hold the deleted text"
                );
            }
            let v = s.read(own.conn).unwrap().version;
            let out = s.purge(own.conn, PurgeRequest::new(PurgeScope::History));
            assert!(
                out.is_ok(),
                "row {col:?}: the owner's purge runs: {:?}",
                out.err()
            );
            assert_eq!(
                text(&s, own.conn),
                "keep\n",
                "row {col:?}: the live text stays"
            );
            #[cfg(feature = "native")]
            if col.native() {
                let records = s.native_records_for_tests().unwrap().unwrap();
                assert!(
                    !held(&records, SECRET),
                    "row {col:?}: no record of the doc holds the deleted text"
                );
            }
            let after = s.read(own.conn).unwrap().version;
            assert_eq!(
                after,
                v + u64::from(col.native()),
                "row {col:?}: the native engine's purge is one change"
            );
            #[cfg(feature = "native")]
            if col.native() {
                let again = s.purge(own.conn, PurgeRequest::new(PurgeScope::History));
                assert!(
                    again.is_ok(),
                    "row {col:?}: a second purge: {:?}",
                    again.err()
                );
                assert_eq!(
                    s.read(own.conn).unwrap().version,
                    after,
                    "row {col:?}: nothing deleted since, no change"
                );
            }
            drop(s);
            let c = f.config.clone();
            f.restart(c);
            let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
            let r = s.join(agent("reader"), Stay::Held).unwrap();
            assert_eq!(text(&s, r.conn), "keep\n", "row {col:?}: it reopens");
            drop(s);
            exercised += 1;
        }
        assert_eq!(exercised, cols().len());
    });
}

/// A purge the native engine refuses partway (the erasure can't read a record it must rewrite:
/// a test hook hides every record but the doc's last two, `MPCE-E561`) leaves the doc as its
/// store holds it: the purge is refused, typed; the store's records are byte for byte as before
/// and the text is the stored text; the next edit commits; a purge after it erases the deleted
/// text from the records; and the doc reopens with its text. The session loads the doc again
/// from its store on the refusal. No plant: the published engine rolls a refused local purge
/// back itself, so skipping the reload changes nothing this row can see; it stays as the
/// regression check that the doc is as stored after a refused purge.
#[cfg(feature = "native")]
#[test]
fn a_refused_native_purge_leaves_the_doc_as_stored() {
    use crate::engine::adapter_plant::with_purge_reads_hidden;
    const SECRET: &str = "a secret line, typed then deleted\n";
    let mut f = fx("purge-refused", config(true));
    let k = key("a.md");
    let s = f.make(&k, b"keep\n", Col::Native);
    let own = s.join(person("own"), Stay::Held).unwrap();
    let bot = s.join(agent("bot"), Stay::Held).unwrap();
    edit(&s, bot.conn, vec![ins(5, SECRET)]);
    edit(
        &s,
        bot.conn,
        vec![Hunk {
            start: 5,
            end: 5 + SECRET.len(),
            insert: String::new(),
        }],
    );
    let records = |s: &Session| s.native_records_for_tests().unwrap().unwrap();
    let before = records(&s);
    assert!(
        held(&before, SECRET),
        "control: the records hold the deleted text"
    );
    let stored = text(&s, own.conn);
    let refused =
        with_purge_reads_hidden(|| s.purge(own.conn, PurgeRequest::new(PurgeScope::History)));
    let e = match refused {
        Err(e) => e,
        Ok(_) => panic!("row: a purge whose erasure can't read its records ran"),
    };
    let code = match &e {
        SessionError::Doc(crate::doc::DocError::Engine { code, .. }) => Some(*code),
        _ => None,
    };
    println!("PURGE-ROW refused: {code:?}: {e}");
    assert!(
        code.is_some_and(|c| c.starts_with(crate::errors::ENGINE_PREFIX)),
        "row: the engine's refusal, typed: {e:?}"
    );
    assert_eq!(
        records(&s),
        before,
        "row: the store's records are unchanged"
    );
    assert_eq!(
        text(&s, own.conn),
        stored,
        "row: the text is the stored text"
    );
    let next = s.edit(
        bot.conn,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks: vec![ins(0, "next\n")],
        }],
        None,
    );
    assert!(next.is_ok(), "row: the next edit commits: {:?}", next.err());
    let out = s.purge(own.conn, PurgeRequest::new(PurgeScope::History));
    assert!(out.is_ok(), "row: a purge after it runs: {:?}", out.err());
    assert!(
        !held(&records(&s), SECRET),
        "row: the deleted text is gone from the records"
    );
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
    let r = s.join(agent("reader"), Stay::Held).unwrap();
    assert_eq!(
        text(&s, r.conn),
        "next\nkeep\n",
        "row: it reopens with its text"
    );
}

/// A native purge committed through the session leaves the doc taking edits: the engine refuses
/// a doc's edits from its purge until the kit releases the purge's store switch (`MPCE-E584`),
/// which the kit does once the purge's one transaction has committed (`NativeDoc::committed`).
/// The next edit is taken, the text holds it, and the doc reopens with it. Plant
/// `purge-switch-never-released` (the switch dropped unreleased) caught at "the next edit after
/// the purge is taken".
#[cfg(feature = "native")]
#[test]
fn the_next_edit_after_a_native_purge_is_taken() {
    use crate::engine::adapter_plant::{under, AdapterPlant};
    const SECRET: &str = "a secret line, typed then deleted\n";
    under(AdapterPlant::PurgeSwitchNeverReleased, || {
        let mut f = fx("purge-next-edit", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"keep\n", Col::Native);
        let own = s.join(person("own"), Stay::Held).unwrap();
        let bot = s.join(agent("bot"), Stay::Held).unwrap();
        edit(&s, bot.conn, vec![ins(5, SECRET)]);
        edit(
            &s,
            bot.conn,
            vec![Hunk {
                start: 5,
                end: 5 + SECRET.len(),
                insert: String::new(),
            }],
        );
        let out = s.purge(own.conn, PurgeRequest::new(PurgeScope::History));
        assert!(out.is_ok(), "control: the purge runs: {:?}", out.err());
        let next = s.edit(
            bot.conn,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![ins(0, "next\n")],
            }],
            None,
        );
        assert!(
            next.is_ok(),
            "row: the next edit after the purge is taken: {:?}",
            next.err()
        );
        assert_eq!(text(&s, own.conn), "next\nkeep\n", "row: the text holds it");
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let r = s.join(agent("reader"), Stay::Held).unwrap();
        assert_eq!(
            text(&s, r.conn),
            "next\nkeep\n",
            "row: it reopens with its text"
        );
    });
}

/// A native doc's edit whose store commit fails (at `CommitDurability::Immediate`): the
/// session loads the doc again from its store, the same recovery as a refused purge's, so no
/// record of the failed change stays pending to be written out of step with the store. Three
/// failures: a planted one before the store's transaction, the transaction interrupted before
/// its commit, and after it (the change landed, the call still failed). Each time the edit is
/// refused; the store's records are as before unless the change landed; the next edit commits;
/// the doc's text is the store's (with the failed change only when it landed); one `Recovered`;
/// and the store reopened loads the doc with the live text. Plant `native-commit-skips-recover`
/// (the session keeps the doc the failure left) caught at "the next edit commits".
#[cfg(feature = "native")]
#[test]
fn a_failed_native_commit_reloads_the_doc_from_its_store() {
    use crate::differential::{with_apply_fault, ApplyFault};
    use crate::store::{CommitInterrupt, INTERRUPT_COMMIT};
    let mut exercised = 0;
    for arm in ["planted", "before", "after"] {
        let mut f = fx(&format!("failed-commit-{arm}"), config(true));
        let k = key("a.md");
        let s = f.make(&k, b"keep\n", Col::Native);
        let bot = s.join(agent("bot"), Stay::Held).unwrap();
        edit(&s, bot.conn, vec![ins(5, "one\n")]);
        let records = |s: &Session| s.native_records_for_tests().unwrap().unwrap();
        let before = records(&s);
        f.host.events.lock().unwrap().clear();
        let attempt = || {
            s.edit(
                bot.conn,
                vec![Edit::Text {
                    root: ROOT.into(),
                    hunks: vec![ins(0, "lost\n")],
                }],
                None,
            )
        };
        let interrupted = |at: CommitInterrupt| {
            INTERRUPT_COMMIT.with(|i| i.set(Some(at)));
            let r = attempt();
            INTERRUPT_COMMIT.with(|i| i.set(None));
            r
        };
        let failed = match arm {
            "planted" => with_apply_fault(ApplyFault::StoreCommitFails, attempt),
            "before" => interrupted(CommitInterrupt::Before),
            _ => interrupted(CommitInterrupt::After),
        };
        assert!(
            failed.is_err(),
            "control: {arm}: the edit whose commit failed is refused: {:?}",
            failed.map(|r| r.version)
        );
        let landed = arm == "after";
        if !landed {
            assert_eq!(
                records(&s),
                before,
                "row: {arm}: the store's records are as before"
            );
        }
        let next = s.edit(
            bot.conn,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![ins(0, "next\n")],
            }],
            None,
        );
        assert!(
            next.is_ok(),
            "row: {arm}: the next edit commits: {:?}",
            next.err()
        );
        let want = if landed {
            "next\nlost\nkeep\none\n"
        } else {
            "next\nkeep\none\n"
        };
        let live = text(&s, bot.conn);
        assert_eq!(live, want, "row: {arm}: the doc's text is the store's");
        let recovered = f
            .host
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, AuditEvent::Recovered { key, .. } if *key == k))
            .count();
        assert_eq!(recovered, 1, "row: {arm}: one Recovered");
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = f
            .mgr
            .open(Arc::new(MD), &k, None)
            .unwrap_or_else(|e| panic!("row: {arm}: the store loads the doc: {e}"));
        let r = s.join(agent("reader"), Stay::Held).unwrap();
        assert_eq!(
            text(&s, r.conn),
            live,
            "row: {arm}: the store holds the live text"
        );
        exercised += 1;
    }
    assert_eq!(exercised, 3, "control: every arm ran");
}

// ---------------------------------------------------------------------------------------------
// Erasing a participant

/// The erased person's pid (their name too: [`person`] names a participant by it) and the two
/// runs they type, each a needle for the store file's scan. No 8-byte window of one is in the
/// kept text, the other pids or the pseudonym.
const GONE: &str = "gone-5d2e8a";
const RUN_ONE: &str = "first run of theirs, 3f9c1a7e\n";
const RUN_TWO: &str = "second run of theirs, b62d04c9\n";
const PSEUDONYM: &str = "anon-71";

/// Which of `needles` the whole store file holds, whole or by any 8-byte window (the store's
/// own scan of its file).
fn in_store(f: &Fx, needles: &[&str]) -> Vec<usize> {
    let b: Vec<&[u8]> = needles.iter().map(|s| s.as_bytes()).collect();
    let mut v: Vec<usize> = f
        .store
        .scan_for(&b)
        .unwrap()
        .iter()
        .map(|x| x.needle)
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// One erasure on `col`'s engine: the erased person joins first and types two runs; the owner
/// joins after them and, with `bystander`, an agent after the owner, which adds a line of its
/// own; the owner deletes both runs and erases the person. The erasure runs; the person's
/// connection is gone; the live text stays; on the native engine the erasure is one change,
/// logged under the owner who erased (their pid and surface), on Yrs no change; and the whole
/// store file then holds no byte of either run or of the person's name, which it held before
/// (the control).
fn erase_row(col: Col, bystander: bool) {
    let f = fx("erase", config(true));
    let k = key("a.md");
    let s = f.make(&k, b"keep\n", col);
    let gone = s.join(person(GONE), Stay::Held).unwrap();
    let own = s.join(person("own"), Stay::Held).unwrap();
    let ed = bystander.then(|| s.join(agent("ed"), Stay::Held).unwrap());
    let runs = RUN_ONE.len() + RUN_TWO.len();
    edit(&s, gone.conn, vec![ins(5, RUN_ONE)]);
    edit(&s, gone.conn, vec![ins(5 + RUN_ONE.len(), RUN_TWO)]);
    let mut kept = String::from("keep\n");
    if let Some(ed) = &ed {
        edit(&s, ed.conn, vec![ins(5 + runs, "ed's line\n")]);
        kept.push_str("ed's line\n");
    }
    edit(
        &s,
        own.conn,
        vec![Hunk {
            start: 5,
            end: 5 + runs,
            insert: String::new(),
        }],
    );
    assert_eq!(
        text(&s, own.conn),
        kept,
        "control: row {col:?}: the owner deleted both runs"
    );
    assert_eq!(
        in_store(&f, &[RUN_ONE, RUN_TWO, GONE]),
        vec![0, 1, 2],
        "control: row {col:?}: the store file holds both runs and the name before the erasure"
    );
    let v = s.read(own.conn).unwrap().version;
    let out = s.purge(
        own.conn,
        PurgeRequest::new(PurgeScope::Participant {
            pid: GONE.into(),
            pseudonym: PSEUDONYM.into(),
        }),
    );
    assert!(
        out.is_ok(),
        "row {col:?}: the owner's erasure runs: {:?}",
        out.err()
    );
    assert!(
        s.touch(gone.conn).is_err(),
        "row {col:?}: the erased person's connection was removed"
    );
    assert_eq!(
        s.read(own.conn).unwrap().version,
        v + u64::from(col.native()),
        "row {col:?}: on the native engine the erasure is one change, on Yrs none"
    );
    if col.native() {
        let newest = s
            .log(own.conn, &LogQuery::default())
            .unwrap()
            .into_iter()
            .find_map(|i| match i {
                LogItem::Change { info, .. } => Some(info),
                _ => None,
            })
            .expect("control: the log lists changes");
        assert_eq!(
            (newest.seq, newest.author.as_str(), newest.via.as_str()),
            (v + 1, "own", "tab"),
            "row {col:?}: the erasure's change names the owner who erased"
        );
    }
    assert_eq!(text(&s, own.conn), kept, "row {col:?}: the live text stays");
    assert_eq!(
        in_store(&f, &[RUN_ONE, RUN_TWO, GONE]),
        Vec::<usize>::new(),
        "row {col:?}: the store file holds no byte of the erased person's runs or name"
    );
    if let Some(ed) = ed {
        assert!(s.touch(ed.conn).is_ok(), "row {col:?}: the bystander stays");
    }
}

/// An owner erases a person who joined before them, on each engine ([`erase_row`]): the
/// erasure removes the person's connection, which moves the owner's place among the members,
/// and runs to the end on both engines all the same, leaving no byte of the person's runs or
/// name in the store file.
#[test]
fn an_erasure_of_a_person_who_joined_before_the_owner_runs() {
    let mut exercised = 0;
    for col in cols() {
        erase_row(col, false);
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

/// As [`an_erasure_of_a_person_who_joined_before_the_owner_runs`], with an agent that joined
/// after the owner and wrote: the erasure moves the agent into the owner's old place among the
/// members, and the native engine's erasure is still logged under the owner who erased, never
/// the agent. `MPC_BETA_PLANT=erasure-stale-member-index` (the owner's place from before the
/// erasure) fails at the attribution's assert.
#[test]
fn an_erasure_is_logged_under_the_owner_who_erased() {
    let mut exercised = 0;
    for col in cols() {
        erase_row(col, true);
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// Tier 0: no move to or from it

/// In the Beta a doc on the native engine doesn't move to or from tier 0. A promotion asked at
/// its key is refused `NativeNoTier0` (`MPC-E721`, exit 4), as is its demotion, nothing changed:
/// still on the native engine, its rows' tables and its log as they were, its text as it was.
/// The Yrs twin: a promotion asked at a text doc's key is the standard refusal, `PackMismatch`
/// (exit 4, the same class), and the doc demotes to tier 0.
/// `MPC_BETA_PLANT=native-demotes` (the demote's refusal skipped) fails at the demote's assert.
#[test]
fn a_native_doc_neither_demotes_nor_promotes() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx_blobs("tier0", config(true));
        let k = key("a.md");
        fs::write(f.file("a.md"), "one\n").unwrap();
        let s = f.make_file(&k, "a.md", col);
        let a = s.join(agent("bot"), Stay::Held).unwrap();
        edit(&s, a.conn, vec![ins(4, "two\n")]);
        s.leave(a.conn).unwrap();
        drop(s);
        let id = f.id(&k);
        let tables = f.store.tables_holding(id).unwrap();
        let log = f.store.load(id).unwrap().updates.len();
        let p = f.mgr.promote_blob(Arc::new(MD), &k);
        let pe = match p {
            Err(e) => e,
            Ok(_) => panic!("row {col:?}: a promotion at a text doc's key is refused"),
        };
        assert_eq!(
            session_exit(&pe),
            4,
            "row {col:?}: the promotion's exit: {pe:?}"
        );
        let d = f.mgr.demote_text_file(
            Arc::new(MD),
            Arc::new(AnyFile),
            &k,
            &f.file("a.md"),
            &f.dir.join("ws"),
        );
        if col.native() {
            assert!(
                matches!(pe, SessionError::NativeNoTier0 { verb: "promote" }),
                "row {col:?}: a promotion at a native doc's key: {pe:?}"
            );
            assert_eq!(pe.report().id(), "MPC-E721", "row: native_no_tier0");
            let de = match d {
                Err(e) => e,
                Ok(_) => panic!("row {col:?}: a native doc's demotion is refused"),
            };
            assert!(
                matches!(de, SessionError::NativeNoTier0 { verb: "demote" }),
                "row {col:?}: {de:?}"
            );
            assert_eq!(de.report().id(), "MPC-E721", "row: native_no_tier0");
            assert_eq!(session_exit(&de), 4, "row: exit 4");
            assert_eq!(
                family_of(&f.engine_of(&k)),
                family(col),
                "row: still on the native engine"
            );
            assert_eq!(
                f.store.tables_holding(id).unwrap(),
                tables,
                "row: its tables"
            );
            assert_eq!(f.store.load(id).unwrap().updates.len(), log, "row: its log");
            let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
            let r = s.join(agent("reader"), Stay::Held).unwrap();
            assert_eq!(text(&s, r.conn), "one\ntwo\n", "row: its text");
        } else {
            assert!(
                matches!(pe, SessionError::PackMismatch { .. }),
                "row {col:?}: the standard refusal: {pe:?}"
            );
            let done = d.map(|(_, d)| d);
            assert!(done.is_ok(), "row {col:?}: the doc demotes: {done:?}");
        }
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// One replica: no sync bytes

/// A native doc keeps one replica, the host's: the Doc's sync calls refuse the native engine's
/// own sync bytes (a second replica, `MPC-E166`) and Yjs bytes (`MPC-E168`), exit 2, nothing
/// applied. The Yrs twin takes the same Yjs bytes.
/// `MPC_BETA_PLANT=sync-path-open` (the Doc's refusal opened) fails at "a native vector" in a
/// build with the replica side (feature `native-replicas`), where the bytes then reach the
/// engine's sync calls; without it the adapter refuses every sync byte itself, before the engine.
#[cfg(feature = "native")]
#[test]
fn sync_bytes_never_reach_a_native_doc() {
    use crate::doc::{Doc, DocError};
    // each doc its own keys: two stores never share a digest key or a secret; each in the
    // engine's single-writer mode, as every native doc a host has
    let native = |n: u8| {
        Doc::new_native_detached(MD.schema(), crate::NativeKeys::new([n; 32], [n + 1; 32]))
            .unwrap()
            .0
    };
    let schema = MD.schema();
    let mut doc = native(7);
    doc.replace_text_as(5, ROOT, "seed\n").unwrap();
    let before = doc.text(ROOT).unwrap();
    // native sync bytes: a native version vector (the codec's frame) and another native doc's
    // update
    let mut other = native(17);
    let vector = kessel_crdt::codec::encode::version_vector(
        &kessel_crdt::codec::id::VersionVector::default(),
        &kessel_crdt::DEFAULT_LIMITS,
    )
    .unwrap()
    .into_vec();
    let update = other
        .edit_as(
            6,
            &[Edit::Text {
                root: ROOT.into(),
                hunks: vec![ins(0, "x")],
            }],
        )
        .unwrap()
        .expect("a change");
    // Yjs bytes: a Yrs doc's vector and update
    let mut yrs = Doc::new(schema).unwrap();
    let yjs_vector = yrs.try_state_vector().unwrap();
    let yjs = yrs
        .edit_as(
            6,
            &[Edit::Text {
                root: ROOT.into(),
                hunks: vec![ins(0, "y")],
            }],
        )
        .unwrap()
        .expect("a change");
    let one = |r: std::result::Result<(), DocError>, what: &str| {
        let e = r.expect_err(what);
        assert!(
            matches!(e, DocError::NativeOneReplica),
            "row: {what}: {e:?}"
        );
        let rep = crate::errors::Refusal::report(&e);
        assert_eq!((rep.id(), rep.exit()), ("MPC-E166", 2), "row: {what}");
    };
    one(doc.encode_diff(&vector).map(|_| ()), "a native vector");
    one(
        doc.check_client_update(&update, 6).map(|_| ()),
        "a native update checked",
    );
    one(
        doc.apply_client_update(&update, 6).map(|_| ()),
        "a native update applied",
    );
    let no_yjs = |r: std::result::Result<(), DocError>, what: &str| {
        let e = r.expect_err(what);
        assert!(matches!(e, DocError::NativeNoYjs), "row: {what}: {e:?}");
        let rep = crate::errors::Refusal::report(&e);
        assert_eq!((rep.id(), rep.exit()), ("MPC-E168", 2), "row: {what}");
    };
    no_yjs(doc.encode_diff(&yjs_vector).map(|_| ()), "a Yjs vector");
    no_yjs(
        doc.check_client_update(&yjs, 6).map(|_| ()),
        "a Yjs update checked",
    );
    no_yjs(
        doc.apply_client_update(&yjs, 6).map(|_| ()),
        "a Yjs update applied",
    );
    assert_eq!(doc.text(ROOT).unwrap(), before, "row: nothing applied");
    // the Yrs twin takes the Yjs update
    let mut twin = Doc::new(schema).unwrap();
    twin.apply_client_update(&yjs, 6).unwrap();
    assert_eq!(twin.text(ROOT).unwrap(), "y");
}

// ---------------------------------------------------------------------------------------------
// The native cut through sessions: the after-commit check, the tick's queue, a clean unload

/// What a tick reported for native cuts, over a run.
#[derive(Default)]
struct CutLog {
    cuts: Vec<NativeCut>,
    deferred_ticks: usize,
    released: usize,
}

impl CutLog {
    fn took(&mut self, rep: &TickReport) {
        self.cuts.extend(rep.native_cuts.iter().cloned());
        self.deferred_ticks += usize::from(rep.native_cuts_deferred > 0);
        self.released += usize::from(rep.memory_released.is_some());
    }
}

/// One change of the cut rows: a line inserted at the start, by `c`, landed (the control).
fn one_change(s: &Session, c: ConnId, k: u64) {
    let v = s.read(c).unwrap().version;
    edit(s, c, vec![ins(0, &format!("{k}\n"))]);
    assert_eq!(
        s.read(c).unwrap().version,
        v + 1,
        "control: change {k} landed"
    );
}

/// A native doc's changes since its last cut (0 on Yrs).
fn since_cut(s: &Session) -> u64 {
    #[cfg(feature = "native")]
    if let Some((_, _, since)) = s.native_cut_state_for_tests().unwrap() {
        return since;
    }
    let _ = s;
    0
}

/// The session's native doc as its cuts left it: (generation, changes, changes since its cut).
#[cfg(feature = "native")]
fn cut_state(s: &Session) -> (crate::store::NativeGen, u64, u64) {
    s.native_cut_state_for_tests()
        .unwrap()
        .expect("a native doc its store holds")
}

/// `n` changes through a real session, a tick after each with the host idle (the clock moved
/// on by two seconds: past the idle window, and past the duty gap of any cut under 200 ms):
/// after every tick the doc is not due (the queue cut it at its cadence), so its changes
/// since its last cut stay under the cadence's `T(n)`, not `n`. Returns what the ticks reported.
#[cfg(feature = "native")]
fn drive_idle(f: &Fx, s: &Session, c: ConnId, n: u64, what: &str) -> CutLog {
    let cadence = CutCadence::BETA;
    let mut log = CutLog::default();
    for k in 0..n {
        one_change(s, c, k);
        f.advance(2_000);
        let rep = f.mgr.tick().unwrap();
        assert!(rep.errors.is_empty(), "control: tick {k}: {:?}", rep.errors);
        log.took(&rep);
        let (_, total, since) = cut_state(s);
        assert!(
            since < 2 * cadence.every(total),
            "row {what}: after change {k} and its tick the doc's changes since its cut ({since}) \
             stay under twice the cadence (T({total}) = {}), not its history",
            cadence.every(total)
        );
        assert_eq!(
            s.native_cut_due_for_tests().unwrap(),
            None,
            "row {what}: after change {k}'s tick (the host idle) nothing is due: the queue cut \
             the doc ({since} changes since its cut, {total} in all)"
        );
    }
    log
}

/// A native doc edited through a real session for 3,000 changes, with a host tick after each
/// (idle): each commit's check queues the doc when it is due, and the tick's queue cuts it, so
/// the doc ends with checkpoint generations past its first and a tail under its cadence; every
/// cut is reported in `TickReport::native_cuts` (idle, done, its tail the cadence's), with the
/// memory returned after it. The Yrs twin: the same changes and ticks, no native cut.
/// `MPC_BETA_PLANT=cut-due-check-skipped` (no check after a commit) and
/// `MPC_BETA_PLANT=tick-skips-queue` (the tick never runs the queue) each fail at the row's
/// first not-due assert.
#[test]
fn a_native_doc_is_cut_through_its_session_at_its_cadence() {
    const N: u64 = 3_000;
    let mut exercised = 0;
    for col in cols() {
        let f = fx("cutwire", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", col);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        #[cfg(feature = "native")]
        if col.native() {
            let (g0, _, _) = cut_state(&s);
            let log = drive_idle(&f, &s, a.conn, N, "3k");
            let (g, total, since) = cut_state(&s);
            println!(
                "CUT-WIRING n={N} changes={total} gen={} base={} records={} since={since} cuts={} deferred_ticks={} released={}",
                g.gen,
                g.base,
                g.count,
                log.cuts.len(),
                log.deferred_ticks,
                log.released
            );
            assert!(!log.cuts.is_empty(), "row: the queue cut the doc");
            assert_eq!(
                g.gen,
                g0.gen + log.cuts.len() as u64,
                "row: one generation per reported cut"
            );
            assert!(g.base > 0, "row: the store's checkpoint folds changes");
            let every = CutCadence::BETA.every(total);
            for c in &log.cuts {
                assert_eq!(c.key, k, "row: the cut names its doc");
                assert_eq!(
                    c.why,
                    NativeCutWhy::Cadence,
                    "row: an idle cut at its cadence"
                );
                assert_eq!(c.outcome, NativeCutOutcome::Done, "row: the cut was made");
                assert!(
                    c.tail >= CutCadence::BETA.floor() && c.tail <= 2 * every,
                    "row: its tail the cadence's: {}",
                    c.tail
                );
            }
            assert_eq!(
                log.released,
                log.cuts.len(),
                "row: memory returned after each cut"
            );
        }
        if !col.native() {
            let mut log = CutLog::default();
            for i in 0..N {
                one_change(&s, a.conn, i);
                f.advance(2_000);
                log.took(&f.mgr.tick().unwrap());
            }
            assert!(log.cuts.is_empty(), "row Yrs: no native cut");
            assert_eq!(log.released, 0, "row Yrs: nothing released");
        }
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}

/// Past 30,000 changes the cadence's byte rule governs (`CutCadence::due`): 31,000 changes through
/// a real session, a tick after each, end with the doc never left due after a tick, and its
/// changes since its last cut far below its history. Heavy: run by name, in release
/// (`cargo nextest run -p k2-mpc-base --features native --lib --release --run-ignored only
/// a_long_native_doc_is_cut_through_its_session --no-capture`).
#[cfg(feature = "native")]
#[test]
#[ignore = "heavy (31,000 session changes), in release; run by name: crates/base/src/session/native_beta_tests.rs"]
fn a_long_native_doc_is_cut_through_its_session() {
    const N: u64 = 31_000;
    let f = fx("cutwire-31k", config(true));
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    let log = drive_idle(&f, &s, a.conn, N, "31k");
    let (g, total, since) = cut_state(&s);
    println!(
        "CUT-WIRING n={N} changes={total} gen={} base={} records={} since={since} cut_bytes={} tail_bytes={} cuts={}",
        g.gen,
        g.base,
        g.count,
        g.cut_bytes,
        g.bytes - g.cut_bytes,
        log.cuts.len()
    );
    assert!(total > 30_000, "control: past the byte rule's threshold");
    assert!(
        since < 4 * CutCadence::BETA.every(total),
        "row: the tail ({since} changes) bounded by the cadence, not the history ({total})"
    );
}

/// A native doc the queue cut reopens from its checkpoint and a short tail: after 1,000 changes
/// through a session with ticks, a restart and an open read a generation whose base is past 0 and
/// whose changes since its cut are under the cadence's `T(n)` (the tail's length, not a timing).
/// `MPC_BETA_PLANT=tick-skips-queue` fails at the reopened tail's assert.
#[cfg(feature = "native")]
#[test]
fn a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail() {
    const N: u64 = 1_000;
    let mut f = fx("cutwire-reopen", config(true));
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    for i in 0..N {
        one_change(&s, a.conn, i);
        f.advance(2_000);
        f.mgr.tick().unwrap();
    }
    let before = text(&s, a.conn);
    s.leave(a.conn).unwrap();
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
    let r = s.join(agent("reader"), Stay::Held).unwrap();
    assert_eq!(text(&s, r.conn), before, "control: the reopened doc's text");
    let (g, total, since) = cut_state(&s);
    println!(
        "CUT-REOPEN changes={total} gen={} base={} records={} cut_records={} since={since}",
        g.gen, g.base, g.count, g.cut_count
    );
    assert!(total > N, "control: every change is in the doc: {total}");
    assert!(
        since < CutCadence::BETA.every(total),
        "row: it reopens from its checkpoint with a short tail: {since} changes since its cut \
         (T({total}) = {}), base {}",
        CutCadence::BETA.every(total),
        g.base
    );
    assert!(
        g.count - g.cut_count <= 2 * since + 2,
        "row: the generation's tail records ({}) are the changes since its cut ({since})",
        g.count - g.cut_count
    );
}

/// A forced cut runs while editing goes on: a change every 10 ms with a tick after each (never
/// idle: the idle window is 250 ms), so a doc due at its cadence waits (reported deferred), and is
/// cut when it reaches twice its cadence (`2·T(n)` = 200 changes), forced, with no idle tick.
/// The Yrs twin: no native cut.
/// (`MPC_BETA_PLANT=tick-skips-queue` and `cut-due-check-skipped` leave nothing queued, so this
/// row stops at its deferred control; the 3,000-change row catches each at a row assert.)
#[test]
fn a_forced_native_cut_runs_while_editing_goes_on() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("cutwire-forced", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", col);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        let mut log = CutLog::default();
        let mut first = None;
        for i in 0..260u64 {
            one_change(&s, a.conn, i);
            // the changes since the cut as the tick finds them (the import's change counts)
            let since = since_cut(&s);
            f.advance(10);
            let rep = f.mgr.tick().unwrap();
            log.took(&rep);
            if first.is_none() && !rep.native_cuts.is_empty() {
                first = Some((since, rep.native_cuts[0].clone()));
            }
        }
        if col.native() {
            assert!(
                log.deferred_ticks > 0,
                "control: the doc was due and waited (not idle)"
            );
            let (at, c) = first.expect("row: a forced cut ran with no idle tick");
            assert_eq!(c.why, NativeCutWhy::Forced, "row: forced: {c:?}");
            assert_eq!(c.outcome, NativeCutOutcome::Done, "row: made");
            assert_eq!(
                (at, c.tail),
                (200, 200),
                "row: at twice the cadence (2·T(n) = 200 changes since the cut), not before"
            );
        } else {
            assert!(log.cuts.is_empty(), "row Yrs: no native cut");
            assert_eq!(log.deferred_ticks, 0, "row Yrs: nothing deferred");
        }
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}

/// A clean unload cuts a native doc with changes since its last cut, counted against the duty:
/// ten changes (with the import's, under its cadence, so the queue left it), the session left and idle past
/// `idle_unload_ms`; the tick unloads it and reports the unload's cut; reopened, nothing is left
/// since the cut. The Yrs twin unloads with no native cut.
/// `MPC_BETA_PLANT=unload-skips-cut` fails at the unload's cut.
#[test]
fn a_clean_unload_cuts_a_native_doc() {
    let mut exercised = 0;
    for col in cols() {
        let f = fx("cutwire-unload", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", col);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        for i in 0..10 {
            one_change(&s, a.conn, i);
        }
        // the changes since the cut: the ten, and the import's (its cut is the doc's first records)
        let since = since_cut(&s);
        f.advance(2_000);
        let quiet = f.mgr.tick().unwrap();
        assert!(quiet.native_cuts.is_empty(), "control: nothing due yet");
        s.leave(a.conn).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms + 1);
        let rep = f.mgr.tick().unwrap();
        assert_eq!(rep.unloaded, 1, "control: the tick unloaded the doc");
        if col.native() {
            assert_eq!(
                rep.native_cuts.len(),
                1,
                "row: the unload cut the doc: {:?}",
                rep.native_cuts
            );
            let c = &rep.native_cuts[0];
            assert!(since >= 10, "control: ten changes since the cut: {since}");
            assert_eq!(
                (c.why, c.outcome, c.tail),
                (NativeCutWhy::Unload, NativeCutOutcome::Done, since),
                "row: a clean unload's cut of its changes since the last cut"
            );
            #[cfg(feature = "native")]
            {
                let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
                let (_, total, since) = cut_state(&s);
                assert_eq!(
                    since, 0,
                    "row: reopened, nothing since its cut ({total} in all)"
                );
            }
        } else {
            assert!(rep.native_cuts.is_empty(), "row Yrs: no native cut");
        }
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every column ran");
}

/// A host's close cuts a native doc with changes since its last cut, as a clean unload does,
/// counted against the duty: ten changes (with the import's, under its cadence, so the queue left
/// it), then `SessionManager::close` with the member still in; the next tick reports the close's
/// cut (its why the unload's: the doc left memory); reopened, nothing is left since the cut. The
/// same through `close_where`. The Yrs twin closes with no native cut.
/// `MPC_BETA_PLANT=close-skips-cut` fails at the close's cut.
#[test]
fn a_hosts_close_cuts_a_native_doc() {
    let mut exercised = 0;
    for col in cols() {
        for by_pick in [false, true] {
            let f = fx("cutwire-close", config(true));
            let k = key("a.md");
            let s = f.make(&k, b"start\n", col);
            let a = s.join(person("ann"), Stay::Held).unwrap();
            for i in 0..10 {
                one_change(&s, a.conn, i);
            }
            let since = since_cut(&s);
            drop(s);
            let closed = if by_pick {
                f.mgr
                    .close_where("switched off", |kk, _| *kk == k)
                    .unwrap()
                    .len()
            } else {
                usize::from(f.mgr.close(&k, "switched off").unwrap())
            };
            assert_eq!(closed, 1, "control: the host closed the doc");
            f.advance(2_000);
            let rep = f.mgr.tick().unwrap();
            if col.native() {
                assert!(since >= 10, "control: ten changes since the cut: {since}");
                assert_eq!(
                    rep.native_cuts.len(),
                    1,
                    "row (close_where: {by_pick}): the close cut the doc: {:?}",
                    rep.native_cuts
                );
                let c = &rep.native_cuts[0];
                assert_eq!(
                    (c.why, c.outcome, c.tail),
                    (NativeCutWhy::Unload, NativeCutOutcome::Done, since),
                    "row: a host close's cut of its changes since the last cut"
                );
                #[cfg(feature = "native")]
                {
                    let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
                    let (_, total, after) = cut_state(&s);
                    assert_eq!(
                        after, 0,
                        "row: reopened, nothing since its cut ({total} in all)"
                    );
                }
            } else {
                assert!(rep.native_cuts.is_empty(), "row Yrs: no native cut");
            }
            exercised += 1;
        }
    }
    assert_eq!(exercised, 2 * cols().len(), "control: every column ran");
}

/// Sizing, not of record: a native doc of 100,000 changes made through a session, cut by the
/// queue (a tick after each change), against the same doc made without ticks (never cut): each
/// opened five times by a fresh manager, printing its generation, the open's time and the
/// engine's heap figure. Run by name, in release (`cargo nextest run -p k2-mpc-base --features
/// native --lib --release --run-ignored only native_open_cut_against_uncut --no-capture`).
#[cfg(feature = "native")]
#[test]
#[ignore = "sizing, not of record (200,000 session changes), in release; run by name: crates/base/src/session/native_beta_tests.rs"]
fn native_open_cut_against_uncut() {
    const N: u64 = 100_000;
    const OPENS: usize = 5;
    for (arm, ticks) in [("cut", true), ("uncut", false)] {
        let mut f = fx(&format!("cutwire-open-{arm}"), config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", Col::Native);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        let made = std::time::Instant::now();
        for i in 0..N {
            edit(&s, a.conn, vec![ins(0, &format!("{i}\n"))]);
            if ticks {
                f.advance(2_000);
                f.mgr.tick().unwrap();
            }
        }
        let made = made.elapsed();
        let (g, total, since) = cut_state(&s);
        println!(
            "OPEN-ARM arm={arm} changes={total} gen={} base={} records={} since={since} build_s={:.1}",
            g.gen,
            g.base,
            g.count,
            made.as_secs_f64()
        );
        if ticks {
            assert!(g.base > 0, "control: the cut arm was cut");
        } else {
            assert_eq!(g.base, 0, "control: the uncut arm was never cut");
        }
        s.leave(a.conn).unwrap();
        drop(s);
        let mut ms = Vec::new();
        let mut heap = 0;
        for _ in 0..OPENS {
            let c = f.config.clone();
            f.restart(c);
            let t = std::time::Instant::now();
            let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            heap = s.native_heap_for_tests().unwrap().unwrap_or(0);
        }
        ms.sort_by(f64::total_cmp);
        println!(
            "OPEN-TIME arm={arm} changes={total} opens={OPENS} p50_ms={:.1} max_ms={:.1} engine_heap_bytes={heap}",
            ms[OPENS / 2],
            ms[OPENS - 1]
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The kit's own log rows of a native doc: an open reads its newest, a cut keeps them

/// The log rows this thread's loads decode, from now on (a reset, then the count).
#[cfg(feature = "native")]
fn log_rows_decoded() -> u64 {
    crate::store::LOG_ROWS_DECODED.with(std::cell::Cell::get)
}

#[cfg(feature = "native")]
fn reset_log_rows_decoded() {
    crate::store::LOG_ROWS_DECODED.with(|n| n.set(0));
}

/// A native doc's open reads only its newest log rows: 1,500 changes through a session with no
/// tick (never cut, so the store holds a log row for every change), a restart, and an open that
/// decodes at most `NATIVE_LOG_KEPT` (1,024) log rows, at the doc's version, its next change
/// one after it. The Yrs twin decodes its log since its snapshot, as before.
#[cfg(feature = "native")]
#[test]
fn a_native_open_decodes_only_its_newest_log_rows() {
    const N: u64 = 1_500;
    let mut f = fx("logtail-open", config(true));
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    for i in 0..N {
        one_change(&s, a.conn, i);
    }
    let version = s.read(a.conn).unwrap().version;
    let rows = f.store.load(f.id(&k)).unwrap().updates.len();
    assert!(rows as u64 > N, "control: a log row per change: {rows}");
    s.leave(a.conn).unwrap();
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    reset_log_rows_decoded();
    let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
    let decoded = log_rows_decoded();
    println!("LOG-TAIL-OPEN rows={rows} decoded={decoded} version={version}");
    assert!(
        decoded as usize <= crate::store::NATIVE_LOG_KEPT,
        "row: the open decoded {decoded} log rows of {rows}: at most its newest {}",
        crate::store::NATIVE_LOG_KEPT
    );
    let b = s.join(agent("bot"), Stay::Held).unwrap();
    assert_eq!(
        s.read(b.conn).unwrap().version,
        version,
        "row: it opens at the doc's version"
    );
    one_change(&s, b.conn, N);
}

/// A cut native doc's log keeps its newest rows and its next change follows them: 1,500 changes
/// through a session with a tick after each (the queue cuts it), then a restart, an open and one
/// more change. The store holds at most `NATIVE_LOG_KEPT` (1,024) log rows plus the changes
/// since the last cut, every change row stays, and the new change's version is one after the
/// doc's (no position reused, no change row overwritten).
/// `MPC_NATIVE_PLANT=trim-drops-newest` fails at the first change after the first cut (its
/// position reused).
#[cfg(feature = "native")]
#[test]
fn a_cut_native_docs_log_keeps_its_newest_rows_and_its_next_change_follows() {
    const N: u64 = 1_500;
    crate::store::under_native_plant(crate::store::NativePlant::TrimDropsNewest, || {
        let mut f = fx("logtail-cut", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", Col::Native);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        for i in 0..N {
            let v = s.read(a.conn).unwrap().version;
            edit(&s, a.conn, vec![ins(0, &format!("{i}\n"))]);
            assert_eq!(
                s.read(a.conn).unwrap().version,
                v + 1,
                "row: change {i} takes the position after the newest, across the cuts' trims"
            );
            f.advance(2_000);
            f.mgr.tick().unwrap();
        }
        let version = s.read(a.conn).unwrap().version;
        let (_, _, since) = cut_state(&s);
        let id = f.id(&k);
        let rows = f.store.load(id).unwrap().updates.len();
        let mut changes = 0;
        f.store
            .scan_changes(id, |_| {
                changes += 1;
                true
            })
            .unwrap();
        println!("LOG-TAIL-CUT changes={N} rows={rows} since={since} change_rows={changes}");
        assert!(
            rows > 0 && rows <= crate::store::NATIVE_LOG_KEPT + since as usize,
            "row: the log keeps its newest rows: {rows} (at most {} and the {since} since the \
             cut)",
            crate::store::NATIVE_LOG_KEPT
        );
        assert!(changes as u64 > N, "row: every change row stays: {changes}");
        s.leave(a.conn).unwrap();
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let b = s.join(agent("bot"), Stay::Held).unwrap();
        assert_eq!(
            s.read(b.conn).unwrap().version,
            version,
            "row: it reopens at the doc's version"
        );
        one_change(&s, b.conn, N);
        let mut after = 0;
        f.store
            .scan_changes(id, |_| {
                after += 1;
                true
            })
            .unwrap();
        assert_eq!(after, changes + 1, "row: the next change adds a change row");
    });
}

/// The kit's open of a cut native doc against Yrs's (the open-parity rule): the same doc (one
/// line inserted at the start per change, through a session, a tick after each) on each engine,
/// then `OPENS` opens each by a fresh manager on the same store, timed around
/// `SessionManager::open`, with the kit's `load` and `load.store_read` timers. The rule:
/// r95 = (Yrs open p95) / (native open p95) at least 0.90. Of record: run by name, in release, on
/// one node (`K2MB_PARITY_N` changes, default 100,000; `K2MB_PARITY_OPENS`, default 25).
#[cfg(feature = "native")]
#[test]
#[ignore = "of record, timed: in release on one node; run by name: crates/base/src/session/native_beta_tests.rs"]
fn native_open_parity_against_yrs() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let n = env("K2MB_PARITY_N", 100_000);
    let opens = env("K2MB_PARITY_OPENS", 25) as usize;
    assert!(opens >= 20, "control: at least 20 opens per arm");
    crate::timers::set_enabled(true);
    let mut p95 = Vec::new();
    for col in [Col::Yrs, Col::Native] {
        let mut f = fx("parity", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", col);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        let made = std::time::Instant::now();
        for i in 0..n {
            edit(&s, a.conn, vec![ins(0, &format!("{i}\n"))]);
            f.advance(2_000);
            f.mgr.tick().unwrap();
        }
        let made = made.elapsed().as_secs_f64();
        if col.native() {
            let (g, total, since) = cut_state(&s);
            println!(
                "PARITY-DOC arm={col:?} changes={total} gen={} base={} records={} since={since}",
                g.gen, g.base, g.count
            );
            assert!(g.base > 0, "control: the native doc was cut");
        }
        let rows = f.store.load(f.id(&k)).unwrap().updates.len();
        s.leave(a.conn).unwrap();
        drop(s);
        let mut ms = Vec::with_capacity(opens);
        let (mut load_ns, mut read_ns) = (0u64, 0u64);
        let mut decoded = 0;
        for _ in 0..opens {
            let c = f.config.clone();
            f.restart(c);
            let (l0, r0) = (
                crate::timers::read(crate::timers::Path::Load).1,
                crate::timers::read(crate::timers::Path::LoadStoreRead).1,
            );
            reset_log_rows_decoded();
            let t = std::time::Instant::now();
            let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            decoded = log_rows_decoded();
            load_ns += crate::timers::read(crate::timers::Path::Load).1 - l0;
            read_ns += crate::timers::read(crate::timers::Path::LoadStoreRead).1 - r0;
            drop(s);
        }
        ms.sort_by(f64::total_cmp);
        let at = |q: f64| ms[((q * opens as f64).ceil() as usize).clamp(1, opens) - 1];
        let o = opens as f64;
        println!(
            "PARITY-OPEN arm={col:?} changes={n} opens={opens} p50_ms={:.1} p95_ms={:.1} max_ms={:.1} load_mean_ms={:.1} store_read_mean_ms={:.1} log_rows={rows} log_rows_decoded={decoded} build_s={made:.1}",
            at(0.50),
            at(0.95),
            ms[opens - 1],
            load_ns as f64 / o / 1e6,
            read_ns as f64 / o / 1e6
        );
        p95.push(at(0.95));
    }
    let r95 = p95[0] / p95[1];
    println!(
        "PARITY r95={r95:.3} yrs_p95_ms={:.1} native_p95_ms={:.1} (rule: r95 >= 0.90)",
        p95[0], p95[1]
    );
    assert!(
        r95 >= 0.90,
        "row: the native open's p95 ({:.1} ms) within the parity rule of Yrs's ({:.1} ms): \
         r95 = {r95:.3} < 0.90",
        p95[1],
        p95[0]
    );
}

/// Sizing, not of record: where a native open's time goes, against Yrs's, on the docs of
/// [`native_open_parity_against_yrs`] (the same shape and size, `K2MB_PARITY_N` and
/// `K2MB_PARITY_OPENS`). Per open: the kit's store read alone (`DocStore::load_tail` for a native
/// doc, `DocStore::load` for Yrs), the engine doc built alone from the store
/// (`Doc::from_native_store`, `Doc::from_store`), and the whole open through a fresh manager;
/// what the open spends besides the two is the kit's own work around them (the session's
/// build: its texts, indexes, writers and rosters). The native engine's own
/// load phases are the engine's to measure (the published engine has no phase timers). Run by
/// name, in release.
#[cfg(feature = "native")]
#[test]
#[ignore = "sizing, not of record, timed: in release on one node; run by name: crates/base/src/session/native_beta_tests.rs"]
fn native_open_phases() {
    let env = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let n = env("K2MB_PARITY_N", 100_000);
    let opens = env("K2MB_PARITY_OPENS", 25) as usize;
    assert!(opens >= 20, "control: at least 20 opens per arm");
    for col in [Col::Yrs, Col::Native] {
        let mut f = fx("phases", config(true));
        let k = key("a.md");
        let s = f.make(&k, b"start\n", col);
        let a = s.join(person("ann"), Stay::Held).unwrap();
        for i in 0..n {
            edit(&s, a.conn, vec![ins(0, &format!("{i}\n"))]);
            f.advance(2_000);
            f.mgr.tick().unwrap();
        }
        s.leave(a.conn).unwrap();
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let id = f.id(&k);
        let schema = MD.schema();
        let keys = Keys::default();
        let (mut read, mut build, mut open) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..opens {
            let t = std::time::Instant::now();
            let loaded = if col.native() {
                f.store.load_tail(id, crate::store::NATIVE_LOG_KEPT)
            } else {
                f.store.load(id)
            }
            .unwrap();
            read.push(t.elapsed().as_secs_f64() * 1e3);
            let t = std::time::Instant::now();
            let doc = if col.native() {
                let nid = crate::NativeDocId::new(f.store.native_salt().unwrap(), id);
                let k = keys.keys(&k, &nid).unwrap();
                crate::doc::Doc::from_native_store(schema, k.into(), f.store.clone(), id)
            } else {
                crate::doc::Doc::from_store(schema, &loaded)
            }
            .unwrap();
            build.push(t.elapsed().as_secs_f64() * 1e3);
            drop(doc);
            let c = f.config.clone();
            f.restart(c);
            let t = std::time::Instant::now();
            let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
            open.push(t.elapsed().as_secs_f64() * 1e3);
            drop(s);
        }
        let p = |v: &mut Vec<f64>, q: f64| {
            v.sort_by(f64::total_cmp);
            v[((q * v.len() as f64).ceil() as usize).clamp(1, v.len()) - 1]
        };
        let (r50, b50, o50) = (p(&mut read, 0.5), p(&mut build, 0.5), p(&mut open, 0.5));
        println!(
            "OPEN-PHASES arm={col:?} changes={n} opens={opens} store_read_p50_ms={r50:.2} p95={:.2} engine_doc_p50_ms={b50:.2} p95={:.2} open_p50_ms={o50:.2} p95={:.2} kit_rest_p50_ms={:.2}",
            p(&mut read, 0.95),
            p(&mut build, 0.95),
            p(&mut open, 0.95),
            o50 - r50 - b50
        );
    }
}

// ---------------------------------------------------------------------------------------------
// The engine's single-replica mode: S, cuts, and two rows not written

/// S follows the head after each commit (its record stored in the commit's transaction: the
/// store's last record after each change is an S record), and a clean unload cuts the doc, which
/// reopens with nothing to lift. The queue's cuts at idle are the cadence rows'.
#[cfg(feature = "native")]
#[test]
fn native_s_follows_the_head_and_the_doc_is_cut() {
    use kessel_crdt::codec::Door as _;
    let kind = |b: &[u8]| {
        kessel_crdt::codec::Codec::decode_records(
            kessel_crdt::codec::Untrusted(b),
            &kessel_crdt::DEFAULT_LIMITS,
        )
        .expect("a stored record decodes")
        .as_slice()[0]
            .kind()
    };
    let mut f = fx("s-follows", config(true));
    let k = key("s.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    let id = f
        .store
        .find(&k)
        .unwrap()
        .expect("control: the doc is stored");
    for i in 0..5 {
        one_change(&s, a.conn, i);
        let (g, _, _) = cut_state(&s);
        let last = f
            .store
            .native_record(id, g.gen, g.count - 1)
            .unwrap()
            .unwrap();
        assert_eq!(
            kind(&last),
            kessel_crdt::codec::format::RecordKind::Stable,
            "row: change {i}'s S record is stored with it"
        );
    }
    let before = text(&s, a.conn);
    s.leave(a.conn).unwrap();
    let _ = s.unload_cut();
    let (_, _, since) = cut_state(&s);
    assert_eq!(since, 0, "row: the clean unload cut the doc");
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let lifted = crate::engine::adapter_plant::lifts();
    let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
    let r = s.join(agent("reader"), Stay::Held).unwrap();
    assert_eq!(text(&s, r.conn), before, "control: the reopened doc's text");
    assert_eq!(
        crate::engine::adapter_plant::lifts() - lifted,
        0,
        "row: the reopen has nothing to lift"
    );
}

/// A Beta doc whose checkpoint would pass the record limit: the cut is refused typed, the doc
/// keeps working from its log, and the host is told (the history limit).
#[cfg(feature = "native")]
#[test]
#[ignore = "not written: its body is a placeholder that fails; run by name: crates/base/src/session/native_beta_tests.rs"]
fn a_checkpoint_over_the_record_limit_is_refused_typed() {
    panic!("not written: the record-limit row of a Beta doc's cut");
}

/// A native doc's history is bounded by the cut: a long history reloads in time bounded by
/// the changes since the last cut, not the doc's whole history.
#[cfg(feature = "native")]
#[test]
#[ignore = "not written: its body is a placeholder that fails; run by name: crates/base/src/session/native_beta_tests.rs"]
fn a_native_docs_history_is_bounded_by_its_cut() {
    panic!("not written: the history-bound row of a native doc's cut");
}

// ---------------------------------------------------------------------------------------------
// The host's own release of freed memory (`Config::release`): after each cut the queue makes,
// and after a clean unload's cut once the doc is dropped, in place of the kit's own.
// Plants (`MPC_BETA_PLANT`): `host-release-skipped` (the kit's own runs instead of the host's)
// fails the two host rows at their call-count asserts; `unload-release-skipped` (an unload's cut
// releases nothing, a host's close's too) fails the unload and close host rows and the default
// row at their unload asserts.

thread_local! {
    /// The host releases this thread ran (the test's own: the tick runs on its thread).
    static HOST_RELEASES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The tests' host release: counts its calls and says it returned pages.
fn counting_release() -> MemoryRelease {
    HOST_RELEASES.with(|c| c.set(c.get() + 1));
    MemoryRelease::ByHost {
        returned: Some(true),
    }
}

#[cfg(feature = "native")]
fn host_releases() -> u64 {
    HOST_RELEASES.with(|c| c.get())
}

/// What the counting release reports.
#[cfg(feature = "native")]
const BY_HOST: MemoryRelease = MemoryRelease::ByHost {
    returned: Some(true),
};

fn with_release(c: Config) -> Config {
    Config {
        release: Some(HostRelease::new(counting_release)),
        ..c
    }
}

/// The kit's own release on this platform: glibc's trim on Linux, nothing elsewhere.
#[cfg(feature = "native")]
fn kits_own(r: Option<MemoryRelease>) -> bool {
    if cfg!(all(target_os = "linux", target_env = "gnu")) {
        matches!(r, Some(MemoryRelease::Trimmed { .. }))
    } else {
        r == Some(MemoryRelease::NotOnThisPlatform)
    }
}

/// A native doc edited and ticked (idle) until the queue has made cuts: every tick's host
/// release calls equal its cuts made, each cut and the tick report the host's release, and a
/// tick with no cut releases nothing.
#[cfg(feature = "native")]
#[test]
fn a_host_release_runs_once_per_queued_cut() {
    let f = fx("release-queued", with_release(config(true)));
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    let before = host_releases();
    let (mut cuts, mut quiet) = (0u64, 0u64);
    for i in 0..600 {
        one_change(&s, a.conn, i);
        f.advance(2_000);
        let n0 = host_releases();
        let rep = f.mgr.tick().unwrap();
        assert!(rep.errors.is_empty(), "control: tick {i}: {:?}", rep.errors);
        let done: Vec<&NativeCut> = rep
            .native_cuts
            .iter()
            .filter(|c| c.outcome == NativeCutOutcome::Done)
            .collect();
        let calls = host_releases() - n0;
        assert_eq!(
            calls,
            done.len() as u64,
            "row: the host's release ran once per cut made (tick {i}: {} cuts, {calls} calls)",
            done.len()
        );
        for c in &done {
            assert_eq!(
                c.released,
                Some(BY_HOST),
                "row: the cut reports the host's release"
            );
        }
        if done.is_empty() {
            assert_eq!(rep.memory_released, None, "row: no cut, no release");
            quiet += 1;
        } else {
            assert_eq!(
                rep.memory_released,
                Some(BY_HOST),
                "row: the tick reports the host's release"
            );
        }
        cuts += done.len() as u64;
    }
    assert!(cuts >= 3, "control: the queue made cuts: {cuts}");
    assert!(quiet > 0, "control: ticks with no cut");
    assert_eq!(
        host_releases() - before,
        cuts,
        "row: once per cut over the run"
    );
    println!(
        "HOST-RELEASE queued cuts={cuts} calls={}",
        host_releases() - before
    );
}

/// Ten changes, the doc left and idle past `idle_unload_ms`: the tick unloads it, its cut is
/// made, and the host's release runs once after it, reported on the unload's cut.
#[cfg(feature = "native")]
#[test]
fn a_host_release_runs_after_an_unloads_cut() {
    let f = fx("release-unload", with_release(config(true)));
    let c = unload_cut_of(&f, true);
    assert_eq!(
        c.released,
        Some(BY_HOST),
        "row: the host's release is reported after the unload's cut"
    );
}

/// Ten changes, then the host closes the doc (`close`): its cut is made as on a clean unload,
/// and the host's release runs once right after the close, reported on that cut at the next
/// tick.
#[cfg(feature = "native")]
#[test]
fn a_host_release_runs_after_a_hosts_close_cut() {
    let f = fx("release-close", with_release(config(true)));
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    for i in 0..10 {
        one_change(&s, a.conn, i);
    }
    drop(s);
    let n0 = host_releases();
    assert!(
        f.mgr.close(&k, "test").unwrap(),
        "control: the doc was loaded"
    );
    assert_eq!(
        host_releases() - n0,
        1,
        "row: the host's release ran once after the unload's cut (a host's close)"
    );
    f.advance(2_000);
    let rep = f.mgr.tick().unwrap();
    assert_eq!(rep.native_cuts.len(), 1, "control: the close cut the doc");
    let c = &rep.native_cuts[0];
    assert_eq!(
        (c.why, c.outcome),
        (NativeCutWhy::Unload, NativeCutOutcome::Done),
        "control: a close's cut, made"
    );
    assert_eq!(
        c.released,
        Some(BY_HOST),
        "row: the close's cut reports the host's release"
    );
}

/// Without a host release the kit's own runs after both cuts, and the host's never does.
#[cfg(feature = "native")]
#[test]
fn the_kits_own_release_runs_after_both_cuts_by_default() {
    let before = host_releases();
    let f = fx("release-default", config(true));
    assert_eq!(f.config.release, None, "control: no host release");
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    let log = drive_idle(&f, &s, a.conn, 600, "default release");
    assert!(!log.cuts.is_empty(), "control: the queue made cuts");
    for c in &log.cuts {
        assert!(
            kits_own(c.released),
            "row: a queued cut reports the kit's own release: {:?}",
            c.released
        );
    }
    drop(s);
    let f = fx("release-default-unload", config(true));
    let c = unload_cut_of(&f, false);
    assert!(
        kits_own(c.released),
        "row: the kit's own release ran after the unload's cut: {:?}",
        c.released
    );
    assert_eq!(host_releases(), before, "row: no host release ran");
}

/// The doc unloaded with its cut made (ten changes, left, idle past `idle_unload_ms`), and that
/// cut; with `host` the host's release calls asserted to be exactly one in the unload's tick.
#[cfg(feature = "native")]
fn unload_cut_of(f: &Fx, host: bool) -> NativeCut {
    let k = key("a.md");
    let s = f.make(&k, b"start\n", Col::Native);
    let a = s.join(person("ann"), Stay::Held).unwrap();
    for i in 0..10 {
        one_change(&s, a.conn, i);
    }
    f.advance(2_000);
    let quiet = f.mgr.tick().unwrap();
    assert!(quiet.native_cuts.is_empty(), "control: nothing due yet");
    s.leave(a.conn).unwrap();
    drop(s);
    f.advance(f.config.idle_unload_ms + 1);
    let n0 = host_releases();
    let rep = f.mgr.tick().unwrap();
    assert_eq!(rep.unloaded, 1, "control: the tick unloaded the doc");
    assert_eq!(rep.native_cuts.len(), 1, "control: the unload cut the doc");
    let c = rep.native_cuts[0].clone();
    assert_eq!(
        (c.why, c.outcome),
        (NativeCutWhy::Unload, NativeCutOutcome::Done),
        "control: a clean unload's cut, made"
    );
    if host {
        assert_eq!(
            host_releases() - n0,
            1,
            "row: the host's release ran once after the unload's cut"
        );
    }
    c
}

/// An outside save a store refuses.
mod unrecorded_saves;

/// The id a connection goes by, on a writer several connections have had.
mod connection_ids;

/// `capabilities` lists whether a host release is set.
#[test]
fn capabilities_list_the_host_release() {
    assert!(
        Config::default().limits().contains(&("host_release", 0)),
        "row: host_release 0 by default"
    );
    assert!(
        with_release(Config::default())
            .limits()
            .contains(&("host_release", 1)),
        "row: host_release 1 with a host release set"
    );
    assert_eq!(
        HostRelease::new(counting_release),
        HostRelease::new(counting_release),
        "row: the same function, equal"
    );
}

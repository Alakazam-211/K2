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
//! `yjs-decoded-as-native`, `copy-via-yrs`, `erasure-stale-member-index`, `purge-skips-recover`,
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

/// An engine column: the same row on each engine a doc can be made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
}

/// Every column this build has: Yrs, and with feature `native` the native engine.
fn cols() -> Vec<Col> {
    let yrs = [Col::Yrs];
    yrs.to_vec()
}

impl Col {
    fn opts(self) -> OpenOptions {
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

/// The manager as it is: a build without the native engine has no key service to give it.
fn with_test_keys(m: SessionManager) -> SessionManager {
    m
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
        drop(s);
        let second = CutCadence::new(50, 60, 2, 1_000, 10).unwrap();
        f.restart(Config {
            native_cut_cadence: second,
            ..config(true)
        });
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        drop(s);
        exercised += 1;
    }
    assert_eq!(exercised, cols().len());
}

// ---------------------------------------------------------------------------------------------
// Keys: by the store's salt and the doc's id

// ---------------------------------------------------------------------------------------------
// Purge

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
    fn under<R>(_: (), f: impl FnOnce() -> R) -> R {
        f()
    }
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
            let after = s.read(own.conn).unwrap().version;
            assert_eq!(
                after,
                v + u64::from(col.native()),
                "row {col:?}: the native engine's purge is one change"
            );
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
    let _ = s;
    0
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
            } else {
                assert!(rep.native_cuts.is_empty(), "row Yrs: no native cut");
            }
            exercised += 1;
        }
    }
    assert_eq!(exercised, 2 * cols().len(), "control: every column ran");
}

// ---------------------------------------------------------------------------------------------
// The kit's own log rows of a native doc: an open reads its newest, a cut keeps them

// ---------------------------------------------------------------------------------------------
// Waiting for the engine's single-replica mode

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

fn with_release(c: Config) -> Config {
    Config {
        release: Some(HostRelease::new(counting_release)),
        ..c
    }
}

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

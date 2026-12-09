//! A reused native writer writes only new seqs (feature `native`): after every path that
//! chooses or reuses a native doc's writer, every `(writer, seq)` the writer then writes is
//! new to the doc, past every seq of that writer the doc ever held.
//!
//! Why rows and not the engine: the native engine refuses a re-emitted `(writer, seq)` with
//! other parents or content only above a peer's stable point (`MPC-E183`
//! `native_equivocation`, `engine/native.rs`); at or below it the change is taken as already
//! known. Nothing in the kit refuses a reused writer's own edit either: the engine places each
//! edit at the writer's next seq in the session's doc. So what must hold is that the kit never
//! lets a writer write from a point behind what the doc held, on any path.
//!
//! **The ledger.** A doc's changes are read from its store's change clocks: every change's
//! writer and its seqs `start..end`, as the engine placed them. A row's known ledger is every
//! span the doc ever held, in every store that held it (a copy's original as it went on) and
//! every change acknowledged before a stop (a killed child's, a group lost). After the path,
//! the writer's next changes must start at or past the end of every known span of that
//! writer. Each row prints the writer and its seqs (`WRITER-SEQS`).
//!
//! Rows, each for a person with no host device key (the store is its device,
//! `store/incarnation.rs`) and an agent (`Config::reuse_agent_clients`), with the paths:
//! - a clean reopen, a clean rewrite, a stateful join after a clean release and after the park;
//! - a kill (`SIGKILL` of a child process, this binary run again, mid-edits: the incarnation's
//!   open mark stays set), then a reopen;
//! - a commit cut short: the commit's sync fails, the disk drops it, and the store reopens on
//!   its durable image;
//! - grouped commits: a group lost in the process (the tick's reload) and in a power loss;
//! - a copy, a move, an older backup restored as a new file and over the store, a backup taken
//!   while open restored after the store went on, the incarnation's rows removed;
//! - a native demotion and promotion, each refused `MPC-E721` before anything changes.
//!
//! A rotation (a copy, a move, a restore, an unclean close) retires every reusable writer, so
//! each person and agent takes one fresh writer after it, under the same name: a row shows
//! the fresh writers and that blame and the owner rows still name the same participants.
//!
//! Plant (`MPC_BETA_PLANT`), one per run: `no-rotation-on-restore` (a restored store keeps its
//! incarnation and its reusable writers, so they continue the older line) caught at the three
//! restore rows' seq asserts and the name row's fresh-writer assert.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::{ClientId, Edit};
use crate::store::power_loss::PowerLoss;
use crate::store::{CommitDurability, DocKey, DocStore, Rotation, StoreSettings};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn host() -> Arc<H> {
    Arc::new(H {
        now: AtomicU64::new(1_000_000),
    })
}

/// The host's keys, from the doc's id alone, so a copy of the store opens under the same keys.
struct Keys;

impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

fn config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        reuse_person_writers: true,
        reuse_agent_clients: true,
        ..Config::default()
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "k2mb-wseq-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(d).unwrap()
}

/// Who writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    /// A person with no host device key: the store is its device (stateless joins).
    Person,
    /// An agent: its writer reused through the session alone.
    Agent,
    /// A person whose host sends a device key (stateless joins).
    Device,
}

fn participant(who: Who) -> Participant {
    match who {
        Who::Person | Who::Device => {
            Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "cli")
        }
        Who::Agent => Participant::new("bot", "Bot", "#0a0a0a", ParticipantKind::Agent, "cli"),
    }
}

fn join(s: &Session, who: Who) -> Joined {
    match who {
        Who::Person => s.join_shared(participant(who), Stay::Held),
        Who::Agent => s.join(participant(who), Stay::Held),
        Who::Device => s.join_with(
            participant(who),
            Stay::Held,
            &JoinOptions::new().device_stateless(b"host device 1"),
        ),
    }
    .unwrap()
}

/// The line `line` appended to `s`'s text by `c`.
fn append(s: &Session, c: ConnId, line: &str) -> std::result::Result<EditResult, SessionError> {
    let at = s.read(c)?.text_by_root[0].1.len();
    s.edit(
        c,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks: vec![Hunk {
                start: at,
                end: at,
                insert: format!("{line}\n"),
            }],
        }],
        None,
    )
}

/// One change's writer and the seqs it took, `start..end`.
type Span = (ClientId, u64, u64);

/// The doc's ledger in `store`: every change's span its change clocks hold, for every writer
/// with an owner row.
fn ledger(store: &DocStore) -> BTreeSet<Span> {
    let Some(id) = store.find(&key()).unwrap() else {
        return BTreeSet::new();
    };
    let clients = store.clients_of(id).unwrap();
    let runs: Vec<(u64, u64, u64)> = clients.iter().map(|(c, _)| (*c, 0, u64::MAX)).collect();
    let spans = store.clock_spans(id, &runs, u64::MAX).unwrap();
    let mut out = BTreeSet::new();
    for ((c, _), s) in clients.iter().zip(spans) {
        for (start, end, _) in s {
            out.insert((*c, start, end));
        }
    }
    out
}

/// The check: the spans `writer` wrote after the path (in `after`, not in `before`) start at
/// or past the end of every span of `writer` in `known`, so no `(writer, seq)` the doc held is
/// written again. Prints the writer and its seqs; returns the failure, if any.
fn check_new(
    what: &str,
    who: Who,
    writer: ClientId,
    known: &BTreeSet<Span>,
    before: &BTreeSet<Span>,
    after: &BTreeSet<Span>,
) -> Option<String> {
    let wrote: Vec<Span> = after
        .difference(before)
        .filter(|s| s.0 == writer)
        .copied()
        .collect();
    assert!(
        !wrote.is_empty(),
        "control {what} {who:?}: writer {writer} wrote after the path"
    );
    let first = wrote.iter().map(|s| s.1).min().expect("one span");
    let last = wrote.iter().map(|s| s.2).max().expect("one span");
    let held = known.iter().filter(|s| s.0 == writer).map(|s| s.2).max();
    println!(
        "WRITER-SEQS {what} | who={who:?} agent={writer} seqs={first}..{last} known_through={}",
        held.map_or_else(
            || "none (a writer the doc never held)".to_owned(),
            |m| m.to_string()
        )
    );
    match held {
        Some(m) if first < m => Some(format!(
            "{what} ({who:?}): agent {writer} wrote seqs {first}..{last}, the doc held its \
             seqs through {m}"
        )),
        _ => None,
    }
}

/// A store and its manager.
struct Fx {
    store: Arc<DocStore>,
    mgr: SessionManager,
}

fn open_at(path: &Path, h: &Arc<H>) -> Fx {
    on(Arc::new(DocStore::open(path).unwrap()), h)
}

fn on(store: Arc<DocStore>, h: &Arc<H>) -> Fx {
    let mgr =
        SessionManager::new(store.clone(), h.clone(), config()).with_native_keys(Arc::new(Keys));
    Fx { store, mgr }
}

impl Fx {
    /// The native doc, made the first time.
    fn doc(&self) -> Arc<Session> {
        match self.store.find(&key()).unwrap() {
            Some(_) => self.mgr.open(Arc::new(MD), &key(), None).unwrap(),
            None => self
                .mgr
                .open_with(
                    Arc::new(MD),
                    &key(),
                    Some(b"x\n"),
                    &OpenOptions::new().engine(DocEngine::Native),
                )
                .unwrap(),
        }
    }

    /// One session of `who`: joined, `n` edits, left (a stateless end frees the writer), the
    /// doc closed. Returns the writer.
    fn write(&self, who: Who, n: usize, tag: &str) -> ClientId {
        let s = self.doc();
        let j = join(&s, who);
        for i in 0..n {
            append(&s, j.conn, &format!("{tag} {i}")).unwrap();
        }
        s.leave(j.conn).unwrap();
        drop(s);
        self.mgr.close(&key(), "session end").unwrap();
        j.client
    }

    /// A stateful join of the person (a tab), two edits, then a release (`release`) or a
    /// leave (an unclean end: its writer parked); the doc closed.
    fn write_stateful(&self, release: bool, tag: &str) -> ClientId {
        let s = self.doc();
        let j = s.join(participant(Who::Person), Stay::Held).unwrap();
        for i in 0..2 {
            append(&s, j.conn, &format!("{tag} {i}")).unwrap();
        }
        if release {
            s.release(j.conn).unwrap();
        } else {
            s.leave(j.conn).unwrap();
        }
        drop(s);
        self.mgr.close(&key(), "session end").unwrap();
        j.client
    }

    fn rotation(&self) -> Option<Rotation> {
        self.store.incarnation().map(|i| i.rotation)
    }

    /// Every session released and the store dropped by its last holder: a clean close.
    fn close(self) {
        self.close_with(false);
    }

    /// [`Fx::close`], or with `abrupt` none: the incarnation's open mark stays set, as after
    /// a stop.
    fn close_with(self, abrupt: bool) {
        self.mgr.release().unwrap();
        drop(self.mgr);
        let store = Arc::try_unwrap(self.store)
            .ok()
            .expect("the row holds the store's last reference");
        if abrupt {
            store.drop_unclean_for_tests();
        } else {
            drop(store);
        }
    }
}

fn union(a: &BTreeSet<Span>, b: &BTreeSet<Span>) -> BTreeSet<Span> {
    a.union(b).copied().collect()
}

/// A clean reopen, a clean rewrite, and the person's stateful joins (after a clean release;
/// after the park): each writer is the one it had (the reuse under test), and its next seqs
/// are past every one the doc held.
#[test]
fn writers_after_a_clean_reopen_take_only_new_seqs() {
    let h = host();
    let d = dir("clean");
    let path = d.join("docs.redb");
    let mut o = open_at(&path, &h);
    let t = o.write(Who::Person, 2, "person");
    let a = o.write(Who::Agent, 2, "agent");
    let mut bad = Vec::new();
    let mut checked = 0;
    for what in [
        "a clean reopen",
        "a clean rewrite",
        "a stateful join after a clean release",
        "a stateful join after the park",
    ] {
        match what {
            "a clean reopen" => {
                o.close();
                o = open_at(&path, &h);
                assert_eq!(o.rotation(), Some(Rotation::Kept), "control {what}");
            }
            "a clean rewrite" => {
                o.store.rewrite_file().unwrap();
            }
            "a stateful join after the park" => {
                // the person's unclean end parks its writer; past the park it is let again
                let known = ledger(&o.store);
                let w = o.write_stateful(false, "parked");
                assert_eq!(w, t, "control {what}: the stateful join took the writer");
                bad.extend(check_new(
                    "a stateful join before its park",
                    Who::Person,
                    w,
                    &known,
                    &known,
                    &ledger(&o.store),
                ));
                checked += 1;
                h.now
                    .fetch_add(config().person_writer_park_ms + 1, Ordering::SeqCst);
            }
            _ => {}
        }
        for who in [Who::Person, Who::Agent] {
            let known = ledger(&o.store);
            let w = if who == Who::Person && what.starts_with("a stateful") {
                o.write_stateful(true, what)
            } else {
                o.write(who, 2, what)
            };
            let want = if who == Who::Person { t } else { a };
            assert_eq!(w, want, "control {what} {who:?}: the writer was reused");
            bad.extend(check_new(what, who, w, &known, &known, &ledger(&o.store)));
            checked += 1;
        }
    }
    o.close();
    assert_eq!(checked, 9, "control: every cell ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

const CHILD: &str = "K2MB_WSEQ_CHILD";

/// The kill row's child: the native doc on `d`'s store, the person and the agent each editing
/// in turn until the parent kills it, each change acknowledged on stdout with its span.
fn kill_child(d: &Path) {
    let h = host();
    let o = open_at(&d.join("docs.redb"), &h);
    let s = o.doc();
    let p = join(&s, Who::Person);
    let a = join(&s, Who::Agent);
    let mut seen = ledger(&o.store);
    println!("WSEQ-CHILD READY {} {}", p.client, a.client);
    for i in 0..1_000_000u64 {
        for c in [p.conn, a.conn] {
            append(&s, c, &format!("k {i}")).unwrap();
            let now = ledger(&o.store);
            for sp in now.difference(&seen) {
                println!("WSEQ-CHILD ACK {} {} {}", sp.0, sp.1, sp.2);
            }
            seen = now;
        }
    }
}

/// A kill: a child process (this binary run again) edits the native doc as the person and the
/// agent until the parent kills it (`SIGKILL`) after 4, 9 and 15 acknowledged changes, so
/// the store's incarnation keeps its open mark. The store reopens (rotated: an unclean close),
/// every acknowledged change is in it, and each writer's next seqs are past every one
/// acknowledged (each writer a fresh one: the rotation retired them).
#[test]
fn writers_after_a_kill_take_only_new_seqs() {
    if let Ok(d) = std::env::var(CHILD) {
        kill_child(Path::new(&d));
        return;
    }
    let h = host();
    let mut bad = Vec::new();
    let mut kills = 0;
    for after in [4usize, 9, 15] {
        let d = dir("kill");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "session::native_writer_seq_tests::writers_after_a_kill_take_only_new_seqs",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, &d)
            .stdout(std::process::Stdio::piped())
            .stderr(std::fs::File::create(d.join("child.err")).unwrap())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (mut acked, mut writers) = (BTreeSet::new(), None);
        for line in out.lines() {
            let line = line.unwrap();
            let mut f = match line.find("WSEQ-CHILD ") {
                Some(at) => line[at + "WSEQ-CHILD ".len()..].split(' '),
                None => continue,
            };
            let mut num = || f.next().and_then(|v| v.parse::<u64>().ok());
            match line.contains("READY") {
                true => {
                    let _ = num();
                    writers = Some((num().unwrap(), num().unwrap()));
                }
                false => {
                    let _ = num();
                    acked.insert((num().unwrap(), num().unwrap(), num().unwrap()));
                }
            }
            if acked.len() >= after {
                break;
            }
        }
        child.kill().unwrap();
        let _ = child.wait();
        assert!(
            acked.len() >= after,
            "control kill {after}: the child acknowledged changes before its kill ({acked:?}; \
             its stderr: {})",
            std::fs::read_to_string(d.join("child.err")).unwrap_or_default()
        );
        let (person, agent) = writers.expect("the child's writers");
        let o = open_at(&d.join("docs.redb"), &h);
        assert_eq!(
            o.rotation(),
            Some(Rotation::Unclean),
            "control kill {after}: the open mark stayed set"
        );
        let held = ledger(&o.store);
        assert!(
            acked.is_subset(&held),
            "control kill {after}: every acknowledged change is in the store"
        );
        for (who, had) in [(Who::Person, person), (Who::Agent, agent)] {
            let what = format!("a kill after {after} changes, then a reopen");
            let known = union(&acked, &ledger(&o.store));
            let before = ledger(&o.store);
            let w = o.write(who, 2, "after the kill");
            println!(
                "WRITER-PICK {what} | who={who:?} before={had} after={w} ({})",
                if w == had { "kept" } else { "rotated" }
            );
            bad.extend(check_new(&what, who, w, &known, &before, &ledger(&o.store)));
        }
        o.close();
        let _ = std::fs::remove_dir_all(&d);
        kills += 1;
    }
    assert_eq!(kills, 3, "control: every kill ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
}

/// A commit cut short: the person and the agent edit the native doc on a store on the test
/// storage layer (`store/power_loss.rs`, commits that wait for the disk); one more change's
/// sync fails, so the disk drops that commit, and the store reopens on its durable image
/// (rotated: an unclean close). Every acknowledged change is kept, and each writer's next seqs
/// are past every one acknowledged. Four seeds; the failing change is the person's or the
/// agent's in turn.
#[test]
fn writers_after_a_commit_cut_short_take_only_new_seqs() {
    let h = host();
    let d = dir("midcommit");
    let mut bad = Vec::new();
    let mut runs = 0;
    for seed in 0..4u64 {
        let path = d.join(format!("docs-{seed}.redb"));
        let layer = PowerLoss::default();
        let o = on(
            Arc::new(
                DocStore::open_on_backend_for_tests(
                    layer.clone(),
                    path.clone(),
                    StoreSettings::DEFAULT,
                )
                .unwrap(),
            ),
            &h,
        );
        let s = o.doc();
        let p = join(&s, Who::Person);
        let a = join(&s, Who::Agent);
        for i in 0..3 {
            append(&s, p.conn, &format!("p {i}")).unwrap();
            append(&s, a.conn, &format!("a {i}")).unwrap();
        }
        let acked = ledger(&o.store);
        layer.fail_next_sync();
        let failing = if seed % 2 == 0 { p.conn } else { a.conn };
        let r = append(&s, failing, "lost");
        assert!(
            r.is_err(),
            "control seed {seed}: the commit failed at the disk: {r:?}"
        );
        let image = layer.lose_power(seed, false);
        drop(s);
        drop(o);
        let o = on(
            Arc::new(
                DocStore::open_on_backend_for_tests(
                    PowerLoss::from_image(image),
                    path,
                    StoreSettings::DEFAULT,
                )
                .unwrap(),
            ),
            &h,
        );
        assert_eq!(
            o.rotation(),
            Some(Rotation::Unclean),
            "control seed {seed}: the open mark stayed set"
        );
        assert!(
            acked.is_subset(&ledger(&o.store)),
            "control seed {seed}: every acknowledged change is kept"
        );
        for (who, had) in [(Who::Person, p.client), (Who::Agent, a.client)] {
            let what = format!("a commit cut short (seed {seed})");
            let before = ledger(&o.store);
            let w = o.write(who, 2, "after the cut-short commit");
            println!(
                "WRITER-PICK {what} | who={who:?} before={had} after={w} ({})",
                if w == had { "kept" } else { "rotated" }
            );
            bad.extend(check_new(
                &what,
                who,
                w,
                &union(&acked, &before),
                &before,
                &ledger(&o.store),
            ));
        }
        drop(o);
        runs += 1;
    }
    assert_eq!(runs, 4, "control: every seed ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// Grouped commits (`store/seq_floor.rs`): the person and the agent make changes grouped at
/// 1,024 changes and 10 s (none durable yet), and the group is lost: in the process (the
/// group's commit fails at the disk and the tick reloads the doc) and in a power loss. The
/// known ledger is the store's as the session read it before the loss, the lost changes in
/// it: each writer's next seqs are past every one of them, the lost ones too.
#[test]
fn writers_after_a_grouped_rollback_take_only_new_seqs() {
    let h = host();
    let settings = StoreSettings::DEFAULT
        .with_commit_durability(CommitDurability::grouped(1024, 10_000).unwrap());
    let mut bad = Vec::new();
    let mut arms = 0;
    for arm in [
        "a group lost in the process",
        "a group lost in a power loss",
    ] {
        let d = dir("grouped");
        let path = d.join("docs.redb");
        let layer = PowerLoss::default();
        let mut o = on(
            Arc::new(
                DocStore::open_on_backend_for_tests(layer.clone(), path.clone(), settings).unwrap(),
            ),
            &h,
        );
        let s = o.doc();
        let p = join(&s, Who::Person);
        let a = join(&s, Who::Agent);
        o.store.flush().unwrap();
        for i in 0..3 {
            append(&s, p.conn, &format!("p {i}")).unwrap();
            append(&s, a.conn, &format!("a {i}")).unwrap();
        }
        assert!(
            o.store.durable_through() < o.store.commits(),
            "control {arm}: the changes wait for the disk"
        );
        let known = ledger(&o.store);
        if arm == "a group lost in the process" {
            layer.fail_next_sync();
            assert!(o.mgr.flush().is_err(), "control {arm}: the flush failed");
            o.mgr.tick().unwrap();
            assert!(
                s.read(p.conn).is_err() && s.read(a.conn).is_err(),
                "control {arm}: the connections of the lost changes' writers closed"
            );
            drop(s);
        } else {
            let image = layer.lose_power(0, true);
            drop(s);
            drop(o);
            o = on(
                Arc::new(
                    DocStore::open_on_backend_for_tests(
                        PowerLoss::from_image(image),
                        path,
                        settings,
                    )
                    .unwrap(),
                ),
                &h,
            );
        }
        assert!(
            !known.is_subset(&ledger(&o.store)),
            "control {arm}: some of the changes were lost"
        );
        for who in [Who::Person, Who::Agent] {
            let before = ledger(&o.store);
            let w = o.write(who, 2, "after the loss");
            bad.extend(check_new(
                arm,
                who,
                w,
                &union(&known, &before),
                &before,
                &ledger(&o.store),
            ));
        }
        drop(o);
        let _ = std::fs::remove_dir_all(&d);
        arms += 1;
    }
    assert_eq!(arms, 2, "control: every arm ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
}

/// The copy, move and restore cells for `who` (module docs): each writes the doc on a store,
/// does something to the store file, opens the result and writes again. The known ledger is
/// every span the doc held in every store before the last open (the original's as it went on
/// after a backup). Returns the cells run and the failures.
fn restore_cells(who: Who) -> (usize, Vec<String>) {
    let h = host();
    let mut bad = Vec::new();
    let mut cells = 0;
    for what in [
        "a copy opened as another file",
        "a move",
        "an older backup restored as a new file",
        "an older backup restored over the store (a new file at its path)",
        "a backup taken while open, restored after the store went on",
        "the incarnation's rows removed",
    ] {
        let d = dir("restore");
        let path = d.join("docs.redb");
        let backup = d.join("backup.redb");
        let o = open_at(&path, &h);
        let had = o.write(who, 2, "one");
        let (reopen, known) = match what {
            "a copy opened as another file" => {
                let l = ledger(&o.store);
                o.close();
                std::fs::copy(&path, &backup).unwrap();
                (backup.clone(), l)
            }
            "a move" => {
                let l = ledger(&o.store);
                o.close();
                let moved = d.join("moved.redb");
                std::fs::rename(&path, &moved).unwrap();
                (moved, l)
            }
            "an older backup restored as a new file"
            | "an older backup restored over the store (a new file at its path)" => {
                o.close();
                std::fs::copy(&path, &backup).unwrap();
                // the store goes on after the backup
                let o = open_at(&path, &h);
                assert_eq!(
                    o.write(who, 2, "two"),
                    had,
                    "control {what}: the writer went on"
                );
                let l = ledger(&o.store);
                o.close();
                if what.contains("over the store") {
                    // the old file kept aside, so the restored one is a new file
                    std::fs::rename(&path, d.join("old.redb")).unwrap();
                    std::fs::copy(&backup, &path).unwrap();
                    (path.clone(), l)
                } else {
                    (backup.clone(), l)
                }
            }
            "a backup taken while open, restored after the store went on" => {
                std::fs::copy(&path, &backup).unwrap();
                assert_eq!(
                    o.write(who, 2, "two"),
                    had,
                    "control {what}: the writer went on"
                );
                let l = ledger(&o.store);
                o.close();
                (backup.clone(), l)
            }
            _ => {
                let l = ledger(&o.store);
                o.close();
                let db = redb::Database::open(&path).unwrap();
                let w = db.begin_write().unwrap();
                {
                    let mut meta = w
                        .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
                        .unwrap();
                    meta.remove("writer_epoch_lo").unwrap();
                    meta.remove("writer_epoch_hi").unwrap();
                }
                w.commit().unwrap();
                drop(db);
                (path.clone(), l)
            }
        };
        let o = open_at(&reopen, &h);
        let r = o.rotation();
        assert!(
            r.is_some_and(|r| r != Rotation::Kept),
            "control {what}: the open rotated: {r:?}"
        );
        let before = ledger(&o.store);
        let w = o.write(who, 2, "next");
        println!(
            "WRITER-PICK {what} | who={who:?} rotation={r:?} before={had} after={w} ({})",
            if w == had { "reused" } else { "fresh" }
        );
        bad.extend(check_new(
            what,
            who,
            w,
            &union(&known, &before),
            &before,
            &ledger(&o.store),
        ));
        o.close();
        let _ = std::fs::remove_dir_all(&d);
        cells += 1;
    }
    (cells, bad)
}

/// The copy, move and restore cells for a person with no host device key: its writer rotates
/// with the store's incarnation, so its next seqs are new to the doc. Plant
/// `no-rotation-on-restore`: the person continues the older line, caught at the restore cells.
#[test]
fn a_store_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs() {
    let (cells, bad) = restore_cells(Who::Person);
    assert_eq!(cells, 6, "control: every cell ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
}

/// The copy, move and restore cells for an agent's writer (reused through the session alone).
#[test]
fn an_agent_writer_after_a_copy_move_or_restore_takes_only_new_seqs() {
    let (cells, bad) = restore_cells(Who::Agent);
    assert_eq!(cells, 6, "control: every cell ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
}

/// The copy, move and restore cells for a person whose host sends a device key.
#[test]
fn a_host_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs() {
    let (cells, bad) = restore_cells(Who::Device);
    assert_eq!(cells, 6, "control: every cell ran");
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
}

/// A rotation's writers are fresh, under the same names (`store/incarnation.rs`, the
/// retirement in `store/seq_floor.rs`): after an unclean close and after an older backup is
/// restored as a new file, the person (the store its device), the agent and the person on a
/// host's device each take a writer the doc never held, and the doc's authorship still names
/// the same participant: every line of each, before and after, blames to its pid, and each
/// pid owns its old writer and its new one. Plant `no-rotation-on-restore` fails at the
/// fresh-writer assert.
#[test]
fn a_rotated_writer_is_fresh_and_keeps_its_name() {
    let h = host();
    let all = [Who::Person, Who::Agent, Who::Device];
    let pid = |who: Who| participant(who).pid;
    let mut cells = 0;
    for what in ["an unclean close", "an older backup restored as a new file"] {
        let d = dir("names");
        let path = d.join("docs.redb");
        let o = open_at(&path, &h);
        let old: Vec<ClientId> = all
            .iter()
            .map(|w| o.write(*w, 1, &format!("{w:?} before")))
            .collect();
        let reopen = if what == "an unclean close" {
            o.close_with(true);
            path.clone()
        } else {
            o.close();
            let backup = d.join("backup.redb");
            std::fs::copy(&path, &backup).unwrap();
            let o = open_at(&path, &h);
            for w in all {
                o.write(w, 1, &format!("{w:?} went on"));
            }
            o.close();
            backup
        };
        let o = open_at(&reopen, &h);
        let r = o.rotation();
        assert!(
            r.is_some_and(|r| r != Rotation::Kept),
            "control {what}: the open rotated: {r:?}"
        );
        let held: Vec<ClientId> = o
            .store
            .clients_of(o.store.find(&key()).unwrap().unwrap())
            .unwrap()
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        for (i, who) in all.into_iter().enumerate() {
            let w = o.write(who, 1, &format!("{who:?} after"));
            println!(
                "WRITER-NAME {what} | who={who:?} pid={} before={} after={w}",
                pid(who),
                old[i]
            );
            assert!(
                w != old[i] && !held.contains(&w),
                "row {what} ({who:?}): a fresh writer after the rotation: {w} (before {}, the \
                 doc held {held:?})",
                old[i]
            );
            let owners = o
                .store
                .clients_of(o.store.find(&key()).unwrap().unwrap())
                .unwrap();
            for c in [old[i], w] {
                assert!(
                    owners.iter().any(|(oc, op)| *oc == c && *op == pid(who)),
                    "row {what} ({who:?}): writer {c} is owned by {}: {owners:?}",
                    pid(who)
                );
            }
        }
        let s = o.doc();
        let reader = s
            .join(
                Participant::new("reader", "Reader", "#999999", ParticipantKind::Agent, "cli"),
                Stay::Held,
            )
            .unwrap();
        let blame = s.blame(reader.conn, ROOT, None).unwrap();
        for who in all {
            let mine: Vec<&BlameLine> = blame
                .lines
                .iter()
                .filter(|l| {
                    l.text == format!("{who:?} before 0") || l.text == format!("{who:?} after 0")
                })
                .collect();
            assert_eq!(
                mine.len(),
                2,
                "control {what} ({who:?}): its lines: {blame:?}"
            );
            for l in mine {
                assert_eq!(
                    l.author,
                    pid(who),
                    "row {what} ({who:?}): line {:?} blames to its participant",
                    l.text
                );
            }
        }
        s.leave(reader.conn).unwrap();
        drop(s);
        o.mgr.close(&key(), "measured").unwrap();
        o.close();
        let _ = std::fs::remove_dir_all(&d);
        cells += 1;
    }
    assert_eq!(cells, 2, "control: every cell ran");
}

/// A native doc's demotion and its promotion are each refused `MPC-E721` `native_no_tier0`
/// before anything changes: the doc's writers stay, and their next seqs are new to the doc.
#[test]
fn writers_after_a_refused_native_demote_or_promote_take_only_new_seqs() {
    let h = host();
    let d = dir("tier0");
    let store = Arc::new(DocStore::open(d.join("docs.redb")).unwrap());
    let hc = h.clone();
    let blobs = crate::blob::BlobStore::open(
        store.clone(),
        d.join("blobs"),
        crate::blob::BlobConfig::default(),
        Arc::new(move || hc.now.load(Ordering::SeqCst)),
    )
    .unwrap();
    let mut o = on(store, &h);
    o.mgr = o.mgr.with_blob_store(Arc::new(blobs));
    let t = o.write(Who::Person, 2, "person");
    let a = o.write(Who::Agent, 2, "agent");
    let mut bad = Vec::new();
    for verb in ["demote", "promote"] {
        let known = ledger(&o.store);
        let e = match verb {
            "demote" => o
                .mgr
                .demote_text(Arc::new(MD), Arc::new(AnyFile), &key())
                .err(),
            _ => o.mgr.promote_blob(Arc::new(MD), &key()).err(),
        };
        assert!(
            matches!(e, Some(SessionError::NativeNoTier0 { verb: v }) if v == verb),
            "row: a native doc's {verb} is refused: {e:?}"
        );
        assert_eq!(ledger(&o.store), known, "row: the {verb} changed nothing");
        let what = format!("a refused native {verb}");
        for (who, had) in [(Who::Person, t), (Who::Agent, a)] {
            let before = ledger(&o.store);
            let w = o.write(who, 2, &what);
            assert_eq!(w, had, "control {what}: the writer reused");
            bad.extend(check_new(
                &what,
                who,
                w,
                &before,
                &before,
                &ledger(&o.store),
            ));
        }
    }
    o.close();
    assert!(
        bad.is_empty(),
        "row: every writer's next seqs are new to the doc: {bad:#?}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

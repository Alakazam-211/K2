//! The author kind of each change (`ChangeInfo::author_kind`, the store's `change_author_kinds`
//! and `demoted_author_kinds`): what kind of participant made it.
//!
//! This release **reads and keeps** the kinds a store holds, through a reopen, a purge, an
//! erasure, a rewrite and a demotion, and **records** them only with the session's internal
//! switch on (`Config::record_author_kinds`, off by default; a later release turns it on). The
//! rows run both states: the default (nothing recorded: a store the previous release rewrites,
//! purges and erases as before) and the switch on (every change has its kind, the next release's
//! default), on every engine a doc can be made on (the columns, [`cols`]).
//!
//! A row is green only when it exercised its steps (the counts it asserts and prints).
//!
//! Plant (`MPC_STORE_PLANT`, test builds only): `kind-not-recorded` (a change's kind isn't
//! written with it), caught by [`every_change_has_its_author_kind`],
//! [`a_store_keeps_its_author_kinds_through_purge_erasure_and_rewrite`] and
//! [`a_demotion_carries_the_author_kinds`], each at its "recorded kind" assert.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{AuthorKind, ChangeInfo, ChangeKind, DocKey, DocStore};
use crate::text::diff::Hunk;

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, who: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(who.pid == "own")
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The host's keys for native docs: two values per document, derived from its id.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _doc: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"author kinds".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

/// An engine column.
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
}

/// The session config of a row: the Beta on (a native create needs it) and the recording of
/// author kinds `on` or off (the default).
fn config(on: bool) -> Config {
    let c = Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        ..Config::default()
    };
    if on {
        c.record_author_kinds_for_tests()
    } else {
        c
    }
}

fn manager(store: &Arc<DocStore>, host: &Arc<H>, c: Config) -> SessionManager {
    with_keys(SessionManager::new(store.clone(), host.clone(), c))
}

/// `m` with the host's native keys ([`Keys`]) in a build with the native engine; `m` as it is
/// without it.
#[cfg(feature = "native")]
fn with_keys(m: SessionManager) -> SessionManager {
    m.with_native_keys(Arc::new(Keys))
}

/// `m` as it is: a build without the native engine has no keys to give.
#[cfg(not(feature = "native"))]
fn with_keys(m: SessionManager) -> SessionManager {
    m
}

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn fx(tag: &str, c: Config, blobs: bool) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-kinds-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let mut mgr = manager(&store, &host, c);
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
    }
}

impl Fx {
    /// Close every session and open the store with a new manager under `c` (a restart).
    fn restart(&mut self, c: Config) {
        let _ = self.mgr.release();
        self.mgr = manager(&self.store, &self.host, c);
    }

    fn advance(&self, ms: u64) {
        self.host.now.fetch_add(ms, Ordering::SeqCst);
    }

    fn id(&self, k: &DocKey) -> u64 {
        self.store.find(k).unwrap().expect("the doc is stored")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join("ws").join(name)
    }

    /// Doc `k` from its file `name` (made on `opts`' engine when it is new).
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

    /// The doc's rows of `change_author_kinds`, as stored (key, bytes), read through redb.
    fn kind_rows(&self, id: u64) -> Vec<((u64, u64), Vec<u8>)> {
        rows_of(&self.store, "change_author_kinds", id)
    }
}

/// Doc `id`'s rows of the `(doc, n)` table `name`, as stored; none without the table.
fn rows_of(store: &DocStore, name: &str, id: u64) -> Vec<((u64, u64), Vec<u8>)> {
    use redb::TableDefinition;
    let def: TableDefinition<(u64, u64), &[u8]> = TableDefinition::new(name);
    let r = store.begin_read().unwrap();
    let t = match r.open_table(def) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Vec::new(),
        Err(e) => panic!("{name}: {e}"),
    };
    t.range((id, 0)..=(id, u64::MAX))
        .unwrap()
        .map(|kv| {
            let (k, v) = kv.unwrap();
            (k.value(), v.value().to_vec())
        })
        .collect()
}

/// Whether the store has table `name`.
fn has_table(store: &DocStore, name: &str) -> bool {
    use redb::TableHandle;
    let r = store.begin_read().unwrap();
    let found = r.list_tables().unwrap().any(|t| t.name() == name);
    found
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

fn app(pid: &str) -> Participant {
    Participant::new(pid, pid, "#335577", ParticipantKind::App, "app")
}

fn ins(at: usize, t: &str) -> Hunk {
    Hunk {
        start: at,
        end: at,
        insert: t.into(),
    }
}

fn edit(s: &Session, c: ConnId, hunks: Vec<Hunk>) {
    s.edit(
        c,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks,
        }],
        None,
    )
    .unwrap();
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

/// Every change of the doc's log, oldest first.
fn changes(s: &Session, c: ConnId) -> Vec<ChangeInfo> {
    let mut out: Vec<ChangeInfo> = s
        .log(c, &LogQuery::default())
        .unwrap()
        .into_iter()
        .filter_map(|i| match i {
            LogItem::Change { info, .. } => Some(info),
            _ => None,
        })
        .collect();
    out.reverse();
    out
}

/// The kind a change by `author` must record: its participant's kind as the row joined it, or
/// the kit's own writer's.
fn expected(author: &str) -> AuthorKind {
    match author {
        IMPORT_PID => AuthorKind::Import,
        EXTERNAL_PID => AuthorKind::External,
        "ann" | "own" => AuthorKind::Person,
        // the agent, and its pseudonym after its erasure
        "bot" | "erased-1" => AuthorKind::Agent,
        "guest" => AuthorKind::App,
        other => panic!("a change by {other:?}, whom the row didn't join"),
    }
}

/// `(seq, author, its kind)` per change, for messages.
fn kinds(log: &[ChangeInfo]) -> Vec<(u64, String, Option<AuthorKind>)> {
    log.iter()
        .map(|c| (c.seq, c.author.clone(), c.author_kind))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// The default: nothing is recorded

/// Off by default (this release): a session records no author kind, a store it writes holds no
/// `change_author_kinds` table (so the previous release rewrites, purges and erases it as
/// before), every change reads `None` (never a guess), and blame's porcelain prints no
/// `author-kind`.
#[test]
fn author_kinds_are_not_recorded_by_default() {
    assert!(
        !Config::default().record_author_kinds,
        "row: recording is off by default"
    );
    let mut exercised = 0;
    for col in cols() {
        let f = fx("off", config(false), false);
        let k = key("a.md");
        let s = f
            .mgr
            .open_with(Arc::new(MD), &k, Some(b"one\n"), &col.opts())
            .unwrap();
        let ann = s.join(person("ann"), Stay::Held).unwrap().conn;
        let bot = s
            .join(agent("bot").on_behalf_of("ann"), Stay::Held)
            .unwrap()
            .conn;
        edit(&s, ann, vec![ins(0, "ann\n")]);
        edit(&s, bot, vec![ins(0, "bot\n")]);
        let log = changes(&s, ann);
        assert_eq!(log.len(), 3, "row {col:?}: the import and two edits");
        assert!(
            log.iter().all(|c| c.author_kind.is_none()),
            "row {col:?}: no kind recorded: {:?}",
            kinds(&log)
        );
        assert!(
            !has_table(&f.store, "change_author_kinds"),
            "row {col:?}: the store has no change_author_kinds table"
        );
        let p = s.blame(ann, ROOT, None).unwrap().porcelain();
        assert!(!p.contains("author-kind"), "row {col:?}: {p}");
        exercised += log.len();
    }
    println!("author kinds off: {exercised} changes read, none with a kind");
    assert!(exercised >= 3 * cols().len());
}

// ---------------------------------------------------------------------------------------------
// The switch on (the next release's default)

/// With recording on, every change's record has its author's kind, on every path a change
/// takes: the import, a person's edit, an agent's edit made for that person (the agent's kind,
/// never the person's), an App guest's edit, an undo and a redo, an owner's revert of another's change, a
/// restore, `write --base`, an outside save, and (native engine) a purge's change. They read
/// back the same after a restart (from the store), and blame and its porcelain show the kind of
/// each line's change.
#[test]
fn every_change_has_its_author_kind() {
    let mut exercised = 0;
    for col in cols() {
        let mut f = fx("on", config(true), false);
        let k = key("a.md");
        fs::write(f.file("a.md"), "one\ntwo\n").unwrap();
        let s = f.open_file(&k, "a.md", &col.opts());
        let own = s.join(person("own"), Stay::Held).unwrap().conn;
        let ann = s.join(person("ann"), Stay::Held).unwrap().conn;
        let bot = s
            .join(agent("bot").on_behalf_of("ann"), Stay::Held)
            .unwrap()
            .conn;
        let guest = s.join(app("guest"), Stay::Held).unwrap().conn;
        edit(&s, ann, vec![ins(0, "ann\n")]);
        edit(&s, bot, vec![ins(0, "bot\n")]);
        edit(&s, guest, vec![ins(0, "guest\n")]);
        let guest_seq = s.read(own).unwrap().version;
        edit(&s, bot, vec![ins(0, "undone\n")]);
        assert!(
            matches!(s.undo(bot, 1).unwrap(), UndoOutcome::Applied { .. }),
            "row {col:?}: the agent's undo"
        );
        assert!(
            matches!(s.redo(bot, 1).unwrap(), UndoOutcome::Applied { .. }),
            "row {col:?}: the agent's redo"
        );
        s.revert(own, guest_seq, false).unwrap();
        let import = s
            .versions(own)
            .unwrap()
            .first()
            .expect("the import version")
            .id;
        s.restore(own, import).unwrap();
        let base = s.read(bot).unwrap().version;
        let now = text(&s, bot);
        s.write_base(bot, ROOT, base, &format!("base\n{now}"))
            .unwrap();
        // an outside save
        s.flush(own).unwrap();
        f.advance(10);
        let file = fs::read_to_string(f.file("a.md")).unwrap();
        fs::write(f.file("a.md"), format!("{file}saved\n")).unwrap();
        match s.check_disk().unwrap() {
            DiskCheck::Ingested { .. } => {}
            o => panic!("row {col:?}: the outside save was merged: {o:?}"),
        }
        // the native engine's purge is a change of its own, by the owner
        #[cfg(feature = "native")]
        if col == Col::Native {
            s.purge(own, PurgeRequest::new(PurgeScope::History))
                .unwrap();
        }
        let log = changes(&s, own);
        for c in &log {
            assert_eq!(
                c.author_kind,
                Some(expected(&c.author)),
                "row {col:?}: change {} ({:?} by {}): its recorded kind is its author's: {:?}",
                c.seq,
                c.kind,
                c.author,
                kinds(&log)
            );
        }
        let paths: HashSet<ChangeKind> = log.iter().map(|c| c.kind).collect();
        for want in [
            ChangeKind::Import,
            ChangeKind::Edit,
            ChangeKind::Undo,
            ChangeKind::Redo,
            ChangeKind::Revert,
            ChangeKind::Restore,
            ChangeKind::External,
        ] {
            assert!(
                paths.contains(&want),
                "row {col:?}: no {want:?} in the log: {paths:?}"
            );
        }
        let authors: BTreeSet<&str> = log.iter().map(|c| c.author.as_str()).collect();
        assert_eq!(
            authors,
            BTreeSet::from([IMPORT_PID, EXTERNAL_PID, "own", "ann", "bot", "guest"]),
            "row {col:?}: every participant's change is in the log"
        );
        // blame: each line's change's kind, in the lines and the porcelain
        let b = s.blame(own, ROOT, None).unwrap();
        let p = b.porcelain();
        for l in &b.lines {
            if l.change.is_some() {
                assert_eq!(
                    l.author_kind,
                    Some(expected(&l.author)),
                    "row {col:?}: line {} by {}",
                    l.line,
                    l.author
                );
            }
        }
        assert!(
            p.contains("author-kind "),
            "row {col:?}: the porcelain names the kinds: {p}"
        );
        let before: BTreeMap<u64, Option<AuthorKind>> =
            log.iter().map(|c| (c.seq, c.author_kind)).collect();
        drop(s);
        // a restart: the kinds come from the store
        f.restart(config(true));
        let s = f.open_file(&k, "a.md", &OpenOptions::new());
        let r = s.join(person("own"), Stay::Held).unwrap().conn;
        // (a change the reopen itself makes, a write-back's catch-up, isn't compared)
        let after: BTreeMap<u64, Option<AuthorKind>> = changes(&s, r)
            .iter()
            .filter(|c| before.contains_key(&c.seq))
            .map(|c| (c.seq, c.author_kind))
            .collect();
        assert_eq!(
            after, before,
            "row {col:?}: the kinds read back after a restart"
        );
        println!(
            "author kinds on, {col:?}: {} changes, each with its kind ({} kinds of change)",
            log.len(),
            paths.len()
        );
        exercised += log.len();
    }
    assert!(exercised >= 11 * cols().len(), "{exercised} changes");
}

/// A store that already holds author kinds keeps them byte for byte through this build's
/// purges, a participant's erasure and a rewrite of the file, with recording off (this
/// release's default): the reader half reads and copies what it doesn't write. The erased
/// participant's changes keep their kind (it names no one) under the pseudonym. A change made
/// with recording off reads `None` beside the kept ones.
#[test]
fn a_store_keeps_its_author_kinds_through_purge_erasure_and_rewrite() {
    let mut exercised = 0;
    for col in cols() {
        let mut f = fx("keep", config(true), false);
        let k = key("a.md");
        let s = f
            .mgr
            .open_with(Arc::new(MD), &k, Some(b"one\ntwo\n"), &col.opts())
            .unwrap();
        let ann = s.join(person("ann"), Stay::Held).unwrap().conn;
        let bot = s
            .join(agent("bot").on_behalf_of("ann"), Stay::Held)
            .unwrap()
            .conn;
        edit(&s, ann, vec![ins(0, "ann line\n")]);
        edit(&s, bot, vec![ins(0, "bot line\n")]);
        edit(&s, bot, vec![ins(0, "bot again\n")]);
        let id = f.id(&k);
        let rows = f.kind_rows(id);
        assert_eq!(
            rows.len(),
            4,
            "row {col:?}: a recorded kind for the import and each of the three edits: {rows:?}"
        );
        drop(s);
        // this release's default from here on: recording off
        f.restart(config(false));
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let own = s.join(person("own"), Stay::Held).unwrap().conn;
        edit(&s, own, vec![ins(0, "unrecorded\n")]);
        let log = changes(&s, own);
        let unrecorded = log.last().unwrap().seq;
        assert_eq!(
            log.last().unwrap().author_kind,
            None,
            "row {col:?}: recording off: the new change has no kind"
        );
        assert!(
            log[..log.len() - 1]
                .iter()
                .all(|c| c.author_kind == Some(expected(&c.author))),
            "row {col:?}: the kept kinds read: {:?}",
            kinds(&log)
        );
        // the participant's erasure: author renamed, kind kept
        s.purge(
            own,
            PurgeRequest::new(PurgeScope::Participant {
                pid: "bot".into(),
                pseudonym: "erased-1".into(),
            }),
        )
        .unwrap();
        let log = changes(&s, own);
        let erased: Vec<&ChangeInfo> = log.iter().filter(|c| c.author == "erased-1").collect();
        assert_eq!(
            erased.len(),
            2,
            "row {col:?}: the agent's two changes, renamed"
        );
        assert!(
            erased
                .iter()
                .all(|c| c.author_kind == Some(AuthorKind::Agent)),
            "row {col:?}: an erased participant's changes keep their kind: {:?}",
            kinds(&log)
        );
        assert_eq!(
            f.kind_rows(id),
            rows,
            "row {col:?}: the erasure kept the rows"
        );
        // the whole history's purge
        s.purge(own, PurgeRequest::new(PurgeScope::History))
            .unwrap();
        assert_eq!(
            f.kind_rows(id),
            rows,
            "row {col:?}: the purge kept the rows"
        );
        drop(s);
        // a rewrite of the whole file, no session open
        f.restart(config(false));
        f.store.rewrite_file().unwrap();
        assert_eq!(
            f.kind_rows(id),
            rows,
            "row {col:?}: the rewrite copied the rows byte for byte"
        );
        let recorded: BTreeSet<u64> = rows.iter().map(|((_, n), _)| *n).collect();
        let s = f.mgr.open(Arc::new(MD), &k, None).unwrap();
        let own = s.join(person("own"), Stay::Held).unwrap().conn;
        let log = changes(&s, own);
        for c in &log {
            assert_eq!(
                c.author_kind,
                recorded.contains(&c.seq).then(|| expected(&c.author)),
                "row {col:?}: change {} by {} after the rewrite (recorded: {recorded:?})",
                c.seq,
                c.author
            );
        }
        assert!(
            log.iter().any(|c| c.seq == unrecorded),
            "row {col:?}: the unrecorded change is read too"
        );
        println!(
            "author kinds kept, {col:?}: {} rows byte for byte through an erasure, a purge and a rewrite",
            rows.len()
        );
        exercised += rows.len();
    }
    assert!(exercised >= 4 * cols().len());
}

/// A demotion (text to tier 0) carries each change's kind to its live-log row
/// (`demoted_author_kinds`), the rows themselves keeping their bytes, and drops the text doc's
/// `change_author_kinds` rows with its other tables. (A native doc is never demoted.)
#[test]
fn a_demotion_carries_the_author_kinds() {
    let f = fx("demote", config(true), true);
    let k = key("a.md");
    fs::write(f.file("a.md"), "one\n").unwrap();
    let s = f.open_file(&k, "a.md", &OpenOptions::new());
    let ann = s.join(person("ann"), Stay::Held).unwrap().conn;
    let bot = s
        .join(agent("bot").on_behalf_of("ann"), Stay::Held)
        .unwrap()
        .conn;
    edit(&s, ann, vec![ins(0, "ann\n")]);
    edit(&s, bot, vec![ins(0, "bot\n")]);
    s.flush(ann).unwrap();
    let text_log: Vec<(u64, String, Option<AuthorKind>)> = kinds(&changes(&s, ann));
    assert_eq!(text_log.len(), 3, "the import and two edits: {text_log:?}");
    assert!(
        text_log.iter().all(|(_, _, k)| k.is_some()),
        "a recorded kind for each change of the text log: {text_log:?}"
    );
    let id = f.id(&k);
    drop(s);
    f.mgr
        .demote_text_file(
            Arc::new(MD),
            Arc::new(AnyFile),
            &k,
            &f.file("a.md"),
            &f.dir.join("ws"),
        )
        .unwrap();
    let live: Vec<(u64, String, Option<AuthorKind>)> = f
        .store
        .demoted_changes(id)
        .unwrap()
        .into_iter()
        .map(|c| (c.info.seq, c.info.author, c.info.author_kind))
        .collect();
    assert_eq!(live, text_log, "the live log keeps each change's kind");
    assert_eq!(
        rows_of(&f.store, "demoted_author_kinds", id).len(),
        3,
        "one demoted row per change with a kind"
    );
    assert!(
        f.kind_rows(id).is_empty(),
        "the text doc's change_author_kinds rows went with it"
    );
    println!("author kinds demoted: {} rows carried", live.len());
}

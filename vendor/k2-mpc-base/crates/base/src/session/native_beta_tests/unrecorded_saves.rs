//! An outside save the kit can't take in, because a store fails (a full disk): the person's bytes
//! stay in the file whatever is done to the doc meanwhile, an agent or a person is told why, and
//! once the store works again the save is in a version and the next write goes through, with
//! nothing restarted. For a stored file (tier 0) and for a live doc on both engines.
//!
//! The disk full, two ways, both in test builds only: the blob store's write of the kit's copy fails
//! with the system's "no space left" (`no_space`), or the save's commit is refused with that error,
//! the store whole (`failing`). No node mounts a small file system for a job, so neither is a disk
//! that is really full.
//!
//! Plants (`MPC_BETA_PLANT`), each run alone: `unrecorded-save-counts-as-seen` (a stored file, as
//! it was: the file counts as seen, and the next write-back goes over the save),
//! `conflict-copy-left-behind` (one more copy beside the file at each try), `purge-names-any-bytes`
//! (a live doc, as it was: a purge takes whatever the file holds for the synced bytes),
//! `merge-over-the-limit-fails` (a merge over the size limit fails the look, as it did).

use super::super::grouped_commit_tests::index_pack;
use super::*;
use crate::errors::Value;
use crate::store::{BlobReason, CommitInterrupt, INTERRUPT_COMMIT};
use crate::tools::{ToolOptions, ToolOutput};
use std::path::Path;

/// `f` with every commit of an outside save refused by a full disk, any other commit taken.
fn failing<R>(f: impl FnOnce() -> R) -> R {
    INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
    let r = f();
    INTERRUPT_COMMIT.with(|i| i.set(None));
    r
}

/// `f` with the disk full: no blob can be written, the kit's copy of a save the first.
fn no_space<R>(f: impl FnOnce() -> R) -> R {
    use crate::blob::DISK_FULL;
    DISK_FULL.with(|d| d.set(true));
    let r = f();
    DISK_FULL.with(|d| d.set(false));
    r
}

/// A person saves `bytes` in `path`, an hour ago: the file's stat then vouches for what a look at
/// it read (a save within the file's mtime tick is read again whatever its stat).
fn save(path: &Path, bytes: &str) {
    fs::write(path, bytes).unwrap();
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(past).unwrap();
}

/// What a caller is told, whole.
const SAID: &str = "the file holds a newer save that couldn't be recorded: the disk is full \
                    (I/O error: No space left on device (os error 28)). Nothing was written over \
                    it. Free some space, then try again";

/// The disk full, at the kit's copy of the save or at its commit: the fault, and the id each has
/// always had.
type Fault = (&'static str, fn(&mut dyn FnMut()), &'static str);
const FAULTS: [Fault; 2] = [
    ("its commit", |f| failing(f), "MPC-E501"),
    ("its copy", |f| no_space(f), "MPC-E410"),
];
// ---------------------------------------------------------------------------------------------
// A stored file

const V1: &str = "IDX\n@n:1|layer|Walls|-|1|-|-|-\n@n:2|line|Door|0|1|-|door|-\n\
                  @n:3|line|Window|0|1|-|window|-\n@n:4|line|Wall|0|1|-|wall|-\n";
const SAVED: &str = "IDX\n@n:1|layer|Walls|-|1|-|-|-\n@n:2|line|Door|0|1|-|door|-\n\
                     @n:3|line|Window|0|1|-|window|-\n@n:4|line|Wall|0|1|-|wall|a person's\n";
const WRITTEN: &str = "IDX\n@n:1|layer|Walls|-|1|-|-|-\n@n:2|line|Door|0|1|-|door|whole\n\
                       @n:3|line|Window|0|1|-|window|-\n@n:4|line|Wall|0|1|-|wall|-\n";

struct Stored {
    f: Fx,
    k: DocKey,
    path: PathBuf,
    s: Arc<BlobSession>,
    bot: ConnId,
    own: ConnId,
}

fn pack() -> Arc<index_pack::IxPack> {
    Arc::new(index_pack::IxPack {
        verbs: index_pack::BASE_SET,
        merge: true,
        ..index_pack::IxPack::default()
    })
}

fn indexed(s: &BlobSession) {
    if let Some(j) = s.index_job(None).unwrap() {
        j.run().unwrap();
    }
}

fn set(node: &str, note: &str) -> Vec<String> {
    let a = ["part", "set", node, "note", note];
    a.iter().map(|x| (*x).to_owned()).collect()
}

/// A file doc at version 2 (the file's, then the bot's verb, written back).
fn stored(tag: &str) -> Stored {
    let f = fx_blobs(tag, config(false));
    let k = key("a.idx");
    let path = f.file("a.idx");
    fs::write(&path, V1).unwrap();
    let s = open_stored(&f, &k, &path).unwrap();
    let d = joined(f, k, path, s);
    d.s.run_tool(d.bot, &set("@n:3", "a"), &ToolOptions::new())
        .unwrap();
    assert_eq!(d.s.status().unwrap().version, 2, "control: the bot's verb");
    assert_eq!(d.state(), DiskState::Clean, "control: written back");
    d
}

fn open_stored(f: &Fx, k: &DocKey, path: &Path) -> Result<Arc<BlobSession>, SessionError> {
    f.mgr.open_blob_file(pack(), k, path, &f.dir.join("ws"))
}

/// The doc open on `s` in file `path`, an agent and its owner in it.
fn joined(f: Fx, k: DocKey, path: PathBuf, s: Arc<BlobSession>) -> Stored {
    let bot = s.join(agent("bot"), Stay::Held).unwrap().conn;
    let own = s.join(person("own"), Stay::Held).unwrap().conn;
    indexed(&s);
    Stored {
        f,
        k,
        path,
        s,
        bot,
        own,
    }
}

impl Stored {
    fn join(&mut self) {
        self.bot = self.s.join(agent("bot"), Stay::Held).unwrap().conn;
        self.own = self.s.join(person("own"), Stay::Held).unwrap().conn;
        indexed(&self.s);
    }

    /// The agent's verb, as a host runs it: told that the version it met has no index yet, it runs
    /// again once the index is there. What it is refused with then.
    fn verb(&self, note: &str) -> Option<String> {
        let run = || {
            tool_id(
                self.s
                    .run_tool(self.bot, &set("@n:2", note), &json())
                    .unwrap(),
            )
        };
        let first = run();
        if first.as_deref() != Some("MPC-E713") {
            return first;
        }
        indexed(&self.s);
        run()
    }

    fn file(&self) -> String {
        fs::read_to_string(&self.path).unwrap()
    }

    fn state(&self) -> DiskState {
        self.s.status().unwrap().disk.unwrap()
    }

    /// The files in the doc's folder: the doc's, and any conflict copy.
    fn beside(&self) -> usize {
        fs::read_dir(self.f.dir.join("ws")).unwrap().count()
    }

    fn versions(&self) -> usize {
        self.s.versions(self.own).unwrap().len()
    }

    /// Whether a version holds the person's save.
    fn recorded(&self) -> bool {
        let all = self.s.versions(self.own).unwrap();
        all.iter()
            .any(|(_, v)| v.reason == BlobReason::External && v.size == SAVED.len() as u64)
    }

    /// The save in the file, and a first look that can't record it.
    fn unrecorded(&self) {
        save(&self.path, SAVED);
        let r = failing(|| self.s.check_disk());
        assert!(r.is_err(), "control: the save isn't recorded: {r:?}");
    }
}

/// A write of the doc: the id it is refused with.
type Way = fn(&Stored) -> Option<String>;

fn id(r: Result<(), SessionError>) -> Option<String> {
    r.err().map(|e| e.report().id().to_owned())
}

/// A tool's refusal as data.
fn refused(o: &ToolOutput) -> Option<&Value> {
    o.result().expect("as data").get("error")
}

fn tool_id(o: ToolOutput) -> Option<String> {
    let id = refused(&o)?.get("id").and_then(Value::as_str);
    id.map(str::to_owned)
}

fn json() -> ToolOptions {
    ToolOptions::new().result_json(true)
}

/// Every way to write a stored file's doc.
fn ways() -> Vec<(&'static str, Way)> {
    vec![
        ("a whole write", |d| {
            let v = d.s.status().unwrap().version;
            id(d.s.write_bytes(d.bot, WRITTEN.as_bytes(), v).map(|_| ()))
        }),
        ("a verb", |d| {
            indexed(&d.s);
            tool_id(d.s.run_tool(d.bot, &set("@n:2", "verb"), &json()).unwrap())
        }),
        ("a batch", |d| {
            indexed(&d.s);
            let calls = [BatchCall::new(set("@n:2", "batch"))];
            tool_id(d.s.run_batch(d.bot, &[], &calls, &json()).unwrap())
        }),
        ("a restore", |d| id(d.s.restore(d.own, 1).map(|_| ()))),
        ("an undo", |d| {
            indexed(&d.s);
            let what = RevertWhat::Version(2);
            tool_id(d.s.run_revert(d.bot, what, &[], &json()).unwrap())
        }),
        ("a host's own save", |d| {
            let v = d.s.status().unwrap().version;
            let t = match d.s.expect_save(d.own, v, WRITTEN.as_bytes()) {
                Ok(t) => t,
                Err(e) => return id(Err(e)),
            };
            fs::write(&d.path, WRITTEN).unwrap();
            id(d.s.record_saved(d.own, t).map(|_| ()))
        }),
    ]
}

/// A person's save couldn't be recorded; then each way to write the doc. While the disk is full
/// each is refused with the failure's own id, the save is still in the file and no version is
/// made. Once the store works again, the same call made again goes through with the save in a
/// version and nothing restarted (one that names the version it was made on is told it moved, and
/// goes through on the new one; an undo may find the node changed since). Red as it was: the write
/// went over the save.
#[test]
fn no_write_goes_over_a_save_a_stored_file_couldnt_record() {
    for ((way, write), (at, full, refused)) in
        ways().into_iter().flat_map(|w| FAULTS.map(|f| (w, f)))
    {
        let what = format!("{way}, full at {at}");
        let d = stored("stored-ways");
        save(&d.path, SAVED);
        full(&mut || assert!(d.s.check_disk().is_err(), "control: {what}"));
        for i in 1..=2 {
            let mut got = None;
            full(&mut || got = write(&d));
            assert_eq!(d.file(), SAVED, "row: {what}: the save is in the file");
            assert_eq!(
                got.as_deref(),
                Some(refused),
                "row: {what}: refused, try {i}"
            );
            assert_eq!(d.versions(), 2, "row: {what}: no version made");
        }
        let first = write(&d);
        assert!(d.recorded(), "row: {what}: the save is in a version");
        let again = first.as_deref().map(|e| (e.to_owned(), write(&d)));
        println!("UNRECORDED-WAY {what}: after it, {first:?}, then {again:?}");
        let through = match &again {
            None => true,
            Some((_, second)) => second.is_none() || way == "an undo",
        };
        assert!(through, "row: {what}: goes through: {first:?}, {again:?}");
        d.s.flush(d.own).unwrap();
        assert_eq!(d.state(), DiskState::Clean, "row: {what}: in step");
    }
}

/// What doesn't write the doc is never refused for it: reads, a verb's dry run, the lease, a leave.
#[test]
fn a_save_that_couldnt_be_recorded_refuses_only_writes() {
    let d = stored("stored-reads");
    d.unrecorded();
    failing(|| {
        let text = |r: BlobRead| {
            let (mut r, mut b) = (r.reader, String::new());
            std::io::Read::read_to_string(&mut r, &mut b).unwrap();
            b
        };
        let head = text(d.s.read(d.bot).unwrap());
        assert!(head.contains("window|a"), "row: a read: {head}");
        d.s.versions(d.own).unwrap();
        d.s.status().unwrap();
        indexed(&d.s);
        let mut dry = set("@n:2", "b");
        dry.push("--dry-run".into());
        let o = d.s.run_tool(d.bot, &dry, &json()).unwrap();
        assert_eq!(tool_id(o), None, "row: a dry run");
        d.s.acquire_lease(d.bot, None).expect("row: a lease");
        d.s.renew_lease(d.bot, None).expect("row: its renewal");
        assert!(d.s.release_lease(d.bot).expect("row: its release"), "row");
        d.s.leave(d.bot).expect("row: a leave");
        d.s.join(agent("bot"), Stay::Held).expect("row: a join");
    });
    assert_eq!(d.file(), SAVED, "row: and the save is in the file");
    assert_eq!(d.versions(), 2, "row: nothing written");
}

/// A try reads and copies the whole file, so the tick waits longer after each failure, up to a
/// minute, though it has a version of the doc's own to write; and the host is told once. A write,
/// a flush and a file event try at once.
#[test]
fn the_tick_tries_a_save_it_cant_record_ever_less_often() {
    let d = stored("stored-pace");
    save(&d.path, SAVED);
    indexed(&d.s);
    let got = failing(|| d.s.run_tool(d.bot, &set("@n:2", "b"), &json()));
    assert_eq!(tool_id(got.unwrap()), None, "control: the agent's version");
    let mut tries = Vec::new();
    for sec in 1..=300 {
        d.f.advance(1_000);
        let rep = failing(|| d.f.mgr.tick()).unwrap();
        assert_eq!(d.file(), SAVED, "row: the save is in the file, {sec} s on");
        if !rep.errors.is_empty() {
            tries.push(sec);
        }
    }
    assert_eq!(
        tries,
        [3, 9, 21, 45, 93, 153, 213, 273],
        "row: the tries in five minutes, by the second"
    );
    let ev = d.f.host.events.lock().unwrap();
    let told = |e: &&AuditEvent| matches!(e, AuditEvent::DiskError { .. });
    let told: Vec<_> = ev.iter().filter(told).cloned().collect();
    drop(ev);
    assert_eq!(told.len(), 1, "row: told once: {told:?}");
    assert!(failing(|| d.s.flush(d.own)).is_err(), "row: a flush tries");
    assert!(
        failing(|| d.s.file_changed()).is_err(),
        "row: so does an event"
    );
    assert_eq!(d.verb("c"), None, "row: a write tries, and goes through");
    assert!(d.recorded(), "row: with the save in a version");
}

/// The same for what the kit does by itself, or a host asks of it, with a version of the doc's own
/// to write: an agent's verb met the save first (its version stands, the file keeps the save).
/// None of these goes over the save; and after it the doc, opened again where it was closed, takes
/// the save in and keeps the agent's version too. Red as it was, with every act the save was lost
/// by named.
#[test]
fn nothing_the_kit_does_goes_over_a_save_a_stored_file_couldnt_record() {
    /// What the act itself did against the rule, if anything.
    type Act = fn(&mut Stored) -> Option<String>;
    fn is(what: &str, got: Option<String>, want: &str) -> Option<String> {
        (got.as_deref() != Some(want)).then(|| format!("{what}: {got:?}"))
    }
    let acts: [(&str, bool, Act); 10] = [
        ("a tick", false, |d| {
            d.f.advance(5_000);
            d.f.mgr.tick().unwrap();
            None
        }),
        ("a flush", false, |d| {
            let r = d.s.flush(d.own).map(|_| ());
            is("a flush", id(r), "MPC-E501")
        }),
        ("an app's open", false, |d| {
            let r = d.s.note_opened(d.own, OpenedAt::FileNow).map(|_| ());
            is("an app's open", id(r), "MPC-E501")
        }),
        ("a join", false, |d| {
            d.s.join(agent("late"), Stay::Held).unwrap();
            None
        }),
        ("a second open", false, |d| {
            let r = open_stored(&d.f, &d.k, &d.path).map(|_| ());
            r.err().map(|e| format!("it gets in, as it did: {e}"))
        }),
        ("a rename", false, |d| {
            let to = d.f.file("b.idx");
            fs::rename(&d.path, &to).unwrap();
            d.path = to;
            let r = d.s.file_moved(&d.path).map(|_| ());
            is("a rename", id(r), "MPC-E501")
        }),
        ("a purge", false, |d| {
            // it runs (every version but the current one goes), and says it didn't reach the file
            let out = match d.s.purge(d.own, None) {
                Ok(out) => out,
                Err(e) => return Some(format!("a purge runs: {e}")),
            };
            let (head, all) = (d.s.status().unwrap().version, d.s.versions(d.own).unwrap());
            let left = all
                .iter()
                .filter(|(v, b)| *v != head && !b.redacted)
                .count();
            let told = out.not_reached.contains(&NotReached::File);
            (all.len() != 3 || left != 0 || !told)
                .then(|| format!("of {} versions {left} left; told {told}", all.len()))
        }),
        ("a close", true, |d| {
            let closed = d.f.mgr.close(&d.k, "row").unwrap();
            (!closed).then(|| "it wasn't loaded".into())
        }),
        ("a release", true, |d| {
            d.f.mgr.release().unwrap();
            None
        }),
        ("an unload", true, |d| {
            let (a, b) = (d.bot, d.own);
            d.s.leave(a).unwrap();
            d.s.leave(b).unwrap();
            // the pool alone holds the doc: our handle goes to another one, with no file
            let mut other = V1.as_bytes();
            let k = key("other.idx");
            d.s = d.f.mgr.open_blob(pack(), &k, Some(&mut other)).unwrap();
            d.f.advance(d.f.config.idle_unload_ms);
            let gone = d.f.mgr.unload_idle().unwrap();
            (gone != 1).then(|| format!("{gone} docs unloaded"))
        }),
    ];
    let mut lost = Vec::new();
    for (what, closed, act) in acts {
        let mut d = stored("stored-acts");
        save(&d.path, SAVED);
        indexed(&d.s);
        let got = failing(|| d.s.run_tool(d.bot, &set("@n:2", "b"), &json()));
        assert_eq!(tool_id(got.unwrap()), None, "control: {what}: its version");
        assert_eq!(d.file(), SAVED, "control: {what}: its own write-back");
        let mut wrong = None;
        for _ in 0..if closed { 1 } else { 3 } {
            let now = failing(|| act(&mut d));
            wrong = wrong.or(now);
            if d.file() != SAVED {
                break;
            }
        }
        if d.file() != SAVED {
            lost.push(what);
            continue;
        }
        assert_eq!(wrong, None, "row: {what}");
        if closed {
            if what == "a release" {
                let (store, h) = (d.f.store.clone(), d.f.host.clone());
                let clock = Arc::new(move || h.now_ms());
                let at = d.f.dir.join("blobs");
                let conf = crate::blob::BlobConfig::default();
                let b = crate::blob::BlobStore::open(store.clone(), at, conf, clock).unwrap();
                d.f.mgr =
                    manager(&store, &d.f.host, d.f.config.clone()).with_blob_store(Arc::new(b));
            }
            d.s = open_stored(&d.f, &d.k, &d.path).unwrap();
            d.join();
        }
        d.s.flush(d.own).unwrap();
        if !d.recorded() {
            // (kept by the act, then gone at the next write-back)
            lost.push(what);
            continue;
        }
        assert_eq!(d.versions(), 4, "row: {what}: and the agent's is kept");
        assert_eq!(d.file(), SAVED, "row: {what}: the save is the current one");
        assert_eq!(d.state(), DiskState::Clean, "row: {what}: in step");
        assert_eq!(d.beside(), 2, "row: {what}: one copy of the agent's beside");
    }
    assert_eq!(
        lost, [""; 0],
        "row: the save is in the file after each act, then in a version"
    );
}

/// A host's own save that replaces a file holding a save the kit couldn't record: once it is
/// recorded the file is the doc's again, and nothing waits for the other save any more: the tick
/// writes the doc's next version back when it is due, not up to a minute later. (What the host's
/// save replaces is the host's to look at before it writes.)
#[test]
fn a_hosts_recorded_save_ends_the_wait_for_the_one_it_replaced() {
    let d = stored("stored-ticket");
    let t = d.s.expect_save(d.own, 2, WRITTEN.as_bytes()).unwrap();
    save(&d.path, SAVED);
    // six failed looks: the tick would wait a minute
    for _ in 0..6 {
        let r = no_space(|| d.s.file_changed());
        assert!(
            r.is_err(),
            "control: the other save can't be recorded: {r:?}"
        );
    }
    // (the file not just written: its stat then vouches for what was read)
    save(&d.path, WRITTEN);
    let r = d.s.record_saved(d.own, t).unwrap();
    assert_eq!((r.version, r.changed), (3, true), "control: recorded");
    // a version the tick is to write: made while the host is at another save of its own
    let next = WRITTEN.replace("whole", "again");
    d.s.expect_save(d.own, 3, next.as_bytes()).unwrap();
    let last = WRITTEN.replace("whole", "last");
    let w = d.s.write_bytes(d.own, last.as_bytes(), 3).unwrap();
    assert!(
        !w.written,
        "control: the write-back waits for the host's save"
    );
    d.f.advance(d.f.config.save_ticket_ms);
    let rep = d.f.mgr.tick().unwrap();
    assert!(rep.errors.is_empty(), "control: {:?}", rep.errors);
    assert_eq!(d.file(), last, "row: written by the tick it was due at");
    assert_eq!(d.state(), DiskState::Clean, "row: in step");
}

/// The failure met ten times, with a version of the doc's own in the way (each try then writes a
/// conflict copy first): no conflict copy, blob or version is left by any of them. Plant
/// `conflict-copy-left-behind` caught at "no copy left".
#[test]
fn ten_failed_tries_leave_nothing_behind() {
    let d = stored("stored-ten");
    save(&d.path, SAVED);
    indexed(&d.s);
    let got = failing(|| d.s.run_tool(d.bot, &set("@n:2", "b"), &json()));
    assert_eq!(tool_id(got.unwrap()), None, "control: the agent's version");
    let blobs = || {
        let s = d.f.mgr.stats().unwrap();
        (s.blob_count, s.blob_bytes)
    };
    let before = (d.versions(), blobs());
    for i in 1..=10 {
        d.f.advance(60_000);
        let rep = failing(|| d.f.mgr.tick()).unwrap();
        assert_eq!(d.file(), SAVED, "row: the save is in the file, try {i}");
        assert_eq!(rep.errors.len(), 1, "control: try {i} was made and failed");
        assert_eq!(d.beside(), 1, "row: no copy left by try {i}");
        assert_eq!((d.versions(), blobs()), before, "row: nor anything, {i}");
    }
    d.f.advance(60_000);
    d.f.mgr.tick().unwrap();
    assert!(d.recorded(), "row: then the save is in a version");
    assert_eq!((d.versions(), d.beside()), (before.0 + 1, 2), "row: once");
}

/// The disk full but healthy: the person's save fit, the kit's own copy of it doesn't. One look
/// fails so, the file's stat an hour old; then there is space again, and the agent writes. The
/// person's save is in a version, the agent's write goes through, and nothing was restarted. Red
/// as it was: one passing error was enough, the write went over the save.
#[test]
fn a_full_disk_then_space_again_keeps_the_save() {
    let d = stored("stored-full");
    save(&d.path, SAVED);
    let held = files(&d.f.dir.join("blobs"));
    let r = no_space(|| d.s.check_disk());
    assert_eq!(id(r.map(|_| ())).as_deref(), Some("MPC-E410"), "control");
    let left = files(&d.f.dir.join("blobs"));
    assert_eq!(left, held, "row: nothing half-written stays");
    indexed(&d.s);
    let wrote = d.verb("after");
    assert!(
        d.recorded(),
        "row: the save is in a version; the file now: {}",
        d.file()
    );
    assert_eq!(wrote, None, "row: the agent's next write goes through");
    let file = d.file();
    assert!(
        file.contains("a person's") && file.contains("after"),
        "row: the agent's verb ran on the save: {file}"
    );
}

/// Every file under `dir`.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        match p.is_dir() {
            true => all.extend(files(&p)),
            false => all.push(p),
        }
    }
    all.sort();
    all
}

/// A save made while the doc wasn't loaded: the open that meets it fails, the next one finds the
/// doc loaded and gets in, as before. Its writes are refused while the save can't be recorded, and
/// the first after that takes the save in. Red as it was: the write went over it.
#[test]
fn a_save_made_while_the_doc_was_closed_is_kept_too() {
    let mut d = stored("stored-closed");
    assert!(d.f.mgr.close(&d.k, "row").unwrap(), "control: closed");
    save(&d.path, SAVED);
    let open = |d: &Stored| open_stored(&d.f, &d.k, &d.path);
    let first = failing(|| open(&d)).map(|_| ());
    assert_eq!(
        id(first).as_deref(),
        Some("MPC-E501"),
        "row: the first open"
    );
    d.s = failing(|| open(&d)).expect("row: the second open gets in");
    failing(|| d.join());
    let r = failing(|| d.s.write_bytes(d.bot, WRITTEN.as_bytes(), 2));
    assert_eq!(d.file(), SAVED, "row: the save is in the file");
    assert_eq!(
        id(r.map(|_| ())).as_deref(),
        Some("MPC-E501"),
        "row: refused"
    );
    d.s.flush(d.own).unwrap();
    assert!(d.recorded(), "row: then the save is in a version");
    assert_eq!(d.file(), SAVED, "row: and the current one");
}

/// No fault at all: a file type that merges, and a merge over the size limit. The app opened
/// version 1, the agent's verb made the doc longer, and the person's save, within the limit itself,
/// makes the merge too long. Whatever the kit does with the merge, the agent's next write doesn't
/// lose the save: it is in the file, or in a version. Red as it was.
#[test]
fn a_merge_over_the_limit_never_loses_the_save() {
    let (d, theirs) = over_the_limit("stored-over");
    let _ = d.s.check_disk();
    indexed(&d.s);
    let _ = d.s.run_tool(d.bot, &set("@n:3", "next"), &json()).unwrap();
    let _ = d.s.flush(d.own);
    let kept =
        d.s.versions(d.own)
            .unwrap()
            .into_iter()
            .any(|(_, v)| v.reason == BlobReason::External && v.size == theirs.len() as u64);
    assert!(
        kept || d.file() == theirs,
        "row: the save is in the file or in a version: {}",
        d.file()
    );
}

/// A merge over the size limit counts as no merge, and the kit does what it does then: the
/// person's save is a version and stays in the file under its own name, the agent's version stays a
/// version and is the conflict copy beside it, and the host is told once (`BlobConflict`). Ten
/// more looks change nothing, and the agent's next write goes through on the save. Plant
/// `merge-over-the-limit-fails` (as it was) caught at "taken in, both kept".
#[test]
fn a_merge_over_the_limit_keeps_both() {
    let (d, theirs) = over_the_limit("stored-both");
    let ours = {
        let mut b = String::new();
        let mut r = d.s.read(d.own).unwrap().reader;
        std::io::Read::read_to_string(&mut r, &mut b).unwrap();
        b
    };
    let look = d.s.check_disk();
    let Ok(DiskCheck::Conflict {
        version,
        kept,
        copy,
    }) = &look
    else {
        panic!("row: taken in, both kept: {look:?}");
    };
    assert_eq!((*version, *kept), (3, 2), "row: the save after the agent's");
    let copy = copy.as_ref().expect("row: a copy beside the file");
    let on_disk = || {
        assert_eq!(d.file(), theirs, "row: the save, under the file's name");
        assert_eq!(read(copy), ours, "row: the agent's version, the copy");
        assert_eq!((d.beside(), d.versions()), (2, 3), "row: nothing more");
        let ev = d.f.host.events.lock().unwrap();
        let told = |e: &&AuditEvent| matches!(e, AuditEvent::BlobConflict { .. });
        assert_eq!(ev.iter().filter(told).count(), 1, "row: told once");
    };
    on_disk();
    for _ in 0..10 {
        d.f.advance(5_000);
        let rep = d.f.mgr.tick().unwrap();
        assert!(rep.errors.is_empty(), "row: no error: {:?}", rep.errors);
        assert_eq!(d.s.file_changed(), Ok(DiskCheck::Unchanged), "row: a look");
        on_disk();
    }
    indexed(&d.s);
    let o = d.s.run_tool(d.bot, &set("@n:3", "next"), &json()).unwrap();
    assert_eq!(tool_id(o), None, "row: the agent's next write goes through");
    assert_eq!(d.file(), theirs.replace("window|-", "window|next"), "row");
}

/// A doc of a type that merges, its blobs at most [`LIMIT`] bytes: the app opened version 1, the
/// agent's version 2 is in the file and then the person's save, whose merge with it is too long.
fn over_the_limit(tag: &str) -> (Stored, String) {
    let f = fx_limited(tag, LIMIT);
    let k = key("a.idx");
    let path = f.file("a.idx");
    fs::write(&path, V1).unwrap();
    let merging = Arc::new(index_pack::IxPack {
        merge: true,
        line_merge: true,
        verbs: index_pack::BASE_SET,
        ..index_pack::IxPack::default()
    });
    let s = f.mgr.open_blob_file(merging, &k, &path, &f.dir.join("ws"));
    let d = joined(f, k, path, s.unwrap());
    d.s.note_opened(d.own, OpenedAt::FileNow).unwrap();
    let long = "x".repeat(LIMIT as usize - V1.len() - 50);
    let o = d.s.run_tool(d.bot, &set("@n:2", &long), &json()).unwrap();
    assert_eq!(tool_id(o), None, "control: the agent's version");
    d.f.advance(20_000);
    d.f.mgr.tick().unwrap();
    assert!(d.file().contains(&long), "control: in the file");
    let theirs = V1.replace("wall|-", &format!("wall|{}", "y".repeat(100)));
    assert!(
        (theirs.len() as u64) < LIMIT && (theirs.len() + long.len()) as u64 > LIMIT,
        "control: the save is within the limit, the merge over it"
    );
    save(&d.path, &theirs);
    (d, theirs)
}

const LIMIT: u64 = 600;

/// [`fx_blobs`] with blobs of at most `max` bytes.
fn fx_limited(tag: &str, max: u64) -> Fx {
    let mut f = fx(tag, config(false));
    let h = f.host.clone();
    let clock = Arc::new(move || h.now_ms());
    let conf = crate::blob::BlobConfig {
        max_blob_bytes: max,
        ..crate::blob::BlobConfig::default()
    };
    let b = crate::blob::BlobStore::open(f.store.clone(), f.dir.join("blobs"), conf, clock);
    f.mgr = manager(&f.store, &f.host, f.config.clone()).with_blob_store(Arc::new(b.unwrap()));
    f
}

/// What an agent and a person are told, word for word, and the result an agent gets as data: the
/// failure's own id, as before, and why, that nothing was written over the save, and what to do.
#[test]
fn a_refused_write_says_why_and_what_to_do() {
    for (at, full, refused_with) in FAULTS {
        let d = stored("stored-text");
        save(&d.path, SAVED);
        full(&mut || assert!(d.s.check_disk().is_err(), "control: {at}"));
        let (mut e, mut o) = (None, None);
        full(&mut || {
            e = d.s.write_bytes(d.bot, WRITTEN.as_bytes(), 2).err();
            o = Some(d.s.run_tool(d.bot, &set("@n:2", "b"), &json()).unwrap());
        });
        let (e, o) = (e.expect("row: refused"), o.expect("a result"));
        let want = match at {
            "its copy" => format!(
                "disk: {}",
                SAID.replace("I/O error", "blob i/o: writing the blob")
            ),
            _ => format!("store: {SAID}"),
        };
        assert_eq!(e.to_string(), want, "row: full at {at}: the message");
        let err = refused(&o).expect("row: refused");
        let is = |k: &str| err.get(k).and_then(Value::as_str);
        assert_eq!(is("id"), Some(refused_with), "row: full at {at}");
        assert_eq!(is("message"), Some(&*want), "row: the same as data");
        let whole = o.result().unwrap().to_json();
        println!(
            "UNRECORDED-JSON stored, full at {at}, exit {}: {whole}",
            o.exit
        );
        println!("UNRECORDED-TEXT stored, full at {at}: {e}");
        println!("UNRECORDED-TEXT next: {}", e.report().next());
        let root = d.f.dir.to_string_lossy().into_owned();
        assert!(!whole.contains(&root), "row: no path in it");
    }
}

// ---------------------------------------------------------------------------------------------
// A live doc

const SAVE: &str = "keep\none\nsaved\n";
const BOTH: &str = "mine\nkeep\none\nsaved\n";

/// A doc on `col`'s engine written back (`keep`, `one`), then the person's save in its file, and
/// changes of the doc's own to write (`mine`).
fn live(tag: &str, col: Col) -> (Fx, Arc<Session>, ConnId, PathBuf) {
    let f = fx(tag, config(true));
    let path = f.file("a.md");
    fs::write(&path, "keep\n").unwrap();
    let s = f.make_file(&key("a.md"), "a.md", col);
    let own = s.join(person("own"), Stay::Held).unwrap().conn;
    edit(&s, own, vec![ins(5, "one\n")]);
    s.flush(own).unwrap();
    edit(&s, own, vec![ins(0, "mine\n")]);
    save(&path, SAVE);
    (f, s, own, path)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// A merge that fails, a purge, then a write-back: the save survives, merged by whatever looks at
/// the file next (a flush, a tick, the doc's next load). On both engines. Plant
/// `purge-names-any-bytes` (as it was) caught at "the save survives the purge".
#[test]
fn a_purge_never_takes_an_unmerged_save_for_the_synced_bytes() {
    let mut exercised = 0;
    for (col, next) in cols()
        .into_iter()
        .flat_map(|c| ["a flush", "a tick", "a restart"].map(|n| (c, n)))
    {
        let (mut f, s, own, path) = live("live-purge", col);
        let r = failing(|| {
            let _ = s.file_changed();
            s.purge(own, PurgeRequest::new(PurgeScope::History))
        });
        assert!(r.is_ok(), "control: {col:?}: the purge runs: {:?}", r.err());
        assert_eq!(read(&path), SAVE, "control: {col:?}: the file as saved");
        match next {
            "a flush" => drop(s.flush(own).unwrap()),
            "a tick" => {
                f.advance(10_000);
                f.mgr.tick().unwrap();
            }
            _ => {
                drop(s);
                let c = f.config.clone();
                f.restart(c);
                let s = f.open_file(&key("a.md"), "a.md", &OpenOptions::new());
                let c = s.join(person("own"), Stay::Held).unwrap().conn;
                s.flush(c).unwrap();
            }
        }
        assert_eq!(
            read(&path),
            BOTH,
            "row: {col:?}: {next}: the save survives the purge"
        );
        exercised += 1;
    }
    assert_eq!(exercised, 3 * cols().len(), "control: every case ran");
}

/// The same for a file saved as something the doc can't hold (not text): declined, then a purge.
/// The purge doesn't make it the synced bytes: the doc stays declined, and the file is never
/// written. Red as it was: the next look took the file for the synced one, the doc went on, and
/// its next write-back went over the person's file.
#[test]
fn a_purge_never_takes_a_declined_file_for_the_synced_bytes() {
    let binary = [0xff, 0xfe, 0x00, 0x41, 0x00];
    for col in cols() {
        let (f, s, own, path) = live("live-declined", col);
        fs::write(&path, binary).unwrap();
        s.file_changed().unwrap();
        let declined = |s: &Session| s.status().unwrap().declined.is_some();
        assert!(declined(&s), "control: {col:?}: the file is declined");
        let r = s.purge(own, PurgeRequest::new(PurgeScope::History));
        assert!(r.is_ok(), "control: {col:?}: the purge runs: {:?}", r.err());
        let _ = s.file_changed();
        f.advance(10_000);
        f.mgr.tick().unwrap();
        let _ = s.flush(own);
        assert_eq!(
            fs::read(&path).unwrap(),
            binary,
            "row: {col:?}: the person's file is never written over"
        );
        assert!(declined(&s), "row: {col:?}: and the doc stays declined");
    }
}

/// With no purge, a live doc's write-back never goes over a save whose merge failed, however often
/// and whatever asks: it reads the file each time. Ten failures leave no version and no change
/// behind. A flush gives the store's own error, as before; then the next one merges the save and writes both, with
/// nothing restarted. (Green as it was.)
#[test]
fn a_live_docs_write_back_never_goes_over_an_unmerged_save() {
    let mut exercised = 0;
    for col in cols() {
        let (f, s, own, path) = live("live-plain", col);
        let held = |s: &Session| (s.versions(own).unwrap().len(), s.read(own).unwrap().version);
        let mut before = None;
        for i in 1..=10 {
            f.advance(10_000);
            let e = failing(|| {
                let _ = f.mgr.tick().unwrap();
                let _ = s.check_disk();
                let _ = s.file_changed();
                s.flush(own).unwrap_err()
            });
            assert_eq!(read(&path), SAVE, "row: {col:?}: try {i}");
            let said = "No space left on device";
            assert!(e.to_string().contains(said), "row: {col:?}: {e}");
            let now = held(&s);
            assert_eq!(*before.get_or_insert(now), now, "row: {col:?}: try {i}");
        }
        let e = failing(|| s.flush(own)).unwrap_err();
        println!("UNRECORDED-JSON live {}", e.report().to_json());
        s.flush(own).unwrap();
        assert_eq!(text(&s, own), BOTH, "row: {col:?}: the save is merged");
        assert_eq!(read(&path), BOTH, "row: {col:?}: and the file holds both");
        let vs = s.versions(own).unwrap();
        assert!(
            vs.iter()
                .any(|v| v.reason == crate::store::VersionReason::External),
            "row: {col:?}: the save is in a version"
        );
        exercised += 1;
    }
    assert_eq!(exercised, cols().len(), "control: every engine ran");
}

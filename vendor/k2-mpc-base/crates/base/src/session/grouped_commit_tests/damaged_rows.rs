//! One doc's damaged rows never keep another doc, or the store, shut: a table over every kind of
//! row a doc has (`store/damage.rs`: every table a doc has rows in, and its rows in `meta`).
//!
//! One store with two live text docs and two stored file-type docs, each in a file, that have
//! lived: a person on many connections, an agent for that person, a compaction and changes after
//! it, an undo, a revert, a comment, a save from outside. Each case takes a copy of the store's
//! file, damages one doc's rows of one kind in it, and opens it: a copy taken while it was open
//! with grouped commits (a killed process: the open is a recovery), and one taken after a clean
//! close, opened as any host opens it. Then:
//! - the store opens, that time and the next;
//! - every other doc loads and takes a change, each with a version past the one before it, and
//!   after a stop at or past the floor the store held: one no killed process can have given out;
//! - the damaged one answers for itself: it works, and its file holds what it held and the change,
//!   or it refuses with an error id of the kit's and its file isn't touched.
//!
//! Two kinds of damage: bytes no kit wrote, and a row with more after it, as a later kit may write
//! it. A table these docs have no rows in gets one no kit wrote. And keys in `meta` this kit
//! doesn't know are left as they are, after which the doc they name still takes a change.
//!
//! Plants (`MPC_BETA_PLANT`), one for each place an open reads such a row, each caught at "the store
//! opens": `damaged-doc-shuts-the-store`, `damaged-snapshot-shuts-the-store`,
//! `damaged-version-shuts-the-store`, `damaged-removal-shuts-the-store`,
//! `unread-floor-shuts-the-store`, `unread-mark-shuts-the-store`; and at "the doc it names":
//! `unread-mark-shuts-the-doc`. And `skipped-doc-loads` at "given out twice",
//! `newest-not-from-changes`, `unread-clock-refuses-the-catch-up`,
//! `unread-run-refuses-the-catch-up` and `unread-run-stops-the-compaction` at their own rows.

use super::*;
use crate::annot::{NewAnchor, NewComment};
use crate::store::damage::{clear, damage, doc_tables, meta_row, meta_rows, put_meta, How};
use crate::store::{DocId, LoggedCall, VerbLog};

const BAD: &str = "bad";
const GOOD: &str = "good";
const DAY: u64 = 25 * 3_600_000;

/// Tables left out, and why.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "native_records",
        "a native doc's: a store with any is refused whole unless it says it has native docs",
    ),
    ("native_gens", "as `native_records`"),
    (
        "engine_switch",
        "a switch's whole other copy of a doc, which the switch's own rows damage",
    ),
];

/// Tables a doc may refuse over, and why. Over any other it takes a change.
const MAY_REFUSE: &[(&str, &str)] = &[
    ("docs", "what the doc is"),
    ("snapshots", "its content"),
    ("updates", "its content"),
    ("blob_versions", "its content"),
    (
        "sync",
        "what its file held: without it a person's save can't be told from the kit's own",
    ),
    ("blob_sync", "as `sync`"),
    (
        "doc_keys",
        "the key its tags were made with: a new one would match none of them",
    ),
    (
        "versions",
        "its saved versions: the newest is read at a load",
    ),
    (
        "provenance",
        "which text a restored one was: a change that meets it (it reads without)",
    ),
    (
        "revert_stats",
        "how many revert records it has: a change adds to it (it reads without)",
    ),
];

type Said<T> = std::result::Result<T, String>;

/// A refusal as this table shows it: where, the kit's id, the words.
fn say(at: &str) -> impl Fn(SessionError) -> String + '_ {
    move |e| format!("{at}: {} {e}", e.report().id())
}

struct Made {
    d: PathBuf,
    h: Arc<H>,
    /// The store as a killed process left it, and as a clean close did.
    killed: PathBuf,
    closed: PathBuf,
    /// The damaged ones: the text doc, the stored one, and a writer of the text doc.
    text: DocId,
    stored: DocId,
    writer: crate::ClientId,
    /// Each doc's last version before the stop, and the floor the store held then: the killed
    /// process may have given out any version before it (`seq_floor.rs`).
    given: Vec<(&'static str, bool, u64, u64)>,
}

impl Made {
    /// A version made after the stop that the killed process may have given out.
    fn twice(&self, name: &str, stored: bool, made: u64) -> Option<String> {
        let mut of = self.given.iter();
        let (_, _, _, floor) = of.find(|g| g.0 == name && g.1 == stored).unwrap();
        (made < *floor).then(|| {
            format!(
                "{name}, stored {stored}: version {made} given out twice, the floor was {floor}"
            )
        })
    }

    fn file(&self, name: &str) -> PathBuf {
        self.d.join("ws").join(name)
    }
}

const FILES: [&str; 4] = ["bad.md", "good.md", "bad.idx", "good.idx"];
/// Each doc, whether it is a stored one, and the space its versions are in (`seq_floor.rs`).
const DOCS: [(&str, bool, &str); 4] = [
    (GOOD, false, "seq"),
    (GOOD, true, "blob"),
    (BAD, true, "blob"),
    (BAD, false, "seq"),
];

fn ix() -> Arc<index_pack::IxPack> {
    Arc::new(index_pack::IxPack {
        verbs: index_pack::BASE_SET,
        line_merge: true,
        merge: true,
        verb_log: true,
        ..index_pack::IxPack::default()
    })
}

struct Opened {
    ws: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
}

/// A manager over the store at `path`, opened with `settings`.
fn open(m: &Made, path: &Path, settings: StoreSettings) -> Said<Opened> {
    use crate::blob::{BlobConfig, BlobStore};
    let store = DocStore::open_with(path, settings).map_err(|e| e.to_string())?;
    let store = Arc::new(store);
    let mut c = config();
    c.compact_entries = 5;
    c.record_author_kinds = true;
    let hc = m.h.clone();
    let blobs = BlobStore::open(
        store.clone(),
        m.d.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || hc.now.load(Ordering::SeqCst)),
    );
    let blobs = Arc::new(blobs.map_err(|e| format!("its blobs: {e}"))?);
    let mgr = manager_with(&store, &m.h, c).with_blob_store(blobs);
    Ok(Opened {
        ws: m.d.join("ws"),
        store,
        mgr,
    })
}

fn ada() -> Participant {
    Participant::new("ada", "Ada", "#123456", ParticipantKind::Person, "tab")
}

fn bot_for_ada() -> Participant {
    Participant::new("bot", "Bot", "#654321", ParticipantKind::Agent, "cli").on_behalf_of("ada")
}

fn at_end(text: &str, more: &str) -> Vec<Edit> {
    let (start, end) = (text.len(), text.len());
    let insert = more.into();
    vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk { start, end, insert }],
    }]
}

impl Opened {
    /// Doc `name`, loaded, with one change more, in its file too: the change's version.
    fn change(&self, name: &str, stored: bool) -> Said<u64> {
        match stored {
            false => self.change_text(name),
            true => self.change_stored(name),
        }
    }

    fn text(&self, name: &str) -> Said<Arc<Session>> {
        let (k, file) = (
            key(&format!("{name}.md")),
            self.ws.join(format!("{name}.md")),
        );
        let s = self.mgr.open_file(Arc::new(MD), &k, &file, &self.ws);
        s.map_err(say("open"))
    }

    fn stored(&self, name: &str) -> Said<Arc<BlobSession>> {
        let (k, file) = (
            key(&format!("{name}.idx")),
            self.ws.join(format!("{name}.idx")),
        );
        let s = self.mgr.open_blob_file(ix(), &k, &file, &self.ws);
        s.map_err(say("open"))
    }

    fn change_text(&self, name: &str) -> Said<u64> {
        let s = self.text(name)?;
        let o = JoinOptions::new().device("ada");
        let j = s.join_with(ada(), Stay::Held, &o).map_err(say("join"))?;
        let now = s.read(j.conn).map_err(say("read"))?;
        let more = at_end(&now.text_by_root[0].1, "more\n");
        let r = s.edit(j.conn, more, None).map_err(say("edit"))?;
        if r.version <= now.version {
            return Err(format!("version {} after {}", r.version, now.version));
        }
        s.flush(j.conn).map_err(say("write"))?;
        s.leave(j.conn).map_err(say("leave"))?;
        Ok(r.version)
    }

    fn change_stored(&self, name: &str) -> Said<u64> {
        let s = self.stored(name)?;
        let bot = Participant::new("bot", "Bot", "#654321", ParticipantKind::Agent, "cli");
        let c = s.join(bot, Stay::Held).map_err(say("join"))?.conn;
        let v = s.status().map_err(say("status"))?.version;
        if let Some(j) = s.index_job(None).map_err(say("index"))? {
            j.run().map_err(|e| format!("index: {e:?}"))?;
        }
        let note = format!("n{v}");
        let argv = ["part", "set", "@n:3", "note", &note].map(str::to_owned);
        let opts = crate::tools::ToolOptions::new();
        let out = s.run_tool(c, &argv, &opts);
        let out = out.map_err(|e| format!("verb: {e:?}"))?;
        let Some(made) = out.version_made().filter(|_| out.exit == 0) else {
            return Err(format!("verb: exit {}: {}", out.exit, out.stderr_summary));
        };
        if made <= v {
            return Err(format!("version {made} after {v}"));
        }
        // its verb log, as a host records it
        let nodes = || vec!["@n:3".to_owned()];
        let call = LoggedCall::new(argv.to_vec(), nodes(), nodes());
        let log = VerbLog::new(None, v, vec![call]);
        s.record_verb_log(c, made, &log).map_err(say("log"))?;
        s.flush(c).map_err(say("write"))?;
        s.leave(c).map_err(say("leave"))?;
        Ok(made)
    }

    /// What a doc that has lived holds besides its changes.
    fn live_a_little(&self, name: &str) {
        let s = self.text(name).unwrap();
        let o = JoinOptions::new().device("ada");
        let j = s.join_with(ada(), Stay::Held, &o).unwrap().conn;
        let bot = s.join(bot_for_ada(), Stay::Held).unwrap().conn;
        let text = |c| s.read(c).unwrap().text_by_root[0].1.clone();
        s.edit(bot, at_end(&text(bot), "the agent's\n"), None)
            .unwrap();
        let cut = Hunk {
            start: 0,
            end: 6,
            insert: String::new(),
        };
        let root = ROOT.into();
        let hunks = vec![cut];
        let cut = s.edit(j, vec![Edit::Text { root, hunks }], None).unwrap();
        s.undo(j, 1).unwrap();
        let more = s.edit(j, at_end(&text(j), "reverted\n"), None).unwrap();
        assert!(more.version > cut.version);
        s.revert(j, more.version, false).unwrap();
        s.flush(j).unwrap();
        let file = self.ws.join(format!("{name}.md"));
        let now = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{now}from outside\n")).unwrap();
        s.file_changed().unwrap();
        s.leave(j).unwrap();
        s.leave(bot).unwrap();

        let s = self.stored(name).unwrap();
        indexed(&s);
        let bot = s.join(bot_for_ada(), Stay::Held).unwrap().conn;
        let (err, _, _) = blob_call(&s, bot, &["part", "set", "@n:2", "note", "for-ada"]);
        assert_eq!(err, None, "control: {name}");
        indexed(&s);
        let why = NewComment::new(NewAnchor::node("@n:3", None), "why?");
        s.comment(bot, why).unwrap();
        s.flush(bot).unwrap();
        let file = self.ws.join(format!("{name}.idx"));
        let now = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, now.replace("|wall|", "|wall2|")).unwrap();
        s.file_changed().unwrap();
        s.leave(bot).unwrap();
    }

    fn close(self) -> Said<()> {
        self.mgr.tick().map_err(say("the tick"))?;
        let closed = self.mgr.release();
        closed.map_err(say("the store closes"))
    }
}

fn make() -> Made {
    let d = dir("damaged");
    let mut m = Made {
        killed: d.join("killed.redb"),
        closed: d.join("closed.redb"),
        h: host(1_000_000),
        d,
        text: 0,
        stored: 0,
        writer: 0,
        given: Vec::new(),
    };
    let path = m.d.join("docs.redb");
    for n in FILES {
        let start = if n.ends_with(".md") { "start\n" } else { IDX };
        std::fs::write(m.file(n), start).unwrap();
    }
    let o = open(&m, &path, grouped()).unwrap();
    for n in [BAD, GOOD] {
        for i in 0..6 {
            if i == 3 {
                o.live_a_little(n);
            }
            // a day apart, so the person's next connection is given the writer again
            // (`store/lives.rs`)
            m.h.now.fetch_add(DAY, Ordering::SeqCst);
            o.change(n, false).unwrap();
            o.change(n, true).unwrap();
        }
    }
    m.text = o.store.find(&key("bad.md")).unwrap().unwrap();
    m.stored = o.store.find(&key("bad.idx")).unwrap().unwrap();
    m.writer = o.store.person_writers(m.text).unwrap()[0].0;
    // some changes after the last compaction
    while !(2..4).contains(&o.store.log_size(m.text).unwrap().0) {
        o.change(BAD, false).unwrap();
    }
    for (n, stored, space) in DOCS {
        let last = o.change(n, stored).unwrap();
        let id = if stored {
            format!("{n}.idx")
        } else {
            format!("{n}.md")
        };
        let id = o.store.find(&key(&id)).unwrap().unwrap();
        m.given.push((n, stored, last, 0));
        o.store.flush().unwrap();
        std::fs::copy(&path, &m.killed).unwrap();
        let floor = meta_row(&m.killed, &format!("{space}_floor/{id:020}"));
        let floor = floor.expect("control: a floor");
        assert!(
            floor > last + 1,
            "control: {n}, stored {stored}: {floor}, {last}"
        );
        m.given.last_mut().unwrap().3 = floor;
    }
    o.close().unwrap();
    std::fs::copy(&path, &m.closed).unwrap();
    for n in FILES {
        std::fs::copy(m.file(n), m.d.join(n)).unwrap();
    }
    m
}

/// What the damaged doc's file may hold now: what it held when the doc refused, and that with the
/// change when it took it.
fn file_wrong(before: &str, now: &str, stored: bool, works: bool) -> Option<String> {
    let ok = match (works, stored) {
        (false, _) => now == before,
        (true, false) => now == format!("{before}more\n"),
        // one node's note
        (true, true) => {
            let others = |t: &str| -> Vec<String> {
                let l = t.lines().filter(|l| !l.starts_with("@n:3|"));
                l.map(str::to_owned).collect()
            };
            others(now) == others(before) && now.lines().count() == before.lines().count()
        }
    };
    (!ok).then(|| format!("its file: {now:?}, from {before:?}"))
}

/// One case: the damage done to a copy of the store, the copy opened, and each doc asked. What the
/// damaged doc said; what isn't as it should be.
fn case(
    m: &Made,
    how_opened: &str,
    hurt: &dyn Fn(&Path),
    bad_stored: bool,
    must_work: bool,
) -> (String, Vec<String>) {
    let (from, settings) = match how_opened {
        "after a stop" => (&m.killed, grouped()),
        _ => (&m.closed, StoreSettings::DEFAULT),
    };
    let copy = m.d.join("case.redb");
    std::fs::copy(from, &copy).unwrap();
    for n in FILES {
        std::fs::copy(m.d.join(n), m.file(n)).unwrap();
    }
    let file = m.file(if bad_stored { "bad.idx" } else { "bad.md" });
    let held = || std::fs::read_to_string(&file).unwrap();
    hurt(&copy);
    let o = match open(m, &copy, settings) {
        Ok(o) => o,
        Err(e) => return (String::new(), vec![format!("the store opens: {e}")]),
    };
    let mut wrong = Vec::new();
    let twice = |name: &str, stored: bool, made: &Said<u64>| {
        let made = made
            .as_ref()
            .ok()
            .filter(|_| how_opened == "after a stop")?;
        m.twice(name, stored, *made)
    };
    for (name, stored) in [(GOOD, false), (GOOD, true), (BAD, !bad_stored)] {
        let made = o.change(name, stored);
        wrong.extend(twice(name, stored, &made));
        if let Err(e) = made {
            wrong.push(format!("another doc ({name}, stored {stored}): {e}"));
        }
    }
    let before = held();
    let own = o.change(BAD, bad_stored);
    wrong.extend(twice(BAD, bad_stored, &own));
    match &own {
        Err(e) if must_work => wrong.push(format!("the doc it names: {e}")),
        Err(e) if !e.contains(": MPC-E") => wrong.push(format!("no id of the kit's: {e}")),
        _ => {}
    }
    if let Err(e) = o.close() {
        wrong.push(e);
    }
    wrong.extend(file_wrong(&before, &held(), bad_stored, own.is_ok()));
    // and once more, as the next start does
    match open(m, &copy, settings) {
        Ok(o) => {
            if let Err(e) = o.change(GOOD, false) {
                wrong.push(format!("another doc, at the next open: {e}"));
            }
            let before = held();
            let again = o.change(BAD, bad_stored);
            wrong.extend(twice(BAD, bad_stored, &again).map(|w| format!("the next time: {w}")));
            if let Err(e) = o.close() {
                wrong.push(format!("the next time: {e}"));
            }
            wrong.extend(file_wrong(&before, &held(), bad_stored, again.is_ok()));
        }
        Err(e) => wrong.push(format!("the store opens, the next time: {e}")),
    }
    (own.err().unwrap_or_else(|| "works".into()), wrong)
}

const HOW_OPENED: [&str; 2] = ["after a stop", "after a close"];

/// The table.
#[test]
fn one_docs_damaged_rows_keep_no_other_doc_shut() {
    let m = make();
    let (mut wrong, mut put) = (Vec::new(), Vec::new());
    let mut cases = 0;
    for table in doc_tables() {
        if let Some((t, why)) = LEFT_OUT.iter().find(|(t, _)| *t == table) {
            println!("DAMAGED | {t} | left out: {why} | []");
            continue;
        }
        for (id, stored) in [(m.text, false), (m.stored, true)] {
            // whether the doc has rows there
            let probe = m.d.join("probe.redb");
            std::fs::copy(&m.killed, &probe).unwrap();
            let own_rows = damage(&probe, &table, id, How::Garbage);
            if own_rows == 0 {
                put.push(format!(
                    "{table} ({})",
                    if stored { "stored" } else { "text" }
                ));
            }
            let hows: &[How] = match own_rows {
                0 => &[How::Garbage],
                _ => &[How::Garbage, How::Longer],
            };
            for how in hows {
                for opened in HOW_OPENED {
                    cases += 1;
                    let hurt = |p: &Path| {
                        damage(p, &table, id, *how);
                    };
                    let must_work = own_rows == 0 || !MAY_REFUSE.iter().any(|(t, _)| *t == table);
                    let (own, bad) = case(&m, opened, &hurt, stored, must_work);
                    let rows = if own_rows == 0 {
                        "put there"
                    } else {
                        "its own"
                    };
                    let what = format!("{table} ({rows}), {how:?}, stored {stored}, {opened}");
                    println!("DAMAGED | {what} | the doc itself: {own} | {bad:?}");
                    wrong.extend(bad.into_iter().map(|b| format!("{what}: {b}")));
                }
            }
        }
    }
    println!("DAMAGED | {cases} cases | no rows of its own, one put there: {put:?} | []");
    let lived = [
        "docs (text)",
        "docs (stored)",
        "snapshots (text)",
        "updates (text)",
        "sync (text)",
        "clients (text)",
        "client_kinds (text)",
        "versions (text)",
        "approvals (text)",
        "changes (text)",
        "reverts (text)",
        "provenance (text)",
        "change_clocks (text)",
        "doc_keys (text)",
        "blob_versions (stored)",
        "blob_sync (stored)",
        "blob_approvals (stored)",
        "blob_verb_logs (stored)",
        "annot_threads (stored)",
    ];
    for kind in lived {
        assert!(!put.iter().any(|p| p == kind), "control: {kind}: its own");
    }
    // one line: the plants are told apart by it
    assert!(wrong.is_empty(), "row: {wrong:?}");
    let _ = std::fs::remove_dir_all(&m.d);
}

/// Keys in `meta` this kit doesn't know, about one doc or none: left as they are, and the doc they
/// name works.
#[test]
fn keys_of_a_later_kit_keep_nothing_shut() {
    let m = make();
    let (id, stored, w) = (m.text, m.stored, m.writer);
    let keys = [
        "a/later/kit".to_owned(),
        "seq_floor/later".to_owned(),
        format!("seq_floor/{id:020}/more"),
        "blob_floor/later".to_owned(),
        format!("blob_floor/{stored:020}/more"),
        format!("seq_lost/{id:020}/later"),
        format!("seq_lost/{id:020}/{:020}/more", 2),
        format!("blob_lost/{stored:020}/later"),
        "life/later".to_owned(),
        "life/later/x".to_owned(),
        format!("life/{id:020}"),
        format!("life/{id:020}x/{w:020}/{:020}", 2),
        format!("life/{id:020}/later"),
        format!("life/{id:020}/7/8"),
        format!("life/{id:020}/{w:020}"),
        format!("life/{id:020}/{w:020}/later"),
        format!("life/{id:020}/{w:020}/{:020}/more", 2),
        format!("life/{id:020}/run/later"),
        format!("life/{id:020}/run/{:020}/more", 2),
        format!("life/{:020}/{w:020}/later", u64::MAX),
    ];
    let mut wrong = Vec::new();
    for k in &keys {
        for opened in HOW_OPENED {
            for value in [9, u64::MAX] {
                let put = |p: &Path| put_meta(p, k, value);
                let (own, mut bad) = case(&m, opened, &put, k.starts_with("blob_"), true);
                // a doc there isn't takes its rows along (`lives::sweep_in`)
                let gone = k.contains(&u64::MAX.to_string());
                let there = meta_row(&m.d.join("case.redb"), k) == Some(value);
                if there == gone {
                    bad.push(format!("the key is left as it was: {there}"));
                }
                let what = format!("{k} = {value}, {opened}");
                println!("LATER | {what} | the doc it names: {own} | {bad:?}");
                wrong.extend(bad.into_iter().map(|b| format!("{what}: {b}")));
            }
        }
    }
    // one line: the plants are told apart by it
    assert!(wrong.is_empty(), "row: {wrong:?}");
    let _ = std::fs::remove_dir_all(&m.d);
}

/// The numbers one doc has in `meta`, damaged: its floor, a lost range's end, a mark, a run, past
/// any a doc can have. A doc that can't tell which versions it gave out refuses, and no number is
/// ever worked out from one of these: the last there is, plus one, would be a small one again, and
/// old versions would be given out twice. A mark or a run says nothing then, and the doc works.
#[test]
fn a_number_no_doc_can_have_never_starts_its_versions_again() {
    let m = make();
    let (id, stored, w) = (m.text, m.stored, m.writer);
    let floors = [
        (format!("seq_floor/{id:020}"), false),
        (format!("seq_lost/{id:020}/{:020}", 2), false),
        (format!("blob_floor/{stored:020}"), true),
        (format!("blob_lost/{stored:020}/{:020}", 2), true),
    ];
    let marks = [
        (format!("life/{id:020}/{w:020}/{:020}", 2), false),
        (format!("life/{id:020}/run/{:020}/{:020}", 2, 9), false),
    ];
    let mut wrong = Vec::new();
    for (i, (k, stored)) in floors.iter().chain(&marks).enumerate() {
        for opened in HOW_OPENED {
            for value in [u64::MAX, u64::MAX - 1, (1 << 53) + 1] {
                let put = |p: &Path| put_meta(p, k, value);
                let (own, bad) = case(&m, opened, &put, *stored, i >= floors.len());
                let what = format!("{k} = {value}, {opened}");
                println!("NUMBER | {what} | the doc itself: {own} | {bad:?}");
                wrong.extend(bad.into_iter().map(|b| format!("{what}: {b}")));
                let refuses = ["a version floor", "a lost range's end"];
                if i < floors.len() && !refuses.iter().any(|r| own.contains(r)) {
                    wrong.push(format!("{what}: the doc refuses: {own}"));
                }
            }
        }
    }
    // one line: the plants are told apart by it
    assert!(wrong.is_empty(), "row: {wrong:?}");
    let _ = std::fs::remove_dir_all(&m.d);
}

/// A recovery that can't read a doc's snapshot asks its log and its changes for its newest version:
/// one it still has a change of is never called lost, so a kit that can read the row again finds
/// every version it had. With no log and no change either, each one before the floor is lost.
/// Plant `newest-not-from-changes`.
#[test]
fn a_version_with_its_change_kept_is_never_called_lost() {
    let m = make();
    let copy = m.d.join("case.redb");
    let of = |g: &&(&str, bool, u64, u64)| g.0 == BAD && !g.1;
    let (_, _, last, floor) = *m.given.iter().find(of).unwrap();
    let lost_in = |cleared: &[&str]| {
        std::fs::copy(&m.killed, &copy).unwrap();
        for t in cleared {
            assert!(clear(&copy, t, m.text) > 0, "control: {t}");
        }
        assert!(
            damage(&copy, "snapshots", m.text, How::Longer) > 0,
            "control"
        );
        let s = DocStore::open_with(&copy, grouped()).expect("row: the store opens");
        assert!(s.recovered().is_some(), "control: a recovery");
        drop(s);
        meta_rows(&copy, &format!("seq_lost/{:020}/", m.text))
    };
    let range = |from: u64| vec![(format!("{from:020}"), floor - 1)];
    // a compaction folded its whole log
    assert_eq!(
        lost_in(&["updates"]),
        range(last + 1),
        "row: after its last change"
    );
    assert_eq!(
        lost_in(&["updates", "changes"]),
        range(1),
        "row: all of them"
    );
    let _ = std::fs::remove_dir_all(&m.d);
}

/// Who made a compacted change is read when a tab that was away asks what it missed, and at each
/// compaction, not at a load. A record of it this kit can't read makes the change nobody's, at
/// most: the tab is told every change, and the doc's log is still folded.
#[test]
fn a_tab_catches_up_whatever_became_of_who_made_a_change() {
    let m = make();
    let (copy, id) = (m.d.join("case.redb"), m.text);
    let run = |rest: String| move |p: &Path| put_meta(p, &format!("life/{id:020}/run/{rest}"), 9);
    let clocks = |how: How| {
        move |p: &Path| assert!(damage(p, "change_clocks", id, how) > 0, "control: clocks")
    };
    let nobody = format!("life/{id:020}/run/{:020}/{:020}", 2, 9);
    type Hurt<'a> = Box<dyn Fn(&Path) + 'a>;
    let cases: [(&str, Hurt); 6] = [
        ("nothing", Box::new(|_| {})),
        ("clocks, garbage", Box::new(clocks(How::Garbage))),
        ("clocks, longer", Box::new(clocks(How::Longer))),
        ("a later kit's run", Box::new(run("later".into()))),
        (
            "a later kit's longer run",
            Box::new(run(format!("{:020}/{:020}/more", 2, 9))),
        ),
        (
            "a run of nobody",
            Box::new(|p| put_meta(p, &nobody, u64::MAX)),
        ),
    ];
    let mut plain = None;
    for (what, hurt) in &cases {
        std::fs::copy(&m.closed, &copy).unwrap();
        for n in FILES {
            std::fs::copy(m.d.join(n), m.file(n)).unwrap();
        }
        hurt(&copy);
        let o = open(&m, &copy, StoreSettings::DEFAULT).expect("row: the store opens");
        let s = o.text(BAD).expect("row: the doc opens");
        let j = s.join(bot_for_ada(), Stay::Held).unwrap().conn;
        let told = s.events_since(j, 1);
        let told = told.unwrap_or_else(|e| panic!("row: {what}: the tab is told: {e}"));
        let told: Vec<_> = told.iter().map(|e| (e.version, e.client)).collect();
        s.leave(j).unwrap();
        drop(s);
        for _ in 0..6 {
            o.change(BAD, false)
                .unwrap_or_else(|e| panic!("row: {what}: {e}"));
        }
        let log = o.store.log_size(id).unwrap().0;
        o.close().unwrap();
        let (was_told, was_log) = plain.get_or_insert_with(|| (told.clone(), log));
        if *what == "nothing" {
            assert!(told.iter().any(|t| t.1 != 0), "control: {told:?}");
            assert!(log < 6, "control: a compaction: {log}");
        }
        assert_eq!(told.len(), was_told.len(), "row: {what}: every change");
        let same = |(a, b): (&(u64, u64), &(u64, u64))| a.0 == b.0 && (a.1 == b.1 || a.1 == 0);
        let right = told.iter().zip(was_told.iter()).all(same);
        assert!(
            right,
            "row: {what}: its own writer or nobody: {told:?}, {was_told:?}"
        );
        assert_eq!(log, *was_log, "row: {what}: the log is folded");
    }
    let _ = std::fs::remove_dir_all(&m.d);
}

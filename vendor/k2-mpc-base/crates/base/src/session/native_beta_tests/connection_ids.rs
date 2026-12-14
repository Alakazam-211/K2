//! A connection's id ([`Joined::wire_id`]): never another connection's, though a person's writer
//! goes from one of their connections to the next (`live/lives.rs`, `store/lives.rs`).
//!
//! What it is for: a tab falls asleep with an edit nobody answered. While it sleeps another
//! connection of the same person is given its writer and types. When the tab comes back it asks
//! what changed, and looks for its own edit by the id it was told. Told the writer, it took the
//! other's changes for its edit, and the person's words were gone. Each row asks what such a tab
//! would take for its own ([`Tab::own`]).
//!
//! Plants (`MPC_BETA_PLANT`), each run alone: `wire-id-is-the-writers` (every connection told the
//! writer, as it was), `life-marks-not-stored` (which connection made a change forgotten at a
//! restart), `life-marks-never-dropped` (a mark for every visit, for good).

use super::*;
use crate::store::Seq;

const HOUR: u64 = 3_600_000;

/// How a host asks for the person's writer again.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    /// With a device key.
    Key,
    /// With none, on a native doc: the store is the device there.
    Store,
}

impl Ask {
    fn opts(self) -> JoinOptions {
        match self {
            Ask::Key => JoinOptions::new().device("ada"),
            Ask::Store => JoinOptions::new(),
        }
    }
}

/// Every way a writer goes to the person's next connection, on each engine.
fn ways() -> Vec<(Col, Ask)> {
    let store = cols().into_iter().filter(|c| c.native());
    let key = cols().into_iter().map(|c| (c, Ask::Key));
    key.chain(store.map(|c| (c, Ask::Store))).collect()
}

/// A tab: what it was told when it joined, and the version it had when its edit went out.
struct Tab {
    j: Joined,
    had: Seq,
}

impl Tab {
    /// The changes in `evs` it takes for its own, as a client does: an edit under its id, after the
    /// version it had.
    fn own(&self, evs: &[ChangeEvent]) -> Vec<Seq> {
        evs.iter()
            .filter(|e| e.kind == ChangeKind::Edit && e.client == self.j.wire_id)
            .filter(|e| e.version > self.had)
            .map(|e| e.version)
            .collect()
    }
}

fn opened(f: &Fx) -> Arc<Session> {
    f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap()
}

fn tab(s: &Session, ask: Ask) -> Tab {
    let j = s.join_with(person("ada"), Stay::Held, &ask.opts()).unwrap();
    let had = j.version;
    Tab { j, had }
}

fn typed(s: &Session, c: ConnId, t: &str) -> Seq {
    edit(s, c, vec![ins(0, t)]).version
}

fn since(s: &Session, v: Seq) -> Vec<ChangeEvent> {
    let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
    let evs = s.events_since(bob, v).unwrap();
    s.leave(bob).unwrap();
    evs
}

fn doc(tag: &str, col: Col) -> (Fx, Arc<Session>) {
    let f = fx(tag, config(true));
    let s = f.make(&key("a.md"), b"# T\n", col);
    (f, s)
}

/// A sleeping tab, its writer handed on past the park, and back: nothing the next holder types is
/// its own, and an edit of its own that landed is. Live, in what `since` answers, and after a
/// restart; for a writer's first connection and for a later one. Plants `wire-id-is-the-writers`
/// (caught at "another's change") and `life-marks-not-stored` (caught at "after a restart").
#[test]
fn a_sleeping_tab_never_takes_the_next_holders_changes_for_its_own() {
    for (col, ask) in ways() {
        for first in [true, false] {
            let what = format!("{col:?} {ask:?}, the writer's first connection {first}");
            let (mut f, s) = doc("sleeper", col);
            if !first {
                let before = tab(&s, ask);
                typed(&s, before.j.conn, "before ");
                s.leave(before.j.conn).unwrap();
                f.advance(25 * HOUR);
            }
            let a = tab(&s, ask);
            assert_eq!(a.j.wire_id == a.j.client, first, "control: {what}");
            let landed = typed(&s, a.j.conn, "landed ");
            s.leave(a.j.conn).unwrap();
            f.advance(25 * HOUR);
            let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
            let live = s.subscribe(bob).unwrap();
            let b = tab(&s, ask);
            assert_eq!(
                b.j.client, a.j.client,
                "control: {what}: its writer went on"
            );
            let next = typed(&s, b.j.conn, "next ");
            let told: Vec<_> = live.try_iter().map(|e| (e.version, e.client)).collect();
            assert_eq!(
                told,
                [(next, b.j.wire_id)],
                "row: {what}: live, the connection's id"
            );
            let evs = since(&s, a.had);
            assert_eq!(
                a.own(&evs),
                [landed],
                "row: {what}: another's change is not its own"
            );
            assert_eq!(b.own(&evs), [next], "row: {what}: the next holder's is");
            drop(s);
            let c = f.config.clone();
            f.restart(c);
            let s = opened(&f);
            let evs = since(&s, a.had);
            assert_eq!(
                a.own(&evs),
                [landed],
                "row: {what}: after a restart, its own"
            );
            assert_eq!(
                b.own(&evs),
                [next],
                "row: {what}: after a restart, the next's"
            );
            // a third connection on the same writer, after the restart
            f.advance(25 * HOUR);
            let t = tab(&s, ask);
            assert_eq!(t.j.client, a.j.client, "control: {what}: and on again");
            let third = typed(&s, t.j.conn, "third ");
            let evs = since(&s, a.had);
            assert_eq!(a.own(&evs), [landed], "row: {what}: nor a third's");
            assert_eq!(b.own(&evs), [next], "row: {what}: nor for the second");
            assert_eq!(t.own(&evs), [third], "row: {what}: the third's own");
            let mut ids = vec![a.j.wire_id, b.j.wire_id, t.j.wire_id];
            ids.dedup();
            assert_eq!(ids.len(), 3, "row: {what}: an id for each connection");
        }
    }
}

/// A kill between an edit that landed and its answer: the store as it was while the tab was there,
/// opened again. On the standard engine the tab's writer goes to the person's next tab once its
/// park (from that open on) is over; a native doc's is retired. Either way the tab finds its edit
/// and nothing else.
#[test]
fn after_a_kill_a_tab_finds_its_own_edit_and_nothing_else() {
    for (col, ask) in ways() {
        for first in [true, false] {
            let what = format!("{col:?} {ask:?}, the writer's first connection {first}");
            let (f, s) = doc("kill", col);
            if !first {
                let before = tab(&s, ask);
                typed(&s, before.j.conn, "before ");
                s.leave(before.j.conn).unwrap();
                f.advance(25 * HOUR);
            }
            let a = tab(&s, ask);
            assert_eq!(a.j.wire_id == a.j.client, first, "row: {what}: its own id");
            let landed = typed(&s, a.j.conn, "landed ");
            let left = f.dir.join("left.redb");
            fs::copy(f.dir.join("docs.redb"), &left).unwrap();
            let store = Arc::new(DocStore::open(&left).unwrap());
            let m = manager(&store, &f.host, f.config.clone());
            let s = m.open(Arc::new(MD), &key("a.md"), None).unwrap();
            f.advance(25 * HOUR);
            let b = tab(&s, ask);
            let went_on = b.j.client == a.j.client;
            assert_eq!(went_on, !col.native(), "row: {what}: the writer");
            let next = typed(&s, b.j.conn, "next ");
            let evs = since(&s, a.had);
            assert_eq!(a.own(&evs), [landed], "row: {what}: its own edit alone");
            assert_eq!(b.own(&evs), [next], "row: {what}: the next tab's");
            drop(s);
            m.release().unwrap();
        }
    }
}

/// A person's command line draws from the same writers as their tabs (`device_stateless` with the
/// tab's key): what it writes on a sleeping tab's writer isn't the tab's. Plant
/// `wire-id-is-the-writers` caught at "the command line's".
#[test]
fn the_command_lines_changes_are_not_a_sleeping_tabs() {
    for col in cols() {
        let (f, s) = doc("cli", col);
        let a = tab(&s, Ask::Key);
        let landed = typed(&s, a.j.conn, "landed ");
        s.leave(a.j.conn).unwrap();
        f.advance(25 * HOUR);
        let cli = JoinOptions::new().shared(true).device_stateless("ada");
        let mut p = person("ada");
        p.via = "cli".into();
        let mut writes = Vec::new();
        for _ in 0..3 {
            let j = s.join_with(p.clone(), Stay::UntilIdle, &cli).unwrap();
            assert_eq!(j.client, a.j.client, "control: {col:?}: the tab's writer");
            // the next verb of the same stay shares the connection, and its id
            let again = s.join_with(p.clone(), Stay::UntilIdle, &cli).unwrap();
            assert_eq!(
                (again.conn, again.wire_id),
                (j.conn, j.wire_id),
                "row: {col:?}"
            );
            writes.push(typed(&s, j.conn, "cli "));
            s.leave(j.conn).unwrap();
        }
        let evs = since(&s, a.had);
        assert_eq!(evs.len(), 1 + writes.len(), "control: {col:?}");
        assert_eq!(
            a.own(&evs),
            [landed],
            "row: {col:?}: not the command line's"
        );
    }
}

/// The roster and the carets name the connection too: a client hides its own by it, so a tab on a
/// writer another had sees every other's caret and not its own twice. Plant
/// `wire-id-is-the-writers` caught at "its own id".
#[test]
fn carets_and_the_roster_name_the_connection() {
    for (col, ask) in ways() {
        let (f, s) = doc("roster", col);
        let a = tab(&s, ask);
        typed(&s, a.j.conn, "a ");
        s.leave(a.j.conn).unwrap();
        f.advance(25 * HOUR);
        let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
        let seen = s.subscribe_roster(bob).unwrap();
        let b = tab(&s, ask);
        assert_eq!(b.j.client, a.j.client, "control: {col:?}");
        assert_ne!(b.j.wire_id, a.j.wire_id, "row: {col:?}: its own id");
        s.set_cursor(b.j.conn, ROOT, At::Byte(0), At::Byte(1))
            .unwrap();
        f.advance(1_000);
        f.mgr.flush_rosters();
        let of = |e: &RosterEntry| e.devices.iter().map(|d| d.client).collect::<Vec<_>>();
        let rows = s.roster(bob).unwrap();
        let ada = rows.iter().find(|e| e.participant.pid == "ada").unwrap();
        assert_eq!(of(ada), [b.j.wire_id], "row: {col:?}: the roster");
        let carets: Vec<_> = seen
            .try_iter()
            .filter_map(|e| match e {
                RosterEvent::Cursor { client, .. } => Some(client),
                _ => None,
            })
            .collect();
        assert_eq!(
            carets,
            [Some(b.j.wire_id)],
            "row: {col:?}: the caret's event"
        );
    }
}

/// A tab whose own lease is still its own comes back as itself (`JoinOptions::reclaim`): the same
/// writer, and the same id, in this load and after a restart. One that typed nothing before a
/// restart gets a new id: nothing is told by the old one.
#[test]
fn a_reclaim_that_keeps_its_writer_keeps_its_id() {
    for col in cols() {
        for typed_first in [true, false] {
            let what = format!("{col:?}, it had typed {typed_first}");
            let (mut f, s) = doc("reclaim", col);
            let old = tab(&s, Ask::Key);
            typed(&s, old.j.conn, "old ");
            s.leave(old.j.conn).unwrap();
            f.advance(25 * HOUR);
            let a = tab(&s, Ask::Key);
            if typed_first {
                typed(&s, a.j.conn, "a ");
            }
            s.leave(a.j.conn).unwrap();
            let back = |s: &Session, l: WriterLease| {
                let o = Ask::Key.opts().reclaim(l).replacing(a.j.wire_id);
                s.join_with(person("ada"), Stay::Held, &o).unwrap()
            };
            let b = back(&s, a.j.lease.unwrap());
            assert!(b.kept && b.client == a.j.client, "control: {what}");
            assert_eq!(b.wire_id, a.j.wire_id, "row: {what}: in this load");
            s.leave(b.conn).unwrap();
            drop(s);
            let c = f.config.clone();
            f.restart(c);
            let s = opened(&f);
            let c = back(&s, b.lease.unwrap());
            assert!(c.kept, "control: {what}: after a restart");
            assert_eq!(
                c.wire_id == a.j.wire_id,
                typed_first,
                "row: {what}: after a restart"
            );
            assert_ne!(
                c.wire_id, old.j.wire_id,
                "row: {what}: never the first one's"
            );
        }
    }
}

/// A year of visits leaves no pile of marks: at most two a writer, and one for each visit that
/// typed within the live window. Plant `life-marks-never-dropped` caught at "the marks after a year".
#[test]
fn the_marks_level_off_over_a_year() {
    for col in cols() {
        let mut c = config(true);
        c.live_window_events = 40;
        let mut f = fx("year", c);
        let mut s = f.make(&key("a.md"), b"# T\n", col);
        let mut at = Vec::new();
        for day in 1..=365u64 {
            for _ in 0..4 {
                let t = tab(&s, Ask::Key);
                typed(&s, t.j.conn, "x");
                s.leave(t.j.conn).unwrap();
                f.advance(6 * HOUR);
            }
            if [1, 30, 365].contains(&day) {
                let writers = s.person_writers_for_tests().unwrap().len();
                at.push((day, s.life_marks_for_tests().unwrap().len(), writers));
            }
            if day % 30 == 0 {
                drop(s);
                let c = f.config.clone();
                f.restart(c);
                s = opened(&f);
            }
        }
        println!("MARKS {col:?} (day, marks, writers): {at:?}");
        let (_, marks, writers) = at[2];
        assert!(
            writers <= 6,
            "control: {col:?}: the writers level off: {at:?}"
        );
        assert!(
            marks <= 2 * writers + 41,
            "row: {col:?}: the marks after a year: {at:?}"
        );
        assert!(
            marks <= at[1].1 + 2,
            "row: {col:?}: level since day 30: {at:?}"
        );
        // what went is nobody's: the oldest changes still read as no connection anybody knows
        let marks = s.life_marks_for_tests().unwrap();
        assert!(marks.iter().any(|m| m.2 == 0), "row: {col:?}: {marks:?}");
    }
}

/// Deleting the doc takes its marks, and so does the next open when a kit that doesn't know them
/// deleted it.
#[test]
fn a_deleted_docs_marks_go() {
    for col in cols() {
        let (f, s) = doc("deleted", col);
        for _ in 0..2 {
            let t = tab(&s, Ask::Key);
            typed(&s, t.j.conn, "x");
            s.leave(t.j.conn).unwrap();
            f.advance(25 * HOUR);
        }
        let id = f.id(&key("a.md"));
        assert_eq!(
            f.store.life_marks(id).unwrap().len(),
            1,
            "row: {col:?}: one"
        );
        drop(s);
        f.mgr.delete_doc(&key("a.md")).unwrap();
        assert_eq!(f.store.life_marks(id).unwrap(), [], "row: {col:?}");
    }
}

/// The same once the doc left memory and its log was compacted, as after any quiet ten minutes:
/// the compaction keeps who made each change still in the window, one that only deleted too. Two
/// tabs of one person, each on a writer of its own, so one of the two has the lowest. And for a log
/// a kit before this one compacted: the writer is read from the text the change holds, or is its
/// author's only one; else the change is nobody's (0), never guessed. Plants
/// `compacted-writer-guessed` (caught at "only its own") and `compacted-writers-not-kept` (caught
/// at "what it deleted too").
#[test]
fn a_compacted_change_is_never_another_tabs() {
    for (col, ask) in ways() {
        let what = format!("{col:?} {ask:?}");
        let mut c = config(true);
        c.unload_compact_entries = 1;
        let mut f = fx("compacted", c);
        let s = f.make(&key("a.md"), b"# Title\n", col);
        let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
        let (a, b) = (tab(&s, ask), tab(&s, ask));
        assert_ne!(a.j.client, b.j.client, "control: {what}");
        let mine = typed(&s, a.j.conn, "a ");
        let others = typed(&s, b.j.conn, "b ");
        let cut = |c: ConnId| {
            let insert = String::new();
            let (start, end) = (0, 1);
            edit(&s, c, vec![Hunk { start, end, insert }]).version
        };
        let (cut_b, cut_bob) = (cut(b.j.conn), cut(bob));
        for c in [a.j.conn, b.j.conn, bob] {
            s.leave(c).unwrap();
        }
        // and on a writer that went on: the second connection's, after the first's
        f.advance(25 * HOUR);
        let (x, y) = (tab(&s, ask), tab(&s, ask));
        let later = typed(&s, x.j.conn, "x ");
        s.leave(x.j.conn).unwrap();
        s.leave(y.j.conn).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: {what}: unloaded");
        let s = opened(&f);
        // a native doc keeps its newest 1,024 log rows
        let left = s.status().unwrap().log_entries;
        assert_eq!(left == 0, !col.native(), "control: {what}: {left} log rows");
        let evs = since(&s, a.had);
        assert_eq!(evs.len(), 5, "control: {what}");
        assert_eq!(
            a.own(&evs),
            [mine],
            "row: {what}: the first tab: only its own"
        );
        assert_eq!(
            b.own(&evs),
            [others, cut_b],
            "row: {what}: the second: only its own, what it deleted too"
        );
        assert_eq!(
            x.own(&evs),
            [later],
            "row: {what}: the later one: only its own"
        );
        if col.native() {
            continue;
        }
        drop(s);
        f.store.forget_runs_for_tests(f.id(&key("a.md")));
        let c = f.config.clone();
        f.restart(c);
        let evs = since(&opened(&f), a.had);
        assert_eq!(
            a.own(&evs),
            [mine],
            "row: {what}: an older kit's: only its own"
        );
        assert_eq!(
            b.own(&evs),
            [others],
            "row: {what}: an older kit's: the second"
        );
        assert_eq!(
            x.own(&evs),
            [later],
            "row: {what}: an older kit's: the later one"
        );
        let who = |v: Seq| evs.iter().find(|e| e.version == v).unwrap().client;
        assert_eq!(
            who(cut_b),
            0,
            "row: {what}: a deletion by one of two is nobody's"
        );
        assert_ne!(
            who(cut_bob),
            0,
            "row: {what}: by an author with one writer, theirs"
        );
    }
}

/// What a compaction keeps doesn't pile up: a run for each change of writer in the window, and
/// those past it go. The most a doc can hold is one a change in the window, and it stays so however
/// often the doc is opened and left with nothing typed; deleted, none is left.
#[test]
fn what_a_compaction_keeps_levels_off() {
    let mut c = config(true);
    c.unload_compact_entries = 1;
    c.live_window_events = 10;
    let f = fx("runs", c);
    drop(f.make(&key("a.md"), b"# T\n", Col::Yrs));
    let id = f.id(&key("a.md"));
    let mut kept = Vec::new();
    for _ in 0..8 {
        let s = opened(&f);
        let a = s.join(person("ada"), Stay::Held).unwrap().conn;
        let b = s.join(person("bob"), Stay::Held).unwrap().conn;
        for c in [a, a, a, b, b, a] {
            typed(&s, c, "x");
        }
        s.leave(a).unwrap();
        s.leave(b).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: unloaded");
        kept.push(f.store.compacted_runs(id, 0).unwrap().len());
    }
    // the import's entry, then ada, bob, ada
    assert_eq!(kept[0], 4, "row: one for each change of writer: {kept:?}");
    let last = kept[7];
    assert!(
        last <= 7 && kept[3..].iter().all(|k| *k == last),
        "row: {kept:?}"
    );
    // the worst: every change by another writer than the one before
    for _ in 0..4 {
        let s = opened(&f);
        let a = s.join(person("ada"), Stay::Held).unwrap().conn;
        let b = s.join(person("bob"), Stay::Held).unwrap().conn;
        for c in [a, b, a, b, a, b] {
            typed(&s, c, "x");
        }
        s.leave(a).unwrap();
        s.leave(b).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: unloaded");
    }
    let runs = || f.store.compacted_runs(id, 0).unwrap().len();
    assert_eq!(runs(), 10, "row: the window, no more");
    for _ in 0..3 {
        let s = opened(&f);
        s.join(person("ada"), Stay::UntilIdle).unwrap();
        drop(s);
        f.advance(f.config.idle_unload_ms);
        f.mgr.unload_idle().unwrap();
    }
    assert_eq!(runs(), 10, "row: what `since` still answers for stays");
    f.mgr.delete_doc(&key("a.md")).unwrap();
    assert_eq!(runs(), 0, "row: deleted, none is left");
}

/// No id is drawn twice: a new writer is never an id a connection goes by, nor a connection's id a
/// writer. The draws are forced to the taken ones first. A mark keeps an id taken after a restart.
#[test]
fn a_writer_and_a_connections_id_are_never_the_same_number() {
    use crate::differential::with_client_draws;
    for (col, ask) in ways() {
        let (mut f, s) = doc("draws", col);
        let a = tab(&s, ask);
        typed(&s, a.j.conn, "a ");
        s.leave(a.j.conn).unwrap();
        f.advance(25 * HOUR);
        // a later connection's id: not the writer's, nor another's
        let bob = s.join(person("bob"), Stay::Held).unwrap();
        let b = with_client_draws([a.j.client, bob.client, 7_777], || tab(&s, ask));
        assert_eq!(
            (b.j.client, b.j.wire_id),
            (a.j.client, 7_777),
            "row: {col:?} {ask:?}"
        );
        // a new writer: not the id of a connection that only came
        let cas = with_client_draws([7_777, 8_888], || s.join(person("cas"), Stay::Held));
        assert_eq!(
            cas.unwrap().client,
            8_888,
            "row: {col:?} {ask:?}: while it is here"
        );
        typed(&s, b.j.conn, "b ");
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = opened(&f);
        let dan = with_client_draws([7_777, 9_999], || s.join(person("dan"), Stay::Held));
        assert_eq!(
            dan.unwrap().client,
            9_999,
            "row: {col:?} {ask:?}: after a restart, its mark"
        );
    }
}

/// A person's purge, and (with the native engine) a rewrite of the doc for the other engine: what a
/// sleeping tab asks from before is refused or names nobody else's change as its own, and what the
/// person's next tab types after it isn't its own either. The sleeping tab's writer is the lowest
/// number its person ever has, so the plant `compacted-writer-guessed` (the lowest) always names it.
#[test]
fn after_a_purge_or_a_rewrite_no_change_is_another_tabs() {
    use crate::differential::with_client_draws;
    let mut did = vec!["a purge"];
    if cfg!(feature = "native") {
        did.push("a rewrite");
    }
    for (col, ask) in ways() {
        for what in &did {
            let (f, s) = doc("rewritten", col);
            let a = with_client_draws([1_000], || tab(&s, ask));
            assert_eq!(a.j.client, 1_000, "control: {col:?} {ask:?}");
            let landed = typed(&s, a.j.conn, "landed ");
            s.leave(a.j.conn).unwrap();
            f.advance(25 * HOUR);
            let b = tab(&s, ask);
            let next = typed(&s, b.j.conn, "next ");
            let s = match *what {
                "a purge" => {
                    let own = s.join(person("own"), Stay::Held).unwrap().conn;
                    let r = PurgeRequest::new(PurgeScope::History);
                    s.purge(own, r).unwrap();
                    s
                }
                _ => {
                    s.leave(b.j.conn).unwrap();
                    drop(s);
                    rewrite(&f, col);
                    opened(&f)
                }
            };
            let bob = s.join(person("bob"), Stay::Held).unwrap();
            f.advance(25 * HOUR);
            let c = tab(&s, ask);
            let last = typed(&s, c.j.conn, "last ");
            let evs = s.events_since(bob.conn, a.had);
            let told = evs.as_ref().map(|e| {
                let own = |t: &Tab| t.own(e);
                (own(&a), own(&b), own(&c))
            });
            println!("AFTER {what} {col:?} {ask:?}: from before it: {told:?}");
            match &told {
                Ok((a, b, _)) => {
                    let only = |of: &[Seq], v: Seq| of.iter().all(|x| *x == v);
                    assert!(
                        only(a, landed) && only(b, next),
                        "row: {col:?} {what}: {told:?}"
                    );
                }
                Err(e) => assert_eq!(e.id(), "MPC-E112", "row: {col:?} {what}"),
            }
            let evs = s.events_since(bob.conn, c.had).unwrap();
            assert!(
                a.own(&evs).is_empty() && b.own(&evs).is_empty(),
                "row: {col:?} {what}"
            );
            assert_eq!(c.own(&evs), [last], "row: {col:?} {what}: its own is");
        }
    }
}

#[cfg(feature = "native")]
fn rewrite(f: &Fx, col: Col) {
    let (k, o) = (key("a.md"), SwitchOptions::new());
    let r = match col.native() {
        true => f.mgr.switch_to_standard(Arc::new(MD), &k, "own", &o),
        false => f.mgr.switch_to_native(Arc::new(MD), &k, "own", &o),
    };
    assert!(!r.unwrap().already, "control: {col:?}: rewritten");
}

#[cfg(not(feature = "native"))]
fn rewrite(_: &Fx, _: Col) {}

/// Asked from further back than the live window, `since` is refused as ever (`MPC-E112`): the tab
/// takes the whole text and tells its person of an edit nobody answered. Within it, it is answered,
/// and every mark it needs is there.
#[test]
fn from_before_the_window_a_tab_gets_the_whole_text() {
    for col in cols() {
        let mut c = config(true);
        c.live_window_events = 6;
        let f = fx("window", c);
        let s = f.make(&key("a.md"), b"# T\n", col);
        let mut tabs = Vec::new();
        for _ in 0..8 {
            let t = tab(&s, Ask::Key);
            let v = typed(&s, t.j.conn, "x");
            s.leave(t.j.conn).unwrap();
            f.advance(25 * HOUR);
            tabs.push((t, v));
        }
        let bob = s.join(person("bob"), Stay::Held).unwrap().conn;
        let (mut answered, mut refused) = (0, 0);
        for (i, (t, v)) in tabs.iter().enumerate() {
            match s.events_since(bob, t.had) {
                Ok(evs) => {
                    assert_eq!(t.own(&evs), [*v], "row: {col:?}: visit {i}");
                    answered += 1;
                }
                Err(e) => {
                    assert_eq!(e.id(), "MPC-E112", "row: {col:?}: visit {i}");
                    refused += 1;
                }
            }
        }
        assert_eq!((answered, refused), (6, 2), "control: {col:?}");
    }
}

/// A host that sends no device key hears of it (`AuditEvent::WriterPerVisit`): once a load, when a
/// person's writers have grown with their visits, with the cause and what to do. Never for a host
/// that sends a key, for people who only read, or for an agent.
#[test]
fn a_host_with_no_device_key_is_told_once() {
    let told = |f: &Fx| {
        let evs = f.host.events.lock().unwrap();
        let of = evs.iter().filter_map(|e| match e {
            AuditEvent::WriterPerVisit {
                pid, writers, why, ..
            } => Some((pid.clone(), *writers, *why)),
            _ => None,
        });
        of.collect::<Vec<_>>()
    };
    let visits = |f: &Fx, s: &Session, p: &Participant, o: &JoinOptions, types: bool| {
        for _ in 0..12 {
            let j = s.join_with(p.clone(), Stay::Held, o).unwrap();
            if types {
                typed(s, j.conn, "x");
            }
            s.leave(j.conn).unwrap();
            f.advance(HOUR);
        }
    };
    let none = JoinOptions::new();
    // a store that is the person's device (native) needs no key: the standard engine only
    let (mut f, s) = doc("notice", Col::Yrs);
    visits(&f, &s, &person("bea"), &none, false);
    visits(&f, &s, &agent("bot"), &none, true);
    visits(
        &f,
        &s,
        &person("ada"),
        &JoinOptions::new().device("ada"),
        true,
    );
    assert_eq!(
        told(&f),
        [],
        "row: a key, a reader, an agent: nothing to say"
    );
    visits(&f, &s, &person("cas"), &none, true);
    let t = told(&f);
    assert_eq!(t.len(), 1, "row: once a load: {t:?}");
    let (pid, writers, why) = &t[0];
    assert_eq!((pid.as_str(), *writers), ("cas", 8), "row: {t:?}");
    assert!(
        why.contains("no device key") && why.contains("pass JoinOptions::device"),
        "row: {why}"
    );
    drop(s);
    let c = f.config.clone();
    f.restart(c);
    let s = opened(&f);
    visits(&f, &s, &person("cas"), &none, true);
    assert_eq!(told(&f).len(), 2, "row: and once in the next load");
}

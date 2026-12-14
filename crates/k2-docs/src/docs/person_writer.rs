//! Which writer a person's connection to a live document gets (the kit's
//! person-writer reuse, `SESSIONS.md` "Person-writer reuse" and "Connection
//! ids", kit v0.28.2).
//!
//! A writer stays in its document for good, so a fresh one per visit filled
//! documents up. A person's connection now joins with a device key, and the
//! kit gives it a writer that person used before and nobody holds.
//!
//! **Two ids, never mixed up.** `Joined::client` is the writer, which goes
//! from one connection of a person to the next. `Joined::wire_id` is the
//! connection's own id, never used twice. The app knows its own edits,
//! carets and old connection (`prev`) by the id it was told, so K2 tells it
//! `wire_id`, always. The key without `wire_id` would let a tab that slept
//! take another tab's edit for its own, and the person's words would be
//! gone without a notice.
//!
//! - **A tab on a text document** ([`tab`]). However its socket ends, K2
//!   calls `leave` and the kit parks the writer: the person's next tab gets
//!   it after [`PARK_MS`]. So a document holds about as many writers per
//!   person as that person opens tabs on it in an hour. A deck, a timeline
//!   or a scene joins without a key: nobody types through those sockets, so
//!   they leave no writer, and with a key one that only looks would.
//! - **A one-shot call** ([`join_once`]: `k2 doc`, the docs routes, an
//!   export, a preview): nothing comes back for its connection, so its
//!   writer is free as soon as that ends.
//! - **Also for who may only read.** A reader leaves no writer, and the one
//!   put by for them is theirs when they are allowed to write while the
//!   document is open. Joined without a key they would take a writer then
//!   that nobody gets again.
//! - **One key for everybody** ([`KEY`]). The kit looks only among the
//!   writers of the pid K2 stamped, so it means "any of this person's". It
//!   tells nothing about a person or a device.
//! - **Agents** may come through here: the kit ignores the key for them and
//!   gives each its own writer back (`Config::reuse_agent_clients`).
//! - **A native document** (the kit's native engine, a Beta this build is
//!   made without: opening one is refused, `MPC-E169`) must get no key when
//!   K2 turns that engine on: the kit then takes the store as the device.

use k2_mpc_base::session::{JoinOptions, Joined, Participant, Session, SessionError, Stay};

/// The device key K2 gives the kit, the same for every person.
const KEY: &[u8] = b"k2";

/// How long a closed tab's writer waits before the person's next connection
/// may have it (`Config::person_writer_park_ms`): an hour, not the kit's
/// day. K2 never tells the kit that a tab is done (`Session::release`), so
/// with a day a document would keep a writer for every visit of a person's
/// busiest day. An hour is safe: a tab that sleeps longer still finds its
/// own edits, by its connection's id and not by the writer.
pub(super) const PARK_MS: u64 = 60 * 60 * 1000;

/// How a person's (or an App guest's) tab on a text document joins, whether
/// they may write or only read.
pub(super) fn tab() -> JoinOptions {
    JoinOptions::new().device(KEY)
}

/// Join `s` for one call, as `Session::join_shared` does (the pid's shared
/// connection with the same `via`), with a person's writer free again when
/// that connection ends.
pub(super) fn join_once(s: &Session, p: Participant, stay: Stay) -> Result<Joined, SessionError> {
    s.join_with(p, stay, &JoinOptions::new().shared(true).device_stateless(KEY))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_mpc_base::session::{AuditEvent, Config, Host, ParticipantKind, Rights, SessionManager, TextFilePack};
    use k2_mpc_base::store::{DocKey, DocStore};
    use std::sync::Arc;

    #[derive(Debug)]
    struct Editors;
    impl Host for Editors {
        fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
            Rights::editor()
        }
        fn now_ms(&self) -> u64 {
            1_700_000_000_000
        }
        fn on_event(&self, _: &AuditEvent) {}
    }

    fn who(pid: &str, kind: ParticipantKind) -> Participant {
        Participant::new(pid, "Name", "#123456", kind, "tab")
    }

    /// The kit on both joins. A call's writer is free when it ends, so the
    /// next one takes it back; a closed tab's waits for its hour. Another
    /// person and an App's guest, under the same key, never get either. The
    /// connection's own id is new every time.
    #[test]
    fn writers_come_back_to_their_person_alone_under_a_new_connection_id() {
        let dir = std::env::temp_dir().join(format!("k2-docs-person-writer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).expect("store"));
        let mgr = SessionManager::new(store, Arc::new(Editors), Config::default());
        let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
        let s = mgr.open(Arc::new(TextFilePack::new("markdown", 4 << 20)), &key, Some(b"one\n")).expect("open");
        let mut ids = std::collections::BTreeSet::new();
        let mut call = |pid: &str, kind| {
            let j = join_once(&s, who(pid, kind), Stay::UntilIdle).expect("join");
            assert!(ids.insert(j.wire_id), "{pid}: a connection's id is never used twice");
            assert!(s.leave(j.conn).expect("leave"), "{pid} left");
            j.client
        };
        let (person, app) = (ParticipantKind::Person, ParticipantKind::App);
        let pat = call("person:pat", person);
        assert_eq!(call("person:pat", person), pat, "the next call takes the writer back");
        let (robin, guest) = (call("person:robin", person), call("app:pat", app));
        assert!(robin != pat && guest != pat && guest != robin, "another person or guest never gets it");
        assert_eq!(call("app:pat", app), guest, "a guest's comes back to that guest");

        let open = || s.join_with(who("person:pat", person), Stay::Held, &tab()).expect("a tab");
        let (a, b) = (open(), open());
        assert_ne!(a.client, b.client, "two open tabs, two writers");
        assert!(s.leave(a.conn).expect("leave") && s.leave(b.conn).expect("leave"));
        let c = open();
        assert!(c.client != a.client && c.client != b.client, "a closed tab's writer waits for its hour");
        drop(s);
        drop(mgr);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rights by pid and a clock, both the test's to change.
    #[derive(Debug, Default)]
    struct Desk {
        may_write: std::sync::Mutex<std::collections::BTreeSet<String>>,
        now_ms: std::sync::atomic::AtomicU64,
    }
    impl Desk {
        fn allow(&self, pid: &str, write: bool) {
            let mut m = self.may_write.lock().expect("rights");
            if write {
                m.insert(pid.into());
            } else {
                m.remove(pid);
            }
        }
        fn hours_pass(&self) {
            self.now_ms.fetch_add(2 * PARK_MS, std::sync::atomic::Ordering::SeqCst);
        }
    }
    impl Host for Desk {
        fn rights(&self, p: &Participant, _: &DocKey) -> Rights {
            match self.may_write.lock().expect("rights").contains(&p.pid) {
                true => Rights::editor(),
                false => Rights::read_only(),
            }
        }
        fn now_ms(&self) -> u64 {
            1_700_000_000_000 + self.now_ms.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn on_event(&self, _: &AuditEvent) {}
    }

    /// `run` on an open document with K2's park and room for `writers_max`
    /// writers; then the writers its store holds, by pid.
    fn on_a_document(writers_max: usize, run: impl FnOnce(&Desk, &Session)) -> std::collections::BTreeMap<String, Vec<u64>> {
        let dir = std::env::temp_dir().join(format!("k2-docs-person-writer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).expect("store"));
        let mut config = Config::default();
        config.writers_max = writers_max;
        config.person_writer_park_ms = PARK_MS;
        let desk = Arc::new(Desk::default());
        let mgr = SessionManager::new(store.clone(), desk.clone(), config);
        let key = DocKey { space: "proj-123".into(), path: "notes/a.md".into() };
        let s = mgr.open(Arc::new(TextFilePack::new("markdown", 4 << 20)), &key, Some(b"one\n")).expect("open");
        run(&desk, &s);
        drop(s);
        assert!(mgr.close(&key, "test").expect("close"), "closed, so its rows are written");
        let id = store.find(&key).expect("find").expect("stored");
        let mut writers = std::collections::BTreeMap::<String, Vec<u64>>::new();
        for (client, pid) in store.clients_of(id).expect("clients") {
            writers.entry(pid).or_default().push(client);
        }
        drop((mgr, store));
        let _ = std::fs::remove_dir_all(&dir);
        writers
    }

    /// 200 App guests and a few people who may only read open a document
    /// with room for ten writers, over and over; then somebody types. The
    /// readers cost it nothing: the edit lands, and there is one writer for
    /// each of the two who may write and none for any reader.
    #[test]
    fn readers_leave_no_writer_and_take_no_room() {
        let writers = on_a_document(10, |desk, s| {
            desk.allow("person:ada", true);
            desk.allow("person:robin", true);
            let ada = s.join_with(who("person:ada", ParticipantKind::Person), Stay::Held, &tab()).expect("ada's tab");
            for visit in 0..3 {
                for n in 0..200 {
                    let (pid, kind) = if n % 50 == 0 { (format!("person:reader-{n}"), ParticipantKind::Person) } else { (format!("app:guest-{n}"), ParticipantKind::App) };
                    let j = s.join_with(who(&pid, kind), Stay::Held, &tab()).expect("a reader's tab");
                    assert!(s.replace_text(j.conn, "source", "theirs\n").is_err(), "{pid} may only read (visit {visit})");
                    assert!(s.leave(j.conn).expect("leave"));
                }
            }
            let robin = s.join_with(who("person:robin", ParticipantKind::Person), Stay::Held, &tab()).expect("robin's tab");
            s.replace_text(robin.conn, "source", "one\ntwo\n").unwrap_or_else(|e| panic!("600 reading visits took the room of who may write: {e}"));
            assert!(s.leave(robin.conn).expect("leave") && s.leave(ada.conn).expect("leave"));
        });
        let people: Vec<(&str, usize)> = writers.iter().filter(|(pid, _)| !pid.starts_with("kit:")).map(|(pid, w)| (pid.as_str(), w.len())).collect();
        assert_eq!(people, [("person:ada", 1), ("person:robin", 1)], "a writer for each who may write, none for a reader");
    }

    /// The right to write comes and goes while the document is open, and
    /// between visits: the person's writer is the same one all along.
    #[test]
    fn a_right_to_write_that_comes_and_goes_keeps_one_writer() {
        const PAT: &str = "person:pat";
        let mut had = Vec::new();
        let writers = on_a_document(4_096, |desk, s| {
            let open = || s.join_with(who(PAT, ParticipantKind::Person), Stay::Held, &tab()).expect("a tab");
            let mut text = "one\n".to_string();
            let mut types = |conn, lands: bool| {
                desk.now_ms.fetch_add(1_000, std::sync::atomic::Ordering::SeqCst);
                let next = format!("{text}x\n");
                let r = s.replace_text(conn, "source", &next);
                assert_eq!(r.is_ok(), lands, "{r:?}");
                if lands {
                    text = next;
                }
            };
            let change = |write| {
                desk.allow(PAT, write);
                s.recheck_rights().expect("recheck");
            };
            // Read, then allowed while open: write, leave.
            let t = open();
            types(t.conn, false);
            change(true);
            types(t.conn, true);
            had.push(t.client);
            assert!(s.leave(t.conn).expect("leave"));
            desk.hours_pass();
            // Back: write; the right goes while open, and comes back.
            let t = open();
            types(t.conn, true);
            change(false);
            types(t.conn, false);
            change(true);
            types(t.conn, true);
            change(false);
            had.push(t.client);
            assert!(s.leave(t.conn).expect("leave"));
            desk.hours_pass();
            // A visit that only reads, then one that writes again.
            let t = open();
            types(t.conn, false);
            had.push(t.client);
            assert!(s.leave(t.conn).expect("leave"));
            desk.hours_pass();
            change(true);
            let t = open();
            types(t.conn, true);
            had.push(t.client);
            assert!(s.leave(t.conn).expect("leave"));
        });
        assert_eq!(had, [had[0]; 4], "the same writer on every visit");
        assert_eq!(writers.get(PAT), Some(&vec![had[0]]), "and the only one the document keeps for them");
    }

    /// A native document must get no key. This build is made without the
    /// native engine, so none can be joined; this fails when K2 turns the
    /// feature on, so that the engine is asked for first (`engine_info`).
    #[test]
    fn this_build_has_no_native_documents_to_leave_out() {
        let toml = include_str!("../../Cargo.toml");
        let kit = toml.lines().find(|l| l.starts_with("k2-mpc-base ")).expect("the kit's line in Cargo.toml");
        assert!(!kit.contains("features"), "the native engine on: give its documents no device key first: {kit}");
    }
}

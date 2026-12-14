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

/// How a person's (or an App guest's) tab on a text document joins.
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

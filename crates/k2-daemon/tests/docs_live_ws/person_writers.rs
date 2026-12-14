//! A person's connections take that person's writers back
//! (`docs/person_writer.rs`), through the real Live socket and the docs
//! routes. Two ids: the **writer** stays in the document for good, so what
//! counts is how many the store holds for a person; the **client id** a
//! welcome gives is the connection's own, and is never used twice.
//!
//! A closed tab's writer waits an hour for the next one, so these tests move
//! the docs' clock ([`next_day`], [`past_the_park`]) and never wait for it.
//! Every scenario runs, each on a document of its own, even after one
//! fails: [`run`] lists all that failed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::FutureExt;
use k2_daemon::docs::caller::DocCaller;
use k2_daemon::docs::host::move_clock_ahead_for_tests;
use k2_docs::mpc_base::session::{PurgeRequest, PurgeScope, Session, Stay};
use k2_docs::mpc_base::store::DocKey;

use super::*;

struct Ctx {
    port: u16,
    ws: PathBuf,
    /// The workspace's project id (a doc key's `space`).
    space: String,
    /// Two people's login tokens.
    pat: String,
    robin: String,
}

/// Every scenario, then one panic naming each that failed.
///
/// They run on the test's own thread, never as a spawned task: [`http`]
/// blocks its thread, and on one of the runtime's workers it would hold up
/// the daemon, which runs on them. (A connection the daemon was about to
/// accept on that very worker then waits for a call that waits for it.)
pub async fn run(port: u16, ws: &Path, pat: &str, robin: &str) {
    let space: String = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT id FROM projects WHERE path = ?1", params![ws.to_string_lossy()], |r| r.get(0)).expect("the workspace's id")
    };
    let c = Arc::new(Ctx { port, ws: ws.to_path_buf(), space, pat: pat.to_string(), robin: robin.to_string() });
    let mut failed: Vec<String> = Vec::new();
    macro_rules! scenario {
        ($f:ident) => {
            match std::panic::AssertUnwindSafe($f(c.clone())).catch_unwind().await {
                Ok(()) => println!("[person-writers] {}: ok", stringify!($f)),
                Err(p) => {
                    let why = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()));
                    failed.push(format!("{}: {}", stringify!($f), why.unwrap_or_else(|| "a panic without words".into())));
                }
            }
        };
    }
    scenario!(visits_that_type_level_off);
    scenario!(visits_an_hour_apart_share_one_writer);
    scenario!(visits_that_only_read_level_off);
    scenario!(reconnects_level_off);
    scenario!(tabs_opened_at_once_never_share_a_writer);
    scenario!(k2_doc_as_a_person_leaves_one_writer);
    scenario!(two_peoples_calls_and_tabs_share_only_their_own_writers);
    scenario!(an_old_apps_handshake_sees_the_same_welcome);
    scenario!(two_people_never_get_each_others_writer);
    scenario!(a_document_with_128_old_writers_levels_off);
    scenario!(after_a_purge_the_next_visit_works);
    scenario!(an_unanswered_edit_is_still_found_under_the_old_client_id);
    scenario!(a_tab_back_from_a_long_sleep_hears_that_its_edit_never_arrived);
    scenario!(a_tab_back_from_a_long_sleep_finds_its_edit_that_landed);
    scenario!(many_who_only_read_leave_the_document_open_to_who_types);
    scenario!(a_right_to_write_that_comes_and_goes_keeps_one_writer);
    assert!(failed.is_empty(), "{} scenario(s) failed:\n- {}", failed.len(), failed.join("\n- "));
}

// ── Helpers ──────────────────────────────────────────────────────────

/// Just past the park (an hour): a writer a closed tab left may be reused.
fn past_the_park() {
    move_clock_ahead_for_tests(61 * 60 * 1000);
}

/// A day later, so well past the park.
fn next_day() {
    move_clock_ahead_for_tests(25 * 60 * 60 * 1000);
}

/// A second later, so the next edit is inside the edit rate (10 a second).
fn a_moment_later() {
    move_clock_ahead_for_tests(1_000);
}

impl Ctx {
    fn new_doc(&self, name: &str, text: &str) -> String {
        let p = self.ws.join(name);
        std::fs::write(&p, text).expect("a document");
        p.to_string_lossy().to_string()
    }

    fn key(&self, doc: &str) -> DocKey {
        let rel = Path::new(doc).strip_prefix(&self.ws).expect("in the workspace").to_string_lossy().to_string();
        DocKey { space: self.space.clone(), path: rel }
    }

    fn session(&self, doc: &str) -> Option<Arc<Session>> {
        k2_daemon::docs::runtime().unwrap_or_else(|e| panic!("the docs runtime: {}", e.message())).get(&self.key(doc))
    }

    /// The writers the store holds for `pid` in `doc`.
    fn stored_writers(&self, doc: &str, pid: &str) -> Vec<u64> {
        let rt = k2_daemon::docs::runtime().unwrap_or_else(|e| panic!("the docs runtime: {}", e.message()));
        let store = rt.store().expect("the store");
        let id = store.find(&self.key(doc)).expect("find").expect("the document is in the store");
        store.clients_of(id).expect("clients").into_iter().filter(|(_, p)| p == pid).map(|(c, _)| c).collect()
    }

    /// The same once the document is closed and loaded again: the writers it
    /// keeps for good, also those of connections that never typed.
    async fn kept_writers(&self, doc: &str, pid: &str) -> usize {
        let off = flip(&[("markdown", false), ("text", true)], "owner-token").await;
        assert!(off.failed.is_empty(), "{off:?}");
        flip(&[("markdown", true), ("text", true)], "owner-token").await;
        self.stored_writers(doc, pid).len()
    }

    /// One docs route as `token`'s person. A write too soon waits as long as
    /// the edit rate's refusal says (`MPC-E901`), then asks again.
    async fn call(&self, token: &str, method: &str, route: &str, doc: &str, body: Option<J>) -> J {
        let path = format!("/cli/docs/{route}?token={token}&path={}", enc(doc));
        let body = body.map(|b| b.to_string());
        for _ in 0..20 {
            let r = http(self.port, method, &path, body.as_deref());
            let j = json_of(&r);
            if r.status != 200 && j["error"]["code"] == "rate_limited" {
                let ms = j["error"]["retryAfterMs"].as_u64().unwrap_or_else(|| panic!("retryAfterMs: {j}"));
                tokio::time::sleep(Duration::from_millis(ms)).await;
                continue;
            }
            assert_eq!(r.status, 200, "{route}: {}", r.body);
            return j;
        }
        panic!("{route}: still held to the edit rate after 20 tries");
    }

    /// `k2 doc write`, then the call's connection ends (`leave`), as it does
    /// by itself after a quiet minute: the next call is a new connection.
    async fn writes(&self, token: &str, doc: &str, text: &str) {
        self.call(token, "POST", "write", doc, Some(json!({"base":"live","text":text}))).await;
        self.leaves(token, doc).await;
    }

    async fn leaves(&self, token: &str, doc: &str) {
        let j = self.call(token, "POST", "leave", doc, Some(json!({}))).await;
        assert_eq!(j["left"], true, "the connection ended: {j}");
    }

    /// Wait until the kit has exactly `n` connections on `doc` (a closed
    /// socket leaves on its own thread, just after the socket ends).
    async fn connections(&self, doc: &str, n: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let now = self.session(doc).map_or(0, |s| s.status().expect("status").connections);
            if now == n {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "{doc}: {now} connections, not {n}, after 10 s");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// A tab: its socket, and what its welcome said.
struct Tab {
    s: Live,
    client: u64,
    version: u64,
    welcome: J,
}

async fn tab(port: u16, token: &str, doc: &str, extra: &str, what: &str) -> Tab {
    tab_at(&live_url(port, token, doc, extra), what).await
}

async fn tab_at(url: &str, what: &str) -> Tab {
    let mut s = open(url).await;
    let welcome = s.next(&format!("{what}: welcome")).await;
    assert_eq!(ty(&welcome), "welcome", "{what}: {welcome}");
    assert_eq!(welcome["rights"], "edit", "{what}: {welcome}");
    let num = |k: &str| welcome[k].as_u64().unwrap_or_else(|| panic!("{what}: {k}: {welcome}"));
    let (client, version) = (num("client"), num("version"));
    Tab { s, client, version, welcome }
}

impl Tab {
    /// Type `ch` at the end of `text` (the document at this tab's version);
    /// the edit must land.
    async fn types(&mut self, text: &mut String, ch: char, what: &str) {
        self.types_as(1, text, ch, what).await
    }

    /// The same as this tab's edit `op` (its second edit is 2).
    async fn types_as(&mut self, op: u64, text: &mut String, ch: char, what: &str) {
        a_moment_later();
        let hunks = json!([{"start": text.len(), "end": text.len(), "insert": ch.to_string()}]);
        self.s.send(json!({"type":"edit","op":op,"root":"source","base":self.version,"hunks":hunks})).await;
        let (reply, _) = self.s.until(&format!("{what}: the edit's reply"), |f| f["op"] == op).await;
        assert_eq!(ty(&reply), "ack", "{what}: the edit must land: {reply}");
        self.version = reply["version"].as_u64().unwrap_or_else(|| panic!("{what}: version: {reply}"));
        text.push(ch);
    }

    async fn closes(mut self) {
        self.s.sink.send(Message::Close(None)).await.expect("close the tab");
    }
}

// ── a. Many visits ───────────────────────────────────────────────────

/// Eight days, five visits a day, each types one character: five writers
/// from the first day on, and every edit is in the document.
async fn visits_that_type_level_off(c: Arc<Ctx>) {
    let doc = c.new_doc("visits-typing.md", "visits: ");
    let mut text = "visits: ".to_string();
    let mut pid = String::new();
    for day in 1..=8 {
        for visit in 1..=5 {
            let what = format!("day {day}, visit {visit}");
            let mut t = tab(c.port, &c.pat, &doc, "", &what).await;
            assert_eq!(t.welcome["text"].as_str(), Some(text.as_str()), "{what}: every edit before it is there");
            pid = t.welcome["self"].as_str().expect("self").to_string();
            t.types(&mut text, char::from(b'a' + (day * 5 + visit) % 26), &what).await;
            t.closes().await;
            c.connections(&doc, 0).await;
        }
        assert_eq!(c.stored_writers(&doc, &pid).len(), 5, "day {day}: as many writers as visits within an hour");
        next_day();
    }
    assert_eq!(daemon_text(c.port, &doc).1, text, "all 40 edits are in the document");
}

/// 40 visits, each an hour and a minute after the last: one writer. (With
/// the kit's day instead of K2's hour it would be a writer for every visit
/// of a day.)
async fn visits_an_hour_apart_share_one_writer(c: Arc<Ctx>) {
    let doc = c.new_doc("hourly.md", "hourly: ");
    let mut text = "hourly: ".to_string();
    let mut told = BTreeSet::new();
    for visit in 1..=40u8 {
        let what = format!("visit {visit}");
        let mut t = tab(c.port, &c.pat, &doc, "", &what).await;
        assert!(told.insert(t.client), "{what}: a client id is never used twice");
        t.types(&mut text, char::from(b'a' + visit % 26), &what).await;
        t.closes().await;
        c.connections(&doc, 0).await;
        past_the_park();
    }
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 1, "one writer, not 40");
    assert_eq!(daemon_text(c.port, &doc).1, text, "all 40 edits are in the document");
}

/// A person who may edit but only reads takes a writer too while the tab is
/// open; it comes back as well.
async fn visits_that_only_read_level_off(c: Arc<Ctx>) {
    let doc = c.new_doc("visits-reading.md", "read me\n");
    for day in 1..=6 {
        for visit in 1..=4 {
            tab(c.port, &c.pat, &doc, "", &format!("day {day}, visit {visit}")).await.closes().await;
            c.connections(&doc, 0).await;
        }
        next_day();
    }
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 4, "the four visits of one moment, not 24");
}

/// One tab kept open over six days, its connection lost four times a day:
/// it comes back with `resume` and `prev` and asks `since`, as the app does.
async fn reconnects_level_off(c: Arc<Ctx>) {
    let doc = c.new_doc("reconnects.md", "line: ");
    let mut text = "line: ".to_string();
    let mut t = tab(c.port, &c.pat, &doc, "", "the first connection").await;
    for day in 1..=6 {
        for drop_no in 1..=4 {
            let what = format!("day {day}, reconnect {drop_no}");
            t.types(&mut text, char::from(b'a' + (day * 4 + drop_no) % 26), &what).await;
            let (old, at) = (t.client, t.version);
            let mut back = tab(c.port, &c.pat, &doc, &format!("&resume={at}&prev={old}"), &what).await;
            assert!(back.welcome.get("text").is_none(), "{what}: the resume is covered: {}", back.welcome);
            assert_ne!(back.client, old, "{what}: a new connection, a new client id");
            back.s.send(json!({"type":"since","op":9,"version":at})).await;
            let (since, _) = back.s.until(&format!("{what}: since"), |f| f["op"] == 9).await;
            assert_eq!(since["events"].as_array().map(Vec::len), Some(0), "{what}: nothing was missed: {since}");
            let (closed, _) = t.s.closed(&format!("{what}: the old connection")).await;
            assert_eq!(closed["reason"], "left", "{what}: `prev` retires the old connection: {closed}");
            t = back;
        }
        next_day();
    }
    t.closes().await;
    c.connections(&doc, 0).await;
    assert_eq!(daemon_text(c.port, &doc).1, text, "all 24 edits are in the document");
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 5, "one held and four parked a day, not 25");
}

// ── b. Tabs at the same moment ───────────────────────────────────────

/// Four tabs of one person open at the same moment, on 30 days: never one
/// client id in two open connections, and four writers in all.
async fn tabs_opened_at_once_never_share_a_writer(c: Arc<Ctx>) {
    let doc = c.new_doc("at-once.md", "tabs\n");
    for day in 1..=30 {
        let opening: Vec<_> = (1..=4)
            .map(|n| {
                let (c, doc) = (c.clone(), doc.clone());
                tokio::spawn(async move { tab(c.port, &c.pat, &doc, "", &format!("day {day}, tab {n}")).await })
            })
            .collect();
        let mut tabs = Vec::new();
        for o in opening {
            tabs.push(o.await.expect("a tab opens"));
        }
        let now: BTreeSet<u64> = tabs.iter().map(|t| t.client).collect();
        assert_eq!(now.len(), 4, "day {day}: four open tabs, four client ids: {now:?}");
        for t in tabs {
            t.closes().await;
        }
        c.connections(&doc, 0).await;
        next_day();
    }
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 4, "four writers after 30 days, not 120");
}

// ── c. `k2 doc` as a person ──────────────────────────────────────────

/// 200 calls that write, and a read after each, every one on a connection
/// of its own: one writer.
async fn k2_doc_as_a_person_leaves_one_writer(c: Arc<Ctx>) {
    let doc = c.new_doc("cli.md", "start\n");
    for n in 1..=200 {
        c.writes(OWNER, &doc, &format!("write {n}\n")).await;
        c.call(OWNER, "GET", "read", &doc, None).await;
        c.leaves(OWNER, &doc).await;
    }
    let writers = c.stored_writers(&doc, "person:owner").len();
    assert_eq!(writers, 1, "writers the owner's 200 writes left in the document");
    assert_eq!(daemon_text(c.port, &doc).1, "write 200\n");
}

/// Two people's calls take turns: one writer each, never the other's. A
/// person's own tab may write as that person's free writer, so a call beside
/// it takes a second one, and after it there are still two. (An App's guest
/// can't reach a docs route or socket: section 1 pins the 403.
/// `person_writer.rs` pins that a guest's writer is the guest's.)
async fn two_peoples_calls_and_tabs_share_only_their_own_writers(c: Arc<Ctx>) {
    let doc = c.new_doc("two-callers.md", "start\n");
    for n in 1..=5 {
        c.writes(&c.pat, &doc, &format!("pat {n}\n")).await;
        c.writes(&c.robin, &doc, &format!("robin {n}\n")).await;
    }
    let count = |who: &str| c.stored_writers(&doc, who).len();
    assert_eq!((count("person:pat"), count("person:robin")), (1, 1), "one writer each");
    let mut text = "robin 5\n".to_string();
    let mut t = tab(c.port, &c.pat, &doc, "", "Pat's tab").await;
    t.types(&mut text, 't', "Pat's tab").await;
    for n in 1..=5 {
        c.writes(&c.pat, &doc, &format!("beside the tab {n}\n")).await;
    }
    t.closes().await;
    c.connections(&doc, 0).await;
    for n in 1..=5 {
        c.writes(&c.pat, &doc, &format!("after the tab {n}\n")).await;
    }
    assert_eq!((count("person:pat"), count("person:robin")), (2, 1), "Pat's tab and Pat's calls at once: two");
    assert_eq!(daemon_text(c.port, &doc).1, "after the tab 5\n");
}

// ── d. An app that knows nothing of it ───────────────────────────────

/// What the apps in the field send, and nothing else: 0.46.21 and 0.47.4
/// both connect with `doc`, `workspace`, `root` and the token, and come back
/// with `resume` and `prev` too. (The phone app has no Live view: it never
/// opens this socket.) They get the welcome they always got, no new field,
/// on a first visit, on one that takes an old writer back, and on a
/// reconnect; typing works in each.
async fn an_old_apps_handshake_sees_the_same_welcome(c: Arc<Ctx>) {
    const FIELDS: [&str; 14] = [
        "access_owner", "client", "core", "family", "features", "path", "rights", "root", "self", "text", "turn_idle_ms", "type", "version", "wire",
    ];
    let fields = |w: &J| -> Vec<String> {
        let mut got: Vec<String> = w.as_object().expect("an object").keys().cloned().collect();
        got.sort_unstable();
        got
    };
    let doc = c.new_doc("old-app.md", "old app: ");
    let mut text = "old app: ".to_string();
    // `doc` relative to its workspace, as the app sends it.
    let dial = |extra: String| format!("ws://127.0.0.1:{}/cli/docs/live?doc=old-app.md&workspace={}&root=source{extra}&token={}", c.port, enc(&c.ws.to_string_lossy()), enc(&c.pat));
    for visit in ["the first visit", "the next day"] {
        let mut t = tab_at(&dial(String::new()), visit).await;
        assert_eq!(fields(&t.welcome), FIELDS, "{visit}: the welcome's fields");
        assert_eq!(t.welcome["text"].as_str(), Some(text.as_str()), "{visit}");
        t.types(&mut text, 'x', visit).await;
        let mut back = tab_at(&dial(format!("&resume={}&prev={}", t.version, t.client)), visit).await;
        let without_text: Vec<&str> = FIELDS.into_iter().filter(|f| *f != "text").collect();
        assert_eq!(fields(&back.welcome), without_text, "{visit}: the fields on a reconnect");
        back.types(&mut text, 'y', visit).await;
        back.closes().await;
        c.connections(&doc, 0).await;
        next_day();
    }
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 2, "the first visit's two writers, taken back the next day");
    assert_eq!(daemon_text(c.port, &doc).1, text);
}

// ── e. Two people ────────────────────────────────────────────────────

/// Two people take turns, and are there together, over five days: each has
/// one writer, never the other's.
async fn two_people_never_get_each_others_writer(c: Arc<Ctx>) {
    let doc = c.new_doc("two-tabs.md", "both: ");
    let mut text = "both: ".to_string();
    for day in 1..=5 {
        let what = format!("day {day}");
        let mut p = tab(c.port, &c.pat, &doc, "", &what).await;
        p.types(&mut text, 'p', &what).await;
        // On odd days Pat stays while Robin is there. On even days Pat has
        // left a day before: Pat's writer is the only one nobody holds.
        let mut stays = Some(p);
        if day % 2 == 0 {
            stays.take().expect("Pat's tab").closes().await;
            c.connections(&doc, 0).await;
            next_day();
        }
        let mut r = tab(c.port, &c.robin, &doc, "", &what).await;
        assert_ne!(r.welcome["self"], J::from("person:pat"), "two people");
        r.types(&mut text, 'r', &what).await;
        r.closes().await;
        if let Some(p) = stays {
            p.closes().await;
        }
        c.connections(&doc, 0).await;
        next_day();
    }
    let (pats, robins) = (c.stored_writers(&doc, "person:pat"), c.stored_writers(&doc, "person:robin"));
    assert_eq!((pats.len(), robins.len()), (1, 1), "one writer each: Pat {pats:?}, Robin {robins:?}");
    assert_eq!(daemon_text(c.port, &doc).1, text);
}

// ── f. A document that is full already ───────────────────────────────

/// A document that 128 visits filled before K2 sent a key (each joined as
/// K2 joined then): it takes typing again, and then levels off.
async fn a_document_with_128_old_writers_levels_off(c: Arc<Ctx>) {
    let doc = c.new_doc("full.md", "full: ");
    let mut text = "full: ".to_string();
    let first = tab(c.port, &c.pat, &doc, "", "to load it").await;
    let pid = first.welcome["self"].as_str().expect("self").to_string();
    let s = c.session(&doc).expect("loaded");
    let key = pid.strip_prefix("person:").expect("a person").to_string();
    let pat = DocCaller::Person { key, via: "tab" };
    for n in 0..128u8 {
        a_moment_later();
        let conn = s.join(pat.participant(None), Stay::Held).expect("join without a key").conn;
        text.push(char::from(b'a' + n % 26));
        s.replace_text(conn, "source", &text).expect("an old visit's edit");
        s.leave(conn).expect("leave");
    }
    drop(s);
    first.closes().await;
    c.connections(&doc, 0).await;
    let full = c.stored_writers(&doc, &pid).len();
    assert!(full >= 128, "the document holds the old writers: {full}");
    next_day();
    for day in 1..=5 {
        for visit in 1..=3 {
            let what = format!("full document, day {day}, visit {visit}");
            let mut t = tab(c.port, &c.pat, &doc, "", &what).await;
            t.types(&mut text, '+', &what).await;
            t.closes().await;
            c.connections(&doc, 0).await;
        }
        let now = c.stored_writers(&doc, &pid).len();
        assert!(now <= full + 3, "day {day}: at most three more than the {full} it had: {now}");
        next_day();
    }
    assert_eq!(daemon_text(c.port, &doc).1, text, "every edit is in the document");
}

// ── g. A purge in between ────────────────────────────────────────────

/// K2 has no route that erases a person from a live text document (the
/// route says so), so the kit's own purge runs on the daemon's open
/// session: the history, then everything about Pat. Pat's next visits type,
/// and share one new writer after it.
async fn after_a_purge_the_next_visit_works(c: Arc<Ctx>) {
    let doc = c.new_doc("purged.md", "purged: ");
    let mut text = "purged: ".to_string();
    let mut t = tab(c.port, &c.pat, &doc, "", "before").await;
    let pid = t.welcome["self"].as_str().expect("self").to_string();
    t.types(&mut text, 'a', "before").await;
    t.closes().await;
    c.connections(&doc, 0).await;
    let r = http(
        c.port,
        "POST",
        &format!("/cli/docs/erase?token={OWNER}&path={}", enc(&doc)),
        Some(&json!({"participant": pid, "pseudonym": "former member"}).to_string()),
    );
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(json_of(&r)["error"]["code"], "comments_any_file_only", "no such route for live text: {}", r.body);
    let erase = PurgeScope::Participant { pid: pid.clone(), pseudonym: "former member".into() };
    for (n, scope) in [PurgeScope::History, erase].into_iter().enumerate() {
        next_day();
        let s = {
            // Loaded again if the day unloaded it.
            assert_eq!(daemon_text(c.port, &doc).1, text, "purge {n}: the text before it");
            c.session(&doc).expect("loaded")
        };
        let owner = DocCaller::Person { key: "owner".into(), via: "tab" }.participant(None);
        let conn = s.join(owner, Stay::Held).expect("the owner").conn;
        s.purge(conn, PurgeRequest::new(scope)).unwrap_or_else(|e| panic!("purge {n}: {e}"));
        s.leave(conn).expect("leave");
        drop(s);
        let before = c.stored_writers(&doc, &pid).len();
        for day in 1..=3 {
            let what = format!("purge {n}, day {day}");
            next_day();
            let mut t = tab(c.port, &c.pat, &doc, "", &what).await;
            assert_eq!(t.welcome["text"].as_str(), Some(text.as_str()), "{what}: the live text stays");
            t.types(&mut text, 'b', &what).await;
            t.closes().await;
            c.connections(&doc, 0).await;
        }
        assert_eq!(c.stored_writers(&doc, &pid).len(), before + 1, "purge {n}: one new writer over three days");
    }
    assert_eq!(daemon_text(c.port, &doc).1, text);
}

// ── h. An edit without an answer ─────────────────────────────────────

/// The app sends an edit, its connection drops before the answer, and it
/// comes back within the day: it looks for its edit in the `since` reply
/// under its old client id, finds it once, and nobody else typed as it. The
/// new connection and another tab of the same person have other ids.
async fn an_unanswered_edit_is_still_found_under_the_old_client_id(c: Arc<Ctx>) {
    let doc = c.new_doc("unanswered.md", "edit: ");
    let mut watcher = tab(c.port, &c.robin, &doc, "", "someone watching").await;
    let mut a = tab(c.port, &c.pat, &doc, "", "the app").await;
    a_moment_later();
    a.s.send(json!({"type":"edit","op":1,"root":"source","base":a.version,"hunks":[{"start":6,"end":6,"insert":"mine"}]})).await;
    // It landed: the watcher sees it. The app is never told (its connection
    // is half dead: still there for the daemon, and nothing reads it).
    let (landed, _) = watcher.s.until("the edit lands", |f| ty(f) == "change").await;
    assert_eq!(landed["event"]["client"].as_u64(), Some(a.client), "{landed}");
    let mut other = tab(c.port, &c.pat, &doc, "", "Pat's other tab").await;
    let mut text = "edit: mine".to_string();
    other.types(&mut text, '!', "Pat's other tab").await;
    let mut back = tab(c.port, &c.pat, &doc, &format!("&resume={}&prev={}", a.version, a.client), "the app again").await;
    assert_eq!(BTreeSet::from([a.client, back.client, other.client]).len(), 3, "three connections, three client ids");
    back.s.send(json!({"type":"since","op":2,"version":a.version})).await;
    let (since, _) = back.s.until("since", |f| f["op"] == 2).await;
    assert_eq!(ty(&since), "events", "{since}");
    let mine: Vec<&J> = since["events"].as_array().expect("events").iter().filter(|e| e["client"].as_u64() == Some(a.client)).collect();
    assert_eq!(mine.len(), 1, "exactly one change under the old client id: {since}");
    assert_eq!(mine[0]["kind"], "edit", "{since}");
    assert_eq!(mine[0]["hunks"], json!([{"start":6,"end":6,"insert":"mine"}]), "the edit that had no answer: {since}");
    assert_eq!(daemon_text(c.port, &doc).1, text, "it is in the document once");
}

// ── i. Asleep for longer than the park ───────────────────────────────

/// The changes in a `since` reply that the app takes for the edit it has no
/// answer for (the kit client's `LiveText.isOwn`): an `edit` with the same
/// hunks, under the client id it was sent on or the new connection's.
fn taken_as_its_own(since: &J, sent_on: u64, now: u64, hunks: &J) -> usize {
    assert_eq!(ty(since), "events", "{since}");
    let events = since["events"].as_array().expect("events");
    events.iter().filter(|e| e["kind"] == "edit" && e["hunks"] == *hunks && e["client"].as_u64().is_some_and(|c| c == sent_on || c == now)).count()
}

/// Every client id in a `since` reply.
fn named(since: &J) -> BTreeSet<u64> {
    since["events"].as_array().expect("events").iter().map(|e| e["client"].as_u64().expect("client")).collect()
}

/// Pat's laptop goes to sleep with an edit that never reached the daemon.
/// Past the park Pat opens the document on another machine, which gets the
/// laptop's writer, and types the very same words at the very same place.
/// The laptop wakes and reconnects (`resume`, `prev`): none of the other
/// machine's changes is its own, so the app knows that its words did not
/// arrive and sends them again. The other machine's tab stays open.
async fn a_tab_back_from_a_long_sleep_hears_that_its_edit_never_arrived(c: Arc<Ctx>) {
    let doc = c.new_doc("asleep.md", "asleep: ");
    let laptop = tab(c.port, &c.pat, &doc, "", "the laptop").await;
    let (old, at) = (laptop.client, laptop.version);
    let lost = json!([{"start": 8, "end": 8, "insert": "z"}]);
    laptop.closes().await;
    c.connections(&doc, 0).await;
    past_the_park();
    let mut text = "asleep: ".to_string();
    let mut desktop = tab(c.port, &c.pat, &doc, "", "the desktop").await;
    desktop.types(&mut text, 'z', "the desktop").await;

    let mut back = tab(c.port, &c.pat, &doc, &format!("&resume={at}&prev={old}"), "the laptop again").await;
    back.s.send(json!({"type":"since","op":2,"version":at})).await;
    let (since, _) = back.s.until("since", |f| f["op"] == 2).await;
    assert_eq!(taken_as_its_own(&since, old, back.client, &lost), 0, "the desktop's words taken for the laptop's lost ones: {since}");
    assert_eq!(named(&since), BTreeSet::from([desktop.client]), "the change names the desktop's connection: {since}");
    assert_eq!(BTreeSet::from([old, desktop.client, back.client]).len(), 3, "three connections, three client ids");
    // Sent again: in, once more than before. And the desktop was not thrown
    // out by the laptop's `prev`: its next edit is answered.
    back.types(&mut text, 'z', "the laptop sends its words again").await;
    let (told, _) = desktop.s.until("the desktop hears of it", |f| ty(f) == "change").await;
    assert_eq!(told["event"]["client"].as_u64(), Some(back.client), "{told}");
    desktop.version = told["event"]["version"].as_u64().expect("version");
    desktop.types_as(2, &mut text, 'd', "the desktop's tab, still open").await;
    back.closes().await;
    desktop.closes().await;
    c.connections(&doc, 0).await;
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 2, "two tabs at once, two writers; the laptop's first one was reused");
    assert_eq!(text, "asleep: zzd");
    assert_eq!(daemon_text(c.port, &doc).1, text, "the words from both machines, each once");
}

/// The same sleep, but the edit had landed and only its answer was lost.
/// Another tab of Pat's types on the same writer, and the document closes
/// and loads again (what a restart of the daemon does to it) before the
/// laptop is back: it finds exactly its own edit.
async fn a_tab_back_from_a_long_sleep_finds_its_edit_that_landed(c: Arc<Ctx>) {
    let doc = c.new_doc("asleep-landed.md", "asleep: ");
    let mut watcher = tab(c.port, &c.robin, &doc, "", "someone watching").await;
    let mut laptop = tab(c.port, &c.pat, &doc, "", "the laptop").await;
    let (old, at) = (laptop.client, laptop.version);
    let sent = json!([{"start": 8, "end": 8, "insert": "z"}]);
    a_moment_later();
    laptop.s.send(json!({"type":"edit","op":1,"root":"source","base":at,"hunks":sent})).await;
    let (landed, _) = watcher.s.until("the edit lands", |f| ty(f) == "change").await;
    assert_eq!(landed["event"]["client"].as_u64(), Some(old), "{landed}");
    laptop.closes().await;
    watcher.closes().await;
    c.connections(&doc, 0).await;
    past_the_park();
    let mut text = "asleep: z".to_string();
    let mut other = tab(c.port, &c.pat, &doc, "", "Pat's other tab").await;
    other.types(&mut text, 'z', "Pat's other tab").await;
    let others = other.client;
    other.closes().await;
    c.connections(&doc, 0).await;
    assert_eq!(c.kept_writers(&doc, "person:pat").await, 1, "the other tab wrote as the laptop's writer");

    let mut back = tab(c.port, &c.pat, &doc, &format!("&resume={at}&prev={old}"), "the laptop again").await;
    back.s.send(json!({"type":"since","op":2,"version":at})).await;
    let (since, _) = back.s.until("since", |f| f["op"] == 2).await;
    assert_eq!(taken_as_its_own(&since, old, back.client, &sent), 1, "exactly its own edit, after the reload: {since}");
    assert_eq!(named(&since), BTreeSet::from([old, others]), "each change names its own connection: {since}");
    back.types(&mut text, '!', "the laptop goes on").await;
    assert_eq!(daemon_text(c.port, &doc).1, "asleep: zz!", "nothing lost, nothing twice");
}

// ── j. People who may only read ──────────────────────────────────────

impl Ctx {
    /// A document in the workspace's agent folder: an Admin edits it, a
    /// Member only reads it (`host::cap_agent_folder`). The one kind of text
    /// document K2 lets a login read and not write.
    fn new_agent_doc(&self, name: &str, text: &str) -> String {
        let dir = self.ws.join(".k2").join("agent").join("work");
        std::fs::create_dir_all(&dir).expect("the agent folder");
        let p = dir.join(name);
        std::fs::write(&p, text).expect("a document");
        p.to_string_lossy().to_string()
    }
}

/// Opens `doc` as someone who may only read; the socket and its client id.
async fn reads(port: u16, token: &str, doc: &str, what: &str) -> (Live, u64) {
    let mut s = open(&live_url(port, token, doc, "")).await;
    let w = s.next(&format!("{what}: welcome")).await;
    assert_eq!((ty(&w), w["rights"].as_str()), ("welcome", Some("read")), "{what}: {w}");
    let client = w["client"].as_u64().unwrap_or_else(|| panic!("{what}: client: {w}"));
    (s, client)
}

/// More reading visits than a document has room for writers (4,200; K2's cap
/// is 4,096), by people who may only read, while the owner has it open. Then
/// an Admin types: it lands, with one writer, and no reader has any. (K2's
/// socket takes no App guests: `person_writer.rs` has 200 of them.)
async fn many_who_only_read_leave_the_document_open_to_who_types(c: Arc<Ctx>) {
    const TABS: usize = 16;
    const VISITS: usize = 4_200;
    let doc = c.new_agent_doc("handbook.md", "handbook: ");
    login_member(c.port, "casey");
    let admin = role(&c, "casey", "admin");
    let owner = tab(c.port, OWNER, &doc, "", "the owner's tab").await;
    let began = std::time::Instant::now();
    let readers: Vec<_> = (0..TABS)
        .map(|n| {
            let (c, doc) = (c.clone(), doc.clone());
            tokio::spawn(async move {
                let token = if n % 2 == 0 { &c.pat } else { &c.robin };
                for v in 0..VISITS.div_ceil(TABS) {
                    let (mut s, _) = reads(c.port, token, &doc, &format!("reader {n}, visit {v}")).await;
                    s.sink.send(Message::Close(None)).await.expect("close");
                }
            })
        })
        .collect();
    for r in readers {
        r.await.unwrap_or_else(|e| panic!("a reader: {e}"));
    }
    println!("[person-writers] {VISITS} reading visits took {:?}", began.elapsed());
    c.connections(&doc, 1).await;
    let mut text = "handbook: ".to_string();
    let mut t = tab(c.port, &admin, &doc, "", "an Admin's tab").await;
    t.types(&mut text, '!', "an Admin, after everybody read").await;
    t.closes().await;
    owner.closes().await;
    c.connections(&doc, 0).await;
    assert_eq!(c.kept_writers(&doc, "person:casey").await, 1, "one writer for who typed");
    for reader in ["person:pat", "person:robin"] {
        assert_eq!(c.stored_writers(&doc, reader).len(), 0, "none for {reader}, who only read");
    }
    assert_eq!(daemon_text(c.port, &doc).1, text);
}

/// The owner changes `name`'s role. Between Member and Admin that signs the
/// login out, so this signs in again and gives the new session.
fn role(c: &Ctx, name: &str, role: &str) -> String {
    let body = json!({"username": name, "role": role}).to_string();
    let r = http(c.port, "POST", &format!("/cli/users/set-role?token={OWNER}"), Some(&body));
    assert_eq!(r.status, 200, "set-role: {}", r.body);
    let login = json!({"username": name, "password": "correct-horse-battery-staple-9"}).to_string();
    let r = http(c.port, "POST", "/cli/auth/login", Some(&login));
    assert_eq!(r.status, 200, "login: {}", r.body);
    json_of(&r)["token"].as_str().unwrap_or_else(|| panic!("login: {}", r.body)).to_string()
}

/// Reads; is made an Admin, writes, leaves; comes back and writes; is a
/// Member again and reads; an Admin again and writes: one writer, the same
/// all along. (A role change signs a login out, so over K2's socket the
/// right always changes between two connections; `person_writer.rs` changes
/// it while the document is open, as the kit can.)
async fn a_right_to_write_that_comes_and_goes_keeps_one_writer(c: Arc<Ctx>) {
    let doc = c.new_agent_doc("rights.md", "rights: ");
    let mut text = "rights: ".to_string();
    let mut token = login_member(c.port, "jordan");
    let mut writers = BTreeSet::new();
    for (n, may_write) in [false, true, true, false, true, false, true].into_iter().enumerate() {
        let what = format!("visit {n}, may write: {may_write}");
        if n > 0 {
            token = role(&c, "jordan", if may_write { "admin" } else { "member" });
        }
        if may_write {
            let mut t = tab(c.port, &token, &doc, "", &what).await;
            t.types(&mut text, 'w', &what).await;
            t.closes().await;
        } else {
            let (mut s, _) = reads(c.port, &token, &doc, &what).await;
            s.send(json!({"type":"edit","op":1,"root":"source","base":1,"hunks":[{"start":0,"end":0,"insert":"no"}]})).await;
            let (no, _) = s.until(&format!("{what}: the refusal"), |f| f["op"] == 1).await;
            assert_eq!(ty(&no), "refused", "{what}: {no}");
            s.sink.send(Message::Close(None)).await.expect("close");
        }
        c.connections(&doc, 0).await;
        writers.extend(c.stored_writers(&doc, "person:jordan"));
        assert!(writers.len() <= 1, "{what}: the same writer as before: {writers:?}");
        past_the_park();
    }
    assert_eq!(writers.len(), 1, "one writer for every visit that wrote");
    assert_eq!(daemon_text(c.port, &doc).1, "rights: wwww", "every edit landed");
    assert_eq!(text, "rights: wwww");
}

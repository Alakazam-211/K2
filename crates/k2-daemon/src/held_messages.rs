//! Messages that wait for a prompt on the agent's screen to be answered
//! (0.47.5).
//!
//! A message never answers an open prompt: while [`crate::prompt_gate`]
//! names one, `workspace_msg` types nothing at all and the message comes
//! here. Its sender is told it is held. When the prompt is answered it is
//! typed in, in the order it was sent, once.
//!
//! - **Kept.** The whole text is in the delivery journal (SQLite, a row
//!   whose lane starts with `held:`), written in one transaction with its
//!   delivery row's `held_at_prompt` (`k2 msg log`, `k2 msg show`), so a
//!   restart keeps it ([`restore`]).
//! - **Order.** While one waits for a session, the next one to that
//!   session waits behind it ([`queue_behind`]), prompt or not.
//! - **Never twice.** The row is marked just before the text is typed. One
//!   found marked at boot may have arrived: it goes to the inbox, which
//!   says so, never to the terminal. A message whose text went in before a
//!   prompt opened, with its Enter held back, is finished with Enter alone
//!   when its text is still in the input box (`workspace_msg`).
//! - **24 hours** ([`k2_core::msg_hold`]), counted from the send: then the
//!   recipient's inbox. The order there: the row says it is being moved,
//!   the inbox item is written (once: it carries the delivery id), and one
//!   transaction writes the outcome and drops the text. An item that can't
//!   be written is tried every 5 minutes for another 24 hours.
//! - **A Thread message** carries `delivery` on its doc meanwhile
//!   (`thread-delivery-state-v1`), and every change sends its frame.
//! - A caller that has its own way to try again (Space chat, whose text
//!   never goes on disk; a Postal message, which goes to the inbox at
//!   once; the compose box, which keeps the words) says so with
//!   [`refusing`]: it is refused as before. Only a text already in the
//!   input box is then held, in memory, for its Enter. A Postal message's
//!   stored file is its text meanwhile: its hold's id is the Postal
//!   delivery id, and its Enter or its give-up ends the landing
//!   ([`crate::postal_net::receive::typed_hold_ended`]); a restart leaves
//!   the file for Postal to settle to the inbox, never typed again.
//!
//! One daemon thread looks at the waiting sessions every [`TICK`], only
//! while there are some. It reads screens; it writes nothing to a terminal
//! that has a prompt open.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::db::DbLock;
use k2_core::delivery_journal as journal;
use k2_core::hire::deliveries;
use k2_core::log_debug;
use k2_core::msg_hold::{self, Landed};
use k2_core::overlay::doc;
use k2_core::session::SessionId;

use crate::workspace_msg;

/// `state` of a held message's answer and delivery row.
pub(crate) const STATE: &str = "held_at_prompt";

const TICK: Duration = Duration::from_millis(400);

/// How long a session's screen must have had no prompt before its messages
/// go in: a CLI with several requests closes one prompt and opens the next.
const CLEAR_FOR: Duration = Duration::from_millis(900);

/// How long between two tries for a session that isn't running.
const GONE_RETRY: Duration = Duration::from_secs(10);

/// Why a message is given up when its session ended and nothing else
/// answers at that address.
const SESSION_ENDED: &str = "the agent's session ended before the prompt was answered";

/// Why a message found half typed at boot isn't typed again.
const CUT_OFF: &str = concat!(
    k2_core::product_name!(),
    " restarted while it was being typed in, so it may have reached the agent too"
);

// The same for the person who reads the Thread (`delivery.reason`): whole
// sentences, never any of the message's text.
const SAY_TOO_LONG: &str = "The agent didn't take it within 24 hours.";
const SAY_SESSION_ENDED: &str = "The agent's session ended before its question was answered.";
const SAY_CUT_OFF: &str = concat!(k2_core::product_name!(), " restarted while typing it in, so the agent may have it too.");
/// The agent it was sent to can't be reached ([`Tried::Never`]).
pub(crate) const SAY_UNREACHABLE: &str = "The agent can't be reached.";
/// ... by this login.
pub(crate) const SAY_NOT_ALLOWED: &str = "This login may not type into that agent's terminal.";
const SAY_UNREADABLE: &str = concat!(k2_core::product_name!(), " restarted and couldn't read it back.");
// Why it isn't in the inbox either.
const SAY_NO_WORKSPACE: &str = "Its workspace isn't on this server any more.";
const SAY_UNWRITABLE: &str = "Its folder can't be written.";

// ── What a caller says about its send ─────────────────────────────────

/// A Thread message's doc, which shows that it waits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ThreadDoc {
    pub addr: String,
    pub doc_id: String,
}

#[derive(Debug, Clone, Default)]
struct Context {
    refuse: bool,
    releasing: bool,
    thread: Option<ThreadDoc>,
    once: Option<String>,
}

thread_local! {
    static CONTEXT: RefCell<Context> = RefCell::new(Context::default());
}

fn in_context<R>(change: impl FnOnce(&mut Context), f: impl FnOnce() -> R) -> R {
    struct Restore(Context);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = std::mem::take(&mut self.0);
            CONTEXT.with(|c| *c.borrow_mut() = before);
        }
    }
    let before = CONTEXT.with(|c| c.borrow().clone());
    let _restore = Restore(before.clone());
    let mut now = before;
    change(&mut now);
    CONTEXT.with(|c| *c.borrow_mut() = now);
    f()
}

/// Run `f` (a send) without holding: an open prompt refuses it, nothing is
/// typed and nothing is kept.
pub(crate) fn refusing<R>(f: impl FnOnce() -> R) -> R {
    in_context(|c| c.refuse = true, f)
}

/// Run `f` (a person's Thread message on its way to the agent) so that the
/// message's doc says when it waits. `doc_id` is `None` for a line that no
/// doc carries.
pub(crate) fn for_thread<R>(addr: &str, doc_id: Option<&str>, f: impl FnOnce() -> R) -> R {
    let thread = doc_id.map(|d| ThreadDoc { addr: addr.to_string(), doc_id: d.to_string() });
    in_context(|c| c.thread = thread, f)
}

/// Run `f` (something that fires again and again, a heartbeat) so that the
/// same `text` waits at most once for a session: a prompt left open all
/// night must not end in a hundred copies.
pub(crate) fn once<R>(text: &str, f: impl FnOnce() -> R) -> R {
    let key = deliveries::body_sha256(text);
    in_context(|c| c.once = Some(key), f)
}

// ── The store ─────────────────────────────────────────────────────────

/// Given up on the agent: why, and since when its inbox item is owed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct GaveUp {
    why: String,
    /// The same as a sentence for the Thread.
    #[serde(default)]
    say: String,
    at: i64,
}

/// One held message, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Item {
    session: String,
    /// What is typed: stamped and cleaned already.
    payload: String,
    #[serde(default)]
    untrusted: bool,
    /// The text went in before the prompt opened; its Enter didn't.
    #[serde(default)]
    typed: bool,
    /// The text was accepted and only the steps after it are owed (one was
    /// refused: the program wasn't reading). Retried with those steps only,
    /// never decided from the screen.
    #[serde(default)]
    submit_only: bool,
    /// How many steps after the text went in already (a custom flow's
    /// Space or Esc is never sent twice).
    #[serde(default)]
    submit_from: u32,
    /// The address it was sent to, for a session that has ended since.
    #[serde(default)]
    address: Option<String>,
    /// It may wake the agent.
    #[serde(default)]
    wake: bool,
    /// The recipient's folder (its inbox).
    #[serde(default)]
    workspace: Option<String>,
    from: String,
    via: String,
    #[serde(default)]
    delivery_id: Option<String>,
    #[serde(default)]
    acting: Option<String>,
    /// The agent's own person's post (`admin_agent::provenance`).
    #[serde(default)]
    person: Option<String>,
    #[serde(default)]
    thread: Option<ThreadDoc>,
    #[serde(default)]
    once: Option<String>,
    #[serde(default)]
    gave_up: Option<GaveUp>,
}

#[derive(Clone)]
struct Entry {
    id: String,
    sent_at: i64,
    item: Item,
    db: Arc<DbLock>,
    /// Never on disk ([`refusing`]).
    memory_only: bool,
    /// Not before this (a session that isn't running, an inbox retry).
    not_before: Option<Instant>,
}

impl Entry {
    /// Write what changed, and whether its typing has begun.
    fn save(&self, started_at: Option<i64>) {
        if self.memory_only {
            return;
        }
        let Ok(body) = serde_json::to_string(&self.item) else { return };
        let conn = self.db.lock();
        if let Err(e) = journal::update_held(&conn, &self.id, &body, started_at) {
            log_debug!("[held] {}: not saved: {e}", self.id);
        }
    }

    /// One transaction: `f` writes the outcome, and the kept text goes.
    fn finish(&self, f: impl FnOnce(&rusqlite::Connection, &str) -> rusqlite::Result<()>) {
        let conn = self.db.lock();
        let done = conn.unchecked_transaction().and_then(|tx| {
            if let Some(id) = self.item.delivery_id.as_deref() {
                f(&tx, id)?;
            }
            journal::finish(&tx, &self.id)?;
            tx.commit()
        });
        if let Err(e) = done {
            log_debug!("[held] {}: outcome not written: {e}", self.id);
        }
    }

    /// Run `f` on this message's database (a test's own, on another thread).
    fn on_its_db<R>(&self, f: impl FnOnce() -> R) -> R {
        #[cfg(test)]
        {
            k2_core::db::with_scoped_handle(self.db.clone(), f)
        }
        #[cfg(not(test))]
        f()
    }
}

#[derive(Default)]
struct Waiting {
    entries: Vec<Entry>,
    /// Sessions whose messages are being typed in now, and items on their
    /// way to the inbox.
    busy: HashSet<String>,
    clear_since: HashMap<String, Instant>,
    running: bool,
    /// Postal messages whose typed hold ended (its Enter went in, or it was
    /// given up) and whose landing is being finished: still theirs, so a
    /// look at the stored file meanwhile leaves it alone.
    postal_ending: HashSet<String>,
}

static WAITING: LazyLock<Mutex<Waiting>> = LazyLock::new(|| Mutex::new(Waiting::default()));

fn waiting() -> MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ── Holding ───────────────────────────────────────────────────────────

/// A message for `session` must wait behind one that already waits there.
/// Never for a send that is refused instead ([`refusing`]), nor for the one
/// being typed in.
pub(crate) fn queue_behind(session: &SessionId) -> bool {
    let skip = CONTEXT.with(|c| {
        let c = c.borrow();
        c.refuse || c.releasing
    });
    if skip {
        return false;
    }
    let sid = session.to_string();
    waiting().entries.iter().any(|e| e.item.session == sid && e.item.gave_up.is_none())
}

/// Is Postal message `delivery_id` typed at a prompt here, its Enter
/// still owed (or its landing being finished)? False after a restart.
pub(crate) fn postal_typed_waits(delivery_id: &str) -> bool {
    let w = waiting();
    w.postal_ending.contains(delivery_id) || w.entries.iter().any(|e| e.memory_only && e.id == delivery_id)
}

/// Postal finished the landing of `delivery_id` ([`postal_typed_waits`]).
pub(crate) fn postal_ended(delivery_id: &str) {
    waiting().postal_ending.remove(delivery_id);
}

/// A Postal message typed at a prompt and held in memory for its Enter:
/// its id is its Postal delivery id, and its stored file is its text.
fn postal_typed(e: &Entry) -> bool {
    e.memory_only && k2_core::postal::files::has_inbound(&e.id)
}

/// Its hold ended (`gave_up`: why it was given up; `None`: its Enter went
/// in): Postal finishes its landing on the message's lane. Marked first,
/// so the stored file is never taken for one a restart left.
fn end_postal(e: &Entry, gave_up: Option<&str>) {
    waiting().postal_ending.insert(e.id.clone());
    e.on_its_db(|| crate::postal_net::receive::typed_hold_ended(&e.id, gave_up));
}

/// One message to hold.
pub(crate) struct Hold<'a> {
    pub session: &'a str,
    pub payload: &'a str,
    pub untrusted: bool,
    /// Its text is in the input box already.
    pub typed: bool,
    /// Its text was accepted; only the steps after it are owed, from
    /// `submit_from` on.
    pub submit_only: bool,
    pub submit_from: u32,
    /// The address it was sent to, when it has one besides the session.
    pub address: Option<&'a str>,
    pub wake: bool,
    pub from: &'a str,
    pub via: &'a str,
    pub delivery_id: Option<&'a str>,
    pub attempts: Option<i64>,
}

/// Hold a message. False: it isn't held (the caller [`refusing`]s, or it
/// couldn't be kept), so its sender must not be told it is.
pub(crate) fn hold(h: Hold<'_>) -> bool {
    let ctx = CONTEXT.with(|c| c.borrow().clone());
    if ctx.refuse && !h.typed {
        return false;
    }
    if let Some(key) = ctx.once.as_deref().filter(|_| !h.typed) {
        let twice = waiting().entries.iter().any(|e| e.item.session == h.session && e.item.once.as_deref() == Some(key) && e.item.gave_up.is_none());
        if twice {
            log_debug!("[held] session={} the same text already waits; not held twice via={}", h.session, h.via);
            return true;
        }
    }
    let Some(db) = k2_core::db::try_shared() else { return false };
    let entry = Entry {
        id: h.delivery_id.map(str::to_string).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        sent_at: now_ms(),
        item: Item {
            session: h.session.to_string(),
            payload: h.payload.to_string(),
            untrusted: h.untrusted,
            typed: h.typed,
            submit_only: h.submit_only,
            submit_from: h.submit_from,
            address: h.address.map(str::to_string),
            wake: h.wake,
            workspace: workspace_of(h.session, h.address),
            from: h.from.to_string(),
            via: h.via.to_string(),
            delivery_id: h.delivery_id.map(str::to_string).filter(|_| !ctx.refuse),
            acting: k2_core::terminal::write_floor::acting(),
            person: crate::admin_agent::provenance::current_person(),
            thread: ctx.thread,
            once: ctx.once,
            gave_up: None,
        },
        db,
        memory_only: ctx.refuse,
        not_before: None,
    };
    if !entry.memory_only {
        if let Err(e) = keep(&entry, h.attempts) {
            log_debug!("[held] session={} couldn't be kept ({e}); {}", h.session, if h.typed { "in memory only" } else { "not held" });
            if !h.typed {
                return false;
            }
        }
    }
    log_debug!(
        "[held] {} waits for a prompt to be answered: session={} via={} typed={} kept={}",
        entry.id,
        h.session,
        h.via,
        h.typed,
        !entry.memory_only
    );
    let (id, thread) = (entry.id.clone(), entry.item.thread.clone());
    {
        let mut w = waiting();
        w.clear_since.remove(h.session);
        // A text already in the input box is ahead of everything.
        let at = match h.typed {
            true => w.entries.iter().position(|e| e.item.session == h.session).unwrap_or(w.entries.len()),
            false => w.entries.len(),
        };
        w.entries.insert(at, entry);
    }
    // Only while it still waits: it can be typed in before this line.
    if let Some(t) = thread.as_ref() {
        show_on_thread(t, Some(STATE), None);
        if !waiting().entries.iter().any(|e| e.id == id) {
            show_on_thread(t, None, None);
        }
    }
    start();
    true
}

/// The journal row and the delivery row's `held_at_prompt`, together.
fn keep(e: &Entry, attempts: Option<i64>) -> Result<(), String> {
    let body = serde_json::to_string(&e.item).map_err(|e| e.to_string())?;
    let conn = e.db.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    journal::record_held(&tx, &e.id, &e.item.session, &body, e.sent_at).map_err(|e| e.to_string())?;
    if let Some(id) = e.item.delivery_id.as_deref() {
        deliveries::hold_at_prompt(&tx, id, Some(&e.item.session), msg_hold::HELD_AT_PROMPT, attempts).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// The recipient's folder: the address's workspace, else the registered
/// workspace the session runs in.
fn workspace_of(session: &str, address: Option<&str>) -> Option<String> {
    use workspace_msg::MsgTarget;
    if let Some(MsgTarget::WorkspaceCanonical { path } | MsgTarget::Sidecar { path, .. }) = address.and_then(workspace_msg::resolve_msg_target) {
        return Some(path);
    }
    let live = SessionId::parse(session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s))?;
    crate::activity_store::project_for_cwd(&live.cwd()).map(|(_, path)| path)
}

// ── The look ──────────────────────────────────────────────────────────

fn start() {
    if std::mem::replace(&mut waiting().running, true) {
        return;
    }
    if let Err(e) = crate::rt::spawn("k2-held", run) {
        log_debug!("[held] the look at waiting sessions did not start: {e}");
        waiting().running = false;
    }
}

fn run() {
    loop {
        std::thread::sleep(TICK);
        {
            let mut w = waiting();
            if w.entries.is_empty() {
                w.running = false;
                w.clear_since.clear();
                return;
            }
        }
        pass(now_ms());
    }
}

/// One look at everything that waits.
fn pass(now: i64) {
    let entries: Vec<Entry> = waiting().entries.clone();
    let mut seen: HashSet<&str> = HashSet::new();
    for e in &entries {
        if e.item.gave_up.is_some() || now - e.sent_at >= msg_hold::HELD_MAX_AGE_MS {
            if e.not_before.is_none_or(|t| Instant::now() >= t) {
                let id = e.id.clone();
                spawn_once(&e.id, move || give_up(&id, now));
            }
            continue;
        }
        if seen.insert(&e.item.session) && may_go(e) {
            let session = e.item.session.clone();
            spawn_once(&e.item.session, move || release(&session));
        }
    }
}

/// Run `f` on its own thread unless one already runs for `key`.
fn spawn_once(key: &str, f: impl FnOnce() + Send + 'static) {
    if !waiting().busy.insert(key.to_string()) {
        return;
    }
    let done = key.to_string();
    let spawned = crate::rt::spawn("k2-held-out", move || {
        struct Done(String);
        impl Drop for Done {
            fn drop(&mut self) {
                waiting().busy.remove(&self.0);
            }
        }
        let _done = Done(done);
        f();
    });
    if let Err(e) = spawned {
        log_debug!("[held] not started: {e}");
        waiting().busy.remove(key);
    }
}

/// May the first message waiting for this session be tried now?
fn may_go(e: &Entry) -> bool {
    if e.not_before.is_some_and(|t| Instant::now() < t) {
        return false;
    }
    let session = &e.item.session;
    let known = SessionId::parse(session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s));
    // Not in the map, yet alive: ptyd kept it through the restart and it
    // isn't adopted yet. Sending to its address now could wake a second
    // session for an agent that is running; it is adopted in a moment.
    if known.is_none() && crate::session_liveness::is_live(session) {
        return false;
    }
    let Some(live) = known.filter(|l| l.is_child_alive()) else { return true };
    // 0357 off: what waits goes in now, in order, as before 0.47.5.
    if !crate::workspace_msg::hold_on(&live) {
        return true;
    }
    if crate::prompt_gate::open_prompt_in(&live).is_some() {
        waiting().clear_since.remove(session);
        return false;
    }
    let since = *waiting().clear_since.entry(session.clone()).or_insert_with(Instant::now);
    since.elapsed() >= CLEAR_FOR
}

// ── Typing it in ──────────────────────────────────────────────────────

/// How one try ended.
/// How far a message got in one session: its text in (`typed`), and when
/// it was accepted with steps owed, how many of those went in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Progress {
    pub typed: bool,
    pub submit_only: bool,
    pub submit_from: u32,
}

impl Item {
    fn progress(&self) -> Progress {
        Progress { typed: self.typed, submit_only: self.submit_only, submit_from: self.submit_from }
    }

    fn set_progress(&mut self, p: Progress) {
        self.typed = p.typed;
        self.submit_only = p.submit_only;
        self.submit_from = p.submit_from;
    }
}

/// The progress after a try in the same session (`moved` false): what went
/// in there before stays, with what this try added. In another session
/// (`moved`): that session's own progress only, nothing of the old one's.
pub(crate) fn next_progress(before: Progress, now: Progress, moved: bool) -> Progress {
    if moved {
        return now;
    }
    if now.submit_only {
        return now;
    }
    Progress { typed: before.typed || now.typed, ..before }
}

pub(crate) enum Tried {
    /// In the terminal, with its Enter. `busy`: the agent was mid-turn.
    Typed { session: String, busy: Option<bool>, woke: bool, wake_ms: Option<u64> },
    /// A prompt is open (again) in `session`. `progress`: how far the
    /// message got there.
    Open { session: Option<String>, progress: Progress },
    /// Not now (the terminal is busy, the agent isn't running).
    Later(&'static str),
    /// Not now, but its text went in (a step after it was refused): the
    /// next try sends the owed steps only.
    LaterSubmitOnly(&'static str, Progress),
    /// Never: the agent isn't there any more. Why, and the same as a
    /// sentence for the person who sent it.
    Never(String, &'static str),
}

/// Type in what waits for `session`, in order, until a prompt opens.
fn release(session: &str) {
    loop {
        let next = waiting().entries.iter().find(|e| e.item.session == session && e.item.gave_up.is_none()).cloned();
        let Some(mut e) = next else { return };
        if e.item.thread.as_ref().is_some_and(doc_deleted) {
            log_debug!("[held] {}: its person deleted it; not typed", e.id);
            e.finish(|_, _| Ok(()));
            forget(&e.id);
            continue;
        }
        e.save(Some(now_ms()));
        let tried = e.on_its_db(|| {
            in_context(
                |c| *c = Context { releasing: true, ..Context::default() },
                || {
                    k2_core::terminal::write_floor::with_acting(e.item.acting.clone(), || match e.item.person.as_deref() {
                        Some(msg) => crate::admin_agent::provenance::as_person(msg, || type_in(&e.item)),
                        None => type_in(&e.item),
                    })
                },
            )
        });
        match tried {
            Tried::Typed { session, busy, woke, wake_ms } => {
                log_debug!("[held] {} typed in: session={session} after {} s", e.id, (now_ms() - e.sent_at) / 1000);
                let branch = if turned_off(&session) { BRANCH_TURNED_OFF } else { "after_a_prompt" };
                let outcome = deliveries::Outcome {
                    delivered: true,
                    state: Some(if busy == Some(true) { deliveries::State::TypedInBusy } else { deliveries::State::TypedIn }),
                    attempts: Some(1),
                    woke,
                    wake_ms: wake_ms.map(|ms| ms as i64),
                    target_session_id: Some(session),
                    reason: None,
                    hint: None,
                    branch: Some(branch.into()),
                    recipient_busy: busy,
                    chatter_doc_id: None,
                };
                e.finish(|conn, id| {
                    if let Err(why) = deliveries::finish(conn, id, &outcome) {
                        log_debug!("[held] {why}");
                    }
                    Ok(())
                });
                // Before it stops waiting: its stored file is never taken
                // for one a restart left.
                if postal_typed(&e) {
                    end_postal(&e, None);
                }
                forget(&e.id);
                if let Some(t) = e.item.thread.as_ref() {
                    e.on_its_db(|| show_on_thread(t, None, None));
                }
            }
            Tried::Open { session: at, progress } => {
                let moved = at.filter(|s| s != session);
                let mut w = waiting();
                w.clear_since.remove(session);
                for x in w.entries.iter_mut().filter(|x| x.item.session == session) {
                    if x.id == e.id {
                        let p = next_progress(x.item.progress(), progress, moved.is_some());
                        x.item.set_progress(p);
                        e.item.set_progress(p);
                    } else if moved.is_some() {
                        // Nothing of the others went into the new session.
                        x.item.set_progress(Progress::default());
                    }
                }
                if let Some(to) = moved.as_deref() {
                    // The agent runs in a new session: all that waited for
                    // the old one waits for this one, in the same order.
                    for x in w.entries.iter_mut().filter(|x| x.item.session == session) {
                        x.item.session = to.to_string();
                    }
                    e.item.session = to.to_string();
                }
                drop(w);
                e.save(None);
                return;
            }
            Tried::Later(why) => {
                log_debug!("[held] {} waits on: {why}", e.id);
                e.save(None);
                put_off(&e.id, GONE_RETRY);
                return;
            }
            Tried::LaterSubmitOnly(why, progress) => {
                log_debug!("[held] {} is typed, its Return waits on: {why}", e.id);
                if let Some(x) = waiting().entries.iter_mut().find(|x| x.id == e.id) {
                    x.item.set_progress(progress);
                }
                e.item.set_progress(progress);
                e.save(None);
                put_off(&e.id, GONE_RETRY);
                return;
            }
            Tried::Never(why, say) => {
                e.save(None);
                mark_given_up(&mut waiting(), &e.id, &why, say, now_ms());
            }
        }
    }
}

/// One try: the session it was held for, else the address it was sent to.
fn type_in(item: &Item) -> Tried {
    let live = SessionId::parse(&item.session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s)).filter(|l| l.is_child_alive());
    match (live, item.address.as_deref()) {
        (Some(live), _) => workspace_msg::type_held(&live, &item.payload, item.untrusted, item.progress()),
        (None, Some(to)) => workspace_msg::send_held(to, &item.payload, item.untrusted, item.wake),
        (None, None) => Tried::Never(SESSION_ENDED.to_string(), SAY_SESSION_ENDED),
    }
}

fn forget(id: &str) {
    waiting().entries.retain(|e| e.id != id);
}

fn put_off(id: &str, by: Duration) {
    if let Some(e) = waiting().entries.iter_mut().find(|e| e.id == id) {
        e.not_before = Some(Instant::now() + by);
    }
}

// ── The inbox ─────────────────────────────────────────────────────────

/// Message `id` is never typed from here on; `pass` takes it to the inbox.
fn mark_given_up(w: &mut Waiting, id: &str, why: &str, say: &str, now: i64) {
    if let Some(e) = w.entries.iter_mut().find(|e| e.id == id) {
        e.not_before = None;
        e.item.gave_up.get_or_insert_with(|| GaveUp { why: why.to_string(), say: say.to_string(), at: now });
    }
}

/// The agent never took it: the recipient's inbox, then the outcome.
fn give_up(id: &str, now: i64) {
    let e = {
        let mut w = waiting();
        let Some(session) = w.entries.iter().find(|e| e.id == id).map(|e| e.item.session.clone()) else { return };
        if w.busy.contains(&session) {
            // It may be going in this moment; the next look decides.
            return;
        }
        mark_given_up(&mut w, id, msg_hold::HELD_TOO_LONG, SAY_TOO_LONG, now);
        w.entries.iter().find(|e| e.id == id).cloned()
    };
    let Some(e) = e else { return };
    let Some(owed) = e.item.gave_up.clone() else { return };
    if e.memory_only {
        if postal_typed(&e) {
            // Postal's stored file is its text: the inbox, once.
            log_debug!("[held] {id}: given up ({}); Postal puts it in the inbox", owed.why);
            end_postal(&e, Some(owed.why.as_str()));
        } else {
            log_debug!("[held] {id}: given up ({}); its sender keeps its own copy", owed.why);
        }
        forget(id);
        return;
    }
    // Why it failed is kept first: a crash from here on never types it.
    e.save(None);
    if let Some(row) = e.item.delivery_id.as_deref() {
        let conn = e.db.lock();
        if let Err(err) = deliveries::hold_at_prompt(&conn, row, None, msg_hold::MOVING_REASON, None) {
            log_debug!("[held] {row}: {err}");
        }
    }
    let (landed, also) = match e.on_its_db(|| to_inbox(&e, &owed.why)) {
        InInbox::Yes => (Landed::Inbox, ""),
        InInbox::Nowhere => (Landed::Nowhere, SAY_NO_WORKSPACE),
        InInbox::NotYet if now - owed.at >= msg_hold::INBOX_TRIES_MAX_AGE_MS => (Landed::Nowhere, SAY_UNWRITABLE),
        InInbox::NotYet => {
            put_off(&e.id, Duration::from_millis(msg_hold::INBOX_RETRY_EVERY_MS as u64));
            return;
        }
    };
    log_debug!("[held] {}: {} ({landed:?})", e.id, owed.why);
    e.finish(|conn, id| deliveries::finish_held(conn, id, &owed.why, landed));
    forget(&e.id);
    e.on_its_db(|| {
        if let Some(t) = e.item.thread.as_ref() {
            let state = if landed == Landed::Inbox { doc::DELIVERY_IN_INBOX } else { doc::DELIVERY_FAILED };
            show_on_thread(t, Some(state), Some(format!("{} {also}", owed.say).trim()));
        }
        if landed.tells_sender() {
            tell_sender(&e);
        }
    });
}

/// Did a message get its inbox item?
enum InInbox {
    Yes,
    /// Not written now: try again.
    NotYet,
    /// There is no inbox for it.
    Nowhere,
}

/// The inbox item, once per message.
fn to_inbox(e: &Entry, why: &str) -> InInbox {
    use std::path::Path;
    let Some(ws) = e.item.workspace.as_deref() else {
        log_debug!("[held] {}: no workspace for its inbox item", e.id);
        return InInbox::Nowhere;
    };
    if !Path::new(ws).is_dir() {
        let registered = {
            let conn = e.db.lock();
            k2_core::workspace::agent_identity::resolve_project_id(&conn, ws).is_some()
        };
        // A registered folder that is missing can come back.
        return if registered { InInbox::NotYet } else { InInbox::Nowhere };
    }
    // The line about a package that is in the inbox already.
    if e.item.via == "inbox" {
        return InInbox::Yes;
    }
    let marker = format!("delivery-id: {}", e.id);
    if !k2_core::inbox::search(Path::new(ws), &marker).is_empty() {
        return InInbox::Yes;
    }
    let who = e.item.from.split(" · ").next().unwrap_or("").trim();
    let who = if who.is_empty() { "unknown" } else { who };
    let body = format!(
        "{}\n\n({PRODUCT_NAME}: this did not reach the agent live: {why}.)\n\n<!-- {marker} -->",
        e.item.payload
    );
    match k2_core::inbox::compose(Path::new(ws), &format!("Message from {who}"), &body, None, Some("msg"), Some(who)) {
        Ok(_) => InInbox::Yes,
        Err(err) => {
            log_debug!("[held] {}: inbox item not written: {err}", e.id);
            InInbox::NotYet
        }
    }
}

/// A message that reached nowhere: one line to the agent that sent it, if
/// it is running. Its delivery row says it either way.
fn tell_sender(e: &Entry) {
    let Some(id) = e.item.delivery_id.as_deref() else { return };
    let sender = {
        let conn = e.db.lock();
        deliveries::get(&conn, id).and_then(|d| {
            let ws = d.sender_workspace_id?;
            let path: Option<String> = conn.query_row("SELECT path FROM projects WHERE id = ?1", [&ws], |r| r.get(0)).ok();
            path.map(|p| (p, d.target))
        })
    };
    let Some((path, to)) = sender else {
        log_debug!("[held] {id}: reached nowhere, and its sender has no session to tell");
        return;
    };
    let line = format!(
        "[{CLI_NAME} msg] Your message to {to} reached neither the agent nor its inbox, and {PRODUCT_NAME} won't try again: send it again if it still matters. To see why: {CLI_NAME} msg show {id}"
    );
    refusing(|| match workspace_msg::send_held(&path, &line, false, false) {
        Tried::Typed { .. } => {}
        _ => log_debug!("[held] {id}: its sender isn't at its prompt; its row says it"),
    });
}

// ── The Thread message's own state ────────────────────────────────────

fn doc_deleted(t: &ThreadDoc) -> bool {
    matches!(k2_core::overlay::get_doc(&t.doc_id), Ok(Some(d)) if d.deleted)
}

fn show_on_thread(t: &ThreadDoc, state: Option<&str>, reason: Option<&str>) {
    if let Err(e) = crate::overlay_routes::set_delivery_state(&t.addr, &t.doc_id, state, reason) {
        log_debug!("[held] {}: the Thread doesn't show it: {e}", t.doc_id);
    }
}

/// The delivery path of a held message the workspace's switch let go
/// (0357 turned off): `k5 msg show` says so.
pub(crate) const BRANCH_TURNED_OFF: &str = "hold_turned_off";

/// The workspace `session` runs in has the hold off now.
fn turned_off(session: &str) -> bool {
    SessionId::parse(session)
        .and_then(|s| crate::session_lookup::lookup_by_session_id(&s))
        .is_some_and(|l| !crate::workspace_msg::hold_on(&l))
}

/// 0357: a workspace's hold was turned off. What waits there goes in now,
/// in order, the way messages went before 0.47.5.
pub(crate) fn hold_turned_off() {
    if waiting().entries.is_empty() {
        return;
    }
    start();
}

// ── Boot ──────────────────────────────────────────────────────────────

/// Boot: what a restart left waiting waits again, in order. One whose
/// typing had begun may have arrived: it goes to the inbox instead.
/// Returns how many.
pub(crate) fn restore(db: &Arc<DbLock>, rows: Vec<journal::JournalRow>) -> usize {
    let now = now_ms();
    let mut n = 0;
    for row in rows.into_iter().filter(journal::is_held) {
        let mut item: Item = match serde_json::from_str(&row.body) {
            Ok(i) => i,
            Err(e) => {
                log_debug!("[held] boot: {} can't be read ({e}); dropped", row.id);
                {
                    let conn = db.lock();
                    let _ = journal::finish(&conn, &row.id);
                }
                // Its delivery row fails below; its Thread message must not
                // say it waits for ever either.
                let thread = serde_json::from_str::<serde_json::Value>(&row.body).ok().and_then(|v| serde_json::from_value::<ThreadDoc>(v["thread"].clone()).ok());
                if let Some(t) = thread {
                    show_on_thread(&t, Some(doc::DELIVERY_FAILED), Some(SAY_UNREADABLE));
                }
                continue;
            }
        };
        if row.started_at.is_some() && item.gave_up.is_none() {
            item.gave_up = Some(GaveUp { why: CUT_OFF.to_string(), say: SAY_CUT_OFF.to_string(), at: now });
        }
        let entry = Entry { id: row.id, sent_at: row.queued_at, item, db: db.clone(), memory_only: false, not_before: None };
        entry.save(None);
        waiting().entries.push(entry);
        n += 1;
    }
    {
        // A row that says held with no text kept for it (its Enter alone
        // was held, in memory) has no one left to finish it.
        let conn = db.lock();
        if let Err(e) = deliveries::fail_held_without_text(&conn) {
            log_debug!("[held] boot: {e}");
        }
    }
    if n > 0 {
        log_debug!("[held] boot: {n} message(s) still wait for a prompt to be answered");
        start();
    }
    n
}

#[cfg(all(test, unix))]
pub(crate) mod testing {
    use super::*;

    /// Forget what waits for `session`, as a stopped daemon does.
    pub fn stop(session: &str) {
        waiting().entries.retain(|e| e.item.session != session);
    }

    pub fn count(session: &str) -> usize {
        waiting().entries.iter().filter(|e| e.item.session == session).count()
    }

    /// Everything waiting for `session` was sent `by_ms` earlier.
    pub fn age(session: &str, by_ms: i64) {
        for e in waiting().entries.iter_mut().filter(|e| e.item.session == session) {
            e.sent_at -= by_ms;
            e.not_before = None;
            if let Some(g) = e.item.gave_up.as_mut() {
                g.at -= by_ms;
            }
        }
    }
}

#[cfg(test)]
mod submit_only_tests {
    use super::*;

    /// "Only the Return is owed" is kept with the message (a restart keeps
    /// it), apart from the prompt's typed bit; a row from before it has it
    /// off.
    #[test]
    fn submit_only_is_kept_with_the_message_and_off_for_older_rows() {
        let old: Item = serde_json::from_value(serde_json::json!({"session": "s", "payload": "p", "typed": true, "from": "f", "via": "v"})).unwrap();
        assert!(old.typed && !old.submit_only);
        let owed = Item { submit_only: true, submit_from: 2, ..old.clone() };
        let back: Item = serde_json::from_str(&serde_json::to_string(&owed).unwrap()).unwrap();
        assert!(back.submit_only && back.typed && back.submit_from == 2);
        assert_eq!(old.submit_from, 0);
    }

    fn p(typed: bool, submit_only: bool, submit_from: u32) -> Progress {
        Progress { typed, submit_only, submit_from }
    }

    /// A message moved to another session (its first one ended) carries
    /// only that session's progress, never the first one's: so B never gets
    /// the text twice, nor a bare Return for a text it never took.
    #[test]
    fn a_moved_message_keeps_only_the_new_sessions_progress() {
        // A: nothing typed; B took the text, refused its Return.
        assert_eq!(next_progress(p(false, false, 0), p(true, true, 0), true), p(true, true, 0));
        // A: only the Return owed; B had a prompt open and took nothing.
        assert_eq!(next_progress(p(true, true, 1), p(false, false, 0), true), p(false, false, 0));
        // B refused the text itself: nothing typed there either.
        assert_eq!(next_progress(p(true, true, 0), Progress::default(), true), Progress::default());
    }

    /// In the same session what went in stays: a prompt that opens later
    /// doesn't make a typed text untyped, and owed steps keep their place.
    #[test]
    fn the_same_session_keeps_its_progress() {
        assert_eq!(next_progress(p(true, false, 0), p(false, false, 0), false), p(true, false, 0));
        assert_eq!(next_progress(p(true, true, 1), p(false, false, 0), false), p(true, true, 1));
        assert_eq!(next_progress(p(true, true, 1), p(true, true, 2), false), p(true, true, 2));
        assert_eq!(next_progress(p(false, false, 0), p(true, false, 0), false), p(true, false, 0));
    }
}

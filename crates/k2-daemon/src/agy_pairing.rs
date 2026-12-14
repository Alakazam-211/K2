//! Pairs a running agy chat with the conversation agy made for it.
//!
//! agy mints its own conversation id, writes it with the first message
//! (minutes after the spawn, if the person takes that long) and never tells
//! K2. Until K2 knows it, the chat's Thread, name and address are filed under
//! its pane, and a chat opened on the conversation later starts empty.
//!
//! An agy chat waits here from its spawn (or, after a daemon restart, its
//! adoption) until it is paired; then nothing is kept and nothing is read.
//! [`poll`] runs on the transcript follower's thread: a look 5 s after the
//! spawn, doubling to 60 s, and 5 s after any sign of life ([`wake`]).
//!
//! - **The presence lock** ([`agy_conversations_held`]): the process says
//!   which conversation it is in. Where locks are known to work, no lock
//!   means no conversation yet.
//! - **The folder**, only when the lock can't say: the earliest conversation
//!   begun in this folder after the spawn that no other chat has. If another
//!   waiting agy chat could own it too, nothing is claimed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use k2_core::chat_history::{agy_conversations_held, agy_keeps_presence_locks, agy_session_file_exists, same_cwd};
use k2_core::log_debug;
use k2_core::session::SessionId;
use k2_core::terminal::DaemonPtySession;

use crate::activity_transcript::{argv_conversation, TrackFacts, ADOPT_SLACK_MS, RESOLVE_BACKOFF_MAX_MS, RESOLVE_BACKOFF_MIN_MS};

const AGY: &str = "agy";

/// The folder rule waits this long after a chat registers, so every agy chat
/// a restarted daemon adopts is here before any of them claims by folder.
const FOLDER_RULE_AFTER_MS: i64 = 10_000;

/// An agy process was seen holding a presence lock on this machine.
static LOCKS_SEEN: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
struct Waiting {
    facts: TrackFacts,
    registered_at: i64,
    /// When the process began: the spawn, or earlier for a process that
    /// outlived the daemon that started it.
    started_at: Option<i64>,
    next_at: i64,
    backoff_ms: i64,
    /// Another unpaired agy chat in this folder ended then: a conversation
    /// begun before that may be its.
    contested_until: i64,
}

impl Waiting {
    fn began(&self) -> i64 {
        self.started_at.unwrap_or(self.registered_at) - ADOPT_SLACK_MS
    }

    fn shares_folder(&self, other: &Waiting) -> bool {
        matches!((&self.facts.cwd, &other.facts.cwd), (Some(a), Some(b)) if same_cwd(a, b.trim_end_matches('/')))
    }
}

fn waiting() -> &'static Mutex<HashMap<String, Waiting>> {
    static W: OnceLock<Mutex<HashMap<String, Waiting>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A session registered: an agy chat starts waiting.
pub fn track(facts: &TrackFacts, now: i64) {
    if facts.harness != AGY || facts.project_id.is_none() {
        return;
    }
    let w = Waiting {
        facts: facts.clone(),
        registered_at: now,
        started_at: None,
        next_at: now,
        backoff_ms: 0,
        contested_until: 0,
    };
    waiting().lock().insert(facts.session_id.clone(), w);
}

/// The session went away.
pub fn untrack(session_id: &str, now: i64) {
    let mut map = waiting().lock();
    let Some(gone) = map.remove(session_id) else { return };
    for w in map.values_mut().filter(|w| w.shares_folder(&gone)) {
        w.contested_until = now;
    }
}

/// A title change or a keystroke: look again soon.
pub fn wake(session_id: &str, now: i64) {
    if let Some(w) = waiting().lock().get_mut(session_id) {
        w.next_at = w.next_at.min(now + RESOLVE_BACKOFF_MIN_MS);
        w.backoff_ms = 0;
    }
}

/// Look now, whatever the backoff: the chat is about to be closed or
/// restarted, and either loses a conversation K2 hasn't seen.
pub fn look_now(session_id: &str, now: i64) {
    let Some(w) = waiting().lock().get(session_id).cloned() else { return };
    if pair(session_id, &w, now) {
        waiting().lock().remove(session_id);
    }
}

/// One pass over the chats that are due. Free while none waits.
pub fn poll(now: i64) {
    let mut due: Vec<(i64, String)> = {
        let map = waiting().lock();
        map.iter().filter(|(_, w)| now >= w.next_at).map(|(sid, w)| (w.registered_at, sid.clone())).collect()
    };
    if due.is_empty() {
        return;
    }
    due.sort();
    note_process_starts();
    for (_, sid) in due {
        let Some(w) = waiting().lock().get(&sid).cloned() else { continue };
        let paired = pair(&sid, &w, now);
        let mut map = waiting().lock();
        if paired {
            map.remove(&sid);
        } else if let Some(w) = map.get_mut(&sid) {
            w.backoff_ms = (w.backoff_ms * 2).clamp(RESOLVE_BACKOFF_MIN_MS, RESOLVE_BACKOFF_MAX_MS);
            w.next_at = now + w.backoff_ms;
        }
    }
}

/// Every waiting chat's process start, read once per chat: the folder rule
/// compares them all.
fn note_process_starts() {
    let unknown: Vec<String> =
        waiting().lock().iter().filter(|(_, w)| w.started_at.is_none()).map(|(sid, _)| sid.clone()).collect();
    for sid in unknown {
        let Some(pid) = live(&sid).and_then(|s| s.child_pid()) else { continue };
        let start = crate::vault::server_refs::process_start_unix(i64::from(pid)).map(|s| s * 1000);
        if let Some(w) = waiting().lock().get_mut(&sid) {
            w.started_at = Some(start.map_or(w.registered_at, |s| s.min(w.registered_at)));
        }
    }
}

fn live(sid: &str) -> Option<Arc<DaemonPtySession>> {
    crate::v2_session_map::lookup_by_session_id(&SessionId::parse(sid)?)
}

/// One look. True when the chat's conversation is known and recorded.
fn pair(sid: &str, w: &Waiting, now: i64) -> bool {
    // Started on a conversation by id: the register recorded it.
    if argv_conversation(sid).is_some() {
        return true;
    }
    let Some(project_id) = w.facts.project_id.as_deref() else { return true };
    let agent = w.facts.agent_name.as_str();
    let pinned = agent == project_id;
    let pane = crate::session_events::pane_group_id_from_agent(agent).unwrap_or_else(|| agent.to_string());
    // What K2 has for this chat. A process that outlived its daemon may be
    // paired already; a bare respawn still shows the old conversation.
    let own = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if pinned {
            k2_core::db::schema::WorkspaceSession::get(&conn, project_id).ok().flatten().and_then(|r| r.session_id)
        } else {
            match k2_core::db::schema::WorkspaceTabSession::get(&conn, project_id, &pane) {
                Ok(Some(row)) => row.session_id,
                // Its row isn't written yet, or never will be (a folder that
                // is no workspace has no tab rows): stop after a minute.
                _ => return now - w.registered_at > RESOLVE_BACKOFF_MAX_MS,
            }
        }
    };
    let own = own.filter(|id| !id.trim().is_empty());
    // Begun since this process started: the daemon before this one paired
    // them. The person may have begun another conversation in agy since; the
    // chat keeps its Thread and address all the same.
    if own.as_deref().is_some_and(|own| begun_here(w).iter().any(|c| c.id == own)) {
        return true;
    }
    let held = live(sid).and_then(|s| s.child_pid()).and_then(agy_conversations_held);
    let found = match held.as_deref() {
        Some([one]) => {
            LOCKS_SEEN.store(true, Ordering::Relaxed);
            Some(one.clone())
        }
        // Between two conversations: ask again.
        Some([_, _, ..]) => None,
        // The process was read and holds no lock: no conversation yet,
        // where agy is known to lock (macOS, or a lock seen here before).
        Some([]) if LOCKS_SEEN.load(Ordering::Relaxed) || (cfg!(target_os = "macos") && agy_keeps_presence_locks()) => None,
        _ => from_folder(sid, w, project_id, &pane, now),
    };
    let Some(conversation) = found else { return false };
    if own.as_deref() == Some(conversation.as_str()) {
        return true;
    }
    if !agy_session_file_exists(&conversation) || held_by_another(agent, project_id, &conversation) {
        return false;
    }
    if pinned {
        k2_core::workspace::resume_chat::persist_session_identity(Some(project_id), Some(&conversation), AGY);
    } else {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = k2_core::sidecar::adopt_conversation(&conn, project_id, &pane, AGY, &conversation) {
            log_debug!("[agy-pairing] {agent}: {e}");
            return false;
        }
        drop(conn);
        // Chats lists this conversation under the name that just moved.
        k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncChatHistory, serde_json::Value::Null);
    }
    log_debug!("[agy-pairing] {agent} is on conversation {conversation}");
    true
}

/// The conversations begun in this chat's folder since its process started.
fn begun_here(w: &Waiting) -> Vec<k2_core::chat_continue::AdoptCandidate> {
    k2_core::chat_continue::adoptable_transcripts(AGY, w.facts.cwd.as_deref().unwrap_or(""), w.began())
}

/// The folder rule (module doc).
fn from_folder(sid: &str, w: &Waiting, project_id: &str, pane: &str, now: i64) -> Option<String> {
    if now - w.registered_at < FOLDER_RULE_AFTER_MS {
        return None;
    }
    let taken = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::sidecar::claimed_by_other_chats(&conn, project_id, pane)
    };
    let first = begun_here(w).into_iter().find(|c| !taken.contains(&c.id))?;
    let rival = waiting().lock().iter().any(|(k, o)| k != sid && o.shares_folder(w) && o.began() <= first.created_ms);
    (!rival && first.created_ms > w.contested_until).then_some(first.id)
}

/// Does another running chat have this conversation: by its argv, or by its
/// row (a paired chat's argv doesn't name it)?
fn held_by_another(agent: &str, project_id: &str, conversation: &str) -> bool {
    if crate::conversation_owner::duplicate_refusal(agent, Some(project_id), Some(conversation)).is_some() {
        return true;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let names = conn
        .prepare(
            "SELECT agent_name FROM workspace_tab_sessions WHERE session_id = ?1 \
             UNION SELECT project_id FROM workspace_sessions WHERE session_id = ?1",
        )
        .and_then(|mut st| st.query_map([conversation], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>());
    drop(conn);
    match names {
        Ok(names) => names
            .iter()
            .any(|n| n != agent && crate::v2_session_map::lookup_by_agent_name(n).is_some_and(|s| s.is_child_alive())),
        // Can't tell: claim nothing.
        Err(e) => {
            log_debug!("[agy-pairing] who has {conversation}: {e}");
            true
        }
    }
}

/// Forget every waiting chat (tests share the process).
#[allow(dead_code)] // called via the LIB target by integration tests
pub fn clear_for_tests() {
    waiting().lock().clear();
    LOCKS_SEEN.store(false, Ordering::Relaxed);
}

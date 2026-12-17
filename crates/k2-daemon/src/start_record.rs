//! Every agent start is written down ([`k2_core::agent_starts`]): who
//! started it, where its command came from, the program, the names its role
//! file or preset set, and whether its launch block changed. Both spawn
//! doors call [`note`] once the session runs. What a person should know (a
//! name left out, a launch block not used yet) also goes on the agent's
//! Thread, once per thing to say.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_core::agent_starts::{self, Start};
use k2_core::log_debug;
use k2_core::overlay::SystemNotice;
use k2_core::session::SessionId;

/// The Thread notice's code.
pub const NOTICE_CODE: &str = "agent.start_settings";

/// What a spawn door knows about the start.
pub struct Started<'a> {
    pub workspace_id: &'a str,
    pub project_path: Option<&'a str>,
    /// The session's map key.
    pub key: &'a str,
    pub session_id: &'a SessionId,
    pub source: &'a str,
    pub program: Option<&'a str>,
    /// What a role file or preset set (only the names are kept).
    pub env: &'a HashMap<String, String>,
    pub left_out: &'a [String],
    pub held_back: bool,
    pub cwd_left_out: bool,
    /// The role file gives the program a HOME of its own that K2 writes no
    /// folder trust into, so the program may ask its trust question.
    pub asks_trust: bool,
}

/// What the Thread and the log say then: nobody may be looking at the
/// terminal of a session a wake started.
const TRUST_WORDS: &str = "The role file sets HOME for this agent, whose folder fence is on, so its tool may ask once whether to trust the folder. Open its terminal and answer it there; the agent waits until then.";

/// The session's lane by its map key.
pub fn lane(workspace_id: &str, key: &str) -> String {
    use k2_core::workspace_session_handles::{is_api_agent_name, is_tab_agent_name};
    if key == workspace_id {
        "main".into()
    } else if let Some((_, hb)) = key.split_once(":hb:") {
        format!("heartbeat {hb}")
    } else if is_api_agent_name(key) {
        "api".into()
    } else if is_tab_agent_name(key) {
        "sidecar".into()
    } else {
        "terminal".into()
    }
}

/// Who or what asked for the start on this thread: an agent, a person, the
/// heartbeat whose lane it is, or the server itself.
fn started_by(key: &str) -> String {
    if let Some(p) = crate::caller_workspace::request_principal() {
        return crate::routes::http::agent_actor_label(&p);
    }
    if let Some(o) = crate::session_origin::request_opener() {
        return o;
    }
    match key.split_once(":hb:") {
        Some((_, hb)) => format!("heartbeat:{hb}"),
        None => "server".into(),
    }
}

pub fn note(s: &Started) {
    let main = s.key == s.workspace_id;
    let block_changed = main && s.project_path.is_some_and(|p| crate::role_launch::started(s.workspace_id, p));
    let mut env_names: Vec<String> = s.env.keys().cloned().collect();
    env_names.sort();
    let handle = if s.workspace_id.is_empty() { s.key.to_string() } else { crate::caller_who::ws_handle(s.workspace_id) };
    agent_starts::record(&Start {
        agent: handle.clone(),
        workspace_id: s.workspace_id.to_string(),
        lane: lane(s.workspace_id, s.key),
        session_id: s.session_id.to_string(),
        started_by: started_by(s.key),
        asked_by_session: crate::caller_workspace::request_session(),
        source: s.source.to_string(),
        program: s.program.unwrap_or("(login shell)").to_string(),
        env_names,
        left_out: s.left_out.iter().cloned().chain(s.cwd_left_out.then(|| "cwd".to_string())).collect(),
        block_changed,
        block_changed_by: if block_changed { last_editor(s.workspace_id) } else { None },
        held_back: s.held_back,
    });
    if s.held_back {
        say(s.workspace_id, &handle, crate::role_launch::HELD_BACK_WORDS);
    }
    if s.cwd_left_out {
        say(s.workspace_id, &handle, crate::role_launch::CWD_WORDS);
    }
    if s.asks_trust {
        say(s.workspace_id, &handle, TRUST_WORDS);
    }
    if !s.left_out.is_empty() {
        say(s.workspace_id, &handle, &crate::start_env::left_out_words(s.left_out, s.source == ROLE_FILE));
    }
}

/// The sources a start's command can come from.
pub const ROLE_FILE: &str = "role file";
pub const PRESET: &str = "preset";
pub const SAVED_TAB: &str = "saved tab";
pub const REQUEST: &str = "request";

/// What was last said on each agent's Thread, so a start that repeats it
/// says nothing.
static SAID: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

fn say(workspace_id: &str, addr: &str, words: &str) {
    log_debug!("[agent-start] {addr}: {words}");
    {
        let mut g = SAID.lock().unwrap_or_else(|p| p.into_inner());
        let said = g.get_or_insert_with(HashMap::new).entry(workspace_id.to_string()).or_default();
        if said.iter().any(|w| w == words) {
            return;
        }
        said.push(words.to_string());
    }
    let (addr, words) = (addr.to_string(), words.to_string());
    let posted = std::thread::Builder::new().name("agent-start-notice".into()).spawn(move || {
        if let Err(e) = crate::overlay_routes::post_k2_note(&addr, &words, "thread", SystemNotice::info(NOTICE_CODE)) {
            log_debug!("[agent-start] couldn't tell {addr}'s Thread: {e}");
        }
    });
    if let Err(e) = posted {
        log_debug!("[agent-start] notice thread not started: {e}");
    }
}

/// The session that last saved a workspace's role file through K2 (memory
/// only; an edit of the file itself names nobody).
static EDITORS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// An agent's request saved the role file of the workspace at `path`; a
/// person's clears the note.
pub fn role_file_saved(path: &str) {
    let Some(id) = crate::agent_runtime_choice::id_of_path(path) else { return };
    let mut g = EDITORS.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    match crate::caller_workspace::request_session() {
        Some(s) => map.insert(id, s),
        None => map.remove(&id),
    };
}

fn last_editor(workspace_id: &str) -> Option<String> {
    EDITORS.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(workspace_id).cloned()
}

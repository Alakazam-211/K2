//! Switch one agent session's model, live, without changing anyone's
//! default (0.46.13).
//!
//! - `POST /cli/sessions/model` `{session_id, model, thread?}`: K2 types
//!   `/model <id>` into that Claude session, the same locked inject the
//!   composer's `/compact` and `/goal` use. No restart: the conversation and
//!   its running subagents carry on. Claude Code also saves that pick as the
//!   default for every new session (its user settings file), so K2 waits for
//!   that write (up to [`SAVE_WAIT`]) and puts the `model` key back
//!   ([`k2_core::cli_model_settings`]): to the server's default for Claude
//!   (Settings → Providers / Models), else to what it was. Then a K2 note on
//!   the Thread: "Model: … for this chat; your default stays …".
//!   Only at the agent's prompt: mid-turn (or waiting on a person) is
//!   refused, nothing sent. A person: the owner token, or a Connect Owner
//!   or Admin login (the route floor), any session. Since 2026-12-04 an
//!   agent's passport too, for its own workspace's sessions only (another
//!   workspace's is 403 `own_workspace_only`, [`own_session`]). App guests
//!   are refused.
//! - `GET /cli/sessions/model/options?session_id=`: the session's harness,
//!   whether it can switch, the model it is on (when K2 knows), and the
//!   server and workspace defaults, for the Thread's `/model` menu.
//!
//! Which settings file: the session's own Claude home. A wallet login's
//! session runs with `CLAUDE_CONFIG_DIR` = its slot (noted at spawn,
//! [`note_spawn_home`]; after a daemon restart, the home K2 recorded for the
//! session key); everything else uses the daemon's live home
//! (`~/.claude`, or the daemon's own `CLAUDE_CONFIG_DIR`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use k2_core::activity::Display;
use k2_core::cli_model_settings::{self as cms, Restore};
use k2_core::session::SessionId;
use k2_core::sidecar::SidecarError;
use serde_json::{json, Value};

use crate::sidecar_routes::{err, Caller};
use k2_core::brand::PRODUCT_NAME;

pub const ROUTE: &str = "/cli/sessions/model";
pub const OPTIONS_ROUTE: &str = "/cli/sessions/model/options";

/// How long K2 waits for Claude to save the pick before giving up on the
/// restore (nothing is written then).
pub const SAVE_WAIT: Duration = Duration::from_secs(10);
const SAVE_POLL: Duration = Duration::from_millis(100);

/// Session id → the `CLAUDE_CONFIG_DIR` its CLI started with (`None` = the
/// live home).
static HOMES: LazyLock<Mutex<HashMap<String, Option<PathBuf>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// Session id → the model K2 last switched it to.
static CURRENT: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Note which Claude home a just-spawned session runs in (both PTY spawn
/// doors call this with the final env). Other harnesses are not noted.
pub fn note_spawn_home(session_id: &SessionId, program: Option<&str>, env: &HashMap<String, String>) {
    let Some(program) = program else { return };
    if k2_core::workspace::model_splice::binary_token(program) != "claude" {
        return;
    }
    let home = env.get("CLAUDE_CONFIG_DIR").map(|s| s.trim()).filter(|s| !s.is_empty()).map(PathBuf::from);
    lock(&HOMES).insert(session_id.to_string(), home);
}

/// The Claude home a live session's CLI writes its settings to.
fn claude_home(session_id: &SessionId, map_key: Option<&str>) -> PathBuf {
    let live = || k2_core::llm_accounts::store::live_home(k2_core::llm_accounts::Tool::Claude).0;
    if let Some(noted) = lock(&HOMES).get(&session_id.to_string()) {
        return noted.clone().unwrap_or_else(live);
    }
    if let Some(key) = map_key {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Ok(Some(home)) =
            k2_core::llm_accounts::pins::recorded_home_for_key(&conn, k2_core::llm_accounts::Tool::Claude, key)
        {
            return home;
        }
    }
    live()
}

/// Who may switch an agent's model: a person with no passport (the owner
/// token, a Connect login past the route's Admin floor), and since
/// 2026-12-04 (audit 3.1) an agent's passport for a session of its OWN
/// workspace ([`own_session`]): a session of another workspace stays
/// refused, a shell harness's too (0.46.13 rollback test: an agent whose
/// harness is a plain shell must not switch another agent's model). An
/// admin agent is an agent here. App guests no.
pub(crate) fn gate(caller: &Caller) -> Result<(), SidecarError> {
    match caller {
        // An admin agent is an agent here: its own workspace's sessions only
        // (own_session); its extra reach is permission switches, never
        // another agent's model.
        Caller::Owner | Caller::Login { .. } | Caller::Agent(_) | Caller::AdminAgent(_) | Caller::Shell { .. } => Ok(()),
        Caller::WrongCredential => Err(err(
            "wrong_credential",
            403,
            "app passes, API keys and API sessions can't switch an agent's model",
        )),
        Caller::Invalid => Err(err("forbidden", 403, "invalid or missing token")),
    }
}

/// Refuse while the agent is mid-turn or waiting on a person: `/model`
/// typed then would land in its turn. Idle, monitoring (its subagents work
/// on, the lead is at its prompt) and unknown are fine.
pub(crate) fn busy_refusal(display: Option<Display>, who: &str) -> Result<(), SidecarError> {
    let why = match display {
        Some(Display::Working) => "is mid-turn",
        Some(Display::Waiting) => "is waiting on a person",
        _ => return Ok(()),
    };
    Err(err(
        "agent_busy",
        409,
        format!("{who} {why}, and {PRODUCT_NAME} switches the model only at its prompt so its turn isn't cut into. Try again when it's done. Nothing was sent."),
    ))
}

/// The switch once the session is known: busy check, then the inject,
/// then the wait-and-restore on `settings`. `inject` types the command.
/// The outer `Err` is a refusal (nothing sent); the inner one a restore
/// that failed after the switch went through.
pub(crate) fn switch_live(
    display: Option<Display>,
    who: &str,
    pick: &str,
    settings: &Path,
    default: Option<&str>,
    wait: Duration,
    inject: impl FnOnce(&str) -> Result<(), &'static str>,
) -> Result<Result<Restore, String>, SidecarError> {
    busy_refusal(display, who)?;
    let before = cms::snapshot(settings);
    inject(&format!("/model {pick}")).map_err(|code| {
        err(code, 409, format!("the /model command didn't reach the session ({code}); nothing was switched"))
    })?;
    Ok(cms::wait_and_restore(settings, &before, pick, default, wait, SAVE_POLL))
}

/// The Thread note for a switch.
pub(crate) fn note_text(pick: &str, restore: &Result<Restore, String>) -> String {
    let head = format!("Model: {pick} for this chat");
    match restore {
        Ok(Restore::Restored { to: Some(m) }) => format!("{head}; your default stays {m}."),
        Ok(Restore::Restored { to: None }) => format!("{head}; your default stays Claude's own (none saved)."),
        Ok(Restore::Kept { model }) => format!("{head}; your default stays {model}."),
        Ok(Restore::AlreadyPick) => format!("{head}; your default stays {pick} (it already was)."),
        Ok(Restore::ChangedElsewhere { model }) => format!(
            "{head}. Your saved default changed to {} by something else meanwhile, so {PRODUCT_NAME} left it.",
            model.as_deref().unwrap_or("nothing")
        ),
        Ok(Restore::NotWritten) => format!("{head}; Claude didn't save it as your default."),
        Err(e) => format!("{head}, but {PRODUCT_NAME} couldn't put your default back: {e}"),
    }
}

fn restore_json(restore: &Result<Restore, String>) -> Value {
    match restore {
        Ok(Restore::Restored { to }) => json!({ "outcome": "restored", "default": to }),
        Ok(Restore::Kept { model }) => json!({ "outcome": "kept", "default": model }),
        Ok(Restore::AlreadyPick) => json!({ "outcome": "already_pick" }),
        Ok(Restore::ChangedElsewhere { model }) => json!({ "outcome": "changed_elsewhere", "default": model }),
        Ok(Restore::NotWritten) => json!({ "outcome": "not_written" }),
        Err(e) => json!({ "outcome": "failed", "error": e }),
    }
}

struct Live {
    sid: SessionId,
    map_key: Option<String>,
    program: String,
    args: Vec<String>,
    cwd: String,
}

fn live_session(raw: Option<&str>) -> Result<Live, SidecarError> {
    let raw = raw.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| err("bad_request", 400, "session_id required"))?;
    let parsed = SessionId::parse(raw).ok_or_else(|| err("bad_request", 400, "session_id is not a session id"))?;
    // The daemon's session id, or the conversation id a session's own
    // terminal sees as K2_SESSION_ID (the harness's --session-id/--resume).
    let session = crate::v2_session_map::lookup_by_session_id(&parsed)
        .or_else(|| {
            crate::v2_session_map::snapshot().into_iter().map(|(_, s)| s).find(|s| {
                s.args.windows(2).any(|w| matches!(w[0].as_str(), "--session-id" | "--resume") && w[1] == raw)
            })
        })
        .filter(|s| s.is_child_alive())
        .ok_or_else(|| err("no_session", 404, format!("no live agent session {raw}")))?;
    let sid = session.session_id;
    let map_key = crate::v2_session_map::snapshot()
        .into_iter()
        .find(|(_, s)| s.session_id == sid)
        .map(|(k, _)| k);
    Ok(Live {
        sid,
        map_key,
        program: session.program.clone().unwrap_or_default(),
        args: session.args.clone(),
        cwd: session.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
    })
}

fn harness_of(program: &str) -> &str {
    k2_core::workspace::model_splice::binary_token(program)
}

/// The model the session is on, when K2 knows: its last K2 switch, else
/// the model its argv names.
fn current_model(live: &Live) -> Option<String> {
    known_model(&live.sid.to_string(), &live.args)
}

/// The model a live session is on, when K2 knows (its last K2 switch, else
/// the model its argv names); `None` otherwise. The Thread's `/model` menu
/// and the roster's optional `model` (Sessions in the Thread S2b) read it.
pub(crate) fn known_model(session_id: &str, args: &[String]) -> Option<String> {
    if let Some(m) = lock(&CURRENT).get(session_id) {
        return Some(m.clone());
    }
    let flags = k2_core::workspace::model_splice::existing_model_flag_indices(args);
    let f = flags.last()?;
    let picked = match args[f.index].strip_prefix("--model=") {
        Some(v) => Some(v.to_string()),
        None => args.get(f.index + 1).cloned(),
    };
    picked.map(|m| m.trim().to_string()).filter(|m| !m.is_empty())
}

/// Remember the model K2 just switched a live session to.
pub(crate) fn note_switched(session_id: &str, model: &str) {
    lock(&CURRENT).insert(session_id.to_string(), model.to_string());
}

fn project_of(cwd: &str) -> Option<(String, String)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd)?;
    Some((id, cwd.to_string()))
}

/// A passport reaches only its own workspace's sessions: a session it
/// can't name as its own is one 403 (never whether it exists).
fn own_session(caller: &Caller, session_id: Option<&str>) -> Result<Live, SidecarError> {
    let passport = match caller {
        Caller::Agent(_) | Caller::AdminAgent(_) | Caller::Shell { .. } => caller.passport_project().map(str::to_string),
        _ => None,
    };
    let Some(own) = passport else { return live_session(session_id) };
    let refused = || {
        err(
            "own_workspace_only",
            403,
            "an agent switches the model of its own workspace's sessions only; a person can do it for another",
        )
    };
    let live = live_session(session_id).map_err(|_| refused())?;
    match project_of(&live.cwd) {
        Some((id, _)) if id == own => Ok(live),
        _ => Err(refused()),
    }
}

/// `GET /cli/sessions/model/options`.
pub(crate) fn handle_options(caller: &Caller, params: &HashMap<String, String>) -> Result<Value, SidecarError> {
    gate(caller)?;
    let live = own_session(caller, params.get("session_id").map(String::as_str))?;
    let harness = harness_of(&live.program).to_string();
    let workspace_default = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::model_splice::load_workspace_model(&conn, &live.cwd).0
    };
    Ok(json!({
        "ok": true,
        "sessionId": live.sid.to_string(),
        "harness": harness,
        "switchable": harness == "claude",
        "current": current_model(&live),
        "serverDefault": k2_core::app_settings::server_default_model(&live.program),
        "workspaceDefault": workspace_default,
    }))
}

/// `POST /cli/sessions/model`.
pub(crate) fn handle_switch(caller: &Caller, body: &Value) -> Result<Value, SidecarError> {
    gate(caller)?;
    let pick = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| err("bad_request", 400, "model required (for example opus)"))?
        .to_string();
    if !k2_core::app_settings::valid_model_id(&pick) {
        return Err(err("bad_model", 400, format!("{pick:?} is not a model id")));
    }
    let live = own_session(caller, body.get("session_id").and_then(Value::as_str))?;
    if harness_of(&live.program) != "claude" {
        return Err(err(
            "harness_unsupported",
            409,
            format!(
                "switching the model live works for Claude sessions; this one runs {}",
                if live.program.is_empty() { "a shell" } else { harness_of(&live.program) }
            ),
        ));
    }
    let project = project_of(&live.cwd);
    let who = "The agent";
    let display = crate::activity_events::displays().get(&live.sid.to_string()).map(|(d, _)| *d);
    let settings = cms::settings_path(&claude_home(&live.sid, live.map_key.as_deref()));
    let default = k2_core::app_settings::server_default_model(&live.program);
    let sid = live.sid;
    let restore = switch_live(display, who, &pick, &settings, default.as_deref(), SAVE_WAIT, |cmd| {
        crate::workspace_msg::inject_cli_command(&sid, cmd)
    })?;
    note_switched(&live.sid.to_string(), &pick);
    let text = note_text(&pick, &restore);
    let noted = post_note(body.get("thread").and_then(Value::as_str), project.as_ref(), &text);
    k2_core::log_debug!("[sessions-model] session={} model={pick} restore={restore:?} noted={noted}", live.sid);
    Ok(json!({
        "ok": true,
        "sessionId": live.sid.to_string(),
        "model": pick,
        "default": restore_json(&restore),
        "note": text,
        "noted": noted,
    }))
}

/// The note goes on the Thread the client named when it is this session's
/// workspace's, else on the workspace's own Thread.
fn post_note(thread: Option<&str>, project: Option<&(String, String)>, text: &str) -> bool {
    let Some((project_id, path)) = project else { return false };
    let addr = thread
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .filter(|t| crate::overlay_routes::thread_project_of(t).as_deref() == Some(project_id.as_str()))
        .unwrap_or(path.as_str());
    match crate::overlay_routes::post_k2_note(addr, text, "k2-model", k2_core::overlay::SystemNotice::info("session.model_switched")) {
        Ok(_) => true,
        Err(e) => {
            k2_core::log_debug!("[sessions-model] note not posted on {addr}: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const FILE: &str = "{\n  \"model\": \"sonnet\",\n  \"permissions\": {\n    \"allow\": [\"Bash(ls:*)\"]\n  },\n  \"theme\": \"dark\"\n}\n";

    fn temp_settings(tag: &str) -> (PathBuf, PathBuf) {
        let home = std::env::temp_dir().join(format!("k2-sm-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&home).unwrap();
        let path = cms::settings_path(&home);
        std::fs::write(&path, FILE).unwrap();
        (home, path)
    }

    /// Mid-turn (or waiting on a person): refused with a clear line, the
    /// command is never typed, the settings file is untouched.
    #[test]
    fn refused_while_mid_turn_and_nothing_is_sent() {
        let (home, path) = temp_settings("busy");
        for d in [Display::Working, Display::Waiting] {
            let typed = Cell::new(false);
            let e = switch_live(Some(d), "ws/1", "haiku", &path, Some("opus"), Duration::from_millis(100), |_| {
                typed.set(true);
                Ok(())
            })
            .expect_err("busy is refused");
            assert_eq!((e.code, e.status), ("agent_busy", 409));
            assert!(e.hint.contains("Nothing was sent"), "{}", e.hint);
            assert!(!typed.get(), "the command is never typed while busy");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// At its prompt: K2 types `/model <pick>`; Claude saves the pick; K2
    /// puts the key back to the server default, and only that key changes.
    #[test]
    fn switch_types_the_command_then_restores_only_the_model_key() {
        let (home, path) = temp_settings("ok");
        for d in [None, Some(Display::Idle), Some(Display::Monitoring)] {
            std::fs::write(&path, FILE).unwrap();
            let typed = Cell::new(String::new());
            let p = path.clone();
            let r = switch_live(d, "ws/1", "haiku", &path, Some("opus"), Duration::from_secs(5), |cmd| {
                typed.set(cmd.to_string());
                // Claude saves the pick a moment later.
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    let raw = std::fs::read_to_string(&p).unwrap();
                    std::fs::write(&p, raw.replace("\"sonnet\"", "\"haiku\"")).unwrap();
                });
                Ok(())
            })
            .expect("switched");
            assert_eq!(typed.take(), "/model haiku");
            assert_eq!(r, Ok(Restore::Restored { to: Some("opus".into()) }));
            let after = std::fs::read_to_string(&path).unwrap();
            assert_eq!(after, FILE.replace("\"sonnet\"", "\"opus\""), "only the model value changed");
            assert_eq!(note_text("haiku", &r), "Model: haiku for this chat; your default stays opus.");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The file changed underneath to something that isn't K2's pick: left
    /// alone, and the note says so.
    #[test]
    fn no_restore_when_the_file_changed_underneath() {
        let (home, path) = temp_settings("else");
        let p = path.clone();
        let r = switch_live(None, "ws/1", "haiku", &path, None, Duration::from_millis(400), |_| {
            let raw = std::fs::read_to_string(&p).unwrap();
            std::fs::write(&p, raw.replace("\"sonnet\"", "\"fable\"")).unwrap();
            Ok(())
        })
        .expect("switched");
        assert_eq!(r, Ok(Restore::ChangedElsewhere { model: Some("fable".into()) }));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE.replace("\"sonnet\"", "\"fable\""));
        assert!(note_text("haiku", &r).contains(&format!("{} left it", k2_core::brand::PRODUCT_NAME)));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_failed_inject_is_a_refusal_and_writes_nothing() {
        let (home, path) = temp_settings("dead");
        let e = switch_live(None, "ws/1", "haiku", &path, Some("opus"), Duration::from_millis(100), |_| Err("pty_died"))
            .expect_err("refused");
        assert_eq!((e.code, e.status), ("pty_died", 409));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn people_and_an_agent_on_its_own_sessions_may_switch() {
        assert!(gate(&Caller::Owner).is_ok());
        assert!(gate(&Caller::Login { username: "anna".into() }).is_ok());
        assert!(gate(&Caller::Shell { project_id: "p".into() }).is_ok());
        let agent = Caller::Agent(crate::sidecar_routes::AgentCaller {
            project_id: "p".into(),
            map_key: None,
            args: vec![],
            sandboxed: false,
        });
        assert!(gate(&agent).is_ok());
        let admin = Caller::AdminAgent(crate::admin_agent::AdminAgentCaller::for_tests("p", "s-admin"));
        assert!(gate(&admin).is_ok(), "an admin agent switches its own sessions' model like any agent");
        let e = handle_switch(&admin, &json!({"session_id": "x", "model": "opus"})).unwrap_err();
        assert_eq!((e.code, e.status), ("own_workspace_only", 403));
        assert_eq!(gate(&Caller::WrongCredential).unwrap_err().code, "wrong_credential");
        assert_eq!(gate(&Caller::Invalid).unwrap_err().code, "forbidden");
        // A session the agent can't name as its own (here: none) is one 403.
        let e = handle_switch(&agent, &json!({"session_id": "x", "model": "opus"})).unwrap_err();
        assert_eq!((e.code, e.status), ("own_workspace_only", 403));
    }

    /// The passport of a live session whose harness is bash (an agent on a
    /// plain shell harness) can't switch another session's model, nor read
    /// its menu. Since 0.46.18 it classes as an agent: no spawn door
    /// recorded it as a person's shell tab (`session_origin`).
    #[cfg(unix)]
    #[test]
    fn a_bash_harness_agents_passport_is_refused() {
        use k2_core::terminal::{DaemonPtyConfig, LabelSource};
        let _db = k2_core::db::scoped_for_test();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
        let _enter = rt.enter();
        let session = k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
            session_id: SessionId::new(),
            cols: 80,
            rows: 24,
            cwd: Some(PathBuf::from("/tmp")),
            program: Some("bash".to_string()),
            args: vec!["--norc".to_string(), "--noprofile".to_string()],
            durable_args: None,
            env: Default::default(),
            drain_on_exit: true,
            label: String::new(),
            label_source: LabelSource::Pty,
            sandbox: k2_core::terminal::SandboxSpec::Passthrough,
            cell_uid: None,
            overlay: None,
            survive: false,
            ptyd_meta: None,
            isolation: None,
        })
        .expect("spawn bash");
        let key = format!("tab-bash-{}", uuid::Uuid::new_v4().simple());
        crate::v2_session_map::register(key.clone(), session.clone());
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: "w-bash".into(),
            agent_address: "bash-agent".into(),
        };
        let caller = crate::sidecar_routes::caller_from_session(&session.session_id.to_string(), &principal);
        let other = SessionId::new().to_string();
        let switched = handle_switch(&caller, &json!({"session_id": other, "model": "opus"}));
        let menu = handle_options(&caller, &HashMap::from([("session_id".to_string(), other.clone())]));
        crate::v2_session_map::unregister(&key);
        session.kill();
        assert!(matches!(caller, Caller::Agent(_)), "a bash session K2 didn't open as a person's tab is an agent: {caller:?}");
        let e = switched.expect_err("a passport never switches another workspace's session");
        assert_eq!((e.code, e.status), ("own_workspace_only", 403));
        assert_eq!(menu.expect_err("nor reads its menu").code, "own_workspace_only");
    }

    /// An agent, the admin agent too, switches the model of
    /// its OWN workspace's sessions; another workspace's session is one 403
    /// for both (the admin agent's extra reach is permission switches).
    #[cfg(unix)]
    #[test]
    fn an_agent_and_the_admin_agent_reach_their_own_workspaces_sessions_only() {
        use k2_core::terminal::{DaemonPtyConfig, LabelSource};
        let _db = k2_core::db::scoped_for_test();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
        let _enter = rt.enter();
        let dir = std::env::temp_dir().join(format!("k2-model-own-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("workspace folder");
        let path = dir.to_string_lossy().to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path, handle) VALUES ('w-own', 'own', ?1, 'own-model-ws')",
                rusqlite::params![path],
            )
            .expect("project");
        }
        let session = k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
            session_id: SessionId::new(),
            cols: 80,
            rows: 24,
            cwd: Some(dir.clone()),
            program: Some("bash".to_string()),
            args: vec!["--norc".to_string(), "--noprofile".to_string()],
            durable_args: None,
            env: Default::default(),
            drain_on_exit: true,
            label: String::new(),
            label_source: LabelSource::Pty,
            sandbox: k2_core::terminal::SandboxSpec::Passthrough,
            cell_uid: None,
            overlay: None,
            survive: false,
            ptyd_meta: None,
            isolation: None,
        })
        .expect("spawn bash");
        let key = format!("tab-own-{}", uuid::Uuid::new_v4().simple());
        crate::v2_session_map::register(key.clone(), session.clone());
        let sid = session.session_id.to_string();
        let agent = |ws: &str| {
            Caller::Agent(crate::sidecar_routes::AgentCaller { project_id: ws.into(), map_key: None, args: vec![], sandboxed: false })
        };
        let admin = |ws: &str| Caller::AdminAgent(crate::admin_agent::AdminAgentCaller::for_tests(ws, "s-admin"));
        let own_agent = own_session(&agent("w-own"), Some(&sid)).map(|l| l.cwd);
        let own_admin = own_session(&admin("w-own"), Some(&sid)).map(|l| l.cwd);
        let other_agent = own_session(&agent("w-other"), Some(&sid)).map(|l| l.cwd);
        let other_admin = own_session(&admin("w-other"), Some(&sid)).map(|l| l.cwd);
        crate::v2_session_map::unregister(&key);
        session.kill();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(own_agent.expect("an agent reaches its own workspace's session"), path);
        assert_eq!(own_admin.expect("the admin agent reaches its own workspace's session"), path);
        let e = other_agent.expect_err("an agent never reaches another workspace's session");
        assert_eq!((e.code, e.status), ("own_workspace_only", 403));
        let e = other_admin.expect_err("nor does the admin agent");
        assert_eq!((e.code, e.status), ("own_workspace_only", 403));
    }

    #[test]
    fn switch_checks_the_model_and_the_session() {
        let e = handle_switch(&Caller::Owner, &json!({"session_id": "x"})).unwrap_err();
        assert_eq!((e.code, e.status), ("bad_request", 400));
        let e = handle_switch(&Caller::Owner, &json!({"session_id": "x", "model": "opus; rm"})).unwrap_err();
        assert_eq!((e.code, e.status), ("bad_model", 400));
        let e = handle_switch(&Caller::Owner, &json!({"session_id": "x", "model": "-p"})).unwrap_err();
        assert_eq!(e.code, "bad_model");
        let gone = SessionId::new().to_string();
        let e = handle_switch(&Caller::Owner, &json!({"session_id": gone, "model": "opus"})).unwrap_err();
        assert_eq!((e.code, e.status), ("no_session", 404));
    }
}

//! An Antigravity (`agy`) chat keeps its Thread, name and address once agy
//! has made its conversation (`k2_daemon::agy_pairing`).
//!
//! agy here is a shell shim on a temp HOME: it runs each line typed into its
//! terminal. The test writes a conversation as agy does (its file and its
//! summary row) and types the line that takes the presence lock. Time is the
//! `now` given to `poll_all_once`; nothing waits for a backoff.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use k2_core::workspace_session_handles as handles;
use k2_daemon::v2_spawn::{handle_v2_close, handle_v2_spawn};
use k2_daemon::{activity_store, activity_transcript, v2_session_map};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

struct Bed {
    ws: PathBuf,
    cli_dir: PathBuf,
    project: String,
    agents: Vec<String>,
    _shim: k2_core::test_env::EnvVar,
    _g: k2_core::test_env::SerialGuard,
    _home: k2_core::test_env::StubHome,
}

impl Bed {
    /// `locks`: this agy keeps presence locks (the folder is there).
    fn new(locks: bool) -> Self {
        let home = k2_core::test_env::StubHome::new("agy-pairing");
        let g = k2_core::test_env::serial(&TEST_LOCK);
        k2_core::test_isolation::assert_isolated_from_prod();
        let home_dir = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        let shims = home_dir.join("shims");
        std::fs::create_dir_all(&shims).expect("shim dir");
        k2_core::test_env::write_executable(&shims.join("agy"), "#!/bin/sh\nwhile IFS= read -r line; do eval \"$line\"; done\n");
        let shim = k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &shims);
        k2_core::db::init_for_tests();
        activity_store::clear_for_tests();
        v2_session_map::clear_for_tests();

        let cli_dir = home_dir.join(".gemini").join("antigravity-cli");
        std::fs::create_dir_all(cli_dir.join("conversations")).expect("agy store");
        if locks {
            std::fs::create_dir_all(cli_dir.join("presence")).expect("presence dir");
        }
        summaries(&cli_dir)
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT '', \
                 preview text NOT NULL DEFAULT '', step_count integer NOT NULL DEFAULT 0, \
                 last_modified_time datetime NOT NULL, workspace_uris text NOT NULL, \
                 parent_conversation_id text NOT NULL DEFAULT '', PRIMARY KEY (conversation_id))",
            )
            .expect("summaries table");

        let project = format!("agy-pair-{}", uuid::Uuid::new_v4());
        let ws = home_dir.join(&project);
        std::fs::create_dir_all(&ws).expect("workspace dir");
        let ws = dunce::canonicalize(&ws).expect("canonical workspace");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, path, name, color, agent_mode, pinned, tab_order) \
                 VALUES (?1, ?2, 'agy-pair', '#123456', 'off', 0, 0)",
                rusqlite::params![project, ws.to_string_lossy().as_ref()],
            )
            .expect("project");
        }
        Self { ws, cli_dir, project, agents: Vec::new(), _shim: shim, _g: g, _home: home }
    }

    /// Open an agy tab with `args`; its pane group id.
    fn open(&mut self, args: &[&str]) -> String {
        let pane = uuid::Uuid::new_v4().to_string();
        let agent = format!("tab-{pane}");
        self.spawn(&agent, args);
        pane
    }

    fn spawn(&mut self, agent: &str, args: &[&str]) {
        let r = handle_v2_spawn(
            serde_json::json!({ "agent_name": agent, "cwd": self.ws, "command": "agy", "args": args }).to_string().as_bytes(),
        );
        assert_eq!(r.status, "200 OK", "{}", r.body);
        self.agents.push(agent.to_string());
    }

    /// agy writes conversation `id` for this folder.
    fn write_conversation(&self, id: &str) {
        let uri = format!("[\"file://{}\"]", self.ws.to_string_lossy().replace(' ', "%20"));
        summaries(&self.cli_dir)
            .execute(
                "INSERT INTO conversation_summaries (conversation_id, last_modified_time, workspace_uris) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, chrono::Utc::now().format("%Y-%m-%d %H:%M:%S%.9f+00:00").to_string(), uri],
            )
            .expect("summary row");
        std::fs::write(self.cli_dir.join("conversations").join(format!("{id}.db")), b"agy").expect("conversation file");
    }

    /// The agy of `agent` writes conversation `id` and holds its lock.
    fn talk(&self, agent: &str, id: &str) {
        self.write_conversation(id);
        let lock = self.cli_dir.join("presence").join(format!("{id}.lock"));
        let session = v2_session_map::lookup_by_agent_name(agent).expect("live agy");
        session.write(format!("exec 9>'{}'\n", lock.display()).into_bytes());
        let deadline = Instant::now() + Duration::from_secs(15);
        while !lock.exists() {
            assert!(Instant::now() < deadline, "agy never took {}", lock.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn conversation(&self, pane: &str) -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::get(&conn, &self.project, pane)
            .expect("read tab row")
            .expect("the tab has a row")
            .session_id
    }

    fn address(&self, key: &str) -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        handles::current_address_for(&conn, &self.project, key).expect("address")
    }

    /// A person names the chat and writes in its Thread.
    fn name_and_post(&self, key: &str, name: &str, body: &str) {
        k2_core::chat_history::rename_session_scoped("agy", key, name, Some(&self.ws.to_string_lossy())).expect("rename");
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::overlay::post_thread(&conn, key, &self.project, "rosita", "agy-pair/x", body, "compose").expect("post");
    }

    /// The daemon restarts and adopts the agy that kept running.
    fn restart_daemon(&self, agent: &str) {
        let session = v2_session_map::lookup_by_agent_name(agent).expect("live agy");
        activity_store::clear_for_tests();
        v2_session_map::register(agent.to_string(), Arc::clone(&session));
    }
}

impl Drop for Bed {
    fn drop(&mut self) {
        for a in &self.agents {
            if let Some(s) = v2_session_map::unregister(a) {
                s.kill();
            }
        }
        activity_store::clear_for_tests();
    }
}

fn summaries(cli_dir: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(cli_dir.join("conversation_summaries.db")).expect("open summaries")
}

fn thread(key: &str) -> Vec<String> {
    k2_core::overlay::read_thread(key, 0)
        .expect("read thread")
        .into_iter()
        .map(|i| i.doc.body.expect("text"))
        .collect()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The field case: agy writes its conversation 48 s after the spawn; the
/// person had already named the chat and posted to its Thread. Closed and
/// opened again from Chats (by the conversation), it is the same chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopened_agy_chat_keeps_its_address_name_and_thread() {
    for locks in [true, false] {
        let mut bed = Bed::new(locks);
        let t0 = now_ms();
        let pane = bed.open(&[]);
        bed.name_and_post(&pane, "Scientist", "hello agy");
        let address = bed.address(&pane).expect("address before");
        for at in [0, 5_000, 15_000, 35_000] {
            activity_transcript::poll_all_once(t0 + at);
            assert_eq!(bed.conversation(&pane), None, "nothing to pair at {at} ms (locks: {locks})");
        }
        let id = new_id();
        if locks {
            bed.talk(&format!("tab-{pane}"), &id);
        } else {
            bed.write_conversation(&id);
        }
        activity_transcript::poll_all_once(t0 + 48_000);
        activity_transcript::poll_all_once(t0 + 75_100);
        assert_eq!(bed.conversation(&pane).as_deref(), Some(id.as_str()), "paired (locks: {locks})");

        let closed = handle_v2_close(
            serde_json::json!({ "agent_name": format!("tab-{pane}"), "force": true, "clear_index": true, "reason": "tab_close" })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(closed.status, "200 OK", "{}", closed.body);
        let again = bed.open(&["--conversation", &id]);
        assert_eq!(bed.conversation(&again).as_deref(), Some(id.as_str()));
        assert_eq!(bed.address(&id).as_deref(), Some(address.as_str()), "same address (locks: {locks})");
        let names = k2_core::chat_history::get_custom_names().expect("names");
        assert_eq!(names.get(&format!("agy:{id}")).map(String::as_str), Some("Scientist"), "{names:?}");
        assert_eq!(thread(&id), ["hello agy"], "same Thread (locks: {locks})");
    }
}

/// Two agy tabs in one folder, and the second one talks first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_agy_tabs_in_one_folder_never_swap() {
    let mut bed = Bed::new(true);
    let t0 = now_ms();
    let (a, b) = (bed.open(&[]), bed.open(&[]));
    let (conv_a, conv_b) = (new_id(), new_id());
    bed.talk(&format!("tab-{b}"), &conv_b);
    activity_transcript::poll_all_once(t0 + 60_000);
    assert_eq!((bed.conversation(&a), bed.conversation(&b)), (None, Some(conv_b.clone())));
    bed.talk(&format!("tab-{a}"), &conv_a);
    activity_transcript::poll_all_once(t0 + 120_100);
    assert_eq!((bed.conversation(&a), bed.conversation(&b)), (Some(conv_a), Some(conv_b)));
}

/// Without the lock, a conversation two waiting tabs could own goes to
/// neither, also after one of them has closed; the next one, begun when the
/// other was gone, is paired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_lock_a_contested_conversation_is_claimed_by_nobody() {
    let mut bed = Bed::new(false);
    let t0 = now_ms();
    let (a, b) = (bed.open(&[]), bed.open(&[]));
    let contested = new_id();
    bed.write_conversation(&contested);
    activity_transcript::poll_all_once(t0 + 60_000);
    assert_eq!((bed.conversation(&a), bed.conversation(&b)), (None, None));

    let closed = handle_v2_close(serde_json::json!({ "agent_name": format!("tab-{a}"), "force": true }).to_string().as_bytes());
    assert_eq!(closed.status, "200 OK", "{}", closed.body);
    activity_transcript::poll_all_once(t0 + 120_100);
    assert_eq!(bed.conversation(&b), None, "the closed tab's conversation is not this tab's");
}

/// A bare agy that outlived the daemon that started it is paired by the next
/// one, by its lock or by the folder since the process began.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unpaired_running_tab_is_paired_after_a_daemon_restart() {
    for locks in [true, false] {
        let mut bed = Bed::new(locks);
        let pane = bed.open(&[]);
        let agent = format!("tab-{pane}");
        bed.name_and_post(&pane, "Night shift", "before the restart");
        let address = bed.address(&pane).expect("address before");
        let id = new_id();
        if locks {
            bed.talk(&agent, &id);
        } else {
            bed.write_conversation(&id);
        }
        // Past the folder rule's slack, so only the process's own start
        // makes the conversation this chat's.
        std::thread::sleep(Duration::from_millis(2_500));
        bed.restart_daemon(&agent);
        activity_transcript::poll_all_once(now_ms() + 60_000);
        assert_eq!(bed.conversation(&pane).as_deref(), Some(id.as_str()), "paired (locks: {locks})");
        assert_eq!(bed.address(&id).as_deref(), Some(address.as_str()));
        assert_eq!(thread(&id), ["before the restart"]);
    }
}

/// A new conversation begun inside a paired, running agy leaves the chat as
/// it was, also when the next daemon looks at the process again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paired_chat_keeps_its_thread_when_agy_begins_another_conversation() {
    let mut bed = Bed::new(true);
    let pane = bed.open(&[]);
    let agent = format!("tab-{pane}");
    bed.name_and_post(&pane, "Steady", "still here");
    let address = bed.address(&pane).expect("address before");
    let (first, second) = (new_id(), new_id());
    bed.talk(&agent, &first);
    activity_transcript::poll_all_once(now_ms() + 60_000);
    assert_eq!(bed.conversation(&pane).as_deref(), Some(first.as_str()));
    bed.talk(&agent, &second);
    bed.restart_daemon(&agent);
    activity_transcript::poll_all_once(now_ms() + 60_000);
    assert_eq!(bed.conversation(&pane).as_deref(), Some(first.as_str()), "the chat stays on its conversation");
    assert_eq!(bed.address(&first).as_deref(), Some(address.as_str()));
    assert_eq!(thread(&first), ["still here"]);
}

/// The refresh button on an agy tab. Before K2 knows the conversation it
/// says so and leaves the process alone; then it resumes that conversation
/// in the same chat, even when the conversation is newer than the last look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_resumes_the_paired_conversation_or_says_it_cannot_yet() {
    let mut bed = Bed::new(true);
    let pane = bed.open(&[]);
    let agent = format!("tab-{pane}");
    bed.name_and_post(&pane, "Refreshed", "keep me");
    let address = bed.address(&pane).expect("address before");
    let before = v2_session_map::lookup_by_agent_name(&agent).expect("live agy").session_id;
    let refresh = || {
        k2_daemon::v2_spawn::handle_v2_refresh(
            serde_json::json!({ "agent_name": agent, "cwd": bed.ws }).to_string().as_bytes(),
        )
    };

    let refused = refresh();
    assert_eq!(refused.status, "409 Conflict", "{}", refused.body);
    assert!(refused.body.contains("Send it a message, wait a minute and try again."), "{}", refused.body);
    let still = v2_session_map::lookup_by_agent_name(&agent).expect("still there");
    assert_eq!(still.session_id, before, "nothing was restarted");
    assert!(still.is_child_alive());

    let id = new_id();
    bed.talk(&agent, &id);
    let done = refresh();
    assert_eq!(done.status, "200 OK", "{}", done.body);
    let live = v2_session_map::lookup_by_agent_name(&agent).expect("live after the refresh");
    assert_ne!(live.session_id, before, "a new process");
    assert_eq!(live.args, ["--conversation".to_string(), id.clone()]);
    assert_eq!(bed.conversation(&pane).as_deref(), Some(id.as_str()));
    assert_eq!(bed.address(&id).as_deref(), Some(address.as_str()));
    assert_eq!(thread(&id), ["keep me"]);
}

/// Closed right after its first message, before the next look: still paired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_an_unpaired_tab_pairs_it_first() {
    let mut bed = Bed::new(true);
    let pane = bed.open(&[]);
    bed.name_and_post(&pane, "Quick one", "bye");
    let id = new_id();
    bed.talk(&format!("tab-{pane}"), &id);
    let closed = handle_v2_close(serde_json::json!({ "agent_name": format!("tab-{pane}"), "force": true }).to_string().as_bytes());
    assert_eq!(closed.status, "200 OK", "{}", closed.body);
    assert_eq!(thread(&id), ["bye"]);
}

/// Opening the workspace's own agy chat when it has no conversation yet: the
/// folder's newest one is an agy tab's, so it isn't resumed. One nobody has
/// still is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pinned_agy_chat_never_starts_on_a_tabs_conversation() {
    let mut bed = Bed::new(true);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let preset = new_id();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES (?1, 'agy pairing', 'agy', '', 1, 950, 0)",
            [&preset],
        )
        .expect("preset");
        conn.execute("UPDATE projects SET default_agent = ?2 WHERE id = ?1", [&bed.project, &preset]).expect("default agent");
    }
    let resolve = |ws: &Path| {
        k2_core::workspace::resume_chat::resolve_resume_chat_args_ex(&ws.to_string_lossy(), false).expect("resolve")
    };
    let free = new_id();
    bed.write_conversation(&free);
    let pane = bed.open(&[]);
    let held = new_id();
    bed.talk(&format!("tab-{pane}"), &held);
    activity_transcript::poll_all_once(now_ms() + 60_000);
    assert_eq!(bed.conversation(&pane).as_deref(), Some(held.as_str()), "the tab has the newest conversation");

    let out = resolve(&bed.ws);
    assert_eq!((out.provider.as_str(), out.resume_session.as_str()), ("agy", free.as_str()), "{:?}", out.args);

    // Only the tab's is left: the pinned chat starts its own.
    std::fs::remove_file(bed.cli_dir.join("conversations").join(format!("{free}.db"))).expect("remove the free one");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE workspace_sessions SET session_id = NULL WHERE project_id = ?1", [&bed.project]).expect("no pin");
    }
    let out = resolve(&bed.ws);
    assert!(!out.args.contains(&held), "{:?}", out.args);
    assert!(out.pending_session_discovery && !out.resumed_existing, "a bare agy: {:?}", out.args);
}

/// The workspace's own chat is paired however late agy writes, and never
/// with a conversation another running tab has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pinned_agy_chat_is_paired_with_its_own_conversation() {
    let mut bed = Bed::new(true);
    let t0 = now_ms();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) \
             VALUES (?1, ?2, NULL, 'agy', 'user', 'running', unixepoch())",
            rusqlite::params![new_id(), bed.project],
        )
        .expect("pinned row");
    }
    let project = bed.project.clone();
    bed.spawn(&project, &[]);
    let tab = bed.open(&[]);
    let (conv_tab, conv_main) = (new_id(), new_id());
    bed.talk(&format!("tab-{tab}"), &conv_tab);
    activity_transcript::poll_all_once(t0 + 60_000);
    let pin = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::get(&conn, &project).expect("read pin").expect("pinned row").session_id
    };
    assert_eq!(pin(), None, "the tab's conversation is not the pinned chat's");
    bed.talk(&project, &conv_main);
    activity_transcript::poll_all_once(t0 + 120_100);
    assert_eq!(pin().as_deref(), Some(conv_main.as_str()));
    assert_eq!(bed.conversation(&tab).as_deref(), Some(conv_tab.as_str()));
}

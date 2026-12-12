//! A live terminal running [`HARNESS`], which draws an agent CLI's
//! screens and writes down every byte it was sent.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::session_lookup::LiveSession;

/// Registering a session starts watchers on the daemon's runtime.
static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> = std::sync::LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime")
});

const HARNESS: &str = include_str!("fake_agent_cli.py");

pub(crate) struct Rig {
    pub live: LiveSession,
    pub key: String,
    pub dir: PathBuf,
    n: u32,
    _runtime: tokio::runtime::EnterGuard<'static>,
}

/// What the fake CLI wrote down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// Bytes (hex) typed while a prompt was open.
    Key(String),
    /// An Enter picked the open prompt's option.
    Answered,
    /// The input box's text, sent with Enter.
    Submit(String),
}

impl Rig {
    /// `kind` is `claude` or `codex`: the program's own name, which is how
    /// K2 knows whose screen it is.
    pub fn start(kind: &str) -> Self {
        Self::start_in(kind, &format!("held-{}", uuid::Uuid::new_v4().simple()), None)
    }

    /// A session registered under `key` (a tab, or a workspace's own), in
    /// `cwd` (its own temp folder when `None`).
    pub fn start_in(kind: &str, key: &str, cwd: Option<PathBuf>) -> Self {
        use k2_core::terminal::{DaemonPtyConfig, LabelSource};
        let dir = std::env::temp_dir().join(format!("k2-held-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("rig dir");
        let program = dir.join(kind);
        k2_core::test_env::write_executable(&program, HARNESS);
        let cfg = DaemonPtyConfig {
            session_id: k2_core::session::SessionId::new(),
            cols: 100,
            rows: 30,
            cwd: Some(cwd.unwrap_or_else(|| dir.clone())),
            program: Some(program.to_string_lossy().into_owned()),
            args: vec![
                kind.to_string(),
                dir.join("scene").to_string_lossy().into_owned(),
                dir.join("log").to_string_lossy().into_owned(),
            ],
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
        };
        let runtime = RUNTIME.enter();
        let session = {
            // The temp-HOME belt refuses any program outside the system bin
            // dirs; this fake is ours.
            let _allow = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::ALLOW_REAL_ENV, "1");
            k2_core::test_env::spawn_plain_pty(cfg).expect("spawn the fake agent CLI")
        };
        crate::v2_session_map::register(key, session.clone());
        let rig = Rig { live: LiveSession(session), key: key.to_string(), dir, n: 0, _runtime: runtime };
        rig.wait_for_row("fake-agent-cli 0");
        rig
    }

    pub fn id(&self) -> String {
        self.live.session_id().to_string()
    }

    /// Show `scene` and wait until it is drawn: `idle`, `rm` (a permission
    /// prompt), `question` (a question menu), `quoted` (idle, under a
    /// transcript that quotes a prompt), `trap` (idle until text lands in
    /// the input box, then a prompt opens), `other` (a view with neither).
    pub fn scene(&mut self, scene: &str) {
        self.n += 1;
        let tmp = self.dir.join("scene.new");
        std::fs::write(&tmp, format!("{} {scene}\n", self.n)).expect("write the scene");
        std::fs::rename(&tmp, self.dir.join("scene")).expect("swap the scene in");
        self.wait_for_row(&format!("fake-agent-cli {}", self.n));
    }

    pub fn screen(&self) -> String {
        self.live.visible_text_rows().join("\n")
    }

    fn wait_for_row(&self, row: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        // The header is drawn first: one more look lets the rest land.
        while !self.live.visible_text_rows().iter().any(|r| r.trim() == row) {
            assert!(Instant::now() < deadline, "the fake CLI never drew {row:?}:\n{}", self.screen());
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(60));
    }

    pub fn events(&self) -> Vec<Event> {
        let Ok(text) = std::fs::read_to_string(self.dir.join("log")) else { return Vec::new() };
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(l).unwrap_or_else(|e| panic!("log line {l:?}: {e}"));
                let field = |k: &str| v[k].as_str().unwrap_or_else(|| panic!("no {k} in {l}")).to_string();
                match v["ev"].as_str() {
                    Some("key") => Event::Key(field("hex")),
                    Some("answered") => Event::Answered,
                    Some("submit") => Event::Submit(field("text")),
                    other => panic!("unknown event {other:?}"),
                }
            })
            .collect()
    }

    /// The messages the agent received, in order.
    pub fn received(&self) -> Vec<String> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                Event::Submit(t) => Some(t),
                _ => None,
            })
            .collect()
    }

    /// Wait until `n` messages arrived, then long enough to see one more.
    pub fn wait_received(&self, n: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.received().len() < n {
            assert!(Instant::now() < deadline, "{n} messages never arrived; events {:?}; the screen:\n{}", self.events(), self.screen());
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(1500));
        self.received()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        crate::v2_session_map::unregister(&self.key);
        self.live.0.kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

//! Test-only isolation helpers shared across the crate.
//!
//! `$HOME` (and every other env var) is process-global, so every test that
//! changes it, or depends on it staying put, must serialize on ONE lock.
//! That lock is k2-core's [`k2_core::test_env::lock`]: k2-daemon's unit
//! tests link k2-core with `test-util`, so the daemon's tests and any
//! k2-core test code in the same binary share the exact same mutex
//! (quiet-gate PRD §5.3, 0.45.1). Before that, the daemon had its own HOME
//! lock plus private ones in `update_routes`, `dns/proxy`, `misc_routes`,
//! `watchdog` and `dns/routes`, and the boot_verifier tests set HOME under
//! none of them and never restored it.
//!
//! Use [`TempHome`] (RAII) or [`with_temp_home`] (closure) for a temp
//! `$HOME`, `k2_core::test_env::EnvVar` for any other variable, and
//! [`lock_home`] to hold the lock without changing anything. Never call
//! `std::env::set_var` for HOME/PATH/SHELL directly: a ratchet test fails.

#![cfg(test)]

use std::sync::Mutex;

/// RAII temp `$HOME` holding the shared env lock (see
/// [`k2_core::test_env::TempHome`]): `.k2/` pre-created, prod-isolation
/// checked, previous HOME restored and the dir removed on drop. Also
/// installs the daemon's [`k2_sql::host::SqlHost`] so every daemon test
/// shares the daemon's vault and caller context with `k2-sql`.
pub(crate) struct TempHome(k2_core::test_env::TempHome);

impl TempHome {
    pub(crate) fn new() -> Self {
        crate::sql::init_host();
        Self(k2_core::test_env::TempHome::new())
    }

    #[cfg(unix)]
    pub(crate) fn short() -> Self {
        crate::sql::init_host();
        Self(k2_core::test_env::TempHome::short())
    }

    /// A temp home in this checkout's `target/k2t/` (gitignored), never in
    /// the machine's `/tmp` ([`k2_core::test_env::TempHome::under`]).
    #[cfg(unix)]
    pub(crate) fn in_checkout() -> Self {
        crate::sql::init_host();
        let parent = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2t");
        Self(k2_core::test_env::TempHome::under(&parent))
    }
}

impl std::ops::Deref for TempHome {
    type Target = k2_core::test_env::TempHome;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Synchronous closure form of [`TempHome`].
pub(crate) fn with_temp_home<F: FnOnce()>(f: F) {
    let _home = TempHome::new();
    f();
}

/// A scratch folder under the system temp dir, removed on drop (no
/// `$HOME` change, no lock: for tests that only need a few files).
pub(crate) struct Scratch(std::path::PathBuf);

impl Scratch {
    pub(crate) fn new() -> Self {
        let p = std::env::temp_dir().join(format!("k2-scratch-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).expect("scratch dir");
        Scratch(p)
    }
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Hold the shared env lock WITHOUT changing anything — for tests that
/// set their own (deliberately SHORT) `$HOME` through
/// `k2_core::test_env::EnvVar`, or only need `$HOME` to stay put.
pub(crate) fn lock_home() -> k2_core::test_env::EnvLock {
    crate::sql::init_host();
    k2_core::test_env::lock()
}

/// A fresh (not yet created) `$HOME` path for tests that exec an
/// absolute-path stub: it must sit OUTSIDE the OS temp roots, because the
/// temp-HOME spawn belt refuses non-system programs there. Next to the test
/// binary when that dir is not under a temp root; otherwise (a target dir
/// under `/tmp`, as on a dev Mac) under `/var/tmp`, which the guard does not
/// treat as temp. Unique per call; the caller removes it.
pub(crate) fn stub_home_dir(tag: &str) -> std::path::PathBuf {
    use k2_core::terminal::agent_spawn_guard::GuardEnv;
    let name = format!("k2-{tag}-home-{}", uuid::Uuid::new_v4().simple());
    let is_temp = |dir: &std::path::Path| {
        GuardEnv { home: Some(dir.join(&name)), ..GuardEnv::from_process() }.home_is_temp()
    };
    let exe = std::env::current_exe().expect("test binary path");
    let beside_binary = exe.parent().expect("test binary dir").to_path_buf();
    let base = if !is_temp(&beside_binary) {
        beside_binary
    } else {
        std::path::PathBuf::from("/var/tmp")
    };
    assert!(
        !is_temp(&base),
        "no stub HOME location outside the OS temp roots (tried beside the test binary and \
         /var/tmp); is TMPDIR=/var/tmp?"
    );
    base.join(name)
}

/// RATCHET (quiet-gate PRD §5.3): no raw env mutation in k2-daemon `src/`.
/// Tests change env only through `k2_core::test_env` guards (the one env
/// lock, restore on drop). Production sites are listed with their counts;
/// lower a count when you remove one, never raise it.
#[test]
fn no_new_raw_env_mutation_in_k2_daemon() {
    const BASELINE: &[(&str, usize, usize)] = &[
        // Production: the VMM worker sets its fixed environment (PATH,
        // LD_LIBRARY_PATH; one loop) at the top of main, single-threaded,
        // after clearing the caller's.
        ("vmm_launch.rs", 1, 0),
        // Production (runtime stage H): capture_process_context drops
        // NOTIFY_SOCKET and K2_HANDOFF_FD at process start, single-threaded,
        // so no child inherits the unit's notify socket or the hand-off fd.
        ("handoff/mod.rs", 2, 0),
        // Production (front443, 0.46.1): systemd_fds::capture, called from
        // capture_process_context at process start (single-threaded), drops
        // LISTEN_PID / LISTEN_FDS / LISTEN_FDNAMES (one loop) so no child
        // inherits a claim to the :443 socket.
        ("front443/systemd_fds.rs", 1, 0),
    ];
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = manifest.join("src");
    let mut violations = k2_core::test_env::env_mutation_violations(&src, BASELINE);
    for (dir, label) in [
        ("../k2-daemon-ctx/src", "k2-daemon-ctx"),
        ("../k2-docs/src", "k2-docs"),
        ("../k2-sql/src", "k2-sql"),
        ("../k2-desktop/src", "k2-desktop"),
    ] {
        for v in k2_core::test_env::env_mutation_violations(&manifest.join(dir), &[]) {
            violations.push(format!("{label}/{v}"));
        }
    }
    assert!(
        violations.is_empty(),
        "raw env mutation over the ratchet:\n{}",
        violations.join("\n")
    );
}

/// No temp names from a `ThreadId` (see
/// `k2_core::test_env::thread_id_name_violations`).
#[test]
fn no_thread_id_temp_names_in_k2_daemon() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut v = Vec::new();
    for dir in [
        "src",
        "../k2-daemon-ctx/src",
        "../k2-docs/src",
        "../k2-sql/src",
        "../k2-desktop/src",
    ] {
        v.extend(k2_core::test_env::thread_id_name_violations(&manifest.join(dir)));
    }
    assert!(v.is_empty(), "use test_env::unique_temp_path, not a ThreadId:\n{}", v.join("\n"));
}

// ── Shared agent-hooks capture sink ───────────────────────────────────
//
// The agent-hooks sink slot (`k2_core::agent_hooks::set_sink`) is
// PROCESS-GLOBAL and last-writer-wins — so every event-asserting test
// module in the k2-daemon binary must share ONE capture sink (a module
// installing its own would silently steal emissions from the others).
// Tests run in parallel and all emissions land in the shared buffer;
// each assertion filters by its own (unique) entity id, so cross-test
// traffic is invisible. Used by `feedback_routes` and
// `project_group_routes` tests.

use std::sync::OnceLock;

static CAPTURED_EVENTS: OnceLock<Mutex<Vec<(String, serde_json::Value)>>> = OnceLock::new();

fn captured_events() -> &'static Mutex<Vec<(String, serde_json::Value)>> {
    CAPTURED_EVENTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Install the crate-wide capture sink (idempotent — installs once per
/// process; every later call is a no-op so the single-sink invariant
/// holds).
pub(crate) fn install_capture_sink() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        struct Capture;
        impl k2_core::agent_hooks::AgentHookEventSink for Capture {
            fn emit(&self, event: k2_core::agent_hooks::HookEvent, payload: serde_json::Value) {
                captured_events()
                    .lock()
                    .expect("capture sink lock")
                    .push((event.event_name().to_string(), payload));
            }
        }
        k2_core::agent_hooks::set_sink(Box::new(Capture));
    });
}

/// Snapshot the capture-buffer length BEFORE a mutation…
pub(crate) fn event_mark() -> usize {
    captured_events().lock().expect("capture sink lock").len()
}

/// …then collect every `(wire_name, payload)` emitted since. Callers
/// filter by their own unique entity id (`payload["id"]`,
/// `payload["groupId"]`, …) so parallel tests never see each other.
pub(crate) fn events_since(mark: usize) -> Vec<(String, serde_json::Value)> {
    captured_events().lock().expect("capture sink lock")[mark..].to_vec()
}

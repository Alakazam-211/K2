//! One `k2 job` run: passport, vault delivery, process, timeout, log.

use std::collections::HashMap;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use k2_core::jobs::{self as store, Job, JobError};
use k2_core::{cli_name, log_debug};
use parking_lot::Mutex;

use super::{Live, STOP_KILL, STOP_NONE};
use k2_core::brand::CLI_NAME;

/// A run's log keeps at most this much output (the rest is counted).
pub const LOG_CAP_BYTES: u64 = 1024 * 1024;
/// SIGTERM → SIGKILL grace on timeout or kill.
const KILL_GRACE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(100);

/// `~/.k2/jobs`.
pub fn jobs_dir() -> PathBuf {
    k2_core::paths::k2_home().join("jobs")
}

fn private_dir(d: &Path) -> std::io::Result<()> {
    k2_core::private_fs::create_private_dir_all(d)
}

/// What a run's processes share, so they stop together. Unix: the run's
/// own process group (`killpg`). Windows: a Job Object with
/// KILL_ON_JOB_CLOSE; there is no console to send Ctrl+Break to, so
/// "terminate" ends the job at once, and a daemon that dies takes its
/// runs with it (the job handle closes).
struct Group {
    #[cfg(unix)]
    pgid: i32,
    #[cfg(windows)]
    job: crate::publish_runtime::win_job::Job,
}

impl Group {
    fn term(&self) {
        #[cfg(unix)]
        unsafe {
            libc::killpg(self.pgid, libc::SIGTERM);
        }
        #[cfg(windows)]
        self.job.terminate();
    }

    fn kill(&self) {
        #[cfg(unix)]
        unsafe {
            libc::killpg(self.pgid, libc::SIGKILL);
        }
        #[cfg(windows)]
        self.job.terminate();
    }
}

/// Start a run of `job` now. `trigger`: schedule | catchup | manual.
/// Returns the run id once the process is started; the run finishes on its
/// own thread. A scheduled slot that finds a run in flight (or the
/// daemon-wide cap reached) is recorded as a skipped row.
pub fn start_run(job: &Job, trigger: &str, started_by: &str) -> Result<String, JobError> {
    start_run_for_slot(job, trigger, started_by, None)
}

/// [`start_run`] for a schedule slot: a slot that can't run is recorded
/// with the slot it stands for (0342 `slot_at`). Every row this writes
/// (and the run's end) nudges `jobs_changed`.
pub fn start_run_for_slot(job: &Job, trigger: &str, started_by: &str, slot: Option<DateTime<Utc>>) -> Result<String, JobError> {
    let r = start_inner(job, trigger, started_by, slot);
    if r.is_ok() || trigger != "manual" {
        super::events::changed(&job.workspace_id);
    }
    r
}

fn start_inner(job: &Job, trigger: &str, started_by: &str, slot: Option<DateTime<Utc>>) -> Result<String, JobError> {
    let db = k2_core::db::shared();
    let now = Utc::now();
    let run_id = super::new_run_id();
    let manual = trigger == "manual";
    if super::live_count() >= super::MAX_CONCURRENT_RUNS {
        if !manual {
            let conn = db.lock();
            let _ = store::insert_skipped(&conn, &run_id, &job.id, "skipped_busy", trigger, slot, started_by, now);
        }
        return Err(JobError::new("too_many_runs", 409, format!("{} job runs are already going; try again soon", super::MAX_CONCURRENT_RUNS)));
    }
    let session_id = format!("{}{}", crate::session_token::JOB_SID_PREFIX, run_id);
    let live = super::claim(Live {
        job_id: job.id.clone(),
        run_id: run_id.clone(),
        workspace_id: job.workspace_id.clone(),
        name: job.name.clone(),
        session_id: session_id.clone(),
        stop: std::sync::atomic::AtomicU8::new(STOP_NONE),
    });
    let Some(live) = live else {
        if !manual {
            let conn = db.lock();
            let _ = store::insert_skipped(&conn, &run_id, &job.id, "skipped_overlap", trigger, slot, started_by, now);
        }
        return Err(JobError::new("job_running", 409, format!("{} is already running ({CLI_NAME} job kill {} stops it)", job.name, job.name)));
    };

    let log_path = jobs_dir().join(&job.workspace_id).join(&job.name).join(format!("{run_id}.log"));
    {
        let conn = db.lock();
        if let Err(e) = store::insert_run(&conn, &run_id, &job.id, "running", trigger, Some(&log_path.display().to_string()), started_by, now) {
            super::release(&job.id, &run_id);
            return Err(e);
        }
    }
    // A wake-when heartbeat's check (prd-heartbeat-when-v1 §4.4): its env
    // and stdout tee. `None` for a plain job.
    let check = crate::heartbeat_when::run::begin(job, &run_id, trigger);
    match spawn(job, &live, &log_path, check.as_ref()) {
        Ok(started) => {
            let pid = started.child.id() as i64;
            // vault-ssh-passport: the run's processes are its workspace's
            // on the passport agent (its own keys, no per-job grant).
            #[cfg(unix)]
            crate::vault::passport_agent::note_job(&live.session_id, &job.workspace_id, &job.id, &job.name, pid);
            {
                let conn = db.lock();
                let _ = store::set_run_pid(&conn, &run_id, pid);
            }
            let job = job.clone();
            let live2 = live.clone();
            let r = std::thread::Builder::new()
                .name(format!("k2-job-{}", job.name))
                .spawn(move || supervise(job, live2, started));
            if let Err(e) = r {
                // The run can't be watched: stop it now rather than leave it loose.
                // (Windows: the dropped closure closed the run's job, which
                // killed it.)
                #[cfg(unix)]
                unsafe {
                    libc::killpg(pid as i32, libc::SIGKILL)
                };
                finish(&live, None, "spawn_failed", None, 0);
                return Err(JobError::new("spawn_failed", 500, format!("couldn't watch the run: {e}")));
            }
            Ok(run_id)
        }
        Err((e, mat)) => {
            if let Some(m) = mat {
                crate::vault::spawn::job_ended(&m);
            }
            let _ = std::fs::write(&log_path, format!("[k2] the job didn't start: {}\n", e.hint));
            finish(&live, None, "spawn_failed", None, 0);
            Err(e)
        }
    }
}

struct Started {
    child: std::process::Child,
    group: Group,
    sink: Arc<Mutex<Sink>>,
    readers: Vec<std::thread::JoinHandle<()>>,
    materialized: crate::vault::spawn::Materialized,
}

/// The run's working folder: the workspace folder, or a folder inside it
/// (checked on disk at every run: no symlink out).
pub fn run_dir(workspace_root: &Path, rel: &str) -> Result<PathBuf, JobError> {
    let bad = || JobError::new("path_outside_workspace", 400, "the job's folder isn't inside its workspace");
    let root = dunce::canonicalize(&workspace_root)
        .map_err(|_| JobError::new("workspace_missing", 409, "the workspace folder isn't there"))?;
    let rel = store::validate_cwd(rel)?;
    if rel.is_empty() {
        return Ok(root);
    }
    let p = dunce::canonicalize(&root.join(&rel)).map_err(|_| JobError::new("cwd_missing", 409, format!("{rel} isn't a folder in the workspace")))?;
    if !p.starts_with(&root) {
        return Err(bad());
    }
    if !p.is_dir() {
        return Err(JobError::new("cwd_missing", 409, format!("{rel} isn't a folder in the workspace")));
    }
    Ok(p)
}

/// PATH for a run: the `k2` CLI's homes first (`/usr/local/bin` on
/// macOS and Linux, `~/.local/bin` the Linux fallback, Homebrew), then the
/// daemon's own PATH, then the system folders. Cron's `/usr/bin:/bin`
/// has no `k2`; a job always does.
pub fn job_path(daemon_path: Option<&str>, home: Option<&Path>) -> String {
    #[cfg(windows)]
    {
        job_path_windows(daemon_path, home, std::env::var("LOCALAPPDATA").ok().as_deref(), std::env::var("SystemRoot").ok().as_deref())
    }
    #[cfg(not(windows))]
    {
        job_path_unix(daemon_path, home)
    }
}

/// Windows: `;`-separated (`:` is in every drive letter). The CLI's homes
/// first (`%LOCALAPPDATA%\<product>\cli`, where Install CLI puts the command, and
/// `~\.local\bin`), then the daemon's PATH, then the system folders.
#[cfg_attr(not(windows), allow(dead_code))]
fn job_path_windows(daemon_path: Option<&str>, home: Option<&Path>, local_app_data: Option<&str>, system_root: Option<&str>) -> String {
    let mut out: Vec<String> = vec![];
    let mut add = |p: String| {
        if !p.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&p)) {
            out.push(p);
        }
    };
    if let Some(l) = local_app_data {
        add(format!(r"{l}\{}\cli", k2_core::brand::PRODUCT_NAME));
    }
    if let Some(h) = home {
        add(format!(r"{}\.local\bin", h.display()));
    }
    for p in daemon_path.unwrap_or("").split(';') {
        add(p.to_string());
    }
    let root = system_root.unwrap_or(r"C:\Windows");
    for p in [format!(r"{root}\System32"), root.to_string(), format!(r"{root}\System32\Wbem")] {
        add(p);
    }
    out.join(";")
}

#[cfg_attr(windows, allow(dead_code))]
fn job_path_unix(daemon_path: Option<&str>, home: Option<&Path>) -> String {
    let mut out: Vec<String> = vec![];
    let mut add = |p: String| {
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    };
    add("/usr/local/bin".into());
    if let Some(h) = home {
        add(h.join(".local/bin").display().to_string());
    }
    if cfg!(target_os = "macos") {
        add("/opt/homebrew/bin".into());
    }
    for p in daemon_path.unwrap_or("").split(':') {
        add(p.to_string());
    }
    for p in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        add(p.to_string());
    }
    out.join(":")
}

/// The run's environment: clean (never the daemon's own, which may hold
/// K2's tokens), plus the passport, the CLI's port and the vault items.
fn job_env(job: &Job, root: &Path, run_id: &str, passport: &str) -> HashMap<String, String> {
    let mut env = HashMap::new();
    for k in ["HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR", "XDG_RUNTIME_DIR"] {
        if let Ok(v) = std::env::var(k) {
            if !v.is_empty() {
                env.insert(k.to_string(), v);
            }
        }
    }
    // Windows programs need the system's own variables to start.
    #[cfg(windows)]
    for k in ["SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT", "USERPROFILE", "USERNAME", "APPDATA", "LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "TEMP", "TMP", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE"] {
        if let Ok(v) = std::env::var(k) {
            if !v.is_empty() {
                env.insert(k.to_string(), v);
            }
        }
    }
    let home = k2_core::paths::home_dir();
    env.insert("PATH".into(), job_path(std::env::var("PATH").ok().as_deref(), home.as_deref()));
    let root_s = root.display().to_string();
    for k in ["K2_PROJECT_PATH", "K2SO_PROJECT_PATH"] {
        env.insert(k.into(), root_s.clone());
    }
    let port = k2_core::hook_config::get_port();
    if port > 0 {
        env.insert("K2_PORT".into(), port.to_string());
        env.insert("K2SO_PORT".into(), port.to_string());
    }
    // The passport rides the key the CLI already reads. No K2_HOOK_SOCK: a
    // job has no cell socket, so the CLI uses loopback TCP with the
    // passport, never the owner token (cli/k2 _cli_apply_auth_for_verb).
    env.insert("K2_HOOK_TOKEN".into(), passport.to_string());
    env.insert("K2SO_HOOK_TOKEN".into(), passport.to_string());
    env.insert("K2_JOB".into(), job.name.clone());
    env.insert("K2_JOB_RUN".into(), run_id.to_string());
    env
}

#[allow(clippy::type_complexity)]
fn spawn(
    job: &Job,
    live: &Arc<Live>,
    log_path: &Path,
    check: Option<&crate::heartbeat_when::run::CheckRun>,
) -> Result<Started, (JobError, Option<crate::vault::spawn::Materialized>)> {
    let root = crate::vault::workspace_path(&job.workspace_id)
        .ok_or_else(|| (JobError::new("workspace_missing", 409, "the job's workspace is gone"), None))?;
    let cwd = run_dir(Path::new(&root), &job.cwd).map_err(|e| (e, None))?;
    let root = dunce::canonicalize(&root).unwrap_or_else(|_| PathBuf::from(&root));
    if let Some(parent) = log_path.parent() {
        private_dir(parent).map_err(|e| (JobError::new("log_failed", 500, format!("log folder: {}", e.kind())), None))?;
    }
    let file = k2_core::private_fs::create_new_private_file(log_path)
        .map_err(|e| (JobError::new("log_failed", 500, format!("log file: {}", e.kind())), None))?;
    let passport = crate::session_token::mint_job_passport(&live.session_id, &job.workspace_id, &job.name);
    let mut env = job_env(job, &root, &live.run_id, &passport);
    if let Some(c) = check {
        c.add_env(&mut env, &root);
    }
    let mat = crate::vault::spawn::materialize_job(&mut env, &job.workspace_id, &job.id, &job.name, &live.session_id);
    let sink = Arc::new(Mutex::new(Sink { file, written: 0, total: 0, capped: false }));
    if !mat.skipped.is_empty() {
        sink.lock().note(&format!("[k2] vault items not delivered: {}\n", mat.skipped.join("; ")));
    }
    // Windows: found on the run's PATH by cmd.exe's rule; an npm shim runs
    // its target, another `.bat`/`.cmd` goes to std (which escapes its
    // arguments for cmd.exe).
    #[cfg(windows)]
    let (prog, args) = k2_core::terminal::win_cmd::resolve_command(&job.argv[0], &job.argv[1..], env.get("PATH").map(String::as_str).unwrap_or(""));
    #[cfg(not(windows))]
    let (prog, args) = (job.argv[0].clone(), job.argv[1..].to_vec());
    // Agent Isolation (review F1): the run starts through the exec helper,
    // in the agent's cgroup and under its fence, like its terminals.
    #[cfg(unix)]
    let mut placed: Option<k2_core::agent_cgroup::SessionIsolation> = None;
    #[cfg(unix)]
    let (prog, args) = match crate::agent_isolation::for_job(&live.session_id, &job.workspace_id, &root, &mut env) {
        Ok(None) => (prog, args),
        Ok(Some(iso)) => match k2_core::agent_cgroup::wrap(&iso, prog, args, &env) {
            Ok(w) => {
                env = w.env.into_iter().collect();
                placed = Some(iso);
                (w.program, w.args)
            }
            Err(e) => {
                crate::session_token::revoke_job_passport(&live.session_id);
                let _ = std::fs::remove_file(crate::agent_isolation::job_socket(&live.session_id));
                return Err((JobError::new("isolation_refused", 409, format!("agent isolation: {e}")), Some(mat)));
            }
        },
        Err(e) => {
            crate::session_token::revoke_job_passport(&live.session_id);
            let _ = std::fs::remove_file(crate::agent_isolation::job_socket(&live.session_id));
            return Err((JobError::new("isolation_refused", 409, format!("agent isolation: {e}")), Some(mat)));
        }
    };
    let mut cmd = k2_core::bg_proc::command(&prog);
    cmd.args(&args)
        .current_dir(&cwd)
        .env_clear()
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    let spawned = spawn_own_session(&mut cmd).map(|c| {
        let pgid = c.id() as i32;
        (c, Group { pgid })
    }).map_err(|e| e.to_string());
    #[cfg(windows)]
    let spawned = crate::publish_runtime::win_job::spawn_in_job(&mut cmd).map(|(c, job)| (c, Group { job }));
    let (mut child, group) = match spawned {
        Ok(c) => c,
        Err(e) => {
            crate::session_token::revoke_job_passport(&live.session_id);
            return Err((JobError::new("spawn_failed", 409, format!("couldn't start {}: {e}", job.argv[0])), Some(mat)));
        }
    };
    // M1b: the root helper moves the waiting exec helper into the agent's
    // root-owned cgroup, or the run stops here (killed before it ran).
    #[cfg(unix)]
    if let Some(iso) = placed.as_ref() {
        if let Err(e) = k2_core::agent_cgroup::place_spawned(iso, child.id(), None) {
            let _ = child.wait();
            crate::session_token::revoke_job_passport(&live.session_id);
            let _ = std::fs::remove_file(crate::agent_isolation::job_socket(&live.session_id));
            return Err((JobError::new("isolation_refused", 409, e.to_string()), Some(mat)));
        }
    }
    let redactor = crate::vault::redactor();
    let mut readers = vec![];
    // A check's stdout (never its stderr) is also its finding.
    let tee = check.map(|c| c.tee.clone());
    for (pipe, tee) in [
        (child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), tee),
        (child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>), None),
    ] {
        let Some(pipe) = pipe else { continue };
        let sink = sink.clone();
        let redactor = redactor.clone();
        readers.push(std::thread::spawn(move || pump(pipe, &redactor, &sink, tee.as_deref())));
    }
    Ok(Started { child, group, sink, readers, materialized: mat })
}

/// Start a job run in a session of its own (`setsid`: it leads its session
/// and its process group, so the group is still `pgid == pid`). Agent
/// Isolation M1b review B1: a run in the daemon's session would look like
/// the daemon to the root helper's caller check (a `sudo` under the
/// daemon, in its session), so a job's argv could ask for daemon-class
/// helper verbs (`agents place`, credentials, drop-ins).
#[cfg(unix)]
pub(crate) fn spawn_own_session(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    // `bg_proc::command` already asks for it; said again here so a run
    // never depends on how its Command was made.
    k2_core::bg_proc::in_own_session(cmd);
    cmd.spawn()
}

/// The capped log. Bytes past the cap are counted, not kept.
struct Sink {
    file: std::fs::File,
    written: u64,
    total: u64,
    capped: bool,
}

impl Sink {
    fn push(&mut self, redacted: &[u8], raw_len: usize) {
        self.total += raw_len as u64;
        if self.capped || redacted.is_empty() {
            return;
        }
        let room = LOG_CAP_BYTES.saturating_sub(self.written) as usize;
        let take = redacted.len().min(room);
        if self.file.write_all(&redacted[..take]).is_ok() {
            self.written += take as u64;
        }
        if take < redacted.len() {
            self.capped = true;
        }
    }

    /// K2's own lines (not counted as job output, never capped away).
    fn note(&mut self, s: &str) {
        let _ = self.file.write_all(s.as_bytes());
    }
}

/// Copy one pipe into the log through the vault redactor (a value split
/// across reads is still caught: `StreamRedactor` holds back a tail).
fn pump(
    mut pipe: Box<dyn Read + Send>,
    redactor: &k2_vault::redact::Redactor,
    sink: &Mutex<Sink>,
    tee: Option<&Mutex<crate::heartbeat_when::run::Tee>>,
) {
    let mut stream = redactor.stream();
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let out = stream.push(&buf[..n]);
                if let Some(t) = tee {
                    t.lock().push(&out);
                }
                sink.lock().push(&out, n);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let tail = stream.finish();
    if let Some(t) = tee {
        t.lock().push(&tail);
    }
    sink.lock().push(&tail, 0);
}

/// Wait for the run, enforce the timeout and the kill switch, then clean up.
fn supervise(job: Job, live: Arc<Live>, mut s: Started) {
    let deadline = Instant::now() + Duration::from_secs(job.timeout_secs);
    let mut term_at: Option<Instant> = None;
    let mut reason: Option<&'static str> = None;
    let status = loop {
        match s.child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {}
            Err(e) => {
                log_debug!("[jobs] wait {}: {e}", job.name);
                break None;
            }
        }
        let now = Instant::now();
        if term_at.is_none() {
            let why = if live.stop.load(Ordering::SeqCst) == STOP_KILL {
                Some("killed")
            } else if now >= deadline {
                Some("timeout")
            } else {
                None
            };
            if let Some(w) = why {
                reason = Some(w);
                term_at = Some(now);
                s.group.term();
            }
        } else if term_at.is_some_and(|t| now.duration_since(t) >= KILL_GRACE) {
            s.group.kill();
        }
        std::thread::sleep(POLL);
    };
    // Anything the job left behind in its group goes with it (and lets the
    // pipes close so the log readers finish).
    s.group.kill();
    for r in s.readers.drain(..) {
        let _ = r.join();
    }
    let (total, capped) = {
        let mut sink = s.sink.lock();
        if sink.capped {
            let msg = format!("\n[k2] log capped at 1 MiB; {} more bytes not kept\n", sink.total.saturating_sub(sink.written));
            sink.note(&msg);
        }
        match reason {
            Some("timeout") => sink.note(&format!("\n[k2] stopped: timeout after {}\n", store::human_secs(job.timeout_secs))),
            Some("killed") => sink.note(concat!("\n[k2] stopped: ", cli_name!(), " job kill\n")),
            _ => {}
        }
        let _ = sink.file.sync_all();
        (sink.total, sink.capped)
    };
    let _ = capped;
    let code = status.and_then(|st| st.code()).map(|c| c as i64);
    #[cfg(unix)]
    let signal = status.and_then(|st| st.signal());
    #[cfg(not(unix))]
    let signal: Option<i32> = None;
    let outcome = match (reason, code) {
        (Some(r), _) => r,
        (None, Some(0)) => "ok",
        (None, _) => {
            if let Some(sig) = signal {
                log_debug!("[jobs] {} ended by signal {sig}", job.name);
            }
            "failed"
        }
    };
    crate::vault::spawn::job_ended(&s.materialized);
    finish(&live, code, outcome, None, total);
}

/// Revoke the passport, free the slot, close the row, prune old logs.
fn finish(live: &Live, code: Option<i64>, outcome: &str, _note: Option<&str>, bytes: u64) {
    crate::session_token::revoke_job_passport(&live.session_id);
    #[cfg(unix)]
    crate::vault::passport_agent::forget_job(&live.session_id);
    // Its session socket (agent isolation) goes too; the accept loop stops.
    #[cfg(unix)]
    let _ = std::fs::remove_file(crate::agent_isolation::job_socket(&live.session_id));
    super::release(&live.job_id, &live.run_id);
    // A wake-when check: exit 1 is a check that worked (`ok`); its result
    // is acted on once the row is closed.
    let check = crate::heartbeat_when::run::finished(&live.run_id, outcome, code);
    let outcome = check.as_ref().map_or(outcome, |c| c.job_outcome.as_str());
    let db = k2_core::db::shared();
    let drop_logs = {
        let conn = db.lock();
        if let Err(e) = store::finish_run(&conn, &live.run_id, outcome, code, bytes, Utc::now()) {
            log_debug!("[jobs] finish {}: {e}", live.name);
        }
        store::prune_runs(&conn, &live.job_id).unwrap_or_default()
    };
    for p in drop_logs {
        let _ = std::fs::remove_file(p);
    }
    // The first failure of a streak on the person's Thread; working again
    // in Chatter (`chatter`).
    super::chatter::run_finished(&live.job_id, &live.run_id);
    super::events::changed(&live.workspace_id);
    if let Some(c) = check {
        crate::heartbeat_when::run::on_result(c);
    }
}

/// Does process `pid`'s environment carry `K2_JOB_RUN=<run id>`? Linux
/// reads `/proc/<pid>/environ`. macOS asks the kernel (our own user's
/// processes); when it won't say, `ps -E`, which is setuid and so fails
/// under a sandbox. `false` when K2 can't tell.
fn leader_is_run(pid: i64, run_id: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let want = format!("K2_JOB_RUN={run_id}");
        std::fs::read(format!("/proc/{pid}/environ"))
            .map(|env| env.split(|b| *b == 0).any(|kv| k2_core::agent_fence::plain_env_entry(kv) == want.as_bytes()))
            .unwrap_or(false)
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(has) = crate::vault::server_refs::process_env_has(pid, "K2_JOB_RUN", run_id.as_bytes()) {
            return has;
        }
        let want = format!("K2_JOB_RUN={run_id}");
        k2_core::bg_proc::command("/bin/ps")
            .args(["-E", "-ww", "-o", "command=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == want))
            .unwrap_or(false)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (pid, run_id);
        false
    }
}

/// Boot: stop a group a previous daemon's run left behind, only when its
/// leader is provably that run: its environment carries
/// `K2_JOB_RUN=<run id>`. Otherwise the group is left alone; its
/// passport is already revoked.
pub fn stop_leftover_group(pid: i64, run_id: &str) {
    if pid <= 1 {
        return;
    }
    if leader_is_run(pid, run_id) {
        #[cfg(unix)]
        unsafe {
            libc::killpg(pid as i32, libc::SIGKILL)
        };
        log_debug!("[jobs] boot: stopped run {run_id}'s leftover processes");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEADER_CHILD_READY: &str = "leader-child-ready";

    // Sessions (setsid/getsid) are Unix-only; spawn_own_session is too.
    #[cfg(unix)]
    #[test]
    fn a_job_run_leads_its_own_session() {
        let mut c = std::process::Command::new("sleep");
        c.arg("5");
        let mut child = spawn_own_session(&mut c).expect("spawn sleep");
        let pid = child.id() as i32;
        // SAFETY: getsid reads a session id; no preconditions.
        let (theirs, ours) = unsafe { (libc::getsid(pid), libc::getsid(0)) };
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(theirs, pid, "the run leads its own session");
        assert_ne!(theirs, ours, "the run is not in the daemon's session (review B1)");
    }

    /// Not a check: the child of the test below. Sleeps only when spawned
    /// as one. (Not `/bin/sleep`: macOS hides an Apple binary's environment.)
    #[test]
    #[ignore = "child process for a_leader_is_ours_only_with_its_run_id_in_its_environment"]
    fn leader_child_sleeps() {
        use std::io::Write;
        if std::env::var_os("LEADER_CHILD").is_some() {
            println!("{LEADER_CHILD_READY}");
            std::io::stdout().flush().expect("flush ready line");
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_leader_is_ours_only_with_its_run_id_in_its_environment() {
        use std::io::BufRead;
        let mut child = k2_core::bg_proc::command(std::env::current_exe().expect("test binary path"))
            .args(["--exact", "jobs::runner::tests::leader_child_sleeps", "--ignored", "--test-threads=1", "--nocapture", "-q"])
            .env("LEADER_CHILD", "1")
            .env("K2_JOB_RUN", "run-0123abcd")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child");
        // Wait until the child runs its own code, so its environment is set up.
        let mut out = std::io::BufReader::new(child.stdout.take().expect("child stdout is piped"));
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(out.read_line(&mut line).expect("read child stdout"), 0, "the child exited before it was ready");
            if line.trim() == LEADER_CHILD_READY {
                break;
            }
        }
        let pid = child.id() as i64;
        let ours = leader_is_run(pid, "run-0123abcd");
        let another = leader_is_run(pid, "run-0123abcdef");
        let a_prefix = leader_is_run(pid, "run-0123");
        child.kill().expect("kill child");
        child.wait().expect("reap child");
        assert!(ours, "the run id in its environment is found");
        assert!(!another, "another run's id is not");
        assert!(!a_prefix, "a prefix of the id is not a match");
        assert!(!leader_is_run(pid, "run-0123abcd"), "a process that is gone is not ours");
    }

    #[test]
    fn windows_path_uses_semicolons_cli_homes_first_and_dedupes() {
        let p = job_path_windows(
            Some(r"C:\Program Files\nodejs;C:\Users\a\.local\bin;C:\WINDOWS\system32"),
            Some(Path::new(r"C:\Users\a")),
            Some(r"C:\Users\a\AppData\Local"),
            Some(r"C:\WINDOWS"),
        );
        let parts: Vec<&str> = p.split(';').collect();
        assert_eq!(parts[0], format!(r"C:\Users\a\AppData\Local\{}\cli", k2_core::brand::PRODUCT_NAME));
        assert_eq!(parts[1], r"C:\Users\a\.local\bin");
        assert_eq!(parts[2], r"C:\Program Files\nodejs", "drive letters survive: {p}");
        assert_eq!(parts.iter().filter(|x| x.eq_ignore_ascii_case(r"C:\WINDOWS\System32")).count(), 1, "{p}");
        assert!(parts.contains(&r"C:\WINDOWS") && parts.contains(&r"C:\WINDOWS\System32\Wbem"), "{p}");
    }

    // Unix's `:`-separated PATH (Windows: the test above).
    #[cfg(not(windows))]
    #[test]
    fn path_puts_the_cli_homes_first_and_dedupes() {
        let p = job_path(Some("/usr/bin:/custom/bin:/usr/local/bin"), Some(Path::new("/home/k2")));
        let parts: Vec<&str> = p.split(':').collect();
        assert_eq!(parts[0], "/usr/local/bin");
        assert_eq!(parts[1], "/home/k2/.local/bin");
        assert!(parts.contains(&"/custom/bin"));
        assert_eq!(parts.iter().filter(|x| **x == "/usr/local/bin").count(), 1);
        assert!(parts.contains(&"/bin") && parts.contains(&"/usr/sbin"));
        // Cron's PATH alone still gets the CLI's home.
        assert!(job_path(Some("/usr/bin:/bin"), None).starts_with("/usr/local/bin:"));
    }

    #[test]
    fn run_dir_stays_inside_the_workspace() {
        let t = k2_vault::fsutil::TestDir::new("job-cwd");
        let root = t.path().join("ws");
        std::fs::create_dir_all(root.join("scripts")).expect("mkdir");
        std::fs::create_dir_all(t.path().join("outside")).expect("mkdir");
        k2_core::test_env::symlink(t.path().join("outside"), root.join("escape")).expect("symlink");
        let canon = dunce::canonicalize(&root).expect("canon");
        assert_eq!(run_dir(&root, "").expect("root"), canon);
        assert_eq!(run_dir(&root, "scripts").expect("sub"), canon.join("scripts"));
        assert_eq!(run_dir(&root, "escape").expect_err("symlink out").code, "path_outside_workspace");
        assert_eq!(run_dir(&root, "../outside").expect_err("dotdot").code, "path_outside_workspace");
        assert_eq!(run_dir(&root, "nope").expect_err("missing").code, "cwd_missing");
        assert_eq!(run_dir(&t.path().join("gone"), "").expect_err("no ws").code, "workspace_missing");
    }

    #[test]
    fn the_sink_caps_and_counts() {
        let t = k2_vault::fsutil::TestDir::new("job-sink");
        let file = std::fs::File::create(t.path().join("x.log")).expect("file");
        let mut s = Sink { file, written: 0, total: 0, capped: false };
        let chunk = vec![b'a'; 700 * 1024];
        s.push(&chunk, chunk.len());
        s.push(&chunk, chunk.len());
        s.push(&chunk, chunk.len());
        assert!(s.capped);
        assert_eq!(s.written, LOG_CAP_BYTES);
        assert_eq!(s.total, 3 * 700 * 1024);
        assert_eq!(std::fs::metadata(t.path().join("x.log")).expect("m").len(), LOG_CAP_BYTES);
    }

    #[test]
    fn pump_redacts_a_value_split_across_reads() {
        let secret = "k2test_PUMP_9f8e7d6c5b4a3210";
        let r = k2_vault::redact::Redactor::new([("PUMP_KEY", secret.as_bytes())]);
        let t = k2_vault::fsutil::TestDir::new("job-pump");
        let path = t.path().join("p.log");
        let file = std::fs::File::create(&path).expect("file");
        let sink = Mutex::new(Sink { file, written: 0, total: 0, capped: false });
        // A reader that hands the value over in two reads.
        struct Halves(Vec<Vec<u8>>);
        impl Read for Halves {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() {
                    return Ok(0);
                }
                let c = self.0.remove(0);
                buf[..c.len()].copy_from_slice(&c);
                Ok(c.len())
            }
        }
        let line = format!("token={secret}\n");
        let (a, b) = line.as_bytes().split_at(14);
        pump(Box::new(Halves(vec![a.to_vec(), b.to_vec()])), &r, &sink, None);
        let got = std::fs::read_to_string(&path).expect("log");
        assert!(!got.contains(secret), "{got}");
        assert!(got.contains("[k2v:PUMP_KEY]"), "{got}");
        assert_eq!(sink.lock().total, line.len() as u64);
    }
}

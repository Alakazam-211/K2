//! Sandbox seam for daemon PTY spawn (Sandbox P1 — SandboxBackend seam).
//!
//! ## What this is
//!
//! The single backend-specific step of [`crate::terminal::daemon_pty::DaemonPtySession::spawn`]
//! — "build the `tty::Options`, open the PTY, capture the child PID" — is
//! extracted behind a trait so a future microVM backend (P2, libkrun on Linux)
//! can replace ONLY that step without touching the Term / EventLoop / Arc /
//! label / kill machinery that wraps it. Everything else in `spawn` is
//! backend-agnostic and stays put.
//!
//! ## Default-OFF / prod byte-identical
//!
//! [`SandboxSpec::default()`] is [`SandboxSpec::Passthrough`], and
//! [`Passthrough::spawn`] is a VERBATIM extraction of the original spawn body
//! (same `tty::Options` field set + order, same `tty::new(&opts, window_size,
//! 0)`, same `#[cfg(unix)]` PID capture). With the default spec every existing
//! path produces byte-identical behavior — the trait adds one `Box<dyn>`
//! indirection and nothing else. The real microVM backend (P2) lives behind a
//! default-OFF `K2_SANDBOX` env and is unconstructible in P1: the only variant
//! is `Passthrough`.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, Options as TtyOptions, Shell};

/// Program + arguments to exec as the session's child.
///
/// A readable stand-in for alacritty's `tty::Shell` (whose `program`/`args`
/// fields are `pub(crate)` and therefore unreadable from this crate). P2a's
/// [`build_worker_request`] must read the program/args back out to serialize
/// the microVM worker request, so the seam carries this instead of the opaque
/// `Shell`. [`Passthrough::spawn`] maps it into `tty::Shell::new` at the PTY
/// open, preserving byte-identical spawn behavior.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ShellSpec {
    /// Path / bare name of the program to run.
    pub program: String,
    /// Arguments passed to `program`.
    pub args: Vec<String>,
}

/// Per-workspace FILESYSTEM MODE (Sandbox v2, PRD §G2 #1 — the per-workspace
/// boolean the workspace owner picks). Stored in the `projects` table and read
/// via `k2_core::workspace::settings::get_workspace_fs_mode`. **NOTE:** the
/// LOCKED fs-mirror model uses a FIXED mount layout (RO workspace + RO memory,
/// RW sandbox-home + RW `/work`), so the mirror path no longer branches on this
/// mode — the type is retained for the stored per-workspace setting + a possible
/// future toggle. It is no longer carried in [`WorkspaceMountSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsMode {
    /// **overlay** (PRD default): the canonical workspace is the overlay LOWER
    /// (RO); the agent edits workspace files in place and every write is
    /// captured (copy-up) into the per-session RW UPPER. Enables the F5
    /// promote-back flywheel (diff upper vs base).
    Overlay,
    /// **ro+scratch**: the canonical workspace is mounted strictly READ-ONLY;
    /// the agent cannot edit workspace files in place — it writes into a
    /// SEPARATE persistent RW scratch (`/work`, backed by the same per-session
    /// upper dir). Simpler isolation; no copy-up semantics.
    RoScratch,
}

impl Default for FsMode {
    /// PRD §G2 #1 LOCKED default = `overlay`.
    fn default() -> Self {
        FsMode::Overlay
    }
}

impl FsMode {
    /// The `--fs-mode` argv token emitted to the worker (SLICE 3 consumes it).
    /// `+` is avoided in argv, so `ro+scratch` (the stored/PRD spelling) maps to
    /// the flag `ro-scratch`.
    pub const fn as_flag(self) -> &'static str {
        match self {
            FsMode::Overlay => "overlay",
            FsMode::RoScratch => "ro-scratch",
        }
    }

    /// Parse a STORED per-workspace setting (`projects.sandbox_fs_mode`) into a
    /// mode. Fail-SAFE to the PRD default (`Overlay`) for `NULL`/absent/unknown
    /// — a workspace never silently loses its RO-base guarantee, and a typo
    /// can't leave the mode undefined. Accepts both the DB spelling `ro+scratch`
    /// and the argv spelling `ro-scratch`.
    pub fn from_setting(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("ro+scratch") | Some("ro-scratch") => FsMode::RoScratch,
            _ => FsMode::Overlay,
        }
    }
}

/// Sandbox v2 — the WORKSPACE-SCOPED **MIRROR** mount spec (PRD
/// `prd-sandbox-fs-mirror-and-audit.md`, LOCKED). Supersedes the slice-2/3
/// overlay-merge layout (guest `/workspace` + `.k2-sandbox-home`). Threaded from
/// the daemon's policy-resolver, through
/// [`DaemonPtyConfig`](crate::terminal::daemon_pty::DaemonPtyConfig) and this
/// [`SpawnRequest`], into the worker argv.
///
/// **The rule: mirror the paths, restrict the permissions, hand it `/work/`.**
/// The cell reads the workspace + canonical memory at their REAL host paths
/// (RO), writes to a per-workspace sandbox home + a per-session `/work` (RW):
///
/// ```text
///   workspace_ro          RO   /home/k2/<ws>                         (host == in-cell path, a true mirror)
///   sandbox_home_rw       RW   /home/k2/.claude                      (host: ~/.k2/sandbox-homes/<ws>/.claude)
///   canonical_memory_ro   RO   /home/k2/.claude/projects/<slug>/memory   (host == in-cell path; optional bind)
///   work_rw               RW   /work                                 (host: ~/.k2/sandbox-overlays/<ws>/<sid>/work-scratch)
/// ```
///
/// SECURITY: every path here is HOST-RESOLVED by the daemon (the RO workspace is
/// a registered `projects.path`; the memory is `<home>/.claude/projects/<slug>/memory`;
/// the RW dirs are daemon-minted under `~/.k2/sandbox-homes/` + `~/.k2/sandbox-overlays/`)
/// — NONE is a caller path. The two RW dirs are chowned to the per-session cell
/// uid at the spawn door (P4-H6); the RO workspace + RO memory are NEVER chowned
/// (they stay owned by the workspace / the daemon, and are remounted read-only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMountSpec {
    /// RO workspace MIRROR. Host source AND in-cell target are the SAME real
    /// path (`/home/k2/<ws>`) — the mirror premise. Mounted read-only; the cell
    /// reads real files/skills but can never edit the canonical workspace.
    pub workspace_ro: PathBuf,
    /// RW per-WORKSPACE sandbox home (host: `~/.k2/sandbox-homes/<ws>/.claude`),
    /// mounted at `<home>/.claude` in the cell. Accumulates the workspace's
    /// sandbox session transcripts + memory so they list together under the real
    /// slug. Chowned to the cell uid at the spawn door.
    pub sandbox_home_rw: PathBuf,
    /// RO canonical-memory bind (host == in-cell target == the real path
    /// `<home>/.claude/projects/<slug>/memory`). `None` when the source is absent
    /// (a workspace with no canonical memory yet) → the bind is skipped, not an
    /// error. Read-only so a cell reads the curated memory but can't corrupt it.
    pub canonical_memory_ro: Option<PathBuf>,
    /// RW per-SESSION persistent scratch (host:
    /// `~/.k2/sandbox-overlays/<ws>/<sid>/work-scratch`), mounted at `/work`.
    /// Keyed by `(workspace, session)`, restored on resume (NOT deleted on
    /// ChildExit). Chowned to the cell uid at the spawn door.
    pub work_rw: PathBuf,
    /// The in-cell HOME — the daemon's real home dir (e.g. `/home/k2`). `HOME` is
    /// set to this; `<home>/.claude` is the sandbox-home mount point. Carried so
    /// the worker/guest-init place the sandbox home at the mirrored real path.
    pub home: PathBuf,
    /// The claude project slug = the in-cell cwd (`workspace_ro`) with every
    /// `/`→`-` (e.g. `-home-k2-ai`). Keys the canonical-memory dir + the
    /// session's `.jsonl` path so `--resume`/audit resolve the real path.
    pub slug: String,
}

/// Everything a backend needs to open a child process attached to a PTY. The
/// fields are the env-enriched / login-shell-resolved values computed by
/// `DaemonPtySession::spawn` BEFORE this seam — the trait owns only the PTY
/// open itself, never the enrichment.
pub struct SpawnRequest {
    /// The program + args to run. `None` ⇒ the user's login shell (alacritty
    /// default), same as opening a terminal with no command override.
    pub shell: Option<ShellSpec>,
    /// Working directory for the child. `None` ⇒ inherit.
    pub cwd: Option<PathBuf>,
    /// The fully-enriched child environment (PATH augmentation + TERM /
    /// COLORTERM / TERM_PROGRAM already applied upstream).
    pub env: HashMap<String, String>,
    /// `env` is the child's whole environment (the exec helper's, for an
    /// isolated start): a k2-ptyd start adds nothing to it. An in-process
    /// start ([`Passthrough`]) still inherits the daemon's own variables,
    /// never the session's.
    pub env_is_whole: bool,
    /// Initial PTY window size. `Copy`.
    pub window_size: WindowSize,
    /// Drain pending child output before teardown on child exit.
    pub drain_on_exit: bool,
    /// Per-cell hook UDS path (#58), derived from `K2_HOOK_SOCK` in the env.
    /// **Plumbed in P1, consumed in P2** (the microVM backend forwards the
    /// hook channel into the guest). Unused by [`Passthrough`].
    pub cell_socket: Option<PathBuf>,
    /// The agent's own workspace root (the spawn cwd). **Plumbed in P1,
    /// consumed in P2** (the microVM backend mounts it into the guest).
    /// Unused by [`Passthrough`].
    pub workspace_root: Option<PathBuf>,
    /// Host paths exposed read-only inside the guest (toolchains, agent CLIs).
    /// **Plumbed in P2a, consumed in P2b** (the microVM backend bind-mounts
    /// each as a ro mount). Empty for [`Passthrough`].
    pub tool_roots: Vec<PathBuf>,
    /// Per-cell unique id for the microVM worker (M3). Carried in the request
    /// by [`build_worker_request`] and used by the worker for
    /// BOTH the jail NEWROOT path and the cgroup leaf so concurrent cells never
    /// collide (inside `CLONE_NEWPID` the worker's `getpid()` is always 1).
    /// `None` ⇒ [`spawn_microvm`] generates a unique one. Unused by
    /// [`Passthrough`].
    pub session_id: Option<String>,
    /// P4-H6: the daemon-allocated per-session uid the worker must drop to
    /// (required for a microVM cell). Carried in the request by
    /// [`build_worker_request`]; the worker uses it as BOTH the drop uid and
    /// gid (per-session fs isolation) while keeping the kvm supplementary group.
    /// `None` (every non-microVM spawn, and any microVM spawn the daemon didn't
    /// allocate for) ⇒ the microVM launch is refused. Unused by [`Passthrough`].
    pub cell_uid: Option<u32>,
    /// Sandbox v2 — the WORKSPACE-SCOPED **MIRROR** mount spec
    /// ([`WorkspaceMountSpec`]). `Some` only for a workspace-scoped API session
    /// (the `/v1/w/<ws>/sessions` door); `None` for EVERY other spawn (cockpit,
    /// ephemeral `/v1/sandboxes`, plain v2) ⇒ default-OFF parity. The microVM
    /// worker mounts the workspace + canonical memory RO and the sandbox home +
    /// `/work` RW at their REAL host paths. [`Passthrough`] ignores it. (Field
    /// name kept as `overlay` for plumbing stability across the config chain.)
    pub overlay: Option<WorkspaceMountSpec>,
}

/// A spawned child + its captured direct-child PID. Returned from a backend's
/// [`SandboxBackend::spawn`] and unpacked by `DaemonPtySession::spawn`, which
/// then hands the `pty` to alacritty's `EventLoop::new` exactly as before.
pub struct SpawnedChild {
    pub pty: tty::Pty,
    /// Direct child PID (captured while we still own the `Pty`, before
    /// `EventLoop::new` consumes it). `None` only when capture is unavailable
    /// (non-unix).
    pub child_pid: Option<i32>,
}

/// A spawn backend: opens a PTY for a [`SpawnRequest`] and returns the
/// [`SpawnedChild`]. The trait deliberately returns a concrete `tty::Pty` (the
/// type `EventLoop::new` already consumes) — no event-loop generalization.
pub trait SandboxBackend: Send + Sync {
    fn spawn(&self, req: SpawnRequest) -> io::Result<SpawnedChild>;
    fn name(&self) -> &'static str;
}

/// Which backend a spawn should use. `Default` = [`Passthrough`] so every
/// existing caller is byte-identical to pre-seam behavior.
///
/// `Microvm` (P2a) is present on ALL platforms so every `match` on a spec stays
/// exhaustive cross-platform — but it only resolves to a real (placeholder)
/// microVM backend on a Linux build with the `sandbox-microvm` feature. On
/// every other build it resolves [fail-closed](FailClosed), NEVER to
/// `Passthrough` (a silent isolation downgrade).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxSpec {
    /// No isolation — open the PTY directly on the host, exactly as the daemon
    /// always has.
    Passthrough,
    /// libkrun microVM jail. The real backend (the `k2-vmm-worker` invoker +
    /// host jail) is P2b, Linux-only, and not built in this slice; selecting
    /// this anywhere it can't be delivered resolves to [`FailClosed`].
    Microvm,
}

impl Default for SandboxSpec {
    fn default() -> Self {
        SandboxSpec::Passthrough
    }
}

impl SandboxSpec {
    /// Construct the backend object for this spec. One small heap alloc + dyn
    /// dispatch per spawn (negligible against an actual PTY open / fork).
    ///
    /// **Fail-closed (security-critical).** `Microvm` resolves to a real
    /// (placeholder) microVM backend ONLY on a Linux build with the
    /// `sandbox-microvm` feature. Everywhere else it resolves to [`FailClosed`]
    /// — it must NEVER fall through to [`Passthrough`], which would hand a
    /// caller that asked for a jail a raw host shell with no isolation.
    pub fn backend(&self) -> Box<dyn SandboxBackend> {
        match self {
            SandboxSpec::Passthrough => Box::new(Passthrough),
            SandboxSpec::Microvm => {
                #[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
                {
                    // P2b replaces this placeholder with the real libkrun worker
                    // invoker. Until then it Errs — but it is NEVER Passthrough,
                    // so no isolation downgrade can leak through.
                    Box::new(Microvm)
                }
                #[cfg(not(all(target_os = "linux", feature = "sandbox-microvm")))]
                {
                    Box::new(FailClosed)
                }
            }
        }
    }
}

/// The host-direct backend. Its [`spawn`](SandboxBackend::spawn) body is a
/// VERBATIM extraction of the original `daemon_pty.rs` spawn lines (build
/// `tty::Options` in the same field order, `tty::new(&opts, window_size, 0)`,
/// `#[cfg(unix)]` PID capture) so the default path is unchanged.
/// `cell_socket` / `workspace_root` are unused here (consumed by the P2
/// microVM backend).
pub struct Passthrough;

impl SandboxBackend for Passthrough {
    fn spawn(&self, req: SpawnRequest) -> io::Result<SpawnedChild> {
        // Map the readable ShellSpec back into alacritty's `tty::Shell` at the
        // PTY open — same program + args as before, so spawn is byte-identical.
        #[cfg(not(windows))]
        let shell = req.shell.map(|s| Shell::new(s.program, s.args));
        // Windows: ConPTY takes one command line, so the program and its
        // args must be quoted/escaped (a prompt with spaces is one arg).
        #[cfg(windows)]
        let (shell, escape_args) = match req.shell {
            Some(s) => {
                let (program, args, escape) = super::win_cmd::conpty_command(&s.program, &s.args);
                (Some(Shell::new(program, args)), escape)
            }
            None => (None, false),
        };
        // Windows: CreateProcess refuses a folder that isn't there ("The
        // directory name is invalid"), where Unix's chdir just fails and
        // the agent starts anyway. Same outcome as Unix: start it in the
        // daemon's folder rather than not at all.
        #[cfg(windows)]
        let working_directory = req.cwd.filter(|p| p.is_dir());
        #[cfg(not(windows))]
        let working_directory = req.cwd;
        let pty_options = TtyOptions {
            shell,
            working_directory,
            drain_on_exit: req.drain_on_exit,
            env: req.env,
            #[cfg(target_os = "windows")]
            escape_args,
        };

        // Window ID is used on macOS/Windows to associate the PTY with a
        // specific OS window for controlling-terminal semantics. The daemon has
        // no window, so we pass 0.
        let pty = tty::new(&pty_options, req.window_size, 0)?;

        // Capture the direct child PID NOW, while we still own the Pty —
        // `EventLoop::new` consumes it upstream. alacritty's `Pty` exposes
        // `child() -> &std::process::Child`; `.id()` is the PID as a u32. The
        // child is a setsid() session leader (its own process group), so
        // killpg on its pgid is daemon-safe.
        #[cfg(unix)]
        let child_pid: Option<i32> = Some(pty.child().id() as i32);
        // Windows: the ConPTY child's pid, from alacritty's exit watcher.
        #[cfg(windows)]
        let child_pid: Option<i32> = pty.child_watcher().pid().map(|p| p.get() as i32);
        #[cfg(not(any(unix, windows)))]
        let child_pid: Option<i32> = None;

        Ok(SpawnedChild { pty, child_pid })
    }

    fn name(&self) -> &'static str {
        "passthrough"
    }
}

/// libkrun microVM backend (P2b).
///
/// On a Linux build with `sandbox-microvm`, `spawn()` is the bridge from this
/// seam to the privilege-dropped `k2-vmm-worker` jail: it builds the worker's
/// launch request from the [`SpawnRequest`] ([`build_worker_request`]), hands
/// it over on a per-launch socketpair (see [`spawn_microvm`]), and opens the
/// PTY on the worker process. On every other build the struct still exists (so the spec's
/// `Microvm` arm has a non-`Passthrough` thing to resolve to) but `spawn()`
/// fails closed — it NEVER runs the workload on the host.
pub struct Microvm;

impl SandboxBackend for Microvm {
    fn spawn(&self, req: SpawnRequest) -> io::Result<SpawnedChild> {
        #[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
        {
            spawn_microvm(req)
        }
        #[cfg(not(all(target_os = "linux", feature = "sandbox-microvm")))]
        {
            // Fail-closed placeholder: this arm is only ever reached on a build
            // that selected `Microvm` but cannot deliver it. Drop `req` and Err
            // — never a host spawn.
            let _ = req;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "microvm backend not yet implemented (P2b)",
            ))
        }
    }

    fn name(&self) -> &'static str {
        "microvm"
    }
}

/// Open a PTY on the `k2-vmm-worker` jail for `req` (Linux + `sandbox-microvm`).
///
/// It does NOT itself build the jail or touch libkrun (that is all inside the
/// worker process, post privilege-drop); it only:
///
/// 1. builds the launch request ([`build_worker_request`]: mounts, cell uid,
///    session id, program, guest env);
/// 2. resolves the `k2-vmm-worker` binary path (alongside this daemon binary);
/// 3. makes one socketpair for this launch and writes the request on the
///    daemon's end. The worker's only argument is `--launch-fd <n>`: it checks
///    that this process (the daemon unit's main process) made the socket
///    before it reads the request, so nothing on its argv or in its
///    environment is trusted;
/// 4. opens the PTY on the worker via alacritty's `tty::new`, exactly like
///    [`Passthrough`], and captures the worker's direct child pid.
///
/// Every failure path Errs (fail-closed) — there is no host-exec fallback.
#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
fn spawn_microvm(req: SpawnRequest) -> io::Result<SpawnedChild> {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    // Serializes the clear-CLOEXEC(worker end) → fork window between microVM
    // launches. Other spawns in the daemon don't take it, so a fork on another
    // thread inside the window could inherit the worker end too: it could only
    // READ the request (the bytes come from the daemon's end), never write one.
    static SPAWN_FD3_LOCK: Mutex<()> = Mutex::new(());
    // Per-daemon-process monotonic suffix for generated session ids.
    static SPAWN_SEQ: AtomicU64 = AtomicU64::new(0);

    // M3: ensure a unique session id so the worker's NEWROOT + cgroup leaf can't
    // collide across concurrent cells (inside CLONE_NEWPID the worker is always
    // pid 1, so it cannot self-generate a unique one).
    let mut req = req;
    if req.session_id.is_none() {
        let seq = SPAWN_SEQ.fetch_add(1, Ordering::Relaxed);
        req.session_id = Some(format!("{}-{}", std::process::id(), seq));
    }

    // 1. The launch request.
    let caps = VmCaps::default();
    let request = build_worker_request(&req, &caps)?;
    let bytes = k2_root_proto::vmm::encode(&request)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

    // 2. Resolve the worker binary: it ships next to the daemon binary.
    let worker_path = resolve_worker_path()?;

    // 3. One socketpair per launch; std makes both ends CLOEXEC. A writer
    //    thread sends the request and EOF, then holds the daemon's end until
    //    the worker closes its own (it reads the request, then closes), at most
    //    two minutes, so the socket's maker stays this process while the
    //    worker checks it.
    let (mut daemon_end, worker_end) = UnixStream::pair()?;
    let worker_fd = worker_end.as_raw_fd();
    std::thread::spawn(move || {
        let _ = daemon_end.write_all(&bytes);
        let _ = daemon_end.shutdown(std::net::Shutdown::Write);
        let _ = daemon_end.set_read_timeout(Some(std::time::Duration::from_secs(120)));
        let mut sink = [0u8; 64];
        while matches!(daemon_end.read(&mut sink), Ok(n) if n > 0) {}
    });
    let worker_args = vec![
        k2_root_proto::vmm::LAUNCH_FD_FLAG.to_string(),
        worker_fd.to_string(),
    ];

    // 4. Fork the worker under the lock. The worker end's CLOEXEC is cleared
    //    only inside it, and the parent's copy closes before it is released.
    let pty = {
        let _guard = SPAWN_FD3_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // SAFETY: fcntl on a socket we own.
        let flags = unsafe { libc::fcntl(worker_fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(worker_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }

        // The child the daemon supervises IS the worker (which then clones the
        // jailed VMM internally). The worker clears its environment first, so
        // none is passed.
        let shell = Shell::new(worker_path, worker_args);
        let pty_options = TtyOptions {
            shell: Some(shell),
            working_directory: None, // the worker sets the guest cwd, not the host
            drain_on_exit: req.drain_on_exit,
            env: HashMap::new(),
            #[cfg(target_os = "windows")]
            escape_args: false,
        };
        let result = tty::new(&pty_options, req.window_size, 0);
        drop(worker_end);
        result
    }?;

    let child_pid: Option<i32> = Some(pty.child().id() as i32);
    Ok(SpawnedChild { pty, child_pid })
}

/// Resolve the `k2-vmm-worker` binary path: it is installed next to the running
/// daemon binary (same `target/` dir in dev, same install dir in prod). Errs if
/// the daemon's own path can't be determined or the worker is absent — never a
/// silent fallback.
#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
fn resolve_worker_path() -> io::Result<String> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "daemon exe has no parent dir")
    })?;
    let worker = dir.join(WORKER_PROGRAM);
    if !worker.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{WORKER_PROGRAM} not found next to daemon at {}", worker.display()),
        ));
    }
    Ok(worker.to_string_lossy().into_owned())
}

/// Fail-closed backend.
///
/// Resolved when [`SandboxSpec::Microvm`] is selected on a build/platform that
/// cannot deliver a real microVM. Its `spawn()` ALWAYS errors — so a caller
/// that asked for isolation never silently gets a raw host shell.
pub struct FailClosed;

impl SandboxBackend for FailClosed {
    fn spawn(&self, _req: SpawnRequest) -> io::Result<SpawnedChild> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "microvm backend unavailable on this build/platform",
        ))
    }

    fn name(&self) -> &'static str {
        "failclosed"
    }
}

/// Resource caps for the microVM. Placeholders — the real values are an owner
/// decision (P2b). Defaults: 1 vCPU, 1 GiB RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmCaps {
    pub vcpus: u32,
    pub ram_mib: u32,
}

impl Default for VmCaps {
    fn default() -> Self {
        Self {
            vcpus: 1,
            ram_mib: 1024,
        }
    }
}

/// Worker program name placed at `argv[0]` of the worker process.
pub const WORKER_PROGRAM: &str = "k2-vmm-worker";

/// Guest-side path of the per-cell hook socket (Sandbox B2). The HOST cell
/// socket lives under `/run/k2/cells/<sid>.sock` and is unreachable from inside
/// the guest; the worker bridges it in as a vsock→UDS forwarder listening at
/// THIS in-guest path, so the guest's `K2_HOOK_SOCK` must point here (never at
/// the host path). The in-guest `k2`/`claude` connect here; the forwarder
/// relays each connection over `HOOK_PORT` (vsock 1024) to the host socket.
pub const GUEST_HOOK_SOCK: &str = "/run/k2-hook.sock";

/// Rewrite the guest-bound `K2_HOOK_SOCK` to the in-guest forwarder path
/// ([`GUEST_HOOK_SOCK`]), leaving every other variable — crucially
/// `K2_HOOK_TOKEN` (the per-cell scoped bearer) — untouched.
///
/// **Why (Sandbox B2):** `DaemonPtySession::spawn` stages `K2_HOOK_SOCK` as the
/// HOST cell-socket path (so the bare-PTY hook path works). For a microVM cell
/// that host path does not exist inside the guest, so the guest copy must be
/// rewritten to the forwarder path before it is handed to the worker via the
/// launch request. Pure + total (a no-op when the key is absent) so it
/// is unit-testable on macOS without the libkrun path, and it touches ONLY the
/// guest env — the host `worker_env` is assembled separately and is unaffected.
fn rewrite_guest_hook_sock(guest_env: &mut [(String, String)]) {
    for (k, v) in guest_env.iter_mut() {
        if k == "K2_HOOK_SOCK" {
            *v = GUEST_HOOK_SOCK.to_string();
        }
    }
}

/// The worker's launch request and its mirror mounts: the format both the
/// daemon and the setuid worker use (`k2_root_proto::vmm`).
pub use k2_root_proto::vmm::{Mirror as WorkerMirror, Request as WorkerRequest};

/// Build the worker's launch request from a [`SpawnRequest`] + [`VmCaps`].
///
/// Pure, platform-independent host-side construction (NO exec, NO libkrun) so
/// it unit-tests on any OS. Everything the worker mounts and runs rides this
/// request on the launch socket: the workspace or mirror mounts, the cell
/// socket host path, the per-session cell uid, the session id, the program
/// and args, the guest env (with `K2_HOOK_SOCK` rewritten), the window size
/// and the vcpu/ram caps. Errs when the request lacks what the worker
/// requires (a cell uid, a session id, a program) or asks for tool roots,
/// which the worker never mounts.
pub fn build_worker_request(req: &SpawnRequest, caps: &VmCaps) -> io::Result<WorkerRequest> {
    let invalid = |m: &str| io::Error::new(io::ErrorKind::InvalidInput, m.to_string());
    let cell_uid = req.cell_uid.ok_or_else(|| invalid("a microVM cell needs a per-session cell uid"))?;
    let session_id = req.session_id.clone().ok_or_else(|| invalid("a microVM cell needs a session id"))?;
    let shell = req.shell.as_ref().ok_or_else(|| invalid("a microVM cell needs a program"))?;
    if !req.tool_roots.is_empty() {
        return Err(invalid("the microVM worker mounts no tool roots"));
    }

    // Guest env: forward everything the caller staged, but REWRITE
    // `K2_HOOK_SOCK` to the in-guest forwarder path (Sandbox B2) — the staged
    // value is the HOST cell-socket path, unreachable from inside the guest.
    // `K2_HOOK_TOKEN` (the per-cell scoped bearer) is left untouched. Sorted so
    // the output is deterministic for tests.
    let mut guest_env: Vec<(String, String)> = req
        .env
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    rewrite_guest_hook_sock(&mut guest_env);
    guest_env.sort();

    Ok(WorkerRequest {
        vcpus: caps.vcpus,
        ram_mib: caps.ram_mib,
        cols: req.window_size.num_cols,
        rows: req.window_size.num_lines,
        drain_on_exit: req.drain_on_exit,
        session_id,
        cell_uid,
        // Ephemeral / cockpit single-dir RW mount. A workspace-scoped session
        // carries `overlay` instead, and `daemon_pty` sets `workspace_root =
        // None` then, so the two never both appear.
        workspace_root: req.workspace_root.clone(),
        mirror: req.overlay.as_ref().map(|ov| WorkerMirror {
            workspace_ro: ov.workspace_ro.clone(),
            sandbox_home_rw: ov.sandbox_home_rw.clone(),
            work_rw: ov.work_rw.clone(),
            home: ov.home.clone(),
            canonical_memory_ro: ov.canonical_memory_ro.clone(),
        }),
        cell_socket: req.cell_socket.clone(),
        cwd: req.cwd.clone(),
        program: shell.program.clone(),
        args: shell.args.clone(),
        guest_env,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_spec_is_passthrough() {
        assert_eq!(SandboxSpec::default(), SandboxSpec::Passthrough);
    }

    #[test]
    fn passthrough_backend_name() {
        assert_eq!(SandboxSpec::Passthrough.backend().name(), "passthrough");
    }

    /// The env handed to a backend genuinely reaches the spawned child. We run
    /// a tiny `sh -c 'printf "$SENTINEL" > file'` through `Passthrough::spawn`
    /// with a sentinel env var and assert the child wrote the value — proving
    /// the env round-trips `SpawnRequest.env` → `tty::Options.env` → child.
    #[cfg(unix)]
    #[test]
    fn passthrough_spawn_request_round_trips_env() {
        let dir = std::env::temp_dir().join(format!(
            "k2-passthrough-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let out = dir.join("sentinel.out");

        let mut env = HashMap::new();
        env.insert("K2_SANDBOX_SENTINEL".to_string(), "round-trip-OK".to_string());

        let shell = ShellSpec {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                format!("printf '%s' \"$K2_SANDBOX_SENTINEL\" > {}", out.display()),
            ],
        };
        let req = SpawnRequest {
            shell: Some(shell),
            cwd: Some(dir.clone()),
            env,
            env_is_whole: false,
            window_size: WindowSize {
                num_cols: 80,
                num_lines: 24,
                cell_width: 10,
                cell_height: 20,
            },
            drain_on_exit: true,
            cell_socket: None,
            workspace_root: None,
            tool_roots: vec![],
            session_id: None,
            cell_uid: None,
            overlay: None,
        };

        let child = SandboxSpec::Passthrough
            .backend()
            .spawn(req)
            .expect("passthrough spawn must succeed");
        assert!(
            child.child_pid.is_some(),
            "unix spawn must capture the child pid"
        );

        // Hold the Pty (in `child`) so the child isn't SIGHUP'd by Pty::Drop
        // before it writes; poll for the file the child produces.
        let mut got = String::new();
        for _ in 0..250 {
            if let Ok(s) = std::fs::read_to_string(&out) {
                if !s.is_empty() {
                    got = s;
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drop(child);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            got, "round-trip-OK",
            "the child must observe the sentinel env passed through Passthrough::spawn"
        );
    }

    // ── P2a: Microvm / FailClosed / build_worker_request ──────────────

    fn win(cols: u16, rows: u16) -> WindowSize {
        WindowSize {
            num_cols: cols,
            num_lines: rows,
            cell_width: 10,
            cell_height: 20,
        }
    }

    /// A request with sentinel values in every field so the worker
    /// serialization test can prove each one is carried through.
    fn sentinel_request() -> SpawnRequest {
        let mut env = HashMap::new();
        env.insert("K2_HOOK_SOCK".to_string(), "/guest/run/hook.sock".to_string());
        env.insert("SENTINEL_FOO".to_string(), "bar".to_string());
        SpawnRequest {
            shell: Some(ShellSpec {
                program: "/sentinel/bin/shell".to_string(),
                args: vec!["--login".to_string(), "-c".to_string(), "claude".to_string()],
            }),
            cwd: Some(PathBuf::from("/sentinel/cwd")),
            env,
            env_is_whole: false,
            window_size: win(111, 222),
            drain_on_exit: true,
            cell_socket: Some(PathBuf::from("/sentinel/host/cell.sock")),
            workspace_root: Some(PathBuf::from("/sentinel/workspace")),
            tool_roots: vec![],
            session_id: Some("sentinel-sid".to_string()),
            cell_uid: Some(60042),
            overlay: None,
        }
    }

    /// The least a microVM launch needs, with `env`.
    fn minimal_request(env: HashMap<String, String>) -> SpawnRequest {
        SpawnRequest {
            shell: Some(ShellSpec { program: "bash".to_string(), args: vec![] }),
            cwd: None,
            env,
            env_is_whole: false,
            window_size: win(80, 24),
            drain_on_exit: false,
            cell_socket: None,
            workspace_root: None,
            tool_roots: vec![],
            session_id: Some("sid".to_string()),
            cell_uid: Some(60001),
            overlay: None,
        }
    }

    #[test]
    fn failclosed_spawn_errors_no_silent_passthrough() {
        // FailClosed must ERROR — proving a caller that asked for isolation
        // never silently gets a raw host shell. `.err().expect(..)` rather than
        // `expect_err` since SpawnedChild can't derive Debug (Pty isn't Debug).
        let err = FailClosed
            .spawn(sentinel_request())
            .err()
            .expect("FailClosed::spawn must return Err, never a host spawn");
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
        assert!(
            err.to_string().contains("unavailable"),
            "unexpected FailClosed error message: {err}"
        );
    }

    #[test]
    fn microvm_spec_backend_spawn_errors_on_this_build() {
        // On this (macOS, feature-off) build the Microvm spec resolves to
        // FailClosed; under linux+feature it resolves to the Microvm
        // placeholder. EITHER WAY spawn() must Err — never a real host spawn.
        let backend = SandboxSpec::Microvm.backend();
        let name = backend.name();
        assert!(
            name == "failclosed" || name == "microvm",
            "Microvm spec must resolve to failclosed or microvm placeholder, got {name}"
        );
        let err = backend
            .spawn(sentinel_request())
            .err()
            .expect("Microvm spec must not perform a real host spawn on this build");
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }

    /// On macOS with the feature off (the build this slice targets), the
    /// Microvm spec must resolve to the fail-closed backend specifically —
    /// never Passthrough (no silent isolation downgrade).
    #[cfg(not(all(target_os = "linux", feature = "sandbox-microvm")))]
    #[test]
    fn microvm_spec_is_failclosed_on_non_linux_or_feature_off() {
        assert_eq!(SandboxSpec::Microvm.backend().name(), "failclosed");
    }

    #[test]
    fn vmcaps_defaults_are_1_vcpu_1gib() {
        let caps = VmCaps::default();
        assert_eq!(caps.vcpus, 1);
        assert_eq!(caps.ram_mib, 1024);
    }

    #[test]
    fn build_worker_request_carries_every_field() {
        let req = sentinel_request();
        let caps = VmCaps {
            vcpus: 3,
            ram_mib: 4096,
        };
        let r = build_worker_request(&req, &caps).unwrap();
        assert_eq!((r.vcpus, r.ram_mib, r.cols, r.rows), (3, 4096, 111, 222));
        assert_eq!(r.session_id, "sentinel-sid");
        // P4-H6: the per-session drop uid.
        assert_eq!(r.cell_uid, 60042);
        assert!(r.drain_on_exit);
        assert_eq!(r.workspace_root, Some(PathBuf::from("/sentinel/workspace")));
        assert_eq!(r.cell_socket, Some(PathBuf::from("/sentinel/host/cell.sock")));
        assert_eq!(r.cwd, Some(PathBuf::from("/sentinel/cwd")));
        assert_eq!(r.mirror, None);
        assert_eq!(r.program, "/sentinel/bin/shell");
        assert_eq!(r.args, vec!["--login", "-c", "claude"]);

        // Guest env carries the REWRITTEN guest hook sock (Sandbox B2 — the
        // staged host path is replaced with the in-guest forwarder path) +
        // the sentinel var, sorted.
        assert!(r.guest_env.iter().any(|(k, v)| k == "K2_HOOK_SOCK" && v == GUEST_HOOK_SOCK));
        assert!(r.guest_env.iter().any(|(k, v)| k == "SENTINEL_FOO" && v == "bar"));
        let mut sorted = r.guest_env.clone();
        sorted.sort();
        assert_eq!(r.guest_env, sorted, "guest_env must be deterministically sorted");

        // What the daemon writes is what the worker reads.
        let bytes = k2_root_proto::vmm::encode(&r).unwrap();
        assert_eq!(k2_root_proto::vmm::decode(&bytes).unwrap(), r);
    }

    /// Sandbox v2: a workspace-scoped [`WorkspaceMountSpec`] becomes the
    /// request's mirror (host source paths); absent ⇒ no mirror (default-OFF
    /// parity, proven by the sentinel test's `overlay: None`).
    #[test]
    fn build_worker_request_carries_the_mirror_spec() {
        let mut req = sentinel_request();
        req.workspace_root = None;
        req.overlay = Some(WorkspaceMountSpec {
            workspace_ro: PathBuf::from("/home/k2/ai"),
            sandbox_home_rw: PathBuf::from("/home/k2/.k2/sandbox-homes/ai/.claude"),
            canonical_memory_ro: Some(PathBuf::from(
                "/home/k2/.claude/projects/-home-k2-ai/memory",
            )),
            work_rw: PathBuf::from("/home/k2/.k2/sandbox-overlays/ai/sid/work-scratch"),
            home: PathBuf::from("/home/k2"),
            slug: "-home-k2-ai".to_string(),
        });
        let m = build_worker_request(&req, &VmCaps::default()).unwrap().mirror.expect("a mirror");
        assert_eq!(m.workspace_ro, PathBuf::from("/home/k2/ai"));
        assert_eq!(m.sandbox_home_rw, PathBuf::from("/home/k2/.k2/sandbox-homes/ai/.claude"));
        assert_eq!(m.work_rw, PathBuf::from("/home/k2/.k2/sandbox-overlays/ai/sid/work-scratch"));
        assert_eq!(m.home, PathBuf::from("/home/k2"));
        assert_eq!(m.canonical_memory_ro, Some(PathBuf::from("/home/k2/.claude/projects/-home-k2-ai/memory")));

        // Absent canonical memory ⇒ none (skip-if-absent).
        req.overlay.as_mut().unwrap().canonical_memory_ro = None;
        let m2 = build_worker_request(&req, &VmCaps::default()).unwrap().mirror.expect("a mirror");
        assert_eq!(m2.canonical_memory_ro, None);
    }

    /// The worker requires a cell uid, a session id and a program, and
    /// mounts no tool roots: the daemon refuses such a launch itself.
    #[test]
    fn build_worker_request_refuses_what_the_worker_would() {
        let cases: &[(&str, fn(&mut SpawnRequest))] = &[
            ("a per-session cell uid", |r| r.cell_uid = None),
            ("a session id", |r| r.session_id = None),
            ("a program", |r| r.shell = None),
            ("no tool roots", |r| r.tool_roots = vec![PathBuf::from("/usr")]),
        ];
        for (what, f) in cases {
            let mut req = sentinel_request();
            f(&mut req);
            let e = build_worker_request(&req, &VmCaps::default()).err().expect("refused");
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
            assert!(e.to_string().contains(what), "{what}: {e}");
        }
    }

    /// [`FsMode`] default is `overlay` (PRD §G2 #1); the stored-setting parser
    /// fails safe to it and accepts both the DB (`ro+scratch`) and argv
    /// (`ro-scratch`) spellings of the read-only mode.
    #[test]
    fn fs_mode_default_and_parse() {
        assert_eq!(FsMode::default(), FsMode::Overlay);
        assert_eq!(FsMode::Overlay.as_flag(), "overlay");
        assert_eq!(FsMode::RoScratch.as_flag(), "ro-scratch");
        assert_eq!(FsMode::from_setting(None), FsMode::Overlay, "NULL → default");
        assert_eq!(FsMode::from_setting(Some("")), FsMode::Overlay, "blank → default");
        assert_eq!(FsMode::from_setting(Some("overlay")), FsMode::Overlay);
        assert_eq!(FsMode::from_setting(Some("ro+scratch")), FsMode::RoScratch);
        assert_eq!(FsMode::from_setting(Some(" ro-scratch ")), FsMode::RoScratch);
        assert_eq!(FsMode::from_setting(Some("garbage")), FsMode::Overlay, "unknown → default");
    }

    /// B3a — a staged `ANTHROPIC_API_KEY` (the per-workspace key the daemon's
    /// spawn door puts into `req.env`) is mirrored verbatim into `guest_env`,
    /// reaching the in-cell Claude Code. `build_worker_request` only rewrites
    /// `K2_HOOK_SOCK`, so the key passes through untouched. This pins that
    /// contract.
    #[test]
    fn build_worker_request_carries_anthropic_api_key() {
        let mut req = sentinel_request();
        req.env.insert(
            "ANTHROPIC_API_KEY".to_string(),
            "sk-ant-workspace-key".to_string(),
        );
        let r = build_worker_request(&req, &VmCaps::default()).unwrap();
        assert!(
            r.guest_env
                .iter()
                .any(|(k, v)| k == "ANTHROPIC_API_KEY" && v == "sk-ant-workspace-key"),
            "the staged per-workspace ANTHROPIC_API_KEY must reach the guest env verbatim",
        );
    }

    /// A microVM cell's isolated-tab marker (set by the spawner in
    /// `DaemonPtySession::spawn`, bound to the cell passport) reaches the
    /// guest env verbatim, beside the passport it names.
    #[test]
    fn build_worker_request_carries_the_codex_tab_marker() {
        let mut env = HashMap::new();
        env.insert("K2_HOOK_TOKEN".to_string(), "cell-9.secret".to_string());
        let value = crate::terminal::codex_no_daemon::tab_marker("codex", &[], &env, true);
        crate::terminal::codex_no_daemon::set_tab_marker(&mut env, value, false);
        let r = build_worker_request(&minimal_request(env), &VmCaps::default()).unwrap();
        assert_eq!(
            r.guest_env
                .iter()
                .find(|(k, _)| k == crate::terminal::codex_no_daemon::ISOLATED_ENV)
                .map(|(_, v)| v.as_str()),
            Some("cell-9"),
        );
    }

    /// Sandbox B2: the guest `K2_HOOK_SOCK` is rewritten to the in-guest
    /// forwarder path, `K2_HOOK_TOKEN` is preserved verbatim, and the source
    /// `req.env` (the host-side staged env) is left unaffected.
    #[test]
    fn build_worker_request_rewrites_guest_hook_sock_keeps_token() {
        let mut env = HashMap::new();
        // Staged with the HOST cell-socket path (what DaemonPtySession sets).
        env.insert(
            "K2_HOOK_SOCK".to_string(),
            "/home/k2/.k2/run/cells/abc.sock".to_string(),
        );
        env.insert("K2_HOOK_TOKEN".to_string(), "scoped-bearer-xyz".to_string());
        let mut req = minimal_request(env);
        req.cell_socket = Some(PathBuf::from("/home/k2/.k2/run/cells/abc.sock"));

        let r = build_worker_request(&req, &VmCaps::default()).unwrap();

        // Guest hook sock REWRITTEN to the in-guest forwarder path.
        assert_eq!(
            r.guest_env
                .iter()
                .find(|(k, _)| k == "K2_HOOK_SOCK")
                .map(|(_, v)| v.as_str()),
            Some(GUEST_HOOK_SOCK),
            "guest K2_HOOK_SOCK must be the in-guest forwarder path"
        );
        assert_eq!(GUEST_HOOK_SOCK, "/run/k2-hook.sock");

        // Token carried through UNCHANGED.
        assert_eq!(
            r.guest_env
                .iter()
                .find(|(k, _)| k == "K2_HOOK_TOKEN")
                .map(|(_, v)| v.as_str()),
            Some("scoped-bearer-xyz"),
            "the per-cell scoped bearer must be preserved verbatim"
        );
        // The host socket path rides the request, not the guest env.
        assert_eq!(r.cell_socket, Some(PathBuf::from("/home/k2/.k2/run/cells/abc.sock")));

        // Host-side source env is untouched (rewrite operates on the guest
        // copy only) — the original host cell-socket path still stands.
        assert_eq!(
            req.env.get("K2_HOOK_SOCK").map(String::as_str),
            Some("/home/k2/.k2/run/cells/abc.sock"),
            "the source req.env (host side) must be unaffected by the rewrite"
        );
    }

    /// The worker end of the launch socket loses CLOEXEC only under the
    /// launch lock, and the parent's copy closes before the lock is released.
    /// Nothing else rides an inherited fd: the guest env is in the request.
    #[test]
    fn the_launch_socket_is_inheritable_only_inside_the_lock() {
        let src = include_str!("sandbox.rs");
        let f = &src[src.find("fn spawn_microvm(").expect("spawn_microvm")..];
        let f = &f[..f.find("\n}\n").expect("the end of spawn_microvm")];
        let at = |needle: &str| f.find(needle).unwrap_or_else(|| panic!("spawn_microvm has no {needle}"));
        let lock = at("SPAWN_FD3_LOCK\n            .lock()");
        let clear = at("libc::F_SETFD, flags & !libc::FD_CLOEXEC");
        let spawn = at("tty::new(&pty_options");
        let close = at("drop(worker_end);");
        let unlock = at("    }?;");
        assert!(lock < clear && clear < spawn && spawn < close && close < unlock, "{lock} {clear} {spawn} {close} {unlock}");
        assert_eq!(f.matches("FD_CLOEXEC").count(), 1, "one clear, and only of the worker end");
        assert!(!f.contains("K2_GUEST_ENV_FD"), "the guest env rides the request");
        assert!(f.contains("env: HashMap::new()"), "the worker gets no environment from the daemon");
    }

    #[test]
    fn build_worker_request_leaves_absent_optional_fields_out() {
        let r = build_worker_request(&minimal_request(HashMap::new()), &VmCaps::default()).unwrap();
        assert_eq!(r.workspace_root, None);
        assert_eq!(r.cell_socket, None);
        assert_eq!(r.cwd, None);
        assert_eq!(r.mirror, None);
        assert!(!r.drain_on_exit);
        assert!(r.args.is_empty());
        assert_eq!((r.vcpus, r.ram_mib), (1, 1024));
    }
}

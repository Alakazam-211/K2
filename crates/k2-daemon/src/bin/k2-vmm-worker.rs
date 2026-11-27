//! `k2-vmm-worker` — the privilege-dropped libkrun VMM jail (Sandbox P2b).
//!
//! THIS IS THE SECURITY BOUNDARY. Get it wrong and a guest escape lands on the
//! host with host privileges = RCE. The whole file is written conservative >
//! clever, fail-closed on EVERY error path, and NEVER falls back to executing
//! the workload on the host (there is no `Passthrough` here).
//!
//! ## What it does (linux + `sandbox-microvm` only)
//!
//! 1. **Supervisor (parent, still root)**: clear the environment → the caller
//!    check and the daemon's request (`vmm_launch.rs`) → preflight hard-gates →
//!    create+join a cgroup v2 leaf → `clone()` a child into fresh mount + PID
//!    namespaces → forward signals → arm a cold-boot watchdog → wait → release
//!    the cgroup → propagate the child's exit status.
//! 2. **Jailed child**: builds THE HOST JAIL (§B steps 1-13, exact order) —
//!    `NO_NEW_PRIVS` → recursive-private mount → tmpfs root → overlay guest root
//!    → workspace bind → tool-root RO binds → `/dev/kvm` node bind → cell-socket
//!    bind → `pivot_root` + detach + rmdir oldroot → fresh `/proc` → drop all
//!    capabilities + `setgroups([kvm])` + `setgid`/`setuid` to a dedicated
//!    unprivileged uid → verify the drop → install a seccomp-bpf allowlist LAST
//!    → run the libkrun A-sequence (which `start_enter`s and never returns).
//!
//! The jail (steps 1-9) is the PRIMARY boundary; the cred-drop (11-12) means an
//! escape lands powerless; seccomp (13) is defense-in-depth.
//!
//! ## Build reality
//!
//! The real body is `#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]`
//! and links libkrun (`-lkrun`, see `build.rs`). On every other build this binary
//! is the stub `main` below that refuses to run. It is built + red-teamed ON the
//! Linux sandbox box (`k2-sandbox-01`); it cannot compile or run on macOS.

// ── Non-linux / feature-off stub ────────────────────────────────────────────
// On any build that is not (linux AND sandbox-microvm) this binary has no real
// body — it exists only so the `[[bin]]` target + Cargo wiring compile. It
// refuses to run rather than ever touching the host.
#[cfg(not(all(target_os = "linux", feature = "sandbox-microvm")))]
fn main() {
    eprintln!("k2-vmm-worker: linux+sandbox-microvm only");
    std::process::exit(1);
}

#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
fn main() {
    worker::main();
}

// Opens a bind source one part at a time without following a link. The daemon
// library builds the same file, and its tests run there.
#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
#[path = "../held_dir.rs"]
mod held_dir;

// The launch checks: the caller, its request, the cell uid lease, the bind
// sources. The daemon library builds the same file, and its tests run there
// (some of it is used only by those tests).
#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
#[path = "../vmm_launch.rs"]
#[allow(dead_code)]
mod vmm_launch;

// ── The real worker (linux + sandbox-microvm) ───────────────────────────────
#[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
mod worker {
    use std::ffi::CString;
    use std::os::fd::RawFd;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    use nix::mount::{mount, umount2, MntFlags, MsFlags};
    use nix::sched::{clone, CloneFlags};
    use nix::sys::signal::{self, Signal};
    use nix::sys::wait::{waitpid, WaitStatus};
    use nix::unistd::{
        chdir, chown, pivot_root, setgid, setgroups, setuid, Gid, Group, Pid, Uid,
    };

    // ── Pinned constants ────────────────────────────────────────────────────
    // The guest image folder, the guest init and the tmpfs inode cap come from
    // the root-owned worker settings (`k2_root_proto::vmm::CONFIG_PATH`, the
    // built-in defaults when it is absent), never from the caller's
    // environment. The libkrun runtime lives in a fixed folder.
    const LIBKRUN_LIBDIR: &str = k2_root_proto::vmm::LIBKRUN_LIBDIR;
    const DEV_KVM: &str = "/dev/kvm";
    const KVM_GROUP: &str = "kvm";

    // libkrun virtiofs root tag — PINNED from `/opt/libkrun/include/libkrun.h`
    // (`KRUN_FS_ROOT_TAG`). The guest kernel mounts the tag named "/dev/root"
    // as `/`. Asserted-by-construction; verify on-box if libkrun bumps it.
    const KRUN_FS_ROOT_TAG: &str = "/dev/root";

    // libkrun log enum ints — PINNED from /opt/libkrun/include/libkrun.h
    // (verified on-box 2026-06-29): target_fd is a SIGNED int and DEFAULT = -1
    // (stderr); INFO = 3; STYLE_ALWAYS = 1 (2 is NEVER).
    const KRUN_LOG_TARGET_DEFAULT: i32 = -1;
    const KRUN_LOG_LEVEL_INFO: u32 = 3;
    const KRUN_LOG_STYLE_ALWAYS: u32 = 1;

    // Hook channel vsock port (cell UDS forwarder). Channel itself is DEFERRED
    // to M1+ (needs an in-guest userland forwarder); we only wire the port.
    const HOOK_PORT: u32 = 1024;

    // RAM headroom over the guest's requested ram_mib for the VMM itself, and
    // the per-cell pids ceiling. Conservative.
    const CGROUP_RAM_HEADROOM_MIB: u64 = 128;
    const CGROUP_PIDS_MAX: u64 = 256;
    const CPU_PERIOD_US: u64 = 100_000;

    // P4-H3: the per-cell NEWROOT tmpfs also caps its inode COUNT
    // (`nr_inodes=`, from the settings' `tmpfs_inodes`), since `size=` caps
    // bytes only and a flood of empty files would otherwise exhaust the host's
    // tmpfs inode pool.

    /// Cold-boot watchdog. Real boot is ~100-200ms; if the child has not
    /// signaled "jail+config OK" within this window it is wedged → SIGKILL.
    const COLD_BOOT_WATCHDOG_SECS: u64 = 30;

    /// Status byte the child writes to the status pipe right before it hands
    /// control to libkrun's blocking `start_enter`. Reading it = jail + libkrun
    /// config succeeded. EOF instead = the child died during setup.
    const STATUS_OK: u8 = b'K';

    // ── extern "C" — libkrun FFI (§C3) ──────────────────────────────────────
    // Hand-rolled, ONLY in this worker. Signatures PINNED from libkrun.h
    // (>= 1.18 — needs the virtiofs3 read-only flag). All return i32; <0 = fail.
    // Verify each signature against the installed header on-box before trust.
    //
    // `#[link(name = "krun")]` ties the link directly to this extern block so
    // rustc positions `-lkrun` AFTER the referencing objects (past the default
    // `--as-needed`, which silently drops a build-script `-l` placed too early).
    // build.rs still supplies the search path + rpath (linux + feature only).
    #[link(name = "krun")]
    #[allow(non_snake_case, dead_code)]
    extern "C" {
        fn krun_init_log(target_fd: i32, level: u32, style: u32, options: u32) -> i32;
        fn krun_create_ctx() -> i32;
        fn krun_set_vm_config(ctx_id: u32, num_vcpus: u8, ram_mib: u32) -> i32;
        fn krun_add_virtiofs3(
            ctx_id: u32,
            c_tag: *const libc::c_char,
            c_path: *const libc::c_char,
            shm_size: u64,
            read_only: bool,
        ) -> i32;
        fn krun_add_virtiofs(
            ctx_id: u32,
            c_tag: *const libc::c_char,
            c_path: *const libc::c_char,
        ) -> i32;
        fn krun_set_workdir(ctx_id: u32, c_workdir: *const libc::c_char) -> i32;
        fn krun_set_exec(
            ctx_id: u32,
            c_exec_path: *const libc::c_char,
            c_argv: *const *const libc::c_char,
            c_envp: *const *const libc::c_char,
        ) -> i32;
        fn krun_add_virtio_console_default(
            ctx_id: u32,
            in_fd: i32,
            out_fd: i32,
            err_fd: i32,
        ) -> i32;
        // Enables the guest vsock DEVICE. MUST be called before any
        // krun_add_vsock_port2 — without it libkrun's vsock_config is
        // Disabled and port2 returns -19 ENODEV. tsi_features=0 = a plain
        // vsock device with NO transparent-socket-impl hijack.
        fn krun_add_vsock(ctx_id: u32, tsi_features: u32) -> i32;
        fn krun_add_vsock_port2(
            ctx_id: u32,
            port: u32,
            c_path: *const libc::c_char,
            listen: bool,
        ) -> i32;
        // virtio-net device backed by a userspace proxy (passt). Adding ANY
        // net device auto-DISABLES TSI. `c_path`=NULL when passing a live `fd`.
        fn krun_add_net_unixstream(
            ctx_id: u32,
            c_path: *const libc::c_char,
            fd: i32,
            c_mac: *const u8,
            features: u32,
            flags: u32,
        ) -> i32;
        fn krun_start_enter(ctx_id: u32) -> i32;
    }

    // ── Config + errors ─────────────────────────────────────────────────────
    /// Sandbox v2 — the WORKSPACE-SCOPED **MIRROR** mount set (fs-mirror PRD,
    /// LOCKED). The worker-side mirror of `k2-core`'s `sandbox::WorkspaceMountSpec`;
    /// each field arrives in the launch request's `mirror` (built by
    /// `build_worker_request`). Only HOST SOURCE paths ride it; the
    /// in-cell TARGET paths are the mirrored real paths, handed to the guest-init
    /// via the guest env (`K2_WS_DIR`/`K2_HOME_DIR`/`K2_MEM_DIR`, staged by the
    /// resolver). The worker STAGES each source under NEWROOT and virtiofs-exports
    /// it (RO workspace + RO memory, RW sandbox-home + RW `/work`); the guest-init
    /// mounts each tag at its real path.
    #[derive(Debug, Clone, Default)]
    struct MirrorMounts {
        /// RO workspace mirror source (`--mirror-workspace-ro`) == the real
        /// in-cell workspace path (`/home/k2/<ws>`). Mounted read-only.
        workspace_ro: PathBuf,
        /// RW per-workspace sandbox home source (`--mirror-home-rw`,
        /// `~/.k2/sandbox-homes/<ws>/.claude`) → mounted RW at `<home>/.claude`.
        sandbox_home_rw: PathBuf,
        /// RO canonical-memory source (`--mirror-memory-ro`) == the real path
        /// `<home>/.claude/projects/<slug>/memory`. `None` when the flag is
        /// absent (a workspace with no canonical memory) → the bind is skipped.
        canonical_memory_ro: Option<PathBuf>,
        /// RW per-session `/work` scratch source (`--mirror-work-rw`,
        /// `~/.k2/sandbox-overlays/<ws>/<sid>/work-scratch`) → mounted RW at `/work`.
        work_rw: PathBuf,
        /// The in-cell HOME (`--mirror-home`, e.g. `/home/k2`). `HOME` is set to
        /// this; the sandbox home mounts at `<home>/.claude`.
        home: PathBuf,
    }

    /// The launch request as the worker uses it (see `build_worker_request` in
    /// `k2-core/.../sandbox.rs`, its producer).
    ///
    /// `cols`/`rows`/`drain_on_exit` are parsed now (the wire format is stable)
    /// but consumed only by a later console-geometry / drain milestone, hence
    /// the targeted dead-code allow.
    #[derive(Debug, Default)]
    #[allow(dead_code)]
    struct WorkerConfig {
        vcpus: u32,
        ram_mib: u32,
        cols: u16,
        rows: u16,
        /// Per-cell unique id (the request's `session_id`, from
        /// `build_worker_request`). Used for BOTH the jail NEWROOT path and
        /// the cgroup leaf so concurrent cells never collide. MUST be derived in
        /// the supervisor (real pid), NOT in the cloned child where
        /// `getpid()==1` (every cell would otherwise share `/run/k2cell-1`).
        /// Validated to `[A-Za-z0-9._-]+` so it is a safe single path component.
        session_id: String,
        drain_on_exit: bool,
        workspace_root: Option<PathBuf>,
        /// Sandbox v2 — the WORKSPACE-SCOPED **MIRROR** mount set. `Some` ONLY for
        /// a workspace-scoped API session (the request's `mirror`); MUTUALLY
        /// EXCLUSIVE with the legacy `workspace_root` (checked by the request).
        /// When present the worker mounts the workspace + canonical memory RO and
        /// the sandbox home + `/work` RW at their REAL in-cell paths, instead of
        /// the legacy single RW bind. `None` ⇒ default-OFF (ephemeral/legacy path
        /// byte-identical). The RW dirs were chowned to the cell uid AT THE SPAWN
        /// DOOR (P4-H6) — NOT here; the RO dirs stay owned by the workspace.
        mirror: Option<MirrorMounts>,
        cell_socket: Option<PathBuf>,
        cwd: Option<PathBuf>,
        /// The real guest program (exec path). Required.
        program: String,
        /// Args ONLY (NOT including the program) — libkrun sets argv[0] itself.
        program_args: Vec<String>,
        /// Guest env, from the daemon's request on the launch socket. NEVER
        /// argv / environ (would leak same-uid via /proc/<pid>/{cmdline,environ}).
        guest_env: Vec<(String, String)>,

        /// Numeric drop identity, resolved by NAME in `preflight` (as root,
        /// BEFORE any unshare/mount/pivot_root — `/etc/passwd` + libnss are
        /// reachable there). The §B-step-11 drop uses ONLY these cached numbers;
        /// it must NOT call NSS (`getpwnam`/`getgrnam`) after `pivot_root`, where
        /// the jailed root has no `/etc/passwd`/`/etc/group`/nsswitch/libnss.
        /// `0` is a sentinel "unresolved" and is rejected fail-closed at drop.
        unpriv_uid: u32,
        unpriv_gid: u32,
        /// The `kvm` group's gid — supplementary group kept at drop so 0660
        /// `/dev/kvm` stays openable.
        kvm_gid: u32,
        /// P4-H6: the daemon-allocated PER-SESSION drop uid, from the request,
        /// checked against the cell pool and leased in `launch`. `preflight`
        /// uses it as BOTH `unpriv_uid` and `unpriv_gid` (a raw id, no passwd
        /// row needed). The kvm supplementary group is resolved separately.
        cell_uid: u32,
        /// The daemon user's uid (from the passwd database, for the caller the
        /// launch check admitted). Bind source parts may be owned by root, this
        /// uid or the cell uid.
        daemon_uid: u32,
        /// From the root-owned worker settings.
        guest_base: PathBuf,
        guest_init: Option<String>,
        tmpfs_inodes: u64,
        /// The cell uid lease the supervisor holds; the jailed child closes
        /// its copy.
        lease_fd: Option<RawFd>,
        /// passt virtio-net backend (replaces libkrun TSI, which deadlocks on
        /// sustained streaming — the claude API pattern). krun-side fd of the
        /// socketpair to this cell's `passt` process, launched by the supervisor
        /// as the cell uid BEFORE clone() so its egress is caught by the same
        /// per-session `skuid` nft policy. `None` ⇒ TSI fallback.
        passt_net_fd: Option<i32>,
    }

    /// One catch-all error. We never branch on the variant — every error is
    /// fatal and fail-closed; the string is for the log only.
    type WErr = String;

    fn fail<T>(msg: impl Into<String>) -> Result<T, WErr> {
        Err(msg.into())
    }

    // ── A0 — supervisor control flow ────────────────────────────────────────
    /// Global handle to the cloned child so the async-signal-safe SIGTERM/INT
    /// handler can forward to it. 0 = no child yet.
    static CHILD_PID: AtomicI32 = AtomicI32::new(0);
    /// Set true once the child signals boot-complete; disarms the watchdog.
    static BOOTED: AtomicBool = AtomicBool::new(false);

    pub fn main() {
        crate::vmm_launch::scrub_env();

        // Deterministic umask so the structural jail dirs we create are 0755
        // (traversable by the dropped cell uid via other-x) regardless of the
        // umask we inherited from launch. Inherited across clone() into the
        // jailed child. Files keep their own bind-mounted perms.
        unsafe { libc::umask(0o022) };

        // The caller check and the daemon's request, before anything acts on
        // the host. Any refusal is one line naming why, exit 77.
        let args: Vec<String> = std::env::args().skip(1).collect();
        let (mut cfg, lease) = match launch(&args) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("k2-vmm-worker: refused: {e}");
                std::process::exit(77);
            }
        };
        cfg.lease_fd = Some(lease.raw_fd());

        // SLICE 3 §G2#3 (LOAD-BEARING ENABLER). For a workspace-scoped session,
        // force the in-guest agent's HOME + CLAUDE_CONFIG_DIR into the PERSISTENT
        // writable layer so Claude's session `.jsonl` survives cell teardown →
        // `--resume`/`--fork` (slice 4) work. No-op for the ephemeral/legacy path.
        apply_durable_session_env(&mut cfg);

        // Preflight hard gates (each fail → nonzero exit, host untouched). Takes
        // `&mut` to cache the numeric drop ids while NSS is still reachable.
        if let Err(e) = preflight(&mut cfg) {
            eprintln!("k2-vmm-worker: preflight failed: {e}");
            std::process::exit(3);
        }

        // cgroup v2: create the leaf, set limits, join the PARENT before clone
        // so the cloned child inherits membership.
        let cgroup_dir = match cgroup_create_and_join(&cfg) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("k2-vmm-worker: cgroup setup failed: {e}");
                std::process::exit(4);
            }
        };

        // Launch this cell's passt (virtio-net backend, replaces TSI) as the
        // cell uid in the host mount+net ns, BEFORE clone() so the krun-side
        // socketpair fd inherits into the jailed child. Egress still rides the
        // per-session skuid nft policy (passt connects AS the cell uid).
        match launch_cell_passt(&cfg) {
            Ok(fd) => cfg.passt_net_fd = Some(fd),
            Err(e) => {
                eprintln!("k2-vmm-worker: passt launch failed: {e}");
                let _ = std::fs::remove_dir_all(&cgroup_dir);
                std::process::exit(6);
            }
        }

        // Status pipe: child writes STATUS_OK right before start_enter; EOF = it
        // died in setup. pipe2(0): both ends inheritable across clone().
        let (status_r, status_w) = match pipe2_raw() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("k2-vmm-worker: pipe2 failed: {e}");
                let _ = std::fs::remove_dir_all(&cgroup_dir);
                std::process::exit(5);
            }
        };

        // clone() into fresh mount + PID namespaces. NOT NEWUSER (rootless
        // user-ns maps escape back to the owner on a single-user box — rejected;
        // we drop to a real dedicated uid instead). NOT NEWNET (libkrun TSI
        // needs host sockets; net jail = P4). SIGCHLD so waitpid sees it.
        let flags = CloneFlags::CLONE_NEWNS | CloneFlags::CLONE_NEWPID;
        // 1 MiB child stack (the child does mounts + a blocking start_enter).
        let mut stack = vec![0u8; 1024 * 1024];
        // Capture the session id before the config moves into the child, so the
        // supervisor can clean up the NEWROOT mountpoint dir after the child exits.
        let session_id = cfg.session_id.clone();
        let child_cfg = std::mem::take(&mut cfg);
        let child_status_w = status_w;
        let child = {
            let cb = Box::new(move || jailed_child(&child_cfg, child_status_w));
            // SAFETY: `clone` is unsafe (the child runs with a fresh, partly
            // shared address space until it execs/exits). Our child callback
            // only does mounts + cred-drop + a blocking libkrun call and never
            // returns to Rust on success, which is sound for this usage.
            match unsafe { clone(cb, &mut stack, flags, Some(libc::SIGCHLD)) } {
                Ok(pid) => pid,
                Err(e) => {
                    eprintln!("k2-vmm-worker: clone failed: {e}");
                    let _ = close_raw(status_r);
                    let _ = close_raw(status_w);
                    let _ = std::fs::remove_dir_all(&cgroup_dir);
                    std::process::exit(6);
                }
            }
        };
        CHILD_PID.store(child.as_raw(), Ordering::SeqCst);

        // Parent no longer needs the write end (else it never sees EOF).
        let _ = close_raw(status_w);

        // Forward SIGTERM/SIGINT to the child; arm the cold-boot watchdog.
        install_signal_forwarding();
        spawn_cold_boot_watchdog(child);

        // Block on the status pipe: STATUS_OK = booted; EOF = died in setup.
        let booted = read_status_byte(status_r) == Some(STATUS_OK);
        let _ = close_raw(status_r);
        BOOTED.store(true, Ordering::SeqCst); // disarm watchdog either way
        if !booted {
            eprintln!("k2-vmm-worker: child died during jail/config (no boot)");
            // Reap so it isn't a zombie; the cgroup is released below.
        }

        // Reap the child + propagate its exit status faithfully. Loop on EINTR
        // (M2): a forwarded SIGTERM/INT/HUP interrupts waitpid; that must resume
        // the wait, NOT be mistaken for a wait failure (which would exit the
        // supervisor and orphan the VMM).
        let exit_code = loop {
            match waitpid(child, None) {
                Ok(WaitStatus::Exited(_, code)) => break code,
                Ok(WaitStatus::Signaled(_, sig, _)) => break 128 + sig as i32,
                Ok(other) => {
                    eprintln!("k2-vmm-worker: unexpected wait status: {other:?}");
                    break 70;
                }
                Err(nix::errno::Errno::EINTR) => continue,
                Err(e) => {
                    eprintln!("k2-vmm-worker: waitpid failed: {e}");
                    break 71;
                }
            }
        };

        // Best-effort cgroup release (the daemon also rmdirs on ChildExit; this
        // is belt-and-braces — never fatal). Use `remove_dir` (rmdir): a cgroup
        // v2 dir is emptied by the child's exit and removed by rmdir, but
        // `remove_dir_all` FAILS on it (it can't unlink the virtual control
        // files like memory.max) and would leave the leaf behind.
        let _ = std::fs::remove_dir(&cgroup_dir);

        // Best-effort NEWROOT mountpoint cleanup. The child mkdir'd
        // /run/k2cell-<sid> in the HOST /run (before it mounted its private tmpfs
        // over it in its own ns), so an empty dir is left behind on the host once
        // the child's mount ns is gone. `remove_dir` (NOT recursive) only removes
        // it when empty — safe, and never fatal.
        let _ = std::fs::remove_dir(format!("/run/k2cell-{session_id}"));

        std::process::exit(exit_code);
    }

    // ── A1: the launch, the caller check and then the daemon's request ──────
    /// The worker takes nothing from argv but the launch socket's number, and
    /// nothing from its environment. The socket must be the daemon unit's
    /// (`vmm_launch::admit`); only then is the request read from it, checked
    /// (bounds, the cell pool, the path shapes) and the cell uid leased.
    fn launch(args: &[String]) -> Result<(WorkerConfig, crate::vmm_launch::Lease), WErr> {
        use k2_root_proto::paths::DAEMON_TOML;
        use k2_root_proto::vmm;
        let fd = crate::vmm_launch::launch_fd(args)?;
        // SAFETY: getuid has no preconditions.
        let real_uid = unsafe { libc::getuid() };
        let daemons = k2_root_proto::caller::load_daemon_toml_file(Path::new(DAEMON_TOML))
            .map_err(|e| format!("{DAEMON_TOML}: {e}"))?;
        let q = crate::vmm_launch::WorkerQuery { run: run_systemctl };
        let daemon = crate::vmm_launch::admit(fd, real_uid, &q, &daemons)?;
        let user = crate::vmm_launch::passwd_entry(&daemon.user)
            .ok_or_else(|| format!("daemon user {} is not in the passwd database", daemon.user))?;
        let req = crate::vmm_launch::read_request(fd)?;
        vmm::check_cell_uid(req.cell_uid)?;
        vmm::check_shapes(&req, &user.home, vmm::K2_HOME_DIR_NAME)?;
        let settings = crate::vmm_launch::load_settings(Path::new(vmm::CONFIG_PATH), 0)?;
        let lease = crate::vmm_launch::take_lease(Path::new(vmm::LEASE_PARENT), vmm::LEASE_DIR, req.cell_uid)?;
        Ok((WorkerConfig::from_request(req, settings, user.uid), lease))
    }

    impl WorkerConfig {
        fn from_request(req: k2_root_proto::vmm::Request, s: k2_root_proto::vmm::Settings, daemon_uid: u32) -> Self {
            WorkerConfig {
                vcpus: req.vcpus,
                ram_mib: req.ram_mib,
                cols: req.cols,
                rows: req.rows,
                session_id: req.session_id,
                drain_on_exit: req.drain_on_exit,
                workspace_root: req.workspace_root,
                mirror: req.mirror.map(|m| MirrorMounts {
                    workspace_ro: m.workspace_ro,
                    sandbox_home_rw: m.sandbox_home_rw,
                    canonical_memory_ro: m.canonical_memory_ro,
                    work_rw: m.work_rw,
                    home: m.home,
                }),
                cell_socket: req.cell_socket,
                cwd: req.cwd,
                program: req.program,
                program_args: req.args,
                guest_env: req.guest_env,
                cell_uid: req.cell_uid,
                daemon_uid,
                guest_base: s.guest_base,
                guest_init: s.guest_init,
                tmpfs_inodes: s.tmpfs_inodes,
                ..WorkerConfig::default()
            }
        }
    }

    /// Who may own a part of a bind source: root, the daemon user, the cell.
    fn source_owners(cfg: &WorkerConfig) -> [u32; 3] {
        [0, cfg.daemon_uid, cfg.cell_uid]
    }

    /// `systemctl` for the caller check: an absolute path, the environment
    /// cleared, `LC_ALL=C`, cwd `/`, run as root, at most 10 seconds.
    fn run_systemctl(prog: &str, args: &[String]) -> Option<(i32, Vec<u8>)> {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        // bg_proc: allow (the setuid worker asks systemd for the daemon unit's main pid; it is not the daemon)
        let mut c = Command::new(prog);
        c.args(args)
            .current_dir("/")
            .env_clear()
            .env("PATH", k2_root_proto::vmm::WORKER_PATH)
            .env("LC_ALL", "C")
            .uid(0)
            .gid(0)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let child = c.spawn().ok()?;
        let pid = child.id() as libc::pid_t;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        match rx.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(Ok(out)) => {
                let mut stdout = out.stdout;
                stdout.truncate(4096);
                Some((out.status.code()?, stdout))
            }
            Ok(Err(_)) => None,
            Err(_) => {
                // SAFETY: signals the child we started; it is reaped by the waiter.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                None
            }
        }
    }

    /// MIRROR model (fs-mirror PRD, LOCKED) — enforce the in-guest agent's `HOME`
    /// = the REAL in-cell home (`/home/k2`) and DROP any `CLAUDE_CONFIG_DIR`. With
    /// `HOME=/home/k2` and the per-workspace sandbox home mounted at
    /// `/home/k2/.claude`, `claude` resolves its config + session store natively
    /// at the real path — so `--resume`/audit find `.claude/projects/<slug>/<id>.jsonl`
    /// at the mirrored real location. This SUPERSEDES the slice-3
    /// `.k2-sandbox-home` scheme (the store no longer lives inside the workspace).
    ///
    /// Applied ONLY for a mirror session (`mirror` present); a no-op otherwise so
    /// the ephemeral/legacy env is byte-identical. Overrides (upserts) any
    /// inherited `HOME` — the mirrored home is authoritative — and REMOVES any
    /// inherited `CLAUDE_CONFIG_DIR` so claude uses `$HOME/.claude`.
    fn apply_durable_session_env(cfg: &mut WorkerConfig) {
        let Some(mirror) = cfg.mirror.as_ref() else {
            return;
        };
        let home = mirror.home.to_string_lossy().into_owned();
        upsert_env(&mut cfg.guest_env, "HOME", home);
        cfg.guest_env.retain(|(k, _)| k != "CLAUDE_CONFIG_DIR");
    }

    /// Replace the value for `key` in the (NUL-parsed) guest env, or append it if
    /// absent. Keeps the pair list a simple `Vec` (matching the request).
    fn upsert_env(env: &mut Vec<(String, String)>, key: &str, val: String) {
        if let Some(slot) = env.iter_mut().find(|(k, _)| k == key) {
            slot.1 = val;
        } else {
            env.push((key.to_string(), val));
        }
    }

    // ── A2 — preflight hard gates ───────────────────────────────────────────
    // Takes `&mut` so it can CACHE the numeric drop ids it resolves by name
    // here (as root, pre-pivot). The jail's §B-step-11 drop reads ONLY those
    // cached numbers — never NSS — because after `pivot_root` the jailed root
    // has no passwd/group/nsswitch/libnss and a name lookup would ENOENT.
    fn preflight(cfg: &mut WorkerConfig) -> Result<(), WErr> {
        // /dev/kvm openable RW. CLOSE immediately — a dirfd/devfd kept open
        // across pivot_root would be a re-traversal handle to the host (§F).
        {
            let kvm = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(DEV_KVM)
                .map_err(|e| format!("/dev/kvm not openable RW: {e}"))?;
            drop(kvm);
        }

        // libkrunfw.so resolvable in the libkrun libdir.
        let krunfw_present = std::fs::read_dir(LIBKRUN_LIBDIR)
            .map_err(|e| format!("libkrun libdir {LIBKRUN_LIBDIR}: {e}"))?
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("libkrunfw.so")
            });
        if !krunfw_present {
            return fail(format!("libkrunfw.so not found in {LIBKRUN_LIBDIR}"));
        }

        // The guest image (the RO overlay lowerdir): every part root-owned and
        // not group/other-writable, opened without following a link.
        drop(
            crate::vmm_launch::open_owned_folder(&cfg.guest_base, 0)
                .map_err(|e| format!("guest base image: {e}"))?,
        );

        // The `kvm` group — its gid is the supplementary group kept at drop so
        // 0660 `/dev/kvm` stays openable. Resolved by NAME here (root, pre-pivot)
        // and cached numerically; the post-pivot drop NEVER calls NSS. This is
        // independent of WHICH uid we drop to — /dev/kvm access rides the kvm
        // SUPPLEMENTARY group, not the uid — so it is resolved the same way for
        // both the per-session-uid (H6) and the legacy `k2cell` path.
        let kvm = Group::from_name(KVM_GROUP)
            .map_err(|e| format!("lookup group {KVM_GROUP}: {e}"))?
            .ok_or_else(|| format!("group {KVM_GROUP} does not exist"))?;
        if kvm.gid.as_raw() == 0 {
            return fail(format!("{KVM_GROUP} resolves to gid 0 — refusing to run"));
        }
        cfg.kvm_gid = kvm.gid.as_raw();

        // P4-H6: the DROP IDENTITY is the daemon-allocated per-session uid
        // (checked against the cell pool and leased in `launch`), as both uid
        // and gid. No passwd row is needed: chown/setgid/setuid to a raw id
        // work as root, and `verify_drop`'s setuid(0) → EPERM holds for any
        // non-zero uid. Each cell gets its own host identity.
        if cfg.cell_uid == 0 {
            return fail("cell uid unresolved; refusing to run");
        }
        cfg.unpriv_uid = cfg.cell_uid;
        cfg.unpriv_gid = cfg.cell_uid;

        // libkrun >= 1.18: there is no runtime version symbol; the link itself
        // pins it (build.rs links the installed lib, and add_virtiofs3's
        // read_only flag only exists >= 1.18).
        // TODO(on-box): assert `pkg-config --modversion libkrun >= 1.18` in
        // build.rs / bootstrap; record in /opt/k2-sandbox-versions.txt.

        // Every bind source, opened from `/` without following a link, each part
        // owned by root, the daemon user or the cell uid: a refusal here is
        // cleaner than mid-jail. The jailed child opens each again to bind it.
        let owners = source_owners(cfg);
        let open = |label: &str, p: &Path| -> Result<(), WErr> {
            drop(crate::vmm_launch::open_source(p, &owners).map_err(|e| format!("{label}: {e}"))?);
            Ok(())
        };
        if let Some(ws) = &cfg.workspace_root {
            open("workspace-root", ws)?;
        }
        if let Some(m) = &cfg.mirror {
            open("mirror-workspace-ro", &m.workspace_ro)?;
            open("mirror-home-rw", &m.sandbox_home_rw)?;
            open("mirror-work-rw", &m.work_rw)?;
            if let Some(mem) = &m.canonical_memory_ro {
                open("mirror-memory-ro", mem)?;
            }
        }
        if let Some(cs) = &cfg.cell_socket {
            drop(crate::vmm_launch::open_socket(cs, &owners).map_err(|e| format!("cell-socket: {e}"))?);
        }
        Ok(())
    }

    // ── A3 — cgroup v2 (direct cgroupfs writes, no crate) ───────────────────
    /// Create `/sys/fs/cgroup/k2cells/<leaf>/`, set the limits, and join the
    /// PARENT (so the cloned child inherits). Returns the leaf path; the daemon
    /// also rmdirs it on ChildExit (best-effort here on supervisor exit).
    ///
    /// Leaf = `<session-id>` (unique per cell, NO prefix). MUST match the
    /// daemon's authoritative B3b cleanup path `/sys/fs/cgroup/k2cells/<sid>`
    /// (v2_spawn.rs) exactly — the daemon assigns the session id, the worker
    /// names the cgroup with it bare, and the daemon's `cgroup.kill` +
    /// `remove_dir_all` target the same `<sid>` leaf on ChildExit (bug #3).
    fn cgroup_create_and_join(cfg: &WorkerConfig) -> Result<PathBuf, WErr> {
        let leaf = cfg.session_id.clone();
        let parent = Path::new("/sys/fs/cgroup/k2cells");
        let dir = parent.join(&leaf);

        // Ensure the parent exists + delegates the controllers we set on the
        // leaf. Best-effort on subtree_control (it fails harmlessly if already
        // enabled); the leaf-limit writes below are the fail-closed gate.
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create cgroup parent: {e}"))?;
        let _ = std::fs::write(
            parent.join("cgroup.subtree_control"),
            b"+memory +pids +cpu",
        );
        std::fs::create_dir_all(&dir).map_err(|e| format!("create cgroup leaf: {e}"))?;

        // memory.max = requested + headroom (in bytes); no swap; pids ceiling.
        let mem_bytes = (cfg.ram_mib as u64 + CGROUP_RAM_HEADROOM_MIB) * 1024 * 1024;
        write_cgroup(&dir, "memory.max", &mem_bytes.to_string())?;
        write_cgroup(&dir, "memory.swap.max", "0")?;
        write_cgroup(&dir, "pids.max", &CGROUP_PIDS_MAX.to_string())?;
        // cpu.max = "<quota> <period>"; quota = vcpus * period.
        let quota = cfg.vcpus as u64 * CPU_PERIOD_US;
        write_cgroup(&dir, "cpu.max", &format!("{quota} {CPU_PERIOD_US}"))?;

        // Join the PARENT (this supervisor) BEFORE clone — child inherits.
        write_cgroup(&dir, "cgroup.procs", &std::process::id().to_string())?;
        Ok(dir)
    }

    fn write_cgroup(dir: &Path, file: &str, val: &str) -> Result<(), WErr> {
        std::fs::write(dir.join(file), val)
            .map_err(|e| format!("write cgroup {file}={val}: {e}"))
    }

    /// Launch this cell's `passt` (userspace virtio-net proxy) and return the
    /// krun-side fd of the socketpair. passt runs as the CELL UID in the host
    /// mount+net ns (real network) so its outbound connections carry
    /// `skuid == cell uid` and the existing per-session nft egress policy still
    /// applies unchanged. `--one-off` makes passt exit when libkrun disconnects
    /// (i.e. at cell teardown). Replaces libkrun's TSI, which deadlocks on
    /// sustained streaming (the claude API pattern).
    fn launch_cell_passt(cfg: &WorkerConfig) -> Result<i32, WErr> {
        let mut fds = [0i32; 2];
        // socketpair with flags=0 → neither end is CLOEXEC, so fd_krun survives
        // clone() into the child and fd_passt survives passt's execv().
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) } != 0 {
            return Err(format!("passt socketpair: {}", std::io::Error::last_os_error()));
        }
        let (fd_krun, fd_passt) = (fds[0], fds[1]);
        match unsafe { libc::fork() } {
            -1 => {
                unsafe {
                    libc::close(fd_krun);
                    libc::close(fd_passt);
                }
                Err(format!("fork passt: {}", std::io::Error::last_os_error()))
            }
            0 => {
                // passt child: drop to the cell uid, then exec passt on fd_passt.
                unsafe {
                    libc::close(fd_krun);
                    libc::setgid(cfg.unpriv_gid);
                    libc::setuid(cfg.unpriv_uid);
                    let prog = std::ffi::CString::new("/usr/bin/passt").unwrap();
                    let a0 = std::ffi::CString::new("passt").unwrap();
                    let a1 = std::ffi::CString::new("--one-off").unwrap();
                    let a2 = std::ffi::CString::new("-f").unwrap();
                    let a3 = std::ffi::CString::new("-q").unwrap();
                    let a4 = std::ffi::CString::new("--fd").unwrap();
                    let a5 = std::ffi::CString::new(fd_passt.to_string()).unwrap();
                    let argv: [*const libc::c_char; 7] = [
                        a0.as_ptr(),
                        a1.as_ptr(),
                        a2.as_ptr(),
                        a3.as_ptr(),
                        a4.as_ptr(),
                        a5.as_ptr(),
                        std::ptr::null(),
                    ];
                    libc::execv(prog.as_ptr(), argv.as_ptr());
                    libc::_exit(127);
                }
            }
            _pid => {
                unsafe {
                    libc::close(fd_passt);
                }
                Ok(fd_krun)
            }
        }
    }

    // ── A4/§B — THE HOST JAIL + libkrun handoff (runs in the cloned child) ───
    /// The cloned child entry point. Builds the jail (§B), then runs libkrun
    /// (§A5) which `start_enter`s and never returns. ANY error → write nothing
    /// to the status pipe (EOF tells the parent we died in setup) → exit
    /// nonzero. NEVER execs the workload on the host.
    ///
    /// Returns `isize` (the clone callback contract); in practice every path
    /// either `exit()`s or libkrun blocks forever.
    fn jailed_child(cfg: &WorkerConfig, status_w: RawFd) -> isize {
        // The supervisor holds the cell uid's lease; this copy closes so the
        // dropped VMM can never unlock it.
        if let Some(fd) = cfg.lease_fd {
            let _ = close_raw(fd);
        }
        if let Err(e) = host_jail(cfg) {
            eprintln!("k2-vmm-worker[child]: jail failed: {e}");
            // Do NOT write STATUS_OK; closing on exit gives the parent EOF.
            let _ = close_raw(status_w);
            std::process::exit(40);
        }
        // From here the host fs is unreachable and we are unprivileged +
        // seccomp-confined. Hand off to libkrun (never returns on success).
        run_libkrun(cfg, status_w)
    }

    /// §B — THE HOST JAIL, exact ordered sequence (security core).
    fn host_jail(cfg: &WorkerConfig) -> Result<(), WErr> {
        // 1. NO_NEW_PRIVS FIRST — required for a non-root seccomp filter and
        //    neuters any setuid bits we might traverse.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return fail("prctl(PR_SET_NO_NEW_PRIVS) failed");
        }

        // 2. Make our mount namespace recursively PRIVATE — nothing we mount
        //    below propagates back to the host ns. BEFORE all binds.
        mount(
            None::<&str>,
            "/",
            None::<&str>,
            MsFlags::MS_REC | MsFlags::MS_PRIVATE,
            None::<&str>,
        )
        .map_err(|e| format!("mount / MS_REC|MS_PRIVATE: {e}"))?;

        // 3. Fresh private tmpfs NEWROOT (nosuid,nodev,0700). Its size bounds
        //    the guest's writable disk/inode usage via the overlay upper.
        // NEWROOT keyed on the SESSION ID, NOT getpid() — inside CLONE_NEWPID
        // getpid()==1 for every cell, so a pid-keyed path would collide across
        // concurrent cells on /run/k2cell-1 (M3).
        let newroot = PathBuf::from(format!("/run/k2cell-{}", cfg.session_id));
        std::fs::create_dir_all(&newroot)
            .map_err(|e| format!("mkdir NEWROOT: {e}"))?;
        // tmpfs size = guest ram budget (a generous ceiling for scratch);
        // TODO(on-box): tune independently of ram if cells need bigger scratch.
        // P4-H3: `nr_inodes=` bounds the inode COUNT too (size= caps bytes only),
        // so a millions-of-tiny-files flood hits ENOSPC and stays contained to
        // this cell instead of exhausting the host tmpfs inode pool.
        let tmpfs_opts = format!(
            "size={}m,nr_inodes={},mode=0700",
            cfg.ram_mib,
            cfg.tmpfs_inodes
        );
        mount(
            Some("tmpfs"),
            &newroot,
            Some("tmpfs"),
            MsFlags::MS_NOSUID | MsFlags::MS_NODEV,
            Some(tmpfs_opts.as_str()),
        )
        .map_err(|e| format!("mount tmpfs NEWROOT: {e}"))?;

        // 4. Overlay guest root at NEWROOT/guest: lower = RO base image,
        //    upper+work = throwaway dirs on the per-cell tmpfs → RW root that
        //    shares the RO base but discards all writes per cell.
        let guest = newroot.join("guest");
        let upper = newroot.join(".overlay-upper");
        let work = newroot.join(".overlay-work");
        for d in [&guest, &upper, &work] {
            std::fs::create_dir_all(d)
                .map_err(|e| format!("mkdir {}: {e}", d.display()))?;
        }
        let ov = format!(
            "lowerdir={},upperdir={},workdir={}",
            cfg.guest_base.display(),
            upper.display(),
            work.display()
        );
        mount(
            Some("overlay"),
            &guest,
            Some("overlay"),
            MsFlags::MS_NOSUID | MsFlags::MS_NODEV,
            Some(ov.as_str()),
        )
        .map_err(|e| format!("mount overlay guest root: {e}"))?;

        // 5. Workspace → NEWROOT/workspace-src, RW. The source is opened one
        //    part at a time from `/` and a link at any part is refused; the
        //    bind takes the held folder (/proc/self/fd/N), so a part replaced
        //    after the walk does not change what is mounted. The fd closes at
        //    the end of this block, before pivot_root. Initial bind, then a
        //    SEPARATE remount to apply nosuid,nodev (the kernel ignores those
        //    on the first bind).
        if let Some(ws) = &cfg.workspace_root {
            let held = crate::vmm_launch::open_source(ws, &source_owners(cfg))
                .map_err(|e| format!("open workspace: {e}"))?;
            let dst = newroot.join("workspace-src");
            std::fs::create_dir_all(&dst)
                .map_err(|e| format!("mkdir workspace-src: {e}"))?;
            mount(
                Some(held.mount_source().as_str()),
                &dst,
                None::<&str>,
                MsFlags::MS_BIND | MsFlags::MS_REC,
                None::<&str>,
            )
            .map_err(|e| format!("bind workspace: {e}"))?;
            mount(
                None::<&str>,
                &dst,
                None::<&str>,
                MsFlags::MS_BIND
                    | MsFlags::MS_REMOUNT
                    | MsFlags::MS_NOSUID
                    | MsFlags::MS_NODEV,
                None::<&str>,
            )
            .map_err(|e| format!("remount workspace nosuid,nodev: {e}"))?;
        }

        // 5b. WORKSPACE-SCOPED **MIRROR** mounts (fs-mirror PRD, LOCKED). Present
        //     only when the request carries a `mirror`; MUTUALLY
        //     EXCLUSIVE with step 5's `workspace_root` (checked by the request,
        //     so this and step 5 never both run). We STAGE each host source under
        //     NEWROOT (RO workspace + RO memory, RW sandbox-home + RW `/work`),
        //     then `run_libkrun` virtiofs-exports each staging dir under a fixed
        //     TAG and the guest-init mounts each tag at its REAL in-cell path
        //     (from `K2_WS_DIR`/`K2_HOME_DIR`/`K2_MEM_DIR`). The RO mounts are
        //     genuinely read-only: bind + a SEPARATE MS_RDONLY remount (the
        //     tool-root pattern of step 6 — the initial bind IGNORES MS_RDONLY)
        //     AND virtiofs `read_only=true` in run_libkrun (belt-and-braces).
        //
        //     Each source is opened like step 5's (no link at any part, bound
        //     from the held folder); the fd closes once its bind is done, so no
        //     host dirfd is kept past pivot_root. The two RW
        //     dirs were chowned to the cell uid by the SPAWN DOOR (P4-H6); we do
        //     NOT chown them here. The RO dirs stay owned by the workspace/daemon.
        //     TAG↔PATH CONTRACT (worker staging ⇄ guest-init mount):
        //       /mirror/ws   → tag "k2ws"   → $K2_WS_DIR      (RO)
        //       /mirror/home → tag "k2home" → $K2_HOME_DIR/.claude (RW)
        //       /mirror/mem  → tag "k2mem"  → $K2_MEM_DIR     (RO, optional)
        //       /mirror/work → tag "k2work" → /work           (RW)
        if let Some(m) = &cfg.mirror {
            let owners = source_owners(cfg);
            let mirror_root = newroot.join("mirror");
            std::fs::create_dir_all(&mirror_root)
                .map_err(|e| format!("mkdir NEWROOT/mirror: {e}"))?;

            // RO workspace mirror → NEWROOT/mirror/ws.
            bind_mirror_source(&m.workspace_ro, &mirror_root.join("ws"), true, "workspace", &owners)?;
            // RW per-workspace sandbox home → NEWROOT/mirror/home.
            bind_mirror_source(&m.sandbox_home_rw, &mirror_root.join("home"), false, "sandbox-home", &owners)?;
            // RW per-session /work scratch → NEWROOT/mirror/work.
            bind_mirror_source(&m.work_rw, &mirror_root.join("work"), false, "work", &owners)?;
            // RO canonical memory → NEWROOT/mirror/mem (OPTIONAL — skip if absent).
            if let Some(mem) = &m.canonical_memory_ro {
                bind_mirror_source(mem, &mirror_root.join("mem"), true, "memory", &owners)?;
            }
        }

        // 7. /dev/kvm: mkdir NEWROOT/dev; bind ONLY the single device node
        //    (NEVER the full host /dev). Target must be a file before binding.
        let dev = newroot.join("dev");
        std::fs::create_dir_all(&dev).map_err(|e| format!("mkdir NEWROOT/dev: {e}"))?;
        let kvm_dst = dev.join("kvm");
        std::fs::File::create(&kvm_dst).map_err(|e| format!("touch dev/kvm: {e}"))?;
        mount(
            Some(DEV_KVM),
            &kvm_dst,
            None::<&str>,
            MsFlags::MS_BIND,
            None::<&str>,
        )
        .map_err(|e| format!("bind /dev/kvm node: {e}"))?;

        // 7b. libkrunfw: libkrun dlopen()s `libkrunfw.so.5` at VM-start. The
        //     WORKER's post-pivot `/` is NEWROOT (the guest image is a separate
        //     mount at NEWROOT/guest), so the firmware lib must be reachable at
        //     NEWROOT/usr/local/lib64. Bind ONLY the single resolved .so file
        //     (RO,nosuid,nodev — same posture as the /dev/kvm node bind); never
        //     the whole libdir. libkrun.so itself is already mmap'd into the
        //     process pre-jail, so only the dlopen'd libkrunfw needs a path.
        bind_libkrunfw_into_jail(&newroot)?;

        // 8. Cell socket → NEWROOT/cell.sock (M1 binds it; the channel itself is
        //    deferred — the in-guest forwarder + SO_PEERCRED adaptation land
        //    with the channel milestone, see §F).
        if let Some(sock) = &cfg.cell_socket {
            // Opened without following a link (a socket, owned by root, the
            // daemon user or the cell), and bound from the held fd.
            let held = crate::vmm_launch::open_socket(sock, &source_owners(cfg))
                .map_err(|e| format!("open cell socket: {e}"))?;
            let dst = newroot.join("cell.sock");
            std::fs::File::create(&dst).map_err(|e| format!("touch cell.sock: {e}"))?;
            mount(
                Some(held.mount_source().as_str()),
                &dst,
                None::<&str>,
                MsFlags::MS_BIND,
                None::<&str>,
            )
            .map_err(|e| format!("bind cell socket: {e}"))?;
        }

        // 9. pivot_root — THE control. Make the host fs entirely unreachable so
        //    any virtio-fs symlink-escape resolves to nothing. Detach + rmdir
        //    oldroot so there is no re-traversal path back.
        let oldroot = newroot.join("oldroot");
        std::fs::create_dir_all(&oldroot)
            .map_err(|e| format!("mkdir oldroot: {e}"))?;
        pivot_root(&newroot, &oldroot)
            .map_err(|e| format!("pivot_root: {e}"))?;
        chdir("/").map_err(|e| format!("chdir / after pivot: {e}"))?;
        umount2("/oldroot", MntFlags::MNT_DETACH)
            .map_err(|e| format!("detach oldroot: {e}"))?;
        std::fs::remove_dir("/oldroot")
            .map_err(|e| format!("rmdir oldroot: {e}"))?;

        // 10. Fresh /proc (nosuid,nodev,noexec). No /sys.
        std::fs::create_dir_all("/proc").map_err(|e| format!("mkdir /proc: {e}"))?;
        mount(
            Some("proc"),
            "/proc",
            Some("proc"),
            MsFlags::MS_NOSUID | MsFlags::MS_NODEV | MsFlags::MS_NOEXEC,
            None::<&str>,
        )
        .map_err(|e| format!("mount /proc: {e}"))?;

        // 10b. Hand the cell's OWN throwaway root to the unprivileged cell uid so
        //      the about-to-drop VMM can traverse it. The VMM runs as the dropped
        //      uid and must, from inside this root, dlopen libkrunfw (§7b) and
        //      serve the guest's virtio-fs (reads/writes of the overlay). The
        //      tmpfs root is mode 0700 + root-owned, which would leave uid<cell>
        //      unable to enter `/`. This does NOT widen the boundary: the tmpfs
        //      lives in a CLONE_NEWNS private mount ns (invisible in the host
        //      mount ns) and the guest never sees the worker's root (it sees only
        //      the virtio-fs exports). Only the cell's own dropped uid gains
        //      access to the cell's own root. Bind-mounted files/dirs (workspace,
        //      /dev/kvm, libkrunfw, tools) keep THEIR source ownership — we chown
        //      only the structural tmpfs nodes (root + overlay upper/work, the
        //      latter so guest writes land).
        let uid = Some(Uid::from_raw(cfg.unpriv_uid));
        let gid = Some(Gid::from_raw(cfg.unpriv_gid));
        chown("/", uid, gid).map_err(|e| format!("chown jail root: {e}"))?;
        for d in ["/.overlay-upper", "/.overlay-work"] {
            // Present only when the overlay root was built (always, step 4).
            if Path::new(d).is_dir() {
                chown(d, uid, gid).map_err(|e| format!("chown {d}: {e}"))?;
            }
        }

        // 11. DROP PRIVS, in order. capbset drop → setgroups([kvm]) → setgid →
        //     setuid. setgroups MUST be exactly [kvm] (NOT [] — that loses the
        //     kvm group → 0660 /dev/kvm becomes unopenable). Drop BEFORE seccomp
        //     so seccomp can forbid the setuid family entirely.
        drop_privileges(cfg)?;

        // 12. VERIFY the drop actually took (fail-closed if anything is wrong).
        verify_drop(cfg)?;

        // 12b. Die with the supervisor, which holds the cell uid's lease, so a
        //      leased uid is never live without its lease. The drop cleared any
        //      earlier parent-death signal, so it is set here.
        if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0, 0, 0) } != 0 {
            return fail("prctl(PR_SET_PDEATHSIG) failed");
        }

        // 13. seccomp-bpf LAST. Defense-in-depth; steps 1-9 are the primary
        //     boundary. See build_and_apply_seccomp for the allowlist + the
        //     LOG-first → KILL on-box derivation note.
        build_and_apply_seccomp()?;

        Ok(())
    }

    /// Sandbox v2 MIRROR (§B step 5b) — stage a host SOURCE dir under NEWROOT for
    /// virtiofs export. Opens the source without following a link at any part
    /// (a link is refused), mkdir the staging `dst`, bind-mounts the held folder
    /// (`MS_BIND|MS_REC`), then a SEPARATE remount applies `nosuid,nodev` (+ `MS_RDONLY` when `ro`) — the initial bind
    /// IGNORES these flags, exactly like the tool-root (step 6) + workspace RW
    /// (step 5) binds this MIRRORS. `label` is used only in error messages. When
    /// `ro`, `run_libkrun` ALSO exports the tag `read_only=true` (belt-and-braces)
    /// so the RO guarantee holds at both the host bind and the virtiofs layer.
    fn bind_mirror_source(src: &Path, dst: &Path, ro: bool, label: &str, owners: &[u32]) -> Result<(), WErr> {
        let held = crate::vmm_launch::open_source(src, owners)
            .map_err(|e| format!("open mirror {label}: {e}"))?;
        std::fs::create_dir_all(dst).map_err(|e| format!("mkdir mirror {label} dst: {e}"))?;
        // Initial bind (SILENTLY ignores MS_RDONLY/nosuid/nodev on the first bind).
        mount(
            Some(held.mount_source().as_str()),
            dst,
            None::<&str>,
            MsFlags::MS_BIND | MsFlags::MS_REC,
            None::<&str>,
        )
        .map_err(|e| format!("bind mirror {label}: {e}"))?;
        // SEPARATE remount that ACTUALLY applies the flags.
        let mut remount =
            MsFlags::MS_BIND | MsFlags::MS_REMOUNT | MsFlags::MS_NOSUID | MsFlags::MS_NODEV;
        if ro {
            remount |= MsFlags::MS_RDONLY;
        }
        mount(None::<&str>, dst, None::<&str>, remount, None::<&str>).map_err(|e| {
            format!(
                "remount mirror {label} ({}): {e}",
                if ro { "ro" } else { "rw" }
            )
        })?;
        Ok(())
    }

    /// §B step 7b — bind the host libkrunfw shared object into the worker jail
    /// root so libkrun's runtime `dlopen` resolves it post-pivot.
    ///
    /// The worker's post-pivot `/` is NEWROOT (NOT the guest image, which is a
    /// separate mount at NEWROOT/guest), so the firmware lib has to live at
    /// NEWROOT/usr/local/lib64. We resolve the ONE real `.so` file (following
    /// the `.so -> .so.N -> .so.N.M.P` symlink chain) and bind it RO,nosuid,nodev
    /// under each `libkrunfw.so*` name the host libdir exposes — so a dlopen by
    /// either the base name or the versioned soname (e.g. `libkrunfw.so.5`)
    /// resolves. Only that single file is exposed; never the whole libdir.
    fn bind_libkrunfw_into_jail(newroot: &Path) -> Result<(), WErr> {
        let libdir = Path::new(LIBKRUN_LIBDIR);

        // Resolve the real shared object (follow the symlink chain to the file).
        let real = dunce::canonicalize(&libdir.join("libkrunfw.so"))
            .or_else(|_| {
                // Fall back to canonicalizing any libkrunfw.so* entry.
                std::fs::read_dir(libdir)
                    .ok()
                    .and_then(|rd| {
                        rd.filter_map(|e| e.ok())
                            .map(|e| e.path())
                            .find(|p| {
                                p.file_name()
                                    .map(|n| n.to_string_lossy().starts_with("libkrunfw.so"))
                                    .unwrap_or(false)
                            })
                    })
                    .and_then(|p| dunce::canonicalize(&p).ok())
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::NotFound, "no libkrunfw.so*")
                    })
            })
            .map_err(|e| format!("resolve real libkrunfw.so: {e}"))?;

        // Mirror the libdir path inside the jail.
        let jail_libdir = newroot.join("usr/local/lib64");
        std::fs::create_dir_all(&jail_libdir)
            .map_err(|e| format!("mkdir jail libdir: {e}"))?;

        // Collect every libkrunfw.so* name the host libdir exposes (base soname
        // + versioned soname symlinks + the real file). Bind the real file under
        // each so a dlopen by any of those names succeeds post-pivot.
        let mut names: Vec<String> = Vec::new();
        for entry in std::fs::read_dir(libdir).map_err(|e| format!("read libdir: {e}"))? {
            let entry = entry.map_err(|e| format!("read libdir entry: {e}"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("libkrunfw.so") {
                names.push(name);
            }
        }
        if names.is_empty() {
            return fail("no libkrunfw.so* entries to bind into the jail");
        }

        for name in names {
            let target = jail_libdir.join(&name);
            std::fs::File::create(&target)
                .map_err(|e| format!("touch jail libkrunfw {name}: {e}"))?;
            mount(
                Some(real.as_path()),
                &target,
                None::<&str>,
                MsFlags::MS_BIND,
                None::<&str>,
            )
            .map_err(|e| format!("bind libkrunfw {name}: {e}"))?;
            // Separate remount to actually apply ro,nosuid,nodev (the initial
            // bind ignores them) — same RO posture as the tool-root binds.
            mount(
                None::<&str>,
                &target,
                None::<&str>,
                MsFlags::MS_BIND
                    | MsFlags::MS_REMOUNT
                    | MsFlags::MS_RDONLY
                    | MsFlags::MS_NOSUID
                    | MsFlags::MS_NODEV,
                None::<&str>,
            )
            .map_err(|e| format!("remount libkrunfw {name} ro: {e}"))?;
        }
        Ok(())
    }

    /// §B.11 — drop all capabilities then the uid/gid, in the safe order.
    ///
    /// Uses ONLY the numeric ids cached on `cfg` by `preflight` (resolved by
    /// name while still root + pre-pivot). It deliberately does NOT call NSS
    /// (`getpwnam`/`getgrnam`) — after `pivot_root` the jailed root has no
    /// passwd/group/nsswitch/libnss, so a name lookup here would ENOENT and the
    /// drop would fail (the exact bug this guards against).
    fn drop_privileges(cfg: &WorkerConfig) -> Result<(), WErr> {
        // Belt-and-braces: `preflight` already resolved these (and rejected
        // uid/gid 0); refuse the sentinel "unresolved" 0 so a bypassed preflight
        // can never silently make the drop a no-op.
        if cfg.unpriv_uid == 0 || cfg.unpriv_gid == 0 || cfg.kvm_gid == 0 {
            return fail("drop ids unresolved (preflight not run) — refusing to drop");
        }

        // Drop every capability from the bounding set so nothing can be
        // re-acquired across the (already NNP-blocked) exec surface.
        // CAP_LAST_CAP is kernel-version dependent; iterate generously and
        // ignore EINVAL past the real last cap.
        for cap in 0..=63 {
            let r = unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap as libc::c_ulong, 0, 0, 0) };
            // EINVAL = cap number above CAP_LAST_CAP → fine; anything else on a
            // valid cap is a hard failure (we must not run with caps retained).
            if r != 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EINVAL) {
                    return fail(format!("PR_CAPBSET_DROP({cap}): {err}"));
                }
            }
        }

        // Supplementary groups = EXACTLY [kvm] (cached numeric gid).
        setgroups(&[Gid::from_raw(cfg.kvm_gid)])
            .map_err(|e| format!("setgroups([kvm]): {e}"))?;
        // gid before uid (you can't setgid after dropping uid).
        setgid(Gid::from_raw(cfg.unpriv_gid))
            .map_err(|e| format!("setgid: {e}"))?;
        setuid(Uid::from_raw(cfg.unpriv_uid))
            .map_err(|e| format!("setuid: {e}"))?;
        Ok(())
    }

    /// §B.12 — assert the drop took: real+effective uid/gid are the unpriv id,
    /// and a re-elevation attempt fails with EPERM. Compares against the cached
    /// numeric ids (no post-pivot NSS).
    fn verify_drop(cfg: &WorkerConfig) -> Result<(), WErr> {
        let uid = cfg.unpriv_uid;
        let gid = cfg.unpriv_gid;

        let ruid = unsafe { libc::getuid() };
        let euid = unsafe { libc::geteuid() };
        let rgid = unsafe { libc::getgid() };
        if ruid != uid || euid != uid {
            return fail(format!("uid not dropped (r={ruid} e={euid} want={uid})"));
        }
        if rgid != gid {
            return fail(format!("gid not dropped (r={rgid} want={gid})"));
        }
        // setuid(0) MUST fail with EPERM now (proves we cannot re-elevate).
        if unsafe { libc::setuid(0) } == 0 {
            return fail("re-elevation to uid 0 SUCCEEDED — drop is broken");
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EPERM) {
            return fail(format!("setuid(0) failed with non-EPERM: {err}"));
        }
        Ok(())
    }

    // ── §B.13 — seccomp allowlist ───────────────────────────────────────────
    //
    // TODO(on-box): DERIVE THE EXACT SYSCALL SET via `strace -f` on a real boot
    // and SHIP `SeccompAction::Log` FIRST (record zero violations across the
    // acceptance suite) THEN flip SECCOMP_FAIL_ACTION to KillProcess. The list
    // below is a CONSERVATIVE-BUT-UNVALIDATED starting point; it WILL be missing
    // or over-granting syscalls until validated on the box. Do NOT trust it as
    // the boundary — steps 1-9 are.
    //
    /// Default action for a syscall NOT on the allowlist. Starts as `Log` so the
    /// first on-box boot records the real syscall set without killing the VMM;
    /// FLIP to `SeccompAction::KillProcess` once the allowlist is validated.
    fn seccomp_fail_action() -> seccompiler::SeccompAction {
        // TODO(on-box): change to SeccompAction::KillProcess after strace.
        seccompiler::SeccompAction::Log
    }

    fn build_and_apply_seccomp() -> Result<(), WErr> {
        use seccompiler::{SeccompAction, SeccompFilter, TargetArch};
        use std::collections::BTreeMap;

        // Allowlist: VMM runtime only. Each entry maps a syscall number to an
        // empty rule vec (= allow unconditionally). ioctl is allowed broadly
        // for now; TODO(on-box): CONSTRAIN ioctl arg1 to the KVM request set
        // (KVM_RUN, KVM_SET_*, etc.) via a SeccompCondition once enumerated.
        let allow: &[libc::c_long] = &[
            // I/O the VMM + virtio do constantly.
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_readv,
            libc::SYS_writev,
            libc::SYS_pread64,
            libc::SYS_pwrite64,
            libc::SYS_close,
            libc::SYS_dup,
            libc::SYS_dup3,
            libc::SYS_fcntl,
            // ioctl — KVM control surface (TODO constrain arg1 to KVM reqs).
            libc::SYS_ioctl,
            // Memory.
            libc::SYS_mmap,
            libc::SYS_munmap,
            libc::SYS_mprotect,
            libc::SYS_madvise,
            libc::SYS_brk,
            // Sync / scheduling.
            libc::SYS_futex,
            libc::SYS_sched_yield,
            // Event loop.
            libc::SYS_epoll_create1,
            libc::SYS_epoll_ctl,
            libc::SYS_epoll_pwait,
            libc::SYS_eventfd2,
            libc::SYS_ppoll,
            libc::SYS_poll,
            // Signals.
            libc::SYS_rt_sigaction,
            libc::SYS_rt_sigprocmask,
            libc::SYS_rt_sigreturn,
            // Time.
            libc::SYS_clock_nanosleep,
            libc::SYS_nanosleep,
            // Exit / restart.
            libc::SYS_exit,
            libc::SYS_exit_group,
            libc::SYS_restart_syscall,
            // RNG.
            libc::SYS_getrandom,
            // Thread creation for the vCPU + IO threads.
            libc::SYS_clone,
            libc::SYS_clone3,
            libc::SYS_set_robust_list,
            // TSI (libkrun's transparent socket impl — net stays host-side, M1).
            libc::SYS_socket,
            libc::SYS_connect,
            libc::SYS_sendto,
            libc::SYS_recvfrom,
            libc::SYS_accept4,
            libc::SYS_bind,
            libc::SYS_getsockname,
            libc::SYS_setsockopt,
        ];
        // EXPLICITLY NOT on the list (would be denied / logged): ptrace,
        // process_vm_*, mount, pivot_root, setns, unshare, keyctl, bpf,
        // userfaultfd, io_uring_*. Those are the escape-amplifying syscalls.

        let mut rules: BTreeMap<i64, Vec<seccompiler::SeccompRule>> = BTreeMap::new();
        for &nr in allow {
            rules.insert(nr as i64, vec![]);
        }

        let filter = SeccompFilter::new(
            rules,
            seccomp_fail_action(),  // mismatch action (Log first, then KILL)
            SeccompAction::Allow,   // matched action = allow
            TargetArch::x86_64,
        )
        .map_err(|e| format!("build seccomp filter: {e}"))?;

        let prog: seccompiler::BpfProgram = filter
            .try_into()
            .map_err(|e| format!("compile seccomp filter: {e}"))?;
        seccompiler::apply_filter(&prog)
            .map_err(|e| format!("apply seccomp filter: {e}"))?;
        Ok(())
    }

    // ── A5 — libkrun A-sequence (after jail+drop; all paths jail-relative) ───
    /// Configure + boot the microVM. `krun_start_enter` BLOCKS until the guest
    /// exits, then we propagate its code. Never returns on success.
    fn run_libkrun(cfg: &WorkerConfig, status_w: RawFd) -> isize {
        match run_libkrun_inner(cfg, status_w) {
            Ok(_) => unreachable!("krun_start_enter returned without exiting"),
            Err(e) => {
                eprintln!("k2-vmm-worker[child]: libkrun config failed: {e}");
                // No STATUS_OK written → parent sees EOF = died in setup.
                let _ = close_raw(status_w);
                std::process::exit(41);
            }
        }
    }

    fn run_libkrun_inner(cfg: &WorkerConfig, status_w: RawFd) -> Result<(), WErr> {
        // Keep every CString alive until after start_enter.
        let mut keep: Vec<CString> = Vec::new();
        let cstr = |s: &str, keep: &mut Vec<CString>| -> Result<*const libc::c_char, WErr> {
            let c = CString::new(s).map_err(|_| format!("NUL in string: {s}"))?;
            let p = c.as_ptr();
            keep.push(c);
            Ok(p)
        };

        // Logging.
        let r = unsafe {
            krun_init_log(
                KRUN_LOG_TARGET_DEFAULT,
                KRUN_LOG_LEVEL_INFO,
                KRUN_LOG_STYLE_ALWAYS,
                0,
            )
        };
        if r < 0 {
            return fail(format!("krun_init_log: {r}"));
        }

        // Context.
        let ctx = unsafe { krun_create_ctx() };
        if ctx < 0 {
            return fail(format!("krun_create_ctx: {ctx}"));
        }
        let ctx = ctx as u32;

        // VM resources. num_vcpus is u8 in libkrun; clamp defensively.
        let vcpus: u8 = cfg.vcpus.min(u8::MAX as u32) as u8;
        let r = unsafe { krun_set_vm_config(ctx, vcpus, cfg.ram_mib) };
        if r < 0 {
            return fail(format!("krun_set_vm_config: {r}"));
        }

        // RW root = the overlay at jail-relative /guest, tagged "/dev/root".
        let tag = cstr(KRUN_FS_ROOT_TAG, &mut keep)?;
        let guest = cstr("/guest", &mut keep)?;
        let r = unsafe { krun_add_virtiofs3(ctx, tag, guest, 0, false) };
        if r < 0 {
            return fail(format!("krun_add_virtiofs3 root: {r}"));
        }

        // Workspace virtiofs. Two shapes, all jail-relative:
        //  - WORKSPACE-SCOPED MIRROR (fs-mirror PRD): FOUR tags exporting the
        //    staged dirs from step 5b — RO workspace `k2ws` (`/mirror/ws`), RW
        //    sandbox-home `k2home` (`/mirror/home`), RW `/work` `k2work`
        //    (`/mirror/work`), and (when present) RO memory `k2mem` (`/mirror/mem`).
        //    `read_only` is enforced at BOTH the host bind (step 5b) AND here. The
        //    guest-init mounts each tag at its REAL in-cell path (from the guest
        //    env). TAG↔PATH CONTRACT — see the step-5b comment + the guest-init.
        //  - LEGACY ephemeral (`workspace_root`): the single RW bind at
        //    `/workspace-src` under tag "workspace", exactly as before.
        if let Some(m) = &cfg.mirror {
            // DAX SHM window per mirror mount — maps host page cache directly into
            // the guest so mmap(MAP_SHARED)/SQLite-WAL are coherent on virtiofs.
            // shm_size=0 (no DAX) is what hangs claude's fsync/session store on
            // virtiofs (claude-code GH#28890). 512 MiB is enough for config+workspace.
            const DAX_SHM: u64 = 0;
            // RO workspace mirror.
            let wtag = cstr("k2ws", &mut keep)?;
            let wsrc = cstr("/mirror/ws", &mut keep)?;
            let r = unsafe { krun_add_virtiofs3(ctx, wtag, wsrc, DAX_SHM, true) };
            if r < 0 {
                return fail(format!("krun_add_virtiofs3 k2ws(ro): {r}"));
            }
            // RW per-workspace sandbox home.
            let htag = cstr("k2home", &mut keep)?;
            let hsrc = cstr("/mirror/home", &mut keep)?;
            let r = unsafe { krun_add_virtiofs3(ctx, htag, hsrc, DAX_SHM, false) };
            if r < 0 {
                return fail(format!("krun_add_virtiofs3 k2home(rw): {r}"));
            }
            // RW per-session /work scratch.
            let ktag = cstr("k2work", &mut keep)?;
            let ksrc = cstr("/mirror/work", &mut keep)?;
            let r = unsafe { krun_add_virtiofs3(ctx, ktag, ksrc, DAX_SHM, false) };
            if r < 0 {
                return fail(format!("krun_add_virtiofs3 k2work(rw): {r}"));
            }
            // RO canonical memory (OPTIONAL — only when step 5b staged it).
            if m.canonical_memory_ro.is_some() {
                let mtag = cstr("k2mem", &mut keep)?;
                let msrc = cstr("/mirror/mem", &mut keep)?;
                let r = unsafe { krun_add_virtiofs3(ctx, mtag, msrc, DAX_SHM, true) };
                if r < 0 {
                    return fail(format!("krun_add_virtiofs3 k2mem(ro): {r}"));
                }
            }
        } else if cfg.workspace_root.is_some() {
            let wtag = cstr("workspace", &mut keep)?;
            let wsrc = cstr("/workspace-src", &mut keep)?;
            let r = unsafe { krun_add_virtiofs3(ctx, wtag, wsrc, 0, false) };
            if r < 0 {
                return fail(format!("krun_add_virtiofs3 workspace: {r}"));
            }
        }

        // Working directory inside the GUEST — the EXEC workdir libkrun chdir's to
        // BEFORE the init runs. It must already exist in the guest rootfs at exec
        // time.
        //  - MIRROR session: use `/` (always present). The mirror path
        //    (`/home/k2/<ws>`) does NOT exist yet — the guest-init CREATES + mounts
        //    it — so it can't be the exec workdir (chicken-and-egg → libkrun fails
        //    the exec → clean guest exit 0). The guest-init `cd`s into the real
        //    workspace itself after mounting, and `claude`'s slug comes from THAT
        //    cwd, not this exec workdir.
        //  - LEGACY ephemeral (`workspace_root`): `/workspace` exists in the guest image.
        //  - No workspace: `/`.
        let wd: &str = if cfg.mirror.is_some() {
            "/"
        } else if cfg.workspace_root.is_some() {
            "/workspace"
        } else {
            "/"
        };
        let wdc = cstr(wd, &mut keep)?;
        let r = unsafe { krun_set_workdir(ctx, wdc) };
        if r < 0 {
            return fail(format!("krun_set_workdir: {r}"));
        }

        // Cell socket → vsock port. The in-guest forwarder (Sandbox B1/B2)
        // dials vsock CID-host:HOOK_PORT and proxies to /run/k2-hook.sock so
        // the agent's `k2`/`claude` reach the daemon's cell_server.
        if cfg.cell_socket.is_some() {
            // Enable the vsock device FIRST (else port2 → -19 ENODEV). Pass
            // tsi_features=0 (NO TSI hijack): guest INET now rides virtio-net via
            // passt (added below), because TSI's blocking-send/single-TX-drain
            // DEADLOCKS on sustained streaming (the claude API pattern). The
            // vsock device is retained ONLY for the F2 cell-channel (port2,
            // AF_VSOCK ⇄ UDS — not INET). Egress control is still the host nft
            // allowlist (passt connects AS the cell uid → same skuid policy).
            let r = unsafe { krun_add_vsock(ctx, 0) };
            if r < 0 {
                return fail(format!("krun_add_vsock: {r}"));
            }
            let csock = cstr("/cell.sock", &mut keep)?;
            let r = unsafe { krun_add_vsock_port2(ctx, HOOK_PORT, csock, false) };
            if r < 0 {
                return fail(format!("krun_add_vsock_port2: {r}"));
            }
        }

        // virtio-net via passt (the supervisor launched it + handed us the
        // krun-side socketpair fd). Adding this net device is what DISABLES TSI.
        // NET_FLAG_DHCP_CLIENT → libkrun DHCPs eth0 from passt in-guest (no
        // guest-init net config). This is the fix for the TSI streaming deadlock.
        if let Some(net_fd) = cfg.passt_net_fd {
            // COMPAT_NET_FEATURES = CSUM|GUEST_CSUM|GUEST_TSO4|GUEST_UFO|HOST_TSO4|HOST_UFO
            const COMPAT_NET_FEATURES: u32 =
                (1 << 0) | (1 << 1) | (1 << 7) | (1 << 10) | (1 << 11) | (1 << 14);
            const NET_FLAG_DHCP_CLIENT: u32 = 1 << 1;
            let mac: [u8; 6] = [0x5a, 0x94, 0xef, 0xe4, 0x0c, 0xee];
            let r = unsafe {
                krun_add_net_unixstream(
                    ctx,
                    std::ptr::null(),
                    net_fd,
                    mac.as_ptr(),
                    COMPAT_NET_FEATURES,
                    NET_FLAG_DHCP_CLIENT,
                )
            };
            if r < 0 {
                return fail(format!("krun_add_net_unixstream: {r}"));
            }
        }

        // Console on our PTY slave (the fds alacritty handed us as 0,1,2).
        let r = unsafe { krun_add_virtio_console_default(ctx, 0, 1, 2) };
        if r < 0 {
            return fail(format!("krun_add_virtio_console_default: {r}"));
        }

        // Exec: run the in-guest init wrapper (mounts /workspace + starts the
        // cell-channel forwarder, then `exec "$@"`) with the real program+args
        // as ITS argv, so the guest comes up before the shell. With the
        // settings' `guest_init = ""` we exec the program directly (legacy /
        // smoke rootfs). libkrun sets argv[0]=exec_path and takes ARGS-ONLY here.
        let (exec_path, exec_argv): (String, Vec<String>) = match cfg.guest_init.clone() {
            Some(init) => {
                let mut a = Vec::with_capacity(cfg.program_args.len() + 1);
                a.push(cfg.program.clone());
                a.extend(cfg.program_args.iter().cloned());
                (init, a)
            }
            None => (cfg.program.clone(), cfg.program_args.clone()),
        };
        let exec = cstr(&exec_path, &mut keep)?;
        // argv: args only, NULL-terminated.
        let mut argv: Vec<*const libc::c_char> = Vec::new();
        for a in &exec_argv {
            argv.push(cstr(a, &mut keep)?);
        }
        argv.push(std::ptr::null());
        // envp: KEY=VAL, NULL-terminated.
        let mut envp: Vec<*const libc::c_char> = Vec::new();
        for (k, v) in &cfg.guest_env {
            envp.push(cstr(&format!("{k}={v}"), &mut keep)?);
        }
        envp.push(std::ptr::null());
        let r = unsafe { krun_set_exec(ctx, exec, argv.as_ptr(), envp.as_ptr()) };
        if r < 0 {
            return fail(format!("krun_set_exec: {r}"));
        }

        // Jail + config OK → tell the supervisor it booted, THEN block forever.
        let _ = write_status_ok(status_w);
        let _ = close_raw(status_w);

        // BLOCKS until the guest exits; then propagates the guest's code.
        let code = unsafe { krun_start_enter(ctx) };
        // Reachable only after the guest exits. <0 = libkrun start error.
        if code < 0 {
            return fail(format!("krun_start_enter: {code}"));
        }
        // Keep CStrings alive across the call.
        drop(keep);
        std::process::exit(code);
    }

    // ── A6 — signals + cold-boot watchdog ───────────────────────────────────
    /// Tear the cell down on a termination signal by **SIGKILL-ing the child**
    /// (the VMM). The child is PID 1 of its own PID namespace (`CLONE_NEWPID`),
    /// and the kernel makes a namespace's init IGNORE any signal it has no
    /// handler for — libkrun installs none, so a forwarded SIGTERM/INT/HUP is
    /// silently dropped (the VM kept running = the lingering worker we saw).
    /// SIGKILL from this ancestor namespace is the one signal that is always
    /// honored: it kills the init and, with it, the whole cell namespace. The
    /// supervisor itself survives (it has its own handler), so it still reaps +
    /// releases the cgroup + NEWROOT. `libc::kill` is async-signal-safe.
    extern "C" fn forward_signal(_sig: libc::c_int) {
        let pid = CHILD_PID.load(Ordering::SeqCst);
        if pid > 0 {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    /// Install termination-signal forwarding. **Includes SIGHUP** (M2): the
    /// daemon spawns the worker under a PTY (alacritty `tty::new` → setsid +
    /// controlling tty), so closing the cell's PTY delivers SIGHUP to the
    /// worker. With no handler, default SIGHUP *killed the supervisor* while the
    /// VMM child (PID 1 of its own namespace, reparented to host init) kept
    /// running — the stray `k2-vmm-worker` we had to `pkill -9`. Handling SIGHUP
    /// makes the supervisor survive the signal, SIGKILL the child to stop the VM
    /// (see [`forward_signal`] for why SIGKILL specifically), and then reap →
    /// exit. The status read + waitpid both EINTR-loop, so interrupting them
    /// with these forwards is safe.
    fn install_signal_forwarding() {
        let handler = signal::SigHandler::Handler(forward_signal);
        let action = signal::SigAction::new(
            handler,
            signal::SaFlags::empty(),
            signal::SigSet::empty(),
        );
        unsafe {
            let _ = signal::sigaction(Signal::SIGHUP, &action);
            let _ = signal::sigaction(Signal::SIGTERM, &action);
            let _ = signal::sigaction(Signal::SIGINT, &action);
        }
    }

    /// Cold-boot watchdog: boot is ~100-200ms; if the child hasn't signaled
    /// boot-complete (`BOOTED`) within the window, it is wedged pre-start_enter
    /// → SIGKILL it so the supervisor's waitpid returns and we tear down.
    fn spawn_cold_boot_watchdog(child: Pid) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(COLD_BOOT_WATCHDOG_SECS));
            if !BOOTED.load(Ordering::SeqCst) {
                eprintln!(
                    "k2-vmm-worker: cold-boot watchdog fired ({COLD_BOOT_WATCHDOG_SECS}s) — \
                     SIGKILL child"
                );
                let _ = signal::kill(child, Signal::SIGKILL);
            }
        });
    }

    // ── small raw-fd helpers ────────────────────────────────────────────────
    fn pipe2_raw() -> Result<(RawFd, RawFd), WErr> {
        let mut fds = [0 as libc::c_int; 2];
        // No CLOEXEC: the write end must survive into the cloned child.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), 0) } != 0 {
            return fail(format!("pipe2: {}", std::io::Error::last_os_error()));
        }
        Ok((fds[0], fds[1]))
    }

    fn close_raw(fd: RawFd) -> Result<(), WErr> {
        if unsafe { libc::close(fd) } != 0 {
            return fail(format!("close({fd}): {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn write_status_ok(fd: RawFd) -> Result<(), WErr> {
        let b = [STATUS_OK];
        let n = unsafe { libc::write(fd, b.as_ptr() as *const libc::c_void, 1) };
        if n != 1 {
            return fail("short write on status pipe");
        }
        Ok(())
    }

    /// Blocking read of the single status byte. Returns `Some(b)` on a byte,
    /// `None` ONLY on a genuine EOF (child closed the pipe = died in setup) or a
    /// non-recoverable error. **Loops on `EINTR`** (M2): the SIGTERM/INT/HUP
    /// forwarding handlers interrupt this `read`; conflating that interruption
    /// with EOF used to force `booted=false` + disarm the watchdog while the
    /// child was still alive → `waitpid` blocked forever (the hang).
    fn read_status_byte(fd: RawFd) -> Option<u8> {
        loop {
            let mut b = [0u8; 1];
            let n = unsafe { libc::read(fd, b.as_mut_ptr() as *mut libc::c_void, 1) };
            if n == 1 {
                return Some(b[0]);
            }
            if n == 0 {
                return None; // genuine EOF — child closed the pipe (died in setup)
            }
            // n < 0: retry on EINTR (a forwarded signal interrupted us), else give up.
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return None;
        }
    }
}

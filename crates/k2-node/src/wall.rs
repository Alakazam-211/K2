//! The job wall (0.46.3, slice N3 of `prd-compute-shared-queue-v1` §7):
//! what keeps a job away from the node's key and state, from the people
//! on the machine, and, under `network = "none"`, from the network.
//!
//! - **Linux** ([`Wall::JobUser`]): the root executor starts each job as
//!   the `k2job` user in a transient systemd unit (`admin::jobs`). The
//!   separate uid is the boundary (the node's `state/` is 0700 to the node
//!   user); the unit adds the namespaces on top: `ProtectHome=yes`, the
//!   node's `state/` + `run/`, `/etc/k2-node` and the executor's state
//!   inaccessible, the filesystem read-only except the job's own dirs,
//!   `PrivateNetwork=yes` for `network = "none"`, and `MemoryMax` (an OOM
//!   kill is reported as `mem_cap`).
//! - **macOS** ([`Wall::Seatbelt`]): the job runs under `sandbox-exec`
//!   with a deny profile ([`seatbelt_profile`]): the node's `state/` and
//!   `run/`, `/etc/k2-node`, the executor's state and socket, `/Users`,
//!   the keychains; with `network = "none"` every IP connection, bind and
//!   listen beyond loopback, and DNS. It is the same uid as the node, so
//!   it's a file and network wall, not a uid wall: a `_k2job` user needs
//!   the executor to own job processes on macOS (later work, Q5).
//! - **None**: setups without the wall (an old install that never ran
//!   the 0.46.3 setup, `--dev`). Jobs run as the node user as before;
//!   health says so and `network = "none"` takes no jobs.
//!
//! Also here: the `job-exec` shim the Linux unit runs, the race-free
//! tree walkers ([`share_with_jobs`], [`reclaim`]), the home-folder check
//! ([`open_homes_in`], [`make_private`]) and [`probe`] (what a process
//! can read, list and reach; the wall tests use it).

use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_node_proto::health::{WALL_JOB_USER, WALL_NONE, WALL_SEATBELT};
use serde::{Deserialize, Serialize};

/// How this node walls its jobs (decided at start; see the module doc).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wall {
    /// No wall: jobs run as the node user. `why` says what's missing.
    None { why: String },
    /// macOS: `sandbox-exec` with [`seatbelt_profile`].
    Seatbelt,
    /// Linux: the executor runs the job as `user` in a transient unit.
    JobUser { user: String },
}

impl Wall {
    pub fn label(&self) -> &'static str {
        match self {
            Wall::None { .. } => WALL_NONE,
            Wall::Seatbelt => WALL_SEATBELT,
            Wall::JobUser { .. } => WALL_JOB_USER,
        }
    }

    /// The wall can keep a job off the network (`network = "none"`).
    pub fn network_none(&self) -> bool {
        !matches!(self, Wall::None { .. })
    }

    pub fn is_walled(&self) -> bool {
        !matches!(self, Wall::None { .. })
    }
}

/// macOS's sandbox front end (present through macOS 26/27; deprecated in
/// name only, used by Apple's own tools).
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Is Seatbelt usable here?
pub fn seatbelt_available() -> bool {
    cfg!(target_os = "macos") && is_executable(Path::new(SANDBOX_EXEC))
}

/// Can this machine wall jobs off the network? macOS: Seatbelt. Linux:
/// the job user set up (`/etc/k2-node/jobs.toml` naming a real user). The
/// executor asks before it writes `network = "none"`.
pub fn network_none_supported(config_dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        return seatbelt_available();
    }
    matches!(crate::admin::jobs::read_jobs_file(config_dir), Ok(Some(f)) if crate::admin::server::user_ids(&f.job_user).is_some())
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// The path Seatbelt matches: canonical when it exists; otherwise macOS's
/// `/var`, `/etc`, `/tmp` → `/private/…` (Seatbelt sees real paths only).
pub fn real_path(p: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c;
    }
    if cfg!(target_os = "macos") {
        for top in ["/var", "/etc", "/tmp"] {
            if let Ok(rest) = p.strip_prefix(top) {
                return Path::new("/private").join(top.trim_start_matches('/')).join(rest);
            }
        }
    }
    p.to_path_buf()
}

/// A Seatbelt string literal (backslash and quote escaped; no control
/// characters, which a path never needs).
pub(crate) fn sb_str(p: &Path) -> String {
    let s = p.to_string_lossy();
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The Seatbelt profile around a job (macOS).
///
/// `deny_dirs`: subtrees the job may neither read nor write (the node's
/// `state/` and `run/`, `/etc/k2-node`, the executor's state, `/Users`,
/// the keychains). `deny_sockets`: Unix sockets it may not connect to
/// (the executor's). With `network_none`: no IP connection, bind or
/// listen beyond this machine, and no DNS. Seatbelt's `localhost` matches
/// the Mac's own addresses too, so a job still reaches services on the
/// same machine (as Linux loopback would), never anything off it. Order matters: Seatbelt takes the
/// last matching rule, so the loopback allows come after the denies.
pub fn seatbelt_profile(deny_dirs: &[PathBuf], deny_sockets: &[PathBuf], network_none: bool) -> String {
    let mut p = String::from("(version 1)\n(allow default)\n");
    for d in deny_dirs {
        p.push_str(&format!("(deny file-read* file-write* (subpath {}))\n", sb_str(&real_path(d))));
    }
    for s in deny_sockets {
        p.push_str(&format!("(deny network-outbound (literal {}))\n", sb_str(&real_path(s))));
    }
    if network_none {
        p.push_str("(deny mach-lookup (global-name \"com.apple.dnssd.service\"))\n");
        p.push_str("(deny network-outbound (literal \"/private/var/run/mDNSResponder\"))\n");
        p.push_str("(deny network-outbound (remote ip))\n");
        p.push_str("(deny network-bind (local ip))\n");
        p.push_str("(deny network-inbound (local ip))\n");
        p.push_str("(allow network-outbound (remote ip \"localhost:*\"))\n");
        p.push_str("(allow network-bind (local ip \"localhost:*\"))\n");
        p.push_str("(allow network-inbound (local ip \"localhost:*\"))\n");
    }
    p
}

/// Which server's job a Seatbelt profile walls (S3m; macOS 0.46.3 has one
/// uid for every job, so the profile is the whole wall between servers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatbeltTenant {
    pub slot: k2_node_proto::share::Slot,
    /// The node home (`/var/k2node`).
    pub home: PathBuf,
    /// `<home>-t` (every tenant's root is under it).
    pub tenants_root: PathBuf,
    /// Cache generations: the job's own fork, the only one under its
    /// root's `cache/forks/` it may write (one uid runs every job on a Mac).
    pub own_fork: Option<PathBuf>,
}

/// The Seatbelt profile around one server's job (macOS): today's denies
/// ([`seatbelt_profile`]) plus the wall between servers.
///
/// - **The owner's jobs** can't read or write any tenant root, or connect
///   to a socket in one (V61).
/// - **A tenant's jobs** can't read or write the node home (only
///   `toolchains/`, read-only), any other tenant's root, `/private/tmp`
///   or `/private/var/tmp` (their `TMPDIR` is their own), can't connect
///   to a socket in another server's root or the node home. They may stat
///   the tenants root and the node home themselves, and nothing else about
///   either: their own paths run through those two directories.
///
/// One uid means other servers' processes stay visible (no Seatbelt
/// `process-info*` deny: unproven, see below) and signals
/// between servers' jobs are **not** stopped (a
/// Seatbelt `signal` deny would also stop a job signalling its own
/// children; V60): that's why Macs take only your own servers in 0.46.3.
pub fn seatbelt_tenant_profile(deny_dirs: &[PathBuf], deny_sockets: &[PathBuf], net: NetworkMode, t: &SeatbeltTenant) -> String {
    let mut p = String::from("(version 1)\n(allow default)\n");
    let rw = |p: &mut String, verb: &str, d: &Path| p.push_str(&format!("({verb} file-read* file-write* (subpath {}))\n", sb_str(&real_path(d))));
    for d in deny_dirs {
        rw(&mut p, "deny", d);
    }
    let troot = real_path(&t.tenants_root);
    if t.slot == k2_node_proto::share::OWNER_SLOT {
        rw(&mut p, "deny", &troot);
        p.push_str(&format!("(deny network-outbound (subpath {}))\n", sb_str(&troot)));
    } else {
        let own = troot.join(t.slot.to_string());
        rw(&mut p, "deny", &t.home);
        p.push_str(&format!("(allow file-read* (subpath {}))\n", sb_str(&real_path(&t.home.join("toolchains")))));
        for d in TENANT_DENY_SHARED {
            rw(&mut p, "deny", Path::new(d));
        }
        rw(&mut p, "deny", &troot);
        rw(&mut p, "allow", &own);
        // `file-read*` includes `file-read-metadata`, so the denies above
        // also stop an lstat of these two directories. Every path of the
        // job's own runs through one of them (`<root>/<slot>/…`,
        // `<home>/toolchains/…`), and canonicalizing a path lstats each
        // parent: without this `realpath`, `mkdir -p`, a shell's `cd`, cargo
        // and rustc all fail with EPERM. Only the two exact directories, only
        // their metadata: no `file-read-data`, so neither can be listed, and
        // not a subpath, so nothing inside them can be stat'ed.
        for d in [&troot, &real_path(&t.home)] {
            p.push_str(&format!("(allow file-read-metadata (literal {}))\n", sb_str(d)));
        }
        // Unix sockets: none in another server's root or the node home.
        p.push_str(&format!("(deny network-outbound (subpath {}))\n", sb_str(&troot)));
        p.push_str(&format!("(deny network-outbound (subpath {}))\n", sb_str(&real_path(&t.home))));
        p.push_str(&format!("(allow network-outbound (subpath {}))\n", sb_str(&own)));
        // No `process-info*` deny: unproven on macOS 27 (on a mini, `ps`
        // of a job's own child shows nothing inside the node's nested
        // Seatbelt with or without it, so it can't be shown to hide only
        // others), and hiding a job's own children would break build and
        // test tools. Other jobs' processes stay visible on a Mac in
        // 0.46.3 (one uid; own servers only).
    }
    // Cache generations (prd-compute-blacksmith-class-v1 §4.1.3, BK-2):
    // no job of any server reads or writes a generation (it gets a fork).
    // After every allow above (Seatbelt takes the last match), so a
    // tenant's allow of its own root never reopens its `gens/`. The same
    // uid runs the node, so this deny is the whole wall on a Mac (BK-22).
    // Forks: a job writes only its own (another job of the same server,
    // the same uid, never plants into a trusted check's fork).
    let own_root = if t.slot == k2_node_proto::share::OWNER_SLOT { real_path(&t.home) } else { troot.join(t.slot.to_string()) };
    p.push_str(&format!("(deny file-write* (subpath {}))\n", sb_str(&crate::gens::forks_root(&own_root))));
    if let Some(f) = &t.own_fork {
        p.push_str(&format!("(allow file-write* (subpath {}))\n", sb_str(&real_path(f))));
    }
    let mut gens = vec![crate::gens::gens_root(&real_path(&t.home))];
    if t.slot != k2_node_proto::share::OWNER_SLOT {
        gens.push(crate::gens::gens_root(&troot.join(t.slot.to_string())));
    }
    for g in &gens {
        rw(&mut p, "deny", g);
        p.push_str(&format!("(deny network-outbound (subpath {}))\n", sb_str(g)));
    }
    // The node's own sockets (the executor) stay closed whatever the
    // allows above say: after them, so they win.
    for s in deny_sockets {
        p.push_str(&format!("(deny network-outbound (literal {}))\n", sb_str(&real_path(s))));
    }
    match net {
        NetworkMode::On => push_pool_denies(&mut p, false),
        NetworkMode::None => {
            push_network_none(&mut p);
            push_pool_denies(&mut p, true);
        }
        NetworkMode::NoLanProxy { own_port } => {
            push_network_none(&mut p);
            push_pool_denies(&mut p, true);
            p.push_str(&format!("(allow network-outbound (remote ip \"localhost:{own_port}\"))\n"));
        }
    }
    p
}

/// A job's network under its Seatbelt profile (prd-compute-mac-no-lan-v1
/// §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkMode {
    /// The machine's network.
    On,
    /// `no-lan` on a Mac: the `none` rules (no remote IP, no DNS, loopback
    /// open), and of the egress proxy pool only its own proxy's port.
    NoLanProxy { own_port: u16 },
    /// Loopback only, no DNS.
    None,
}

/// The egress proxy pool (Mac no-lan): no job binds a pool port (none can
/// squat a proxy's), and with `connect` none reaches one (another job's
/// proxy; its own is allowed after this, by the caller). After the
/// loopback allows: Seatbelt takes the last match. Seatbelt's `localhost`
/// covers 127.0.0.1, ::1 and the Mac's own addresses (M0, macOS 26 and 27).
fn push_pool_denies(p: &mut String, connect: bool) {
    for port in crate::egress::pool_ports() {
        if connect {
            p.push_str(&format!("(deny network-outbound (remote ip \"localhost:{port}\"))\n"));
        }
        p.push_str(&format!("(deny network-bind (local ip \"localhost:{port}\"))\n"));
    }
}

/// Shared scratch a tenant's job can't use on a one-uid Mac (another
/// server's job could read or plant files there).
pub const TENANT_DENY_SHARED: &[&str] = &["/private/tmp", "/private/var/tmp", "/Users/Shared"];

fn push_network_none(p: &mut String) {
    p.push_str("(deny mach-lookup (global-name \"com.apple.dnssd.service\"))\n");
    p.push_str("(deny network-outbound (literal \"/private/var/run/mDNSResponder\"))\n");
    p.push_str("(deny network-outbound (remote ip))\n");
    p.push_str("(deny network-bind (local ip))\n");
    p.push_str("(deny network-inbound (local ip))\n");
    p.push_str("(allow network-outbound (remote ip \"localhost:*\"))\n");
    p.push_str("(allow network-bind (local ip \"localhost:*\"))\n");
    p.push_str("(allow network-inbound (local ip \"localhost:*\"))\n");
}

/// `sandbox-exec -p <profile> -- argv…`.
pub fn seatbelt_argv(profile: &str, argv: &[String]) -> Vec<String> {
    let mut v = vec![SANDBOX_EXEC.to_string(), "-p".to_string(), profile.to_string(), "--".to_string()];
    v.extend(argv.iter().cloned());
    v
}

// ── the Linux unit's `job-exec` shim ────────────────────────────────

/// What `k2-node job-exec` runs: written by the node into the job dir
/// (0640, group = the node's group, which is the job's group), read and
/// deleted by the shim as `k2job`. Passing the command this way keeps it
/// out of systemd's `$VAR` / `%` expansion and out of D-Bus size limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecSpec {
    pub argv: Vec<String>,
    /// The job's env without any secret value (secret-env SE19: values
    /// never touch this file).
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    /// Secret-env (SE21): the secret env arrives on stdin (`K2SE1\n` +
    /// JSON); the shim reads it to EOF, points fd 0 at `/dev/null` and
    /// merges it. Absent = false (a 0.46.3 spec).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stdin_env: bool,
    /// Where the shim records how the command ended (2026-11-16, job
    /// 265ae46f): with it the shim runs the command as its child instead
    /// of exec'ing it, waits, writes the exit here ([`RcRecord`]) and
    /// exits the same way, so the exit stays provable after systemd has
    /// forgotten the unit (a k2-node that adopted the job after an update
    /// reads it). Absent = exec as before (a spec from 0.46.13 or older,
    /// whose shim ignores the field).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rc_file: Option<PathBuf>,
}

/// Under the job root, in its own group-writable dir so the shim (as the
/// job user) can delete it once read; the root itself stays the node's.
pub const EXEC_SPEC: &str = "exec/exec.json";
/// The shim's record of the command's end, beside the spec.
pub const EXEC_RC: &str = "exec/rc.json";
const MAX_SPEC_BYTES: u64 = 4 << 20;
const MAX_RC_BYTES: u64 = 4096;

/// [`EXEC_RC`]: how the job's command ended, as its parent (the shim) saw
/// it in `waitpid`. Exactly one of `code` / `signal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RcRecord {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    /// 0.46.20 (GH#88): the shim's own check that failed before the
    /// command ran ([`CHECK_LOOPBACK`], [`CHECK_SYSCALL_WALL`]): the node's
    /// job sandbox, not the job. Absent when the command ran (and from
    /// older shims).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

/// [`RcRecord::check`]: the job's loopback didn't answer ([`loopback_check`]).
pub const CHECK_LOOPBACK: &str = "loopback";
/// [`RcRecord::check`]: the job's syscall wall couldn't be put up.
pub const CHECK_SYSCALL_WALL: &str = "syscall_wall";

/// The shim check an rc file says failed before the job's command ran
/// ([`RcRecord::check`]). `None` when the command ran, or when no plain
/// small rc file proves an exit ([`read_rc`]).
pub fn read_rc_check(p: &Path) -> Option<String> {
    read_rc(p)?;
    let s = crate::util::read_regular_max(p, MAX_RC_BYTES).ok()?;
    let r: RcRecord = serde_json::from_str(&s).ok()?;
    r.check.filter(|c| !c.is_empty())
}

/// The exit an rc file proves: `None` when there is no file, it isn't a
/// plain small file (never a link), or it doesn't say exactly one of a
/// code or a signal. Never a default.
pub fn read_rc(p: &Path) -> Option<k2_node_proto::frames::ExitInfo> {
    let s = crate::util::read_regular_max(p, MAX_RC_BYTES).ok()?;
    let r: RcRecord = serde_json::from_str(&s).ok()?;
    match (r.code, r.signal) {
        (Some(_), None) | (None, Some(_)) => Some(k2_node_proto::frames::ExitInfo { code: r.code, signal: r.signal }),
        _ => None,
    }
}

/// How `k2-node job-exec` ends when it doesn't exec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimEnd {
    /// Nothing ran (or the command couldn't start): the message for
    /// stderr; the shim exits 127.
    Failed(String),
    /// The spec was already gone: this unit ran before (the shim deletes
    /// the spec as it reads it) and something outside k2-node started it
    /// again, e.g. needrestart's `systemctl restart` after an apt upgrade.
    /// Nothing ran; the message for stderr; the shim exits [`SPEC_GONE_EXIT`].
    Gone(String),
    /// The job's loopback doesn't answer ([`loopback_check`], 0.46.17):
    /// nothing ran; the message for stderr; the shim exits
    /// [`LOOPBACK_EXIT`] (recorded in the rc file when the spec has one).
    NoLoopback(String),
    /// The job's syscall wall couldn't be put up ([`crate::jobsec`],
    /// 0.46.18: the user-namespace limit root sets never came, or the
    /// seccomp filter was refused): nothing ran; the message for stderr;
    /// the shim exits [`crate::jobsec::WALL_EXIT`] (recorded in the rc file
    /// when the spec has one).
    NoSyscallWall(String),
    /// The command ran as the shim's child and ended so (recorded in the
    /// rc file when it could be: `rc_error` says why not). The shim exits
    /// the same way.
    Ended { exit: k2_node_proto::frames::ExitInfo, rc_error: Option<String> },
}

pub fn write_exec_spec(root: &Path, spec: &ExecSpec) -> Result<PathBuf, String> {
    let p = root.join(EXEC_SPEC);
    if let Some(d) = p.parent() {
        group_dir(d)?;
    }
    let body = serde_json::to_vec(spec).map_err(|e| format!("encode {EXEC_SPEC}: {e}"))?;
    crate::util::atomic_write(&p, &body, 0o640)?;
    Ok(p)
}

/// The `K2_GPU_*` pairs `get` has (the shim's own env, set by root), and
/// for a GPU job root's `XDG_RUNTIME_DIR` (GPU jobs S3).
pub fn gpu_env_from(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    let mut v: Vec<(&'static str, String)> = k2_node_proto::gpu::ENV_KEYS.iter().filter_map(|k| get(k).map(|v| (*k, v))).collect();
    if v.iter().any(|(k, _)| *k == k2_node_proto::gpu::ENV_RENDER) {
        if let Some(d) = get(k2_node_proto::gpu::ENV_RUNTIME_DIR) {
            v.push((k2_node_proto::gpu::ENV_RUNTIME_DIR, d));
        }
    }
    v
}

/// A GPU job's own `XDG_RUNTIME_DIR` (GPU jobs S3): made by the job's own
/// uid inside its unit, mode 0700, so `weston --backend=headless` can put
/// its socket there. An existing one must be a plain folder of this uid
/// (never a link); it is set back to 0700.
pub fn ensure_runtime_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::symlink_metadata(dir) {
        Ok(m) => {
            // SAFETY: plain getter.
            let me = unsafe { libc::geteuid() };
            if !m.is_dir() || m.file_type().is_symlink() || m.uid() != me {
                return Err(format!("{} is not a folder of this job's user", dir.display()));
            }
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", dir.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new().mode(0o700).create(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", dir.display()))
        }
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// The signals the recording shim itself ignores while its child runs, so
/// it outlives the child (a unit stop signals every process of the unit)
/// and records how the child ended. The child gets back the dispositions
/// the shim started with.
const SHIM_SHIELD: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

/// Write [`EXEC_RC`] (as the job user, 0644: the node reads it).
pub fn write_rc(p: &Path, exit: &k2_node_proto::frames::ExitInfo) -> Result<(), String> {
    write_rc_check(p, exit, None)
}

/// [`write_rc`] for an end where the shim's own `check` failed before the
/// command ran ([`RcRecord::check`]).
pub fn write_rc_check(p: &Path, exit: &k2_node_proto::frames::ExitInfo, check: Option<&str>) -> Result<(), String> {
    let r = RcRecord { v: 1, code: exit.code, signal: exit.signal, check: check.map(str::to_string) };
    let body = serde_json::to_vec(&r).map_err(|e| format!("encode {}: {e}", p.display()))?;
    crate::util::atomic_write(p, &body, 0o644)
}

/// End this process the way `exit` says the job's command ended: the same
/// code, or the same signal (default action), so systemd records what the
/// rc file records. Falls back to `128 + signal` if the signal doesn't
/// end it.
pub fn exit_like(exit: &k2_node_proto::frames::ExitInfo) -> ! {
    if let Some(sig) = exit.signal {
        // SAFETY: resetting one disposition and raising it on ourselves.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
        std::process::exit(128 + sig);
    }
    std::process::exit(exit.code.unwrap_or(1))
}

/// How `job-exec` exits when its spec is gone ([`ShimEnd::Gone`]):
/// sysexits' EX_NOINPUT, not 127 ("command not found" misleads).
pub const SPEC_GONE_EXIT: u8 = 66;

/// What a job unit started a second time says (journal and stderr).
pub fn spec_gone_message(spec_path: &Path) -> String {
    format!(
        "k2-node job-exec: this job's folder is gone ({} no longer exists): a job unit runs once and this one already ran. Was it restarted outside k2-node (for example by needrestart after an apt upgrade)? Nothing was run.",
        spec_path.display()
    )
}

/// How long the shim's loopback check waits on each address (0.46.17).
/// On a working loopback it answers in well under a millisecond.
pub const LOOPBACK_CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// How `job-exec` exits when the job's loopback doesn't answer
/// ([`ShimEnd::NoLoopback`]): sysexits' EX_UNAVAILABLE.
pub const LOOPBACK_EXIT: u8 = 69;

/// The loopback check (0.46.17), run by the shim inside the job's unit
/// before the job's command: a listener on 127.0.0.1 (and on ::1 when this
/// network namespace has IPv6 loopback) must take a connection and pass a
/// few bytes within `timeout`. A filter that drops loopback packets (a
/// k2-node 0.46.14 `none` unit: `IPAddressDeny=any` with no allow for
/// localhost) otherwise makes every local client in the job hang (a test
/// that starts a server and connects to it) instead of failing. An `Err`
/// is the whole message for the job's stderr; `Ok` lists the addresses
/// checked.
///
/// `block` is the job's own port block (`K2_JOB_PORT_BASE`,
/// `K2_JOB_PORT_COUNT`: [`job_port_block`]). The check listens there
/// (GH#88, 0.46.20), in the range the job is told to use, so a node whose
/// firewall lets loopback through only on the job port blocks still runs
/// jobs. An ephemeral port only when the job has no block.
pub fn loopback_check(timeout: Duration, block: Option<(u16, u16)>) -> Result<Vec<std::net::SocketAddr>, String> {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let addr_of = |l: &std::net::TcpListener| l.local_addr().map_err(|e| no_loopback(&format!("the check's listener has no address ({e})")));
    let v4 = bind_in_block(IpAddr::V4(Ipv4Addr::LOCALHOST), block)
        .map_err(|e| no_loopback(&format!("it can't listen on 127.0.0.1{} ({e}): loopback (lo) isn't up in this job's network namespace", block_words(block))))?;
    loopback_answers(&v4, timeout).map_err(|e| no_loopback(&e))?;
    let mut checked = vec![addr_of(&v4)?];
    match bind_in_block(IpAddr::V6(Ipv6Addr::LOCALHOST), block) {
        Ok(v6) => {
            loopback_answers(&v6, timeout).map_err(|e| no_loopback(&e))?;
            checked.push(addr_of(&v6)?);
            Ok(checked)
        }
        // No IPv6 loopback in this namespace (IPv6 off on lo, or a kernel
        // without IPv6): nothing to check, as for any program here.
        Err(e) if matches!(e.raw_os_error(), Some(libc::EADDRNOTAVAIL) | Some(libc::EAFNOSUPPORT)) => Ok(checked),
        Err(e) => Err(no_loopback(&format!("it can't listen on ::1{} ({e})", block_words(block)))),
    }
}

/// The job's port block from its env: `K2_JOB_PORT_BASE` and
/// `K2_JOB_PORT_COUNT` as the node set them (`node::run::with_job_hints`),
/// as `(base, count)`. `None` when either is missing or they don't make a
/// range of one or more ports inside 1..=65535.
pub fn job_port_block(env: &[(String, String)]) -> Option<(u16, u16)> {
    use k2_node_proto::env::{ENV_JOB_PORT_BASE, ENV_JOB_PORT_COUNT};
    let get = |k: &str| env.iter().rev().find(|(n, _)| n == k).and_then(|(_, v)| v.trim().parse::<u16>().ok());
    let (base, count) = (get(ENV_JOB_PORT_BASE)?, get(ENV_JOB_PORT_COUNT)?);
    (base > 0 && count > 0 && u32::from(base) + u32::from(count) - 1 <= u32::from(u16::MAX)).then_some((base, count))
}

fn block_words(block: Option<(u16, u16)>) -> String {
    match block {
        Some((base, count)) => format!(" on a port of the job's block {base}-{}", u32::from(base) + u32::from(count) - 1),
        None => String::new(),
    }
}

/// A listener on `ip` inside `block`, from its top port down (a job's own
/// programs usually start at the base), or on an ephemeral port when there
/// is no block. The error is the last port's.
fn bind_in_block(ip: std::net::IpAddr, block: Option<(u16, u16)>) -> std::io::Result<std::net::TcpListener> {
    let Some((base, count)) = block else { return std::net::TcpListener::bind((ip, 0)) };
    let mut last = std::io::Error::new(std::io::ErrorKind::AddrInUse, "no port of the block was free");
    for port in (u32::from(base)..u32::from(base) + u32::from(count)).rev() {
        match std::net::TcpListener::bind((ip, port as u16)) {
            Ok(l) => return Ok(l),
            // The address itself isn't there: no other port helps.
            Err(e) if matches!(e.raw_os_error(), Some(libc::EADDRNOTAVAIL) | Some(libc::EAFNOSUPPORT)) => return Err(e),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn no_loopback(why: &str) -> String {
    format!(
        "k2-node job-exec: this job's loopback doesn't work, so nothing was run: {why}. A server the job starts on 127.0.0.1 or ::1 could not be reached (a client would hang). This is the node's job sandbox, not the job: run it on another node, and tell the node's owner (a job's sandbox must let loopback through: k2-node 0.46.17 or newer does, as long as no firewall rule on this machine drops it)."
    )
}

/// One loopback round trip on `l`: connect (bounded by `timeout`, never a
/// blocking connect), accept, and two bytes from the client to the server.
/// An `Err` says which step failed and how.
pub fn loopback_answers(l: &std::net::TcpListener, timeout: Duration) -> Result<(), String> {
    use std::io::{Read, Write};
    let addr = l.local_addr().map_err(|e| format!("the check's listener has no address ({e})"))?;
    let t0 = Instant::now();
    let mut c = loopback_connect(addr, timeout)?;
    l.set_nonblocking(true).map_err(|e| format!("listener on {addr}: {e}"))?;
    let mut s = loop {
        match l.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && t0.elapsed() < timeout => std::thread::sleep(Duration::from_millis(2)),
            Err(e) => return Err(format!("a connect to {addr} completed but the listener never got it ({e}, after {:.1}s)", t0.elapsed().as_secs_f64())),
        }
    };
    let left = timeout.saturating_sub(t0.elapsed()).max(Duration::from_millis(100));
    // Two bytes sent one way and read back on the other end of the connection.
    const PROBE: &[u8; 2] = b"lo";
    let mut got = [0u8; 2];
    let r = s
        .set_nonblocking(false)
        .and_then(|_| s.set_read_timeout(Some(left)))
        .and_then(|_| c.write_all(PROBE))
        .and_then(|_| s.read_exact(&mut got));
    // The client closes first and the server reads that end, so the closed
    // connection's TIME_WAIT is the client's (an ephemeral port), never the
    // listener's port in the job's block.
    if r.is_ok() {
        drop(c);
        let _ = s.read(&mut [0u8; 1]);
    }
    match r {
        Ok(()) if &got == PROBE => Ok(()),
        Ok(()) => Err(format!("bytes sent over {addr} came back changed")),
        Err(e) => Err(format!("a connection to {addr} was made but no bytes crossed it ({e}, after {:.1}s)", t0.elapsed().as_secs_f64())),
    }
}

/// A connect to `addr` that gives up after `timeout`. A timeout means the
/// handshake's packets were dropped: what a firewall or an address filter
/// does to what it denies, and why the job saw a hang, not an error.
pub fn loopback_connect(addr: std::net::SocketAddr, timeout: Duration) -> Result<std::net::TcpStream, String> {
    let t0 = Instant::now();
    std::net::TcpStream::connect_timeout(&addr, timeout).map_err(|e| {
        if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
            format!("a connect to {addr} (a listener this check opened) got no answer in {:.1}s: loopback packets are dropped (an address filter or firewall rule that covers lo)", t0.elapsed().as_secs_f64())
        } else if e.raw_os_error() == Some(libc::ENETUNREACH) {
            format!("a connect to {addr} (a listener this check opened) failed: {e}: loopback (lo) isn't up in this job's network namespace")
        } else {
            format!("a connect to {addr} (a listener this check opened) failed: {e}")
        }
    })
}

/// The shim: read + delete the spec, then run the job with exactly its env
/// and cwd (`PATH` from that env finds the program). Without an rc file
/// in the spec (or for a secret-env job, never adopted) it execs and
/// returns only on failure; with one it runs the command as its child and
/// returns how it ended ([`ShimEnd::Ended`]), recorded in the rc file.
pub fn job_exec(spec_path: &Path) -> ShimEnd {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    let mut body = Vec::new();
    let read = std::fs::File::open(spec_path).and_then(|f| f.take(MAX_SPEC_BYTES).read_to_end(&mut body));
    match read {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ShimEnd::Gone(spec_gone_message(spec_path)),
        Err(e) => return ShimEnd::Failed(format!("k2-node job-exec: read {}: {e}", spec_path.display())),
        Ok(_) => {}
    }
    let _ = std::fs::remove_file(spec_path);
    let spec: ExecSpec = match serde_json::from_slice(&body) {
        Ok(s) => s,
        Err(e) => return ShimEnd::Failed(format!("k2-node job-exec: {}: {e}", spec_path.display())),
    };
    // 0.46.17: loopback must answer before the job runs, so a sandbox that
    // drops it fails the job at once, with why, instead of hanging it.
    // 0.46.20 (GH#88): it listens inside the job's own port block.
    if let Err(e) = loopback_check(LOOPBACK_CHECK_TIMEOUT, job_port_block(&spec.env)) {
        if let Some(rc) = &spec.rc_file {
            let _ = write_rc_check(rc, &k2_node_proto::frames::ExitInfo { code: Some(i32::from(LOOPBACK_EXIT)), signal: None }, Some(CHECK_LOOPBACK));
        }
        return ShimEnd::NoLoopback(e);
    }
    // 0.46.18: the job's syscall wall (no user namespaces unless root said
    // `--userns`; the denylist always), before anything of the job runs.
    if let Err(e) = crate::jobsec::shim_wall() {
        if let Some(rc) = &spec.rc_file {
            let _ = write_rc_check(rc, &k2_node_proto::frames::ExitInfo { code: Some(i32::from(crate::jobsec::WALL_EXIT)), signal: None }, Some(CHECK_SYSCALL_WALL));
        }
        return ShimEnd::NoSyscallWall(e);
    }
    match job_command(&spec) {
        Err(e) => ShimEnd::Failed(e),
        Ok(Run::Exec(mut cmd, program)) => {
            let e = cmd.exec();
            ShimEnd::Failed(format!("k2-node job-exec: exec {program}: {e}"))
        }
        Ok(Run::Recorded(cmd, program, rc)) => run_recorded(cmd, &program, &rc),
    }
}

/// How the shim runs a spec's command.
enum Run {
    Exec(std::process::Command, String),
    Recorded(std::process::Command, String, PathBuf),
}

fn job_command(spec: &ExecSpec) -> Result<Run, String> {
    use std::os::unix::process::CommandExt;
    let Some(program) = spec.argv.first().cloned() else { return Err("k2-node job-exec: empty argv".into()) };
    // 0.46.18 (jobs 9f22e22f, e1f2a581): a working folder or a program
    // that isn't there says which, before the spawn, whose ENOENT names
    // only the program ("run bash: No such file or directory", even for
    // /bin/bash). Recorded like a failed spawn (127).
    if let Err(why) = crate::preflight::spawn_ready(&program, &spec.cwd, crate::preflight::path_of(&spec.env)) {
        if let Some(rc) = &spec.rc_file {
            let _ = write_rc(rc, &k2_node_proto::frames::ExitInfo { code: Some(127), signal: None });
        }
        return Err(format!("k2-node job-exec: {why}"));
    }
    let mut cmd = std::process::Command::new(&program);
    cmd.args(&spec.argv[1..]).env_clear().current_dir(&spec.cwd);
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    // GPU jobs (0.46.11): root sets `K2_GPU_*` on the unit (`systemd-run
    // --setenv`, from its lease); they win over anything in the spec. A
    // job's own `--env` can never name a `K2_` variable.
    for (k, v) in gpu_env_from(|k| std::env::var(k).ok()) {
        if k == k2_node_proto::gpu::ENV_RUNTIME_DIR {
            if let Err(e) = ensure_runtime_dir(Path::new(&v)) {
                return Err(format!("k2-node job-exec: XDG_RUNTIME_DIR: {e}"));
            }
        }
        cmd.env(k, v);
    }
    if spec.stdin_env {
        // Secret-env (SE21): fd 0 is the node's pipe. Read it to EOF
        // (capped), then fd 0 becomes /dev/null before anything else runs.
        // Always exec'd (a secret job keeps its pipes and is never
        // adopted, SE25): no shim process keeps a copy of the values.
        let secrets = read_stdin_secrets(&spec.env).map_err(|e| format!("k2-node job-exec: {e}"))?;
        for (k, v) in &secrets.0 {
            cmd.env(k, v);
        }
        // On a successful exec the process image (and every copy) is gone.
        drop(secrets);
        return Ok(Run::Exec(cmd, program));
    }
    match &spec.rc_file {
        None => Ok(Run::Exec(cmd, program)),
        Some(rc) => {
            // The child gets back what the shim started with.
            let mut before = [libc::SIG_DFL; SHIM_SHIELD.len()];
            for (i, s) in SHIM_SHIELD.iter().enumerate() {
                // SAFETY: setting a disposition to SIG_IGN; the old one is kept.
                let old = unsafe { libc::signal(*s, libc::SIG_IGN) };
                before[i] = if old == libc::SIG_ERR { libc::SIG_DFL } else { old };
            }
            // SAFETY: only async-signal-safe calls (signal) between fork and exec.
            unsafe {
                cmd.pre_exec(move || {
                    for (i, s) in SHIM_SHIELD.iter().enumerate() {
                        libc::signal(*s, before[i]);
                    }
                    Ok(())
                });
            }
            Ok(Run::Recorded(cmd, program, rc.clone()))
        }
    }
}

/// Run the command as the shim's child, wait, record its end in `rc`.
fn run_recorded(mut cmd: std::process::Command, program: &str, rc: &Path) -> ShimEnd {
    use std::os::unix::process::ExitStatusExt;
    // A record from before never stands for this run.
    let _ = std::fs::remove_file(rc);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            // Like a failed exec: 127, and recorded as such. An ENOENT says
            // what is missing now (the folder can go between the check and
            // the spawn), never only the program.
            let _ = write_rc(rc, &k2_node_proto::frames::ExitInfo { code: Some(127), signal: None });
            let cwd = cmd.get_current_dir().map(Path::to_path_buf).unwrap_or_default();
            let path = cmd.get_envs().filter(|(k, _)| *k == "PATH").find_map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
            return ShimEnd::Failed(format!("k2-node job-exec: {}", crate::preflight::spawn_error(program, &cwd, path.as_deref(), &e)));
        }
    };
    drop(cmd);
    let exit = match child.wait() {
        Ok(s) => k2_node_proto::frames::ExitInfo { code: s.code(), signal: s.signal() },
        // No status: nothing is recorded (an unknown end stays unknown).
        Err(e) => return ShimEnd::Failed(format!("k2-node job-exec: wait for {program}: {e}")),
    };
    let rc_error = write_rc(rc, &exit).err();
    ShimEnd::Ended { exit, rc_error }
}

/// The secret env on fd 0 (SE21): `K2SE1\n` + JSON, at most
/// [`k2_node_proto::secret::MAX_PIPE_BYTES`]. fd 0 is pointed at
/// `/dev/null` right after the read, whatever happened, so nothing the job
/// starts can read the pipe (or block on it). The names must pass the
/// node's rule and not repeat a name `env` already sets. Errors never
/// carry a value.
pub fn read_stdin_secrets(env: &[(String, String)]) -> Result<k2_node_proto::secret::Plain, String> {
    use k2_node_proto::secret::{parse_payload, wipe, MAX_PIPE_BYTES, PIPE_MAGIC};
    use std::io::Read;
    let mut buf = Vec::with_capacity(MAX_PIPE_BYTES + 1);
    // SAFETY: fd 0 is ours; ManuallyDrop keeps it open for the dup2 below.
    let mut stdin = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
    let read = (&mut *stdin).take(MAX_PIPE_BYTES as u64 + 1).read_to_end(&mut buf);
    let null = std::fs::OpenOptions::new().read(true).open("/dev/null");
    let swapped = match &null {
        // SAFETY: dup2 onto fd 0 with a valid fd.
        Ok(f) => (unsafe { libc::dup2(f.as_raw_fd(), 0) }) == 0,
        Err(_) => false,
    };
    let r = (|| {
        read.map_err(|e| format!("read the secret env from stdin: {e}"))?;
        if !swapped {
            return Err("couldn't point stdin at /dev/null".to_string());
        }
        if buf.len() > MAX_PIPE_BYTES {
            return Err(format!("the secret env on stdin is over {MAX_PIPE_BYTES} bytes"));
        }
        let body = buf.strip_prefix(PIPE_MAGIC).ok_or_else(|| "no secret env on stdin (an older executor, or the node never sent it)".to_string())?;
        let plain = parse_payload(body)?;
        for (k, _) in &plain.0 {
            if env.iter().any(|(e, _)| e == k) {
                return Err(format!("secret env name {k} is also in the job's env"));
            }
        }
        Ok(plain)
    })();
    wipe(&mut buf);
    r
}

// ── race-free tree walks (no symlink is ever followed) ──────────────

fn errno() -> std::io::Error {
    std::io::Error::last_os_error()
}

/// Open a directory without following a symlink at its last component.
fn open_dir_at(dirfd: libc::c_int, name: &CStr) -> std::io::Result<OwnedFd> {
    // SAFETY: valid C string; the fd is owned by the returned OwnedFd.
    let fd = unsafe { libc::openat(dirfd, name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(errno());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Open a directory on the WAY to another one, without following a symlink
/// at its last component. On Linux an `O_PATH` fd: it needs only search
/// (`x`) on the directory, never read, so a walk passes through an
/// ancestor the caller may enter but not list (a job's temp dir under the
/// node's `0710` state dir, `/home/<user>` at `0711`). Such an fd is only
/// ever a dirfd for the next `fstatat`/`readlinkat`/`openat` and an
/// `fstat`; the directory the walk ends at is opened for real by
/// [`open_dir_at`]. Elsewhere (no `O_PATH`) the same as [`open_dir_at`].
fn open_way_at(dirfd: libc::c_int, name: &CStr) -> std::io::Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: valid C string; the fd is owned by the returned OwnedFd.
        let fd = unsafe { libc::openat(dirfd, name.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(errno());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
    #[cfg(not(target_os = "linux"))]
    open_dir_at(dirfd, name)
}

/// Open the directory at absolute `p` one component at a time, each with
/// `O_NOFOLLOW` (review A, H2): a link the node or a job planted anywhere
/// on the way fails the open instead of moving root somewhere else, and
/// what's opened is the very directory checked (no re-resolution later).
/// Only a link root owns, in a directory only root may write, is followed
/// (`/var` → `private/var` on macOS; nobody else can plant or swap one),
/// and never at the last component: the directory itself is never a link.
/// Ancestors are only passed through ([`open_way_at`]: search permission,
/// no read); the last component is opened readable, as the walks need.
pub fn open_dir_path(p: &Path) -> Result<OwnedFd, String> {
    use std::collections::VecDeque;
    use std::path::Component;
    let bad = |m: String| format!("open {}: {m}", p.display());
    if !p.is_absolute() {
        return Err(bad("not an absolute path".into()));
    }
    let slash = CString::new("/").unwrap();
    let mut cur = open_dir_at(libc::AT_FDCWD, &slash).map_err(|e| bad(e.to_string()))?;
    let mut todo: VecDeque<std::ffi::OsString> = VecDeque::new();
    let push_path = |todo: &mut VecDeque<std::ffi::OsString>, q: &Path, front: bool| -> Result<(), String> {
        let mut parts = Vec::new();
        for c in q.components() {
            match c {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(n) => parts.push(n.to_os_string()),
                Component::ParentDir => return Err("`..` on the way".into()),
                Component::Prefix(_) => return Err("a path prefix".into()),
            }
        }
        if front {
            for n in parts.into_iter().rev() {
                todo.push_front(n);
            }
        } else {
            todo.extend(parts);
        }
        Ok(())
    };
    push_path(&mut todo, p, false).map_err(bad)?;
    let mut hops = 0;
    while let Some(n) = todo.pop_front() {
        let name = CString::new(n.as_bytes()).map_err(|_| bad("a NUL".into()))?;
        let st = lstat_at(&cur, &name).map_err(|e| bad(format!("{}: {e}", n.to_string_lossy())))?;
        if mode_of(&st) & S_IFMT == S_IFLNK {
            if todo.is_empty() {
                return Err(bad(format!("{} is a link", n.to_string_lossy())));
            }
            let parent = fstat(&cur).map_err(|e| bad(e.to_string()))?;
            if st.st_uid != 0 || parent.st_uid != 0 || mode_of(&parent) & 0o022 != 0 {
                return Err(bad(format!("{} is a link not root's own", n.to_string_lossy())));
            }
            hops += 1;
            if hops > 16 {
                return Err(bad("too many links".into()));
            }
            let mut buf = vec![0u8; 4096];
            // SAFETY: a valid dir fd, C string and buffer.
            let len = unsafe { libc::readlinkat(cur.as_raw_fd(), name.as_ptr(), buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
            if len < 0 || len as usize >= buf.len() {
                return Err(bad(format!("read link {}", n.to_string_lossy())));
            }
            buf.truncate(len as usize);
            let target = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&buf));
            if target.is_absolute() {
                cur = open_dir_at(libc::AT_FDCWD, &slash).map_err(|e| bad(e.to_string()))?;
            }
            push_path(&mut todo, &target, true).map_err(bad)?;
            continue;
        }
        let open: fn(libc::c_int, &CStr) -> std::io::Result<OwnedFd> = if todo.is_empty() { open_dir_at } else { open_way_at };
        cur = open(cur.as_raw_fd(), &name).map_err(|e| bad(format!("{}: {e}", n.to_string_lossy())))?;
    }
    Ok(cur)
}

fn open_root(p: &Path) -> Result<OwnedFd, String> {
    open_dir_path(p)
}

fn fstat(fd: &OwnedFd) -> std::io::Result<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid fd and out-pointer.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(errno());
    }
    Ok(st)
}

fn lstat_at(dirfd: &OwnedFd, name: &CStr) -> std::io::Result<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid fd, C string and out-pointer.
    if unsafe { libc::fstatat(dirfd.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(errno());
    }
    Ok(st)
}

/// Entry names of an open directory (not `.`/`..`).
fn names(dir: &OwnedFd) -> std::io::Result<Vec<CString>> {
    // fdopendir owns the fd it gets: hand it a dup.
    // SAFETY: valid fd; the dup is closed by closedir.
    let dup = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        return Err(errno());
    }
    let d = unsafe { libc::fdopendir(dup) };
    if d.is_null() {
        let e = errno();
        unsafe { libc::close(dup) };
        return Err(e);
    }
    let mut out = Vec::new();
    loop {
        // SAFETY: d is a live DIR*.
        let ent = unsafe { libc::readdir(d) };
        if ent.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let b = name.to_bytes();
        if b == b"." || b == b".." {
            continue;
        }
        out.push(name.to_owned());
    }
    unsafe { libc::closedir(d) };
    Ok(out)
}

const S_IFMT: u32 = libc::S_IFMT as u32;
const S_IFDIR: u32 = libc::S_IFDIR as u32;
const S_IFREG: u32 = libc::S_IFREG as u32;
const S_IFLNK: u32 = libc::S_IFLNK as u32;

fn mode_of(st: &libc::stat) -> u32 {
    st.st_mode as u32
}

/// What a walk did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WalkStats {
    pub changed: u64,
    pub skipped: u64,
}

/// Depth cap (a hostile tree can't recurse us out of stack or fds).
const MAX_DEPTH: u32 = 256;

/// Root side (the executor, after a job's unit is gone): give a job tree
/// back to the node user so it can clean up and reuse it. Every entry is
/// chowned to `uid:gid` without following a symlink; directories also get
/// `u+rwx`. Returns what it changed.
pub fn reclaim(root: &Path, uid: u32, gid: u32) -> Result<WalkStats, String> {
    let fd = open_root(root)?;
    let mut s = WalkStats::default();
    chown_dir_fd(&fd, uid, gid, &mut s);
    reclaim_in(&fd, uid, gid, 0, &mut s);
    Ok(s)
}

fn chown_dir_fd(fd: &OwnedFd, uid: u32, gid: u32, s: &mut WalkStats) {
    // SAFETY: valid fd.
    let ok = unsafe { libc::fchown(fd.as_raw_fd(), uid, gid) } == 0;
    let mode = fstat(fd).map(|st| mode_of(&st) & 0o7777).unwrap_or(0o700);
    let ok2 = unsafe { libc::fchmod(fd.as_raw_fd(), (mode | 0o700) as libc::mode_t) } == 0;
    if ok && ok2 {
        s.changed += 1;
    } else {
        s.skipped += 1;
    }
}

fn reclaim_in(dir: &OwnedFd, uid: u32, gid: u32, depth: u32, s: &mut WalkStats) {
    if depth >= MAX_DEPTH {
        s.skipped += 1;
        return;
    }
    let Ok(list) = names(dir) else {
        s.skipped += 1;
        return;
    };
    for n in list {
        let Ok(st) = lstat_at(dir, &n) else {
            s.skipped += 1;
            continue;
        };
        if mode_of(&st) & S_IFMT == S_IFDIR {
            match open_dir_at(dir.as_raw_fd(), &n) {
                Ok(child) => {
                    chown_dir_fd(&child, uid, gid, s);
                    reclaim_in(&child, uid, gid, depth + 1, s);
                }
                Err(_) => s.skipped += 1,
            }
        } else if mode_of(&st) & S_IFMT == S_IFREG && st.st_nlink > 1 {
            // A hard link may be a file from outside the tree (where
            // protected_hardlinks is off): never chown one (review A H2).
            s.skipped += 1;
        } else {
            // SAFETY: valid fd + name; NOFOLLOW changes a link itself.
            let rc = unsafe { libc::fchownat(dir.as_raw_fd(), n.as_ptr(), uid, gid, libc::AT_SYMLINK_NOFOLLOW) };
            if rc == 0 {
                s.changed += 1;
            } else {
                s.skipped += 1;
            }
        }
    }
}

// ── moving a slot's trees (root, `servers.owner`) ───────────────────

/// Open the directory `name` in `parent`, never through a link.
pub fn open_child_dir(parent: &OwnedFd, name: &CStr) -> std::io::Result<OwnedFd> {
    open_dir_at(parent.as_raw_fd(), name)
}

/// The entry names in an open directory (not `.`/`..`), sorted.
pub fn entry_names(dir: &OwnedFd) -> std::io::Result<Vec<CString>> {
    let mut v = names(dir)?;
    v.sort();
    Ok(v)
}

/// Is there anything (a link counts, never followed) at `name` in `dir`?
pub fn exists_at(dir: &OwnedFd, name: &CStr) -> bool {
    lstat_at(dir, name).is_ok()
}

/// Is `name` in `dir` a real directory (not a link)? `None` when missing.
pub fn is_dir_at(dir: &OwnedFd, name: &CStr) -> std::io::Result<Option<bool>> {
    match lstat_at(dir, name) {
        Ok(st) => Ok(Some(mode_of(&st) & S_IFMT == S_IFDIR)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `renameat` between two open directories (a link moves as a link).
pub fn rename_between(from: &OwnedFd, from_name: &CStr, to: &OwnedFd, to_name: &CStr) -> std::io::Result<()> {
    // SAFETY: valid dir fds and C strings.
    if unsafe { libc::renameat(from.as_raw_fd(), from_name.as_ptr(), to.as_raw_fd(), to_name.as_ptr()) } != 0 {
        return Err(errno());
    }
    Ok(())
}

/// Make the directory `name` in `parent` (mode `mode`) when it's missing,
/// and open it: never through a link, and only a real directory.
pub fn ensure_child_dir(parent: &OwnedFd, name: &CStr, mode: u32) -> std::io::Result<OwnedFd> {
    // SAFETY: valid dir fd and C string.
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode as libc::mode_t) } != 0 {
        let e = errno();
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    open_dir_at(parent.as_raw_fd(), name)
}

/// The owner uid and permission bits of an open file or directory.
pub fn owner_and_mode(fd: &OwnedFd) -> std::io::Result<(u32, u32)> {
    fstat(fd).map(|st| (st.st_uid, mode_of(&st) & 0o7777))
}

/// The device an open directory lives on (renames never cross one).
pub fn device_of(dir: &OwnedFd) -> std::io::Result<u64> {
    fstat(dir).map(|st| st.st_dev as u64)
}

/// fsync an open directory (a rename in it is durable after this).
pub fn sync_dir(dir: &OwnedFd) {
    // SAFETY: fsync on our own fd.
    unsafe { libc::fsync(dir.as_raw_fd()) };
}

/// Root (`servers.owner`): give the tree `name` in the open directory
/// `parent` to the slot it moved to. Every entry, never following a link,
/// is chowned to `uid:gid`; directories get `u+rwx,g+rwx`, regular files
/// `g+rw` (and `g+x` where the owner has `x`) and lose setuid/setgid; a
/// regular file with more than one link is skipped, as in [`reclaim`]
/// (it may be a file from outside the tree). With `strip_acl` (Linux) the
/// POSIX ACLs go too, so the old slot's group entries never decide who
/// reads the tree: what's left is the owner and group bits just set.
pub fn rehome_at(parent: &OwnedFd, name: &CStr, uid: u32, gid: u32, strip_acl: bool) -> Result<WalkStats, String> {
    let mut s = WalkStats::default();
    rehome_entry(parent, name, uid, gid, strip_acl, 0, &mut s);
    Ok(s)
}

fn rehome_entry(dir: &OwnedFd, n: &CStr, uid: u32, gid: u32, strip_acl: bool, depth: u32, s: &mut WalkStats) {
    if depth >= MAX_DEPTH {
        s.skipped += 1;
        return;
    }
    let Ok(st) = lstat_at(dir, n) else {
        s.skipped += 1;
        return;
    };
    let kind = mode_of(&st) & S_IFMT;
    if kind == S_IFDIR {
        let Ok(child) = open_dir_at(dir.as_raw_fd(), n) else {
            s.skipped += 1;
            return;
        };
        rehome_fd(&child, true, uid, gid, strip_acl, s);
        let Ok(list) = names(&child) else {
            s.skipped += 1;
            return;
        };
        for c in list {
            rehome_entry(&child, &c, uid, gid, strip_acl, depth + 1, s);
        }
    } else if kind == S_IFREG {
        if st.st_nlink > 1 {
            s.skipped += 1;
            return;
        }
        // SAFETY: valid fd + name; O_NOFOLLOW refuses a swapped-in link.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), n.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            s.skipped += 1;
            return;
        }
        let f = unsafe { OwnedFd::from_raw_fd(fd) };
        match fstat(&f) {
            Ok(st2) if mode_of(&st2) & S_IFMT == S_IFREG && st2.st_nlink == 1 => rehome_fd(&f, false, uid, gid, strip_acl, s),
            _ => s.skipped += 1,
        }
    } else {
        // A link, a socket, a FIFO: its own owner only, never followed.
        // SAFETY: valid fd + name; NOFOLLOW changes a link itself.
        let rc = unsafe { libc::fchownat(dir.as_raw_fd(), n.as_ptr(), uid, gid, libc::AT_SYMLINK_NOFOLLOW) };
        if rc == 0 {
            s.changed += 1;
        } else {
            s.skipped += 1;
        }
    }
}

fn rehome_fd(fd: &OwnedFd, is_dir: bool, uid: u32, gid: u32, strip_acl: bool, s: &mut WalkStats) {
    // SAFETY: valid fd.
    let owned = unsafe { libc::fchown(fd.as_raw_fd(), uid, gid) } == 0;
    let mode = fstat(fd).map(|st| mode_of(&st) & 0o7777).unwrap_or(0o700);
    let want = if is_dir {
        (mode | 0o770) & !0o4000
    } else {
        let x = if mode & 0o100 != 0 { 0o010 } else { 0 };
        ((mode | 0o060 | x) & !0o6000) | 0o600
    };
    // SAFETY: valid fd.
    let moded = unsafe { libc::fchmod(fd.as_raw_fd(), want as libc::mode_t) } == 0;
    let stripped = !strip_acl || strip_acls(fd, is_dir);
    if owned && moded && stripped {
        s.changed += 1;
    } else {
        s.skipped += 1;
    }
}

/// Remove an entry's POSIX ACLs (Linux; "none there" is fine).
#[cfg(target_os = "linux")]
fn strip_acls(fd: &OwnedFd, is_dir: bool) -> bool {
    let mut ok = true;
    let names: &[&CStr] = if is_dir { &[c"system.posix_acl_access", c"system.posix_acl_default"] } else { &[c"system.posix_acl_access"] };
    for n in names {
        // SAFETY: valid fd and C string.
        if unsafe { libc::fremovexattr(fd.as_raw_fd(), n.as_ptr()) } != 0 {
            let e = errno();
            if e.raw_os_error() != Some(libc::ENODATA) && e.raw_os_error() != Some(libc::EOPNOTSUPP) {
                ok = false;
            }
        }
    }
    ok
}

#[cfg(not(target_os = "linux"))]
fn strip_acls(_fd: &OwnedFd, _is_dir: bool) -> bool {
    true
}

/// Node side (Linux job wall): make a tree the node built usable by the
/// job (its group is the node's group): `g+rw` on files, `g+rwx` on
/// directories, `g+x` where the owner has `x`, for entries the node owns.
/// Files are changed through an fd opened with `O_NOFOLLOW`, so a symlink
/// a job planted never redirects the chmod.
pub fn share_with_jobs(root: &Path) -> Result<WalkStats, String> {
    let fd = open_root(root)?;
    let me = unsafe { libc::geteuid() };
    let mut s = WalkStats::default();
    share_fd(&fd, me, true, &mut s);
    share_in(&fd, me, 0, &mut s);
    Ok(s)
}

fn share_fd(fd: &OwnedFd, me: u32, is_dir: bool, s: &mut WalkStats) {
    let Ok(st) = fstat(fd) else {
        s.skipped += 1;
        return;
    };
    if st.st_uid != me {
        s.skipped += 1;
        return;
    }
    let mode = mode_of(&st) & 0o7777;
    let mut want = mode | 0o060;
    if is_dir || mode & 0o100 != 0 {
        want |= 0o010;
    }
    if want == mode {
        return;
    }
    // SAFETY: valid fd.
    if unsafe { libc::fchmod(fd.as_raw_fd(), want as libc::mode_t) } == 0 {
        s.changed += 1;
    } else {
        s.skipped += 1;
    }
}

fn share_in(dir: &OwnedFd, me: u32, depth: u32, s: &mut WalkStats) {
    if depth >= MAX_DEPTH {
        s.skipped += 1;
        return;
    }
    let Ok(list) = names(dir) else {
        s.skipped += 1;
        return;
    };
    for n in list {
        let Ok(st) = lstat_at(dir, &n) else {
            s.skipped += 1;
            continue;
        };
        let kind = mode_of(&st) & S_IFMT;
        if kind == S_IFDIR {
            match open_dir_at(dir.as_raw_fd(), &n) {
                Ok(child) => {
                    share_fd(&child, me, true, s);
                    share_in(&child, me, depth + 1, s);
                }
                Err(_) => s.skipped += 1,
            }
        } else if kind == S_IFREG && st.st_uid == me {
            // SAFETY: valid fd + name; O_NOFOLLOW refuses a swapped-in link.
            let fd = unsafe {
                libc::openat(dir.as_raw_fd(), n.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            };
            if fd < 0 {
                s.skipped += 1;
                continue;
            }
            let f = unsafe { OwnedFd::from_raw_fd(fd) };
            share_fd(&f, me, false, s);
        }
    }
}

/// Make a directory usable by the node's jobs (Linux wall): the node
/// user's group gets `rwx`. Opened with `O_NOFOLLOW`; a dir a job already
/// owns (it made it in an earlier run) is left as it is.
pub fn group_dir(p: &Path) -> Result<(), String> {
    std::fs::create_dir_all(p).map_err(|e| format!("create {}: {e}", p.display()))?;
    let fd = open_root(p)?;
    let st = fstat(&fd).map_err(|e| format!("stat {}: {e}", p.display()))?;
    if st.st_uid != unsafe { libc::geteuid() } {
        return Ok(());
    }
    let mode = mode_of(&st) & 0o7777;
    // SAFETY: valid fd.
    if unsafe { libc::fchmod(fd.as_raw_fd(), (mode | 0o770) as libc::mode_t) } != 0 {
        return Err(format!("chmod {}: {}", p.display(), errno()));
    }
    Ok(())
}

/// Marks a warm target dir whose node-made contents were shared once.
pub const SHARED_MARK: &str = ".k2-job-wall";

// ── tenant roots (root side) ────────────────────────────────────────

/// Root: make `path` a real directory (created if missing; never through
/// a symlink at its last component) owned by `uid:gid` with `mode`
/// (setgid allowed). Refuses anything that isn't a plain directory.
pub fn secure_dir(path: &Path, uid: u32, gid: u32, mode: u32) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(format!("{} exists and isn't a plain folder", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(path).map_err(|e| format!("create {}: {e}", path.display()))?;
        }
        Err(e) => return Err(format!("stat {}: {e}", path.display())),
    }
    let fd = open_root(path)?;
    // SAFETY: valid fd.
    if unsafe { libc::fchown(fd.as_raw_fd(), uid, gid) } != 0 {
        return Err(format!("chown {}: {}", path.display(), errno()));
    }
    // SAFETY: valid fd.
    if unsafe { libc::fchmod(fd.as_raw_fd(), mode as libc::mode_t) } != 0 {
        return Err(format!("chmod {}: {}", path.display(), errno()));
    }
    Ok(())
}

/// Root: remove `name` in the open directory `parent` and, for a
/// directory, everything in it, through fds only: no link is followed
/// anywhere (a link is removed as a link), nothing is reached by a path
/// another user could swap (review A, M1). Bounded depth.
pub fn remove_tree_at(parent: &OwnedFd, name: &CStr) -> Result<(), String> {
    fn rm(parent: &OwnedFd, name: &CStr, depth: u32) -> std::io::Result<()> {
        let st = match lstat_at(parent, name) {
            Ok(st) => st,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if mode_of(&st) & S_IFMT == S_IFDIR {
            if depth >= MAX_DEPTH {
                return Err(std::io::Error::other("too deep"));
            }
            let dir = open_dir_at(parent.as_raw_fd(), name)?;
            for n in names(&dir)? {
                rm(&dir, &n, depth + 1)?;
            }
            // SAFETY: valid dir fd and C string.
            if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
                return Err(errno());
            }
        } else {
            // SAFETY: valid dir fd and C string; a link goes as a link.
            if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                return Err(errno());
            }
        }
        Ok(())
    }
    rm(parent, name, 0).map_err(|e| format!("remove {}: {e}", name.to_string_lossy()))
}

/// Root: the open, root-owned directory at `p` that only root may write
/// (`<home>-t`, `/var/lib`): `Err` when it's anyone else's.
pub fn open_root_owned_dir(p: &Path) -> Result<OwnedFd, String> {
    let fd = open_dir_path(p)?;
    let st = fstat(&fd).map_err(|e| format!("stat {}: {e}", p.display()))?;
    if st.st_uid != 0 || mode_of(&st) & 0o022 != 0 {
        return Err(format!("{} must be root's and writable by root only (uid {}, mode {:o})", p.display(), st.st_uid, mode_of(&st) & 0o7777));
    }
    Ok(fd)
}

/// Root: `chmod o-rwx` one directory (never through a link).
pub fn drop_other_bits(path: &Path) -> Result<(), String> {
    let fd = open_root(path)?;
    let st = fstat(&fd).map_err(|e| format!("stat {}: {e}", path.display()))?;
    let mode = mode_of(&st) & 0o7777;
    if mode & 0o007 == 0 {
        return Ok(());
    }
    // SAFETY: valid fd.
    if unsafe { libc::fchmod(fd.as_raw_fd(), (mode & !0o007) as libc::mode_t) } != 0 {
        return Err(format!("chmod {}: {}", path.display(), errno()));
    }
    Ok(())
}

/// Root (`tenant.wipe`): remove the entries directly in `dir` owned by
/// `uid` (a wiped tenant's leftovers in `/dev/shm`, `/tmp`, `/var/tmp`).
/// Links are removed as links; trees are removed without following any.
pub fn remove_owned_by(dir: &Path, uid: u32) -> Result<Vec<String>, String> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(format!("read {}: {e}", dir.display())),
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.uid() != uid {
            continue;
        }
        let r = if m.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        r.map_err(|e| format!("remove {}: {e}", p.display()))?;
        out.push(p.display().to_string());
    }
    Ok(out)
}

// ── people's home folders ───────────────────────────────────────────

/// Where people's homes live on this OS.
pub fn homes_root() -> &'static Path {
    if cfg!(target_os = "macos") {
        Path::new("/Users")
    } else {
        Path::new("/home")
    }
}

/// Home folders under `root` that other users can read or enter (the
/// "other" bits; a job without the wall, or another local user, gets
/// them). `/Users/Shared` and dot entries aren't anyone's home.
pub fn open_homes_in(root: &Path) -> Vec<(PathBuf, u32)> {
    use std::os::unix::fs::PermissionsExt;
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else { return out };
    for e in rd.flatten() {
        let name = e.file_name();
        let n = name.to_string_lossy();
        if n.starts_with('.') || n == "Shared" || n == "Guest" {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
        if !m.is_dir() {
            continue;
        }
        let mode = m.permissions().mode() & 0o7777;
        if mode & 0o005 != 0 {
            out.push((e.path(), mode));
        }
    }
    out.sort();
    out
}

/// Root: make one home private (`chmod o-rwx` and `g-rwx`: only its
/// owner). Refuses anything that isn't a real directory directly under
/// [`homes_root`]-style `root`. Returns (old mode, new mode).
pub fn make_private(root: &Path, home: &Path) -> Result<(u32, u32), String> {
    let parent = home.parent().ok_or_else(|| format!("{} has no parent", home.display()))?;
    if parent != root || home.file_name().is_none() {
        return Err(format!("{} is not a home folder under {}", home.display(), root.display()));
    }
    let fd = open_root(home)?;
    let st = fstat(&fd).map_err(|e| format!("stat {}: {e}", home.display()))?;
    let old = mode_of(&st) & 0o7777;
    let new = old & 0o7700;
    // SAFETY: valid fd.
    if unsafe { libc::fchmod(fd.as_raw_fd(), new as libc::mode_t) } != 0 {
        return Err(format!("chmod {}: {}", home.display(), errno()));
    }
    Ok((old, new))
}

// ── probe: what can this process read, list, reach? ─────────────────

/// `k2-node wall-probe --read P --list D --connect HOST:PORT …`: one JSON
/// object, `"ok"` or the error for each. Never fails itself; the wall
/// tests run it inside the wall and assert on the answers.
pub fn probe(read: &[String], list: &[String], connect: &[String]) -> serde_json::Value {
    use std::io::Read;
    let mut r = serde_json::Map::new();
    for p in read {
        let v = match std::fs::File::open(p).and_then(|mut f| {
            let mut b = [0u8; 64];
            f.read(&mut b)
        }) {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("error: {e}"),
        };
        r.insert(p.clone(), v.into());
    }
    let mut l = serde_json::Map::new();
    for d in list {
        let v = match std::fs::read_dir(d) {
            Ok(rd) => format!("ok: {} entries", rd.count()),
            Err(e) => format!("error: {e}"),
        };
        l.insert(d.clone(), v.into());
    }
    let mut c = serde_json::Map::new();
    for a in connect {
        let v = match a.parse::<std::net::SocketAddr>() {
            Ok(sa) => match std::net::TcpStream::connect_timeout(&sa, std::time::Duration::from_secs(3)) {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("error: {e}"),
            },
            Err(e) => format!("error: bad address: {e}"),
        };
        c.insert(a.clone(), v.into());
    }
    // 0.46.14: its own loopback (a listener on 127.0.0.1 it connects to)
    // and the interfaces and addresses of its network namespace.
    let loopback = match std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr().map(|a| (l, a)))
    {
        Ok((_l, a)) => {
            match std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_secs(3)) {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("error: connect {a}: {e}"),
            }
        }
        Err(e) => format!("error: bind 127.0.0.1: {e}"),
    };
    let ifaddrs: Vec<String> = crate::admin::jobs::interface_addrs_named()
        .into_iter()
        .map(|(n, a, l)| format!("{n} {a}/{l}"))
        .collect();
    serde_json::json!({ "read": r, "list": l, "connect": c, "uid": unsafe { libc::geteuid() }, "loopback": loopback, "ifaddrs": ifaddrs })
}

#[cfg(test)]
mod tests {
    /// 0.46.17: on a working loopback the shim's check passes, fast.
    #[test]
    fn the_loopback_check_passes_on_a_working_loopback() {
        let t0 = std::time::Instant::now();
        super::loopback_check(super::LOOPBACK_CHECK_TIMEOUT, None).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(1), "{:?}", t0.elapsed());
    }

    /// GH#88 (0.46.20): with a port block in the job's env, the check
    /// listens only inside it (a node whose firewall lets loopback through
    /// only on the job port blocks refused every job when the check took
    /// an ephemeral port). Run inside a compute job, the test uses that
    /// job's own block, so the node's own firewall rules hold.
    #[test]
    fn the_loopback_check_listens_inside_the_jobs_port_block() {
        use k2_node_proto::env::{ENV_JOB_PORT_BASE, ENV_JOB_PORT_COUNT};
        let own = super::job_port_block(&[
            (ENV_JOB_PORT_BASE.to_string(), std::env::var(ENV_JOB_PORT_BASE).unwrap_or_default()),
            (ENV_JOB_PORT_COUNT.to_string(), std::env::var(ENV_JOB_PORT_COUNT).unwrap_or_default()),
        ]);
        let (base, count) = own.unwrap_or((29_900, 100));
        let env = vec![
            ("PATH".to_string(), "/bin".to_string()),
            (ENV_JOB_PORT_BASE.to_string(), base.to_string()),
            (ENV_JOB_PORT_COUNT.to_string(), count.to_string()),
        ];
        let block = super::job_port_block(&env);
        assert_eq!(block, Some((base, count)));
        let checked = super::loopback_check(super::LOOPBACK_CHECK_TIMEOUT, block).unwrap();
        assert!(!checked.is_empty());
        for a in &checked {
            assert!(a.ip().is_loopback(), "{a}");
            assert!((base..=base + (count - 1)).contains(&a.port()), "{a} is outside the job's block {base}+{count}");
        }
        // The top port first: a job's own server usually starts at the base.
        assert_eq!(checked[0].port(), base + count - 1, "{checked:?}");
        // The top port taken: the next one down.
        let busy = std::net::TcpListener::bind(("127.0.0.1", base + count - 1)).unwrap();
        let again = super::loopback_check(super::LOOPBACK_CHECK_TIMEOUT, block).unwrap();
        assert_eq!(again[0].port(), base + count - 2, "{again:?}");
        drop(busy);
    }

    /// The block as the node writes it, and what isn't one.
    #[test]
    fn a_job_port_block_is_read_only_when_it_makes_a_range() {
        let env = |b: &str, c: &str| vec![("K2_JOB_PORT_BASE".to_string(), b.to_string()), ("K2_JOB_PORT_COUNT".to_string(), c.to_string())];
        assert_eq!(super::job_port_block(&env("20300", "100")), Some((20300, 100)));
        assert_eq!(super::job_port_block(&env("65500", "36")), Some((65500, 36)), "up to 65535");
        assert_eq!(super::job_port_block(&env("65500", "37")), None, "past 65535");
        assert_eq!(super::job_port_block(&env("0", "100")), None);
        assert_eq!(super::job_port_block(&env("20300", "0")), None);
        assert_eq!(super::job_port_block(&env("x", "100")), None);
        assert_eq!(super::job_port_block(&[("K2_JOB_PORT_BASE".to_string(), "20300".to_string())]), None, "no count");
        assert_eq!(super::job_port_block(&[]), None, "no block: an ephemeral port");
    }

    /// GH#88: the shim records which of its own checks failed, so the node
    /// reports the end as the node's sandbox (`failed/node_selfcheck`),
    /// never as the job's exit 69; an end of the command itself has none.
    #[test]
    fn an_rc_file_says_which_shim_check_failed() {
        use k2_node_proto::frames::ExitInfo;
        let d = crate::util::temp_dir("rc-check");
        let p = d.join("rc.json");
        super::write_rc_check(&p, &ExitInfo { code: Some(i32::from(super::LOOPBACK_EXIT)), signal: None }, Some(super::CHECK_LOOPBACK)).unwrap();
        assert_eq!(super::read_rc(&p), Some(ExitInfo { code: Some(69), signal: None }), "the exit still reads as before");
        assert_eq!(super::read_rc_check(&p).as_deref(), Some("loopback"));
        super::write_rc(&p, &ExitInfo { code: Some(69), signal: None }).unwrap();
        assert_eq!(super::read_rc_check(&p), None, "the job's own exit 69 is the job's");
        assert!(!std::fs::read_to_string(&p).unwrap().contains("check"), "an older node reads the same file");
        std::fs::write(&p, r#"{"v":1,"check":"loopback"}"#).unwrap();
        assert_eq!(super::read_rc_check(&p), None, "no proven exit: nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 0.46.17: loopback whose packets are dropped (on nodes running k2-node 0.46.14: a
    /// `none` unit's `IPAddressDeny=any` with no localhost
    /// allow) fails the check within its timeout, saying the packets are
    /// dropped, instead of hanging. Modelled without privileges: a
    /// listener whose accept queue is full (backlog 0, one connection
    /// waiting), where Linux drops every further SYN as a filter does.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_loopback_that_drops_packets_fails_the_check_in_bounded_time() {
        use std::os::fd::AsRawFd;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // SAFETY: listen(2) again on our own listening socket: backlog 0.
        assert_eq!(unsafe { libc::listen(l.as_raw_fd(), 0) }, 0);
        let addr = l.local_addr().unwrap();
        let _waiting = std::net::TcpStream::connect(addr).unwrap();
        let t0 = std::time::Instant::now();
        let timeout = std::time::Duration::from_millis(600);
        let e = super::loopback_answers(&l, timeout).expect_err("a dropped handshake must fail the check");
        let took = t0.elapsed();
        assert!(took >= timeout && took < std::time::Duration::from_secs(3), "bounded by the timeout: {took:?}");
        assert!(e.contains(&format!("a connect to {addr}")) && e.contains("got no answer") && e.contains("loopback packets are dropped"), "{e}");
        // The job's message says what happened, that nothing ran, and what to do.
        let m = super::no_loopback(&e);
        assert!(m.starts_with("k2-node job-exec: this job's loopback doesn't work, so nothing was run: "), "{m}");
        assert!(m.contains("run it on another node, and tell the node's owner") && m.contains("0.46.17"), "{m}");
    }

    /// The check's own refusal for a connect that fails (not dropped).
    #[test]
    fn a_refused_loopback_connect_is_named() {
        // Reserved and refused while the guard lives: held to the end.
        let closed = crate::util::ClosedPort::new();
        let addr = closed.addr();
        let e = super::loopback_connect(addr, std::time::Duration::from_secs(2)).expect_err("nothing listens there");
        assert!(e.contains(&format!("a connect to {addr}")) && e.contains("failed"), "{e}");
    }

    /// GPU jobs S3: a GPU job's runtime dir is the job's own, 0700; a link
    /// or a file there is refused; a job without a GPU never gets one.
    #[test]
    fn a_gpu_job_gets_a_private_runtime_dir() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::util::temp_dir("xdg-run");
        let run = d.join("run");
        super::ensure_runtime_dir(&run).unwrap();
        assert_eq!(std::fs::metadata(&run).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::ensure_runtime_dir(&run).unwrap();
        assert_eq!(std::fs::metadata(&run).unwrap().permissions().mode() & 0o777, 0o700, "set back to 0700");
        let link = d.join("link");
        std::os::unix::fs::symlink(&run, &link).unwrap();
        assert!(super::ensure_runtime_dir(&link).is_err(), "a link is refused");
        std::fs::write(d.join("file"), b"x").unwrap();
        assert!(super::ensure_runtime_dir(&d.join("file")).is_err());
        let env = |gpu: bool| {
            move |k: &str| match k {
                "K2_GPU_RENDER" if gpu => Some("/dev/dri/renderD128".to_string()),
                "XDG_RUNTIME_DIR" => Some("/j/run".to_string()),
                _ => None,
            }
        };
        assert!(super::gpu_env_from(env(true)).contains(&("XDG_RUNTIME_DIR", "/j/run".to_string())));
        assert!(super::gpu_env_from(env(false)).is_empty(), "no GPU: the shim keeps no XDG_RUNTIME_DIR of its own");
    }

    use super::*;

    #[test]
    fn profile_denies_paths_and_keeps_loopback_for_network_none() {
        let p = seatbelt_profile(&[PathBuf::from("/nonexistent-k2/state"), PathBuf::from("/Users")], &[PathBuf::from("/var/run/k2-node-admin.sock")], true);
        assert!(p.starts_with("(version 1)\n(allow default)\n"));
        assert!(p.contains("(deny file-read* file-write* (subpath \"/nonexistent-k2/state\"))"), "{p}");
        assert!(p.contains("(deny file-read* file-write* (subpath \"/Users\"))"));
        if cfg!(target_os = "macos") {
            assert!(p.contains("(deny network-outbound (literal \"/private/var/run/k2-node-admin.sock\"))"), "macOS real path: {p}");
        }
        // Seatbelt takes the last match: loopback allows after the denies.
        let deny = p.find("(deny network-outbound (remote ip))").unwrap();
        let allow = p.find("(allow network-outbound (remote ip \"localhost:*\"))").unwrap();
        assert!(deny < allow);
        // Unix-socket denies must come before the loopback allow (a path
        // rule after it shadows loopback connects; found by hand on 27.0).
        assert!(p.find("mDNSResponder").unwrap() < allow);
        let full = seatbelt_profile(&[], &[], false);
        assert!(!full.contains("network"), "network = full adds no network rule");
    }

    fn tenant_profile(slot: u8, home: &str) -> String {
        let home = PathBuf::from(home);
        let tenants_root = PathBuf::from(format!("{}-t", home.display()));
        seatbelt_tenant_profile(&[], &[], NetworkMode::On, &SeatbeltTenant { slot, home, tenants_root, own_fork: None })
    }

    fn at(p: &str, line: &str) -> usize {
        p.find(line).unwrap_or_else(|| panic!("missing {line} in:\n{p}"))
    }

    /// Cache generations (BK-2): every server's profile denies the node
    /// home's `gens/`, and a tenant's also its own root's, after the allow
    /// of that root (Seatbelt takes the last match, so an earlier deny
    /// would do nothing), and no later rule opens it again.
    #[test]
    fn every_profile_denies_the_cache_generations_last() {
        let owner = tenant_profile(0, "/nonexistent-k2/k2node");
        let home_gens = "(deny file-read* file-write* (subpath \"/nonexistent-k2/k2node/gens\"))";
        at(&owner, home_gens);
        at(&owner, "(deny network-outbound (subpath \"/nonexistent-k2/k2node/gens\"))");
        let t = tenant_profile(3, "/nonexistent-k2/k2node");
        let own = at(&t, "(allow file-read* file-write* (subpath \"/nonexistent-k2/k2node-t/3\"))");
        let own_gens = at(&t, "(deny file-read* file-write* (subpath \"/nonexistent-k2/k2node-t/3/gens\"))");
        assert!(own < own_gens, "the deny comes after the allow of the tenant's root:\n{t}");
        assert!(at(&t, home_gens) > own);
        assert!(at(&t, "(allow network-outbound (subpath \"/nonexistent-k2/k2node-t/3\"))") < at(&t, "(deny network-outbound (subpath \"/nonexistent-k2/k2node-t/3/gens\"))"));
        for p in [&owner, &t] {
            let last_gens = p.rfind("/gens\"))").unwrap();
            assert!(!p[last_gens..].contains("(allow file-"), "nothing after the gens denies opens a file path:\n{p}");
        }
    }

    /// A tenant's job may stat the tenants root and the node home, exactly
    /// those two, metadata only; every other rule around them stays. A
    /// metadata allow before its deny would do nothing (Seatbelt takes the
    /// last match).
    #[test]
    fn a_tenants_profile_opens_only_the_two_parents_metadata() {
        let p = tenant_profile(1, "/nonexistent-k2/k2node");
        let lines: Vec<&str> = p.lines().filter(|l| l.contains("file-read-metadata")).collect();
        assert_eq!(
            lines,
            vec!["(allow file-read-metadata (literal \"/nonexistent-k2/k2node-t\"))", "(allow file-read-metadata (literal \"/nonexistent-k2/k2node\"))"],
            "{p}"
        );
        assert!(!p.contains("file-read-data"), "nothing may list either directory: {p}");
        let deny_root = at(&p, "(deny file-read* file-write* (subpath \"/nonexistent-k2/k2node-t\"))");
        let deny_home = at(&p, "(deny file-read* file-write* (subpath \"/nonexistent-k2/k2node\"))");
        let own = at(&p, "(allow file-read* file-write* (subpath \"/nonexistent-k2/k2node-t/1\"))");
        let tools = at(&p, "(allow file-read* (subpath \"/nonexistent-k2/k2node/toolchains\"))");
        assert!(deny_root < own && deny_home < tools, "{p}");
        assert!(deny_root < at(&p, lines[0]) && deny_home < at(&p, lines[1]), "the metadata allows come after their denies: {p}");
        // No other rule opens either directory or a neighbour.
        let allows: Vec<&str> = p.lines().filter(|l| l.starts_with("(allow file-")).collect();
        assert_eq!(allows.len(), 4, "own root, toolchains, two metadata lines: {p}");
        assert!(!p.contains("(allow file-write"), "no write-only allow: {p}");
    }

    /// Seatbelt matches real paths: `/var/k2node` is `/private/var/k2node`
    /// on a Mac, or the literal never matches and the fix does nothing.
    #[test]
    fn a_tenants_metadata_allows_use_the_real_path() {
        let p = tenant_profile(1, "/var/nonexistent-k2node");
        let top = if cfg!(target_os = "macos") { "/private/var" } else { "/var" };
        assert!(p.contains(&format!("(allow file-read-metadata (literal \"{top}/nonexistent-k2node-t\"))")), "{p}");
        assert!(p.contains(&format!("(allow file-read-metadata (literal \"{top}/nonexistent-k2node\"))")), "{p}");
    }

    /// prd-compute-mac-no-lan-v1 §5.3 (goldens): `none` keeps the DNS denies
    /// and loopback, and closes the whole proxy pool (connect and bind);
    /// `no-lan` is the same plus its own proxy's port, allowed last; `on`
    /// only can't bind a pool port.
    #[test]
    fn network_modes_close_the_proxy_pool_but_a_no_lan_jobs_own_port() {
        let who = |slot| SeatbeltTenant { slot, home: PathBuf::from("/nonexistent-k2/k2node"), tenants_root: PathBuf::from("/nonexistent-k2/k2node-t"), own_fork: None };
        let tail = |p: &str, n: usize| p.lines().rev().take(n).collect::<Vec<_>>().into_iter().rev().map(str::to_string).collect::<Vec<_>>();
        let pool = crate::egress::pool_ports().count();
        let none_rules = [
            "(deny mach-lookup (global-name \"com.apple.dnssd.service\"))",
            "(deny network-outbound (literal \"/private/var/run/mDNSResponder\"))",
            "(deny network-outbound (remote ip))",
            "(deny network-bind (local ip))",
            "(deny network-inbound (local ip))",
            "(allow network-outbound (remote ip \"localhost:*\"))",
            "(allow network-bind (local ip \"localhost:*\"))",
            "(allow network-inbound (local ip \"localhost:*\"))",
            "(deny network-outbound (remote ip \"localhost:19880\"))",
            "(deny network-bind (local ip \"localhost:19880\"))",
        ];
        for slot in [0u8, 2] {
            let none = seatbelt_tenant_profile(&[], &[], NetworkMode::None, &who(slot));
            let start = at(&none, none_rules[0]);
            let block: Vec<&str> = none[start..].lines().take(none_rules.len()).collect();
            assert_eq!(block, none_rules, "slot {slot}");
            assert_eq!(tail(&none, 2), vec!["(deny network-outbound (remote ip \"localhost:19999\"))", "(deny network-bind (local ip \"localhost:19999\"))"]);
            assert_eq!(none.matches("(deny network-outbound (remote ip \"localhost:").count(), pool);
            assert_eq!(none.matches("(deny network-bind (local ip \"localhost:").count(), pool);
            assert!(!none.contains("(allow network-outbound (remote ip \"localhost:19"), "no pool port is open under none");

            let nl = seatbelt_tenant_profile(&[], &[], NetworkMode::NoLanProxy { own_port: 19883 }, &who(slot));
            assert_eq!(nl, format!("{none}(allow network-outbound (remote ip \"localhost:19883\"))\n"), "none + its own proxy, allowed last");
            assert!(nl.contains("com.apple.dnssd.service"), "DNS stays denied: the proxy resolves");
            let own_deny = at(&nl, "(deny network-outbound (remote ip \"localhost:19883\"))");
            assert!(own_deny < at(&nl, "(allow network-outbound (remote ip \"localhost:19883\"))"), "its own port's allow comes after the pool deny");
            assert!(nl.contains("(deny network-bind (local ip \"localhost:19883\"))"), "it may connect to its proxy, never bind its port");

            let on = seatbelt_tenant_profile(&[], &[], NetworkMode::On, &who(slot));
            assert!(!on.contains("(deny network-outbound (remote ip") && !on.contains("dnssd") && !on.contains("localhost:*"), "on keeps the network: {on}");
            assert_eq!(on.matches("(deny network-bind (local ip \"localhost:").count(), pool, "but squats no proxy port");
            assert_eq!(tail(&on, 1), vec!["(deny network-bind (local ip \"localhost:19999\"))"]);
        }
    }

    /// The owner's jobs never go through the tenants root, so it stays
    /// closed to them, metadata too.
    #[test]
    fn the_owners_profile_opens_no_metadata() {
        let p = tenant_profile(k2_node_proto::share::OWNER_SLOT, "/nonexistent-k2/k2node");
        assert!(p.contains("(deny file-read* file-write* (subpath \"/nonexistent-k2/k2node-t\"))"), "{p}");
        assert!(!p.contains("file-read-metadata"), "{p}");
    }

    #[test]
    fn profile_strings_are_escaped() {
        let p = seatbelt_profile(&[PathBuf::from("/a\"b\\c\nd")], &[], false);
        assert!(p.contains("(subpath \"/a\\\"b\\\\cd\")"), "{p}");
    }

    #[test]
    fn wall_labels_and_network() {
        assert_eq!(Wall::Seatbelt.label(), "seatbelt");
        assert_eq!(Wall::JobUser { user: "k2job".into() }.label(), "job_user");
        let none = Wall::None { why: "x".into() };
        assert_eq!(none.label(), "none");
        assert!(!none.network_none() && !none.is_walled());
        assert!(Wall::Seatbelt.network_none());
    }

    #[test]
    fn exec_spec_round_trips_and_is_group_readable() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::util::temp_dir("exec-spec");
        let s = ExecSpec { argv: vec!["cargo".into(), "test".into(), "$HOME".into()], env: vec![("PATH".into(), "/bin".into())], cwd: d.clone(), stdin_env: false, rc_file: None };
        let p = write_exec_spec(&d, &s).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o640);
        let back: ExecSpec = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(back, s, "argv is opaque: no $ or % expansion anywhere");
        // Without an rc file the spec is 0.46.13's bytes (an older shim
        // reads it); with one, an older shim ignores the field and execs.
        assert!(!String::from_utf8(std::fs::read(&p).unwrap()).unwrap().contains("rc_file"));
        let with = ExecSpec { rc_file: Some(d.join(EXEC_RC)), ..s };
        let old: serde_json::Value = serde_json::to_value(&with).unwrap();
        assert_eq!(old["rc_file"], serde_json::json!(d.join(EXEC_RC)));
    }

    #[test]
    fn job_exec_reports_a_bad_spec_and_deletes_it() {
        let d = crate::util::temp_dir("exec-bad");
        let p = d.join(EXEC_SPEC);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{not json").unwrap();
        let ShimEnd::Failed(e) = job_exec(&p) else { panic!("a bad spec runs nothing") };
        assert!(e.starts_with("k2-node job-exec:"), "{e}");
        assert!(!p.exists(), "read once, then gone");
        // Read once: the same unit started again (a restart from outside
        // k2-node) finds no spec and says so, not "command not found".
        let ShimEnd::Gone(e) = job_exec(&p) else { panic!("a second start runs nothing") };
        assert!(e.contains("this job's folder is gone") && e.contains("restarted outside k2-node") && e.contains("Nothing was run"), "{e}");
        let ShimEnd::Gone(e) = job_exec(&d.join("missing.json")) else { panic!("a missing spec runs nothing") };
        assert!(e.contains("missing.json"), "{e}");
        // Any other read error is still a plain failure.
        let ShimEnd::Failed(e) = job_exec(&d) else { panic!("a folder isn't a spec") };
        assert!(e.contains("read"), "{e}");
    }

    /// 0.46.18 (jobs 9f22e22f, e1f2a581): a missing working folder is
    /// named as such, never as "run bash: No such file or directory", and
    /// nothing runs; a program that isn't on the job's PATH says which PATH.
    #[test]
    fn job_exec_names_a_missing_working_folder_or_program() {
        let d = crate::util::temp_dir("exec-cwd");
        let gone = d.join("src");
        for argv0 in ["/bin/sh", "sh"] {
            let s = ExecSpec {
                argv: vec![argv0.into(), "-c".into(), "exit 0".into()],
                env: vec![("PATH".into(), "/usr/bin:/bin".into())],
                cwd: gone.clone(),
                stdin_env: false,
                rc_file: Some(d.join(EXEC_RC)),
            };
            let p = write_exec_spec(&d, &s).unwrap();
            let ShimEnd::Failed(e) = job_exec(&p) else { panic!("nothing runs without its working folder") };
            assert_eq!(e, format!("k2-node job-exec: working folder {} is missing", gone.display()), "{argv0}");
            assert_eq!(read_rc(&d.join(EXEC_RC)), Some(k2_node_proto::frames::ExitInfo { code: Some(127), signal: None }), "recorded like a failed spawn");
            let _ = std::fs::remove_file(d.join(EXEC_RC));
        }
        let s = ExecSpec { argv: vec!["k2-no-such-tool".into()], env: vec![("PATH".into(), "/nowhere".into())], cwd: d.clone(), stdin_env: false, rc_file: None };
        let p = write_exec_spec(&d, &s).unwrap();
        let ShimEnd::Failed(e) = job_exec(&p) else { panic!("nothing to run") };
        assert_eq!(e, "k2-node job-exec: program k2-no-such-tool not found on PATH=/nowhere");
    }

    /// The rc file proves an exit only when it says exactly one of a code
    /// or a signal, and is a plain small file (never a link): anything
    /// else is no proof, never a default 0.
    #[test]
    fn an_rc_file_proves_an_exit_only_when_it_says_one() {
        use k2_node_proto::frames::ExitInfo;
        let d = crate::util::temp_dir("exec-rc");
        let p = d.join("rc.json");
        assert_eq!(read_rc(&p), None, "no file: unknown");
        write_rc(&p, &ExitInfo { code: Some(0), signal: None }).unwrap();
        assert_eq!(read_rc(&p), Some(ExitInfo { code: Some(0), signal: None }));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), r#"{"v":1,"code":0}"#, "the format the adopter reads");
        write_rc(&p, &ExitInfo { code: None, signal: Some(15) }).unwrap();
        assert_eq!(read_rc(&p), Some(ExitInfo { code: None, signal: Some(15) }));
        for bad in [r#"{"v":1}"#, r#"{"v":1,"code":0,"signal":9}"#, "", "{", r#"{"v":1,"code":"0"}"#] {
            std::fs::write(&p, bad).unwrap();
            assert_eq!(read_rc(&p), None, "{bad:?} proves nothing");
        }
        std::fs::write(&p, "x".repeat(MAX_RC_BYTES as usize + 1)).unwrap();
        assert_eq!(read_rc(&p), None, "too large");
        let real = d.join("real.json");
        write_rc(&real, &ExitInfo { code: Some(0), signal: None }).unwrap();
        let link = d.join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(read_rc(&link), None, "a link is never followed");
    }

    #[test]
    fn share_with_jobs_adds_group_bits_and_never_follows_links() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::util::temp_dir("share");
        let outside = d.join("outside.pem");
        std::fs::write(&outside, "secret").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).unwrap();
        let t = d.join("tree");
        std::fs::create_dir_all(t.join("a/b")).unwrap();
        std::fs::write(t.join("a/f.rs"), "x").unwrap();
        std::fs::set_permissions(t.join("a/f.rs"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(t.join("a/run.sh"), "x").unwrap();
        std::fs::set_permissions(t.join("a/run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // Every fixture mode explicit: the test's umask (0002 in a walled
        // K2 Compute job) must not pre-share anything.
        for dir in [t.clone(), t.join("a"), t.join("a/b")] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::os::unix::fs::symlink(&outside, t.join("a/link.pem")).unwrap();
        let s = share_with_jobs(&t).unwrap();
        assert_eq!(s, WalkStats { changed: 5, skipped: 0 }, "tree, a, a/b, f.rs, run.sh; the link is not touched");
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&t), 0o775);
        assert_eq!(mode(&t.join("a")), 0o775);
        assert_eq!(mode(&t.join("a/f.rs")), 0o664);
        assert_eq!(mode(&t.join("a/run.sh")), 0o775);
        assert_eq!(mode(&t.join("a/b")), 0o775);
        assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o600, "a planted symlink never widens its target");
    }

    #[test]
    fn reclaim_walks_without_following_links() {
        // As a normal user, chown to our own ids is allowed: the walk
        // must visit everything, fix dir modes, and leave link targets.
        use std::os::unix::fs::PermissionsExt;
        let d = crate::util::temp_dir("reclaim");
        let outside = d.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o500)).unwrap();
        let t = d.join("tree");
        std::fs::create_dir_all(t.join("x/y")).unwrap();
        std::fs::write(t.join("x/y/f"), "1").unwrap();
        std::fs::set_permissions(t.join("x/y"), std::fs::Permissions::from_mode(0o500)).unwrap();
        std::os::unix::fs::symlink(&outside, t.join("x/out")).unwrap();
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let s = reclaim(&t, uid, gid).unwrap();
        assert!(s.changed >= 5, "{s:?}");
        assert_eq!(std::fs::metadata(t.join("x/y")).unwrap().permissions().mode() & 0o700, 0o700, "dirs get u+rwx back");
        assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o500, "the link's target is untouched");
        std::fs::remove_dir_all(&t).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// H2: a link anywhere on the way to a reclaim root (not only its last
    /// component) fails the open: the race that swapped `cache/x` for a
    /// link to `/` can't move root's chown. A hard-linked file is never
    /// chowned. Root's own links in root's dirs still resolve (macOS /var).
    #[test]
    fn reclaim_never_follows_a_link_on_the_way() {
        use std::os::unix::fs::MetadataExt;
        let d = crate::util::temp_dir("reclaim-race");
        let real = d.join("real");
        std::fs::create_dir_all(real.join("etc")).unwrap();
        std::os::unix::fs::symlink(&real, d.join("x")).unwrap();
        // The planted link is the node user's (as root here, say so).
        if unsafe { libc::geteuid() } == 0 {
            std::os::unix::fs::lchown(d.join("x"), Some(65534), Some(65534)).unwrap();
        }
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let e = reclaim(&d.join("x/etc"), uid, gid).unwrap_err();
        assert!(e.contains("a link not root's own") || e.contains("Too many levels") || e.contains("not a directory"), "{e}");
        assert!(open_dir_path(&d.join("x")).is_err(), "the last component too");
        assert!(open_dir_path(&real.join("etc")).is_ok());
        assert!(open_dir_path(Path::new("relative/path")).is_err());
        assert!(open_dir_path(&real.join("../real")).is_err(), "no `..` on the way");
        // The system's own links (root's, in root's dirs) still resolve.
        let tmp = std::env::temp_dir();
        let via = open_dir_path(&tmp).unwrap();
        assert_eq!(fstat(&via).unwrap().st_ino as u64, std::fs::metadata(&tmp).unwrap().ino());
        // Hard links are skipped.
        let t = d.join("tree");
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(d.join("victim"), "v").unwrap();
        std::fs::hard_link(d.join("victim"), t.join("hl")).unwrap();
        let s = reclaim(&t, uid, gid).unwrap();
        assert!(s.skipped >= 1, "{s:?}");
    }

    /// A walk needs only search permission on the directories on its way
    /// (K2 Compute's job wall: the job's temp dir sits under the node's
    /// state dir, which the job user may enter but not list). The test
    /// builds that shape in its own temp dir: an ancestor this user may
    /// enter (`--x`) but not read; the walk still opens the directory past
    /// it, reads it and changes modes in it, and a link planted past the
    /// unreadable ancestor is still refused. (Linux: `O_PATH`.)
    #[cfg(target_os = "linux")]
    #[test]
    fn walks_pass_an_ancestor_they_may_enter_but_not_list() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::util::temp_dir("search-only");
        let gate = d.join("gate");
        let inner = gate.join("inner");
        std::fs::create_dir_all(inner.join("sub")).unwrap();
        std::fs::set_permissions(inner.join("sub"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(inner.join("f"), "x").unwrap();
        std::os::unix::fs::symlink(&inner, gate.join("alias")).unwrap();
        // As root the test made the link itself, so it IS root's own: give
        // it to another user, as a link a job planted would be.
        // SAFETY: no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            std::os::unix::fs::lchown(gate.join("alias"), Some(65534), Some(65534)).unwrap();
        }
        std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o111)).unwrap();
        // SAFETY: no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            assert!(std::fs::read_dir(&gate).is_err(), "the fixture: this user can't list {}", gate.display());
        }
        let fd = open_dir_path(&inner).expect("through a search-only ancestor");
        let mut got: Vec<String> = names(&fd).unwrap().iter().map(|n| n.to_string_lossy().into_owned()).collect();
        got.sort();
        assert_eq!(got, vec!["f", "sub"], "the directory the walk ends at is opened readable");
        let s = share_with_jobs(&inner).unwrap();
        assert!(s.changed >= 1, "{s:?}");
        assert_eq!(std::fs::metadata(inner.join("sub")).unwrap().permissions().mode() & 0o770, 0o770);
        let e = open_dir_path(&gate.join("alias/sub")).map(|_| ()).unwrap_err();
        assert!(e.contains("a link not root's own"), "{e}");
        std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn open_homes_and_make_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::util::temp_dir("homes");
        for (n, m) in [("open", 0o755), ("enter", 0o711), ("closed", 0o700), ("group", 0o750), ("Shared", 0o777)] {
            std::fs::create_dir_all(root.join(n)).unwrap();
            std::fs::set_permissions(root.join(n), std::fs::Permissions::from_mode(m)).unwrap();
        }
        std::os::unix::fs::symlink(root.join("open"), root.join("alias")).unwrap();
        let open: Vec<String> = open_homes_in(&root).iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(open, vec!["enter", "open"], "other-readable or enterable; never Shared or a link");
        assert_eq!(make_private(&root, &root.join("open")).unwrap(), (0o755, 0o700));
        assert_eq!(std::fs::metadata(root.join("open")).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(make_private(&root, &root.join("alias")).is_err(), "never through a symlink");
        assert!(make_private(&root, Path::new("/etc")).is_err(), "only homes under the root");
        assert!(make_private(&root, &root.join("open/sub")).is_err());
    }

    #[test]
    fn probe_reports_reads_lists_and_connects() {
        let d = crate::util::temp_dir("probe");
        std::fs::write(d.join("f"), "x").unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let f = d.join("f").display().to_string();
        let missing = d.join("nope").display().to_string();
        let v = probe(&[f.clone(), missing.clone()], &[d.display().to_string()], std::slice::from_ref(&addr));
        assert_eq!(v["read"][&f], "ok");
        assert!(v["read"][&missing].as_str().unwrap().starts_with("error:"));
        assert_eq!(v["list"][&d.display().to_string()], "ok: 1 entries");
        assert_eq!(v["connect"][&addr], "ok");
        // 0.46.14: its own loopback, and the namespace's interfaces.
        assert_eq!(v["loopback"], "ok");
        let ifs: Vec<&str> = v["ifaddrs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert!(ifs.iter().any(|x| x.ends_with(" 127.0.0.1/8")), "{ifs:?}");
    }
}

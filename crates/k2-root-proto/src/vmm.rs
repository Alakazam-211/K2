//! The microVM worker's launch: what the daemon sends the setuid
//! `k2-vmm-worker` on its launch socket, the worker's fixed paths and cell
//! uid range, and the checks that need no system access (so their tests
//! run anywhere).
//!
//! The daemon makes a socketpair per launch and starts the worker with
//! `--launch-fd <n>`, the only argument. The worker takes nothing from its
//! argv or its environment: it checks that the socket was made by the
//! daemon unit's main process (`admit_launch`, over the same `daemon.toml`
//! and systemd lookup the root helper uses), then reads one request from
//! it (`decode`). The system side (the socket's peer, the folder walk, the
//! uid lease) is `k2-daemon/src/vmm_launch.rs`.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::caller::{match_main_pid, DaemonEntry, SystemdQuery};

/// The K2 home folder's name under the daemon user's home (`.k2`).
pub use k2_brand::machine::HOME_DIR_NAME as K2_HOME_DIR_NAME;

/// The first bytes of every request.
pub const REQUEST_HEADER: &[u8] = b"k2-vmm-request 1\n";
/// Largest request (header included).
pub const REQUEST_MAX: usize = 1 << 20;
/// The worker's one argument: `--launch-fd <n>`.
pub const LAUNCH_FD_FLAG: &str = "--launch-fd";

/// Root-owned worker settings (guest image, guest init, tmpfs inodes).
/// Absent means the built-in defaults.
pub const CONFIG_PATH: &str = "/etc/k2-vmm-worker.toml";
pub const CONFIG_MAX: usize = 4096;

/// The worker's lease folder is `<LEASE_PARENT>/<LEASE_DIR>` (root 0700),
/// one `uid-<n>.lease` per cell uid, locked for the cell's life.
pub const LEASE_PARENT: &str = "/run";
pub const LEASE_DIR: &str = "k2-vmm-worker";

/// The daemon's cell uid pool: `[CELL_UID_BASE, CELL_UID_BASE + CELL_UID_COUNT)`.
pub const CELL_UID_BASE: u32 = 60000;
pub const CELL_UID_COUNT: u32 = 128;

/// The worker's whole environment after it clears the caller's.
pub const LIBKRUN_LIBDIR: &str = "/usr/local/lib64";
pub const WORKER_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

pub const GUEST_BASE_DEFAULT: &str = "/opt/k2/guest-base";
pub const GUEST_INIT_DEFAULT: &str = "/usr/local/bin/k2-guest-init";
pub const TMPFS_INODES_DEFAULT: u64 = 1_048_576;

// Bounds on every request field. One arg or env value is at most what
// Linux exec takes for one string (MAX_ARG_STRLEN, 128 KiB); the whole
// request is at most REQUEST_MAX.
pub const VCPUS_MAX: u32 = 64;
pub const RAM_MIB_MIN: u32 = 256;
pub const RAM_MIB_MAX: u32 = 256 * 1024;
pub const GEOMETRY_MAX: u16 = 4096;
pub const SESSION_ID_MAX: usize = 128;
pub const PATH_MAX: usize = 4096;
pub const ARGS_MAX: usize = 1024;
pub const ARG_MAX: usize = 128 * 1024;
pub const ENV_MAX: usize = 1024;
pub const ENV_KEY_MAX: usize = 256;
pub const ENV_VALUE_MAX: usize = 128 * 1024;
pub const TMPFS_INODES_MAX: u64 = 1 << 26;

/// One launch, as the daemon sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub vcpus: u32,
    pub ram_mib: u32,
    pub cols: u16,
    pub rows: u16,
    pub drain_on_exit: bool,
    /// Names the jail root and the cgroup leaf: `[A-Za-z0-9._-]`, not `.`/`..`.
    pub session_id: String,
    /// The drop uid, from the daemon's pool.
    pub cell_uid: u32,
    /// The single read-write workspace (an ephemeral cell or a cockpit
    /// workspace). Never together with `mirror`.
    pub workspace_root: Option<PathBuf>,
    pub mirror: Option<Mirror>,
    /// The cell's hook socket on the host.
    pub cell_socket: Option<PathBuf>,
    /// The guest's working folder (a guest path).
    pub cwd: Option<PathBuf>,
    pub program: String,
    pub args: Vec<String>,
    pub guest_env: Vec<(String, String)>,
}

/// A workspace-scoped session's mounts (host source paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mirror {
    pub workspace_ro: PathBuf,
    pub sandbox_home_rw: PathBuf,
    pub work_rw: PathBuf,
    /// The in-cell HOME: the daemon user's home.
    pub home: PathBuf,
    pub canonical_memory_ro: Option<PathBuf>,
}

/// The request as the bytes the daemon writes. Fails on a path that isn't
/// UTF-8, or a request over its bounds.
pub fn encode(req: &Request) -> Result<Vec<u8>, String> {
    req.check()?;
    let mut out = REQUEST_HEADER.to_vec();
    out.extend(serde_json::to_vec(req).map_err(|e| format!("the launch request does not serialize: {e}"))?);
    if out.len() > REQUEST_MAX {
        return Err("the launch request is too large".into());
    }
    Ok(out)
}

/// Parse and bound-check what the worker read from its launch socket.
pub fn decode(bytes: &[u8]) -> Result<Request, String> {
    if bytes.len() > REQUEST_MAX {
        return Err("the launch request is too large".into());
    }
    let body = bytes
        .strip_prefix(REQUEST_HEADER)
        .ok_or("the launch request has no request header")?;
    let req: Request =
        serde_json::from_slice(body).map_err(|e| format!("the launch request is unreadable: {e}"))?;
    req.check()?;
    Ok(req)
}

impl Request {
    /// Every field within its bounds.
    pub fn check(&self) -> Result<(), String> {
        if self.vcpus == 0 || self.vcpus > VCPUS_MAX {
            return Err(format!("vcpus must be 1..={VCPUS_MAX}"));
        }
        if self.ram_mib < RAM_MIB_MIN || self.ram_mib > RAM_MIB_MAX {
            return Err(format!("ram_mib must be {RAM_MIB_MIN}..={RAM_MIB_MAX}"));
        }
        if self.cols > GEOMETRY_MAX || self.rows > GEOMETRY_MAX {
            return Err(format!("cols and rows must be at most {GEOMETRY_MAX}"));
        }
        session_id_ok(&self.session_id)?;
        if let Some(p) = &self.workspace_root {
            plain_absolute(p, "workspace_root")?;
        }
        if let Some(m) = &self.mirror {
            if self.workspace_root.is_some() {
                return Err("workspace_root and mirror are mutually exclusive".into());
            }
            plain_absolute(&m.workspace_ro, "mirror.workspace_ro")?;
            plain_absolute(&m.sandbox_home_rw, "mirror.sandbox_home_rw")?;
            plain_absolute(&m.work_rw, "mirror.work_rw")?;
            plain_absolute(&m.home, "mirror.home")?;
            if let Some(mem) = &m.canonical_memory_ro {
                plain_absolute(mem, "mirror.canonical_memory_ro")?;
            }
        }
        if let Some(p) = &self.cell_socket {
            plain_absolute(p, "cell_socket")?;
        }
        if let Some(p) = &self.cwd {
            plain_absolute(p, "cwd")?;
        }
        if self.program.is_empty() || self.program.len() > PATH_MAX || self.program.contains('\0') {
            return Err(format!("program must be 1..={PATH_MAX} bytes, no NUL"));
        }
        if self.args.len() > ARGS_MAX {
            return Err(format!("at most {ARGS_MAX} args"));
        }
        if self.args.iter().any(|a| a.len() > ARG_MAX || a.contains('\0')) {
            return Err(format!("each arg at most {ARG_MAX} bytes, no NUL"));
        }
        if self.guest_env.len() > ENV_MAX {
            return Err(format!("at most {ENV_MAX} guest env entries"));
        }
        for (k, v) in &self.guest_env {
            if k.is_empty() || k.len() > ENV_KEY_MAX || k.contains('=') || k.contains('\0') {
                return Err(format!("a guest env name must be 1..={ENV_KEY_MAX} bytes, no '=' or NUL"));
            }
            if v.len() > ENV_VALUE_MAX || v.contains('\0') {
                return Err(format!("a guest env value must be at most {ENV_VALUE_MAX} bytes, no NUL"));
            }
        }
        Ok(())
    }
}

fn session_id_ok(sid: &str) -> Result<(), String> {
    if sid.is_empty()
        || sid.len() > SESSION_ID_MAX
        || sid == "."
        || sid == ".."
        || !sid.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("session_id must be 1..={SESSION_ID_MAX} of [A-Za-z0-9._-], not . or .."));
    }
    Ok(())
}

/// Absolute, at most `PATH_MAX` bytes, no NUL, and only plain parts (no
/// `.` or `..`, no empty part).
fn plain_absolute(p: &Path, label: &str) -> Result<(), String> {
    let s = p.as_os_str();
    let refuse = || format!("{label} must be an absolute path of plain parts (no '.', '..' or '//'), at most {PATH_MAX} bytes");
    if s.len() > PATH_MAX || s.is_empty() {
        return Err(refuse());
    }
    let bytes = s.as_encoded_bytes();
    if bytes[0] != b'/' || bytes.contains(&0) || bytes.windows(2).any(|w| w == b"//") {
        return Err(refuse());
    }
    // `components` drops `.` parts silently, so look at the raw parts.
    if bytes.split(|b| *b == b'/').skip(1).any(|part| part == b"." || part == b"..") {
        return Err(refuse());
    }
    Ok(())
}

/// The cell uid is in the daemon's pool. The pool never meets the compute
/// tenants' uid range (k2-daemon's `cell_uid_pool` tests pin that).
pub fn check_cell_uid(uid: u32) -> Result<(), String> {
    let pool = CELL_UID_BASE..CELL_UID_BASE + CELL_UID_COUNT;
    if !pool.contains(&uid) {
        return Err(format!(
            "cell uid {uid} is outside the cell pool {}..{}",
            pool.start, pool.end
        ));
    }
    Ok(())
}

/// The plain parts of `p` below `base`, or `None` when `p` isn't strictly
/// under it.
fn below<'a>(p: &'a Path, base: &Path) -> Option<Vec<&'a OsStr>> {
    let rest = p.strip_prefix(base).ok()?;
    let parts: Vec<&OsStr> = rest
        .components()
        .map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect::<Option<_>>()?;
    (!parts.is_empty()).then_some(parts)
}

/// A one-part name the daemon made: not empty, not a dot name.
fn plain_name(n: &OsStr) -> bool {
    let b = n.as_encoded_bytes();
    !b.is_empty() && b.len() <= 255 && b[0] != b'.'
}

/// A workspace: strictly under the daemon user's home `home`, and not in or
/// under a dot folder directly under it (`.ssh`, `.config`, `.k2`, ...).
fn workspace_ok(p: &Path, home: &Path) -> bool {
    below(p, home).is_some_and(|parts| plain_name(parts[0]))
}

fn shape(p: &Path, base: &Path, want: &[Option<&str>]) -> bool {
    below(p, base).is_some_and(|parts| {
        parts.len() == want.len()
            && parts.iter().zip(want).all(|(got, w)| match w {
                Some(fixed) => *got == OsStr::new(fixed),
                None => plain_name(got),
            })
    })
}

/// The daemon user's home from the passwd database: a plain absolute path
/// at least two parts deep (never `/`, never relative, no `.`/`..`/`//`).
pub fn check_daemon_home(home: &Path) -> Result<(), String> {
    plain_absolute(home, "the daemon user's home")?;
    let parts = home.components().filter(|c| matches!(c, Component::Normal(_))).count();
    if parts < 2 {
        return Err(format!("the daemon user's home {} must be at least two folders deep", home.display()));
    }
    Ok(())
}

/// Every host path in `req` has the one shape the daemon makes for it.
/// `home` is the daemon user's home from the passwd database; the K2 home
/// is `home/<home_dir_name>`.
pub fn check_shapes(req: &Request, home: &Path, home_dir_name: &str) -> Result<(), String> {
    check_daemon_home(home)?;
    let k2 = home.join(home_dir_name);
    let refuse = |label: &str, p: &Path| -> Result<(), String> { Err(format!("{label} {} is not a path the daemon makes", p.display())) };
    if let Some(ws) = &req.workspace_root {
        let ephemeral = shape(ws, &k2, &[Some("sandbox-sessions"), None]);
        if !ephemeral && !workspace_ok(ws, home) {
            return refuse("workspace_root", ws);
        }
    }
    if let Some(m) = &req.mirror {
        if !workspace_ok(&m.workspace_ro, home) {
            return refuse("mirror.workspace_ro", &m.workspace_ro);
        }
        if !shape(&m.sandbox_home_rw, &k2, &[Some("sandbox-homes"), None, Some(".claude")]) {
            return refuse("mirror.sandbox_home_rw", &m.sandbox_home_rw);
        }
        if !shape(&m.work_rw, &k2, &[Some("sandbox-overlays"), None, None, Some("work-scratch")]) {
            return refuse("mirror.work_rw", &m.work_rw);
        }
        if m.home != home {
            return refuse("mirror.home", &m.home);
        }
        if let Some(mem) = &m.canonical_memory_ro {
            if !shape(mem, home, &[Some(".claude"), Some("projects"), None, Some("memory")]) {
                return refuse("mirror.canonical_memory_ro", mem);
            }
        }
    }
    if let Some(sock) = &req.cell_socket {
        let name = format!("{}.sock", req.session_id);
        if !shape(sock, &k2, &[Some("run"), Some("cells"), Some(name.as_str())]) {
            return refuse("cell_socket", sock);
        }
    }
    Ok(())
}

/// The launch socket was made by a system-scope daemon unit's main process,
/// and the worker's real uid is that daemon's user. `peer_pid`/`peer_uid`
/// are the socket's `SO_PEERCRED`. A user-scope daemon is never accepted:
/// its user controls the manager that answers for it.
pub fn admit_launch(
    q: &dyn SystemdQuery,
    daemons: &[DaemonEntry],
    real_uid: u32,
    peer_pid: i32,
    peer_uid: u32,
) -> Result<DaemonEntry, String> {
    let system: Vec<DaemonEntry> = daemons.iter().filter(|d| d.scope == "system").cloned().collect();
    if system.is_empty() {
        return Err("daemon.toml names no system-scope daemon".into());
    }
    if !system.iter().any(|d| q.uid_of_user(&d.user) == Some(real_uid)) {
        return Err(format!("real uid {real_uid} is not a daemon user"));
    }
    if peer_uid != real_uid {
        return Err(format!("the launch socket was made by uid {peer_uid}, not the caller's daemon"));
    }
    match match_main_pid(q, &system, peer_pid, peer_uid) {
        Ok(d) => Ok(d.clone()),
        Err("caller is not the daemon unit's main process") => Err(format!(
            "the launch socket was made by pid {peer_pid}, which is not the daemon unit's main process \
             (a hand-off in progress, or not the daemon)"
        )),
        Err(e) => Err(e.into()),
    }
}

/// The root-owned worker settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The guest image folder (the overlay's lower folder).
    pub guest_base: PathBuf,
    /// The guest's init wrapper (a guest path), or `None` to exec the
    /// program directly.
    pub guest_init: Option<String>,
    pub tmpfs_inodes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            guest_base: PathBuf::from(GUEST_BASE_DEFAULT),
            guest_init: Some(GUEST_INIT_DEFAULT.to_string()),
            tmpfs_inodes: TMPFS_INODES_DEFAULT,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsToml {
    guest_base: Option<PathBuf>,
    guest_init: Option<String>,
    tmpfs_inodes: Option<u64>,
}

/// Parse `/etc/k2-vmm-worker.toml`. A key left out keeps its default;
/// `guest_init = ""` execs the program directly.
pub fn parse_settings(text: &str) -> Result<Settings, String> {
    let t: SettingsToml = toml::from_str(text).map_err(|e| format!("worker settings unreadable: {e}"))?;
    let mut s = Settings::default();
    if let Some(base) = t.guest_base {
        plain_absolute(&base, "guest_base")?;
        s.guest_base = base;
    }
    if let Some(init) = t.guest_init {
        if init.is_empty() {
            s.guest_init = None;
        } else {
            plain_absolute(Path::new(&init), "guest_init")?;
            s.guest_init = Some(init);
        }
    }
    if let Some(n) = t.tmpfs_inodes {
        if n == 0 || n > TMPFS_INODES_MAX {
            return Err(format!("tmpfs_inodes must be 1..={TMPFS_INODES_MAX}"));
        }
        s.tmpfs_inodes = n;
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn request() -> Request {
        Request {
            vcpus: 1,
            ram_mib: 1024,
            cols: 80,
            rows: 24,
            drain_on_exit: false,
            session_id: "sid-1".into(),
            cell_uid: 60001,
            workspace_root: Some("/home/zoe/.k2/sandbox-sessions/abc".into()),
            mirror: None,
            cell_socket: Some("/home/zoe/.k2/run/cells/sid-1.sock".into()),
            cwd: Some("/workspace".into()),
            program: "bash".into(),
            args: vec!["-l".into()],
            guest_env: vec![("TERM".into(), "xterm".into())],
        }
    }

    fn mirror() -> Mirror {
        Mirror {
            workspace_ro: "/home/zoe/ai".into(),
            sandbox_home_rw: "/home/zoe/.k2/sandbox-homes/ai/.claude".into(),
            work_rw: "/home/zoe/.k2/sandbox-overlays/ai/sid-1/work-scratch".into(),
            home: "/home/zoe".into(),
            canonical_memory_ro: Some("/home/zoe/.claude/projects/-home-zoe-ai/memory".into()),
        }
    }

    const HOME: &str = "/home/zoe";

    #[test]
    fn a_request_round_trips_with_its_header() {
        let r = request();
        let bytes = encode(&r).unwrap();
        assert!(bytes.starts_with(b"k2-vmm-request 1\n"));
        assert_eq!(decode(&bytes).unwrap(), r);
    }

    #[test]
    fn decode_refuses_a_missing_header_unknown_fields_and_oversize() {
        let body = serde_json::to_vec(&request()).unwrap();
        assert_eq!(decode(&body).unwrap_err(), "the launch request has no request header");
        let mut v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        v["tool_roots"] = serde_json::json!(["/"]);
        let mut extra = REQUEST_HEADER.to_vec();
        extra.extend(serde_json::to_vec(&v).unwrap());
        assert!(decode(&extra).unwrap_err().contains("unknown field"), "unknown fields are refused");
        let big = vec![b' '; REQUEST_MAX + 1];
        assert_eq!(decode(&big).unwrap_err(), "the launch request is too large");
    }

    #[test]
    fn every_field_is_bounded() {
        let bad: &[(&str, fn(&mut Request))] = &[
            ("vcpus 0", |r| r.vcpus = 0),
            ("vcpus big", |r| r.vcpus = VCPUS_MAX + 1),
            ("ram small", |r| r.ram_mib = RAM_MIB_MIN - 1),
            ("ram big", |r| r.ram_mib = RAM_MIB_MAX + 1),
            ("cols", |r| r.cols = GEOMETRY_MAX + 1),
            ("sid empty", |r| r.session_id.clear()),
            ("sid dotdot", |r| r.session_id = "..".into()),
            ("sid slash", |r| r.session_id = "a/b".into()),
            ("sid long", |r| r.session_id = "a".repeat(SESSION_ID_MAX + 1)),
            ("relative ws", |r| r.workspace_root = Some("home/zoe".into())),
            ("dotdot ws", |r| r.workspace_root = Some("/home/zoe/../root".into())),
            ("dot ws", |r| r.workspace_root = Some("/home/zoe/./ai".into())),
            ("double slash", |r| r.cell_socket = Some("/home//zoe".into())),
            ("long path", |r| r.cwd = Some(PathBuf::from(format!("/{}", "a".repeat(PATH_MAX))))),
            ("both mounts", |r| r.mirror = Some(mirror())),
            ("no program", |r| r.program.clear()),
            ("many args", |r| r.args = vec![String::new(); ARGS_MAX + 1]),
            ("long arg", |r| r.args = vec!["a".repeat(ARG_MAX + 1)]),
            ("nul arg", |r| r.args = vec!["a\0b".into()]),
            ("many env", |r| r.guest_env = vec![("A".into(), String::new()); ENV_MAX + 1]),
            ("env key =", |r| r.guest_env = vec![("A=B".into(), String::new())]),
            ("env key empty", |r| r.guest_env = vec![(String::new(), String::new())]),
            ("env value long", |r| r.guest_env = vec![("A".into(), "a".repeat(ENV_VALUE_MAX + 1))]),
        ];
        assert!(request().check().is_ok());
        for (name, f) in bad {
            let mut r = request();
            f(&mut r);
            assert!(r.check().is_err(), "{name} must be refused");
            assert!(encode(&r).is_err(), "{name} must be refused by encode");
            let mut raw = REQUEST_HEADER.to_vec();
            raw.extend(serde_json::to_vec(&r).unwrap());
            assert!(decode(&raw).is_err(), "{name} must be refused by decode");
        }
    }

    #[test]
    fn a_cell_uid_outside_the_pool_is_refused() {
        assert!(check_cell_uid(CELL_UID_BASE).is_ok());
        assert!(check_cell_uid(CELL_UID_BASE + CELL_UID_COUNT - 1).is_ok());
        // Root, a login user, the old floor, the pool's neighbours, a
        // compute tenant's uid (61001..=64999), nobody.
        for uid in [0, 1000, 30001, CELL_UID_BASE - 1, CELL_UID_BASE + CELL_UID_COUNT, 61001, 62000, 64999, 65534] {
            assert_eq!(
                check_cell_uid(uid).unwrap_err(),
                format!("cell uid {uid} is outside the cell pool 60000..60128"),
                "{uid}"
            );
        }
    }

    #[test]
    fn the_daemons_own_paths_pass_the_shape_check() {
        let home = Path::new(HOME);
        let ephemeral = request();
        check_shapes(&ephemeral, home, ".k2").unwrap();
        let mut cockpit = request();
        cockpit.workspace_root = Some("/home/zoe/projects/acme".into());
        check_shapes(&cockpit, home, ".k2").unwrap();
        let mut ws = request();
        ws.workspace_root = None;
        ws.mirror = Some(mirror());
        check_shapes(&ws, home, ".k2").unwrap();
        ws.mirror.as_mut().unwrap().canonical_memory_ro = None;
        check_shapes(&ws, home, ".k2").unwrap();
    }

    #[test]
    fn the_daemon_home_must_be_plain_and_two_deep() {
        check_daemon_home(Path::new("/home/zoe")).unwrap();
        check_daemon_home(Path::new("/srv/k2/zoe")).unwrap();
        for bad in ["/", "", "home/zoe", "zoe", "/home", "/home/../zoe", "/home/./zoe", "/home//zoe", "//home/zoe"] {
            assert!(check_daemon_home(Path::new(bad)).is_err(), "{bad:?} must be refused");
        }
        assert_eq!(
            check_daemon_home(Path::new("/home")).unwrap_err(),
            "the daemon user's home /home must be at least two folders deep"
        );
        // check_shapes refuses before it looks at any source.
        let mut r = request();
        r.workspace_root = Some("/zoe/ws".into());
        assert!(check_shapes(&r, Path::new("/"), ".k2").unwrap_err().contains("the daemon user's home"));
    }

    #[test]
    fn a_source_outside_the_daemons_paths_is_refused() {
        let home = Path::new(HOME);
        let ws_paths = [
            "/",
            "/etc",
            "/root",
            "/home",
            "/home/zoe",
            "/home/other/ai",
            "/home/zoe/.ssh",
            "/home/zoe/.ssh/keys",
            "/home/zoe/.aws",
            "/home/zoe/.gnupg/x",
            "/home/zoe/.config/acme",
            "/home/zoe/.local/bin",
            "/home/zoe/.claude",
            "/home/zoe/.claude/projects/-home-zoe-ai/memory",
            "/home/zoe/.k2",
            "/home/zoe/.k2/sandbox-sessions",
            "/home/zoe/.k2/sandbox-sessions/a/b",
            "/home/zoe/.k2/sandbox-sessions/.hidden",
            "/home/zoe/.k2/run/cells",
        ];
        for p in ws_paths {
            let mut r = request();
            r.workspace_root = Some(p.into());
            assert!(check_shapes(&r, home, ".k2").is_err(), "workspace_root {p} must be refused");
            let mut m = request();
            m.workspace_root = None;
            m.mirror = Some(Mirror { workspace_ro: p.into(), ..mirror() });
            assert!(check_shapes(&m, home, ".k2").is_err(), "workspace_ro {p} must be refused");
        }
        let mirror_bad: &[(&str, fn(&mut Mirror))] = &[
            ("home_rw elsewhere", |m| m.sandbox_home_rw = "/home/zoe/.ssh".into()),
            ("home_rw deeper", |m| m.sandbox_home_rw = "/home/zoe/.k2/sandbox-homes/ai/.claude/x".into()),
            ("home_rw dot ws", |m| m.sandbox_home_rw = "/home/zoe/.k2/sandbox-homes/.x/.claude".into()),
            ("work elsewhere", |m| m.work_rw = "/etc".into()),
            ("work short", |m| m.work_rw = "/home/zoe/.k2/sandbox-overlays/ai/work-scratch".into()),
            ("home other", |m| m.home = "/root".into()),
            ("memory elsewhere", |m| m.canonical_memory_ro = Some("/home/zoe/.ssh".into())),
            ("memory other", |m| m.canonical_memory_ro = Some("/home/zoe/.claude/projects/x/other".into())),
        ];
        for (name, f) in mirror_bad {
            let mut r = request();
            r.workspace_root = None;
            let mut m = mirror();
            f(&mut m);
            r.mirror = Some(m);
            assert!(check_shapes(&r, home, ".k2").is_err(), "{name} must be refused");
        }
        for sock in ["/run/k2/cells/sid-1.sock", "/home/zoe/.k2/run/cells/other.sock", "/home/zoe/.k2/run/sid-1.sock"] {
            let mut r = request();
            r.cell_socket = Some(sock.into());
            assert!(check_shapes(&r, home, ".k2").is_err(), "cell_socket {sock} must be refused");
        }
    }

    struct Q {
        pids: HashMap<&'static str, i32>,
        users: HashMap<&'static str, u32>,
    }

    impl SystemdQuery for Q {
        fn run(&self, _prog: &str, args: &[String]) -> Option<(i32, Vec<u8>)> {
            if args.iter().any(|a| a == "--user") {
                return Some((1, vec![]));
            }
            let unit = args.last()?;
            Some((0, format!("{}\n", self.pids.get(unit.as_str()).copied().unwrap_or(0)).into_bytes()))
        }
        fn uid_of_user(&self, user: &str) -> Option<u32> {
            self.users.get(user).copied()
        }
        fn can_runuser(&self) -> bool {
            false
        }
    }

    fn daemons() -> Vec<DaemonEntry> {
        crate::caller::parse_daemon_toml(
            "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n\
             [[daemon]]\nuser = \"k2u\"\nunit = \"k2-user.service\"\nscope = \"user\"\n",
        )
        .unwrap()
    }

    fn q() -> Q {
        Q {
            pids: [("k2-daemon.service", 4242), ("k2-user.service", 777)].into(),
            users: [("k2", 1001), ("k2u", 1002)].into(),
        }
    }

    #[test]
    fn the_daemons_main_process_is_admitted() {
        assert_eq!(admit_launch(&q(), &daemons(), 1001, 4242, 1001).unwrap().user, "k2");
    }

    #[test]
    fn another_real_uid_is_refused() {
        let e = admit_launch(&q(), &daemons(), 1003, 4242, 1001).unwrap_err();
        assert_eq!(e, "real uid 1003 is not a daemon user");
        // A user-scope daemon's user is not a daemon user here.
        let e = admit_launch(&q(), &daemons(), 1002, 777, 1002).unwrap_err();
        assert_eq!(e, "real uid 1002 is not a daemon user");
    }

    #[test]
    fn a_socket_not_made_by_the_daemons_main_process_is_refused() {
        let e = admit_launch(&q(), &daemons(), 1001, 4243, 1001).unwrap_err();
        assert_eq!(
            e,
            "the launch socket was made by pid 4243, which is not the daemon unit's main process \
             (a hand-off in progress, or not the daemon)"
        );
        let e = admit_launch(&q(), &daemons(), 1001, 4242, 1003).unwrap_err();
        assert_eq!(e, "the launch socket was made by uid 1003, not the caller's daemon");
    }

    #[test]
    fn settings_defaults_overrides_and_bounds() {
        assert_eq!(parse_settings("").unwrap(), Settings::default());
        let s = parse_settings("guest_base = \"/opt/k2/guest-base-v2\"\nguest_init = \"\"\ntmpfs_inodes = 5\n").unwrap();
        assert_eq!(s.guest_base, PathBuf::from("/opt/k2/guest-base-v2"));
        assert_eq!(s.guest_init, None);
        assert_eq!(s.tmpfs_inodes, 5);
        for bad in [
            "guest_base = \"rel\"\n",
            "guest_base = \"/opt/../etc\"\n",
            "tmpfs_inodes = 0\n",
            "extra = 1\n",
            "guest_init = \"sbin/init\"\n",
        ] {
            assert!(parse_settings(bad).is_err(), "{bad:?}");
        }
    }
}

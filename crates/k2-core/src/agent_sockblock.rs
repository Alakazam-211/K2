//! Agent Isolation M2: the Unix-socket block for fenced sessions
//! (`review-agent-isolation-m2-unix-socket-block`, sections 2 and 3;
//! `design-agent-isolation-m2-unix-socket-block` rev 2).
//!
//! Landlock on the supported kernels doesn't govern `connect()` to a
//! pathname Unix socket, so a fenced session could reach other programs of
//! the same user (systemd's buses, the owner's tmux) and have them run
//! commands outside its fence (kernel rows 4, P2, P7). The block:
//! - a seccomp filter in the session ([`filter`]): every `connect()`
//!   notifies; `io_uring`, a notification listener of its own, Unix datagram
//!   sockets and other architectures' entries are refused;
//! - a supervisor ([`supervisor`]): the exec helper forks, the child installs
//!   the filter and runs the program, the helper stays as the session's
//!   first process and answers each `connect()` by connecting the caller's
//!   own socket (a copy taken with `pidfd_getfd`) to the address it copied
//!   out once, when the rule allows it.
//!
//! The Unix rule: only (1) the session's hook socket, by its fixed path, no
//! link on the way, a socket owned by K2's user; (2) a socket under the
//! session's own temp folder, opened beneath a folder handle held from
//! spawn, one link, same device, connected through `/proc/self/fd/<n>`.
//! Abstract and relative names are refused. Other families are connected as
//! asked.
//!
//! Plus (3) the sockets the owner allows for that agent: exact paths, one
//! per line, in `~/.k2/agents/<ws>/sockets.allow` (outside the agent's
//! view), each opened with no link on the way ([`allow_list`]). systemd's
//! and D-Bus's buses and anything under K2's home are never allowed there.
//!
//! Two modes ([`Mode`]): `enforce` (the default where the kernel supports
//! the block: 5.19+, seccomp user notification, Yama 0 or 1) refuses;
//! `record`, only when the daemon's `K2_AGENT_SOCKBLOCK=record` asks for it,
//! decides as enforce would, writes every decision to
//! `~/.k2/agents/<ws>/sockblock.log`, and allows. `off` turns it off. Where
//! the kernel can't run it, fenced sessions start without it and the status
//! says plainly that Unix sockets aren't blocked on this box.
//!
//! Linux (x86-64, aarch64) only; elsewhere the daemon never sets it.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub mod filter;
#[cfg(target_os = "linux")]
pub mod supervisor;
#[cfg(target_os = "linux")]
pub mod sys;

#[cfg(all(test, target_os = "linux"))]
mod run_tests;
#[cfg(test)]
mod tests;

/// The daemon's switch: `enforce` (the default where supported), `record`
/// (only when set) or `off`.
pub const ENV_SWITCH: &str = "K2_AGENT_SOCKBLOCK";
/// The owner's per-agent allow list, beside the log: one absolute socket
/// path per line (`#` starts a comment).
pub const ALLOW_NAME: &str = "sockets.allow";
/// At most this many allowed sockets per agent.
pub const ALLOW_MAX: usize = 32;
/// The decision log, in the agent's own folder (`~/.k2/agents/<ws>/`),
/// outside its view.
pub const LOG_NAME: &str = "sockblock.log";
/// The log is moved aside (`.1`) at a session's start past this size.
pub const LOG_ROTATE_AT: u64 = 8 << 20;
/// A session stops writing to the log past this many bytes.
pub const LOG_SESSION_CAP: u64 = 8 << 20;

/// What the supervisor does with a connect its rule refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Log it and allow it.
    Record,
    /// Refuse it.
    Enforce,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Record => "record",
            Mode::Enforce => "enforce",
        }
    }
}

/// What the switch says, before the kernel is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// Unset, empty, `1`, `on` or an unknown word: enforce where the kernel
    /// supports the block.
    Default,
    /// `record`: log every decision and refuse nothing (an explicit opt-in).
    Record,
    /// `enforce`: refuse; where the kernel can't, fenced sessions don't start.
    Enforce,
    /// `off`, `0`, `false`, `no`.
    Off,
}

/// Read the switch's value.
pub fn switch_from(v: Option<&str>) -> Switch {
    match v.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("record") => Switch::Record,
        Some("enforce") => Switch::Enforce,
        Some("off" | "0" | "false" | "no") => Switch::Off,
        // Unset, `1`, `on`, unknown words: the default (said in the status).
        _ => Switch::Default,
    }
}

/// The mode for a switch on a box where the block is (`supported`) or
/// isn't supported. Off: `None`. The default is enforce where supported;
/// where it isn't, record, which starts the session without the block (its
/// log says so) rather than refusing it.
pub fn mode_for(sw: Switch, supported: bool) -> Option<Mode> {
    match sw {
        Switch::Off => None,
        Switch::Record => Some(Mode::Record),
        Switch::Enforce => Some(Mode::Enforce),
        Switch::Default if supported => Some(Mode::Enforce),
        Switch::Default => Some(Mode::Record),
    }
}

/// The switch's value read on this box: the mode, or off (`None`).
pub fn mode_from(v: Option<&str>) -> Option<Mode> {
    mode_for(switch_from(v), support().is_ok())
}

/// The daemon's mode for fenced sessions now.
pub fn mode() -> Option<Mode> {
    mode_from(std::env::var(ENV_SWITCH).ok().as_deref())
}

/// The block's part of the exec helper's plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockSpec {
    pub mode: Mode,
    /// The session's hook socket (`$K2_HOOK_SOCK`), its folder resolved by
    /// the daemon; `None`: the session has none (a published service).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_sock: Option<String>,
    /// The user K2 runs as: the hook socket must be theirs.
    pub k2_uid: u32,
    /// The session's private temp folder (its `TMPDIR`), resolved.
    pub tmp_dir: String,
    /// The decision log (`~/.k2/agents/<ws>/sockblock.log`).
    pub log: String,
    /// The sockets the owner allows for this agent ([`allow_list`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

/// The block for a fenced session of agent `ws` (`None` with the switch off
/// or off Linux). `hook_sock`: the session's `$K2_HOOK_SOCK`.
pub fn spec_for(ws_dir: &Path, tmp_dir: &Path, hook_sock: Option<&str>) -> Option<BlockSpec> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mode = mode()?;
    let resolve = |p: &Path| -> String {
        let r = match (p.parent(), p.file_name()) {
            (Some(dir), Some(name)) => std::fs::canonicalize(dir).map(|d| d.join(name)).unwrap_or_else(|_| p.to_path_buf()),
            _ => p.to_path_buf(),
        };
        r.to_string_lossy().into_owned()
    };
    #[cfg(unix)]
    // SAFETY: geteuid has no failure mode.
    let k2_uid = unsafe { libc::geteuid() };
    #[cfg(not(unix))]
    let k2_uid = 0;
    Some(BlockSpec {
        mode,
        hook_sock: hook_sock.filter(|h| !h.is_empty()).map(|h| resolve(Path::new(h))),
        k2_uid,
        tmp_dir: std::fs::canonicalize(tmp_dir).unwrap_or_else(|_| tmp_dir.to_path_buf()).to_string_lossy().into_owned(),
        log: ws_dir.join(LOG_NAME).to_string_lossy().into_owned(),
        allow: allow_list(ws_dir, &crate::paths::k2_home(), k2_uid).0,
    })
}

/// The owner's allow list for the agent whose folder is `ws_dir`: the
/// entries the block takes, and the ones it never takes with why (shown by
/// `k2 agent isolation layout status`). No file: nothing allowed.
pub fn allow_list(ws_dir: &Path, k2_home: &Path, uid: u32) -> (Vec<String>, Vec<(String, String)>) {
    let text = std::fs::read_to_string(ws_dir.join(ALLOW_NAME)).unwrap_or_default();
    let (ok, mut never) = allow_entries(&text, k2_home, uid);
    // Each entry also by its real folder: a link on the way to K2's home or
    // a bus names the same socket.
    let real_home = std::fs::canonicalize(k2_home).unwrap_or_else(|_| k2_home.to_path_buf());
    let mut kept = Vec::new();
    for e in ok {
        let real = real_path(Path::new(&e));
        let why = never_allowed(&real.to_string_lossy(), &real_home, uid).map(|w| format!("{w} (by its real path {})", real.display()));
        match why {
            Some(w) => never.push((e, w)),
            None => kept.push(e),
        }
    }
    (kept, never)
}

/// `p` with its folder resolved (the socket itself need not exist).
fn real_path(p: &Path) -> std::path::PathBuf {
    match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) => std::fs::canonicalize(dir).map(|d| d.join(name)).unwrap_or_else(|_| p.to_path_buf()),
        _ => p.to_path_buf(),
    }
}

/// The status's word on an allowed socket that looks like an ssh-agent.
pub const SSH_AGENT_WARNING: &str = "an allowed ssh-agent can sign in as you";

/// Whether an allowed path looks like an ssh-agent socket (`ssh-*/agent.*`,
/// gpg's `S.gpg-agent.ssh`, a keyring's `ssh`, or `ssh` in its name).
pub fn looks_like_ssh_agent(p: &str) -> bool {
    let lower = p.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or("");
    let dir = lower.rsplit('/').nth(1).unwrap_or("");
    name.contains("ssh") || dir.starts_with("ssh-") || (dir == "keyring" && name == "ssh") || name.ends_with(".gpg-agent.ssh")
}

/// [`allow_list`] from the file's text (pure).
pub fn allow_entries(text: &str, k2_home: &Path, uid: u32) -> (Vec<String>, Vec<(String, String)>) {
    let mut ok: Vec<String> = Vec::new();
    let mut never = Vec::new();
    for line in text.lines() {
        let p = line.split('#').next().unwrap_or("").trim();
        if p.is_empty() {
            continue;
        }
        match never_allowed(p, k2_home, uid) {
            Some(why) => never.push((p.to_string(), why)),
            None if ok.iter().any(|o| o == p) => {}
            None if ok.len() >= ALLOW_MAX => never.push((p.to_string(), format!("past the first {ALLOW_MAX} entries"))),
            None => ok.push(p.to_string()),
        }
    }
    (ok, never)
}

/// Why `p` can't be on an allow list, else `None`.
pub fn never_allowed(p: &str, k2_home: &Path, uid: u32) -> Option<String> {
    if !plain_absolute(p) {
        return Some("not a plain absolute path (no `.`, `..` or empty parts)".into());
    }
    let k2 = k2_home.to_string_lossy();
    let k2 = k2.trim_end_matches('/');
    if !k2.is_empty() && (p == k2 || p.starts_with(&format!("{k2}/"))) {
        return Some(format!("under {}'s own folder (its vault and control sockets)", crate::brand::PRODUCT_NAME));
    }
    let run = format!("/run/user/{uid}");
    let buses = [format!("{run}/bus"), "/run/dbus/system_bus_socket".to_string(), "/var/run/dbus/system_bus_socket".to_string()];
    if buses.iter().any(|b| b == p) || p.starts_with(&format!("{run}/systemd/")) || p.starts_with("/run/systemd/") || p.starts_with("/var/run/systemd/") {
        return Some("systemd's and D-Bus's sockets run commands outside the fence".into());
    }
    let under = |d: &str| p == d || p.starts_with(&format!("{d}/"));
    let name = p.rsplit('/').next().unwrap_or("");
    // Container runtimes: a container runs as you, outside the fence.
    let runtime = ["podman", "docker", "containerd", "crio", "buildkit", "lxd", "incus", "libvirt"];
    let runtime_dir = |d: &str| runtime.iter().any(|r| under(&format!("{d}/{r}")));
    if runtime_dir(&run)
        || runtime_dir("/run")
        || runtime_dir("/var/run")
        || runtime_dir("/var/lib")
        || runtime.iter().any(|r| name.starts_with(r))
        || under("/run/containerd")
        || under("/var/snap/lxd")
        || under("/var/snap/incus")
    {
        return Some("a container runtime's socket starts programs as you, outside the fence".into());
    }
    // Terminal multiplexers: they type into your terminals.
    if under(&format!("/tmp/tmux-{uid}"))
        || p.starts_with("/tmp/tmux-")
        || under("/run/screen")
        || under("/var/run/screen")
        || p.contains("/.screen/")
        || p.contains("/tmux-")
        || name.starts_with("tmux")
        || name.contains(".tmux")
    {
        return Some("a tmux or screen server types into your terminals".into());
    }
    // zellij, like tmux and screen.
    if under(&format!("{run}/zellij")) || p.starts_with("/tmp/zellij-") || p.contains("/zellij/") || name.starts_with("zellij") {
        return Some("a terminal multiplexer types into your terminals".into());
    }
    // X11 and the accessibility bus: input to every window.
    if under("/tmp/.X11-unix") || p.contains("/.X11-unix/") || under(&format!("{run}/at-spi")) || p.contains("/at-spi") {
        return Some("an X display or the accessibility bus takes input for every window".into());
    }
    // A session bus outside /run/user.
    if p.starts_with("/tmp/dbus-") || name.starts_with("dbus-") {
        return Some("systemd's and D-Bus's sockets run commands outside the fence".into());
    }
    // Terminal and editor remote control: they run commands in your
    // windows (kitty, wezterm, VS Code, emacs, neovim).
    let lower = p.to_ascii_lowercase();
    if lower.contains("kitty")
        || lower.contains("wezterm")
        || name.starts_with("vscode-")
        || lower.contains("/vscode")
        || under(&format!("{run}/emacs"))
        || p.starts_with("/tmp/emacs")
        || name.starts_with("nvim")
        || lower.contains("/nvim")
    {
        return Some("a terminal's or editor's remote control runs commands in your windows".into());
    }
    None
}

/// Whether this box has what the block needs (seccomp user notification
/// with the wait-killable flag: 5.19+; Yama's ptrace scope 0 or 1, so the
/// supervisor can take a session's sockets), or why not. Not met: record
/// mode runs fenced sessions without the block, enforce refuses to start
/// them; /boot-status says which.
pub fn support() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if filter::Arch::native().is_none() {
            return Err("the Unix-socket block is built for x86-64 and aarch64 only".into());
        }
        let rel = std::fs::read_to_string("/proc/sys/kernel/osrelease").map_err(|e| format!("kernel release: {e}"))?;
        let (maj, min) = kernel_version(&rel).ok_or_else(|| format!("kernel release {rel:?} not understood"))?;
        if (maj, min) < (5, 19) {
            return Err(format!("kernel {maj}.{min}: the Unix-socket block needs 5.19 or later"));
        }
        if !sys::action_avail(filter::RET_USER_NOTIF) {
            return Err("this kernel has no seccomp user notification".into());
        }
        if let Some(why) = yama_refusal(yama_scope()) {
            return Err(why);
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("the Unix-socket block is Linux only".into())
    }
}

/// `kernel.yama.ptrace_scope`, when Yama is there.
pub fn yama_scope() -> Option<u32> {
    std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope").ok()?.trim().parse().ok()
}

/// Why a Yama scope stops the block (2: only an admin may trace; 3: no
/// one), else `None` (0, 1, or no Yama).
pub fn yama_refusal(scope: Option<u32>) -> Option<String> {
    scope.filter(|s| *s >= 2).map(|s| {
        format!("kernel.yama.ptrace_scope is {s}: the block's supervisor can't take a session's sockets (it needs 0 or 1)")
    })
}

/// `(major, minor)` from a kernel release string (`6.8.0-149-generic`).
pub fn kernel_version(rel: &str) -> Option<(u32, u32)> {
    let mut it = rel.trim().split(['.', '-']);
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// For `/boot-status` `agentIsolation.sockblock`.
pub fn status_json() -> serde_json::Value {
    let raw = std::env::var(ENV_SWITCH).ok();
    status_for(raw.as_deref(), support(), yama_scope())
}

/// The plain line where fenced sessions run without the block.
pub const NOT_BLOCKED: &str = "Unix sockets aren't blocked on this box";

/// [`status_json`] from its inputs (tests).
pub fn status_for(raw: Option<&str>, sup: Result<(), String>, yama: Option<u32>) -> serde_json::Value {
    let sw = switch_from(raw);
    let m = mode_for(sw, sup.is_ok());
    let running = m.is_some() && sup.is_ok();
    let (state, warning) = match (m, &sup) {
        (None, _) => (
            format!("off ({ENV_SWITCH}=off): Unix sockets aren't blocked for fenced sessions"),
            Some(format!("the Unix-socket block is off ({ENV_SWITCH}=off): fenced sessions can reach any Unix socket of this user")),
        ),
        (Some(Mode::Enforce), Ok(())) => (
            "enforce: fenced sessions reach only their own hook socket, sockets in their temp folder and the sockets their owner allows (~/.k2/agents/<workspace>/sockets.allow)".to_string(),
            None,
        ),
        (Some(Mode::Enforce), Err(e)) => (format!("not running on this box ({e}): fenced sessions don't start ({ENV_SWITCH}=enforce)"), None),
        (Some(Mode::Record), Ok(())) => (
            format!("record ({ENV_SWITCH}=record): every Unix-socket decision is logged to ~/.k2/agents/<workspace>/sockblock.log; nothing is refused"),
            Some(format!("the Unix-socket block only records ({ENV_SWITCH}=record): fenced sessions can reach any Unix socket of this user. Remove the setting to block them")),
        ),
        (Some(Mode::Record), Err(e)) => (format!("{NOT_BLOCKED} ({e}): fenced sessions run without the block"), Some(format!("{NOT_BLOCKED} ({e})"))),
    };
    serde_json::json!({
        "mode": m.map(Mode::as_str).unwrap_or("off"),
        "running": running,
        // Connects are refused now (enforce, and the kernel runs it).
        "blocking": running && m == Some(Mode::Enforce),
        "state": state,
        "warning": warning,
        "appliesTo": "fenced sessions, their job runs and published services",
        "switch": format!("{ENV_SWITCH}={}", raw.filter(|v| !v.trim().is_empty()).unwrap_or("unset (enforce where supported)")),
        "kernel": match sup { Ok(()) => serde_json::Value::from("ok"), Err(e) => serde_json::Value::from(e) },
        "yamaPtraceScope": yama,
    })
}

/// The sockets the block refused (or, in record, would refuse) as the
/// agents' decision logs under `agents_dir` (`~/.k2/agents`) say: per
/// workspace, each path with its count and last time, newest first, from
/// the last 256 KiB of each log. Read only for the owner's status.
pub fn refused_from_logs(agents_dir: &Path) -> Vec<serde_json::Value> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 256 << 10;
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(agents_dir) else { return out };
    let mut dirs: Vec<_> = rd.flatten().filter(|e| e.path().is_dir()).collect();
    dirs.sort_by_key(|e| e.file_name());
    for e in dirs {
        let Ok(mut f) = std::fs::File::open(e.path().join(LOG_NAME)) else { continue };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len > TAIL && f.seek(SeekFrom::Start(len - TAIL)).is_err() {
            continue;
        }
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        let mut seen: Vec<(String, u64, String, String)> = Vec::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            if v["verdict"] != "refuse" {
                continue;
            }
            let Some(path) = v["path"].as_str() else { continue };
            let t = v["t"].as_str().unwrap_or("").to_string();
            let applied = v["applied"].as_str().unwrap_or("").to_string();
            match seen.iter_mut().find(|x| x.0 == path) {
                Some(x) => {
                    x.1 += 1;
                    x.2 = t;
                    x.3 = applied;
                }
                None => seen.push((path.to_string(), 1, t, applied)),
            }
        }
        seen.sort_by(|a, b| b.2.cmp(&a.2));
        for (path, count, last, applied) in seen.into_iter().take(20) {
            out.push(serde_json::json!({
                "workspace": e.file_name().to_string_lossy(),
                "path": path,
                "count": count,
                "last": last,
                "applied": applied,
            }));
        }
    }
    out
}

// ── addresses ────────────────────────────────────────────────────────

/// A Unix address as the caller gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnixName {
    /// A name in the file system (bytes up to the first NUL).
    Path(Vec<u8>),
    /// An abstract name (leading NUL).
    Abstract(Vec<u8>),
    /// Not a valid Unix address for `connect()` (the kernel says `EINVAL`).
    Invalid,
}

/// `sizeof(struct sockaddr_un)`.
pub const SUN_LEN_MAX: usize = 110;

/// Parse a `sockaddr_un` copied out of the caller (any bytes).
pub fn parse_unix(addr: &[u8]) -> UnixName {
    if addr.len() <= 2 || addr.len() > SUN_LEN_MAX {
        return UnixName::Invalid;
    }
    if u16::from_ne_bytes([addr[0], addr[1]]) != 1 {
        return UnixName::Invalid;
    }
    let p = &addr[2..];
    if p[0] == 0 {
        return UnixName::Abstract(p[1..].to_vec());
    }
    let end = p.iter().position(|b| *b == 0).unwrap_or(p.len());
    UnixName::Path(p[..end].to_vec())
}

/// A path the rule may name: absolute, no `.` or `..`, no empty part.
pub fn plain_absolute(p: &str) -> bool {
    // By its text: `Path::components` drops `.` parts and doubled slashes.
    p.strip_prefix('/').is_some_and(|rest| !p.contains('\0') && rest.split('/').all(|s| !s.is_empty() && s != "." && s != ".."))
}

/// One decision, as the log writes it.
#[derive(Debug, Clone, Serialize)]
pub struct Record<'a> {
    pub t: String,
    pub pid: u32,
    pub call: &'a str,
    pub family: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// What enforce does: `allow` or `refuse`.
    pub verdict: &'a str,
    pub mode: &'a str,
    /// What happened: `allowed` or `refused`.
    pub applied: &'a str,
    pub reason: String,
}

/// A family's name for the log.
pub fn family_name(f: i32) -> String {
    match f {
        1 => "unix".into(),
        2 => "inet".into(),
        10 => "inet6".into(),
        16 => "netlink".into(),
        17 => "packet".into(),
        40 => "vsock".into(),
        n => format!("family {n}"),
    }
}

/// A Unix name for the log.
pub fn shown(n: &UnixName) -> Option<String> {
    match n {
        UnixName::Path(p) => Some(String::from_utf8_lossy(p).into_owned()),
        UnixName::Abstract(p) => Some(format!("@{}", String::from_utf8_lossy(p))),
        UnixName::Invalid => None,
    }
}

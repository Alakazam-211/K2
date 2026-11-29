//! Agent Isolation: a fenced session's terminal devices.
//!
//! Device (where the root helper places fenced sessions in scopes and is at
//! protocol 22): a cgroup device program on the session's scope
//! (`k2_root_proto::agent_devices`, attached by root) refuses every
//! terminal device but the session's own pty. The fence keeps its
//! `/dev/pts` and `/dev/ptmx` rules, so the terminals a session makes
//! itself work (their slave comes back from the master, which the device
//! check doesn't see). Before anything runs, the exec helper waits until
//! its cgroup refuses a pty slave opened by name ([`wait_device_rule`]):
//! the session never runs before the rule is on it.
//!
//! Shared (everywhere else): Landlock alone. The `/dev` rule is carved
//! around `/dev/pts` and `/dev/ptmx`, those rules go, and only the session's
//! own pty is opened by name ([`shared_view`]). It can't open another
//! terminal, nor make terminals of its own.
//!
//! Either way the rule is about opening a terminal. A terminal handed over
//! as an open descriptor (`SCM_RIGHTS`) is the socket block's to stop.
//!
//! The spec carries a mode only ([`TerminalsSpec`], unknown fields refused).

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// The terminal devices a fenced session gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The device program on its scope (root).
    Device,
    /// Landlock only: its own pty, nothing it makes itself.
    Shared,
}

/// The exec spec's terminal part: a mode, nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalsSpec {
    /// Format version (1).
    pub v: u32,
    pub mode: Mode,
}

impl TerminalsSpec {
    pub fn new(mode: Mode) -> Self {
        Self { v: 1, mode }
    }
}

pub const DEV_PTS: &str = "/dev/pts";
pub const DEV_PTMX: &str = "/dev/ptmx";

/// Whether this box puts the device program on fenced sessions' scopes:
/// set by the daemon from the root helper's answer (protocol and
/// `namespaces.agentttys`) and its own scope placement. Off until said.
static DEVICE_RULE: AtomicBool = AtomicBool::new(false);

pub fn set_device_rule_available(on: bool) {
    DEVICE_RULE.store(on, Ordering::SeqCst);
}

pub fn device_rule_available() -> bool {
    DEVICE_RULE.load(Ordering::SeqCst)
}

/// The mode a fenced session gets here: [`Mode::Device`] when the device
/// program is put on its scope, else [`Mode::Shared`].
pub fn box_mode(scoped: bool) -> Mode {
    if scoped && device_rule_available() {
        Mode::Device
    } else {
        Mode::Shared
    }
}

/// The shared mode's view: `view` with the `/dev` read-only rule carved
/// around `/dev/pts` and `/dev/ptmx` (opening ptmx, even read-only, makes a
/// pty), no rule for either, and the session's own pty (`own`, a
/// `/dev/pts/<n>` path) read-write.
pub fn shared_view(view: &crate::agent_fence::FenceView, own: Option<&str>) -> crate::agent_fence::FenceView {
    use std::path::{Path, PathBuf};
    let pts = PathBuf::from(DEV_PTS);
    let avoid = [pts.clone(), PathBuf::from(DEV_PTMX)];
    let mut v = view.clone();
    v.rw.retain(|r| r != DEV_PTS && r != DEV_PTMX && !Path::new(r).starts_with(&pts));
    let mut ro = Vec::with_capacity(v.ro.len());
    for r in &v.ro {
        if Path::new(r).starts_with(&pts) || r == DEV_PTMX {
            continue;
        }
        if pts.starts_with(r) {
            ro.extend(crate::agent_fence::carve(Path::new(r), &avoid).iter().map(|p| p.to_string_lossy().into_owned()));
        } else {
            ro.push(r.clone());
        }
    }
    v.ro = ro;
    if let Some(own) = own.filter(|o| Path::new(o).parent() == Some(pts.as_path())) {
        v.rw.push(own.to_string());
    }
    v
}

/// The session's own pty's `/dev/pts` name: fd 0, when it is the
/// session's controlling terminal.
#[cfg(unix)]
pub fn own_pty_name() -> Option<String> {
    // SAFETY: plain queries on fd 0.
    let ours = unsafe { libc::isatty(0) == 1 && libc::tcgetsid(0) == libc::getsid(0) };
    if !ours {
        return None;
    }
    std::fs::read_link("/proc/self/fd/0").ok().map(|p| p.to_string_lossy().into_owned()).filter(|p| p.starts_with("/dev/pts/"))
}

/// How long the exec helper waits for the device rule on its scope.
pub const DEVICE_RULE_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Wait until this process's cgroup refuses a pty slave opened by name: a
/// fresh pty is made (through `/dev/ptmx`, which stays open) and its slave
/// opened by its `/dev/pts` name, which the device program refuses
/// (`EPERM`) and nothing else here does. Polled until `within`; the probe
/// pty is closed each time.
#[cfg(target_os = "linux")]
pub fn wait_device_rule(within: std::time::Duration) -> Result<(), String> {
    let t = std::time::Instant::now();
    loop {
        match probe_device_rule() {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(e) => return Err(e),
        }
        if t.elapsed() >= within {
            return Err(format!("its scope's terminal device rule wasn't on it within {}s", within.as_secs()));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// `Ok(true)`: a pty slave by name is refused (the rule is on).
#[cfg(target_os = "linux")]
fn probe_device_rule() -> Result<bool, String> {
    // SAFETY: opens and closes fds owned here; a NUL-terminated path.
    unsafe {
        let m = libc::open(c"/dev/ptmx".as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        if m < 0 {
            return Err(format!("/dev/ptmx: {}", std::io::Error::last_os_error()));
        }
        let mut n: libc::c_uint = 0;
        let ok = libc::unlockpt(m) == 0 && libc::ioctl(m, libc::TIOCGPTN, &mut n) == 0;
        if !ok {
            let e = std::io::Error::last_os_error();
            libc::close(m);
            return Err(format!("a probe pty: {e}"));
        }
        let name = std::ffi::CString::new(format!("/dev/pts/{n}")).expect("a pty name");
        let s = libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        let e = std::io::Error::last_os_error().raw_os_error();
        if s >= 0 {
            libc::close(s);
        }
        libc::close(m);
        match (s, e) {
            (s, _) if s >= 0 => Ok(false),
            (_, Some(libc::EPERM)) => Ok(true),
            (_, e) => Err(format!("the probe pty's slave: {}", std::io::Error::from_raw_os_error(e.unwrap_or(0)))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_carries_a_mode_and_nothing_else() {
        let ok: TerminalsSpec = serde_json::from_str(r#"{"v":1,"mode":"device"}"#).unwrap();
        assert_eq!(ok, TerminalsSpec::new(Mode::Device));
        for bad in [r#"{"v":1,"mode":"device","minor":"7"}"#, r#"{"v":1,"mode":"device","cgroup":"/sys/fs/cgroup"}"#, r#"{"v":1,"mode":"private"}"#] {
            assert!(serde_json::from_str::<TerminalsSpec>(bad).is_err(), "refused: {bad}");
        }
    }

    #[test]
    fn the_device_mode_needs_a_scope_and_the_root_helpers_rule() {
        set_device_rule_available(false);
        assert_eq!((box_mode(true), box_mode(false)), (Mode::Shared, Mode::Shared));
        set_device_rule_available(true);
        assert_eq!((box_mode(true), box_mode(false)), (Mode::Device, Mode::Shared));
        set_device_rule_available(false);
    }

    #[test]
    fn the_shared_view_carves_dev_and_opens_only_the_own_pty() {
        use crate::agent_fence::FenceView;
        let v = FenceView {
            ro: vec!["/usr".into(), "/dev".into(), "/dev/pts".into()],
            rw: vec!["/dev/null".into(), "/dev/pts".into(), "/dev/ptmx".into(), "/dev/tty".into(), "/home/k2/ws/A".into()],
            required: vec!["/home/k2/ws/A".into()],
        };
        let s = shared_view(&v, Some("/dev/pts/7"));
        assert!(!s.ro.iter().any(|r| r == "/dev"), "the /dev rule is carved: {:?}", s.ro);
        assert!(!s.ro.iter().chain(&s.rw).any(|r| r == "/dev/pts" || r == "/dev/ptmx"), "{s:?}");
        assert!(s.ro.iter().all(|r| !std::path::Path::new(r).starts_with("/dev/pts")), "{:?}", s.ro);
        assert!(s.rw.contains(&"/dev/pts/7".to_string()) && s.rw.contains(&"/dev/tty".to_string()), "{:?}", s.rw);
        assert!(s.ro.contains(&"/usr".to_string()) && s.rw.contains(&"/home/k2/ws/A".to_string()));
        if cfg!(target_os = "linux") {
            assert!(s.ro.iter().any(|r| r == "/dev/null" || r == "/dev/zero"), "{:?}", s.ro);
        }
        assert!(!shared_view(&v, Some("/etc/passwd")).rw.contains(&"/etc/passwd".to_string()), "only a /dev/pts name counts");
    }
}

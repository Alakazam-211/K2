//! K5's PTY host: [`kessel_pty`] under the names K5 has always used for it.
//!
//! The host itself (protocol, auth, paths, ring, client, server, spawn,
//! self-upgrade) lives in `kessel-pty`. This crate adds only what is K5's:
//!
//! - [`NAMES`]: the binary name `k2-ptyd`, the `K2_HOME` and `K2_PTYD_*`
//!   environment variables, the `k2p-` short socket prefix, the `k2-daemon`
//!   client name and the self-upgrade state tag. They are fixed: hosts
//!   already running on people's machines use them, so a new daemon must
//!   find, authenticate to and upgrade an old host, and an old daemon a new
//!   one;
//! - [`launch::spawn_detached`] and [`launch::launch_env`] with those names
//!   filled in;
//! - the `k2-ptyd` binary (`src/main.rs`) with the brand mark.
//!
//! Everything else is re-exported unchanged, so `k2_ptyd::proto`,
//! `k2_ptyd::client` and the rest are the same types kessel-pty uses.
//! [`paths::Paths`] and [`client::Conn::handshake`] take the names
//! explicitly: pass [`NAMES`] (or [`CLIENT`]).

pub use kessel_pty::{auth, paths, proto, ring, Names};

#[cfg(unix)]
pub use kessel_pty::{cli, client, fsutil, server, spawn, sys};

/// K5's names for the host. Changing any of them breaks running hosts.
pub const NAMES: Names = Names {
    program: "k2-ptyd",
    client: "k2-daemon",
    home_env: "K2_HOME",
    env_prefix: "K2_PTYD_",
    short_sock_prefix: "k2p-",
    state_magic: *b"K2PTYDS1",
};

/// The client name K5's daemon sends in `hello`.
pub const CLIENT: &str = NAMES.client;

/// Env allowlist ptyd is launched with. Everything else is
/// cleared; in particular never `NOTIFY_SOCKET`, `LISTEN_*`,
/// `K2_HANDOFF_FD`, `K2_HOOK_*` or an owner token.
pub const ENV_ALLOWLIST: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "LANG",
    "TMPDIR",
    "XDG_RUNTIME_DIR",
    "K2_HOME",
    "K2_PTYD_ORPHAN_SECS",
];

/// True for names ptyd may inherit (`LC_*` included).
pub fn env_allowed(name: &str) -> bool {
    NAMES.env_allowed(name)
}

/// Launching ptyd under K5's names.
#[cfg(unix)]
pub mod launch {
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;

    pub use kessel_pty::launch::{launcher, pipe_cloexec, EXIT_ALREADY_RUNNING, EXIT_FAILED, EXIT_OK};

    /// [`kessel_pty::launch::spawn_detached`] with [`crate::NAMES`]:
    /// run `<exe> --launch` with `K2_HOME` = `home` and the allowlist.
    pub fn spawn_detached(exe: &Path, home: &Path, extra: &[(&str, &str)]) -> io::Result<()> {
        kessel_pty::launch::spawn_detached(&crate::NAMES, exe, home, extra)
    }

    /// [`kessel_pty::launch::launch_env`] with [`crate::NAMES`].
    pub fn launch_env(parent: impl IntoIterator<Item = (OsString, OsString)>, home: &Path, extra: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        kessel_pty::launch::launch_env(&crate::NAMES, parent, home, extra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_never_passes_daemon_secrets() {
        for bad in ["NOTIFY_SOCKET", "LISTEN_FDS", "LISTEN_PID", "K2_HANDOFF_FD", "K2_HOOK_TOKEN", "K2_HOOK_SOCK", "K2_TOKEN", "K2_PTYD"] {
            assert!(!super::env_allowed(bad), "{bad}");
        }
        assert!(super::env_allowed("LC_ALL"));
        assert!(super::env_allowed("K2_HOME"));
    }

    /// The allowlist kessel-pty derives from [`NAMES`] is exactly the one
    /// K5 has always launched ptyd with.
    #[test]
    fn the_names_give_the_same_allowlist() {
        let mut derived = NAMES.env_allowlist();
        derived.sort();
        let mut fixed: Vec<String> = ENV_ALLOWLIST.iter().map(|s| s.to_string()).collect();
        fixed.sort();
        assert_eq!(derived, fixed);
        assert_eq!(NAMES.orphan_env(), "K2_PTYD_ORPHAN_SECS");
        for knob in ["TEST_ORPHAN_MS", "TEST_IDLE_SECS", "TEST_VERSION", "TEST_FAIL_EXEC"] {
            assert_eq!(NAMES.var(knob), format!("K2_PTYD_{knob}"));
        }
    }

    /// Owners compare the host's version, not kessel-pty's crate version;
    /// this crate's version follows the host's.
    #[test]
    fn this_crate_versions_the_host() {
        assert_eq!(proto::PTYD_VERSION, env!("CARGO_PKG_VERSION"));
    }

    /// Where a running host listens and what it is called stay put: the
    /// default socket under the home, the `k2p-<hash>` fallback for a long
    /// home, the key, lock and log.
    #[test]
    fn k5_paths_are_unchanged() {
        use std::path::{Path, PathBuf};
        let p = paths::Paths::resolve(Path::new("/home/a/.k5"), Path::new("/tmp"), &NAMES);
        assert_eq!(p.sock, Path::new("/home/a/.k5/run/ptyd/ctl.sock"));
        assert_eq!(p.key, Path::new("/home/a/.k5/run/ptyd/key"));
        assert_eq!(p.lock, Path::new("/home/a/.k5/run/ptyd/lock"));
        assert_eq!(p.log, Path::new("/home/a/.k5/logs/ptyd.log"));
        let long = PathBuf::from(format!("/var/folders/{}/T/u/.k5", "x".repeat(80)));
        let p = paths::Paths::resolve(&long, Path::new("/tmp"), &NAMES);
        let hash = &auth::sha256_hex(long.as_os_str().to_string_lossy().as_bytes())[..12];
        assert_eq!(p.sock, Path::new("/tmp").join(format!("k2p-{hash}")).join("ctl.sock"));
    }
}

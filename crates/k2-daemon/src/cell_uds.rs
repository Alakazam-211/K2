//! Per-cell Unix-domain socket bind + accept-time peer-cred attestation
//! (#58 Phase 1 — per-cell UDS bind helper; gated on `K2_HOOK_SCOPED`, default ON).
//!
//! ## Why this exists
//!
//! The #58 design (`.k2/prds/prd-58-token-channel-foundation.md` §3.2)
//! gives every agent cell its OWN socket — `~/.k2/run/cells/<sid>.sock`,
//! `0600` in a `0700` dir. Because the daemon CREATED that socket and owns
//! the `session_id → principal` map, **bytes arriving on socket A are cell
//! A by construction** — the principal comes from WHICH socket accepted,
//! never from the request body (nothing to forge). On accept the daemon
//! additionally reads the peer credential (`SO_PEERCRED` on Linux /
//! `LOCAL_PEERCRED`+`getpeereid` on macOS) as a belt on top of the
//! structural binding.
//!
//! ## Phase 0 scope (this module)
//!
//! ONLY the bind helper (the peer-cred reader — `PeerCred`/`peer_cred` —
//! was never wired to a caller and was deleted in the 0.40.31 warning-zero
//! pass; recover from git history when the accept loop lands). It is CALLED only
//! behind `K2_HOOK_SCOPED` (see [`crate::session_token::scoped_hooks_enabled`],
//! default ON). Phase 1 binds + serves agent verbs on the socket via
//! `cell_server`. With the flag explicitly OFF nothing here runs. UDS is
//! unix-only; a non-unix stub keeps the daemon compiling.

#[cfg(unix)]
pub use unix_impl::{bind_cell_socket, cell_socket_path, cells_dir};
#[cfg(unix)]
pub use unix_impl::{bind_cell_socket_for, take_held_cell_listener};

// Sandbox B2 (microVM cell socket perms) — internal to the daemon crate.
// P4-H6: `resolve_sandbox_cell_uid` is no longer the live path (the spawn door
// allocates a PER-SESSION uid from `cell_uid_pool` and passes it in); it is kept
// (the worker still has a legacy shared-`k2cell` fallback, and its own unit tests
// pin the resolver) but no longer re-exported, since nothing in the daemon
// resolves a shared cell uid anymore. `set_cell_socket_owner` still chowns the
// cell socket — now to the per-session uid.
#[cfg(unix)]
pub(crate) use unix_impl::set_cell_socket_owner;

#[cfg(unix)]
mod unix_impl {
    use std::path::PathBuf;

    use k2_core::session::SessionId;

    /// `~/.k2/run/cells` — the per-cell socket directory (`0700`).
    pub fn cells_dir() -> PathBuf {
        k2_core::paths::k2_home()
            .join("run")
            .join("cells")
    }

    /// `~/.k2/run/cells/<session_id>.sock`.
    pub fn cell_socket_path(session_id: &SessionId) -> PathBuf {
        cells_dir().join(format!("{session_id}.sock"))
    }

    /// Bind the per-cell `UnixListener` at [`cell_socket_path`], creating
    /// the `0700` parent dir and removing any stale socket file first, then
    /// chmod the socket to `0600`.
    ///
    /// Returns a `std::os::unix::net::UnixListener` (sync — `handle_v2_spawn`
    /// is a sync handler). Phase 1 converts this into the tokio accept loop
    /// via `tokio::net::UnixListener::from_std`. In Phase 0 the caller binds
    /// + immediately drops it (no accept loop yet), so this is exercised for
    /// its filesystem + permission side effects only, behind the flag.
    pub fn bind_cell_socket(
        session_id: &SessionId,
    ) -> std::io::Result<std::os::unix::net::UnixListener> {
        use std::os::unix::fs::PermissionsExt;

        let dir = cells_dir();
        std::fs::create_dir_all(&dir)?;
        // 0700 on the directory — only this uid may traverse to the sockets.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;

        let path = cell_socket_path(session_id);
        // A leftover socket file from a prior daemon would make bind() fail
        // with EADDRINUSE; remove it (best-effort — a missing file is fine).
        if path.exists() {
            let _ = std::fs::remove_file(&path);
        }

        // socket(), bind(), then the kernel checks' listing of the new
        // inode, then listen(): no connect reaches a listener the checks
        // haven't listed (before listen() a connect is refused anyway).
        let fd = bound_socket(&path)?;
        // 0600 on the socket — only the daemon uid may connect. A microVM-
        // backed cell additionally chowns this inode to the dedicated `k2cell`
        // uid AFTER bind (see [`set_cell_socket_owner`]); a bare-PTY cell never
        // does, so it stays daemon-only — byte-identical to pre-B2.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        crate::agent_isolation_kernel::allow_session_hook(&session_id.to_string());
        listen_on(fd)
    }

    /// A Unix stream socket bound at `path`, not listening yet.
    fn bound_socket(path: &std::path::Path) -> std::io::Result<std::os::fd::OwnedFd> {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::os::fd::AsRawFd;
        // Linux: close-on-exec at creation. Elsewhere (macOS) socket(2) has
        // no such flag: FD_CLOEXEC is set right after. The daemon is
        // multi-threaded, so another thread could spawn a child between the
        // socket(2) and the fcntl; that window is a few instructions, the
        // socket isn't bound or listening yet, and such a child would hold
        // only this one session's hook socket.
        #[cfg(target_os = "linux")]
        let ty = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let ty = libc::SOCK_STREAM;
        // SAFETY: plain socket(2).
        let raw = unsafe { libc::socket(libc::AF_UNIX, ty, 0) };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a fresh descriptor, owned from here.
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
        #[cfg(not(target_os = "linux"))]
        {
            // SAFETY: fcntl on a descriptor we own.
            if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        // SAFETY: an all-zero sockaddr_un is valid.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let b = path.as_os_str().as_bytes();
        if b.len() >= addr.sun_path.len() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the cell socket path is too long"));
        }
        for (i, c) in b.iter().enumerate() {
            addr.sun_path[i] = *c as libc::c_char;
        }
        // The path's offset in the struct (2 on macOS, after sun_len and
        // sun_family; 2 on Linux too, sa_family_t being u16 there).
        let len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + b.len() + 1) as libc::socklen_t;
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly"))]
        {
            addr.sun_len = len as u8;
        }
        // SAFETY: a valid descriptor, address and length.
        if unsafe { libc::bind(fd.as_raw_fd(), &addr as *const libc::sockaddr_un as *const libc::sockaddr, len) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fd)
    }

    /// `listen()` on a bound socket, as a std listener.
    fn listen_on(fd: std::os::fd::OwnedFd) -> std::io::Result<std::os::unix::net::UnixListener> {
        use std::os::fd::AsRawFd;
        // SAFETY: a bound socket we own.
        if unsafe { libc::listen(fd.as_raw_fd(), libc::SOMAXCONN) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(std::os::unix::net::UnixListener::from(fd))
    }

    /// [`bind_cell_socket`] for a spawned session. A k2-ptyd session's
    /// listener is created and HELD by ptyd (PRD prd-k2-ptyd-v1 P44,
    /// `hold_unix_listener "cell:<sid>"`, 0600 in the same 0700 dir), so it
    /// outlives this daemon: an agent's `k2` call during a restart queues
    /// in the backlog, and the next daemon takes the same socket back
    /// ([`take_held_cell_listener`]) instead of rebinding. Every other
    /// session binds here as before.
    pub fn bind_cell_socket_for(
        session: &k2_core::terminal::DaemonPtySession,
    ) -> std::io::Result<std::os::unix::net::UnixListener> {
        if session.backend_name() == "ptyd" {
            if let Some(owner) = k2_core::terminal::ptyd::client::global().current_owner() {
                use std::os::unix::fs::PermissionsExt;
                let dir = cells_dir();
                std::fs::create_dir_all(&dir)?;
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
                let sid = session.session_id.to_string();
                let name = k2_core::terminal::ptyd::cell_listener_name(&sid);
                let held = owner.hold_unix_listener(&name, &cell_socket_path(&session.session_id), 0o600);
                return match held {
                    Ok(listener) => {
                        // ptyd bound and listens: list the inode for the
                        // kernel checks before the session uses it.
                        crate::agent_isolation_kernel::allow_session_hook(&sid);
                        Ok(listener)
                    }
                    Err(e) => bind_after_failed_hold(&session.session_id, &e, || {
                        owner.request(k2_ptyd::proto::Request::ReleaseFd { name: name.clone() })
                    }),
                };
            }
        }
        bind_cell_socket(&session.session_id)
    }

    /// ptyd refused or botched `hold_unix_listener` (0.46.12: a reply with
    /// no fd). ptyd may still hold a listener at the cell's path, and the
    /// session's `K2_HOOK_SOCK` already names that path: left alone, every
    /// `k2` call from the session connects to a socket nobody accepts on
    /// (it waits out its timeout, or is refused once the backlog fills).
    /// So ask ptyd to let it go (a release unlinks the path), and only
    /// once it has answered bind the socket here, like a non-ptyd session.
    /// Such a cell is served but won't outlive a daemon restart: at
    /// adoption ptyd holds nothing for it and the daemon rebinds.
    ///
    /// The release must be answered BEFORE the bind (`release` unlinks the
    /// path; a release still in flight would unlink our new socket). When
    /// ptyd doesn't answer `ok`, the hold's error stands (today's TCP
    /// fallback).
    pub(crate) fn bind_after_failed_hold(
        session_id: &SessionId,
        hold_err: &std::io::Error,
        release: impl FnOnce() -> std::io::Result<k2_ptyd::proto::Reply>,
    ) -> std::io::Result<std::os::unix::net::UnixListener> {
        match release() {
            Ok(k2_ptyd::proto::Reply::Ok) => {
                k2_core::log_debug!(
                    "[hook-scoped] ptyd could not hold the cell listener for session={session_id} ({hold_err}); released it, binding it in the daemon"
                );
                bind_cell_socket(session_id)
            }
            other => Err(std::io::Error::other(format!(
                "{hold_err}; releasing ptyd's listener didn't answer ok: {other:?}"
            ))),
        }
    }

    /// Adoption (P44): the cell listener ptyd held across the restart, if
    /// it holds one for `session_id`. `Ok(None)`: it doesn't (a session
    /// spawned before ptyd held listeners); the caller rebinds.
    pub fn take_held_cell_listener(
        owner: &k2_core::terminal::ptyd::client::Owner,
        session_id: &SessionId,
    ) -> std::io::Result<Option<std::os::unix::net::UnixListener>> {
        let name = k2_core::terminal::ptyd::cell_listener_name(&session_id.to_string());
        Ok(owner.take_fd(&name)?.map(std::os::unix::net::UnixListener::from))
    }

    /// Resolve the dedicated sandbox-cell uid (`k2cell`) the SAME way the
    /// microVM worker's preflight + [`crate::cell_server`]'s peer-cred belt
    /// do: an explicit `K2_SANDBOX_CELL_UID` override first, then a passwd
    /// lookup by name. Returns `None` when neither resolves — on a host
    /// without the dedicated user (macOS dev, any flag-off box) the socket
    /// chown is simply skipped and the socket stays `0600` daemon-only.
    ///
    /// **Fail-closed:** a uid of 0 is REFUSED (mirrors the worker, which
    /// refuses to "drop" to root) — we never chown the socket to root, which
    /// would be a no-op widening rather than the intended scoping.
    ///
    /// P4-H6: superseded by the per-session [`crate::cell_uid_pool`] allocator —
    /// kept as the legacy shared-`k2cell` resolver (worker fallback parity + the
    /// unit tests below) but no longer on any live daemon path.
    #[allow(dead_code)]
    pub(crate) fn resolve_sandbox_cell_uid() -> Option<u32> {
        if let Ok(s) = std::env::var("K2_SANDBOX_CELL_UID") {
            return match s.trim().parse::<u32>() {
                Ok(0) | Err(_) => None,
                Ok(uid) => Some(uid),
            };
        }
        // getpwnam("k2cell"): the daemon runs OUTSIDE any jail, so NSS is
        // available here (unlike the worker's post-pivot drop, which is why it
        // caches numerically). One lookup at serve time per microVM cell.
        let name = std::ffi::CString::new("k2cell").ok()?;
        // SAFETY: `name` is a valid NUL-terminated C string kept alive across
        // the call; `getpwnam` returns a pointer into a static buffer (or
        // null). We read `pw_uid` out immediately and copy it.
        let pw = unsafe { libc::getpwnam(name.as_ptr()) };
        if pw.is_null() {
            return None;
        }
        let uid = unsafe { (*pw).pw_uid };
        if uid == 0 {
            None
        } else {
            Some(uid)
        }
    }

    /// Sandbox B2: make a **microVM-backed** cell's socket connectable by
    /// EXACTLY the dedicated `k2cell` uid (+ root) — scoped, never world.
    ///
    /// `bind_cell_socket` leaves the inode `0600` owned by the daemon (root).
    /// libkrun's unix-proxy performs the host-side `connect()` AS `k2cell`
    /// (the VMM priv-dropped to that uid; there is no guest→host idmap), so a
    /// root-owned `0600` inode gives it EACCES and the proxy silently drops
    /// bytes. We chown the inode to `cell_uid` while KEEPING mode `0600`: the
    /// owner (`k2cell`) now passes the rw check on `connect()`, and root (the
    /// daemon, which still holds the listener fd and runs `accept()`) bypasses
    /// perms regardless. The scope stays exactly `{k2cell, root}` — we never
    /// touch the mode bits, so this can never become a world/group widening.
    ///
    /// `cell_uid` MUST be the resolved dedicated uid from
    /// [`resolve_sandbox_cell_uid`] (uid 0 already refused there — fail-closed:
    /// the caller leaves the socket daemon-only when it doesn't resolve). The
    /// group is left unchanged (gid `-1`).
    ///
    /// Unix-only but compiles everywhere `#[cfg(unix)]` (libc::chown is
    /// portable across unixes); on macOS dev it is reachable only by an
    /// on-box test with a real second uid.
    pub(crate) fn set_cell_socket_owner(
        session_id: &SessionId,
        cell_uid: u32,
    ) -> std::io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let path = cell_socket_path(session_id);
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, e)
        })?;
        // SAFETY: `c_path` is a valid NUL-terminated path kept alive across the
        // call. gid `-1` (cast from u32::MAX) means "don't change the group" —
        // only the owner uid is set; the mode bits (0600) are untouched.
        let rc = unsafe {
            libc::chown(
                c_path.as_ptr(),
                cell_uid as libc::uid_t,
                u32::MAX as libc::gid_t,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }


    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cell_socket_path_is_under_run_cells_and_named_for_session() {
            let sid = SessionId::new();
            let path = cell_socket_path(&sid);
            assert!(
                path.ends_with(format!("{sid}.sock")),
                "socket file must be <session_id>.sock, got {path:?}",
            );
            // The home is the brand's (`~/.k2`, or brand k5's `~/.k5`).
            assert!(
                path.starts_with(k2_core::paths::k2_home().join("run").join("cells")),
                "socket must live under ~/.k2/run/cells/, got {path:?}",
            );
        }

        #[test]
        fn bind_creates_a_0600_socket_in_a_0700_dir() {
            use std::os::unix::fs::PermissionsExt;
            // Isolate $HOME so we don't touch the real ~/.k2. The HOME MUST
            // be short: a Unix socket path is capped at `SUN_LEN` (~104
            // bytes on macOS), and the real `/var/folders/...` temp dir
            // blows past it once `/.k2/run/cells/<uuid>.sock` is appended.
            // A short `/tmp` base (`TempHome::short`) keeps the bound path
            // under the limit. TempHome holds the ONE shared env lock —
            // HOME is process-global, and an unlocked swap here raced the
            // TempHome tests (path re-derived from HOME mid-test) — and
            // restores HOME + removes the dir on drop (even on panic).
            let _home = k2_core::test_env::TempHome::short();

            let sid = SessionId::new();
            let listener = bind_cell_socket(&sid).expect("bind per-cell socket");
            let path = cell_socket_path(&sid);
            assert!(path.exists(), "socket file must exist after bind");

            let sock_mode = std::fs::metadata(&path)
                .expect("stat socket")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(sock_mode, 0o600, "socket must be 0600, got {sock_mode:o}");

            let dir_mode = std::fs::metadata(cells_dir())
                .expect("stat cells dir")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "cells dir must be 0700, got {dir_mode:o}");

            drop(listener);
            // `_home` restores HOME + cleans up on drop.
        }

        /// 0.46.12: ptyd answered `hold_unix_listener` without the fd and
        /// kept a listener at the cell's path that nobody accepted on, so
        /// the session's `k2` calls (e.g. `k2 inbox read`) hit a dead
        /// socket. Once ptyd confirms the release, the daemon binds and
        /// SERVES the path itself: a client connects and is accepted.
        #[test]
        fn a_failed_hold_is_released_then_bound_and_served_here() {
            let _home = k2_core::test_env::TempHome::short();
            let sid = SessionId::new();
            let path = cell_socket_path(&sid);
            // ptyd's leftover: bound, never listening (connect is refused).
            std::fs::create_dir_all(cells_dir()).expect("cells dir");
            let leftover = std::os::unix::net::UnixDatagram::bind(&path).expect("leftover socket file");
            let hold_err = std::io::Error::other("hold_unix_listener: no fd in the reply");
            let mut released = false;
            let listener = bind_after_failed_hold(&sid, &hold_err, || {
                released = true;
                Ok(k2_ptyd::proto::Reply::Ok)
            })
            .expect("bound in the daemon after the release");
            assert!(released, "ptyd was asked to release its listener first");
            let mut client = std::os::unix::net::UnixStream::connect(&path).expect("the cell socket accepts connections");
            let (mut served, _) = listener.accept().expect("the daemon's listener accepts it");
            use std::io::{Read, Write};
            client.write_all(b"ping").expect("write");
            let mut got = [0u8; 4];
            served.read_exact(&mut got).expect("read");
            assert_eq!(&got, b"ping");
            drop(leftover);
        }

        /// When ptyd doesn't confirm the release, nothing is bound (a
        /// release still in flight would unlink the new socket): the hold's
        /// error stands and the session keeps the TCP fallback.
        #[test]
        fn a_failed_hold_whose_release_is_not_confirmed_binds_nothing() {
            let _home = k2_core::test_env::TempHome::short();
            let sid = SessionId::new();
            let hold_err = std::io::Error::other("hold_unix_listener: no fd in the reply");
            let err = bind_after_failed_hold(&sid, &hold_err, || {
                Ok(k2_ptyd::proto::Reply::Error { code: "busy".into(), detail: String::new() })
            })
            .expect_err("no bind without a confirmed release");
            let msg = err.to_string();
            assert!(msg.contains("no fd in the reply"), "keeps the hold's error: {msg}");
            assert!(msg.contains("didn't answer ok"), "says the release failed: {msg}");
            assert!(!cell_socket_path(&sid).exists(), "no socket was bound");
            let err = bind_after_failed_hold(&sid, &hold_err, || {
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "ptyd did not answer"))
            })
            .expect_err("no bind when ptyd doesn't answer");
            assert!(err.to_string().contains("ptyd did not answer"), "{err}");
            assert!(!cell_socket_path(&sid).exists(), "no socket was bound");
        }

        #[test]
        fn resolve_sandbox_cell_uid_honors_override_and_refuses_root() {
            // The shared resolver (reused by both cell_server's peer-cred belt
            // and the cell-socket chown) reads K2_SANDBOX_CELL_UID first.
            // Hold the shared env lock for the whole test; each EnvVar guard
            // below restores the previous value on drop (LIFO).
            let _env = crate::test_support::lock_home();

            // A concrete non-zero uid is taken verbatim.
            let _uid = k2_core::test_env::EnvVar::set("K2_SANDBOX_CELL_UID", "9001");
            assert_eq!(
                resolve_sandbox_cell_uid(),
                Some(9001),
                "explicit override uid must be returned"
            );

            // uid 0 is REFUSED — never chown the socket to root (fail-closed).
            let _uid = k2_core::test_env::EnvVar::set("K2_SANDBOX_CELL_UID", "0");
            assert_eq!(
                resolve_sandbox_cell_uid(),
                None,
                "uid 0 must be refused — never widen to root"
            );

            // Garbage parses to None (fail-closed), not a panic.
            let _uid = k2_core::test_env::EnvVar::set("K2_SANDBOX_CELL_UID", "not-a-number");
            assert_eq!(
                resolve_sandbox_cell_uid(),
                None,
                "unparseable override must fail-closed to None"
            );
        }

        #[test]
        fn set_cell_socket_owner_to_self_uid_is_a_noop_chown() {
            // We can't chown to a *different* uid without privilege, but
            // chowning the socket to our OWN euid is always permitted and
            // exercises the real `libc::chown` path + leaves the 0600 mode
            // bits untouched (the scope-preserving invariant). A real
            // cross-uid `k2cell` chown is only assertable on-box (Linux, with
            // the dedicated user) — noted in the report.
            use std::os::unix::fs::PermissionsExt;
            // Serialize with every other $HOME mutator (see the sibling
            // bind test): set_cell_socket_owner re-derives the socket
            // path from HOME, so a concurrent swap = chown on a path
            // that no longer exists (the exact flake this fixes). Short
            // HOME for the SUN_LEN cap; restored + removed on drop.
            let _home = k2_core::test_env::TempHome::short();

            let sid = SessionId::new();
            let listener = bind_cell_socket(&sid).expect("bind per-cell socket");
            let path = cell_socket_path(&sid);

            // SAFETY: geteuid is always safe.
            let euid = unsafe { libc::geteuid() };
            set_cell_socket_owner(&sid, euid).expect("chown socket to own euid");

            // Mode bits MUST remain 0600 — the chown never widens perms.
            let mode = std::fs::metadata(&path)
                .expect("stat socket")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "chown must leave mode 0600, got {mode:o}");

            drop(listener);
        }
    }
}

// Non-unix stub: UDS + peer-cred are unavailable; the daemon still
// compiles. The flag-gated call sites never reach these on Windows.
#[cfg(not(unix))]
mod stub {
    use k2_core::session::SessionId;
    use std::path::PathBuf;

    pub fn cell_socket_path(_session_id: &SessionId) -> PathBuf {
        PathBuf::from(".")
    }
    pub fn bind_cell_socket(_session_id: &SessionId) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "per-cell UDS is not supported on this platform",
        ))
    }
}

#[cfg(not(unix))]
pub use stub::{bind_cell_socket, cell_socket_path};

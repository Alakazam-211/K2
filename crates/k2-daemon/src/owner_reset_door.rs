//! The root owner reset's daemon side (0.46.20, root helper protocol 24,
//! `namespaces.ownerreset`; [`k2_root_proto::owner_reset`]).
//!
//! When no Owner of a Linux server can sign in, a person with root runs
//! `sudo k2 users reset-owner-password <login> --password-stdin`. The root
//! helper's root-only entry proves its caller (real uid 0, outside the
//! agents' slice and this daemon's unit), and hands this daemon a one-time
//! attestation and the new password on `~/.k2/owner-reset.sock`. That
//! socket is the only place the daemon takes an attestation: there is no
//! HTTP route for it.
//!
//! Before it looks at the request the daemon checks the peer itself, by the
//! kernel's facts: `SO_PEERCRED` uid 0, and its cgroup outside the agents'
//! slice, every agent's cgroup or scope and this daemon's own unit (the
//! vault socket's agent rule, [`crate::vault::human::in_agent_cgroup`]).
//! Then the attestation ([`check_attestation`]: this login, at most 60 s,
//! not expired) and its nonce, once. The installed helper must announce
//! `namespaces.ownerreset` (never the protocol number alone).
//!
//! Then, Owner logins only: the new password (the server's password rules),
//! temporary (chosen again at the next sign-in), every session and paired
//! phone of that login signed out, one auth-audit row (root, the caller's
//! pid and cgroup, the login, the time; never the password) and a notice
//! the owner sees in the app and on a paired phone: "Your password was
//! reset by an administrator of this server".

use std::collections::HashMap;
use std::sync::Mutex;

use k2_root_proto::owner_reset::{
    cgroup_outside_agents, check_attestation, Reply, Request, GREETING, HELPER_TOO_OLD, NAMESPACE, REQUEST_CAP, SOCKET_NAME, WIRE_V,
};
use zeroize::Zeroize;

use crate::vault::human::{daemon_unit, in_agent_cgroup, Judge};

/// The notice's title (the words the Steward set).
pub const NOTICE_TITLE: &str = "Your password was reset by an administrator of this server";

/// The auth-audit event name.
pub const AUDIT_EVENT: &str = "owner-password-reset-root";

/// The kernel's facts about the socket's peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub pid: u32,
    /// Its cgroup v2 path; `None` when it can't be read.
    pub cgroup: Option<String>,
}

/// The nonces taken, until they expire (single use).
#[derive(Default)]
pub struct Nonces(Mutex<HashMap<String, u64>>);

impl Nonces {
    /// `true` the first time `nonce` is seen before `expires_at`.
    pub fn take(&self, nonce: &str, expires_at: u64, now: u64) -> bool {
        let mut m = self.0.lock().unwrap_or_else(|p| p.into_inner());
        m.retain(|_, exp| *exp > now);
        if m.contains_key(nonce) {
            return false;
        }
        m.insert(nonce.to_string(), expires_at);
        true
    }
}

/// The installed root helper announces the owner reset: protocol 24 AND
/// `namespaces.ownerreset == true`.
pub fn helper_announces(st: &crate::root_helper::RootHelperState) -> bool {
    st.usable(k2_root_proto::version::OWNER_RESET_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.get("namespaces")).and_then(|n| n.get(NAMESPACE)).and_then(serde_json::Value::as_bool) == Some(true)
}

/// [`helper_announces`] for this box, probed again once when the cached
/// answer says no (the helper may have just been updated).
fn helper_ready() -> bool {
    if helper_announces(&crate::root_helper::state()) {
        return true;
    }
    crate::root_helper::invalidate();
    helper_announces(&crate::root_helper::state())
}

/// Every check before the login store is read: the peer (root, outside the
/// agents), the helper's flag, the attestation, its nonce (last, so a
/// refused request never uses one up).
///
/// The attestation is not signed: it is what a root peer says about
/// itself. Its protection is this function's own check of the peer
/// (`SO_PEERCRED` uid 0, outside the agents slice and the daemon's unit),
/// its nonce (once) and its 60 s life; nothing here is cryptographic.
pub fn admit(peer: &Peer, judge: &Judge, req: &Request, now: u64, helper_ok: bool, nonces: &Nonces) -> Result<(), Reply> {
    if peer.uid != 0 {
        return Err(Reply::refused("not_root", "only root, through the root helper, may use this socket"));
    }
    let Some(cg) = peer.cgroup.as_deref() else {
        return Err(Reply::refused("unidentified", "the caller's cgroup can't be read"));
    };
    let unit = judge.daemon_cgroup.as_deref().map(daemon_unit);
    if in_agent_cgroup(cg, judge) || cgroup_outside_agents(cg, unit).is_err() {
        return Err(Reply::refused("agent", "a root process started by an agent may not reset an owner's password: run it from your own root shell"));
    }
    if !helper_ok {
        return Err(Reply::refused("helper_old", HELPER_TOO_OLD));
    }
    if req.v != WIRE_V {
        return Err(Reply::refused("bad_request", "unknown request version"));
    }
    let a = &req.attestation;
    if let Err(why) = check_attestation(a, now) {
        return Err(Reply::refused("attestation", why));
    }
    if in_agent_cgroup(&a.caller_cgroup, judge) || cgroup_outside_agents(&a.caller_cgroup, unit).is_err() {
        return Err(Reply::refused("agent", "the attestation's caller runs among the agents"));
    }
    if !nonces.take(&a.nonce, a.expires_at, now) {
        return Err(Reply::refused("replayed", "this attestation was used already"));
    }
    Ok(())
}

/// The reset itself, once [`admit`] passed: Owner logins only (checked in
/// the same store write), temporary, sessions ended, audited, noticed. The
/// login's phones are read before the reset ends their sessions, so the
/// notice's push still reaches them ([`crate::reset_notice`]).
pub fn apply(req: &Request, peer: &Peer, notices: &dyn crate::reset_notice::Notices) -> Reply {
    let a = &req.attestation;
    let login = a.login.as_str();
    let actor = format!("root:pid={}", peer.pid);
    let detail = |outcome: &str| {
        serde_json::json!({
            "via": "root-helper",
            "callerUid": 0,
            "callerPid": a.caller_pid,
            "callerCgroup": a.caller_cgroup,
            "attestation": a.nonce.get(..8).unwrap_or(""),
            "result": outcome,
        })
    };
    let audit = |outcome: &str| {
        let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, login, outcome.to_string(), "root-helper", "-", "cli").with_actor(&actor);
        if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail(outcome)) {
            k2_core::log_debug!("[owner-reset] WARN audit: {e}");
        }
    };
    const NOT_OWNER: &str = concat!("owner logins only: for anyone else, an Owner uses ", k2_core::cli_name!(), " users set-password or a reset link");
    let phones = notices.phones(login);
    let res = k2_core::connect_users::reset_password_vouched(login, &req.password, true, |r, _disabled| r == k2_core::connect_users::Role::Owner, NOT_OWNER);
    match res {
        Ok(ended) => {
            audit("ok");
            let when = chrono::Utc::now().format("%Y-%m-%d %H:%M UTC");
            let body = format!(
                "An administrator of this server reset the password of your login {login} from a root shell on the server ({when}). \
                 Every session and paired phone of {login} was signed out, and you choose a new password the next time you sign in. \
                 If you didn't ask for this, tell the people who run this server."
            );
            notices.file(NOTICE_TITLE, &body, login, phones);
            Reply { ok: true, login: Some(login.to_string()), must_change_password: Some(true), sessions_ended: Some(ended), ..Reply::default() }
        }
        Err(e) => {
            let code = if e == NOT_OWNER {
                "not_an_owner"
            } else if e.contains("not found") {
                "no_such_login"
            } else {
                "password_rules"
            };
            audit(&format!("refused:{code}"));
            Reply::refused(code, e)
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The socket's path in this daemon's K2 home.
pub fn socket_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join(SOCKET_NAME)
}

/// Bind `~/.k2/owner-reset.sock` (0600) and serve it (Linux). Every 30 s
/// the path is checked: when it is gone or is another file (an agent can
/// unlink it, or link another socket over it), it is bound again.
#[cfg(unix)]
pub fn serve(home: &std::path::Path) {
    let path = socket_path(home);
    let nonces = std::sync::Arc::new(Nonces::default());
    tokio::spawn(async move {
        loop {
            let Some((l, ino)) = bind(&path) else {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                continue;
            };
            let mut backoff = k2_core::accept_backoff::AcceptBackoff::new("[owner-reset] owner-reset.sock");
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
            tick.tick().await;
            loop {
                tokio::select! {
                    a = l.accept() => match a {
                        Ok((s, _)) => {
                            backoff.on_accept();
                            tokio::spawn(handle_conn(s, nonces.clone(), None));
                        }
                        Err(e) => {
                            if let Some(pause) = backoff.on_error(&e) {
                                tokio::time::sleep(pause).await;
                                continue;
                            }
                            k2_core::log_debug!("[owner-reset] accept: {e}");
                            break;
                        }
                    },
                    _ = tick.tick() => {
                        if inode_of(&path) != Some(ino) {
                            k2_core::log_debug!("[owner-reset] the socket's path changed; binding it again");
                            break;
                        }
                    }
                }
            }
        }
    });
}

#[cfg(unix)]
fn inode_of(path: &std::path::Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).ok().map(|m| m.ino())
}

/// A fresh listener at `path` (0600) and its inode.
#[cfg(unix)]
pub(crate) fn bind(path: &std::path::Path) -> Option<(tokio::net::UnixListener, u64)> {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::remove_file(path);
    let listener = match std::os::unix::net::UnixListener::bind(path) {
        Ok(l) => l,
        Err(e) => {
            k2_core::log_debug!("[owner-reset] socket bind failed: {e}");
            return None;
        }
    };
    if std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).is_err() || listener.set_nonblocking(true).is_err() {
        return None;
    }
    let ino = inode_of(path)?;
    tokio::net::UnixListener::from_std(listener).ok().map(|l| (l, ino))
}

#[cfg(unix)]
fn peer_cgroup(pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    s.lines().find_map(|l| l.strip_prefix("0::").map(|p| p.trim().to_string()))
}

/// One connection: the peer's facts, one request (until the helper closes
/// its sending half), one answer line. `judge`: tests pass their own.
#[cfg(unix)]
pub async fn handle_conn(mut s: tokio::net::UnixStream, nonces: std::sync::Arc<Nonces>, judge: Option<Judge>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // The greeting first: the helper sends nothing until it has read it,
    // so a socket of the daemon's that isn't this one never gets a byte.
    if s.write_all(GREETING).await.is_err() {
        return;
    }
    let reply = 'r: {
        let Ok(cred) = s.peer_cred() else { break 'r Reply::refused("unidentified", "the caller can't be identified") };
        let mut buf = Vec::with_capacity(1024);
        let read = tokio::time::timeout(std::time::Duration::from_secs(10), (&mut s).take(REQUEST_CAP as u64 + 1).read_to_end(&mut buf)).await;
        if !matches!(read, Ok(Ok(_))) || buf.len() > REQUEST_CAP {
            buf.zeroize();
            // Read what is left (bounded) so the answer isn't lost to a
            // reset from unread bytes when the socket closes.
            let mut sink = Vec::new();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), (&mut s).take(256 * 1024).read_to_end(&mut sink)).await;
            sink.zeroize();
            break 'r Reply::refused("bad_request", "the request is too large or never ended");
        }
        let pid = cred.pid().and_then(|p| u32::try_from(p).ok()).unwrap_or(0);
        // Read now: the helper is still connected, waiting for the answer.
        let peer = Peer { uid: cred.uid(), pid, cgroup: (pid != 0).then(|| peer_cgroup(pid)).flatten() };
        let parsed = serde_json::from_slice::<Request>(&buf);
        buf.zeroize();
        let Ok(mut req) = parsed else { break 'r Reply::refused("bad_request", "the request can't be read") };
        let judge = judge.unwrap_or_else(crate::vault::human::this_judge);
        let helper_ok = if peer.uid == 0 { tokio::task::spawn_blocking(helper_ready).await.unwrap_or(false) } else { false };
        if let Err(r) = admit(&peer, &judge, &req, now_secs(), helper_ok, &nonces) {
            req.password.zeroize();
            log_refusal(&peer, &req, &r);
            break 'r r;
        }
        let out = tokio::task::spawn_blocking(move || {
            let r = apply(&req, &peer, &crate::reset_notice::Real);
            req.password.zeroize();
            r
        })
        .await;
        out.unwrap_or_else(|_| Reply::refused("internal", "the reset stopped"))
    };
    let mut line = serde_json::to_vec(&reply).unwrap_or_default();
    line.push(b'\n');
    let _ = s.write_all(&line).await;
    let _ = s.shutdown().await;
}

/// A refused request in the auth audit (the login it named, why; never the
/// password).
fn log_refusal(peer: &Peer, req: &Request, r: &Reply) {
    let code = r.code.as_deref().unwrap_or("refused");
    let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, &req.attestation.login, format!("refused:{code}"), "root-helper", "-", "cli")
        .with_actor(&format!("uid:{}:pid={}", peer.uid, peer.pid));
    let detail = serde_json::json!({ "via": "root-helper", "peerCgroup": peer.cgroup });
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[owner-reset] WARN audit: {e}");
    }
}

#[cfg(test)]
#[path = "owner_reset_door_tests.rs"]
mod tests;

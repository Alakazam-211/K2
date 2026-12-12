//! The root owner reset (protocol 24, `namespaces.ownerreset`): a person
//! with root on a Linux server sets a new password for one of its Owner
//! logins when no Owner can sign in:
//! `sudo /usr/local/libexec/k2-root-helper reset-owner-password <login>`.
//!
//! **Root runs only root's code.** The person runs the root helper itself
//! (root-owned, in a root-owned folder; it refuses to run otherwise), never
//! the `k2` CLI under sudo: that file is the server user's, so an agent
//! could have changed it. No shell and no Python run on the root side; the
//! helper asks for the password itself when its stdin is a terminal.
//!
//! **Who may.** The helper's root-only entry (never a catalog verb: it is
//! checked before [`crate::verbs::Verb::parse`], so the daemon's own sudo
//! rule has no class that reaches it) proves its caller by kernel facts:
//!
//! - the first process above the helper that isn't `sudo` (the person's
//!   shell) is not the daemon user, so an agent's use of the daemon's sudo
//!   rule for the helper is refused;
//! - every process above the helper up to pid 1, and the helper itself, is
//!   outside K2's agents slice ([`crate::agent_scope::TOP_SLICE`]) and
//!   outside the daemon's own service unit (where every agent without a
//!   scope of its own runs). A cgroup is inherited across fork and exec,
//!   so a root process an agent started (even through a full sudo rule) is
//!   refused. (`sudo systemd-run` and other ways of starting a process
//!   somewhere else entirely stay outside what this can see.)
//!
//! **What it hands over.** A one-time [`Attestation`] bound to the login,
//! good for [`TTL_SECS`], sent with the new password over the daemon's own
//! socket ([`SOCKET_NAME`] in the daemon user's K2 home). The attestation
//! is NOT signed: it is what a root peer says about itself, and its whole
//! protection is the daemon's own check of that peer (`SO_PEERCRED` uid 0,
//! outside the agents slice and the daemon's unit), its nonce (once) and
//! its expiry. Before it writes a byte the helper checks, by
//! `SO_PEERCRED`, that the socket's listener is the daemon unit's main
//! process running as the daemon user, and reads the daemon's
//! [`GREETING`] (the daemon's other sockets, a cell socket linked over
//! that path among them, never send it).
//!
//! The password comes on the helper's stdin only (at most
//! [`PASSWORD_CAP`] bytes, one line), never argv or the environment; both
//! sides wipe their copies once it is hashed.

use serde::{Deserialize, Serialize};

use crate::agent_scope::TOP_SLICE;

/// The helper's root-only entry: `reset-owner-password <login>`.
pub const ROOT_ARG: &str = "reset-owner-password";
/// What the daemon writes first on [`SOCKET_NAME`], before it reads
/// anything; the helper sends nothing until it has read exactly this.
pub const GREETING: &[u8] = b"owner-reset-socket v1\n";
/// Where the root helper lives (`helper_paths`: the self-updatable path
/// first, then the package-owned one).
pub const HELPER_PATHS: [&str; 2] = [crate::paths::HELPER_PATH, "/usr/lib/k2/k2-root-helper"];
/// `helper version`'s `namespaces` key.
pub const NAMESPACE: &str = "ownerreset";
/// The daemon's socket, in the daemon user's K2 home (`~/.k2`).
pub const SOCKET_NAME: &str = "owner-reset.sock";
/// How long an attestation is good for.
pub const TTL_SECS: u64 = 60;
/// The most the helper reads from stdin for the password.
pub const PASSWORD_CAP: usize = 1024;
/// The most the daemon reads for one request.
pub const REQUEST_CAP: usize = 8 * 1024;
/// The most the helper reads for the daemon's answer.
pub const REPLY_CAP: usize = 16 * 1024;
/// What both the CLI and the daemon say when the installed helper doesn't
/// announce [`NAMESPACE`].
pub const HELPER_TOO_OLD: &str = "this server's root helper is too old for an owner reset; update it";
/// The wire version of [`Request`].
pub const WIRE_V: u32 = 1;

/// A login name as the store keeps it: `^[a-z0-9_-]{2,64}$`.
pub fn login_ok(s: &str) -> bool {
    (2..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Whether `args` asks for the root-only entry at all (its first token).
pub fn is_root_entry(args: &[&str]) -> bool {
    args.first() == Some(&ROOT_ARG)
}

/// The login of an exact `reset-owner-password <login>`; anything else
/// (an extra token, a bad name) is `None`.
pub fn parse_argv<'a>(args: &[&'a str]) -> Option<&'a str> {
    match args {
        [a, login] if *a == ROOT_ARG && login_ok(login) => Some(login),
        _ => None,
    }
}

/// A nonce: 64 lowercase hex characters (32 random bytes).
pub fn nonce_ok(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What the helper proved about its caller, bound to one login and one
/// short window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Attestation {
    pub login: String,
    pub nonce: String,
    /// Unix seconds.
    pub issued_at: u64,
    pub expires_at: u64,
    /// The first non-sudo process above the helper.
    pub caller_pid: u32,
    /// Its real uid (always 0 in an attestation the helper made).
    pub caller_uid: u32,
    /// Its cgroup v2 path.
    pub caller_cgroup: String,
}

/// One request on the daemon's socket.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub v: u32,
    pub attestation: Attestation,
    pub password: String,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request").field("v", &self.v).field("attestation", &self.attestation).field("password", &"<hidden>").finish()
    }
}

/// The daemon's answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub must_change_password: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions_ended: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Reply {
    pub fn refused(code: &str, hint: impl Into<String>) -> Self {
        Reply { ok: false, code: Some(code.to_string()), hint: Some(hint.into()), ..Reply::default() }
    }
}

/// A cgroup v2 path a check may read: absolute, no `.` or `..` part.
fn cgroup_path_ok(cg: &str) -> bool {
    cg.starts_with('/') && !cg.split('/').any(|p| p == "." || p == "..")
}

/// `Ok` when `cg` is outside K2's agents slice and (when known) outside
/// the daemon's own unit `daemon_unit` (its agents' leaf, its `daemon/`
/// leaf, anything else under it). `Err` names which.
pub fn cgroup_outside_agents(cg: &str, daemon_unit: Option<&str>) -> Result<(), &'static str> {
    let cg = cg.trim_end_matches('/');
    if !cgroup_path_ok(cg) || cg.is_empty() {
        return Err("its cgroup can't be read as a path");
    }
    let top = format!("/{TOP_SLICE}");
    if cg == top || cg.starts_with(&format!("{top}/")) {
        return Err("it runs in the agents' slice");
    }
    if let Some(unit) = daemon_unit.map(|u| u.trim_end_matches('/')).filter(|u| !u.is_empty()) {
        if cg == unit || cg.starts_with(&format!("{unit}/")) {
            return Err("it runs inside the server's own service, where agents run");
        }
    }
    Ok(())
}

/// The daemon's unit from its main process's cgroup: the path minus a
/// trailing `/daemon` leaf, when what is left ends in a `.service` (a
/// system unit, or a user unit under `user@<uid>.service`). `None` for
/// anything else (a daemon not under systemd).
pub fn daemon_unit_of(main_cg: &str) -> Option<String> {
    let p = main_cg.trim().trim_end_matches('/');
    let base = p.strip_suffix(&format!("/{}", crate::agent_cgroup::DAEMON_LEAF)).unwrap_or(p);
    let last = base.rsplit('/').next()?;
    (cgroup_path_ok(base) && base.len() > 1 && last.ends_with(".service")).then(|| base.to_string())
}

/// The daemon's checks on an attestation it was handed on its socket, at
/// `now` (unix seconds): bound to a well-formed login and nonce, made for
/// a root caller outside the agents, at most [`TTL_SECS`] long, not from
/// the future, not expired. Single use is the daemon's (it keeps the
/// nonces it took).
pub fn check_attestation(a: &Attestation, now: u64) -> Result<(), &'static str> {
    if !login_ok(&a.login) {
        return Err("the attestation names no login");
    }
    if !nonce_ok(&a.nonce) {
        return Err("the attestation's nonce is malformed");
    }
    if a.caller_uid != 0 {
        return Err("the attestation is for a caller that isn't root");
    }
    if a.expires_at <= a.issued_at || a.expires_at - a.issued_at > TTL_SECS {
        return Err("the attestation's lifetime is wrong");
    }
    if a.issued_at > now.saturating_add(5) {
        return Err("the attestation is from the future");
    }
    if now >= a.expires_at {
        return Err("the attestation expired");
    }
    cgroup_outside_agents(&a.caller_cgroup, None).map_err(|_| "the attestation's caller runs among the agents")
}

/// The daemon user's home from `/etc/passwd`'s text.
pub fn home_of(passwd: &str, user: &str) -> Option<String> {
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 7 && f[0] == user && f[5].starts_with('/')).then(|| f[5].trim_end_matches('/').to_string())
    })
}

/// The socket's path under a home: `<home>/<name>/owner-reset.sock`, `name`
/// being the server's home folder there (`.k2`, or K5's own `.k5`).
pub fn socket_in_home(home: &str, name: &str) -> String {
    format!("{}/{name}/{SOCKET_NAME}", home.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(now: u64) -> Attestation {
        Attestation {
            login: "rosa".into(),
            nonce: "ab".repeat(32),
            issued_at: now,
            expires_at: now + TTL_SECS,
            caller_pid: 900,
            caller_uid: 0,
            caller_cgroup: "/user.slice/user-0.slice/session-4.scope".into(),
        }
    }

    #[test]
    fn the_argv_is_exact() {
        assert_eq!(parse_argv(&["reset-owner-password", "rosa"]), Some("rosa"));
        for bad in [
            &["reset-owner-password"][..],
            &["reset-owner-password", "rosa", "x"],
            &["reset-owner-password", "Rosa"],
            &["reset-owner-password", "r"],
            &["reset-owner-password", "ro sa"],
            &["reset-owner-password", "../x"],
            &["reset-owner-password", "--password=x"],
            &["owner-reset", "password", "rosa"],
        ] {
            assert_eq!(parse_argv(bad), None, "{bad:?}");
        }
        assert!(is_root_entry(&["reset-owner-password"]));
        assert!(!is_root_entry(&["helper", "version"]));
    }

    #[test]
    fn agents_and_the_daemon_unit_are_refused_by_cgroup() {
        let unit = "/system.slice/k2-daemon.service";
        assert_eq!(cgroup_outside_agents("/user.slice/user-1000.slice/session-3.scope", Some(unit)), Ok(()));
        assert_eq!(cgroup_outside_agents("/system.slice/ssh.service", Some(unit)), Ok(()));
        for cg in [
            "/k2agents.slice",
            "/k2agents.slice/k2agents-open.slice/k2-agent-ws1:0123456789abcdef.scope",
            "/k2agents.slice/k2agents-fenced.slice/k2-agent-ws1:0123456789abcdef.scope/sub",
            "/k2agents.slice/k2agents-open.slice/k2agents-open-anchor.service",
        ] {
            assert_eq!(cgroup_outside_agents(cg, Some(unit)), Err("it runs in the agents' slice"), "{cg}");
        }
        for cg in [unit, "/system.slice/k2-daemon.service/daemon", "/system.slice/k2-daemon.service/agents/a-ws1", "/system.slice/k2-daemon.service/agents"] {
            assert_eq!(cgroup_outside_agents(cg, Some(unit)), Err("it runs inside the server's own service, where agents run"), "{cg}");
        }
        // A prefix that isn't the unit, and a path that isn't one.
        assert_eq!(cgroup_outside_agents("/system.slice/k2-daemon.serviceX", Some(unit)), Ok(()));
        assert_eq!(cgroup_outside_agents("/k2agents.sliceX", None), Ok(()));
        assert!(cgroup_outside_agents("/user.slice/../k2agents.slice", None).is_err());
        assert!(cgroup_outside_agents("relative", None).is_err());
        assert!(cgroup_outside_agents("", None).is_err());
    }

    #[test]
    fn the_daemon_unit_comes_from_its_main_process() {
        assert_eq!(daemon_unit_of("/system.slice/k2-daemon.service/daemon").as_deref(), Some("/system.slice/k2-daemon.service"));
        assert_eq!(daemon_unit_of("/system.slice/k2-daemon.service").as_deref(), Some("/system.slice/k2-daemon.service"));
        assert_eq!(
            daemon_unit_of("/user.slice/user-1000.slice/user@1000.service/app.slice/k2.service").as_deref(),
            Some("/user.slice/user-1000.slice/user@1000.service/app.slice/k2.service")
        );
        assert_eq!(daemon_unit_of("/user.slice/user-1000.slice/session-2.scope"), None);
        assert_eq!(daemon_unit_of("/"), None);
    }

    /// A bite per rule: each field outside the rule refuses.
    #[test]
    fn an_attestation_is_short_lived_bound_and_for_root() {
        let now = 1_800_000_000;
        assert_eq!(check_attestation(&att(now), now), Ok(()));
        assert_eq!(check_attestation(&att(now), now + TTL_SECS - 1), Ok(()));
        assert_eq!(check_attestation(&att(now), now + TTL_SECS), Err("the attestation expired"));
        assert_eq!(check_attestation(&att(now), now + 3600), Err("the attestation expired"));
        assert_eq!(check_attestation(&att(now + 60), now), Err("the attestation is from the future"));
        assert_eq!(check_attestation(&Attestation { expires_at: now + TTL_SECS + 1, ..att(now) }, now), Err("the attestation's lifetime is wrong"));
        assert_eq!(check_attestation(&Attestation { expires_at: now, ..att(now) }, now), Err("the attestation's lifetime is wrong"));
        assert_eq!(check_attestation(&Attestation { caller_uid: 1000, ..att(now) }, now), Err("the attestation is for a caller that isn't root"));
        assert_eq!(check_attestation(&Attestation { login: "Rosa".into(), ..att(now) }, now), Err("the attestation names no login"));
        assert_eq!(check_attestation(&Attestation { nonce: "AB".repeat(32), ..att(now) }, now), Err("the attestation's nonce is malformed"));
        assert_eq!(check_attestation(&Attestation { nonce: "ab".repeat(31), ..att(now) }, now), Err("the attestation's nonce is malformed"));
        assert_eq!(
            check_attestation(&Attestation { caller_cgroup: "/k2agents.slice/k2agents-open.slice/k2-agent-w:0123456789abcdef.scope".into(), ..att(now) }, now),
            Err("the attestation's caller runs among the agents")
        );
    }

    #[test]
    fn the_wire_refuses_unknown_fields_and_never_prints_the_password() {
        let r = Request { v: WIRE_V, attestation: att(1), password: "hunter22-secret".into() };
        let s = serde_json::to_string(&r).expect("encode");
        assert_eq!(serde_json::from_str::<Request>(&s).expect("decode"), r);
        assert!(!format!("{r:?}").contains("hunter22-secret"));
        let mut v: serde_json::Value = serde_json::from_str(&s).expect("json");
        v["attestation"]["role"] = serde_json::json!("owner");
        assert!(serde_json::from_value::<Request>(v).is_err(), "an unknown attestation field");
    }

    #[test]
    fn the_home_comes_from_passwd() {
        let pw = "root:x:0:0:root:/root:/bin/bash\nk2:x:1001:1001::/home/k2:/bin/bash\nk2x:x:1002:1002::/srv/k2x/:/bin/bash\n";
        assert_eq!(home_of(pw, "k2").as_deref(), Some("/home/k2"));
        assert_eq!(home_of(pw, "k2x").as_deref(), Some("/srv/k2x"));
        assert_eq!(home_of(pw, "nobody"), None);
        assert_eq!(socket_in_home("/home/k2", ".k2"), "/home/k2/.k2/owner-reset.sock");
        assert_eq!(socket_in_home("/home/k2/", ".k5"), "/home/k2/.k5/owner-reset.sock");
    }
}

//! B-11's OS reads (build pack §4.5, §4.6, §4.12): the fixed commands,
//! the in-daemon runner the daemon wiring hands to
//! [`DaemonReads::os_command`](super::DaemonReads::os_command), and the
//! daemon-side client for the root helper's `compliance nft-input-policy`
//! ([`nft_input_policy_via_helper`]).
//!
//! Every command here is cache-only and never refreshes anything over the
//! network: no `softwareupdate -l`, no `apt update`, no `apt list`, no
//! `dnf` without `-C`, no `checkupdates` or `arch-audit` (K2 Q28). Each
//! runs with a fixed argv as the daemon's own user (never root, never
//! through the root helper), with `LC_ALL=C`, stdin closed, stdout capped,
//! stderr thrown away unread, and is killed at its timeout. A command that
//! is missing, fails or times out makes its check read unknown, never a
//! collector error.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::compliance::framework::{CollectError, ErrorCode};

/// One fixed OS read command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsCommand {
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub env: &'static [(&'static str, &'static str)],
    pub timeout: Duration,
    /// Bytes of stdout read; past it the run is `truncated` and killed.
    pub max_bytes: usize,
}

/// The C locale, so the output parses the same everywhere.
pub const OS_ENV: &[(&str, &str)] = &[("LC_ALL", "C"), ("LANG", "C")];
const PKG_TIMEOUT: Duration = Duration::from_secs(15);
const SHORT_TIMEOUT: Duration = Duration::from_secs(5);
const PKG_MAX_BYTES: usize = 4 * 1024 * 1024;
const SHORT_MAX_BYTES: usize = 256 * 1024;

/// macOS: the software update plist (root:wheel 0644) as XML. Never
/// `softwareupdate -l`: it contacts Apple.
pub const PLUTIL_SOFTWARE_UPDATE: OsCommand = OsCommand {
    program: "/usr/bin/plutil",
    args: &["-convert", "xml1", "-o", "-", "/Library/Preferences/com.apple.SoftwareUpdate.plist"],
    env: OS_ENV,
    timeout: SHORT_TIMEOUT,
    max_bytes: PKG_MAX_BYTES,
};
/// Debian and Ubuntu: a simulated upgrade from `/var/lib/apt/lists/` only.
pub const APT_SIMULATE: OsCommand = OsCommand {
    program: "/usr/bin/apt-get",
    args: &["-s", "-o", "Debug::NoLocking=1", "dist-upgrade"],
    env: OS_ENV,
    timeout: PKG_TIMEOUT,
    max_bytes: PKG_MAX_BYTES,
};
/// Fedora and RHEL with dnf4: cache only (`-C`).
pub const DNF4_SECURITY: OsCommand = OsCommand {
    program: "/usr/bin/dnf",
    args: &["-C", "-q", "updateinfo", "list", "--security"],
    env: OS_ENV,
    timeout: PKG_TIMEOUT,
    max_bytes: PKG_MAX_BYTES,
};
/// Fedora 41+ with dnf5: cache only (`-C`).
pub const DNF5_SECURITY: OsCommand = OsCommand {
    program: "/usr/bin/dnf",
    args: &["-C", "-q", "advisory", "list", "--security", "--updates"],
    env: OS_ENV,
    timeout: PKG_TIMEOUT,
    max_bytes: PKG_MAX_BYTES,
};
/// Arch: the local sync databases only.
pub const PACMAN_PENDING: OsCommand = OsCommand {
    program: "/usr/bin/pacman",
    args: &["-Qu"],
    env: OS_ENV,
    timeout: PKG_TIMEOUT,
    max_bytes: PKG_MAX_BYTES,
};
/// macOS FileVault.
pub const FDESETUP_STATUS: OsCommand = OsCommand {
    program: "/usr/bin/fdesetup",
    args: &["status"],
    env: OS_ENV,
    timeout: SHORT_TIMEOUT,
    max_bytes: SHORT_MAX_BYTES,
};
/// Linux block devices, inverse (each device with what it is built on),
/// full paths, names and types only.
pub const LSBLK_DEPENDENCIES: OsCommand = OsCommand {
    program: "/usr/bin/lsblk",
    args: &["-J", "-p", "-s", "-o", "NAME,KNAME,TYPE"],
    env: OS_ENV,
    timeout: SHORT_TIMEOUT,
    max_bytes: SHORT_MAX_BYTES,
};
/// The macOS application firewall.
pub const SOCKETFILTERFW_STATE: OsCommand = OsCommand {
    program: "/usr/libexec/ApplicationFirewall/socketfilterfw",
    args: &["--getglobalstate"],
    env: OS_ENV,
    timeout: SHORT_TIMEOUT,
    max_bytes: SHORT_MAX_BYTES,
};

/// Every command B-11 may run, for the never-refresh test (T-PAT-8).
pub const ALL_OS_COMMANDS: &[OsCommand] = &[
    PLUTIL_SOFTWARE_UPDATE,
    APT_SIMULATE,
    DNF4_SECURITY,
    DNF5_SECURITY,
    PACMAN_PENDING,
    FDESETUP_STATUS,
    LSBLK_DEPENDENCIES,
    SOCKETFILTERFW_STATE,
];

/// What a command gave. Never stderr: it is thrown away unread, so it can
/// reach no fact, log or error (R-9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OsOutput {
    /// `None` when it was killed (timeout or cap) or stopped by a signal.
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub timed_out: bool,
    /// More than `max_bytes` on stdout: reading stopped and it was killed.
    pub truncated: bool,
}

/// How a read went, as kept in facts.
pub(super) fn read_kind(r: &Result<OsOutput, CollectError>) -> &'static str {
    match r {
        Err(e) if e.code == ErrorCode::SourceMissing => "missing",
        Err(_) => "failed",
        Ok(o) if o.timed_out => "timeout",
        Ok(o) if o.truncated => "truncated",
        Ok(o) if o.exit_code != Some(0) => "failed",
        Ok(_) => "ok",
    }
}

/// The reason line of a read that wasn't ok.
pub(super) fn read_reason(what: &str, kind: &str) -> String {
    match kind {
        "missing" => format!("{what} couldn't be read: the command isn't on this server."),
        "timeout" => format!("{what} couldn't be read: the command timed out."),
        "truncated" => format!("{what} couldn't be read: the command's output was too long."),
        "parse" => format!("{what} couldn't be read: the command's output wasn't in a form this check reads."),
        _ => format!("{what} couldn't be read: the command failed."),
    }
}

/// Kills the child if it is still running when dropped.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Run `cmd` in the daemon (the daemon wiring's
/// [`super::DaemonReads::os_command`] calls this). As the daemon's user,
/// stdin closed, stderr to `/dev/null`, stdout read up to `max_bytes`, the
/// child killed at the timeout, at the cap and on drop. A missing program
/// is `source_missing`.
pub fn os_command_in_daemon(cmd: &OsCommand) -> Result<OsOutput, CollectError> {
    use std::process::{Command, Stdio};
    if !Path::new(cmd.program).is_file() {
        return Err(CollectError::unavailable("the command isn't installed on this server"));
    }
    let mut c = Command::new(cmd.program);
    c.args(cmd.args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).current_dir("/");
    for (k, v) in cmd.env {
        c.env(k, v);
    }
    let mut child = KillOnDrop(c.spawn().map_err(|_| CollectError::new(ErrorCode::CommandFailed, "the command couldn't be started"))?);
    let (tx, rx) = mpsc::channel::<(Vec<u8>, bool)>();
    if let Some(out) = child.0.stdout.take() {
        let cap = cmd.max_bytes;
        let _ = std::thread::Builder::new().name("k2-compliance-os-read".into()).spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(cap as u64 + 1).read_to_end(&mut buf);
            let over = buf.len() > cap;
            buf.truncate(cap);
            let _ = tx.send((buf, over));
        });
    }
    let deadline = Instant::now() + cmd.timeout;
    let mut got: Option<(Vec<u8>, bool)> = None;
    let mut timed_out = false;
    let mut exit_code = loop {
        if got.is_none() {
            got = rx.try_recv().ok();
        }
        if got.as_ref().is_some_and(|(_, over)| *over) {
            let _ = child.0.kill();
            let _ = child.0.wait();
            break None;
        }
        match child.0.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.0.kill();
                let _ = child.0.wait();
                timed_out = true;
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return Err(CollectError::new(ErrorCode::CommandFailed, "the command couldn't be waited for")),
        }
    };
    let (stdout, truncated) = match got.or_else(|| rx.recv_timeout(Duration::from_millis(500)).ok()) {
        Some(r) => r,
        None => {
            exit_code = None;
            (Vec::new(), false)
        }
    };
    Ok(OsOutput {
        exit_code: if truncated { None } else { exit_code },
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        timed_out,
        truncated,
    })
}

/// The newest mtime (unix ms) of the files in `dir` whose names end with
/// one of `suffixes`, plus the `extra` files. Metadata only; no link is
/// followed. `None` when there is none.
pub(super) fn newest_mtime_ms(dir: &Path, suffixes: &[&str], extra: &[PathBuf]) -> Option<i64> {
    let mut best: Option<i64> = None;
    let mut consider = |p: &Path| {
        if let Ok(m) = std::fs::symlink_metadata(p) {
            if m.is_file() {
                if let Some(ms) = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
                    let ms = i64::try_from(ms.as_millis()).unwrap_or(i64::MAX);
                    best = Some(best.map_or(ms, |b: i64| b.max(ms)));
                }
            }
        }
    };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if suffixes.iter().any(|s| name.ends_with(s)) {
                consider(&e.path());
            }
        }
    }
    for p in extra {
        consider(p);
    }
    best
}

/// The newest mtime of `<dir>/<each subfolder>/<rel>` (the dnf caches:
/// `/var/cache/dnf/<repo>/repodata/repomd.xml`).
pub(super) fn newest_in_subdirs_ms(dir: &Path, rel: &str) -> Option<i64> {
    let mut files = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                files.push(e.path().join(rel));
            }
        }
    }
    newest_mtime_ms(Path::new(""), &[], &files)
}

/// A fixed absolute path under `root` (`/` in the daemon; a temp folder in
/// tests).
pub(super) fn under(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}

// ── the root helper's `compliance nft-input-policy` (§4.12) ──────────

/// The root-helper protocol that added the op (`k2_root_proto::version::
/// COMPLIANCE_MIN_PROTOCOL`; k2-core doesn't link the protocol crate, so a
/// test pins the two equal).
pub const COMPLIANCE_MIN_PROTOCOL: u32 = 21;
/// The op's argv after the helper path. Fixed: nothing else is ever sent.
pub const NFT_INPUT_POLICY_ARGV: &[&str] = &["compliance", "nft-input-policy"];
/// The helper's cap on bytes read from `nft` (for the reason line).
pub const NFT_MAX_BYTES: usize = 64 * 1024;
/// A reply bigger than this isn't read.
const MAX_REPLY_BYTES: usize = 256 * 1024;

/// What the root helper's firewall read gave.
#[derive(Clone, Debug, PartialEq)]
pub enum NftRead {
    /// The reply body (put through an allow-list by the collector).
    Reply(Value),
    /// No root helper on this server (or `sudo -n` may not run it).
    NoHelper,
    /// The helper is older than the op: below [`COMPLIANCE_MIN_PROTOCOL`]
    /// or without `namespaces.compliance`. The op was never called.
    HelperTooOld,
    /// Not wired on this build.
    Unavailable,
    /// The op ran and failed.
    Failed(NftFailure),
}

/// Why the op failed: fixed codes; the helper's words are never kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NftFailure {
    /// `nft` wrote more than 64 KiB.
    Truncated,
    /// The helper killed `nft` at its timeout.
    Timeout,
    NftMissing,
    NftFailed,
    /// The helper refused this daemon as its caller.
    NotDaemon,
    /// The reply wasn't the op's JSON.
    Unreadable,
    Other,
}

impl NftFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            NftFailure::Truncated => "truncated",
            NftFailure::Timeout => "timeout",
            NftFailure::NftMissing => "nft_missing",
            NftFailure::NftFailed => "nft_failed",
            NftFailure::NotDaemon => "not_daemon",
            NftFailure::Unreadable => "unreadable",
            NftFailure::Other => "other",
        }
    }
}

/// Whether the helper that answered `helper version` with `version` has
/// the op: protocol at or above [`COMPLIANCE_MIN_PROTOCOL`] AND
/// `namespaces.compliance == true` (never the number alone).
pub fn helper_has_nft_input_policy(version: &Value) -> bool {
    let protocol = version.get("protocol").and_then(Value::as_u64).unwrap_or(0);
    let flag = version.pointer("/namespaces/compliance").and_then(Value::as_bool) == Some(true);
    protocol >= u64::from(COMPLIANCE_MIN_PROTOCOL) && flag
}

/// The daemon side of `compliance nft-input-policy`. The daemon wiring's
/// [`super::DaemonReads::nft_input_policy`] calls it with the probed
/// `helper version` JSON (`None` when there is no usable helper) and its
/// root-helper call (`root_helper::call(argv, None)`: `sudo -n <helper>
/// <argv>`, no stdin). An older helper is never called (T-ENC-21). The
/// call's error text is matched against the op's fixed words and dropped.
pub fn nft_input_policy_via_helper(version: Option<&Value>, call: impl FnOnce(&[String]) -> Result<Vec<u8>, String>) -> NftRead {
    let Some(version) = version else {
        return NftRead::NoHelper;
    };
    if !helper_has_nft_input_policy(version) {
        return NftRead::HelperTooOld;
    }
    let argv: Vec<String> = NFT_INPUT_POLICY_ARGV.iter().map(|a| a.to_string()).collect();
    match call(&argv) {
        Ok(bytes) if bytes.len() <= MAX_REPLY_BYTES => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) if v.is_object() => NftRead::Reply(v),
            _ => NftRead::Failed(NftFailure::Unreadable),
        },
        Ok(_) => NftRead::Failed(NftFailure::Unreadable),
        Err(text) => classify_helper_error(&text),
    }
}

fn classify_helper_error(text: &str) -> NftRead {
    if text.contains("unknown to it") {
        return NftRead::HelperTooOld;
    }
    NftRead::Failed(if text.contains("truncated") {
        NftFailure::Truncated
    } else if text.contains("timed out") {
        NftFailure::Timeout
    } else if text.contains("nft not installed") {
        NftFailure::NftMissing
    } else if text.contains("caller_not_daemon") {
        NftFailure::NotDaemon
    } else if text.contains("nft failed") || text.contains("not readable") {
        NftFailure::NftFailed
    } else {
        NftFailure::Other
    })
}

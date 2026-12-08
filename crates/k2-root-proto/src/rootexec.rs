//! `exec run` / `exec stop` (protocol 25, `namespaces.exec`,
//! `prd-agent-toolchains-v1` §6): one root command the daemon asks for on
//! an agent's behalf.
//!
//! The daemon decides **whether** (the agent's fence, the install class, a
//! person's card); the helper decides **how** and re-checks what it can on
//! its own:
//!
//! - the request is one JSON object on stdin ([`RunRequest`], at most
//!   [`STDIN_CAP`]), checked by [`RunRequest::check`];
//! - an `install` approval is classified again here
//!   ([`crate::sudo::classify_with_env`]: a repository install by package
//!   name, with no `VAR=value` word but `DEBIAN_FRONTEND`): a daemon that
//!   calls something else an install is refused ([`NOT_AN_INSTALL`]);
//! - the nonce is single use (the helper keeps the ones it saw until they
//!   expire, [`NONCE_FILE`]) and the request expires ([`MAX_VALID_SECS`]);
//! - `argv[0]` resolves on [`crate::sudo::ROOT_PATH`] (or is absolute) to a
//!   regular file owned by root and not group/other-writable, through
//!   folders (and links) that are all root's and not group/other-writable;
//! - `cwd` is opened one folder at a time, never through a link, and the
//!   command starts in that open folder ([`BAD_CWD`] when it can't be);
//! - it runs with a fixed environment ([`base_env`] plus the checked
//!   `VAR=value` words), stdin from the request (text only), in its own
//!   transient scope (`k2-root-run-<id>.scope`), killed at its timeout or
//!   by `exec stop <id>` (SIGTERM to the whole scope, a short grace, then
//!   SIGKILL to whatever is left in it);
//! - stdout and stderr are kept to [`OUTPUT_HEAD`] + [`OUTPUT_TAIL`] bytes
//!   each ([`RunResult`]).
//!
//! The audit line names the request id, the workspace, the approval kind
//! and its reference, and the argv's sha256; never stdin, never the output.

use serde::{Deserialize, Serialize};

use crate::sudo;

/// `exec run`'s stdin: one [`RunRequest`].
pub const STDIN_CAP: usize = 128 * 1024;
/// The wire version.
pub const WIRE_V: u32 = 1;
/// A request is valid at most this long after the daemon made it.
pub const MAX_VALID_SECS: u64 = 15 * 60;
/// Where the helper keeps the nonces it has seen (one `nonce expires_at`
/// a line; expired lines dropped on each write).
pub const NONCE_FILE: &str = "/var/lib/k2-root-helper/exec-nonces";
/// The most nonces kept at once (a full file refuses new runs until some
/// expire: `busy`).
pub const MAX_NONCES: usize = 4096;
/// Bytes kept from the start of each stream.
pub const OUTPUT_HEAD: usize = 64 * 1024;
/// Bytes kept from the end of each stream.
pub const OUTPUT_TAIL: usize = 192 * 1024;
/// The transient scope's unit prefix.
pub const SCOPE_PREFIX: &str = "k2-root-run-";

/// Refusal codes: the bare code on stderr, exit 2 (refused) or 3 (busy).
pub const NOT_AN_INSTALL: &str = "not_an_install";
pub const NONCE_USED: &str = "nonce_used";
pub const EXPIRED: &str = "expired";
pub const PROGRAM_NOT_FOUND: &str = "program_not_found";
pub const PROGRAM_NOT_ROOT_OWNED: &str = "program_not_root_owned";
pub const BAD_REQUEST: &str = "bad_request";
/// `cwd` isn't a folder the helper opens without following a link, or the
/// folder it opens isn't the one the daemon checked (`cwd_dev`/`cwd_ino`).
pub const BAD_CWD: &str = "bad_cwd";
/// The helper's `namespaces` flag for `exec run` with the checked folder's
/// identity (`cwd_dev`/`cwd_ino`). A helper with `exec` but not this
/// would refuse the request; the daemon asks for both.
pub const EXEC_CWD_FEATURE: &str = "execcwd";
/// How long a timed-out or stopped command has after SIGTERM before
/// whatever is left in its scope gets SIGKILL.
pub const STOP_GRACE_SECS: u64 = 5;

/// Why root runs this command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approval {
    /// An unfenced agent's install ([`crate::sudo::classify_with_env`]); no card.
    Install,
    /// A person allowed this exact argv on a card (`ref` = the request id).
    Card,
}

impl Approval {
    pub fn as_str(self) -> &'static str {
        match self {
            Approval::Install => "install",
            Approval::Card => "card",
        }
    }
}

/// `exec run`'s stdin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    pub v: u32,
    /// `rr_` + 16 lowercase hex: the scope's name and `exec stop`'s word.
    pub id: String,
    pub argv: Vec<String>,
    /// Absolute; `/` when the agent set none.
    pub cwd: String,
    /// The folder the daemon checked against the fenced workspaces: its
    /// device and inode (`stat`) at the check. The helper opens `cwd`
    /// without following a link, `fstat`s the open folder and refuses
    /// ([`BAD_CWD`]) unless they are these, so a folder renamed onto the
    /// path after the check never runs. Required (no default): a helper
    /// without the feature refuses the field (`deny_unknown_fields`), and
    /// this helper refuses a request without it. The daemon sends `exec
    /// run` only to a helper announcing [`EXEC_CWD_FEATURE`].
    pub cwd_dev: u64,
    pub cwd_ino: u64,
    /// Checked `VAR=value` words ([`crate::sudo::env_pair`]).
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Text piped to the command (`echo … | sudo tee …`); empty: none.
    #[serde(default)]
    pub stdin: String,
    pub timeout_secs: u32,
    /// The agent's workspace id (the audit line).
    pub workspace: String,
    /// 32 lowercase hex, single use.
    pub nonce: String,
    /// Unix seconds.
    pub issued_at: u64,
    pub expires_at: u64,
    pub approval: Approval,
    /// The card's request id for [`Approval::Card`]; empty for an install.
    #[serde(default, rename = "ref")]
    pub approval_ref: String,
}

fn hex_ok(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `rr_` + 16 lowercase hex.
pub fn run_id_ok(id: &str) -> bool {
    id.strip_prefix("rr_").is_some_and(|h| hex_ok(h, 16))
}

/// A workspace id as the audit line carries it.
fn workspace_ok(ws: &str) -> bool {
    !ws.is_empty() && ws.len() <= 128 && ws.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

impl RunRequest {
    /// Everything the helper can check without the clock or the disk.
    pub fn check(&self) -> Result<(), String> {
        if self.v != WIRE_V {
            return Err(format!("wire v{} (this helper speaks v{WIRE_V})", self.v));
        }
        if !run_id_ok(&self.id) {
            return Err("id is not rr_ + 16 hex".into());
        }
        sudo::check_argv(&self.argv).map_err(|r| r.message)?;
        if !sudo::abs_path_ok(&self.cwd) {
            return Err("cwd is not an absolute folder".into());
        }
        if self.env.len() > sudo::MAX_ENV {
            return Err("too many VAR=value words".into());
        }
        for (n, v) in &self.env {
            sudo::env_pair(&format!("{n}={v}")).map_err(|r| r.message)?;
        }
        if self.stdin.len() > sudo::MAX_STDIN || self.stdin.contains('\0') {
            return Err("stdin is too long or holds a NUL byte".into());
        }
        if !(1..=sudo::MAX_TIMEOUT_SECS).contains(&self.timeout_secs) {
            return Err("timeout out of range".into());
        }
        if !workspace_ok(&self.workspace) {
            return Err("workspace id".into());
        }
        if !hex_ok(&self.nonce, 32) {
            return Err("nonce is not 32 hex".into());
        }
        if self.expires_at <= self.issued_at || self.expires_at - self.issued_at > MAX_VALID_SECS {
            return Err("validity window".into());
        }
        match self.approval {
            Approval::Install if !self.approval_ref.is_empty() => Err("an install carries no card".into()),
            Approval::Card if !(1..=128).contains(&self.approval_ref.len()) || !workspace_ok(&self.approval_ref) => Err("a card approval names its request".into()),
            Approval::Install if sudo::classify_with_env(&self.argv, &self.env) == sudo::Use::Other => Err(NOT_AN_INSTALL.into()),
            _ => Ok(()),
        }
    }

    /// Parse and [`check`](Self::check) stdin.
    pub fn parse(stdin: &[u8]) -> Result<Self, String> {
        if stdin.len() > STDIN_CAP {
            return Err("request too large".into());
        }
        let r: RunRequest = serde_json::from_slice(stdin).map_err(|e| format!("request: {e}"))?;
        r.check()?;
        Ok(r)
    }

    /// The transient scope's unit name.
    pub fn scope_unit(&self) -> String {
        format!("{SCOPE_PREFIX}{}.scope", self.id)
    }

    /// The argv as one line for logs: each word shell-quoted when needed.
    pub fn argv_line(&self) -> String {
        argv_line(&self.argv)
    }
}

/// A word as a POSIX shell would need it quoted to mean itself.
pub fn shell_quote(w: &str) -> String {
    if !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b)) {
        w.to_string()
    } else {
        format!("'{}'", w.replace('\'', r"'\''"))
    }
}

/// The exact argv as one line (cards, audit, logs).
pub fn argv_line(argv: &[String]) -> String {
    argv.iter().map(|w| shell_quote(w)).collect::<Vec<_>>().join(" ")
}

/// The argv back from an [`argv_line`] (the `sudo.run` card's `argv=`
/// word). Strict: it accepts only what `argv_line` produces (one space
/// between words, a word bare only when it needs no quoting, a quoted word
/// in `shell_quote`'s own form), so a line that decodes always encodes back
/// to itself. `None` for anything else, an empty line included.
pub fn parse_argv_line(line: &str) -> Option<Vec<String>> {
    if line.is_empty() {
        return None;
    }
    let b = line.as_bytes();
    let mut i = 0;
    let mut out: Vec<String> = Vec::new();
    while i < b.len() {
        if !out.is_empty() {
            if b[i] != b' ' {
                return None;
            }
            i += 1;
        }
        let mut word: Vec<u8> = Vec::new();
        if b.get(i) == Some(&b'\'') {
            loop {
                // Inside quotes: everything up to the next `'`.
                i += 1;
                while i < b.len() && b[i] != b'\'' {
                    word.push(b[i]);
                    i += 1;
                }
                if i >= b.len() {
                    return None;
                }
                i += 1;
                // `'\''` is one literal quote, then the quoting goes on.
                if b[i..].starts_with(b"\\''") {
                    word.push(b'\'');
                    i += 2;
                    continue;
                }
                break;
            }
        } else {
            while i < b.len() && b[i] != b' ' {
                word.push(b[i]);
                i += 1;
            }
            if word.is_empty() {
                return None;
            }
        }
        out.push(String::from_utf8(word).ok()?);
    }
    (argv_line(&out) == line).then_some(out)
}

/// The environment every root command starts from, before the request's
/// `VAR=value` words.
pub fn base_env() -> Vec<(&'static str, &'static str)> {
    vec![
        ("PATH", sudo::ROOT_PATH),
        ("HOME", "/root"),
        ("USER", "root"),
        ("LOGNAME", "root"),
        ("SHELL", "/bin/sh"),
        ("LANG", "C.UTF-8"),
        ("TERM", "dumb"),
        ("DEBIAN_FRONTEND", "noninteractive"),
    ]
}

/// One stream as the helper keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Captured {
    /// The first [`OUTPUT_HEAD`] bytes (lossy UTF-8).
    pub head: String,
    /// The last [`OUTPUT_TAIL`] bytes when the stream was longer (else empty).
    #[serde(default)]
    pub tail: String,
    /// Bytes dropped between `head` and `tail`.
    #[serde(default)]
    pub dropped: u64,
}

impl Captured {
    /// Keep the head and tail of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        if bytes.len() <= OUTPUT_HEAD + OUTPUT_TAIL {
            return Captured { head: String::from_utf8_lossy(bytes).into_owned(), tail: String::new(), dropped: 0 };
        }
        let tail_start = bytes.len() - OUTPUT_TAIL;
        Captured {
            head: String::from_utf8_lossy(&bytes[..OUTPUT_HEAD]).into_owned(),
            tail: String::from_utf8_lossy(&bytes[tail_start..]).into_owned(),
            dropped: (tail_start - OUTPUT_HEAD) as u64,
        }
    }
}

/// `exec run`'s answer (stdout, exit 0 whenever the command ran, whatever
/// its own exit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunResult {
    pub ok: bool,
    pub id: String,
    /// The command's exit code; `None` when killed.
    pub exit: Option<i32>,
    /// `true` when the timeout killed it.
    #[serde(default)]
    pub timed_out: bool,
    /// `true` when `exec stop` killed it.
    #[serde(default)]
    pub stopped: bool,
    pub stdout: Captured,
    pub stderr: Captured,
    pub millis: u64,
}

/// The verbs (`exec run`, `exec stop <id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecVerb {
    Run,
    Stop { id: String },
}

impl ExecVerb {
    pub fn parse(rest: &[&str]) -> Option<Self> {
        match rest {
            ["run"] => Some(ExecVerb::Run),
            ["stop", id] if run_id_ok(id) => Some(ExecVerb::Stop { id: id.to_string() }),
            _ => None,
        }
    }

    pub fn tail(&self) -> Vec<String> {
        match self {
            ExecVerb::Run => vec!["run".into()],
            ExecVerb::Stop { id } => vec!["stop".into(), id.clone()],
        }
    }

    /// The daemon's only.
    pub fn class(&self) -> crate::verbs::Class {
        crate::verbs::Class::Daemon
    }

    pub fn stdin_cap(&self) -> Option<usize> {
        matches!(self, ExecVerb::Run).then_some(STDIN_CAP)
    }

    /// Never the global lock: a 60-minute install must not hold every other
    /// root step. The nonce file takes its own short lock.
    pub fn takes_lock(&self) -> bool {
        false
    }

    pub fn catalog() -> Vec<Self> {
        vec![ExecVerb::Run, ExecVerb::Stop { id: "rr_0123456789abcdef".into() }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> RunRequest {
        RunRequest {
            v: WIRE_V,
            id: "rr_0123456789abcdef".into(),
            argv: vec!["apt-get".into(), "install".into(), "-y".into(), "build-essential".into()],
            cwd: "/".into(),
            cwd_dev: 2049,
            cwd_ino: 2,
            env: vec![],
            stdin: String::new(),
            timeout_secs: 600,
            workspace: "ws-1".into(),
            nonce: "0123456789abcdef0123456789abcdef".into(),
            issued_at: 1_000,
            expires_at: 1_000 + 900,
            approval: Approval::Install,
            approval_ref: String::new(),
        }
    }

    #[test]
    fn a_good_request_round_trips() {
        let r = req();
        let bytes = serde_json::to_vec(&r).expect("json");
        assert_eq!(RunRequest::parse(&bytes).expect("parse"), r);
        assert_eq!(r.scope_unit(), "k2-root-run-rr_0123456789abcdef.scope");
    }

    #[test]
    fn an_install_approval_for_something_else_is_refused() {
        let mut r = req();
        r.argv = vec!["useradd".into(), "bob".into()];
        assert_eq!(r.check(), Err(NOT_AN_INSTALL.to_string()));
        r.argv = vec!["apt-get".into(), "-o".into(), "DPkg::Pre-Invoke::=id".into(), "install".into(), "x".into()];
        assert_eq!(r.check(), Err(NOT_AN_INSTALL.to_string()));
        // Outside the narrowed class (12-08): a local file, a language installer.
        r.argv = vec!["dpkg".into(), "-i".into(), "./x.deb".into()];
        assert_eq!(r.check(), Err(NOT_AN_INSTALL.to_string()));
        r.argv = vec!["npm".into(), "i".into(), "-g".into(), "x".into()];
        assert_eq!(r.check(), Err(NOT_AN_INSTALL.to_string()));
        // An install with a `VAR=value` word but DEBIAN_FRONTEND.
        r.argv = req().argv;
        r.env = vec![("http_proxy".into(), "http://p:3128".into())];
        assert_eq!(r.check(), Err(NOT_AN_INSTALL.to_string()));
        r.env = vec![("DEBIAN_FRONTEND".into(), "noninteractive".into())];
        assert_eq!(r.check(), Ok(()));
        r.env = vec![("http_proxy".into(), "http://p:3128".into())];        // The same argv on a person's card is fine.
        r.approval = Approval::Card;
        r.approval_ref = "pr_1".into();
        assert_eq!(r.check(), Ok(()));
    }

    #[test]
    fn each_field_is_bounded() {
        type Change = Box<dyn Fn(&mut RunRequest)>;
        let bad: Vec<Change> = vec![
            Box::new(|r| r.v = 2),
            Box::new(|r| r.id = "rr_xyz".into()),
            Box::new(|r| r.cwd = "relative".into()),
            Box::new(|r| r.cwd = "/a/../b".into()),
            Box::new(|r| r.env = vec![("LD_PRELOAD".into(), "/x".into())]),
            Box::new(|r| r.stdin = "x".repeat(sudo::MAX_STDIN + 1)),
            Box::new(|r| r.timeout_secs = 0),
            Box::new(|r| r.timeout_secs = sudo::MAX_TIMEOUT_SECS + 1),
            Box::new(|r| r.nonce = "short".into()),
            Box::new(|r| r.expires_at = r.issued_at),
            Box::new(|r| r.expires_at = r.issued_at + MAX_VALID_SECS + 1),
            Box::new(|r| r.workspace = "ws 1".into()),
            Box::new(|r| r.approval_ref = "pr_1".into()),
            Box::new(|r| r.argv = vec![]),
        ];
        for (i, f) in bad.iter().enumerate() {
            let mut r = req();
            f(&mut r);
            assert!(r.check().is_err(), "case {i} must be refused");
        }
        let mut r = req();
        r.approval = Approval::Card;
        assert!(r.check().is_err(), "a card approval names its request");
    }

    #[test]
    fn unknown_fields_are_refused() {
        let mut j = serde_json::to_value(req()).expect("json");
        j["user"] = "bob".into();
        assert!(RunRequest::parse(&serde_json::to_vec(&j).expect("bytes")).is_err());
    }

    #[test]
    fn a_request_without_the_checked_folders_identity_is_refused() {
        // A daemon from before the field: this helper refuses it, never
        // runs without the comparison.
        for k in ["cwd_dev", "cwd_ino"] {
            let mut j = serde_json::to_value(req()).expect("json");
            j.as_object_mut().expect("object").remove(k);
            assert!(RunRequest::parse(&serde_json::to_vec(&j).expect("bytes")).is_err(), "{k}");
        }
    }

    #[test]
    fn output_keeps_head_and_tail() {
        let small = Captured::of(b"hello");
        assert_eq!((small.head.as_str(), small.dropped), ("hello", 0));
        let big = vec![b'x'; OUTPUT_HEAD + OUTPUT_TAIL + 10];
        let c = Captured::of(&big);
        assert_eq!((c.head.len(), c.tail.len(), c.dropped), (OUTPUT_HEAD, OUTPUT_TAIL, 10));
    }

    #[test]
    fn verbs_round_trip() {
        for v in ExecVerb::catalog() {
            let t = v.tail();
            let refs: Vec<&str> = t.iter().map(String::as_str).collect();
            assert_eq!(ExecVerb::parse(&refs), Some(v));
        }
        assert_eq!(ExecVerb::parse(&["stop", "rr_bad"]), None);
        assert_eq!(ExecVerb::parse(&["run", "extra"]), None);
    }

    #[test]
    fn argv_lines_quote_what_a_shell_would_split() {
        let a: Vec<String> = ["tee", "/etc/apt/sources.list.d/x.list", "a b", "it's"].iter().map(|s| s.to_string()).collect();
        assert_eq!(argv_line(&a), r"tee /etc/apt/sources.list.d/x.list 'a b' 'it'\''s'");
    }

    #[test]
    fn argv_lines_decode_back_to_the_same_argv() {
        let cases: Vec<Vec<&str>> = vec![
            vec!["systemctl", "restart", "nginx"],
            vec!["tee", "/etc/x.conf", "a b", "it's", "", "'", "''", "x'y'z", "$HOME", "a\\b", "ü"],
            vec!["sh", "-c", "echo 'hi' > /tmp/x; ls"],
        ];
        for c in cases {
            let argv: Vec<String> = c.iter().map(|s| s.to_string()).collect();
            let line = argv_line(&argv);
            assert_eq!(parse_argv_line(&line), Some(argv.clone()), "{line}");
        }
    }

    #[test]
    fn argv_lines_refuse_anything_argv_line_never_writes() {
        for bad in [
            "",
            " ls",
            "ls ",
            "ls  -l",
            "'ls'",
            "ls 'a b",
            "ls a'b'",
            "ls 'a''b'",
            "ls \"a b\"",
            "ls a\\ b",
            "ls $(id)",
            "ls\t-l",
        ] {
            assert_eq!(parse_argv_line(bad), None, "{bad:?}");
        }
    }
}

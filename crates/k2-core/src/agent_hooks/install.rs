//! The daemon-owned hook installer
//! (prd-daemon-activity-and-thread-working-v1 DA7–DA11, DA18; A2, A3, A9, A10).
//!
//! Moved out of `src-tauri/src/agent_hooks.rs` so a headless daemon has
//! hooks too. The daemon runs [`run`] after boot is ready and every
//! 10 minutes (self-heal); `POST /cli/hooks/install` runs it on demand.
//!
//! What it writes, all under an explicit `home` (never `crate::paths::home_dir`):
//! - `~/.k2/hooks/notify.sh` — [`generate_hook_script`], stamped
//!   `# k2-hook-version: <daemon version>`. An installer older than the
//!   on-disk stamp writes nothing at all (A10).
//! - K2 entries in `~/.claude/settings.json`, `~/.cursor/hooks.json` and
//!   `~/.gemini/settings.json`.
//!
//! Config writes are safe (DA8 / A2): a file that doesn't parse, or whose
//! root or `hooks` isn't an object, is left byte-identical and reported
//! `config_unreadable`. A K2 entry is any hook command containing
//! `/<home>/hooks/notify.sh`, where `<home>` is THIS build's home folder
//! (`.k2`, or a brand's own, e.g. `.k5-preview`), or the pre-0.40.37
//! `/.k2so/` path; K2 entries are replaced in place and every other tool's
//! entries are kept. A write is temp-file + rename, and only when the
//! parsed content changed.
//!
//! The match follows the brand (0.47.5): 0.46.18–0.47.4 matched only
//! `/.k2/hooks/notify.sh`, so a brand whose home is not `.k2` never found
//! its own entries and appended a full set on every pass (boot + every
//! 10 minutes), until `~/.claude/settings.json` passed Claude Code's size
//! limit and Claude skipped the whole file. A pass that finds more than one
//! of this build's entries for an event keeps one, after copying the file
//! to `settings.json.hooks-backup-<ms>` beside it (once: the next pass
//! finds no duplicates).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Map, Value};

use super::envelope::HookSource;
use crate::brand::PRODUCT_NAME;

/// Marks a K2 hook command in the K2 brand (home `.k2`). Other brands'
/// marks come from their home folder: [`Owner`].
pub const NOTIFY_FRAGMENT: &str = "/.k2/hooks/notify.sh";
/// The pre-0.40.37 path, still a K2 entry (replaced in place).
pub const LEGACY_NOTIFY_FRAGMENT: &str = "/.k2so/hooks/notify.sh";
/// The script's version stamp line prefix.
pub const VERSION_STAMP: &str = "# k2-hook-version: ";
/// Marks K2's Claude `statusLine` command (Usage v2, live limits) in the K2
/// brand; other brands: [`Owner`].
pub const STATUSLINE_FRAGMENT: &str = "/.k2/hooks/statusline.sh";

/// Whose entries a pass owns: the hook scripts under one home folder name
/// (`.k2`, or a brand's own). Built from the brand at run time, never
/// from the K2-only [`NOTIFY_FRAGMENT`], so a brand with its own home
/// finds (and replaces) the entries it wrote.
#[derive(Debug, Clone)]
pub struct Owner {
    home_dir: String,
    notify: String,
    statusline: String,
    /// K2's pre-0.40.37 `.k2so` entries are K2's too (the K2 home only).
    legacy: bool,
    /// K5 after its move: the marks of the entries it wrote under its own
    /// folder's name before ([`Owner::this_build`]).
    moved: Option<(String, String)>,
}

impl Owner {
    /// This build in the user home `home`: the folder it uses there
    /// (`paths::home_in_use`). K5 with its own `~/.k5` writes and owns that
    /// folder's entries only: K2's beside it stay K2's. After K5's move
    /// (`~/.k2` a link into `~/.k5`) it owns the entries it wrote under
    /// either name, so a "Start fresh" followed by the switch from K2
    /// leaves one entry per event, not two.
    pub fn this_build(home: &Path) -> Self {
        let used = crate::paths::home_in_use(home);
        let name = used.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| crate::paths::HOME_DIR_NAME.to_string());
        #[cfg_attr(not(all(unix, k2_bridge_receive)), allow(unused_mut))]
        let mut owner = Self::for_home_dir(&name);
        #[cfg(all(unix, k2_bridge_receive))]
        {
            let own = crate::paths::k5_home_in(home);
            if used != own && crate::k5_bridge::home_choice::decide(home) == crate::k5_bridge::home_choice::HomeChoice::K2Name {
                owner.moved = own.file_name().map(|n| Self::marks(&n.to_string_lossy()));
            }
        }
        owner
    }

    /// The marks (notify, statusline) of entries under `home_dir`.
    fn marks(home_dir: &str) -> (String, String) {
        (format!("/{home_dir}/hooks/notify.sh"), format!("/{home_dir}/hooks/statusline.sh"))
    }

    /// The owner of the scripts under `<home>/<home_dir>/hooks/`.
    pub fn for_home_dir(home_dir: &str) -> Self {
        let (notify, statusline) = Self::marks(home_dir);
        Self {
            home_dir: home_dir.to_string(),
            notify,
            statusline,
            legacy: home_dir == ".k2",
            moved: None,
        }
    }

    fn script(&self, home: &Path) -> PathBuf {
        home.join(&self.home_dir).join("hooks").join("notify.sh")
    }

    fn statusline_script(&self, home: &Path) -> PathBuf {
        home.join(&self.home_dir).join("hooks").join("statusline.sh")
    }

    /// A hook command that runs this owner's `notify.sh`.
    pub fn owns_command(&self, cmd: &str) -> bool {
        let cmd = fold_separators(cmd);
        cmd.contains(&self.notify)
            || (self.legacy && cmd.contains(LEGACY_NOTIFY_FRAGMENT))
            || self.moved.as_ref().is_some_and(|(notify, _)| cmd.contains(notify.as_str()))
    }

    /// A `statusLine.command` that runs this owner's `statusline.sh`.
    pub fn owns_statusline(&self, cmd: &str) -> bool {
        let cmd = fold_separators(cmd);
        cmd.contains(&self.statusline) || self.moved.as_ref().is_some_and(|(_, statusline)| cmd.contains(statusline.as_str()))
    }
}
/// At most one live-limits post per pane per this many seconds.
pub const STATUSLINE_MIN_POST_SECS: u32 = 15;
/// `X-K2-Hook-Version` the script sends.
pub const HOOK_PROTOCOL: u32 = 2;

/// Q1: at or above this Claude Code version the full §4 set is
/// registered; below it (or unknown), the base set.
pub const CLAUDE_FULL_SET_FLOOR: (u32, u32, u32) = (2, 1, 292);

/// §4: every Claude event K2 registers on the floor version and up.
pub const CLAUDE_FULL_SET: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "PermissionDenied",
    "Notification",
    "Stop",
    "StopFailure",
    "SubagentStart",
    "SubagentStop",
    "PostCompact",
    "SessionEnd",
];

/// DA9: the set for an unknown or older Claude.
pub const CLAUDE_BASE_SET: &[&str] = &[
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Stop",
    "SubagentStop",
    "SessionStart",
    "SessionEnd",
    "Notification",
];

/// DA10: tool events run `async: true` (full set only), so a slow daemon
/// never slows a tool call. Lifecycle events stay synchronous.
pub const CLAUDE_ASYNC_EVENTS: &[&str] =
    &["PreToolUse", "PostToolUse", "PostToolUseFailure", "SubagentStart"];

/// Cursor event → the word passed as `$1` (today's mapping).
pub const CURSOR_EVENTS: &[(&str, &str)] = &[
    ("beforeSubmitPrompt", "Start"),
    ("stop", "Stop"),
    ("beforeShellExecution", "PermissionRequest"),
    ("beforeMCPExecution", "PermissionRequest"),
];

/// Gemini CLI events.
pub const GEMINI_EVENTS: &[&str] = &["BeforeAgent", "AfterAgent", "AfterTool"];

/// Timeout on `claude --version` (DA9).
pub const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// `hooks/notify.sh` in the home this build uses in `home`.
pub fn script_path(home: &Path) -> PathBuf {
    crate::paths::home_in_use(home).join("hooks").join("notify.sh")
}

/// `hooks/statusline.sh` in the home this build uses in `home`.
pub fn statusline_script_path(home: &Path) -> PathBuf {
    crate::paths::home_in_use(home).join("hooks").join("statusline.sh")
}

fn claude_settings_path(home: &Path) -> PathBuf {
    home.join(".claude").join("settings.json")
}
fn cursor_hooks_path(home: &Path) -> PathBuf {
    home.join(".cursor").join("hooks.json")
}
/// DA18: the file the installer writes, which is also the file status reads.
fn gemini_settings_path(home: &Path) -> PathBuf {
    home.join(".gemini").join("settings.json")
}

// ── The script ───────────────────────────────────────────────────────────

/// The `notify.sh` body (DA11, A3). Stamped with `daemon_version`.
///
/// It reads ALL of stdin, forwards at most 1 MiB as the `POST /hook/event`
/// body (a larger payload goes as headers only, `X-K2-Hook-Truncated: 1`
/// plus the event name), tries the per-cell socket with the scoped Bearer
/// and then loopback TCP with the same scoped Bearer (never the owner
/// token), prints nothing, and always exits 0. The payload is held in
/// memory only, never in a file.
///
/// `home_dir` is the folder name of the home it is written into (`.k2`, or
/// K5's own `.k5`): it reads that home's port, never another daemon's.
pub fn generate_hook_script(daemon_version: &str, home_dir: &str) -> String {
    let send = if cfg!(windows) { &HOOK_SEND_WINDOWS } else { &HOOK_SEND_UNIX };
    format!(
        r#"#!/bin/bash
# {PRODUCT_NAME} agent lifecycle hook. DO NOT EDIT: managed by the {PRODUCT_NAME} daemon.
{VERSION_STAMP}{daemon_version}
#
# Agent CLIs (Claude Code, Cursor, Gemini) run this on lifecycle events.
# It forwards the CLI's raw hook JSON to the daemon (POST /hook/event).
# It prints nothing and always exits 0, so it can never block the agent.
# The hook command sets K2_HOOK_AGENT_PID=$PPID (the CLI's own pid) and
# K2_HOOK_SOURCE; the daemon checks the pid really is this pane's agent.

export LC_ALL=C
MAX_BODY={max_body}
PANE="${{K2_PANE_ID:-${{K2SO_PANE_ID:-}}}}"
SOURCE="${{K2_HOOK_SOURCE:-claude}}"
AGENT_PID="${{K2_HOOK_AGENT_PID:-}}"
SOCK="${{K2_HOOK_SOCK:-${{K2SO_HOOK_SOCK:-}}}}"
SCOPED="${{K2_HOOK_TOKEN:-${{K2SO_HOOK_TOKEN:-}}}}"
# A passport {PRODUCT_NAME} re-minted for this same session (its env one was lost).
if [ -n "${{K2_SECRETS_DIR:-}}" ] && [ -f "$K2_SECRETS_DIR/.k2-passport" ] && [ ! -L "$K2_SECRETS_DIR/.k2-passport" ]; then
    HEALED=""
    IFS= read -r HEALED <"$K2_SECRETS_DIR/.k2-passport" 2>/dev/null
    [ -n "$HEALED" ] && [ "${{HEALED%%.*}}" = "${{SCOPED%%.*}}" ] && SCOPED="$HEALED"
fi

# The payload: JSON as $1 (notify-style CLIs) or on stdin. Always drain
# stdin so the CLI never sees a broken pipe.
HINT=""
BODY=""
if [ -n "${{1:-}}" ] && [ "${{1:0:1}}" = "{{" ]; then
    BODY="$1"
else
    HINT="${{1:-}}"
    if [ ! -t 0 ]; then
        BODY="$(cat 2>/dev/null; printf x)"
        BODY="${{BODY%x}}"
    fi
fi

[ -z "$PANE" ] && exit 0

TRUNCATED=""
if [ "${{#BODY}}" -gt "$MAX_BODY" ]; then
    TRUNCATED=1
    for key in hook_event_name type event eventType; do
        if [[ "$BODY" =~ \"$key\"[[:space:]]*:[[:space:]]*\"([^\"]*)\" ]]; then
            HINT="${{BASH_REMATCH[1]}}"
            break
        fi
    done
    BODY=""
fi

HDR=(-H "Content-Type: application/json"
     -H "X-K2-Pane: $PANE"
     -H "X-K2-Hook-Source: $SOURCE"
     -H "X-K2-Hook-Version: {protocol}")
[ -n "$AGENT_PID" ] && HDR+=(-H "X-K2-Agent-Pid: $AGENT_PID")
[ -n "${{CLAUDE_CODE_VERSION:-}}" ] && HDR+=(-H "X-K2-Claude-Version: $CLAUDE_CODE_VERSION")
[ -n "$HINT" ] && HDR+=(-H "X-K2-Hook-Event: $HINT")
[ -n "$TRUNCATED" ] && HDR+=(-H "X-K2-Hook-Truncated: 1")

{how}

# Only the session passport authenticates a hook; without one, nothing
# is sent.
[ -z "$SCOPED" ] && exit 0

# Per-cell socket first, with the scoped token as a Bearer header.
# Sent once: TCP only when the socket took none of the event, that is the
# connect failed (curl 7) or the daemon answered with an error status
# (curl 22; its "not served on cell socket" 404 is one). Any other failure
# may have reached the daemon, which may have counted it: stop.
if [ -n "$SOCK" ] && [ -S "$SOCK" ]; then
    RC=0
    {sock_send} || RC=$?
    case "$RC" in
        7|22) ;;
        *) exit 0 ;;
    esac
fi

# Retry over loopback TCP with the SAME passport (the cell socket can be
# stale after a daemon restart; the port is read at exec time). The
# daemon accepts the passport there only for this session's own pane.
PORT="$(cat "$HOME/{home_dir}/heartbeat.port" 2>/dev/null)"
[ -z "$PORT" ] && exit 0
{tcp_send}
exit 0
"#,
        max_body = super::envelope::MAX_BODY_BYTES,
        protocol = HOOK_PROTOCOL,
        how = send.how,
        sock_send = send.sock,
        tcp_send = send.tcp,
    )
}

/// How `notify.sh` hands curl the token and the payload. Every arm passes
/// `--noproxy '*'`: a hook never reaches the daemon through a proxy.
struct HookSend {
    how: &'static str,
    sock: &'static str,
    tcp: &'static str,
}

/// Unix: the Authorization header as a curl config on fd 3, the payload on
/// stdin.
const HOOK_SEND_UNIX: HookSend = HookSend {
    how: r#"# Tokens never ride curl's argv (any OS user can read argv with `ps`):
# the Authorization header goes in a curl config on fd 3 (a here-string;
# stdin carries the payload). Tokens hold no `"` or `\`, so no escaping."#,
    sock: r#"printf '%s' "$BODY" | curl -sf --noproxy '*' -K /dev/fd/3 -X POST --unix-socket "$SOCK" \
        --connect-timeout 1 --max-time 2 "${HDR[@]}" \
        --data-binary @- "http://localhost/hook/event" >/dev/null 2>&1 \
        3<<<"header = \"Authorization: Bearer $SCOPED\"""#,
    tcp: r#"printf '%s' "$BODY" | curl -s --noproxy '*' -K /dev/fd/3 -X POST --connect-timeout 1 --max-time 2 \
    "${HDR[@]}" \
    --data-binary @- "http://127.0.0.1:$PORT/hook/event" >/dev/null 2>&1 \
    3<<<"header = \"Authorization: Bearer $SCOPED\"""#,
};

/// Windows (the CLIs run hooks in Git Bash): Git for Windows' curl is a
/// native program and can't open bash's `/dev/fd/3` (curl exit 26, so no
/// hook reached the daemon). The header and the payload both go to curl as
/// config on its stdin: still off argv, and the payload never in a file.
const HOOK_SEND_WINDOWS: HookSend = HookSend {
    how: r#"# Tokens never ride curl's argv (any OS user can read argv with `ps`).
# Windows: Git for Windows' curl can't open bash's /dev/fd/3, so the
# Authorization header and the payload both go to curl as config on its
# stdin, the payload escaped for curl's config parser (\ " CR LF).
k2_cfg() {
    local b="$BODY" bs='\' q='"'
    b="${b//"$bs"/"$bs$bs"}"
    b="${b//"$q"/"$bs$q"}"
    b="${b//$'\r'/"${bs}r"}"
    b="${b//$'\n'/"${bs}n"}"
    printf 'header = "Authorization: Bearer %s"\ndata-raw = "%s"\n' "$SCOPED" "$b"
}"#,
    sock: r#"k2_cfg | curl -sf --noproxy '*' -K - -X POST --unix-socket "$SOCK" \
        --connect-timeout 1 --max-time 2 "${HDR[@]}" \
        "http://localhost/hook/event" >/dev/null 2>&1"#,
    tcp: r#"k2_cfg | curl -s --noproxy '*' -K - -X POST --connect-timeout 1 --max-time 2 \
    "${HDR[@]}" \
    "http://127.0.0.1:$PORT/hook/event" >/dev/null 2>&1"#,
};

/// The Claude `statusLine` script (Usage v2, Q5). Claude Code (≥ 2.1.80)
/// pipes a JSON status payload to the statusLine command on every turn;
/// for a Claude.ai subscriber it carries `rate_limits` (the session and
/// weekly percent used). This forwards that payload to the daemon through
/// `notify.sh` (event `StatusLine`, the session passport, never the owner
/// token), wrapped with the session's `CLAUDE_CONFIG_DIR` so the daemon
/// knows which login it is. At most one post per pane per
/// [`STATUSLINE_MIN_POST_SECS`]. It prints nothing (the status line stays
/// empty, as with no statusLine) and always exits 0.
pub fn generate_statusline_script(daemon_version: &str) -> String {
    format!(
        r#"#!/bin/bash
# {PRODUCT_NAME} live usage limits (Claude statusLine). DO NOT EDIT: managed by the {PRODUCT_NAME} daemon.
{VERSION_STAMP}{daemon_version}
#
# Installed only when ~/.claude/settings.json had no statusLine of its own.
# Forwards Claude's `rate_limits` to the {PRODUCT_NAME} daemon; prints nothing.

export LC_ALL=C
PAYLOAD="$(cat 2>/dev/null; printf x)"
PAYLOAD="${{PAYLOAD%x}}"
case "$PAYLOAD" in
    *'"rate_limits"'*) ;;
    *) exit 0 ;;
esac
# A backgrounded Claude job inherits a pane's env but runs outside it.
[ -n "${{CLAUDE_JOB_DIR:-}}" ] && exit 0
PANE="${{K2_PANE_ID:-${{K2SO_PANE_ID:-}}}}"
[ -z "$PANE" ] && exit 0
[ -z "${{K2_HOOK_TOKEN:-${{K2SO_HOOK_TOKEN:-}}}}" ] && exit 0

SAFE="$(printf '%s' "$PANE" | tr -c 'A-Za-z0-9._-' '_' | tail -c 64)"
STAMP="${{TMPDIR:-/tmp}}/k2-statusline-$SAFE"
NOW="$(date +%s 2>/dev/null)"
case "$NOW" in ''|*[!0-9]*) NOW="" ;; esac
if [ -n "$NOW" ] && [ -f "$STAMP" ]; then
    LAST=""
    IFS= read -r LAST <"$STAMP" 2>/dev/null
    case "$LAST" in ''|*[!0-9]*) LAST="" ;; esac
    if [ -n "$LAST" ] && [ $((NOW - LAST)) -ge 0 ] && [ $((NOW - LAST)) -lt {min_post} ]; then
        exit 0
    fi
fi
[ -n "$NOW" ] && printf '%s' "$NOW" >"$STAMP" 2>/dev/null

DIR="${{CLAUDE_CONFIG_DIR:-}}"
case "$DIR" in *'"'*|*'\'*) DIR="" ;; esac
NOTIFY="$(dirname "$0")/notify.sh"
[ -x "$NOTIFY" ] || exit 0
printf '{{"k2_config_dir":"%s","statusline":%s}}' "$DIR" "$PAYLOAD" \
    | K2_HOOK_AGENT_PID=$PPID K2_HOOK_SOURCE=claude "$NOTIFY" StatusLine >/dev/null 2>&1
exit 0
"#,
        min_post = STATUSLINE_MIN_POST_SECS,
    )
}

/// The `statusLine.command` K2 registers.
pub fn statusline_command(script: &Path) -> String {
    let p = shell_escape(&shell_path(script));
    format!("[ -x {p} ] && {p} || true")
}

/// What the installer did with Claude's `statusLine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusLineState {
    /// The slot was empty; K2's feed is now there.
    Installed,
    /// K2's feed was already there, unchanged.
    Unchanged,
    /// The user has their own statusLine: never touched.
    UserOwned,
    /// K2's feed was removed (uninstall).
    Removed,
    /// Nothing of K2's there (uninstall).
    NotInstalled,
}

/// Install K2's statusLine only into an empty slot; never replace a
/// user's. On `remove`, take out only K2's.
fn apply_statusline(root: &mut Map<String, Value>, command: &str, remove: bool, owner: &Owner) -> StatusLineState {
    let current = root.get("statusLine").filter(|v| !v.is_null());
    let ours = current
        .and_then(|v| v.get("command"))
        .and_then(Value::as_str)
        .is_some_and(|c| owner.owns_statusline(c));
    if remove {
        if ours {
            root.remove("statusLine");
            return StatusLineState::Removed;
        }
        return if current.is_some() { StatusLineState::UserOwned } else { StatusLineState::NotInstalled };
    }
    if current.is_some() && !ours {
        return StatusLineState::UserOwned;
    }
    let want = json!({ "type": "command", "command": command, "padding": 0 });
    if current == Some(&want) {
        return StatusLineState::Unchanged;
    }
    root.insert("statusLine".to_string(), want);
    StatusLineState::Installed
}

/// The version stamped in a script body, if any.
pub fn script_stamp(body: &str) -> Option<String> {
    body.lines()
        .find_map(|l| l.strip_prefix(VERSION_STAMP))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The registered command for one CLI (A3): the `[ -x ]` guard is kept,
/// `$PPID` (expanded by the `sh -c` the CLI starts) is the CLI's own pid.
pub fn hook_command(script: &Path, source: HookSource, cursor_arg: Option<&str>) -> String {
    let p = shell_escape(&shell_path(script));
    let args = match cursor_arg {
        Some(a) => a.to_string(),
        None => "\"$@\"".to_string(),
    };
    format!(
        "[ -x {p} ] && K2_HOOK_AGENT_PID=$PPID K2_HOOK_SOURCE={} {p} {args} || true",
        source.as_str()
    )
}

/// The script path as the CLI's shell sees it. Windows CLIs run hooks in
/// Git Bash, which takes `D:/x/.k2/hooks/notify.sh`; writing '/' there also
/// keeps the [`NOTIFY_FRAGMENT`] / [`STATUSLINE_FRAGMENT`] match working.
fn shell_path(script: &Path) -> String {
    let s = script.to_string_lossy();
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}

/// `cmd` with Windows separators folded to '/' (an entry an older Windows
/// build wrote with backslashes), unchanged elsewhere.
fn fold_separators(cmd: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) {
        std::borrow::Cow::Owned(cmd.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(cmd)
    }
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

// ── Versions ─────────────────────────────────────────────────────────────

/// The first `x.y.z` in `s` (`"2.1.292 (Claude Code)"` → `(2,1,292)`).
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    for word in s.split(|c: char| !(c.is_ascii_digit() || c == '.')) {
        let mut parts = word.split('.');
        let (Some(a), Some(b), Some(c)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(a), Ok(b), Ok(c)) = (a.parse(), b.parse(), c.parse()) {
            return Some((a, b, c));
        }
    }
    None
}

/// The Claude events to register for `claude_version`, and whether that is
/// the full set (Q1).
pub fn claude_events_for(claude_version: Option<&str>) -> (&'static [&'static str], bool) {
    match claude_version.and_then(parse_version) {
        Some(v) if v >= CLAUDE_FULL_SET_FLOOR => (CLAUDE_FULL_SET, true),
        _ => (CLAUDE_BASE_SET, false),
    }
}

/// `claude --version`, resolved the way spawns resolve programs (A9): the
/// augmented login PATH, then [`crate::terminal::agent_spawn_guard`]. Under
/// a test shim dir only the shim runs; under a temp HOME a real `claude`
/// is never started. `None` when Claude isn't installed, refused, slow, or
/// prints no version.
pub fn probe_claude_version() -> Option<String> {
    let inherited = crate::terminal::login_path::process_path();
    let search = crate::terminal::login_path::augmented_path(&inherited);
    let guard = crate::terminal::agent_spawn_guard::GuardEnv::from_process();
    probe_version_with("claude", &search, &guard, VERSION_PROBE_TIMEOUT)
}

/// [`probe_claude_version`] with every input explicit (tests).
pub fn probe_version_with(
    program: &str,
    search_path: &str,
    guard: &crate::terminal::agent_spawn_guard::GuardEnv,
    timeout: Duration,
) -> Option<String> {
    let resolved = match crate::terminal::agent_spawn_guard::resolve_program(program, search_path, guard) {
        Ok(p) => p,
        Err(msg) => {
            crate::log_debug!("[agent-hooks] version probe skipped: {msg}");
            return None;
        }
    };
    let mut child = crate::bg_proc::command(&resolved)
        .arg("--version")
        .env("PATH", search_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                // Windows: `claude` is often `claude.cmd`, so the child is
                // cmd.exe with node under it; end the whole tree.
                #[cfg(windows)]
                let _ = crate::win_proc::terminate_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    child.stdout.take()?.take(4096).read_to_string(&mut out).ok()?;
    parse_version(&out).map(|(a, b, c)| format!("{a}.{b}.{c}"))
}

// ── Install gate (A10) ───────────────────────────────────────────────────

/// Whether this daemon may install hooks into `home`. `Err` carries the
/// reason it won't. `K2_HOOK_INSTALL=0` skips; so does a debug build whose
/// `HOME` is the user's real passwd home (a worktree or dev daemon would
/// otherwise rewrite the real `~/.claude/settings.json`). A debug build
/// under a temp HOME installs into that temp HOME.
pub fn install_gate(
    env_install: Option<&str>,
    is_debug_build: bool,
    home: &Path,
    passwd_home: Option<&Path>,
) -> Result<(), &'static str> {
    if let Some(v) = env_install {
        if matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off") {
            return Err("K2_HOOK_INSTALL=0");
        }
    }
    if is_debug_build {
        let same = match passwd_home {
            Some(real) => same_path(real, home),
            // No passwd entry to compare with (Windows): a debug build
            // never installs on its own.
            None => true,
        };
        if same {
            return Err("debug build on the real home");
        }
    }
    Ok(())
}

/// Why a build whose brand turns `install.agent_hooks` off (a side-by-side
/// build, brand/k5-preview) installs no hooks: they would rewrite the
/// same `~/.claude/settings.json` the installed app's hooks are in.
pub const BRAND_HOOKS_OFF: &str = "install.agent_hooks is off in this build's brand";

/// The brand switch before [`install_gate`]: `brand_on` false refuses.
pub fn brand_gate(brand_on: bool) -> Result<(), &'static str> {
    if brand_on {
        Ok(())
    } else {
        Err(BRAND_HOOKS_OFF)
    }
}

/// [`install_gate`] for this process, after the brand's switch.
pub fn install_gate_for_process(home: &Path) -> Result<(), &'static str> {
    brand_gate(crate::brand::install::AGENT_HOOKS)?;
    install_gate(
        std::env::var("K2_HOOK_INSTALL").ok().as_deref(),
        cfg!(debug_assertions),
        home,
        passwd_home().as_deref(),
    )
}

fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| dunce::canonicalize(&p).unwrap_or_else(|_| p.to_path_buf());
    a == b || canon(a) == canon(b)
}

/// The current user's home from the passwd database (never `$HOME`).
#[cfg(unix)]
pub fn passwd_home() -> Option<PathBuf> {
    use std::ffi::CStr;
    // SAFETY: getpwuid_r writes into the caller's buffers; we check the
    // result pointer before reading it.
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 4096];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = libc::getpwuid_r(libc::getuid(), &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result);
        if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
            return None;
        }
        let dir = CStr::from_ptr(pwd.pw_dir).to_string_lossy().into_owned();
        (!dir.is_empty()).then(|| PathBuf::from(dir))
    }
}

#[cfg(not(unix))]
pub fn passwd_home() -> Option<PathBuf> {
    None
}

// ── Reports ──────────────────────────────────────────────────────────────

/// What happened to `notify.sh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptState {
    Written,
    Unchanged,
    /// The on-disk stamp is newer than this daemon: nothing was written (A10).
    SkippedNewer,
    Error,
}

/// What happened to one CLI config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigState {
    Written,
    Unchanged,
    /// Didn't parse / root or `hooks` not an object: left untouched (A2).
    ConfigUnreadable,
    /// The CLI isn't set up on this machine (no config dir): skipped.
    Absent,
    /// Skipped because a newer daemon owns the hooks (A10).
    SkippedNewer,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptReport {
    pub path: String,
    pub state: ScriptState,
    /// The stamp found on disk before this run.
    pub on_disk_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliReport {
    pub cli: &'static str,
    pub path: String,
    pub state: ConfigState,
    /// Events with a K2 entry after this run.
    pub events: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Extra copies of K2's own entries this run removed (more than one
    /// per event: the 0.46.18–0.47.4 brand-home growth).
    #[serde(skip_serializing_if = "is_zero")]
    pub duplicates_removed: usize,
    /// Where the file was copied before those were removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    /// `install` | `remove`.
    pub action: &'static str,
    pub daemon_version: String,
    /// The detected Claude version (`None` = unknown → base set).
    pub claude_version: Option<String>,
    /// `full` | `base`.
    pub claude_event_set: &'static str,
    pub script: ScriptReport,
    pub clis: Vec<CliReport>,
    /// Claude's `statusLine` (live limits feed); `None` when Claude's
    /// config was not edited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statusline: Option<StatusLineState>,
}

impl InstallReport {
    /// Per-CLI problems a person should see (`hooks_install_failed`).
    pub fn failures(&self) -> Vec<Value> {
        let mut out = Vec::new();
        if self.script.state == ScriptState::Error {
            out.push(json!({ "cli": "notify-script", "error": self.script.error.clone().unwrap_or_default() }));
        }
        for c in &self.clis {
            match c.state {
                ConfigState::ConfigUnreadable => out.push(json!({
                    "cli": c.cli, "error": "config_unreadable", "path": c.path,
                })),
                ConfigState::Error => out.push(json!({
                    "cli": c.cli, "error": c.error.clone().unwrap_or_default(), "path": c.path,
                })),
                _ => {}
            }
        }
        out
    }
}

/// One installer run.
#[derive(Debug, Clone)]
pub struct InstallRequest<'a> {
    pub home: &'a Path,
    /// This daemon's version (the script stamp).
    pub daemon_version: &'a str,
    /// From [`probe_claude_version`] (the caller runs the probe).
    pub claude_version: Option<String>,
    /// Remove K2 entries instead of installing (`k2 hooks uninstall`, or
    /// the `agent_hooks` setting off). The script is left in place.
    pub remove: bool,
}

/// Install (or remove) K2's hooks under `req.home`.
pub fn run(req: &InstallRequest<'_>) -> InstallReport {
    run_for(req, &Owner::this_build(req.home))
}

/// [`run`] for the scripts (and entries) of `owner`: this build's home
/// folder in the daemon, a brand's home in tests.
pub fn run_for(req: &InstallRequest<'_>, owner: &Owner) -> InstallReport {
    let (claude_events, full) = claude_events_for(req.claude_version.as_deref());
    let script = owner.script(req.home);
    let mut report = InstallReport {
        action: if req.remove { "remove" } else { "install" },
        daemon_version: req.daemon_version.to_string(),
        claude_version: req.claude_version.clone(),
        claude_event_set: if full { "full" } else { "base" },
        script: ScriptReport {
            path: script.to_string_lossy().into_owned(),
            state: ScriptState::Unchanged,
            on_disk_version: None,
            error: None,
        },
        clis: Vec::new(),
        statusline: None,
    };

    let mut skip_newer = false;
    if !req.remove {
        match write_script(&script, req.daemon_version, generate_hook_script(req.daemon_version, &owner.home_dir)) {
            Ok((state, on_disk)) => {
                skip_newer = state == ScriptState::SkippedNewer;
                report.script.state = state;
                report.script.on_disk_version = on_disk;
            }
            Err(e) => {
                report.script.state = ScriptState::Error;
                report.script.error = Some(e);
            }
        }
    } else {
        report.script.on_disk_version = std::fs::read_to_string(&script)
            .ok()
            .and_then(|b| script_stamp(&b));
    }

    let claude_present = req.claude_version.is_some() || req.home.join(".claude").is_dir();
    let plans: [(&'static str, PathBuf, bool, Desired); 3] = [
        (
            "claude",
            claude_settings_path(req.home),
            claude_present,
            Desired::Nested(
                claude_events
                    .iter()
                    .map(|e| {
                        let async_ = full && CLAUDE_ASYNC_EVENTS.contains(e);
                        (e.to_string(), claude_group(&hook_command(&script, HookSource::Claude, None), async_))
                    })
                    .collect(),
            ),
        ),
        (
            "cursor",
            cursor_hooks_path(req.home),
            req.home.join(".cursor").is_dir(),
            Desired::Flat(
                CURSOR_EVENTS
                    .iter()
                    .map(|(e, arg)| {
                        (
                            e.to_string(),
                            json!({ "command": hook_command(&script, HookSource::Cursor, Some(arg)) }),
                        )
                    })
                    .collect(),
            ),
        ),
        (
            "gemini",
            gemini_settings_path(req.home),
            req.home.join(".gemini").is_dir(),
            Desired::Nested(
                GEMINI_EVENTS
                    .iter()
                    .map(|e| {
                        (e.to_string(), claude_group(&hook_command(&script, HookSource::Gemini, None), false))
                    })
                    .collect(),
            ),
        ),
    ];

    for (cli, path, present, desired) in plans {
        let path_str = path.to_string_lossy().into_owned();
        let state_only = |state: ConfigState| CliReport {
            cli,
            path: path_str.clone(),
            state,
            events: Vec::new(),
            error: None,
            duplicates_removed: 0,
            backup: None,
        };
        if skip_newer {
            report.clis.push(state_only(ConfigState::SkippedNewer));
            continue;
        }
        if !req.remove && !present && !path.exists() {
            report.clis.push(state_only(ConfigState::Absent));
            continue;
        }
        if req.remove && !path.exists() {
            report.clis.push(state_only(ConfigState::Absent));
            continue;
        }
        let desired = if req.remove { desired.emptied() } else { desired };
        let mut statusline: Option<StatusLineState> = None;
        if cli == "claude" && !req.remove {
            let feed = owner.statusline_script(req.home);
            if let Err(e) = write_script(&feed, req.daemon_version, generate_statusline_script(req.daemon_version)) {
                crate::log_debug!("[hooks] statusline script: {e}");
            }
        }
        let feed_command = statusline_command(&owner.statusline_script(req.home));
        let result = edit_config(&path, |root| {
            let dupes = apply(root, &desired, owner)?;
            if cli == "claude" {
                statusline = Some(apply_statusline(root, &feed_command, req.remove, owner));
            }
            Ok(dupes)
        });
        if cli == "claude" && result.is_ok() {
            report.statusline = statusline;
        }
        match result {
            Ok(edit) => report.clis.push(CliReport {
                cli,
                path: path_str,
                state: edit.state,
                events: k2_events(&edit.root, desired.is_flat(), owner),
                error: None,
                duplicates_removed: edit.duplicates_removed,
                backup: edit.backup.map(|b| b.to_string_lossy().into_owned()),
            }),
            Err(EditError::Unreadable) => report.clis.push(state_only(ConfigState::ConfigUnreadable)),
            Err(EditError::Io(e)) => {
                let mut r = state_only(ConfigState::Error);
                r.error = Some(e);
                report.clis.push(r);
            }
        }
    }
    report
}

/// Write `notify.sh` when this daemon's version is ≥ the on-disk stamp and
/// the bytes differ. Returns the state and the stamp found on disk.
fn write_script(path: &Path, version: &str, body: String) -> Result<(ScriptState, Option<String>), String> {
    let existing = std::fs::read_to_string(path).ok();
    let on_disk = existing.as_deref().and_then(script_stamp);
    if let Some(theirs) = on_disk.as_deref() {
        if let (Some(t), Some(m)) = (parse_version(theirs), parse_version(version)) {
            if t > m {
                return Ok((ScriptState::SkippedNewer, on_disk));
            }
        }
    }
    let state = if existing.as_deref() == Some(body.as_str()) {
        ScriptState::Unchanged
    } else {
        crate::fs_atomic::atomic_write_str(path, &body).map_err(|e| e.to_string())?;
        ScriptState::Written
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map_err(|e| e.to_string())?.permissions().mode();
        if mode & 0o777 != 0o755 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok((state, on_disk))
}

// ── Config editing ───────────────────────────────────────────────────────

/// The K2 entries one config should hold.
enum Desired {
    /// Claude / Gemini: `hooks.<Event>` = `[ {matcher?, hooks:[{type,command}]} ]`.
    Nested(Vec<(String, Value)>),
    /// Cursor: `hooks.<event>` = `[ {command} ]`.
    Flat(Vec<(String, Value)>),
}

impl Desired {
    fn emptied(self) -> Self {
        match self {
            Self::Nested(_) => Self::Nested(Vec::new()),
            Self::Flat(_) => Self::Flat(Vec::new()),
        }
    }
    fn is_flat(&self) -> bool {
        matches!(self, Self::Flat(_))
    }
}

fn claude_group(command: &str, async_: bool) -> Value {
    let mut hook = json!({ "type": "command", "command": command });
    if async_ {
        hook["async"] = Value::Bool(true);
    }
    json!({ "hooks": [hook] })
}

/// A command that runs the `notify.sh` of this build under `home`.
pub fn is_k2_command(home: &Path, cmd: &str) -> bool {
    Owner::this_build(home).owns_command(cmd)
}

fn hook_is_k2(hook: &Value, owner: &Owner) -> bool {
    hook.get("command").and_then(Value::as_str).is_some_and(|c| owner.owns_command(c))
}

enum EditError {
    Unreadable,
    Io(String),
}

/// What [`edit_config`] did.
struct Edit {
    state: ConfigState,
    root: Value,
    duplicates_removed: usize,
    backup: Option<PathBuf>,
}

/// Read → mutate → write-if-changed. A missing file starts as `{}`.
/// `mutate` returns how many duplicate K2 entries it removed; when that is
/// more than none, the file is first copied to
/// `<name>.hooks-backup-<ms>` beside it, and nothing is written if the
/// copy fails.
fn edit_config(
    path: &Path,
    mutate: impl FnOnce(&mut Map<String, Value>) -> Result<usize, EditError>,
) -> Result<Edit, EditError> {
    let original: Option<Value> = match std::fs::read(path) {
        Ok(bytes) => {
            let v: Value = serde_json::from_slice(&bytes).map_err(|_| EditError::Unreadable)?;
            Some(v)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(EditError::Io(e.to_string())),
    };
    let mut root = match &original {
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(EditError::Unreadable),
        None => Map::new(),
    };
    if root.get("hooks").is_some_and(|h| !h.is_object()) {
        return Err(EditError::Unreadable);
    }
    let duplicates_removed = mutate(&mut root)?;
    let after = Value::Object(root);
    let unchanged = match &original {
        Some(orig) => *orig == after,
        // A missing file that would only hold `{}` (an uninstall) is not created.
        None => after.as_object().is_some_and(|m| m.is_empty()),
    };
    if unchanged {
        return Ok(Edit { state: ConfigState::Unchanged, root: after, duplicates_removed: 0, backup: None });
    }
    let mut text = serde_json::to_string_pretty(&after).map_err(|e| EditError::Io(e.to_string()))?;
    text.push('\n');
    // Write through a symlinked config (dotfiles) instead of replacing the link.
    let target = dunce::canonicalize(&path).unwrap_or_else(|_| path.to_path_buf());
    let backup = if duplicates_removed > 0 && original.is_some() {
        Some(backup_copy(&target).map_err(EditError::Io)?)
    } else {
        None
    };
    crate::fs_atomic::atomic_write_str(&target, &text).map_err(|e| EditError::Io(e.to_string()))?;
    Ok(Edit { state: ConfigState::Written, root: after, duplicates_removed, backup })
}

/// Copy `target` to `<name>.hooks-backup-<ms>` beside it (a fresh name,
/// never over an earlier backup), keeping its mode. The path of the copy.
fn backup_copy(target: &Path) -> Result<PathBuf, String> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("no file name: {}", target.display()))?;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    let mut n = 0u32;
    let backup = loop {
        let suffix = if n == 0 { String::new() } else { format!("-{n}") };
        let candidate = target.with_file_name(format!("{name}.hooks-backup-{ms}{suffix}"));
        if !candidate.exists() {
            break candidate;
        }
        n += 1;
    };
    std::fs::copy(target, &backup).map_err(|e| format!("backup {}: {e}", backup.display()))?;
    Ok(backup)
}

/// Make `root.hooks` hold exactly `desired`'s K2 entries, in place.
/// Returns how many duplicate K2 entries were dropped (more than one in
/// one event's list; 0 on a healthy file).
fn apply(root: &mut Map<String, Value>, desired: &Desired, owner: &Owner) -> Result<usize, EditError> {
    let mut dupes = 0usize;
    let (wanted, flat) = match desired {
        Desired::Nested(w) => (w, false),
        Desired::Flat(w) => (w, true),
    };
    // Cursor ≤0.40.145 K2 wrote events at the file root; clear those.
    if flat {
        let legacy: Vec<String> = root
            .iter()
            .filter(|(k, v)| *k != "hooks" && *k != "version" && v.is_array())
            .map(|(k, _)| k.clone())
            .collect();
        for k in legacy {
            if let Some(Value::Array(arr)) = root.get_mut(&k) {
                let found = replace_k2(arr, None, true, owner);
                dupes += found.saturating_sub(1);
                if found > 0 && arr.is_empty() {
                    root.remove(&k);
                }
            }
        }
    }
    let has_hooks = root.contains_key("hooks");
    if wanted.is_empty() && !has_hooks {
        return Ok(dupes);
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(EditError::Unreadable)?;
    // Events that hold K2 entries but are no longer wanted.
    let stale: Vec<String> = hooks
        .keys()
        .filter(|k| !wanted.iter().any(|(w, _)| w == *k))
        .cloned()
        .collect();
    for k in stale {
        let Some(v) = hooks.get_mut(&k) else { continue };
        let Some(arr) = v.as_array_mut() else { continue };
        let found = replace_k2(arr, None, flat, owner);
        dupes += found.saturating_sub(1);
        if found > 0 && arr.is_empty() {
            hooks.remove(&k);
        }
    }
    for (event, entry) in wanted {
        match hooks.get_mut(event) {
            Some(Value::Array(arr)) => {
                dupes += replace_k2(arr, Some(entry.clone()), flat, owner).saturating_sub(1);
            }
            // Another tool's non-array value: not ours to rewrite.
            Some(_) => return Err(EditError::Unreadable),
            None => {
                hooks.insert(event.clone(), Value::Array(vec![entry.clone()]));
            }
        }
    }
    if flat && !wanted.is_empty() && !root.contains_key("version") {
        root.insert("version".to_string(), json!(1));
    }
    // An uninstall may leave `hooks: {}`; the key is the user's, so it stays.
    Ok(dupes)
}

/// Drop every K2 hook from `arr` and put `new` where the first one was (or
/// at the end). A group left with no hooks is dropped. Returns how many K2
/// hooks were found (0 = none; more than 1 = duplicates, all dropped).
fn replace_k2(arr: &mut Vec<Value>, new: Option<Value>, flat: bool, owner: &Owner) -> usize {
    let mut first: Option<usize> = None;
    let mut found = 0usize;
    let mut out: Vec<Value> = Vec::with_capacity(arr.len() + 1);
    for item in arr.drain(..) {
        if flat {
            if hook_is_k2(&item, owner) {
                found += 1;
                first.get_or_insert(out.len());
                continue;
            }
            out.push(item);
            continue;
        }
        let Some(hooks) = item.get("hooks").and_then(Value::as_array) else {
            out.push(item);
            continue;
        };
        let kept: Vec<Value> = hooks.iter().filter(|h| !hook_is_k2(h, owner)).cloned().collect();
        if kept.len() == hooks.len() {
            out.push(item);
            continue;
        }
        found += hooks.len() - kept.len();
        // A mixed group keeps its other hooks (and matcher); the K2 group
        // goes right after it.
        first.get_or_insert(if kept.is_empty() { out.len() } else { out.len() + 1 });
        if !kept.is_empty() {
            let mut group = item.clone();
            group["hooks"] = Value::Array(kept);
            out.push(group);
        }
    }
    if let Some(entry) = new {
        let at = first.unwrap_or(out.len());
        out.insert(at, entry);
    }
    *arr = out;
    found
}

/// Event names holding a K2 entry in `root.hooks`, sorted.
fn k2_events(root: &Value, flat: bool, owner: &Owner) -> Vec<String> {
    let is_k2 = |h: &Value| hook_is_k2(h, owner);
    let Some(hooks) = root.get("hooks").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out: Vec<String> = hooks
        .iter()
        .filter(|(_, v)| {
            v.as_array().is_some_and(|arr| {
                arr.iter().any(|item| {
                    if flat {
                        is_k2(item)
                    } else {
                        item.get("hooks")
                            .and_then(Value::as_array)
                            .is_some_and(|h| h.iter().any(is_k2))
                    }
                })
            })
        })
        .map(|(k, _)| k.clone())
        .collect();
    out.sort();
    out
}

// ── Read-only status (`/cli/hooks/status`) ───────────────────────────────

/// Per-CLI injection state read from disk: `{path, exists, injected,
/// events, configUnreadable}`, plus the script's path, presence and stamp.
/// DA18: Gemini is read from `~/.gemini/settings.json`, the file the
/// installer writes.
pub fn check_hook_injections(home: &Path) -> Value {
    let check = |cli: &str, path: PathBuf, flat: bool| -> Value {
        let path_str = path.to_string_lossy().into_owned();
        let Ok(bytes) = std::fs::read(&path) else {
            return json!({ "cli": cli, "path": path_str, "exists": false, "injected": false, "events": [], "configUnreadable": false });
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) if v.is_object() => {
                let events = k2_events(&v, flat, &Owner::this_build(home));
                json!({
                    "cli": cli,
                    "path": path_str,
                    "exists": true,
                    "injected": !events.is_empty(),
                    "events": events,
                    "configUnreadable": false,
                })
            }
            _ => json!({ "cli": cli, "path": path_str, "exists": true, "injected": false, "events": [], "configUnreadable": true }),
        }
    };
    let script = script_path(home);
    let stamp = std::fs::read_to_string(&script).ok().and_then(|b| script_stamp(&b));
    json!({
        "notify_script": {
            "path": script.to_string_lossy(),
            "exists": script.exists(),
            "version": stamp,
        },
        "claude": check("claude", claude_settings_path(home), false),
        "cursor": check("cursor", cursor_hooks_path(home), true),
        "gemini": check("gemini", gemini_settings_path(home), false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder this build uses in a home with no K2 (every temp home
    /// here).
    const OWN_HOME: &str = if cfg!(all(unix, k2_bridge_receive)) { ".k5" } else { crate::paths::HOME_DIR_NAME };
    #[cfg(unix)]
    use crate::terminal::agent_spawn_guard::GuardEnv;

    struct TempHome(PathBuf);
    impl TempHome {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let p = std::env::temp_dir().join(format!("k2-hooks-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&p).expect("temp home");
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn req(home: &Path, version: &str, claude: Option<&str>) -> InstallRequest<'static> {
        InstallRequest {
            home: Box::leak(home.to_path_buf().into_boxed_path()),
            daemon_version: Box::leak(version.to_string().into_boxed_str()),
            claude_version: claude.map(str::to_string),
            remove: false,
        }
    }

    fn read_json(p: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(p).expect("read config")).expect("valid json")
    }

    fn mtime(p: &Path) -> std::time::SystemTime {
        std::fs::metadata(p).expect("meta").modified().expect("mtime")
    }

    /// Every file under `root`, relative.
    fn tree(root: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).expect("read_dir").flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p.strip_prefix(root).expect("under root").to_path_buf());
                }
            }
        }
        out.sort();
        out
    }

    const SUPERSET: &str = "/opt/superset/hook.sh UserPromptSubmit";

    /// T-S1a: a Superset hook is kept, an unparsable file is untouched, and
    /// a second run writes nothing (mtime unchanged).
    #[test]
    fn t_s1a_keeps_other_tools_skips_unparsable_and_is_idempotent() {
        let home = TempHome::new("a");
        let h = home.path();
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        std::fs::create_dir_all(h.join(".gemini")).unwrap();
        std::fs::write(
            claude_settings_path(h),
            serde_json::to_string_pretty(&json!({
                "model": "opus",
                "hooks": { "UserPromptSubmit": [ { "hooks": [ { "type": "command", "command": SUPERSET } ] } ] }
            }))
            .unwrap(),
        )
        .unwrap();
        let broken = b"{ \"hooks\": { oops ";
        std::fs::write(gemini_settings_path(h), broken).unwrap();

        let r = run(&req(h, "0.44.3", Some("2.1.292 (Claude Code)")));
        assert_eq!(r.script.state, ScriptState::Written);
        assert_eq!(r.claude_event_set, "full");
        let claude = r.clis.iter().find(|c| c.cli == "claude").unwrap();
        assert_eq!(claude.state, ConfigState::Written);
        let gemini = r.clis.iter().find(|c| c.cli == "gemini").unwrap();
        assert_eq!(gemini.state, ConfigState::ConfigUnreadable);
        assert_eq!(std::fs::read(gemini_settings_path(h)).unwrap(), broken, "unparsable file is byte-identical");
        assert_eq!(r.clis.iter().find(|c| c.cli == "cursor").unwrap().state, ConfigState::Absent);
        assert!(!h.join(".cursor").exists(), "no config dir is invented for an absent CLI");

        let v = read_json(&claude_settings_path(h));
        assert_eq!(v["model"], "opus");
        let ups = v["hooks"]["UserPromptSubmit"].as_array().unwrap();
        assert_eq!(ups.len(), 2);
        assert_eq!(ups[0]["hooks"][0]["command"], SUPERSET, "Superset's entry kept, first");
        assert!(is_k2_command(h, ups[1]["hooks"][0]["command"].as_str().unwrap()));
        let mut keys: Vec<&String> = v["hooks"].as_object().unwrap().keys().collect();
        keys.sort();
        let mut want: Vec<&str> = CLAUDE_FULL_SET.to_vec();
        want.sort();
        assert_eq!(keys, want);
        assert_eq!(v["hooks"]["PreToolUse"][0]["hooks"][0]["async"], true);
        assert!(v["hooks"]["Stop"][0]["hooks"][0].get("async").is_none(), "lifecycle stays sync");
        let cmd = v["hooks"]["Stop"][0]["hooks"][0]["command"].as_str().unwrap();
        assert!(cmd.starts_with("[ -x '") && cmd.contains("K2_HOOK_AGENT_PID=$PPID K2_HOOK_SOURCE=claude") && cmd.ends_with("\"$@\" || true"), "{cmd}");

        let before_cfg = mtime(&claude_settings_path(h));
        let before_script = mtime(&script_path(h));
        std::thread::sleep(Duration::from_millis(20));
        let r2 = run(&req(h, "0.44.3", Some("2.1.292")));
        assert_eq!(r2.script.state, ScriptState::Unchanged);
        assert!(r2.clis.iter().all(|c| c.state != ConfigState::Written), "{:?}", r2.clis);
        assert_eq!(mtime(&claude_settings_path(h)), before_cfg);
        assert_eq!(mtime(&script_path(h)), before_script);
    }

    /// T-S1a+ (A2): malformed stays byte-identical, an old-format K2 entry
    /// is upgraded in place, uninstall keeps Superset. K2's own pass (the
    /// `.k2so` entries are K2's); K5 on its own home leaves them alone
    /// ([`k5s_own_home_leaves_k2s_old_entries`]).
    #[test]
    fn t_s1a_plus_upgrades_in_place_and_uninstalls_only_k2() {
        let k2 = Owner::for_home_dir(".k2");
        let run = |r: &InstallRequest<'_>| run_for(r, &k2);
        let home = TempHome::new("a2");
        let h = home.path();
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        let old_cmd = format!("[ -x '{}' ] && '{}' \"$@\" || true", h.join(".k2so/hooks/notify.sh").display(), h.join(".k2so/hooks/notify.sh").display());
        std::fs::write(
            claude_settings_path(h),
            serde_json::to_string(&json!({
                "hooks": {
                    "Stop": [
                        { "hooks": [ { "type": "command", "command": old_cmd } ] },
                        { "hooks": [ { "type": "command", "command": SUPERSET } ] }
                    ],
                    "PostToolUse": [
                        { "matcher": "Bash", "hooks": [ { "type": "command", "command": SUPERSET }, { "type": "command", "command": old_cmd } ] }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        run(&req(h, "0.44.3", None));
        let v = read_json(&claude_settings_path(h));
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2, "{stop:?}");
        let new_cmd = stop[0]["hooks"][0]["command"].as_str().unwrap();
        assert!(new_cmd.contains(NOTIFY_FRAGMENT) && new_cmd.contains("K2_HOOK_AGENT_PID"), "upgraded in place, first slot: {new_cmd}");
        assert_eq!(stop[1]["hooks"][0]["command"], SUPERSET);
        // Mixed group: the K2 hook leaves the matcher group, Superset stays in it.
        let ptu = v["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(ptu.len(), 2);
        assert_eq!(ptu[0]["hooks"][0]["command"], SUPERSET.to_string());
        assert_eq!(ptu[0]["matcher"], "Bash");
        assert!(k2.owns_command(ptu[1]["hooks"][0]["command"].as_str().unwrap()));
        // Base set (unknown version): no full-set-only event.
        assert!(v["hooks"].get("StopFailure").is_none());
        assert!(v["hooks"]["PreToolUse"][0]["hooks"][0].get("async").is_none(), "no async below the floor");

        let mut rm = req(h, "0.44.3", None);
        rm.remove = true;
        let r = run(&rm);
        assert_eq!(r.action, "remove");
        let v = read_json(&claude_settings_path(h));
        let hooks = v["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), 2, "only the events holding Superset survive: {hooks:?}");
        assert_eq!(hooks["Stop"][0]["hooks"][0]["command"], SUPERSET);
        assert_eq!(hooks["PostToolUse"][0]["hooks"][0]["command"], SUPERSET);
        assert!(!serde_json::to_string(&v).unwrap().contains("notify.sh"));
        assert!(k2.script(h).exists(), "uninstall leaves the script");
    }

    /// K5 on its own `~/.k5` (a computer with no K2): K2's old `.k2so`
    /// entries are K2's, kept as they are beside K5's own.
    #[cfg(all(unix, k2_bridge_receive))]
    #[test]
    fn k5s_own_home_leaves_k2s_old_entries() {
        let home = TempHome::new("k5-k2so");
        let h = home.path();
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        let old_cmd = format!("[ -x '{p}' ] && '{p}' \"$@\" || true", p = h.join(".k2so/hooks/notify.sh").display());
        std::fs::write(claude_settings_path(h), serde_json::to_string(&json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": old_cmd}]}]}})).unwrap()).unwrap();
        run(&req(h, "0.44.3", None));
        let stop = read_json(&claude_settings_path(h))["hooks"]["Stop"].as_array().unwrap().clone();
        assert_eq!(stop.len(), 2, "{stop:?}");
        assert_eq!(stop[0]["hooks"][0]["command"], old_cmd, "K2's entry, as it was");
        assert!(stop[1]["hooks"][0]["command"].as_str().unwrap().contains("/.k5/hooks/notify.sh"), "K5's own");
    }

    #[test]
    fn non_object_root_or_hooks_is_unreadable_and_untouched() {
        let home = TempHome::new("obj");
        let h = home.path();
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        for body in [&b"[1,2]"[..], &b"{\"hooks\": []}"[..], &b"{\"hooks\": {\"Stop\": \"x\"}}"[..]] {
            std::fs::write(claude_settings_path(h), body).unwrap();
            let r = run(&req(h, "0.44.3", None));
            assert_eq!(r.clis[0].state, ConfigState::ConfigUnreadable, "{}", String::from_utf8_lossy(body));
            assert_eq!(std::fs::read(claude_settings_path(h)).unwrap(), body);
            assert_eq!(r.failures().len(), 1);
        }
    }

    /// T-S1j (A10): an installer older than the on-disk stamp writes nothing.
    #[test]
    fn t_s1j_older_installer_writes_nothing() {
        let home = TempHome::new("j");
        let h = home.path();
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        run(&req(h, "0.45.0", Some("2.1.292")));
        let script_before = std::fs::read(script_path(h)).unwrap();
        // Drop the K2 entries so an older run would visibly re-add them.
        std::fs::write(claude_settings_path(h), b"{}").unwrap();
        let r = run(&req(h, "0.44.3", None));
        assert_eq!(r.script.state, ScriptState::SkippedNewer);
        assert_eq!(r.script.on_disk_version.as_deref(), Some("0.45.0"));
        assert!(r.clis.iter().all(|c| c.state == ConfigState::SkippedNewer));
        assert_eq!(std::fs::read(script_path(h)).unwrap(), script_before);
        assert_eq!(std::fs::read(claude_settings_path(h)).unwrap(), b"{}");
        // Same or newer version does write.
        assert_eq!(run(&req(h, "0.45.1", None)).script.state, ScriptState::Written);
    }

    #[test]
    fn cursor_entries_live_under_hooks_and_legacy_root_entries_are_cleared() {
        let home = TempHome::new("cur");
        let h = home.path();
        std::fs::create_dir_all(h.join(".cursor")).unwrap();
        let legacy = format!("[ -x '{p}' ] && '{p}' Start || true", p = crate::paths::home_in_use(&h).join("hooks/notify.sh").display());
        std::fs::write(
            cursor_hooks_path(h),
            serde_json::to_string(&json!({ "beforeSubmitPrompt": [ { "command": legacy } ], "hooks": { "afterFileEdit": [ { "command": "./fmt.sh" } ] } })).unwrap(),
        )
        .unwrap();
        let r = run(&req(h, "0.44.3", None));
        assert_eq!(r.clis.iter().find(|c| c.cli == "cursor").unwrap().state, ConfigState::Written);
        let v = read_json(&cursor_hooks_path(h));
        assert!(v.get("beforeSubmitPrompt").is_none(), "root-level legacy entry cleared: {v}");
        assert_eq!(v["version"], 1);
        assert_eq!(v["hooks"]["afterFileEdit"][0]["command"], "./fmt.sh");
        let cmd = v["hooks"]["beforeSubmitPrompt"][0]["command"].as_str().unwrap();
        assert!(cmd.contains("K2_HOOK_SOURCE=cursor") && cmd.contains(" Start || true"), "{cmd}");
        let status = check_hook_injections(h);
        assert_eq!(status["cursor"]["injected"], true);
        assert_eq!(status["cursor"]["events"].as_array().unwrap().len(), CURSOR_EVENTS.len());
    }

    /// DA18: status reads Gemini from `~/.gemini/settings.json`.
    #[test]
    fn gemini_status_reads_the_file_the_installer_writes() {
        let home = TempHome::new("gem");
        let h = home.path();
        std::fs::create_dir_all(h.join(".gemini")).unwrap();
        run(&req(h, "0.44.3", None));
        let s = check_hook_injections(h);
        assert_eq!(s["gemini"]["path"], gemini_settings_path(h).to_string_lossy().as_ref());
        assert_eq!(s["gemini"]["injected"], true);
        assert_eq!(s["gemini"]["events"], json!(["AfterAgent", "AfterTool", "BeforeAgent"]));
        assert_eq!(s["notify_script"]["version"], "0.44.3");
    }

    /// A42: the installer never writes outside `home`.
    #[test]
    fn installer_writes_only_under_home() {
        let outside = TempHome::new("outside");
        let home = TempHome::new("inside");
        let h = home.path();
        for d in [".claude", ".cursor", ".gemini"] {
            std::fs::create_dir_all(h.join(d)).unwrap();
        }
        let before = tree(outside.path());
        run(&req(h, "0.44.3", Some("2.1.292")));
        let mut rm = req(h, "0.44.3", None);
        rm.remove = true;
        run(&rm);
        assert_eq!(tree(outside.path()), before);
        for f in tree(h) {
            assert!(
                [".claude", ".cursor", ".gemini", OWN_HOME].iter().any(|d| f.starts_with(d)),
                "unexpected file {}",
                f.display()
            );
        }
    }

    #[test]
    fn version_sets_follow_the_floor() {
        assert_eq!(claude_events_for(Some("2.1.292 (Claude Code)")), (CLAUDE_FULL_SET, true));
        assert_eq!(claude_events_for(Some("2.2.0")), (CLAUDE_FULL_SET, true));
        assert_eq!(claude_events_for(Some("2.1.291")), (CLAUDE_BASE_SET, false));
        assert_eq!(claude_events_for(Some("garbage")), (CLAUDE_BASE_SET, false));
        assert_eq!(claude_events_for(None), (CLAUDE_BASE_SET, false));
        assert_eq!(parse_version("claude 10.20.30-beta"), Some((10, 20, 30)));
        // T-S1h (static half): the floor version's set still carries the
        // turn start and end. The live half is fixture capture (§11).
        let (full, _) = claude_events_for(Some("2.1.292"));
        assert!(full.contains(&"UserPromptSubmit") && full.contains(&"Stop"));
        for e in CLAUDE_BASE_SET {
            assert!(CLAUDE_FULL_SET.contains(e), "{e} is in the base set but not the full set");
        }
    }

    #[test]
    fn install_gate_rules() {
        let real = Path::new("/home/real");
        assert_eq!(install_gate(Some("0"), false, real, Some(real)), Err("K2_HOOK_INSTALL=0"));
        assert_eq!(install_gate(Some("off"), false, real, Some(real)), Err("K2_HOOK_INSTALL=0"));
        assert_eq!(install_gate(None, true, real, Some(real)), Err("debug build on the real home"));
        assert_eq!(install_gate(None, true, Path::new("/tmp/x"), Some(real)), Ok(()));
        assert_eq!(install_gate(None, false, real, Some(real)), Ok(()), "release builds install");
        assert_eq!(install_gate(Some("1"), false, real, None), Ok(()));
        assert_eq!(install_gate(None, true, Path::new("/tmp/x"), None), Err("debug build on the real home"));
    }

    /// A brand with `install.agent_hooks` off installs no hooks, whatever
    /// the environment says; brand/k2 has it on (today's behaviour).
    #[test]
    fn the_brand_switch_comes_first() {
        assert_eq!(brand_gate(false), Err(BRAND_HOOKS_OFF));
        assert_eq!(brand_gate(true), Ok(()));
        if !crate::brand::install::AGENT_HOOKS {
            assert_eq!(install_gate_for_process(Path::new("/tmp/x")), Err(BRAND_HOOKS_OFF));
        }
    }

    #[cfg(unix)]
    fn write_exe(path: &Path, body: &str) {
        crate::test_env::write_executable(path, body);
    }

    /// T-S1g (A9): a real-looking `claude` on PATH under a temp HOME is
    /// never started by the probe; a test shim is.
    #[cfg(unix)]
    #[test]
    fn t_s1g_probe_never_starts_a_real_claude_under_temp_home() {
        let bin = TempHome::new("realbin");
        let marker = bin.path().join("ran");
        write_exe(
            &bin.path().join("claude"),
            &format!("#!/bin/sh\ntouch '{}'\necho '9.9.9 (Claude Code)'\n", marker.display()),
        );
        let home = TempHome::new("probehome");
        let guard = GuardEnv {
            shim_dirs: None,
            home: Some(home.path().to_path_buf()),
            temp_dirs: vec![std::env::temp_dir()],
            allow_real: false,
            test_build: false,
        };
        let search = bin.path().to_string_lossy().into_owned();
        assert_eq!(probe_version_with("claude", &search, &guard, Duration::from_secs(5)), None);
        assert!(!marker.exists(), "the probe started a real claude");

        let shims = TempHome::new("shims");
        write_exe(&shims.path().join("claude"), "#!/bin/sh\necho '2.1.292 (Claude Code)'\n");
        let guard = GuardEnv { shim_dirs: Some(vec![shims.path().to_path_buf()]), ..guard };
        assert_eq!(
            probe_version_with("claude", &search, &guard, Duration::from_secs(5)).as_deref(),
            Some("2.1.292")
        );
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn probe_times_out_on_a_hung_cli() {
        let shims = TempHome::new("slow");
        write_exe(&shims.path().join("claude"), "#!/bin/sh\nsleep 30\n");
        let guard = GuardEnv {
            shim_dirs: Some(vec![shims.path().to_path_buf()]),
            home: None,
            temp_dirs: vec![],
            allow_real: false,
            test_build: false,
        };
        let t = Instant::now();
        assert_eq!(probe_version_with("claude", "", &guard, Duration::from_millis(300)), None);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    }

    /// A one-shot HTTP server on a Unix socket or loopback TCP: accepts
    /// one request, answers `status`, hands back the raw request bytes.
    #[cfg(unix)]
    fn serve_one(listener: ServerSock, status: &'static str) -> std::thread::JoinHandle<Vec<u8>> {
        use std::io::Write;
        std::thread::spawn(move || {
            let mut conn: Box<dyn ReadWrite> = match listener {
                ServerSock::Unix(l) => Box::new(l.accept().expect("accept").0),
                ServerSock::Tcp(l) => Box::new(l.accept().expect("accept").0),
            };
            let mut raw = Vec::new();
            let mut chunk = [0u8; 65536];
            loop {
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().expect("len")))
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + len {
                        break;
                    }
                }
                let n = conn.read(&mut chunk).expect("read");
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            conn.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes()).expect("reply");
            raw
        })
    }

    #[cfg(unix)]
    trait ReadWrite: Read + std::io::Write {}
    #[cfg(unix)]
    impl<T: Read + std::io::Write> ReadWrite for T {}

    #[cfg(unix)]
    enum ServerSock {
        Unix(std::os::unix::net::UnixListener),
        Tcp(std::net::TcpListener),
    }

    /// Run the generated script under bash with `stdin`, returning
    /// (exit code, stdout, elapsed).
    #[cfg(unix)]
    fn run_script(home: &Path, env: &[(&str, &str)], stdin: &[u8]) -> (i32, Vec<u8>, Duration) {
        use std::io::Write;
        let script = script_path(home);
        let mut cmd = crate::bg_proc::command("/bin/bash");
        cmd.arg(&script)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let t = Instant::now();
        let mut child = cmd.spawn().expect("spawn bash");
        child.stdin.take().expect("stdin").write_all(stdin).expect("write stdin");
        let out = child.wait_with_output().expect("wait");
        (out.status.code().expect("exit code"), out.stdout, t.elapsed())
    }

    /// Split a raw request into (lower-cased head, body).
    #[cfg(unix)]
    fn split_request(raw: &[u8]) -> (String, Vec<u8>) {
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("request head");
        (String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase(), raw[end + 4..].to_vec())
    }

    /// T-S1b: the script posts once over the cell socket with the headers,
    /// the body byte-identical, nothing on stdout, exit 0.
    #[cfg(unix)]
    #[test]
    fn t_s1b_script_posts_the_raw_payload_over_the_cell_socket() {
        let home = TempHome::new("s1b");
        write_script(&script_path(home.path()), "0.44.3", generate_hook_script("0.44.3", OWN_HOME)).expect("script");
        let sock = PathBuf::from(format!("/tmp/k2s1b-{}-{}.sock", std::process::id(), Instant::now().elapsed().as_nanos() % 100000));
        let _ = std::fs::remove_file(&sock);
        let server = serve_one(ServerSock::Unix(std::os::unix::net::UnixListener::bind(&sock).expect("bind")), "204 No Content");
        let payload = "{\"hook_event_name\":\"PreToolUse\",\"session_id\":\"s1\",\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"echo \\\"h\u{e9}llo\\\"\"}}\n\n";
        let (code, stdout, _) = run_script(
            home.path(),
            &[
                ("K2_PANE_ID", "pane-s1b"),
                ("K2_HOOK_SOCK", sock.to_str().expect("utf8")),
                ("K2_HOOK_TOKEN", "sid.scopedsecret"),
                ("K2_HOOK_AGENT_PID", "4242"),
                ("K2_HOOK_SOURCE", "claude"),
                ("CLAUDE_CODE_VERSION", "2.1.292"),
            ],
            payload.as_bytes(),
        );
        let raw = server.join().expect("server thread");
        let _ = std::fs::remove_file(&sock);
        assert_eq!(code, 0);
        assert!(stdout.is_empty(), "stdout: {:?}", String::from_utf8_lossy(&stdout));
        let (head, body) = split_request(&raw);
        assert!(head.starts_with("post /hook/event http/1.1"), "{head}");
        for h in [
            "x-k2-pane: pane-s1b",
            "x-k2-agent-pid: 4242",
            "x-k2-hook-source: claude",
            "x-k2-hook-version: 2",
            "x-k2-claude-version: 2.1.292",
            "authorization: bearer sid.scopedsecret",
        ] {
            assert!(head.contains(h), "missing {h} in {head}");
        }
        assert!(!head.contains("x-k2-hook-truncated"));
        assert_eq!(body, payload.as_bytes(), "body must be byte-identical");
    }

    /// A stale cell socket: the retry goes over loopback TCP with the SAME
    /// session passport, never the owner token on disk. Over 1 MiB: a
    /// header-only post naming the event.
    #[cfg(unix)]
    #[test]
    fn t_s1b_script_falls_back_to_tcp_and_truncates_huge_bodies() {
        let home = TempHome::new("s1b-tcp");
        write_script(&script_path(home.path()), "0.44.3", generate_hook_script("0.44.3", OWN_HOME)).expect("script");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.port"), port.to_string()).unwrap();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.token"), "owner-tok").unwrap();
        let server = serve_one(ServerSock::Tcp(listener), "204 No Content");
        let mut payload = String::from("{\"hook_event_name\":\"PostToolUse\",\"tool_response\":\"");
        payload.push_str(&"x".repeat(super::super::envelope::MAX_BODY_BYTES + 10));
        payload.push_str("\"}");
        let (code, stdout, _) = run_script(
            home.path(),
            &[
                ("K2SO_PANE_ID", "pane-tcp"),
                ("K2_HOOK_AGENT_PID", "77"),
                ("K2_HOOK_SOCK", "/tmp/k2-stale-no-such.sock"),
                ("K2_HOOK_TOKEN", "sid.scoped-tcp"),
            ],
            payload.as_bytes(),
        );
        let raw = server.join().expect("server");
        assert_eq!(code, 0);
        assert!(stdout.is_empty());
        let (head, body) = split_request(&raw);
        assert!(head.contains("authorization: bearer sid.scoped-tcp"), "{head}");
        assert!(!head.contains("owner-tok"), "owner token must never be sent: {head}");
        assert!(head.contains("x-k2-pane: pane-tcp"));
        assert!(head.contains("x-k2-hook-truncated: 1"));
        assert!(head.contains("x-k2-hook-event: posttooluse"), "{head}");
        assert!(body.is_empty(), "a truncated post carries no body");
    }

    /// Windows: the CLIs run notify.sh in Git Bash, whose curl is a native
    /// program that can't open `/dev/fd/3`. The script still posts over
    /// loopback TCP with the session passport and the payload byte-identical
    /// (backslashes, quotes, tab, CR, LF, UTF-8), and prints nothing.
    #[cfg(windows)]
    #[test]
    fn windows_script_posts_the_raw_payload_with_the_passport() {
        use std::io::{Read, Write};
        let home = TempHome::new("win");
        std::fs::create_dir_all(crate::paths::home_in_use(home.path())).expect("this build's home");
        write_script(&script_path(home.path()), "0.46.5", generate_hook_script("0.46.5", OWN_HOME)).expect("script");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.port"), port.to_string()).expect("port file");
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.token"), "owner-tok").expect("token file");
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().expect("accept");
            let mut raw = Vec::new();
            let mut chunk = [0u8; 65536];
            loop {
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().expect("len")))
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + len {
                        break;
                    }
                }
                let n = conn.read(&mut chunk).expect("read");
                assert!(n > 0, "the connection closed before the whole request");
                raw.extend_from_slice(&chunk[..n]);
            }
            conn.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n").expect("answer");
            raw
        });
        let payload = "{\"hook_event_name\":\"Stop\",\"m\":\"back\\\\slash \\\"q\\\" tab\there cr\rlf\nh\u{e9}\"}\n\n";
        let mut child = crate::bg_proc::command(crate::test_env::bash_program())
            .arg(script_path(home.path()))
            .env("HOME", home.path())
            .env("K2_PANE_ID", "pane-win")
            .env("K2_HOOK_TOKEN", "sid.scoped-win")
            .env("K2_HOOK_AGENT_PID", "4242")
            .env_remove("K2_HOOK_SOCK")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Git Bash");
        child.stdin.take().expect("stdin").write_all(payload.as_bytes()).expect("write stdin");
        let out = child.wait_with_output().expect("wait");
        let raw = server.join().expect("server");
        assert_eq!(out.status.code(), Some(0));
        assert!(out.stdout.is_empty(), "stdout: {:?}", String::from_utf8_lossy(&out.stdout));
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("request head");
        let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
        assert!(head.starts_with("post /hook/event http/1.1"), "{head}");
        for h in ["authorization: bearer sid.scoped-win", "x-k2-pane: pane-win", "x-k2-agent-pid: 4242"] {
            assert!(head.contains(h), "missing {h} in {head}");
        }
        assert!(!head.contains("owner-tok"), "owner token must never be sent: {head}");
        assert_eq!(&raw[end + 4..], payload.as_bytes(), "body must be byte-identical");
    }

    /// No session passport: the script sends nothing at all (it never
    /// falls back to the owner token on disk).
    #[cfg(unix)]
    #[test]
    fn t_s1b_script_without_a_passport_sends_nothing() {
        let home = TempHome::new("s1b-nopass");
        write_script(&script_path(home.path()), "0.44.3", generate_hook_script("0.44.3", OWN_HOME)).expect("script");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.port"), port.to_string()).unwrap();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.token"), "owner-tok").unwrap();
        std::fs::write(crate::paths::home_in_use(home.path()).join("daemon.token"), "owner-tok").unwrap();
        let (code, stdout, _) = run_script(
            home.path(),
            &[("K2_PANE_ID", "pane-nopass")],
            b"{\"hook_event_name\":\"Stop\"}",
        );
        assert_eq!(code, 0);
        assert!(stdout.is_empty());
        listener.set_nonblocking(true).expect("nonblocking");
        match listener.accept() {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("accept: {e}"),
            Ok((_, peer)) => panic!("the script must not connect without a passport (peer {peer})"),
        }
    }

    /// A hook never reaches the daemon through a proxy: both arms (the
    /// cell socket and loopback TCP) tell curl `--noproxy '*'`.
    #[test]
    fn script_never_sends_through_a_proxy() {
        let s = generate_hook_script("0.46.15", OWN_HOME);
        let curls: Vec<&str> = s
            .lines()
            .filter(|l| !l.trim_start().starts_with('#') && l.contains("| curl "))
            .collect();
        assert_eq!(curls.len(), 2, "two curl arms: {curls:?}");
        for l in curls {
            assert!(l.contains("--noproxy '*'"), "a curl arm without --noproxy: {l}");
        }
    }

    /// What the cell socket stub does with the hook's request, named by
    /// the curl exit it gives the script's socket arm (`curl -sf`).
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum SockMode {
        /// Nobody listens on the socket file: the connect fails (curl 7).
        Dead,
        /// The socket file is closed to this user (EACCES): curl 7 too.
        Closed,
        /// Holds the request past the script's 2 s limit (curl 28).
        Hang,
        /// Reads the request and closes with no reply (curl 52).
        NoReply,
        /// Closes with the request unread: a reset (curl 56; 52 on some curls).
        Reset,
        /// Answers bytes that aren't HTTP (status 000).
        Garbage,
        /// 200 with an empty body: an answer.
        Empty200,
        /// The daemon's "not served on cell socket" 404 (curl 22).
        NotServed,
    }

    /// Read one HTTP request (head and Content-Length body), or what came
    /// before the peer stopped sending.
    #[cfg(unix)]
    fn read_one_request(conn: &mut impl Read) {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 65536];
        loop {
            if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().expect("len")))
                    .unwrap_or(0);
                if raw.len() >= end + 4 + len {
                    return;
                }
            }
            match conn.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
                Err(e) => panic!("read: {e}"),
            }
        }
    }

    /// A listener thread that counts arrivals until `stop`. `serve` handles
    /// each accepted connection; a connection it hands back stays open
    /// until the thread ends.
    #[cfg(unix)]
    fn count_arrivals<L, S, C>(
        mut accept: L,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        mut serve: S,
    ) -> std::thread::JoinHandle<usize>
    where
        L: FnMut() -> std::io::Result<C> + Send + 'static,
        S: FnMut(C) -> Option<C> + Send + 'static,
        C: Send + 'static,
    {
        std::thread::spawn(move || {
            let mut n = 0;
            let mut held = Vec::new();
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                match accept() {
                    Ok(c) => {
                        n += 1;
                        if let Some(c) = serve(c) {
                            held.push(c);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => panic!("accept: {e}"),
                }
            }
            n
        })
    }

    /// The cell socket stub's answer for one mode.
    #[cfg(unix)]
    fn serve_sock(mode: SockMode, mut c: std::os::unix::net::UnixStream) -> Option<std::os::unix::net::UnixStream> {
        use std::io::Write;
        c.set_nonblocking(false).expect("blocking");
        if mode == SockMode::Reset {
            // Close with the request unread: the peer's read gets a reset.
            std::thread::sleep(Duration::from_millis(300));
            return None;
        }
        read_one_request(&mut c);
        match mode {
            SockMode::Hang => return Some(c),
            SockMode::Garbage => c.write_all(b"garbage\r\n\r\n").expect("write"),
            SockMode::Empty200 => c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").expect("write"),
            SockMode::NotServed => {
                let body = b"{\"error\":\"route not served on cell socket\"}";
                c.write_all(format!("HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes())
                    .expect("write");
                c.write_all(body).expect("write");
            }
            SockMode::NoReply | SockMode::Dead | SockMode::Closed | SockMode::Reset => {}
        }
        None
    }

    /// Stand up the cell socket for `mode` at `sock`, run `client`, and
    /// return what the client gave back and how many connections the
    /// socket took.
    #[cfg(unix)]
    fn with_sock_stub<T>(mode: SockMode, sock: &Path, client: impl FnOnce() -> T) -> (T, usize) {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let _ = std::fs::remove_file(sock);
        let listener = std::os::unix::net::UnixListener::bind(sock).expect("bind");
        if mode == SockMode::Dead {
            // The file stays; nobody listens on it.
            drop(listener);
            let out = client();
            std::fs::remove_file(sock).expect("remove socket");
            return (out, 0);
        }
        if mode == SockMode::Closed {
            std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o000)).expect("chmod 000");
        }
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let counter = count_arrivals(
            move || listener.accept().map(|(c, _)| c),
            stop.clone(),
            move |c| serve_sock(mode, c),
        );
        let out = client();
        stop.store(true, Ordering::SeqCst);
        let n = counter.join().expect("socket stub");
        std::fs::remove_file(sock).expect("remove socket");
        (out, n)
    }

    /// Sent once (0.46.15): the script goes on to loopback TCP only when
    /// the cell socket took none of the event: the connect failed (curl 7)
    /// or the daemon answered with an error status (curl 22, the "not
    /// served on cell socket" 404). Any other failure may have reached the
    /// daemon, which may have counted it, so it is not sent again. It
    /// always exits 0 and prints nothing. A probe runs curl against each
    /// mode first, so each case is the exit code it names.
    #[cfg(unix)]
    #[test]
    fn script_sends_over_tcp_only_when_the_socket_took_none_of_the_event() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let home = TempHome::new("sendonce");
        write_script(&script_path(home.path()), "0.46.15", generate_hook_script("0.46.15", OWN_HOME)).expect("script");
        let sock = PathBuf::from(format!("/tmp/k2once-{}.sock", std::process::id()));
        // (mode, the curl exits it may give (empty: any other failure),
        // socket arrivals, TCP arrivals).
        let cases: [(SockMode, &[i32], usize, usize); 8] = [
            (SockMode::Dead, &[7], 0, 1),
            (SockMode::Closed, &[7], 0, 1),
            (SockMode::Hang, &[28], 1, 0),
            (SockMode::NoReply, &[52], 1, 0),
            (SockMode::Reset, &[56, 52], 1, 0),
            (SockMode::Garbage, &[], 1, 0),
            (SockMode::Empty200, &[0], 1, 0),
            (SockMode::NotServed, &[22], 1, 1),
        ];
        for (mode, want_rc, want_sock, want_tcp) in cases {
            // The probe: curl itself, as the script's socket arm calls it.
            let (rc, _) = with_sock_stub(mode, &sock, || {
                crate::bg_proc::command("curl")
                    .args(["-sf", "--noproxy", "*", "-X", "POST", "--connect-timeout", "1", "--max-time", "2"])
                    .arg("--unix-socket")
                    .arg(&sock)
                    .args(["--data-binary", "{}", "http://localhost/hook/event"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .expect("run curl")
                    .code()
                    .expect("curl exit code")
            });
            if want_rc.is_empty() {
                assert!(
                    ![0, 7, 22, 28, 52, 56].contains(&rc),
                    "{mode:?}: curl exit {rc}, want another failure"
                );
            } else {
                assert!(
                    want_rc.contains(&rc),
                    "{mode:?}: curl exit {rc}, want one of {want_rc:?} (for Closed: running as root?)"
                );
            }

            // The script, with a TCP listener that counts arrivals.
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = tcp.local_addr().expect("addr").port();
            std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.port"), port.to_string()).unwrap();
            tcp.set_nonblocking(true).expect("nonblocking");
            let stop = Arc::new(AtomicBool::new(false));
            let tcp_counter = count_arrivals(
                move || tcp.accept().map(|(c, _)| c),
                stop.clone(),
                |mut c: std::net::TcpStream| {
                    use std::io::Write;
                    c.set_nonblocking(false).expect("blocking");
                    read_one_request(&mut c);
                    c.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n").expect("answer");
                    None
                },
            );
            let ((code, stdout, _), got_sock) = with_sock_stub(mode, &sock, || {
                run_script(
                    home.path(),
                    &[
                        ("K2_PANE_ID", "pane-once"),
                        ("K2_HOOK_SOCK", sock.to_str().expect("utf8")),
                        ("K2_HOOK_TOKEN", "sid.scoped-once"),
                    ],
                    b"{\"hook_event_name\":\"Stop\"}",
                )
            });
            stop.store(true, Ordering::SeqCst);
            let got_tcp = tcp_counter.join().expect("tcp stub");
            assert_eq!(code, 0, "{mode:?}: the script always exits 0");
            assert!(stdout.is_empty(), "{mode:?}: stdout {:?}", String::from_utf8_lossy(&stdout));
            assert_eq!(
                (got_sock, got_tcp),
                (want_sock, want_tcp),
                "{mode:?}: (socket, TCP) arrivals"
            );
        }
    }

    /// The generated script never reads the owner token files.
    #[test]
    fn script_never_references_the_owner_token() {
        let s = generate_hook_script("0.44.3", OWN_HOME);
        for needle in ["heartbeat.token", "daemon.token", "$TOKEN"] {
            assert!(!s.contains(needle), "hook script must not reference {needle}");
        }
        assert!(s.contains("heartbeat.port"), "the TCP retry still reads the port");
        #[cfg(not(windows))]
        assert_eq!(
            s.matches("Authorization: Bearer $SCOPED").count(),
            2,
            "both arms carry only the session passport"
        );
        // Windows: one config line carries the passport and both arms
        // send through it.
        #[cfg(windows)]
        {
            assert_eq!(
                s.matches(r#"printf 'header = "Authorization: Bearer %s"\ndata-raw = "%s"\n' "$SCOPED" "$b""#).count(),
                1,
                "k2_cfg writes only the session passport"
            );
            assert_eq!(s.matches("k2_cfg | curl").count(), 2, "both arms send through k2_cfg");
        }
    }

    /// The daemon down: exit 0 fast, nothing printed. No pane: no post.
    #[cfg(unix)]
    #[test]
    fn t_s1b_script_exits_zero_quickly_with_the_daemon_down() {
        let home = TempHome::new("s1b-down");
        write_script(&script_path(home.path()), "0.44.3", generate_hook_script("0.44.3", OWN_HOME)).expect("script");
        // A reserved port nobody listens on.
        let closed = crate::test_env::ClosedPort::new();
        let port = closed.port();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.port"), port.to_string()).unwrap();
        let (code, stdout, took) = run_script(
            home.path(),
            &[("K2_PANE_ID", "p"), ("K2_HOOK_SOCK", "/tmp/k2-no-such.sock")],
            b"{\"hook_event_name\":\"Stop\"}",
        );
        assert_eq!(code, 0);
        assert!(stdout.is_empty());
        assert!(took < Duration::from_secs(3), "{took:?}");
        let (code, stdout, _) = run_script(home.path(), &[], b"{\"hook_event_name\":\"Stop\"}");
        assert_eq!((code, stdout.is_empty()), (0, true));
    }

    /// 0.45.1: neither the scoped passport nor the owner token is on
    /// curl's argv (world-readable via `ps`), yet both still reach the
    /// daemon as the Authorization header. A `curl` shim first on PATH
    /// logs every argv it is given, then runs the real curl.
    #[cfg(unix)]
    #[test]
    fn t_s1b_tokens_never_on_curl_argv() {
        let home = TempHome::new("s1b-argv");
        write_script(&script_path(home.path()), "0.44.3", generate_hook_script("0.44.3", OWN_HOME)).expect("script");
        let shim_dir = home.path().join("shim");
        std::fs::create_dir_all(&shim_dir).unwrap();
        let argv_log = home.path().join("curl-argv.log");
        let shim = shim_dir.join("curl");
        std::fs::write(
            &shim,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec /usr/bin/curl \"$@\"\n",
                argv_log.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path_env = format!("{}:/usr/bin:/bin", shim_dir.display());

        // Arm 1: the per-cell socket with the scoped passport.
        let sock = PathBuf::from(format!("/tmp/k2argv-{}-{}.sock", std::process::id(), Instant::now().elapsed().as_nanos() % 100000));
        let _ = std::fs::remove_file(&sock);
        let server = serve_one(ServerSock::Unix(std::os::unix::net::UnixListener::bind(&sock).expect("bind")), "204 No Content");
        let (code, _, _) = run_script(
            home.path(),
            &[
                ("PATH", &path_env),
                ("K2_PANE_ID", "pane-argv"),
                ("K2_HOOK_SOCK", sock.to_str().expect("utf8")),
                ("K2_HOOK_TOKEN", "sid.scoped-argv-secret"),
            ],
            b"{\"hook_event_name\":\"Stop\"}",
        );
        let raw = server.join().expect("server thread");
        let _ = std::fs::remove_file(&sock);
        assert_eq!(code, 0);
        let (head, body) = split_request(&raw);
        assert!(head.contains("authorization: bearer sid.scoped-argv-secret"), "{head}");
        assert_eq!(body, b"{\"hook_event_name\":\"Stop\"}", "stdin payload still the body");

        // Arm 2: loopback TCP retry with the SAME session passport (no
        // socket); the owner token on disk is never read.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.port"), port.to_string()).unwrap();
        std::fs::write(crate::paths::home_in_use(home.path()).join("heartbeat.token"), "owner-argv-secret").unwrap();
        let server = serve_one(ServerSock::Tcp(listener), "204 No Content");
        let (code, _, _) = run_script(
            home.path(),
            &[
                ("PATH", &path_env),
                ("K2_PANE_ID", "pane-argv"),
                ("K2_HOOK_TOKEN", "sid.tcp-argv-secret"),
            ],
            b"{\"hook_event_name\":\"Stop\"}",
        );
        let raw = server.join().expect("server");
        assert_eq!(code, 0);
        let (head, _) = split_request(&raw);
        assert!(head.contains("authorization: bearer sid.tcp-argv-secret"), "{head}");
        assert!(!head.contains("owner-argv-secret"), "owner token must never be sent: {head}");

        let log = std::fs::read_to_string(&argv_log).expect("the shim must have run");
        assert_eq!(log.lines().count(), 2, "one curl per arm: {log}");
        assert!(!log.contains("scoped-argv-secret"), "scoped token on curl argv: {log}");
        assert!(!log.contains("tcp-argv-secret"), "passport on curl argv: {log}");
        assert!(!log.contains("owner-argv-secret"), "owner token on curl argv: {log}");
        assert!(!log.to_ascii_lowercase().contains("authorization"), "{log}");
    }

    #[test]
    fn script_carries_its_stamp_and_never_echoes() {
        let s = generate_hook_script("0.44.3", OWN_HOME);
        assert_eq!(script_stamp(&s).as_deref(), Some("0.44.3"));
        assert!(s.contains("/hook/event") && !s.contains("/hook/complete"));
        assert!(s.contains("X-K2-Hook-Version: 2"));
        assert!(!s.contains("mktemp"), "the payload must never touch disk (DA5)");
    }

    // ── Usage v2: the Claude statusLine feed (live limits) ──────────────

    fn claude_home(tag: &str, settings: Option<Value>) -> TempHome {
        let home = TempHome::new(tag);
        std::fs::create_dir_all(home.path().join(".claude")).expect("claude dir");
        if let Some(v) = settings {
            std::fs::write(claude_settings_path(home.path()), serde_json::to_vec_pretty(&v).expect("json")).expect("settings");
        }
        home
    }

    #[test]
    fn statusline_goes_only_into_an_empty_slot() {
        let home = claude_home("sl-empty", Some(json!({"model": "opus"})));
        let r = run(&req(home.path(), "0.46.0", Some("2.1.300")));
        assert_eq!(r.statusline, Some(StatusLineState::Installed));
        let v = read_json(&claude_settings_path(home.path()));
        let cmd = v["statusLine"]["command"].as_str().expect("statusLine command");
        assert!(cmd.contains(&format!("/{OWN_HOME}/hooks/statusline.sh")), "the home this build uses: {cmd}");
        assert_eq!(v["statusLine"]["type"], json!("command"));
        assert_eq!(v["model"], json!("opus"), "other settings kept");
        let feed = statusline_script_path(home.path());
        assert!(feed.is_file(), "the feed script is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&feed).expect("meta").permissions().mode() & 0o777, 0o755);
        }
        let again = run(&req(home.path(), "0.46.0", Some("2.1.300")));
        assert_eq!(again.statusline, Some(StatusLineState::Unchanged));
    }

    #[test]
    fn a_users_statusline_is_never_touched() {
        let mine = json!({"type": "command", "command": "~/bin/my-line.sh", "padding": 1});
        let home = claude_home("sl-user", Some(json!({"statusLine": mine})));
        let r = run(&req(home.path(), "0.46.0", Some("2.1.300")));
        assert_eq!(r.statusline, Some(StatusLineState::UserOwned));
        let v = read_json(&claude_settings_path(home.path()));
        assert_eq!(v["statusLine"], mine, "the user's statusLine is exactly theirs");
        let mut off = req(home.path(), "0.46.0", Some("2.1.300"));
        off.remove = true;
        assert_eq!(run(&off).statusline, Some(StatusLineState::UserOwned));
        assert_eq!(read_json(&claude_settings_path(home.path()))["statusLine"], mine, "uninstall leaves it too");
    }

    #[test]
    fn uninstall_removes_only_k2s_statusline() {
        let home = claude_home("sl-remove", None);
        assert_eq!(run(&req(home.path(), "0.46.0", Some("2.1.300"))).statusline, Some(StatusLineState::Installed));
        let mut off = req(home.path(), "0.46.0", Some("2.1.300"));
        off.remove = true;
        assert_eq!(run(&off).statusline, Some(StatusLineState::Removed));
        let v = read_json(&claude_settings_path(home.path()));
        assert!(v.get("statusLine").is_none(), "{v}");
        assert_eq!(run(&off).statusline, Some(StatusLineState::NotInstalled));
    }

    #[cfg(unix)]
    #[test]
    fn statusline_script_forwards_rate_limits_quietly_and_throttles() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let home = TempHome::new("sl-run");
        let hooks = crate::paths::home_in_use(home.path()).join("hooks");
        std::fs::create_dir_all(&hooks).expect("hooks dir");
        let capture = home.path().join("capture.txt");
        // A stand-in notify.sh: records its argument, source and stdin.
        let c = capture.display();
        let fake = format!(
            "#!/bin/bash\nprintf 'ARG=%s SRC=%s\\n' \"$1\" \"$K2_HOOK_SOURCE\" >> '{c}'\ncat >> '{c}'\nprintf '\\n' >> '{c}'\n"
        );
        std::fs::write(hooks.join("notify.sh"), fake).expect("fake notify");
        std::fs::set_permissions(hooks.join("notify.sh"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let script = hooks.join("statusline.sh");
        std::fs::write(&script, generate_statusline_script("0.46.0")).expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let tmp = home.path().join("tmp");
        std::fs::create_dir_all(&tmp).expect("tmp");
        let run_it = |payload: &str, pane: &str| -> String {
            let mut child = crate::bg_proc::command(&script)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("TMPDIR", &tmp)
                .env("K2_PANE_ID", pane)
                .env("K2_HOOK_TOKEN", "sid.secret")
                .env("CLAUDE_CONFIG_DIR", "/slots/acc_1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn");
            child.stdin.take().expect("stdin").write_all(payload.as_bytes()).expect("write");
            let out = child.wait_with_output().expect("wait");
            assert!(out.status.success());
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let count = || std::fs::read_to_string(&capture).unwrap_or_default().matches("ARG=").count();
        let payload = r#"{"session_id":"s","rate_limits":{"five_hour":{"used_percentage":12.5,"resets_at":1800000000}}}"#;
        assert_eq!(run_it(payload, "pane-1"), "", "prints nothing");
        let got = std::fs::read_to_string(&capture).expect("forwarded");
        assert!(got.starts_with("ARG=StatusLine SRC=claude"), "{got}");
        let body = got.lines().nth(1).expect("body line");
        let v: Value = serde_json::from_str(body).expect("wrapped JSON");
        assert_eq!(v["k2_config_dir"], json!("/slots/acc_1"));
        assert_eq!(v["statusline"]["rate_limits"]["five_hour"]["used_percentage"], json!(12.5));
        // Throttled: a second tick from the same pane inside 15 s is dropped.
        assert_eq!(run_it(payload, "pane-1"), "");
        assert_eq!(count(), 1);
        // Another pane is not throttled by the first.
        run_it(payload, "pane-2");
        assert_eq!(count(), 2);
        // No rate_limits (an API-key session): nothing is sent.
        run_it(r#"{"session_id":"s","model":{"id":"x"}}"#, "pane-3");
        assert_eq!(count(), 2);
        assert_eq!(script_stamp(&generate_statusline_script("0.46.0")).as_deref(), Some("0.46.0"));
    }
}

#[cfg(test)]
#[path = "install_brand_tests.rs"]
mod brand_tests;

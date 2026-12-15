//! `k5 update`: what the shell CLI's `k2 update` prints
//! (`cmd_update_v2`, `cli/src/update-flags.sh`; `cmd_update`,
//! `cmd_app_update` and `_app_update_get`, `cli/src/update.sh`). Nothing
//! here downloads, installs or replaces anything, and neither does the
//! shell: `k2 update` only reports versions and says how K2 updates.
//!
//! The words after `update` are read as `_k2_update_form`
//! (`cli/src/cli-tools-policy.sh`) reads them ([`form`]): help when `-h`
//! or `--help` is anywhere; else the list when `--list` is anywhere; else
//! the last of `--app` and `--cli` (`--app` when neither). `--check` and
//! `-c` are the CLI form's; any other word is skipped. Help is the
//! shell's: the front sends a command line with `-h` or `--help` in it to
//! the shell CLI ([`crate::front`]), which prints `_update_usage`.
//!
//! What runs, in the shell's order:
//!
//! 1. The settings ([`crate::daemon`]) and the gates ([`crate::prelude`]):
//!    the virtual desktop's guard for every form; the connection gate
//!    for `--cli` only. `update`, `--app` and `--list` skip it, as the
//!    shell does (they need no daemon). No form is a tool of the shell's
//!    tool policy.
//! 2. The form:
//!    - [`Form::Cli`] (`update --cli [--check|-c]`): one
//!      `GET /boot-status` to `127.0.0.1` on the port, whatever the host
//!      setting says, with no credential, one try, connect 2 s, at most
//!      4 s ([`crate::transport::Client::get_update_version`]). Any
//!      answer is read, whatever its status; no answer is "didn't
//!      answer". The body is read as the shell's Python reads it
//!      ([`daemon_version`]). Then the lines ([`cli_lines`]) and exit 0.
//!    - [`Form::App`] (`update`, `update --app`): the air-gap refusal
//!      ([`crate::airgap`], exit 1); then `Checking for app updates...`;
//!      then the newest release from GitHub ([`Github::get`]), read as
//!      the shell's Python reads it ([`latest_tag`]); then the lines
//!      ([`app_lines`]) and exit 0. An answer the shell's Python can't
//!      read (not JSON, not an object) ends it with 1, as `set -e` does.
//!    - [`Form::List`] (`update --list`): the air-gap refusal; then the
//!      releases from GitHub; then `Available K2 releases:` and the
//!      shell's Python's loop's lines ([`list_lines`]), and exit 1 when
//!      the Python raised, else 0.
//!
//! [`Github::get`] is `_app_update_get`: `mktemp -d` makes the folder
//! for curl's stderr and the body (`${TMPDIR:-/tmp}/k2-update.XXXXXX`;
//! when it fails, its own words and [`mktemp_failed`], exit 1); then
//! `_k2_github_curl`: `curl --no-location --proto =https -fsS
//! --connect-timeout 10 --max-time 30 -H "Accept: …" -o <folder>/body -w
//! %{redirect_url} <url>`, its stdout read as where a redirect points.
//! Each redirect is followed here, one curl per hop, only to GitHub's own
//! hosts ([`GITHUB_HOSTS`]), https only, at most [`MAX_REDIRS`]; any
//! other is refused before it is contacted ([`refusal`]): `Error:` and
//! the reason, exit 1. The err file's first line, less a leading
//! `curl: (N) `, is curl's message; the folder is removed. A curl that
//! fails prints [`unreachable_line`] and the command exits 1. No call
//! carries a token: no config, no Authorization header.
//!
//! mktemp and curl are the shell's: the ones on `PATH`, run with the
//! shell's arguments (`argv[0]` their name), this process's environment
//! and folder, stdin as it is; mktemp's stderr is this one's. When either
//! is missing, or bash would run something else for them (an exported
//! function, a startup file), the command goes to the shell, before
//! anything is printed. So does every form when the binary can't tell
//! what the shell's `python3` is ([`crate::python`]).
//!
//! Without `python3` ([`crate::python::NATIVE_WITHOUT_PYTHON3`]) each form
//! prints what it prints with one; the shell there says the daemon
//! didn't answer (`--cli`), or exits 127 once GitHub has answered
//! (`--app`, `--list`).
//!
//! A brand that isn't ours has no shell CLI and no GitHub releases: the
//! App and list forms ask its own app feed (the brand file's
//! `[package] update_feed`, latest.json, its `version`) the same way, with
//! redirects followed only to its own release hosts
//! ([`k2_client::brand::release_hosts`]), and never name the release repo
//! ([`OURS`]). So does brand k5, whose releases are on its own download
//! host (dl.k5.dev), not GitHub. In those builds the App and list forms
//! never go to the shell ([`feed_only`]): brand k5 still carries the shell
//! CLI, whose `cmd_app_update` asks K2's GitHub releases. Non-UTF-8 words,
//! a Python that can't be told, a startup file or an exported function
//! change nothing there, and a missing curl, mktemp or `HOME` gets one
//! line naming the feed's host and what is missing ([`off_shell_line`]),
//! exit 1. Help (`-h`, `--help` anywhere after `update`) is this
//! family's own page there too ([`feed_usage`]): the shell's and the
//! captured page say "the newest K2 release on GitHub". In brand k2 help
//! is still the shell's.
//!
//! Where this can differ from the shell: a NUL in what curl or the daemon
//! sends is dropped here as bash drops it, but bash 4.4 and later also
//! print a warning of their own; an answer that is not UTF-8 is read as
//! the shell's Python reads it in a UTF-8 locale (a version the daemon
//! didn't say, an exception), where in the C locale Python passes the
//! bytes through. GitHub and the daemon send UTF-8 JSON with no NUL. When
//! the file mktemp named can't be opened, or curl can't be started, the
//! shell also prints its own words, which the binary doesn't.

use super::curl_port;
use crate::airgap;
use crate::daemon::{self, Settings};
use crate::embedded;
use crate::exit::Exit;
use crate::offline::{self, Env};
use crate::out::json::{self, Value};
use crate::out::{self, py};
use crate::passport;
use crate::prelude::{self, Gate};
use crate::python;
use crate::transport::skew;
use k2_client::brand::{
    APP_FEED_URL, CLI_NAME, PUBLIC_SITE, RELEASES_LATEST_API, RELEASES_LIST_API, RELEASES_URL_PREFIX,
};
use k2_client::product_name;
use k2_client::update_fallback::{self as feed_fallback, Source};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Brand k5's GitHub fallback for this family's feed and `daemon
/// install`'s fetches (`k2_client::update_fallback`'s rule).
pub mod fallback;

/// The router arm's words: this family's row of [`crate::route::TABLE`].
pub const WORDS: &[&str] = &["update"];
/// The binary answers it: each form behind its own switch, and [`run`] hands a form whose
/// switch is off to the shell.
pub const OWNER: crate::route::Owner = crate::route::Owner::Native;
/// No verb rows: every form is [`OWNER`]'s.
pub const VERBS: &[crate::route::Verb] = &[];

/// `k5 update --cli [--check]` is the binary's. Off, the shell answers
/// it. Each form has its own switch, so one form can go back to the
/// shell alone.
pub const CLI_NATIVE: bool = true;

/// `k5 update` and `k5 update --app` are the binary's. Off, the shell
/// answers them (and runs curl itself).
pub const APP_NATIVE: bool = true;

/// `k5 update --list` is the binary's. Off, the shell answers it (and
/// runs curl itself).
pub const LIST_NATIVE: bool = true;

/// What the daemon's version is read from.
pub const BOOT_STATUS: &str = "/boot-status";
/// Whether this build's releases are the release repo's GitHub releases
/// (`k2_client::brand::RELEASES_ON_GITHUB`: brand k2): then it asks GitHub
/// for them, as the shell does. Otherwise (brand k5, on dl.k5.dev, or a
/// brand that isn't ours) it asks its own app feed and never the release
/// repo. The name is older than brand k5's own feed.
pub const OURS: bool = k2_client::brand::RELEASES_ON_GITHUB;
/// Who the App and list forms ask, as their lines name it.
pub const SOURCE: &str = if OURS {
    "GitHub"
} else {
    concat!(product_name!(), "'s update feed")
};
/// What a redirect that is refused for its host is not.
const NOT_SOURCE: &str = if OURS {
    "GitHub"
} else {
    "one of its update hosts"
};
/// The header both calls send.
pub const ACCEPT: &str = if OURS {
    "Accept: application/vnd.github.v3+json"
} else {
    "Accept: application/json"
};
/// The newest release: GitHub's (ours), else the brand's app feed (""
/// when it has none: [`NO_FEED`]).
pub const LATEST_URL: &str = match RELEASES_LATEST_API {
    Some(u) => u,
    None => match APP_FEED_URL {
        Some(u) => u,
        None => "",
    },
};
/// The ten newest releases: GitHub's (ours), else the brand's app feed,
/// which names the newest only.
pub const LIST_URL: &str = match RELEASES_LIST_API {
    Some(u) => u,
    None => LATEST_URL,
};
/// The App and list forms' line in a build that isn't ours and has no
/// app feed (the desktop's words).
pub const NO_FEED: &str = "This build doesn't update itself. Install a newer build by hand.";
/// The program both GitHub calls run.
pub const CURL: &str = "curl";
/// GitHub's own hosts (`_K2_GITHUB_HOSTS`, `cli/src/update.sh`): the only
/// ones a GitHub fetch follows a redirect to. api.github.com answers a
/// moved repository's old path with a 301 to its new one, github.com does
/// the same for its pages and downloads, and github.com's release
/// downloads redirect to release-assets.githubusercontent.com
/// (objects.githubusercontent.com for older links).
pub const GITHUB_HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// The most redirects one fetch follows (`_K2_GITHUB_MAX_REDIRS`).
pub const MAX_REDIRS: usize = 5;
/// curl's first arguments on every hop (`_k2_github_curl`): no `-L`, even
/// from a `~/.curlrc`, and https only.
pub const CURL_GUARD: [&str; 3] = ["--no-location", "--proto", "=https"];
/// curl's last arguments before the URL (`_k2_github_curl`): where a
/// redirect points, on stdout.
pub const CURL_WRITE_OUT: [&str; 2] = ["-w", "%{redirect_url}"];
/// curl's arguments after [`CURL_GUARD`] (`_app_update_get`), before
/// `-o <folder>/body`.
pub const CURL_ARGS: [&str; 7] = [
    "-fsS",
    "--connect-timeout",
    "10",
    "--max-time",
    "30",
    "-H",
    ACCEPT,
];
/// The program that makes the folder for curl's stderr and the body.
pub const MKTEMP: &str = "mktemp";
/// mktemp's flag for a folder.
pub const MKTEMP_DIR: &str = "-d";
/// That folder's name, in `${TMPDIR:-/tmp}`.
pub const TEMP_NAME: &str = "k2-update.XXXXXX";
/// Who a fetch of `url` asks, as its error lines name it
/// (`_k2_asked_name`): `GitHub` for a URL on GitHub's hosts when the brand
/// is ours, else the URL's host (a brand that isn't ours: its own feed's
/// host, never GitHub).
pub fn asked(url: &str) -> String {
    if OURS && url_on(&GITHUB_HOSTS, url.as_bytes()) {
        return "GitHub".to_string();
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or_default().to_string()
}

/// The line when mktemp fails, for a fetch of `url`.
pub fn mktemp_failed(url: &str) -> String {
    format!("Error: couldn't make a temp file to ask {}", asked(url))
}

/// The line when curl fails fetching `url`, up to its code.
pub fn unreachable_head(url: &str) -> String {
    format!("Error: couldn't reach {} (curl exit ", asked(url))
}

/// The form a command line asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `--cli`: the CLI's and the daemon's versions. `check`: `--check`
    /// or `-c` (no closing line).
    Cli { check: bool },
    /// The newest release on GitHub.
    App,
    /// The ten newest releases on GitHub.
    List,
    /// `-h` or `--help`: the usage (the shell's).
    Help,
}

/// The words after `update`, as `_k2_update_form` reads them, with
/// `cmd_update_v2`'s `--check` and `-c`.
pub fn form(words: &[&str]) -> Form {
    if words.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return Form::Help;
    }
    if words.contains(&"--list") {
        return Form::List;
    }
    let cli = words
        .iter()
        .rev()
        .find(|w| matches!(**w, "--app" | "--cli"))
        .is_some_and(|w| *w == "--cli");
    if cli {
        let check = words.iter().any(|w| matches!(*w, "--check" | "-c"));
        Form::Cli { check }
    } else {
        Form::App
    }
}

/// Whether the binary answers `form` (its switch).
pub fn native(form: Form) -> bool {
    match form {
        Form::Cli { .. } => CLI_NATIVE,
        Form::App => APP_NATIVE,
        Form::List => LIST_NATIVE,
        Form::Help => false,
    }
}

/// Python's `str.isspace()` for one code point: Unicode's White_Space,
/// and the four separators U+001C to U+001F.
fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// What `body=$(…)` keeps of a body: NULs and trailing newlines dropped.
fn substituted(bytes: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = bytes.iter().copied().filter(|b| *b != 0).collect();
    while out.last() == Some(&b'\n') {
        out.pop();
    }
    out
}

/// What `$(…)` keeps of a Python line: NULs and trailing newlines dropped.
fn printed(text: &str) -> String {
    let mut out: String = text.chars().filter(|c| *c != '\0').collect();
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

/// `_update_daemon_version`'s reading of a `/boot-status` body, then
/// `${daemon_version#v}`: the version when the body is a JSON object
/// whose `version` is a string with something in it besides Python's
/// whitespace; `None` (the daemon "didn't answer") otherwise.
pub fn daemon_version(body: &[u8]) -> Option<String> {
    let body = substituted(body);
    let text = std::str::from_utf8(&body).ok()?;
    let text = if text.is_empty() { "null" } else { text };
    let Ok(Value::Object(pairs)) = json::parse(text) else {
        return None;
    };
    let Some(Value::Str(v)) = super::get(&pairs, "version") else {
        return None;
    };
    let stripped = v.as_str()?.trim_matches(py_space);
    if stripped.is_empty() {
        return None;
    }
    let shown = printed(stripped);
    let version = shown.strip_prefix('v').unwrap_or(&shown);
    (!version.is_empty()).then(|| version.to_string())
}

/// `cmd_update`'s lines for the CLI's version `ours` and the daemon's
/// `theirs` (`None`: it didn't answer); `check`: no closing line.
pub fn cli_lines(ours: &str, theirs: Option<&str>, check: bool) -> String {
    let product = product_name!();
    let daemon = match theirs {
        None => format!("{product} daemon: didn't answer, so its version is unknown."),
        Some(v) if v == ours => format!("{product} daemon: {v} (same as the CLI)"),
        Some(v) => format!("{product} daemon: {v} (differs from the CLI's {ours})"),
    };
    let mut s = format!(
        "{CLI_NAME} CLI {ours}\n{daemon}\n\n\
         The CLI updates together with {product}; {CLI_NAME} never downloads itself.\n  \
         Desktop: {CLI_NAME} update --app, or the app's own updater.\n  \
         Linux:   your {product} package, or the install script.\n  \
         The {product} daemon and root helper keep this CLI matched to {product}.\n"
    );
    if !check {
        s.push_str("\nNothing was changed.\n");
    }
    s
}

/// The App form's first line.
pub const CHECKING: &str = "Checking for app updates...";
/// The list's first line.
pub const LIST_HEAD: &str = concat!("Available ", product_name!(), " releases:");

/// The shell's Python on the newest release's answer (`latest`, curl's
/// stdout): the tag it prints, as `tag=$(…)` keeps it; `None` when the
/// Python raises (the command then ends with 1).
pub fn latest_tag(latest: &[u8]) -> Option<String> {
    let latest = substituted(latest);
    let text = std::str::from_utf8(&latest).ok()?;
    let Ok(Value::Object(pairs)) = json::parse(text) else {
        return None;
    };
    let tag = super::get(&pairs, "tag_name").map_or_else(|| "unknown".to_string(), py::str_of);
    Some(printed(&tag))
}

/// The newest version a brand's app feed names (latest.json's `version`,
/// a string with something in it), as a tag (`v` before it, once); `None`
/// when the body is not such a feed (the command then ends with 1).
pub fn feed_tag(latest: &[u8]) -> Option<String> {
    let latest = substituted(latest);
    let text = std::str::from_utf8(&latest).ok()?;
    let Ok(Value::Object(pairs)) = json::parse(text) else {
        return None;
    };
    let Some(Value::Str(v)) = super::get(&pairs, "version") else {
        return None;
    };
    let v = v.as_str()?.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    (!v.is_empty()).then(|| format!("v{v}"))
}

/// A brand whose releases aren't on GitHub ([`OURS`] false: brand k5 and
/// a partner's): this command only checks, and the app installs its own
/// updates, so the lines say where in the app, and send people to the
/// brand's site only for an app that can't update itself.
pub const APP_INSTALLS: &str = "This command only checks. The app installs updates itself:\n  \
     its menu, Check for Updates\u{2026}, or Settings \u{2192} General.\n\
     Only if the app can't update itself, download it from:\n  ";

/// `cmd_app_update`'s lines after the first, for the CLI's version `ours`
/// and the tag. A brand whose releases aren't on GitHub says the app
/// installs it ([`APP_INSTALLS`]), then its site, and lists the newest
/// release only.
pub fn app_lines(ours: &str, tag: &str) -> String {
    if !OURS {
        return format!("  Current: v{ours}\n  Latest:  {tag}\n\n{APP_INSTALLS}{PUBLIC_SITE}\n");
    }
    // 0.46.20: a newer tag of another product (0.47.0 is K5) is no update:
    // its line instead of the download lines, as the shell says it.
    if k2_client::update_gate::is_other_product(tag) {
        let line = k2_client::update_gate::other_product_line(tag);
        return format!("  Current: v{ours}\n  Latest:  {tag}\n\n{line}\n");
    }
    format!(
        "  Current: v{ours}\n  Latest:  {tag}\n\n\
         To update the app, download from:\n  {RELEASES_URL_PREFIX}tag/{tag}\n\n\
         Or use: {CLI_NAME} update --app --list  to see all versions\n"
    )
}

/// `s[:n]` of a Python string, written as [`py::str_of`] writes one.
fn first_code_points(t: &json::Text, n: usize) -> String {
    match t.as_str() {
        Some(s) => s.chars().take(n).collect(),
        None => t
            .code_points()
            .into_iter()
            .take(n)
            .map(|cp| char::from_u32(cp).map_or_else(|| format!("\\u{cp:04x}"), String::from))
            .collect(),
    }
}

/// The shell's Python loop on the releases' answer (`body`, curl's
/// stdout as it came): the lines it prints, and whether it ended without
/// raising.
pub fn list_lines(body: &[u8]) -> (String, bool) {
    let Some(data) = std::str::from_utf8(body)
        .ok()
        .and_then(|t| json::parse(t).ok())
    else {
        return (String::new(), false);
    };
    let items = match data {
        Value::Array(items) => items,
        // Iterating a dict gives its keys and a str its characters, and
        // `.get` on either raises; an empty one runs the loop no times.
        Value::Object(pairs) => return (String::new(), pairs.is_empty()),
        Value::Str(t) => return (String::new(), t.code_points().is_empty()),
        // Not iterable.
        _ => return (String::new(), false),
    };
    let mut out = String::new();
    for r in &items {
        let Value::Object(r) = r else {
            return (out, false);
        };
        let tag = super::get(r, "tag_name").map_or_else(|| "?".to_string(), py::str_of);
        let date = match super::get(r, "published_at") {
            None => String::new(),
            Some(Value::Str(t)) => first_code_points(t, 10),
            Some(Value::Array(v)) => {
                py::str_of(&Value::Array(v.iter().take(10).cloned().collect()))
            }
            // `None[:10]`, `5[:10]`, `{}[:10]` raise.
            Some(_) => return (out, false),
        };
        let pre = if super::get(r, "prerelease").is_some_and(py::truthy) {
            " (pre-release)"
        } else {
            ""
        };
        out.push_str(&format!("  {tag}  {date}{pre}\n"));
    }
    (out, true)
}

/// What a program gave: its stdout and its exit code (128 plus the
/// signal that ended it, as bash reports one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub stdout: Vec<u8>,
    pub code: i32,
}

/// Runs `program` (`name` on the shell's `PATH`) with `args` as the shell
/// does: `argv[0]` `name`, this environment and folder, stdin as it is,
/// stdout read, stderr to `stderr`. `None`: it could not be started.
pub fn run_program(program: &Path, name: &str, args: &[&OsStr], stderr: Stdio) -> Option<Ran> {
    let mut cmd = Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.arg0(name);
    }
    #[cfg(not(unix))]
    let _ = name;
    let out = cmd
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .output()
        .ok()?;
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        out.status.signal()
    };
    #[cfg(not(unix))]
    let signal: Option<i32> = None;
    let code = out
        .status
        .code()
        .or_else(|| signal.map(|s| 128 + s))
        .unwrap_or(1);
    Some(Ran {
        stdout: out.stdout,
        code,
    })
}

/// The program `name` bash runs in `env`: the first executable `name` on
/// `PATH`. `None` when there is none, or when bash could run something
/// else for it (a startup file or setting, an exported function): the
/// shell answers then.
pub fn shell_program(env: &Env, name: &str) -> Option<PathBuf> {
    if offline::STARTUP.iter().any(|n| env.get(n).is_some()) || env.any_named("BASH_FUNC_") {
        return None;
    }
    let path = env.get("PATH")?;
    daemon::find_on_path(name, path.to_os_string())
}

/// Whether the shell would find `name`, for a line the binary answers
/// without running it (a gate that sends the line to the shell when the
/// shell's program is missing). Off Unix no shell runs, so nothing of its
/// can be missing: always.
pub fn shell_has(env: &Env, name: &str) -> bool {
    !cfg!(unix) || shell_program(env, name).is_some()
}

/// `"${TMPDIR:-/tmp}/k2-update.XXXXXX"`, mktemp's argument.
pub fn temp_template(tmpdir: Option<&OsStr>) -> OsString {
    let mut s = match tmpdir {
        Some(t) if !t.is_empty() => t.to_os_string(),
        _ => OsString::from(crate::offline::default_tmpdir()),
    };
    s.push("/");
    s.push(TEMP_NAME);
    s
}

/// `msg=$(head -n 1 "$errf" | sed 's/^curl: ([0-9]*) //')`: the first
/// line of what curl wrote on stderr, less a leading `curl: (N) `.
pub fn curl_message(stderr: &[u8]) -> Vec<u8> {
    let line = match stderr.iter().position(|b| *b == b'\n') {
        Some(i) => &stderr[..=i],
        None => stderr,
    };
    let line = line
        .strip_prefix(b"curl: (")
        .and_then(|rest| {
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            rest[digits..].strip_prefix(b") ")
        })
        .unwrap_or(line);
    substituted(line)
}

/// The line when curl fetching `url` ended with `rc`, with its message
/// `msg`.
pub fn unreachable_line(url: &str, rc: i32, msg: &[u8]) -> Vec<u8> {
    let mut line = format!("{}{rc}", unreachable_head(url)).into_bytes();
    if !msg.is_empty() {
        line.extend_from_slice(b": ");
        line.extend_from_slice(msg);
    }
    line.push(b')');
    line
}

/// The hosts a fetch follows a redirect to: [`GITHUB_HOSTS`] for ours, the
/// brand's own release hosts for a brand that isn't.
pub fn hosts() -> &'static [&'static str] {
    if OURS {
        &GITHUB_HOSTS
    } else {
        k2_client::brand::release_hosts()
    }
}

/// `_k2_github_url_ok`: `url` is https on one of [`hosts`] ([`GITHUB_HOSTS`]
/// for ours), with no name before an `@` and no port.
pub fn github_url_ok(url: &[u8]) -> bool {
    url_on(hosts(), url)
}

/// `url` is https on one of `on`, with no name before an `@` and no port.
fn url_on(on: &[&str], url: &[u8]) -> bool {
    let Some(rest) = url.strip_prefix(b"https://") else {
        return false;
    };
    let end = rest
        .iter()
        .position(|b| matches!(*b, b'/' | b'?' | b'#'))
        .unwrap_or(rest.len());
    let host = &rest[..end];
    on.iter().any(|h| h.as_bytes() == host)
}

/// `_k2_github_where`: `url`'s scheme and host, for an error line, with
/// only the characters `tr -cd '[:graph:]'` keeps in the C locale.
pub fn github_where(url: &[u8]) -> String {
    let cut = |b: &[u8]| -> Vec<u8> {
        let end = b
            .iter()
            .position(|c| matches!(*c, b'/' | b'?' | b'#'))
            .unwrap_or(b.len());
        b[..end].to_vec()
    };
    let shown = match url.windows(3).position(|w| w == b"://") {
        Some(i) => {
            let mut v = url[..i].to_vec();
            v.extend_from_slice(b"://");
            v.extend(cut(&url[i + 3..]));
            v
        }
        None => cut(url),
    };
    shown
        .into_iter()
        .filter(|b| (0x21..=0x7e).contains(b))
        .map(char::from)
        .collect()
}

/// `_k2_github_curl`'s check of the `hops`th redirect, to `next`: the
/// reason it is refused, or `None` when it is followed.
pub fn refusal(hops: usize, next: &[u8]) -> Option<String> {
    let at = github_where(next);
    if hops > MAX_REDIRS {
        return Some(format!(
            "{SOURCE} redirected more than {MAX_REDIRS} times (the last to {at}); stopped there"
        ));
    }
    if !next.starts_with(b"https://") {
        return Some(format!(
            "{SOURCE} redirected to {at}, which is not https; nothing was sent there"
        ));
    }
    if !github_url_ok(next) {
        return Some(format!(
            "{SOURCE} redirected to {at}, which is not {NOT_SOURCE}; nothing was sent there"
        ));
    }
    None
}

/// How `_k2_github_curl` ended when it did not end with an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Stopped {
    /// curl's exit code.
    Code(i32),
    /// A refused redirect's reason.
    Refused(String),
}

/// `"$tmp<tail>"`: the folder mktemp named, then `tail`.
fn under(tmp: &Path, tail: &str) -> PathBuf {
    let mut s = tmp.as_os_str().to_os_string();
    s.push(tail);
    PathBuf::from(s)
}

/// A path from what `$(mktemp …)` kept.
fn path_of(bytes: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Writes `line` and a newline to stderr, flushed.
fn stderr_bytes_line(line: &[u8]) {
    let mut bytes = line.to_vec();
    bytes.push(b'\n');
    let _ = out::write_flushed(&mut std::io::stderr().lock(), &bytes);
}

/// What the GitHub forms need, found before anything is printed.
#[derive(Debug, Clone)]
pub struct Github {
    curl: PathBuf,
    mktemp: PathBuf,
    template: OsString,
    airgap: airgap::State,
    settings_file: PathBuf,
}

impl Github {
    /// The shell's curl and mktemp, the temp file's place and the
    /// air-gap setting in `env`. `None`: the shell answers.
    pub fn find(env: &Env) -> Option<Github> {
        let curl = shell_program(env, CURL)?;
        let mktemp = shell_program(env, MKTEMP)?;
        let (airgap, settings_file) = airgap::state(env)?;
        Some(Github {
            curl,
            mktemp,
            template: temp_template(env.get("TMPDIR")),
            airgap,
            settings_file,
        })
    }

    /// For a [`feed_only`] form: curl and mktemp on `PATH` and the
    /// air-gap setting, with no shell to match (a startup file or an
    /// exported function changes nothing). `Err`: what is missing.
    pub fn find_own(env: &Env) -> Result<Github, &'static str> {
        let on_path = |name: &str| env.get("PATH").and_then(|p| daemon::find_on_path(name, p.to_os_string()));
        let curl = on_path(CURL).ok_or("curl isn't on PATH")?;
        let mktemp = on_path(MKTEMP).ok_or("mktemp isn't on PATH")?;
        let (airgap, settings_file) = airgap::state(env).ok_or("HOME isn't set")?;
        Ok(Github {
            curl,
            mktemp,
            template: temp_template(env.get("TMPDIR")),
            airgap,
            settings_file,
        })
    }

    /// `_k2_refuse_if_airgap`: its line and exit 1 when air-gap is on.
    fn refuse(&self) -> Option<Exit> {
        let line = airgap::refusal(self.airgap, &self.settings_file)?;
        stderr_bytes_line(&line);
        Some(Exit::Error)
    }

    /// `$(mktemp -d …)`: the folder it made, or `None` when it failed.
    fn temp_dir(&self) -> Option<PathBuf> {
        let ran = run_program(
            &self.mktemp,
            MKTEMP,
            &[OsStr::new(MKTEMP_DIR), self.template.as_os_str()],
            Stdio::inherit(),
        )?;
        (ran.code == 0).then(|| path_of(substituted(&ran.stdout)))
    }

    /// `_k2_github_curl "$1" <CURL_ARGS> -o "$tmp/body" 2>"$tmp/err"`:
    /// one curl per hop, every hop's stderr into `err` in turn.
    fn follow(&self, url: &str, body: &Path, err: &File) -> Result<(), Stopped> {
        self.follow_with(url, body, err, &refusal)
    }

    /// [`Self::follow`], each redirect checked with `refuse` (the
    /// primary's [`refusal`]; a GitHub fallback hop's
    /// [`fallback::fallback_refusal`]).
    fn follow_with(
        &self,
        url: &str,
        body: &Path,
        err: &File,
        refuse: fallback::RedirectRule<'_>,
    ) -> Result<(), Stopped> {
        let mut url = OsString::from(url);
        let mut hops = 0;
        loop {
            let mut args: Vec<&OsStr> = CURL_GUARD
                .iter()
                .chain(CURL_ARGS.iter())
                .map(|a| OsStr::new(*a))
                .collect();
            args.push(OsStr::new("-o"));
            args.push(body.as_os_str());
            args.extend(CURL_WRITE_OUT.iter().map(|a| OsStr::new(*a)));
            args.push(url.as_os_str());
            let ran = match err.try_clone() {
                Ok(f) => run_program(&self.curl, CURL, &args, Stdio::from(f)).unwrap_or(Ran {
                    stdout: Vec::new(),
                    code: 126,
                }),
                Err(_) => Ran {
                    stdout: Vec::new(),
                    code: 1,
                },
            };
            if ran.code != 0 {
                return Err(Stopped::Code(ran.code));
            }
            let next = substituted(&ran.stdout);
            if next.is_empty() {
                return Ok(());
            }
            hops += 1;
            if let Some(why) = refuse(hops, &next) {
                return Err(Stopped::Refused(why));
            }
            url = path_of(next).into_os_string();
        }
    }

    /// `_app_update_get <url>`: the body as `$(…)` keeps it, and where it
    /// came from, or the exit once its line is printed. Brand k5: when
    /// its feed on dl.k5.dev gives no answer, the same file from the K5
    /// repo's GitHub releases ([`fallback`]); every other brand, and any
    /// URL with no fallback: [`Self::get`], as before.
    pub fn get_sourced(&self, url: &str) -> Result<(Vec<u8>, Source), Exit> {
        self.get_mapped(url, feed_fallback::fallback_for)
    }

    /// [`Self::get_sourced`] with the fallback's map given (tests: K5's
    /// feeds in any brand).
    pub fn get_mapped(
        &self,
        url: &str,
        map: impl Fn(&str) -> Option<String>,
    ) -> Result<(Vec<u8>, Source), Exit> {
        if map(url).is_none() {
            return self.get(url).map(|body| (body, Source::Primary));
        }
        let Some(tmp) = self.temp_dir() else {
            out::stderr_line(&mktemp_failed(url));
            return Err(Exit::Error);
        };
        let (body, errf) = (under(&tmp, "/body"), under(&tmp, "/err"));
        let (fb_body, fb_errf) = (under(&tmp, "/fallback-body"), under(&tmp, "/fallback-err"));
        let attempt = |u: &str, body: &Path, errf: &Path, primary: bool| -> Result<(), fallback::Attempt> {
            let rule: fallback::RedirectRule<'_> = if primary { &refusal } else { &fallback::fallback_refusal };
            let followed = match File::create(errf) {
                Ok(f) => self.follow_with(u, body, &f, rule),
                Err(_) => Err(Stopped::Code(1)),
            };
            match followed {
                Ok(()) => Ok(()),
                Err(Stopped::Refused(why)) => Err(fallback::Attempt {
                    shown: format!("Error: {why}").into_bytes(),
                    fail: feed_fallback::FetchFail::Answered(why),
                }),
                Err(Stopped::Code(rc)) => {
                    let raw = std::fs::read(errf).unwrap_or_default();
                    let line = unreachable_line(u, rc, &curl_message(&raw));
                    let why = String::from_utf8_lossy(line.strip_prefix(b"Error: ").unwrap_or(&line)).into_owned();
                    Err(fallback::Attempt {
                        fail: fallback::curl_fail(rc, &raw, why),
                        shown: line,
                    })
                }
            }
        };
        let got = fallback::fetch(
            url,
            map,
            |u| attempt(u, &body, &errf, true),
            |u| attempt(u, &fb_body, &fb_errf, false),
        );
        let source = match got {
            Ok(source) => source,
            Err(failed) => {
                let _ = std::fs::remove_dir_all(&tmp);
                match failed {
                    fallback::Failed::Primary(shown) => stderr_bytes_line(&shown),
                    fallback::Failed::Both(msg) => out::stderr_line(&format!("Error: {msg}")),
                }
                return Err(Exit::Error);
            }
        };
        let from = if source == Source::GithubFallback { &fb_body } else { &body };
        // curl makes no file for an empty body.
        let answer = std::fs::read(from).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&tmp);
        Ok((substituted(&answer), source))
    }

    /// `_app_update_get <url>`: the body as `$(…)` keeps it, or the exit
    /// once its line is printed.
    pub fn get(&self, url: &str) -> Result<Vec<u8>, Exit> {
        let Some(tmp) = self.temp_dir() else {
            out::stderr_line(&mktemp_failed(url));
            return Err(Exit::Error);
        };
        let (body, errf) = (under(&tmp, "/body"), under(&tmp, "/err"));
        // `2>"$tmp/err"`; a file that can't be opened runs no curl, and
        // the code is 1.
        let followed = match File::create(&errf) {
            Ok(f) => self.follow(url, &body, &f),
            Err(_) => Err(Stopped::Code(1)),
        };
        if let Err(Stopped::Refused(why)) = &followed {
            let _ = std::fs::remove_dir_all(&tmp);
            out::stderr_line(&format!("Error: {why}"));
            return Err(Exit::Error);
        }
        let msg = std::fs::read(&errf)
            .map(|b| curl_message(&b))
            .unwrap_or_default();
        if let Err(Stopped::Code(rc)) = followed {
            let _ = std::fs::remove_dir_all(&tmp);
            stderr_bytes_line(&unreachable_line(url, rc, &msg));
            return Err(Exit::Error);
        }
        // curl makes no file for an empty body.
        let answer = std::fs::read(&body).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(substituted(&answer))
    }
}

/// Whether `form` is answered here whatever happens, never by the shell
/// CLI: the App and list forms in a build whose releases aren't on GitHub
/// (brand k5 on dl.k5.dev, a brand that isn't ours). The shell's
/// `cmd_app_update` asks the release repo's GitHub releases, so in brand
/// k5, which still carries the shell CLI, a hand-off would ask K2's
/// releases instead of the brand's feed. Brand k2: never (its shell asks
/// the same GitHub, and the hand-offs stay as they were).
pub fn feed_only(form: Form) -> bool {
    !OURS && matches!(form, Form::App | Form::List | Form::Help)
}

/// Whether a command line `update` with `-h` or `--help` in it is this
/// family's own page ([`feed_usage`]) rather than the shell's or the
/// captured one: in a build whose releases aren't on GitHub. The front
/// sends such a line here ([`crate::front`]).
pub const OWN_HELP: bool = !OURS;

/// The usage in a build whose releases aren't on GitHub (brand k5, on
/// dl.k5.dev; a brand that isn't ours): the shell's `_update_usage` with
/// the feed's host where it says GitHub, and the list form as it is here
/// (the feed names the newest release only). A brand with no app feed
/// says it doesn't update itself.
pub fn feed_usage() -> String {
    let c = CLI_NAME;
    let p = product_name!();
    let (app, list, asks) = if LATEST_URL.is_empty() {
        (
            "Show this CLI's version. This build doesn't update itself:\n                 install a newer build by hand.".to_string(),
            "Says the same: this build has no update feed.".to_string(),
            "--app and --list ask nothing".to_string(),
        )
    } else {
        let host = asked(LATEST_URL);
        (
            format!("Show this CLI's version and the newest {p} release on\n                 {p}'s update feed ({host})."),
            format!("Show the newest {p} release on {p}'s update feed."),
            format!("--app and --list ask\n  {host}, so they are refused while air-gap is on;"),
        )
    };
    let asks_tail = if LATEST_URL.is_empty() { ";" } else { "" };
    format!(
        "Usage: {c} update [--app|--cli [--check]|--list]\n\n  {c} update, {c} update --app\n                 {app}\n  {c} update --list\n                 {list}\n  {c} update --cli [--check]\n                 Show the CLI's and the local daemon's versions. The CLI\n                 updates with {p}; --check leaves out \"Nothing was changed.\"\n\n  None of these downloads or installs anything. {asks}{asks_tail} they need no running\n  daemon. --cli asks this machine's daemon for its version.\n"
    )
}

/// The line for a [`feed_only`] form that can't ask the feed here
/// (`why`: what is missing), then exit 1. A brand with no app feed says
/// [`NO_FEED`], as the forms do.
pub fn off_shell_line(why: &str) -> String {
    if LATEST_URL.is_empty() {
        return NO_FEED.to_string();
    }
    format!("Error: couldn't ask {}: {why}", asked(LATEST_URL))
}

/// `k5 update ...`: `args` is the whole command line after `argv[0]`.
/// `None`: the shell CLI answers it (see the module's notes); never for a
/// [`feed_only`] form.
pub fn run(args: &[OsString]) -> Option<Exit> {
    // The form's words are ASCII flags, so a lossy reading picks the same
    // form; only a form that stays off the shell is answered with one.
    let utf8 = args.iter().skip(1).all(|a| a.to_str().is_some());
    let lossy: Vec<String> = args
        .iter()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let words: Vec<&str> = lossy.iter().map(String::as_str).collect();
    let form = form(&words);
    // A build whose releases aren't on GitHub: its own usage, nothing
    // asked and no gate (the page names no server).
    if form == Form::Help && feed_only(form) {
        return Some(print(&feed_usage(), Exit::Ok));
    }
    let off_shell = feed_only(form);
    if !off_shell && (!utf8 || !native(form) || !python::family_native(python::here())) {
        return None;
    }
    let github = match form {
        Form::Cli { .. } | Form::Help => None,
        Form::App | Form::List if off_shell => match Github::find_own(&Env::current()) {
            Ok(g) => Some(g),
            Err(why) => {
                out::stderr_line(&off_shell_line(why));
                return Some(Exit::Error);
            }
        },
        Form::App | Form::List => Some(Github::find(&Env::current())?),
    };
    let settings = match daemon::current() {
        Ok(s) => s,
        Err(e) => {
            out::stderr_line(&format!("Error: {e}"));
            return Some(Exit::Error);
        }
    };
    if matches!(form, Form::Cli { .. }) && prelude::gate(&settings).is_none() {
        // A port curl won't take is the shell's: its URL is the port's
        // text as it is.
        settings.port_text.as_deref().and_then(curl_port)?;
    }
    Some(run_with(args, form, github.as_ref(), &settings))
}

fn run_with(args: &[OsString], form: Form, github: Option<&Github>, settings: &Settings) -> Exit {
    // The virtual desktop's guard stops every form; the connection gate
    // only `--cli`.
    match (prelude::gate(settings), form) {
        (Some(gate @ Gate::VirtualDesktop), _) | (Some(gate), Form::Cli { .. }) => {
            return gate.stop();
        }
        _ => {}
    }
    let ours = embedded::version();
    match (form, github) {
        (Form::Cli { check }, _) => {
            let theirs = ask_daemon(args, settings);
            print(&cli_lines(ours, theirs.as_deref(), check), Exit::Ok)
        }
        (Form::App, Some(github)) => app(ours, github),
        (Form::List, Some(github)) => list(github),
        // `run` finds the tools for both GitHub forms, and help is the
        // shell's.
        (Form::App | Form::List, None) | (Form::Help, _) => Exit::Error,
    }
}

/// Writes `text` to stdout; `then`, or the exit a broken stdout gives.
fn print(text: &str, then: Exit) -> Exit {
    match out::stdout(text) {
        Ok(()) => then,
        Err(e) => out::after_stdout_error(&e),
    }
}

/// The daemon's version, read from `/boot-status` on `127.0.0.1` at the
/// settings' port as `_update_daemon_version` reads it.
fn ask_daemon(args: &[OsString], settings: &Settings) -> Option<String> {
    // `run` hands a port curl won't take to the shell, and the gate
    // passed, so there is one.
    let port = settings.port_text.as_deref().and_then(curl_port)?;
    let local = Settings {
        host: "127.0.0.1".to_string(),
        port: Some(port),
        ..settings.clone()
    };
    let mut client = local.client(passport::current(args).would_refuse()).ok()?;
    // This answer's version is the line: no skew line of the transport's.
    skew::mark_shown();
    let r = client.get_update_version(BOOT_STATUS).ok()?;
    daemon_version(&r.body)
}

/// The App form after the gates.
fn app(ours: &str, github: &Github) -> Exit {
    if let Some(exit) = github.refuse() {
        return exit;
    }
    if LATEST_URL.is_empty() {
        out::stderr_line(NO_FEED);
        return Exit::Error;
    }
    if let Err(e) = out::stdout_line(CHECKING) {
        return out::after_stdout_error(&e);
    }
    let (latest, source) = match github.get_sourced(LATEST_URL) {
        Ok(got) => got,
        Err(exit) => return exit,
    };
    let tag = if OURS { latest_tag(&latest) } else { feed_tag(&latest) };
    if let Err(why) = checked_tag(tag.as_deref(), source) {
        out::stderr_line(&format!("Error: {why}"));
        return Exit::Error;
    }
    match tag {
        Some(tag) => print(&app_lines(ours, &tag), Exit::Ok),
        None => Exit::Error,
    }
}

/// A feed answer from `source` naming `tag`: from the GitHub fallback it
/// must be a K5 version (`check_fallback_manifest_version`), before it is
/// shown; a tag the answer doesn't name is the caller's, as before.
pub fn checked_tag(tag: Option<&str>, source: Source) -> Result<(), String> {
    match tag {
        Some(tag) => fallback::check_version(source, tag),
        None => Ok(()),
    }
}

/// The list form after the gates.
fn list(github: &Github) -> Exit {
    if let Some(exit) = github.refuse() {
        return exit;
    }
    if LIST_URL.is_empty() {
        out::stderr_line(NO_FEED);
        return Exit::Error;
    }
    let (releases, source) = match github.get_sourced(LIST_URL) {
        Ok(got) => got,
        Err(exit) => return exit,
    };
    // A list from the GitHub fallback (brand k5's feed, which names the
    // newest release only) must name a K5 version before it is shown.
    if source == Source::GithubFallback {
        if let Err(why) = checked_tag(feed_tag(&releases).as_deref(), source) {
            out::stderr_line(&format!("Error: {why}"));
            return Exit::Error;
        }
    }
    if let Err(e) = out::stdout_line(LIST_HEAD) {
        return out::after_stdout_error(&e);
    }
    let (lines, ok) = if OURS {
        list_lines(&releases)
    } else {
        // The feed names the newest release only.
        match feed_tag(&releases) {
            Some(tag) => (format!("  {tag}\n"), true),
            None => (String::new(), false),
        }
    };
    let exit = if ok { Exit::Ok } else { Exit::Error };
    if lines.is_empty() {
        return exit;
    }
    print(&lines, exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> String {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src");
        let mut s = String::new();
        for f in ["update.sh", "update-flags.sh", "cli-tools-policy.sh"] {
            let p = dir.join(f);
            s.push_str(
                &std::fs::read_to_string(&p)
                    .unwrap_or_else(|e| panic!("read {}: {e}", p.display())),
            );
        }
        // The shell builds its release URLs from prelude.sh's repo.
        let p = dir.join("prelude.sh");
        let prelude =
            std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
        let repo = k2_client::brand::RELEASE_REPO;
        assert!(
            prelude.contains(&format!("\n_K2_RELEASE_REPO=\"{repo}\"\n")),
            "prelude.sh's release repo is not {repo}"
        );
        assert!(
            s.contains("${_K2_RELEASE_REPO}"),
            "update.sh no longer builds its URLs from _K2_RELEASE_REPO"
        );
        s.replace("${_K2_RELEASE_REPO}", repo)
    }

    #[test]
    fn the_forms_as_k2_update_form_reads_them() {
        for (words, want) in [
            (&[][..], Form::App),
            (&["--app"], Form::App),
            (&["--app", "--check"], Form::App),
            (&["--cli"], Form::Cli { check: false }),
            (&["--cli", "--check"], Form::Cli { check: true }),
            (&["-c", "--cli"], Form::Cli { check: true }),
            (&["--cli", "--app"], Form::App),
            (&["--app", "--cli"], Form::Cli { check: false }),
            (
                &["--cli", "--app", "-c", "--cli"],
                Form::Cli { check: true },
            ),
            (&["--cli", "--list"], Form::List),
            (&["--list", "--cli"], Form::List),
            (&["--app", "--list", "--cli"], Form::List),
            (&["x", "--list"], Form::List),
            (&["--cli", "x", "--bogus"], Form::Cli { check: false }),
            (&["--CLI"], Form::App),
            (&["--LIST"], Form::App),
            (&["--check"], Form::App),
            (&["-c"], Form::App),
            (&["-l"], Form::App),
            (&["--help"], Form::Help),
            (&["--list", "-h"], Form::Help),
            (&["--cli", "--help", "--check"], Form::Help),
            (&["help"], Form::App),
            (&["-H"], Form::App),
        ] {
            assert_eq!(form(words), want, "{words:?}");
        }
    }

    /// The form's words, the dispatch and the gate's skip are the
    /// shell's.
    #[test]
    fn the_flag_loop_is_the_shell_s() {
        let s = source();
        for line in [
            // _k2_update_form.
            "_k2_update_form() {\n    local a form=app\n",
            "        case \"$a\" in -h|--help) echo help; return 0 ;; esac\n",
            "            --list) echo list; return 0 ;;\n            --app) form=app ;;\n            --cli) form=cli ;;\n",
            "    echo \"$form\"\n}\n",
            // The connection gate skips every form but --cli.
            "if [ \"${1:-}\" = \"update\" ]; then\n    case \"$(_k2_update_form \"${@:2}\")\" in help|app|list) _skip_conn_gate=1 ;; esac\nfi\n",
            // cmd_update_v2.
            "        case \"$a\" in --check|-c) cli_args+=(\"$a\") ;; esac\n",
            "    case \"$(_k2_update_form \"$@\")\" in\n        help) _update_usage ;;\n        list) cmd_app_update --list ;;\n        cli)  cmd_update ${cli_args[@]+\"${cli_args[@]}\"} ;;\n        *)    cmd_app_update ;;\n    esac\n",
            // cmd_update.
            "            --check|-c) check_only=1; shift ;;\n",
            // cmd_app_update: air-gap first, then the form.
            "cmd_app_update() {\n    # Both forms ask GitHub: refused under air-gap, like k2 daemon install.\n    _k2_refuse_if_airgap\n    if [ \"${1:-}\" = \"--list\" ]; then\n",
        ] {
            assert!(s.contains(line), "no `{line}` in cli/src");
        }
    }

    /// The URLs, the programs' arguments and every line are the shell's
    /// (brand k2: the shell CLI is ours and prints our names).
    #[test]
    fn the_texts_are_the_shell_s() {
        if k2_client::brand::BRAND_ID != "k2" {
            return;
        }
        let s = source();
        let (head, tail) = CURL_ARGS.split_at(5);
        for want in [
            format!(
                "    _K2_GITHUB_REFUSED=\"\"\n    _k2_github_curl \"$1\" {} \\\n        {} \"{}\" -o \"$tmp/body\" 2>\"$tmp/err\" || rc=$?\n",
                head.join(" "),
                tail[0],
                tail[1]
            ),
            format!(
                "        next=$({CURL} {} \"$@\" {} '{}' \"$url\") || rc=$?\n",
                CURL_GUARD.join(" "),
                CURL_WRITE_OUT[0],
                CURL_WRITE_OUT[1]
            ),
            format!("_K2_GITHUB_HOSTS=\"{}\"\n", GITHUB_HOSTS.join(" ")),
            format!("_K2_GITHUB_MAX_REDIRS={MAX_REDIRS}\n"),
            "        [ \"$rc\" -eq 0 ] || return \"$rc\"\n        [ -n \"$next\" ] || return 0\n        hops=$((hops + 1))\n        if [ \"$hops\" -gt \"$_K2_GITHUB_MAX_REDIRS\" ]; then\n".to_string(),
            "            _K2_GITHUB_REFUSED=\"GitHub redirected more than $_K2_GITHUB_MAX_REDIRS times (the last to $(_k2_github_where \"$next\")); stopped there\"\n".to_string(),
            "        case \"$next\" in\n            https://*) ;;\n            *) _K2_GITHUB_REFUSED=\"GitHub redirected to $(_k2_github_where \"$next\"), which is not https; nothing was sent there\"\n".to_string(),
            "        if ! _k2_github_url_ok \"$next\"; then\n            _K2_GITHUB_REFUSED=\"GitHub redirected to $(_k2_github_where \"$next\"), which is not GitHub; nothing was sent there\"\n".to_string(),
            "    rest=\"${1#https://}\"\n    host=\"${rest%%[/?#]*}\"\n    for h in $_K2_GITHUB_HOSTS; do\n        [ \"$host\" = \"$h\" ] && return 0\n    done\n".to_string(),
            "        *://*) scheme=\"${1%%://*}\"; rest=\"${1#*://}\"; rest=\"${scheme}://${rest%%[/?#]*}\" ;;\n        *) rest=\"${1%%[/?#]*}\" ;;\n    esac\n    printf '%s' \"$rest\" | LC_ALL=C tr -cd '[:graph:]'\n".to_string(),
            "    if [ -n \"$_K2_GITHUB_REFUSED\" ]; then\n        rm -rf \"$tmp\"\n        echo \"Error: $_K2_GITHUB_REFUSED\" >&2\n        return 1\n    fi\n    msg=$(head -n 1 \"$tmp/err\" | sed 's/^curl: ([0-9]*) //')\n".to_string(),
            format!("    asked=$(_k2_asked_name \"$1\")\n    tmp=$({MKTEMP} {MKTEMP_DIR} \"${{TMPDIR:-/tmp}}/{TEMP_NAME}\") || {{\n        echo \"Error: couldn't make a temp file to ask $asked\" >&2\n        return 1\n    }}\n"),
            "_k2_asked_name() {\n    if _k2_github_url_ok \"$1\"; then\n        echo GitHub\n        return 0\n    fi\n    local rest=\"${1#*://}\"\n    printf '%s\\n' \"${rest%%[/?#]*}\"\n}\n".to_string(),
            "    if [ \"$rc\" -ne 0 ]; then\n        rm -rf \"$tmp\"\n".to_string(),
            "        echo \"Error: couldn't reach $asked (curl exit $rc${msg:+: $msg})\" >&2\n        return 1\n    fi\n    # curl makes no file for an empty body.\n    if [ -f \"$tmp/body\" ]; then cat \"$tmp/body\"; fi\n    rm -rf \"$tmp\"\n".to_string(),
            format!("        releases=$(_app_update_get \"{LIST_URL}\") || exit 1\n        echo \"{LIST_HEAD}\"\n        printf '%s' \"$releases\" | python3 -c \""),
            format!("    echo \"{CHECKING}\"\n    local latest\n    latest=$(_app_update_get \"{LATEST_URL}\") || exit 1\n"),
            "    tag=$(echo \"$latest\" | python3 -c \"import json,sys; print(json.loads(sys.stdin.read()).get('tag_name','unknown'))\" 2>/dev/null)\n".to_string(),
            r#""http://127.0.0.1:${PORT}/boot-status" 2>/dev/null) || return 0"#.to_string(),
            "_K2_CURL_TRIES=1 _k2_curl \"\" -s --connect-timeout 2 --max-time 4 \\".to_string(),
        ] {
            assert!(s.contains(&want), "no `{want}` in cli/src");
        }
        assert_eq!(ACCEPT, "Accept: application/vnd.github.v3+json");
        assert_eq!(
            unreachable_line(LATEST_URL, 7, b"x y"),
            b"Error: couldn't reach GitHub (curl exit 7: x y)".to_vec()
        );
        // `_k2_asked_name`, both ways.
        assert_eq!(mktemp_failed(LATEST_URL), "Error: couldn't make a temp file to ask GitHub");
        assert_eq!(asked("https://api.github.com/repos/x"), "GitHub");
        assert_eq!(asked("https://dl.example/a?b#c"), "dl.example");
        assert_eq!(asked("http://github.com/x"), "github.com", "not https: not GitHub's");
        let echoed = |text: &str| {
            for line in text.lines() {
                let want = if line.is_empty() {
                    r#"echo """#.to_string()
                } else {
                    format!(r#"echo "{line}""#)
                };
                assert!(s.contains(&want), "no `{want}` in update.sh");
            }
        };
        let (v, d) = ("${K2_CLI_VERSION}", "${daemon_version}");
        echoed(&cli_lines(v, None, false));
        assert!(
            cli_lines(d, Some(d), true).contains("K2 daemon: ${daemon_version} (same as the CLI)")
        );
        assert!(s.contains(r#"echo "K2 daemon: ${daemon_version} (same as the CLI)""#));
        assert!(cli_lines(v, Some(d), true)
            .contains("K2 daemon: ${daemon_version} (differs from the CLI's ${K2_CLI_VERSION})"));
        assert!(s.contains(
            r#"echo "K2 daemon: ${daemon_version} (differs from the CLI's ${K2_CLI_VERSION})""#
        ));
        echoed(&app_lines("$K2_CLI_VERSION", "$tag"));
        // The list's line, in the Python.
        assert!(s.contains("    print(f'  {tag}  {date}{pre}')"));
        assert!(s.contains("    date = r.get('published_at', '')[:10]"));
        assert!(s.contains("    tag = r.get('tag_name', '?')"));
        assert!(s.contains("    pre = ' (pre-release)' if r.get('prerelease') else ''"));
        assert!(s.contains("data = json.loads(sys.stdin.read())\nfor r in data:\n"));
        assert!(s.contains(r#"v = b.get("version") if isinstance(b, dict) else None"#));
        assert!(s.contains(r#"    b = json.loads(sys.stdin.read() or "null")"#));
    }

    #[test]
    fn curl_s_message_as_head_and_sed_keep_it() {
        for (stderr, want) in [
            ("", ""),
            (
                "curl: (22) The requested URL returned error: 404\n",
                "The requested URL returned error: 404",
            ),
            (
                "curl: (6) Could not resolve host: x\nmore\n",
                "Could not resolve host: x",
            ),
            ("curl: (7) a", "a"),
            ("curl: () b\n", "b"),
            ("curl: (7)b\n", "curl: (7)b"),
            ("curl: (7x) c\n", "curl: (7x) c"),
            ("curl: noise on stderr\n", "curl: noise on stderr"),
            (" curl: (7) d\n", " curl: (7) d"),
            ("curl: (7) curl: (8) e\n", "curl: (8) e"),
            ("\nsecond\n", ""),
            ("a\0b\n", "ab"),
            ("tab\tand\r\n", "tab\tand\r"),
        ] {
            assert_eq!(
                curl_message(stderr.as_bytes()),
                want.as_bytes().to_vec(),
                "{stderr:?}"
            );
        }
        assert_eq!(curl_message(b"\xff\xfe\n"), b"\xff\xfe".to_vec());
    }

    #[test]
    fn the_lines_when_github_is_out_of_reach() {
        assert_eq!(
            unreachable_line(LATEST_URL, 22, b""),
            format!("{}22)", unreachable_head(LATEST_URL)).into_bytes()
        );
        if !OURS {
            return;
        }
        assert_eq!(
            unreachable_line(LATEST_URL, 22, b"The requested URL returned error: 404"),
            b"Error: couldn't reach GitHub (curl exit 22: The requested URL returned error: 404)"
                .to_vec()
        );
        assert_eq!(
            unreachable_line(LATEST_URL, 22, b""),
            b"Error: couldn't reach GitHub (curl exit 22)".to_vec()
        );
        assert_eq!(
            unreachable_line(LATEST_URL, 141, b"\xff"),
            b"Error: couldn't reach GitHub (curl exit 141: \xff)".to_vec()
        );
    }

    #[test]
    fn the_temp_file_s_place() {
        // With no TMPDIR, `/tmp` (off Unix, the system's temp folder).
        let unset = format!("{}/k2-update.XXXXXX", crate::offline::default_tmpdir());
        if cfg!(unix) {
            assert_eq!(unset, "/tmp/k2-update.XXXXXX");
        }
        for (tmpdir, want) in [
            (None, unset.as_str()),
            (Some(""), unset.as_str()),
            (Some("/var/t"), "/var/t/k2-update.XXXXXX"),
            (Some("/var/t/"), "/var/t//k2-update.XXXXXX"),
            (Some("rel"), "rel/k2-update.XXXXXX"),
        ] {
            assert_eq!(
                temp_template(tmpdir.map(OsStr::new)),
                OsString::from(want),
                "{tmpdir:?}"
            );
        }
    }

    /// A refused redirect names GitHub and where it pointed, never the
    /// brand's command or product (ours); the list's head names the
    /// product.
    #[test]
    fn the_redirect_lines_say_github_never_the_brand_s_name() {
        let cli = k2_client::brand::CLI_NAME;
        let product = k2_client::brand::PRODUCT_NAME;
        assert_eq!(LIST_HEAD, format!("Available {product} releases:"));
        if !OURS {
            return;
        }
        for (hops, next) in [
            (MAX_REDIRS + 1, "https://github.com/x"),
            (1, "http://api.github.com/x"),
            (1, "https://evil.example/x"),
        ] {
            let line = refusal(hops, next.as_bytes()).expect("refused");
            assert!(line.starts_with("GitHub redirected "), "{line}");
            for name in [cli, product] {
                assert!(!line.contains(name), "{line} names {name}");
            }
        }
        assert_eq!(LIST_HEAD, format!("Available {product} releases:"));
    }

    /// `_k2_github_url_ok`: https on one of GitHub's hosts, exactly (ours).
    #[test]
    fn only_github_s_hosts_over_https_are_followed() {
        if !OURS {
            return;
        }
        for (url, want) in [
            (
                "https://api.github.com/repositories/42/releases/latest",
                true,
            ),
            ("https://github.com/o/r/releases/download/v1/x", true),
            ("https://objects.githubusercontent.com/x?sig=1", true),
            ("https://release-assets.githubusercontent.com/x?sig=1", true),
            ("https://github.com", true),
            ("https://github.com?x", true),
            ("https://github.com#x", true),
            ("http://github.com/x", false),
            ("HTTPS://github.com/x", false),
            ("https://GitHub.com/x", false),
            ("https://evil.example/x", false),
            ("https://github.com.evil.example/x", false),
            ("https://evil.example/github.com", false),
            ("https://api.github.com@evil.example/x", false),
            ("https://name@github.com/x", false),
            ("https://api.github.com:443/x", false),
            ("https://api.github.com:8443/x", false),
            ("https://github.com objects.githubusercontent.com/x", false),
            ("https://.github.com/x", false),
            ("https:///x", false),
            ("https://", false),
            ("ftp://github.com/x", false),
            ("", false),
        ] {
            assert_eq!(github_url_ok(url.as_bytes()), want, "{url}");
        }
    }

    /// `_k2_github_where`: the scheme and host, printable bytes only.
    #[test]
    fn the_error_line_names_the_scheme_and_host() {
        for (url, want) in [
            ("https://evil.example/a/b?c#d", "https://evil.example"),
            ("http://api.github.com/x", "http://api.github.com"),
            (
                "https://api.github.com@evil.example/x",
                "https://api.github.com@evil.example",
            ),
            (
                "https://api.github.com:8443/x",
                "https://api.github.com:8443",
            ),
            ("https://h?q=/x", "https://h"),
            ("a://b://c/d", "a://b:"),
            ("evil.example/x", "evil.example"),
            (
                "https://ev il\u{1b}[31m.example/x",
                "https://evil[31m.example",
            ),
            ("https://\u{e9}.example/", "https://.example"),
            ("", ""),
        ] {
            assert_eq!(github_where(url.as_bytes()), want, "{url:?}");
        }
    }

    /// `_k2_github_curl`'s checks, in its order: the cap, https, the host
    /// (ours; a brand that isn't ours is in
    /// `partner_update_reads_the_brand_feed_and_never_the_release_repo`).
    #[test]
    fn a_redirect_is_followed_or_refused_as_the_shell_does() {
        if !OURS {
            return;
        }
        assert_eq!(refusal(1, b"https://api.github.com/repositories/1"), None);
        assert_eq!(refusal(MAX_REDIRS, b"https://github.com/x"), None);
        assert_eq!(
            refusal(MAX_REDIRS + 1, b"https://github.com/x"),
            Some("GitHub redirected more than 5 times (the last to https://github.com); stopped there".into())
        );
        assert_eq!(
            refusal(MAX_REDIRS + 1, b"http://evil.example/x"),
            Some("GitHub redirected more than 5 times (the last to http://evil.example); stopped there".into())
        );
        assert_eq!(
            refusal(1, b"http://api.github.com/x"),
            Some("GitHub redirected to http://api.github.com, which is not https; nothing was sent there".into())
        );
        assert_eq!(
            refusal(2, b"https://evil.example/x"),
            Some("GitHub redirected to https://evil.example, which is not GitHub; nothing was sent there".into())
        );
        assert_eq!(MAX_REDIRS, 5);
    }

    /// `_app_update_get` against a stub curl and the real mktemp: the
    /// arguments of each hop, the body, the code, and no file left.
    #[cfg(unix)]
    #[test]
    fn the_get_runs_mktemp_and_curl_as_the_shell_does() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("k5-update-get-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let tmp = d.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let log = d.join("argv");
        let curl = d.join("curl");
        let path = std::env::var_os("PATH").expect("a PATH");
        let mktemp = daemon::find_on_path(MKTEMP, path).expect("a mktemp on PATH");
        let github = |template: &Path| Github {
            curl: curl.clone(),
            mktemp: mktemp.clone(),
            template: temp_template(Some(template.as_os_str())),
            airgap: airgap::State::Off,
            settings_file: d.join("settings.json"),
        };
        let left = || std::fs::read_dir(&tmp).unwrap().count();
        // The stub curl logs its arguments, one hop a line, with -o's
        // file as <body> (and that file's name in `opath`); writes `err`
        // on stderr; then, when `hops` has a line `<url> <next>`, prints
        // <next> as -w does and exits 0; else writes `body` where -o says
        // and exits `rc`.
        std::fs::write(
            &curl,
            format!(
                r#"#!/bin/sh
d='{d}'
prev=""; url=""; out=""
for a in "$@"; do
    if [ "$prev" = "-o" ]; then out="$a"; printf '[<body>]'; else printf '[%s]' "$a"; fi
    prev="$a"; url="$a"
done >> "$d/argv"
echo >> "$d/argv"
echo "$out" > "$d/opath"
cat "$d/err" >&2
next=$(while read -r from to; do [ "$from" = "$url" ] && printf '%s' "$to"; done < "$d/hops")
if [ -n "$next" ]; then printf '%s' "$next"; exit 0; fi
cat "$d/body" > "$out"
exit "$(cat "$d/rc")"
"#,
                d = d.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let call = |g: &Github, hops: &[(&str, &str)], body: &str, err: &str, rc: i32| {
            let _ = std::fs::remove_file(&log);
            let mut h = String::new();
            for (from, to) in hops {
                h.push_str(&format!("{from} {to}\n"));
            }
            std::fs::write(d.join("hops"), h).unwrap();
            std::fs::write(d.join("body"), body).unwrap();
            std::fs::write(d.join("err"), err).unwrap();
            std::fs::write(d.join("rc"), rc.to_string()).unwrap();
            g.get(LATEST_URL)
        };
        let hop = |url: &str| {
            let mut line = String::new();
            for a in CURL_GUARD.iter().chain(CURL_ARGS.iter()) {
                line.push_str(&format!("[{a}]"));
            }
            line.push_str("[-o][<body>]");
            for a in CURL_WRITE_OUT.iter().chain([&url]) {
                line.push_str(&format!("[{a}]"));
            }
            line.push('\n');
            line
        };
        let logged = || std::fs::read_to_string(&log).unwrap();
        let g = github(&tmp);
        assert_eq!(
            call(&g, &[], "{\"tag_name\":\"v1\"}\n\n", "curl: noise\n", 0),
            Ok(b"{\"tag_name\":\"v1\"}".to_vec())
        );
        assert_eq!(logged(), hop(LATEST_URL));
        let opath = std::fs::read_to_string(d.join("opath")).unwrap();
        assert!(
            opath.starts_with(&format!("{}/k2-update.", tmp.display()))
                && opath.ends_with("/body\n"),
            "{opath}"
        );
        assert_eq!(left(), 0, "a temp file left");
        assert_eq!(
            call(
                &g,
                &[],
                "partial",
                "curl: (22) The requested URL returned error: 404\n",
                22
            ),
            Err(Exit::Error)
        );
        assert_eq!(left(), 0, "a temp file left");
        // A moved repository: the 301 to the new path is followed.
        let moved_at = format!("https://{}/repositories/42/releases/latest", hosts()[0]);
        let moved = moved_at.as_str();
        assert_eq!(
            call(&g, &[(LATEST_URL, moved)], "{\"tag_name\":\"v2\"}", "", 0),
            Ok(b"{\"tag_name\":\"v2\"}".to_vec())
        );
        assert_eq!(logged(), format!("{}{}", hop(LATEST_URL), hop(moved)));
        assert_eq!(left(), 0, "a temp file left");
        // Five hops through the hosts (GitHub's, for ours): followed; a
        // sixth: refused.
        let chain: Vec<String> = (0..7)
            .map(|i| format!("https://{}/c/{i}", hosts()[i % hosts().len()]))
            .collect();
        let mut hops: Vec<(&str, &str)> = vec![(LATEST_URL, chain[0].as_str())];
        for i in 0..4 {
            hops.push((chain[i].as_str(), chain[i + 1].as_str()));
        }
        assert_eq!(call(&g, &hops, "five", "", 0), Ok(b"five".to_vec()));
        assert_eq!(logged().lines().count(), 6);
        hops.push((chain[4].as_str(), chain[5].as_str()));
        assert_eq!(call(&g, &hops, "six", "", 0), Err(Exit::Error));
        assert_eq!(
            logged().lines().count(),
            6,
            "the sixth redirect's target was asked"
        );
        assert!(!logged().contains(&chain[5]));
        assert_eq!(left(), 0, "a temp file left");
        // Off the hosts, or plain http: refused, never asked.
        let plain = format!("http://{}/x", hosts()[0]);
        for to in ["https://evil.example/x", plain.as_str()] {
            assert_eq!(
                call(&g, &[(LATEST_URL, to)], "x", "", 0),
                Err(Exit::Error),
                "{to}"
            );
            assert_eq!(logged(), hop(LATEST_URL), "{to}");
            assert_eq!(left(), 0, "a temp file left");
        }
        // mktemp fails: curl never runs.
        assert_eq!(
            call(&github(&d.join("no-such-folder")), &[], "x", "", 0),
            Err(Exit::Error)
        );
        assert!(!log.exists(), "curl ran with no temp folder");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_daemon_s_version_as_the_shell_reads_it() {
        for (body, want) in [
            (r#"{"phase":"ready","version":"0.46.14"}"#, Some("0.46.14")),
            (r#"{"version":"v0.46.14"}"#, Some("0.46.14")),
            (r#"{"version":"vv1"}"#, Some("v1")),
            (
                "{\"version\":\" \\u00a00.1\\u2003\\u001c\\n\"}\n\n",
                Some("0.1"),
            ),
            (r#"{"version":"0.1\n0.2"}"#, Some("0.1\n0.2")),
            (r#"{"version":"1","version":"2"}"#, Some("2")),
            (r#"{"version":"a\u0000b"}"#, Some("ab")),
            (r#"{"version":"v"}"#, None),
            (r#"{"version":"\u0000"}"#, None),
            (r#"{"version":"  "}"#, None),
            (r#"{"version":46}"#, None),
            (r#"{"version":null}"#, None),
            (r#"{"phase":"ready"}"#, None),
            (r#"["version"]"#, None),
            ("", None),
            ("\n\n", None),
            ("not json", None),
            ("\u{feff}{\"version\":\"1\"}", None),
        ] {
            assert_eq!(daemon_version(body.as_bytes()).as_deref(), want, "{body:?}");
        }
        assert_eq!(daemon_version(b"{\"version\":\"1\xff\"}"), None);
    }

    #[test]
    fn the_newest_tag_as_the_shell_s_python_prints_it() {
        for (body, want) in [
            (r#"{"tag_name":"v0.46.20"}"#, Some("v0.46.20")),
            (r#"{"message":"API rate limit exceeded"}"#, Some("unknown")),
            (r#"{"tag_name":null}"#, Some("None")),
            (r#"{"tag_name":true}"#, Some("True")),
            (r#"{"tag_name":46}"#, Some("46")),
            (r#"{"tag_name":1.5e3}"#, Some("1500.0")),
            (r#"{"tag_name":["a",1]}"#, Some("['a', 1]")),
            ("{\"tag_name\":\"v1\\n\\n\"}\n", Some("v1")),
            (r#"{"tag_name":"a\u0000b"}"#, Some("ab")),
            ("[1]", None),
            ("\"x\"", None),
            ("", None),
            ("<html>", None),
        ] {
            assert_eq!(latest_tag(body.as_bytes()).as_deref(), want, "{body:?}");
        }
    }

    #[test]
    fn the_list_as_the_shell_s_python_prints_it() {
        let (out, ok) = list_lines(
            br#"[{"tag_name":"v0.46.20","published_at":"2026-11-18T01:02:03Z","prerelease":false},
                {"tag_name":"v0.47.0-rc1","published_at":"2026-11-19T00:00:00Z","prerelease":true},
                {"published_at":["a",1,2,3,4,5,6,7,8,9,10,11]},
                {"tag_name":null,"prerelease":"yes"}]"#,
        );
        assert!(ok);
        assert_eq!(
            out,
            "  v0.46.20  2026-11-18\n  v0.47.0-rc1  2026-11-19 (pre-release)\n  ?  ['a', 1, 2, 3, 4, 5, 6, 7, 8, 9]\n  None   (pre-release)\n"
        );
        for (body, want, ok) in [
            ("{}", "", true),
            ("\"\"", "", true),
            ("[]", "", true),
            (r#"{"a":1}"#, "", false),
            ("\"x\"", "", false),
            ("5", "", false),
            ("null", "", false),
            ("not json", "", false),
            ("", "", false),
            (r#"[{"tag_name":"a"},5]"#, "  a  \n", false),
            (
                r#"[{"tag_name":"a"},{"published_at":null}]"#,
                "  a  \n",
                false,
            ),
            (r#"[{"published_at":{}}]"#, "", false),
        ] {
            assert_eq!(
                list_lines(body.as_bytes()),
                (want.to_string(), ok),
                "{body:?}"
            );
        }
    }

    #[test]
    fn python_s_whitespace() {
        for c in [
            '\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{1c}', '\u{1f}', '\u{85}', '\u{a0}',
            '\u{3000}',
        ] {
            assert!(py_space(c), "{c:?}");
        }
        for c in ['\0', '\u{1b}', 'a', '\u{200b}', '\u{feff}'] {
            assert!(!py_space(c), "{c:?}");
        }
    }

    /// Whether `text` names GitHub, the release repo or k2.dev.
    fn names_ours(text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        lower.contains("github")
            || k2_client::brand::RELEASE_REPO_NAMES
                .iter()
                .any(|n| lower.contains(&n.to_ascii_lowercase()))
            || lower.contains("k2.dev")
    }

    /// 0.46.20: `update --app` offers a K2 tag and never another product's
    /// (0.47.0 is K5): its line instead of the download lines, as the
    /// shell's `_k2_other_product` says it.
    #[test]
    fn update_app_names_another_product_s_tag_and_offers_no_download() {
        // Brand k2 names the release page; a brand whose releases aren't on
        // GitHub says the app installs it, then its site.
        let offers = |t: &str| t.contains("To update the app, download from:") || t.contains(APP_INSTALLS);
        assert!(offers(&app_lines("0.46.20", "v0.46.21")));
        if k2_client::brand::OTHER_PRODUCT_FROM.is_none() {
            assert!(offers(&app_lines("0.46.20", "v0.47.0")));
            return;
        }
        let line = k2_client::update_gate::other_product_line("v0.47.0");
        assert_eq!(app_lines("0.46.20", "v0.47.0"), format!("  Current: v0.46.20\n  Latest:  v0.47.0\n\n{line}\n"));
        assert_eq!(app_lines("0.46.20", "v0.47.0-rc1").matches("download from").count(), 0);
        assert!(app_lines("0.46.20", "unknown").contains("download from"), "a tag that isn't a version");
        // The shell's copy: the same ceiling, words and branch.
        let s = source();
        for want in [
            "_K2_OTHER_PRODUCT_FROM=\"0.47.0\"\n",
            "_K2_SUCCESSOR_NAME=\"K5\"\n",
            "    echo \"$1 is a different product ($_K2_SUCCESSOR_NAME), not a $_K2_PRODUCT_NAME update: $_K2_PRODUCT_NAME installs only $_K2_PRODUCT_NAME updates. Use Upgrade to $_K2_SUCCESSOR_NAME instead.\"\n",
            "    if _k2_other_product \"$tag\"; then\n        _k2_other_product_line \"$tag\"\n        return\n    fi\n",
            "        if (a !~ /^v?[0-9]+\\.[0-9]+\\.[0-9]+[a-z]*([-+].*)?$/) exit 1\n",
        ] {
            assert!(s.contains(want), "no `{want}` in update.sh");
        }
        assert_eq!(Some("0.47.0"), k2_client::brand::OTHER_PRODUCT_FROM);
        let filled = "$1 is a different product ($_K2_SUCCESSOR_NAME), not a $_K2_PRODUCT_NAME update: $_K2_PRODUCT_NAME installs only $_K2_PRODUCT_NAME updates. Use Upgrade to $_K2_SUCCESSOR_NAME instead."
            .replace("$1", "v0.47.0")
            .replace("$_K2_SUCCESSOR_NAME", k2_client::brand::SUCCESSOR_NAME)
            .replace("$_K2_PRODUCT_NAME", k2_client::brand::PRODUCT_NAME);
        assert_eq!(filled, line);
    }

    /// Partner test: `<cli> update` and `--list` ask GitHub for the release
    /// repo when the brand is ours (byte for byte as before), and the
    /// brand's own app feed when it isn't: nothing it asks, follows or
    /// prints names GitHub, the release repo or k2.dev, a redirect to
    /// github.com is refused and one to the feed's host followed.
    #[test]
    fn partner_update_reads_the_brand_feed_and_never_the_release_repo() {
        if OURS {
            let r = k2_client::brand::RELEASE_REPO;
            assert_eq!(LATEST_URL, format!("https://api.github.com/repos/{r}/releases/latest"));
            assert_eq!(LIST_URL, format!("https://api.github.com/repos/{r}/releases?per_page=10"));
            assert_eq!(SOURCE, "GitHub");
            assert_eq!(hosts(), &GITHUB_HOSTS);
            return;
        }
        let feed = APP_FEED_URL.expect("a brand whose releases aren't on GitHub here has an app feed");
        assert_eq!(LATEST_URL, feed);
        assert_eq!(LIST_URL, feed);
        assert_eq!(hosts(), k2_client::brand::release_hosts());
        let lines = app_lines("1.0.0", "v2.0.0");
        assert_eq!(
            lines,
            format!(
                "  Current: v1.0.0\n  Latest:  v2.0.0\n\n\
                 This command only checks. The app installs updates itself:\n  \
                 its menu, Check for Updates\u{2026}, or Settings \u{2192} General.\n\
                 Only if the app can't update itself, download it from:\n  {PUBLIC_SITE}\n"
            )
        );
        let refused = [
            refusal(MAX_REDIRS + 1, feed.as_bytes()).expect("past the cap"),
            refusal(1, b"http://updates.example.invalid/x").expect("plain http"),
            refusal(1, b"https://github.com/x").expect("github.com"),
        ];
        let (mk, head) = (mktemp_failed(LATEST_URL), unreachable_head(LATEST_URL));
        // Brand k5 is ours: its site is k2.dev today; it never names GitHub
        // or the release repo. A brand that isn't ours names none of them.
        let names = |text: &str| {
            if k2_client::brand::IS_OURS {
                text.to_ascii_lowercase().contains("github")
            } else {
                names_ours(text)
            }
        };
        for text in [LATEST_URL, LIST_URL, ACCEPT, mk.as_str(), head.as_str(), SOURCE, lines.as_str()] {
            assert!(!names(text), "{text}");
        }
        for text in &refused[..2] {
            assert!(!names(text), "{text}");
        }
        if k2_client::brand::BRAND_ID == "k5" {
            assert_eq!(LATEST_URL, "https://dl.k5.dev/k5/releases/latest/download/latest.json");
            assert_eq!(SOURCE, "K5's update feed");
            assert_eq!(hosts(), &["dl.k5.dev"]);
            assert_eq!(mk, "Error: couldn't make a temp file to ask dl.k5.dev");
        }
        assert!(refused[2].starts_with(&format!("{SOURCE} redirected to https://github.com, which is not")), "{}", refused[2]);
        assert!(!github_url_ok(b"https://github.com/x"), "github.com is not this brand's");
        assert!(!github_url_ok(b"https://api.github.com/x"));
        assert!(github_url_ok(feed.as_bytes()), "{feed}");
        assert_eq!(refusal(1, feed.as_bytes()), None, "a redirect to the feed's host is followed");
        assert_eq!(feed_tag(br#"{"version":"0.46.20","platforms":{}}"#).as_deref(), Some("v0.46.20"));
        assert_eq!(feed_tag(br#"{"version":"v0.46.20"}"#).as_deref(), Some("v0.46.20"));
        for bad in [&br#"{"tag_name":"v1"}"#[..], br#"{"version":""}"#, br#"{"version":5}"#, b"[1]", b"", b"<html>"] {
            assert_eq!(feed_tag(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
        // The error lines name the feed's host, even for a URL on GitHub.
        assert_eq!(asked("https://github.com/x"), "github.com");
        assert!(!mk.contains("GitHub") && !head.contains("GitHub"), "{mk} / {head}");
        if k2_client::brand::BRAND_ID == "xy" {
            assert_eq!(mk, "Error: couldn't make a temp file to ask updates.example.invalid");
            assert_eq!(head, "Error: couldn't reach updates.example.invalid (curl exit ");
            assert_eq!(LATEST_URL, "https://updates.example.invalid/latest.json");
            assert_eq!(hosts(), &["updates.example.invalid"]);
        }
    }

    /// Brand k5 carries the shell CLI, whose `cmd_app_update` asks K2's
    /// GitHub releases: its App and list forms never go there. Brand k2's
    /// hand-offs stay as they were. Bite: with `feed_only` false in brand
    /// k5, the brand-k5 asserts fail (and check-update-output.sh's no-curl
    /// form names GitHub).
    #[test]
    fn a_brand_off_github_hands_no_app_or_list_form_to_the_shell() {
        let forms = [Form::Cli { check: false }, Form::Cli { check: true }, Form::App, Form::List, Form::Help];
        for f in forms {
            assert_eq!(feed_only(f), !OURS && matches!(f, Form::App | Form::List | Form::Help), "{f:?}");
            assert!(!feed_only(f) || !OURS);
        }
        if k2_client::brand::BRAND_ID == "k2" {
            assert!(forms.iter().all(|f| !feed_only(*f)), "brand k2 asks GitHub through the shell as before");
        }
        if k2_client::brand::BRAND_ID == "k5" {
            let carries_shell = !k2_client::brand::CLI_NO_BASH;
            assert!(carries_shell, "brand k5 still carries the shell CLI (the reason for this)");
            assert!(feed_only(Form::App) && feed_only(Form::List) && feed_only(Form::Help));
            let usage = feed_usage();
            assert!(usage.starts_with("Usage: k5 update [--app|--cli [--check]|--list]\n"), "{usage}");
            assert!(usage.contains("the newest K5 release on\n                 K5's update feed (dl.k5.dev)."), "{usage}");
            assert!(usage.contains("--app and --list ask\n  dl.k5.dev, so they are refused while air-gap is on; they need no running\n"), "{usage}");
            assert!(!usage.contains("GitHub") && !usage.contains("K2") && !usage.contains("k2 "), "{usage}");
            assert_eq!(off_shell_line("curl isn't on PATH"), "Error: couldn't ask dl.k5.dev: curl isn't on PATH");
        }
        if !OURS && !LATEST_URL.is_empty() {
            let line = off_shell_line("mktemp isn't on PATH");
            assert!(line.starts_with(&format!("Error: couldn't ask {}: ", asked(LATEST_URL))), "{line}");
            assert!(!line.to_ascii_lowercase().contains("github"), "{line}");
        }
        // find_own: what is missing, in order; no shell to match.
        let d = std::env::temp_dir().join(format!("k5-update-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let tool = |n: &str| {
            let p = d.join(n);
            std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        };
        let path = d.to_str().expect("a UTF-8 temp folder");
        let err = |e: &Env| Github::find_own(e).err();
        assert_eq!(err(&Env::of(&[("PATH", path), ("HOME", path)])), Some("curl isn't on PATH"));
        tool(CURL);
        assert_eq!(err(&Env::of(&[("PATH", path), ("HOME", path)])), Some("mktemp isn't on PATH"));
        tool(MKTEMP);
        assert_eq!(err(&Env::of(&[("PATH", path)])), Some("HOME isn't set"));
        let ok = Env::of(&[("PATH", path), ("HOME", path), ("BASH_ENV", "/x"), ("BASH_FUNC_curl%%", "() { :; }")]);
        let g = Github::find_own(&ok).expect("curl, mktemp and HOME: found, whatever bash would read");
        assert_eq!(g.curl, d.join(CURL));
        assert!(Github::find(&ok).is_none(), "the shell's finder still stands down for bash's startup files");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_switches_pick_the_forms() {
        assert_eq!(native(Form::Cli { check: true }), CLI_NATIVE);
        assert_eq!(native(Form::App), APP_NATIVE);
        assert_eq!(native(Form::List), LIST_NATIVE);
        assert!(!native(Form::Help));
    }

    // ── brand k5's GitHub fallback for the feed (`Github::get_mapped`) ──
    //
    // K5's feeds are given (`fallback::tests::k5_map`), so these run in
    // every brand's build; a stand-in curl answers and counts the calls.

    #[cfg(unix)]
    mod k5_fallback {
        use super::*;
        use crate::families::update::fallback::tests::{k5_map, StandIn};

        const FEED: &str = "https://dl.k5.dev/k5/releases/latest/download/latest.json";
        const GH_FEED: &str = "https://github.com/Alakazam-211/K2/releases/download/k5-feed/latest.json";

        fn github(si: &StandIn) -> Github {
            let path = std::env::var_os("PATH").expect("a PATH to find mktemp on");
            let mktemp = daemon::find_on_path(MKTEMP, path).expect("mktemp on PATH");
            let tmp = si.dir.join("tmp");
            std::fs::create_dir_all(&tmp).unwrap();
            Github {
                curl: si.curl.clone(),
                mktemp,
                template: temp_template(Some(tmp.as_os_str())),
                airgap: airgap::State::Off,
                settings_file: si.dir.join("settings.json"),
            }
        }

        fn left_behind(si: &StandIn) -> Vec<std::ffi::OsString> {
            std::fs::read_dir(si.dir.join("tmp")).unwrap().map(|e| e.unwrap().file_name()).collect()
        }

        #[test]
        fn feed_dl_answering_never_asks_github() {
            let si = StandIn::new("feed-dl-ok");
            si.answer(FEED, "200", r#"{"version":"0.47.1"}"#);
            si.answer(GH_FEED, "200", r#"{"version":"0.47.9"}"#);
            let got = github(&si).get_mapped(FEED, k5_map).expect("dl answered");
            assert_eq!(got, (br#"{"version":"0.47.1"}"#.to_vec(), Source::Primary));
            assert_eq!((si.asked("dl.k5.dev"), si.asked("github.com")), (1, 0), "{:?}", si.calls());
            assert!(left_behind(&si).is_empty());
        }

        #[test]
        fn feed_dl_with_no_answer_reads_github_s_feed() {
            for status in ["404", "500", "503", "down", "unresolved"] {
                let si = StandIn::new(&format!("feed-dl-{status}"));
                if status != "unresolved" {
                    si.answer(FEED, status, "");
                }
                si.answer(GH_FEED, "200", r#"{"version":"0.47.2"}"#);
                let (body, source) = github(&si).get_mapped(FEED, k5_map).expect("github answered");
                assert_eq!(source, Source::GithubFallback, "{status}");
                assert_eq!(feed_tag(&body).as_deref(), Some("v0.47.2"), "{status}");
                assert_eq!(checked_tag(feed_tag(&body).as_deref(), source), Ok(()), "{status}");
                assert_eq!(si.calls(), vec![FEED.to_string(), GH_FEED.to_string()], "{status}");
                assert!(left_behind(&si).is_empty(), "{status}");
            }
        }

        #[test]
        fn feed_an_answer_from_dl_never_asks_github() {
            for status in ["403", "401"] {
                let si = StandIn::new(&format!("feed-dl-answered-{status}"));
                si.answer(FEED, status, "");
                si.answer(GH_FEED, "200", r#"{"version":"0.47.2"}"#);
                assert!(github(&si).get_mapped(FEED, k5_map).is_err(), "{status}");
                assert_eq!(si.calls(), vec![FEED.to_string()], "{status}");
            }
            // Both fail: one error, each asked once.
            let si = StandIn::new("feed-both");
            si.answer(FEED, "502", "");
            si.answer(GH_FEED, "404", "");
            assert!(github(&si).get_mapped(FEED, k5_map).is_err());
            assert_eq!(si.calls(), vec![FEED.to_string(), GH_FEED.to_string()]);
            assert!(left_behind(&si).is_empty());
        }

        /// A latest.json from the fallback naming a K2 release is refused
        /// before its tag is shown.
        #[test]
        fn feed_a_fallback_naming_a_k2_release_is_refused() {
            let si = StandIn::new("feed-old");
            si.answer(FEED, "404", "");
            si.answer(GH_FEED, "200", r#"{"version":"0.46.20"}"#);
            let (body, source) = github(&si).get_mapped(FEED, k5_map).expect("github answered");
            assert_eq!(source, Source::GithubFallback);
            let tag = feed_tag(&body);
            assert_eq!(tag.as_deref(), Some("v0.46.20"));
            let why = checked_tag(tag.as_deref(), source).expect_err("a K2 release from the fallback");
            assert!(why.contains("0.46.20") && why.contains("0.47.0"), "{why}");
            // From dl.k5.dev, the same answer is the caller's as before.
            assert_eq!(checked_tag(tag.as_deref(), Source::Primary), Ok(()));
            // app() and list() check it before the tag is shown.
            let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/update.rs")).expect("read");
            let code = &src[..src.find("#[cfg(test)]\nmod tests {").expect("tests")];
            assert_eq!(code.matches("checked_tag(").count(), 3, "app, list and the fn");
            let app_check = code.find("if let Err(why) = checked_tag(tag.as_deref(), source) {").expect("app");
            let app_show = code.find("Some(tag) => print(&app_lines(ours, &tag), Exit::Ok),").expect("app's lines");
            assert!(app_check < app_show);
            let list_check = code.find("if let Err(why) = checked_tag(feed_tag(&releases).as_deref(), source) {").expect("list");
            let list_head = code.find("if let Err(e) = out::stdout_line(LIST_HEAD) {").expect("list's head");
            assert!(list_check < list_head);
        }

        /// This build's map: brand k5's feed falls back, every other
        /// brand's never (its fetch is `get`, as before).
        #[test]
        fn feed_only_brand_k5_falls_back() {
            let mapped = feed_fallback::fallback_for(LATEST_URL);
            if feed_fallback::ENABLED {
                assert_eq!(
                    mapped,
                    Some(format!("https://github.com/{}/releases/download/k5-feed/latest.json", k2_client::brand::RELEASE_REPO))
                );
            } else {
                assert_eq!(mapped, None, "{LATEST_URL}");
                assert_eq!(feed_fallback::fallback_for(LIST_URL), None, "{LIST_URL}");
            }
        }
    }
}

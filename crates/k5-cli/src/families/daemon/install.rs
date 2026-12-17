//! `k5 daemon install`, as the shell CLI's `cmd_daemon_install` answers
//! it (`cli/src/daemon-install.sh`): fetch the standalone daemon of a
//! signed release, check it with minisign against the update keys and
//! its sha256, put it in a bin folder and write a supervisor unit (or,
//! on Linux, update the binary an installed unit runs and restart it).
//!
//! The steps are the shell's, in its order, with its words:
//!
//! 1. `_k2_refuse_if_airgap` (exit 1), then the words: `--version`,
//!    `--bin-dir` and `--manifest-url` take a value (one as the last word
//!    is `_need_value`'s "Error: <flag> takes a value", exit 2),
//!    `--no-service`, `--dry-run`; any other word is exit 2.
//! 2. The manifest's URL (`--manifest-url`, else the release of
//!    `--version`, else the newest), a version older than
//!    [`FIRST_U2_VERSION`] refused, the platform from `uname -s` and
//!    `uname -m`.
//! 3. The manifest: a `file://` one read with `cat`, else fetched
//!    ([`fetch`]) into a `mktemp` file and read with `cat`.
//!    Its fields are read as the shell's `sed` reads them ([`field`],
//!    [`top_version`]).
//! 4. Linux, unless `--no-service`: an installed unit
//!    (`_daemon_linux_unit`) means its `ExecStart=` binary is the one to
//!    replace ([`exec_path`]).
//! 5. `--dry-run` prints what it would do. Else: `minisign` on `PATH`, a
//!    `mktemp -d` folder, the binary and its `sig2` signature fetched
//!    ([`fetch`], `cp` for `file://`, or the manifest's own text),
//!    a signature that is not minisig text base64-decoded with `base64`,
//!    then [`verify`]: prehashed only, `minisign -V` with each update key,
//!    and the signed trusted comment naming exactly this asset and
//!    version. Then the sha256 (`sha256sum`, else `shasum -a 256`).
//! 6. On Linux, from [`FIRST_K5_VERSION`] on, the k5 command's program
//!    (`k5-cli-<platform>` and its `.sig2`, beside a `file://` manifest or
//!    in the release) fetched and checked with [`verify`] like the daemon,
//!    before anything is installed; a missing or bad one stops the install
//!    (`_daemon_k5_refused`, [`k5_refused_lines`]). An older release says
//!    so and installs none.
//! 7. `mkdir -p`, `cp` to `<bin>.new`, `chmod +x`, `mv -f` over the
//!    binary; the k5 program the same way beside it (`<bin dir>/k5-cli`,
//!    mode 0755); then the unit's restart, or the systemd user unit or the
//!    launchd plist written, and the closing lines.
//!
//! Every program is found on `PATH` by name, as the shell finds it, with
//! the shell's arguments, so the parity rig's stand-ins answer for each.
//! The binary runs the same tools the shell runs for each step that
//! fetches, verifies or moves a file, so a failure prints the tool's own
//! words. The temporary folder is removed on every way out, as the
//! shell's EXIT trap does.
//!
//! No token, passport or daemon answer is involved: install talks to no
//! daemon.
//!
//! In every brand but k2 (K5, a partner) it never takes another product's
//! place (0.47.0, the Steward's rule "the K5 installer refuses to run as a
//! K2 install"): a daemon already at the path it would replace must carry
//! this build's brand mark (`k2_brand::mark`; every K5 daemon does, K2's
//! carry `k2` or none), and so must the daemon it downloaded (K5 shares
//! K2's update keys, so the signature alone can't tell them apart). Else
//! it stops before anything is written ([`not_own`], [`taken_lines`]).
//! Brand k2's install is as it was.

use super::life::{launchd, user_home};
use super::{capture, linux_unit, on_path, systemctl};
use crate::daemon::Settings;
use crate::exit::Exit;
use crate::families::update;
use crate::families::update::fallback;
use k2_client::update_fallback::{self as feed_fallback, Source};
use crate::offline::Env;
use crate::out;
use k2_client::brand::{
    CLI_NAME as CLI, DAEMON_FEED_URL, LOGIN_NAME as LOGIN, PRODUCT_NAME as PRODUCT, RELEASE_DOWNLOAD_BASE,
};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The update keys (`_DAEMON_UPDATE_PUBKEYS`): primaries first, the
/// offline backup last. The daemon's own list,
/// `k2_release_keys::UPDATER_KEYS`, compiled from this build's brand file
/// (`[update]`): K2's keys in a k2 or k5 build, the brand's own in any
/// other. A test pins the k2 brand's keys to the shell's line.
pub const UPDATE_KEYS: &[k2_release_keys::TrustedKey] = k2_release_keys::UPDATER_KEYS;

/// The first release signed with the update keys
/// (`_DAEMON_FIRST_U2_VERSION`).
pub const FIRST_U2_VERSION: &str = "0.46.6";

/// The first release that publishes and signs the k5 program
/// (`k5-cli-linux-<arch>` + `.sig2`): from it on a Linux install needs
/// both (`_DAEMON_FIRST_K5_VERSION`, `scripts/install-daemon.sh`'s
/// `K2_FIRST_K5_VERSION`; a test keeps them equal).
pub const FIRST_K5_VERSION: &str = "0.46.17";

/// Writes a line on stdout; a broken stdout ends the command as the
/// shell's `echo` does.
macro_rules! say {
    ($($t:tt)*) => {
        if let Err(e) = out::stdout_line(&format!($($t)*)) {
            return Some(out::after_stdout_error(&e));
        }
    };
}

/// Writes lines on stderr, then returns `exit`.
macro_rules! fail {
    ($exit:expr; $($line:expr),+ $(,)?) => {{
        $(out::stderr_line(&$line);)+
        return Some($exit);
    }};
}

/// Whether this build checks the brand mark of what it replaces and what
/// it downloads: every brand but k2.
pub const CHECKS_MARK: bool = !matches_k2(k2_client::brand::BRAND_ID);

const fn matches_k2(id: &str) -> bool {
    let id = id.as_bytes();
    id.len() == 2 && id[0] == b'k' && id[1] == b'2'
}

/// `Some(what it found)` when `bytes` (a daemon's, read, never run) don't
/// carry `brand`'s mark: the other brand's id, or `"none"`. `None` when
/// they do.
pub fn not_own(brand: &str, bytes: &[u8]) -> Option<String> {
    match k2_client::brand::session::find_mark_in(bytes) {
        Some(id) if id == brand => None,
        Some(id) => Some(id),
        None => Some("none".to_string()),
    }
}

/// What sits at the path an install would replace, read (never run).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtTarget {
    /// Nothing there (not found): a first install.
    Absent,
    /// A daemon carrying `brand`'s mark.
    Own,
    /// Another product's daemon: the mark it carries, or `"none"`.
    Foreign(String),
    /// Something there that can't be read (permissions, a directory, a
    /// link loop): refused, never taken as absent (the Steward, 12-03).
    Unreadable(String),
}

/// Reads what's at `path` and says whose it is for `brand`. Only "not
/// found" counts as absent; any other read error is [`AtTarget::Unreadable`].
pub fn at_target(brand: &str, path: &Path) -> AtTarget {
    match std::fs::read(path) {
        Ok(bytes) => match not_own(brand, &bytes) {
            None => AtTarget::Own,
            Some(found) => AtTarget::Foreign(found),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AtTarget::Absent,
        Err(e) => AtTarget::Unreadable(e.to_string()),
    }
}

/// The refusal when what's at `path` can't be read (`err`): it may be
/// another product's daemon, so this build doesn't replace it.
pub fn unreadable_lines(path: &str, err: &str) -> [String; 3] {
    [
        format!("Couldn't read {path} to check whose daemon it is: {err}"),
        format!(
            "{PRODUCT} doesn't replace a daemon it can't check. Nothing was downloaded or changed."
        ),
        format!("Fix its permissions or move it aside, then run {CLI} daemon install again."),
    ]
}

/// The refusal when the daemon at `path` (brand mark `found`) is another
/// product's: this build doesn't install itself in its place.
pub fn taken_lines(path: &str, found: &str) -> [String; 3] {
    [
        format!("{path} is another product's daemon (brand mark: {found}), not {PRODUCT}'s."),
        format!("{PRODUCT} doesn't install itself in another product's place. Nothing was downloaded or changed."),
        "A desktop moves over through the other app's upgrade. A K2 server run by a systemd system unit moves with the release's own program, as root: k5-cli-linux-<arch> daemon install --from-k2 <release folder> (k5-cli-linux-<arch> daemon install --from-k2 --help). One run by a systemd user unit (install-daemon.sh's) stays on K2 for now.".to_string(),
    ]
}

/// The refusal when the downloaded daemon (from `url`, brand mark
/// `found`) isn't this build's.
pub fn foreign_download_lines(url: &str, found: &str) -> [String; 2] {
    [
        format!("The daemon at {url} is another product's (brand mark: {found}), not {PRODUCT}'s."),
        "Refusing to install. Nothing was changed.".to_string(),
    ]
}

/// `install`'s flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opts {
    pub version: String,
    pub bin_dir: String,
    pub manifest_url: String,
    pub no_service: bool,
    pub dry_run: bool,
}

/// The words after `install`, read as the shell's loop reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Words {
    Opts(Opts),
    /// A word the loop doesn't take: exit 2.
    Unknown(String),
    /// A value flag as the last word (`_need_value`): "Error: <flag>
    /// takes a value", exit 2.
    Dangling(String),
}

/// `cmd_daemon_install`'s `while` loop (`-h` and `--help` never get
/// here: the front hands those lines to the shell).
pub fn parse(rest: &[String]) -> Words {
    let mut o = Opts::default();
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i].as_str();
        match w {
            "--version" | "--bin-dir" | "--manifest-url" => {
                let Some(v) = rest.get(i + 1) else {
                    return Words::Dangling(w.to_string());
                };
                let v = v.clone();
                match w {
                    "--version" => o.version = v,
                    "--bin-dir" => o.bin_dir = v,
                    _ => o.manifest_url = v,
                }
                i += 2;
            }
            "--no-service" => {
                o.no_service = true;
                i += 1;
            }
            "--dry-run" => {
                o.dry_run = true;
                i += 1;
            }
            _ => return Words::Unknown(w.to_string()),
        }
    }
    Words::Opts(o)
}

/// `_daemon_version_lt <a> <b>`: `a` is an older `x.y.z` than `b`; a
/// version that is not `x.y.z` or `x.y.z-<pre>` (a `v` before it allowed)
/// is older. Each core part is compared as awk compares `x + 0`: as a
/// number. A pre-release orders as semver does: `x.y.z-rc.4` is newer than
/// every `x.y.(z-1)` and older than `x.y.z`; its dot-separated parts compare
/// numerically when both are digits (rc.2 < rc.10), as text otherwise, a
/// number before a word, and a shorter list first when one starts the other.
pub fn version_lt(a: &str, b: &str) -> bool {
    use std::cmp::Ordering;
    struct V<'a> {
        core: [f64; 3],
        pre: Option<Vec<&'a str>>,
    }
    fn digits(x: &str) -> bool {
        !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit())
    }
    fn parse(s: &str) -> Option<V<'_>> {
        let s = s.strip_prefix('v').unwrap_or(s);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let p: Vec<&str> = core.split('.').collect();
        if p.len() != 3 || !p.iter().all(|x| digits(x)) {
            return None;
        }
        let pre = match pre {
            None => None,
            Some(p) => {
                let ids: Vec<&str> = p.split('.').collect();
                if ids.iter().any(|x| {
                    x.is_empty() || !x.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                }) {
                    return None;
                }
                Some(ids)
            }
        };
        Some(V {
            core: [p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?],
            pre,
        })
    }
    fn ident(x: &str, y: &str) -> Ordering {
        match (digits(x), digits(y)) {
            (true, true) => {
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => x.cmp(y),
        }
    }
    let (Some(x), Some(y)) = (parse(a), parse(b)) else {
        return true;
    };
    for (p, q) in x.core.iter().zip(y.core.iter()) {
        if p < q {
            return true;
        }
        if p > q {
            return false;
        }
    }
    match (&x.pre, &y.pre) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(p), Some(q)) => {
            for (i, j) in p.iter().zip(q.iter()) {
                match ident(i, j) {
                    Ordering::Less => return true,
                    Ordering::Greater => return false,
                    Ordering::Equal => {}
                }
            }
            p.len() < q.len()
        }
    }
}

/// `[[:space:]]` in the C locale, less the newline `tr` already turned
/// into a space.
fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// `_daemon_manifest_string`: one string of a daemon-latest.json, read by the
/// same walk as the bash function's. `member` `None`: the string `name` at
/// the top level. `Some`: the string `member` of the object `name` that sits
/// right inside a top-level object (`artifacts.<platform>`). Anything deeper,
/// in an array or inside a text is skipped: the successor note has its own
/// `version` and `platforms`. Any key order, on one line or many.
fn manifest_string(s: &[u8], name: &str, member: Option<&str>) -> String {
    let mut keys: Vec<&[u8]> = Vec::new();
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'"' => {
                let mut j = i + 1;
                while j < s.len() && s[j] != b'"' {
                    j += if s[j] == b'\\' { 2 } else { 1 };
                }
                let Some(text) = s.get(i + 1..j).filter(|_| j < s.len()) else {
                    return String::new();
                };
                let here = match member {
                    None => keys[..] == [name.as_bytes()],
                    Some(m) => keys.len() == 3 && keys[1..] == [name.as_bytes(), m.as_bytes()],
                };
                let is_key = s[j + 1..].iter().find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')) == Some(&b':');
                if is_key {
                    if let Some(k) = keys.last_mut() {
                        *k = text;
                    }
                } else if here {
                    return String::from_utf8_lossy(text).into_owned();
                }
                i = j;
            }
            b'{' | b'[' => keys.push(b""),
            b'}' | b']' => {
                keys.pop();
            }
            _ => {}
        }
        i += 1;
    }
    String::new()
}

/// `_daemon_manifest_version`: the manifest's own version.
pub fn top_version(manifest: &[u8]) -> String {
    manifest_string(manifest, "version", None)
}

/// `_daemon_manifest_field <json> <platform> <field>`. Empty when either is
/// missing.
pub fn field(manifest: &[u8], platform: &str, name: &str) -> String {
    manifest_string(manifest, platform, Some(name))
}

/// `_daemon_unit_exec_path`'s reading of `systemctl cat`'s output: the
/// last non-empty `ExecStart=` value, its first word (up to a space),
/// without systemd's `-@:+!` prefixes, every `%h` made `home`.
pub fn exec_path(cat: &str, home: &str) -> Option<String> {
    let line = cat
        .split('\n')
        .filter_map(|l| {
            let l = l.trim_start_matches(|c: char| c.is_ascii() && space(c as u8));
            let v = l.strip_prefix("ExecStart=")?;
            Some(v.trim_start_matches(|c: char| c.is_ascii() && space(c as u8)))
        })
        .rfind(|v| !v.is_empty())?;
    let word = line.split(' ').next().unwrap_or("");
    let word = word.trim_start_matches(['-', '@', ':', '+', '!']);
    let word = word.replace("%h", home);
    (!word.is_empty()).then_some(word)
}

/// `dirname <path>`.
pub fn dirname(p: &str) -> String {
    let b = p.as_bytes();
    let mut end = b.len();
    while end > 1 && b[end - 1] == b'/' {
        end -= 1;
    }
    while end > 0 && b[end - 1] != b'/' {
        end -= 1;
    }
    if end == 0 {
        return ".".into();
    }
    while end > 1 && b[end - 1] == b'/' {
        end -= 1;
    }
    p[..end].to_string()
}

/// `$(prog args…)` with stderr shown: its stdout less trailing newlines
/// (and the NULs the shell drops), and its exit code (`128 + n` for a
/// signal, 127 when it can't start).
fn output(prog: &str, args: &[&str]) -> (Vec<u8>, i32) {
    output_os(prog, &args.iter().map(OsStr::new).collect::<Vec<_>>())
}

/// [`output`] with arguments that need not be UTF-8.
fn output_os(prog: &str, args: &[&OsStr]) -> (Vec<u8>, i32) {
    match Command::new(prog)
        .args(args)
        .stderr(Stdio::inherit())
        .output()
    {
        Ok(o) => {
            let mut b: Vec<u8> = o.stdout.into_iter().filter(|c| *c != 0).collect();
            while b.last() == Some(&b'\n') {
                b.pop();
            }
            (b, code_of(o.status))
        }
        Err(_) => (Vec::new(), 127),
    }
}

/// `prog args…` with this process's stdin, stdout and stderr: its exit
/// code.
fn status(prog: &str, args: &[&str]) -> i32 {
    match Command::new(prog).args(args).status() {
        Ok(s) => code_of(s),
        Err(_) => 127,
    }
}

/// [`status`], as `user` (`runuser -u <user> -- prog args…`) when given.
/// As the user it runs in a session of its own (no controlling terminal),
/// stdin from /dev/null, with `--` before the first operand.
fn status_as(user: Option<&str>, prog: &str, args: &[&str]) -> i32 {
    let Some(u) = user else {
        return status(prog, args);
    };
    let mut all = vec!["-u", u, "--", prog];
    all.extend(dashdash_before_operands(args));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new("runuser");
        c.args(&all).stdin(Stdio::null());
        // SAFETY: setsid is async-signal-safe and touches no memory of this
        // process.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        match c.status() {
            Ok(s) => code_of(s),
            Err(_) => 127,
        }
    }
    #[cfg(not(unix))]
    {
        status("runuser", &all)
    }
}

/// `args` with `--` before the first operand (the first word that isn't an
/// option: `-p`, `-f`, `+x`), so no path is ever read as an option.
pub fn dashdash_before_operands<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let at = args.iter().position(|a| !a.starts_with('-') && !a.starts_with('+')).unwrap_or(args.len());
    let mut v = args[..at].to_vec();
    v.push("--");
    v.extend_from_slice(&args[at..]);
    v
}

/// Who writes a system unit's binary when root runs install: the unit's
/// `User=` (not root) when `bin_dir` is inside that user's home (the
/// Steward, 0.47.3: root never writes into a user's home). `None`: as
/// before (not root, a user unit, no user, or a place outside the home).
fn home_writer(scope: &str, unit: &str, bin_dir: &str) -> Option<String> {
    if scope != "system" || !cfg!(unix) || capture("id", &["-u"]).0 != "0" {
        return None;
    }
    let (user, ok) = capture("systemctl", &["show", "-p", "User", "--value", unit]);
    if !ok || user.is_empty() || user == "root" || user == "0" {
        return None;
    }
    let (pw, ok) = capture("getent", &["passwd", user.as_str()]);
    let home = pw.split(':').nth(5).unwrap_or("").trim_end_matches('/').to_string();
    if !ok || home.is_empty() || !home.starts_with('/') {
        return None;
    }
    let dir = bin_dir.trim_end_matches('/');
    (dir == home || dir.starts_with(&format!("{home}/"))).then_some(user)
}

/// Sets `p`'s mode, when it exists (Unix only; elsewhere nothing to do).
fn readable_mode(p: &str, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if Path::new(p).exists() {
            return std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
        }
    }
    let _ = (p, mode);
    Ok(())
}

/// `prog args… 2>/dev/null`, stdout shown: whether it exited 0.
fn quiet_ok(prog: &str, args: &[&str]) -> bool {
    Command::new(prog)
        .args(args)
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn code_of(s: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return 128 + sig;
        }
    }
    s.code().unwrap_or(1)
}

/// `_daemon_fetch <url> <file>`: download `url` into `file`. A URL on
/// one of GitHub's hosts (the release's manifest, binary and signature)
/// follows only GitHub's own redirects, https only, at most
/// [`update::MAX_REDIRS`] ([`github_get`]). Any other URL is one the
/// person or their manifest named (a mirror, `--manifest-url`): `curl
/// -fsSL`. Whether it got it.
fn fetch(url: &str, file: &str) -> bool {
    if update::github_url_ok(url.as_bytes()) {
        github_get(url, file)
    } else {
        status("curl", &["-fsSL", url, "-o", file]) == 0
    }
}

/// [`fetch`], and where the file came from. Brand k5: a feed pointer or
/// release file on its own download host (dl.k5.dev) that gives no answer
/// (a connection, TLS or timeout error, HTTP 404 or 5xx) is fetched from
/// the K5 repo's GitHub releases instead (`k2_client::update_fallback`,
/// [`update::fallback`]); any other failure is printed as before and
/// GitHub is never asked. Every check after the fetch (the manifest's
/// version from the fallback, the signature, the sha256) is the caller's.
/// Every other brand, and a URL the person named: [`fetch`], byte for
/// byte. `None`: it failed, its lines printed.
fn fetch_sourced(url: &str, file: &str) -> Option<Source> {
    fetch_mapped(Path::new("curl"), url, file, feed_fallback::fallback_for)
}

/// [`fetch_sourced`] with the program and the fallback's map given
/// (tests: a stand-in curl, K5's feeds in any brand).
pub(crate) fn fetch_mapped(
    curl: &Path,
    url: &str,
    file: &str,
    map: impl Fn(&str) -> Option<String>,
) -> Option<Source> {
    if map(url).is_none() {
        return fetch(url, file).then_some(Source::Primary);
    }
    let hop_args = |file: &str| -> Vec<String> {
        let mut a: Vec<String> = update::CURL_GUARD.iter().map(|s| s.to_string()).collect();
        a.extend(["-fsS", "-o", file].map(str::to_string));
        a.extend(update::CURL_WRITE_OUT.iter().map(|s| s.to_string()));
        a
    };
    let attempt = |u: &str, primary: bool| -> Result<(), fallback::Attempt> {
        let got = if primary && !update::github_url_ok(u.as_bytes()) {
            // `curl -fsSL <url> -o <file>`, as `_daemon_fetch` runs it.
            let o = [OsStr::new("-o"), OsStr::new(file)];
            fallback::hop_get(curl, &[OsStr::new("-fsSL")], u, &o, None)
        } else {
            let args = hop_args(file);
            let before: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            let rule: fallback::RedirectRule<'_> = if primary { &update::refusal } else { &fallback::fallback_refusal };
            fallback::hop_get(curl, &before, u, &[], Some(rule))
        };
        got.map_err(|f| {
            let fail = match &f {
                fallback::HopFail::Refused { why, .. } => feed_fallback::FetchFail::Answered(why.clone()),
                fallback::HopFail::Curl { code, stderr } => {
                    let said = fallback::curl_text(stderr);
                    let why = if said.is_empty() {
                        format!("{u} (curl exit {code})")
                    } else {
                        format!("{u} (curl exit {code}: {said})")
                    };
                    fallback::curl_fail(*code, stderr, why)
                }
            };
            fallback::Attempt { fail, shown: f.shown() }
        })
    };
    match fallback::fetch(url, map, |u| attempt(u, true), |u| attempt(u, false)) {
        Ok(source) => Some(source),
        Err(fallback::Failed::Primary(shown)) => {
            // What the fetch printed before: curl's own stderr, and
            // `Error:` for a refused redirect.
            let _ = out::write_flushed(&mut std::io::stderr().lock(), &shown);
            None
        }
        Err(fallback::Failed::Both(msg)) => {
            out::stderr_line(&format!("Error: {msg}"));
            None
        }
    }
}

/// `_k2_github_get <url> <file>`: `_k2_github_curl "$1" -fsS -o "$2"`.
/// One curl per hop, `--no-location --proto =https`, where a redirect
/// points read from its stdout (`-w %{redirect_url}`); curl's own error
/// on stderr. A redirect off GitHub's hosts, to anything but https, or
/// past the cap is refused before it is contacted: `Error:` and the
/// reason ([`update::refusal`]). No token is sent.
fn github_get(url: &str, file: &str) -> bool {
    let mut url = OsString::from(url);
    let mut hops = 0;
    loop {
        let mut args: Vec<&OsStr> = update::CURL_GUARD.iter().map(|a| OsStr::new(*a)).collect();
        args.extend(["-fsS", "-o", file].map(OsStr::new));
        args.extend(update::CURL_WRITE_OUT.iter().map(|a| OsStr::new(*a)));
        args.push(url.as_os_str());
        let (next, code) = output_os("curl", &args);
        if code != 0 {
            return false;
        }
        if next.is_empty() {
            return true;
        }
        hops += 1;
        if let Some(why) = update::refusal(hops, &next) {
            out::stderr_line(&format!("Error: {why}"));
            return false;
        }
        url = os_of(next);
    }
}

/// The bytes `$(…)` kept, as a path or argument.
fn os_of(bytes: Vec<u8>) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(bytes)
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// `${TMPDIR:-/tmp}`.
fn tmp_root() -> String {
    std::env::var_os("TMPDIR")
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string_lossy().into_owned())
        .unwrap_or_else(crate::offline::default_tmpdir)
}

/// The exit for a failed command under the shell's `set -e`: its code.
fn set_e(code: i32) -> Exit {
    Exit::from_curl(code)
}

/// The `mktemp -d` folder, removed when this goes (the shell's
/// `trap "rm -rf '$tmp'" EXIT`).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `_daemon_fetch_any <url> <file>`: a `file://` URL is copied (`[ -f ]`
/// then `cp`: a mirror or an air-gapped box, the manifest's own folder),
/// anything else is fetched ([`fetch_sourced`]: brand k5's dl.k5.dev with
/// its GitHub fallback, every other brand [`fetch`]). Whether it got it.
fn fetch_any(url: &str, file: &str) -> bool {
    match url.strip_prefix("file://") {
        Some(src) => Path::new(src).is_file() && status("cp", &[src, file]) == 0,
        None => fetch_sourced(url, file).is_some(),
    }
}

/// Where the k5 program of release `mver` is: beside a `file://`
/// manifest, else the release's own file (brand k2: the release repo's
/// GitHub releases, the shell's URL; brand k5: dl.k5.dev, which
/// [`fetch_any`] falls back from to GitHub).
pub fn k5_program_url(manifest_url: &str, mver: &str, asset: &str) -> String {
    match manifest_url.strip_prefix("file://") {
        Some(m) => format!("file://{}/{asset}", dirname(m)),
        None => k2_client::brand::release_file_url(mver, asset),
    }
}

/// `_daemon_k5_refused <reason> <asset>`: the one way out when the k5
/// program doesn't verify (nothing has been installed yet).
pub fn k5_refused_lines(reason: &str, asset: &str) -> [String; 2] {
    [
        format!("K5 PROGRAM NOT VERIFIED: {reason}"),
        format!("Refusing to install. Nothing was installed or changed (the daemon and {asset} are as they were)."),
    ]
}

/// `_daemon_retired_key_msg`.
fn retired_lines() -> [String; 2] {
    [
        format!("Versions before {FIRST_U2_VERSION} are signed with the retired update key, which this {CLI} doesn't trust."),
        format!("Install {FIRST_U2_VERSION} or newer."),
    ]
}

/// `_daemon_platform_key`: `<os>-<arch>`, or its error line.
fn platform() -> Result<String, String> {
    let (s, _) = capture("uname", &["-s"]);
    let os = match s.as_str() {
        "Darwin" => "macos",
        "Linux" => "linux",
        _ => {
            return Err(format!(
                "Unsupported OS for standalone daemon: {s} (expected Darwin or Linux)"
            ))
        }
    };
    let (m, _) = capture("uname", &["-m"]);
    let arch = match m.as_str() {
        "arm64" | "aarch64" => "aarch64",
        "x86_64" | "amd64" => "x86_64",
        _ => {
            return Err(format!(
                "Unsupported CPU arch for standalone daemon: {m} (expected arm64/aarch64 or x86_64)"
            ))
        }
    };
    Ok(format!("{os}-{arch}"))
}

/// `_k2_refuse_if_airgap`: its line, then exit 1, when air-gap is on;
/// `Some(None)` when it is off. `None`: the shell's (no `HOME`).
pub(super) fn airgap_refusal() -> Option<Option<Exit>> {
    let (state, file) = crate::airgap::state(&Env::current())?;
    Some(crate::airgap::refusal(state, &file).map(|mut line| {
        line.push(b'\n');
        let _ = out::write_flushed(&mut std::io::stderr().lock(), &line);
        Exit::Error
    }))
}

/// The lines of `grep '^<prefix>'` over the trusted comment split at
/// its tabs, as `$(…)` keeps them.
fn tagged(tc: &str, prefix: &str) -> String {
    format!("{tc}\n")
        .replace('\t', "\n")
        .split('\n')
        .filter(|l| l.starts_with(prefix))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `_daemon_verify_update_sig <bin> <minisig> <asset> <version>`: `Ok`
/// when one update key signed it and its trusted comment names exactly
/// this asset and version; else the line that says why.
pub fn verify(bin: &str, sig: &str, asset: &str, ver: &str) -> Result<(), String> {
    // `sed -n 2p`: the second line.
    let text = std::fs::read(sig).unwrap_or_default();
    let second = text.split(|b| *b == b'\n').nth(1).unwrap_or_default();
    if !(second.starts_with(b"RU") && matches!(second.get(2), Some(b'Q' | b'R' | b'S' | b'T'))) {
        return Err("The signature is not a prehashed minisign signature. Refusing.".into());
    }
    for k in UPDATE_KEYS {
        let o = match Command::new("minisign")
            .args(["-V", "-P", k.public_key_b64, "-m", bin, "-x", sig, "-Q"])
            .stderr(Stdio::null())
            .output()
        {
            Ok(o) if o.status.success() => o,
            _ => continue,
        };
        let mut tc: Vec<u8> = o.stdout.into_iter().filter(|c| *c != 0).collect();
        while tc.last() == Some(&b'\n') {
            tc.pop();
        }
        let tc = String::from_utf8_lossy(&tc);
        let files = tagged(&tc, "file:");
        let vers = tagged(&tc, "version:");
        if files != format!("file:{asset}") {
            let f = files.strip_prefix("file:").unwrap_or(&files);
            return Err(format!(
                "The signature is for '{f}', not {asset}. Refusing."
            ));
        }
        if vers != format!("version:{ver}") {
            let v = vers.strip_prefix("version:").unwrap_or(&vers);
            return Err(format!(
                "The signature is for version '{v}', not {ver}. Refusing."
            ));
        }
        return Ok(());
    }
    Err(format!("Not signed by a {PRODUCT} update key."))
}

/// `_daemon_sha256 <file>`: the hex, or `None` (the tool's own words, or
/// the line when there is no tool, already on stderr).
pub(super) fn sha256(file: &str) -> Option<String> {
    let (o, code) = if on_path("sha256sum") {
        output("sha256sum", &[file])
    } else if on_path("shasum") {
        output("shasum", &["-a", "256", file])
    } else {
        out::stderr_line("Neither sha256sum nor shasum found \u{2014} cannot verify checksum.");
        return None;
    };
    // `| awk '{print $1}'`, under pipefail.
    let text = String::from_utf8_lossy(&o);
    let mut hex = text
        .split('\n')
        .map(|l| l.split([' ', '\t']).find(|w| !w.is_empty()).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    while hex.ends_with('\n') {
        hex.pop();
    }
    (code == 0).then_some(hex)
}

/// The unit's lines for "stopped for good" (exit 77,
/// `daemon_lifecycle::EXIT_STOPPED_FOR_GOOD`), in every brand: brand k2's
/// says why it stops (the computer is K5's now, the same three lines as the
/// shell CLI's unit); every other brand's daemon exits 77 too (K5 beside
/// K2's undecided home on a computer that isn't a server, and a database a
/// newer build moved past in any brand), so its unit carries the line with
/// its own comment (0.47.3; before, only brand k2's did, and systemd
/// restarted K5's daemon into the same exit every 2 s).
#[cfg(k2_bridge_serve)]
const HANDOVER_STOP: &str = HANDOVER_LINES;
#[cfg(not(k2_bridge_serve))]
const HANDOVER_STOP: &str = STOPPED_LINES;

/// The "stopped for good" lines of every brand but k2.
#[cfg(any(not(k2_bridge_serve), test))]
const STOPPED_LINES: &str = "# 77: stopped for good (a choice is waiting in the app, or a newer build\n# moved the database past this one): never restarted. A clean exit (0)\n# still restarts: updates use it.\nRestartPreventExitStatus=77\n";

/// The handover stop's three lines, in every build (the shell's unit, which
/// is brand k2's, carries them; a test reads them in any brand).
#[cfg(any(k2_bridge_serve, test))]
const HANDOVER_LINES: &str = "# 77: this computer runs K5 now (k2_client::takeover_marker): stopped for
# good, never restarted. A clean exit (0) still restarts: updates use it.
RestartPreventExitStatus=77
";

/// The daemon manifest `install` reads when no `--manifest-url` is given:
/// the release asked for (`version`), or the newest (`""`). This build's
/// brand's own feed and download host (brand k2: the release repo's
/// `k2-feed`, as the shell; brand k5: dl.k5.dev, never K2's feed).
pub fn manifest_url_for(version: &str) -> String {
    if version.is_empty() {
        DAEMON_FEED_URL.to_string()
    } else {
        format!("{RELEASE_DOWNLOAD_BASE}/v{version}/daemon-latest.json")
    }
}

/// The two lines `daemon install` refuses with when a system unit named
/// like the user unit at `svc_path` is under `root` (`/` for real):
/// what was found and where, then how it goes away
/// (`k2_client::system_units`; a package's unit: remove the package).
/// `None`: no system unit of that name.
pub fn system_unit_clash(root: &Path, svc_path: &str) -> Option<[String; 2]> {
    let unit = Path::new(svc_path).file_name()?.to_str()?;
    let found = k2_client::system_units::system_unit_named(root, unit)?;
    Some([
        format!("{CLI} daemon install: {}, so it won't write the user unit {svc_path} beside it (one daemon per name).", found.describe(unit)),
        format!("  To install here, {}.", found.removal(unit)),
    ])
}

/// The systemd user unit the shell writes, for `bin`.
pub fn unit_text(bin: &str) -> String {
    format!(
        r#"[Unit]
Description={PRODUCT} standalone daemon
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart={bin}
Restart=always
RestartSec=2
{HANDOVER_STOP}# Agents run in this unit's cgroup. The default OOMPolicy=stop turns one
# OOM-killed agent into a stop + restart of the whole daemon; continue lets
# only that process die. (The stage H drop-in carries the same line.)
OOMPolicy=continue
# KillMode=process (k2-ptyd, prd-k2-ptyd-v1 P87): a stop, restart or crash
# signals only the daemon. k2-ptyd, the agents it hosts, frpc and Apps live
# on in the unit's cgroup and the next daemon adopts them; an explicit stop
# ends the agents itself (the daemon reads the systemd stop job). With
# control-group a restart would kill every agent. Runtime stage H's drop-in
# (<unit>.d/k2-handoff.conf) carries the same line, plus NotifyAccess=main
# and ExecReload=SIGUSR2 for the no-downtime systemctl reload.
KillMode=process
# A hand-off successor (systemctl reload) is not systemd's child: systemd
# can't wait for it and would SIGKILL it at stop/restart, skipping its
# graceful shutdown (k2-ptyd: a stop must end agents, a restart keeps
# them). systemd waits for its own ExecStop: SIGTERM the main process
# and wait until it is gone. The daemon hands off only with this line.
ExecStop=/bin/sh -c 'kill -TERM "$$MAINPID" 2>/dev/null; while kill -0 "$$MAINPID" 2>/dev/null; do sleep 0.2; done' k2-wait-mainpid
# The unit's own runtime dir (/run/k2; XDG_RUNTIME_DIR/k2 for a user unit)
# holds frpc.toml and agents' secret files: systemd-logind deletes
# /run/user/<uid> and the user's /dev/shm files when their last login
# session ends. Preserve keeps it across restarts (frpc and agents outlive
# the daemon process). (The stage H drop-in carries the same lines.)
RuntimeDirectory=k2
RuntimeDirectoryMode=0700
RuntimeDirectoryPreserve=yes

[Install]
WantedBy=default.target
"#
    )
}

/// The launchd plist the shell writes, for `bin`, with `label` and the
/// logs in `logs`: where the app's job file sends them
/// ([`k2_client::wake::launchd_log_dir_in`], `~/.k2` in brand k2). launchd
/// makes a missing log folder, so one named in a home makes that home.
pub fn plist_text(label: &str, bin: &str, logs: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{bin}</string>
    </array>
    <key>KeepAlive</key>
    <true/>
    <key>RunAtLoad</key>
    <true/>
    <key>StandardOutPath</key>
    <string>{logs}/daemon.stdout.log</string>
    <key>StandardErrorPath</key>
    <string>{logs}/daemon.stderr.log</string>
</dict>
</plist>
"#
    )
}

/// `cmd_daemon_install …` after the router's gates; `words` are the
/// words after `install`. `None`: the shell's (no `HOME`).
pub fn run(s: &Settings, words: &[String]) -> Option<Exit> {
    if let Some(stop) = airgap_refusal()? {
        return Some(stop);
    }
    let o = match parse(words) {
        Words::Opts(o) => o,
        Words::Unknown(w) => {
            fail!(Exit::Usage; format!("{CLI} daemon install: unknown argument: {w}"))
        }
        Words::Dangling(flag) => fail!(Exit::Usage; format!("Error: {flag} takes a value")),
    };
    let home = user_home();
    let version = o
        .version
        .strip_prefix('v')
        .unwrap_or(&o.version)
        .to_string();
    let bin_dir_given = !o.bin_dir.is_empty();
    let mut bin_dir = if bin_dir_given {
        o.bin_dir.clone()
    } else {
        format!("{home}/.local/bin")
    };

    // The manifest's URL: the flag, the release asked for, the newest.
    let manifest_url = if !o.manifest_url.is_empty() {
        o.manifest_url.clone()
    } else if !version.is_empty() {
        if version_lt(&version, FIRST_U2_VERSION) {
            let [a, b] = retired_lines();
            fail!(Exit::Error; a, b);
        }
        manifest_url_for(&version)
    } else {
        manifest_url_for("")
    };

    let platform = match platform() {
        Ok(p) => p,
        Err(line) => fail!(Exit::Error; line),
    };

    let mut manifest_source = Source::Primary;
    let manifest = if let Some(mpath) = manifest_url.strip_prefix("file://") {
        if !Path::new(mpath).is_file() {
            fail!(Exit::Error; format!("Manifest not found: {mpath}"));
        }
        let (m, code) = output("cat", &[mpath]);
        if code != 0 {
            return Some(set_e(code));
        }
        m
    } else {
        if !on_path("curl") {
            fail!(Exit::Error; "curl is required to fetch the daemon manifest.");
        }
        let template = format!("{}/k2-daemon-manifest.XXXXXX", tmp_root());
        let (mfile, code) = output("mktemp", &[template.as_str()]);
        if code != 0 {
            fail!(Exit::Error; "Failed to create temp file.");
        }
        let mfile = os_of(mfile);
        let mfile = mfile.to_string_lossy();
        let Some(source) = fetch_sourced(&manifest_url, &mfile) else {
            let _ = std::fs::remove_file(&*mfile);
            fail!(Exit::Error; format!("Failed to fetch daemon manifest: {manifest_url}"));
        };
        manifest_source = source;
        // `manifest=$(cat "$mfile")`: a cat that fails ends it, as `set -e`
        // does, before the `rm -f`.
        let (m, code) = output("cat", &[&*mfile]);
        if code != 0 {
            return Some(set_e(code));
        }
        let _ = std::fs::remove_file(&*mfile);
        m
    };

    let mver = top_version(&manifest);
    // Brand k5: a manifest from the GitHub fallback names a K5 version, or
    // nothing in it is used (the repo holds K2's releases too).
    if let Err(why) = fallback::check_version(manifest_source, &mver) {
        fail!(Exit::Error;
            format!("Error: {why}"),
            format!("Failed to fetch daemon manifest: {manifest_url}"),
        );
    }
    let url = field(&manifest, &platform, "url");
    // Only the update keys' signature (`sig2`) counts.
    let sig = field(&manifest, &platform, "sig2");
    let sha = field(&manifest, &platform, "sha256");
    if url.is_empty() || sha.is_empty() || mver.is_empty() {
        let or = |v: &str, none: &str| {
            if v.is_empty() {
                none.to_string()
            } else {
                v.to_string()
            }
        };
        fail!(Exit::Error;
            format!("Manifest has no complete artifact for platform '{platform}'."),
            format!("  url={} sha256={}", or(url.as_str(), "<missing>"), or(sha.as_str(), "<missing>")),
            format!("  (manifest version: {})", or(mver.as_str(), "<unknown>")),
        );
    }
    if sig.is_empty() || version_lt(&mver, FIRST_U2_VERSION) {
        let [a, b] = retired_lines();
        fail!(Exit::Error; a, b);
    }
    if !version.is_empty() && mver != version.strip_prefix('v').unwrap_or(&version) {
        fail!(Exit::Error; format!("The manifest is for {mver}, not the requested {version}. Refusing."));
    }
    // 0.46.20: another product's version (0.47.0 is K5, reached through
    // Upgrade to K5) is never installed; the shell says the same line.
    if k2_client::update_gate::is_other_product(&mver) {
        fail!(Exit::Error; k2_client::update_gate::other_product_line(&mver));
    }
    let asset = format!("k2-daemon-{platform}");
    let mut bin_path = format!("{bin_dir}/k2-daemon");

    let mac = capture("uname", &["-s"]).0 == "Darwin";
    let svc_path = if mac {
        format!("{home}/Library/LaunchAgents/{}.plist", launchd().0)
    } else {
        format!("{home}/.config/systemd/user/k2-daemon.service")
    };

    // Linux with a unit installed: update the binary it runs, in place.
    let mut existing: Option<(String, String)> = None;
    if !mac && !o.no_service {
        if let Some((scope, unit)) = linux_unit(&s.home).filter(|(_, u)| !u.is_empty()) {
            let ctl = if scope == "user" { "--user " } else { "" };
            let (cat, _) = systemctl(&scope, &["cat", unit.as_str()]);
            let Some(exe) = exec_path(&cat, &home) else {
                fail!(Exit::Error;
                    format!("{CLI} daemon install: found the {scope} unit {unit} but could not read its ExecStart= binary."),
                    format!("  Check it with: systemctl {ctl}cat {unit}"),
                );
            };
            if bin_dir_given && dirname(&exe) != bin_dir {
                say!("Note: --bin-dir {bin_dir} is ignored \u{2014} the installed {scope} unit {unit} runs {exe}, which is updated in place.");
            }
            bin_dir = dirname(&exe);
            bin_path = exe;
            existing = Some((scope, unit));
        }
    }
    // 0.47.3 (the Kessel Steward): no unit running, so a user unit would be
    // written at the end; never one beside a system unit of the same name
    // (present, masked or unreadable: one daemon per name). Refused here,
    // before the daemon is downloaded or anything installed. A named difference from
    // the shell, which writes it.
    if !mac && !o.no_service && existing.is_none() {
        if let Some([what, how]) = system_unit_clash(std::path::Path::new("/"), &svc_path) {
            fail!(Exit::Error; what, how);
        }
    }

    // The k5 command's program (Linux, FIRST_K5_VERSION and newer), as
    // the shell and scripts/install-daemon.sh: beside the daemon, where
    // k2-client's cli_install looks for it, off until the owner's "New k5
    // command (Beta)" switch. Verified like the daemon BEFORE anything is
    // installed; a missing or bad one stops the install.
    let k5_asset = format!("k5-cli-{platform}");
    let linux = platform.split('-').next() == Some("linux");
    let k5_old = linux && version_lt(&mver, FIRST_K5_VERSION);
    let k5_on = linux && !k5_old;
    let k5_url = k5_program_url(&manifest_url, &mver, &k5_asset);
    let k5_path = format!("{bin_dir}/k5-cli");

    // Never in another product's place (every brand but k2): the daemon
    // already there must be this build's.
    if CHECKS_MARK {
        match at_target(k2_client::brand::BRAND_ID, Path::new(&bin_path)) {
            AtTarget::Absent | AtTarget::Own => {}
            AtTarget::Foreign(found) => {
                let [a, b, c] = taken_lines(&bin_path, &found);
                fail!(Exit::Error; a, b, c);
            }
            AtTarget::Unreadable(err) => {
                let [a, b, c] = unreadable_lines(&bin_path, &err);
                fail!(Exit::Error; a, b, c);
            }
        }
    }

    if o.dry_run {
        say!("{CLI} daemon install \u{2014} DRY RUN (nothing downloaded or written)");
        say!("  platform key:   {platform}");
        say!("  manifest url:   {manifest_url}");
        say!("  manifest ver:   {mver}");
        say!(
            "  requested ver:  {}",
            if version.is_empty() {
                "<latest>"
            } else {
                &version
            }
        );
        say!("  binary url:     {url}");
        say!("  sha256:         {sha}");
        say!(
            "  sig2 (minisign): {}...",
            sig.split(' ').next().unwrap_or("")
        );
        say!("  install path:   {bin_path}");
        say!("  minisign verify: minisign -V -P <{PRODUCT} update key> (file:{asset} version:{mver})");
        if k5_on {
            say!("  k5 program:     {k5_url} (+ .sig2: {PRODUCT} update key, file:{k5_asset} version:{mver}) -> {k5_path} (off until the owner turns it on)");
        } else if k5_old {
            say!("  k5 program:     (none signed before {FIRST_K5_VERSION}; the {CLI} command runs the script)");
        }
        if o.no_service {
            say!("  service:        (skipped \u{2014} --no-service)");
        } else if let Some((scope, unit)) = &existing {
            let ctl = if scope == "user" { "--user " } else { "" };
            say!("  service unit:   installed {scope} unit {unit} (kept; binary updated in place)");
            say!("  restart cmd:    systemctl {ctl}restart {unit}");
        } else if mac {
            say!("  service unit:   launchd \u{2192} {svc_path}");
            say!("  enable cmds:    launchctl bootstrap gui/$(id -u) {svc_path}");
        } else {
            say!("  service unit:   systemd \u{2192} {svc_path}");
            say!("  enable cmds:    systemctl --user daemon-reload && systemctl --user enable --now k2-daemon");
        }
        return Some(Exit::Ok);
    }

    // The real install. minisign is required: never an unverified binary.
    if !on_path("minisign") {
        fail!(Exit::Error;
            "minisign is required to verify the daemon binary, but it was not found.",
            "Install it and re-run:",
            "  macOS:  brew install minisign",
            "  Debian: sudo apt-get install minisign",
            "  Other:  https://jedisct1.github.io/minisign/",
            "Refusing to install an unverified binary.",
        );
    }
    let (tmp, code) = output(
        "mktemp",
        &["-d", &format!("{}/k2-daemon-install.XXXXXX", tmp_root())],
    );
    if code != 0 {
        fail!(Exit::Error; "Failed to create temp dir.");
    }
    let tmp = String::from_utf8_lossy(&tmp).into_owned();
    let _scratch = Scratch(PathBuf::from(&tmp));
    let dl_bin = format!("{tmp}/k2-daemon");
    let dl_sig = format!("{tmp}/k2-daemon.minisig");

    say!("Downloading daemon binary ({platform}, manifest ver {mver})...");
    let got = match url.strip_prefix("file://") {
        Some(src) => status("cp", &[src, &dl_bin]),
        None => i32::from(fetch_sourced(&url, &dl_bin).is_none()),
    };
    if got != 0 {
        fail!(Exit::Error; format!("Failed to download binary: {url}"));
    }

    // `sig2`: a URL, a file, or the signature's own text.
    if sig.starts_with("http://") || sig.starts_with("https://") {
        if fetch_sourced(&sig, &dl_sig).is_none() {
            fail!(Exit::Error; format!("Failed to download signature: {sig}"));
        }
    } else if let Some(src) = sig.strip_prefix("file://") {
        let code = status("cp", &[src, &dl_sig]);
        if code != 0 {
            return Some(set_e(code));
        }
    } else if let Err(e) = std::fs::write(&dl_sig, format!("{sig}\n")) {
        out::stderr_line(&format!("{dl_sig}: {e}"));
        return Some(Exit::Error);
    }
    let head = std::fs::read(&dl_sig).unwrap_or_default();
    if !head.starts_with(b"untrusted comment") {
        let dec = format!("{dl_sig}.dec");
        let mut decoded = false;
        for args in [["-d", dl_sig.as_str()], ["-D", dl_sig.as_str()]] {
            let Ok(f) = std::fs::File::create(&dec) else {
                continue;
            };
            if Command::new("base64")
                .args(args)
                .stdout(f)
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
            {
                decoded = true;
                break;
            }
        }
        if !decoded {
            decoded = quiet_ok("base64", &["-D", "-i", &dl_sig, "-o", &dec]);
        }
        if decoded {
            let code = status("mv", &[&dec, &dl_sig]);
            if code != 0 {
                return Some(set_e(code));
            }
        } else {
            let _ = std::fs::remove_file(&dec);
            fail!(Exit::Error; "Signature is not a minisig and base64-decode failed.");
        }
    }

    say!("Verifying minisign signature ({PRODUCT} update keys)...");
    if let Err(why) = verify(&dl_bin, &dl_sig, &asset, &mver) {
        fail!(Exit::Error;
            why,
            format!("MINISIGN VERIFICATION FAILED for {url}"),
            "Refusing to install. The binary may be corrupt or tampered with.",
        );
    }

    say!("Verifying sha256...");
    let Some(got_sha) = sha256(&dl_bin) else {
        return Some(Exit::Error);
    };
    if got_sha != sha {
        fail!(Exit::Error;
            format!("SHA256 MISMATCH for {url}"),
            format!("  expected: {sha}"),
            format!("  got:      {got_sha}"),
            "Refusing to install.",
        );
    }

    // What was downloaded is this build's daemon (every brand but k2).
    if CHECKS_MARK {
        let bytes = std::fs::read(&dl_bin).unwrap_or_default();
        if let Some(found) = not_own(k2_client::brand::BRAND_ID, &bytes) {
            let [a, b] = foreign_download_lines(&url, &found);
            fail!(Exit::Error; a, b);
        }
    }

    // The k5 program: fetched and verified before anything is installed.
    let dl_k5 = format!("{tmp}/{k5_asset}");
    let dl_k5_sig = format!("{dl_k5}.sig2");
    if k5_on {
        say!("Downloading the k5 program ({k5_asset}) and its signature...");
        if !fetch_any(&k5_url, &dl_k5) {
            let [a, b] = k5_refused_lines(&format!("{k5_asset} could not be fetched from {k5_url}."), &k5_asset);
            fail!(Exit::Error; a, b);
        }
        if !fetch_any(&format!("{k5_url}.sig2"), &dl_k5_sig) {
            let [a, b] = k5_refused_lines(
                &format!("{k5_asset}.sig2 could not be fetched from {k5_url}.sig2 (this release's k5 program must carry its signature)."),
                &k5_asset,
            );
            fail!(Exit::Error; a, b);
        }
        say!("Verifying the k5 program's minisign signature ({PRODUCT} update keys)...");
        if let Err(why) = verify(&dl_k5, &dl_k5_sig, &k5_asset, &mver) {
            let [a, b] = k5_refused_lines(
                &format!("MINISIGN VERIFICATION FAILED for {k5_asset} ({k5_url}): not signed by a {PRODUCT} update key for {k5_asset} v{mver}."),
                &k5_asset,
            );
            fail!(Exit::Error; why, a, b);
        }
    } else if k5_old {
        say!("The k5 program: v{mver} is older than {FIRST_K5_VERSION}, the first release that signs it; not installed (the {CLI} command runs the script).");
    }

    // Root updating a system unit's daemon in its user's home (the Steward,
    // 0.47.3): every write there is the daemon user's (runuser), never
    // root's. The verified files are made readable to it (never writable).
    let writer = existing.as_ref().and_then(|(scope, unit)| home_writer(scope, unit, &bin_dir));
    if writer.is_some() {
        for (p, mode) in [(tmp.as_str(), 0o755), (dl_bin.as_str(), 0o644), (dl_k5.as_str(), 0o644)] {
            if let Err(e) = readable_mode(p, mode) {
                fail!(Exit::Error; format!("{p}: {e}"));
            }
        }
        say!("Writing as the unit's user {} (its home holds {bin_dir}).", writer.as_deref().unwrap_or_default());
    }
    say!("Verified. Installing to {bin_path} ...");
    let new = format!("{bin_path}.new");
    for (prog, args) in [
        ("mkdir", vec!["-p", bin_dir.as_str()]),
        ("cp", vec![dl_bin.as_str(), new.as_str()]),
        ("chmod", vec!["+x", new.as_str()]),
        ("mv", vec!["-f", new.as_str(), bin_path.as_str()]),
    ] {
        let code = status_as(writer.as_deref(), prog, &args);
        if code != 0 {
            return Some(set_e(code));
        }
    }

    // The k5 command's program beside the daemon (verified above), before
    // a restart: the daemon's CLI heal then finds this release's program.
    if k5_on {
        say!("Installing the k5 program for v{mver}...");
        let new = format!("{k5_path}.new");
        for (prog, args) in [
            ("cp", vec![dl_k5.as_str(), new.as_str()]),
            ("chmod", vec!["0755", new.as_str()]),
            ("mv", vec!["-f", new.as_str(), k5_path.as_str()]),
        ] {
            let code = status_as(writer.as_deref(), prog, &args);
            if code != 0 {
                return Some(set_e(code));
            }
        }
        say!("Installed {k5_path}, minisign-verified (the {CLI} command runs it only when the owner turns on the new k5 command).");
    }

    if let Some((scope, unit)) = &existing {
        say!("Restarting the {scope} unit {unit} ...");
        let restarted = if scope == "user" {
            status("systemctl", &["--user", "restart", unit.as_str()]) == 0
        } else {
            quiet_ok("systemctl", &["restart", unit.as_str()])
                || (capture("id", &["-u"]).0 != "0"
                    && on_path("sudo")
                    && quiet_ok("sudo", &["-n", "systemctl", "restart", unit.as_str()]))
        };
        if restarted {
            say!("Restarted {unit} (now running {bin_path}).");
        } else {
            let how = if scope == "system" {
                format!("Restart it as root: sudo systemctl restart {unit}")
            } else {
                format!("Restart it with: systemctl --user restart {unit}")
            };
            fail!(Exit::Error;
                format!("Installed {bin_path}, but could not restart the {scope} unit {unit}."),
                how,
            );
        }
    } else if !o.no_service {
        let code = status("mkdir", &["-p", &dirname(&svc_path)]);
        if code != 0 {
            return Some(set_e(code));
        }
        let text = if mac {
            let logs = k2_client::wake::launchd_log_dir_in(std::path::Path::new(&home));
            // Outside the homes in every brand but k2: made here, 0700, not
            // by launchd. (Brand k2's is its home, as the shell leaves it.)
            if !k2_client::wake::launchd_logs_in_home() {
                if let Err(e) = k2_client::wake::make_private_dir(&logs) {
                    out::stderr_line(&e);
                    return Some(Exit::Error);
                }
            }
            plist_text(launchd().0, &bin_path, &logs.to_string_lossy())
        } else {
            unit_text(&bin_path)
        };
        if let Err(e) = std::fs::write(&svc_path, text) {
            // The shell's redirect fails with its own script line: a
            // named difference (install-unit-write-error-text).
            out::stderr_line(&format!("{svc_path}: {e}"));
            return Some(Exit::Error);
        }
        if mac {
            say!("Wrote launchd plist: {svc_path}");
            say!("Bootstrap + start it with:");
            say!("  launchctl bootstrap gui/$(id -u) {svc_path}");
        } else {
            say!("Wrote systemd user unit: {svc_path}");
            say!("Enable + start it with:");
            say!("  systemctl --user daemon-reload && systemctl --user enable --now k2-daemon");
        }
    }

    say!("");
    say!("Standalone {PRODUCT} daemon installed: {bin_path}");
    say!("NOTE: pairing this headless box to a {LOGIN} account from the");
    say!("      CLI is a follow-up \u{2014} token bootstrap is still an open PRD");
    say!("      question, so this installer does NOT pair the daemon. Once");
    say!("      the daemon is running, pair it via the documented {LOGIN}");
    say!("      flow.");
    Some(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A daemon's bytes carrying `id`'s brand mark (built at run time).
    fn marked(id: &str) -> Vec<u8> {
        let mut m = k2_client::brand::session::mark_bytes_for(id);
        m.resize(32, 0);
        let mut bytes = b"\x7fELF some code ".to_vec();
        bytes.extend_from_slice(&m);
        bytes.extend_from_slice(b" more code");
        bytes
    }

    /// E4 (the Steward, 12-01): K5's install never takes K2's place. A
    /// daemon marked with this brand is its own; one marked `k2`, one with
    /// no mark (K2 before the marks), or a partner's is refused, naming
    /// what it found. Brand k2 checks nothing (its install is as it was);
    /// every other brand checks.
    #[test]
    fn the_unit_users_writes_put_dashdash_before_the_paths() {
        assert_eq!(dashdash_before_operands(&["-p", "/h/k2/.local/bin"]), ["-p", "--", "/h/k2/.local/bin"]);
        assert_eq!(dashdash_before_operands(&["/tmp/x/k2-daemon", "/b/k2-daemon.new"]), ["--", "/tmp/x/k2-daemon", "/b/k2-daemon.new"]);
        assert_eq!(dashdash_before_operands(&["+x", "/b/n"]), ["+x", "--", "/b/n"]);
        assert_eq!(dashdash_before_operands(&["0755", "/b/n"]), ["--", "0755", "/b/n"]);
        assert_eq!(dashdash_before_operands(&["-f", "/b/n", "/b/k2-daemon"]), ["-f", "--", "/b/n", "/b/k2-daemon"]);
    }

    #[test]
    fn another_products_daemon_is_never_replaced() {
        assert_eq!(not_own("k5", &marked("k5")), None);
        assert_eq!(not_own("k5", &marked("k2")).as_deref(), Some("k2"));
        assert_eq!(not_own("k5", b"\x7fELF an old daemon with no mark").as_deref(), Some("none"));
        assert_eq!(not_own("k5", &marked("xy")).as_deref(), Some("xy"));
        assert_eq!(not_own("k2", &marked("k2")), None);
        let two = [marked("k5"), marked("k2")].concat();
        assert_eq!(not_own("k5", &two).as_deref(), Some("none"), "two marks are none");
        assert_eq!(CHECKS_MARK, k2_client::brand::BRAND_ID != "k2", "every brand but k2");
        let [a, b, c] = taken_lines("/home/u/.local/bin/k2-daemon", "k2");
        assert!(a.starts_with("/home/u/.local/bin/k2-daemon is another product's daemon (brand mark: k2), not "), "{a}");
        assert!(b.contains("Nothing was downloaded or changed."), "{b}");
        assert!(c.contains("move"), "{c}");
        assert!(c.contains("k5-cli-linux-<arch> daemon install --from-k2 <release folder>"), "the refusal names the server's move: {c}");
        assert!(c.contains("systemd system unit") && c.contains("systemd user unit (install-daemon.sh's) stays on K2 for now"), "the refusal says which servers move: {c}");
        let [d, e] = foreign_download_lines("https://dl.example.invalid/k2-daemon", "k2");
        assert!(d.contains("(brand mark: k2)"), "{d}");
        assert_eq!(e, "Refusing to install. Nothing was changed.");
    }

    /// The Steward's NIT (12-03): only "not found" is absent. Something at
    /// the target that can't be read (here a directory and a link loop,
    /// both unreadable whoever runs the test, root included) is refused,
    /// never taken as no daemon; a missing path is absent; a readable one
    /// is judged by its mark. The refusal names the path and the error,
    /// and run() refuses on it.
    #[test]
    fn an_unreadable_daemon_at_the_target_is_refused_not_absent() {
        let d = std::env::temp_dir().join(format!("k5-install-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        let missing = d.join("k2-daemon-missing");
        assert_eq!(at_target("k5", &missing), AtTarget::Absent);
        let own = d.join("k2-daemon-own");
        std::fs::write(&own, marked("k5")).expect("write own");
        assert_eq!(at_target("k5", &own), AtTarget::Own);
        let theirs = d.join("k2-daemon-theirs");
        std::fs::write(&theirs, marked("k2")).expect("write theirs");
        let want = AtTarget::Foreign("k2".to_string());
        assert_eq!(at_target("k5", &theirs), want);
        let a_dir = d.join("k2-daemon-a-dir");
        std::fs::create_dir(&a_dir).expect("dir");
        let got = at_target("k5", &a_dir);
        let named = matches!(got, AtTarget::Unreadable(ref e) if !e.is_empty());
        assert!(named, "{got:?}");
        #[cfg(unix)]
        {
            let looped = d.join("k2-daemon-loop");
            std::os::unix::fs::symlink(&looped, &looped).expect("loop");
            let got = at_target("k5", &looped);
            assert!(matches!(got, AtTarget::Unreadable(_)), "{got:?}");
        }
        let denied = "Permission denied (os error 13)";
        let path = "/home/u/.local/bin/k2-daemon";
        let [a, b, c] = unreadable_lines(path, denied);
        assert_eq!(
            a,
            format!("Couldn't read {path} to check whose daemon it is: {denied}")
        );
        let tail = "doesn't replace a daemon it can't check. Nothing was downloaded or changed.";
        assert!(b.ends_with(tail), "{b}");
        assert!(c.contains("daemon install again"), "{c}");
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/daemon/install.rs");
        let src = std::fs::read_to_string(here).expect("read");
        assert!(
            src.contains("AtTarget::Unreadable(err) => {\n                let [a, b, c] = unreadable_lines(&bin_path, &err);\n                fail!(Exit::Error; a, b, c);"),
            "run() refuses an unreadable target"
        );
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    /// The checks sit before the dry run (the daemon already there) and
    /// after the sha256 (the download), before anything is written.
    #[test]
    fn the_mark_checks_come_before_any_write() {
        let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/daemon/install.rs")).expect("read");
        let at = |needle: &str| src.find(needle).unwrap_or_else(|| panic!("no {needle:?}"));
        let taken = at("let [a, b, c] = taken_lines(&bin_path, &found);");
        let dry = at("if o.dry_run {\n        say!");
        let foreign = at("let [a, b] = foreign_download_lines(&url, &found);");
        let sha = at("format!(\"SHA256 MISMATCH for {url}\"),");
        let write = at("say!(\"Verified. Installing to {bin_path} ...\");");
        assert!(taken < dry && sha < foreign && foreign < write, "taken {taken} dry {dry} sha {sha} foreign {foreign} write {write}");
    }

    fn shell() -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/daemon-install.sh");
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    /// The `pubkey = "..."` lines of a brand file's `[update]` table, in
    /// order.
    fn brand_update_keys(id: &str) -> Vec<String> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../brand/{id}/brand.toml"));
        let text =
            std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
        let table = text
            .split("\n[")
            .find(|t| t.starts_with("update]\n"))
            .unwrap_or_else(|| panic!("{} has no [update] table", p.display()));
        let keys: Vec<String> = table
            .split("pubkey = \"")
            .skip(1)
            .map(|rest| rest.split('"').next().expect("a closing quote").to_string())
            .collect();
        assert!(!keys.is_empty(), "{} lists no update key", p.display());
        keys
    }

    fn compiled_keys() -> Vec<String> {
        UPDATE_KEYS
            .iter()
            .map(|k| k.public_key_b64.to_string())
            .collect()
    }

    #[test]
    fn the_keys_are_this_build_s_brand_s() {
        let id = k2_client::brand::BRAND_ID;
        assert_eq!(compiled_keys(), brand_update_keys(id), "brand {id}");
        if id != "k2" && id != "k5" {
            // Another brand's k5 binary never carries K2's keys.
            for ours in brand_update_keys("k2") {
                assert!(
                    !compiled_keys().contains(&ours),
                    "brand {id} carries K2's key {ours}"
                );
            }
        }
    }

    #[test]
    fn the_keys_and_the_first_version_are_the_shell_s() {
        let sh = shell();
        // The shell is the k2 brand's: its line is brand/k2's keys, which a
        // k2 build compiles in (the_keys_are_this_build_s_brand_s).
        let keys = format!(
            "_DAEMON_UPDATE_PUBKEYS=\"{}\"\n",
            brand_update_keys("k2").join(" ")
        );
        assert!(
            sh.contains(&keys),
            "the update keys moved in daemon-install.sh"
        );
        let first = format!("_DAEMON_FIRST_U2_VERSION=\"{FIRST_U2_VERSION}\"\n");
        assert!(sh.contains(&first), "the first U2 version moved");
        // The first release that signs the k5 program: the shell's, and
        // scripts/install-daemon.sh's.
        let first_k5 = format!("_DAEMON_FIRST_K5_VERSION=\"{FIRST_K5_VERSION}\"\n");
        assert!(sh.contains(&first_k5), "the first k5 program version moved");
        let ip = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-daemon.sh");
        let installer =
            std::fs::read_to_string(&ip).unwrap_or_else(|e| panic!("read {}: {e}", ip.display()));
        let line = format!("K2_FIRST_K5_VERSION=\"{FIRST_K5_VERSION}\"");
        assert!(installer.lines().any(|l| l == line), "scripts/install-daemon.sh has no line {line}");
        // The shell builds its release URLs from prelude.sh's repo.
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/prelude.sh");
        let prelude =
            std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
        let repo = k2_client::brand::RELEASE_REPO;
        assert!(
            prelude.contains(&format!("\n_K2_RELEASE_REPO=\"{repo}\"\n")),
            "prelude.sh's release repo is not {repo}"
        );
        let sh = sh.replace("${_K2_RELEASE_REPO}", repo);
        // The shell's two manifest URLs, which are brand k2's: K2's fixed
        // k2-feed and a release's own file, on the release repo.
        let k2_feed = format!("https://github.com/{repo}/releases/download/k2-feed");
        let k2_latest = format!("{k2_feed}/daemon-latest.json");
        let k2_release =
            format!("https://github.com/{repo}/releases/download/v0.47.0/daemon-latest.json");
        assert!(sh.contains(&format!("_DAEMON_DEFAULT_LATEST_URL=\"{k2_latest}\"\n")));
        let shell_tmpl = k2_release.replace("v0.47.0", "v%s");
        assert!(sh.contains(&format!("_DAEMON_VERSION_URL_TMPL=\"{shell_tmpl}\"\n")));
        // What this build's install reads: brand k2's is the shell's; brand
        // k5's is its own feed on dl.k5.dev (brand/k5 [feeds]), never K2's
        // (K5 shares K2's update keys, so the feed keeps them apart); any
        // other brand's is never K2's.
        let (latest, release) = (manifest_url_for(""), manifest_url_for("0.47.0"));
        match k2_client::brand::BRAND_ID {
            "k2" => {
                assert_eq!(latest, k2_latest);
                assert_eq!(release, k2_release);
            }
            "k5" => {
                let k5 = "https://dl.k5.dev/k5/releases";
                assert_eq!(latest, format!("{k5}/latest/download/daemon-latest.json"));
                assert_eq!(release, format!("{k5}/download/v0.47.0/daemon-latest.json"));
            }
            id => {
                assert_ne!(latest, k2_latest, "brand {id} reads K2's feed");
                assert_ne!(release, k2_release, "brand {id} reads K2's release");
            }
        }
    }

    /// The k5 program's URL is the shell's: beside a `file://` manifest,
    /// else the release's file (brand k2: the shell's GitHub URL; brand
    /// k5: dl.k5.dev, which falls back to the K5 repo's GitHub release).
    #[test]
    fn the_k5_program_is_where_the_shell_looks_for_it() {
        let sh = shell();
        assert!(sh.contains(
            "        file://*) k5_url=\"file://$(dirname \"${resolved_manifest_url#file://}\")/$k5_asset\" ;;\n        *) k5_url=\"https://github.com/${_K2_RELEASE_REPO}/releases/download/v$mver/$k5_asset\" ;;\n"
        ));
        let a = "k5-cli-linux-x86_64";
        assert_eq!(k5_program_url("file:///m/r/daemon-latest.json", "0.46.18", a), format!("file:///m/r/{a}"));
        assert_eq!(k5_program_url("file://daemon-latest.json", "0.46.18", a), format!("file://./{a}"));
        let url = k5_program_url("https://mirror.example/daemon-latest.json", "0.46.18", a);
        match k2_client::brand::BRAND_ID {
            "k2" => assert_eq!(
                url,
                format!("https://github.com/{}/releases/download/v0.46.18/{a}", k2_client::brand::RELEASE_REPO)
            ),
            "k5" => {
                assert_eq!(url, format!("https://dl.k5.dev/k5/releases/download/v0.46.18/{a}"));
                assert_eq!(
                    feed_fallback::fallback_for(&url),
                    Some(format!("https://github.com/{}/releases/download/v0.46.18/{a}", k2_client::brand::RELEASE_REPO))
                );
            }
            _ => {}
        }
        // The refusal is `_daemon_k5_refused`'s.
        assert!(sh.contains("    echo \"K5 PROGRAM NOT VERIFIED: $1\" >&2\n    echo \"Refusing to install. Nothing was installed or changed (the daemon and $2 are as they were).\" >&2\n"));
        assert_eq!(
            k5_refused_lines("why.", a),
            [
                "K5 PROGRAM NOT VERIFIED: why.".to_string(),
                format!("Refusing to install. Nothing was installed or changed (the daemon and {a} are as they were)."),
            ]
        );
    }

    /// 0.46.20: another product's manifest (0.47.0 is K5) is refused with
    /// the shell's words, after the requested-version check, as the shell.
    #[test]
    fn another_product_s_manifest_is_refused_as_the_shell_refuses_it() {
        let sh = shell();
        assert!(sh.contains(
            "    if _k2_other_product \"$mver\"; then\n        _k2_other_product_line \"$mver\" >&2\n        return 1\n    fi\n    local asset=\"k2-daemon-$platform\"\n"
        ));
        let src = include_str!("install.rs");
        let gate = "    if k2_client::update_gate::is_other_product(&mver) {\n        fail!(Exit::Error; k2_client::update_gate::other_product_line(&mver));\n    }\n";
        let (at_gate, at_requested) = (src.find(gate).expect("the gate"), src.find("not the requested {version}. Refusing.").expect("the check"));
        assert!(at_requested < at_gate, "the gate comes after the requested-version check");
        assert!(!k2_client::update_gate::is_other_product("0.46.21"));
        if k2_client::brand::OTHER_PRODUCT_FROM.is_some() {
            assert!(k2_client::update_gate::is_other_product("0.47.0"));
        }
    }

    /// 0.47.3 (the Kessel Steward): `daemon install` refuses a user unit
    /// beside a system unit of the same name, saying what was found and
    /// how it goes away; none there, nothing to say.
    #[cfg(unix)]
    #[test]
    fn a_system_unit_of_the_same_name_refuses_the_user_unit() {
        let root = std::env::temp_dir().join(format!("k5-install-clash-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let svc = "/home/p/.config/systemd/user/k2-daemon.service";
        assert_eq!(system_unit_clash(&root, svc), None);
        let etc = root.join("etc/systemd/system/k2-daemon.service");
        std::fs::create_dir_all(etc.parent().unwrap()).unwrap();
        std::fs::write(&etc, b"[Service]\nExecStart=/usr/local/bin/k2-daemon\n").unwrap();
        let [what, how] = system_unit_clash(&root, svc).expect("a clash");
        assert_eq!(
            what,
            format!("{CLI} daemon install: a system service k2-daemon.service is installed at {}, so it won't write the user unit {svc} beside it (one daemon per name).", etc.display())
        );
        assert!(how.starts_with("  To install here, remove it first (sudo systemctl disable --now k2-daemon.service"), "{how}");
        // A package's masked unit: named as masked, and the package is
        // what goes.
        std::fs::remove_file(&etc).unwrap();
        let pkg = root.join("usr/lib/systemd/system/k2-daemon.service");
        std::fs::create_dir_all(pkg.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/dev/null", &pkg).unwrap();
        let [what, how] = system_unit_clash(&root, svc).expect("a clash");
        assert!(what.contains("a masked system service k2-daemon.service is at") && !what.contains("installed"), "{what}");
        assert!(how.contains("remove the package that owns it") && !how.contains("sudo rm"), "{how}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The check runs before the daemon is fetched or anything written, only when no
    /// running unit was taken over, on Linux, with a service to write.
    #[test]
    fn the_system_unit_check_comes_before_any_download() {
        let src = include_str!("install.rs");
        let at = src.find("if !mac && !o.no_service && existing.is_none() {").expect("the check");
        let check = &src[at..at + 220];
        assert!(check.contains("system_unit_clash(std::path::Path::new(\"/\"), &svc_path)"), "{check}");
        let after_existing = src.find("existing = Some((scope, unit));").expect("existing");
        let first_fetch = src[after_existing..].find("fetch").map(|i| i + after_existing).expect("a fetch after");
        assert!(after_existing < at && at < first_fetch, "the check sits between the unit lookup and the first fetch");
    }

    #[test]
    fn the_unit_and_the_plist_are_the_shell_s() {
        // The shell is brand k2's: its unit carries the handover stop (K2's
        // daemon stops for good, exit 77, once the computer is K5's). Only
        // brand k2 hands over (k2_bridge_serve), so every other brand's unit
        // is the shell's with its own "stopped for good" lines in place of
        // those three (0.47.3: every brand's daemon may exit 77), and brand
        // k5's says K5.
        let sh = shell();
        let moved = "the shell's handover lines moved";
        assert_eq!(sh.matches(HANDOVER_LINES).count(), 1, "{moved}");
        assert_eq!(cfg!(k2_bridge_serve), k2_client::brand::BRAND_ID == "k2");
        let sh_unit = if cfg!(k2_bridge_serve) {
            sh.clone()
        } else {
            sh.replacen(HANDOVER_LINES, STOPPED_LINES, 1)
        };
        let unit = unit_text("$bin_path").replace("$$MAINPID", "\\$\\$MAINPID");
        assert_eq!(
            unit.lines().filter(|l| *l == "RestartPreventExitStatus=77").count(),
            1,
            "every brand's unit stops for good on 77, once: {unit}"
        );
        assert!(unit.lines().any(|l| l == "Restart=always"), "a clean exit still restarts");
        if k2_client::brand::BRAND_ID == "k5" {
            let k5_head = "[Unit]\nDescription=K5 standalone daemon\n";
            assert!(unit.starts_with(k5_head), "{unit}");
        }
        let unit = unit.replace(&format!("Description={PRODUCT} "), "Description=K2 ");
        assert!(
            sh_unit.contains(&format!("<<EOF\n{unit}EOF\n")),
            "the unit text moved"
        );
        // The plist's logs sit where the app's job file puts them: ~/.k2 in
        // brand k2, outside both homes in every other.
        let logs = k2_client::wake::launchd_log_dir_in(std::path::Path::new("$HOME")).to_string_lossy().into_owned();
        assert_eq!(logs == "$HOME/.k2", k2_client::brand::BRAND_ID == "k2", "{logs}");
        let sh_plist = sh.replace("$HOME/.k2/daemon.", &format!("{logs}/daemon."));
        let plist = plist_text("${_daemon_label}", "$bin_path", &logs);
        assert!(
            sh_plist.contains(&format!("<<EOF\n{plist}EOF\n")),
            "the plist text moved"
        );
    }

    #[test]
    fn the_words_are_read_as_the_shell_reads_them() {
        fn w(l: &[&str]) -> Words {
            parse(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        }
        assert_eq!(w(&[]), Words::Opts(Opts::default()));
        assert_eq!(
            w(&[
                "--version",
                "v1.2.3",
                "--dry-run",
                "--bin-dir",
                "",
                "--no-service"
            ]),
            Words::Opts(Opts {
                version: "v1.2.3".into(),
                dry_run: true,
                no_service: true,
                ..Opts::default()
            })
        );
        assert_eq!(
            w(&["--manifest-url"]),
            Words::Dangling("--manifest-url".into())
        );
        assert_eq!(
            w(&["--bogus", "--version"]),
            Words::Unknown("--bogus".into())
        );
        assert_eq!(w(&["--dry-run", "x"]), Words::Unknown("x".into()));
    }

    #[test]
    fn versions_compare_as_awk_does() {
        assert!(version_lt("0.46.5", "0.46.6"));
        assert!(!version_lt("0.46.6", "0.46.6"));
        assert!(!version_lt("v0.47.0", "0.46.6"));
        assert!(!version_lt("1.0.0", "0.46.6"));
        assert!(version_lt("banana", "0.46.6"));
        assert!(version_lt("0.46", "0.46.6"));
        assert!(version_lt("0.46.6.1", "0.46.6"));
        assert!(!version_lt("00.46.010", "0.46.6"));
    }

    #[test]
    fn version_lt_orders_a_pre_release_like_semver() {
        // An rc sits after every earlier release and before its own.
        assert!(!version_lt("0.47.5-rc.4", "0.47.0"));
        assert!(!version_lt("0.47.5-rc.4", "0.47.4"));
        assert!(version_lt("0.47.0", "0.47.5-rc.4"));
        assert!(version_lt("0.47.4", "0.47.5-rc.4"));
        assert!(version_lt("0.47.5-rc.4", "0.47.5"));
        assert!(!version_lt("0.47.5", "0.47.5-rc.4"));
        assert!(version_lt("0.47.5-rc.4", "0.47.5-rc.10"));
        assert!(!version_lt("0.47.5-rc.10", "0.47.5-rc.4"));
        assert!(version_lt("0.47.5-rc.2", "0.47.5-rc.10"));
        assert!(!version_lt("0.47.5-rc.4", "0.47.5-rc.4"));
        assert!(version_lt("0.47.5-rc", "0.47.5-rc.1"));
        assert!(version_lt("0.47.5-rc.9", "0.47.5-rc.10"));
        // The callers' floors.
        assert!(!version_lt("0.47.5-rc.4", FIRST_U2_VERSION));
        assert!(!version_lt("0.47.5-rc.4", FIRST_K5_VERSION));
        assert!(version_lt("0.46.6-rc.1", FIRST_U2_VERSION));
        assert!(version_lt("0.46.17-rc.1", FIRST_K5_VERSION));
        // A v before it.
        assert!(!version_lt("v0.47.5-rc.4", "0.47.4"));
        assert!(version_lt("v0.47.5-rc.4", "v0.47.5"));
        assert!(version_lt("v0.47.5-rc.2", "0.47.5-rc.10"));
        // Not x.y.z or x.y.z-<pre>: older, as before.
        for bad in [
            "banana", "0.47.5-", "0.47.5-rc..4", "0.47.5-rc.4+b1", "0.47-rc.4", "0.47.5.1-rc.4", "0.47.5-rc_4", "-rc.4", "",
        ] {
            assert!(version_lt(bad, "0.46.6"), "{bad}");
        }
    }

    #[test]
    fn manifest_fields_are_read_at_their_place() {
        let m = br#"{
  "version": "0.46.9",
  "artifacts": {
    "linux-x86_64": { "url": "https://a/x", "sha256": "ab", "sig2": "https://a/x.sig2" },
    "macos-aarch64": {"url":"m", "sha256" :	"cd"}
  }
}"#;
        assert_eq!(top_version(m), "0.46.9");
        assert_eq!(field(m, "linux-x86_64", "url"), "https://a/x");
        assert_eq!(field(m, "linux-x86_64", "sig2"), "https://a/x.sig2");
        assert_eq!(field(m, "macos-aarch64", "sha256"), "cd");
        assert_eq!(field(m, "macos-aarch64", "sig2"), "");
        assert_eq!(field(m, "linux-aarch64", "url"), "");
        assert_eq!(field(br#"{"a":{"p":{}}}"#, "p", "url"), "");
        for (text, want) in [
            (r#"{"notes":"say \"version\": \"9.9.9\" }{","artifacts":{"version":"8.8.8"},"version" : "1.2.3"}"#, "1.2.3"),
            (r#"{"x":"version","y":["version","7.7.7"],"version":"1.2.3"}"#, "1.2.3"),
            (r#"{"successor":{"version":"2.0.0"}}"#, ""),
            (r#"{"version":5,"successor":{"version":"2.0.0"}}"#, ""),
            ("", ""),
            ("{", ""),
            ("}}\"", ""),
            ("\"version\"", ""),
            (r#"{"version":"1.0"#, ""),
            ("{\"version\":\"1\\", ""),
        ] {
            assert_eq!(top_version(text.as_bytes()), want, "{text}");
        }
    }

    /// The shape of K2's live feed: its successor note has a `version` and
    /// `platforms` of its own, before or after the manifest's, on one line or
    /// many. The bash readers get the same file in
    /// tests/packaging/daemon-feed-version.sh.
    #[test]
    fn a_successor_note_is_never_read_as_the_manifest() {
        let feed = include_str!("../../../../../tests/packaging/fixtures/daemon-latest-successor.json");
        let (head, note) = feed.split_once("  \"successor\": ").expect("the note is last");
        let note = note.trim_end().strip_suffix('}').expect("the file's end").trim_end();
        let first = format!("{{\n  \"successor\": {note},{}\n}}", head.trim_start_matches('{').trim_end().trim_end_matches(','));
        for text in [feed.to_string(), first] {
            let packed: String = text.lines().map(str::trim).collect();
            for text in [text.replace('\n', " "), text.replace('\n', "\r\n"), packed, text] {
                let m = text.as_bytes();
                assert_eq!(top_version(m), "0.46.21", "{text}");
                for (platform, sha) in [("linux-x86_64", "aa"), ("linux-aarch64", "bb")] {
                    assert_eq!(field(m, platform, "sha256"), sha.repeat(32), "{platform}");
                    assert_eq!(field(m, platform, "url"), format!("https://feed.example.invalid/v0.46.21/k2-daemon-{platform}"));
                    assert_eq!(field(m, platform, "sig2"), format!("https://feed.example.invalid/v0.46.21/k2-daemon-{platform}.sig2"));
                }
                assert_eq!(field(m, "darwin-aarch64", "url"), "", "the note's own platform");
            }
        }
    }

    #[test]
    fn the_unit_s_binary_is_read_as_the_shell_reads_it() {
        let cat = "# /x\n[Service]\nExecStart=/old/k2\n  ExecStart=\n ExecStart= -@%h/bin/k2-daemon --flag\n";
        assert_eq!(exec_path(cat, "/H"), Some("/H/bin/k2-daemon".into()));
        assert_eq!(exec_path("ExecStart=\n", "/H"), None);
        assert_eq!(exec_path("[Unit]\n", "/H"), None);
        assert_eq!(exec_path("ExecStart=!!\n", "/H"), None);
    }

    #[test]
    fn dirname_is_coreutils_dirname() {
        for (p, d) in [
            ("/a/b", "/a"),
            ("/a/b/", "/a"),
            ("/a", "/"),
            ("/", "/"),
            ("a", "."),
            ("", "."),
            ("a//b", "a"),
        ] {
            assert_eq!(dirname(p), d, "{p}");
        }
    }

    #[cfg(unix)]
    mod k5_fallback {
        use super::*;
        // ── brand k5's GitHub fallback (`fetch_mapped`) ─────────────────────
        //
        // K5's feeds are given (`fallback::tests::k5_map`), so these run in
        // every brand's build; a stand-in curl answers each URL and counts the
        // calls, and never reaches a network.

        use crate::families::update::fallback;
        use crate::families::update::fallback::tests::{k5_map, StandIn};

        const K5_FEED: &str = "https://dl.k5.dev/k5/releases/latest/download/daemon-latest.json";
        const GH_FEED: &str = "https://github.com/Alakazam-211/K2/releases/download/k5-feed/daemon-latest.json";
        const K5_BIN: &str = "https://dl.k5.dev/k5/releases/download/v0.47.1/k2-daemon-linux-x86_64";
        const GH_BIN: &str = "https://github.com/Alakazam-211/K2/releases/download/v0.47.1/k2-daemon-linux-x86_64";

        fn fetched(si: &StandIn, url: &str) -> (Option<Source>, String) {
            let out = si.dir.join("got");
            let _ = std::fs::remove_file(&out);
            let got = fetch_mapped(&si.curl, url, &out.to_string_lossy(), k5_map);
            (got, std::fs::read_to_string(&out).unwrap_or_default())
        }

        #[test]
        fn install_fetch_dl_answering_never_asks_github() {
            let si = StandIn::new("install-dl-ok");
            for (dl, gh) in [(K5_FEED, GH_FEED), (K5_BIN, GH_BIN)] {
                si.answer(dl, "200", "from dl");
                si.answer(gh, "200", "from github");
                assert_eq!(fetched(&si, dl), (Some(Source::Primary), "from dl".to_string()), "{dl}");
            }
            assert_eq!((si.asked("dl.k5.dev"), si.asked("github.com")), (2, 0), "{:?}", si.calls());
        }

        #[test]
        fn install_fetch_dl_with_no_answer_uses_github_s_bytes() {
            for status in ["404", "500", "502", "503", "down", "unresolved"] {
                let si = StandIn::new(&format!("install-dl-{status}"));
                for (dl, gh) in [(K5_FEED, GH_FEED), (K5_BIN, GH_BIN)] {
                    if status != "unresolved" {
                        si.answer(dl, status, "");
                    }
                    si.answer(gh, "200", "from github");
                    assert_eq!(
                        fetched(&si, dl),
                        (Some(Source::GithubFallback), "from github".to_string()),
                        "{status} {dl}"
                    );
                }
                assert_eq!(
                    si.calls(),
                    vec![K5_FEED.to_string(), GH_FEED.to_string(), K5_BIN.to_string(), GH_BIN.to_string()],
                    "{status}"
                );
            }
        }

        #[test]
        fn install_fetch_an_answer_from_dl_is_never_a_reason_to_ask_github() {
            for status in ["403", "401", "410"] {
                let si = StandIn::new(&format!("install-dl-answered-{status}"));
                si.answer(K5_FEED, status, "");
                si.answer(GH_FEED, "200", "from github");
                assert_eq!(fetched(&si, K5_FEED).0, None, "{status}");
                assert_eq!(si.calls(), vec![K5_FEED.to_string()], "{status}");
            }
            // Both fail: the fetch fails, having asked each once.
            let si = StandIn::new("install-both");
            si.answer(K5_FEED, "503", "");
            si.answer(GH_FEED, "404", "");
            assert_eq!(fetched(&si, K5_FEED).0, None);
            assert_eq!(si.calls(), vec![K5_FEED.to_string(), GH_FEED.to_string()]);
        }

        /// A signature from dl.k5.dev that is refused is refused: the check
        /// is after the fetch, which dl answered, so GitHub is never asked.
        #[test]
        fn install_a_bad_signature_from_dl_never_falls_back() {
            let si = StandIn::new("install-bad-sig");
            let sig_url = format!("{K5_BIN}.sig2");
            let gh_sig = format!("{GH_BIN}.sig2");
            si.answer(K5_BIN, "200", "#!/bin/sh\necho a daemon\n");
            // Not prehashed (`RW`): refused before any key is tried.
            si.answer(&sig_url, "200", "untrusted comment: x\nRWQnot-prehashed\ntrusted comment: file:k2-daemon-linux-x86_64\tversion:0.47.1\n");
            si.answer(GH_BIN, "200", "from github");
            si.answer(&gh_sig, "200", "from github");
            let bin = si.dir.join("bin");
            let sig = si.dir.join("sig");
            assert_eq!(fetch_mapped(&si.curl, K5_BIN, &bin.to_string_lossy(), k5_map), Some(Source::Primary));
            assert_eq!(fetch_mapped(&si.curl, &sig_url, &sig.to_string_lossy(), k5_map), Some(Source::Primary));
            let refused = verify(&bin.to_string_lossy(), &sig.to_string_lossy(), "k2-daemon-linux-x86_64", "0.47.1");
            assert_eq!(refused, Err("The signature is not a prehashed minisign signature. Refusing.".to_string()));
            assert_eq!(si.asked("github.com"), 0, "{:?}", si.calls());
            // run() checks the signature and the sha256 after the fetch, and
            // only a fetch can fall back.
            let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/daemon/install.rs")).expect("read");
            let at = |needle: &str| src.find(needle).unwrap_or_else(|| panic!("no {needle:?}"));
            let sig_fetch = at("if fetch_sourced(&sig, &dl_sig).is_none() {");
            let verified = at("if let Err(why) = verify(&dl_bin, &dl_sig, &asset, &mver) {");
            assert!(sig_fetch < verified);
            let code = &src[..at("#[cfg(test)]\nmod tests {")];
            assert_eq!(code.matches("fetch_sourced(&").count(), 3, "the manifest, the binary and the signature");
        }

        /// A manifest from the fallback naming a K2 version is refused before
        /// anything in it is used.
        #[test]
        fn install_a_fallback_manifest_naming_a_k2_release_is_refused() {
            let si = StandIn::new("install-old-manifest");
            si.answer(K5_FEED, "404", "");
            si.answer(GH_FEED, "200", "{\"version\": \"0.46.20\"}\n");
            let (source, body) = fetched(&si, K5_FEED);
            assert_eq!(source, Some(Source::GithubFallback));
            let mver = top_version(body.as_bytes());
            assert_eq!(mver, "0.46.20");
            assert!(fallback::check_version(Source::GithubFallback, &mver).is_err());
            assert_eq!(fallback::check_version(Source::GithubFallback, "0.47.1"), Ok(()));
            let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/daemon/install.rs")).expect("read");
            let check = src.find("fallback::check_version(manifest_source, &mver)").expect("run() checks it");
            let first_use = src.find("let url = field(&manifest, &platform, \"url\");").expect("the fields");
            assert!(check < first_use, "the version is checked before any field is read");
        }

        /// No map (every brand but k5, a URL the person named): no fallback,
        /// GitHub never asked.
        #[test]
        fn install_fetch_with_no_fallback_is_the_old_fetch() {
            let feed = k2_client::brand::DAEMON_FEED_URL;
            if !feed_fallback::ENABLED {
                assert_eq!(feed_fallback::fallback_for(feed), None);
                assert_eq!(feed_fallback::fallback_for(&manifest_url_for("0.47.1")), None);
            } else {
                assert!(feed_fallback::fallback_for(feed).is_some());
                assert!(feed_fallback::fallback_for(&manifest_url_for("0.47.1")).is_some());
                assert_eq!(feed_fallback::fallback_for("https://mirror.example/daemon-latest.json"), None);
            }
        }
    }
}

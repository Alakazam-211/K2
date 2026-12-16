//! The rig a native family's parity test runs on: `cli/k2 <verb>` (as the
//! front hands it a verb) and `k5-cli <verb>`, each run as people run it
//! against a logging stub daemon ([`super::stub`]). For every case both
//! get the same environment, folder and answers, and must send the same
//! requests and print the same stdout and stderr with the same exit code.
//! `tests/whoami_parity.rs` was the first of these, written before the rig.
//!
//! Each side ([`Side`]) has its own stub: its own port (the stub binds it
//! and reads it back), its own socket and its own request log. A case's
//! settings name the port as `{port}` and the socket as `{sock}`, filled
//! in for the side that runs. Each request a side's stub logged must be
//! that side's (its `User-Agent` and `X-K5-Cli-Via`), and every request
//! any stub got must have been read by its side's run: one that wasn't
//! came from a CLI pointed at a stub not its own, a crossed request, and
//! fails the case.
//!
//! The shell runs with `K5_CLI_VIA=rust`, and `K5_CLI_WOULD_REFUSE=1`
//! when the passport rule says so, so its requests carry the hand-over
//! headers. The normaliser treats only these as expected differences,
//! each counted (exactly one per request):
//!
//! - `User-Agent`: `curl/<version>` from bash (`Python-urllib/<version>`
//!   from a family whose shell side is a `python3` block), `k5/<version>`
//!   here;
//! - `X-K5-Cli-Version: <version>`: sent by the binary only, dropped;
//! - `X-K5-Cli-Via`: `fallthrough` from bash, `native` from the binary;
//! - `X-K5-Cli-Noun: <verb>`: sent by bash only, dropped;
//! - the case of each `%XX` escape in the query (curl 8.5 and 8.7 write
//!   `-G`'s in lower case; the binary writes upper case; K2's ruling).
//!
//! A case that the binary hands to the shell ([`Compare::Shell`]) must
//! reach the daemon through the shell on both sides: both are read by
//! bash's rules. One case kind differs on purpose, by PRD 13.9 #4
//! ([`Compare::OwnerTokenWithPassport`]).
//!
//! Each case then runs a third time: the binary alone, with no `python3`
//! on `PATH` ([`super::path_without_python3`]). It must send the same
//! requests and print the same as with one (K2's ruling: a native command
//! runs where python3 is missing, [`k5_cli::python::NATIVE_WITHOUT_PYTHON3`]),
//! and a case the binary hands to the shell (it wrote the shell CLI out
//! to run it) must print the missing-Python line instead, exit 69 and
//! send nothing. Its TMPDIR starts as the binary's did (the bulletin
//! line's stamp lives there). A case that differs there on
//! purpose says so ([`NoPython3::Own`]) and is checked by its own test.
//!
//! A rig whose command runs other programs ([`Rig::path_first`]) puts a
//! folder of stub programs first on `PATH`, on every side; they write
//! what they were run with to [`Rig::tool_log`], and each side's log must
//! be the other's (a hand-off with no `python3` runs none of them).
//!
//! Hermetic: HOME, TMPDIR and the K2 home are scratch folders, the tokens
//! are made up, and each side gets nothing from the environment but PATH
//! and what the case sets.

#![cfg(unix)]

use super::stub::{Logged, Reply, Stub};
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const BIN: &str = env!("CARGO_BIN_EXE_k5-cli");
pub const OWNER: &str = "owner-tok-7171";
pub const PASSPORT: &str = "sessA.secret7272";
pub const HEALED: &str = "sessA.secret7373";
pub const REFUSED: &str = r#"{"error":"Invalid or missing auth token"}"#;
/// A refusal with the permission cards' `permission` object.
pub const PERMISSION_ASK: &str = r#"{"error":{"code":"owner_only","hint":"Only the owner can do that."},"permission":{"command":"k2 permission request --scope x.write --why \"...\"","requestable":true}}"#;
/// The Org Chart's mark of an unread bulletin.
pub const BULLETIN: &str =
    r#"{"ok":true,"bulletin":{"day":"2026-11-17","unread":true,"key":"ab12"}}"#;
/// Not HTTP: curl reads it as HTTP/0.9 and refuses it (status 000, exit 1).
pub const GARBAGE: &[u8] = b"garbage\r\n\r\n";
/// A case's setting for the stub's port, filled in for the side that runs.
pub const PORT: &str = "{port}";
/// A case's value for a variable that each side runs without (`HOME`
/// too, which the rig sets otherwise).
pub const UNSET: &str = "{unset}";

pub fn cli_k2() -> PathBuf {
    let p = super::cli_src().join("../k2");
    assert!(p.is_file(), "no shell CLI at {}", p.display());
    p
}

/// The shell CLI as this brand ships it, which a [`Rig`]'s shell side
/// runs: brand k2's is `cli/k2` itself; every other brand's is
/// `scripts/build-cli.sh --brand <id>`'s copy (the k5-bridge section
/// swapped for its stand-in, as the k5 program, the daemon and the app
/// bundle carry it).
///
/// To avoid running `build-cli.sh` once per nextest test process (which
/// would otherwise spawn ~1,500 redundant builds and leak gigabytes into
/// `/tmp`), non-k2 copies are cached by a BLAKE3 fingerprint of all inputs
/// under `<target>/k5-parity-shell-cache/k5-parity-shell-<brand>-<hash>/k2`
/// with a cross-process lockfile and atomic rename. Set
/// `K5_PARITY_SHELL_CLI` to a prebuilt file to bypass building entirely.
pub fn shell_cli() -> PathBuf {
    static COPY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    COPY.get_or_init(|| {
        let override_path = std::env::var_os("K5_PARITY_SHELL_CLI");
        let root = repo_root();
        let cache_root = parity_shell_cache_root(&root);
        resolve_shell_cli_with(k2_client::brand::BRAND_ID, override_path, &root, &cache_root)
    })
    .clone()
}

fn repo_root() -> PathBuf {
    let root = super::cli_src().join("../..");
    root.canonicalize().unwrap_or(root)
}

/// Cache root for built parity shell copies: prefers `CARGO_TARGET_DIR`
/// (resolved against `root` when relative), then the target directory
/// inferred from the running test binary (`<target>/<profile>/deps/<exe>`),
/// then `<repo_root>/target`. Always returns an absolute path when `root`
/// is absolute.
pub fn parity_shell_cache_root(root: &std::path::Path) -> PathBuf {
    parity_shell_cache_root_from(std::env::var_os("CARGO_TARGET_DIR"), root)
}

/// Testable helper for [`parity_shell_cache_root`] accepting an explicit
/// `CARGO_TARGET_DIR` value.
pub fn parity_shell_cache_root_from(
    cargo_target_dir: Option<OsString>,
    root: &std::path::Path,
) -> PathBuf {
    if let Some(raw) = cargo_target_dir.filter(|v| !v.is_empty()) {
        let target = PathBuf::from(raw);
        let abs = if target.is_relative() {
            root.join(target)
        } else {
            target
        };
        return abs.join("k5-parity-shell-cache");
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(deps) = exe.parent().filter(|p| p.file_name().is_some_and(|n| n == "deps")) {
            if let Some(target) = deps.parent().and_then(|p| p.parent()) {
                return target.join("k5-parity-shell-cache");
            }
        }
    }
    root.join("target").join("k5-parity-shell-cache")
}

/// Resolve or build the parity shell CLI for `brand`, honoring an explicit
/// `override_path` (`K5_PARITY_SHELL_CLI`) first and otherwise caching under
/// `cache_root` by content fingerprint. Always returns an absolute path so
/// callers running in scratch working directories (like `Rig::run_on`) can
/// execute it directly.
pub fn resolve_shell_cli_with(
    brand: &str,
    override_path: Option<OsString>,
    root: &std::path::Path,
    cache_root: &std::path::Path,
) -> PathBuf {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let Some(raw) = override_path.filter(|v| !v.is_empty()) {
        let p = PathBuf::from(&raw);
        let resolved = if p.is_absolute() {
            p
        } else if let Some(in_cwd) = std::env::current_dir()
            .ok()
            .map(|cwd| cwd.join(&p))
            .filter(|cand| cand.is_file())
        {
            in_cwd
        } else {
            root.join(&p)
        };
        assert!(
            resolved.is_file(),
            "K5_PARITY_SHELL_CLI points to a missing file: {}",
            resolved.display()
        );
        return resolved.canonicalize().unwrap_or(resolved);
    }
    let repo = root.join("cli/k2");
    assert!(repo.is_file(), "no shell CLI at {}", repo.display());
    if brand == "k2" {
        return repo;
    }
    let cache_root = if cache_root.is_relative() {
        root.join(cache_root)
    } else {
        cache_root.to_path_buf()
    };
    let hash = shell_cli_inputs_hash(&root, brand);
    let entry_name = format!("k5-parity-shell-{brand}-{}", &hash[..24]);
    let entry_dir = cache_root.join(&entry_name);
    let out = entry_dir.join("k2");
    if is_nonempty_file(&out) {
        return out;
    }

    std::fs::create_dir_all(&entry_dir)
        .unwrap_or_else(|e| panic!("create {}: {e}", entry_dir.display()));
    let lock_path = cache_root.join(format!("{entry_name}.lock"));
    let _lock = acquire_shell_lock(&lock_path);

    if is_nonempty_file(&out) {
        return out;
    }

    let tmp = entry_dir.join(format!(
        "k2.tmp.{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let mut tmp_guard = FileCleanupGuard::new(tmp.clone());
    let run = Command::new("bash")
        .arg(root.join("scripts/build-cli.sh"))
        .args(["--brand", brand, "--out"])
        .arg(&tmp)
        .output()
        .expect("run scripts/build-cli.sh");
    assert!(
        run.status.success(),
        "build-cli --brand {brand}: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let copy = std::fs::read(&tmp).unwrap_or_else(|e| panic!("{}: {e}", tmp.display()));
    let repo_bytes = std::fs::read(&repo).unwrap_or_else(|e| panic!("{}: {e}", repo.display()));
    assert!(copy != repo_bytes, "brand {brand}'s shell is cli/k2 itself");
    std::fs::rename(&tmp, &out)
        .unwrap_or_else(|e| panic!("rename {} -> {}: {e}", tmp.display(), out.display()));
    tmp_guard.disarm();
    out
}

fn is_nonempty_file(path: &std::path::Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

struct FileCleanupGuard {
    path: Option<PathBuf>,
}

impl FileCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for FileCleanupGuard {
    fn drop(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Acquire an exclusive advisory flock on `lock_path`. Because the kernel
/// releases the lock immediately if the holder exits or is killed, waiters
/// never stall on stale lockfiles and never race on unlinking lock inodes.
fn acquire_shell_lock(lock_path: &std::path::Path) -> std::fs::File {
    use std::os::unix::io::AsRawFd as _;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .unwrap_or_else(|e| panic!("open lock {}: {e}", lock_path.display()));
    loop {
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc == 0 {
            return file;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        panic!("flock {}: {err}", lock_path.display());
    }
}

/// Deterministic BLAKE3 hex digest over every input `scripts/build-cli.sh --brand <brand>`
/// reads: brand id, build script, brand helper scripts, default and target brand.toml,
/// `cli/k2`, and every file under `cli/src/` and `cli/text/`.
fn shell_cli_inputs_hash(root: &std::path::Path, brand: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"brand\0");
    hasher.update(brand.as_bytes());
    hasher.update(b"\0");

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for rel in [
        "scripts/build-cli.sh",
        "scripts/brand/page_slots.py",
        "scripts/brand/shell_words.py",
        "brand/k2/brand.toml",
        "cli/k2",
    ] {
        files.push((rel.to_string(), root.join(rel)));
    }

    let in_repo_brand = root.join("brand").join(brand).join("brand.toml");
    if in_repo_brand.is_file() {
        files.push((format!("brand/{brand}/brand.toml"), in_repo_brand));
    } else if let Some(raw) = std::env::var_os("K2_BRAND_DIR").filter(|v| !v.is_empty()) {
        let dir = root.join(raw);
        let toml = dir.join("brand.toml");
        if toml.is_file() {
            files.push((format!("env-brand/{brand}/brand.toml"), toml));
        }
    }

    for dir_rel in ["cli/src", "cli/text"] {
        collect_files_sorted(&root.join(dir_rel), root, &mut files);
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    for (label, path) in files {
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("hash input {}: {e}", path.display()));
        hasher.update(label.as_bytes());
        hasher.update(b"\0");
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    hasher.finalize().to_hex().to_string()
}

fn collect_files_sorted(
    dir: &std::path::Path,
    root: &std::path::Path,
    out: &mut Vec<(String, PathBuf)>,
) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read dir {}: {e}", dir.display()))
        .map(|e| e.unwrap_or_else(|e| panic!("read entry {}: {e}", dir.display())).path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_files_sorted(&p, root, out);
        } else if p.is_file() {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, p));
        }
    }
}

/// The one line brand k5's shell answers a verb that downloads from a
/// feed with (exit 1): `daemon install`, `update` (the App, and `--list`).
/// The k5-bridge section's stand-in in `cli/src/prelude.sh`.
pub const SHELL_FEED_REFUSAL: &str =
    "Use the k5 command to install or update K5: this shell CLI doesn't download K5 or its daemon.";

/// Whether this build's shell finds the brand's home itself, as its binary
/// resolves it: every brand but k2 (the k5-bridge section's stand-in).
pub const SHELL_FINDS_ITS_HOME: bool = !cfg!(k2_bridge_serve);

/// Whether this build's shell refuses the feed verbs: every brand but k2.
pub const SHELL_REFUSES_FEEDS: bool = !cfg!(k2_bridge_serve);

/// The shell's text in this brand's names, where its copy keeps K2's on
/// purpose. Since 0.47.0 the copy every brand but k2 ships says the
/// brand's own words (`k2_brand::bridge::shell_words`: `K2` its product,
/// `k2` its command, as the binary's templates say them), so nothing here
/// changes a word; but it leaves every host alone (`acme.k2.dev`, `k2.dev`,
/// `ns1.k2.dev`), where the binary's pages spell the brand's zones and
/// services. So this is the build's own prose rename
/// (`brand_text::rename_prose`: the zones and hosts, as the binary's pages
/// are renamed), with the credits it must keep as K2 held aside (the
/// licence line's `<product> is built on K2`, `brand_text::CREDITS`). The
/// downloads slot the copy filled with brand k2's value (the shell is
/// joined in the default brand; a URL is a host's) reads as the brand's,
/// as the binary fills it. In brand k2 the text itself.
pub fn as_this_brand(text: &str) -> String {
    let prose = k2_brand::brand_text::Prose::of_this_build();
    if prose.is_source() {
        return text.to_string();
    }
    let text = &text.replace(&k2_downloads(), k2_brand::feeds::DOWNLOADS);
    const HELD: char = '\u{E001}';
    let built_on = format!("{} is built on K2", k2_client::brand::PRODUCT_NAME);
    let mut credits: Vec<String> = vec![built_on];
    credits.extend(k2_brand::brand_text::CREDITS.iter().map(|c| c.to_string()));
    let mut text = text.to_string();
    for (n, c) in credits.iter().enumerate() {
        text = text.replace(c.as_str(), &format!("{HELD}{n}{HELD}"));
    }
    let mut out = k2_brand::brand_text::rename_prose(&text, &prose);
    for (n, c) in credits.iter().enumerate() {
        out = out.replace(&format!("{HELD}{n}{HELD}"), c);
    }
    out
}

/// The shell's text with a newer Python's wording of an error put back to
/// the reference Python's (3.12, the nodes' Ubuntu 24.04), which is what
/// the binary says: the same error and exit, worded by the version that
/// ran. Python 3.14 says a failed `in` on a value with no `in` (`'k' in 5`)
/// "argument of type 'int' is not a container or iterable" where 3.13 and
/// before say "… is not iterable" (seen on a compute node, 12-03). Only that
/// exact phrase changes; anything else the shell says stays as it is.
pub fn python_words(text: &str) -> String {
    text.replace("' is not a container or iterable", "' is not iterable")
}

/// Brand k2's `feeds.downloads` (`brand/k2/brand.toml`), the value the
/// shell's join fills its `{downloads}` slot with.
pub fn k2_downloads() -> String {
    let p = super::cli_src().join("../../brand/k2/brand.toml");
    let toml = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
    toml.lines()
        .find_map(|l| l.strip_prefix("downloads = \""))
        .and_then(|l| l.strip_suffix('"'))
        .unwrap_or_else(|| panic!("{} has no downloads = \"...\" line", p.display()))
        .to_string()
}

static N: AtomicUsize = AtomicUsize::new(0);

/// A run's stdout and stderr as the bytes it wrote.
pub type Bytes = (Vec<u8>, Vec<u8>);

/// A run of a case, each against its own stub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// `cli/k2`.
    Bash,
    /// The binary.
    Rust,
    /// The binary with no `python3` on `PATH`.
    NoPython3,
}

impl Side {
    pub const ALL: [Side; 3] = [Side::Bash, Side::Rust, Side::NoPython3];

    fn index(self) -> usize {
        match self {
            Side::Bash => 0,
            Side::Rust => 1,
            Side::NoPython3 => 2,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Side::Bash => "bash",
            Side::Rust => "rust",
            Side::NoPython3 => "rust with no python3",
        }
    }

    /// The side of a run: `bash`, else the binary, with `PATH` given
    /// only when it has no `python3`.
    fn of(bash: bool, path: Option<&str>) -> Side {
        match (bash, path) {
            (true, _) => Side::Bash,
            (false, None) => Side::Rust,
            (false, Some(_)) => Side::NoPython3,
        }
    }
}

pub struct Rig {
    /// The first word, before each case's arguments; empty for none (the
    /// program's name alone, which the shell reads as `help`).
    pub verb: &'static str,
    pub dir: PathBuf,
    pub home: PathBuf,
    pub k2home: PathBuf,
    pub proj: PathBuf,
    pub secrets: PathBuf,
    /// A socket file nothing listens on.
    pub dead_sock: PathBuf,
    /// The binary the Rust sides run: [`BIN`], or a test binary
    /// (`k5-spec-fixture`).
    pub bin: &'static str,
    /// One stub per side, in [`Side::ALL`]'s order.
    stubs: Vec<Stub>,
    /// The side being prepared or run.
    side: Cell<Side>,
    /// A test's hook ([`Rig::cross`]): this side's CLI talks to that
    /// side's stub.
    cross: Cell<Option<(Side, Side)>>,
    /// `PATH` with no `python3` on it, made when first asked for.
    no_python3: OnceCell<String>,
    /// A folder put first on `PATH`, on every side.
    pub path_first: Option<PathBuf>,
    /// The file the stub programs in [`Rig::path_first`] log to.
    pub tool_log: Option<PathBuf>,
    /// The binary's pages spell the brand's zones and hosts, where the
    /// shell's copy keeps K2's (its words are the brand's own): on a row the
    /// binary answers itself, both sides' stdout and stderr are compared in
    /// this brand's names ([`as_this_brand`]); on one it hands to the shell,
    /// as they are. Off: compared as they are. On by default in every brand
    /// but k2 (whose names are the shell's own).
    pub brand_words: bool,
    /// Each side's last run's stdout and stderr as bytes, in
    /// [`Side::ALL`]'s order ([`Rig::raw`]).
    raw: RefCell<[Option<Bytes>; 3]>,
    /// Each side's last [`Tty`] run, in [`Side::ALL`]'s order
    /// ([`Rig::tty_run`]).
    tty: RefCell<[Option<TtyRun>; 3]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Out {
    /// The exit code, or 128 plus the signal that ended the process (as a
    /// shell reports it: 141 for SIGPIPE).
    pub code: Option<i32>,
    /// The signal that ended the process, if one did.
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// How a case compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    /// Everything, byte for byte.
    Exact,
    /// A no-answer line's seconds may be one apart: bash counts whole
    /// seconds of `$SECONDS`, which ticks on its own.
    Waited,
    /// The binary hands the line to the shell: both sides' requests are
    /// the shell's.
    Shell,
    /// PRD 13.9 #4: bash sends the owner token, the binary the passport.
    OwnerTokenWithPassport,
    /// A NUL byte in the answer, which bash's `resp=$(cli_request …)`
    /// drops and, from bash 4.4 on, warns about on stderr in one line
    /// naming `cli/k2`'s path and line, while the binary drops it
    /// silently (`scripts/cli-parity.sh`'s named difference
    /// `nul-in-answer`): everything as [`Compare::Exact`] but bash's
    /// stderr, which must be the binary's plus that one line (none on a
    /// bash before 4.4).
    NulInAnswer,
    /// `LC_ALL` names a locale this machine doesn't have: bash (from 4 on)
    /// says so on stderr when it starts, "bash: warning: setlocale:
    /// LC_ALL: cannot change locale (<name>)", and the binary says nothing
    /// (`scripts/cli-parity.sh`'s named difference
    /// `bash-setlocale-warning`). Everything as [`Compare::Exact`] but
    /// bash's stderr, which must be the binary's after those lines, as
    /// many as this machine's bash prints ([`setlocale_warnings`]).
    SetlocaleWarning,
    /// A Latin-1 setting outside doc (`scripts/cli-parity.sh`'s named
    /// difference `latin1-reader-output`): bash's Python
    /// writes its reader's own literals as Latin-1 (a `·` as one byte, a
    /// `—` as `\u2014` on stderr, a UnicodeEncodeError on stdout), the
    /// binary as under a UTF-8 locale. The requests and the exit are
    /// compared, and stdout and stderr exactly where both sides' are
    /// ASCII. `literal_fails`: bash's Python fails on a literal (exit 1,
    /// its UnicodeEncodeError last), where the binary prints it (exit 0).
    Latin1ReaderOutput { literal_fails: bool },
    /// The shell's Python raises: everything as [`Compare::Exact`] but
    /// the traceback on stderr, where only what comes before it and its
    /// last line's exception name must match (its frames and wording
    /// depend on the Python version; the binary prints 3.12's).
    Traceback,
    /// Both sides run the system's `mktemp`, which picks a random name:
    /// everything as [`Compare::Exact`] but stderr, compared with the six
    /// random characters after `k2-update.` masked ([`mask_temp_names`]).
    /// macOS's mktemp names the file in its error; GNU's doesn't.
    MktempName,
    /// mktemp couldn't make a folder (TMPDIR isn't there): everything as
    /// [`Compare::Exact`] but stderr, where mktemp's own line may name a
    /// different folder on each side, by [`mktemp_tried_same`] with this
    /// stem. A newer macOS mktemp names the folder it tried, its random
    /// name filled in; the binary prints the template. That is
    /// `scripts/cli-parity.sh`'s named difference `doc-mktemp-wording`.
    MktempTried { stem: &'static str },
    /// `cd` with a folder named as an option it doesn't take: bash's error
    /// line starts with the script's path and line (`<cli/k2>: line <n>: `),
    /// the binary's doesn't (the named difference `cd-option-prefix`). Everything as [`Compare::Exact`] but that.
    CdOptionPrefix,
    /// No `HOME` (the named difference `home-unset-prefix`): bash's
    /// prelude stops under `set -u` with `<cli/k2>: line <n>: HOME:
    /// unbound variable`; the binary refuses at its front in its own words
    /// ([`k5_cli::offline::HOME_UNSET_LINE`]). Everything else as
    /// [`Compare::Exact`] (exit 1, nothing on stdout, nothing sent).
    HomeUnset,
}

/// Each `k2-update.` followed by six letters or digits (the random part
/// `mktemp k2-update.XXXXXX` fills in), with those six as `XXXXXX`.
pub fn mask_temp_names(text: &str) -> String {
    const STEM: &str = "k2-update.";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(STEM) {
        let (head, tail) = rest.split_at(at + STEM.len());
        out.push_str(head);
        let six: String = tail.chars().take(6).collect();
        if six.len() == 6 && six.chars().all(|c| c.is_ascii_alphanumeric()) {
            out.push_str("XXXXXX");
            rest = &tail[6..];
        } else {
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// mktemp's line where it couldn't make a folder from a template whose
/// name starts `stem`, on macOS: `mktemp: mkdtemp failed on
/// <dir>/<stem><name>: <why>`, as everything up to and with `stem`, and
/// `: <why>`. `None` for any other line, and where `<name>` isn't one or
/// more of `[A-Za-z0-9.]` (the template's `XXXXXX`, or the random name a
/// newer macOS fills in).
fn mktemp_tried_line<'a>(line: &'a str, stem: &str) -> Option<(&'a str, &'a str)> {
    let rest = line.strip_prefix("mktemp: mkdtemp failed on ")?;
    let at = rest.find(&format!("/{stem}"))? + 1 + stem.len();
    let tail = &rest[at..];
    let end = tail.find(": ")?;
    let random = |b: u8| b.is_ascii_alphanumeric() || b == b'.';
    if end == 0 || !tail[..end].bytes().all(random) {
        return None;
    }
    Some((&line[..line.len() - tail.len()], &tail[end..]))
}

/// `scripts/cli-parity.sh`'s named difference `doc-mktemp-wording` for a
/// folder mktemp couldn't make: the two runs hold the same meaning when
/// their exit codes are the same and their stderr is the same line for
/// line, but for mktemp's line, which may name a different folder on each
/// side ([`mktemp_tried_line`]): the same fixed prefix (the folder and
/// `stem`), the same reason, and only the random name apart.
pub fn mktemp_tried_same(stem: &str, rust: (Option<i32>, &str), bash: (Option<i32>, &str)) -> bool {
    let lines = |t: &str| t.split('\n').count();
    rust.0 == bash.0
        && lines(rust.1) == lines(bash.1)
        && rust.1.split('\n').zip(bash.1.split('\n')).all(|(r, b)| {
            let tried = (mktemp_tried_line(r, stem), mktemp_tried_line(b, stem));
            r == b || matches!(tried, (Some(x), Some(y)) if x == y)
        })
}

/// What a case's run with no `python3` on `PATH` must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoPython3 {
    /// What the binary does with one, or, for a case it hands to the
    /// shell, the missing-Python line.
    AsWith,
    /// Something else, on purpose; the case's own test checks it.
    Own,
}

pub struct Case {
    pub name: &'static str,
    pub args: &'static [&'static str],
    /// `{sock}` is the stub's socket, `{deadsock}` a socket file nothing
    /// listens on, `{nosock}` a path with nothing there, `{secrets}` the
    /// secrets folder, and `{xNN}` the one byte NN in hex (a value that
    /// is not UTF-8, [`os_value`]).
    pub env: Vec<(&'static str, String)>,
    pub replies: Vec<Reply>,
    /// Run before each side (files the case needs).
    pub setup: fn(&Rig),
    pub cwd: Option<PathBuf>,
    /// TMPDIR names a folder that isn't there.
    pub no_tmpdir: bool,
    /// Bash's exit code (141: killed by SIGPIPE) and request count: the
    /// case proves what it says.
    pub code: i32,
    pub requests: usize,
    pub compare: Compare,
    pub no_python3: NoPython3,
    /// What each side reads on stdin; `None`: nothing (stdin is closed).
    pub stdin: Option<&'static [u8]>,
    /// How long each side may run before the row fails as hung
    /// ([`DEADLINE`] when `None`).
    pub deadline: Option<Duration>,
    /// Run at a terminal ([`Tty`]); `None`: stdin as [`Case::stdin`] says.
    pub tty: Option<Tty>,
}

/// A case run at a pseudo terminal, as the native bar's `tty` and
/// `tty-both` variants: stdin the terminal (and stdout when `stdout`),
/// stderr a pipe, and a session of its own, so the terminal is not its
/// controlling terminal (`/dev/tty` can't be opened). The terminal's
/// settings start as a new pseudo terminal's (echo on). The steps run in
/// order while the side runs; each side's screen (everything written to
/// the terminal, the echo of what was typed too) must be the other's, and
/// the terminal's settings after the run must be what they were before
/// ([`TtyRun`]).
#[derive(Debug, Clone, Copy)]
pub struct Tty {
    pub stdout: bool,
    pub steps: &'static [TtyStep],
}

/// One step of a [`Tty`] case.
#[derive(Debug, Clone, Copy)]
pub enum TtyStep {
    /// Wait until stderr shows this text (after what earlier waits on
    /// stderr matched).
    Err(&'static str),
    /// Wait until the screen shows this text (likewise).
    Screen(&'static str),
    /// Wait until stderr or the screen shows this text (likewise): a
    /// prompt that goes to the terminal or to stderr by what the system
    /// does (Python's getpass).
    Either(&'static str),
    /// Type these bytes at the terminal.
    Type(&'static [u8]),
    /// Send this signal to the side's process group.
    Signal(i32),
}

/// What a [`Tty`] run left: the screen, and whether the terminal's
/// settings after it were those before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TtyRun {
    pub screen: Vec<u8>,
    pub restored: bool,
}

/// How long one side of a row may run: a side still running then is
/// killed (its whole process group) and the row fails, naming it. Above
/// the longest wait a side makes on purpose: a daemon that never answers
/// is curl's `--max-time` (60 s for a GET, 120 s for a compute POST).
pub const DEADLINE: Duration = Duration::from_secs(180);

impl Rig {
    pub fn new(verb: &'static str, tag: &str) -> Rig {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("k5-{verb}-{tag}-{}-{n}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let home = dir.join("home");
        // The home this build's programs resolve in a fresh user home: `~/.k2`
        // in brand k2; in brand k5 `~/.k5` (k5_bridge::home_choice, F4: with
        // no `~/.k2` at all K5 uses its own home, and beside a real `~/.k2`
        // it is undecided and connects to nothing). Brand k5's shell finds
        // the same home itself ([`Rig::shell_home`]).
        let k2home = super::brand_home(&home);
        let proj = dir.join("proj");
        let secrets = dir.join("secrets");
        for d in [
            &k2home,
            &proj.join(".k2"),
            &secrets,
            &dir.join("tmp-bash"),
            &dir.join("tmp-rust"),
            &dir.join("tmp-nopy"),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let short = verb.chars().next().unwrap_or('h');
        let stubs = ['b', 'r', 'n']
            .iter()
            .map(|s| {
                Stub::start(&PathBuf::from(format!(
                    "/tmp/k5{short}{s}-{}-{n}.sock",
                    std::process::id()
                )))
            })
            .collect();
        let dead_sock = PathBuf::from(format!("/tmp/k5{short}d-{}-{n}.sock", std::process::id()));
        let _ = std::fs::remove_file(&dead_sock);
        drop(
            std::os::unix::net::UnixListener::bind(&dead_sock)
                .unwrap_or_else(|e| panic!("bind {}: {e}", dead_sock.display())),
        );
        Rig {
            verb,
            dir,
            home,
            k2home,
            proj,
            secrets,
            dead_sock,
            bin: BIN,
            stubs,
            side: Cell::new(Side::Bash),
            cross: Cell::new(None),
            no_python3: OnceCell::new(),
            path_first: None,
            tool_log: None,
            brand_words: SHELL_FINDS_ITS_HOME,
            raw: RefCell::new([None, None, None]),
            tty: RefCell::new([None, None, None]),
        }
    }

    /// `side`'s last [`Tty`] run. Panics when that side has not run at a
    /// terminal.
    pub fn tty_run(&self, side: Side) -> TtyRun {
        self.tty.borrow()[side.index()]
            .clone()
            .unwrap_or_else(|| panic!("the {} side has not run at a terminal", side.name()))
    }

    /// `side`'s last run's stdout and stderr as the bytes it wrote
    /// ([`Out`] holds them read as UTF-8, a bad byte as U+FFFD, so two
    /// runs that wrote different bytes there can compare equal). Panics
    /// when that side has not run.
    pub fn raw(&self, side: Side) -> Bytes {
        self.raw.borrow()[side.index()]
            .clone()
            .unwrap_or_else(|| panic!("the {} side has not run", side.name()))
    }

    /// `side`'s own stub: its log is that side's requests.
    pub fn stub_of(&self, side: Side) -> &Stub {
        &self.stubs[side.index()]
    }

    /// The stub `side`'s CLI talks to: its own, unless [`Rig::cross`]
    /// says otherwise.
    fn target(&self, side: Side) -> &Stub {
        match self.cross.get() {
            Some((from, to)) if from == side => self.stub_of(to),
            _ => self.stub_of(side),
        }
    }

    /// The stub the side being prepared or run talks to.
    pub fn stub(&self) -> &Stub {
        self.target(self.side.get())
    }

    /// From now on `from`'s CLI talks to `to`'s stub: a crossed request,
    /// for the test that proves the rig fails on one.
    pub fn cross(&self, from: Side, to: Side) {
        self.cross.set(Some((from, to)));
    }

    /// The words after the program's name: the verb, if there is one,
    /// then the case's arguments.
    pub fn argv(&self, case: &Case) -> Vec<&'static str> {
        let verb = (!self.verb.is_empty()).then_some(self.verb);
        verb.into_iter().chain(case.args.iter().copied()).collect()
    }

    /// The word the shell's requests name the command by in
    /// `X-K5-Cli-Noun` (`_k5_headers`): `${1:-help}`, or `other` when it
    /// is not a lower-case word (`_K5_NOUN_RE`).
    pub fn noun(&self) -> &'static str {
        let noun = if self.verb.is_empty() {
            "help"
        } else {
            self.verb
        };
        let b = noun.as_bytes();
        let word = b.len() <= 32
            && b[0].is_ascii_lowercase()
            && b[1..]
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
        if word {
            noun
        } else {
            "other"
        }
    }

    /// `PATH` with no `python3` on it.
    pub fn path_without_python3(&self) -> &str {
        self.no_python3
            .get_or_init(|| super::path_without_python3(&self.dir))
    }

    pub fn owner_on_disk(&self) {
        std::fs::write(self.k2home.join("heartbeat.token"), format!("{OWNER}\n")).unwrap();
    }

    pub fn port_on_disk(&self) {
        std::fs::write(
            self.k2home.join("heartbeat.port"),
            format!("{}\n", self.stub().port),
        )
        .unwrap();
    }

    fn fill(&self, side: Side, v: &str) -> String {
        let stub = self.target(side);
        v.replace(PORT, &stub.port.to_string())
            .replace("{sock}", &stub.sock.to_string_lossy())
            .replace("{deadsock}", &self.dead_sock.to_string_lossy())
            .replace("{nosock}", &self.dir.join("no-socket").to_string_lossy())
            .replace("{secrets}", &self.secrets.to_string_lossy())
    }

    /// One side's run. `bash`: `cli/k2` as the front hands it a verb;
    /// else the binary.
    pub fn run(&self, bash: bool, case: &Case) -> Out {
        self.run_on(bash, case, None)
    }

    /// Brand k2's shell CLI's home is `~/.k2` (cli/k2 spells it), and so is
    /// its binary's. Every other brand's shell finds the home its binary
    /// resolves ([`Rig::k2home`]) itself (the k5-bridge section's stand-in:
    /// the binary's answer on a hand-off, the same rule run as a script), so
    /// nothing is linked and the machine has only that home: a `~/.k2` the
    /// shell made beside brand k5's `~/.k5` fails the next run. In a build
    /// whose home is not `.k2` and whose shell still spells `~/.k2`, the
    /// shell's run would get `~/.k2` as a link to the brand's home, and the
    /// binary's run none.
    fn shell_home(&self, bash: bool) {
        let link = self.home.join(".k2");
        if link == self.k2home {
            return;
        }
        if SHELL_FINDS_ITS_HOME {
            assert!(
                std::fs::symlink_metadata(&link).is_err(),
                "{}: a ~/.k2 beside the brand's home {}",
                self.verb,
                self.k2home.display()
            );
            return;
        }
        let linked = std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink());
        if bash && !linked {
            assert!(
                !link.exists(),
                "{}: ~/.k2 is a folder of its own beside the brand's home {}",
                self.verb,
                self.k2home.display()
            );
            std::os::unix::fs::symlink(&self.k2home, &link).unwrap_or_else(|e| {
                panic!("link {} to {}: {e}", link.display(), self.k2home.display())
            });
        } else if !bash && linked {
            std::fs::remove_file(&link)
                .unwrap_or_else(|e| panic!("remove {}: {e}", link.display()));
        }
    }

    /// [`Rig::run`], with `path` as `PATH` when given.
    fn run_on(&self, bash: bool, case: &Case, path: Option<&str>) -> Out {
        let side = Side::of(bash, path);
        self.side.set(side);
        self.shell_home(bash);
        let mut cmd = if bash {
            let mut c = Command::new("bash");
            c.arg(shell_cli());
            c
        } else {
            Command::new(self.bin)
        };
        cmd.env_clear();
        let search = path
            .map(OsString::from)
            .or_else(|| std::env::var_os("PATH"));
        let search = match (&self.path_first, search) {
            (Some(first), Some(rest)) => {
                let mut joined = first.clone().into_os_string();
                joined.push(":");
                joined.push(rest);
                Some(joined)
            }
            (Some(first), None) => Some(first.clone().into_os_string()),
            (None, search) => search,
        };
        if let Some(search) = search {
            cmd.env("PATH", search);
        }
        let tmp = if case.no_tmpdir {
            self.dir.join("no-tmp")
        } else {
            self.dir.join(match side {
                Side::Bash => "tmp-bash",
                Side::Rust => "tmp-rust",
                Side::NoPython3 => "tmp-nopy",
            })
        };
        cmd.env("HOME", &self.home)
            .env("TMPDIR", &tmp)
            .current_dir(case.cwd.as_deref().unwrap_or(&self.proj));
        let env: Vec<(String, String)> = case
            .env
            .iter()
            .map(|(k, v)| (k.to_string(), self.fill(side, v)))
            .collect();
        for (k, v) in &env {
            if v == UNSET {
                cmd.env_remove(k);
            } else {
                cmd.env(k, os_value(v));
            }
        }
        if bash {
            cmd.env("K5_CLI_VIA", "rust");
            let lookup = |name: &str| {
                env.iter()
                    .find(|(k, _)| k == name)
                    .filter(|(_, v)| v != UNSET)
                    .map(|(_, v)| OsString::from(v))
            };
            let args: Vec<OsString> = self.argv(case).into_iter().map(OsString::from).collect();
            let verdict = k5_cli::passport::decide(
                k5_cli::passport::facts(&args, lookup),
                k5_cli::passport::live_session_ancestor,
            );
            if verdict.would_refuse() {
                cmd.env("K5_CLI_WOULD_REFUSE", "1");
            }
        }
        // `{port}` in a word is this side's stub too (a `ws@http://…`
        // address on another server).
        cmd.args(self.argv(case).into_iter().map(|a| self.fill(side, a)));
        let who = format!("{}: the {side:?} side", case.name);
        let deadline = case.deadline.unwrap_or(DEADLINE);
        let o = match &case.tty {
            Some(tty) => {
                assert!(case.stdin.is_none(), "{who}: a terminal case reads no pipe");
                let (o, run) = run_at_tty(&mut cmd, tty, deadline, &who);
                self.tty.borrow_mut()[side.index()] = Some(run);
                o
            }
            None => run_within(&mut cmd, case.stdin, deadline, &who),
        };
        let signal = o.status.signal();
        self.raw.borrow_mut()[side.index()] = Some((o.stdout.clone(), o.stderr.clone()));
        Out {
            code: o.status.code().or_else(|| signal.map(|s| 128 + s)),
            signal,
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// Each side of a case starts from an empty K2 home, no re-minted
    /// passport, an empty log and the case's answers, once every request
    /// so far was read by its own side ([`Rig::settle`]).
    pub fn prepare(&self, side: Side, c: &Case) {
        self.settle(c.name);
        self.side.set(side);
        for f in [
            self.secrets.join(".k2-passport"),
            self.k2home.join("heartbeat.port"),
            self.k2home.join("heartbeat.token"),
            self.k2home.join("daemon.token"),
        ] {
            let _ = std::fs::remove_file(f);
        }
        // The shell CLI the binary writes out to hand a command over.
        let _ = std::fs::remove_dir_all(self.k2home.join("run"));
        self.take_tool_log();
        (c.setup)(self);
        self.stub_of(side).reset(&[]);
        self.stub().reset(&c.replies);
    }

    /// Every request a stub got was read by its own side's run. One
    /// nobody read came from a CLI talking to a stub not its own side's.
    fn settle(&self, name: &str) {
        for side in Side::ALL {
            let stray = self.stub_of(side).unread();
            assert!(
                stray.is_empty(),
                "{name}: crossed: {} request(s) in the {} side's stub that its own run did not send:\n{}",
                stray.len(),
                side.name(),
                heads(&stray)
            );
        }
    }

    /// `side`'s requests, from its own stub, each checked to be one that
    /// side sent: the binary's own (`native`) or the shell's. Then no
    /// stub may hold a request nobody read ([`Rig::settle`]).
    pub fn read(&self, side: Side, native: bool, name: &str) -> Vec<Logged> {
        let log = self.stub_of(side).take_log();
        for r in &log {
            let by = sent_by(r);
            assert_eq!(
                by,
                Some(native),
                "{name}: crossed: the {} side's stub has a request {} sent, not {}:\n{}",
                side.name(),
                sender(by),
                sender(Some(native)),
                heads(std::slice::from_ref(r))
            );
        }
        self.settle(name);
        log
    }

    /// A normalised request with its `Host` line's port, the port of the
    /// stub `side` talks to, written `{port}`: each side's stub has its
    /// own. Leading zeros stay.
    fn on_port(&self, side: Side, request: String) -> String {
        let port = self.target(side).port.to_string();
        request
            .split('\n')
            .map(|line| {
                if !line.starts_with("Host: ") {
                    return line.to_string();
                }
                let Some((host, digits)) = line.rsplit_once(':') else {
                    return line.to_string();
                };
                let zeros = digits.len() - digits.trim_start_matches('0').len();
                if digits[zeros..] == port {
                    format!("{host}:{}{PORT}", &digits[..zeros])
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// What the stub programs logged since the last call, emptied.
    pub fn take_tool_log(&self) -> String {
        let Some(log) = &self.tool_log else {
            return String::new();
        };
        if !log.exists() {
            return String::new();
        }
        let text =
            std::fs::read_to_string(log).unwrap_or_else(|e| panic!("read {}: {e}", log.display()));
        std::fs::remove_file(log).unwrap_or_else(|e| panic!("remove {}: {e}", log.display()));
        text
    }

    /// Whether the binary handed its command to the shell: it wrote the
    /// shell CLI out first.
    fn handed_off(&self) -> bool {
        k5_cli::fallthrough::cache_dir(&self.k2home).exists()
    }

    /// The run with no `python3` gets a TMPDIR as the binary's is now.
    fn mirror_tmp(&self) {
        let to = self.dir.join("tmp-nopy");
        let _ = std::fs::remove_dir_all(&to);
        copy_tree(&self.dir.join("tmp-rust"), &to);
    }

    /// The binary's run of `c`, with or without `python3` on `PATH`, and
    /// its requests as the binary's own.
    pub fn binary(&self, c: &Case, without_python3: bool) -> (Out, Vec<String>) {
        if without_python3 {
            self.mirror_tmp();
        }
        let path = without_python3.then(|| self.path_without_python3());
        let side = Side::of(false, path);
        self.prepare(side, c);
        let out = self.run_on(false, c, path);
        let log = self
            .read(side, true, c.name)
            .iter()
            .map(|r| self.on_port(side, normalise(r, true, self.noun(), c.name)))
            .collect();
        (out, log)
    }

    /// Runs both sides of `c` and compares them, then the binary with no
    /// `python3` ([`NoPython3`]).
    /// The shell side of `c` in a brand whose shell refuses the feed verbs
    /// ([`SHELL_REFUSES_FEEDS`]): [`SHELL_FEED_REFUSAL`] on stderr and
    /// nothing else, exit 1, no request to the daemon and no program run
    /// (curl least of all). The binary's side is the caller's: it answers
    /// from its own brand's feed, so there is no shell answer to match.
    pub fn check_shell_refuses_feed(&self, c: &Case) -> Out {
        let name = c.name;
        if !SHELL_REFUSES_FEEDS {
            panic!("{name}: brand k2's shell downloads from K2's feeds");
        }
        let side = Side::of(true, None);
        self.prepare(side, c);
        let out = self.run(true, c);
        let tools = self.take_tool_log();
        let sent = self.read(side, false, name);
        println!("== {name} (the shell refuses the feed)\n-- bash: {out:?}");
        assert_eq!(out.code, Some(1), "{name}: {out:?}");
        assert_eq!(out.stdout, "", "{name}: {out:?}");
        assert_eq!(
            out.stderr,
            format!("{SHELL_FEED_REFUSAL}\n"),
            "{name}: {out:?}"
        );
        assert!(
            sent.is_empty(),
            "{name}: the shell sent {} request(s)",
            sent.len()
        );
        assert_eq!(tools, "", "{name}: the shell ran a program");
        self.settle(name);
        out
    }

    pub fn check(&self, c: &Case) {
        self.mirror_tmp();
        let (with, log, handed, tools) = self.check_parity(c);
        if c.no_python3 == NoPython3::AsWith {
            self.check_without_python3(c, &with, &log, handed, &tools);
        }
        self.settle(c.name);
    }

    /// The binary with no `python3` on `PATH` against its run `with` one
    /// (whose requests were `with_log` and stub programs' log
    /// `with_tools`; `handed`: it went to the shell).
    fn check_without_python3(
        &self,
        c: &Case,
        with: &Out,
        with_log: &[String],
        handed: bool,
        with_tools: &str,
    ) {
        let name = c.name;
        self.prepare(Side::NoPython3, c);
        let out = self.run_on(false, c, Some(self.path_without_python3()));
        let sent = self.read(Side::NoPython3, true, name);
        let tools = self.take_tool_log();
        println!("-- rust, no python3: {out:?}");
        // With no python3 the Codex tab gate can't walk the processes here
        // when ps can't (off macOS): the binary hands the line to the shell.
        if handed || codex_walk_needs_python3(&c.env) {
            let words: Vec<OsString> = self.argv(c).into_iter().map(OsString::from).collect();
            let line = k5_cli::fallthrough::FrontError::NoPython {
                noun: k5_cli::fallthrough::noun(&words),
            }
            .to_string();
            assert_eq!(
                sent.len(),
                0,
                "{name}: sent a request with no python3 for the shell"
            );
            assert_eq!(
                tools, "",
                "{name}: ran a program with no python3 for the shell"
            );
            assert_eq!(
                (out.code, out.stdout.as_str(), out.stderr.as_str()),
                (Some(69), "", format!("{line}\n").as_str()),
                "{name}: a hand-off with no python3"
            );
            return;
        }
        assert_eq!(
            self.stub().left(),
            0,
            "{name}: answers left unused with no python3: {out:?}"
        );
        let log: Vec<String> = sent
            .iter()
            .map(|r| self.on_port(Side::NoPython3, normalise(r, true, self.noun(), name)))
            .collect();
        assert_eq!(
            log,
            with_log,
            "{name}: the requests with no python3\n== without ==\n{}\n== with ==\n{}",
            log.join("\n----\n"),
            with_log.join("\n----\n")
        );
        assert_eq!(
            (out.code, out.signal),
            (with.code, with.signal),
            "{name}: the exit with no python3\nwithout: {out:?}\nwith: {with:?}"
        );
        assert_eq!(out.stdout, with.stdout, "{name}: stdout with no python3");
        if c.tty.is_some() {
            assert_eq!(
                self.tty_run(Side::NoPython3),
                self.tty_run(Side::Rust),
                "{name}: the screen with no python3"
            );
        }
        assert_eq!(
            tools, with_tools,
            "{name}: the programs run with no python3"
        );
        if c.compare == Compare::Waited {
            let (ws, wn) = mask_waited(&with.stderr);
            let (os, on) = mask_waited(&out.stderr);
            assert_eq!(os, ws, "{name}: stderr with no python3 (seconds masked)");
            assert!(
                on.len() == wn.len() && on.iter().zip(&wn).all(|(x, y)| x.abs_diff(*y) <= 1),
                "{name}: the waited lines with no python3"
            );
        } else if c.compare == Compare::MktempName {
            assert_eq!(
                mask_temp_names(&out.stderr),
                mask_temp_names(&with.stderr),
                "{name}: stderr with no python3 (mktemp's name masked)"
            );
        } else if let Compare::MktempTried { stem } = c.compare {
            let without = (out.code, out.stderr.as_str());
            assert!(
                mktemp_tried_same(stem, without, (with.code, with.stderr.as_str())),
                "{name}: stderr with no python3 (mktemp's folder apart)\nwithout: {:?}\nwith: {:?}",
                out.stderr,
                with.stderr
            );
        } else {
            // A no-answer line's seconds may tick apart on the two runs.
            let mut got = out.stderr.clone();
            settle_waited(&mut got, &with.stderr);
            assert_eq!(got, with.stderr, "{name}: stderr with no python3");
        }
    }

    /// Runs both sides of `c` and compares them. The binary's run, its
    /// requests, whether it handed the command to the shell, and what the
    /// stub programs logged.
    fn check_parity(&self, c: &Case) -> (Out, Vec<String>, bool, String) {
        let name = c.name;
        let mut outs = Vec::new();
        let mut logs = Vec::new();
        let mut tools = Vec::new();
        let mut handed = false;
        for bash in [true, false] {
            let side = Side::of(bash, None);
            self.prepare(side, c);
            let out = self.run(bash, c);
            tools.push(self.take_tool_log());
            if !bash {
                handed = self.handed_off();
            }
            assert_eq!(
                self.stub().left(),
                0,
                "{name}: {} left answers unused: {out:?}",
                side.name()
            );
            let native = !bash && c.compare != Compare::Shell;
            logs.push(
                self.read(side, native, name)
                    .iter()
                    .map(|r| self.on_port(side, normalise(r, native, self.noun(), name)))
                    .collect::<Vec<_>>(),
            );
            outs.push(out);
        }
        let (mut b, mut r) = (outs[0].clone(), outs[1].clone());
        // A row the binary handed to the shell is the shell's text on both
        // sides; one it answered itself (a captured page included) is
        // compared with both sides' hosts in this brand's names.
        if self.brand_words && !handed {
            b.stdout = as_this_brand(&b.stdout);
            b.stderr = as_this_brand(&b.stderr);
            r.stdout = as_this_brand(&r.stdout);
            r.stderr = as_this_brand(&r.stderr);
        }
        // The shell's Python words some errors by its version; the binary
        // says what the reference Python says.
        b.stdout = python_words(&b.stdout);
        b.stderr = python_words(&b.stderr);
        let r = &r;
        let (mut bl, rl) = (logs[0].clone(), logs[1].clone());
        assert_eq!(
            tools[1], tools[0],
            "{name}: the programs run (rust, then bash)"
        );
        let rt = tools[1].clone();
        println!(
            "== {name}\n{}\n-- bash: {b:?}\n-- rust: {r:?}",
            bl.join("\n----\n").replace('\r', "")
        );
        assert_eq!(b.code, Some(c.code), "{name}: bash's exit: {b:?}");
        assert_eq!(
            bl.len(),
            c.requests,
            "{name}: bash sent {} requests:\n{}",
            bl.len(),
            bl.join("\n----\n")
        );
        if c.compare == Compare::OwnerTokenWithPassport {
            // The credential is the Bearer header over TCP and on the
            // cell socket alike.
            let bearer = |t: &str| format!("Authorization: Bearer {t}\n");
            let sent = |l: &str, t: &str| l.contains(&bearer(t));
            assert!(
                bl.iter().all(|l| sent(l, OWNER)),
                "{name}: bash no longer sends the owner token: {bl:?}"
            );
            assert!(
                rl.iter().all(|l| sent(l, PASSPORT) && !l.contains(OWNER)),
                "{name}: the binary: {rl:?}"
            );
            bl = bl
                .iter()
                .map(|l| l.replace(&bearer(OWNER), &bearer(PASSPORT)))
                .collect();
        }
        assert_eq!(
            rl,
            bl,
            "{name}: the requests differ\n== rust ==\n{}\n== bash ==\n{}",
            rl.join("\n----\n"),
            bl.join("\n----\n")
        );
        if let Compare::Latin1ReaderOutput { literal_fails } = c.compare {
            if literal_fails {
                let last = b.stderr.lines().last().unwrap_or_default();
                assert!(
                    b.code == Some(1)
                        && last.starts_with("UnicodeEncodeError: 'latin-1' codec can't encode "),
                    "{name}: bash no longer fails on its literal: the latin1-reader-output row goes: {b:?}"
                );
                assert_eq!(
                    r.code,
                    Some(0),
                    "{name}: the binary prints the literal: {r:?}"
                );
            } else {
                assert_eq!(
                    r.code, b.code,
                    "{name}: the exit code\nrust: {r:?}\nbash: {b:?}"
                );
            }
            let raw = |side| self.raw(side);
            let (bo, be) = raw(Side::Bash);
            let (ro, re) = raw(Side::Rust);
            // In the brand's names as the text is ([`as_this_brand`]).
            let named = |v: Vec<u8>| -> Vec<u8> {
                if self.brand_words && !handed {
                    as_this_brand(&String::from_utf8_lossy(&v)).into_bytes()
                } else {
                    v
                }
            };
            if bo.is_ascii() && ro.is_ascii() {
                assert_eq!(named(ro), named(bo), "{name}: stdout (ASCII on both sides)");
            }
            if !literal_fails && be.is_ascii() && re.is_ascii() {
                assert_eq!(named(re), named(be), "{name}: stderr (ASCII on both sides)");
            }
            return (outs[1].clone(), rl, handed, rt);
        }
        assert_eq!(
            r.code, b.code,
            "{name}: the exit code\nrust: {r:?}\nbash: {b:?}"
        );
        assert_eq!(
            r.signal, b.signal,
            "{name}: the signal that ended it\nrust: {r:?}\nbash: {b:?}"
        );
        assert_eq!(r.stdout, b.stdout, "{name}: stdout");
        if c.tty.is_some() {
            let (bt, rt) = (self.tty_run(Side::Bash), self.tty_run(Side::Rust));
            assert!(bt.restored, "{name}: bash left the terminal changed");
            // The screens in the brand's names too ([`as_this_brand`]).
            let named = |t: TtyRun| -> TtyRun {
                if self.brand_words && !handed {
                    TtyRun {
                        screen: as_this_brand(&String::from_utf8_lossy(&t.screen)).into_bytes(),
                        restored: t.restored,
                    }
                } else {
                    t
                }
            };
            let (bt, rt) = (named(bt), named(rt));
            assert_eq!(
                String::from_utf8_lossy(&rt.screen),
                String::from_utf8_lossy(&bt.screen),
                "{name}: the screen"
            );
            assert_eq!(rt, bt, "{name}: the screen's bytes and the terminal after");
        }
        if c.compare == Compare::Traceback {
            const HEAD: &str = "Traceback (most recent call last):\n";
            let split = |text: &str, side: &str| -> (String, String) {
                let (before, tb) = text
                    .split_once(HEAD)
                    .unwrap_or_else(|| panic!("{name}: no traceback from {side}: {text:?}"));
                let last = tb.lines().last().unwrap_or_default();
                let class = last.split(':').next().unwrap_or_default().to_string();
                (before.to_string(), class)
            };
            let (before, mut class) = split(&r.stderr, "the binary");
            if older_slice_error(&r.stderr, &b.stderr) {
                class = "TypeError".to_string();
            }
            assert_eq!(
                (as_this_python(&before, &b.stderr), class),
                split(&b.stderr, "bash"),
                "{name}: stderr before the traceback, and its exception\nrust: {}\nbash: {}",
                r.stderr,
                b.stderr
            );
        } else if c.compare == Compare::NulInAnswer {
            let head = format!("{}: line ", shell_cli().display());
            let warning = |l: &str| {
                l.strip_prefix(&head)
                    .is_some_and(|after| after.ends_with(NUL_WARNING))
            };
            let (warned, rest): (Vec<&str>, Vec<&str>) =
                b.stderr.split_inclusive('\n').partition(|l| warning(l));
            assert_eq!(
                warned.len(),
                usize::from(bash_warns_on_nul()),
                "{name}: bash's NUL warning lines (bash warns from 4.4 on): {:?}",
                b.stderr
            );
            assert_eq!(
                r.stderr,
                rest.concat(),
                "{name}: stderr but bash's NUL warning"
            );
            assert!(
                !r.stderr.contains("null byte"),
                "{name}: the binary wrote about the NUL: {:?}",
                r.stderr
            );
        } else if c.compare == Compare::Waited {
            let (bs, bn) = mask_waited(&b.stderr);
            let (rs, rn) = mask_waited(&r.stderr);
            assert_eq!(rs, bs, "{name}: stderr (seconds masked)");
            assert_eq!(rn.len(), bn.len(), "{name}: the waited lines");
            for (x, y) in rn.iter().zip(&bn) {
                assert!(
                    x.abs_diff(*y) <= 1,
                    "{name}: waited {x} s here, {y} s in bash"
                );
            }
        } else if c.compare == Compare::MktempName {
            assert_eq!(
                mask_temp_names(&r.stderr),
                mask_temp_names(&b.stderr),
                "{name}: stderr (mktemp's name masked)"
            );
        } else if c.compare == Compare::CdOptionPrefix {
            let head = format!("{}: line ", shell_cli().display());
            let after = b
                .stderr
                .strip_prefix(&head)
                .and_then(|t| {
                    t.trim_start_matches(|ch: char| ch.is_ascii_digit())
                        .strip_prefix(": ")
                })
                .unwrap_or_else(|| {
                    panic!("{name}: bash's cd error has no line prefix: {:?}", b.stderr)
                });
            assert_eq!(r.stderr, after, "{name}: stderr but bash's line prefix");
            assert!(
                r.stderr.starts_with("cd: -"),
                "{name}: the binary's cd error: {:?}",
                r.stderr
            );
        } else if c.compare == Compare::HomeUnset {
            let head = format!("{}: line ", shell_cli().display());
            let bash_said = b.stderr.strip_prefix(&head).and_then(|t| {
                t.trim_start_matches(|ch: char| ch.is_ascii_digit())
                    .strip_prefix(": ")
            });
            assert_eq!(
                bash_said,
                Some("HOME: unbound variable\n"),
                "{name}: bash's stderr: {:?}",
                b.stderr
            );
            assert_eq!(
                r.stderr,
                format!("{}\n", k5_cli::offline::HOME_UNSET_LINE),
                "{name}: the binary's refusal"
            );
        } else if c.compare == Compare::SetlocaleWarning {
            let locale = c
                .env
                .iter()
                .find(|(k, _)| *k == "LC_ALL")
                .map(|(_, v)| v.as_str())
                .unwrap_or_else(|| panic!("{name}: a setlocale row sets LC_ALL"));
            let line =
                format!("bash: warning: setlocale: LC_ALL: cannot change locale ({locale})\n");
            let n = setlocale_warnings(locale);
            assert!(
                b.stderr.starts_with(&line.repeat(n)),
                "{name}: bash's {n} setlocale line(s): {:?}",
                b.stderr
            );
            assert_eq!(
                r.stderr,
                b.stderr[n * line.len()..],
                "{name}: stderr but bash's setlocale lines"
            );
            assert!(
                !r.stderr.contains("setlocale"),
                "{name}: the binary wrote about the locale"
            );
        } else if let Compare::MktempTried { stem } = c.compare {
            let rust = (r.code, r.stderr.as_str());
            assert!(
                mktemp_tried_same(stem, rust, (b.code, b.stderr.as_str())),
                "{name}: stderr (mktemp's folder apart)\nrust: {:?}\nbash: {:?}",
                r.stderr,
                b.stderr
            );
        } else {
            // A no-answer line's seconds may tick apart on the two sides.
            let mut got = as_this_python(&r.stderr, &b.stderr);
            settle_waited(&mut got, &b.stderr);
            assert_eq!(got, b.stderr, "{name}: stderr");
        }
        (outs[1].clone(), rl, handed, rt)
    }
}

/// The binary's text as the shell's Python words it, where that Python
/// words it otherwise than 3.12, which the binary follows (it has no Python
/// version to copy, as with the timeout's name in
/// urllib_python_parity.rs): `scripts/cli-parity.sh`'s named difference
/// `python-version-error-text`. The version is the one of the `python3` the
/// shell runs, read from it, never guessed.
/// - Before 3.11, "string indices must be integers" ends there (3.11
///   added ", not 'str'").
/// - From 3.13, a JSON trailing comma is "Illegal trailing comma before
///   end of object" (or array), placed at the comma, where 3.12 says
///   "Expecting property name enclosed in double quotes" (or "Expecting
///   value") after it. A line of the binary with 3.12's words takes the
///   shell's line when that one is 3.13's trailing comma and the rest of
///   the two lines is the same; the place can't be worked out from the
///   binary's line alone.
fn as_this_python(rust: &str, bash: &str) -> String {
    let older = as_before_312_warning(&as_before_311(rust));
    if python3_version() < (3, 13) || older == bash {
        return older;
    }
    let r: Vec<&str> = older.split_inclusive('\n').collect();
    let b: Vec<&str> = bash.split_inclusive('\n').collect();
    if r.len() != b.len() {
        return older;
    }
    r.iter()
        .zip(&b)
        .map(|(rl, bl)| {
            match (
                json_error(rl, PY312_TRAILING),
                json_error(bl, PY313_TRAILING),
            ) {
                // The same head and tail: only Python's words and place differ.
                (Some(x), Some(y)) if x == y => (*bl).to_string(),
                _ => (*rl).to_string(),
            }
        })
        .collect()
}

/// `python-version-error-text`'s dict sliced: from 3.12 Python raises
/// KeyError (`KeyError: slice(None, 3, None)`), which the binary follows;
/// before 3.12 slices are unhashable, so the shell's Python raises
/// `TypeError: unhashable type: 'slice'` there. Only then, and only when
/// that is the line the shell's traceback ends with.
fn older_slice_error(rust: &str, bash: &str) -> bool {
    python3_version() < (3, 12)
        && rust
            .lines()
            .last()
            .is_some_and(|l| l.starts_with("KeyError: slice("))
        && bash.lines().last() == Some("TypeError: unhashable type: 'slice'")
}

/// Python 3.12's warning for `utcfromtimestamp`, after `<string>:<n>: `.
const UTC_WARNING: &str = k5_cli::families::remote_session::UTC_WARNING;

/// Before 3.12 `datetime.utcfromtimestamp` is not deprecated, so the
/// shell's Python prints no warning where the binary prints 3.12's
/// (`<string>:<n>: DeprecationWarning: …`, one line): those lines go.
fn as_before_312_warning(text: &str) -> String {
    if python3_version() >= (3, 12) {
        return text.to_string();
    }
    text.split_inclusive('\n')
        .filter(|l| {
            !l.strip_prefix("<string>:")
                .and_then(|r| r.split_once(": "))
                .is_some_and(|(n, w)| {
                    !n.is_empty()
                        && n.bytes().all(|b| b.is_ascii_digit())
                        && w.trim_end_matches('\n') == UTC_WARNING
                })
        })
        .collect()
}

/// What 3.12 says at a JSON trailing comma (after it).
const PY312_TRAILING: &[&str] = &[
    "Expecting property name enclosed in double quotes",
    "Expecting value",
];

/// What 3.13 and later say there (at the comma).
const PY313_TRAILING: &[&str] = &[
    "Illegal trailing comma before end of object",
    "Illegal trailing comma before end of array",
];

/// `line` as `<head><one of msgs>: line <n> column <n> (char <n>)<tail>`:
/// its head and tail.
fn json_error<'a>(line: &'a str, msgs: &[&str]) -> Option<(&'a str, &'a str)> {
    msgs.iter().find_map(|m| {
        let at = line.find(m)?;
        let rest = line[at + m.len()..].strip_prefix(": line ")?;
        let num = |s: &'a str| -> Option<&'a str> {
            let n = s.bytes().take_while(u8::is_ascii_digit).count();
            (n > 0).then(|| &s[n..])
        };
        let rest = num(rest)?.strip_prefix(" column ")?;
        let rest = num(rest)?.strip_prefix(" (char ")?;
        let tail = num(rest)?.strip_prefix(')')?;
        Some((&line[..at], tail))
    })
}

/// Before 3.11, "string indices must be integers" with no ", not '...'".
fn as_before_311(text: &str) -> String {
    const STEM: &str = "string indices must be integers";
    if python3_version() >= (3, 11) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(STEM) {
        let (head, tail) = rest.split_at(at + STEM.len());
        out.push_str(head);
        rest = tail
            .strip_prefix(", not '")
            .and_then(|t| t.find('\'').map(|end| &t[end + 1..]))
            .unwrap_or(tail);
    }
    out.push_str(rest);
    out
}

/// Whether the Codex tab gate's walk of the processes above a call
/// needs `python3` on this host for a row with `env`: a Codex call in a
/// K2 session whose tab marker names its passport's session (the only
/// case the gate walks), where `ps` here doesn't give the chain above
/// this process ([`ps_gives_the_chain`]), on a host other than macOS. The
/// binary then walks with `python3`, as the shell does
/// (`k5_cli::codex_gate::ancestry`); with none it hands the line to the
/// shell. On macOS it walks itself (libproc), with or without `python3`.
pub fn codex_walk_needs_python3(env: &[(&'static str, String)]) -> bool {
    if cfg!(target_os = "macos") {
        return false;
    }
    let lookup = |name: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| OsString::from(v))
    };
    k5_cli::codex_gate::bind_on(&lookup)
        && k5_cli::codex_gate::applies(&lookup)
        && k5_cli::codex_gate::marker_matches(&lookup)
        && !ps_gives_the_chain()
}

/// Whether `ps -axo pid=,ppid=,command=` here exits 0 with every process
/// from this one up to pid 1, as the gate reads it
/// (`k5_cli::codex_gate::ps_chain`). Not where a sandbox refuses `ps`
/// (Codex's own on a Mac, and the macOS test nodes').
pub fn ps_gives_the_chain() -> bool {
    static V: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let Ok(o) = Command::new("ps")
            .args(["-axo", "pid=,ppid=,command="])
            .stdin(Stdio::null())
            .output()
        else {
            return false;
        };
        let mut rows = o.stdout;
        rows.extend_from_slice(&o.stderr);
        let chain = String::from_utf8(rows).ok().and_then(|rows| {
            k5_cli::codex_gate::ps_chain(
                rows.trim_end_matches('\n'),
                &std::process::id().to_string(),
            )
        });
        let complete = o.status.success() && chain.is_some();
        println!("ps here gives the chain above this process: {complete}");
        complete
    })
}

/// The `python3` on `PATH` (the one the shell runs): its major and minor
/// version.
pub fn python3_version() -> (u32, u32) {
    static V: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let o = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import sys; print('%d %d' % sys.version_info[:2])",
            ])
            .output()
            .expect("run python3");
        assert!(o.status.success(), "python3's version: {o:?}");
        let text = String::from_utf8(o.stdout).expect("python3's version is UTF-8");
        let v: Vec<u32> = text
            .split_whitespace()
            .map(|n| n.parse().expect("a number in python3's version"))
            .collect();
        assert_eq!(v.len(), 2, "python3's version: {text:?}");
        (v[0], v[1])
    })
}

/// How bash's warning about a NUL that `$(…)` dropped ends, after
/// `<script>: line <n>`.
const NUL_WARNING: &str = ": warning: command substitution: ignored null byte in input\n";

/// The `bash` the rig runs: its major and minor version.
pub fn bash_version() -> (u32, u32) {
    static V: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *V.get_or_init(|| {
        let o = Command::new("bash")
            .args(["-c", "echo \"${BASH_VERSINFO[0]} ${BASH_VERSINFO[1]}\""])
            .output()
            .expect("run bash");
        assert!(o.status.success(), "bash's version: {o:?}");
        let text = String::from_utf8(o.stdout).expect("bash's version is UTF-8");
        let v: Vec<u32> = text
            .split_whitespace()
            .map(|n| n.parse().expect("a number in bash's version"))
            .collect();
        assert_eq!(v.len(), 2, "bash's version: {text:?}");
        (v[0], v[1])
    })
}

/// Whether the `bash` the rig runs warns when `$(…)` drops a NUL byte:
/// from 4.4 on.
/// How many setlocale lines this machine's bash prints on stderr when it
/// starts with `LC_ALL=<locale>` (one from bash 4 on where the machine
/// lacks the locale, none on macOS's bash 3.2), read from that bash.
pub fn setlocale_warnings(locale: &str) -> usize {
    let o = Command::new("bash")
        .args(["-c", "true"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").expect("PATH"))
        .env("LC_ALL", locale)
        .output()
        .expect("run bash");
    assert!(o.status.success(), "bash -c true: {o:?}");
    let err = String::from_utf8(o.stderr).expect("bash's warning is UTF-8");
    let line = format!("bash: warning: setlocale: LC_ALL: cannot change locale ({locale})\n");
    assert_eq!(
        err,
        line.repeat(err.matches(&line).count()),
        "bash's stderr: {err:?}"
    );
    err.matches(&line).count()
}

/// The environment of a Latin-1 locale this machine has, for both sides:
/// macOS's own `en_US.ISO8859-1`; elsewhere `en_US.ISO-8859-1` made with
/// `localedef` into a folder of this test process's (`LOCPATH`, which
/// glibc's `setlocale` and `newlocale` read).
pub fn latin1_locale() -> Vec<(&'static str, String)> {
    if cfg!(target_os = "macos") {
        return vec![("LC_ALL", "en_US.ISO8859-1".to_string())];
    }
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("k5-locales-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let o = Command::new("localedef")
            .args(["-i", "en_US", "-f", "ISO-8859-1"])
            .arg(dir.join("en_US.ISO-8859-1"))
            .output()
            .expect("run localedef (libc-bin) to make a Latin-1 locale");
        assert!(o.status.success(), "localedef: {o:?}");
        dir
    });
    vec![
        ("LOCPATH", dir.display().to_string()),
        ("LC_ALL", "en_US.ISO-8859-1".to_string()),
    ]
}

/// `c` under a Latin-1 setting outside doc ([`Compare::Latin1ReaderOutput`]).
pub fn latin1_reader(literal_fails: bool, c: Case) -> Case {
    Case {
        compare: Compare::Latin1ReaderOutput { literal_fails },
        ..c
    }
}

/// `c` with `env` added to its own.
pub fn under(env: &[(&'static str, String)], mut c: Case) -> Case {
    c.env.extend(env.iter().cloned());
    c
}

/// The two Latin-1 settings a partner box can have, the same on every
/// machine: `PYTHONIOENCODING=latin-1`, and a Latin-1 locale the machine
/// has ([`latin1_locale`]).
pub fn latin1_settings() -> Vec<(&'static str, Vec<(&'static str, String)>)> {
    vec![
        (
            "PYTHONIOENCODING=latin-1",
            vec![("PYTHONIOENCODING", "latin-1".to_string())],
        ),
        ("a Latin-1 locale", latin1_locale()),
    ]
}

/// The settings that read as the plain run does: a Latin-1 locale this
/// machine lacks (C), `PYTHONUTF8=0` and `PYTHONCOERCECLOCALE=0` in C
/// (coerced, or the UTF-8 mode), and two `PYTHON*` settings that can't
/// change a run's bytes. Each with how it compares.
pub fn plain_settings() -> Vec<(Vec<(&'static str, String)>, Compare)> {
    let one = |k: &'static str, v: &str| vec![(k, v.to_string())];
    vec![
        (one("LC_ALL", "xx_XX.ISO-8859-1"), Compare::SetlocaleWarning),
        (one("LC_CTYPE", "xx_XX.ISO-8859-1"), Compare::Exact),
        (one("LANG", "xx_XX.ISO-8859-1"), Compare::Exact),
        (one("PYTHONUTF8", "0"), Compare::Exact),
        (one("PYTHONCOERCECLOCALE", "0"), Compare::Exact),
        (
            vec![
                ("PYTHONHASHSEED", "0".to_string()),
                ("PYTHONDONTWRITEBYTECODE", "1".to_string()),
            ],
            Compare::Exact,
        ),
    ]
}

/// [`Rig::check`], then each side's bytes against the shell's (Out reads
/// them as UTF-8, so a Latin-1 byte is U+FFFD on both sides alike); with
/// `want`, the shell's bytes are those too.
pub fn check_bytes(rig: &Rig, c: &Case, want: Option<(&[u8], &[u8])>) {
    rig.check(c);
    let mut bash = rig.raw(Side::Bash);
    if c.compare == Compare::SetlocaleWarning {
        let locale = c
            .env
            .iter()
            .find(|(k, _)| *k == "LC_ALL")
            .map(|(_, v)| v.clone())
            .expect("a setlocale row sets LC_ALL");
        let line = format!("bash: warning: setlocale: LC_ALL: cannot change locale ({locale})\n");
        let n = setlocale_warnings(&locale) * line.len();
        assert!(bash.1.len() >= n, "{}: bash's setlocale lines", c.name);
        bash.1.drain(..n);
    }
    if let Some((out, err)) = want {
        assert_eq!(
            (bash.0.as_slice(), bash.1.as_slice()),
            (out, err),
            "{}: the shell's bytes:\n{}\n{}",
            c.name,
            String::from_utf8_lossy(&bash.0),
            String::from_utf8_lossy(&bash.1)
        );
    }
    let sides: &[Side] = if c.no_python3 == NoPython3::AsWith {
        &[Side::Rust, Side::NoPython3]
    } else {
        &[Side::Rust]
    };
    for side in sides {
        assert_eq!(
            rig.raw(*side),
            bash,
            "{}: the binary's bytes ({side:?}) against the shell's",
            c.name
        );
    }
}

/// A secret on stdin that is not ASCII under a locale that is not UTF-8
/// is refused (`scripts/cli-parity.sh`'s named difference
/// `secret-non-ascii-locale`): the binary sends nothing and prints its one
/// line (exit 2), and the secret is nowhere in its output or its
/// requests, with python3 and without; the shell's Python sends other
/// characters than the ones typed, never `secret` as typed. `c`'s stdin
/// holds `secret`; `before` is how many requests the binary sends before
/// it reads the secret (none of them holds it), `bash_requests` how many
/// the shell sends.
pub fn check_secret_refused(
    rig: &Rig,
    c: &Case,
    secret: &str,
    what: &str,
    before: usize,
    bash_requests: usize,
) {
    let name = c.name;
    let typed = k5_cli::out::json::to_string(
        &k5_cli::out::json::Value::Str(secret.into()),
        &k5_cli::out::json::Options::default(),
    )
    .expect("a JSON string");
    let inner = typed.trim_matches('"').to_string();
    let holds = |text: &str| text.contains(secret) || text.contains(&inner);
    let line = format!(
        "Error: this {what} has non-ASCII characters and this terminal's locale isn't UTF-8, so {} can't be sure which characters you typed. Use a UTF-8 locale (for example LANG=C.UTF-8) and try again.\n",
        k2_client::brand::PRODUCT_NAME
    );
    for without in [false, true] {
        let (out, log) = rig.binary(c, without);
        assert_eq!(
            (out.code, out.stdout.as_str(), out.stderr.as_str()),
            (Some(2), "", line.as_str()),
            "{name}: the binary's refusal (no python3: {without})"
        );
        assert_eq!(log.len(), before, "{name}: the binary's requests: {log:?}");
        assert!(
            !log.iter().any(|r| holds(r)),
            "{name}: the binary sent the secret"
        );
        let (o, e) = rig.raw(Side::of(false, without.then(|| rig.path_without_python3())));
        for (what, bytes) in [("stdout", &o), ("stderr", &e)] {
            assert!(
                !holds(&String::from_utf8_lossy(bytes)),
                "{name}: the secret is on the binary's {what}"
            );
        }
    }
    rig.prepare(Side::Bash, c);
    let out = rig.run(true, c);
    let sent = rig.read(Side::Bash, false, name);
    assert_eq!(
        sent.len(),
        bash_requests,
        "{name}: bash's requests: {out:?}"
    );
    let bodies: Vec<String> = sent
        .iter()
        .map(|r| String::from_utf8_lossy(&r.bytes).into_owned())
        .collect();
    assert!(
        bodies.iter().all(|b| !holds(b)),
        "{name}: bash sent the secret as typed: the refusal's reason is gone: {bodies:?}"
    );
}

fn bash_warns_on_nul() -> bool {
    bash_version() >= (4, 4)
}

/// `from`'s files and folders copied into `to` (made first).
pub fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap_or_else(|e| panic!("make {}: {e}", to.display()));
    for entry in std::fs::read_dir(from).unwrap_or_else(|e| panic!("read {}: {e}", from.display()))
    {
        let entry = entry.unwrap_or_else(|e| panic!("read {}: {e}", from.display()));
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst)
                .unwrap_or_else(|e| panic!("copy {} to {}: {e}", src.display(), dst.display()));
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_file(&self.dead_sock);
    }
}

/// Whether `a` and `b` differ only in the seconds of their waited lines
/// (`after <n> s`, `within <n> s`, `(<n> s`), each pair at most one apart.
/// Each side counts whole seconds on its own clock (the binary's elapsed
/// time, bash's `$SECONDS`), so a 0 here can be a 1 there
/// ([`Compare::Waited`] compares a case that way on purpose).
pub fn waited_apart(a: &str, b: &str) -> bool {
    let (sa, na) = mask_waited(a);
    let (sb, nb) = mask_waited(b);
    sa == sb && na.len() == nb.len() && na.iter().zip(&nb).all(|(x, y)| x.abs_diff(*y) <= 1)
}

/// `got` set to `want` when the two differ only in waited seconds
/// ([`waited_apart`]), so a comparison after it shows any other difference
/// whole.
pub fn settle_waited(got: &mut String, want: &str) {
    if got.as_str() != want && waited_apart(got, want) {
        *got = want.to_string();
    }
}

/// `text` with the number in each `within <n> s`, `after <n> s` and `(<n> s`
/// masked, and the numbers.
pub fn mask_waited(text: &str) -> (String, Vec<u64>) {
    let mut out = String::new();
    let mut nums = Vec::new();
    let mut rest = text;
    loop {
        // `within N s`, `after N s`, and the may-have-been-applied line's
        // `(N s)`.
        let next = ["within ", "after ", "("]
            .iter()
            .filter_map(|w| rest.find(w).map(|at| (at, w.len())))
            .min();
        let Some((at, len)) = next else {
            out.push_str(rest);
            return (out, nums);
        };
        let start = at + len;
        out.push_str(&rest[..start]);
        let digits: String = rest[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() && rest[start + digits.len()..].starts_with(" s") {
            nums.push(digits.parse().expect("a whole number of seconds"));
            out.push_str("<n>");
            rest = &rest[start + digits.len()..];
        } else {
            rest = &rest[start..];
        }
    }
}

/// The shell's `User-Agent`s: curl's, and urllib's for the families whose
/// shell side is a `python3` block (`k5_cli::transport::urllib`).
const SHELL_CURL: &str = "User-Agent: curl/";
const SHELL_PYTHON: &str = "User-Agent: Python-urllib/";

/// Who sent `r`: the binary (`true`: `User-Agent: k5/...` and
/// `X-K5-Cli-Via: native`), the shell (`false`: `curl/...` or
/// `Python-urllib/...`, and
/// `fallthrough`), or neither.
fn sent_by(r: &Logged) -> Option<bool> {
    let text = String::from_utf8_lossy(&r.bytes);
    let head = text.split("\r\n\r\n").next().unwrap_or_default();
    let has = |prefix: &str| head.split("\r\n").any(|l| l.starts_with(prefix));
    if has("User-Agent: k5/") && has("X-K5-Cli-Via: native") {
        Some(true)
    } else if (has(SHELL_CURL) || has(SHELL_PYTHON)) && has("X-K5-Cli-Via: fallthrough") {
        Some(false)
    } else {
        None
    }
}

fn sender(by: Option<bool>) -> &'static str {
    match by {
        Some(true) => "the binary",
        Some(false) => "the shell",
        None => "neither side",
    }
}

/// Each request's head, for a failure.
fn heads(log: &[Logged]) -> String {
    log.iter()
        .map(|r| {
            let text = String::from_utf8_lossy(&r.bytes);
            let head = text.split("\r\n\r\n").next().unwrap_or_default();
            format!("[{}] {}", r.channel, head.replace("\r\n", "\n  "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A logged request with the expected differences masked, each counted.
/// `native`: the binary sent it itself.
pub fn normalise(r: &Logged, native: bool, verb: &str, case: &str) -> String {
    let version = k5_cli::embedded::version();
    let text = String::from_utf8(r.bytes.clone())
        .unwrap_or_else(|_| panic!("{case}: a request that is not UTF-8"));
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("{case}: a request with no head: {text:?}"));
    let (mut ua, mut via, mut ver, mut noun) = (0, 0, 0, 0);
    let mut lines: Vec<String> = Vec::new();
    let mut head_lines = head.split("\r\n");
    lines.push(fold_query_escapes(
        head_lines
            .next()
            .unwrap_or_else(|| panic!("{case}: no request line")),
    ));
    let noun_line = format!("X-K5-Cli-Noun: {verb}");
    for line in head_lines {
        let masked = if native {
            if line == format!("User-Agent: k5/{version}") {
                ua += 1;
                Some("User-Agent: <ua>")
            } else if line == format!("X-K5-Cli-Version: {version}") {
                ver += 1;
                continue;
            } else if line == "X-K5-Cli-Via: native" {
                via += 1;
                Some("X-K5-Cli-Via: <via>")
            } else {
                None
            }
        } else if line.starts_with(SHELL_CURL) || line.starts_with(SHELL_PYTHON) {
            ua += 1;
            Some("User-Agent: <ua>")
        } else if line == "X-K5-Cli-Via: fallthrough" {
            via += 1;
            Some("X-K5-Cli-Via: <via>")
        } else if line == noun_line {
            noun += 1;
            continue;
        } else {
            None
        };
        lines.push(
            masked
                .map(str::to_string)
                .unwrap_or_else(|| line.to_string()),
        );
    }
    let side = if native { "native" } else { "the shell" };
    assert_eq!(
        (ua, via, ver, noun),
        (1, 1, usize::from(native), usize::from(!native)),
        "{case} ({side}): the masked lines in {text:?}"
    );
    format!("[{}]\n{}\n\n{body}", r.channel, lines.join("\n"))
}

/// The request line with the hex of each `%XX` escape in its query in
/// upper case (as in `tests/transport_parity.rs`).
pub fn fold_query_escapes(request_line: &str) -> String {
    let Some((before, query)) = request_line.split_once('?') else {
        return request_line.to_string();
    };
    let (query, after) = query
        .rsplit_once(' ')
        .unwrap_or_else(|| panic!("no HTTP version after the query: {request_line:?}"));
    let b = query.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            out.extend_from_slice(&[
                b'%',
                b[i + 1].to_ascii_uppercase(),
                b[i + 2].to_ascii_uppercase(),
            ]);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    format!(
        "{before}?{} {after}",
        String::from_utf8(out).expect("upper-casing ASCII hex keeps UTF-8")
    )
}

pub fn ok(body: &str) -> Reply {
    Reply::Answer(200, body.to_string())
}

pub fn owner_and_port(r: &Rig) {
    r.owner_on_disk();
    r.port_on_disk();
}

pub fn port_only(r: &Rig) {
    r.port_on_disk();
}

pub fn owner_only(r: &Rig) {
    r.owner_on_disk();
}

pub fn nothing(_: &Rig) {}

pub fn healed_on_disk(r: &Rig) {
    r.port_on_disk();
    std::fs::write(r.secrets.join(".k2-passport"), format!("{HEALED}\n")).unwrap();
}

/// A refusal that writes the re-minted passport first.
pub fn heal(rig: &Rig) -> Reply {
    Reply::WriteThen {
        file: rig.secrets.join(".k2-passport"),
        content: format!("{HEALED}\n"),
        status: 403,
        body: REFUSED.to_string(),
    }
}

/// A row with `-h` or `--help` after a bare `--`, as the front routes it:
/// the words after `--` are the command's or the text, so the family
/// answers when the front's help scan stops at `--`
/// ([`k5_cli::front::route`] sends `noun args…` to the family). Where the
/// front still reads a help word anywhere, it hands the line to the shell
/// and both sides are the shell's ([`Compare::Shell`]). Any other row is
/// left as it is.
pub fn as_the_front_routes(noun: &str, c: Case) -> Case {
    let mut after = c.args.iter().skip_while(|w| **w != "--").skip(1);
    if !after.any(|w| matches!(*w, "-h" | "--help")) {
        return c;
    }
    let line: Vec<std::ffi::OsString> = std::iter::once(noun)
        .chain(c.args.iter().copied())
        .map(std::ffi::OsString::from)
        .collect();
    match k5_cli::front::route(&line) {
        k5_cli::front::Route::Family(_) => c,
        _ => Case {
            compare: Compare::Shell,
            ..c
        },
    }
}

/// The passport's settings (the stub's port), and `extra`.
pub fn with_passport(extra: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    [
        ("K2_PORT", PORT.to_string()),
        ("K2_HOOK_TOKEN", PASSPORT.to_string()),
        ("K2_SECRETS_DIR", "{secrets}".to_string()),
    ]
    .into_iter()
    .chain(extra.iter().map(|(k, v)| (*k, v.to_string())))
    .collect()
}

pub fn case(
    name: &'static str,
    args: &'static [&'static str],
    env: &[(&'static str, &str)],
    replies: Vec<Reply>,
    setup: fn(&Rig),
    code: i32,
    requests: usize,
) -> Case {
    Case {
        name,
        args,
        env: env.iter().map(|(k, v)| (*k, v.to_string())).collect(),
        replies,
        setup,
        cwd: None,
        no_tmpdir: false,
        code,
        requests,
        compare: Compare::Exact,
        no_python3: NoPython3::AsWith,
        stdin: None,
        deadline: None,
        tty: None,
    }
}

/// Runs `cmd` in its own process group with `input` on stdin (closed
/// when `None`) and its output read as it comes. When it is still running
/// after `deadline`, its process group is killed and the row fails: `who`
/// names the row and the side.
pub fn run_within(
    cmd: &mut Command,
    input: Option<&'static [u8]>,
    deadline: Duration,
    who: &str,
) -> std::process::Output {
    use std::io::{Read, Write};
    use std::os::unix::process::CommandExt;
    cmd.process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap_or_else(|e| panic!("run {cmd:?}: {e}"));
    let started = Instant::now();
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                p.read_to_end(&mut buf).expect("read a side's output");
            }
            buf
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    if let Some(input) = input {
        let mut pipe = child.stdin.take().expect("its stdin");
        // A side that stops reading early closes the pipe; any other
        // failure to hand it its input is.
        if let Err(e) = pipe.write_all(input) {
            assert_eq!(
                e.kind(),
                std::io::ErrorKind::BrokenPipe,
                "stdin of {cmd:?}: {e}"
            );
        }
    }
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .unwrap_or_else(|e| panic!("wait {cmd:?}: {e}"))
        {
            break status;
        }
        if started.elapsed() >= deadline {
            let group = i32::try_from(child.id()).expect("a pid");
            // SAFETY: a plain kill of the group the child leads.
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
            let _ = child.wait();
            let stdout = out.join().expect("its stdout");
            let stderr = err.join().expect("its stderr");
            panic!(
                "{who} hung: still running after {deadline:?}, so its process group was killed\n\
                 stdout: {}\nstderr: {}",
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    std::process::Output {
        status,
        stdout: out.join().expect("its stdout"),
        stderr: err.join().expect("its stderr"),
    }
}

/// A case's setting as the bytes it names: each `{xNN}` (two hex digits)
/// the one byte NN, so a value need not be UTF-8.
pub fn os_value(v: &str) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i..i + 5)
            .filter(|w| w[0] == b'{' && w[1] == b'x' && w[4] == b'}');
        match hex.and_then(|w| u8::from_str_radix(std::str::from_utf8(&w[2..4]).ok()?, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 5;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    OsString::from_vec(out)
}

/// A new pseudo terminal: the controller (close-on-exec) and the far end
/// (close-on-exec, not made anyone's controlling terminal).
fn open_pty() -> (std::fs::File, std::os::fd::OwnedFd) {
    use std::os::fd::FromRawFd;
    static NAMES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // SAFETY: plain libc calls on descriptors this function owns; the
    // name ptsname returns is copied under a lock before anything else
    // here can call it.
    unsafe {
        let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(m >= 0, "posix_openpt: {}", std::io::Error::last_os_error());
        let controller = std::fs::File::from_raw_fd(m);
        assert_eq!(
            libc::fcntl(m, libc::F_SETFD, libc::FD_CLOEXEC),
            0,
            "FD_CLOEXEC"
        );
        assert_eq!(
            libc::grantpt(m),
            0,
            "grantpt: {}",
            std::io::Error::last_os_error()
        );
        assert_eq!(
            libc::unlockpt(m),
            0,
            "unlockpt: {}",
            std::io::Error::last_os_error()
        );
        let name = {
            let _held = NAMES.lock().expect("the ptsname lock");
            let p = libc::ptsname(m);
            assert!(!p.is_null(), "ptsname: {}", std::io::Error::last_os_error());
            std::ffi::CStr::from_ptr(p).to_owned()
        };
        let s = libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        );
        assert!(s >= 0, "open {name:?}: {}", std::io::Error::last_os_error());
        (controller, std::os::fd::OwnedFd::from_raw_fd(s))
    }
}

/// The terminal's settings as they can be compared: the four flag words
/// and the control characters.
fn tty_settings(fd: i32) -> Vec<u64> {
    let mut t = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: tcgetattr fills it when it returns 0.
    assert_eq!(
        unsafe { libc::tcgetattr(fd, t.as_mut_ptr()) },
        0,
        "tcgetattr: {}",
        std::io::Error::last_os_error()
    );
    let t = unsafe { t.assume_init() };
    let mut v = vec![
        u64::from(t.c_iflag),
        u64::from(t.c_oflag),
        u64::from(t.c_cflag),
        u64::from(t.c_lflag),
    ];
    v.extend(t.c_cc.iter().map(|c| u64::from(*c)));
    v
}

/// What a reader thread has read so far.
type Shared = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// Reads `from` to its end into a [`Shared`] buffer, on its own thread
/// (an error is the end: a terminal's controller reads EIO once no one
/// holds its far end).
fn read_into(from: Option<Box<dyn std::io::Read + Send>>) -> (Shared, std::thread::JoinHandle<()>) {
    use std::io::Read;
    let buf: Shared = Default::default();
    let to = buf.clone();
    let t = std::thread::spawn(move || {
        let Some(mut from) = from else { return };
        let mut chunk = [0u8; 4096];
        loop {
            match from.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => to
                    .lock()
                    .expect("a reader's buffer")
                    .extend_from_slice(&chunk[..n]),
            }
        }
    });
    (buf, t)
}

/// [`run_within`] at a terminal ([`Tty`]): stdin (and stdout when
/// `tty.stdout`) the far end of a new pseudo terminal, in a session of
/// its own, the steps played while it runs. Its stdout is the screen
/// when stdout is the terminal. A wait that sees nothing before
/// `deadline`, or a side still running then, fails the row (its whole
/// process group killed).
pub fn run_at_tty(
    cmd: &mut Command,
    tty: &Tty,
    deadline: Duration,
    who: &str,
) -> (std::process::Output, TtyRun) {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (controller, far) = open_pty();
    let before = tty_settings(controller.as_raw_fd());
    let fd = far.as_raw_fd();
    let both = tty.stdout;
    cmd.stdin(Stdio::null())
        .stdout(if both { Stdio::null() } else { Stdio::piped() })
        .stderr(Stdio::piped());
    // SAFETY: setsid and dup2 only, between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0 || libc::dup2(fd, 0) < 0 || (both && libc::dup2(fd, 1) < 0) {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().unwrap_or_else(|e| panic!("run {cmd:?}: {e}"));
    // Only the side holds the far end now: the screen's reader ends when
    // it and its children are gone.
    drop(far);
    let started = Instant::now();
    let group = i32::try_from(child.id()).expect("a pid");
    let kill = || {
        // SAFETY: a plain kill of the group the child leads.
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    };
    let (err, err_t) = read_into(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let (out, out_t) = read_into(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    );
    let screen_from: Box<dyn std::io::Read + Send> = Box::new(
        controller
            .try_clone()
            .expect("a second controller descriptor"),
    );
    let (screen, screen_t) = read_into(Some(screen_from));
    let mut keys = controller
        .try_clone()
        .expect("a third controller descriptor");
    let (mut err_at, mut screen_at) = (0usize, 0usize);
    // Where `want` shows in `buf` after `at`: the end of it.
    let find = |buf: &Shared, at: usize, want: &str| -> Option<usize> {
        let seen = buf.lock().expect("a reader's buffer");
        seen[at..]
            .windows(want.len())
            .position(|w| w == want.as_bytes())
            .map(|i| at + i + want.len())
    };
    for step in tty.steps {
        let (on_err, on_screen, want) = match step {
            TtyStep::Err(w) => (true, false, *w),
            TtyStep::Screen(w) => (false, true, *w),
            TtyStep::Either(w) => (true, true, *w),
            TtyStep::Type(bytes) => {
                keys.write_all(bytes)
                    .unwrap_or_else(|e| panic!("{who}: type at the terminal: {e}"));
                continue;
            }
            TtyStep::Signal(sig) => {
                // SAFETY: a plain kill of the group the child leads.
                unsafe {
                    libc::killpg(group, *sig);
                }
                continue;
            }
        };
        let mut last_look = false;
        loop {
            if let Some(end) = on_err.then(|| find(&err, err_at, want)).flatten() {
                err_at = end;
                break;
            }
            if let Some(end) = on_screen.then(|| find(&screen, screen_at, want)).flatten() {
                screen_at = end;
                break;
            }
            let gone = child.try_wait().ok().flatten().is_some();
            if gone || started.elapsed() >= deadline {
                // One more look: the last bytes may have just come.
                if !last_look {
                    last_look = true;
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                kill();
                let _ = child.wait();
                panic!(
                    "{who}: never saw {want:?} ({})\nstderr: {}\nscreen: {}",
                    if gone { "it ended" } else { "time is up" },
                    String::from_utf8_lossy(&err.lock().expect("stderr").clone()),
                    String::from_utf8_lossy(&screen.lock().expect("the screen").clone())
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .unwrap_or_else(|e| panic!("wait {cmd:?}: {e}"))
        {
            break status;
        }
        if started.elapsed() >= deadline {
            kill();
            let _ = child.wait();
            panic!(
                "{who} hung at the terminal: still running after {deadline:?}, so its process group was killed\nstderr: {}\nscreen: {}",
                String::from_utf8_lossy(&err.lock().expect("stderr").clone()),
                String::from_utf8_lossy(&screen.lock().expect("the screen").clone())
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    err_t.join().expect("its stderr");
    out_t.join().expect("its stdout");
    // The screen's reader ends once nothing holds the far end; a child
    // left running in the background would hold it, so it gets 3 s.
    let waited = Instant::now();
    while !screen_t.is_finished() && waited.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let shown = screen.lock().expect("the screen").clone();
    let after = tty_settings(controller.as_raw_fd());
    let stdout = if both {
        shown.clone()
    } else {
        out.lock().expect("stdout").clone()
    };
    let stderr = err.lock().expect("stderr").clone();
    (
        std::process::Output {
            status,
            stdout,
            stderr,
        },
        TtyRun {
            screen: shown,
            restored: before == after,
        },
    )
}

/// A port nothing listens on, and no stub can be given
/// ([`super::stub::dead_port`]).
pub fn dead_port() -> String {
    super::stub::dead_port().to_string()
}

/// A symlink to the workspace folder, for a PWD through a link.
pub fn link_to_proj(rig: &Rig) -> PathBuf {
    let link = rig.dir.join("link");
    if !link.exists() {
        std::os::unix::fs::symlink(&rig.proj, &link).unwrap();
    }
    link
}

//! Handing a verb to the shell CLI.
//!
//! A build of a brand with no shell CLI ([`k2_client::brand::CLI_NO_BASH`])
//! carries no copy ([`embedded`] is `None`) and hands nothing over: every
//! hand-off is refused first, before Python 3, the bash, the bundled copy,
//! the K2 home or the cache are looked at, and nothing is written. One
//! line on stderr says the command line is not built into the program and
//! that this build has no shell CLI to run it, and the front exits 70
//! ([`FrontError::NoShellCli`]). By the native bar's ceiling that can only
//! be a defect of the build. The rest of this page is a build that
//! carries the shell CLI.
//!
//! A verb the front doesn't handle runs in the shell CLI, with the
//! arguments exactly as they came (never re-encoded or rewritten) and two
//! variables added ([`fallthrough_env`]); nothing else changes, and the
//! shell finds its passport and token itself. The name the front was
//! called by is not one of them: the shell reads no name.
//!
//! Which copy of the script runs, first that applies:
//!
//! 1. The bundled copy, when the binary sits in a packaged macOS app:
//!    `cli_install`'s layout, `<X>.app/Contents/Resources/_up_/cli/k2` for
//!    an executable in `<X>.app/Contents/MacOS/`. It counts only when its
//!    BLAKE3 is this build's. Nowhere else does the layout name a copy,
//!    so elsewhere there is none.
//! 2. The cache, `<K2 home>/run/cli/k2-<first 12 of the BLAKE3>.sh`
//!    (folder 0700, file 0755). It is hashed again before every use and
//!    replaced when it doesn't match. On Unix the folder and the file are
//!    used only as their open handles say (`fstat`, never a path,
//!    [`cached_in`]): this user's folder is made 0700 on its handle when
//!    it is more open, and a file of this user's that others may write is
//!    replaced by a new one; another user's folder or file, or a link
//!    where the folder goes, is never used or touched, and the hand-off
//!    goes on to 4 without a word.
//! 3. Otherwise the copy packed into the binary is written to the cache
//!    (to a temporary name in the same folder, then renamed) and runs
//!    from there.
//!
//! When the system refuses the K2 home's cache (a fenced agent session:
//! its fence keeps `~/.k2` closed, so the folder can't be made or the
//! file written, EACCES or EPERM; a read-only file system; no K2 home can
//! be found; or a cache folder or file another user owns or others may
//! write), the hand-off never fails for it
//! ([`refused_by_system`]; a file where the cache folder goes is still
//! the one-line error):
//!
//! 4. The same cache in the session's own temporary folder,
//!    `$TMPDIR/k5-cli/` ([`TMP_CACHE_DIR`]), when `TMPDIR` is an absolute
//!    path: a fence gives each session a private one it may write. Any
//!    `TMPDIR` is taken, so the same handle checks decide (the folder
//!    0700 and the file 0600, both this user's); anything there that
//!    fails them is never used, and it is 5.
//! 5. Otherwise, on Unix, no file at all: the packed copy, checked, is fed
//!    to bash through a pipe ([`in_memory`]), and bash runs `/dev/fd/N`,
//!    the pipe's reading end, with the same arguments, stdin and
//!    environment. A fence can't close a pipe. It is slower (bash reads
//!    a script it can't seek a byte at a time: about 2 s for the whole
//!    CLI), so it is only the last resort. The fence is never loosened
//!    for any of this.
//!
//! The check is BLAKE3 ([`embedded::SCRIPT_BLAKE3`], from `build.rs`):
//! the whole file, every run. Nothing outside the binary reads that
//! digest or the cache file's name.
//!
//! A copy that doesn't match is never run. The copy is opened once, and
//! the open file is both what is hashed and what bash reads: bash runs
//! `/dev/fd/N`, a descriptor of that open file, so a file swapped in at
//! the path after the check is not what runs.
//!
//! The bash: `/bin/bash` on macOS; elsewhere on Unix the first of
//! `/bin/bash` and `/usr/bin/bash` that is there.
//!
//! What the shell needs must be there, or nothing is handed over: one
//! plain line on stderr names what is missing and how to get it, and the
//! front exits with a code of its own for it: Python 3
//! ([`crate::python`]: none on `PATH`, or only macOS's stand-in), exit 69
//! ([`FrontError::NoPython`]). Which verbs need it can't be told before
//! they run, and one that sends its request first and reads the answer
//! with Python would act and then fail, so every hand-off checks, before
//! bash starts or the cache is written.
//!
//! On Windows our own brands (k2, k5) hand over to Git Bash, as `k2.cmd`
//! does (the rule: our brand keeps the bash fallback until 1.0.0; a
//! white-label brand never carries bash). Git Bash is looked for where
//! `k2.cmd` looks ([`k2_client::win_cli::find_git_bash`]), never a bare
//! `bash` from PATH (that is WSL). The copy is the cache above (2 and 3;
//! no bundled copy is read there), and it is held open, hashed, with
//! writing and deleting shared with no one, for as long as bash runs:
//! bash opens it by its path, so nothing can be swapped in at that path
//! meanwhile. No Python 3 check is made first: the shell's prelude finds
//! one itself, as under `k2.cmd`. The front waits for bash and exits with
//! its code; a Ctrl+C reaches bash, and the front only waits. With no Git
//! Bash the line says Git for Windows is needed, exit 9009
//! ([`FrontError::NoGitBash`]). A brand with no shell CLI
//! ([`SHELL_ON_WINDOWS`] false) never looks for one: one plain line says
//! the command is not built into k5 for Windows yet, exit 9009
//! ([`FrontError::NotOnWindows`]).
//!
//! On Unix the front becomes bash (`exec`): the process id, the terminal,
//! signals and the process ancestry the passport check walks are bash's
//! own, and so is the exit code. bash's `$0` is `/dev/fd/N`, which says
//! nothing about the folder, so the front passes in `K5_CLI_SCRIPT_DIR`
//! the folder where an install keeps the files shipped beside the CLI
//! ([`script_dir_for`]). The shell closes N first thing, so the commands
//! it starts don't inherit it; bash reads the script through its own
//! descriptor.

use crate::called_as::{fallthrough_env, SCRIPT_DIR_VAR, SHELL_HOME_VAR};
use crate::embedded;
use crate::exit::Exit;
use crate::home::HomeError;
use crate::trace;
use flate2::read::GzDecoder;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A packed copy of the shell CLI: gzip bytes, and the BLAKE3 (lowercase
/// hex) of what they unpack to.
#[derive(Debug, Clone, Copy)]
pub struct Packed<'a> {
    pub gz: &'a [u8],
    pub blake3: &'a str,
}

/// The copy this binary carries; `None` in a build with no shell CLI.
pub fn embedded() -> Option<Packed<'static>> {
    Some(Packed {
        gz: embedded::SCRIPT_GZ?,
        blake3: embedded::SCRIPT_BLAKE3?,
    })
}

impl Packed<'_> {
    /// The cache file's name: `k2-<first 12 of the BLAKE3>.sh`.
    pub fn cache_name(&self) -> String {
        format!("k2-{}.sh", &self.blake3[..12])
    }

    /// The script, unpacked, when it matches its BLAKE3.
    pub fn unpack(&self) -> Result<Vec<u8>, FrontError> {
        let mut out = Vec::new();
        GzDecoder::new(self.gz)
            .read_to_end(&mut out)
            .map_err(|e| FrontError::Packed(e.to_string()))?;
        let got = blake3_hex(&out);
        if got != self.blake3 {
            return Err(FrontError::Packed(format!(
                "it unpacks to BLAKE3 {got}, not {}",
                self.blake3
            )));
        }
        Ok(out)
    }
}

/// The BLAKE3 of `bytes`, in lowercase hex.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The copy of the shell CLI that runs: its path, and the file opened at
/// that path whose bytes were hashed, wound back to the start. The open
/// file is what bash reads on Unix ([`inheritable_copy`]).
#[derive(Debug)]
pub struct Script {
    pub path: PathBuf,
    pub file: fs::File,
}

/// `path` opened, when it is a file whose BLAKE3 is `want`, wound back to
/// the start. With `follow_links` false a link is no match (on Unix it is
/// not even opened: `O_NOFOLLOW`). What is hashed is the open file, so it
/// is the same bytes whatever is put at `path` afterwards.
fn open_matching(path: &Path, want: &str, follow_links: bool) -> Option<fs::File> {
    // Looked at before opening, so a folder or a pipe is never opened.
    let meta = if follow_links {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    if !meta.ok()?.is_file() {
        return None;
    }
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if !follow_links {
            opts.custom_flags(libc::O_NOFOLLOW);
        }
    }
    // Windows: no one may write or delete (or rename) the file while it
    // is open, so the bytes hashed are the bytes bash later opens by path
    // ([`run`]); and without `follow_links` a link is opened as itself,
    // which `is_file` below then refuses.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
        opts.share_mode(FILE_SHARE_READ);
        if !follow_links {
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
    }
    let mut file = opts.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    trace::mark("open copy");
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(&mut file).ok()?;
    let matches = hasher.finalize().to_hex().as_str() == want;
    trace::mark("hash copy");
    if !matches {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    Some(file)
}

/// The front's own failures. Each is one line on stderr and exit 1;
/// no Python 3 is exit 69, a command not built into k5 for Windows is
/// exit 9009, a build with no shell CLI is exit 70, and a home on hold is
/// exit 77.
#[derive(Debug)]
pub enum FrontError {
    /// Brand k5: this home is on hold (a switch to K5 still pending, or
    /// K2's home here with nothing chosen,
    /// `k2_client::k5_bridge::home_choice::command_line_hold_in`). Nothing
    /// is handed to the shell and nothing is written; the line is the one
    /// brand k5's shell CLI says in the same state.
    HomeHeld { line: &'static str },
    /// The K2 home can't be found, so the cache has nowhere to go.
    Home(HomeError),
    /// The cache folder or file can't be made.
    Cache { path: PathBuf, err: io::Error },
    /// The cache file was written but doesn't read back as this build's.
    CacheMismatch { path: PathBuf },
    /// The packed copy doesn't unpack to its BLAKE3: a broken build.
    Packed(String),
    /// No bash in any of the places looked in.
    NoBash { looked: Vec<PathBuf> },
    /// macOS or Linux: no Python 3 for the shell. Carries the verb.
    NoPython { noun: String },
    /// Windows, a brand with no shell CLI: a command the binary doesn't
    /// answer itself, which is never handed to a bash there. Carries the
    /// verb.
    NotOnWindows { noun: String },
    /// This build carries no shell CLI ([`k2_client::brand::CLI_NO_BASH`]),
    /// so a command line the binary doesn't answer has nothing to run it.
    /// Carries the verb.
    NoShellCli { noun: String },
    /// An isolated agent session's passport call ([`identity_hand_off`])
    /// in a build that carries no shell CLI: only the shell sends it over
    /// the session socket, so it is refused, never sent another way.
    /// Carries the verb.
    IsolatedNoShell { noun: String },
    /// Windows: the shell CLI would run the command, and there is no Git
    /// Bash. Carries the verb.
    NoGitBash { noun: String },
    /// bash could not be started.
    Run { bash: PathBuf, err: io::Error },
}

impl FrontError {
    /// The exit.
    pub fn exit(&self) -> Exit {
        match self {
            FrontError::NoPython { .. } => Exit::NoPython,
            FrontError::NotOnWindows { .. } | FrontError::NoGitBash { .. } => Exit::NotOnWindows,
            FrontError::NoShellCli { .. } | FrontError::IsolatedNoShell { .. } => Exit::NoShellCli,
            FrontError::HomeHeld { .. } => Exit::HomeIsK5s,
            _ => Exit::Error,
        }
    }

    /// The exit code.
    pub fn exit_code(&self) -> i32 {
        self.exit().code()
    }

    /// The line printed on stderr. It starts with the command's own name
    /// (the brand's, [`k2_client::brand::CLI_NAME`]), whichever name the
    /// front was called by; the Python and Windows lines spell `k5`.
    pub fn line(&self) -> String {
        match self {
            FrontError::NoPython { .. }
            | FrontError::NotOnWindows { .. }
            | FrontError::NoGitBash { .. }
            | FrontError::NoShellCli { .. }
            | FrontError::IsolatedNoShell { .. }
            | FrontError::HomeHeld { .. } => self.to_string(),
            _ => format!("{}: {self}", k2_client::brand::CLI_NAME),
        }
    }
}

impl fmt::Display for FrontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrontError::Home(e) => write!(f, "can't find where to keep the shell CLI: {e}"),
            FrontError::Cache { path, err } => write!(f, "can't write the shell CLI to {}: {err}", path.display()),
            FrontError::CacheMismatch { path } => {
                write!(f, "the shell CLI written to {} doesn't match this build", path.display())
            }
            FrontError::Packed(why) => write!(f, "this build's copy of the shell CLI is broken: {why}"),
            FrontError::NoBash { looked } => {
                let looked: Vec<String> = looked.iter().map(|p| p.display().to_string()).collect();
                write!(f, "no bash to run the shell CLI (looked for {})", looked.join(", "))
            }
            FrontError::NoPython { noun } => write!(
                f,
                "k5 {noun}: this command is not built into k5 yet and needs Python 3. {}, then open a new terminal.",
                python_how(cfg!(target_os = "macos"))
            ),
            FrontError::NotOnWindows { noun } => f.write_str(&not_on_windows_line(noun)),
            FrontError::NoShellCli { noun } => write!(
                f,
                "{name} {noun}: this command line is not built into this program, and this build has no shell CLI to run it. Report it: {name} send-feedback",
                name = k2_client::brand::CLI_NAME
            ),
            FrontError::IsolatedNoShell { noun } => write!(
                f,
                "{} {noun}: this command isn't available inside an isolated agent session yet",
                k2_client::brand::CLI_NAME
            ),
            FrontError::NoGitBash { noun } => f.write_str(&no_git_bash_line(noun)),
            FrontError::Run { bash, err } => write!(f, "can't run {}: {err}", bash.display()),
            FrontError::HomeHeld { line } => f.write_str(line),
        }
    }
}

impl std::error::Error for FrontError {}

/// [`FrontError::NotOnWindows`]'s line for the verb `noun`.
pub fn not_on_windows_line(noun: &str) -> String {
    format!(
        "k5 {noun}: this command is not built into k5 for Windows yet. k5 never hands a command to bash on Windows; run this one on a Mac or Linux machine for now."
    )
}

/// [`FrontError::NoGitBash`]'s line for the verb `noun`: what `k2.cmd`
/// says ([`k2_client::win_cli::GIT_BASH_NEEDED`]), after the verb.
pub fn no_git_bash_line(noun: &str) -> String {
    format!(
        "k5 {noun}: this command is not built into k5 for Windows yet and runs in the shell CLI. {}",
        k2_client::win_cli::GIT_BASH_NEEDED
    )
}

/// Whether this build hands a command to Git Bash on Windows: true for
/// our own brands, which carry the shell CLI. A brand with `cli.no_bash`
/// carries none and never hands over ([`run_windows`] refuses with
/// [`FrontError::NoShellCli`] first, as [`prepare`] does on Unix).
pub const SHELL_ON_WINDOWS: bool = !k2_client::brand::CLI_NO_BASH;

/// The Git Bash a Windows hand-off runs, or the refusal: with
/// `shell_allowed` false (a brand with no shell CLI) none is looked for
/// and the line is [`FrontError::NotOnWindows`]; else the first `find`
/// gives, or [`FrontError::NoGitBash`].
pub fn windows_bash(
    shell_allowed: bool,
    noun: String,
    find: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, FrontError> {
    if !shell_allowed {
        return Err(FrontError::NotOnWindows { noun });
    }
    find().ok_or(FrontError::NoGitBash { noun })
}

/// The folder [`SCRIPT_DIR_VAR`] names on Windows for an executable at
/// `exe`: an install keeps the CLI's files in `cli` beside the `bin`
/// folder the commands are in (`%LOCALAPPDATA%\K2\bin\k2.exe` has
/// `%LOCALAPPDATA%\K2\cli`), so that `cli` folder when `exe` is in a
/// folder named `bin` and it is there (`is_dir`); else the exe's own
/// folder.
pub fn windows_script_dir_for(exe: &Path, is_dir: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let in_bin = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin"));
    if in_bin {
        if let Some(cli) = dir.parent().map(|p| p.join("cli")).filter(|p| is_dir(p)) {
            return Some(cli);
        }
    }
    Some(dir.to_path_buf())
}

/// How to get Python 3, on macOS (`macos`) or Linux.
pub fn python_how(macos: bool) -> &'static str {
    if macos {
        "Install Apple's command line tools (xcode-select --install)"
    } else {
        "Install it with your system's package manager (python3)"
    }
}

/// The verb as the shell reads it: the first argument, `help` when there
/// is none or it is empty (`${1:-help}`).
pub fn noun(args: &[OsString]) -> String {
    match args.first() {
        Some(a) if !a.is_empty() => a.to_string_lossy().into_owned(),
        _ => "help".to_string(),
    }
}

/// The cache folder under the K2 home: `run/cli`.
pub fn cache_dir(k2_home: &Path) -> PathBuf {
    k2_home.join("run").join("cli")
}

/// The script to run, open: the bundled copy when it is this build's
/// (links followed), else the cache under the K2 home ([`cached`]). The
/// home is looked up only when the bundled copy doesn't do.
pub fn script(
    packed: &Packed<'_>,
    bundled: Option<&Path>,
    k2_home: impl FnOnce() -> Result<PathBuf, HomeError>,
) -> Result<Script, FrontError> {
    if let Some(copy) = bundled {
        if let Some(file) = open_matching(copy, packed.blake3, true) {
            return Ok(Script {
                path: copy.to_path_buf(),
                file,
            });
        }
    }
    let home = k2_home().map_err(FrontError::Home)?;
    trace::mark("home");
    cached(packed, &cache_dir(&home))
}

/// The cache folder's name in the session's temporary folder, the
/// second place the copy may be kept ([`script_somewhere`]).
pub const TMP_CACHE_DIR: &str = "k5-cli";

/// `TMPDIR`, when it is an absolute path: where a fenced session may
/// write (the agent fence gives each session a private one).
pub fn tmp_dir_here() -> Option<PathBuf> {
    std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

/// Whether the K2 home's cache failed because the system refuses it (no
/// K2 home, or permission denied or a read-only file system: a fenced
/// session's `~/.k2` answers EACCES, macOS's sandbox EPERM), so the copy
/// may run from somewhere else. Anything else stays the error it is: a
/// file where the cache folder goes, or a copy that doesn't read back as
/// written, is a broken or tampered home, said in one line.
pub fn refused_by_system(e: &FrontError) -> bool {
    match e {
        FrontError::Home(_) => true,
        FrontError::Cache { err, .. } => matches!(
            err.kind(),
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
        ),
        _ => false,
    }
}

/// [`script`], and when the system refuses the K2 home's cache
/// ([`refused_by_system`]) the cache in `tmp_dir`'s [`TMP_CACHE_DIR`],
/// then (Unix) the copy fed to bash from memory ([`in_memory`]). Only when
/// none of them can be had is it the first error. Any other error is
/// returned as it is.
pub fn script_somewhere(
    packed: &Packed<'_>,
    bundled: Option<&Path>,
    k2_home: impl FnOnce() -> Result<PathBuf, HomeError>,
    tmp_dir: impl FnOnce() -> Option<PathBuf>,
) -> Result<Script, FrontError> {
    let first = match script(packed, bundled, k2_home) {
        Ok(s) => return Ok(s),
        Err(e) if refused_by_system(&e) => e,
        Err(e) => return Err(e),
    };
    trace::mark("home cache refused");
    if let Some(tmp) = tmp_dir().filter(|t| t.is_absolute()) {
        match cached_in(packed, &tmp.join(TMP_CACHE_DIR), TMP_CACHE_MODE) {
            Ok(s) => {
                trace::mark("tmp cache");
                return Ok(s);
            }
            Err(_) => trace::mark("tmp cache refused"),
        }
    }
    #[cfg(unix)]
    {
        match in_memory(packed) {
            Ok(s) => {
                trace::mark("in memory");
                Ok(s)
            }
            Err(e @ FrontError::Packed(_)) => Err(e),
            Err(_) => Err(first),
        }
    }
    #[cfg(not(unix))]
    Err(first)
}

/// The packed copy, unpacked and checked against its BLAKE3, as a file
/// bash reads with no file on disk: the reading end of a pipe (close on
/// exec, as every descriptor the front opens; [`inheritable_copy`] makes
/// bash's). A writer process forked here feeds it the whole script and
/// exits; it holds nothing else open of the caller's (stdin, stdout and
/// stderr are closed in it), and when bash stops reading early the
/// writer's next write fails and it exits. The path is `/dev/fd/<N>` of
/// the front's own descriptor, for messages only.
#[cfg(unix)]
pub fn in_memory(packed: &Packed<'_>) -> Result<Script, FrontError> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let bytes = packed.unpack()?;
    let fail = |err: io::Error| FrontError::Cache {
        path: PathBuf::from("a pipe"),
        err,
    };
    let mut fds: [libc::c_int; 2] = [0; 2];
    // SAFETY: pipe() fills the two-int array it is given.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(fail(io::Error::last_os_error()));
    }
    // SAFETY: both were just made by pipe() and nothing else owns them.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [read.as_raw_fd(), write.as_raw_fd()] {
        // SAFETY: F_SETFD on a descriptor held open above; integers only.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(fail(io::Error::last_os_error()));
        }
    }
    // SAFETY: the child calls only close, write and _exit (all
    // async-signal-safe) on memory allocated before the fork, so it is
    // sound even when the front has other threads.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(fail(io::Error::last_os_error()));
    }
    if pid == 0 {
        // The writer. A reader gone early ends it: SIGPIPE, or EPIPE
        // where SIGPIPE is ignored (then it exits here).
        // SAFETY: plain descriptor calls on integers this process holds,
        // and a write from a live slice; `_exit` never returns.
        unsafe {
            libc::close(read.as_raw_fd());
            for fd in 0..3 {
                libc::close(fd);
            }
            let w = write.as_raw_fd();
            let mut at = 0usize;
            while at < bytes.len() {
                let n = libc::write(w, bytes[at..].as_ptr().cast(), bytes.len() - at);
                if n < 0 {
                    if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    libc::_exit(1);
                }
                at += n.unsigned_abs();
            }
            libc::_exit(0);
        }
    }
    // The front keeps only the reading end: bash sees the end of the
    // script when the writer is done.
    drop(write);
    drop(bytes);
    trace::mark("fork the pipe's writer");
    let path = PathBuf::from(format!("/dev/fd/{}", read.as_raw_fd()));
    Ok(Script {
        path,
        file: fs::File::from(read),
    })
}

/// The mode of the K2 home's cache file ([`cached`]): bash reads it
/// through `/dev/fd/N`, so no one but its owner ever needs to write it.
pub const HOME_CACHE_MODE: u32 = 0o755;
/// The mode of the copy kept in the session's temporary folder
/// ([`TMP_CACHE_DIR`]): its owner's only.
pub const TMP_CACHE_MODE: u32 = 0o600;

/// The cache copy in `dir`, made private first, open. A plain file whose
/// BLAKE3 is this build's is kept; anything else (missing, changed, a
/// link, a folder) is replaced from the packed copy, which is checked
/// before it is written and read back after. On Unix the folder and the
/// file are trusted only as their open handles say ([`cached_in`]).
pub fn cached(packed: &Packed<'_>, dir: &Path) -> Result<Script, FrontError> {
    cached_in(packed, dir, HOME_CACHE_MODE)
}

/// [`cached`], a new copy written with `file_mode`.
///
/// Unix: every check is on an open handle, never a path. The folder is
/// opened (no link followed) and kept only when `fstat` says it is a
/// folder owned by this process's effective user; when it is more open
/// than 0700 it is made 0700 on the handle and looked at again. The file
/// is opened in that folder's handle (`openat`, no link followed) and
/// reused only when `fstat` says it is a plain file of this user's that
/// no one else may write, and its bytes are this build's; one of this
/// user's that others may write is replaced by a new file (someone may
/// hold it open), never made private in place. A folder or file owned by
/// another user, or a link where the folder goes, is never used and never
/// touched: the answer is a permission refusal ([`refused_by_system`]),
/// so the hand-off goes on to the next place, the last one being the
/// checked pipe ([`in_memory`]); nothing is printed. A new copy is
/// written with an explicit mode (whatever the umask) and renamed inside
/// the folder's handle.
pub fn cached_in(packed: &Packed<'_>, dir: &Path, file_mode: u32) -> Result<Script, FrontError> {
    #[cfg(unix)]
    {
        let folder = private_dir(dir)?;
        trace::mark("cache folder");
        let name = packed.cache_name();
        let path = dir.join(&name);
        match open_trusted_at(&folder, &name, packed.blake3) {
            Found::Reuse(file) => return Ok(Script { path, file }),
            Found::Untrusted(why) => {
                return Err(FrontError::Cache {
                    path,
                    err: io::Error::new(io::ErrorKind::PermissionDenied, why),
                })
            }
            Found::Replace => {}
        }
        let bytes = packed.unpack()?;
        write_replacing_at(&folder, &name, &bytes, file_mode).map_err(|err| FrontError::Cache {
            path: path.clone(),
            err,
        })?;
        trace::mark("unpack and write the cache");
        match open_trusted_at(&folder, &name, packed.blake3) {
            Found::Reuse(file) => Ok(Script { path, file }),
            _ => Err(FrontError::CacheMismatch { path }),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = file_mode;
        private_dir(dir)?;
        trace::mark("cache folder");
        let path = dir.join(packed.cache_name());
        if let Some(file) = open_matching(&path, packed.blake3, false) {
            return Ok(Script { path, file });
        }
        let bytes = packed.unpack()?;
        write_replacing(dir, &path, &bytes).map_err(|err| FrontError::Cache {
            path: path.clone(),
            err,
        })?;
        trace::mark("unpack and write the cache");
        match open_matching(&path, packed.blake3, false) {
            Some(file) => Ok(Script { path, file }),
            None => Err(FrontError::CacheMismatch { path }),
        }
    }
}

/// What an open cache file is ([`open_trusted_at`]).
#[cfg(unix)]
enum Found {
    /// A plain file of this user's, writable by no one else, holding this
    /// build's bytes: open, wound back to the start.
    Reuse(fs::File),
    /// Missing, a link, not a plain file, other bytes, or this user's but
    /// writable by others (someone may hold it open for writing, so no
    /// change of its mode makes its bytes safe): write a new one.
    Replace,
    /// Owned by another user: never used, never touched.
    Untrusted(&'static str),
}

/// This process's effective user.
#[cfg(unix)]
fn euid() -> libc::uid_t {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// `fstat` on an open handle.
#[cfg(unix)]
fn fstat(fd: &impl std::os::fd::AsRawFd) -> io::Result<libc::stat> {
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: fstat fills the struct it is given for a descriptor held open.
    if unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat returned 0, so it filled the struct.
    Ok(unsafe { st.assume_init() })
}

/// A `mode_t` as a `u32`: `mode_t` is `u16` on macOS and `u32` on Linux,
/// so on Linux this is the same type.
#[cfg(unix)]
#[allow(clippy::useless_conversion)]
fn mode_bits(m: libc::mode_t) -> u32 {
    u32::from(m)
}

/// Why a handle's `fstat` makes it untrusted: owned by another user, or
/// writable by its group or by others.
#[cfg(unix)]
fn untrusted(st: &libc::stat) -> Option<&'static str> {
    if st.st_uid != euid() {
        return Some(OWNED_BY_ANOTHER);
    }
    if mode_bits(st.st_mode) & 0o022 != 0 {
        return Some(WRITABLE_BY_OTHERS);
    }
    None
}

#[cfg(unix)]
const OWNED_BY_ANOTHER: &str = "owned by another user";
#[cfg(unix)]
const WRITABLE_BY_OTHERS: &str = "writable by others";

#[cfg(unix)]
fn c_name(name: &str) -> io::Result<std::ffi::CString> {
    std::ffi::CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in the name"))
}

/// The cache file `name` in the open `folder`, as its handle says
/// ([`Found`]). Opened with no link followed and without blocking (a
/// pipe planted there is never waited on), then set back to blocking.
#[cfg(unix)]
fn open_trusted_at(folder: &std::os::fd::OwnedFd, name: &str, want: &str) -> Found {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let Ok(c) = c_name(name) else {
        return Found::Replace;
    };
    // SAFETY: openat on a folder descriptor held open and a C string.
    let fd = unsafe {
        libc::openat(
            folder.as_raw_fd(),
            c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Found::Replace;
    }
    // SAFETY: openat just made it and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let Ok(st) = fstat(&fd) else {
        return Found::Replace;
    };
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Found::Replace;
    }
    match untrusted(&st) {
        Some(why @ OWNED_BY_ANOTHER) => return Found::Untrusted(why),
        Some(_) => return Found::Replace,
        None => {}
    }
    // SAFETY: F_GETFL / F_SETFL on a descriptor held open; integers only.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) < 0 {
            return Found::Replace;
        }
    }
    let mut file = fs::File::from(fd);
    trace::mark("open copy");
    let mut hasher = blake3::Hasher::new();
    if hasher.update_reader(&mut file).is_err() {
        return Found::Replace;
    }
    let matches = hasher.finalize().to_hex().as_str() == want;
    trace::mark("hash copy");
    if !matches || file.seek(SeekFrom::Start(0)).is_err() {
        return Found::Replace;
    }
    Found::Reuse(file)
}

/// Opens `dir` with no link followed (making it, and what is missing above
/// it, only when nothing is there), and keeps it only as its handle says: a folder owned by this
/// user, made 0700 on the handle when it is more open and looked at
/// again. Another user's folder, a link, or one that can't be made
/// private is a permission refusal, and nothing is changed.
#[cfg(unix)]
fn private_dir(dir: &Path) -> Result<std::os::fd::OwnedFd, FrontError> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::DirBuilderExt;
    let fail = |err: io::Error| FrontError::Cache {
        path: dir.to_path_buf(),
        err,
    };
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| fail(io::Error::new(io::ErrorKind::InvalidInput, "a NUL in the path")))?;
    let open = || {
        // SAFETY: open with a C string; no memory is handed over.
        let fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(fd)
        }
    };
    // Opened first: a warm cache is one call, and only a folder that isn't
    // there at all is made (whatever is in the way, a link even a dangling
    // one, is never walked by a mkdir).
    let is_link = || fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink());
    let mut opened = open();
    if matches!(&opened, Err(e) if e.raw_os_error() == Some(libc::ENOENT)) && !is_link() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(fail)?;
        opened = open();
    }
    let fd = match opened {
        Ok(fd) => fd,
        Err(err) => {
            // A link where the folder goes (dangling, or to a file or a
            // folder): never used, and the hand-off goes on (a refusal).
            // Only something that is no folder at all (a file where the
            // cache folder goes) stays the one-line error. Linux answers
            // ENOTDIR for a link with O_DIRECTORY, macOS ELOOP; the link
            // test only names the error, it trusts nothing.
            let link = is_link();
            return Err(match err.raw_os_error() {
                Some(libc::ELOOP) | Some(libc::ENOTDIR) | Some(libc::ENOENT) if link => {
                    fail(io::Error::new(io::ErrorKind::PermissionDenied, "a link"))
                }
                Some(libc::ENOTDIR) => fail(io::Error::other("not a folder")),
                _ => fail(err),
            });
        }
    };
    // SAFETY: open just made it and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let st = fstat(&fd).map_err(fail)?;
    if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err(fail(io::Error::other("not a folder")));
    }
    if st.st_uid != euid() {
        return Err(fail(io::Error::new(io::ErrorKind::PermissionDenied, OWNED_BY_ANOTHER)));
    }
    if mode_bits(st.st_mode) & 0o077 != 0 {
        // This user's folder, too open (a umask that leaves group write,
        // say): made private on the handle, then looked at again. From
        // then on only this user can make files in it, and each file in it
        // is checked on its own handle.
        // SAFETY: fchmod on a descriptor held open; integers only.
        let tightened = unsafe { libc::fchmod(fd.as_raw_fd(), 0o700) } == 0
            && fstat(&fd).is_ok_and(|st| mode_bits(st.st_mode) & 0o077 == 0);
        if !tightened {
            return Err(fail(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "can't be made private",
            )));
        }
    }
    Ok(fd)
}

/// Writes `bytes` to a new temporary file in the open `folder` (`mode`,
/// whatever the umask) and renames it over `name` there, so no one ever
/// runs a half-written script and no path is walked again.
#[cfg(unix)]
fn write_replacing_at(folder: &std::os::fd::OwnedFd, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // A count of its own too: two writes in one process in the same
    // nanosecond (a coarse clock) never pick the same name.
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = c_name(&format!(".{name}.{}.{nanos}.{n}.tmp", std::process::id()))?;
    let dest = c_name(name)?;
    let dirfd = folder.as_raw_fd();
    let mode_t = libc::mode_t::try_from(mode)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a file mode"))?;
    // SAFETY: openat on a folder descriptor held open and a C string.
    let fd = unsafe {
        libc::openat(
            dirfd,
            tmp.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode_bits(mode_t),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat just made it and nothing else owns it.
    let mut file = fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let result = (|| {
        file.write_all(bytes)?;
        // The umask may have taken bits off the mode above.
        // SAFETY: fchmod on a descriptor held open; integers only.
        if unsafe { libc::fchmod(file.as_raw_fd(), mode_t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        file.sync_all()?;
        // SAFETY: renameat within one folder descriptor held open.
        if unsafe { libc::renameat(dirfd, tmp.as_ptr(), dirfd, dest.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if result.is_err() {
        // Best effort: the error that matters is the one returned.
        // SAFETY: unlinkat within a folder descriptor held open.
        unsafe {
            libc::unlinkat(dirfd, tmp.as_ptr(), 0);
        }
    }
    result
}

/// Makes `dir` (and what is missing above it).
#[cfg(not(unix))]
fn private_dir(dir: &Path) -> Result<(), FrontError> {
    fs::create_dir_all(dir).map_err(|err| FrontError::Cache {
        path: dir.to_path_buf(),
        err,
    })
}

/// Writes `bytes` to a new temporary file in `dir` and renames it over
/// `path`, so no one ever runs a half-written script.
#[cfg(not(unix))]
fn write_replacing(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".{name}.{}.{nanos}.tmp", std::process::id()));
    let result = write_new(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        // Best effort: the error that matters is the one returned.
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Writes `bytes` to `path`, which must not exist yet.
#[cfg(not(unix))]
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Where the bundled copy is for an executable at `exe`, by cli_install's
/// layout (a packaged macOS app), when it is there. `None` for a build in
/// `target/` or anything not in an app.
#[cfg(unix)]
pub fn bundled_place_for(exe: &Path) -> Option<PathBuf> {
    k2_client::bundled_script::bundled_script_for_exe(exe)
}

/// This process's executable, links resolved.
pub fn resolved_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(fs::canonicalize(&exe).unwrap_or(exe))
}

/// [`bundled_place_for`] `exe`; never on Windows.
pub fn bundled_place(exe: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        bundled_place_for(exe)
    }
    #[cfg(not(unix))]
    {
        let _ = exe;
        None
    }
}

/// The folder [`SCRIPT_DIR_VAR`] names for an executable at `exe` (links
/// already resolved): where an install keeps the files shipped beside the
/// CLI, `k2-approve` and `k2-widget-shot.mjs`.
///
/// In a packaged macOS app that is the bundled script's folder
/// (`Contents/Resources/_up_/cli`, where the app's resources put
/// `k2-widget-shot.mjs` beside `k2`), not `Contents/MacOS`. Anywhere else
/// it is the executable's own folder, links resolved: cli_install links
/// `k2` in a bin folder (`~/.local/bin`, `/usr/local/bin`) to the CLI and
/// puts nothing beside the link, and the shell has always looked beside
/// its own file with links followed. So a link's folder is never it.
pub fn script_dir_for(exe: &Path) -> Option<PathBuf> {
    match bundled_place(exe) {
        Some(bundled) => bundled.parent().map(Path::to_path_buf),
        None => exe.parent().map(Path::to_path_buf),
    }
}

/// The places bash is looked for on a Unix, in order.
pub fn unix_bash_places(macos: bool) -> &'static [&'static str] {
    if macos {
        &["/bin/bash"]
    } else {
        &["/bin/bash", "/usr/bin/bash"]
    }
}

/// The first of [`unix_bash_places`] that `is_file` accepts.
pub fn find_unix_bash(macos: bool, is_file: impl Fn(&Path) -> bool) -> Result<PathBuf, FrontError> {
    let places: Vec<PathBuf> = unix_bash_places(macos).iter().map(PathBuf::from).collect();
    match places.iter().find(|p| is_file(p)) {
        Some(p) => Ok(p.clone()),
        None => Err(FrontError::NoBash { looked: places }),
    }
}

/// The bash for this system (Unix only: on Windows nothing is handed to
/// a bash, [`run`]).
pub fn interpreter() -> Result<PathBuf, FrontError> {
    find_unix_bash(cfg!(target_os = "macos"), |p| p.is_file())
}

/// The command that runs `script` (`/dev/fd/N` on Unix) in `bash` with
/// `args` as they came, and the front's variables for the shell: the two
/// of [`fallthrough_env`], and [`SCRIPT_DIR_VAR`] set to
/// `script_dir`, or taken away when there is none (so a value left by
/// another call is never read as this one's). In a brand other than k2,
/// [`SHELL_HOME_VAR`] the same way with `shell_home` (the front's home,
/// [`shell_home_here`]); brand k2's front never touches it. The rest of
/// the environment is this process's own.
pub fn command(
    bash: &Path,
    script: &OsStr,
    args: &[OsString],
    script_dir: Option<&Path>,
    shell_home: Option<&Path>,
) -> Command {
    let mut cmd = Command::new(bash);
    cmd.arg(script).args(args).envs(fallthrough_env());
    match script_dir {
        Some(dir) => cmd.env(SCRIPT_DIR_VAR, dir),
        None => cmd.env_remove(SCRIPT_DIR_VAR),
    };
    if !k2_brand_serves() {
        match shell_home {
            Some(home) => cmd.env(SHELL_HOME_VAR, home),
            None => cmd.env_remove(SHELL_HOME_VAR),
        };
    }
    cmd
}

/// This build serves the switch to K5 (brand k2): its shell is `cli/k2`
/// as it always was, with its own home, and reads no [`SHELL_HOME_VAR`].
fn k2_brand_serves() -> bool {
    cfg!(k2_bridge_serve)
}

/// No home override is set: the front's home is then inside the user's
/// home (`<home>/.k2` or `<home>/.k5`).
fn no_home_override() -> bool {
    k2_client::env_names::first_set_os(k2_client::env_names::HOME_OVERRIDE).is_none()
}

/// The home handed to a brand other than k2's shell ([`SHELL_HOME_VAR`]):
/// the front's own ([`crate::home::k2_home`]) when no override is set,
/// else none (the shell keeps its own rule over `$HOME`, as brand k2's
/// shell ignores an override). Brand k2: none.
pub fn shell_home_here() -> Option<PathBuf> {
    if k2_brand_serves() || !no_home_override() {
        return None;
    }
    crate::home::k2_home().ok()
}

/// Brand k5: the line this home is on hold with
/// (`home_choice::command_line_hold_in` over the user home), when no
/// override is set. Every other brand: none.
pub fn held_here() -> Option<&'static str> {
    // The hold's reader is Unix's (k5_bridge::home_choice): K5's takeover moves a
    // home on macOS and Linux only, so a Windows home is never on hold.
    #[cfg(all(unix, k2_bridge_receive))]
    if no_home_override() {
        return k2_client::paths::home_dir()
            .and_then(|h| k2_client::k5_bridge::home_choice::command_line_hold_in(&h));
    }
    None
}

/// A copy of `file`'s descriptor that bash inherits: numbered 3 or above
/// (never stdin, stdout or stderr) and without close-on-exec, which
/// `F_DUPFD` clears on the copy. Every other descriptor the front opens,
/// `file` included, keeps close-on-exec, so this is the one bash gets.
/// The copy shares `file`'s place in the file, at the start.
#[cfg(unix)]
pub fn inheritable_copy(file: &fs::File) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: F_DUPFD on a descriptor `file` holds open; it takes and
    // returns plain integers and touches no memory.
    let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 3) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just made by F_DUPFD, is open, and nothing else
    // owns it.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

/// The path bash opens for the descriptor `fd`: `/dev/fd/<fd>`. Linux and
/// macOS both have it, and bash 3.2 runs a script from it.
#[cfg(unix)]
pub fn dev_fd(fd: &std::os::fd::OwnedFd) -> OsString {
    use std::os::fd::AsRawFd;
    OsString::from(format!("/dev/fd/{}", fd.as_raw_fd()))
}

/// The front's hand-off: the passport rule, count-only (the shell is told
/// when the call would be refused, and a value the caller set never
/// stands), then [`run`]; its error's line on stderr, and its exit. Nothing
/// else has changed the process environment, so it is what the shell
/// inherits. A build with no shell CLI skips the rule (there is no shell
/// to tell) and [`run`] refuses at once; an isolated agent session's
/// passport call gets its own line there ([`identity_refusal`]).
pub fn hand_off(args: &[OsString]) -> Exit {
    if crate::passport::isolated_passport_call_here(args) {
        if let Some(err) = identity_refusal(embedded(), args) {
            crate::prelude::plain_http::skip();
            crate::out::stderr_line(&err.line());
            return err.exit();
        }
    }
    if embedded().is_some() {
        match crate::passport::hand_off_env(crate::passport::current(args)) {
            (name, Some(value)) => std::env::set_var(name, value),
            (name, None) => std::env::remove_var(name),
        }
        trace::mark("passport rule");
    }
    let err = run(args);
    // The shell never ran: nothing went to the daemon, so no plain-http
    // line before the front's own.
    crate::prelude::plain_http::skip();
    crate::out::stderr_line(&err.line());
    err.exit()
}

/// What an isolated agent session's passport call does, by the copy this
/// build carries (`packed`): `None` hands it to the shell, which sends it
/// over the session socket. With no copy (a build with no shell CLI) it
/// is [`FrontError::IsolatedNoShell`], decided before anything is looked
/// at, so nothing is read, written or sent.
pub fn identity_refusal(packed: Option<Packed<'_>>, args: &[OsString]) -> Option<FrontError> {
    if packed.is_some() {
        return None;
    }
    Some(FrontError::IsolatedNoShell { noun: noun(args) })
}

/// An isolated agent session's passport call
/// ([`crate::passport::identity_hand_off_here`]): [`hand_off`] as before
/// when this build carries the shell CLI; with none, its one line on
/// stderr and exit 70, and nothing goes to the daemon.
pub fn identity_hand_off(args: &[OsString]) -> Exit {
    let Some(err) = identity_refusal(embedded(), args) else {
        return hand_off(args);
    };
    crate::prelude::plain_http::skip();
    crate::out::stderr_line(&err.line());
    err.exit()
}

/// What a hand-off has ready before bash starts ([`prepare`]).
#[derive(Debug)]
pub struct Ready {
    /// The bash to run.
    pub bash: PathBuf,
    /// The copy it runs, open.
    pub script: Script,
    /// The folder [`SCRIPT_DIR_VAR`] names ([`script_dir_for`]).
    pub dir: Option<PathBuf>,
}

/// What [`run`] works out before bash starts, each step only when the one
/// before let it go on: the copy this build carries (`packed`; none is
/// [`FrontError::NoShellCli`] at once, and nothing else is asked), Python
/// 3 (`python`), the bash (`bash`), this executable (`exe`, for the
/// bundled copy and the script folder), then the copy to run, from the
/// bundle or the cache under the K2 home (`k2_home`), or when that can't
/// be had the session's temporary folder or memory ([`script_somewhere`]).
pub fn prepare(
    packed: Option<Packed<'_>>,
    args: &[OsString],
    python: impl FnOnce() -> crate::python::Python3,
    bash: impl FnOnce() -> Result<PathBuf, FrontError>,
    exe: impl FnOnce() -> Option<PathBuf>,
    k2_home: impl FnOnce() -> Result<PathBuf, HomeError>,
) -> Result<Ready, FrontError> {
    let Some(packed) = packed else {
        return Err(FrontError::NoShellCli { noun: noun(args) });
    };
    if python() == crate::python::Python3::Missing {
        return Err(FrontError::NoPython { noun: noun(args) });
    }
    trace::mark("python3");
    let bash = bash()?;
    trace::mark("find bash");
    let exe = exe();
    let bundled = exe.as_deref().and_then(bundled_place);
    trace::mark("exe and bundled place");
    let script = script_somewhere(&packed, bundled.as_deref(), k2_home, tmp_dir_here)?;
    let dir = exe.as_deref().and_then(script_dir_for);
    trace::mark("script dir");
    Ok(Ready { bash, script, dir })
}

/// Hands `args` to the shell CLI. On Unix this process becomes bash, so
/// this returns only when that fails; what comes back is the front's own
/// error. On Windows it runs Git Bash and waits ([`run_windows`]), and
/// exits with bash's code; it returns only when bash can't run.
/// In a build with no shell CLI it is [`FrontError::NoShellCli`], before
/// anything is looked at ([`prepare`]).
pub fn run(args: &[OsString]) -> FrontError {
    #[cfg(windows)]
    {
        run_windows(args)
    }
    #[cfg(not(windows))]
    run_unix(args)
}

/// [`run`] on Windows: the Git Bash ([`windows_bash`]), the cache copy,
/// held open while bash runs it, and bash's exit code as this process's.
#[cfg(windows)]
fn run_windows(args: &[OsString]) -> FrontError {
    // As on Unix: a build with no shell CLI refuses before anything is looked
    // at, and a home on hold hands nothing over and writes nothing.
    let Some(packed) = embedded() else {
        return FrontError::NoShellCli { noun: noun(args) };
    };
    if let Some(line) = held_here() {
        return FrontError::HomeHeld { line };
    }
    let bash = match windows_bash(SHELL_ON_WINDOWS, noun(args), || {
        k2_client::win_cli::find_git_bash(|v| std::env::var_os(v), |p| p.is_file())
    }) {
        Ok(b) => b,
        Err(e) => return e,
    };
    trace::mark("find Git Bash");
    let exe = resolved_exe();
    let script = match script(&packed, None, crate::home::k2_home) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let dir = exe.as_deref().and_then(|e| windows_script_dir_for(e, |p| p.is_dir()));
    let home = shell_home_here();
    let mut cmd = command(&bash, script.path.as_os_str(), args, dir.as_deref(), home.as_deref());
    trace::finish("Git Bash command");
    wait_through_ctrl_c();
    match cmd.status() {
        Ok(status) => {
            // Held until bash is done with it.
            drop(script);
            std::process::exit(status.code().unwrap_or(1))
        }
        Err(err) => FrontError::Run { bash, err },
    }
}

/// Windows: a Ctrl+C or Ctrl+Break in the console goes to bash (it shares
/// the console), and this process, only waiting, lets it decide. A
/// handler, not `SetConsoleCtrlHandler(NULL, TRUE)`: that ignoring is
/// inherited, and bash would never see the Ctrl+C.
#[cfg(windows)]
fn wait_through_ctrl_c() {
    unsafe extern "system" fn handled(_kind: u32) -> windows_sys::core::BOOL {
        1
    }
    // SAFETY: registers a handler that touches nothing and lives as long
    // as the program.
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(handled), 1);
    }
}

/// [`run`] on Unix: this process becomes bash.
#[cfg(not(windows))]
fn run_unix(args: &[OsString]) -> FrontError {
    if !cfg!(unix) {
        return FrontError::NotOnWindows { noun: noun(args) };
    }
    // Brand k5 on hold: nothing handed over, nothing written (not even the
    // cache under the home).
    if let Some(line) = held_here() {
        return FrontError::HomeHeld { line };
    }
    let ready = prepare(
        embedded(),
        args,
        crate::python::here,
        interpreter,
        resolved_exe,
        crate::home::k2_home,
    );
    let Ready { bash, script, dir } = match ready {
        Ok(r) => r,
        Err(e) => return e,
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let fd = match inheritable_copy(&script.file) {
            Ok(fd) => fd,
            Err(err) => return FrontError::Run { bash, err },
        };
        let home = shell_home_here();
        let mut cmd = command(&bash, &dev_fd(&fd), args, dir.as_deref(), home.as_deref());
        trace::finish("descriptor and command");
        let err = cmd.exec();
        FrontError::Run { bash, err }
    }
    #[cfg(not(unix))]
    {
        // Never reached: off Unix `run_unix` answered first.
        let _ = (script, dir);
        FrontError::NoBash { looked: vec![bash] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static N: AtomicUsize = AtomicUsize::new(0);

    /// A fresh folder under the system temp folder. Never the K2 home.
    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "k5-fallthrough-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        if d.exists() {
            fs::remove_dir_all(&d).unwrap();
        }
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(bytes).unwrap();
        gz.finish().unwrap()
    }

    const SCRIPT: &[u8] = b"#!/bin/bash\nK2_CLI_VERSION=\"9.9.9\"\necho real\n";

    struct Fixture {
        gz: Vec<u8>,
        blake: String,
    }

    impl Fixture {
        fn new(bytes: &[u8]) -> Fixture {
            Fixture {
                gz: gzip(bytes),
                blake: blake3_hex(bytes),
            }
        }
        fn packed(&self) -> Packed<'_> {
            Packed {
                gz: &self.gz,
                blake3: &self.blake,
            }
        }
    }

    fn read_all(mut file: fs::File) -> Vec<u8> {
        let mut out = Vec::new();
        file.read_to_end(&mut out).unwrap();
        out
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Outside brand k2 the shell is handed the front's home
    /// ([`SHELL_HOME_VAR`]: set to it, or taken away when there is none);
    /// brand k2's front never touches the variable. The front's own value
    /// is its home when no override is set. A home on hold is exit 77 with
    /// its line as it is.
    #[test]
    fn the_shell_is_handed_the_front_s_home_outside_brand_k2() {
        let home = Path::new("/h/.k5");
        let handed = |c: &Command| {
            c.get_envs()
                .find(|(k, _)| *k == OsStr::new(SHELL_HOME_VAR))
                .map(|(_, v)| v.map(OsStr::to_os_string))
        };
        let (bash, fd) = (Path::new("/bin/bash"), OsStr::new("/dev/fd/3"));
        let cmd = |h| command(bash, fd, &[], None, h);
        let (with, without) = (cmd(Some(home)), cmd(None));
        if cfg!(k2_bridge_serve) {
            assert_eq!(handed(&with), None);
            assert_eq!(handed(&without), None);
            assert_eq!(shell_home_here(), None);
        } else {
            assert_eq!(handed(&with), Some(Some(home.as_os_str().to_os_string())));
            assert_eq!(handed(&without), Some(None), "taken away");
            if no_home_override() {
                assert_eq!(shell_home_here(), crate::home::k2_home().ok());
            } else {
                assert_eq!(shell_home_here(), None, "an override: none");
            }
        }
        let line = "a held home's line";
        let held = FrontError::HomeHeld { line };
        assert_eq!(held.exit_code(), 77);
        assert_eq!(held.line(), line);
    }

    #[test]
    fn the_cache_name_is_the_hash_s_first_12() {
        let f = Fixture::new(SCRIPT);
        assert_eq!(f.packed().cache_name(), format!("k2-{}.sh", &f.blake[..12]));
        assert_eq!(cache_dir(Path::new("/h/.k2")), Path::new("/h/.k2/run/cli"));
    }

    /// This checkout's shell CLI as this brand ships it: what
    /// `scripts/build-cli.sh --brand <brand> --out <file>` writes (brand
    /// k2's is `cli/k2` byte for byte; another brand's has the k5-bridge
    /// section swapped for its stand-in).
    fn brand_copy() -> Vec<u8> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = scratch("brand-copy");
        let out = dir.join("k2");
        let brand = k2_client::brand::BRAND_ID;
        let run = std::process::Command::new("bash")
            .arg(root.join("scripts/build-cli.sh"))
            .args(["--brand", brand, "--out"])
            .arg(&out)
            .output()
            .expect("run scripts/build-cli.sh");
        assert!(
            run.status.success(),
            "build-cli --brand {brand}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let bytes = fs::read(&out).expect("the brand copy");
        fs::remove_dir_all(&dir).unwrap();
        let repo = fs::read(root.join("cli/k2")).expect("cli/k2");
        assert_eq!(
            bytes == repo,
            brand == "k2",
            "brand {brand}'s copy is cli/k2 byte for byte only in brand k2"
        );
        bytes
    }

    /// The binary's own copy is this checkout's shell CLI as this brand
    /// ships it (`build-cli.sh --brand`), byte for byte; a build with no
    /// shell CLI carries none.
    #[test]
    fn the_embedded_copy_is_cli_k2() {
        match (embedded(), k2_client::brand::CLI_NO_BASH) {
            (None, true) => {}
            (Some(packed), false) => {
                let want = brand_copy();
                let got = packed.unpack().expect("the embedded copy unpacks");
                assert!(
                    got == want,
                    "the embedded copy differs from build-cli --brand {}",
                    k2_client::brand::BRAND_ID
                );
                assert_eq!(packed.blake3, blake3_hex(&want));
            }
            (got, no_bash) => panic!(
                "no_bash = {no_bash}, and a copy is embedded: {}",
                got.is_some()
            ),
        }
    }

    /// The hex is BLAKE3's own: the reference vectors for "" and "abc".
    #[test]
    fn the_digest_is_blake3() {
        assert_eq!(
            blake3_hex(b""),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
        assert_eq!(
            blake3_hex(b"abc"),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
    }

    /// The digest built into the binary is the BLAKE3 of this checkout's
    /// `cli/k2`, worked out here; and a copy one byte off, at the start, in
    /// the middle or at the end, is never what runs: not from the cache
    /// (it is replaced with the real one) and not from a bundled copy. A
    /// build with no shell CLI has no digest; there the one-byte checks
    /// run on a copy packed here.
    #[test]
    fn the_built_in_blake3_is_cli_k2_s_and_a_one_byte_change_is_refused() {
        let (real, fixture) = if k2_client::brand::CLI_NO_BASH {
            assert_eq!(embedded::SCRIPT_BLAKE3, None);
            (SCRIPT.to_vec(), Some(Fixture::new(SCRIPT)))
        } else {
            let real = brand_copy();
            assert_eq!(
                embedded::SCRIPT_BLAKE3,
                Some(blake3::hash(&real).to_hex().as_str())
            );
            (real, None)
        };
        let packed = match &fixture {
            Some(f) => f.packed(),
            None => embedded().expect("a build with the shell CLI carries a copy"),
        };
        for at in [0, real.len() / 2, real.len() - 1] {
            let mut off = real.clone();
            off[at] ^= 0x01;
            assert_ne!(blake3_hex(&off), packed.blake3, "byte {at}");
            let dir = scratch("onebyte");
            let path = dir.join(packed.cache_name());
            fs::write(&path, &off).unwrap();
            let got = cached(&packed, &dir).unwrap();
            assert_eq!(got.path, path);
            assert!(
                read_all(got.file) == real,
                "byte {at}: the changed cache file was run"
            );
            assert!(
                fs::read(&path).unwrap() == real,
                "byte {at}: the changed cache file was not replaced"
            );
            let bundled = dir.join("bundled-k2");
            fs::write(&bundled, &off).unwrap();
            let home = dir.join("home");
            let got = script(&packed, Some(&bundled), || Ok(home.clone())).unwrap();
            assert_eq!(
                got.path,
                cache_dir(&home).join(packed.cache_name()),
                "byte {at}: the changed bundled copy was used"
            );
            assert!(read_all(got.file) == real);
            assert!(
                fs::read(&bundled).unwrap() == off,
                "byte {at}: the bundled copy was touched"
            );
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_first_run_writes_the_cache_private_and_runnable() {
        let home = scratch("first");
        let f = Fixture::new(SCRIPT);
        let got = script(&f.packed(), None, || Ok(home.clone())).expect("cached");
        let path = got.path.clone();
        assert_eq!(path, home.join("run/cli").join(f.packed().cache_name()));
        assert_eq!(fs::read(&path).unwrap(), SCRIPT);
        assert_eq!(
            read_all(got.file),
            SCRIPT,
            "the open file reads from the start"
        );
        #[cfg(unix)]
        {
            assert_eq!(mode(&path), 0o755);
            assert_eq!(mode(&home.join("run/cli")), 0o700);
        }
        // Nothing else is left in the folder (no temporary file).
        let names: Vec<_> = fs::read_dir(home.join("run/cli"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![OsString::from(f.packed().cache_name())]);
        fs::remove_dir_all(&home).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_matching_cache_is_kept_as_it_is() {
        use std::os::unix::fs::MetadataExt;
        let dir = scratch("keep");
        let f = Fixture::new(SCRIPT);
        let path = cached(&f.packed(), &dir).unwrap().path;
        let before = fs::metadata(&path).unwrap().ino();
        let again = cached(&f.packed(), &dir).unwrap();
        assert_eq!(again.path, path);
        assert_eq!(
            read_all(again.file),
            SCRIPT,
            "a kept cache file is read from the start"
        );
        assert_eq!(
            fs::metadata(&path).unwrap().ino(),
            before,
            "a matching cache file is not rewritten"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_cache_is_replaced_and_never_run() {
        let dir = scratch("tampered");
        let f = Fixture::new(SCRIPT);
        let path = dir.join(f.packed().cache_name());
        fs::write(&path, b"#!/bin/bash\necho PWNED\n").unwrap();
        let got = cached(&f.packed(), &dir).unwrap();
        assert_eq!(got.path, path);
        assert_eq!(read_all(got.file), SCRIPT);
        assert_eq!(fs::read(&path).unwrap(), SCRIPT);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_cache_is_replaced_and_its_target_left_alone() {
        let dir = scratch("link");
        let f = Fixture::new(SCRIPT);
        // Even a link to a matching copy: the cache holds plain files only.
        let elsewhere = dir.join("elsewhere.sh");
        fs::write(&elsewhere, SCRIPT).unwrap();
        let cache = dir.join("cli");
        fs::create_dir(&cache).unwrap();
        let path = cache.join(f.packed().cache_name());
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert_eq!(cached(&f.packed(), &cache).unwrap().path, path);
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        assert_eq!(fs::read(&elsewhere).unwrap(), SCRIPT);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_open_cache_folder_is_made_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("open");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        cached(&Fixture::new(SCRIPT).packed(), &dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_where_the_file_goes_is_an_error() {
        let dir = scratch("folder");
        let f = Fixture::new(SCRIPT);
        fs::create_dir(dir.join(f.packed().cache_name())).unwrap();
        let err = cached(&f.packed(), &dir).expect_err("can't replace a folder");
        assert!(matches!(err, FrontError::Cache { .. }), "{err:?}");
        assert_eq!(err.exit_code(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A packed copy that doesn't unpack to its hash is never written,
    /// so it can't be run.
    #[test]
    fn a_packed_copy_that_does_not_match_is_never_written() {
        let dir = scratch("badpack");
        let f = Fixture::new(SCRIPT);
        let wrong = blake3_hex(b"something else");
        let bad = Packed {
            gz: &f.gz,
            blake3: &wrong,
        };
        let err = cached(&bad, &dir).expect_err("a mismatch is an error");
        assert!(matches!(err, FrontError::Packed(_)), "{err:?}");
        assert!(!dir.join(bad.cache_name()).exists());
        let not_gzip = Packed {
            gz: b"not gzip",
            blake3: &f.blake,
        };
        assert!(matches!(not_gzip.unpack(), Err(FrontError::Packed(_))));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_bundled_copy_counts_only_when_it_is_this_build_s() {
        let dir = scratch("bundled");
        let f = Fixture::new(SCRIPT);
        let bundled = dir.join("k2");
        fs::write(&bundled, SCRIPT).unwrap();
        let home = dir.join("home");
        // Matching: used as it is, and the home is never looked up.
        let got = script(&f.packed(), Some(&bundled), || {
            panic!("the home is not needed")
        })
        .unwrap();
        assert_eq!(got.path, bundled);
        assert_eq!(read_all(got.file), SCRIPT);
        assert!(!home.exists());
        // Changed: the cache instead, and the bundled file is left alone.
        fs::write(&bundled, b"#!/bin/bash\necho old\n").unwrap();
        let got = script(&f.packed(), Some(&bundled), || Ok(home.clone()))
            .unwrap()
            .path;
        assert_eq!(got, cache_dir(&home).join(f.packed().cache_name()));
        assert_eq!(fs::read(&bundled).unwrap(), b"#!/bin/bash\necho old\n");
        // Missing: the cache.
        fs::remove_file(&bundled).unwrap();
        assert_eq!(
            script(&f.packed(), Some(&bundled), || Ok(home.clone()))
                .unwrap()
                .path,
            got
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_home_is_an_error_and_writes_nothing() {
        let f = Fixture::new(SCRIPT);
        let err = script(&f.packed(), None, || Err(HomeError::NoUserHome)).expect_err("no home");
        assert!(
            matches!(err, FrontError::Home(HomeError::NoUserHome)),
            "{err:?}"
        );
        assert_eq!(
            err.line(),
            format!(
                "{}: can't find where to keep the shell CLI: no home folder: set HOME",
                k2_client::brand::CLI_NAME
            )
        );
        // The prefix is the command, never the product's name.
        assert!(
            !err.line().contains(k2_client::brand::PRODUCT_NAME),
            "{}",
            err.line()
        );
        assert_eq!(err.exit_code(), 1);
    }

    /// cli_install's layout: an executable in an app's `Contents/MacOS`
    /// finds `Contents/Resources/_up_/cli/k2`, the script's own file in
    /// every brand (k2_client::bundled_script); a build in `target/` none.
    #[cfg(unix)]
    #[test]
    fn the_bundled_place_is_cli_install_s_layout() {
        let name = k2_client::bundled_script::SCRIPT_FILE;
        let dir = scratch("app");
        let contents = dir.join("K2.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        let exe = contents.join("MacOS/k5-cli");
        fs::write(&exe, b"").unwrap();
        assert_eq!(bundled_place_for(&exe), None, "no script in the app yet");
        let cli = contents.join("Resources/_up_/cli");
        fs::create_dir_all(&cli).unwrap();
        fs::write(cli.join(name), SCRIPT).unwrap();
        assert_eq!(bundled_place_for(&exe), Some(cli.join(name)));
        let target = dir.join("target/release");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join(name), SCRIPT).unwrap();
        assert_eq!(bundled_place_for(&target.join("k5-cli")), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bash_is_looked_for_in_the_system_s_places() {
        let only =
            |have: &'static [&'static str]| move |p: &Path| have.iter().any(|h| Path::new(h) == p);
        assert_eq!(
            find_unix_bash(true, only(&["/bin/bash"])).unwrap(),
            Path::new("/bin/bash")
        );
        assert!(matches!(
            find_unix_bash(true, only(&["/usr/bin/bash"])),
            Err(FrontError::NoBash { .. })
        ));
        assert_eq!(
            find_unix_bash(false, only(&["/bin/bash", "/usr/bin/bash"])).unwrap(),
            Path::new("/bin/bash")
        );
        assert_eq!(
            find_unix_bash(false, only(&["/usr/bin/bash"])).unwrap(),
            Path::new("/usr/bin/bash")
        );
        // Never one from PATH.
        let err = find_unix_bash(false, only(&["/usr/local/bin/bash"])).expect_err("no bash");
        assert_eq!(
            err.line(),
            format!(
                "{}: no bash to run the shell CLI (looked for /bin/bash, /usr/bin/bash)",
                k2_client::brand::CLI_NAME
            )
        );
        assert_eq!(err.exit_code(), 1);
    }

    /// Our brands carry the shell CLI, so this build hands over on
    /// Windows (a brand with `cli.no_bash` is the one that doesn't).
    #[test]
    fn our_brand_hands_over_on_windows() {
        assert_eq!(SHELL_ON_WINDOWS, !k2_client::brand::CLI_NO_BASH);
    }

    /// A brand with no shell CLI never looks for Git Bash: the not-built
    /// line, exit 9009.
    #[test]
    fn a_brand_with_no_shell_cli_refuses_without_looking() {
        let err = windows_bash(false, "inbox".into(), || panic!("no Git Bash is looked for")).unwrap_err();
        assert!(matches!(&err, FrontError::NotOnWindows { noun } if noun == "inbox"), "{err:?}");
        assert_eq!(err.exit_code(), 9009);
    }

    /// No Git Bash: `k2.cmd`'s words after the verb, exit 9009.
    #[test]
    fn without_git_bash_it_says_git_for_windows_and_exits_9009() {
        let err = windows_bash(true, "msg".into(), || None).unwrap_err();
        assert!(matches!(&err, FrontError::NoGitBash { noun } if noun == "msg"), "{err:?}");
        assert_eq!(
            err.line(),
            format!(
                "k5 msg: this command is not built into k5 for Windows yet and runs in the shell CLI. {}'s command-line tools need Git for Windows (Git Bash). Download it from https://git-scm.com/download/win , then open a new terminal.",
                k2_client::brand::PRODUCT_NAME
            )
        );
        assert_eq!(err.exit_code(), 9009);
    }

    /// Git Bash found: it is what runs.
    #[test]
    fn with_git_bash_it_is_what_runs() {
        let bash = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
        let got = windows_bash(true, "msg".into(), || Some(bash.clone())).unwrap();
        assert_eq!(got, bash);
    }

    /// The CLI's files are in `cli` beside an install's `bin`; anywhere
    /// else the exe's own folder.
    #[test]
    fn the_windows_script_dir_is_the_cli_folder_beside_bin() {
        let p = |s: &str| PathBuf::from(s.replace('/', std::path::MAIN_SEPARATOR_STR));
        let exe = p("/L/K2/bin/k2.exe");
        assert_eq!(windows_script_dir_for(&exe, |d| d == p("/L/K2/cli")), Some(p("/L/K2/cli")));
        assert_eq!(windows_script_dir_for(&exe, |_| false), Some(p("/L/K2/bin")), "no cli folder");
        let exe = p("/L/K2/BIN/k5.exe");
        assert_eq!(windows_script_dir_for(&exe, |d| d == p("/L/K2/cli")), Some(p("/L/K2/cli")), "any case");
        let exe = p("/L/K2/k5-cli.exe");
        assert_eq!(windows_script_dir_for(&exe, |_| true), Some(p("/L/K2")), "not in bin");
    }

    #[test]
    fn a_command_not_built_for_windows_says_so_and_exits_9009() {
        let err = FrontError::NotOnWindows {
            noun: noun(&[OsString::from("msg"), OsString::from("x")]),
        };
        let line = "k5 msg: this command is not built into k5 for Windows yet. k5 never hands a command to bash on Windows; run this one on a Mac or Linux machine for now.";
        assert_eq!(err.line(), line);
        assert_eq!(err.exit_code(), 9009);
        assert_eq!(noun(&[]), "help");
        assert_eq!(noun(&[OsString::new()]), "help");
    }

    #[test]
    fn without_python3_it_says_so_and_exits_69() {
        let err = FrontError::NoPython {
            noun: noun(&[OsString::from("msg"), OsString::from("x")]),
        };
        let line = |how: &str| {
            format!("k5 msg: this command is not built into k5 yet and needs Python 3. {how}, then open a new terminal.")
        };
        let here = line(python_how(cfg!(target_os = "macos")));
        assert_eq!(err.line(), here);
        assert_eq!(err.exit_code(), 69);
        assert_eq!(
            line(python_how(true)),
            "k5 msg: this command is not built into k5 yet and needs Python 3. Install Apple's command line tools (xcode-select --install), then open a new terminal."
        );
        assert_eq!(
            line(python_how(false)),
            "k5 msg: this command is not built into k5 yet and needs Python 3. Install it with your system's package manager (python3), then open a new terminal."
        );
    }

    /// An isolated agent session's passport call: with no copy it is
    /// refused with its own line and exit 70, decided from the copy alone
    /// (nothing else is looked at, so nothing is read, written or sent);
    /// with a copy it goes to the shell. This build's own answer follows
    /// its setting.
    #[test]
    fn an_isolated_session_s_passport_call_refuses_with_no_shell_cli() {
        let args = [
            OsString::from("agent"),
            OsString::from("context"),
            OsString::from("list"),
        ];
        let err = identity_refusal(None, &args).expect("refused with no copy");
        assert!(
            matches!(&err, FrontError::IsolatedNoShell { noun } if noun == "agent"),
            "{err:?}"
        );
        assert_eq!(
            err.line(),
            format!(
                "{} agent: this command isn't available inside an isolated agent session yet",
                k2_client::brand::CLI_NAME
            )
        );
        assert_eq!(err.exit(), Exit::NoShellCli);
        assert_eq!(err.exit_code(), 70);
        let err = identity_refusal(None, &[]).expect("refused with no copy");
        assert!(
            matches!(&err, FrontError::IsolatedNoShell { noun } if noun == "help"),
            "{err:?}"
        );
        let f = Fixture::new(SCRIPT);
        assert!(identity_refusal(Some(f.packed()), &args).is_none());
        assert_eq!(
            identity_refusal(embedded(), &args).is_some(),
            k2_client::brand::CLI_NO_BASH
        );
    }

    #[test]
    fn without_the_shell_cli_it_says_so_and_exits_70() {
        let err = FrontError::NoShellCli {
            noun: noun(&[OsString::from("msg"), OsString::from("x")]),
        };
        let name = k2_client::brand::CLI_NAME;
        assert_eq!(
            err.line(),
            format!("{name} msg: this command line is not built into this program, and this build has no shell CLI to run it. Report it: {name} send-feedback")
        );
        assert_eq!(err.exit(), Exit::NoShellCli);
        assert_eq!(err.exit_code(), 70);
    }

    /// With no copy, the hand-off is refused before anything is asked:
    /// not Python 3, not the bash, not the executable, not the K2 home
    /// (each panics here), so nothing is read or written.
    #[test]
    fn with_no_copy_the_hand_off_is_refused_before_anything_is_asked() {
        let args = [OsString::from("msg"), OsString::from("x")];
        let err = prepare(
            None,
            &args,
            || panic!("Python 3 is asked"),
            || panic!("the bash is looked for"),
            || panic!("the executable is looked at"),
            || panic!("the K2 home is looked up"),
        )
        .expect_err("refused");
        assert!(
            matches!(&err, FrontError::NoShellCli { noun } if noun == "msg"),
            "{err:?}"
        );
        // An empty line is `help`, as the shell reads it.
        let err = prepare(
            None,
            &[],
            || panic!("Python 3 is asked"),
            || panic!("the bash is looked for"),
            || panic!("the executable is looked at"),
            || panic!("the K2 home is looked up"),
        )
        .expect_err("refused");
        assert!(
            matches!(&err, FrontError::NoShellCli { noun } if noun == "help"),
            "{err:?}"
        );
    }

    /// This build's hand-off: with no shell CLI, [`run`] refuses at once
    /// and asks nothing (the steps after it panic); with it, Python 3 is
    /// the first thing asked, so its absence ends the hand-off with exit
    /// 69 before the bash, the executable or the home are looked at.
    #[test]
    fn this_build_s_hand_off_refuses_first_only_without_the_shell_cli() {
        let args = [OsString::from("msg")];
        let asked = std::cell::Cell::new(false);
        let err = prepare(
            embedded(),
            &args,
            || {
                asked.set(true);
                crate::python::Python3::Missing
            },
            || panic!("the bash is looked for"),
            || panic!("the executable is looked at"),
            || panic!("the K2 home is looked up"),
        )
        .expect_err("not handed over");
        if k2_client::brand::CLI_NO_BASH {
            assert!(matches!(err, FrontError::NoShellCli { .. }), "{err:?}");
            assert!(
                !asked.get(),
                "Python 3 was asked in a build with no shell CLI"
            );
            // `run` itself, which can only refuse here: it returns at once.
            let err = run(&args);
            assert!(matches!(err, FrontError::NoShellCli { .. }), "{err:?}");
            assert_eq!(err.exit_code(), 70);
        } else {
            assert!(matches!(err, FrontError::NoPython { .. }), "{err:?}");
            assert!(asked.get(), "Python 3 was not asked first");
        }
    }

    #[test]
    fn the_command_passes_the_arguments_as_they_came() {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut args = vec![
            OsString::from("msg"),
            OsString::from("a b"),
            OsString::from(""),
            OsString::from("--json"),
        ];
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            args.push(OsString::from_vec(b"caf\xe9 \xff\n".to_vec()));
        }
        let cmd = command(
            Path::new("/bin/bash"),
            OsStr::new("/dev/fd/4"),
            &args,
            Some(Path::new("/opt/k 2")),
            None,
        );
        assert_eq!(cmd.get_program(), "/bin/bash");
        let got: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
        let mut want: Vec<&std::ffi::OsStr> = vec![std::ffi::OsStr::new("/dev/fd/4")];
        want.extend(args.iter().map(OsString::as_os_str));
        assert_eq!(got, want);
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let mut want: Vec<(String, Option<String>)> = fallthrough_env()
            .iter()
            .map(|(k, v)| (k.to_string(), Some(v.to_string())))
            .collect();
        want.push((SCRIPT_DIR_VAR.to_string(), Some("/opt/k 2".to_string())));
        // Outside brand k2, no home to hand over: an inherited one is
        // taken away.
        if !cfg!(k2_bridge_serve) {
            want.push((SHELL_HOME_VAR.to_string(), None));
        }
        want.sort();
        let mut envs = envs;
        envs.sort();
        assert_eq!(
            envs, want,
            "only the three variables are added, nothing removed"
        );
        // No folder: the variable is taken away, so an inherited one is
        // never read as this call's.
        let cmd = command(Path::new("/bin/bash"), OsStr::new("/dev/fd/4"), &[], None, None);
        let dir: Vec<_> = cmd
            .get_envs()
            .filter(|(k, _)| *k == SCRIPT_DIR_VAR)
            .collect();
        assert_eq!(dir, vec![(OsStr::new(SCRIPT_DIR_VAR), None)]);
    }

    /// The folder for the files beside the CLI: the bundled script's in a
    /// packaged app, else the executable's own (links already resolved
    /// by the caller).
    #[cfg(unix)]
    #[test]
    fn the_script_dir_is_where_an_install_keeps_the_files_beside_the_cli() {
        let dir = scratch("scriptdir");
        let contents = dir.join("K2.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        let exe = contents.join("MacOS/k5-cli");
        fs::write(&exe, b"").unwrap();
        // No bundled script: the executable's folder.
        assert_eq!(script_dir_for(&exe), Some(contents.join("MacOS")));
        let cli = contents.join("Resources/_up_/cli");
        fs::create_dir_all(&cli).unwrap();
        fs::write(cli.join(k2_client::bundled_script::SCRIPT_FILE), SCRIPT).unwrap();
        assert_eq!(script_dir_for(&exe), Some(cli));
        // A build or an install elsewhere: its own folder.
        assert_eq!(
            script_dir_for(&dir.join("opt/k5/k5-cli")),
            Some(dir.join("opt/k5"))
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What bash reads through `/dev/fd/N` is the file that was hashed,
    /// even when another file is renamed over the path afterwards; the
    /// copy is 3 or above and survives exec, the front's own descriptor
    /// does not.
    #[cfg(unix)]
    #[test]
    fn bash_reads_the_file_that_was_hashed() {
        use std::os::fd::AsRawFd;
        let dir = scratch("fd");
        let f = Fixture::new(SCRIPT);
        let got = cached(&f.packed(), &dir).unwrap();
        // Swapped after the check, as an attacker or a racing writer would.
        let other = dir.join("other");
        fs::write(&other, b"#!/bin/bash\necho PWNED\n").unwrap();
        fs::rename(&other, &got.path).unwrap();
        let fd = inheritable_copy(&got.file).unwrap();
        assert!(fd.as_raw_fd() >= 3);
        let cloexec = |fd: i32| {
            // SAFETY: F_GETFD on an open descriptor; integers only.
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            assert!(flags >= 0, "F_GETFD {fd}: {}", io::Error::last_os_error());
            flags & libc::FD_CLOEXEC != 0
        };
        assert!(!cloexec(fd.as_raw_fd()), "the copy bash gets survives exec");
        assert!(
            cloexec(got.file.as_raw_fd()),
            "the front's own descriptor closes at exec"
        );
        let path = dev_fd(&fd);
        assert_eq!(path, OsString::from(format!("/dev/fd/{}", fd.as_raw_fd())));
        assert_eq!(fs::read(&path).unwrap(), SCRIPT, "through {path:?}");
        assert_eq!(fs::read(&got.path).unwrap(), b"#!/bin/bash\necho PWNED\n");
        // On macOS opening /dev/fd/N shares the place in the file, which
        // the read above left at the end; the front hands bash a file at
        // its start, so wind it back as the front leaves it.
        (&got.file).seek(SeekFrom::Start(0)).unwrap();
        // And bash itself runs it so, $0 included.
        let out = Command::new(find_unix_bash(cfg!(target_os = "macos"), |p| p.is_file()).unwrap())
            .arg(&path)
            .arg("x y")
            .env_clear()
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "real\n");
        let probe = dir.join("probe.sh");
        fs::write(&probe, b"printf '%s|%s\\n' \"$0\" \"$1\"\n").unwrap();
        let file = fs::File::open(&probe).unwrap();
        let fd = inheritable_copy(&file).unwrap();
        let out = Command::new(find_unix_bash(cfg!(target_os = "macos"), |p| p.is_file()).unwrap())
            .arg(dev_fd(&fd))
            .arg("x y")
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("/dev/fd/{}|x y\n", fd.as_raw_fd()),
            "{out:?}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A K2 home the system refuses to write in, as a fence refuses a
    /// session's `~/.k2` (EACCES): a folder with no write bit (compute
    /// jobs and the Macs run tests as a plain user, which this needs).
    #[cfg(unix)]
    fn refused_home(tag: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch(tag);
        fs::set_permissions(&home, fs::Permissions::from_mode(0o500)).unwrap();
        home
    }

    #[cfg(unix)]
    fn remove_refused(home: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(home).unwrap();
    }

    /// Runs `script` as the front hands it to bash (`/dev/fd/N` of an
    /// inherited copy) with `args` and `input` on stdin; its output.
    #[cfg(unix)]
    fn run_as_front(script: &Script, args: &[&str], input: &[u8]) -> std::process::Output {
        use std::process::Stdio;
        let fd = inheritable_copy(&script.file).unwrap();
        let mut child = Command::new(find_unix_bash(cfg!(target_os = "macos"), |p| p.is_file()).unwrap())
            .arg(dev_fd(&fd))
            .args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(fd);
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    /// The script the unwritable-cache rows run: its arguments, a line of
    /// its stdin, then its own exit code, 7. `pad` bytes of comment first,
    /// so a copy larger than a pipe holds must be fed in full.
    #[cfg(unix)]
    fn exit7_script(pad: usize) -> Vec<u8> {
        let mut s = b"#!/bin/bash\n".to_vec();
        for _ in 0..pad / 64 {
            s.extend_from_slice(b"# ............................................................\n");
        }
        s.extend_from_slice(b"printf '%s|%s\\n' \"$1\" \"$2\"\nIFS= read -r line\necho \"in:$line\"\nexit 7\n");
        s
    }

    /// The K2 home's cache can't be written (a fenced agent session's
    /// `~/.k2`): the command still runs, from the cache in the session's
    /// temporary folder, private and runnable, and exits with the
    /// script's own code; its arguments and stdin arrive as they came.
    #[cfg(unix)]
    #[test]
    fn a_refused_home_cache_runs_from_the_temporary_folder() {
        let home = refused_home("refused-tmp");
        let tmp = scratch("tmpdir");
        let f = Fixture::new(&exit7_script(0));
        let err = script(&f.packed(), None, || Ok(home.clone())).expect_err("the home cache is refused");
        assert!(
            matches!(&err, FrontError::Cache { err, .. } if err.kind() == io::ErrorKind::PermissionDenied),
            "{err:?} (run as a plain user, never root)"
        );
        assert!(refused_by_system(&err));
        let got = script_somewhere(&f.packed(), None, || Ok(home.clone()), || Some(tmp.clone()))
            .expect("runs from the temporary folder");
        let dir = tmp.join(TMP_CACHE_DIR);
        assert_eq!(got.path, dir.join(f.packed().cache_name()));
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&got.path), 0o600, "the temporary folder's copy is its owner's only");
        let out = run_as_front(&got, &["a b", ""], b"hello\n");
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a b|\nin:hello\n");
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0, "nothing was made in the home");
        remove_refused(&home);
        fs::remove_dir_all(&tmp).unwrap();
    }

    /// No cache anywhere (the K2 home refused, and no usable `TMPDIR`: none,
    /// a relative one, or one where the cache folder can't be made): the
    /// command still runs, fed to bash from memory through a pipe, never
    /// failing; the script's own exit code, arguments and stdin come
    /// through, and nothing is written. A copy larger than a pipe holds
    /// (1 MiB) is fed whole.
    #[cfg(unix)]
    #[test]
    fn with_no_writable_cache_the_script_runs_from_memory() {
        let home = refused_home("refused-mem");
        let blocked_tmp = scratch("tmp-blocked");
        fs::write(blocked_tmp.join(TMP_CACHE_DIR), b"").unwrap();
        for (pad, tmp) in [
            (0, None),
            (0, Some(PathBuf::from("relative/tmp"))),
            (1 << 20, Some(blocked_tmp.clone())),
        ] {
            let f = Fixture::new(&exit7_script(pad));
            let got = script_somewhere(&f.packed(), None, || Ok(home.clone()), || tmp.clone())
                .unwrap_or_else(|e| panic!("pad {pad}, tmp {tmp:?}: {e:?}"));
            assert!(got.path.starts_with("/dev/fd/"), "{:?}", got.path);
            assert!(!got.file.metadata().unwrap().is_file(), "a pipe, no file");
            let out = run_as_front(&got, &["x y", "z"], b"stdin line\nmore\n");
            assert_eq!(out.status.code(), Some(7), "pad {pad}: {out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "x y|z\nin:stdin line\n", "pad {pad}");
        }
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
        assert!(fs::symlink_metadata(blocked_tmp.join(TMP_CACHE_DIR)).unwrap().is_file());
        assert!(!Path::new("relative").exists(), "a relative TMPDIR is never used");
        remove_refused(&home);
        fs::remove_dir_all(&blocked_tmp).unwrap();
    }

    /// No K2 home at all runs from memory too. A file where the cache
    /// folder goes (a broken or tampered home, not a refusal) stays the
    /// one-line error, and so does a broken build's copy: neither runs
    /// from anywhere.
    #[cfg(unix)]
    #[test]
    fn no_home_runs_from_memory_and_a_blocked_home_or_broken_copy_never_runs() {
        let f = Fixture::new(&exit7_script(0));
        let got = script_somewhere(&f.packed(), None, || Err(HomeError::NoUserHome), || None)
            .expect("from memory");
        let out = run_as_front(&got, &["p", "q"], b"s\n");
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        let blocked = scratch("blocked-file");
        fs::write(blocked.join("run"), b"").unwrap();
        let tmp = scratch("tmp-unused");
        let err = script_somewhere(&f.packed(), None, || Ok(blocked.clone()), || Some(tmp.clone()))
            .expect_err("a file in the way is an error");
        assert!(matches!(err, FrontError::Cache { .. }), "{err:?}");
        assert!(!refused_by_system(&err));
        assert!(!tmp.join(TMP_CACHE_DIR).exists(), "no fallback for a blocked home");
        let refused = refused_home("refused-bad");
        let bad = Packed {
            gz: &f.gz,
            blake3: "0000000000000000000000000000000000000000000000000000000000000000",
        };
        let err = script_somewhere(&bad, None, || Ok(refused.clone()), || None).expect_err("broken");
        assert!(matches!(err, FrontError::Packed(_)), "{err:?}");
        remove_refused(&refused);
        fs::remove_dir_all(&blocked).unwrap();
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, m: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(m)).unwrap();
    }

    /// A fresh folder of this user's with an explicit mode, whatever the
    /// umask.
    #[cfg(unix)]
    fn folder(path: &Path, m: u32) -> PathBuf {
        fs::create_dir_all(path).unwrap();
        set_mode(path, m);
        path.to_path_buf()
    }

    #[cfg(unix)]
    fn ino(file: &fs::File) -> u64 {
        use std::os::unix::fs::MetadataExt;
        file.metadata().unwrap().ino()
    }

    /// A cache file of this user's with this build's bytes that its group
    /// or others may write is never run from: someone may hold it open for
    /// writing and change it between the hash and bash's read. It is
    /// replaced by a new file (another inode, the cache's own mode), and a
    /// write through a handle held on the old one changes nothing bash
    /// runs. In the temporary folder (0600) and in the K2 home (0755).
    #[cfg(unix)]
    #[test]
    fn a_cache_file_others_may_write_is_never_run_from() {
        use std::os::unix::fs::MetadataExt;
        let f = Fixture::new(&exit7_script(0));
        let refused = refused_home("refused-gw");
        for (where_, m) in [("tmp", 0o664), ("tmp", 0o646), ("tmp", 0o666), ("home", 0o664), ("home", 0o777)] {
            let base = folder(&scratch("gw"), 0o700);
            let (dir, want_mode) = if where_ == "tmp" {
                (folder(&base.join(TMP_CACHE_DIR), 0o700), TMP_CACHE_MODE)
            } else {
                folder(&base.join("run"), 0o700);
                (folder(&cache_dir(&base), 0o700), HOME_CACHE_MODE)
            };
            let planted = dir.join(f.packed().cache_name());
            fs::write(&planted, exit7_script(0)).unwrap();
            set_mode(&planted, m);
            let old = fs::metadata(&planted).unwrap().ino();
            // Someone who could write it keeps it open.
            let mut held = fs::OpenOptions::new().write(true).open(&planted).unwrap();
            let got = if where_ == "tmp" {
                script_somewhere(&f.packed(), None, || Ok(refused.clone()), || Some(base.clone()))
            } else {
                script_somewhere(&f.packed(), None, || Ok(base.clone()), || None)
            }
            .unwrap_or_else(|e| panic!("{where_} {m:o}: {e:?}"));
            assert_eq!(got.path, planted, "{where_} {m:o}");
            assert_ne!(ino(&got.file), old, "{where_} {m:o}: the old inode was run");
            assert_eq!(mode(&planted), want_mode, "{where_} {m:o}");
            held.write_all(b"exit 42\n").unwrap();
            drop(held);
            let out = run_as_front(&got, &["a", "b"], b"in\n");
            assert_eq!(out.status.code(), Some(7), "{where_} {m:o}: {out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "a|b\nin:in\n");
            fs::remove_dir_all(&base).unwrap();
        }
        remove_refused(&refused);
    }

    /// A cache folder of this user's that is more open than 0700 (a umask
    /// that leaves group write, or one others may write in) is never an
    /// error: it is made 0700 on its handle and used.
    #[cfg(unix)]
    #[test]
    fn a_cache_folder_of_this_user_s_more_open_than_0700_is_made_private_and_used() {
        let f = Fixture::new(&exit7_script(0));
        let refused = refused_home("refused-open");
        for m in [0o755, 0o770, 0o707, 0o775, 0o777] {
            let tmp = folder(&scratch("tmpdir-open"), 0o700);
            let dir = folder(&tmp.join(TMP_CACHE_DIR), m);
            let got = script_somewhere(&f.packed(), None, || Ok(refused.clone()), || Some(tmp.clone()))
                .unwrap_or_else(|e| panic!("mode {m:o}: {e:?}"));
            assert_eq!(got.path, dir.join(f.packed().cache_name()), "mode {m:o}");
            assert_eq!(mode(&dir), 0o700, "mode {m:o}: made private");
            let out = run_as_front(&got, &["c", "d"], b"x\n");
            assert_eq!(out.status.code(), Some(7), "mode {m:o}: {out:?}");
            fs::remove_dir_all(&tmp).unwrap();
            // The K2 home's own folder the same way (no fallback needed).
            let home = folder(&scratch("home-open"), 0o700);
            folder(&home.join("run"), 0o700);
            let cli = folder(&cache_dir(&home), m);
            let got = script(&f.packed(), None, || Ok(home.clone())).unwrap_or_else(|e| panic!("home {m:o}: {e:?}"));
            assert_eq!(got.path, cli.join(f.packed().cache_name()));
            assert_eq!(mode(&cli), 0o700, "home {m:o}: made private");
            fs::remove_dir_all(&home).unwrap();
        }
        remove_refused(&refused);
    }

    /// A link where the cache folder goes is never followed, used or
    /// touched, and is never an error: the hand-off goes on, to the
    /// temporary folder from the K2 home, and to the checked pipe from
    /// the temporary folder. (A plain file there stays the one-line
    /// error: `no_home_runs_from_memory_and_a_blocked_home_or_broken_copy_never_runs`.)
    #[cfg(unix)]
    #[test]
    fn a_link_where_the_cache_folder_goes_is_never_used() {
        let f = Fixture::new(&exit7_script(0));
        let base = folder(&scratch("link-folder"), 0o700);
        let elsewhere = folder(&base.join("elsewhere"), 0o700);
        // The K2 home's run/cli is a link.
        let home = folder(&base.join("home"), 0o700);
        folder(&home.join("run"), 0o700);
        std::os::unix::fs::symlink(&elsewhere, cache_dir(&home)).unwrap();
        let err = script(&f.packed(), None, || Ok(home.clone())).expect_err("a link is never used");
        assert!(refused_by_system(&err), "{err:?}");
        // The temporary folder's k5-cli is a link too: the pipe.
        let tmp = folder(&base.join("tmp"), 0o700);
        std::os::unix::fs::symlink(&elsewhere, tmp.join(TMP_CACHE_DIR)).unwrap();
        let got = script_somewhere(&f.packed(), None, || Ok(home.clone()), || Some(tmp.clone())).unwrap();
        assert!(got.path.starts_with("/dev/fd/"), "ran {:?}", got.path);
        let out = run_as_front(&got, &["e", "f"], b"y\n");
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing was written through a link");
        assert_eq!(mode(&elsewhere), 0o700);
        fs::remove_dir_all(&base).unwrap();
    }

    /// A dangling link, or a link to a file, exactly where the K2 home's
    /// cache folder goes is never an error: it is never followed or made
    /// into a folder, the hand-off goes on to the temporary folder and the
    /// command runs, the script's own exit code coming through; with no
    /// temporary folder it runs from the pipe.
    #[cfg(unix)]
    #[test]
    fn a_dangling_link_or_a_link_to_a_file_at_the_home_cache_falls_through_and_runs() {
        let f = Fixture::new(&exit7_script(0));
        let base = folder(&scratch("dangling"), 0o700);
        let file = base.join("a-file");
        fs::write(&file, b"x").unwrap();
        set_mode(&file, 0o600);
        for (what, target) in [("dangling", base.join("no-such-folder")), ("to a file", file.clone())] {
            let home = folder(&base.join(format!("home-{}", what.replace(' ', "-"))), 0o700);
            folder(&home.join("run"), 0o700);
            std::os::unix::fs::symlink(&target, cache_dir(&home)).unwrap();
            let err = script(&f.packed(), None, || Ok(home.clone())).expect_err("a link is never used");
            assert!(refused_by_system(&err), "{what}: {err:?}");
            let tmp = folder(&base.join(format!("tmp-{}", what.replace(' ', "-"))), 0o700);
            let got = script_somewhere(&f.packed(), None, || Ok(home.clone()), || Some(tmp.clone()))
                .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(got.path, tmp.join(TMP_CACHE_DIR).join(f.packed().cache_name()), "{what}");
            let out = run_as_front(&got, &["g", "h"], b"z\n");
            assert_eq!(out.status.code(), Some(7), "{what}: {out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "g|h\nin:z\n");
            let got = script_somewhere(&f.packed(), None, || Ok(home.clone()), || None).unwrap();
            assert!(got.path.starts_with("/dev/fd/"), "{what}: ran {:?}", got.path);
            assert_eq!(run_as_front(&got, &[], b"\n").status.code(), Some(7), "{what}");
            assert!(
                fs::symlink_metadata(cache_dir(&home)).unwrap().file_type().is_symlink(),
                "{what}: the link was left as it was"
            );
        }
        assert!(!base.join("no-such-folder").exists(), "nothing was made through the dangling link");
        assert_eq!(fs::read(&file).unwrap(), b"x");
        fs::remove_dir_all(&base).unwrap();
    }

    /// The handle check itself: another user's folder or file, or one its
    /// group or others may write, is untrusted; this user's with no write
    /// bit for anyone else is trusted, read and search bits aside.
    #[cfg(unix)]
    #[test]
    fn only_this_user_s_handles_that_no_one_else_may_write_are_trusted() {
        // SAFETY: a plain C struct of integers; all zeroes is a valid value.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        st.st_uid = euid();
        for (m, want) in [
            (0o700, None),
            (0o755, None),
            (0o600, None),
            (0o644, None),
            (0o720, Some("writable by others")),
            (0o702, Some("writable by others")),
            (0o666, Some("writable by others")),
        ] {
            st.st_mode = m;
            assert_eq!(untrusted(&st), want, "mode {m:o}");
        }
        st.st_mode = 0o700;
        st.st_uid = euid().wrapping_add(1);
        assert_eq!(untrusted(&st), Some("owned by another user"));
        // And the refusal it makes goes round, as a fence's does.
        let err = FrontError::Cache {
            path: PathBuf::from("x"),
            err: io::Error::new(io::ErrorKind::PermissionDenied, "owned by another user"),
        };
        assert!(refused_by_system(&err));
    }
}

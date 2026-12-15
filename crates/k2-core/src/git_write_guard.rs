//! No program from a repository's own git settings runs through K2's git
//! writes in a workspace nobody trusted (0.46.18, Steward).
//!
//! libgit2 never ran outside programs from config. The person's git does:
//! a `.git/config` (or a file it includes, or `config.worktree`) can name
//! a filter (`clean`, `smudge`, `process`) that runs on stage, checkout and
//! restore, a merge driver that runs on merge, and other programs. K2's
//! writes already turn hooks and fsmonitor off ([`crate::git_safe`]); this
//! guard covers the rest: before any write, [`check`] reads the
//! repository side of the config (never global or system config) and,
//! when it names a program, refuses unless the workspace is folder-trusted
//! ([`crate::cli_folder_trust::gate`]) or K2 made the repository on this
//! machine ([`mark_k2_made`]). A clone from another server is never
//! K2-made: the record lives in this machine's K2 home, not in the repo.
//! The record holds only while the repository's own settings
//! (its config files and `info/attributes`) are byte for byte what they
//! were when K2 made it, so a program named in them afterwards (by an
//! agent in its own repo, say) is checked like in any other repository;
//! the record goes when the folder is retired or a hire rolls back.
//!
//! The config is read with gix-config, as git reads it (any bytes, a BOM,
//! quoted subsections), and the guard fails closed: a config file or
//! include it can't read, parse or resolve counts as naming a program, and
//! a repository it can't open (one git may still open) is refused too.
//!
//! The refusal names the keys, never their values, and nothing runs.
//!
//! **Reads.** K2's own reads that still run git (the AI-commit
//! context, the worktree sidecar's log and refs, `k2 compute run`'s refs)
//! don't refuse: [`read_overrides`] walks the same repository-side config
//! and, unless the workspace is trusted or K2-made, returns one `-c`
//! setting per program key it found that turns that key off for that one
//! git process ([`neutral`]), plus every transport off. Global and system
//! config keep working: only the names the repository's own config uses
//! are overridden. A config the walk can't read, a key with no neutral
//! form, or a repository K2 can't open is refused (fail closed).

use std::path::{Path, PathBuf};

use gix::bstr::{BStr, BString, ByteSlice};

use crate::cli_folder_trust::gate;

/// Includes followed at most this deep (git's own limit is 10).
const MAX_INCLUDE_DEPTH: usize = 10;

/// Does `key` (git's form: `section[.subsection].name`) name a program git
/// runs on its own? `value` tells a boolean `core.fsmonitor` (git's
/// built-in monitor, no program) from a path, and a boolean `pager.<cmd>`
/// from a pager command.
pub fn names_program(key: &str, value: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('.').collect();
    let (section, name, sub) = (parts[0], *parts.last().unwrap_or(&""), parts.len() >= 3);
    match (section, name) {
        ("filter", "clean" | "smudge" | "process") => sub,
        ("merge", "driver") => sub,
        ("diff", "command" | "textconv") => sub,
        ("diff", "external") => !sub,
        ("core", "sshcommand" | "gitproxy" | "askpass" | "editor" | "pager" | "hookspath" | "alternaterefscommand") => !sub,
        ("core", "fsmonitor") => !sub && !is_git_bool(value),
        ("credential", "helper") => true,
        ("gpg", "program" | "defaultkeycommand") => true,
        ("sequence", "editor") => !sub,
        ("interactive", "difffilter") => !sub,
        ("pager", _) => parts.len() == 2 && !is_git_bool(value),
        ("trailer", "command" | "cmd") => sub,
        ("difftool" | "mergetool", "cmd") => sub,
        ("remote", "uploadpack" | "receivepack") => sub,
        _ => false,
    }
}

fn is_git_bool(v: &str) -> bool {
    matches!(v.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0" | "")
}

fn is_include(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower == "include.path" || (lower.starts_with("includeif.") && lower.ends_with(".path"))
}

/// The `(section[.subsection].name, value)` entries of one git config file,
/// parsed by gix-config as git parses it: a UTF-8 BOM skipped, any bytes
/// (not only UTF-8), quoted subsections with `]` or escapes in them, keys
/// on the header's own line, values continued over lines. Section and
/// name are lowercased, the subsection kept; a key with no `=` reads as
/// an empty value (a boolean to [`names_program`]). A file gix-config can't parse is an `Err`: the guard counts it
/// as naming a program, the trust scan reports it.
pub(crate) fn config_entries(bytes: &[u8]) -> Result<Vec<(String, BString)>, String> {
    let file = gix::config::File::from_bytes_no_includes(bytes, gix::config::file::Metadata::api(), Default::default())
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for section in file.sections() {
        let header = section.header();
        let name = header.name().to_str_lossy().to_ascii_lowercase();
        // git joins a dotted section name and a quoted subsection the same
        // way (`[filter.a "b"]` is driver `a.b`), so the key is built as
        // git builds it and [`names_program`] splits it at the first and
        // last dot.
        let prefix = match header.subsection_name() {
            Some(sub) => format!("{name}.{}", sub.to_str_lossy()),
            None => name,
        };
        let body = section.body();
        let mut seen: Vec<String> = Vec::new();
        for value_name in body.value_names() {
            let lower = value_name.to_ascii_lowercase();
            if seen.contains(&lower) {
                continue;
            }
            seen.push(lower.clone());
            let key = format!("{prefix}.{lower}");
            let values = body.values(&lower);
            if values.is_empty() {
                out.push((key, BString::default()));
            } else {
                out.extend(values.into_iter().map(|v| (key.clone(), v)));
            }
        }
    }
    Ok(out)
}

/// An include's path, as git resolves it: `~/` (or `~`) from HOME,
/// relative to the including file's folder. `Err` when K2 can't resolve it
/// the way git would (`~user/`, `%(prefix)/`, an empty or unrepresentable
/// path): such an include counts as naming a program.
fn include_target(from: &Path, value: &BStr) -> Result<PathBuf, ()> {
    if value.is_empty() || value.starts_with(b"%(") {
        return Err(());
    }
    let path = bytes_path(value)?;
    let text = path.to_string_lossy().to_string();
    if text == "~" || text.starts_with("~/") {
        let home = std::env::var_os("HOME").ok_or(())?;
        return Ok(PathBuf::from(home).join(text[1..].trim_start_matches('/')));
    }
    if text.starts_with('~') {
        return Err(());
    }
    Ok(if path.is_absolute() { path } else { from.parent().unwrap_or(Path::new(".")).join(path) })
}

#[cfg(unix)]
fn bytes_path(v: &BStr) -> Result<PathBuf, ()> {
    use std::os::unix::ffi::OsStrExt;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(v)))
}

#[cfg(not(unix))]
fn bytes_path(v: &BStr) -> Result<PathBuf, ()> {
    v.to_str().map(PathBuf::from).map_err(|_| ())
}

/// Walk one config file and every file it includes (each include followed
/// whatever its `includeIf` condition: a superset of what git reads), and
/// push program keys into `out`. Fails closed: a file that exists but
/// can't be read or parsed, an include K2 can't resolve, and one past
/// git's depth each push an entry, so the guard refuses. A missing file is
/// skipped, as git skips it.
/// The most of one config file the walk reads; a bigger one can't be read.
pub const MAX_CONFIG_FILE: u64 = 1 << 20;

/// One settings file's bytes: `Ok(None)` when it isn't there, `Err` when it
/// is there but isn't a regular file (a folder, a FIFO, a device such as
/// `/dev/zero`), is over [`MAX_CONFIG_FILE`], or can't be read. It is
/// opened without blocking (a FIFO swapped in after the check can't hang
/// the guard) and checked again once open.
pub(crate) fn read_settings_file(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    use std::io::Read;
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() && m.len() <= MAX_CONFIG_FILE => {}
        Ok(_) => return Err(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let f = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(());
    }
    let mut bytes = Vec::new();
    f.take(MAX_CONFIG_FILE + 1).read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.len() as u64 > MAX_CONFIG_FILE {
        return Err(());
    }
    Ok(Some(bytes))
}

fn read_file(path: &Path, label: &str, depth: usize, out: &mut Vec<String>) {
    let bytes = match read_settings_file(path) {
        Ok(Some(b)) => b,
        Ok(None) => return,
        Err(()) => {
            out.push(format!("{label} (can't be read)"));
            return;
        }
    };
    let Ok(entries) = config_entries(&bytes) else {
        out.push(format!("{label} (can't be parsed)"));
        return;
    };
    for (key, value) in entries {
        if names_program(&key, &value.to_str_lossy()) {
            out.push(key);
        } else if is_include(&key) {
            match include_target(path, value.as_bstr()) {
                Err(()) => out.push(format!("{key} (can't be followed)")),
                Ok(_) if depth >= MAX_INCLUDE_DEPTH => out.push(format!("{key} (too deep)")),
                Ok(t) => read_file(&t, &key, depth + 1, out),
            }
        }
    }
}

/// The program-naming keys in `repo`'s own config: `<common dir>/config`,
/// the git dir's own `config` (a linked worktree's), `config.worktree` in
/// either (read whether or not `extensions.worktreeConfig` is on), and
/// every file they include. Sorted, once each. Never global or system
/// config. A file that can't be read or parsed is listed too (fail closed).
pub fn program_keys(repo: &gix::Repository) -> Vec<String> {
    let common = repo.common_dir().to_path_buf();
    let git_dir = repo.git_dir().to_path_buf();
    let mut files: Vec<PathBuf> = Vec::new();
    for f in [common.join("config"), git_dir.join("config"), git_dir.join("config.worktree"), common.join("config.worktree")] {
        if !files.contains(&f) {
            files.push(f);
        }
    }
    let mut out = Vec::new();
    for f in &files {
        let label = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "config".into());
        read_file(f, &label, 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// What the guard found at a folder.
enum Found {
    /// No repository at or above the folder: nothing to check.
    NotARepo,
    Repo(Box<gix::Repository>),
    /// A repository is there, but K2 can't open it the way git will (gix
    /// refuses it, or git would take a nearer `.git` than gix did). The
    /// folder is the one holding the nearest `.git`, else the one asked.
    Unopenable(PathBuf),
}

/// The folder at or above `dir` that holds a `.git` entry (a directory, a
/// worktree's `.git` file, or anything else by that name), canonical.
pub(crate) fn nearest_dot_git(dir: &Path) -> Option<PathBuf> {
    let start = dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    start.ancestors().find(|a| std::fs::symlink_metadata(a.join(".git")).is_ok()).map(Path::to_path_buf)
}

/// Tell "not a repository" (nothing to check) from "a repository K2 can't
/// open" (refused, see [`check`]).
fn find(dir: &Path) -> Found {
    let nearest = nearest_dot_git(dir);
    match crate::gitx::discover(dir) {
        Ok(repo) => {
            // git takes the nearest `.git`; gix opening one further up (or
            // a bare repo) means it skipped the one git will use.
            if let Some(n) = &nearest {
                let workdir = repo.workdir().and_then(|w| dunce::canonicalize(w).ok());
                if workdir.as_ref() != Some(n) {
                    return Found::Unopenable(n.clone());
                }
            }
            Found::Repo(Box::new(repo))
        }
        Err(_) => match nearest {
            None if !crate::gitx::repository_above(dir) => Found::NotARepo,
            Some(n) => Found::Unopenable(n),
            None => Found::Unopenable(dir.to_path_buf()),
        },
    }
}

// ── K2-made repositories ────────────────────────────────────────────────

fn made_list() -> Option<PathBuf> {
    crate::paths::k2_home_opt().map(|h| h.join("git-made-repos"))
}

fn canonical(p: &Path) -> String {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_string()
}

/// The repository-side files whose bytes decide what git may run: its
/// config files (as [`program_keys`] reads them) and `info/attributes`.
fn settings_files(repo: &gix::Repository) -> Vec<PathBuf> {
    let common = repo.common_dir().to_path_buf();
    let git_dir = repo.git_dir().to_path_buf();
    let mut files: Vec<PathBuf> = Vec::new();
    for f in [
        common.join("config"),
        git_dir.join("config"),
        git_dir.join("config.worktree"),
        common.join("config.worktree"),
        common.join("info").join("attributes"),
        git_dir.join("info").join("attributes"),
    ] {
        if !files.contains(&f) {
            files.push(f);
        }
    }
    files
}

/// A fingerprint of [`settings_files`] as they are now (a missing file
/// counts as missing; one that can't be read gives `None`).
fn settings_fingerprint(repo: &gix::Repository) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for f in settings_files(repo) {
        h.update(f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default().as_bytes());
        h.update([0u8]);
        match read_settings_file(&f) {
            Ok(Some(b)) => {
                h.update(b"present\0");
                h.update((b.len() as u64).to_le_bytes());
                h.update(&b);
            }
            Ok(None) => h.update(b"missing\0"),
            Err(()) => return None,
        }
    }
    Some(format!("{:x}", h.finalize()))
}

/// Does the repository's own config include another file? An included
/// file can change without the config's bytes changing, so such a
/// repository is never recorded as K2-made.
fn has_include(repo: &gix::Repository) -> bool {
    settings_files(repo).iter().filter(|f| f.file_name().is_some_and(|n| n != "attributes")).any(|f| match read_settings_file(f) {
        Ok(Some(b)) => config_entries(&b).map(|e| e.iter().any(|(k, _)| is_include(k))).unwrap_or(true),
        Ok(None) => false,
        Err(()) => true,
    })
}

fn test_home_guard(list: &Path) -> bool {
    // A test never writes into the developer's real K2 home.
    #[cfg(any(test, feature = "test-util"))]
    if !list.starts_with(std::env::temp_dir())
        && !list.starts_with(dunce::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir()))
    {
        return false;
    }
    let _ = list;
    true
}

fn write_list(list: &Path, lines: &[String]) {
    if let Some(dir) = list.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" };
    if let Err(e) = crate::fs_atomic::atomic_write_str(list, &body) {
        log_debug!("[git] couldn't record a repository made by {}: {e}", crate::brand::PRODUCT_NAME);
    }
}

/// Record that K2 made the repository whose git dir holds `workdir` (its
/// `git init`, on this machine), with a fingerprint of the repository's
/// own settings as they are now ([`settings_fingerprint`]): the record
/// holds only while those settings are unchanged. A fresh repository names
/// no program, so it passes; any later edit to its config or
/// `info/attributes` (an agent's own, say) loses the record, and the guard
/// checks the repository like any other. Not recorded: a repository whose
/// config already names a program or includes another file. Errors are
/// logged and ignored: a missing record only means the guard checks.
pub fn mark_k2_made(workdir: &Path) {
    let Ok(repo) = crate::gitx::open(workdir) else { return };
    let Some(list) = made_list() else { return };
    if !test_home_guard(&list) {
        return;
    }
    if !program_keys(&repo).is_empty() || has_include(&repo) {
        return;
    }
    let Some(fp) = settings_fingerprint(&repo) else { return };
    let path = canonical(repo.common_dir());
    let mut lines: Vec<String> = std::fs::read_to_string(&list)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split('\t').next() != Some(path.as_str()))
        .map(str::to_string)
        .collect();
    lines.push(format!("{path}\t{fp}"));
    write_list(&list, &lines);
}

/// Did K2 make this repository on this machine, and are its own settings
/// still exactly as they were then? A record without a fingerprint (from
/// 0.46.18) never counts.
pub fn is_k2_made(repo: &gix::Repository) -> bool {
    let Some(list) = made_list() else { return false };
    let path = canonical(repo.common_dir());
    let Some(fp) = std::fs::read_to_string(list)
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.split_once('\t').filter(|(p, _)| *p == path).map(|(_, f)| f.to_string()))
    else {
        return false;
    };
    settings_fingerprint(repo).is_some_and(|now| now == fp)
}

/// Tests' bite only: record the repository at `workdir` as K2-made with
/// its settings as they are now, whatever they name.
#[cfg(any(test, feature = "test-util"))]
pub fn record_k2_made_as_is_for_tests(workdir: &Path) {
    let repo = crate::gitx::open(workdir).expect("open the repo to record");
    let list = made_list().expect("a home folder");
    assert!(test_home_guard(&list), "a test records only into a temp home folder");
    let path = canonical(repo.common_dir());
    let fp = settings_fingerprint(&repo).expect("fingerprint");
    let mut lines: Vec<String> = std::fs::read_to_string(&list)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split('\t').next() != Some(path.as_str()))
        .map(str::to_string)
        .collect();
    lines.push(format!("{path}\t{fp}"));
    write_list(&list, &lines);
}

/// Forget every K2-made record for a repository at or under `folder` (an
/// agent retired and archived, a hire rolled back): a later repository at
/// the same path is never K2-made by inheritance.
pub fn forget_k2_made(folder: &Path) {
    let Some(list) = made_list() else { return };
    if !test_home_guard(&list) {
        return;
    }
    let Ok(text) = std::fs::read_to_string(&list) else { return };
    let root = PathBuf::from(canonical(folder));
    let lines: Vec<String> = text
        .lines()
        .filter(|l| !Path::new(l.split('\t').next().unwrap_or_default()).starts_with(&root))
        .map(str::to_string)
        .collect();
    if lines.len() != text.lines().count() {
        write_list(&list, &lines);
    }
}

/// Has a person trusted the workspace at `workdir` (folder trust)?
pub fn is_trusted(workdir: &Path) -> bool {
    let path = workdir.to_string_lossy().to_string();
    match gate::check(&path) {
        // Risky, and a person's decision covers it.
        gate::Outcome::Granted { clean: false, .. } => true,
        // The scan saw nothing risky (it reads only `.git/config`): trusted
        // only when a person decided anyway.
        gate::Outcome::Granted { scope, clean: true } => {
            let db = crate::db::shared();
            let conn = db.lock();
            matches!(
                gate::load_row(&conn, &scope).ok().flatten().and_then(|r| r.decision),
                Some(gate::Decision::Once | gate::Decision::Always)
            )
        }
        _ => false,
    }
}

/// `Ok` when K2's git may write in the repository holding `dir`; else
/// `git_config_runs_programs: …` naming the keys and how to trust the
/// workspace. A folder that isn't a repository has nothing to check; a
/// repository K2 can't open (git may still open it and run what it names)
/// is refused until the workspace is trusted, like one whose config names
/// a program or can't be read.
pub fn check(dir: &Path) -> Result<(), String> {
    let (workdir, what) = match find(dir) {
        Found::NotARepo => return Ok(()),
        Found::Unopenable(folder) => (folder, format!("{} can't open this repository to read them", crate::brand::PRODUCT_NAME)),
        Found::Repo(repo) => {
            let keys = program_keys(&repo);
            if keys.is_empty() || is_k2_made(&repo) {
                return Ok(());
            }
            let workdir = repo.workdir().map(Path::to_path_buf).unwrap_or_else(|| dir.to_path_buf());
            (workdir, keys.join(", "))
        }
    };
    if is_trusted(&workdir) {
        return Ok(());
    }
    Err(refusal(&workdir, &what))
}

/// The `git_config_runs_programs: …` text for the repository at `workdir`.
fn refusal(workdir: &Path, what: &str) -> String {
    let folder = workdir.to_string_lossy().to_string();
    format!(
        "{}: this repository's own git settings may run programs ({what}), and this workspace isn't trusted, so {} won't run git here. \
         Trust the workspace first: on its trust card, or {}",
        crate::git::refusal::GIT_CONFIG_RUNS_PROGRAMS,
        crate::brand::PRODUCT_NAME,
        gate::decide_hint(&folder)
    )
}

// ── K2's own reads ────────────────────────────────────────────

/// `core.hooksPath`'s neutral value (as in [`crate::git_safe`]).
#[cfg(windows)]
const NULL_HOOKS_PATH: &str = "NUL";
#[cfg(not(windows))]
const NULL_HOOKS_PATH: &str = "/dev/null";

/// Every transport off for one K2 read: git can't reach a remote, so
/// nothing that only runs while talking to one (`core.sshCommand`,
/// `core.gitProxy`, `remote.<x>.uploadpack`, credential helpers, askpass)
/// can start. The named protocols are listed too, because a repository's
/// own `protocol.<name>.allow` outranks `protocol.allow`.
pub const NO_TRANSPORT: [(&str, &str); 7] = [
    ("protocol.allow", "never"),
    ("protocol.file.allow", "never"),
    ("protocol.git.allow", "never"),
    ("protocol.ssh.allow", "never"),
    ("protocol.http.allow", "never"),
    ("protocol.https.allow", "never"),
    ("protocol.ext.allow", "never"),
];

/// The settings that turn one program key (a [`names_program`] key as
/// [`program_keys`] lists it: section and name lowercase, subsection as
/// written) off for one git process, given on the command line where they
/// outrank the repository's own config. `None`: no neutral form (the caller
/// refuses). Each value is one git treats as "nothing to run":
///
/// - `filter.<x>.clean|smudge|process` empty, and `filter.<x>.required`
///   false so the empty filter isn't an error;
/// - `merge.<x>.driver`, `diff.<x>.command|textconv`, `diff.external`
///   empty (K2's diffs also pass `--no-ext-diff --no-textconv`);
/// - `core.fsmonitor` false; `core.hooksPath` the null device;
/// - `core.pager` `cat` and `pager.<cmd>` false (K2's git has no terminal
///   and runs with `GIT_PAGER=cat` too); `core.editor`, `sequence.editor`
///   `:` (git's "no editor");
/// - `credential[.<url>].helper` empty (clears the list), `core.askPass`,
///   `core.alternateRefsCommand`, `gpg[.<fmt>].defaultKeyCommand`,
///   `interactive.diffFilter`, `trailer.<x>.command|cmd`,
///   `difftool|mergetool.<x>.cmd` empty; `gpg[.<fmt>].program` git's own
///   default; `core.sshCommand` `ssh`, `core.gitProxy` `none`,
///   `remote.<x>.uploadpack|receivepack` git's own programs (and
///   [`NO_TRANSPORT`] keeps every transport off anyway).
///
/// A legacy `[section.Sub]` header names the lowercase subsection to git,
/// so a subsection with capitals is set in both spellings.
pub fn neutral(key: &str) -> Option<Vec<(String, String)>> {
    let first = key.find('.')?;
    let last = key.rfind('.')?;
    let section = key[..first].to_ascii_lowercase();
    let name = key[last + 1..].to_ascii_lowercase();
    let sub = (last > first).then(|| &key[first + 1..last]);
    // A key git's `-c` can't carry exactly (it splits at the first `=`).
    if key.contains('=') || key.contains('\n') || key.contains('\0') || name.is_empty() {
        return None;
    }
    let subs: Vec<String> = match sub {
        Some(s) if s.to_ascii_lowercase() != s => vec![s.to_string(), s.to_ascii_lowercase()],
        Some(s) => vec![s.to_string()],
        None => Vec::new(),
    };
    let in_sub = |n: &str, v: &str| -> Vec<(String, String)> {
        subs.iter().map(|s| (format!("{section}.{s}.{n}"), v.to_string())).collect()
    };
    let plain = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
    let out = match (section.as_str(), name.as_str(), sub.is_some()) {
        ("filter", "clean" | "smudge" | "process", true) => {
            let mut v = in_sub(&name, "");
            v.extend(in_sub("required", "false"));
            v
        }
        ("merge", "driver", true) => in_sub("driver", ""),
        ("diff", "command" | "textconv", true) => in_sub(&name, ""),
        ("diff", "external", false) => plain("diff.external", ""),
        ("core", "fsmonitor", false) => plain("core.fsmonitor", "false"),
        ("core", "hookspath", false) => plain("core.hooksPath", NULL_HOOKS_PATH),
        ("core", "pager", false) => plain("core.pager", "cat"),
        ("core", "editor", false) => plain("core.editor", ":"),
        ("sequence", "editor", false) => plain("sequence.editor", ":"),
        ("core", "askpass", false) => plain("core.askPass", ""),
        ("core", "sshcommand", false) => plain("core.sshCommand", "ssh"),
        ("core", "gitproxy", false) => plain("core.gitProxy", "none"),
        ("core", "alternaterefscommand", false) => plain("core.alternateRefsCommand", ""),
        ("credential", "helper", false) => plain("credential.helper", ""),
        ("credential", "helper", true) => in_sub("helper", ""),
        ("gpg", "program", false) => plain("gpg.program", "gpg"),
        ("gpg", "program", true) => {
            let default = match sub.map(str::to_ascii_lowercase).as_deref() {
                Some("ssh") => "ssh-keygen",
                Some("x509") => "gpgsm",
                _ => "gpg",
            };
            in_sub("program", default)
        }
        ("gpg", "defaultkeycommand", false) => plain("gpg.defaultKeyCommand", ""),
        ("gpg", "defaultkeycommand", true) => in_sub("defaultKeyCommand", ""),
        ("interactive", "difffilter", false) => plain("interactive.diffFilter", ""),
        ("pager", cmd, false) => plain(&format!("pager.{cmd}"), "false"),
        ("trailer", "command" | "cmd", true) => in_sub(&name, ""),
        ("difftool" | "mergetool", "cmd", true) => in_sub("cmd", ""),
        ("remote", "uploadpack", true) => in_sub("uploadpack", "git-upload-pack"),
        ("remote", "receivepack", true) => in_sub("receivepack", "git-receive-pack"),
        _ => return None,
    };
    Some(out)
}

/// What K2's own git read in `dir` must add on the command line: nothing
/// for a folder outside any repository, a repository whose own config names
/// no program, or one the person trusted or K2 made; otherwise the
/// [`neutral`] settings for every program key [`program_keys`] found
/// (includes followed), then [`NO_TRANSPORT`]. `Err` (`git_config_runs_programs`)
/// when the walk fails closed (a config file or include it can't read,
/// parse or follow), a key has no neutral form, or K2 can't open the
/// repository git would use; the caller doesn't run git then.
pub fn read_overrides(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let repo = match find(dir) {
        Found::NotARepo => return Ok(Vec::new()),
        Found::Unopenable(folder) => {
            if is_trusted(&folder) {
                return Ok(Vec::new());
            }
            return Err(refusal(&folder, &format!("{} can't open this repository to read them", crate::brand::PRODUCT_NAME)));
        }
        Found::Repo(repo) => repo,
    };
    let keys = program_keys(&repo);
    if keys.is_empty() || is_k2_made(&repo) {
        return Ok(Vec::new());
    }
    let workdir = repo.workdir().map(Path::to_path_buf).unwrap_or_else(|| dir.to_path_buf());
    if is_trusted(&workdir) {
        return Ok(Vec::new());
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut stuck: Vec<String> = Vec::new();
    for k in &keys {
        match neutral(k) {
            Some(pairs) => {
                for p in pairs {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
            None => stuck.push(k.clone()),
        }
    }
    if !stuck.is_empty() {
        return Err(refusal(&workdir, &stuck.join(", ")));
    }
    out.extend(NO_TRANSPORT.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::names_program;
    use crate::git_fixture as fx;

    /// The K2-made record and the trust lookup compare one path form on
    /// every system: marked through one spelling (a `..` detour, or the
    /// temp dir as given: /var on macOS), found through another (the
    /// canonical one), and never stored as a Windows verbatim `\\?\` path.
    #[test]
    fn made_and_trusted_compare_one_path_form() {
        let _home = crate::test_env::TempHome::new();
        crate::db::init_for_tests();
        let d = fx::init("guard-forms");
        std::fs::create_dir_all(d.join("sub")).expect("sub");
        let detour = d.join("sub").join("..");
        let canonical = dunce::canonicalize(&d).expect("canonical");

        super::mark_k2_made(&detour);
        let list = std::fs::read_to_string(super::made_list().expect("K2 home")).expect("the K2-made record");
        assert_eq!(list.lines().count(), 1, "{list}");
        assert!(!list.contains(r"\\?\"), "no verbatim path: {list}");
        assert!(!list.contains(".."), "resolved: {list}");
        for spelling in [&d, &detour, &canonical] {
            let repo = crate::gitx::discover(spelling).expect("repo");
            assert!(super::is_k2_made(&repo), "found through {}", spelling.display());
        }
        super::mark_k2_made(&canonical);
        let again = std::fs::read_to_string(super::made_list().expect("K2 home")).expect("record");
        assert_eq!(again, list, "the same repository is recorded once, in one form");

        // Trust decided through one spelling holds through the others.
        std::fs::write(d.join(".git/config"), {
            let mut t = std::fs::read_to_string(d.join(".git/config")).expect("config");
            t.push_str("[filter \"x\"]\n\tclean = cat\n");
            t
        })
        .expect("config");
        for spelling in [&d, &detour, &canonical] {
            assert!(!super::is_trusted(spelling), "untrusted through {}", spelling.display());
        }
        crate::cli_folder_trust::gate::decide(&d.to_string_lossy(), crate::cli_folder_trust::gate::Decision::Always, "owner", None)
            .expect("trust");
        for spelling in [&d, &detour, &canonical] {
            assert!(super::is_trusted(spelling), "trusted through {}", spelling.display());
        }
    }

    #[test]
    fn every_program_key_counts_in_any_case() {
        for k in [
            "filter.x.clean", "filter.x.smudge", "filter.x.process", "Filter.x.CLEAN",
            "merge.x.driver", "diff.x.command", "diff.x.textconv", "diff.external",
            "core.sshCommand", "core.gitProxy", "core.askPass", "core.editor", "core.pager", "core.hooksPath",
            "credential.helper", "credential.https://example.com.helper",
            "gpg.program", "gpg.ssh.program", "gpg.x509.program", "sequence.editor",
            "gpg.ssh.defaultKeyCommand", "core.alternateRefsCommand", "interactive.diffFilter",
            "pager.log", "trailer.sign.command", "trailer.sign.cmd", "difftool.x.cmd", "mergetool.x.cmd",
            "remote.origin.uploadpack", "remote.origin.receivepack", "filter.a]b.clean", "filter.a.b.clean",
        ] {
            assert!(names_program(k, "/some/program"), "{k}");
        }
        assert!(names_program("core.fsmonitor", "/some/hook"));
        for (k, v) in [
            ("core.fsmonitor", "true"),
            ("core.fsmonitor", "false"),
            ("pager.log", "false"),
            ("filter.lfs.required", "true"),
            ("merge.ff", "only"),
            ("diff.renames", "true"),
            ("user.name", "x"),
            ("core.autocrlf", "true"),
            ("remote.origin.url", "https://example.com/x.git"),
        ] {
            assert!(!names_program(k, v), "{k} = {v}");
        }
    }

    /// Every key the walk counts as a program has a neutral form (else a
    /// read refuses), keyed as git reads `-c`; a key `-c` can't carry, and
    /// one the walk lists as unreadable, have none.
    #[test]
    fn every_program_key_has_a_neutral_form() {
        for k in [
            "filter.x.clean", "filter.x.smudge", "filter.x.process", "merge.x.driver", "diff.x.command", "diff.x.textconv",
            "diff.external", "core.sshcommand", "core.gitproxy", "core.askpass", "core.editor", "core.pager", "core.hookspath",
            "credential.helper", "credential.https://example.com.helper", "gpg.program", "gpg.ssh.program", "gpg.x509.program",
            "sequence.editor", "gpg.ssh.defaultkeycommand", "core.alternaterefscommand", "interactive.difffilter", "pager.log",
            "trailer.sign.command", "trailer.sign.cmd", "difftool.x.cmd", "mergetool.x.cmd", "remote.origin.uploadpack",
            "remote.origin.receivepack", "filter.a]b.clean", "filter.a.b.clean", "core.fsmonitor",
        ] {
            assert!(names_program(k, "/some/program"), "{k} is a program key");
            let n = super::neutral(k).unwrap_or_else(|| panic!("{k} has no neutral form"));
            assert!(!n.is_empty(), "{k}");
        }
        let kv = |k: &str| super::neutral(k).expect("neutral");
        assert_eq!(
            kv("filter.Canary.clean"),
            vec![
                ("filter.Canary.clean".to_string(), String::new()),
                ("filter.canary.clean".to_string(), String::new()),
                ("filter.Canary.required".to_string(), "false".to_string()),
                ("filter.canary.required".to_string(), "false".to_string()),
            ]
        );
        assert_eq!(kv("core.fsmonitor"), vec![("core.fsmonitor".to_string(), "false".to_string())]);
        assert_eq!(kv("pager.log"), vec![("pager.log".to_string(), "false".to_string())]);
        assert_eq!(kv("merge.x.driver"), vec![("merge.x.driver".to_string(), String::new())]);
        assert!(super::neutral("filter.a=b.clean").is_none(), "-c splits at '='");
        assert!(super::neutral("include.path (can't be read)").is_none());
        assert!(super::neutral("config (can't be parsed)").is_none());
    }

    fn entries(bytes: &[u8]) -> Vec<(String, String)> {
        super::config_entries(bytes).expect("parses").into_iter().map(|(k, v)| (k, v.to_string())).collect()
    }

    /// The config is read as git reads it, where a line-by-line text reader
    /// went wrong: a BOM, a non-UTF-8 byte, a `]` in a quoted subsection
    /// with the key on the header's line, a dotted section name with a
    /// quoted subsection, a key with no value, a value continued over
    /// lines, an escaped quote in a subsection.
    #[test]
    fn config_entries_read_as_git_reads() {
        let kv = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(entries(b"\xef\xbb\xbf[filter \"x\"]\n\tclean = c\n"), vec![kv("filter.x.clean", "c")]);
        assert_eq!(entries(b"[core]\n# caf\xe9\n[filter \"x\"]\n\tclean = c\n"), vec![kv("filter.x.clean", "c")]);
        assert_eq!(entries(b"[filter \"a]b\"] clean = c\n"), vec![kv("filter.a]b.clean", "c")]);
        assert_eq!(entries(b"[Filter.A \"b\"]\n\tCLEAN = c\n"), vec![kv("filter.a.b.clean", "c")]);
        assert_eq!(entries(b"[core]\n\tfsmonitor\n"), vec![kv("core.fsmonitor", "")]);
        assert!(!names_program("core.fsmonitor", ""), "a bare fsmonitor is git's own monitor");
        let continued = entries(b"[core]\n\tsshCommand = a \\\n b\n");
        assert_eq!(continued.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["core.sshcommand"], "{continued:?}");
        let escaped = entries(b"[filter \"a\\\"]b\"]\n\tclean = c\n");
        assert_eq!(escaped.len(), 1, "{escaped:?}");
        assert!(names_program(&escaped[0].0, &escaped[0].1), "{escaped:?}");
        assert_eq!(
            entries(b"[filter \"x\"]\n\tclean = one\n\tclean = two\n"),
            vec![kv("filter.x.clean", "one"), kv("filter.x.clean", "two")]
        );
        assert!(super::config_entries(b"[filter \"x\"\n\tclean = c\n").is_err(), "an unclosed header doesn't parse");
    }

    /// Fail closed: a config file or include that can't be read, parsed or
    /// resolved is listed as a program key; a missing include is skipped
    /// (git skips it too); every include is followed whatever its
    /// `includeIf` condition.
    #[test]
    fn program_keys_fail_closed() {
        let d = fx::init("guard-keys");
        let cfg = d.join(".git/config");
        let base = std::fs::read(&cfg).expect("config");
        // Opened once, before the config changes: program_keys reads the
        // files from disk itself (gix's own open would refuse some of the
        // configs below, which `check` turns into a refusal of its own).
        let repo = crate::gitx::discover(&d).expect("repo");
        let with = |extra: &[u8]| {
            let mut b = base.clone();
            b.extend_from_slice(extra);
            std::fs::write(&cfg, b).expect("write config");
            super::program_keys(&repo)
        };
        assert!(with(b"").is_empty(), "a fresh repo names no program");
        assert!(with(b"[include]\n\tpath = missing.cfg\n").is_empty(), "a missing include is skipped");
        std::fs::create_dir_all(d.join(".git/adir")).expect("dir");
        assert_eq!(with(b"[include]\n\tpath = adir\n"), vec!["include.path (can't be read)"]);
        std::fs::write(d.join(".git/bad.cfg"), b"[x\n").expect("bad");
        assert_eq!(with(b"[include]\n\tpath = bad.cfg\n"), vec!["include.path (can't be parsed)"]);
        assert_eq!(with(b"[include]\n\tpath = ~nobody/x.cfg\n"), vec!["include.path (can't be followed)"]);
        assert_eq!(with(b"[include]\n\tpath = %(prefix)/x.cfg\n"), vec!["include.path (can't be followed)"]);
        std::fs::write(d.join(".git/f.cfg"), b"[filter \"x\"]\n\tsmudge = s\n").expect("f");
        assert_eq!(with(b"[includeIf \"onbranch:never\"]\n\tpath = f.cfg\n"), vec!["filter.x.smudge"]);
        std::fs::write(d.join(".git/loop.cfg"), b"[include]\n\tpath = loop.cfg\n").expect("loop");
        assert_eq!(with(b"[include]\n\tpath = loop.cfg\n"), vec!["include.path (too deep)"]);
        // Only regular files up to 1 MiB are read: a device (it would grow
        // memory), a FIFO (it would hang every check) and a big file can't
        // be read, and nothing waits on them.
        #[cfg(unix)]
        {
            assert_eq!(with(b"[include]\n\tpath = /dev/zero\n"), vec!["include.path (can't be read)"]);
            let fifo = d.join(".git/fifo.cfg");
            let c = std::ffi::CString::new(fifo.to_str().expect("utf8")).expect("cstring");
            // SAFETY: a valid C string.
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo");
            assert_eq!(with(b"[include]\n\tpath = fifo.cfg\n"), vec!["include.path (can't be read)"]);
        }
        std::fs::write(d.join(".git/big.cfg"), vec![b'#'; (super::MAX_CONFIG_FILE + 1) as usize]).expect("big");
        assert_eq!(with(b"[include]\n\tpath = big.cfg\n"), vec!["include.path (can't be read)"]);
        std::fs::write(&cfg, &base).expect("restore");
        std::fs::write(d.join(".git/config.worktree"), b"[core]\n\tfsmonitor = ./w\n").expect("worktree config");
        assert_eq!(super::program_keys(&repo), vec!["core.fsmonitor"]);
    }
}

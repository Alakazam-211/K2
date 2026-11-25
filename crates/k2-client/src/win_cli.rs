//! Windows: the `k2.cmd` wrapper Install CLI puts on PATH. The `k2` CLI is
//! a bash script, and Windows has no bash of its own, so the wrapper runs
//! it in Git Bash, or says plainly that Git for Windows is needed.
//!
//! Where Git Bash is looked for is written once, in [`GIT_BASH_PLACES`]
//! and [`GIT_BASH_FROM_GIT`]: the wrapper's cmd.exe code is built from
//! them, and [`find_git_bash`] is the same search for Rust (the k5 command
//! line, when it hands a verb to the bash CLI). The module builds on every
//! system so that search is tested everywhere; only Windows uses it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use crate::product_name;

/// Where Git for Windows is downloaded.
pub const GIT_FOR_WINDOWS_URL: &str = "https://git-scm.com/download/win";

/// What a person or agent sees when `k2` can't run.
pub const GIT_BASH_NEEDED: &str =
    concat!(product_name!(), "'s command-line tools need Git for Windows (Git Bash). Download it from https://git-scm.com/download/win , then open a new terminal.");

/// Where Git for Windows puts Git Bash, in the order they are tried: the
/// variable that holds a folder, and the path under it. Machine-wide,
/// 32-bit, per user.
pub const GIT_BASH_PLACES: [(&str, &str); 3] = [
    ("ProgramFiles", r"Git\bin\bash.exe"),
    ("ProgramFiles(x86)", r"Git\bin\bash.exe"),
    ("LOCALAPPDATA", r"Programs\Git\bin\bash.exe"),
];

/// Git Bash from the folder of a `git.exe` found on PATH (scoop and custom
/// folders): Git for Windows keeps `git.exe` in `cmd\` and bash in `bin\`.
pub const GIT_BASH_FROM_GIT: &str = r"..\bin\bash.exe";

/// The `k2.cmd` body that runs `script` in Git Bash. Looks where Git for
/// Windows installs ([`GIT_BASH_PLACES`]), then beside whatever `git.exe`
/// is on PATH ([`GIT_BASH_FROM_GIT`]). Never a bare `bash` from PATH:
/// `System32\bash.exe` is WSL, which would run the CLI inside Linux. No
/// Git Bash: [`GIT_BASH_NEEDED`] on stderr, exit 9009 (cmd.exe's "not
/// recognized").
pub fn cmd_body(script: &str) -> String {
    cmd_body_from(script, &cmd_candidates())
}

/// [`GIT_BASH_PLACES`] as cmd.exe's quoted list: `"%ProgramFiles%\Git\bin\bash.exe" ...`.
fn cmd_candidates() -> String {
    GIT_BASH_PLACES.iter().map(|(var, rel)| format!("\"%{var}%\\{rel}\"")).collect::<Vec<_>>().join(" ")
}

/// [`cmd_body`] with its own list of quoted Git Bash places to try first
/// (tests: Windows re-derives `%ProgramFiles%` for every new process, so a
/// test can't hide the machine's Git by setting it).
fn cmd_body_from(script: &str, candidates: &str) -> String {
    // cmd.exe would read a `)` in the echo as the end of its block.
    let msg = GIT_BASH_NEEDED.replace('(', "^(").replace(')', "^)");
    format!(
        "@echo off\r\n\
         setlocal\r\n\
         set \"K2_SCRIPT={script}\"\r\n\
         set \"K2_BASH=\"\r\n\
         for %%B in ({candidates}) do (\r\n\
           if not defined K2_BASH if exist %%B set \"K2_BASH=%%~B\"\r\n\
         )\r\n\
         if not defined K2_BASH for /f \"delims=\" %%G in ('where git.exe 2^>nul') do (\r\n\
           if not defined K2_BASH if exist \"%%~dpG{GIT_BASH_FROM_GIT}\" set \"K2_BASH=%%~dpG{GIT_BASH_FROM_GIT}\"\r\n\
         )\r\n\
         if not defined K2_BASH (\r\n\
           echo {msg} 1>&2\r\n\
           exit /b 9009\r\n\
         )\r\n\
         \"%K2_BASH%\" \"%K2_SCRIPT%\" %*\r\n\
         exit /b %ERRORLEVEL%\r\n"
    )
}

/// Git Bash on this machine, by the wrapper's search: each of
/// [`GIT_BASH_PLACES`] under its variable, then [`GIT_BASH_FROM_GIT`]
/// from the folder of each `git.exe` on `PATH`, in `PATH`'s order. The
/// first that `is_file` accepts wins. Never a bare `bash` from PATH (that
/// is WSL). Unlike `where`, the current folder is not searched for
/// `git.exe`. `env` reads a variable (Windows ignores case in their
/// names); paths are joined with `\` on every system, so the search is
/// the same wherever it is tested.
pub fn find_git_bash(env: impl Fn(&str) -> Option<OsString>, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let under = |base: OsString, rel: &str| {
        let mut p = base;
        p.push("\\");
        p.push(rel);
        PathBuf::from(p)
    };
    for (var, rel) in GIT_BASH_PLACES {
        if let Some(base) = env(var).filter(|b| !b.is_empty()) {
            let bash = under(base, rel);
            if is_file(&bash) {
                return Some(bash);
            }
        }
    }
    let path = env("PATH")?;
    for dir in path.to_string_lossy().split(';') {
        let dir = dir.trim().trim_matches('"').trim_end_matches('\\');
        if dir.is_empty() || dir.contains('\u{fffd}') {
            continue;
        }
        if is_file(&under(dir.into(), "git.exe")) {
            let bash = under(dir.into(), GIT_BASH_FROM_GIT);
            if is_file(&bash) {
                return Some(bash);
            }
        }
    }
    None
}

// ── The k5 program in the bin folder ────────────────────────────────────
//
// With the owner's "New k5 command (Beta)" switch on and a k5 program in
// the install folder (`cli_install::windows_binary_in_dir_if_on`, the one
// place that decides it), the bin folder holds the program as `k5.exe`
// and `k2.exe` (a hard link to the same file), and K2's `k2.cmd` goes:
// `.EXE` comes before `.CMD` in PATHEXT anyway, but one name, one program.
// Off (or no program, which is every k2-brand install until Authenticode),
// the `.cmd` launchers run the script as before and K2's `.exe` names go.
// Each flip writes the new names before it takes away the old, so a
// command is never missing. The functions build everywhere and are tested
// everywhere; only Windows calls them.

/// The `.cmd` launchers the script install writes: the brand's command,
/// then each alias that announces itself (mode notice). `["k2"]` with the
/// default brand, as before; `["k5", "k2"]` with k5's.
pub fn launcher_names() -> Vec<&'static str> {
    let mut names = vec![crate::brand::CLI_NAME];
    for (name, mode) in crate::brand::CLI_ALIAS_MODES {
        if *mode == crate::brand::AliasMode::Notice && !names.contains(name) {
            names.push(*name);
        }
    }
    names
}

/// The `.exe` names the k5 program runs as: `k5` first (the copy), then
/// [`launcher_names`] (hard links to it). `["k5", "k2"]` with either of
/// our brands.
pub fn program_names() -> Vec<&'static str> {
    let mut names = vec![crate::cli_install::K5_NAME];
    for name in launcher_names() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// True when `path` is a `.cmd` launcher K2 wrote ([`cmd_body`]'s shape),
/// not someone else's file of the same name.
pub fn is_k2_launcher(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    if !meta.is_file() || meta.len() > 16 * 1024 {
        return false;
    }
    let Ok(text) = std::fs::read(path) else { return false };
    let has = |needle: &[u8]| text.windows(needle.len()).any(|w| w == needle);
    text.starts_with(b"@echo off\r\nsetlocal\r\nset \"K2_SCRIPT=")
        && has(b"\"%K2_BASH%\" \"%K2_SCRIPT%\" %*\r\n")
        && has(b"exit /b 9009\r\n")
}

/// True when a command typed as `k2` finds `k2.exe`: PATHEXT (unset is
/// Windows' default, which has it) names `.EXE`, in any case.
pub fn pathext_runs_exe(pathext: Option<&std::ffi::OsStr>) -> bool {
    match pathext {
        None => true,
        Some(v) => v.to_string_lossy().split(';').any(|e| e.trim().eq_ignore_ascii_case(".exe")),
    }
}

/// A name in `dir` for a file on its way in or out: hidden by its dot,
/// unique to this process and moment.
fn side_name(dir: &Path, name: &str, what: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    dir.join(format!(".{name}.{what}-{}-{nanos}", std::process::id()))
}

/// Moves `from` over `to`. When `to` can't be replaced (Windows: a
/// running program), it is renamed aside first (a running program can
/// be), and removed when it can be; [`sweep_aside`] removes it later.
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    let first = match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };
    if std::fs::symlink_metadata(to).is_ok() {
        let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let aside = side_name(to.parent().unwrap_or(Path::new(".")), &name, "old");
        if let Err(e) = std::fs::rename(to, &aside) {
            let _ = std::fs::remove_file(from);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(from, to) {
            // Put the old one back: the name is never left missing.
            let _ = std::fs::rename(&aside, to);
            let _ = std::fs::remove_file(from);
            return Err(e);
        }
        let _ = std::fs::remove_file(&aside);
        return Ok(());
    }
    let _ = std::fs::remove_file(from);
    Err(first)
}

/// Removes what [`replace`] left aside in `dir` (`.<name>.old-…`) once
/// nothing runs it; one still running stays for the next time.
fn sweep_aside(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') && n.contains(".old-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// True when the files at `a` and `b` have the same bytes.
fn same_bytes(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.is_file() && y.is_file() && x.len() == y.len() => {}
        _ => return false,
    }
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// Puts `program` in `bin` under `names`: a copy at the first
/// (`k5.exe`), then each other name a hard link to that copy. A copy, not
/// a link to `program`: the installer replaces `program`, and a link
/// would keep the old one. Each name is written beside and renamed over
/// the old (aside first when it is running), so none is ever missing.
/// Nothing is written when every name already has `program`'s bytes.
/// Returns the first name's path.
pub fn place_programs(bin: &Path, program: &Path, names: &[&str]) -> std::io::Result<PathBuf> {
    let exe = |n: &str| bin.join(format!("{n}.exe"));
    let first = exe(names.first().copied().unwrap_or(crate::cli_install::K5_NAME));
    std::fs::create_dir_all(bin)?;
    sweep_aside(bin);
    if names.iter().all(|n| same_bytes(program, &exe(n))) {
        return Ok(first);
    }
    let first_name = first.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let new = side_name(bin, &first_name, "new");
    if let Err(e) = std::fs::copy(program, &new) {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    replace(&new, &first)?;
    for n in names.iter().skip(1) {
        let new = side_name(bin, &format!("{n}.exe"), "new");
        std::fs::hard_link(&first, &new)?;
        replace(&new, &exe(n))?;
    }
    Ok(first)
}

/// Removes each of `names` (`<name>.exe` in `bin`) that `is_ours` says is
/// K2's k5 program; anything else of that name stays. A running one is
/// renamed aside and removed later ([`sweep_aside`]). Returns what went.
pub fn remove_programs(bin: &Path, names: &[&str], is_ours: impl Fn(&Path) -> bool) -> std::io::Result<Vec<PathBuf>> {
    let mut gone = Vec::new();
    for n in names {
        let p = bin.join(format!("{n}.exe"));
        if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) || !is_ours(&p) {
            continue;
        }
        if std::fs::remove_file(&p).is_err() {
            let aside = side_name(bin, &format!("{n}.exe"), "old");
            std::fs::rename(&p, &aside)?;
            let _ = std::fs::remove_file(&aside);
        }
        gone.push(p);
    }
    Ok(gone)
}

/// Points the commands in `bin` at what they should run. With `program`
/// (the switch on and the k5 program there) and PATHEXT running `.exe`
/// ([`pathext_runs_exe`]): [`place_programs`] under [`program_names`],
/// then K2's own `.cmd` launchers of [`launcher_names`] go. Otherwise:
/// each launcher written for `script` ([`cmd_body`]), then K2's `.exe`
/// names go ([`remove_programs`]). Returns the path `k2`'s brand name
/// now runs (the first launcher, or the program's first name).
pub fn point_commands(
    bin: &Path,
    script: &Path,
    program: Option<&Path>,
    pathext: Option<&std::ffi::OsStr>,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(bin).map_err(|e| format!("mkdir {}: {e}", bin.display()))?;
    if let Some(program) = program.filter(|_| pathext_runs_exe(pathext)) {
        let first = place_programs(bin, program, &program_names())
            .map_err(|e| format!("put the k5 program in {}: {e}", bin.display()))?;
        for n in launcher_names() {
            let cmd = bin.join(format!("{n}.cmd"));
            if is_k2_launcher(&cmd) {
                std::fs::remove_file(&cmd).map_err(|e| format!("remove {}: {e}", cmd.display()))?;
            }
        }
        // The brand's command, `k5.exe` or `k2.exe`.
        let brand = bin.join(format!("{}.exe", crate::brand::CLI_NAME));
        return Ok(if brand.is_file() { brand } else { first });
    }
    let body = cmd_body(&script.display().to_string().replace('/', "\\"));
    let mut first = None;
    for n in launcher_names() {
        let cmd = bin.join(format!("{n}.cmd"));
        std::fs::write(&cmd, &body).map_err(|e| format!("write {}: {e}", cmd.display()))?;
        first.get_or_insert(cmd);
    }
    remove_programs(bin, &program_names(), crate::cli_install::is_k5_binary)
        .map_err(|e| format!("remove the k5 program from {}: {e}", bin.display()))?;
    first.ok_or_else(|| "the brand names no command".to_string())
}

/// The per-user install root on Windows, `%LOCALAPPDATA%\<product>`
/// (`%LOCALAPPDATA%\K2` with the default brand): the app's own folder as
/// the NSIS installer makes it, and where the CLI's `cli\` and `bin\`
/// folders are.
#[cfg(windows)]
pub fn install_root() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or_else(|| "LOCALAPPDATA is not set".to_string())?;
    Ok(PathBuf::from(local).join(crate::brand::PRODUCT_NAME))
}

/// [`point_commands`] for an install whose CLI copy is `root\cli\k2`, with
/// the k5 program looked for in `program_dir` (the app's folder) when the
/// switch is `on`. `Ok(None)` when there is no CLI copy yet: nothing was
/// installed, and the app's install makes it.
pub fn point_installed_commands_at(
    root: &Path,
    program_dir: &Path,
    on: bool,
    pathext: Option<&std::ffi::OsStr>,
) -> Result<Option<PathBuf>, String> {
    // The script keeps the file name it ships under (`cli/k2`) in every
    // brand.
    let script = root.join("cli").join("k2");
    if !script.is_file() {
        return Ok(None);
    }
    let want = crate::cli_install::script_version(&script);
    let program = crate::cli_install::windows_binary_in_dir_if_on(on, program_dir, want.as_deref()).ok();
    point_commands(&root.join("bin"), &script, program.as_deref(), pathext).map(Some)
}

/// [`point_installed_commands_at`] for this user's install, the owner's
/// switch and this process's PATHEXT: the daemon calls it when the switch
/// flips (`program_dir`: its own folder, the app's), and the app's CLI
/// install after it copies the script.
#[cfg(windows)]
pub fn point_installed_commands(program_dir: &Path) -> Result<Option<PathBuf>, String> {
    point_installed_commands_at(
        &install_root()?,
        program_dir,
        crate::cli_install::switch_on(),
        std::env::var_os("PATHEXT").as_deref(),
    )
}

#[cfg(test)]
mod program_tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k2-winprog-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A stand-in k5 program: a PE header and the version marker.
    fn program(dir: &Path, version: &str) -> PathBuf {
        let p = dir.join("app").join("k5-program.exe");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, format!("MZ\x00\x00stub K5_CLI_VERSION={version}\0 end")).unwrap();
        p
    }

    #[test]
    fn our_brand_s_names() {
        assert_eq!(launcher_names()[0], crate::brand::CLI_NAME);
        assert_eq!(program_names()[0], "k5");
        assert!(program_names().contains(&"k2"), "{:?}", program_names());
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(launcher_names(), vec!["k2"], "the default brand writes k2.cmd only, as before");
            assert_eq!(program_names(), vec!["k5", "k2"]);
        }
    }

    #[test]
    fn a_windows_program_is_the_k5_binary_by_its_marker() {
        let d = scratch("pe");
        let p = program(&d, "0.46.18");
        assert!(crate::cli_install::is_k5_binary(&p));
        assert_eq!(crate::cli_install::check_binary(&p, Some("0.46.18")), Ok(()));
        assert!(crate::cli_install::check_binary(&p, Some("0.46.19")).is_err(), "another release's");
        let not = d.join("other.exe");
        fs::write(&not, "MZ\x00\x00 no marker").unwrap();
        assert!(!crate::cli_install::is_k5_binary(&not));
        let script = d.join("k2");
        fs::write(&script, "#!/usr/bin/env bash\nK5_CLI_VERSION=0.46.18\0\n").unwrap();
        assert!(!crate::cli_install::is_k5_binary(&script), "a script is no program");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_install_folder_s_program_counts_only_with_the_switch_on() {
        use crate::cli_install::windows_binary_in_dir_if_on;
        let d = scratch("dir");
        let dir = d.join("app");
        assert!(windows_binary_in_dir_if_on(true, &dir, Some("0.46.18")).is_err(), "none shipped");
        let named = dir.join(format!("k5-{}.exe", "cli"));
        fs::create_dir_all(&dir).unwrap();
        fs::copy(program(&d, "0.46.18"), &named).unwrap();
        assert_eq!(windows_binary_in_dir_if_on(true, &dir, Some("0.46.18")), Ok(named.clone()));
        assert!(windows_binary_in_dir_if_on(false, &dir, Some("0.46.18")).is_err(), "off never names it");
        assert!(windows_binary_in_dir_if_on(true, &dir, Some("0.46.17")).is_err(), "not the script's release");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn pathext_must_run_exe() {
        assert!(pathext_runs_exe(None));
        assert!(pathext_runs_exe(Some(OsStr::new(".COM;.EXE;.BAT;.CMD"))));
        assert!(pathext_runs_exe(Some(OsStr::new(".cmd;.exe"))));
        assert!(!pathext_runs_exe(Some(OsStr::new(".COM;.BAT;.CMD"))));
        assert!(!pathext_runs_exe(Some(OsStr::new(".EXEC"))));
    }

    #[test]
    fn k2_s_launcher_is_known_by_its_shape() {
        let d = scratch("launcher");
        let ours = d.join("k2.cmd");
        fs::write(&ours, cmd_body(r"C:\L\K2\cli\k2")).unwrap();
        assert!(is_k2_launcher(&ours));
        let theirs = d.join("k5.cmd");
        fs::write(&theirs, "@echo off\r\necho someone else's k5\r\n").unwrap();
        assert!(!is_k2_launcher(&theirs));
        assert!(!is_k2_launcher(&d.join("missing.cmd")));
        fs::remove_dir_all(&d).unwrap();
    }

    /// On: k5.exe and k2.exe run the program (one file, two names) and
    /// K2's k2.cmd goes; someone else's .cmd stays. Off: k2.cmd is back
    /// and K2's .exe names go; someone else's k5.exe stays.
    #[test]
    fn the_switch_flips_the_bin_folder_between_the_launchers_and_the_program() {
        let d = scratch("flip");
        let bin = d.join("bin");
        let script = d.join("cli").join("k2");
        let prog = program(&d, "0.46.18");
        let cmd = |n: &str| bin.join(format!("{n}.cmd"));
        let exe = |n: &str| bin.join(format!("{n}.exe"));

        // Off first: the launchers, as the install always wrote them.
        let ran = point_commands(&bin, &script, None, None).unwrap();
        assert_eq!(ran, cmd(crate::brand::CLI_NAME));
        for n in launcher_names() {
            assert!(is_k2_launcher(&cmd(n)), "{n}.cmd");
        }
        let theirs = bin.join("other.cmd");
        fs::write(&theirs, "@echo off\r\n").unwrap();

        // On.
        let ran = point_commands(&bin, &script, Some(&prog), None).unwrap();
        assert_eq!(ran, exe(crate::brand::CLI_NAME));
        for n in program_names() {
            assert_eq!(fs::read(exe(n)).unwrap(), fs::read(&prog).unwrap(), "{n}.exe is the program");
        }
        for n in launcher_names() {
            assert!(!cmd(n).exists(), "K2's {n}.cmd went");
        }
        assert!(theirs.exists());
        // One file: a hard link, not a second copy.
        fs::write(exe("k5"), b"MZ changed").ok();
        assert_eq!(fs::read(exe("k2")).unwrap(), b"MZ changed", "k2.exe is k5.exe");

        // On again with the right bytes back: nothing left aside or new.
        point_commands(&bin, &script, Some(&prog), None).unwrap();
        point_commands(&bin, &script, Some(&prog), None).unwrap();
        let mut names: Vec<String> = fs::read_dir(&bin).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        let mut want: Vec<String> = program_names().iter().map(|n| format!("{n}.exe")).collect();
        want.push("other.cmd".into());
        want.sort();
        assert_eq!(names, want);

        // A PATHEXT without .EXE would never find k2.exe: the launchers stay.
        let ran = point_commands(&bin, &script, Some(&prog), Some(OsStr::new(".COM;.BAT;.CMD"))).unwrap();
        assert_eq!(ran, cmd(crate::brand::CLI_NAME));

        // Off: launchers back, K2's .exe names gone, someone else's stays.
        point_commands(&bin, &script, Some(&prog), None).unwrap();
        fs::remove_file(exe("k5")).unwrap();
        fs::write(exe("k5"), "MZ someone else's k5").unwrap();
        point_commands(&bin, &script, None, None).unwrap();
        assert!(is_k2_launcher(&cmd(crate::brand::CLI_NAME)));
        assert!(!exe("k2").exists(), "K2's k2.exe went");
        assert_eq!(fs::read(exe("k5")).unwrap(), b"MZ someone else's k5", "not ours: stays");
        fs::remove_dir_all(&d).unwrap();
    }

    /// An install: nothing before the CLI copy is there; then the switch
    /// and this release's program decide, as the daemon's relink calls it.
    #[test]
    fn an_install_s_commands_follow_the_switch_and_the_shipped_program() {
        let d = scratch("installed");
        let root = d.join("K2");
        let app = d.join("app");
        assert_eq!(point_installed_commands_at(&root, &app, true, None), Ok(None), "no CLI copy yet");
        fs::create_dir_all(root.join("cli")).unwrap();
        fs::write(root.join("cli").join("k2"), "#!/usr/bin/env bash\nK2_CLI_VERSION=\"0.46.18\"\n").unwrap();
        let exe = |n: &str| root.join("bin").join(format!("{n}.exe"));
        let cmd = root.join("bin").join(format!("{}.cmd", crate::brand::CLI_NAME));
        // On, but the install ships no program (every k2-brand install
        // today): the launcher.
        assert_eq!(point_installed_commands_at(&root, &app, true, None), Ok(Some(cmd.clone())));
        fs::create_dir_all(&app).unwrap();
        fs::copy(program(&d, "0.46.18"), app.join(format!("k5-{}.exe", "cli"))).unwrap();
        // Off: still the launcher.
        assert_eq!(point_installed_commands_at(&root, &app, false, None), Ok(Some(cmd.clone())));
        assert!(!exe("k5").exists());
        // On with this release's program: the program.
        let ran = point_installed_commands_at(&root, &app, true, None).unwrap().unwrap();
        assert_eq!(ran, exe(crate::brand::CLI_NAME));
        assert!(exe("k5").is_file() && exe("k2").is_file() && !cmd.exists());
        // Another release's program never runs: back to the launcher.
        fs::write(root.join("cli").join("k2"), "#!/usr/bin/env bash\nK2_CLI_VERSION=\"0.46.19\"\n").unwrap();
        assert_eq!(point_installed_commands_at(&root, &app, true, None), Ok(Some(cmd.clone())));
        assert!(!exe("k5").exists() && !exe("k2").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    /// Windows: a running k2.exe is renamed aside and replaced, never
    /// left missing, and swept once it exits.
    #[cfg(windows)]
    #[test]
    fn a_running_program_is_replaced_and_swept_later() {
        let d = scratch("running");
        let bin = d.join("bin");
        fs::create_dir_all(&bin).unwrap();
        // A real program that waits: this machine's ping, as k2.exe.
        let sys = std::env::var_os("SystemRoot").expect("SystemRoot");
        let ping = Path::new(&sys).join("System32").join("PING.EXE");
        place_programs(&bin, &ping, &["k5", "k2"]).unwrap();
        let mut child = std::process::Command::new(bin.join("k2.exe"))
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        // Whether Windows lets a running image be replaced in place (POSIX
        // rename and delete semantics, newer builds) or only renamed aside
        // (older ones), the names end up with the new program while it runs.
        assert!(child.try_wait().unwrap().is_none(), "k2.exe (ping) is running");
        let prog = program(&d, "0.46.18");
        place_programs(&bin, &prog, &["k5", "k2"]).unwrap();
        assert!(child.try_wait().unwrap().is_none(), "still running through the replace");
        assert_eq!(fs::read(bin.join("k2.exe")).unwrap(), fs::read(&prog).unwrap());
        assert_eq!(fs::read(bin.join("k5.exe")).unwrap(), fs::read(&prog).unwrap());
        child.kill().unwrap();
        child.wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        // The next placement sweeps what was left aside.
        place_programs(&bin, &prog, &["k5", "k2"]).unwrap();
        let left: Vec<_> = fs::read_dir(&bin).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
        assert!(left.is_empty(), "{left:?}");
        fs::remove_dir_all(&d).unwrap();
    }
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k2-cmd-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(dir: &Path) -> PathBuf {
        write_with(dir, None)
    }

    /// `candidates`: replace the standard Git Bash places (`None`: keep).
    fn write_with(dir: &Path, candidates: Option<&str>) -> PathBuf {
        let script = dir.join("k2");
        std::fs::write(&script, "#!/usr/bin/env bash\necho \"from-bash:$1:$2\"\nexit 3\n").unwrap();
        let cmd = dir.join("k2.cmd");
        let s = script.display().to_string();
        let body = match candidates {
            Some(c) => cmd_body_from(&s, c),
            None => cmd_body(&s),
        };
        std::fs::write(&cmd, body).unwrap();
        cmd
    }

    #[test]
    fn runs_the_script_in_git_bash_and_passes_args_and_the_exit_code() {
        let d = scratch("run");
        let out = Command::new("cmd").args(["/d", "/c"]).arg(write(&d)).args(["a b", "c"]).output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "from-bash:a b:c");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_git_for_windows_it_says_so_with_the_link() {
        let d = scratch("nogit");
        let empty = d.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let sys = std::env::var("SystemRoot").unwrap();
        // None of the usual places has Git Bash, and PATH reaches no git.exe
        // (nor System32's WSL bash, which must never be used).
        let nowhere = format!("\"{}\"", empty.join("bash.exe").display());
        let out = Command::new("cmd")
            .args(["/d", "/c"])
            .arg(write_with(&d, Some(&nowhere)))
            .env("PATH", format!(r"{sys}\System32"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(9009), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), GIT_BASH_NEEDED);
        assert!(out.stdout.is_empty(), "{out:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use std::collections::HashMap;

    /// The cmd.exe list before it was built from [`GIT_BASH_PLACES`]: the
    /// wrapper must not change.
    #[test]
    fn the_wrapper_s_places_are_the_ones_it_always_had() {
        assert_eq!(
            cmd_candidates(),
            "\"%ProgramFiles%\\Git\\bin\\bash.exe\" \"%ProgramFiles(x86)%\\Git\\bin\\bash.exe\" \"%LOCALAPPDATA%\\Programs\\Git\\bin\\bash.exe\""
        );
        let body = cmd_body("C:\\K2\\cli\\k2");
        assert!(body.contains("for %%B in (\"%ProgramFiles%\\Git\\bin\\bash.exe\" "), "{body}");
        assert!(
            body.contains("if not defined K2_BASH if exist \"%%~dpG..\\bin\\bash.exe\" set \"K2_BASH=%%~dpG..\\bin\\bash.exe\"\r\n"),
            "{body}"
        );
        assert!(GIT_BASH_NEEDED.contains(GIT_FOR_WINDOWS_URL));
    }

    fn search(env: &[(&str, &str)], files: &[&str]) -> Option<String> {
        let env: HashMap<String, OsString> = env.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        find_git_bash(|name| env.get(name).cloned(), |p| files.iter().any(|f| f == p))
            .map(|p| p.to_string_lossy().into_owned())
    }

    #[test]
    fn the_places_in_order_then_git_on_path() {
        let env = [
            ("ProgramFiles", "C:\\Program Files"),
            ("ProgramFiles(x86)", "C:\\Program Files (x86)"),
            ("LOCALAPPDATA", "C:\\Users\\a\\AppData\\Local"),
            ("PATH", "C:\\Windows\\System32;\"D:\\scoop\\apps\\git\\cmd\";E:\\git\\cmd\\"),
        ];
        let all = [
            "C:\\Program Files\\Git\\bin\\bash.exe",
            "C:\\Program Files (x86)\\Git\\bin\\bash.exe",
            "C:\\Users\\a\\AppData\\Local\\Programs\\Git\\bin\\bash.exe",
            "D:\\scoop\\apps\\git\\cmd\\git.exe",
            "D:\\scoop\\apps\\git\\cmd\\..\\bin\\bash.exe",
            "E:\\git\\cmd\\git.exe",
            "E:\\git\\cmd\\..\\bin\\bash.exe",
        ];
        for skip in 0..all.len() {
            let have: Vec<&str> = all[skip..].to_vec();
            let want = match skip {
                0 => Some(all[0]),
                1 => Some(all[1]),
                2 => Some(all[2]),
                // System32 has no git.exe: the quoted scoop entry is next.
                3 => Some(all[4]),
                // A bash with no git.exe beside it does not count: the
                // next PATH entry (its trailing `\` dropped).
                4 | 5 => Some(all[6]),
                _ => None,
            };
            assert_eq!(search(&env, &have).as_deref(), want, "with only {have:?}");
        }
    }

    #[test]
    fn never_a_bare_bash_from_path_and_nothing_without_git() {
        let env = [("PATH", "C:\\Windows\\System32;C:\\tools")];
        assert_eq!(search(&env, &["C:\\Windows\\System32\\bash.exe", "C:\\tools\\bash.exe"]), None);
        assert_eq!(search(&[], &["C:\\Program Files\\Git\\bin\\bash.exe"]), None);
        // An empty variable is not a folder: no `\Git\bin\bash.exe` at the root.
        assert_eq!(search(&[("ProgramFiles", "")], &["\\Git\\bin\\bash.exe"]), None);
    }
}

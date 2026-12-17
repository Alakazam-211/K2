//! `--from-k2` again on a server whose daemon is already this product's: a
//! finished move has nothing to do; a move that stopped after the daemon was
//! in place (a power cut, a killed program) is finished.
//!
//! What is unfinished comes from the server itself, compared with the
//! move's backup: a part that still is exactly as before the move was never
//! changed. The move's record ([`super::progress`]) adds what can't be seen:
//! whether the move checked itself at the end. Only the unfinished steps
//! run; the backup stays the one the move made (K2 wrote nothing since the
//! daemon was put in place but what its own running process saved).
//!
//! A move that stopped before the daemon was in place left K2 in charge,
//! writing to its databases: that one goes back first and starts over, so
//! its backup is as of the move (`half_moved_lines`).

use super::commands::{self, Back, Left};
use super::record::{self, Record};
use super::{
    back_hint, boot_status, engine, exit77_dropin_text, gateways, home_choice, newest_backup, progress, put_binary, read_place, root_place, root_replace, say, scratch_base, space, systemctl, wait_ready, whose, writer_for, AtTarget, Ctx, Release, Scratch, Step, Unit, User, Writer, CLI,
    FROM_NAME, HELPER_REL, PRODUCT,
};
use std::path::{Path, PathBuf};

/// One step a stopped move didn't make.
#[derive(Debug, Clone)]
pub(super) enum Todo {
    DropIn(String),
    Helper,
    Program(PathBuf, Writer),
    Command(Back),
    /// The unit still runs the program from before, or nothing.
    Restart,
    /// The checks after the restart.
    Check,
}

impl Todo {
    fn line(&self) -> String {
        match self {
            Todo::DropIn(p) => format!("{p} isn't there (exit 77 must not restart the daemon)"),
            Todo::Helper => format!("the root helper is still {FROM_NAME}'s"),
            Todo::Program(p, _) => format!("{} is still {FROM_NAME}'s, or missing", p.display()),
            Todo::Command(b) => format!("{} is still as before the move", b.path.display()),
            Todo::Restart => format!("the server was not restarted on {PRODUCT}'s daemon"),
            Todo::Check => "the move did not check itself at the end".to_string(),
        }
    }
}

/// A move that stopped partway, with its daemon in place.
pub(super) struct Stopped {
    pub(super) backup: PathBuf,
    pub(super) rec: Record,
    pub(super) todo: Vec<Todo>,
}

/// Whether the process `pid` runs the file now at `exec` (not one that was
/// there and has been replaced: /proc names that one ` (deleted)`).
fn runs(pid: &str, exec: &str) -> bool {
    let Ok(real) = std::fs::canonicalize(exec) else { return false };
    pid != "0" && !pid.is_empty() && std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| p == real)
}

/// The stopped move on this server, if there is one: its record and what it
/// didn't do. `None`: no move of this unit is known, or it finished.
pub(super) fn find(ctx: &Ctx, user: &User, unit: &Unit) -> Option<Stopped> {
    let noted = progress::read(ctx);
    let done = noted.as_ref().is_some_and(|p| p.done);
    let backup = noted.as_ref().map(|p| p.backup.clone()).or_else(|| newest_backup(ctx))?;
    let rec = record::read(ctx, &backup).ok()?;
    if rec.unit != unit.name || rec.exec != unit.exec || rec.user != user.name {
        return None;
    }
    let mut todo = Vec::new();
    if let Some(d) = rec.added_dropin.as_deref().filter(|d| std::fs::symlink_metadata(d).is_err()) {
        todo.push(Todo::DropIn(d.to_string()));
    }
    if let Some(s) = rec.saved.iter().find(|s| s.what == "k2-root-helper") {
        if super::read_plain(Path::new(&s.from)).ok().as_deref() == Some(s.bytes.as_slice()) {
            todo.push(Todo::Helper);
        }
    }
    let program = Path::new(&unit.exec).with_file_name("k5-cli");
    if let Ok(w) = writer_for(ctx, user, &program) {
        let now = read_place(ctx, user, w, &program).ok().flatten();
        let saved = rec.saved.iter().find(|s| s.what == "k5-cli").map(|s| s.bytes.as_slice());
        if now.is_none() || now.as_deref() == saved {
            todo.push(Todo::Program(program, w));
        }
    }
    todo.extend(rec.commands.iter().filter(|b| commands::is_back(ctx, user, b)).cloned().map(Todo::Command));
    if (!done || !todo.is_empty()) && !runs(&unit.pid, &unit.exec) && !matches!(boot_status(&user.home), Ok((_, p, _, _)) if p == PRODUCT) {
        todo.push(Todo::Restart);
    }
    let kept = home_choice::keep_recorded(&user.home);
    if !todo.is_empty() || (noted.is_some() && !done) || !kept {
        todo.push(Todo::Check);
    }
    (!todo.is_empty()).then_some(Stopped { backup, rec, todo })
}

/// The lines that say what a stopped move didn't do.
fn unfinished_lines(s: &Stopped) -> Vec<String> {
    let mut l = vec![format!("A move from {FROM_NAME} {} to {PRODUCT} {} stopped partway here, after {PRODUCT}'s daemon was in place. Not done yet:", s.rec.k2_version, s.rec.k5_version)];
    l.extend(s.todo.iter().map(|t| format!("  {}", t.line())));
    l
}

/// What finishing it needs.
pub(super) struct Finish<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) user: &'a User,
    pub(super) unit: &'a Unit,
    pub(super) rel: &'a Release,
    /// The daemon at the unit's ExecStart now.
    pub(super) daemon: &'a [u8],
    pub(super) k2_home: &'a Path,
    pub(super) k5_home: &'a Path,
    pub(super) arch: &'a str,
    /// The command that runs this move again.
    pub(super) again: &'a str,
    pub(super) wait: u64,
    pub(super) dry_run: bool,
}

/// Finishes `s`: only the steps it didn't make, then the checks.
pub(super) fn finish(f: &Finish, s: &Stopped) -> Step<()> {
    let (ctx, user, rel, rec) = (f.ctx, f.user, f.rel, &s.rec);
    let hint = back_hint(&s.backup);
    for l in unfinished_lines(s) {
        say(&l);
    }
    // Only with the release whose daemon is in place: the parts of two
    // releases are never mixed.
    if f.daemon != rel.daemon.as_slice() {
        return Err(vec![
            format!("The daemon in place isn't the one in this release folder ({PRODUCT} {}), so this run can't finish that move. Nothing was changed.", rel.version),
            format!("Run it again with the release folder of {PRODUCT} {} (its own k5-cli), or go back.", rec.k5_version),
            hint,
        ]);
    }
    // Every place root writes is root's alone, as for a move from the start.
    let mut places = vec![ctx.at(commands::SYS_BIN_REL).join(CLI)];
    for t in &s.todo {
        match t {
            Todo::DropIn(p) => places.push(PathBuf::from(p)),
            Todo::Helper => places.push(ctx.at(HELPER_REL)),
            Todo::Command(b) if b.by == Writer::Root => places.push(b.path.clone()),
            _ => {}
        }
    }
    for p in &places {
        root_place(ctx, p).map_err(|e| vec![format!("{}: {e}. Nothing was changed.", p.display())])?;
    }
    // The App engine of the release, when the one here isn't it: the daemon
    // may have started without finding it.
    let app_engine = rel.engine.as_ref().filter(|e| engine::installed(ctx) && super::read_plain(&ctx.at(engine::ENGINE_REL)).ok().as_deref() != Some(e.bytes.as_slice()));
    let size = |b: &[u8]| b.len() as u64;
    let mut needs = Vec::new();
    for t in &s.todo {
        match t {
            Todo::Helper => needs.push(space::need(&ctx.at(HELPER_REL), size(&rel.helper), "for the root helper")),
            Todo::Program(p, _) => {
                needs.push(space::need(&scratch_base(ctx), size(&rel.k5cli), &format!("for a passing copy of the {CLI} program")));
                needs.push(space::need(p, size(&rel.k5cli), &format!("for the {CLI} program")));
            }
            Todo::Command(b) if matches!(b.left, Left::File { .. }) => needs.push(space::need(&b.path, commands::script_bytes(&rel.version), &format!("for the {CLI} command"))),
            _ => {}
        }
    }
    if let Some(e) = app_engine {
        needs.push(space::need(&scratch_base(ctx), size(&e.bytes), "for a passing copy of the App engine"));
        needs.push(space::need(f.k2_home, size(&e.bytes), "for the App engine"));
    }
    let disks = space::group(&needs, f.k2_home, space::KEEP_OTHER, &|p| space::disk_of(ctx, p)).map_err(|e| vec![format!("Couldn't read the free disk space: {e}. Nothing was changed.")])?;
    if let Some(short) = space::short_lines(&disks) {
        let mut l = vec!["There isn't enough free disk space to finish the move. Nothing was changed.".to_string()];
        l.extend(short);
        l.extend(rec.state_lines(ctx, user));
        l.push("What you can free:".to_string());
        l.extend(space::what_to_free(ctx, Some(&s.backup), false));
        l.push(format!("Then run this again: {}", f.again));
        l.push(hint);
        return Err(l);
    }
    if f.dry_run {
        say("DRY RUN (nothing written): running the move without --dry-run does only what is listed above.");
        say(&format!("  {hint}"));
        return Ok(());
    }
    let failed = |what: String| {
        let mut l = vec![format!("THE MOVE DID NOT FINISH: {what}")];
        l.extend(rec.state_lines(ctx, user));
        l.push(format!("To finish it, run it again: {}", f.again));
        l.push(hint.clone());
        l
    };
    super::interrupt::hold();
    let mut noted = progress::read(ctx).filter(|p| p.backup == s.backup).unwrap_or_else(|| progress::Progress::begin(ctx, &s.backup, &rel.version));
    noted.done = false;
    commands::sweep(ctx);
    let scratch = Scratch::new(ctx).map_err(failed)?;
    scratch.open_to_user().map_err(failed)?;
    let mut restart = false;
    for t in &s.todo {
        match t {
            Todo::DropIn(p) => {
                root_replace(Path::new(p), exit77_dropin_text().as_bytes(), 0o644).map_err(failed)?;
                let r = systemctl(ctx, &["daemon-reload"]);
                if !r.ok {
                    return Err(failed(format!("systemctl daemon-reload: {}", r.why())));
                }
                say(&format!("Added {p} (RestartPreventExitStatus=77)."));
            }
            Todo::Helper => {
                root_replace(&ctx.at(HELPER_REL), &rel.helper, 0o755).map_err(failed)?;
                say(&format!("Root helper: v{} installed at {}.", rel.version, ctx.at(HELPER_REL).display()));
            }
            Todo::Program(p, w) => {
                put_binary(ctx, user, *w, &scratch.0, &rel.k5cli, p).map_err(failed)?;
                say(&format!("Installed {PRODUCT} {}'s {CLI} program at {}.", rel.version, p.display()));
            }
            // The k5 command now; the links once the daemon answers.
            Todo::Command(b) if matches!(b.left, Left::File { .. }) => {
                commands::redo(ctx, user, b, &rel.version).map_err(failed)?;
                say(&format!("Commands: {}: {PRODUCT}'s {CLI} CLI", b.path.display()));
            }
            Todo::Command(_) => {}
            Todo::Restart => restart = true,
            Todo::Check => {}
        }
    }
    noted.did(ctx, progress::DAEMON);
    if let Some(e) = app_engine {
        match engine::stage(ctx, user, &scratch.0, f.k2_home, &rel.version, f.arch, e) {
            Ok(_) => say(&format!("App engine: {}.", engine::plan(true, Some(e.clone())).line(f.arch, &rel.version))),
            Err(why) => say(&format!("App engine: couldn't put it where {PRODUCT} looks ({why}). {}.", engine::Plan::Download.line(f.arch, &rel.version))),
        }
    }
    if restart {
        let gws = gateways::find(&rec.exec, user.uid);
        for l in gateways::stop(ctx, user, &rec.exec, &gws).map_err(failed)? {
            say(&l);
        }
        say(&format!("Restarting {} ...", rec.unit));
        let r = systemctl(ctx, &["restart", rec.unit.as_str()]);
        if !r.ok {
            return Err(failed(format!("systemctl restart {}: {}", rec.unit, r.why())));
        }
        noted.did(ctx, progress::RESTART);
    }
    wait_ready(ctx, &rec.unit, &user.home, true, &rel.version, f.wait).map_err(failed)?;
    say(&format!("  {PRODUCT} {} is ready on /boot-status.", rel.version));
    for t in &s.todo {
        if let Todo::Command(b) = t {
            if let Left::Link(to) = &b.left {
                commands::redo(ctx, user, b, &rel.version).map_err(failed)?;
                say(&format!("Commands: {} \u{2192} {}", b.path.display(), to.display()));
            }
        }
    }
    noted.did(ctx, progress::COMMANDS);
    // Every published site that ran before the move is back: the cut may have
    // come after its gateway was stopped.
    let gw_back = gateways::wait_back(&rec.exec, user.uid, &rec.gateways, f.wait.min(120));
    for l in gw_back.iter().flatten() {
        say(&format!("  {l}"));
    }
    // The home was kept, and every part is in.
    let mut wrong = Vec::new();
    if !home_choice::keep_recorded(&user.home) {
        wrong.push(format!("{} wasn't written", home_choice::keep_path(&user.home).unwrap_or_default().display()));
    }
    if !std::fs::symlink_metadata(f.k2_home).is_ok_and(|m| m.is_dir()) {
        wrong.push(format!("{} isn't a folder", f.k2_home.display()));
    }
    if std::fs::symlink_metadata(f.k5_home).is_ok() {
        wrong.push(format!("{} exists", f.k5_home.display()));
    }
    if let Some(still) = find(ctx, user, &Unit { pid: main_pid(ctx, &rec.unit), ..f.unit.clone() }) {
        wrong.extend(still.todo.iter().filter(|t| !matches!(t, Todo::Check)).map(Todo::line));
    }
    if !wrong.is_empty() {
        return Err(failed(wrong.join("; ")));
    }
    noted.finished(ctx);
    say("");
    say(&format!("Moved: {} runs {PRODUCT} {} (was {FROM_NAME} {}); the move that stopped partway is finished.", rec.unit, rel.version, rec.k2_version));
    say(&format!("  Home kept in place: {}; no ~/.k5.", f.k2_home.display()));
    say(&format!("  Backup: {}", s.backup.display()));
    say(&format!("  {hint}"));
    // Everything the move does is done; a site that isn't back is never
    // passed over. The server may have run for long since the cut, so it may
    // also have been stopped or removed on purpose.
    gw_back.map(|_| ()).map_err(|e| {
        vec![
            format!("A PUBLISHED SITE ISN'T BACK: {e}."),
            format!("It ran before the move. Look at it: {CLI} publish list; journalctl -u {} -n 80. If it was stopped or removed on purpose since, there is nothing to do.", rec.unit),
        ]
    })
}

/// The unit's main process now.
fn main_pid(ctx: &Ctx, unit: &str) -> String {
    let r = systemctl(ctx, &["show", unit, "-p", "MainPID"]);
    super::show_get(&super::show_map(&r.text()), "MainPID").to_string()
}

/// On a server whose daemon is this product's and where no backup of a move
/// is known (or is of another unit): what isn't done, as the server shows
/// it. Nothing can be finished or put back without the backup, so it is only
/// said.
pub(super) fn unfinished_without_backup(ctx: &Ctx, user: &User, k5_home: &Path) -> Vec<String> {
    let mut l = Vec::new();
    for (p, what) in commands::not_ours_now(ctx, user) {
        l.push(format!("{} {what}", p.display()));
    }
    let helper = ctx.at(HELPER_REL);
    if let Some(v) = super::read_plain(&helper).ok().as_deref().and_then(super::helper_version).filter(|v| super::version_lt(v, super::FIRST_KEEPING_VERSION)) {
        l.push(format!("{} is still {FROM_NAME}'s (v{v})", helper.display()));
    }
    if !home_choice::keep_recorded(&user.home) {
        l.push(format!("{} wasn't written", home_choice::keep_path(&user.home).unwrap_or_default().display()));
    }
    if std::fs::symlink_metadata(k5_home).is_ok() {
        l.push(format!("{} exists", k5_home.display()));
    }
    l
}

/// Whether the daemon at the unit's ExecStart is this product's.
pub(super) fn daemon_is_ours(ctx: &Ctx, user: &User, unit: &Unit) -> bool {
    let p = Path::new(&unit.exec);
    let now = writer_for(ctx, user, p).and_then(|w| read_place(ctx, user, w, p));
    matches!(now.map(|b| whose(&b)), Ok(AtTarget::Own))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is said of each step that wasn't made names the part and what
    /// it is now.
    #[test]
    fn every_unfinished_step_is_named() {
        let back = Back { path: "/usr/local/bin/k2".into(), by: Writer::Root, was: commands::Was::Absent, left: Left::Link("k5".into()) };
        let rec = Record {
            unit: "k2-daemon.service".into(),
            user: "k2".into(),
            exec: "/home/k2/.local/bin/k2-daemon".into(),
            k2_version: "0.46.21".into(),
            k5_version: "0.47.6".into(),
            added_dropin: None,
            saved: Vec::new(),
            commands: Vec::new(),
            gateways: Vec::new(),
        };
        let todo = vec![
            Todo::DropIn("/etc/systemd/system/k2-daemon.service.d/k5-exit-77.conf".into()),
            Todo::Helper,
            Todo::Program("/home/k2/.local/bin/k5-cli".into(), Writer::User),
            Todo::Command(back),
            Todo::Restart,
            Todo::Check,
        ];
        let l = unfinished_lines(&Stopped { backup: "/var/backups/k2-to-k5/T".into(), rec, todo });
        assert_eq!(l.len(), 7, "{l:?}");
        assert!(l[0].contains("from K2 0.46.21") && l[0].contains("0.47.6 stopped partway"), "{l:?}");
        for (i, want) in ["k5-exit-77.conf isn't there", "the root helper is still K2's", "/home/k2/.local/bin/k5-cli is still K2's", "/usr/local/bin/k2 is still as before the move", "was not restarted", "did not check itself"].iter().enumerate() {
            assert!(l[i + 1].contains(want), "{want}: {l:?}");
        }
    }

    /// The running program is the file at the path, not one it replaced.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_replaced_program_still_running_is_not_the_one_in_place() {
        let d = std::env::temp_dir().join(format!("k5-move-runs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        let exe = d.join("k2-daemon");
        std::fs::copy("/bin/sleep", &exe).expect("a program");
        let mut c = std::process::Command::new(&exe).arg("30").spawn().expect("run");
        let (pid, at) = (c.id().to_string(), exe.to_string_lossy().into_owned());
        // The fork runs the test's own file until its exec.
        let mut ok = false;
        for _ in 0..100 {
            ok = runs(&pid, &at);
            if ok {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::fs::copy("/bin/sleep", d.join("new")).expect("a new one");
        std::fs::rename(d.join("new"), &exe).expect("swap");
        let after = runs(&pid, &at);
        c.kill().expect("kill");
        c.wait().expect("wait");
        assert!(ok, "the program in place runs");
        assert!(!after, "the running one was replaced");
        assert!(!runs("0", &at) && !runs("", &at));
        std::fs::remove_dir_all(&d).expect("clean up");
    }
}

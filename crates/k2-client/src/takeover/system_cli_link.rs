//! After the switch on a Mac: the system-wide command links
//! (`/usr/local/bin/k2`, and `k5`/`k2so` where K2 made them) that still run
//! K2.app's CLI (12-09 field finding).
//!
//! The engine's `relink-cli` step re-points every link it can write; a
//! root-owned `/usr/local/bin` it leaves with "needs an admin to change".
//! This module is the app's one-time offer to finish it, outside the
//! engine and after the commit: the app asks once (a card after the
//! restart), and on yes macOS's own administrator prompt
//! (`osascript … with administrator privileges`) runs one guarded `ln`
//! per link. On no, the one manual command is shown once. Either answer
//! is recorded in K5's journal folder, so it never asks again.
//!
//! What is safe to replace is narrow: a link whose target is inside
//! K2.app. One inside this app (K5.app) is already right and stays as it
//! is; a link anywhere else, a real file or a folder is never touched. Nothing is offered
//! before the switch committed (the journal's `finished`), or while
//! another account on this Mac may still use K2 (the guard at the switch
//! and again now: the shared links stay K2's for them, PRD 14). Links
//! are never created here: K5 makes its own names only in `~/.local/bin`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::os::Kind;

/// The record of the answer, in K5's journal folder.
pub const ASKED_FILE: &str = "system-cli-link-asked.json";

/// What one link holds now, judged for the offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkNow {
    /// Nothing there: left missing.
    Missing,
    /// Already runs something inside this app (its CLI, its k5 binary).
    Ours,
    /// Runs something inside K2.app: safe to repoint.
    Replace { old: PathBuf },
    /// Anything else: never touched.
    Foreign(String),
}

/// One link to repoint: its current target as written (checked again as
/// root right before the change) and the new one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fix {
    pub link: PathBuf,
    pub old: PathBuf,
    pub target: PathBuf,
}

/// Judge one link: `current` is what is at `link` (not following it),
/// `target` this app's CLI, `old_app` K2.app, `new_app` this app's bundle.
pub fn judge(link: &Path, current: &Kind, target: &Path, old_app: &Path, new_app: &Path) -> LinkNow {
    match current {
        Kind::Missing => LinkNow::Missing,
        Kind::File => LinkNow::Foreign(format!("{} is a file, not a link", link.display())),
        Kind::Dir => LinkNow::Foreign(format!("{} is a folder, not a link", link.display())),
        Kind::Link(t) => {
            let abs = if t.is_absolute() {
                t.clone()
            } else {
                link.parent().map(|p| p.join(t)).unwrap_or_else(|| t.clone())
            };
            // `..` in a target is never followed by its name.
            let plain = abs.components().all(|c| !matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir));
            if abs == target || (plain && abs.starts_with(new_app)) {
                // This app's own (its CLI, or the k5 binary its own install
                // links): nothing to do.
                LinkNow::Ours
            } else if plain && abs.starts_with(old_app) {
                LinkNow::Replace { old: t.clone() }
            } else {
                LinkNow::Foreign(format!("{} points at {}, not K2's or this app's", link.display(), t.display()))
            }
        }
    }
}

/// The facts the offer is decided from.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The switch committed (the journal's `finished`).
    pub switched: bool,
    /// No other account may still use K2: the guard at the switch AND now.
    pub no_other_users: bool,
    /// The answer was recorded before.
    pub asked: bool,
    /// Each system link and what is at it now.
    pub links: Vec<(PathBuf, Kind)>,
    pub target: PathBuf,
    pub old_app: PathBuf,
    pub new_app: PathBuf,
}

/// The offer, or `None` when there is nothing to ask: not switched,
/// another account may use K2, asked before, or no link to repoint.
pub fn offer(f: &Facts) -> Option<Vec<Fix>> {
    if !f.switched || !f.no_other_users || f.asked {
        return None;
    }
    let fixes: Vec<Fix> = f
        .links
        .iter()
        .filter_map(|(link, kind)| match judge(link, kind, &f.target, &f.old_app, &f.new_app) {
            LinkNow::Replace { old } => Some(Fix { link: link.clone(), old, target: f.target.clone() }),
            _ => None,
        })
        .collect();
    (!fixes.is_empty()).then_some(fixes)
}

/// A string as one single-quoted shell word.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A string as an AppleScript string literal.
pub fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', r"\\").replace('"', "\\\""))
}

fn q(p: &Path) -> String {
    shell_quote(&p.to_string_lossy())
}

/// What runs as root: per link, its target must still be the one judged
/// (else it stops, changing nothing more), then `ln -sfh` replaces the
/// link itself (`-h`: never into a folder it points at).
pub fn root_script(fixes: &[Fix]) -> String {
    fixes
        .iter()
        .map(|f| format!("[ \"$(/usr/bin/readlink {})\" = {} ] && /bin/ln -sfh {} {}", q(&f.link), q(&f.old), q(&f.target), q(&f.link)))
        .collect::<Vec<_>>()
        .join(" && ")
}

/// The `osascript -e` program: macOS's own administrator prompt, then
/// [`root_script`].
pub fn admin_applescript(fixes: &[Fix], prompt: &str) -> String {
    format!(
        "do shell script {} with prompt {} with administrator privileges",
        applescript_string(&root_script(fixes)),
        applescript_string(prompt)
    )
}

/// The one command a person runs themselves (shown once after a no).
pub fn manual_command(fixes: &[Fix]) -> String {
    fixes.iter().map(|f| format!("sudo ln -sfh {} {}", q(&f.target), q(&f.link))).collect::<Vec<_>>().join(" && ")
}

/// The recorded answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    Repointed,
    Declined,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    v: u32,
    answer: Answer,
    at: u64,
}

/// Was the answer recorded in `journal_dir`? Anything at the path counts
/// (an unreadable record too): the offer fails toward never asking again.
pub fn asked_in(journal_dir: &Path) -> bool {
    std::fs::symlink_metadata(journal_dir.join(ASKED_FILE)).is_ok()
}

/// Record the answer in `journal_dir` (made if missing, 0700; the file
/// 0600). Only the first answer is kept.
pub fn record_in(journal_dir: &Path, answer: Answer, now: u64) -> Result<(), String> {
    if asked_in(journal_dir) {
        return Ok(());
    }
    std::fs::create_dir_all(journal_dir).map_err(|e| format!("make {}: {e}", journal_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(journal_dir, std::fs::Permissions::from_mode(0o700));
    }
    let body = serde_json::to_vec(&Record { v: 1, answer, at: now }).map_err(|e| e.to_string())?;
    let path = journal_dir.join(ASKED_FILE);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    use std::io::Write;
    let mut f = match opts.open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(format!("write {}: {e}", path.display())),
    };
    f.write_all(&body).map_err(|e| format!("write {}: {e}", path.display()))
}

/// The recorded answer, `None` when none (or unreadable).
pub fn recorded_in(journal_dir: &Path) -> Option<Answer> {
    let bytes = std::fs::read(journal_dir.join(ASKED_FILE)).ok()?;
    serde_json::from_slice::<Record>(&bytes).ok().map(|r| r.answer)
}

/// The system links the switch's plan names, with what is at each now.
pub fn system_links(plan: &super::plan::Plan, os: &dyn super::os::Os) -> Vec<(PathBuf, Kind)> {
    plan.cli_links.iter().filter(|l| l.shared).map(|l| (l.link.clone(), os.kind(&l.link))).collect()
}

/// This Mac's offer for this app (its parts in `ctx`), with the journal
/// folder the answer goes to. `None`: the takeover is off in this build,
/// or nothing to ask.
#[cfg(target_os = "macos")]
pub fn offer_on_this_mac(ctx: &super::entry::FirstLaunch<'_>) -> Option<(Vec<Fix>, PathBuf)> {
    if !super::entry::takeover_enabled() {
        return None;
    }
    let user_home = crate::k5_bridge::real_home::real_user_home()?;
    let names = super::entry::own_cli_names();
    let own = super::entry::own_ids(&names, ctx.version);
    let plan = super::plan::Plan::for_this_mac(&user_home, ctx.this_app, ctx.this_daemon, ctx.this_cli, &own)?;
    let os = super::real_os::RealOs::new();
    let journal = super::journal::Journal::load(&os, &plan.journal).ok().flatten()?;
    let dir = plan.journal_dir();
    let asked = asked_in(&dir);
    let switched = journal.finished;
    // Cheap checks first: the live guard lists every account's home.
    if asked || !switched || !journal.guard.is_empty() {
        return None;
    }
    let no_other_users = matches!(super::os::Os::other_users_with_k2(&os), Ok(v) if v.is_empty());
    let facts = Facts {
        switched,
        no_other_users,
        asked,
        links: system_links(&plan, &os),
        target: ctx.this_cli.to_path_buf(),
        old_app: plan.old_app.clone()?,
        new_app: plan.new_app.clone(),
    };
    offer(&facts).map(|fixes| (fixes, dir))
}

/// Run the repoint with macOS's administrator prompt. `Ok(true)`: done
/// and every link now runs this app's CLI; `Ok(false)`: the person
/// cancelled the prompt; `Err`: it failed (nothing more than what the
/// guarded script did was changed).
#[cfg(target_os = "macos")]
pub fn repoint_with_admin_prompt(fixes: &[Fix], prompt: &str) -> Result<bool, String> {
    let out = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(admin_applescript(fixes, prompt))
        .output()
        .map_err(|e| format!("osascript: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // -128: the person pressed Cancel.
        if err.contains("-128") {
            return Ok(false);
        }
        return Err(format!("the admin step failed: {}", err.trim()));
    }
    let os = super::real_os::RealOs::new();
    for f in fixes {
        let now = super::os::Os::kind(&os, &f.link);
        if now != Kind::Link(f.target.clone()) {
            return Err(format!("{} still isn't this app's after the admin step ({now:?})", f.link.display()));
        }
    }
    Ok(true)
}

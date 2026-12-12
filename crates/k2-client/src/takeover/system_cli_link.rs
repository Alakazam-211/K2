//! After the switch on a Mac: the command links that still run K2.app's
//! CLI (12-09 field finding; silent since 0.47.5).
//!
//! The engine's `relink-cli` step re-points every link it can write
//! (`~/.local/bin`, and `/usr/local/bin` where that folder is the
//! person's); a root-owned `/usr/local/bin` it leaves with "needs an admin
//! to change". K2 0.46.x made `/usr/local/bin/k2` there through Settings →
//! Install CLI and macOS's administrator prompt, so most Macs that had K2
//! before 0.46.11 have one.
//!
//! 0.47.4 asked the person once (a card, then macOS's administrator
//! prompt). The owner (12-11): the command moves from K2 to K5 with no
//! choice to make, so there is no card and no administrator prompt here,
//! ever. After the switch committed, [`settle`] runs at each launch:
//!
//! 1. **The helper.** When this brand's power helper is installed, answers
//!    `sudo -n` and has `cli-link` (protocol 2, [`cli_root_link`]), and
//!    this app is the one the helper links at (`/Applications/K5.app`),
//!    it is asked to point `/usr/local/bin/k2` at this app's CLI (only a
//!    link into K2.app) and to make `/usr/local/bin/k5` (only where none
//!    is).
//! 2. **Otherwise** `/usr/local/bin` is left as it is, and `~/.local/bin/k2`
//!    and `~/.local/bin/k5` run this app's CLI (made when missing,
//!    re-pointed when they run K2.app's, never anything else). K5's PATH
//!    block (`cli_install`) puts `~/.local/bin` before `/usr/local/bin`,
//!    and once K2.app is in the Trash a link into it runs nothing, so a
//!    shell goes on to the next folder.
//!
//! What was done is recorded in K5's journal folder ([`RECORD_FILE`]) and
//! logged; a system link left running K2's CLI is listed there
//! ([`Report::stale`]) and in Settings' command status.
//!
//! What is safe to replace is narrow: a link whose target is inside
//! K2.app. One inside this app is already right; a link anywhere else, a
//! real file or a folder is never touched. The shared links stay K2's
//! while another account on this Mac may still use K2 (PRD 14).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::os::{Kind, Os};
use crate::cli_root_link;

/// The record of what was done, in K5's journal folder.
pub const RECORD_FILE: &str = "system-cli-links.json";

/// What one link holds now, against this app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkNow {
    /// Nothing there.
    Missing,
    /// Already runs something inside this app (its CLI, its k5 binary).
    Ours,
    /// Runs something inside K2.app: safe to repoint.
    Replace { old: PathBuf },
    /// Anything else: never touched.
    Foreign(String),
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
                LinkNow::Ours
            } else if plain && abs.starts_with(old_app) {
                LinkNow::Replace { old: t.clone() }
            } else {
                LinkNow::Foreign(format!("{} points at {}, not K2's or this app's", link.display(), t.display()))
            }
        }
    }
}

/// What happened to one link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// It ran K2's CLI; it now runs this app's.
    Repointed,
    /// It was missing; made.
    Created,
    /// Already this app's.
    Already,
    /// A system link that still runs K2's CLI, left as it is (why in `detail`).
    Stale,
    /// A system `k5` that wasn't made (why in `detail`).
    NotMade,
    /// Not K2's or this app's: never touched.
    Foreign,
    /// The change was tried and failed (why in `detail`).
    Failed,
}

/// One link's line in the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkLine {
    pub link: PathBuf,
    pub action: Action,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// How the system links were handled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Via {
    /// Nothing in `/usr/local/bin` to change.
    Nothing,
    /// The power helper changed them.
    Helper,
    /// Left as they are; `~/.local/bin` runs this app's CLI (why in `why`).
    UserBin,
}

/// What [`settle`] did, recorded in [`RECORD_FILE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub v: u32,
    pub at: u64,
    pub via: Via,
    /// Why the helper wasn't used (empty when it was, or wasn't needed).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    pub system: Vec<LinkLine>,
    pub user: Vec<LinkLine>,
    /// The `k2` a new Terminal window runs (the login PATH), when read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_terminals_run_k2: Option<PathBuf>,
}

impl Report {
    /// The system links left running K2's CLI.
    pub fn stale(&self) -> Vec<&LinkLine> {
        self.system.iter().filter(|l| matches!(l.action, Action::Stale | Action::Failed)).collect()
    }

    /// Anything changed or left stale (worth a record and a log line).
    pub fn worth_recording(&self) -> bool {
        self.via != Via::Nothing || self.user.iter().any(|l| l.action != Action::Already)
    }

    /// One log line.
    pub fn log_line(&self) -> String {
        let lines = |v: &[LinkLine]| v.iter().map(|l| format!("{} {:?}{}", l.link.display(), l.action, if l.detail.is_empty() { String::new() } else { format!(" ({})", l.detail) })).collect::<Vec<_>>().join("; ");
        format!("via {:?}{}; system: [{}]; user: [{}]", self.via, if self.why.is_empty() { String::new() } else { format!(" ({})", self.why) }, lines(&self.system), lines(&self.user))
    }
}

/// The root door: this brand's power helper, run with `sudo -n` only (it
/// never prompts), and the multi-user guard. No other way to change a
/// system link exists here: no administrator prompt and no AppleScript.
pub trait Door {
    /// The helper's protocol when it is installed and `sudo -n` runs it;
    /// `None` otherwise.
    fn helper_protocol(&self) -> Option<u32>;
    /// `sudo -n <helper> cli-link <name>`.
    fn helper_cli_link(&self, name: &str) -> Result<(), String>;
    /// Another account on this Mac may still use K2 (fails closed: true
    /// when it can't be told).
    fn other_users_use_k2(&self) -> bool;
}

/// The facts [`settle`] decides from.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The switch committed (the journal's `finished`).
    pub switched: bool,
    /// The system folder (`/usr/local/bin`).
    pub system_dir: PathBuf,
    /// The person's folder (`~/.local/bin`).
    pub user_dir: PathBuf,
    /// This app's CLI, what every link should run.
    pub target: PathBuf,
    /// What the helper links at ([`cli_root_link::own_target`]).
    pub helper_target: PathBuf,
    pub old_app: PathBuf,
    pub new_app: PathBuf,
    pub now: u64,
}

/// The names linked in both folders.
pub const NAMES: [&str; 2] = cli_root_link::NAMES;

/// Make or re-point one link in a folder the person may write, in one
/// step (a temp link renamed over it). Never anything not K2's or ours.
fn ensure_user_link(os: &dyn Os, link: &Path, f: &Facts) -> LinkLine {
    let line = |action, detail: String| LinkLine { link: link.to_path_buf(), action, detail };
    let kind = os.kind(link);
    match judge(link, &kind, &f.target, &f.old_app, &f.new_app) {
        LinkNow::Ours => line(Action::Already, String::new()),
        LinkNow::Foreign(why) => line(Action::Foreign, why),
        now => {
            let dir = link.parent().unwrap_or(Path::new("/"));
            if let Err(e) = os.create_dir_all(dir) {
                return line(Action::Failed, e);
            }
            let name = link.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let tmp = dir.join(format!(".{name}.k5-link-{}", std::process::id()));
            let _ = os.remove_file(&tmp);
            if let Err(e) = os.symlink(&f.target, &tmp) {
                return line(Action::Failed, e);
            }
            if let Err(e) = os.rename(&tmp, link) {
                let _ = os.remove_file(&tmp);
                return line(Action::Failed, e);
            }
            match now {
                LinkNow::Replace { old } => line(Action::Repointed, format!("was {}", old.display())),
                _ => line(Action::Created, String::new()),
            }
        }
    }
}

/// After the switch, at each launch: the system links through the helper
/// when it can, else `~/.local/bin` (see the module docs). `None` before
/// the switch committed. Never prompts.
pub fn settle(f: &Facts, os: &dyn Os, door: &dyn Door) -> Option<Report> {
    if !f.switched {
        return None;
    }
    let user: Vec<LinkLine> = NAMES.iter().map(|n| ensure_user_link(os, &f.user_dir.join(n), f)).collect();

    // The system links: what to ask the helper for.
    let mut system = Vec::new();
    let mut wants: Vec<(usize, &'static str)> = Vec::new();
    let dir_there = os.kind(&f.system_dir) == Kind::Dir;
    for name in NAMES {
        let link = f.system_dir.join(name);
        let line = |action, detail: String| LinkLine { link: link.clone(), action, detail };
        match judge(&link, &os.kind(&link), &f.target, &f.old_app, &f.new_app) {
            LinkNow::Ours => system.push(line(Action::Already, String::new())),
            LinkNow::Foreign(why) => system.push(line(Action::Foreign, why)),
            LinkNow::Replace { old } if cli_root_link::replaceable(&old, &cli_root_link::own_app_name()) => {
                wants.push((system.len(), name));
                system.push(line(Action::Stale, format!("runs {}", old.display())));
            }
            LinkNow::Replace { old } => system.push(line(Action::Stale, format!("runs {}, not the old app's command file", old.display()))),
            // Only the new name is made, and only where the folder is.
            LinkNow::Missing if name == cli_root_link::MADE_WHEN_MISSING && dir_there => {
                wants.push((system.len(), name));
                system.push(line(Action::NotMade, String::new()));
            }
            LinkNow::Missing => {}
        }
    }

    let (via, why) = if wants.is_empty() {
        (if system.iter().any(|l| l.action == Action::Stale) { Via::UserBin } else { Via::Nothing }, String::new())
    } else if door.other_users_use_k2() {
        (Via::UserBin, "another account on this Mac may still use the old app, so the shared links stay as they are".to_string())
    } else if f.target != f.helper_target {
        (Via::UserBin, format!("the helper links only {}, and this app is {}", f.helper_target.display(), f.target.display()))
    } else {
        match door.helper_protocol() {
            None => (Via::UserBin, "no power helper is installed".to_string()),
            Some(p) if p < cli_root_link::MIN_PROTOCOL => {
                (Via::UserBin, format!("the installed power helper is protocol {p}; cli-link needs {}", cli_root_link::MIN_PROTOCOL))
            }
            Some(_) => {
                for (i, name) in &wants {
                    let l = &mut system[*i];
                    match door.helper_cli_link(name) {
                        Ok(()) => {
                            let was = std::mem::take(&mut l.detail);
                            l.action = if l.action == Action::NotMade { Action::Created } else { Action::Repointed };
                            l.detail = was.strip_prefix("runs ").map(|o| format!("was {o}")).unwrap_or_default();
                        }
                        // A link that runs K2's stays listed as failed (stale);
                        // a `k5` that wasn't made is only not made.
                        Err(e) => {
                            if l.action != Action::NotMade {
                                l.action = Action::Failed;
                            }
                            l.detail = e;
                        }
                    }
                }
                (Via::Helper, String::new())
            }
        }
    };
    if via == Via::UserBin && !why.is_empty() {
        for l in system.iter_mut().filter(|l| l.action == Action::NotMade) {
            l.detail = why.clone();
        }
    }
    Some(Report { v: 1, at: f.now, via, why, system, user, new_terminals_run_k2: None })
}

/// Write the report in `journal_dir` (made if missing, 0700; the file
/// 0600, replaced in one step).
pub fn record_in(os: &dyn Os, journal_dir: &Path, report: &Report) -> Result<(), String> {
    os.create_dir_all(journal_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(journal_dir, std::fs::Permissions::from_mode(0o700));
    }
    let body = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    os.write_atomic(&journal_dir.join(RECORD_FILE), &body, 0o600)
}

/// The last report, `None` when none (or unreadable).
pub fn recorded_in(journal_dir: &Path) -> Option<Report> {
    let bytes = std::fs::read(journal_dir.join(RECORD_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// This Mac's helper door: this brand's power helper at its fixed path,
/// only with `sudo -n` (it fails at once when the sudoers line isn't
/// there; it never asks for a password).
#[cfg(target_os = "macos")]
pub struct MacDoor;

#[cfg(target_os = "macos")]
impl MacDoor {
    const SUDO: &'static str = "/usr/bin/sudo";

    fn helper(args: &[&str]) -> Result<String, String> {
        let out = crate::bg_proc::command(Self::SUDO)
            .arg("-n")
            .arg(crate::brand::ids::POWER_HELPER_PATH)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("sudo -n: {e}"))?;
        if !out.status.success() {
            return Err(format!("the power helper's {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

#[cfg(target_os = "macos")]
impl Door for MacDoor {
    fn helper_protocol(&self) -> Option<u32> {
        if !crate::brand::install::SYSTEM_HELPERS
            || !Path::new(crate::brand::ids::POWER_HELPER_PATH).exists()
            || !Path::new(crate::brand::ids::POWER_SUDOERS_PATH).exists()
        {
            return None;
        }
        Self::helper(&["version"]).ok()?.trim().parse().ok()
    }

    fn helper_cli_link(&self, name: &str) -> Result<(), String> {
        Self::helper(&[cli_root_link::VERB, name]).map(|_| ())
    }

    fn other_users_use_k2(&self) -> bool {
        !matches!(super::os::Os::other_users_with_k2(&super::real_os::RealOs::new()), Ok(v) if v.is_empty())
    }
}

/// At each launch of this app on a Mac: [`settle`] with this Mac's facts,
/// recorded and logged when anything was done or left. `None`: the
/// takeover is off in this build, there was no switch, or it hasn't
/// committed.
#[cfg(target_os = "macos")]
pub fn settle_on_this_mac(ctx: &super::entry::FirstLaunch<'_>) -> Option<Report> {
    if !super::entry::takeover_enabled() {
        return None;
    }
    let user_home = crate::k5_bridge::real_home::real_user_home()?;
    let names = super::entry::own_cli_names();
    let own = super::entry::own_ids(&names, ctx.version);
    let plan = super::plan::Plan::for_this_mac(&user_home, ctx.this_app, ctx.this_daemon, ctx.this_cli, &own)?;
    let os = super::real_os::RealOs::new();
    let journal = super::journal::Journal::load(&os, &plan.journal).ok().flatten()?;
    let facts = Facts {
        // The guard at the switch kept the shared links K2's: so does this.
        switched: journal.finished,
        system_dir: PathBuf::from(cli_root_link::SYSTEM_BIN),
        user_dir: crate::cli_install::user_bin_dir(&user_home),
        target: ctx.this_cli.to_path_buf(),
        helper_target: cli_root_link::own_target(),
        old_app: plan.old_app.clone()?,
        new_app: plan.new_app.clone(),
        now: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
    };
    let guard_at_switch = !journal.guard.is_empty();
    struct Guarded<'a>(&'a dyn Door, bool);
    impl Door for Guarded<'_> {
        fn helper_protocol(&self) -> Option<u32> {
            self.0.helper_protocol()
        }
        fn helper_cli_link(&self, name: &str) -> Result<(), String> {
            self.0.helper_cli_link(name)
        }
        fn other_users_use_k2(&self) -> bool {
            self.1 || self.0.other_users_use_k2()
        }
    }
    let mut report = settle(&facts, &os, &Guarded(&MacDoor, guard_at_switch))?;
    let dir = plan.journal_dir();
    let before = recorded_in(&dir);
    // Nothing to say and nothing said before (a record that said a link
    // was stale is replaced once it isn't).
    if !report.worth_recording() && before.is_none() {
        return Some(report);
    }
    if !report.stale().is_empty() {
        // Which `k2` a new Terminal window runs: the stale link, or ours.
        let shell = crate::cli_install::user_shell();
        report.new_terminals_run_k2 =
            crate::process::login_shell_path(&shell).and_then(|p| crate::cli_install::first_on_path(&p, cli_root_link::PREDECESSOR_NAME));
    }
    let same = before.is_some_and(|r| Report { at: report.at, ..r } == report);
    if !same {
        crate::log_debug!("[k5-cli-link] {}", report.log_line());
        eprintln!("[k5-cli-link] {}", report.log_line());
        if let Err(e) = record_in(&os, &dir, &report) {
            eprintln!("[k5-cli-link] the record couldn't be written: {e}");
        }
    }
    Some(report)
}

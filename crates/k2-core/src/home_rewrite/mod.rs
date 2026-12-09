//! The stored-path rewrite at K5's home move (debut row I4).
//!
//! Once `~/.k2` is a link to `~/.k5`, a freshly canonicalized path comes
//! out as `.k5` while rows written before say `.k2`, so exact-match
//! lookups miss from the first boot. So the rewrite runs IN the move: in
//! the new daemon's first boot, right after the rename and the link
//! (`k2_client::home_move`), while the move still holds the home's lock and
//! before any store opens for normal use. It re-runs at each boot while
//! the old name's link exists, for rows written meanwhile by code that
//! still builds old paths.
//!
//! The 17 store items of the survey (`2026-11-16-k5-db-path-columns`):
//! the main database's columns ([`sqlite::MAIN`], items 1-12), the token
//! ledger's ([`sqlite::TOKENS`], 16), `skin.db`'s room paths
//! ([`sqlite::SKIN`], 17), Thread attachments in `k2-threads.redb`
//! ([`threads`], 15), and `docs.redb`'s doc keys, last-read rows and
//! shares (13, 14), which the daemon owns: it passes them in as an
//! [`ExtraStore`] (`k2_daemon::docs::home_move`).
//!
//! One rule for every column ([`Rule`]): the home's old prefixes become
//! the new one; a moved workspace's `<root>/.k2/...` (absolute) or `.k2/...`
//! (relative to that workspace) becomes `.k5/...`. JSON columns change only
//! the named keys, every other byte kept. `deploy_audit` (hash-chained) is
//! never touched.
//!
//! Each store: plan (reads), journal every change (value before and
//! after) and flush it, one transaction, a commit line. A crash before the
//! commit leaves the store as it was, and the next run plans the same
//! changes again; after it, the next run finds nothing left to change
//! (every rule matches only an old prefix). [`rollback`] replays the
//! journal backwards, restoring each value that is still the rewrite's.
//! A store that fails is left as it was and logged; the link keeps its old
//! rows working.

mod count;
pub mod journal;
pub mod json_edit;
pub mod sqlite;
pub mod threads;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::home_move::{self, HomeMarker, HomeNames, MoveEnv, MoveOutcome};
use journal::{Change, Journal, Line};
pub use count::rows_under;
pub use sqlite::{StoreCount, Undone};

/// Milliseconds since the epoch (journal stamps).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A workspace whose private folder moved (`<root>/.k2` to `<root>/.k5`,
/// the old name a link). Row I5 (the workspace move) makes these; the
/// home move alone has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedWorkspace {
    pub project_id: String,
    pub root: String,
    pub old_names: Vec<String>,
    pub new_name: String,
}

/// The one rewrite rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rule {
    /// `(old prefix, new prefix)` for the home, longest old first.
    pub home: Vec<(String, String)>,
    /// Moved workspaces, longest root first.
    pub workspaces: Vec<MovedWorkspace>,
}

fn join(base: &str, name: &str) -> String {
    Path::new(base).join(name).to_string_lossy().into_owned()
}

fn swap(v: &str, old: &str, new: &str) -> Option<String> {
    crate::paths::is_under(v, old).then(|| format!("{new}{}", &v[old.len()..]))
}

impl Rule {
    /// The home move's rule: `<user home>/<old>` and `<user home>/.k2so`
    /// (spelled as given, and canonical) become `<user home>/<new>` in the
    /// same spelling; plus the moved workspaces.
    pub fn for_home(user_home: &Path, old_name: &str, new_name: &str, workspaces: Vec<MovedWorkspace>) -> Rule {
        let mut bases = vec![user_home.to_string_lossy().into_owned()];
        if let Ok(c) = dunce::canonicalize(user_home) {
            let c = c.to_string_lossy().into_owned();
            if !bases.contains(&c) {
                bases.push(c);
            }
        }
        let mut olds = vec![old_name.to_string()];
        if old_name == ".k2" {
            olds.push(".k2so".to_string());
        }
        let mut home = Vec::new();
        for b in &bases {
            for o in &olds {
                home.push((join(b, o), join(b, new_name)));
            }
        }
        Rule::new(home, workspaces)
    }

    pub fn new(mut home: Vec<(String, String)>, mut workspaces: Vec<MovedWorkspace>) -> Rule {
        home.sort_by_key(|h| std::cmp::Reverse(h.0.len()));
        workspaces.sort_by_key(|w| std::cmp::Reverse(w.root.len()));
        Rule { home, workspaces }
    }

    /// An absolute path's new form, or `None` when no old prefix holds it.
    pub fn abs(&self, v: &str) -> Option<String> {
        for (old, new) in &self.home {
            if let Some(n) = swap(v, old, new) {
                // A workspace inside the home that moved too.
                return Some(self.abs_ws(&n).unwrap_or(n));
            }
        }
        self.abs_ws(v)
    }

    fn abs_ws(&self, v: &str) -> Option<String> {
        for w in &self.workspaces {
            for o in &w.old_names {
                if let Some(n) = swap(v, &join(&w.root, o), &join(&w.root, &w.new_name)) {
                    return Some(n);
                }
            }
        }
        None
    }

    /// A path relative to `project`'s workspace: a leading old name becomes
    /// the new one, when that workspace moved.
    pub fn rel(&self, project: Option<&str>, v: &str) -> Option<String> {
        let w = self.workspaces.iter().find(|w| Some(w.project_id.as_str()) == project)?;
        w.old_names.iter().find_map(|o| {
            if v == o {
                Some(w.new_name.clone())
            } else {
                v.strip_prefix(o.as_str()).filter(|r| r.starts_with('/')).map(|r| format!("{}{r}", w.new_name))
            }
        })
    }

    pub fn abs_or_rel(&self, project: Option<&str>, v: &str) -> Option<String> {
        if Path::new(v).is_absolute() {
            self.abs(v)
        } else {
            self.rel(project, v)
        }
    }

    /// The old folder names every match contains (a cheap SQL filter).
    pub fn needles(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let names = self
            .home
            .iter()
            .filter_map(|(o, _)| Path::new(o).file_name().map(|n| n.to_string_lossy().into_owned()))
            .chain(self.workspaces.iter().flat_map(|w| w.old_names.iter().cloned()));
        for n in names {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }
}

/// Where the crash tests stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A store's changes are in the journal; the store is not changed.
    Journaled(String),
    /// Changed inside its transaction; not committed.
    Applied(String),
    /// Committed; the journal's commit line not written.
    Committed(String),
    /// Every store done; the journal's done line not written.
    Done,
}

/// The crash tests' hook (`Err` = the process died there).
pub trait Checkpoint {
    fn at(&self, _step: &Step) -> Result<(), RewriteError> {
        Ok(())
    }
}

/// No crashes.
pub struct NoCrash;
impl Checkpoint for NoCrash {}

#[derive(Debug)]
pub enum RewriteError {
    /// A crash test stopped the run here.
    Crashed(Step),
    /// One store failed (left as it was).
    Store { store: String, err: String },
    /// The journal itself failed: nothing more is changed.
    Journal(String),
}

impl std::fmt::Display for RewriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RewriteError::Crashed(s) => write!(f, "stopped at {s:?}"),
            RewriteError::Store { store, err } => write!(f, "{store}: {err}"),
            RewriteError::Journal(e) => write!(f, "rewrite journal: {e}"),
        }
    }
}

impl std::error::Error for RewriteError {}

/// A store the daemon owns (`docs.redb`): it plans, journals, applies and
/// undoes its own changes through its owners' code.
pub trait ExtraStore {
    /// The store's name under the home, as the journal spells it.
    fn name(&self) -> &'static str;
    fn rewrite(&self, home: &Path, rule: &Rule, journal: &mut Journal, run: &str, cp: &dyn Checkpoint) -> Result<StoreCount, RewriteError>;
    fn rollback(&self, home: &Path, changes: &[&Change]) -> Result<Undone, String>;
}

/// What a run or a rollback did, by store.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub changed: BTreeMap<String, StoreCount>,
    pub undone: BTreeMap<String, Undone>,
    /// Stores that failed, with why (left as they were).
    pub failed: Vec<(String, String)>,
}

impl Report {
    pub fn total_changed(&self) -> usize {
        self.changed.values().map(|c| c.changed).sum()
    }
}

/// The main database's files: `k2.db`, and an older `k2so.db` that is still
/// a real file (normally it is a link to `k2.db`, or gone).
fn main_dbs(home: &Path) -> Vec<(String, PathBuf)> {
    ["k2.db", "k2so.db"]
        .iter()
        .map(|n| (n.to_string(), home.join(n)))
        .filter(|(_, p)| std::fs::symlink_metadata(p).map(|m| m.is_file()).unwrap_or(false))
        .collect()
}

fn is_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// Rewrite every store under `home` by `rule`. A crash (test) ends the run
/// at once; a store that fails is recorded and the others still run.
pub fn run(home: &Path, rule: &Rule, extra: &[&dyn ExtraStore], cp: &dyn Checkpoint) -> Result<Report, RewriteError> {
    let mut report = Report::default();
    let run = format!("{}-{}", now_ms(), uuid::Uuid::new_v4().simple());
    let mut journal = Journal::open(home).map_err(|e| RewriteError::Journal(e.to_string()))?;
    let record = |report: &mut Report, name: &str, r: Result<StoreCount, RewriteError>| -> Result<(), RewriteError> {
        match r {
            Ok(c) => {
                if c != StoreCount::default() {
                    report.changed.insert(name.to_string(), c);
                }
                Ok(())
            }
            Err(RewriteError::Store { store, err }) => {
                crate::log_debug!("[home-rewrite] {store} left as it was: {err}");
                report.failed.push((store, err));
                Ok(())
            }
            Err(e) => Err(e),
        }
    };
    let mains = main_dbs(home);
    for (name, path) in &mains {
        let r = sqlite::rewrite_store(path, name, sqlite::MAIN, rule, &mut journal, &run, cp);
        record(&mut report, name, r)?;
    }
    for (name, items) in [("usage/tokens.sqlite", sqlite::TOKENS), ("skin.db", sqlite::SKIN)] {
        let path = home.join(name);
        if is_file(&path) {
            let r = sqlite::rewrite_store(&path, name, items, rule, &mut journal, &run, cp);
            record(&mut report, name, r)?;
        }
    }
    let threads_path = home.join(threads::STORE);
    if !rule.workspaces.is_empty() && is_file(&threads_path) {
        let projects = match mains.first() {
            Some((_, p)) => threads::conversation_projects(p),
            None => Ok(Default::default()),
        };
        let r = projects
            .map_err(|err| RewriteError::Store { store: threads::STORE.to_string(), err })
            .and_then(|projects| threads::rewrite(&threads_path, &projects, rule, &mut journal, &run, cp));
        record(&mut report, threads::STORE, r)?;
    }
    for e in extra {
        let r = e.rewrite(home, rule, &mut journal, &run, cp);
        record(&mut report, e.name(), r)?;
    }
    cp.at(&Step::Done)?;
    // A run that changed nothing (most boots' straggler pass) adds no line.
    if journal.appended() > 0 {
        journal.append(&[Line::Done { run }]).map_err(|e| RewriteError::Journal(e.to_string()))?;
    }
    Ok(report)
}

/// Undo every change the journal in `home` holds, newest first, store by
/// store; then keep the journal aside as `rewrite-journal.rolled-back-<ms>.jsonl`.
/// Runs before the folder is renamed back ([`rollback_home_move`]).
pub fn rollback(home: &Path, extra: &[&dyn ExtraStore]) -> Result<Report, String> {
    let lines = journal::read_all(home).map_err(|e| e.to_string())?;
    let changes = journal::changes(&lines);
    let mut report = Report::default();
    let mut stores: Vec<&str> = Vec::new();
    for c in &changes {
        if !stores.contains(&c.store.as_str()) {
            stores.push(&c.store);
        }
    }
    for store in stores {
        let mine: Vec<&Change> = changes.iter().copied().filter(|c| c.store == store).collect();
        let r = if let Some(e) = extra.iter().find(|e| e.name() == store) {
            e.rollback(home, &mine)
        } else if store == threads::STORE {
            threads::rollback(&home.join(store), &mine)
        } else {
            sqlite::rollback_store(&home.join(store), &mine)
        };
        match r {
            Ok(u) => {
                report.undone.insert(store.to_string(), u);
            }
            Err(e) => report.failed.push((store.to_string(), e)),
        }
    }
    if !report.failed.is_empty() {
        return Err(format!("rollback left stores changed: {:?}", report.failed));
    }
    let p = journal::path(home);
    if p.exists() {
        let kept = p.with_file_name(format!("rewrite-journal.rolled-back-{}.jsonl", now_ms()));
        std::fs::rename(&p, &kept).map_err(|e| format!("keep the journal: {e}"))?;
    }
    Ok(report)
}

/// The workspaces of the main database whose private folder moved: a real
/// `<root>/<new>` with the old name (`.k2`, `.k2so`) a link to it.
pub fn moved_workspaces(main_db: &Path, new_name: &str) -> Result<Vec<MovedWorkspace>, String> {
    let conn = sqlite::open(main_db).map_err(|e| e.to_string())?;
    let mut st = conn.prepare("SELECT id, path FROM projects").map_err(|e| e.to_string())?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let (id, root) = row.map_err(|e| e.to_string())?;
        let new = Path::new(&root).join(new_name);
        if !std::fs::symlink_metadata(&new).map(|m| m.is_dir()).unwrap_or(false) {
            continue;
        }
        let old_names: Vec<String> = [".k2", ".k2so"]
            .iter()
            .filter(|o| **o != new_name)
            .filter(|o| {
                let link = Path::new(&root).join(o);
                std::fs::symlink_metadata(&link).map(|m| m.file_type().is_symlink()).unwrap_or(false)
                    && match (dunce::canonicalize(&link), dunce::canonicalize(&new)) {
                        (Ok(a), Ok(b)) => a == b,
                        _ => false,
                    }
            })
            .map(|o| o.to_string())
            .collect();
        let mut old_names = old_names;
        // The workspace move's own journal (row I5, `.k5/moved-from-k2.json`)
        // names the old folder even once its link was removed.
        if let Some(from) = moved_from(&new) {
            if from != new_name && !old_names.contains(&from) {
                old_names.push(from);
            }
        }
        if !old_names.is_empty() {
            out.push(MovedWorkspace { project_id: id, root, old_names, new_name: new_name.to_string() });
        }
    }
    Ok(out)
}

/// The old folder name a workspace move's journal names
/// (`<root>/.k5/moved-from-k2.json`, `movedFrom`), if there is one.
fn moved_from(new_dir: &Path) -> Option<String> {
    let bytes = std::fs::read(new_dir.join("moved-from-k2.json")).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let from = v.get("movedFrom")?.as_str()?;
    (from.starts_with('.') && !from.contains('/') && !from.contains('\\')).then(|| from.to_string())
}

/// What the boot step runs besides the move: the stores the daemon owns
/// and a step between the move and the rewrite. (The marker is not
/// written here: it comes last, once the daemon answers ready,
/// `home_move::finish_after_ready`.)
pub struct Boot<'a> {
    pub extra: &'a [&'a dyn ExtraStore],
    /// Runs after the home move and before the rewrite plans (given the
    /// home): the workspace move (row I5) goes here, so the workspaces it
    /// moves are rewritten in the same pass.
    pub before_rewrite: &'a dyn Fn(&Path),
    pub cp: &'a dyn Checkpoint,
}

/// What the boot step did.
#[derive(Debug)]
pub enum BootMove {
    /// Not the k5 brand (or the home override is set): nothing.
    NotThisBuild,
    /// The move was refused; nothing changed.
    Refused(home_move::Refusal),
    /// The home moved (or a fresh one was made) and stored paths were
    /// rewritten.
    Moved { home: PathBuf, report: Report },
    /// Moved before; the straggler pass ran (or was skipped: `None`).
    AlreadyMoved { home: PathBuf, report: Option<Report> },
    /// The old name links elsewhere; nothing moved.
    LinkedElsewhere { target: PathBuf },
}

/// The daemon's first-boot step (before the K2SO move, the DB, the port):
/// move the home, rewrite stored paths under the move's lock, set the
/// journal to `rewritten`, and let the lock go. The marker waits for
/// ready (`home_move::finish_after_ready`). Every later boot, while the old name is
/// still a link, re-runs the rewrite for rows written meanwhile.
pub fn at_boot(names: &dyn HomeNames, by: &str, boot: &Boot<'_>) -> Result<BootMove, String> {
    if !names.moves_home() || crate::paths::home_override().is_some() {
        return Ok(BootMove::NotThisBuild);
    }
    let user_home = crate::paths::home_dir().ok_or("no home directory")?;
    at_boot_in(&user_home, names, &home_move::SystemEnv, by, boot)
}

/// [`at_boot`] over an explicit user home and machine.
pub fn at_boot_in(
    user_home: &Path,
    names: &dyn HomeNames,
    env: &dyn MoveEnv,
    by: &str,
    boot: &Boot<'_>,
) -> Result<BootMove, String> {
    let moved = home_move::run_move_at(user_home, names, env, by).map_err(|e| e.to_string())?;
    let rewrite = |home: &Path| -> Result<Report, String> {
        (boot.before_rewrite)(home);
        let workspaces = match main_dbs(home).first() {
            Some((_, p)) => moved_workspaces(p, names.new_name())?,
            None => Vec::new(),
        };
        let rule = Rule::for_home(user_home, names.old_name(), names.new_name(), workspaces);
        run(home, &rule, boot.extra, boot.cp).map_err(|e| e.to_string())
    };
    match moved.outcome {
        MoveOutcome::NotThisBuild => Ok(BootMove::NotThisBuild),
        MoveOutcome::Refused(r) => Ok(BootMove::Refused(r)),
        MoveOutcome::LinkedElsewhere { target } => Ok(BootMove::LinkedElsewhere { target }),
        MoveOutcome::Moved(rec) | MoveOutcome::FreshInit(rec) => {
            let home = rec.to.clone();
            // The home has moved: an error from here on says so (the
            // daemon's log line takes its text from the error).
            let after_move = |e: String| {
                format!(
                    "the home moved to {} and {} links to it, but {e}; the next start finishes it",
                    home.display(),
                    rec.from.display()
                )
            };
            let report = rewrite(&home).map_err(|e| after_move(format!("rewriting its stored paths stopped ({e})")))?;
            home_move::set_phase(&home, home_move::Phase::Rewritten).map_err(|e| after_move(format!("its journal couldn't be set to rewritten ({e})")))?;
            drop(moved.lock);
            Ok(BootMove::Moved { home, report })
        }
        MoveOutcome::AlreadyMoved { home } => {
            let old = user_home.join(names.old_name());
            let linked = std::fs::symlink_metadata(&old).map(|m| m.file_type().is_symlink()).unwrap_or(false);
            if !linked || home_move::read_record(&home).ok().flatten().is_none() {
                return Ok(BootMove::AlreadyMoved { home, report: None });
            }
            // Stragglers: only under the home's lock (no daemon running).
            let Ok(lock) = env.lock_daemon(&home) else {
                return Ok(BootMove::AlreadyMoved { home, report: None });
            };
            let report = rewrite(&home)?;
            drop(lock);
            Ok(BootMove::AlreadyMoved { home, report: Some(report) })
        }
    }
}

/// Undo a move: the marker first (L3's `remove_marker`: the K2 the home
/// goes back to must not stop with exit 77), the stored paths next (by
/// the journal), then the folder (`home_move::rollback_move_at`).
///
/// Under the move lock throughout (`home_move::MOVE_LOCK_NAME`); a daemon
/// is ruled out by taking `daemon.lock` and letting it go before anything
/// changes (Windows can't rename a folder with a file open inside it). If
/// the folder can't be renamed back (tried for about three seconds), the
/// link and the marker are put back, so the home is as it was; the stored
/// paths stay rolled back, which the link keeps working and K5's next boot
/// rewrites again (its straggler pass, while the old name is a link).
pub fn rollback_home_move(
    user_home: &Path,
    names: &dyn HomeNames,
    env: &dyn MoveEnv,
    extra: &[&dyn ExtraStore],
    marker: &dyn HomeMarker,
) -> Result<(Report, home_move::Rollback), String> {
    let _move_lock = env.lock_move(user_home).map_err(|e| home_move::move_lock_refusal(e).to_string())?;
    let new = user_home.join(names.new_name());
    let mut saved_marker: Option<(PathBuf, Vec<u8>)> = None;
    let report = if std::fs::symlink_metadata(&new).map(|m| m.is_dir()).unwrap_or(false) {
        // No daemon may run while values go back: proved, then let go.
        home_move::prove_no_daemon(env, &new).map_err(|holder| format!("a daemon is running on the home ({holder})"))?;
        let real = dunce::canonicalize(&new).unwrap_or_else(|_| new.clone());
        if let Some(marker_path) = home_move::marker_file_name().map(|name| real.join(name)) {
            if let Ok(bytes) = std::fs::read(&marker_path) {
                saved_marker = Some((marker_path, bytes));
            }
        }
        marker.remove(&real).map_err(|e| format!("remove the K5 marker: {e}"))?;
        rollback(&new, extra)?
    } else {
        Report::default()
    };
    match home_move::rollback_move_at(user_home, names, env, marker) {
        Ok(back) => Ok((report, back)),
        Err(e) => {
            let mut note = String::new();
            if let Some((path, bytes)) = &saved_marker {
                if std::fs::symlink_metadata(path).is_err() {
                    note = match home_move::put_back_file(path, bytes) {
                        Ok(()) => "; the marker is back".into(),
                        Err(pe) => format!("; the marker couldn't be put back ({pe})"),
                    };
                }
            }
            Err(format!("{e}{note}; the stored paths stay rolled back (they reach the same files through the link)"))
        }
    }
}

#[cfg(all(test, unix))]
mod tests;

//! K5's takeover of a K2 install (PRD `prd-k2-k5-bridge-handover-v2`
//! 6.9, 11, 12; lane L2's engine brought to the v2 steps and the
//! Steward's 12-02 ruling, "the engine gives").
//!
//! | # | step | does | undo |
//! |---|---|---|---|
//! | 1 | preflight | K2's home is a real folder and K5's isn't there; K2 is the bridge or later; no import was stored; this app isn't translocated or K2; no stop asked for in the last 2 min; K5's journal folder is private (made 0700); the multi-user guard; each hook's own | — |
//! | 1 | `pending-flag` | writes `~/.k2/takeover-pending.json` (0600, atomic) and the handoff file `serving` | removes the flag (after every later undo) |
//! | 2 | hooks before the quit (`receive-handover`, C6) | | the hook's |
//! | 3 | `quit-old-app` | SIGTERM to K2.app's main program, wait | K2.app reopened once K2 is back |
//! | 4 | `stop-old` | `bootout` K2's jobs (no stop intent: ptyd and its agents stay), then **take `daemon.lock`** (waiting for K2's daemon to let it go), then **re-read the pending flag: gone means K2's Restore ran, so abort** (12.3.7 MUST 2) | let go of the lock; K2's jobs start again once the flag is gone |
//! | 5 | `retire-old-jobs` | K2's job files moved beside the journal | moved back |
//! | 6 | hooks while locked (`write-vault-key`, C6) | | the hook's (deletes K5's vault items) |
//! | 7 | `release-home` | **closes the engine's `daemon.lock` and proves it holds no other handle under `~/.k2` or `~/.k5`** (D3, 11.3 (1)); from here the pending flag alone keeps K2 from starting | — |
//! | 8 | hooks before the start (`keychain-check`) | | the hook's |
//! | 9 | `start-new` | listens on the takeover socket, writes and loads K5's daemon job, **answers "go" only to K5's daemon** (peer check, 11.3), waits until it answers ready on `~/.k5`: K5's daemon moved the home at boot under the move lock, taking `daemon.lock` itself (no fd is passed) | `bootout` K5's daemon (agents kept), its job file removed, then `<K5 daemon> --k5-home-undo` (L4's rollback; also clears a `planned` move journal left in `~/.k2`, D4) |
//! | 10 | `relink-cli` | the `k2`/`k5`/`k2so` links that run K2's CLI re-pointed at K5's (G3); `/usr/local/bin` left alone while another account uses K2 | the old targets back |
//! | 11 | `await-marker` | waits for K5's daemon's marker (the commit) and L4's journal at `done`; then the pending flag is gone (K5's daemon clears it; the engine removes a leftover) and the handoff file says `committed` | — (after the commit nothing is undone) |
//! | 15 | trash (later, [`Takeover::trash_old`]) | K2.app to the Trash once both retire modes are recorded in K5's import record, unless the guard keeps it | — |
//!
//! Steps 12–14 (the vault re-key and K2's two retire modes) are K5's
//! daemon's, after the commit: it holds the retire secret.
//!
//! Any failure before the commit undoes every step that BEGAN, in reverse,
//! then removes the pending flag, starts K2's jobs again, reopens K2.app
//! if it ran, and writes the handoff file `aborted` (after the vault hook's
//! undo deleted K5's vault items, MUST 3). A crash leaves the journal; the
//! next launch undoes what it lists, then starts over. Never two daemons
//! able to start: K2's jobs are stopped before K5's is written and started
//! again only after it is gone.
//!
//! Dark: [`entry`] does nothing unless this build's brand is k5 and its
//! brand file allows a takeover. The engine takes any plan (tests, rig).

pub mod commit_gate;
pub mod entry;
pub mod handover_hooks;
pub mod hooks;
pub mod journal;
pub mod marker;
pub mod os;
pub mod plan;
pub mod reads;
#[cfg(unix)]
pub mod real_os;
pub mod switch_error;
pub mod system_cli_link;
#[cfg(all(test, unix))]
mod system_cli_link_tests;

// Unix paths throughout (`/Users/p/.k2`).
#[cfg(all(test, unix))]
mod fake;
#[cfg(all(test, unix))]
mod tests;
#[cfg(all(test, unix))]
mod real_os_tests;
#[cfg(all(test, unix))]
mod bundle_tests;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use hooks::{HandStep, Place};
use journal::Journal;
use os::{wait_until, Kind, Os, OtherUser};
use plan::Plan;

/// The engine's own steps, in order (hooks run in their [`Place`]).
pub const PENDING_FLAG: &str = "pending-flag";
pub const QUIT_OLD_APP: &str = "quit-old-app";
pub const STOP_OLD: &str = "stop-old";
pub const RETIRE_OLD_JOBS: &str = "retire-old-jobs";
pub const RELEASE_HOME: &str = "release-home";
pub const START_NEW: &str = "start-new";
pub const RELINK_CLI: &str = "relink-cli";
pub const AWAIT_MARKER: &str = "await-marker";

/// The undos that still run after another undo failed (0.47.3): they give
/// K2 its job files and its lock back and touch neither home nor flag.
pub const UNDO_AFTER_FAILURE: [&str; 4] = [RELEASE_HOME, RETIRE_OLD_JOBS, STOP_OLD, QUIT_OLD_APP];

/// The new daemon's argument that undoes a home move (k2-daemon answers
/// it with L4's `home_rewrite::rollback_home_move`).
pub const UNDO_HOME_ARG: &str = "--k5-home-undo";

/// The new daemon's argument that deletes K5's vault items (macOS): the
/// helper writes them trusting K5's daemon only, so only it may delete
/// them (`handover_hooks::sweep_after_undo`).
pub const VAULT_SWEEP_ARG: &str = "--k5-vault-sweep";

/// A stop intent younger than this makes the old daemon END its agents
/// (k2-daemon `daemon_stop::INTENT_MAX_AGE_SECS`).
pub const STOP_INTENT_MAX_AGE_SECS: u64 = 120;

/// The refusal when K2's Restore removed the pending flag while the engine
/// waited for `daemon.lock` (12.3.7 MUST 2).
pub const RESTORED_BY_K2: &str = "restored-by-k2";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// No K2 here (or K2 never ran): a fresh install.
    NothingToTakeOver(String),
    /// The takeover finished before (journal or marker).
    AlreadyDone,
    /// A precondition failed; nothing was changed.
    Refused(String),
    /// Done. Notes for the log (skipped links, the guard).
    Done(Vec<String>),
    /// A step failed and every step that began was undone: K2 is in
    /// charge again.
    RolledBack { step: String, why: String },
    /// A step failed and the undo did not finish: the person must be told,
    /// and the journal is kept for the next launch to try again.
    RollbackIncomplete { step: String, why: String, undo_errors: Vec<String> },
    /// The rig's kill seam: the engine stopped right after this step, as a
    /// killed process would (no undo, the journal and the lock left).
    Killed(String),
}

pub struct Takeover<'a> {
    pub plan: Plan,
    os: &'a dyn Os,
    hooks: Vec<&'a dyn HandStep>,
    /// The rig's seam (`TK_FAIL_AT`): fail right after this step finished,
    /// to prove its undo. Never set by the product.
    fail_after: Option<String>,
    /// The rig's kill seam (`TK_KILL_AT`): stop right after this step as a
    /// killed process would. Never set by the product.
    kill_after: Option<String>,
}

type StepResult = Result<(String, Value), (String, Value)>;

/// How an undo ended (M1).
enum UndoEnd {
    /// Every step's undo ran (no errors), or it stopped at these.
    Undone(Vec<String>),
    /// K5 committed (before the undo, or seen once K5's daemon stopped):
    /// nothing more is undone; the journal goes to `finish_after_commit`.
    Committed(Journal),
}

/// `start-new`'s undo found the commit once K5's daemon was stopped.
const COMMITTED_DURING_UNDO: &str = "committed-during-undo";

impl<'a> Takeover<'a> {
    pub fn new(plan: Plan, os: &'a dyn Os, hooks: Vec<&'a dyn HandStep>) -> Takeover<'a> {
        Takeover { plan, os, hooks, fail_after: None, kill_after: None }
    }

    /// Fail right after `step` (the rigs' undo-after-each-step rows).
    pub fn with_fail_after(mut self, step: Option<String>) -> Takeover<'a> {
        self.fail_after = step;
        self
    }

    /// Stop right after `step` with no undo (the kill-at-each-step rows).
    pub fn with_kill_after(mut self, step: Option<String>) -> Takeover<'a> {
        self.kill_after = step;
        self
    }

    fn hooks_at(&self, place: Place) -> impl Iterator<Item = &'static str> + '_ {
        self.hooks.iter().filter(move |h| h.place() == place).map(|h| h.id())
    }

    /// The step names in the order they run.
    pub fn step_names(&self) -> Vec<&'static str> {
        let mut v = vec![PENDING_FLAG];
        v.extend(self.hooks_at(Place::BeforeQuit));
        v.extend([QUIT_OLD_APP, STOP_OLD, RETIRE_OLD_JOBS]);
        v.extend(self.hooks_at(Place::WhileLocked));
        v.push(RELEASE_HOME);
        v.extend(self.hooks_at(Place::BeforeStart));
        v.extend([START_NEW, RELINK_CLI, AWAIT_MARKER]);
        v
    }

    pub fn status(&self) -> Result<Option<Journal>, String> {
        Journal::load(self.os, &self.plan.journal)
    }

    /// The release Mac's rehearsal, first pass: every preflight check with
    /// nothing written, made or changed (not even K5's journal folder), and
    /// the steps it would run. `Ok(lines)` = it would start; `Err` = the
    /// outcome a real run would answer before touching anything.
    pub fn dry_run(&self) -> Result<Vec<String>, Outcome> {
        match Journal::load(self.os, &self.plan.journal) {
            Err(e) => return Err(Outcome::Refused(e)),
            Ok(Some(j)) if j.finished => return Err(Outcome::AlreadyDone),
            Ok(Some(j)) if !j.entries.is_empty() => {
                return Err(Outcome::Refused(format!(
                    "an earlier run's progress record lists {} step(s); a real run undoes them first",
                    j.begun_steps().len()
                )))
            }
            Ok(_) => {}
        }
        let guard = self.preflight(true)?;
        let mut lines = vec![
            format!("K2's home: {}", self.plan.old_home.display()),
            format!("K5's home after the move: {}", self.plan.new_home.display()),
            format!("progress record: {}", self.plan.journal.display()),
            format!("K5's daemon: {}", self.plan.owner_binary.display()),
        ];
        if guard.is_empty() {
            lines.push("other accounts using K2: none".into());
        } else {
            lines.push(format!(
                "other accounts using K2: {} (K2.app and the shared links stay)",
                guard.iter().map(|u| format!("{} ({})", u.name, u.why)).collect::<Vec<_>>().join(", ")
            ));
        }
        for l in &self.plan.cli_links {
            if let Kind::Link(t) = self.os.kind(&l.link) {
                lines.push(format!("link {} -> {} (re-pointed to {})", l.link.display(), t.display(), l.target.display()));
            }
        }
        for job in &self.plan.old_jobs {
            lines.push(format!("K2 job {}: {}", job.label, if self.os.job_loaded(&job.label) { "loaded" } else { "not loaded" }));
        }
        lines.push(format!("steps: {}", self.step_names().join(", ")));
        Ok(lines)
    }

    /// Run the takeover. See the module docs for the order.
    pub fn run(&self) -> Outcome {
        // One run at a time (the Steward's SHOULD): held to the end of the
        // run, let go with this process if it dies.
        let mut held = match self.run_lock_if_there() {
            Ok(h) => h,
            Err(e) => return Outcome::Refused(e),
        };
        match Journal::load(self.os, &self.plan.journal) {
            Err(e) => return Outcome::Refused(e),
            Ok(Some(j)) if j.finished => return Outcome::AlreadyDone,
            Ok(Some(j)) if !j.entries.is_empty() => {
                // An earlier run stopped half-way (a crash). If K5's daemon
                // committed, finish (never undo); else put K2 back first,
                // then start over.
                match self.undo_journal(j) {
                    UndoEnd::Committed(j) => return self.finish_after_commit(j),
                    UndoEnd::Undone(errors) if !errors.is_empty() => {
                        return Outcome::RollbackIncomplete {
                            step: "an earlier, interrupted run".into(),
                            why: "the earlier run's steps could not all be undone".into(),
                            undo_errors: errors,
                        };
                    }
                    UndoEnd::Undone(_) => {}
                }
            }
            Ok(_) => {}
        }
        let guard = match self.preflight(false) {
            Ok(g) => g,
            Err(o) => return o,
        };
        if held.is_none() {
            // The journal folder was made by this preflight: take the lock
            // now, then make sure no other run began in between.
            held = match self.os.run_lock(&self.plan.journal_dir()) {
                Ok(h) => Some(h),
                Err(e) => return Outcome::Refused(e),
            };
            match Journal::load(self.os, &self.plan.journal) {
                Ok(None) => {}
                Ok(Some(_)) => return Outcome::Refused("another takeover run began meanwhile; nothing was changed".into()),
                Err(e) => return Outcome::Refused(e),
            }
        }
        let _held = held;
        // A new run: an earlier run's undo veto goes, so K5's daemon may
        // commit this one.
        if let Err(e) = self.os.clear_veto(&self.plan.journal_dir()) {
            return Outcome::Refused(e);
        }
        let mut j = Journal::new(self.os.now_secs());
        j.guard = guard.iter().map(|u| format!("{} ({})", u.name, u.why)).collect();
        if let Err(e) = j.save(self.os, &self.plan.journal) {
            return Outcome::Refused(format!("can't write the progress record: {e}"));
        }
        let mut notes = Vec::new();
        if !j.guard.is_empty() {
            notes.push(format!("another account may still use K2 ({}): K2.app and the shared links stay", j.guard.join(", ")));
        }
        for step in self.step_names() {
            j.begin(step, self.os.now_secs());
            if let Err(e) = j.save(self.os, &self.plan.journal) {
                // Nothing of this step ran yet.
                j.entries.pop();
                return self.fail(j, step, format!("can't write the progress record: {e}"));
            }
            match self.apply(step, &j) {
                Ok((detail, data)) => {
                    if !detail.is_empty() && matches!(step, RELINK_CLI | AWAIT_MARKER) {
                        notes.push(format!("{step}: {detail}"));
                    }
                    if let Some(sha) = hooks::session_sha_of(&data) {
                        // The receiver's serve: the handoff file names it.
                        let _ = self.handoff(k5_state::SERVING, Some(sha));
                    }
                    if let Some(rec) = data.get("importRecord") {
                        // The receiver lane's `ImportRecord::received()`: the
                        // engine writes it, in K2's home (it lands in ~/.k5
                        // with the move; a ~/.k5 made now would make the
                        // move refuse). K5's daemon writes `stored` at its
                        // commit.
                        if let Err(e) = self.write_import_record(rec) {
                            j.note(step, data.clone());
                            return self.fail(j, step, format!("can't write K5's import record: {e}"));
                        }
                    }
                    j.finish(step, self.os.now_secs(), detail, data);
                    if step == AWAIT_MARKER {
                        j.finished = true;
                    }
                    if let Err(e) = j.save(self.os, &self.plan.journal) {
                        if step == AWAIT_MARKER {
                            // Committed: nothing is undone any more.
                            notes.push(format!("the progress record couldn't be updated after the commit: {e}"));
                            break;
                        }
                        return self.fail(j, step, format!("can't write the progress record: {e}"));
                    }
                    if self.kill_after.as_deref() == Some(step) {
                        return Outcome::Killed(step.to_string());
                    }
                    if self.fail_after.as_deref() == Some(step) && step != AWAIT_MARKER {
                        j.finished = false;
                        return self.fail(j, step, format!("injected failure after {step}"));
                    }
                }
                Err((why, data)) => {
                    j.note(step, data);
                    return self.fail(j, step, why);
                }
            }
        }
        Outcome::Done(notes)
    }

    fn fail(&self, j: Journal, step: &str, why: String) -> Outcome {
        let _ = j.save(self.os, &self.plan.journal);
        // K5's daemon commits as soon as it answers ready, which can come
        // before a later step fails, or while the undo begins: after the
        // commit nothing is undone (undo_journal decides it under the veto).
        match self.undo_journal(j) {
            UndoEnd::Committed(j) => match self.finish_after_commit(j) {
                Outcome::Done(mut notes) => {
                    notes.push(format!("{step} failed after the commit ({why}); nothing was undone"));
                    Outcome::Done(notes)
                }
                other => other,
            },
            UndoEnd::Undone(errors) if errors.is_empty() => Outcome::RolledBack { step: step.to_string(), why },
            UndoEnd::Undone(errors) => Outcome::RollbackIncomplete { step: step.to_string(), why, undo_errors: errors },
        }
    }

    /// The run lock, when K5's journal folder is there already (else there
    /// is no journal to share yet: [`Takeover::run`] takes it after its
    /// preflight made the folder).
    fn run_lock_if_there(&self) -> Result<Option<Box<dyn std::any::Any>>, String> {
        if self.os.kind(&self.plan.journal_dir()) == Kind::Dir {
            self.os.run_lock(&self.plan.journal_dir()).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Whether K5 may have committed (M1), failing closed: anything at the
    /// marker's name in the real new home; L4's move journal at `done` (in
    /// either home) or unreadable; K5's import record `stored` (in either
    /// home's `app-state`) or unreadable. The receiver's `committed_in` and
    /// more, through [`Os`] so the fake machine answers it too. Every
    /// look goes through [`Os::kind_checked`]: any error but "not there"
    /// (EACCES, EIO, ELOOP; an unreadable link) counts as committed, for
    /// the new home itself and all three facts (the Steward's round-2
    /// fix 1: a stat error never reads as "no commit").
    pub fn committed(&self) -> bool {
        if self.os.kind_checked(&self.plan.new_home).is_err() {
            return true;
        }
        let real = marker::real_home(self.os, &self.plan.new_home);
        match self.os.kind_checked(&real.join(marker::FILE_NAME)) {
            Ok(Kind::Missing) => {}
            Ok(_) | Err(_) => return true,
        }
        let read = |p: &Path| -> Option<Option<Value>> {
            match self.os.kind_checked(p) {
                Ok(Kind::Missing) => None,
                Ok(Kind::File) => Some(self.os.read(p).ok().filter(|b| b.len() <= 1 << 20).and_then(|b| serde_json::from_slice::<Value>(&b).ok())),
                Ok(_) | Err(_) => Some(None),
            }
        };
        for home in [&self.plan.old_home, &real] {
            match read(&crate::home_move::journal_path(home)) {
                None => {}
                Some(Some(v)) if v.get("phase").and_then(Value::as_str) != Some("done") => {}
                Some(_) => return true,
            }
            match read(&home.join("app-state").join(crate::k5_bridge::IMPORT_RECORD)) {
                None => {}
                Some(Some(v)) if v.get("result").and_then(Value::as_str) != Some(crate::k5_bridge::records::ACK_STORED) => {}
                Some(_) => return true,
            }
        }
        false
    }

    /// K5's daemon committed but the engine stopped before it finished (a
    /// crash, a later step failing, or a commit seen as the undo began):
    /// K5's daemon running again, the links, the pending flag's removal
    /// and the handoff file's `committed`. Nothing is undone after the
    /// commit. A commit the facts show but the marker never completes is
    /// left as it is (nothing undone) and said so.
    fn finish_after_commit(&self, mut j: Journal) -> Outcome {
        // A lock a killed run held is gone with its process; let go of ours.
        self.os.release_lock();
        self.os.gate_close();
        let mut notes = vec!["K5's daemon had committed; the takeover finished after a restart".to_string()];
        // An undo that saw the commit late may have stopped K5's daemon.
        if let Some(daemon) = self.plan.new_jobs.first() {
            if !self.os.job_loaded(&daemon.label) && self.os.job_startable(daemon) {
                if let Err(e) = self.os.job_start(daemon) {
                    notes.push(format!("start {}: {e}", daemon.label));
                }
            }
        }
        // Always (idempotent: a link already on K5's CLI is left): an undo
        // that saw the commit late may have put K2's links back.
        j.begin(RELINK_CLI, self.os.now_secs());
        match self.relink_cli(&j) {
            Ok((detail, data)) => {
                if !detail.is_empty() {
                    notes.push(format!("{RELINK_CLI}: {detail}"));
                }
                j.finish(RELINK_CLI, self.os.now_secs(), detail, data);
            }
            Err((why, data)) => {
                j.note(RELINK_CLI, data);
                notes.push(format!("{RELINK_CLI} stopped: {why}"));
            }
        }
        j.begin(AWAIT_MARKER, self.os.now_secs());
        match self.await_marker() {
            Ok((detail, data)) => {
                if !detail.is_empty() {
                    notes.push(format!("{AWAIT_MARKER}: {detail}"));
                }
                j.finish(AWAIT_MARKER, self.os.now_secs(), detail, data);
            }
            Err((why, _)) => {
                let _ = j.save(self.os, &self.plan.journal);
                return Outcome::RollbackIncomplete {
                    step: AWAIT_MARKER.into(),
                    why: "K5's daemon may have committed, so nothing was undone; the next launch finishes it".into(),
                    undo_errors: vec![why],
                };
            }
        }
        j.finished = true;
        if let Err(e) = j.save(self.os, &self.plan.journal) {
            notes.push(format!("the progress record couldn't be updated: {e}"));
        }
        Outcome::Done(notes)
    }

    /// Undo what the journal lists (the person's "give it back", the rig's
    /// `undo`). `Ok` when there was nothing to undo or all of it was.
    /// Never after the commit (decided under the veto, failing closed).
    pub fn undo(&self) -> Result<(), Vec<String>> {
        let _held = match self.run_lock_if_there() {
            Ok(Some(h)) => h,
            Ok(None) => return Ok(()),
            Err(e) => return Err(vec![e]),
        };
        match Journal::load(self.os, &self.plan.journal) {
            Err(e) => Err(vec![e]),
            Ok(None) => Ok(()),
            Ok(Some(j)) if j.finished => Err(vec!["the takeover committed: K5 owns the home; nothing is undone".into()]),
            Ok(Some(j)) => match self.undo_journal(j) {
                UndoEnd::Committed(_) => Err(vec!["the takeover committed: K5 owns the home; nothing is undone".into()]),
                UndoEnd::Undone(errors) if errors.is_empty() => Ok(()),
                UndoEnd::Undone(errors) => Err(errors),
            },
        }
    }

    /// Every launch of K5's app, before anything reads a home (the
    /// Steward's M2): a journal that lists steps is an earlier run a kill,
    /// crash or reboot stopped. Committed: finish it. Else: put K2 back
    /// (the person can switch again from K2). No K2 socket is needed for
    /// either. `None`: no takeover is in progress here.
    pub fn recover(&self) -> Option<Outcome> {
        // A journal that can't be looked at is no "nothing in progress":
        // refused, and the app holds K5's home (fix 2).
        match self.os.kind_checked(&self.plan.journal) {
            Ok(Kind::Missing) => return None,
            Ok(_) => {}
            Err(e) => return Some(Outcome::Refused(e)),
        }
        let _held = match self.run_lock_if_there() {
            Ok(h) => h,
            Err(e) => return Some(Outcome::Refused(e)),
        };
        match Journal::load(self.os, &self.plan.journal) {
            Err(e) => Some(Outcome::Refused(e)),
            Ok(None) => None,
            Ok(Some(j)) if j.finished || j.entries.is_empty() => None,
            Ok(Some(j)) => Some(match self.undo_journal(j) {
                UndoEnd::Committed(j) => self.finish_after_commit(j),
                UndoEnd::Undone(errors) if errors.is_empty() => {
                    Outcome::RolledBack { step: "an earlier, interrupted run".into(), why: "K2 is back; switch again from K2".into() }
                }
                UndoEnd::Undone(errors) => Outcome::RollbackIncomplete {
                    step: "an earlier, interrupted run".into(),
                    why: "the earlier run's steps could not all be undone".into(),
                    undo_errors: errors,
                },
            }),
        }
    }

    /// Reverse every step that began, newest first, then give K2 back
    /// ([`Takeover::restore_k2`]). After an undo that fails, only
    /// [`UNDO_AFTER_FAILURE`]'s still run and K2's jobs are loaded again
    /// ([`Takeover::reload_k2_jobs_after_failure`]); every failure is
    /// reported. The others depend on the later ones (K2's daemon must not
    /// start again on a home that is still moved). Every undo is
    /// idempotent, so the next try redoes them all from the top. The
    /// journal is removed only when everything was undone.
    ///
    /// M1: first the veto (`commit_gate`: K5's daemon writes no marker from
    /// here on; one in flight lands first), then the commit is decided
    /// once from the facts, failing closed ([`Takeover::committed`]); after
    /// K5's daemon is stopped `start-new`'s undo checks them again. A
    /// commit either way: nothing more is undone ([`UndoEnd::Committed`]).
    fn undo_journal(&self, j: Journal) -> UndoEnd {
        let mut errors = Vec::new();
        if let Err(e) = self.os.veto_commit(&self.plan.journal_dir()) {
            let _ = j.save(self.os, &self.plan.journal);
            return UndoEnd::Undone(vec![format!("K5's daemon couldn't be stopped from committing, so nothing was undone: {e}")]);
        }
        if self.committed() {
            return UndoEnd::Committed(j);
        }
        for step in j.begun_steps().iter().rev() {
            // 0.47.3 (12-09): after a failed undo, only the steps that give
            // K2 its job files and its lock back still run (each failure
            // reported); never the flag's (K2 must not start on a home
            // that may still be moved) or any other.
            if !errors.is_empty() && !UNDO_AFTER_FAILURE.contains(&step.as_str()) {
                continue;
            }
            let data = j.entry(step).map(|e| e.data.clone()).unwrap_or(Value::Null);
            match self.undo_step(step, &data) {
                Ok(()) => {}
                Err(e) if e == COMMITTED_DURING_UNDO => return UndoEnd::Committed(j),
                Err(e) => errors.push(format!("{step}: {e}")),
            }
        }
        if errors.is_empty() {
            errors.extend(self.restore_k2(&j));
        } else {
            errors.extend(self.reload_k2_jobs_after_failure(&j));
        }
        if errors.is_empty() {
            if let Err(e) = self.os.remove_file(&self.plan.journal).or_else(|e| if self.os.kind(&self.plan.journal) == Kind::Missing { Ok(()) } else { Err(e) }) {
                errors.push(format!("remove the progress record: {e}"));
            }
        } else {
            let _ = j.save(self.os, &self.plan.journal);
        }
        UndoEnd::Undone(errors)
    }

    /// An undo that stopped part-way (12-09: K2 came back with none of its
    /// jobs, claude-auth included): K2's jobs that `stop-old` stopped are
    /// loaded again all the same, so K2's Restore finds them. K2's daemon
    /// only when its home is a real folder again and K5's daemon is gone
    /// (the pending flag, still up, makes it exit at its boot until K2's
    /// Restore). No wait for it to answer. Each failed start is reported.
    fn reload_k2_jobs_after_failure(&self, j: &Journal) -> Vec<String> {
        let mut errors = Vec::new();
        let Some(e) = j.entry(STOP_OLD) else { return errors };
        let stopped: Vec<String> = match e.data.get("stopped").and_then(Value::as_array) {
            Some(a) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            None => self.plan.old_jobs.iter().map(|j| j.label.clone()).collect(),
        };
        let daemon_ok = self.os.kind(&self.plan.old_home) == Kind::Dir && !self.plan.new_jobs.first().is_some_and(|d| self.os.job_loaded(&d.label));
        for (i, job) in self.plan.old_jobs.iter().enumerate() {
            if !stopped.contains(&job.label) || (i == 0 && !daemon_ok) || self.os.job_loaded(&job.label) || !self.os.job_startable(job) {
                continue;
            }
            if let Err(e) = self.os.job_start(job) {
                errors.push(format!("start {}: {e}", job.label));
            }
        }
        errors
    }

    /// After every step's undo (the pending flag is gone by then): K2's
    /// jobs that `stop-old` stopped start again, K2's daemon answers,
    /// K2.app reopens if `quit-old-app` quit it, and the handoff file says
    /// `aborted` (only now: the vault hook's undo deleted K5's vault items
    /// before, MUST 3).
    fn restore_k2(&self, j: &Journal) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(e) = j.entry(STOP_OLD) {
            let stopped: Vec<String> = match e.data.get("stopped").and_then(Value::as_array) {
                Some(a) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
                // Half-done with no record: start every old job whose file
                // is there (starting a loaded job is a no-op on launchd).
                None => self.plan.old_jobs.iter().map(|j| j.label.clone()).collect(),
            };
            for job in self.plan.old_jobs.iter().filter(|j| stopped.contains(&j.label)) {
                if self.os.job_loaded(&job.label) || !self.os.job_startable(job) {
                    continue;
                }
                if let Err(e) = self.os.job_start(job) {
                    errors.push(format!("start {}: {e}", job.label));
                }
            }
            let daemon_was_stopped = self.plan.old_jobs.first().is_some_and(|d| stopped.contains(&d.label));
            if errors.is_empty()
                && daemon_was_stopped
                && !wait_until(self.os, self.plan.ready_secs, 250, || self.os.daemon_ready(&self.plan.old_home))
            {
                errors.push(format!("K2's daemon did not answer on {}", self.plan.old_home.display()));
            }
        }
        if errors.is_empty() {
            if let (Some(e), Some(app)) = (j.entry(QUIT_OLD_APP), &self.plan.old_app) {
                if e.data.get("was_running").and_then(Value::as_bool) == Some(true) && self.os.app_pids(app).is_empty() {
                    if let Err(e) = self.os.open_app(app) {
                        errors.push(format!("reopen {}: {e}", app.display()));
                    }
                }
            }
        }
        if errors.is_empty() {
            // A `received` import record from this run says `failed` now.
            let path = self.import_record_path();
            if import_result(self.os, &self.plan.old_home).as_deref() == Some("received") {
                if let Some(mut v) = self.os.read(&path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                    v["result"] = json!("failed");
                    if let Err(e) = self.os.write_atomic(&path, v.to_string().as_bytes(), 0o600) {
                        errors.push(format!("mark K5's import record failed: {e}"));
                    }
                }
            }
        }
        if errors.is_empty() && j.has_begun(PENDING_FLAG) {
            if let Err(e) = self.handoff(k5_state::ABORTED, None) {
                errors.push(format!("the handoff file: {e}"));
            }
        }
        errors
    }

    /// After a finished takeover only: move the old app to the Trash, once
    /// K5's import record has both retire results (K5's daemon runs K2's
    /// two retire modes after the re-key) and no other account uses K2.
    pub fn trash_old(&self) -> Result<String, String> {
        let mut j = Journal::load(self.os, &self.plan.journal)?.ok_or("no takeover has run")?;
        if !j.finished || !marker::present(self.os, &self.plan.new_home) {
            return Err("the takeover did not finish; the old app stays".into());
        }
        let Some(app) = &self.plan.old_app else { return Ok("no old app".into()) };
        if !j.guard.is_empty() {
            return Ok(format!("{} stays: another account may still use K2 ({})", app.display(), j.guard.join(", ")));
        }
        // The Steward's NIT: the guard again now, not only the preflight's
        // (an account may have started using K2 since; fails closed).
        match self.os.other_users_with_k2() {
            Ok(v) if v.is_empty() => {}
            Ok(v) => {
                let who = v.iter().map(|u| format!("{} ({})", u.name, u.why)).collect::<Vec<_>>().join(", ");
                return Ok(format!("{} stays: another account may still use K2 ({who})", app.display()));
            }
            Err(e) => return Ok(format!("{} stays: the accounts can't be listed ({e})", app.display())),
        }
        if j.trashed || self.os.kind(app) == Kind::Missing {
            return Ok(format!("{} is not there", app.display()));
        }
        retires_recorded(self.os, &self.plan.old_home)?;
        if !self.os.app_pids(app).is_empty() {
            return Err(format!("{} is running again; it stays", app.display()));
        }
        self.os.trash(app)?;
        j.trashed = true;
        j.save(self.os, &self.plan.journal)?;
        Ok(format!("moved {} to the Trash", app.display()))
    }

    // ── preflight ────────────────────────────────────────────────────

    fn preflight(&self, dry: bool) -> Result<Vec<OtherUser>, Outcome> {
        let p = &self.plan;
        let os = self.os;
        // Anything at the marker's name (fail closed, M1).
        if os.kind(&marker::path_for(os, &p.new_home)) != Kind::Missing {
            return Err(Outcome::AlreadyDone);
        }
        match os.kind(&p.old_home) {
            Kind::Missing => return Err(Outcome::NothingToTakeOver(format!("{} is not there", p.old_home.display()))),
            Kind::Dir => {}
            _ => return Err(Outcome::Refused(format!("{} is not a real folder (a move may be half done: K5's daemon finishes or undoes it)", p.old_home.display()))),
        }
        if os.kind(&p.new_home) != Kind::Missing && !os.is_unused_leftover(&p.new_home) {
            return Err(Outcome::Refused(format!("{} is there already: both homes would be real", p.new_home.display())));
        }
        if p.new_app.components().any(|c| c.as_os_str() == "AppTranslocation") {
            return Err(Outcome::Refused("this app runs from a translocated copy; it must be in Applications first".into()));
        }
        if p.old_app.as_deref() == Some(p.new_app.as_path()) {
            return Err(Outcome::Refused("the old app and this app are the same bundle".into()));
        }
        if p.old_jobs.is_empty() || p.new_jobs.is_empty() {
            return Err(Outcome::Refused("the plan names no daemon job".into()));
        }
        if os.kind(&p.pending_flag()) != Kind::Missing {
            return Err(Outcome::Refused(format!(
                "a pending flag is there already ({}) with no progress record of this app's: K2's Restore decides it",
                p.pending_flag().display()
            )));
        }
        // K2 must be the bridge or later: only it refuses while pending.
        let version = os.daemon_version(&p.old_home).or_else(|| p.old_app.as_deref().and_then(|a| os.app_version(a)));
        match version {
            None => return Err(Outcome::Refused("k2-too-old: K2's version can't be read (open K2 and try again)".into())),
            Some(v) if !crate::takeover_marker::reads_the_marker(&v) => {
                return Err(Outcome::Refused(format!("k2-too-old: K2 is {v}; update K2 to {} first", plan::predecessor::bridge_version())));
            }
            Some(_) => {}
        }
        for home in [&p.old_home, &p.new_home] {
            if os.kind(&home.join("app-state").join(crate::k5_bridge::IMPORT_RECORD)) == Kind::File
                && import_result(os, home).as_deref() == Some(crate::k5_bridge::records::ACK_STORED)
            {
                return Err(Outcome::Refused("a handover was stored here already".into()));
            }
        }
        if let Some(age) = self.stop_intent_age() {
            if age <= STOP_INTENT_MAX_AGE_SECS {
                return Err(Outcome::Refused(format!(
                    "a stop of the old daemon was asked for {age} s ago; it would end the agents, so the takeover waits"
                )));
            }
        }
        for h in &self.hooks {
            if let Err(e) = h.preflight(p) {
                return Err(Outcome::Refused(format!("{}: {e}", h.id())));
            }
        }
        if dry {
            if !matches!(os.kind(&p.journal_dir()), Kind::Missing | Kind::Dir) {
                return Err(Outcome::Refused(format!("K5's journal folder {} is not a real folder", p.journal_dir().display())));
            }
        } else if let Err(e) = os.ensure_private_dir(&p.journal_dir()) {
            return Err(Outcome::Refused(format!("K5's journal folder: {e}")));
        }
        // The multi-user guard fails closed: an error is "in use".
        Ok(match os.other_users_with_k2() {
            Ok(v) => v,
            Err(e) => vec![OtherUser { name: "unknown".into(), why: format!("the accounts can't be listed ({e})") }],
        })
    }

    fn stop_intent_age(&self) -> Option<u64> {
        let path = self.plan.old_home.join("run").join("stop-intent.json");
        if self.os.kind(&path) != Kind::File {
            return None;
        }
        let v: Value = serde_json::from_slice(&self.os.read(&path).ok()?).ok()?;
        let at = v.get("at")?.as_u64()?;
        Some(self.os.now_secs().saturating_sub(at))
    }

    // ── the steps ────────────────────────────────────────────────────

    fn hook(&self, step: &str) -> Option<&'a dyn HandStep> {
        self.hooks.iter().copied().find(|h| h.id() == step)
    }

    fn apply(&self, step: &str, j: &Journal) -> StepResult {
        match step {
            PENDING_FLAG => self.write_pending(),
            QUIT_OLD_APP => self.quit_old_app(),
            STOP_OLD => self.stop_old(),
            RETIRE_OLD_JOBS => self.retire_old_jobs(),
            RELEASE_HOME => self.release_home(),
            START_NEW => self.start_new(),
            RELINK_CLI => self.relink_cli(j),
            AWAIT_MARKER => self.await_marker(),
            other => match self.hook(other) {
                Some(h) => h.apply(&self.plan).map_err(|e| (e, Value::Null)),
                None => Err((format!("unknown step {other}"), Value::Null)),
            },
        }
    }

    fn undo_step(&self, step: &str, data: &Value) -> Result<(), String> {
        match step {
            PENDING_FLAG => {
                // PRD 12.2 and MUST 3: every hook's after-undo (the receiver
                // deletes every item the handover wrote under K5's names,
                // journaled or not) while the flag still keeps K2 off, and
                // before `aborted`. `committed` is false here: undo_journal
                // decided it under the veto before any step (M1), and no
                // commit lands after the veto. The receiver's sweep reads
                // committed_in(real_home) again at its delete.
                for h in &self.hooks {
                    h.after_undo(&self.plan, false).map_err(|e| format!("{}: {e}", h.id()))?;
                }
                self.undo_pending()
            }
            // K2.app reopens in restore_k2, once the flag is gone.
            QUIT_OLD_APP => Ok(()),
            STOP_OLD => {
                // K2's jobs start in restore_k2, once the flag is gone.
                self.os.release_lock();
                Ok(())
            }
            RETIRE_OLD_JOBS => self.undo_retire_old_jobs(data),
            RELEASE_HOME => Ok(()),
            START_NEW => self.undo_start_new(data),
            RELINK_CLI => self.undo_relink_cli(data),
            // The marker is the daemon's; L4's rollback (start-new's undo) removes it.
            AWAIT_MARKER => Ok(()),
            other => match self.hook(other) {
                Some(h) => h.undo(&self.plan, data),
                // A journal from a build with a hook this one lacks: it
                // can't be undone here.
                None => Err(format!("this build can't undo step {other}")),
            },
        }
    }

    /// K5's import record before the move: K2's home's `app-state` (the
    /// same file is `~/.k5/app-state/k2-handover.json` after the move).
    fn import_record_path(&self) -> PathBuf {
        self.plan.old_home.join("app-state").join(crate::k5_bridge::IMPORT_RECORD)
    }

    fn write_import_record(&self, rec: &Value) -> Result<(), String> {
        let path = self.import_record_path();
        if let Some(dir) = path.parent() {
            self.os.create_dir_all(dir)?;
        }
        self.os.write_atomic(&path, rec.to_string().as_bytes(), 0o600)
    }

    /// The handoff file in K5's journal folder (wording for K2 only).
    fn handoff(&self, state: &str, session_sha: Option<&str>) -> Result<(), String> {
        let path = self.plan.journal_dir().join(crate::k5_bridge::handoff::HANDOFF_FILE);
        let keep = (session_sha.is_none() && self.os.kind(&path) == Kind::File)
            .then(|| self.os.read(&path).ok())
            .flatten()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("session_sha").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        let sha = session_sha.map(str::to_string).unwrap_or(keep);
        let body = json!({"v": 1, "session_sha": sha, "state": state}).to_string();
        self.os.write_atomic(&path, body.as_bytes(), 0o600)
    }

    fn write_pending(&self) -> StepResult {
        let flag = self.plan.pending_flag();
        let body = json!({
            "marker": crate::k5_bridge::pending::PENDING_MARKER,
            "v": 1,
            "startedAt": self.os.now_secs(),
            "by": self.plan.owner_id,
            "journal": self.plan.journal,
        })
        .to_string();
        self.os.write_atomic(&flag, body.as_bytes(), 0o600).map_err(|e| (format!("can't write the pending flag: {e}"), Value::Null))?;
        // MUST 1: `serving` before the receiver connects.
        self.handoff(k5_state::SERVING, Some("")).map_err(|e| (format!("can't write the handoff file: {e}"), json!({"flag": true})))?;
        Ok((flag.display().to_string(), json!({"flag": true})))
    }

    fn undo_pending(&self) -> Result<(), String> {
        let flag = self.plan.pending_flag();
        match self.os.kind(&flag) {
            Kind::Missing => Ok(()),
            _ => self.os.remove_file(&flag),
        }
    }

    fn quit_old_app(&self) -> StepResult {
        let Some(app) = &self.plan.old_app else { return Ok(("no old app".into(), json!({"was_running": false}))) };
        let pids = self.os.app_pids(app);
        if pids.is_empty() {
            return Ok(("not running".into(), json!({"was_running": false})));
        }
        let data = json!({"was_running": true});
        for pid in &pids {
            if let Err(e) = self.os.terminate(*pid) {
                return Err((format!("can't ask the old app ({pid}) to quit: {e}"), data));
            }
        }
        let gone = wait_until(self.os, self.plan.quit_secs, 200, || pids.iter().all(|p| !self.os.pid_alive(*p)));
        if !gone {
            return Err((format!("the old app did not quit within {} s", self.plan.quit_secs), data));
        }
        Ok((format!("quit {} process(es)", pids.len()), data))
    }

    fn stop_old(&self) -> StepResult {
        let mut stopped: Vec<String> = Vec::new();
        for job in &self.plan.old_jobs {
            if !self.os.job_loaded(&job.label) {
                continue;
            }
            if let Err(e) = self.os.job_stop(job) {
                return Err((format!("can't stop {}: {e}", job.label), json!({"stopped": stopped})));
            }
            stopped.push(job.label.clone());
        }
        let data = json!({"stopped": stopped});
        let home = &self.plan.old_home;
        // K2's daemon is gone when its lock is free: take it and hold it.
        match self.os.take_lock(home, self.plan.stop_secs) {
            Ok(true) => {}
            Ok(false) => return Err((format!("K2's daemon still holds {} after {} s", home.join("daemon.lock").display(), self.plan.stop_secs), data)),
            Err(e) => return Err((format!("can't take {}: {e}", home.join("daemon.lock").display()), data)),
        }
        if !wait_until(self.os, self.plan.stop_secs, 250, || !self.os.daemon_ready(home)) {
            return Err((format!("a daemon still answers on {} after {} s", home.display(), self.plan.stop_secs), data));
        }
        // MUST 2: K2's Restore may have run while the engine waited for the
        // lock (it holds the lock through removing the flag). The flag gone
        // means K2 took itself back: abort, move nothing.
        if self.os.kind(&self.plan.pending_flag()) == Kind::Missing {
            return Err((format!("{RESTORED_BY_K2}: the pending flag is gone (K2 restored itself); nothing moves"), data));
        }
        Ok((format!("stopped {}; holding daemon.lock", if stopped.is_empty() { "nothing (no job loaded)".to_string() } else { stopped.join(" ") }), data))
    }

    fn retire_old_jobs(&self) -> StepResult {
        let backup = self.plan.backup_dir();
        if let Err(e) = self.os.create_dir_all(&backup) {
            return Err((format!("can't make {}: {e}", backup.display()), json!({"moved": []})));
        }
        let mut moved: Vec<String> = Vec::new();
        for job in &self.plan.old_jobs {
            if self.os.kind(&job.file) != Kind::File {
                continue;
            }
            let to = backup.join(format!("{}.plist", job.label));
            if let Err(e) = self.os.rename(&job.file, &to) {
                return Err((format!("can't move {} aside: {e}", job.file.display()), json!({"moved": moved})));
            }
            moved.push(job.label.clone());
        }
        Ok((format!("moved aside: {}", if moved.is_empty() { "none".to_string() } else { moved.join(" ") }), json!({"moved": moved})))
    }

    fn undo_retire_old_jobs(&self, _data: &Value) -> Result<(), String> {
        let backup = self.plan.backup_dir();
        let mut errors = Vec::new();
        for job in &self.plan.old_jobs {
            let saved = backup.join(format!("{}.plist", job.label));
            if self.os.kind(&saved) != Kind::File {
                continue;
            }
            if self.os.kind(&job.file) != Kind::Missing {
                // Something else took the name (start-new's undo runs first
                // and removes this app's file): keep the saved copy.
                errors.push(format!("{} is in the way; {} kept", job.file.display(), saved.display()));
                continue;
            }
            if let Err(e) = self.os.rename(&saved, &job.file) {
                errors.push(format!("move {} back: {e}", job.label));
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    /// D3 (11.3 (1), "the engine gives"): close the engine's `daemon.lock`
    /// and prove it holds nothing else under either home before K5's
    /// daemon starts and moves the home. On Windows an open handle inside
    /// the folder stops its rename; everywhere, K5's move must take
    /// `daemon.lock` itself. From here until K5's daemon takes it, the
    /// pending flag keeps every K2 0.46.20 from starting.
    fn release_home(&self) -> StepResult {
        self.os.release_lock();
        let dirs = [self.plan.old_home.clone(), self.plan.new_home.clone()];
        match self.os.open_handles_under(&dirs) {
            Ok(open) if open.is_empty() => Ok(("no handle left under the homes".into(), Value::Null)),
            Ok(open) => Err((
                format!(
                    "the takeover still holds {} under the home: {}",
                    open.len(),
                    open.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
                ),
                Value::Null,
            )),
            Err(e) => Err((format!("can't list the takeover's open files: {e}"), Value::Null)),
        }
    }

    fn start_new(&self) -> StepResult {
        let daemon = &self.plan.new_jobs[0];
        let mut wrote = false;
        let data = |w: bool, s: bool| json!({"wrote_file": w, "started": s});
        // Listen before the daemon can look for the socket.
        if let Err(e) = self.os.gate_open(&self.plan.journal_dir()) {
            return Err((format!("can't open the takeover socket: {e}"), data(false, false)));
        }
        let result = (|| -> StepResult {
            // Only the daemon: the menu-bar helper, heartbeat and the rest
            // are installed by their owners once it runs.
            if let Some(bytes) = &self.plan.new_daemon_file {
                if let Some(dir) = daemon.file.parent() {
                    if let Err(e) = self.os.create_dir_all(dir) {
                        return Err((format!("can't make {}: {e}", dir.display()), data(wrote, false)));
                    }
                }
                if let Err(e) = self.os.write_atomic(&daemon.file, bytes, 0o644) {
                    return Err((format!("can't write {}: {e}", daemon.file.display()), data(wrote, false)));
                }
                wrote = true;
            }
            // The logs' folder, outside both homes, 0700: made here, never
            // by launchd (it made ~/.k5 on 12-09).
            if let Some(dir) = &self.plan.new_log_dir {
                if let Err(e) = self.os.ensure_private_dir(dir) {
                    return Err((format!("can't make {}: {e}", dir.display()), data(wrote, false)));
                }
            }
            if let Err(e) = self.os.job_start(daemon) {
                return Err((format!("can't start {}: {e}", daemon.label), data(wrote, false)));
            }
            let refused = match self.os.gate_await(&self.plan.owner_binary, self.plan.ready_secs) {
                Ok(r) => r,
                Err(e) => return Err((format!("peer-check: {e}"), data(wrote, true))),
            };
            let home = &self.plan.new_home;
            if !wait_until(self.os, self.plan.ready_secs, 250, || self.os.daemon_ready(home)) {
                return Err((
                    format!(
                        "K5's daemon did not answer ready on {} within {} s (a K2 daemon that slipped in makes its move refuse; it then runs on {} as it is)",
                        home.display(),
                        self.plan.ready_secs,
                        self.plan.old_home.display()
                    ),
                    data(wrote, true),
                ));
            }
            let mut d = data(wrote, true);
            if !refused.is_empty() {
                d["refused_peers"] = json!(refused);
            }
            Ok((format!("{} answers ready", daemon.label), d))
        })();
        self.os.gate_close();
        result
    }

    fn undo_start_new(&self, data: &Value) -> Result<(), String> {
        // The new job may have half-run: stop it whatever the record says.
        let daemon = &self.plan.new_jobs[0];
        let mut errors = Vec::new();
        if self.os.job_loaded(&daemon.label) {
            if let Err(e) = self.os.job_stop(daemon) {
                errors.push(format!("stop {}: {e}", daemon.label));
            }
        }
        let (old, new) = (&self.plan.old_home, &self.plan.new_home);
        // K5's daemon is gone when its job is and nothing holds the new
        // home's lock. (A daemon on the old home is checked by the home
        // move's undo itself: L4 refuses while one holds it.)
        if !wait_until(self.os, self.plan.stop_secs, 250, || {
            !self.os.job_loaded(&daemon.label) && !self.os.daemon_ready(new) && !self.os.lock_held(new)
        }) {
            errors.push(format!("K5's daemon still runs on {}", new.display()));
        }
        // M1: K5's daemon is gone; did it commit before it went? Then
        // nothing is undone: its job file is still there and
        // finish_after_commit starts it again.
        if self.committed() {
            return Err(COMMITTED_DURING_UNDO.into());
        }
        // The file this step wrote. No record means a crash while writing
        // it, so it is ours whenever this plan writes one.
        let wrote = data.get("wrote_file").and_then(Value::as_bool).unwrap_or(self.plan.new_daemon_file.is_some());
        if wrote && self.os.kind(&daemon.file) == Kind::File {
            if let Err(e) = self.os.remove_file(&daemon.file) {
                errors.push(format!("remove {}: {e}", daemon.file.display()));
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        // L4's rollback in K5's daemon binary (its stores' undo is there):
        // the marker, the stored paths, the folder; and a `planned` journal
        // a stopped move left in ~/.k2 (D4). Nothing to undo answers 0.
        self.os.run(&self.plan.owner_binary, &[UNDO_HOME_ARG]).map_err(|e| format!("undo the home move: {e}"))?;
        if self.os.kind(old) != Kind::Dir {
            return Err(format!("{} is not a real folder after the home move's undo", old.display()));
        }
        Ok(())
    }

    /// Does a link's target run K2's CLI (inside the old app, or a K2 CLI
    /// by its place, never this app's)?
    fn is_old_cli_target(&self, link: &Path, target: &Path) -> bool {
        let abs: PathBuf = if target.is_absolute() {
            target.to_path_buf()
        } else {
            link.parent().map(|p| p.join(target)).unwrap_or_else(|| target.to_path_buf())
        };
        if self.plan.old_app.as_ref().is_some_and(|app| abs.starts_with(app)) {
            return true;
        }
        !abs.starts_with(&self.plan.new_app) && crate::cli_install::is_k2_cli_target(&abs)
    }

    fn relink_cli(&self, j: &Journal) -> StepResult {
        let mut changed: Vec<Value> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for l in &self.plan.cli_links {
            if l.shared && !j.guard.is_empty() {
                // PRD 14: another account still uses K2 through it.
                if matches!(self.os.kind(&l.link), Kind::Link(_)) {
                    skipped.push(format!("{} stays (another account uses K2)", l.link.display()));
                }
                continue;
            }
            let parent = l.link.parent().unwrap_or(Path::new("/"));
            let old = match self.os.kind(&l.link) {
                Kind::Link(t) if t == l.target => continue,
                Kind::Link(t) if self.is_old_cli_target(&l.link, &t) => Some(t),
                Kind::Link(_) | Kind::File | Kind::Dir => {
                    skipped.push(format!("{} is not the old app's", l.link.display()));
                    continue;
                }
                Kind::Missing if l.create => None,
                Kind::Missing => continue,
            };
            if !self.os.dir_writable(parent) {
                skipped.push(format!("{} needs an admin to change", l.link.display()));
                continue;
            }
            if old.is_some() {
                if let Err(e) = self.os.remove_file(&l.link) {
                    return Err((format!("can't replace {}: {e}", l.link.display()), json!({"changed": changed})));
                }
            } else if let Err(e) = self.os.create_dir_all(parent) {
                return Err((format!("can't make {}: {e}", parent.display()), json!({"changed": changed})));
            }
            let entry = json!({"link": l.link, "old": old});
            if let Err(e) = self.os.symlink(&l.target, &l.link) {
                // The old link is gone: record it so the undo puts it back.
                changed.push(entry);
                return Err((format!("can't link {}: {e}", l.link.display()), json!({"changed": changed})));
            }
            changed.push(entry);
        }
        let detail = if skipped.is_empty() { String::new() } else { skipped.join("; ") };
        Ok((detail, json!({"changed": changed})))
    }

    fn undo_relink_cli(&self, data: &Value) -> Result<(), String> {
        let Some(changed) = data.get("changed").and_then(Value::as_array) else { return Ok(()) };
        let mut errors = Vec::new();
        for c in changed.iter().rev() {
            let Some(link) = c.get("link").and_then(Value::as_str).map(PathBuf::from) else { continue };
            // The Steward's SHOULD: only a link this plan names; a journal
            // naming any other path changes nothing there.
            if !self.plan.cli_links.iter().any(|l| l.link == link) {
                continue;
            }
            if matches!(self.os.kind(&link), Kind::Link(_)) {
                if let Err(e) = self.os.remove_file(&link) {
                    errors.push(format!("remove {}: {e}", link.display()));
                    continue;
                }
            }
            if let Some(old) = c.get("old").and_then(Value::as_str) {
                if let Err(e) = self.os.symlink(Path::new(old), &link) {
                    errors.push(format!("restore {}: {e}", link.display()));
                }
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    /// The commit is K5's daemon's (L4's `finish_after_ready` writes the
    /// marker, then clears the pending flag): the engine waits for the
    /// marker and L4's journal at `done`, never writes or removes the
    /// marker. Once the marker is there the switch is committed, so a
    /// lagging flag is removed here rather than undone, and the handoff
    /// file says `committed`.
    fn await_marker(&self) -> StepResult {
        let home = &self.plan.new_home;
        let done = || marker::present(self.os, home) && self.move_journal_done();
        if !wait_until(self.os, self.plan.ready_secs, 250, done) {
            return Err((
                format!(
                    "K5's daemon answered but did not commit (no marker, or the move journal is not done) within {} s",
                    self.plan.ready_secs
                ),
                Value::Null,
            ));
        }
        let mut notes = Vec::new();
        let flag = self.plan.pending_flag();
        if !wait_until(self.os, 10, 250, || self.os.kind(&flag) == Kind::Missing) {
            match self.os.remove_file(&flag) {
                Ok(()) => notes.push("the pending flag was still there after the commit: removed".to_string()),
                Err(e) => notes.push(format!("the pending flag is still there after the commit ({e})")),
            }
        }
        if let Err(e) = self.handoff(k5_state::COMMITTED, None) {
            notes.push(format!("the handoff file couldn't say committed ({e})"));
        }
        Ok((notes.join("; "), json!({"marker": marker::path_for(self.os, home)})))
    }

    /// L4's move journal in the real new home says `done`; a move that kept
    /// none (the old home linked elsewhere) has only the marker to show.
    fn move_journal_done(&self) -> bool {
        let real = marker::real_home(self.os, &self.plan.new_home);
        let path = crate::home_move::journal_path(&real);
        if self.os.kind(&path) == Kind::Missing {
            return true;
        }
        self.os
            .read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .is_some_and(|v| v.get("phase").and_then(Value::as_str) == Some("done"))
    }
}

/// The handoff file's words (`k5_bridge::handoff::State`).
pub mod k5_state {
    pub const SERVING: &str = "serving";
    pub const ABORTED: &str = "aborted";
    pub const COMMITTED: &str = "committed";
}

/// K5's import record's `result` in `home`'s `app-state`.
fn import_result(os: &dyn Os, home: &Path) -> Option<String> {
    let bytes = os.read(&home.join("app-state").join(crate::k5_bridge::IMPORT_RECORD)).ok()?;
    if bytes.len() > 1 << 20 {
        return None;
    }
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.get("result").and_then(Value::as_str).map(str::to_string)
}

/// K5's import record's `k2Copies` (the receiver lane's
/// `import_record::ImportRecord`; K5's daemon sets it after the commit,
/// the re-key, then K2's two retire modes): `removed` once both retire
/// modes said ok. Only then does K2.app go to the Trash: `pending` hasn't
/// run, `left` is retried while K2.app is there (its programs are what
/// the retry runs), `kept` means another account uses K2.
pub const K2_COPIES_KEY: &str = "k2Copies";

/// The record is read through K2's home name (`~/.k2`, a link into `~/.k5`
/// after the move), the one path that reaches it before and after the
/// home moves.
fn retires_recorded(os: &dyn Os, old_home: &Path) -> Result<(), String> {
    let path = old_home.join("app-state").join(crate::k5_bridge::IMPORT_RECORD);
    let v: Value = os
        .read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("K5's import record isn't there yet; K2.app stays until both retire modes ran")?;
    match v.get(K2_COPIES_KEY).and_then(Value::as_str) {
        Some("removed") => Ok(()),
        other => Err(format!("K2's copies are {other:?}, not removed; K2.app stays until both retire modes ran")),
    }
}

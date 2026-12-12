//! The takeover's progress record: which steps began, which finished, and
//! what each needs to be undone. Not the marker (M2: a different file
//! that no bridge build reads), and outside both homes.
//!
//! A step is written as `begun` BEFORE it acts and `done` after, so an
//! undo after a crash also reverses a step that was half-way: every
//! step's undo works from its begun state.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::os::{Kind, Os};

pub const JOURNAL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Begun,
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub step: String,
    pub state: State,
    pub at: u64,
    #[serde(default)]
    pub detail: String,
    /// What the step's undo needs (old link targets, was the app running).
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    pub v: u32,
    pub started_at: u64,
    pub entries: Vec<Entry>,
    /// Set once the marker is written: the takeover is done.
    #[serde(default)]
    pub finished: bool,
    /// The old app went to the Trash.
    #[serde(default)]
    pub trashed: bool,
    /// The multi-user guard at preflight: other accounts that may still
    /// use K2 (PRD 14). Not empty: K2.app and the shared links stay.
    #[serde(default)]
    pub guard: Vec<String>,
}

impl Journal {
    pub fn new(now: u64) -> Journal {
        Journal { v: JOURNAL_VERSION, started_at: now, entries: Vec::new(), finished: false, trashed: false, guard: Vec::new() }
    }

    /// `None` when there is no record. An unreadable record is an error:
    /// the takeover must not guess what an earlier run did.
    pub fn load(os: &dyn Os, path: &Path) -> Result<Option<Journal>, String> {
        match os.kind(path) {
            Kind::Missing => return Ok(None),
            Kind::File => {}
            other => return Err(format!("the progress record {} is not a file ({other:?})", path.display())),
        }
        let bytes = os.read(path)?;
        let j: Journal = serde_json::from_slice(&bytes)
            .map_err(|e| format!("the progress record {} can't be read: {e}", path.display()))?;
        if j.v > JOURNAL_VERSION {
            return Err(format!("the progress record {} is version {}, newer than this build's {JOURNAL_VERSION}", path.display(), j.v));
        }
        Ok(Some(j))
    }

    pub fn save(&self, os: &dyn Os, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            os.create_dir_all(dir)?;
        }
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        os.write_atomic(path, &text, 0o600)
    }

    /// The last entry for `step`, begun or done.
    pub fn entry(&self, step: &str) -> Option<&Entry> {
        self.entries.iter().rev().find(|e| e.step == step)
    }

    pub fn has_begun(&self, step: &str) -> bool {
        self.entry(step).is_some()
    }

    pub fn is_done(&self, step: &str) -> bool {
        self.entry(step).is_some_and(|e| e.state == State::Done)
    }

    pub fn begin(&mut self, step: &str, at: u64) {
        self.entries.push(Entry { step: step.to_string(), state: State::Begun, at, detail: String::new(), data: Value::Null });
    }

    /// Mark the step's last entry done, with what its undo needs.
    pub fn finish(&mut self, step: &str, at: u64, detail: String, data: Value) {
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.step == step) {
            e.state = State::Done;
            e.at = at;
            e.detail = detail;
            e.data = data;
        }
    }

    /// Keep what a half-done step had already changed (its undo data),
    /// without marking it done.
    pub fn note(&mut self, step: &str, data: Value) {
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.step == step) {
            e.data = data;
        }
    }

    /// The steps that began, in the order they began (each once).
    pub fn begun_steps(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in &self.entries {
            if !out.contains(&e.step) {
                out.push(e.step.clone());
            }
        }
        out
    }
}

/// The switch `version` (this app's) finished on this computer: when it
/// began, unix seconds, which names that one switch. `None` without one.
/// `journal` is this module's record, set `finished` only once K5 committed
/// and the takeover's last step ran; a new install and "Start fresh" have
/// none. `marker_version` is the commit marker's `byVersion`, written once
/// by the version that switched, so an update later is no switch.
pub fn switched_by(journal: Option<&Journal>, marker_version: Option<&str>, version: &str) -> Option<u64> {
    journal.filter(|j| j.finished && marker_version == Some(version)).map(|j| j.started_at)
}

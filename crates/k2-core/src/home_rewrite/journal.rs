//! The rewrite's journal: `<home>/run/k5-move/rewrite-journal.jsonl`, one
//! JSON line per event, flushed to disk before the store it describes is
//! changed. Every change line holds the value before and after, so a
//! rollback can put each one back (only where the value is still the one
//! the rewrite wrote).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The journal's file.
pub fn path(home: &Path) -> PathBuf {
    crate::home_move::move_dir(home).join("rewrite-journal.jsonl")
}

/// One stored value the rewrite changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// The store's name under the home (`k2.db`, `usage/tokens.sqlite`,
    /// `k2-threads.redb`, `docs.redb`).
    pub store: String,
    /// The table (or the redb table or host namespace).
    pub table: String,
    pub column: String,
    /// Which row: its primary key's columns and values before the change.
    pub key: serde_json::Value,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Line {
    /// The changes of one store follow.
    Begin { store: String, run: String, at_ms: u64 },
    Change(Change),
    /// That store's transaction committed.
    Commit { store: String, run: String },
    /// Every store done for this run.
    Done { run: String },
}

/// The journal, open for appending.
pub struct Journal {
    file: fs::File,
    path: PathBuf,
    appended: usize,
}

impl Journal {
    pub fn open(home: &Path) -> io::Result<Journal> {
        let path = path(home);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = fs::OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Journal { file, path, appended: 0 })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append the lines and flush them to disk.
    pub fn append(&mut self, lines: &[Line]) -> io::Result<()> {
        let mut buf = Vec::new();
        for l in lines {
            serde_json::to_writer(&mut buf, l).map_err(io::Error::other)?;
            buf.push(b'\n');
        }
        self.file.write_all(&buf)?;
        self.appended += lines.len();
        self.file.sync_data()
    }

    /// Lines this handle appended.
    pub fn appended(&self) -> usize {
        self.appended
    }
}

/// Every line of the journal. A last line cut short by a crash is
/// dropped; a bad line anywhere else is an error (the journal is what a
/// rollback trusts).
pub fn read_all(home: &Path) -> io::Result<Vec<Line>> {
    let p = path(home);
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let complete = text.ends_with('\n');
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        match serde_json::from_str::<Line>(l) {
            Ok(line) => out.push(line),
            Err(_) if i + 1 == lines.len() && !complete => {}
            Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} line {}: {e}", p.display(), i + 1))),
        }
    }
    Ok(out)
}

/// The changes, in the order they were written.
pub fn changes(lines: &[Line]) -> Vec<&Change> {
    lines
        .iter()
        .filter_map(|l| match l {
            Line::Change(c) => Some(c),
            _ => None,
        })
        .collect()
}

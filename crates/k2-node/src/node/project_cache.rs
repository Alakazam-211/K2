//! Project caches: `cache/<folder key>/{sccache, cargo-home, bun-cache}`,
//! the warm caches every job of one project (one workspace of one server)
//! shares on a node ([`crate::runner::cache_paths`]).
//!
//! They count against a server's disk share like its warm slots do, so
//! they are evicted like them (0.47.6). Before, a server whose caches alone
//! filled its share had nothing the share pass could take, and a node under
//! its disk floor never got them back.
//!
//! - **Idle**: no running job of that server's slot builds the project
//!   (its plan's folder key) and none holds one of its warm slots. A slot
//!   with a running job whose row can't be read counts every project of
//!   its own as busy.
//! - **Last use**: [`mark_used`] stamps the project folder when a job
//!   takes its caches; the least recently used go first.
//! - **Eviction** renames each cache folder aside (`.evicted-<name>-<id>`,
//!   which the disk guard's sweep also finds) and deletes it, root first
//!   giving a job-written tree back to the node (never through a link).
//!   It holds the users lock from its busy check to its last delete, and a
//!   job takes its project's caches under that lock
//!   ([`Node::project_cache_take`]), so a job either finds them whole or
//!   waits for the eviction and makes them again, empty; never a half-gone
//!   cache under a running job.
//! - **Where**: the share pass (`Victim::Project`), the disk guard (after
//!   warm slots and job caches) and `gc` (idle and unused since the
//!   cutoff).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use k2_node_proto::share::Slot;

use super::Node;
use crate::runner::CACHE_DIR_NAMES;

/// The stamp a job leaves in a project folder as it takes its caches.
pub const USED_STAMP: &str = ".k2-caches-used";
const EVICTED_PREFIX: &str = ".evicted-";

/// A job takes this project's caches now (best effort: without the stamp
/// the folders' own times stand in).
pub fn mark_used(project: &Path) {
    let _ = std::fs::write(project.join(USED_STAMP), b"");
}

/// One project's caches, idle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleProject {
    pub slot: Slot,
    /// `cache/<key>`.
    pub dir: PathBuf,
    pub key: String,
    /// Its caches' size (0 when not measured).
    pub bytes: u64,
    /// Unix seconds.
    pub used_at: i64,
}

/// Project caches jobs have taken: (slot, job, generation) → the
/// project's cache folder.
pub type Users = std::collections::HashMap<(Slot, String, u32), PathBuf>;

/// Per slot, the folder keys its running jobs build; `None`: all of that
/// slot's (a running job's row couldn't be read).
pub type Busy = BTreeMap<Slot, Option<BTreeSet<String>>>;

/// What one running job says about its project: `None` (its row couldn't
/// be read), `Some(None)` (no code: no project), `Some(Some(key))`.
pub type RunningProject = (Slot, Option<Option<String>>);

/// [`Busy`] from the running jobs.
pub fn busy_of(running: &[RunningProject]) -> Busy {
    let mut busy = Busy::new();
    for (slot, p) in running {
        let e = busy.entry(*slot).or_insert_with(|| Some(BTreeSet::new()));
        match p {
            None => *e = None,
            Some(Some(k)) => {
                if let Some(keys) = e.as_mut() {
                    keys.insert(k.clone());
                }
            }
            Some(None) => {}
        }
    }
    busy
}

pub fn is_busy(busy: &Busy, slot: Slot, key: &str) -> bool {
    match busy.get(&slot) {
        None => false,
        Some(None) => true,
        Some(Some(keys)) => keys.contains(key),
    }
}

/// The project folders under a slot's `cache/` that hold any of the
/// caches: real folders (never a link), not `job-caches/`, not a leftover.
pub fn scan(cache_root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(cache_root) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|f| f.is_dir()))
        .filter_map(|e| {
            let key = e.file_name().to_str()?.to_string();
            let ok = key != crate::paths::JOB_CACHES_DIR && !key.starts_with('.') && k2_node_proto::frames::valid_project_key(&key);
            let dir = e.path();
            (ok && CACHE_DIR_NAMES.iter().any(|n| real_dir(&dir.join(n)))).then_some((key, dir))
        })
        .collect();
    out.sort();
    out
}

fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn mtime_secs(p: &Path) -> Option<i64> {
    let t = std::fs::symlink_metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// When a job last took the project's caches: the stamp, else the newest
/// of the cache folders' own times.
pub fn used_at(dir: &Path) -> i64 {
    mtime_secs(&dir.join(USED_STAMP)).or_else(|| CACHE_DIR_NAMES.iter().filter_map(|n| mtime_secs(&dir.join(n))).max()).unwrap_or(0)
}

/// The caches' size (each walk bounded like a warm slot's).
pub fn cache_bytes(dir: &Path) -> u64 {
    CACHE_DIR_NAMES.iter().map(|n| dir.join(n)).filter(|p| real_dir(p)).map(|p| super::run::disk_usage(&p)).sum()
}

impl Node {
    /// [`Busy`] now: the running jobs' rows (projects they build) and the
    /// projects whose warm slot a job holds.
    pub(crate) fn busy_projects(&self) -> Busy {
        let running: Vec<(Slot, String, u32)> = self.jobs.lock().unwrap().iter().map(|((s, id), j)| (*s, id.clone(), j.generation)).collect();
        let tenants = self.tenants();
        let rows: Vec<RunningProject> = running
            .into_iter()
            .map(|(slot, id, gen)| {
                let p = tenants.iter().find(|t| t.slot == slot).and_then(|t| {
                    let row = t.ledger.lock().unwrap().get(&id, gen).ok().flatten()?;
                    Some(row.plan.src.as_ref().map(|s| t.folder_key(&row.plan.workspace_id, &s.project_key)))
                });
                (slot, p)
            })
            .collect();
        busy_of(&rows)
    }

    fn project_busy(&self, busy: &Busy, slot: Slot, key: &str) -> bool {
        is_busy(busy, slot, key) || self.slots.lock().unwrap().project_busy(key)
    }

    /// Idle project caches (`only`: one slot's). `measure`: walk each for
    /// its size (the share pass needs it; the disk guard doesn't).
    /// Blocking.
    pub(crate) fn idle_project_caches(&self, only: Option<Slot>, measure: bool) -> Vec<IdleProject> {
        let busy = self.busy_projects();
        let taken: Vec<PathBuf> = self.project_cache_users.lock().unwrap().values().cloned().collect();
        let mut out = Vec::new();
        for t in self.tenants() {
            if only.is_some_and(|s| s != t.slot) {
                continue;
            }
            for (key, dir) in scan(&t.paths.cache()) {
                if self.project_busy(&busy, t.slot, &key) || taken.contains(&dir) {
                    continue;
                }
                let bytes = if measure { cache_bytes(&dir) } else { 0 };
                if measure && bytes == 0 {
                    continue;
                }
                out.push(IdleProject { slot: t.slot, used_at: used_at(&dir), dir, key, bytes });
            }
        }
        out
    }

    /// A job takes its project's caches (makes them, stamps the use):
    /// under the users lock, so it never meets an eviction half done.
    /// Blocking (it waits for an eviction in progress).
    pub(crate) fn project_cache_take(&self, slot: Slot, job: &str, generation: u32, project: &Path) {
        let mut users = self.project_cache_users.lock().unwrap();
        users.insert((slot, job.to_string(), generation), project.to_path_buf());
        for d in crate::runner::cache_paths(project).all() {
            let _ = std::fs::create_dir_all(d);
        }
        mark_used(project);
    }

    /// The job ended: its project's caches are no longer its.
    pub(crate) fn project_cache_give_back(&self, slot: Slot, job: &str, generation: u32) {
        self.project_cache_users.lock().unwrap().remove(&(slot, job.to_string(), generation));
    }

    /// Move an idle project's caches aside and delete them, holding the
    /// users lock from the check to the last delete. False when a job
    /// builds it now or nothing was there. Blocking.
    pub(crate) fn evict_project_cache(&self, p: &IdleProject) -> bool {
        let users = self.project_cache_users.lock().unwrap();
        if users.values().any(|d| *d == p.dir) || self.project_busy(&self.busy_projects(), p.slot, &p.key) {
            return false;
        }
        let mut moved = Vec::new();
        for name in CACHE_DIR_NAMES {
            let from = p.dir.join(name);
            if !real_dir(&from) {
                continue;
            }
            let id = k2_node_proto::crypto::random_id().unwrap_or_else(|_| self.now().to_string());
            let to = p.dir.join(format!("{EVICTED_PREFIX}{name}-{id}"));
            match std::fs::rename(&from, &to) {
                Ok(()) => moved.push(to),
                Err(e) => crate::nlog!("evict {}: {e}", from.display()),
            }
        }
        for m in &moved {
            self.reclaim_blocking(p.slot, m);
            if let Err(e) = std::fs::remove_dir_all(m) {
                crate::nlog!("remove {}: {e}", m.display());
            }
        }
        drop(users);
        !moved.is_empty()
    }

    /// The disk guard: idle project caches, least recently used first,
    /// until `enough()`. Returns how many went. Blocking.
    pub(crate) fn evict_project_caches_for_disk(&self, enough: impl Fn() -> bool) -> usize {
        let mut idle = self.idle_project_caches(None, false);
        idle.sort_by_key(|p| p.used_at);
        let mut n = 0;
        for p in &idle {
            if enough() {
                break;
            }
            if self.evict_project_cache(p) {
                crate::nlog!("disk low: evicted the caches of project {} (server slot {})", p.key, p.slot);
                n += 1;
            }
        }
        n
    }

    /// `gc`: idle project caches no job took since `cutoff`. (folder,
    /// bytes freed). Blocking.
    pub fn gc_project_caches(&self, cutoff: i64) -> Vec<(PathBuf, u64)> {
        let mut out = Vec::new();
        for p in self.idle_project_caches(None, true) {
            if p.used_at <= cutoff && self.evict_project_cache(&p) {
                out.push((p.dir.clone(), p.bytes));
            }
        }
        out
    }
}

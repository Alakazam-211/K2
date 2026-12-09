//! An in-memory machine for the takeover's tests: a file tree with links,
//! a launchd that loads jobs from their files, daemons that answer on the
//! home their job serves, K5's daemon that moves the home at boot the way
//! L4 does (refusing while anything holds `daemon.lock`), the takeover
//! socket, an app that quits on SIGTERM (or not), a Trash, and a clock that
//! moves when the engine sleeps.
//!
//! Failures are injected per operation and path (`fail("rename", "K2.app")`),
//! and the fake checks the takeover's main invariant on every start: never
//! two daemons loaded at once.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use super::os::{Job, Kind, Os, OtherUser};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dir,
    File(Vec<u8>),
    Link(PathBuf),
}

/// How K5's daemon behaves when its job starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct K5Daemon {
    /// The homes (`~/.k2`, `~/.k5`) it moves between.
    pub old: PathBuf,
    pub new: PathBuf,
    /// It checks in on the takeover socket and passes the engine's peer
    /// check (false: an impostor, or a check that fails).
    pub passes_peer_check: bool,
    /// It commits after the move (the marker, the journal `done`, the
    /// pending flag cleared).
    pub commits: bool,
    /// It commits but leaves the pending flag (a crash between the two).
    pub leaves_flag: bool,
}

#[derive(Default)]
pub struct FakeOs {
    pub tree: RefCell<BTreeMap<PathBuf, Node>>,
    /// Loaded launchd labels.
    pub loaded: RefCell<HashSet<String>>,
    /// Which home each daemon label serves (the label of a daemon job).
    pub daemon_homes: RefCell<HashMap<String, PathBuf>>,
    /// The version each home's daemon reports.
    pub daemon_versions: RefCell<HashMap<PathBuf, String>>,
    /// The version each app bundle carries.
    pub app_versions: RefCell<HashMap<PathBuf, String>>,
    /// Labels whose daemon starts but never answers ready.
    pub never_ready: RefCell<HashSet<String>>,
    /// Labels a bootout doesn't stop (a daemon that hangs).
    pub wont_stop: RefCell<HashSet<String>>,
    /// K5's daemon labels and how each behaves.
    pub k5_daemons: RefCell<HashMap<String, K5Daemon>>,
    /// The old app's processes: (bundle, pid, alive).
    pub apps: RefCell<Vec<(PathBuf, i32, bool)>>,
    pub app_ignores_term: RefCell<bool>,
    /// (operation, path substring) pairs that fail.
    pub fails: RefCell<Vec<(String, String)>>,
    /// Folders this process may not change (`/usr/local/bin` without admin).
    pub read_only: RefCell<HashSet<PathBuf>>,
    /// The engine's own `daemon.lock` (resolved path) while it holds one.
    pub engine_lock: RefCell<Option<PathBuf>>,
    /// Other files the engine's process keeps open (D3's bite).
    pub leaked_handles: RefCell<Vec<PathBuf>>,
    /// K2's Restore runs while the engine waits for `daemon.lock`: it
    /// removes the pending flag before the engine gets the lock.
    pub k2_restores_meanwhile: RefCell<bool>,
    /// The takeover socket's folder while it is open.
    pub gate: RefCell<Option<PathBuf>>,
    /// A K5 daemon checked in and was told "go" (label).
    pub gate_go: RefCell<Option<String>>,
    /// The multi-user guard's answer.
    pub others: RefCell<Option<Result<Vec<OtherUser>, String>>>,
    pub now: RefCell<u64>,
    pub log: RefCell<Vec<String>>,
    /// Set when two daemon labels were loaded at the same moment.
    pub two_daemons: RefCell<Vec<String>>,
    /// Set when a daemon was started while the engine held a lock.
    pub started_under_engine_lock: RefCell<Vec<String>>,
    /// K5's daemon's commit comes late, not at its boot (M1's cases).
    pub late_commit: RefCell<Option<LateCommit>>,
    /// The engine's undo veto (`commit_gate`): K5's daemon commits no more.
    pub vetoed: RefCell<bool>,
    /// The engine's run lock is held (dropped with the run's guard).
    pub run_locked: std::rc::Rc<std::cell::Cell<bool>>,
}

/// When a late commit lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateCommit {
    /// In flight when the engine's undo asks for its veto: it holds
    /// `commit.lock`, so it lands before the veto returns.
    AtVeto,
    /// As the undo stops K5's daemon (a commit past its check: the
    /// engine's re-check after the stop is what sees it).
    AtStop,
}

/// The run lock while a run holds it.
struct RunGuard(std::rc::Rc<std::cell::Cell<bool>>);

impl Drop for RunGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// The `<string>` after `<key>{key}</key>` in a plist's text.
pub fn plist_string(text: &str, key: &str) -> Option<String> {
    let after = &text[text.find(&format!("<key>{key}</key>"))?..];
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")? + start;
    Some(after[start..end].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
}

fn norm(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl FakeOs {
    pub fn new() -> FakeOs {
        let f = FakeOs { now: RefCell::new(1_800_000_000), ..Default::default() };
        f.mkdir("/");
        f
    }

    pub fn fail(&self, op: &str, path_part: &str) {
        self.fails.borrow_mut().push((op.to_string(), path_part.to_string()));
    }

    pub fn clear_fails(&self) {
        self.fails.borrow_mut().clear();
    }

    fn check(&self, op: &str, path: &Path) -> Result<(), String> {
        let s = path.to_string_lossy();
        if self.fails.borrow().iter().any(|(o, part)| o == op && s.contains(part.as_str())) {
            return Err(format!("injected {op} failure on {s}"));
        }
        Ok(())
    }

    fn note(&self, line: String) {
        self.log.borrow_mut().push(line);
    }

    pub fn logged(&self, line: &str) -> Option<usize> {
        self.log.borrow().iter().position(|l| l == line)
    }

    // ── tree helpers for tests ───────────────────────────────────────

    pub fn mkdir(&self, p: &str) {
        let mut t = self.tree.borrow_mut();
        let mut cur = PathBuf::new();
        for c in Path::new(p).components() {
            cur.push(c.as_os_str());
            t.entry(cur.clone()).or_insert(Node::Dir);
        }
    }

    pub fn put(&self, p: &str, body: &str) {
        if let Some(parent) = Path::new(p).parent() {
            self.mkdir(&parent.to_string_lossy());
        }
        self.tree.borrow_mut().insert(PathBuf::from(p), Node::File(body.as_bytes().to_vec()));
    }

    pub fn link(&self, p: &str, target: &str) {
        if let Some(parent) = Path::new(p).parent() {
            self.mkdir(&parent.to_string_lossy());
        }
        self.tree.borrow_mut().insert(PathBuf::from(p), Node::Link(PathBuf::from(target)));
    }

    pub fn node(&self, p: &str) -> Option<Node> {
        self.tree.borrow().get(Path::new(p)).cloned()
    }

    pub fn text(&self, p: &str) -> Option<String> {
        match self.node(p) {
            Some(Node::File(b)) => Some(String::from_utf8_lossy(&b).into_owned()),
            _ => None,
        }
    }

    /// Follow links in every component (as the kernel does).
    pub fn resolve(&self, p: &Path) -> PathBuf {
        let t = self.tree.borrow();
        let mut cur = PathBuf::new();
        let mut hops = 0;
        let mut rest: Vec<std::ffi::OsString> = norm(p).components().map(|c| c.as_os_str().to_owned()).collect();
        rest.reverse();
        while let Some(c) = rest.pop() {
            cur.push(&c);
            if let Some(Node::Link(target)) = t.get(&cur) {
                hops += 1;
                if hops > 16 {
                    break;
                }
                let abs = if target.is_absolute() { target.clone() } else { cur.parent().unwrap_or(Path::new("/")).join(target) };
                let mut more: Vec<std::ffi::OsString> = norm(&abs).components().map(|c| c.as_os_str().to_owned()).collect();
                more.reverse();
                cur = PathBuf::new();
                rest.extend(more);
            }
        }
        cur
    }

    fn parent_is_dir(&self, p: &Path) -> bool {
        let Some(parent) = p.parent() else { return true };
        let parent = self.resolve(parent);
        matches!(self.tree.borrow().get(&parent), Some(Node::Dir))
    }

    /// Daemon labels loaded that serve `home` (by its real path).
    fn serving(&self, home: &Path) -> Vec<String> {
        let want = self.resolve(home);
        let homes = self.daemon_homes.borrow();
        self.loaded
            .borrow()
            .iter()
            .filter(|l| homes.get(*l).is_some_and(|h| self.resolve(h) == want))
            .cloned()
            .collect()
    }

    fn remove_key(&self, p: &Path) {
        let key = self.resolve(p);
        self.tree.borrow_mut().remove(&key);
    }

    /// K5's daemon's boot, as L4's `at_boot` and `finish_after_ready` do
    /// it: the move under the move lock, refused while anything holds
    /// `daemon.lock` (then it runs on the old home as it is); after ready,
    /// the marker (the commit), the journal `done`, the pending flag gone.
    fn k5_boot(&self, label: &str, d: &K5Daemon) {
        if d.passes_peer_check && self.gate.borrow().is_some() {
            *self.gate_go.borrow_mut() = Some(label.to_string());
        }
        let k2_holds = self.loaded.borrow().iter().any(|l| l != label && self.daemon_homes.borrow().get(l).is_some_and(|h| self.resolve(h) == self.resolve(&d.old)));
        let engine_holds = self.engine_lock.borrow().is_some();
        if engine_holds {
            self.started_under_engine_lock.borrow_mut().push(label.to_string());
        }
        let may_move = self.gate_go.borrow().as_deref() == Some(label) || self.gate.borrow().is_none();
        // L4 sets an unused leftover ~/.k5 aside (D4).
        if may_move && self.is_unused_leftover(&d.new) {
            let aside = PathBuf::from(format!("{}.unused-1", d.new.display()));
            let _ = self.rename(&d.new, &aside);
        }
        let old_real = matches!(self.tree.borrow().get(&d.old), Some(Node::Dir));
        let new_missing = !self.tree.borrow().contains_key(&d.new);
        if may_move && old_real && new_missing && !k2_holds && !engine_holds {
            let (old, new) = (d.old.clone(), d.new.clone());
            let mut t = self.tree.borrow_mut();
            let moving: Vec<(PathBuf, Node)> = t.iter().filter(|(k, _)| k.starts_with(&old)).map(|(k, v)| (k.clone(), v.clone())).collect();
            for (k, v) in moving {
                t.remove(&k);
                let rel = k.strip_prefix(&old).expect("prefix");
                t.insert(if rel.as_os_str().is_empty() { new.clone() } else { new.join(rel) }, v);
            }
            t.insert(old.clone(), Node::Link(new.clone()));
            t.insert(new.join("run"), Node::Dir);
            t.insert(new.join("run/k5-move"), Node::Dir);
            t.insert(new.join("run/k5-move/move.json"), Node::File(br#"{"phase":"rewritten"}"#.to_vec()));
            drop(t);
            self.daemon_homes.borrow_mut().insert(label.to_string(), new.clone());
            if d.commits && !self.never_ready.borrow().contains(label) && self.late_commit.borrow().is_none() && !*self.vetoed.borrow() {
                self.commit_now(&new, d.leaves_flag);
            }
        } else {
            // The move refused: K5's daemon runs on the old home as it is.
            self.daemon_homes.borrow_mut().insert(label.to_string(), d.old.clone());
        }
    }

    /// launchd at a job's spawn, before its program runs: it opens the
    /// plist's `StandardErrorPath` and `StandardOutPath`, making every
    /// missing folder, and the program's first line lands there (0.47.2:
    /// that made `~/.k5` before K5's daemon moved the home, 12-09).
    fn launchd_opens_logs(&self, job: &Job) {
        let Some(Node::File(bytes)) = self.tree.borrow().get(&self.resolve(&job.file)).cloned() else { return };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for key in ["StandardErrorPath", "StandardOutPath"] {
            let Some(path) = plist_string(&text, key) else { continue };
            let path = self.resolve(Path::new(&path));
            if let Some(parent) = path.parent() {
                self.mkdir(&parent.to_string_lossy());
            }
            self.tree.borrow_mut().entry(path).or_insert_with(|| Node::File(b"[daemon/boot] first line\n".to_vec()));
        }
    }

    /// K5's daemon's commit (L4's finish): the marker, the move journal
    /// `done`, the pending flag gone (unless it leaves it).
    fn commit_now(&self, new: &Path, leaves_flag: bool) {
        let mut t = self.tree.borrow_mut();
        t.insert(
            new.join("takeover.json"),
            Node::File(br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/x","kind":"macos-app","id":"dev.k5.app"}}"#.to_vec()),
        );
        t.insert(new.join("run/k5-move/move.json"), Node::File(br#"{"phase":"done"}"#.to_vec()));
        if !leaves_flag {
            t.remove(&new.join(crate::k5_bridge::pending::PENDING_FILE));
        }
        drop(t);
        self.note("k5-commit".into());
    }

    /// A late commit, if K5's daemon moved the home and runs on it now.
    fn late_commit_if(&self, when: LateCommit) {
        if *self.late_commit.borrow() != Some(when) {
            return;
        }
        let Some((label, d)) = self.k5_daemons.borrow().iter().next().map(|(l, d)| (l.clone(), d.clone())) else { return };
        let moved = matches!(self.tree.borrow().get(&d.new), Some(Node::Dir));
        if moved && self.loaded.borrow().contains(&label) && !self.tree.borrow().contains_key(&d.new.join("takeover.json")) {
            *self.late_commit.borrow_mut() = None;
            self.commit_now(&d.new, false);
        }
    }

    /// `<K5 daemon> --k5-home-undo` (L4's rollback): marker first, the
    /// link, the folder back; a `planned` journal a stopped move left in
    /// the old home goes too (kept as rolled-back).
    fn k5_home_undo(&self) -> Result<(), String> {
        let Some(d) = self.k5_daemons.borrow().values().next().cloned() else { return Ok(()) };
        let planned = d.old.join("run/k5-move/move.json");
        if matches!(self.tree.borrow().get(&d.old), Some(Node::Dir)) {
            if self.tree.borrow().contains_key(&planned) {
                let body = self.tree.borrow_mut().remove(&planned).expect("journal");
                self.tree.borrow_mut().insert(d.old.join("run/k5-move/rolled-back-1.json"), body);
            }
            return Ok(());
        }
        if !matches!(self.tree.borrow().get(&d.new), Some(Node::Dir)) {
            return Ok(());
        }
        if self.lock_held(&d.new) {
            return Err("a daemon is running on the home".into());
        }
        // As k5-daemon's undo_refusal: never after the commit.
        let done = matches!(self.tree.borrow().get(&d.new.join("run/k5-move/move.json")), Some(Node::File(b)) if b.windows(6).any(|w| w == b"\"done\""));
        if self.tree.borrow().contains_key(&d.new.join("takeover.json")) || done {
            return Err("K5 has committed (the marker, or the move journal at done): the home move is not undone".into());
        }
        self.remove_key(&d.new.join("takeover.json"));
        self.tree.borrow_mut().remove(&d.old);
        self.rename(&d.new, &d.old)?;
        self.remove_key(&d.old.join("run/k5-move/move.json"));
        Ok(())
    }
}

impl Os for FakeOs {
    /// `fail("stat", part)`: a stat error (EACCES, EIO, ELOOP) on any path
    /// holding `part`.
    fn kind_checked(&self, path: &Path) -> Result<Kind, String> {
        self.check("stat", path)?;
        Ok(self.kind(path))
    }

    fn kind(&self, path: &Path) -> Kind {
        let parent = path.parent().map(|p| self.resolve(p)).unwrap_or_default();
        let key = match path.file_name() {
            Some(n) => parent.join(n),
            None => self.resolve(path),
        };
        match self.tree.borrow().get(&key) {
            None => Kind::Missing,
            Some(Node::Dir) => Kind::Dir,
            Some(Node::File(_)) => Kind::File,
            Some(Node::Link(t)) => Kind::Link(t.clone()),
        }
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, String> {
        self.check("read", path)?;
        match self.tree.borrow().get(&self.resolve(path)) {
            Some(Node::File(b)) => Ok(b.clone()),
            _ => Err(format!("no file {}", path.display())),
        }
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8], _mode: u32) -> Result<(), String> {
        self.check("write", path)?;
        if !self.parent_is_dir(path) {
            return Err(format!("no folder for {}", path.display()));
        }
        let key = self.resolve(path.parent().unwrap_or(Path::new("/"))).join(path.file_name().unwrap_or_default());
        self.note(format!("write {}", key.display()));
        self.tree.borrow_mut().insert(key, Node::File(bytes.to_vec()));
        Ok(())
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), String> {
        self.check("mkdir", path)?;
        let real = self.resolve(path);
        if let Some(n) = self.tree.borrow().get(&real) {
            return if *n == Node::Dir { Ok(()) } else { Err(format!("{} is not a folder", path.display())) };
        }
        self.mkdir(&real.to_string_lossy());
        Ok(())
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), String> {
        self.check("private", dir)?;
        if let Some(Node::Link(_)) = self.tree.borrow().get(dir) {
            return Err(format!("{} is not a real folder", dir.display()));
        }
        self.create_dir_all(dir)
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), String> {
        self.check("rename", from)?;
        let from_key = self.resolve(from.parent().unwrap_or(Path::new("/"))).join(from.file_name().unwrap_or_default());
        let to_key = self.resolve(to.parent().unwrap_or(Path::new("/"))).join(to.file_name().unwrap_or_default());
        if !self.parent_is_dir(to) {
            return Err(format!("no folder for {}", to.display()));
        }
        let mut t = self.tree.borrow_mut();
        if !t.contains_key(&from_key) {
            return Err(format!("no {}", from.display()));
        }
        if t.contains_key(&to_key) {
            return Err(format!("{} exists", to.display()));
        }
        let moving: Vec<(PathBuf, Node)> =
            t.iter().filter(|(k, _)| k.starts_with(&from_key)).map(|(k, v)| (k.clone(), v.clone())).collect();
        for (k, v) in moving {
            t.remove(&k);
            let rel = k.strip_prefix(&from_key).expect("prefix");
            let nk = if rel.as_os_str().is_empty() { to_key.clone() } else { to_key.join(rel) };
            t.insert(nk, v);
        }
        drop(t);
        self.note(format!("rename {} -> {}", from_key.display(), to_key.display()));
        Ok(())
    }

    fn symlink(&self, target: &Path, link: &Path) -> Result<(), String> {
        self.check("symlink", link)?;
        if !self.parent_is_dir(link) {
            return Err(format!("no folder for {}", link.display()));
        }
        let key = self.resolve(link.parent().unwrap_or(Path::new("/"))).join(link.file_name().unwrap_or_default());
        let mut t = self.tree.borrow_mut();
        if t.contains_key(&key) {
            return Err(format!("{} exists", link.display()));
        }
        t.insert(key.clone(), Node::Link(target.to_path_buf()));
        drop(t);
        self.note(format!("symlink {} -> {}", key.display(), target.display()));
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> Result<(), String> {
        self.check("remove", path)?;
        let key = self.resolve(path.parent().unwrap_or(Path::new("/"))).join(path.file_name().unwrap_or_default());
        let mut t = self.tree.borrow_mut();
        match t.get(&key) {
            Some(Node::Dir) => Err(format!("{} is a folder", path.display())),
            None => Err(format!("no {}", path.display())),
            Some(_) => {
                t.remove(&key);
                drop(t);
                self.note(format!("remove {}", key.display()));
                Ok(())
            }
        }
    }

    fn is_unused_leftover(&self, dir: &Path) -> bool {
        let t = self.tree.borrow();
        matches!(t.get(dir), Some(Node::Dir)) && t.iter().filter(|(k, _)| k.starts_with(dir)).all(|(_, v)| matches!(v, Node::Dir) || *v == Node::File(Vec::new()))
    }

    fn dir_writable(&self, dir: &Path) -> bool {
        !self.read_only.borrow().contains(&self.resolve(dir))
    }

    fn job_loaded(&self, label: &str) -> bool {
        self.loaded.borrow().contains(label)
    }

    fn job_stop(&self, job: &Job) -> Result<(), String> {
        self.check("bootout", &job.file)?;
        self.late_commit_if(LateCommit::AtStop);
        self.note(format!("bootout {}", job.label));
        if !self.wont_stop.borrow().contains(&job.label) {
            self.loaded.borrow_mut().remove(&job.label);
        }
        Ok(())
    }

    fn job_start(&self, job: &Job) -> Result<(), String> {
        self.check("bootstrap", &job.file)?;
        if self.kind(&job.file) != Kind::File {
            return Err(format!("no plist {}", job.file.display()));
        }
        self.note(format!("bootstrap {}", job.label));
        self.loaded.borrow_mut().insert(job.label.clone());
        self.launchd_opens_logs(job);
        let k5 = self.k5_daemons.borrow().get(&job.label).cloned();
        if let Some(d) = k5 {
            self.k5_boot(&job.label, &d);
        }
        let homes = self.daemon_homes.borrow();
        let daemons: Vec<String> = self.loaded.borrow().iter().filter(|l| homes.contains_key(*l)).cloned().collect();
        if daemons.len() > 1 {
            self.two_daemons.borrow_mut().push(daemons.join(","));
        }
        Ok(())
    }

    fn daemon_ready(&self, home: &Path) -> bool {
        let never = self.never_ready.borrow();
        self.serving(home).iter().any(|l| !never.contains(l))
    }

    fn daemon_version(&self, home: &Path) -> Option<String> {
        if !self.daemon_ready(home) {
            return None;
        }
        self.daemon_versions.borrow().get(&self.resolve(home)).cloned()
    }

    fn app_version(&self, app: &Path) -> Option<String> {
        self.app_versions.borrow().get(app).cloned()
    }

    fn lock_held(&self, home: &Path) -> bool {
        !self.serving(home).is_empty() || self.engine_lock.borrow().as_deref() == Some(self.resolve(home).as_path())
    }

    fn take_lock(&self, home: &Path, secs: u64) -> Result<bool, String> {
        self.check("lock", home)?;
        if !self.serving(home).is_empty() {
            *self.now.borrow_mut() += secs;
            return Ok(false);
        }
        if *self.k2_restores_meanwhile.borrow() {
            // K2's Restore held the lock through removing the flag.
            self.remove_key(&home.join(crate::k5_bridge::pending::PENDING_FILE));
            self.note("k2 restore removed the flag".into());
        }
        *self.engine_lock.borrow_mut() = Some(self.resolve(home));
        self.note(format!("lock-take {}", home.display()));
        Ok(true)
    }

    fn release_lock(&self) {
        if self.engine_lock.borrow_mut().take().is_some() {
            self.note("lock-release".into());
        }
    }

    fn open_handles_under(&self, dirs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        let roots: Vec<PathBuf> = dirs.iter().flat_map(|d| [d.clone(), self.resolve(d)]).collect();
        let mut open: Vec<PathBuf> = self.engine_lock.borrow().iter().map(|p| p.join("daemon.lock")).collect();
        open.extend(self.leaked_handles.borrow().iter().cloned());
        Ok(open.into_iter().filter(|p| roots.iter().any(|r| p.starts_with(r))).collect())
    }

    fn app_pids(&self, app: &Path) -> Vec<i32> {
        self.apps.borrow().iter().filter(|(a, _, alive)| *alive && a == app).map(|(_, p, _)| *p).collect()
    }

    fn terminate(&self, pid: i32) -> Result<(), String> {
        self.note(format!("term {pid}"));
        if !*self.app_ignores_term.borrow() {
            for a in self.apps.borrow_mut().iter_mut().filter(|a| a.1 == pid) {
                a.2 = false;
            }
        }
        Ok(())
    }

    fn pid_alive(&self, pid: i32) -> bool {
        self.apps.borrow().iter().any(|(_, p, a)| *p == pid && *a)
    }

    fn open_app(&self, app: &Path) -> Result<(), String> {
        self.check("open", app)?;
        self.note(format!("open {}", app.display()));
        let pid = 9000 + self.apps.borrow().len() as i32;
        self.apps.borrow_mut().push((app.to_path_buf(), pid, true));
        Ok(())
    }

    fn trash(&self, path: &Path) -> Result<(), String> {
        self.check("trash", path)?;
        self.mkdir("/Trash");
        let name = path.file_name().ok_or("no name")?;
        self.rename(path, &Path::new("/Trash").join(name))
    }

    fn run(&self, program: &Path, args: &[&str]) -> Result<(), String> {
        self.check("run", program)?;
        self.note(format!("run {} {}", program.display(), args.join(" ")));
        if args == [super::UNDO_HOME_ARG] {
            return self.k5_home_undo();
        }
        Ok(())
    }

    fn gate_open(&self, dir: &Path) -> Result<(), String> {
        self.check("gate", dir)?;
        *self.gate.borrow_mut() = Some(dir.to_path_buf());
        *self.gate_go.borrow_mut() = None;
        self.note("gate-open".into());
        Ok(())
    }

    fn gate_await(&self, _daemon: &Path, secs: u64) -> Result<Vec<String>, String> {
        if self.gate.borrow().is_none() {
            return Err("the takeover socket isn't open".into());
        }
        match self.gate_go.borrow().clone() {
            Some(label) => {
                self.note(format!("gate-go {label}"));
                Ok(Vec::new())
            }
            None => {
                *self.now.borrow_mut() += secs;
                Err("K5's daemon didn't check in (refused: peer-check:identifier)".into())
            }
        }
    }

    fn gate_close(&self) {
        if self.gate.borrow_mut().take().is_some() {
            self.note("gate-close".into());
        }
    }

    fn veto_commit(&self, dir: &Path) -> Result<(), String> {
        self.check("veto", dir)?;
        // A commit in flight holds commit.lock: it lands first.
        self.late_commit_if(LateCommit::AtVeto);
        *self.vetoed.borrow_mut() = true;
        self.note("veto".into());
        Ok(())
    }

    fn clear_veto(&self, dir: &Path) -> Result<(), String> {
        self.check("veto", dir)?;
        *self.vetoed.borrow_mut() = false;
        Ok(())
    }

    fn run_lock(&self, _dir: &Path) -> Result<Box<dyn std::any::Any>, String> {
        if self.run_locked.get() {
            return Err("another takeover run is in progress (its lock is held); nothing was changed".into());
        }
        self.run_locked.set(true);
        Ok(Box::new(RunGuard(self.run_locked.clone())))
    }

    fn other_users_with_k2(&self) -> Result<Vec<OtherUser>, String> {
        self.others.borrow().clone().unwrap_or(Ok(Vec::new()))
    }

    fn now_secs(&self) -> u64 {
        *self.now.borrow()
    }

    fn sleep_ms(&self, ms: u64) {
        *self.now.borrow_mut() += ms.div_ceil(1000).max(1);
    }
}

//! Whose warm folders are whose (0.46.20).
//!
//! - **Folder keys.** A job's warm folders (its project cache with the
//!   warm target slots, its git mirror, its cache generations) are named
//!   by [`folder_key`]: a hash of the server this node authenticated for
//!   the job's session (the tenant's pinned controller fingerprint, never
//!   anything the plan says), the plan's workspace id and its project key.
//!   Two workspaces, or two servers, with the same project key never share
//!   a folder.
//! - **One workspace per project key, per server.** [`bind_project_key`]:
//!   a server's first job with a project key binds it to that job's
//!   workspace in the node's own state; a job of another workspace of the
//!   same server with that key is refused `project_key_bound` before any
//!   folder is touched. Another server's job with the same key is never
//!   refused (its folders are its own), so no server can keep another out.
//! - **Old folders go.** [`Node::drop_raw_key_folders`]: the folders a node
//!   before 0.46.20 named by the raw project key are removed once (not
//!   migrated: the next build there is cold), when none of that server's
//!   jobs runs.
//! - **A slot holds one server's files.** [`Node::claim_slot_root`]: before
//!   a tenant slot opens for a server, the node checks which server last
//!   owned its job-facing root (`state/slot-owners/<slot>`); another
//!   server's (or an unrecorded) root is emptied first. The same server
//!   keeps its warm folders. [`Node::clear_released_slot`]: a slot whose
//!   server was released (revoked, or past its end date) is emptied as soon
//!   as none of its jobs is open, not when the slot is next handed out.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use k2_node_proto::share::{Slot, OWNER_SLOT};
use serde::{Deserialize, Serialize};

use super::{Node, Tenant};
use crate::wall::Wall;

/// `failed/project_key_bound`: the project key belongs to another
/// workspace of the same server on this node. Nothing ran.
pub const PROJECT_KEY_BOUND: &str = "project_key_bound";

/// A warm folder's name: 32 hex of a hash of the authenticated server's
/// fingerprint, the workspace id and the project key. Never 16 hex, so it
/// is never a raw project key a K2 server mints.
pub fn folder_key(server_fp: &str, workspace_id: &str, project_key: &str) -> String {
    use k2_node_proto::crypto::{sha256_hex, signed_bytes};
    let h = sha256_hex(&signed_bytes("k2-node-warm-folder-v1", &[server_fp.as_bytes(), workspace_id.as_bytes(), project_key.as_bytes()]));
    h[..32].to_string()
}

/// A [`folder_key`]: exactly 32 lower-case hex digits.
pub fn is_folder_key(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl Tenant {
    /// The server this node authenticated for this slot's session: its
    /// pinned controller fingerprint (empty with no pin: such a slot has no
    /// session and takes no job).
    pub fn server_fp(&self) -> String {
        self.pin.lock().unwrap().as_ref().map(|p| p.controller_fp.clone()).unwrap_or_default()
    }

    /// The warm folder name for one of this server's jobs ([`folder_key`]).
    pub fn folder_key(&self, workspace_id: &str, project_key: &str) -> String {
        folder_key(&self.server_fp(), workspace_id, project_key)
    }
}

/// `state/warm-bindings.json`: (server, project key) → the workspace it
/// belongs to on this node.
pub const BINDINGS_FILE: &str = "warm-bindings.json";
const MAX_BINDINGS_BYTES: u64 = 8 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Bindings {
    #[serde(default)]
    keys: BTreeMap<String, Binding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Binding {
    server: String,
    workspace: String,
}

/// A binding's entry: the server and the project key (one server's keys
/// never meet another's).
fn binding_key(server_fp: &str, project_key: &str) -> String {
    format!("{server_fp}/{project_key}")
}

/// One read-modify-write of the bindings file at a time in this process.
static BINDINGS_LOCK: Mutex<()> = Mutex::new(());

/// Bind `project_key` to `workspace_id` for the server `server_fp` in
/// `state_dir`'s bindings file, or refuse when another workspace of that
/// same server holds it. Another server's job with the same key is never
/// refused: its folders are its own anyway ([`folder_key`]), so one server
/// can't keep another's jobs out by taking a key first. Bindings of servers
/// with no pin here any more (`live_servers`) go with the next write. An
/// unreadable file refuses (never fail open).
pub fn bind_project_key(state_dir: &Path, live_servers: &[String], server_fp: &str, workspace_id: &str, project_key: &str) -> Result<(), String> {
    let _g = BINDINGS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let path = state_dir.join(BINDINGS_FILE);
    let mut b: Bindings = match crate::util::read_regular_max(&path, MAX_BINDINGS_BYTES) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Bindings::default(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let want = Binding { server: server_fp.to_string(), workspace: workspace_id.to_string() };
    let key = binding_key(server_fp, project_key);
    match b.keys.get(&key) {
        Some(have) if *have == want => return Ok(()),
        Some(_) => return Err("this project key already belongs to another workspace of this server on this node; nothing ran".to_string()),
        None => {}
    }
    // Bindings of servers that left the node go with this write.
    b.keys.retain(|_, v| live_servers.contains(&v.server));
    b.keys.insert(key, want);
    let body = serde_json::to_vec(&b).map_err(|e| format!("encode {}: {e}", path.display()))?;
    crate::util::atomic_write(&path, &body, 0o600)
}

/// The stamp a tenant's state gets once its raw-key folders are gone.
pub const RAW_FOLDERS_GONE: &str = "warm-folders-v1";

/// `state/slot-owners/<slot>`: the controller fingerprint of the server
/// whose files the slot's job-facing root holds.
pub const SLOT_OWNERS_DIR: &str = "slot-owners";

/// A project key as K2 servers mint it: exactly 16 lower-case hex digits.
pub fn is_raw_key(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// The raw-key folders of one job-facing root ([`Node::drop_raw_key_folders`]):
/// project caches (`cache/<key>`), mirrors (`repos/<key>.git`) and
/// generation sets (`gens/<key>`) named by a minted project key (16 hex).
/// Never anything else there: the job caches, the forks, a dot-entry (an
/// eviction in flight), a [`folder_key`].
pub fn raw_key_folders(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let list = |dir: &Path, strip: &str, out: &mut Vec<PathBuf>| {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.strip_suffix(strip).is_some_and(is_raw_key) {
                out.push(e.path());
            }
        }
    };
    list(&root.join("cache"), "", &mut out);
    list(&root.join("repos"), ".git", &mut out);
    list(&crate::gens::gens_root(root), "", &mut out);
    out
}

impl Node {
    /// Bind the job's project key to its server and workspace
    /// ([`bind_project_key`]); the live servers are the open tenants' pins.
    pub(crate) fn bind_job_project_key(&self, t: &Tenant, workspace_id: &str, project_key: &str) -> Result<(), String> {
        let live: Vec<String> = self.tenants().iter().map(|x| x.server_fp()).filter(|f| !f.is_empty()).collect();
        bind_project_key(&self.layout().state(), &live, &t.server_fp(), workspace_id, project_key)
    }

    /// Remove `p` (a folder or a file, never through a link), giving the
    /// job user's trees back to the node first under the Linux wall.
    async fn remove_job_written(&self, slot: Slot, p: &Path) -> Result<(), String> {
        let m = match std::fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        if m.is_dir() && matches!(self.wall, Wall::JobUser { .. }) {
            let op = crate::admin::jobs::JobOp::Reclaim { path: p.to_path_buf(), slot };
            if let Err(e) = self.job_op(op, vec![], Duration::from_secs(600)).await {
                crate::nlog!("reclaim {}: {e}", p.display());
            }
        }
        let r = if m.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        r.map_err(|e| format!("remove {}: {e}", p.display()))
    }

    /// The folders a node before 0.46.20 named by the raw project key go,
    /// once per tenant, while none of its jobs runs (an adopted job may
    /// still use them: then the next janitor pass). True when done.
    pub(crate) async fn drop_raw_key_folders(&self, t: &Tenant) -> bool {
        let stamp = t.paths.state().join(RAW_FOLDERS_GONE);
        if stamp.exists() {
            return true;
        }
        if self.running_by_tenant().contains_key(&t.slot) {
            return false;
        }
        let mut ok = true;
        for p in raw_key_folders(&t.paths.root()) {
            match self.remove_job_written(t.slot, &p).await {
                Ok(()) => crate::nlog!("warm folders: removed {} (named by a raw project key before 0.46.20)", p.display()),
                Err(e) => {
                    crate::nlog!("warm folders: {e}");
                    ok = false;
                }
            }
        }
        if ok {
            if let Err(e) = std::fs::create_dir_all(t.paths.state()).and_then(|_| std::fs::write(&stamp, b"1\n")) {
                crate::nlog!("warm folders: stamp {}: {e}", stamp.display());
            }
        }
        ok
    }

    /// Empty tenant slot `slot`'s job-facing root: everything inside its
    /// top folders (jobs, caches, mirrors, generations, scratch), and any
    /// other entry. The top folders themselves stay (root prepared them
    /// with the slot's group and ACL). Never the owner's. Returns what was
    /// removed; `Err` when something couldn't be.
    pub(crate) async fn empty_slot_root(&self, slot: Slot) -> Result<usize, String> {
        if slot == OWNER_SLOT {
            return Err("never the owner's root".to_string());
        }
        let root = self.layout().tenant(slot).root();
        let Ok(rd) = std::fs::read_dir(&root) else { return Ok(0) };
        let mut doomed = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|f| f.is_dir()) {
                if let Ok(inner) = std::fs::read_dir(&p) {
                    doomed.extend(inner.flatten().map(|x| x.path()));
                }
            } else {
                doomed.push(p);
            }
        }
        let (mut n, mut errors) = (0usize, Vec::new());
        for p in doomed {
            match self.remove_job_written(slot, &p).await {
                Ok(()) => n += 1,
                Err(e) => errors.push(e),
            }
        }
        if errors.is_empty() {
            Ok(n)
        } else {
            Err(errors.join("; "))
        }
    }

    fn slot_owner_path(&self, slot: Slot) -> PathBuf {
        self.layout().state().join(SLOT_OWNERS_DIR).join(slot.to_string())
    }

    /// Before tenant slot `slot` opens for the server `server_fp`: a root
    /// another server filled is emptied first, then the slot is recorded as
    /// this server's. The same server keeps its warm folders. A root with
    /// no owner on record (a node before 0.46.20) is kept only when
    /// `same_line` (the slot's node state was opened for this very server's
    /// line: its jobs may still run there), else emptied too. `Err` (the
    /// slot stays closed) when the root couldn't be emptied or the record
    /// written.
    pub(crate) async fn claim_slot_root(&self, slot: Slot, server_fp: &str, same_line: bool) -> Result<(), String> {
        if slot == OWNER_SLOT || server_fp.is_empty() {
            return Ok(());
        }
        let rec = self.slot_owner_path(slot);
        let last = std::fs::read_to_string(&rec).ok().map(|s| s.trim().to_string());
        let ours = match last.as_deref() {
            Some(l) => l == server_fp,
            None => same_line,
        };
        if !ours {
            let n = self.empty_slot_root(slot).await?;
            if n > 0 {
                crate::nlog!("server slot {slot}: emptied {n} entr(ies) of its root, left by {}", if last.is_some() { "another server" } else { "a server not on record" });
            }
        }
        if let Some(d) = rec.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
        }
        crate::util::atomic_write(&rec, format!("{server_fp}\n").as_bytes(), 0o600)
    }

    /// A released slot (its server revoked, or past its end date) with no
    /// open job: its root is emptied now and its owner record goes, so no
    /// file of that server waits on the node for the slot's next server.
    /// True when the slot is empty.
    pub(crate) async fn clear_released_slot(&self, slot: Slot) -> bool {
        if slot == OWNER_SLOT || self.running_by_tenant().contains_key(&slot) {
            return false;
        }
        match self.empty_slot_root(slot).await {
            Ok(n) => {
                if n > 0 {
                    crate::nlog!("server slot {slot}: its server was released; emptied {n} entr(ies) of its root");
                }
                let _ = std::fs::remove_file(self.slot_owner_path(slot));
                true
            }
            Err(e) => {
                crate::nlog!("server slot {slot}: released, but its root isn't empty yet: {e}");
                false
            }
        }
    }
}

#[cfg(test)]
#[path = "warm_tests.rs"]
mod tests;

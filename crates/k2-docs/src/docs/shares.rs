//! Cross-workspace doc shares (MI25, PRD K-PERM-4, K-PERM-9).
//!
//! An agent may open a doc in **another** workspace only when both hold:
//! the two workspaces are connected (comms), **and** a person (owner token,
//! or an Admin/Owner login), or the owning workspace's own agent (0.47.6,
//! [`super::share_route`]), shared that file, or a folder above it, with
//! the agent's workspace. Shares are off by default, read-only by default;
//! `write`, `history` and `comment` (a read-only share may comment; `write`
//! implies it) are separate grants. Revoking deletes the row, and
//! open connections lose the right at the next upkeep pass (2 s). Every
//! share and unshare is an Access Audit line (metadata only).
//!
//! Stored in the kit's host table (`DocStore::host_*`, amendment 1), so a
//! share lives in `docs.redb` beside the docs it covers and moves with the
//! store across a hand-off. The kit never reads or erases these rows; K2
//! erases a workspace's shares (as owner or sharee) once the workspace is
//! gone ([`sweep_orphans`], from the upkeep).
//!
//! Key: `<owner project id>\0<sharee project id>\0<path>`; `path` is
//! workspace-relative and `""` is the whole workspace (folder shares only).

use serde::{Deserialize, Serialize};

use k2_mpc_base::store::{DocStore, HostOp, StoreError};

/// Host-table namespace.
pub const NS: &str = "k2.docs.shares";

/// One share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    /// The workspace whose file it is (project id).
    pub owner: String,
    /// The workspace it is shared with (project id).
    pub sharee: String,
    /// Workspace-relative; `""` = the whole workspace (a folder share).
    pub path: String,
    pub folder: bool,
    pub write: bool,
    pub history: bool,
    /// A read-only share may comment (edit implies it). Absent in rows
    /// written before comments: no.
    #[serde(default)]
    pub comment: bool,
    /// Who shared it: `person:<key>`, or `agent:<project id>` (an agent
    /// shares its own workspace's files, 0.47.6).
    pub by: String,
    pub at_ms: u64,
}

impl Share {
    /// Whether this share covers `rel` (a file share: exactly it; a folder
    /// share: anything under it), never a secret path ([`never_shared`]).
    pub fn covers(&self, rel: &str) -> bool {
        if never_shared(rel) {
            return false;
        }
        if self.folder {
            self.path.is_empty() || rel == self.path || rel.strip_prefix(self.path.as_str()).is_some_and(|r| r.starts_with('/'))
        } else {
            rel == self.path
        }
    }
}

/// Paths no share ever reaches, whoever made it and whatever folder it
/// names. The one rule, for the share route,
/// the kit's rights and the permission card alike:
/// - a workspace private folder's `secrets` and `vault` (any name of the
///   folder, at any depth: a nested workspace's too), and everything in them;
/// - every path the secret-path rules name, as a file or as the folder
///   (`.ssh`, `.ssh/**`, `.aws/**`, `.env`, keys ...: `k2_core::secret_paths`);
/// - the private folder's protected files (`target::k2_protected`) and git's
///   own folder (`target::is_git_internal`).
///
/// Through a share they read as no file at all, so a read-only share of the
/// private folder or of the whole workspace stays safe.
pub fn never_shared(rel: &str) -> bool {
    let segs: Vec<String> =
        rel.trim().split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".").map(|s| s.to_ascii_lowercase()).collect();
    if segs.is_empty() {
        return false;
    }
    if segs.windows(2).any(|w| k2_core::paths::is_workspace_dot_dir(&w[0]) && matches!(w[1].as_str(), "secrets" | "vault")) {
        return true;
    }
    let joined = segs.join("/");
    k2_core::secret_paths::is_secret_rel(&joined)
        || k2_core::secret_paths::is_secret_rel(&format!("{joined}/x"))
        || super::target::k2_protected(&joined).is_some()
        || super::target::k2_protected(&format!("{joined}/x")).is_some()
        || super::target::is_git_internal(&joined)
        || super::target::is_git_internal(&format!("{joined}/x"))
}

fn key(owner: &str, sharee: &str, path: &str) -> String {
    format!("{owner}\u{0}{sharee}\u{0}{path}")
}

fn decode(v: &[u8]) -> Option<Share> {
    serde_json::from_slice(v).ok()
}

/// What the shares covering one file grant (their union).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grant {
    pub write: bool,
    pub history: bool,
    pub comment: bool,
}

/// The union of every share from `owner` to `sharee` that covers `rel`:
/// `(write, history)`, or `None` when nothing covers it.
pub fn grant(store: &DocStore, owner: &str, sharee: &str, rel: &str) -> Result<Option<(bool, bool)>, StoreError> {
    Ok(grant_all(store, owner, sharee, rel)?.map(|g| (g.write, g.history)))
}

/// [`grant`] with the comment grant too.
pub fn grant_all(store: &DocStore, owner: &str, sharee: &str, rel: &str) -> Result<Option<Grant>, StoreError> {
    let rows = store.host_scan(NS, &format!("{owner}\u{0}{sharee}\u{0}"))?;
    let mut out: Option<Grant> = None;
    for (_, v) in rows {
        let Some(s) = decode(&v) else { continue };
        if s.owner == owner && s.sharee == sharee && s.covers(rel) {
            let g = out.unwrap_or_default();
            out = Some(Grant { write: g.write || s.write, history: g.history || s.history, comment: g.comment || s.comment });
        }
    }
    Ok(out)
}

/// Create or replace a share. Returns the previous one at the same key.
pub fn put(store: &DocStore, s: &Share) -> Result<Option<Share>, StoreError> {
    let k = key(&s.owner, &s.sharee, &s.path);
    let prev = store.host_get(NS, &k)?.and_then(|v| decode(&v));
    let v = serde_json::to_vec(s).expect("share serializes");
    store.host_put(NS, &k, &v)?;
    Ok(prev)
}

/// The share at one key, when there is one.
pub fn get(store: &DocStore, owner: &str, sharee: &str, path: &str) -> Result<Option<Share>, StoreError> {
    Ok(store.host_get(NS, &key(owner, sharee, path))?.and_then(|v| decode(&v)))
}

/// Remove one share; returns it when it existed.
pub fn remove(store: &DocStore, owner: &str, sharee: &str, path: &str) -> Result<Option<Share>, StoreError> {
    let k = key(owner, sharee, path);
    let prev = store.host_get(NS, &k)?.and_then(|v| decode(&v));
    if prev.is_some() {
        store.host_delete(NS, &k)?;
    }
    Ok(prev)
}

/// Every share, optionally only those of `owner` and/or with `sharee`.
pub fn list(store: &DocStore, owner: Option<&str>, sharee: Option<&str>) -> Result<Vec<Share>, StoreError> {
    let prefix = match (owner, sharee) {
        (Some(o), Some(s)) => format!("{o}\u{0}{s}\u{0}"),
        (Some(o), None) => format!("{o}\u{0}"),
        _ => String::new(),
    };
    Ok(store
        .host_scan(NS, &prefix)?
        .into_iter()
        .filter_map(|(_, v)| decode(&v))
        .filter(|s| sharee.is_none_or(|w| s.sharee == w))
        .collect())
}

/// The shares into and out of workspace `ws`: those it made (owner) and
/// those made with it (sharee); with `with`, only those between the two.
pub fn involving(store: &DocStore, ws: &str, with: Option<&str>) -> Result<Vec<Share>, StoreError> {
    Ok(store
        .host_scan(NS, "")?
        .into_iter()
        .filter_map(|(_, v)| decode(&v))
        .filter(|s| {
            (s.owner == ws && with.is_none_or(|w| s.sharee == w)) || (s.sharee == ws && with.is_none_or(|w| s.owner == w))
        })
        .collect())
}

/// Erase every share whose owner or sharee workspace `exists` says is gone
/// (a removed workspace's rows are K2's to erase, not the kit's). Returns
/// how many went. Rows that don't decode go too.
pub fn sweep_orphans(store: &DocStore, exists: impl Fn(&str) -> bool) -> Result<usize, StoreError> {
    let rows = store.host_scan(NS, "")?;
    let doomed: Vec<String> = rows
        .into_iter()
        .filter(|(_, v)| decode(v).is_none_or(|s| !exists(&s.owner) || !exists(&s.sharee)))
        .map(|(k, _)| k)
        .collect();
    if doomed.is_empty() {
        return Ok(0);
    }
    let ops: Vec<HostOp<'_>> = doomed.iter().map(|k| HostOp::Delete { ns: NS, key: k }).collect();
    store.host_batch(&ops)?;
    Ok(doomed.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (DocStore, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("k2-docs-shares-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        (DocStore::open(dir.join("docs.redb")).expect("open store"), dir)
    }

    fn share(owner: &str, sharee: &str, path: &str, folder: bool, write: bool, history: bool) -> Share {
        Share {
            owner: owner.into(),
            sharee: sharee.into(),
            path: path.into(),
            folder,
            write,
            history,
            comment: false,
            by: "person:owner".into(),
            at_ms: 1,
        }
    }

    /// A read-only share comments only when it grants it; the grant is a
    /// union like the others, and an old row (no `comment`) grants none.
    #[test]
    fn the_comment_grant_is_off_by_default_and_unioned() {
        let (st, dir) = store();
        put(&st, &share("a", "b", "art", true, false, false)).expect("put");
        assert_eq!(grant_all(&st, "a", "b", "art/p.psd").expect("scan"), Some(Grant::default()), "read only: no comment");
        put(&st, &Share { comment: true, ..share("a", "b", "art/p.psd", false, false, false) }).expect("put comment");
        assert_eq!(
            grant_all(&st, "a", "b", "art/p.psd").expect("scan"),
            Some(Grant { write: false, history: false, comment: true })
        );
        assert_eq!(grant_all(&st, "a", "b", "art/q.psd").expect("scan"), Some(Grant::default()), "only the file it names");
        let old: Share = serde_json::from_str(
            r#"{"owner":"a","sharee":"b","path":"x","folder":false,"write":false,"history":false,"by":"person:owner","atMs":1}"#,
        )
        .expect("a row written before comments");
        assert!(!old.comment, "an old row grants no comment");
        drop(st);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn a_file_share_covers_only_the_file_and_a_folder_share_its_tree() {
        let f = share("a", "b", "notes/x.md", false, false, false);
        assert!(f.covers("notes/x.md"));
        assert!(!f.covers("notes/x.md.bak"));
        assert!(!f.covers("notes/y.md"));
        let d = share("a", "b", "notes", true, false, false);
        assert!(d.covers("notes/x.md"));
        assert!(d.covers("notes/deep/y.md"));
        assert!(!d.covers("notesx/y.md"), "a sibling with the same prefix is not inside");
        assert!(!d.covers("other.md"));
        assert!(share("a", "b", "", true, false, false).covers("anything/at/all.md"));
    }

    #[test]
    fn grants_are_per_pair_read_only_by_default_and_unioned() {
        let (st, dir) = store();
        assert_eq!(grant(&st, "a", "b", "notes/x.md").expect("scan"), None, "off by default");
        put(&st, &share("a", "b", "notes", true, false, false)).expect("put");
        assert_eq!(grant(&st, "a", "b", "notes/x.md").expect("scan"), Some((false, false)), "read only");
        assert_eq!(grant(&st, "a", "c", "notes/x.md").expect("scan"), None, "another sharee gets nothing");
        assert_eq!(grant(&st, "b", "a", "notes/x.md").expect("scan"), None, "shares are one-way");
        put(&st, &share("a", "b", "notes/x.md", false, true, false)).expect("put write");
        put(&st, &share("a", "b", "", true, false, true)).expect("put history");
        assert_eq!(grant(&st, "a", "b", "notes/x.md").expect("scan"), Some((true, true)));
        assert_eq!(grant(&st, "a", "b", "notes/y.md").expect("scan"), Some((false, true)));
        assert!(remove(&st, "a", "b", "").expect("rm").is_some());
        assert!(remove(&st, "a", "b", "").expect("rm again").is_none());
        assert_eq!(grant(&st, "a", "b", "notes/y.md").expect("scan"), Some((false, false)));
        assert_eq!(list(&st, Some("a"), None).expect("list").len(), 2);
        assert_eq!(list(&st, None, Some("b")).expect("list").len(), 2);
        assert_eq!(list(&st, None, Some("z")).expect("list").len(), 0);
        drop(st);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// A workspace's list holds what it shared and what was shared with
    /// it; `with` keeps only the pair, both ways.
    #[test]
    fn involving_lists_into_and_out_of_a_workspace() {
        let (st, dir) = store();
        put(&st, &share("a", "b", "x.md", false, false, false)).expect("put");
        put(&st, &share("b", "a", "y.md", false, false, false)).expect("put");
        put(&st, &share("c", "a", "z.md", false, false, false)).expect("put");
        put(&st, &share("b", "c", "w.md", false, false, false)).expect("put");
        let paths = |v: Vec<Share>| {
            let mut p: Vec<String> = v.into_iter().map(|s| s.path).collect();
            p.sort();
            p
        };
        assert_eq!(paths(involving(&st, "a", None).expect("list")), ["x.md", "y.md", "z.md"]);
        assert_eq!(paths(involving(&st, "a", Some("b")).expect("list")), ["x.md", "y.md"]);
        assert_eq!(paths(involving(&st, "c", None).expect("list")), ["w.md", "z.md"]);
        assert_eq!(get(&st, "a", "b", "x.md").expect("get").map(|s| s.path).as_deref(), Some("x.md"));
        assert_eq!(get(&st, "b", "a", "x.md").expect("get"), None, "keys are one-way");
        drop(st);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    /// A share never reaches a secret path, whoever made it: a folder share
    /// of the whole workspace or of `.k2/` grants nothing under
    /// `.k2/secrets` or a secrets folder, and reaches the rest.
    #[test]
    fn a_share_never_reaches_a_secret_path() {
        let (st, dir) = store();
        put(&st, &share("a", "b", "", true, true, true)).expect("whole workspace");
        put(&st, &Share { by: "agent:a".into(), ..share("a", "c", ".k2", true, false, false) }).expect("an agent's .k2");
        for rel in [
            ".k2/secrets/token.txt",
            ".K5/Secrets/a/b.txt",
            ".k2so/secrets/x",
            ".ssh/config",
            "deep/.aws/credentials",
            ".env",
            "keys/id_ed25519",
            ".k2/vault/key.txt",
            "sub/ws_b/.k2/secrets/t.txt",
            "sub/ws_b/.k5/vault/k",
            ".git/config",
            ".k2/settings.json",
        ] {
            assert!(never_shared(rel), "{rel}");
            assert_eq!(grant_all(&st, "a", "b", rel).expect("scan"), None, "{rel}: the whole-workspace share");
            assert_eq!(grant_all(&st, "a", "c", rel).expect("scan"), None, "{rel}: the .k2 share");
        }
        // The folders themselves (a card or a covers() asks them whole).
        for folder in [".ssh", ".aws", ".gnupg", ".kube", ".auth", "sub/.ssh", ".k2/secrets", ".k5/vault", ".git", "sub\\.ssh"] {
            assert!(never_shared(folder), "{folder}");
        }
        for rel in ["notes/a.md", ".k2/agent/ROLE.md", ".k2/secretsx/a.md", "secrets/plan.md", "vault/notes.md", "git/a.md"] {
            assert!(!never_shared(rel), "{rel}");
            assert!(grant_all(&st, "a", "b", rel).expect("scan").is_some(), "{rel}");
        }
        assert!(grant_all(&st, "a", "c", ".k2/agent/ROLE.md").expect("scan").is_some());
        drop(st);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn a_gone_workspace_loses_its_shares_both_ways() {
        let (st, dir) = store();
        put(&st, &share("a", "b", "x.md", false, false, false)).expect("put");
        put(&st, &share("b", "c", "y.md", false, false, false)).expect("put");
        put(&st, &share("c", "a", "z.md", false, false, false)).expect("put");
        let n = sweep_orphans(&st, |id| id != "b").expect("sweep");
        assert_eq!(n, 2);
        let left = list(&st, None, None).expect("list");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].path, "z.md");
        drop(st);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}

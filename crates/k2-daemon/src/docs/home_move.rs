//! `docs.redb` at K5's moves (debut row I4, survey items 13 and 14): a doc
//! under a workspace's `.k2/` is keyed by its canonical workspace-relative
//! path, so once `.k2` is a link to `.k5`, opening `.k2/wiki/X.md` resolves
//! to `.k5/wiki/X.md` and would find no doc (a fresh import, the history,
//! comments and approvals orphaned). Before the docs runtime opens, every
//! doc of a moved workspace is rekeyed `.k2/...` -> `.k5/...` with its
//! last-read rows ([`claims::rekey`]), and the shares of its paths are
//! moved too (the kit's rekey does not touch K2's host rows).
//!
//! Only workspace moves change anything here (row I5): the home move
//! alone leaves every doc key as it is (keys are workspace-relative).
//!
//! The kit has no listing of doc keys, so the moved workspace's new folder
//! is walked and each file's old key looked up (`DocStore::find`). Each
//! rekey is the kit's own durable transaction: the store as a whole is not
//! one transaction, but every step is journaled first and both a resume
//! and a rollback redo or undo only what is still to do.

use std::path::Path;

use k2_core::home_rewrite::journal::{Change, Journal, Line};
use k2_core::home_rewrite::{Checkpoint, ExtraStore, RewriteError, Rule, Step, StoreCount, Undone};
use k2_mpc_base::store::{DocKey, DocStore, HostOp};
use serde_json::json;

use super::{claims, shares};

pub const STORE: &str = "docs.redb";

/// Most files walked in one moved workspace's folder; past it the store is
/// left as it was (and logged), never half-walked silently.
const WALK_MAX: usize = 200_000;

/// The docs store as a stored-path rewrite sees it.
#[derive(Debug, Clone, Copy, Default)]
pub struct DocsStore;

fn share_key(owner: &str, sharee: &str, path: &str) -> String {
    format!("{owner}\u{0}{sharee}\u{0}{path}")
}

/// Every file under `base`, as `/`-joined paths relative to it. Links are
/// not followed; the vault and database dumps are never docs.
fn walk(base: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut stack = vec![(base.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        };
        for e in entries {
            let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
            let name = e.file_name().to_string_lossy().into_owned();
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if sub == "vault" || sub == "db/dumps" {
                continue;
            }
            let ft = e.file_type().map_err(|e| format!("{sub}: {e}"))?;
            if ft.is_dir() {
                stack.push((e.path(), sub));
            } else if ft.is_file() {
                out.push(sub);
                if out.len() > WALK_MAX {
                    return Err(format!("{}: more than {WALK_MAX} files", base.display()));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn plan(store: &DocStore, rule: &Rule) -> Result<Vec<Change>, String> {
    let mut out = Vec::new();
    for ws in &rule.workspaces {
        let base = Path::new(&ws.root).join(&ws.new_name);
        for sub in walk(&base)? {
            let new = DocKey { space: ws.project_id.clone(), path: format!("{}/{sub}", ws.new_name) };
            for old_name in &ws.old_names {
                let old = DocKey { space: ws.project_id.clone(), path: format!("{old_name}/{sub}") };
                if store.find(&old).map_err(|e| e.to_string())?.is_some() && store.find(&new).map_err(|e| e.to_string())?.is_none() {
                    out.push(Change {
                        store: STORE.to_string(),
                        table: "paths".to_string(),
                        column: "key".to_string(),
                        key: json!({ "space": ws.project_id }),
                        old: old.path,
                        new: new.path.clone(),
                    });
                    break;
                }
            }
        }
        // Shares of this workspace's paths (it is the owner).
        for (k, v) in store.host_scan(shares::NS, &format!("{}\u{0}", ws.project_id)).map_err(|e| e.to_string())? {
            let Ok(mut s) = serde_json::from_slice::<shares::Share>(&v) else { continue };
            if s.owner != ws.project_id {
                continue;
            }
            let Some(path) = rule.rel(Some(ws.project_id.as_str()), &s.path) else { continue };
            s.path = path;
            let nk = share_key(&s.owner, &s.sharee, &s.path);
            let nv = serde_json::to_string(&s).map_err(|e| e.to_string())?;
            out.push(Change {
                store: STORE.to_string(),
                table: format!("host:{}", shares::NS),
                column: "row".to_string(),
                key: json!({ "owner": s.owner }),
                old: json!({ "k": k, "v": String::from_utf8_lossy(&v) }).to_string(),
                new: json!({ "k": nk, "v": nv }).to_string(),
            });
        }
    }
    Ok(out)
}

fn kv(s: &str) -> Result<(String, String), String> {
    let v: serde_json::Value = serde_json::from_str(s).map_err(|e| e.to_string())?;
    match (v["k"].as_str(), v["v"].as_str()) {
        (Some(k), Some(val)) => Ok((k.to_string(), val.to_string())),
        _ => Err("a share change without k and v".into()),
    }
}

/// Move one change `from -> to` (a doc key or a share row) where it is
/// still at `from`. `Ok(false)`: nothing to move.
fn apply(store: &DocStore, c: &Change, from: &str, to: &str) -> Result<bool, String> {
    if c.table == "paths" {
        let space = c.key["space"].as_str().ok_or("a doc change without its space")?.to_string();
        let old = DocKey { space: space.clone(), path: from.to_string() };
        let new = DocKey { space, path: to.to_string() };
        let Some(id) = store.find(&old).map_err(|e| e.to_string())? else { return Ok(false) };
        if store.find(&new).map_err(|e| e.to_string())?.is_some() {
            return Ok(false);
        }
        store.rekey(id, new.clone()).map_err(|e| e.to_string())?;
        claims::rekey(Some(store), &old, &new);
        return Ok(true);
    }
    let (fk, fv) = kv(from)?;
    let (tk, tv) = kv(to)?;
    let now = store.host_get(shares::NS, &fk).map_err(|e| e.to_string())?;
    if now.as_deref() != Some(fv.as_bytes()) {
        return Ok(false);
    }
    store
        .host_batch(&[HostOp::Delete { ns: shares::NS, key: &fk }, HostOp::Put { ns: shares::NS, key: &tk, value: tv.as_bytes() }])
        .map_err(|e| e.to_string())?;
    Ok(true)
}

fn open(home: &Path) -> Result<Option<DocStore>, String> {
    let path = home.join(STORE);
    if !std::fs::symlink_metadata(&path).map(|m| m.is_file()).unwrap_or(false) {
        return Ok(None);
    }
    DocStore::open(&path).map(Some).map_err(|e| format!("open {}: {e}", path.display()))
}

impl ExtraStore for DocsStore {
    fn name(&self) -> &'static str {
        STORE
    }

    fn rewrite(&self, home: &Path, rule: &Rule, journal: &mut Journal, run: &str, cp: &dyn Checkpoint) -> Result<StoreCount, RewriteError> {
        let fail = |err: String| RewriteError::Store { store: STORE.to_string(), err };
        if rule.workspaces.is_empty() {
            return Ok(StoreCount::default());
        }
        let Some(store) = open(home).map_err(fail)? else { return Ok(StoreCount::default()) };
        let changes = plan(&store, rule).map_err(fail)?;
        if changes.is_empty() {
            return Ok(StoreCount::default());
        }
        let mut lines = vec![Line::Begin { store: STORE.to_string(), run: run.to_string(), at_ms: k2_core::home_rewrite::now_ms() }];
        lines.extend(changes.iter().cloned().map(Line::Change));
        journal.append(&lines).map_err(|e| fail(format!("journal: {e}")))?;
        cp.at(&Step::Journaled(STORE.to_string()))?;
        let mut count = StoreCount::default();
        for c in &changes {
            if apply(&store, c, &c.old, &c.new).map_err(fail)? {
                count.changed += 1;
            } else {
                count.left += 1;
            }
        }
        cp.at(&Step::Committed(STORE.to_string()))?;
        journal.append(&[Line::Commit { store: STORE.to_string(), run: run.to_string() }]).map_err(|e| fail(format!("journal: {e}")))?;
        Ok(count)
    }

    fn rollback(&self, home: &Path, changes: &[&Change]) -> Result<Undone, String> {
        let Some(store) = open(home)? else { return Ok(Undone { restored: 0, skipped: changes.len() }) };
        let mut out = Undone::default();
        for c in changes.iter().rev() {
            if apply(&store, c, &c.new, &c.old)? {
                out.restored += 1;
            } else {
                out.skipped += 1;
            }
        }
        Ok(out)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use k2_core::home_rewrite::{MovedWorkspace, NoCrash};

    struct CrashAt(Step);
    impl Checkpoint for CrashAt {
        fn at(&self, step: &Step) -> Result<(), RewriteError> {
            if *step == self.0 {
                Err(RewriteError::Crashed(step.clone()))
            } else {
                Ok(())
            }
        }
    }

    fn tmp() -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("k5-docs-move-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn meta(key: &DocKey) -> k2_mpc_base::store::DocMeta {
        k2_mpc_base::store::DocMeta {
            key: key.clone(),
            pack: "markdown".into(),
            engine: String::new(),
            engine_format: 0,
            codec: Vec::new(),
            created_ms: 1,
            synced_hash: None,
            synced_seq: 0,
            declined: None,
        }
    }

    /// A home with a docs store holding a doc and a share under a
    /// workspace's `.k2/`, and the workspace moved to `.k5` (row I5).
    fn fixture() -> (std::path::PathBuf, std::path::PathBuf, Rule, DocKey, DocKey) {
        let base = tmp();
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ws = base.join("ws");
        std::fs::create_dir_all(ws.join(".k5/wiki")).unwrap();
        std::fs::write(ws.join(".k5/wiki/X.md"), b"# x\n").unwrap();
        std::os::unix::fs::symlink(ws.join(".k5"), ws.join(".k2")).unwrap();
        let old = DocKey { space: "p".into(), path: ".k2/wiki/X.md".into() };
        let new = DocKey { space: "p".into(), path: ".k5/wiki/X.md".into() };
        {
            let store = DocStore::open(home.join(STORE)).unwrap();
            store.create(&meta(&old)).unwrap();
            let s = shares::Share {
                owner: "p".into(),
                sharee: "q".into(),
                path: ".k2/wiki".into(),
                folder: true,
                write: false,
                history: true,
                comment: false,
                by: "person:o".into(),
                at_ms: 1,
            };
            shares::put(&store, &s).unwrap();
        }
        let rule = Rule::new(
            Vec::new(),
            vec![MovedWorkspace { project_id: "p".into(), root: ws.to_string_lossy().into_owned(), old_names: vec![".k2".into()], new_name: ".k5".into() }],
        );
        (base, home, rule, old, new)
    }

    fn state(home: &Path, old: &DocKey, new: &DocKey) -> (bool, bool, Vec<String>) {
        let store = DocStore::open(home.join(STORE)).unwrap();
        let paths = shares::list(&store, Some("p"), None).unwrap().into_iter().map(|s| s.path).collect();
        (store.find(old).unwrap().is_some(), store.find(new).unwrap().is_some(), paths)
    }

    #[test]
    fn a_moved_workspace_keeps_its_doc_and_its_share() {
        let (base, home, rule, old, new) = fixture();
        let mut j = Journal::open(&home).unwrap();
        let c = DocsStore.rewrite(&home, &rule, &mut j, "r", &NoCrash).unwrap();
        assert_eq!(c, StoreCount { changed: 2, left: 0 });
        assert_eq!(state(&home, &old, &new), (false, true, vec![".k5/wiki".to_string()]));
        // A second run: nothing left to move.
        assert_eq!(DocsStore.rewrite(&home, &rule, &mut j, "r2", &NoCrash).unwrap(), StoreCount::default());
        // Rollback puts the key and the share back.
        let lines = k2_core::home_rewrite::journal::read_all(&home).unwrap();
        let changes = k2_core::home_rewrite::journal::changes(&lines);
        let u = DocsStore.rollback(&home, &changes).unwrap();
        assert_eq!(u, Undone { restored: 2, skipped: 0 });
        assert_eq!(state(&home, &old, &new), (true, false, vec![".k2/wiki".to_string()]));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_home_move_alone_changes_no_doc_key() {
        let (base, home, _rule, old, new) = fixture();
        let mut j = Journal::open(&home).unwrap();
        let home_only = Rule::new(vec![("/u/.k2".into(), "/u/.k5".into())], Vec::new());
        assert_eq!(DocsStore.rewrite(&home, &home_only, &mut j, "r", &NoCrash).unwrap(), StoreCount::default());
        assert_eq!(state(&home, &old, &new), (true, false, vec![".k2/wiki".to_string()]));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_crash_at_each_step_resumes_or_rolls_back() {
        for step in [Step::Journaled(STORE.into()), Step::Committed(STORE.into())] {
            // Resume.
            let (base, home, rule, old, new) = fixture();
            let mut j = Journal::open(&home).unwrap();
            assert!(matches!(DocsStore.rewrite(&home, &rule, &mut j, "r", &CrashAt(step.clone())), Err(RewriteError::Crashed(_))));
            DocsStore.rewrite(&home, &rule, &mut j, "r2", &NoCrash).unwrap();
            assert_eq!(state(&home, &old, &new), (false, true, vec![".k5/wiki".to_string()]), "{step:?}");
            std::fs::remove_dir_all(&base).unwrap();
            // Roll back.
            let (base, home, rule, old, new) = fixture();
            let mut j = Journal::open(&home).unwrap();
            assert!(DocsStore.rewrite(&home, &rule, &mut j, "r", &CrashAt(step.clone())).is_err());
            let lines = k2_core::home_rewrite::journal::read_all(&home).unwrap();
            DocsStore.rollback(&home, &k2_core::home_rewrite::journal::changes(&lines)).unwrap();
            assert_eq!(state(&home, &old, &new), (true, false, vec![".k2/wiki".to_string()]), "{step:?}");
            std::fs::remove_dir_all(&base).unwrap();
        }
    }
}

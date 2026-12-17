//! An agent's call on another workspace's file. [`before_disk`] answers it
//! from the registered roots and the request path, ahead of
//! `target::resolve`:
//! - not connected: the routes' `403 not_connected`;
//! - a path no share reaches ([`super::shares::never_shared`]): `404
//!   file_not_found`, a missing file's answer, word for word.
//!
//! Anything else goes on to `resolve` and the rights. A path the
//! request can't place without the disk (a `..`, an unknown workspace)
//! goes on too: `resolve` refuses it the same way whether the file exists.

use std::path::{Component, Path, PathBuf};

use k2_core::brand::CLI_NAME;

use super::caller::DocCaller;
use super::target::{self, Refusal};

/// What [`before_disk`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Early {
    /// The two workspaces aren't connected; the workspace as the caller
    /// named it (else its id), for the refusal's words.
    NotConnected(String),
    /// As if the file weren't there: exactly what `resolve` says then.
    Missing(Refusal),
}

/// `path` without `.` and with each `..` taken back, lexically. A `..` at
/// the root of an absolute path stays at the root, as the system resolves
/// it (`/../x` is `/x`); `None` when a `..` would climb above
/// the start of a relative one.
fn lexical(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    return None;
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// Whether the disk this build runs on ignores letter case in names (macOS
/// and Windows by default): roots compare without it there.
const FOLD_CASE: bool = cfg!(any(target_os = "macos", windows));

/// `p` under `base`, component by component (case folded with `fold`):
/// the rest of `p` past `base`, `/`-joined, or `None` when `base` isn't a
/// prefix.
fn rest_under(p: &Path, base: &Path, fold: bool) -> Option<String> {
    let (pc, bc): (Vec<_>, Vec<_>) = (p.components().collect(), base.components().collect());
    if bc.len() > pc.len() {
        return None;
    }
    let same = |a: &Component<'_>, b: &Component<'_>| {
        let (a, b) = (a.as_os_str().to_string_lossy(), b.as_os_str().to_string_lossy());
        if fold {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    };
    if !pc.iter().zip(&bc).all(|(a, b)| same(a, b)) {
        return None;
    }
    Some(pc[bc.len()..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
}

/// `403 not_connected`'s words: `shown` (the workspace as the caller named
/// it) is no comms connection of the caller's (taught as `connections add`).
pub fn not_connected_hint(shown: &str) -> String {
    let shown = if shown.trim().is_empty() { "<workspace>" } else { shown };
    format!(
        "'{shown}' is not a local connection — add it with \
         `{CLI_NAME} connections add {shown}` (or ask your human: Settings → \
         Workspaces / Agents → <workspace> → Connections). Same-workspace is always allowed."
    )
}

/// Every registered workspace's root as stored, and canonical.
fn roots() -> Vec<(String, Vec<PathBuf>)> {
    let projects = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::Project::list(&conn).unwrap_or_default()
    };
    projects
        .into_iter()
        .map(|p| {
            let stored = PathBuf::from(&p.path);
            let mut forms = vec![stored.clone()];
            if let Ok(c) = dunce::canonicalize(&stored) {
                if c != stored {
                    forms.push(c);
                }
            }
            (p.id, forms)
        })
        .collect()
}

/// The workspace whose root (any form) holds `abs`, innermost first, and
/// the path inside it.
fn owner_of(abs: &Path) -> Option<(String, String)> {
    roots()
        .into_iter()
        .flat_map(|(id, forms)| forms.into_iter().map(move |r| (id.clone(), r)))
        .filter_map(|(id, r)| rest_under(abs, &r, FOLD_CASE).map(|rest| (id, r.components().count(), rest)))
        .max_by_key(|(_, depth, _)| *depth)
        .map(|(id, _, rest)| (id, rest))
}

/// Where a request's path is, from the request alone: the workspace that
/// owns it (a nested one by its registered root), the path inside it, the
/// answer a missing file gets for that form, and the workspace as named.
/// `None` when the request can't place it without the disk.
fn place(own: &str, workspace: Option<&str>, path: &str) -> Option<(String, String, Refusal)> {
    let path = path.trim();
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    if Path::new(path).is_absolute() {
        let abs = lexical(Path::new(path))?;
        let (owner, rel) = owner_of(&abs)?;
        return Some((owner, rel, Refusal::not_found("file_not_found", format!("no file at {path}"))));
    }
    let named = workspace.map(str::trim).filter(|w| !w.is_empty());
    let (id, root) = match named {
        Some(ws) => target::workspace_root(ws).ok()?,
        None => target::workspace_of_id(own).ok()?,
    };
    let rel = lexical(Path::new(path))?.to_string_lossy().replace('\\', "/");
    // A nested workspace under that root owns what is under its root.
    let (owner, rel) = owner_of(&Path::new(&root).join(&rel)).unwrap_or((id, rel));
    Some((owner, rel, Refusal::not_found("file_not_found", format!("no file {path} in that workspace"))))
}

/// The workspace that owns `path` (in `workspace`, else the agent's own),
/// from the request alone, or `None` when it can't be told without the disk.
pub fn owner_without_disk(own: &str, workspace: Option<&str>, path: &str) -> Option<String> {
    place(own, workspace, path).map(|(owner, _, _)| owner)
}

/// The early answer for `caller` on `path` (in `workspace`, else its own),
/// or `None` to go on. People, and an agent's own workspace, always go on.
pub fn before_disk(caller: &DocCaller, workspace: Option<&str>, path: &str) -> Option<Early> {
    let DocCaller::Agent { project_id: own, .. } = caller else { return None };
    let (owner, rel, missing) = place(own, workspace, path)?;
    if &owner == own {
        return None;
    }
    if !k2_core::connections::are_local_peers(own, &owner) {
        let named = workspace.map(str::trim).filter(|w| !w.is_empty());
        return Some(Early::NotConnected(named.map_or_else(|| owner.clone(), str::to_string)));
    }
    super::shares::never_shared(&rel).then_some(Early::Missing(missing))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/../<abs>` is `/<abs>`, as the system resolves it.
    #[test]
    fn a_parent_at_the_root_stays_at_the_root() {
        assert_eq!(lexical(Path::new("/../home/a/.k2/secrets/t")), Some(PathBuf::from("/home/a/.k2/secrets/t")));
        assert_eq!(lexical(Path::new("/../../x/./y/../z")), Some(PathBuf::from("/x/z")));
        assert_eq!(lexical(Path::new("../x")), None, "a relative path never climbs above its start");
        assert_eq!(lexical(Path::new("a/../../x")), None);
        assert_eq!(lexical(Path::new("a/./b/../c")), Some(PathBuf::from("a/c")));
    }

    /// On a disk that ignores case a root matches in any case.
    #[test]
    fn roots_match_in_any_case_where_the_disk_ignores_it() {
        let p = Path::new("/Users/Alice/WS_A/.k2/Secrets/t.txt");
        let base = Path::new("/users/alice/ws_a");
        assert_eq!(rest_under(p, base, true).as_deref(), Some(".k2/Secrets/t.txt"));
        assert_eq!(rest_under(p, base, false), None, "a disk that keeps case");
        assert_eq!(rest_under(Path::new("/users/alice/ws_ab/x"), base, true), None, "a sibling is no prefix");
        assert_eq!(rest_under(base, base, true).as_deref(), Some(""), "the root itself");
        assert_eq!(FOLD_CASE, cfg!(any(target_os = "macos", windows)));
    }
}

//! `/cli/docs/shares`, `/cli/docs/share`, `/cli/docs/unshare` (MI25; agents
//! since 0.47.6): who may share a file or folder of one workspace with
//! another workspace, and the rows they make ([`super::shares`]).
//!
//! **People** (the owner token, a login at the Admin floor, a permission
//! card's apply as the answering person): any workspace, any share, and
//! they see and take back every share.
//!
//! **Agents** (a passport, a shell tab) share on their own authority, with
//! no card (an agent may bring in another agent, with other knowledge and
//! another focus, with its own permission, not a person's), within three
//! walls the server holds, not the CLI:
//! - only files and folders of the agent's **own workspace** (`workspace`,
//!   in the query or the body, each on its own, names no other: else `403
//!   other_workspace`, the same for a workspace that doesn't exist, so an
//!   agent can't probe names);
//! - **never wider than its own rights** on that path (the rights the kit
//!   gives it there, `host::rights_for`): `--write` needs edit, `--history`
//!   the history right, `--comment` the comment right; else `403
//!   share_wider_than_yours`, exit 3, and nothing is written;
//! - it **changes or takes back only the shares it made** (`by` is its own
//!   pid): another's share at the same path is `403 not_your_share`;
//! - **never its setup writable, never secrets** ([`protected_path`]): no
//!   `--write` share under `.k2/` (or of the whole workspace, which holds
//!   it), and no share at all of a secrets folder: `403
//!   share_protected_path`, exit 3.
//!
//! An agent lists the shares into and out of its own workspace. Every share
//! and unshare names who made it (`by`: `person:<key>` or `agent:<project
//! id>`, the workspace the agent is) in the row and in an Access Audit line,
//! which for an agent also names its workspace and session.

use std::collections::HashMap;

use serde_json::{json, Value};

use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::tools::exit;

use super::caller::{refusal, DocCaller};
use super::host::{self, DocRights};
use super::routes::{bad, ok, with_exit, Input, SHARE, SHARES, UNSHARE};
use super::shares::{self, Share};
use super::target;
use k2_daemon_ctx::CliResponse;

/// An agent named a workspace that isn't its own.
pub const OTHER_WORKSPACE: &str = super::agent_live::OTHER_WORKSPACE;
/// An agent asked for a share wider than its own rights on the path.
pub const WIDER_THAN_YOURS: &str = "share_wider_than_yours";
/// An agent tried to change or take back a share someone else made.
pub const NOT_YOUR_SHARE: &str = "not_your_share";
/// An agent asked for a writable share of its own setup (`.k2/`), or any
/// share of a secrets folder.
pub const PROTECTED_PATH: &str = "share_protected_path";

/// The routes' entry: an agent's workspace pinned, the running store, then
/// [`with_store`].
pub(super) fn handle(path: &str, caller: &DocCaller, input: &Input<'_>) -> CliResponse {
    if let Err(r) = pinned(caller, input) {
        return r;
    }
    let rt = match super::runtime() {
        Ok(rt) => rt,
        Err(u) => return refusal("503 Service Unavailable", "docs_unavailable", u.message()),
    };
    let Some(store) = rt.store() else {
        return refusal("503 Service Unavailable", "docs_unavailable", "live docs are restarting; run the command again");
    };
    with_store(path, caller, input, &store)
}

/// The share route's entry for a permission card's apply (`docs.share`):
/// the same handler, as the answering person (the card checks the Admin
/// floor first).
pub fn share_entry(by: &DocCaller, from: &str, path: &str, with_project: &str, write: bool, history: bool) -> CliResponse {
    let params = HashMap::new();
    let input = Input {
        params: &params,
        body: json!({ "workspace": from, "path": path, "with": with_project, "write": write, "history": history }),
    };
    handle(SHARE, by, &input)
}

fn forbidden(code: &str, hint: impl Into<String>) -> CliResponse {
    with_exit(refusal("403 Forbidden", code, hint), exit::REFUSED)
}

fn target_refusal(r: target::Refusal) -> CliResponse {
    refusal(r.status, r.code, r.message)
}

fn other_workspace(named: &str) -> CliResponse {
    forbidden(OTHER_WORKSPACE, format!("'{named}' isn't your workspace: an agent shares files and folders of its own workspace only"))
}

/// An agent's own workspace, checked against `workspace` in the query and
/// in the body, each on its own (the body would otherwise win). `None` for
/// a person, who isn't pinned.
fn pinned(caller: &DocCaller, input: &Input<'_>) -> Result<Option<String>, CliResponse> {
    let DocCaller::Agent { project_id, .. } = caller else { return Ok(None) };
    let from_body = match input.body.get("workspace") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(bad("workspace must be a string")),
    };
    for named in [input.params.get("workspace").cloned(), from_body].into_iter().flatten() {
        let named = named.trim();
        if named.is_empty() || named == project_id {
            continue;
        }
        match target::workspace_root(named) {
            Ok((id, _)) if &id == project_id => {}
            _ => return Err(other_workspace(named)),
        }
    }
    Ok(Some(project_id.clone()))
}

/// A workspace named by `k` (handle, name, id or root), as its project id.
fn named_ws(input: &Input<'_>, k: &str) -> Result<Option<String>, CliResponse> {
    match input.str(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(t) => target::workspace_root(&t).map(|(id, _)| Some(id)).map_err(target_refusal),
    }
}

/// The grants a share asks for that `own` doesn't hold, as flags and as
/// rights: `None` when it is no wider than `own`.
pub fn wider_than(own: DocRights, write: bool, history: bool, comment: bool) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    // Fails closed: with no read there, no share at all.
    if !own.read {
        return Some((vec!["any rights"], vec!["read"]));
    }
    let mut flags = Vec::new();
    let mut rights = Vec::new();
    if write && !own.edit {
        flags.push("--write");
        rights.push("edit");
    }
    if history && !own.history {
        flags.push("--history");
        rights.push("history");
    }
    if comment && !write && !own.may_comment() {
        flags.push("--comment");
        rights.push("comment");
    }
    (!flags.is_empty()).then_some((flags, rights))
}

/// The one-line refusal for [`wider_than`]: `403 share_wider_than_yours`,
/// exit 3.
pub fn wider_refusal(path: &str, flags: &[&str], rights: &[&str]) -> CliResponse {
    forbidden(
        WIDER_THAN_YOURS,
        format!(
            "you can't share {} with {}: you don't have {} there yourself, and a share is never wider than your own rights",
            show_rel(path),
            flags.join(" and "),
            rights.join(" and ")
        ),
    )
}

/// The private-folder segment `rel` passes through, as `rel` spells it
/// (`.k2`, `.k5`, `.k2so`, at any depth: a nested workspace's too), when
/// it passes through one.
fn dot_dir_in(rel: &str) -> Option<&str> {
    rel.split(['/', '\\']).find(|s| k2_core::paths::is_workspace_dot_dir(s))
}

/// Whether an agent may not hold a write share of `rel`: the whole
/// workspace, or anything in a private folder (its setup). The share route
/// refuses one ([`protected_path`]); a move turns one read-only
/// (`carry`).
pub(crate) fn setup_write_blocked(rel: &str) -> bool {
    rel.trim().is_empty() || rel.trim() == "." || dot_dir_in(rel).is_some()
}

/// An agent's walls on the path itself (people aren't held to them): no
/// share of a path no share reaches ([`shares::never_shared`]: secrets, the
/// vault, protected files), and no writable share of its setup in its
/// private folder (its role and launch line, skills, heartbeats, persona),
/// nor of the whole workspace, which holds that folder. `403
/// share_protected_path`, exit 3. `root`: the workspace's root, for the
/// folder's name in the words.
pub fn protected_path(root: &str, rel: &str, write: bool) -> Option<CliResponse> {
    if shares::never_shared(rel) {
        return Some(forbidden(PROTECTED_PATH, format!("{} holds secrets or private files; it is never shared", show_rel(rel))));
    }
    if write && setup_write_blocked(rel) {
        let words = match dot_dir_in(rel) {
            Some(dot) => format!("{rel} is under {dot}/, which holds the agent's own setup; share it read-only, or share the files you mean"),
            None => {
                let dot = k2_core::workspace_dot_dir(root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("the whole workspace holds {dot}/, which holds the agent's own setup; share it read-only, or share the files you mean")
            }
        };
        return Some(forbidden(PROTECTED_PATH, words));
    }
    None
}

fn not_your_share(s: &Share, what: &str) -> CliResponse {
    forbidden(
        NOT_YOUR_SHARE,
        format!(
            "{} is shared with that workspace by {}, not you: only whoever shared it, the owner or an Admin can {what} that share",
            show_rel(&s.path),
            s.by
        ),
    )
}

/// The three routes on `store`.
pub(super) fn with_store(path: &str, caller: &DocCaller, input: &Input<'_>, store: &DocStore) -> CliResponse {
    let own = match pinned(caller, input) {
        Ok(o) => o,
        Err(r) => return r,
    };
    if path == SHARES {
        let (named, with) = match (named_ws(input, "workspace"), named_ws(input, "with")) {
            (Ok(n), Ok(w)) => (n, w),
            (Err(r), _) | (_, Err(r)) => return r,
        };
        // An agent sees its own workspace's shares (into it and out of it);
        // a person any workspace's, or every share.
        let listed = match own.or(named) {
            Some(ws) => shares::involving(store, &ws, with.as_deref()),
            None => shares::list(store, None, with.as_deref()),
        };
        return match listed {
            Ok(list) => ok(json!({ "shares": list })),
            Err(e) => refusal("500 Internal Server Error", "docs_failed", e.to_string()),
        };
    }
    let owner_tok = match input.str("workspace").filter(|s| !s.trim().is_empty()).or_else(|| own.clone()) {
        Some(t) => t,
        None => return bad("workspace is required: the workspace whose file you share"),
    };
    let with_tok = match input.str("with").filter(|s| !s.trim().is_empty()) {
        Some(t) => t,
        None => return bad("with is required: the workspace you share it with"),
    };
    let (owner, root) = match target::workspace_root(&owner_tok) {
        Ok(x) => x,
        Err(_) if own.is_some() => return other_workspace(&owner_tok),
        Err(r) => return target_refusal(r),
    };
    if own.as_ref().is_some_and(|o| o != &owner) {
        return other_workspace(&owner_tok);
    }
    let (sharee, _) = match target::workspace_root(&with_tok) {
        Ok(x) => x,
        Err(r) => return target_refusal(r),
    };
    if owner == sharee {
        return bad("a workspace always has its own files; name another workspace");
    }
    let raw_path = input.str("path").unwrap_or_default();
    let pid = caller.pid();
    let who = attribution(caller);
    if path == UNSHARE {
        let rel = match target::share_rel(&root, &raw_path, false) {
            Ok((rel, _)) => rel,
            Err(r) => return target_refusal(r),
        };
        if own.is_some() {
            match shares::get(store, &owner, &sharee, &rel) {
                Ok(Some(s)) if s.by != pid => return not_your_share(&s, "take back"),
                Ok(_) => {}
                Err(e) => return refusal("500 Internal Server Error", "docs_failed", e.to_string()),
            }
        }
        return match shares::remove(store, &owner, &sharee, &rel) {
            Ok(Some(s)) => {
                host::audit("doc-unshare", &pid, format!("{owner}:{} with={sharee}{who}", show_rel(&s.path)));
                ok(json!({ "removed": s }))
            }
            Ok(None) => refusal("404 Not Found", "share_not_found", "no such share"),
            Err(e) => refusal("500 Internal Server Error", "docs_failed", e.to_string()),
        };
    }
    let (rel, folder) = match target::share_rel(&root, &raw_path, true) {
        Ok(x) => x,
        Err(r) => return target_refusal(r),
    };
    let (write, history, comment) = (input.flag("write"), input.flag("history"), input.flag("comment"));
    if own.is_some() {
        if let Some(r) = protected_path(&root, &rel, write) {
            return r;
        }
        let mine = host::rights_for(&pid, &DocKey { space: owner.clone(), path: rel.clone() }, Some(store));
        if let Some((flags, rights)) = wider_than(mine, write, history, comment) {
            return wider_refusal(&rel, &flags, &rights);
        }
        match shares::get(store, &owner, &sharee, &rel) {
            Ok(Some(s)) if s.by != pid => return not_your_share(&s, "change"),
            Ok(_) => {}
            Err(e) => return refusal("500 Internal Server Error", "docs_failed", e.to_string()),
        }
    }
    let s = Share {
        owner: owner.clone(),
        sharee: sharee.clone(),
        path: rel,
        folder,
        write,
        history,
        comment,
        by: pid.clone(),
        at_ms: host::now_ms(),
    };
    match shares::put(store, &s) {
        Ok(prev) => {
            host::audit(
                "doc-share",
                &pid,
                format!(
                    "{owner}:{} with={sharee} folder={} write={} history={} comment={}{who}",
                    show_rel(&s.path),
                    s.folder,
                    s.write,
                    s.history,
                    s.comment
                ),
            );
            ok(json!({ "share": s, "replaced": prev }))
        }
        Err(e) => refusal("500 Internal Server Error", "docs_failed", e.to_string()),
    }
}

/// The audit outcome's tail for an agent: its workspace (the label people
/// know it by) and its session. Nothing for a person (the pid says it).
fn attribution(caller: &DocCaller) -> String {
    match caller {
        DocCaller::Agent { project_id, session } => format!(
            " agent_workspace={} session={}",
            super::routes::workspace_label(project_id),
            session.as_deref().unwrap_or("-")
        ),
        DocCaller::Person { .. } => String::new(),
    }
}

pub(super) fn show_rel(rel: &str) -> &str {
    if rel.is_empty() {
        "."
    } else {
        rel
    }
}

//! The hire's `git-init` step (0.46.19, Rosson 11-25): a NEW agent's
//! folder becomes a git repository on `main`, with a starting `.gitignore`
//! that keeps K2's private files out of its history. No commit is made.
//!
//! Every door gets it, because the step runs here in the core: `k2 agent
//! hire` (and its k5 twin) through `POST /cli/agents/hire`, `POST /v1/w`,
//! a template hire (the app's Create an agent sheet), and the recipe hire
//! (`POST /v1/agents/hire`, a team's members).
//!
//! It skips by itself, never failing the hire:
//! - the caller opted out (`--no-git`, `"git": false`);
//! - the workspace was already one before this call (a re-run changes
//!   nothing);
//! - the folder has a `.git`, or sits inside any git work tree: a repo is
//!   never nested, and a parent's is never touched;
//! - this server's git isn't usable yet (no Command Line Tools on a Mac).
//!
//! `git init` itself is [`crate::git::init_repo_on`] (no hooks, no template, the
//! repo marked K2-made), the one way K2 makes a repository.

use std::path::{Path, PathBuf};

use super::converge::StepReport;

/// The step's name in a hire's steps (and the CLI's plan).
pub const STEP: &str = "git-init";

/// The first branch.
pub const BRANCH: &str = "main";

/// The reason when the caller opted out.
pub const NO_GIT: &str = "no-git";

/// The reason on a re-run: the workspace was there before this call.
pub const ALREADY_A_WORKSPACE: &str = "already a workspace";

/// The reason when this server's git can't run yet.
pub const GIT_NOT_READY: &str = "git isn't installed on this server";

/// The starting `.gitignore`, written only when the folder has none. Each
/// rule is a path K2 itself writes into a workspace and that must never
/// reach a commit; the agent's own work (its ROLE.md, wiki, context
/// layers, skills, heartbeats, PROJECT.md) stays in.
pub fn gitignore() -> String {
    include_str!("git_init_gitignore.txt").replace("{product}", crate::brand::PRODUCT_NAME)
}

fn skipped(reason: impl Into<String>) -> StepReport {
    StepReport { step: STEP, status: "skipped", reason: Some(reason.into()) }
}

/// The folder itself when it isn't there yet (a dry run), else the
/// nearest folder above it that is.
fn nearest_existing(path: &Path) -> Option<PathBuf> {
    let mut at = Some(path);
    while let Some(p) = at {
        if std::fs::symlink_metadata(p).is_ok() {
            return Some(p.to_path_buf());
        }
        at = p.parent();
    }
    None
}

/// Why the folder can't get its own repository: a `.git` in it, or a
/// git work tree (or any repository, failing closed) at or above it.
/// `None`: nothing holds it.
pub fn held_by_repo(path: &Path) -> Option<String> {
    if std::fs::symlink_metadata(path.join(".git")).is_ok() {
        return Some(format!("already inside a repo at {}", path.display()));
    }
    let start = nearest_existing(path)?;
    if !crate::gitx::repository_above(&start) {
        return None;
    }
    Some(match crate::git_changes::repo_key_and_root(&start.to_string_lossy()) {
        Some((_, root)) => format!("already inside a repo at {root}"),
        // Found but not opened (another user's, or no work tree): leave it.
        None => format!("a git repository holds {} or a folder above it", start.display()),
    })
}

/// The checks both [`plan`] and [`run`] make, in order. `None`: go ahead.
fn skip_reason(path: &str, opted_out: bool, new_workspace: bool) -> Option<String> {
    if opted_out {
        return Some(NO_GIT.to_string());
    }
    if !new_workspace {
        return Some(ALREADY_A_WORKSPACE.to_string());
    }
    if let Some(why) = held_by_repo(Path::new(path)) {
        return Some(why);
    }
    if !crate::git_safe::availability().is_ready() {
        return Some(GIT_NOT_READY.to_string());
    }
    None
}

/// The dry run: `pending` (would apply) or `skipped` with why. Writes
/// nothing.
pub fn plan(path: &str, opted_out: bool, new_workspace: bool) -> StepReport {
    match skip_reason(path, opted_out, new_workspace) {
        Some(why) => skipped(why),
        None => StepReport { step: STEP, status: "pending", reason: None },
    }
}

/// The step: `git init` on `main`, then the starting `.gitignore` when
/// the folder has none. `done`, or `skipped` with why (a git that fails
/// here is reported, not fatal: the workspace is already made).
pub fn run(path: &str, opted_out: bool, new_workspace: bool) -> StepReport {
    if let Some(why) = skip_reason(path, opted_out, new_workspace) {
        return skipped(why);
    }
    if let Err(e) = crate::git::init_repo_on(path, Some(BRANCH)) {
        return skipped(format!("git init failed: {e}"));
    }
    StepReport { step: STEP, status: "done", reason: write_gitignore(Path::new(path)) }
}

/// The starting `.gitignore`, only when there is none: one that's there
/// (a file, a link, anything) is the folder's own and is never replaced
/// (`create_new`, so not even one made a moment ago). `Some(why)` says
/// what happened instead.
fn write_gitignore(dir: &Path) -> Option<String> {
    use std::io::Write;
    let at = dir.join(".gitignore");
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&at);
    match file {
        Ok(mut f) => f.write_all(gitignore().as_bytes()).err().map(|e| format!("no .gitignore written: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Some("kept the folder's .gitignore".to_string()),
        Err(e) => Some(format!("no .gitignore written: {e}")),
    }
}

#[cfg(test)]
#[path = "git_init_tests.rs"]
mod tests;

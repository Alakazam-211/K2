//! The names an agent session's start settings don't set: the ones that
//! carry a badge. Both spawn doors ask [`keep_out`] before the session gets
//! its passport; everything else passes.
//!
//! - **K2's own names** ([`carries_badge`]): the session's passport, socket
//!   and identity are K2's to give, so a role file's `launch:` block doesn't
//!   name them, nor the program that opens links for the session.
//! - **A login that isn't this agent's** ([`foreign_login`]): a harness
//!   login folder counts when a person set it for this start, when it is the
//!   tool's own, or when it lies in the agent's workspace. Another login
//!   slot or another workspace's folder doesn't; for a fenced agent nothing
//!   else does.

use std::collections::HashMap;
use std::path::Path;

use k2_core::agent_fence::{login_home, login_home_vars, LoginHome};
use k2_core::brand::PRODUCT_NAME;

/// The prefixes of K2's own names, in every brand.
pub const BADGE_PREFIXES: &[&str] = &["K5_", "K2_", "K2SO_"];

/// A name only K2 sets for a session, whatever its case (Windows reads
/// names in any case).
pub fn carries_badge(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    let own = k2_core::env_names::BRAND_PREFIX;
    BADGE_PREFIXES.iter().any(|p| n.starts_with(p)) || (!own.is_empty() && n.starts_with(&format!("{own}_"))) || n == "BROWSER"
}

/// Where a start's agent lives, for [`foreign_login`].
pub struct Place<'a> {
    pub home: &'a Path,
    pub k2_home: &'a Path,
    pub workspace: &'a Path,
    /// Every other registered workspace's folder.
    pub others: &'a [std::path::PathBuf],
    pub fenced: bool,
}

/// `name` is a harness's login folder variable and `dir` is a login this
/// agent has no claim to.
pub fn foreign_login(name: &str, dir: &str, p: &Place) -> bool {
    let name = name.to_ascii_uppercase();
    if dir.trim().is_empty() || !login_home_vars().contains(&name.as_str()) {
        return false;
    }
    let dir = Path::new(dir);
    if login_home(&name, dir, p.home, p.workspace) != LoginHome::Other {
        return false;
    }
    let real = |x: &Path| std::fs::canonicalize(x).unwrap_or_else(|_| x.to_path_buf());
    let d = real(dir);
    p.fenced || d.starts_with(real(p.k2_home)) || p.others.iter().any(|w| d.starts_with(real(w)) && !p.home.starts_with(w))
}

/// Take out of `env` what this start may not set and return the names,
/// sorted. `owner_env` is the part a person set: it stays. `from_role_file`:
/// the rest comes from a role file's `launch:` block (else from a preset the
/// agent picked itself).
pub fn keep_out(env: &mut HashMap<String, String>, owner_env: &HashMap<String, String>, from_role_file: bool, p: &Place) -> Vec<String> {
    let mut out: Vec<String> = env
        .iter()
        .filter(|(k, v)| owner_env.get(*k) != Some(*v))
        .filter(|(k, v)| (from_role_file && carries_badge(k)) || foreign_login(k, v, p))
        .map(|(k, _)| k.clone())
        .collect();
    out.sort();
    for k in &out {
        env.remove(k);
    }
    out
}

/// [`keep_out`] for a start of `workspace_id`.
pub fn keep_out_for(env: &mut HashMap<String, String>, owner_env: &HashMap<String, String>, from_role_file: bool, workspace_id: &str, cwd: &str) -> Vec<String> {
    if env.is_empty() {
        return Vec::new();
    }
    let (path, fenced) = crate::agent_isolation::workspace_and_fence(workspace_id);
    let workspace = path.unwrap_or_else(|| cwd.into());
    let others: Vec<std::path::PathBuf> = k2_core::agent_fence::registered_workspaces().unwrap_or_default().into_iter().filter(|w| *w != workspace).collect();
    let home = k2_core::paths::home_dir().unwrap_or_default();
    let k2_home = k2_core::paths::k2_home();
    keep_out(env, owner_env, from_role_file, &Place { home: &home, k2_home: &k2_home, workspace: &workspace, others: &others, fenced })
}

/// What the agent's Thread and the log say about names left out: what
/// wasn't used, and what to do instead.
pub fn left_out_words(names: &[String], from_role_file: bool) -> String {
    let from = if from_role_file { "the role file's launch block" } else { "the preset this agent picked" };
    let homes = login_home_vars();
    let login = names.iter().any(|n| homes.contains(&n.to_ascii_uppercase().as_str()));
    let mut s = format!("This agent started without {} from {from}: ", names.join(", "));
    s.push_str(&match (login, names.iter().any(|n| carries_badge(n))) {
        (true, false) => format!("a login folder has to be this agent's own. Choose its token in {PRODUCT_NAME} instead."),
        (false, true) => format!("{PRODUCT_NAME} sets those names itself. Take them out, or use other names."),
        _ => format!("{PRODUCT_NAME} sets its own names itself, and a login folder has to be this agent's own. Take them out, and choose its token in {PRODUCT_NAME}."),
    });
    s
}

#[cfg(test)]
#[path = "start_env_tests.rs"]
mod tests;

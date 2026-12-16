//! Agent templates (prd-agent-templates-v1, slices T1 + T2): hireable agent
//! types as folders of plain files, one front door, idempotent apply.
//!
//! - **Built-ins** ship inside the binary: every folder of
//!   `crates/k2-core/agent-templates/` (embedded by `build.rs`).
//! - **Library** templates (people's and agents' own) live in
//!   `~/.k2/agent-templates/<id>/v<N>/`; the newest valid version is the
//!   one an id resolves to.
//! - [`resolve`] takes an id or an alias (`worker` → `general`,
//!   `manager` → `lead`, `qa` → `reviewer`): every hire door goes through it
//!   (AT11).
//! - [`apply`] is the one function every door calls (§3): it folds in
//!   converge (folder, register, wiki seed), then the template's own steps
//!   ([`apply::workspace_steps`]), and writes `.k2/agent/template.lock`.
//!   A dry run returns the same rows without writing: that is the review.
//! - A template never carries authority. It *suggests* standing switches;
//!   the permissions step ([`permissions`], T3) decides each one from the
//!   hirer's reach: granted, asked on a card, or refused with a hint.

pub mod apply;
pub mod format;
pub mod hello_record;
pub mod lock;
pub mod permissions;
pub mod render;
pub mod save;
pub mod sets;
pub mod upgrade;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod kessel_tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use apply::{apply, apply_with, ApplyReport, ApplyRequest, PermissionPlan, QuestionState, Row, TemplateRef, WorkspaceOutcome};
pub use format::{Fills, Kind, Origin, Question, Template, TemplateToml};
pub use lock::{TemplateLock, LOCK_REL};
pub use save::{SaveInput, SaveOutcome, TemplateError};
pub use upgrade::{upgrade, upgrade_at_start, UpgradeReport};

use super::{HireCaller, HireError};
use crate::brand::CLI_NAME;

include!(concat!(env!("OUT_DIR"), "/agent_templates.rs"));

/// Ids no library template may take: the built-ins K2 Onboarding ships
/// (`kessel`, `chief-of-staff`) even before they land here.
const RESERVED_IDS: &[&str] = &["kessel", "chief-of-staff", "k2", "system"];

// ── the action catalog seam ──────────────────────────────────────────

/// What the daemon's permission catalog says about an action id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Standing,
    OneTime,
    Unknown,
    /// No catalog installed (k2-core unit tests): shape only.
    NotChecked,
}

static ACTION_CHECK: OnceLock<fn(&str) -> ActionKind> = OnceLock::new();

/// The daemon installs its V1 action lookup at start (the action specs
/// live in k2-daemon), so the loader refuses a one-time or unknown action
/// in `suggest` (AT6). Later calls are ignored.
pub fn install_action_check(f: fn(&str) -> ActionKind) {
    let _ = ACTION_CHECK.set(f);
}

pub(crate) fn action_kind(id: &str) -> ActionKind {
    match ACTION_CHECK.get() {
        Some(f) => f(id),
        None => ActionKind::NotChecked,
    }
}

// ── loading ──────────────────────────────────────────────────────────

/// `~/.k2/agent-templates`.
pub fn library_dir() -> PathBuf {
    crate::paths::k2_home().join("agent-templates")
}

/// Built-in ids and every alias (what library templates may not take).
pub fn reserved_names() -> BTreeSet<String> {
    let mut out: BTreeSet<String> = RESERVED_IDS.iter().map(|s| s.to_string()).collect();
    for (id, files) in AGENT_TEMPLATE_SOURCES {
        out.insert(id.to_string());
        if let Some(t) = files.iter().find(|(p, _)| *p == "template.toml") {
            if let Ok(meta) = toml::from_str::<TemplateToml>(t.1) {
                out.extend(meta.aliases);
            }
        }
    }
    out
}

/// Every built-in, validated. A built-in that fails validation is an error
/// here (the "every built-in loads" test keeps the list clean).
pub fn builtins() -> Vec<Result<Template, String>> {
    let reserved = BTreeSet::new();
    AGENT_TEMPLATE_SOURCES
        .iter()
        .map(|(id, files)| {
            let files: BTreeMap<String, String> = files.iter().map(|(p, b)| (p.to_string(), b.to_string())).collect();
            format::validate(files, None, &format::Expect { origin: Origin::Builtin, id, version: None, reserved: &reserved })
        })
        .collect()
}

/// One library folder's problem, for `list`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LoadProblem {
    pub dir: String,
    pub error: String,
}

/// Read a library folder: plain files only, no symlinks (AT4).
fn read_folder(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for ent in rd {
            let p = ent.map_err(|e| format!("{}: {e}", d.display()))?.path();
            let meta = std::fs::symlink_metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            let rel = p
                .strip_prefix(dir)
                .map_err(|_| format!("{}: outside the template", p.display()))?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if meta.file_type().is_symlink() {
                return Err(format!("{rel}: a template may not hold a symlink"));
            }
            if meta.is_dir() {
                stack.push(p);
                continue;
            }
            if meta.len() > super::recipe::MAX_PERSONA_BYTES as u64 {
                return Err(format!("{rel}: over {} bytes", super::recipe::MAX_PERSONA_BYTES));
            }
            let bytes = std::fs::read(&p).map_err(|e| format!("{rel}: {e}"))?;
            let text = String::from_utf8(bytes).map_err(|_| format!("{rel}: not UTF-8 text"))?;
            out.insert(rel, text);
        }
    }
    Ok(out)
}

/// Every library template version: `(id, version, result)`, sorted.
fn library_versions() -> Vec<(String, u32, PathBuf)> {
    let root = library_dir();
    let mut out = Vec::new();
    let Ok(ids) = std::fs::read_dir(&root) else {
        return out;
    };
    for id_ent in ids.flatten() {
        let id_dir = id_ent.path();
        let Some(id) = id_dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
        if id.starts_with('.') || !id_dir.is_dir() {
            continue;
        }
        let Ok(vers) = std::fs::read_dir(&id_dir) else { continue };
        for v_ent in vers.flatten() {
            let v_dir = v_ent.path();
            let n = v_dir
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix('v'))
                .and_then(|n| n.parse::<u32>().ok());
            if let Some(n) = n {
                out.push((id.clone(), n, v_dir));
            }
        }
    }
    out.sort();
    out
}

fn load_library(id: &str, version: u32, dir: &Path, reserved: &BTreeSet<String>) -> Result<Template, String> {
    let files = read_folder(dir)?;
    format::validate(files, Some(dir.to_path_buf()), &format::Expect { origin: Origin::Library, id, version: Some(version), reserved })
}

/// Library templates: the newest valid version of each id, plus what
/// failed to load.
pub fn library() -> (Vec<Template>, Vec<LoadProblem>) {
    let reserved = reserved_names();
    let mut newest: BTreeMap<String, Template> = BTreeMap::new();
    let mut problems = Vec::new();
    for (id, v, dir) in library_versions() {
        match load_library(&id, v, &dir, &reserved) {
            Ok(t) => {
                newest.insert(id, t);
            }
            Err(e) => problems.push(LoadProblem { dir: dir.to_string_lossy().into_owned(), error: e }),
        }
    }
    (newest.into_values().collect(), problems)
}

/// Every version of one library id (`show`).
pub fn library_history(id: &str) -> Vec<u32> {
    library_versions().into_iter().filter(|(i, _, _)| i == id).map(|(_, v, _)| v).collect()
}

fn unknown(id: &str) -> HireError {
    HireError::new(
        404,
        "unknown_template",
        format!("no agent template '{id}' (see: {CLI_NAME} agent template list --all)"),
    )
}

/// Resolve an id or alias: built-ins (ids, then aliases), then the newest
/// library version. A built-in that fails to load is an internal error,
/// never a silent miss.
pub fn resolve(id_or_alias: &str) -> Result<Template, HireError> {
    let want = id_or_alias.trim();
    if want.is_empty() {
        return Err(HireError::usage("missing template id"));
    }
    let mut by_alias = None;
    for t in builtins() {
        let t = t.map_err(HireError::internal)?;
        if t.meta.id == want {
            return Ok(t);
        }
        if by_alias.is_none() && t.meta.aliases.iter().any(|a| a == want) {
            by_alias = Some(t);
        }
    }
    if let Some(t) = by_alias {
        return Ok(t);
    }
    if !format::slug_ok(want, 40, false) {
        return Err(unknown(want));
    }
    let reserved = reserved_names();
    let newest = library_versions().into_iter().filter(|(i, _, _)| i == want).max_by_key(|(_, v, _)| *v);
    match newest {
        Some((id, v, dir)) => load_library(&id, v, &dir, &reserved)
            .map_err(|e| HireError::new(400, "bad_template", e)),
        None => Err(unknown(want)),
    }
}

/// The name a template goes by in what its agent and person read: the
/// wiki index line a hire or an upgrade writes, the upgrade's inbox note,
/// a permission card's words, and what the hire API shows (the hire's
/// template, the list and picker card, `show`). Only the name: the id
/// stays the template's. The server's own agent's template is shown
/// by the brand's name for that agent (`kessel` is ours: a partner's build
/// calls it something else), any other by its `name`.
pub(crate) fn shown_name(t: &Template) -> String {
    if t.origin == Origin::Builtin && t.meta.id == "kessel" {
        return server_agent_name();
    }
    t.meta.name.clone()
}

/// The server's own agent's name ([`crate::brand::SERVER_AGENT_NAME`]); a
/// test may stand in another brand's ([`SERVER_AGENT_FOR_TEST`]).
pub(crate) fn server_agent_name() -> String {
    #[cfg(test)]
    if let Some(n) = SERVER_AGENT_FOR_TEST.with(|c| c.borrow().clone()) {
        return n;
    }
    crate::brand::SERVER_AGENT_NAME.to_string()
}

#[cfg(test)]
thread_local! {
    /// Another brand's server agent name, for this test thread only.
    pub(crate) static SERVER_AGENT_FOR_TEST: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// `GET /cli/agent-templates`: built-ins first (General first), then the
/// library ("Yours"). `kind = "system"` only with `all`. Carries
/// `canSave: true` (the server has the save routes).
pub fn list_json(all: bool) -> Result<serde_json::Value, HireError> {
    let mut items = Vec::new();
    let mut builtin: Vec<Template> = Vec::new();
    for t in builtins() {
        builtin.push(t.map_err(HireError::internal)?);
    }
    builtin.sort_by_key(|t| (t.meta.id != "general", t.meta.kind == Kind::System, t.meta.name.clone()));
    let (lib, problems) = library();
    for t in builtin.iter().chain(lib.iter()) {
        if t.meta.kind == Kind::System && !all {
            continue;
        }
        items.push(t.summary_json());
    }
    // `canSave`: this daemon has the save, add and remove routes (T6), so
    // the app can offer Save as template. A static capability flag, not a
    // per-caller one: a caller who may not save still gets 403 from save.
    Ok(serde_json::json!({ "ok": true, "templates": items, "problems": problems, "canSave": true }))
}

/// `GET /cli/agent-templates/show`.
pub fn show_json(id: &str, with_files: bool) -> Result<serde_json::Value, HireError> {
    let t = resolve(id)?;
    let mut v = t.show_json(with_files);
    if t.origin == Origin::Library {
        v["versions"] = serde_json::json!(library_history(t.id()));
    }
    Ok(serde_json::json!({ "ok": true, "template": v }))
}

// ── who may use which ────────────────────────────────────────────────

/// An API key never hires a system template (`kessel`, `chief-of-staff`).
pub fn check_caller(t: &Template, caller: &HireCaller) -> Result<(), HireError> {
    if t.meta.kind == Kind::System && matches!(caller, HireCaller::ApiKey { .. }) {
        return Err(HireError::new(
            403,
            "system_template",
            format!("'{}' is a system template; an API key can't hire it", t.meta.id),
        ));
    }
    Ok(())
}

/// Agent sudo (0.47.1): an agent made from someone else's template is an
/// outside agent and starts fenced (no root until the owner turns its fence
/// off). A built-in template is K2's own; a library template is the
/// hirer's own only when they wrote it (`user:<login>`, the owner token's
/// `user:<its person>`, an agent's `agent:<handle>`). An API key has no
/// authorship: every library template is outside to it.
pub fn is_outside(t: &Template, caller: &HireCaller) -> bool {
    if t.origin == format::Origin::Builtin {
        return false;
    }
    let me = match caller {
        HireCaller::Owner => format!("user:{}", crate::person_name::sender_identity_now(crate::person_name::Sender::OwnerToken)),
        HireCaller::Login { username } => format!("user:{username}"),
        HireCaller::Agent { workspace_id } => {
            let db = crate::db::shared();
            let conn = db.lock();
            let h: String = conn
                .query_row("SELECT COALESCE(handle, '') FROM projects WHERE id = ?1", rusqlite::params![workspace_id], |r| r.get(0))
                .unwrap_or_default();
            format!("agent:{h}")
        }
        HireCaller::ApiKey { .. } => return true,
    };
    !t.meta.author.trim().eq_ignore_ascii_case(me.trim())
}

/// Is the hiring agent itself fenced (Steward S6)? An agent with no root
/// never makes one with root: its hires start fenced too. Anything but
/// `off`, an unreadable mode and a hirer whose workspace is gone count as
/// fenced. A person and an API key: `false` (their template decides).
pub fn hirer_fenced(caller: &HireCaller) -> bool {
    let HireCaller::Agent { workspace_id } = caller else { return false };
    let db = crate::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT isolation_mode FROM projects WHERE id = ?1", rusqlite::params![workspace_id], |r| r.get::<_, String>(0))
        .map_or(true, |m| m.trim() != "off")
}

/// Does a new workspace hired by `caller` (from `t`, if any) start fenced?
/// Someone else's template ([`is_outside`]) or a fenced hiring agent
/// ([`hirer_fenced`]). Only where the fence exists (Linux): elsewhere a
/// fenced agent could never start, and there is no root path to keep it
/// from.
pub fn starts_fenced(t: Option<&Template>, caller: &HireCaller) -> bool {
    cfg!(target_os = "linux") && (t.is_some_and(|t| is_outside(t, caller)) || hirer_fenced(caller))
}

/// Turn the new workspace `ws_id`'s folder fence on, before its first
/// session (the hire's launch comes after).
pub fn fence_new_workspace(ws_id: &str) -> Result<(), HireError> {
    let db = crate::db::shared();
    let conn = db.lock();
    let n = conn
        .execute("UPDATE projects SET isolation_mode = 'fence' WHERE id = ?1", rusqlite::params![ws_id])
        .map_err(|e| HireError::internal(format!("fence {ws_id}: {e}")))?;
    if n == 0 {
        return Err(HireError::internal(format!("fence {ws_id}: no such workspace")));
    }
    Ok(())
}

/// The hirer's display name: the `{{person}}` placeholder. Agents and API
/// keys hire for the server's owner.
pub fn person_for(caller: &HireCaller) -> String {
    let login = match caller {
        HireCaller::Login { username } => username.as_str(),
        _ => "owner",
    };
    let n = crate::person_name::load_effective(login).display_name;
    if n.trim().is_empty() { "your person".to_string() } else { n }
}

/// Check the hirer's params against the template's `[params]` and return
/// every placeholder's value: the declared params (empty when not given),
/// plus `person` (given, or the hirer's name). `name` is filled at apply.
pub fn bind_params(t: &Template, given: &BTreeMap<String, String>, caller: &HireCaller) -> Result<BTreeMap<String, String>, HireError> {
    let declared: Vec<&String> = t.meta.params.keys().collect();
    let takes = || {
        if declared.is_empty() {
            "it takes no params".to_string()
        } else {
            format!("it takes: {}", declared.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))
        }
    };
    let mut out = BTreeMap::new();
    for (k, v) in given {
        let bad_text = v.chars().any(|c| c.is_control() && c != '\n');
        match k.as_str() {
            "person" => {
                if v.trim().is_empty() || v.chars().count() > 80 || v.contains('\n') || bad_text {
                    return Err(HireError::usage("param person: 1–80 characters, one line"));
                }
            }
            "name" => return Err(HireError::usage("the agent's name is --name (the `name` field), not a param")),
            _ => {
                let Some(spec) = t.meta.params.get(k) else {
                    return Err(HireError::usage(format!("template '{}' has no param '{k}'; {}", t.meta.id, takes())));
                };
                if v.chars().count() > spec.max || bad_text {
                    return Err(HireError::usage(format!("param {k}: at most {} characters, no control characters", spec.max)));
                }
            }
        }
        out.insert(k.clone(), v.trim().to_string());
    }
    for (k, spec) in &t.meta.params {
        let have = out.get(k).is_some_and(|v| !v.is_empty());
        if spec.required && !have {
            return Err(HireError::usage(format!("template '{}' needs param {k} ({})", t.meta.id, spec.label)));
        }
        out.entry(k.clone()).or_default();
    }
    out.entry("person".to_string()).or_insert_with(|| person_for(caller));
    Ok(out)
}

/// Check the hirer's answers against the template's `[[questions]]`: every
/// id must be one of them (the refusal names the valid ids), every answer
/// non-empty, at most [`format::MAX_ANSWER_CHARS`], with no control
/// characters but newlines. Returns them trimmed.
pub fn bind_answers(t: &Template, given: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, HireError> {
    let ids: Vec<&str> = t.meta.questions.iter().map(|q| q.id.as_str()).collect();
    let mut out = BTreeMap::new();
    for (k, v) in given {
        let k = k.trim();
        if !ids.contains(&k) {
            let valid = if ids.is_empty() {
                "it asks no questions".to_string()
            } else {
                format!("its question ids: {}", ids.join(", "))
            };
            return Err(HireError::usage(format!(
                "template '{}' has no question '{k}'; {valid} (see: {CLI_NAME} agent template show {})",
                t.meta.id, t.meta.id
            )));
        }
        let v = v.replace("\r\n", "\n");
        let v = v.trim();
        if v.is_empty() {
            return Err(HireError::usage(format!(
                "answer {k} is empty; leave out a question you can't answer (the agent asks its person)"
            )));
        }
        if v.chars().count() > format::MAX_ANSWER_CHARS || v.chars().any(|c| c.is_control() && c != '\n') {
            return Err(HireError::usage(format!(
                "answer {k}: at most {} characters, no control characters",
                format::MAX_ANSWER_CHARS
            )));
        }
        out.insert(k.to_string(), v.to_string());
    }
    Ok(out)
}

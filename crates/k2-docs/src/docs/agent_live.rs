//! Agent live docs (0.47.2, `.k2/prds/prd-agent-live-docs-v1.md`): an agent
//! makes a doc, opens it in its person's app while it works, and looks at
//! what it built.
//!
//! | Route | Method | Who | What |
//! |---|---|---|---|
//! | `/cli/docs/new` | POST | edit right on the new path | create the file (its core's [`super::core_hooks`] `empty_doc`, else 0 bytes) and open its live doc, or neither |
//! | `/cli/docs/open-for` | POST | read right; an agent for its own person only | a background tab in that person's app (`open_doc`, never focus) and a Thread line with the file link |
//! | `/cli/docs/render` | GET | read right | the current version drawn by the core's `render` hook: `{format, bytesB64, region, as, version}` |
//!
//! **Own workspace only, for agents.** An agent's `workspace` is pinned on
//! the server from the query **and** the body, each on its own: either one
//! naming another workspace is `403 other_workspace`, and so is a path
//! (absolute) that lands in another workspace. A share doesn't widen these
//! three verbs. People call them on any workspace their rights reach.
//!
//! **Its own person** (v1): the server's owner person, the owner token and
//! the logins the owner linked (person key `owner`). `--for owner` opens at
//! once; any other person is `403 doc_open_for_other_person`, which the
//! permission wrapper turns into a `docs.open-for` card. A per-workspace
//! person is a follow-up.
//!
//! **`--as <person>`** renders the region that person's tab publishes in
//! presence (`/cli/docs/view` with `region`, kept by the kit's roster):
//! their `region`, else their view address, else their text view as
//! `lines:<first>-<last>`. Someone who isn't in the doc is `404 not_viewing`;
//! someone in it who publishes no region is `409 no_region`. Only on a doc
//! in the agent's own workspace.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use k2_core::brand::CLI_NAME;
use k2_mpc_base::session::{RosterEntry, SessionError, Stay};
use k2_mpc_base::tools::exit;

use super::caller::{refusal, DocCaller};
use super::core_hooks::{self, EmptyDocOpts, HookError, RenderFormat, RenderOpts, Rendered};
use super::host::PERSON_PREFIX;
use super::routes::{self, Call, Input};
use super::target::{self, Target};
use k2_daemon_ctx::CliResponse;

/// `POST /cli/docs/new`.
pub const NEW: &str = "/cli/docs/new";
/// `POST /cli/docs/open-for`.
pub const OPEN_FOR: &str = "/cli/docs/open-for";
/// `GET /cli/docs/render`.
pub const RENDER: &str = "/cli/docs/render";

/// The routes this module answers.
pub const ROUTES: &[&str] = &[NEW, OPEN_FOR, RENDER];

/// The refusal an agent gets for a workspace that isn't its own.
pub const OTHER_WORKSPACE: &str = "other_workspace";
/// The refusal (and card wall) for opening a doc in another person's app.
pub const OTHER_PERSON: &str = "doc_open_for_other_person";

/// The person key an agent's own person has (v1: the server's owner).
pub const OWN_PERSON: &str = k2_core::notify_prefs::OWNER;

/// Whether `path` is one of this module's POST routes.
pub fn is_post(path: &str) -> bool {
    matches!(path, NEW | OPEN_FOR)
}

/// The entry, after the docs handler's method guard and body parse.
pub(super) fn handle(path: &str, caller: &DocCaller, params: &HashMap<String, String>, input: &Input<'_>) -> CliResponse {
    if let Err(r) = pin_own(caller, params, &input.body) {
        return r;
    }
    match path {
        NEW => new_doc(caller, input),
        OPEN_FOR => open_for(caller, input),
        RENDER => render(caller, input),
        _ => CliResponse::not_found(),
    }
}

fn forbidden(code: &str, hint: impl Into<String>) -> CliResponse {
    routes::with_exit(refusal("403 Forbidden", code, hint), exit::REFUSED)
}

fn other_workspace(named: &str) -> CliResponse {
    forbidden(
        OTHER_WORKSPACE,
        format!("'{named}' isn't your workspace: an agent makes, opens and views live docs in its own workspace only"),
    )
}

/// An agent's workspace, pinned from the query and the body on their own
/// (the body would otherwise win over the query): each one, when present,
/// must name the agent's own workspace. People aren't pinned.
fn pin_own(caller: &DocCaller, params: &HashMap<String, String>, body: &Value) -> Result<(), CliResponse> {
    let DocCaller::Agent { project_id, .. } = caller else { return Ok(()) };
    let from_body = match body.get("workspace") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(routes::bad("workspace must be a string")),
    };
    for named in [params.get("workspace").cloned(), from_body].into_iter().flatten() {
        let named = named.trim();
        if named.is_empty() {
            continue;
        }
        if named == project_id {
            continue;
        }
        match target::workspace_root(named) {
            Ok((id, _)) if &id == project_id => {}
            // Another workspace, or one that doesn't exist: the same
            // refusal, so an agent can't probe other workspaces' names.
            _ => return Err(other_workspace(named)),
        }
    }
    Ok(())
}

/// A resolved target an agent may use: in its own workspace.
fn own_target(caller: &DocCaller, t: &Target) -> Result<(), CliResponse> {
    match caller {
        DocCaller::Agent { project_id, .. } if &t.project_id != project_id => Err(other_workspace(&t.root.to_string_lossy())),
        _ => Ok(()),
    }
}

fn target_or(input: &Input<'_>, caller: &DocCaller) -> Result<Target, CliResponse> {
    // Another workspace's file is refused before the disk is
    // read: an absolute path, or a relative one into a nested
    // workspace, said from the request alone; `resolve`'s backstop takes a
    // spelling the request can't place.
    if let DocCaller::Agent { project_id, .. } = caller {
        let path = input.str("path").unwrap_or_default();
        if super::cross_gate::owner_without_disk(project_id, input.str("workspace").as_deref(), &path).is_some_and(|o| &o != project_id) {
            return Err(other_workspace(path.trim()));
        }
    }
    let path = input.str("path").unwrap_or_default();
    let ws = input.str("workspace");
    match caller {
        // Own workspace only, before the file is read: a
        // spelling the request can't place (a symlinked prefix) is refused
        // as another workspace's once placed, existing or not.
        DocCaller::Agent { project_id, .. } => target::resolve_own(ws.as_deref(), &path, project_id).map_err(|r| {
            if r.code == target::OTHER_WORKSPACE {
                other_workspace(path.trim())
            } else {
                refusal(r.status, r.code, r.message)
            }
        }),
        DocCaller::Person { .. } => target::resolve(ws.as_deref(), &path, None).map_err(|r| refusal(r.status, r.code, r.message)),
    }
}

fn runtime() -> Result<Arc<super::Runtime>, CliResponse> {
    super::runtime().map_err(|u| refusal("503 Service Unavailable", "docs_unavailable", u.message()))
}

fn rights(caller: &DocCaller, t: &Target, input: &Input<'_>) -> Result<super::host::DocRights, CliResponse> {
    let rt = runtime()?;
    let store = rt.store();
    routes::rights_or_refusal(caller, t, input.str("workspace").as_deref(), store.as_deref())
}

// ── doc new ─────────────────────────────────────────────────────────────

/// `--type`: an extension, any case, with or without its dot.
fn type_of(input: &Input<'_>) -> Result<Option<String>, CliResponse> {
    let Some(t) = input.str("type").map(|t| t.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if !t.bytes().all(|b| b.is_ascii_alphanumeric()) || t.len() > 16 {
        return Err(routes::bad(format!("--type takes a file type like dxf or md, not {t:?}")));
    }
    Ok(Some(t))
}

/// `options`: a JSON object of strings (`--opt k=v`).
fn options_of(body: &Value) -> Result<BTreeMap<String, String>, CliResponse> {
    match body.get("options") {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| match v {
                Value::String(s) if !k.trim().is_empty() => Ok((k.trim().to_string(), s.clone())),
                _ => Err(routes::bad("options is an object of strings: --opt key=value")),
            })
            .collect(),
        Some(_) => Err(routes::bad("options is an object of strings: --opt key=value")),
    }
}

pub(super) fn hook_refusal(e: HookError, what: &str) -> CliResponse {
    match e {
        HookError::Unsupported => routes::with_exit(refusal("422 Unprocessable Entity", "no_hook", format!("this core has no {what}")), exit::NOT_FOUND),
        HookError::Bad { code, message } => routes::with_exit(refusal("400 Bad Request", &code, message), exit::USAGE),
        HookError::Unreadable { message } => routes::with_exit(refusal("422 Unprocessable Entity", "unreadable", message), exit::NOT_FOUND),
        HookError::UnsupportedFile { message } => routes::with_exit(refusal("422 Unprocessable Entity", "unsupported", message), exit::NOT_FOUND),
    }
}

/// The new file's workspace-relative path and its workspace, before it
/// exists: the jail of a write (the parent inside the root, no `..`, no
/// symlinked leaf).
fn new_path(caller: &DocCaller, input: &Input<'_>, raw: &str) -> Result<(String, PathBuf, String), CliResponse> {
    let ws = input.str("workspace").map(|w| w.trim().to_string()).filter(|w| !w.is_empty());
    let (id, root) = match (&ws, caller.default_workspace()) {
        (Some(w), _) => target::workspace_root(w).map_err(|r| refusal(r.status, r.code, r.message))?,
        (None, Some(own)) => target::workspace_of_id(own).map_err(|r| refusal(r.status, r.code, r.message))?,
        (None, None) if Path::new(raw).is_absolute() => {
            let parent = Path::new(raw).parent().unwrap_or(Path::new("/"));
            let parent = dunce::canonicalize(parent).map_err(|_| refusal("404 Not Found", "folder_not_found", format!("no folder {}", parent.display())))?;
            let (id, root) = target::workspace_holding(&parent).map_err(|r| refusal(r.status, r.code, r.message))?;
            (id, root.to_string_lossy().into_owned())
        }
        (None, None) => return Err(routes::bad("name the workspace (workspace=<name>) or give an absolute path")),
    };
    let root = dunce::canonicalize(&root).map_err(|e| refusal("404 Not Found", "workspace_not_found", format!("workspace root unavailable: {e}")))?;
    let rel = if Path::new(raw).is_absolute() {
        let parent = Path::new(raw).parent().unwrap_or(Path::new("/"));
        let parent = dunce::canonicalize(parent).map_err(|_| refusal("404 Not Found", "folder_not_found", format!("no folder {}", parent.display())))?;
        let under = parent.strip_prefix(&root).map_err(|_| other_workspace(raw))?;
        let name = Path::new(raw).file_name().ok_or_else(|| routes::bad("the path names no file"))?;
        under.join(name).to_string_lossy().replace('\\', "/")
    } else {
        raw.trim().trim_start_matches("./").to_string()
    };
    let abs = crate::path_jail::jail_rel_path(&root.to_string_lossy(), &rel, true).map_err(|e| {
        if e.contains("escapes") || e.contains("..") {
            routes::with_exit(refusal("400 Bad Request", "path_escapes", e), exit::USAGE)
        } else {
            routes::bad(e)
        }
    })?;
    if !abs.parent().is_some_and(Path::is_dir) {
        return Err(routes::with_exit(
            refusal("404 Not Found", "folder_not_found", format!("no folder for {rel}: make the folder first")),
            exit::NOT_FOUND,
        ));
    }
    // A folder in a workspace nested inside this one is that workspace's: the
    // new file is its file (an agent of the outer one is refused as for any
    // other workspace, before anything is written).
    let parent = abs.parent().and_then(|p| dunce::canonicalize(p).ok()).unwrap_or_else(|| root.clone());
    if let Some((inner, inner_root)) = target::nested_owner(&root, &parent) {
        let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let under = parent.strip_prefix(&inner_root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let rel = if under.is_empty() { name } else { format!("{under}/{name}") };
        let abs = inner_root.join(&rel);
        return Ok((rel, abs, inner));
    }
    Ok((rel, abs, id))
}

fn new_doc(caller: &DocCaller, input: &Input<'_>) -> CliResponse {
    let raw = input.str("path").unwrap_or_default();
    if raw.trim().is_empty() {
        return routes::bad(format!("path is required: {CLI_NAME} doc new <file> [--type dxf]"));
    }
    let ty = match type_of(input) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let mut raw = raw.trim().to_string();
    let ext = core_hooks::ext_of(&raw);
    match (&ty, ext.is_empty()) {
        (Some(t), true) => raw = format!("{raw}.{t}"),
        (Some(t), false) if &ext != t => {
            return routes::bad(format!("{raw} ends .{ext} but --type is {t}: drop the extension or the --type"));
        }
        _ => {}
    }
    let options = match options_of(&input.body) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let (rel, abs, project_id) = match new_path(caller, input, &raw) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if let DocCaller::Agent { project_id: own, .. } = caller {
        if own != &project_id {
            return other_workspace(&raw);
        }
    }
    if std::fs::symlink_metadata(&abs).is_ok() {
        return routes::with_exit(refusal("409 Conflict", "exists", format!("{rel} already exists: open it ({CLI_NAME} doc open {rel})")), exit::REFUSED);
    }
    if target::is_board_file(&rel) {
        return routes::bad(format!("{rel} is a Board file: make it with {CLI_NAME} board new"));
    }
    // The core first: a file whose core is off is never made (MC-4).
    let core = super::cores::core_now(&rel);
    if !super::cores::is_on(core) {
        return super::cores::core_off(core, &rel);
    }
    let ws_root = match target::workspace_of_id(&project_id) {
        Ok((_, r)) => dunce::canonicalize(r).unwrap_or_default(),
        Err(r) => return refusal(r.status, r.code, r.message),
    };
    // The edit right on the path, before anything is written.
    let pre = Target { project_id: project_id.clone(), root: ws_root, rel: rel.clone(), abs: abs.clone(), tier: target::tier_now(&rel) };
    match rights(caller, &pre, input) {
        Ok(r) if r.edit => {}
        Ok(_) => return forbidden("edit_forbidden", format!("you may read in this workspace but not make {rel}")),
        Err(r) => return r,
    }
    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
    let hook = core_hooks::for_path(&rel);
    // The type's hooks belong to a core that is off (a `.dxf` while the CAD
    // core is off): refused like any file of an off core, never a plain file
    // in its place (the `docs.core-on` card asks to turn it on).
    if let Some(h) = hook {
        if !super::cores::is_on(h.core()) {
            return super::cores::core_off(h.core(), &rel);
        }
    }
    let bytes = match hook {
        Some(h) => match h.empty_doc(&EmptyDocOpts { ext: core_hooks::ext_of(&rel), name, options: options.clone() }) {
            Ok(b) => b,
            Err(e) => return hook_refusal(e, "empty_doc hook"),
        },
        None if !options.is_empty() => return routes::bad(format!(".{} files take no --opt (no core makes them)", core_hooks::ext_of(&rel))),
        None => Vec::new(),
    };
    if bytes.len() as u64 > super::blob_max_bytes() {
        return refusal("422 Unprocessable Entity", "too_large", "the core's empty doc is over the docs cap");
    }
    // Made only if absent; removed again if the doc can't be opened.
    let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&abs).and_then(|mut f| {
        f.write_all(&bytes)?;
        f.sync_all()
    });
    if let Err(e) = made {
        return match e.kind() {
            std::io::ErrorKind::AlreadyExists => routes::with_exit(refusal("409 Conflict", "exists", format!("{rel} already exists")), exit::REFUSED),
            _ => refusal("500 Internal Server Error", "disk_error", format!("couldn't make {rel}: {e}")),
        };
    }
    super::carry::made_new(&abs);
    match open_new(caller, input, &project_id, &rel) {
        Ok((t, version)) => routes::ok(json!({
            "path": t.rel,
            "abs": t.abs.to_string_lossy(),
            "workspace": t.root.to_string_lossy(),
            "core": super::cores::core_for(&t),
            "tier": if t.tier == target::Tier::Blob { 0 } else { 1 },
            "bytes": bytes.len(),
            "fromHook": hook.is_some(),
            "version": version,
        })),
        Err(r) => {
            let _ = std::fs::remove_file(&abs);
            r
        }
    }
}

/// The new file as a target (the deny list applies) and its live doc
/// opened, at the version it opened with.
fn open_new(caller: &DocCaller, input: &Input<'_>, project_id: &str, rel: &str) -> Result<(Target, u64), CliResponse> {
    let t = target::resolve(None, rel, Some(project_id)).map_err(|r| refusal(r.status, r.code, r.message))?;
    own_target(caller, &t)?;
    super::cores::gate(&t)?;
    let rt = runtime()?;
    let rights = rights(caller, &t, input)?;
    let call = Call { caller, on_behalf: None, target: &t, input, rights, turn: super::turn::current(caller) };
    let version = current(&rt, &call)?.0;
    Ok((t, version))
}

// ── reading the current version ─────────────────────────────────────────

/// A doc's session, either tier.
enum Opened {
    Text(Arc<k2_mpc_base::session::Session>),
    Blob(Arc<k2_mpc_base::session::BlobSession>),
}

fn opened(rt: &Arc<super::Runtime>, t: &Target) -> Result<Opened, CliResponse> {
    if t.tier == target::Tier::Blob {
        return super::tier0::open(rt, t).map(Opened::Blob);
    }
    match routes::open(rt, t) {
        Ok(s) => Ok(Opened::Text(s)),
        // A text file its pack declined, or stored as a tier-0 doc: tier 0.
        Err(routes::OpenError::Session(SessionError::Declined(_))) => super::tier0::open(rt, t).map(Opened::Blob),
        Err(routes::OpenError::Session(SessionError::PackMismatch { stored, .. })) if stored == k2_mpc_base::store::BLOB_DOC_PACK => {
            super::tier0::open(rt, t).map(Opened::Blob)
        }
        Err(e) => Err(e.into_response()),
    }
}

/// The doc's current version and its bytes (a text doc written back first).
fn current(rt: &Arc<super::Runtime>, c: &Call) -> Result<(u64, Vec<u8>), CliResponse> {
    let t = c.target;
    match opened(rt, t)? {
        Opened::Blob(s) => {
            s.check_disk().map_err(|e| routes::session_error(&e))?;
            let st = s.status().map_err(|e| routes::session_error(&e))?;
            let unavailable = || refusal("503 Service Unavailable", "docs_unavailable", "the docs store isn't open");
            let store = rt.store().ok_or_else(unavailable)?;
            let blobs = rt.blobs().ok_or_else(unavailable)?;
            let key = t.key();
            let id = store
                .find(&key)
                .map_err(|e| routes::session_error(&SessionError::Store(e)))?
                .ok_or_else(|| refusal("404 Not Found", "doc_not_found", format!("{} isn't a doc yet", t.rel)))?;
            let bytes = blobs
                .read_to_vec_of(&key.space, id, &st.current.blob, core_hooks::RENDER_BUDGET)
                .map_err(|e| routes::session_error(&SessionError::Blob(e)))?;
            Ok((st.version, bytes))
        }
        Opened::Text(s) => {
            let j = super::person_writer::join_once(&s, c.caller.participant(None), Stay::UntilIdle).map_err(|e| routes::session_error(&e))?;
            s.flush(j.conn).map_err(|e| routes::session_error(&e))?;
            let bytes = std::fs::read(&t.abs).map_err(|e| refusal("500 Internal Server Error", "disk_error", format!("couldn't read {}: {e}", t.rel)))?;
            Ok((j.version, bytes))
        }
    }
}

/// The roster of the doc, as the caller sees it (joining it).
fn roster(rt: &Arc<super::Runtime>, c: &Call) -> Result<Vec<RosterEntry>, CliResponse> {
    let e = |e: SessionError| routes::session_error(&e);
    match opened(rt, c.target)? {
        Opened::Blob(s) => {
            let j = super::tier0::join(&s, c, Stay::UntilIdle).map_err(e)?;
            s.roster(j.conn).map_err(e)
        }
        Opened::Text(s) => {
            let j = super::person_writer::join_once(&s, c.caller.participant(None), Stay::UntilIdle).map_err(e)?;
            s.roster(j.conn).map_err(e)
        }
    }
}

/// A person by login (or `owner`, or `person:<key>`): their person key.
fn person_key(named: &str) -> Result<String, CliResponse> {
    let login = named.trim();
    let login = login.strip_prefix(PERSON_PREFIX).unwrap_or(login);
    if login.is_empty() {
        return Err(routes::bad("name a person (a login, or owner)"));
    }
    let key = k2_core::notify_prefs::People::load().map(|p| p.person_key(login)).unwrap_or_else(|_| login.to_ascii_lowercase());
    if super::host::person_exists(&key) {
        Ok(key)
    } else {
        Err(routes::with_exit(refusal("404 Not Found", "person_not_found", format!("no person '{named}' on this server")), exit::NOT_FOUND))
    }
}

/// The region a roster entry shows: its region, its view address, or its
/// text view as `lines:<first>-<last>`.
pub fn region_of(e: &RosterEntry) -> Option<String> {
    e.region
        .clone()
        .filter(|r| !r.trim().is_empty())
        .or_else(|| e.view_address.clone().filter(|a| !a.trim().is_empty()))
        .or_else(|| e.view.as_ref().map(|v| format!("lines:{}-{}", v.first, v.last)))
}

// ── doc open --for ──────────────────────────────────────────────────────

fn open_for(caller: &DocCaller, input: &Input<'_>) -> CliResponse {
    let Some(named) = input.str("for").filter(|f| !f.trim().is_empty()) else {
        return routes::bad(format!("name the person: {CLI_NAME} doc open <file> --for <person>"));
    };
    let key = match person_key(&named) {
        Ok(k) => k,
        Err(r) => return r,
    };
    let t = match target_or(input, caller) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = own_target(caller, &t) {
        return r;
    }
    if let Err(r) = super::cores::gate(&t) {
        return r;
    }
    match rights(caller, &t, input) {
        Ok(_) => {}
        Err(r) => return r,
    }
    // Who may open a tab in whose app: an agent for its own person; the
    // owner for anyone; a login for itself.
    let allowed = match caller {
        DocCaller::Agent { .. } => key == OWN_PERSON,
        DocCaller::Person { key: me, .. } => me == OWN_PERSON || me == &key,
    };
    if !allowed {
        let ws = workspace_name(&t.project_id);
        return CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: json!({
                "ok": false,
                "error": {
                    "code": OTHER_PERSON,
                    "hint": format!("{named} isn't your person: opening a tab in their app needs their go (a permission card)"),
                    "person": key,
                    "path": t.rel,
                    "workspace": ws,
                    "exit": exit::REFUSED,
                },
            })
            .to_string(),
        };
    }
    open_tab_for(caller, &t, &key)
}

/// The tab and the Thread line (also the `docs.open-for` card's apply).
pub fn open_tab_for(caller: &DocCaller, t: &Target, person: &str) -> CliResponse {
    let by = caller.pid();
    let by_name = caller.participant(None).name;
    let workspace = t.root.to_string_lossy().into_owned();
    crate::events::emit(crate::events::DocsEvent::OpenDoc {
        person: person.to_string(),
        project_id: t.project_id.clone(),
        workspace: workspace.clone(),
        rel: t.rel.clone(),
        by: by.clone(),
        by_name: by_name.clone(),
        focus: false,
    });
    let who = if person == OWN_PERSON { "you".to_string() } else { person.to_string() };
    let line = format!("{by_name} opened `{}` for {who}. It's a live doc: watch it change, and edit it with them.", t.rel);
    let thread = crate::host_bridge::host().post_workspace_note(&workspace, &line, "docs", k2_core::overlay::SystemNotice::info("docs.opened_for"));
    if let Err(e) = &thread {
        k2_core::log_debug!("[docs] open-for {}: the Thread line wasn't posted: {e}", t.rel);
    }
    routes::ok(json!({
        "opened": true,
        "for": person,
        "path": t.rel,
        "workspace": workspace,
        "focus": false,
        "threadLine": thread.is_ok(),
    }))
}

fn workspace_name(project_id: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::Project::get(&conn, project_id).map(|p| if p.handle.is_empty() { p.name } else { p.handle }).unwrap_or_else(|_| project_id.to_string())
}

// ── doc view --out ──────────────────────────────────────────────────────

fn render(caller: &DocCaller, input: &Input<'_>) -> CliResponse {
    let format = match input.str("format").as_deref().map(RenderFormat::parse) {
        Some(Some(f)) => f,
        None => RenderFormat::Png,
        Some(None) => return routes::bad("format is png or svg (from --out's extension)"),
    };
    let max_px = match input.u64("maxPx") {
        Ok(None) => core_hooks::DEFAULT_MAX_PX,
        Ok(Some(n)) if (16..=u64::from(core_hooks::MAX_PX)).contains(&n) => n as u32,
        Ok(Some(_)) => return routes::bad(format!("--max-px is 16 to {}", core_hooks::MAX_PX)),
        Err(r) => return r,
    };
    let layers: Vec<String> =
        input.str("layers").unwrap_or_default().split(',').map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    let region_arg = input.str("region").map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    let as_person = input.str("as").map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    if region_arg.is_some() && as_person.is_some() {
        return routes::bad("--region or --as, not both: --as renders that person's region");
    }
    let t = match target_or(input, caller) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = own_target(caller, &t) {
        return r;
    }
    if let Err(r) = super::cores::gate(&t) {
        return r;
    }
    let Some(hook) = core_hooks::for_path(&t.rel).filter(|h| h.renders()) else {
        let have = core_hooks::rendered_types();
        let have = if have.is_empty() { "none yet".to_string() } else { have.join(", ") };
        return CliResponse {
            status: "422 Unprocessable Entity",
            content_type: "application/json",
            body: json!({
                "ok": false,
                "error": {
                    "code": "no_renderer",
                    "hint": format!("{} has no renderer: no core draws .{} files ({CLI_NAME} doc view --out draws: {have}). Read it with {CLI_NAME} doc cat", t.rel, core_hooks::ext_of(&t.rel)),
                    "rendered": core_hooks::rendered_types(),
                    "exit": exit::NOT_FOUND,
                },
            })
            .to_string(),
        };
    };
    if !super::cores::is_on(hook.core()) {
        return super::cores::core_off(hook.core(), &t.rel);
    }
    if !hook.render_formats().contains(&format) {
        return format_refusal(&t.rel, hook.render_formats(), format);
    }
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(r) => return r,
    };
    let rights = match rights(caller, &t, input) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let call = Call { caller, on_behalf: None, target: &t, input, rights, turn: super::turn::current(caller) };
    // `--as`: the region that person's tab publishes.
    let region = match &as_person {
        None => region_arg.clone(),
        Some(named) => {
            let key = match person_key(named) {
                Ok(k) => k,
                Err(r) => return r,
            };
            let pid = format!("{PERSON_PREFIX}{key}");
            let roster = match roster(&rt, &call) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let Some(entry) = roster.iter().find(|e| e.participant.pid == pid) else {
                return routes::with_exit(
                    refusal("404 Not Found", "not_viewing", format!("{named} doesn't have {} open now ({CLI_NAME} doc who {})", t.rel, t.rel)),
                    exit::NOT_FOUND,
                );
            };
            match region_of(entry) {
                Some(r) => Some(r),
                None => {
                    return routes::with_exit(
                        refusal(
                            "409 Conflict",
                            "no_region",
                            format!("{named} has {} open but their app publishes no region yet (an older app, or a tab that isn't showing)", t.rel),
                        ),
                        exit::REFUSED,
                    );
                }
            }
        }
    };
    let (version, bytes) = match current(&rt, &call) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let opts = RenderOpts { format, region: region.clone(), layers: layers.clone(), max_px, version };
    let out = match hook.render(&bytes, &opts) {
        Ok(o) => o,
        // A format the core can't draw after all: the same plain words.
        Err(HookError::Unsupported) => {
            let others: Vec<RenderFormat> = hook.render_formats().iter().copied().filter(|f| *f != format).collect();
            if others.is_empty() {
                return hook_refusal(HookError::Unsupported, "renderer");
            }
            return format_refusal(&t.rel, &others, format);
        }
        Err(e) => return hook_refusal(e, "renderer"),
    };
    if let Err(why) = core_hooks::check_rendered(&out) {
        return refusal("500 Internal Server Error", "bad_render", why);
    }
    let (fmt, data) = match out {
        Rendered::Png(b) => (RenderFormat::Png, b),
        Rendered::Svg(s) => (RenderFormat::Svg, s.into_bytes()),
    };
    if fmt != format {
        return refusal("500 Internal Server Error", "bad_render", format!("asked for {} and the core drew {}", format.as_str(), fmt.as_str()));
    }
    routes::ok(json!({
        "path": t.rel,
        "version": version,
        "format": fmt.as_str(),
        "region": region,
        "as": as_person,
        "layers": layers,
        "bytes": data.len(),
        "bytesB64": routes::b64(&data),
    }))
}

/// `422 render_format_unsupported` (exit 4): the file type draws in other
/// formats for now ("part.sldprt renders as SVG for now, not PNG").
fn format_refusal(rel: &str, formats: &[RenderFormat], asked: RenderFormat) -> CliResponse {
    let names: Vec<String> = formats.iter().map(|f| f.as_str().to_ascii_uppercase()).collect();
    let first = formats.first().map_or("svg", |f| f.as_str());
    CliResponse {
        status: "422 Unprocessable Entity",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": {
                "code": "render_format_unsupported",
                "hint": format!(
                    "{rel} renders as {} for now, not {}: {CLI_NAME} doc view {rel} --out view.{first}",
                    names.join(" or "),
                    asked.as_str().to_ascii_uppercase()
                ),
                "formats": formats.iter().map(|f| f.as_str()).collect::<Vec<_>>(),
                "exit": exit::NOT_FOUND,
            },
        })
        .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_and_open_for_are_posts() {
        assert!(is_post(NEW) && is_post(OPEN_FOR));
        assert!(!is_post(RENDER), "render is a read");
    }

    #[test]
    fn a_person_is_never_pinned() {
        let p = super::super::caller::owner();
        let params: HashMap<String, String> = [("workspace".to_string(), "anything".to_string())].into();
        assert!(pin_own(&p, &params, &json!({"workspace": "else"})).is_ok());
    }

    #[test]
    fn an_agent_is_pinned_from_the_query_and_the_body_each() {
        let a = DocCaller::Agent { project_id: "no-such-own".into(), session: None };
        let q: HashMap<String, String> = [("workspace".to_string(), "somewhere-else".to_string())].into();
        let r = pin_own(&a, &q, &json!({})).expect_err("the query names another workspace");
        assert!(r.status.starts_with("403"), "{}", r.body);
        assert!(r.body.contains(OTHER_WORKSPACE), "{}", r.body);
        let r = pin_own(&a, &HashMap::new(), &json!({"workspace": "somewhere-else"})).expect_err("the body names another");
        assert!(r.status.starts_with("403"), "{}", r.body);
        assert!(pin_own(&a, &HashMap::new(), &json!({})).is_ok(), "no workspace named: the agent's own");
        assert!(pin_own(&a, &HashMap::new(), &json!({"workspace": 3})).is_err(), "not a string");
    }
}

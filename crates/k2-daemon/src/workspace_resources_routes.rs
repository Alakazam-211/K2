//! `/cli/workspace/resources*` — daemon-owned workspace resource list.
//!
//! GET list; POST add/remove. Mutating routes are POST-only (GET twins 405).
//! `workspace` is name | path | UUID via [`crate::workspace_msg::resolve_workspace`].
//!
//! Who may call (0.47.0, Rosson 2026-12-04: managing its own resources is
//! part of an agent's basics):
//!
//! | Credential | Reach |
//! |---|---|
//! | owner token, a Connect login (Member+) | any workspace ([`dispatch`], [`dispatch_post`]) |
//! | an agent's passport, a K2 shell tab's | its OWN workspace only ([`handle_passport`]); none named is its own; another is 403 `own_workspace_only` |
//! | an App pass (`k2skn_`) | the room jail and caps (`handle_*_gated`) |
//!
//! Every add, whoever asks, goes through the same fence
//! ([`workspace_resources::confine_path`]: an existing file under the
//! workspace's root or one of its worktrees, symlinks and `..` resolved).

use std::collections::HashMap;
use std::path::Path;

use k2_core::skin::SkinPass;
use k2_core::workspace_resources::{self, ResourceError};

use crate::cli::str_param;
use crate::cli_response::CliResponse;
use crate::fs_routes::{resolve_skin_workspace, PathNeed};
use crate::workspace_routes::workspace_not_found_response;

fn error_response(status: &'static str, code: &str, hint: impl std::fmt::Display) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": code, "hint": hint.to_string() },
        })
        .to_string(),
    }
}

fn resource_error(e: ResourceError) -> CliResponse {
    match &e {
        ResourceError::NotFound => error_response("404 Not Found", e.code(), e.to_string()),
        ResourceError::Db(_) => CliResponse::internal_error(e.to_string()),
        ResourceError::PathEscape(_) | ResourceError::NotAFile(_) => {
            error_response("400 Bad Request", e.code(), e.to_string())
        }
    }
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// A list row's read-time state ([`workspace_resources::pinned_now_in`]):
/// `missing` unless it is a file inside the workspace now, and an escaped
/// pin (a link out of the workspace since it was pinned) also carries
/// `"error": "path_escape"`, so no client opens it. Its target is never
/// reported. Every list of pinned rows marks its rows here.
pub(crate) fn mark_pinned_now(doc: &mut serde_json::Value, now: &workspace_resources::PinnedNow) {
    use workspace_resources::PinnedNow;
    doc["missing"] = serde_json::Value::Bool(!matches!(now, PinnedNow::Ok(_)));
    if *now == PinnedNow::Escaped {
        doc["error"] = serde_json::Value::String(PinnedNow::ESCAPED_CODE.to_string());
    }
}

fn emit_changed(workspace_id: &str) {
    let _ = crate::session_events::emit(crate::session_events::SessionEvent::WorkspaceResourcesChanged {
        workspace_id: workspace_id.to_string(),
    });
}

fn resolve_project_id(token: &str) -> Result<(String, String), CliResponse> {
    let Some(path) = crate::workspace_msg::resolve_workspace(token) else {
        return Err(workspace_not_found_response(token));
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(id) = k2_core::workspace::agent_identity::resolve_project_id(&conn, &path) else {
        return Err(workspace_not_found_response(token));
    };
    Ok((id, path))
}

fn need_workspace(params: &HashMap<String, String>) -> Result<String, CliResponse> {
    for key in ["workspace", "project", "project_path"] {
        let v = str_param(params, key);
        if !v.is_empty() {
            return Ok(v);
        }
    }
    Err(error_response(
        "400 Bad Request",
        "usage",
        "missing workspace (name | path | UUID)",
    ))
}

fn need_path(params: &HashMap<String, String>) -> Result<String, CliResponse> {
    let v = str_param(params, "path");
    if v.is_empty() {
        return Err(error_response(
            "400 Bad Request",
            "usage",
            "missing path (absolute file path)",
        ));
    }
    Ok(v)
}

pub const LIST: &str = "/cli/workspace/resources";
pub const ADD: &str = "/cli/workspace/resources/add";
pub const REMOVE: &str = "/cli/workspace/resources/remove";

/// One of this module's three routes.
pub fn is_route(path: &str) -> bool {
    matches!(path, LIST | ADD | REMOVE)
}

/// The refusal for an agent naming another workspace.
pub const OWN_WORKSPACE_ONLY: &str = "own_workspace_only";

/// The route's op word (`list`, `add`, `remove`), as the refusal names it.
pub fn op_of(path: &str) -> &'static str {
    match path {
        ADD => "add",
        REMOVE => "remove",
        _ => "list",
    }
}

/// 403 [`OWN_WORKSPACE_ONLY`], naming what was asked: the workspace (its
/// handle when it resolves, else as typed), the op and, for add and
/// remove, the file as sent. The walls read these for the one-time card
/// (`resources.add-other`, `-remove-other`, `-list-other`).
fn own_workspace_only(own_handle: &str, route: &str, requested: &str, file: &str) -> CliResponse {
    let workspace = crate::sidecar_routes::workspace_by_token(requested)
        .map(|w| w.handle)
        .unwrap_or_else(|| requested.to_string());
    let mut error = serde_json::json!({
        "code": OWN_WORKSPACE_ONLY,
        "hint": format!(
            "an agent manages only its own workspace's resources (yours is {own_handle}): \
             leave out --workspace, or ask a person to do this in {workspace}"
        ),
        "workspace": workspace,
        "op": op_of(route),
    });
    if route != LIST && !file.is_empty() {
        error["path"] = serde_json::Value::String(file.to_string());
    }
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": error }).to_string(),
    }
}

/// A person's one-time card ran this op on `workspace_id` as the person
/// who allowed it (`permission::actions::workspace_resources`): the same
/// handlers the owner token reaches, so the fence runs again at the click.
pub(crate) fn run_for_person(route: &str, workspace_id: &str, file: Option<&str>) -> CliResponse {
    let mut params = HashMap::new();
    params.insert("workspace".to_string(), workspace_id.to_string());
    if let Some(f) = file {
        params.insert("path".to_string(), f.to_string());
    }
    match route {
        LIST => handle_list(&params),
        ADD => handle_add(&params),
        REMOVE => handle_remove(&params),
        _ => CliResponse::not_found(),
    }
}

/// Whether `file` (as typed, or its canonical path, as remove matches it)
/// is pinned in `workspace_id` now (the card's check).
pub(crate) fn is_pinned(workspace_id: &str, file: &str) -> Result<bool, String> {
    let raw = file.trim();
    let canon = dunce::canonicalize(raw).ok().map(|c| c.to_string_lossy().to_string());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let rows = workspace_resources::list(&conn, workspace_id).map_err(|e| e.to_string())?;
    Ok(rows.iter().any(|r| r.file_path == raw || canon.as_deref() == Some(r.file_path.as_str())))
}

/// An agent's passport (or a K2 shell tab's, which counts as its
/// workspace's agent): list, add and remove on its OWN workspace only.
/// No `workspace` is its own; one that resolves to another workspace (or
/// to none) is 403 [`OWN_WORKSPACE_ONLY`]. Only `workspace` names the
/// target: `project` / `project_path` are the caller's own (the cell
/// socket stamps them; the TCP CLI sends its folder there).
pub fn handle_passport(
    path: &str,
    is_post: bool,
    params: &HashMap<String, String>,
    caller: &crate::sidecar_routes::Caller,
) -> CliResponse {
    use crate::sidecar_routes::Caller;
    if !is_route(path) {
        return CliResponse::not_found();
    }
    if path != LIST && !is_post {
        return CliResponse::method_not_allowed();
    }
    let own_id = match caller {
        Caller::Agent(_) | Caller::Shell { .. } => match caller.passport_project() {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => return CliResponse::forbidden(),
        },
        _ => return CliResponse::forbidden(),
    };
    let Some(own) = crate::sidecar_routes::workspace_by_id(&own_id) else {
        return error_response(
            "404 Not Found",
            "workspace_not_found",
            "your workspace is not registered",
        );
    };
    let requested = str_param(params, "workspace");
    let requested = requested.trim();
    if !requested.is_empty() {
        let same = crate::sidecar_routes::workspace_by_token(requested)
            .is_some_and(|w| w.id == own.id);
        if !same {
            return own_workspace_only(&own.handle, path, requested, str_param(params, "path").trim());
        }
    }
    let mut pinned = params.clone();
    pinned.remove("project");
    pinned.remove("project_path");
    pinned.insert("workspace".to_string(), own.id.clone());
    match path {
        LIST => handle_list(&pinned),
        ADD => handle_add(&pinned),
        _ => handle_remove(&pinned),
    }
}

pub fn dispatch(path: &str, params: &HashMap<String, String>) -> Option<CliResponse> {
    let resp = match path {
        "/cli/workspace/resources" => handle_list(params),
        "/cli/workspace/resources/add" | "/cli/workspace/resources/remove" => {
            CliResponse::method_not_allowed()
        }
        _ => return None,
    };
    Some(resp)
}

pub fn dispatch_post(path: &str, params: &HashMap<String, String>) -> CliResponse {
    match path {
        "/cli/workspace/resources/add" => handle_add(params),
        "/cli/workspace/resources/remove" => handle_remove(params),
        _ => CliResponse::not_found(),
    }
}

fn handle_list(params: &HashMap<String, String>) -> CliResponse {
    let token = match need_workspace(params) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let (workspace_id, _) = match resolve_project_id(&token) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (rows, roots) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match workspace_resources::list(&conn, &workspace_id)
            .and_then(|r| workspace_resources::tree_roots(&conn, &workspace_id).map(|t| (r, t)))
        {
            Ok(v) => v,
            Err(e) => return resource_error(e),
        }
    };
    let docs: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let mut doc = serde_json::json!({
                "filePath": r.file_path,
                "fileName": file_name(&r.file_path),
                "addedAt": r.added_at,
            });
            mark_pinned_now(&mut doc, &workspace_resources::pinned_now_in(&roots, &r.file_path));
            doc
        })
        .collect();
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspaceId": workspace_id,
            "docs": docs,
        })
        .to_string(),
    )
}

fn handle_add(params: &HashMap<String, String>) -> CliResponse {
    let token = match need_workspace(params) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let path = match need_path(params) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let (workspace_id, _) = match resolve_project_id(&token) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let stored = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match workspace_resources::add(&conn, &workspace_id, &path) {
            Ok(s) => s,
            Err(e) => return resource_error(e),
        }
    };
    emit_changed(&workspace_id);
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspaceId": workspace_id,
            "filePath": stored,
            "fileName": file_name(&stored),
        })
        .to_string(),
    )
}

pub fn handle_list_gated(params: &HashMap<String, String>, skin: Option<SkinPass>) -> CliResponse {
    match skin {
        Some(pass) => handle_skin_list(params, &pass),
        None => handle_list(params),
    }
}

pub fn handle_add_gated(params: &HashMap<String, String>, skin: Option<SkinPass>) -> CliResponse {
    match skin {
        Some(pass) => handle_skin_add(params, &pass),
        None => handle_add(params),
    }
}

pub fn handle_remove_gated(
    params: &HashMap<String, String>,
    skin: Option<SkinPass>,
) -> CliResponse {
    match skin {
        Some(pass) => handle_skin_remove(params, &pass),
        None => handle_remove(params),
    }
}

fn skin_workspace_param(params: &HashMap<String, String>) -> Result<String, CliResponse> {
    params
        .get("workspace")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CliResponse::bad_request("missing workspace"))
}

fn skin_rel_param(params: &HashMap<String, String>) -> Result<String, CliResponse> {
    params
        .get("path")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CliResponse::bad_request("Missing 'path' parameter"))
}

/// Relative `filePath` under the room root only. A stored row outside that
/// root (a worktree file the owner list still shows) is omitted — never
/// returned absolute.
fn guest_file_path(room_root: &str, stored: &str) -> Option<String> {
    let root = dunce::canonicalize(&room_root).ok()?;
    let stored_path = Path::new(stored);
    let canon = dunce::canonicalize(&stored_path).unwrap_or_else(|_| stored_path.to_path_buf());
    let rel = canon.strip_prefix(&root).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let s = rel.to_string_lossy().replace('\\', "/");
    if s.is_empty() || s.split('/').any(|p| p == "..") || Path::new(&s).is_absolute() {
        return None;
    }
    Some(s)
}

fn handle_skin_list(params: &HashMap<String, String>, pass: &SkinPass) -> CliResponse {
    let ws = match skin_workspace_param(params) {
        Ok(w) => w,
        Err(e) => return e,
    };
    let resolved = match resolve_skin_workspace(pass, &ws) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if !pass.has_cap_in_room(&resolved.project_id, crate::skin_routes::FILES_READ) {
        return crate::skin_routes::missing_cap_response(crate::skin_routes::FILES_READ);
    }
    // R3: a scoped room line lists only resources inside its folders.
    let scope = match crate::fs_routes::room_scope(pass, &resolved, PathNeed::Read) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (rows, roots) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match workspace_resources::list(&conn, &resolved.project_id)
            .and_then(|r| workspace_resources::tree_roots(&conn, &resolved.project_id).map(|t| (r, t)))
        {
            Ok(v) => v,
            Err(e) => return resource_error(e),
        }
    };
    let docs: Vec<serde_json::Value> = rows
        .iter()
        .filter_map(|r| {
            // Read time: a pin that now leads out of the workspace is never
            // shown to a guest, nor whether its target exists.
            let now = workspace_resources::pinned_now_in(&roots, &r.file_path);
            if now == workspace_resources::PinnedNow::Escaped {
                return None;
            }
            let rel = guest_file_path(&resolved.path, &r.file_path)?;
            if !k2_core::skin::paths::allows_rel(&scope, &rel, PathNeed::Read).unwrap_or(false) {
                return None;
            }
            let mut doc = serde_json::json!({
                "filePath": rel,
                "fileName": file_name(&r.file_path),
                "addedAt": r.added_at,
            });
            mark_pinned_now(&mut doc, &now);
            Some(doc)
        })
        .collect();
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspaceId": resolved.project_id,
            "docs": docs,
        })
        .to_string(),
    )
}

fn handle_skin_add(params: &HashMap<String, String>, pass: &SkinPass) -> CliResponse {
    let ws = match skin_workspace_param(params) {
        Ok(w) => w,
        Err(e) => return e,
    };
    let rel = match skin_rel_param(params) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let resolved = match resolve_skin_workspace(pass, &ws) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if !pass.has_cap_in_room(&resolved.project_id, crate::skin_routes::FILES_WRITE) {
        return crate::skin_routes::missing_cap_response(crate::skin_routes::FILES_WRITE);
    }
    // Jail first (R3: inside the line's folders, checked before the disk).
    // `confine_path` resolves a relative string against the daemon cwd.
    let jailed = match crate::fs_routes::skin_jail_need(pass, &resolved, &rel, PathNeed::Read) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let abs = jailed.to_string_lossy().to_string();
    let stored = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match workspace_resources::add(&conn, &resolved.project_id, &abs) {
            Ok(s) => s,
            Err(e) => return resource_error(e),
        }
    };
    emit_changed(&resolved.project_id);
    let Some(rel_out) = guest_file_path(&resolved.path, &stored) else {
        return CliResponse::internal_error("stored resource is outside the room root");
    };
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspaceId": resolved.project_id,
            "filePath": rel_out,
            "fileName": file_name(&stored),
        })
        .to_string(),
    )
}

fn handle_skin_remove(params: &HashMap<String, String>, pass: &SkinPass) -> CliResponse {
    let ws = match skin_workspace_param(params) {
        Ok(w) => w,
        Err(e) => return e,
    };
    let rel = match skin_rel_param(params) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let resolved = match resolve_skin_workspace(pass, &ws) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if !pass.has_cap_in_room(&resolved.project_id, crate::skin_routes::FILES_WRITE) {
        return crate::skin_routes::missing_cap_response(crate::skin_routes::FILES_WRITE);
    }
    let jailed = match crate::fs_routes::skin_jail_need(pass, &resolved, &rel, PathNeed::Read) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let abs = jailed.to_string_lossy().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = workspace_resources::remove(&conn, &resolved.project_id, &abs) {
            return resource_error(e);
        }
    }
    emit_changed(&resolved.project_id);
    let Some(rel_out) = guest_file_path(&resolved.path, &abs) else {
        return CliResponse::internal_error("removed resource is outside the room root");
    };
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspaceId": resolved.project_id,
            "filePath": rel_out,
        })
        .to_string(),
    )
}

fn handle_remove(params: &HashMap<String, String>) -> CliResponse {
    let token = match need_workspace(params) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let path = match need_path(params) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let (workspace_id, _) = match resolve_project_id(&token) {
        Ok(v) => v,
        Err(r) => return r,
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = workspace_resources::remove(&conn, &workspace_id, &path) {
            return resource_error(e);
        }
    }
    emit_changed(&workspace_id);
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "workspaceId": workspace_id,
            "filePath": path,
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    fn unique_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "k2-wsres-route-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn touch(path: &std::path::Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).ok();
        }
        let mut f = fs::File::create(path).expect("create file");
        f.write_all(b"x").ok();
    }

    fn insert_workspace(label: &str, path: &str) -> (String, String) {
        let id = uuid::Uuid::new_v4().to_string();
        let name = format!("wsres-{label}-{id}");
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, name, path],
        )
        .expect("insert project");
        (id, name)
    }

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn ok_json(resp: CliResponse) -> serde_json::Value {
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        serde_json::from_str(&resp.body).expect("valid JSON")
    }

    fn count_rows(workspace_id: &str) -> i64 {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT COUNT(*) FROM workspace_resources WHERE workspace_id = ?1",
            rusqlite::params![workspace_id],
            |r| r.get(0),
        )
        .expect("count")
    }

    #[test]
    fn add_twice_one_row() {
        let dir = unique_dir("dup");
        let file = dir.join("a.csv");
        touch(&file);
        let (id, name) = insert_workspace("dup", dir.to_str().unwrap());
        let p = params(&[
            ("workspace", name.as_str()),
            ("path", file.to_str().unwrap()),
        ]);
        let _ = ok_json(dispatch_post("/cli/workspace/resources/add", &p));
        let _ = ok_json(dispatch_post("/cli/workspace/resources/add", &p));
        assert_eq!(count_rows(&id), 1);
        let listed = ok_json(
            dispatch(
                "/cli/workspace/resources",
                &params(&[("workspace", id.as_str())]),
            )
            .expect("list claimed"),
        );
        assert_eq!(listed["docs"].as_array().expect("docs").len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_outside_tree_is_400() {
        let dir = unique_dir("in");
        let sibling = dir.parent().unwrap().join(format!(
            "k2-wsres-route-escape-{}",
            uuid::Uuid::new_v4()
        ));
        touch(&sibling);
        let via = dir.join("..").join(sibling.file_name().unwrap());
        let (id, name) = insert_workspace("esc", dir.to_str().unwrap());
        let resp = dispatch_post(
            "/cli/workspace/resources/add",
            &params(&[
                ("workspace", name.as_str()),
                ("path", via.to_str().unwrap()),
            ]),
        );
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(v["error"]["code"], "path_escape");
        assert_eq!(count_rows(&id), 0);
        let _ = fs::remove_file(&sibling);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn worktree_file_not_under_projects_path_is_200() {
        let main = unique_dir("main");
        let wt = unique_dir("wt");
        let file = wt.join("note.csv");
        touch(&file);
        let (id, name) = insert_workspace("wt", main.to_str().unwrap());
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES (?1, ?2, 'wt', ?3)",
                rusqlite::params![uuid::Uuid::new_v4().to_string(), id, wt.to_str().unwrap()],
            )
            .expect("insert worktree");
        }
        let resp = dispatch_post(
            "/cli/workspace/resources/add",
            &params(&[
                ("workspace", name.as_str()),
                ("path", file.to_str().unwrap()),
            ]),
        );
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(count_rows(&id), 1);
        let _ = fs::remove_dir_all(&main);
        let _ = fs::remove_dir_all(&wt);
    }

    #[test]
    fn remove_missing_is_404_with_code() {
        let dir = unique_dir("rm");
        let (_id, name) = insert_workspace("rm", dir.to_str().unwrap());
        let resp = dispatch_post(
            "/cli/workspace/resources/remove",
            &params(&[
                ("workspace", name.as_str()),
                ("path", "/no/such/resource.txt"),
            ]),
        );
        assert_eq!(resp.status, "404 Not Found", "body={}", resp.body);
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(v["error"]["code"], "not_found");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mutating_routes_405_on_get() {
        let p = HashMap::new();
        for route in [
            "/cli/workspace/resources/add",
            "/cli/workspace/resources/remove",
        ] {
            let resp = dispatch(route, &p).expect("claimed");
            assert_eq!(resp.status, "405 Method Not Allowed", "route={route}");
        }
        assert!(dispatch("/cli/workspace/resources/nope", &p).is_none());
        let resp = dispatch_post("/cli/workspace/resources/unknown", &p);
        assert_eq!(resp.status, "404 Not Found");
    }
    fn agent_of(project_id: &str) -> crate::sidecar_routes::Caller {
        crate::sidecar_routes::Caller::Agent(crate::sidecar_routes::AgentCaller {
            project_id: project_id.to_string(),
            map_key: Some(project_id.to_string()),
            args: Vec::new(),
            sandboxed: false,
        })
    }

    fn code_of(resp: &CliResponse) -> String {
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        v["error"]["code"].as_str().expect("error.code").to_string()
    }

    /// 0.47.0: an agent's passport lists, adds and removes on its OWN
    /// workspace; none named is its own, and naming its own is fine too.
    #[test]
    fn agent_passport_round_trip_on_its_own_workspace() {
        let dir = unique_dir("agent-own");
        let file = dir.join("play").join("cad-sampler.dxf");
        touch(&file);
        let (id, name) = insert_workspace("agent-own", dir.to_str().unwrap());
        let agent = agent_of(&id);
        let fp = file.to_str().unwrap();
        // `project` is the caller's own folder (the TCP CLI sends one); it
        // never names the target.
        let added = ok_json(handle_passport(ADD, true, &params(&[("path", fp), ("project", "/elsewhere")]), &agent));
        assert_eq!(added["workspaceId"], id.as_str());
        assert_eq!(count_rows(&id), 1);
        let listed = ok_json(handle_passport(LIST, false, &HashMap::new(), &agent));
        assert_eq!(listed["workspaceId"], id.as_str());
        let docs = listed["docs"].as_array().expect("docs");
        assert_eq!(docs.len(), 1, "{listed}");
        assert_eq!(docs[0]["filePath"], added["filePath"]);
        let by_name = ok_json(handle_passport(LIST, false, &params(&[("workspace", name.as_str())]), &agent));
        assert_eq!(by_name["docs"].as_array().expect("docs").len(), 1);
        let stored = added["filePath"].as_str().expect("filePath").to_string();
        let _ = ok_json(handle_passport(REMOVE, true, &params(&[("path", stored.as_str())]), &agent));
        assert_eq!(count_rows(&id), 0);
        let shell = crate::sidecar_routes::Caller::Shell { project_id: id.clone() };
        let _ = ok_json(handle_passport(ADD, true, &params(&[("path", fp), ("workspace", id.as_str())]), &shell));
        assert_eq!(count_rows(&id), 1, "a K2 shell tab is its workspace's agent");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Another workspace (by name, id or path, or one that doesn't exist)
    /// is 403 own_workspace_only for list, add and remove; nothing changes.
    #[test]
    fn agent_passport_on_another_workspace_is_403() {
        let mine = unique_dir("agent-mine");
        let theirs = unique_dir("agent-theirs");
        let file = theirs.join("b.txt");
        touch(&file);
        let (my_id, _) = insert_workspace("agent-mine", mine.to_str().unwrap());
        let (their_id, their_name) = insert_workspace("agent-theirs", theirs.to_str().unwrap());
        let agent = agent_of(&my_id);
        let fp = file.to_str().unwrap();
        for target in [their_name.as_str(), their_id.as_str(), theirs.to_str().unwrap(), "no-such-workspace-xyz"] {
            for (path, is_post) in [(ADD, true), (REMOVE, true), (LIST, false)] {
                let r = handle_passport(path, is_post, &params(&[("workspace", target), ("path", fp)]), &agent);
                assert_eq!(r.status, "403 Forbidden", "{path} {target}: {}", r.body);
                assert_eq!(code_of(&r), OWN_WORKSPACE_ONLY, "{path} {target}");
                assert!(r.body.contains("only its own workspace"), "{}", r.body);
                // The refusal names what was asked, for the one-time card:
                // the workspace (its handle when it resolves), the op and,
                // for add and remove, the file as sent.
                let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
                let handle = crate::sidecar_routes::workspace_by_id(&their_id).expect("theirs").handle;
                let want_ws = if target == "no-such-workspace-xyz" { target } else { handle.as_str() };
                assert_eq!(v["error"]["workspace"], want_ws, "{path} {target}: {v}");
                assert_eq!(v["error"]["op"], op_of(path), "{path}: {v}");
                if path == LIST {
                    assert!(v["error"].get("path").is_none(), "{v}");
                } else {
                    assert_eq!(v["error"]["path"], fp, "{path}: {v}");
                }
            }
        }
        assert_eq!(count_rows(&their_id), 0);
        // The person's door still reaches it.
        let _ = ok_json(dispatch_post(ADD, &params(&[("workspace", their_name.as_str()), ("path", fp)])));
        assert_eq!(count_rows(&their_id), 1);
        let r = handle_passport(REMOVE, true, &params(&[("workspace", their_id.as_str()), ("path", fp)]), &agent);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert_eq!(count_rows(&their_id), 1, "an agent's refused remove changed nothing");
        let _ = fs::remove_dir_all(&mine);
        let _ = fs::remove_dir_all(&theirs);
    }

    /// Read time (0.47.0, the Steward's hold): an agent may pin a file and
    /// then write in its own workspace, so it can swap the pinned file for a
    /// link out (`~/.ssh/…`, another workspace) after the add's fence ran.
    /// Every reader of the pinned row checks it again: the owner's list and
    /// the agent's own mark it `path_escape` (and `missing`, never whether
    /// the target exists, never its path); an App guest's list leaves it
    /// out. A folder link above it is the same; a dangling link is only
    /// missing; the real file back is listed as before.
    #[cfg(unix)]
    #[test]
    fn a_pin_swapped_for_a_link_out_is_path_escape_for_every_reader() {
        let dir = unique_dir("swap");
        let canon = dunce::canonicalize(&dir).expect("canon");
        let file = canon.join("notes").join("a.md");
        touch(&file);
        let outside_dir = unique_dir("swap-outside");
        let secret = dunce::canonicalize(&outside_dir).expect("canon").join("id_ed25519");
        fs::write(&secret, "SECRET-KEY-BODY").expect("secret");
        let handle = format!("rswap{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let name = format!("rswap-name-{handle}");
        let id = insert_handled(&canon.to_string_lossy(), &name, &handle);
        let agent = agent_of(&id);
        let fp = file.to_str().expect("utf8").to_string();
        let added = handle_passport(ADD, true, &params(&[("path", fp.as_str())]), &agent);
        assert_eq!(added.status, "200 OK", "{}", added.body);
        let guest = || {
            let pass = session_pass(&id, &[k2_core::skin::CAP_FILES_READ]);
            ok_json(handle_list_gated(&params(&[("workspace", handle.as_str())]), Some(pass)))
        };
        let owner = || ok_json(handle_list(&params(&[("workspace", name.as_str())])));
        let own = || ok_json(handle_passport(LIST, false, &params(&[]), &agent));
        let one = |v: serde_json::Value| -> serde_json::Value {
            let docs = v["docs"].as_array().expect("docs").clone();
            assert_eq!(docs.len(), 1, "{v}");
            docs[0].clone()
        };
        // Before the swap: a file inside, listed to all three.
        for doc in [one(owner()), one(own())] {
            assert_eq!((doc["missing"].as_bool(), doc.get("error")), (Some(false), None), "{doc}");
        }
        assert_eq!(one(guest())["filePath"], "notes/a.md");
        // An App guest reads the pinned file by its room path through the
        // room jail (`fs/read-file` with a pass; `fs_routes::jail_rel_path`).
        let guest_read = || {
            let q = params(&[("workspace", handle.as_str()), ("path", "notes/a.md")]);
            crate::fs_routes::handle_read_file_gated(&q, Some(session_pass(&id, &[k2_core::skin::CAP_FILES_READ])))
        };
        assert_eq!(guest_read().status, "200 OK", "{}", guest_read().body);

        // The swap: the pinned file becomes a link to a file outside.
        fs::remove_file(&file).expect("rm");
        std::os::unix::fs::symlink(&secret, &file).expect("symlink out");
        let secret_s = secret.to_string_lossy().to_string();
        for (who, v) in [("owner", owner()), ("agent", own())] {
            let body = v.to_string();
            let doc = one(v);
            assert_eq!((doc["error"].as_str(), doc["missing"].as_bool()), (Some("path_escape"), Some(true)), "{who}: {doc}");
            assert_eq!(doc["filePath"], fp.as_str(), "{who}: the row is the pinned path, never its target");
            assert!(!body.contains(&secret_s) && !body.contains("id_ed25519"), "{who} leaked the link's target: {body}");
        }
        let g = guest();
        assert_eq!(g["docs"].as_array().expect("docs").len(), 0, "a guest never sees an escaped pin: {g}");
        // Nor reads it by its old room path: the jail resolves the link and
        // refuses it, and the body never carries the target's bytes.
        let r = guest_read();
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert!(r.body.contains("escapes the workspace") && !r.body.contains("SECRET-KEY-BODY"), "{}", r.body);
        assert!(!g.to_string().contains("id_ed25519"), "{g}");

        // A dangling link: only missing, nothing about where it pointed.
        fs::remove_file(&file).expect("rm link");
        std::os::unix::fs::symlink(outside_dir.join("gone.txt"), &file).expect("dangling");
        let doc = one(owner());
        assert_eq!((doc["missing"].as_bool(), doc.get("error")), (Some(true), None), "{doc}");

        // A folder link above the pinned file: escaped too.
        fs::remove_file(&file).expect("rm dangling");
        fs::remove_dir(canon.join("notes")).expect("rm notes");
        touch(&outside_dir.join("a.md"));
        std::os::unix::fs::symlink(&outside_dir, canon.join("notes")).expect("folder link out");
        assert_eq!(one(owner())["error"], "path_escape");
        assert_eq!(guest()["docs"].as_array().expect("docs").len(), 0);

        // The real file back: listed as before (the check runs on every read).
        fs::remove_file(canon.join("notes")).expect("rm folder link");
        touch(&file);
        let doc = one(owner());
        assert_eq!((doc["missing"].as_bool(), doc.get("error")), (Some(false), None), "{doc}");
        assert_eq!(one(guest())["filePath"], "notes/a.md");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside_dir);
    }

    /// The person's fence holds for an agent: `..` and a symlink out of the
    /// workspace are path_escape; nothing is written.
    #[test]
    fn agent_passport_path_escape_is_refused() {
        let dir = unique_dir("agent-esc");
        let outside = dir.parent().unwrap().join(format!("k2-wsres-agent-outside-{}", uuid::Uuid::new_v4()));
        touch(&outside);
        let (id, _) = insert_workspace("agent-esc", dir.to_str().unwrap());
        let agent = agent_of(&id);
        let via = dir.join("..").join(outside.file_name().unwrap());
        let r = handle_passport(ADD, true, &params(&[("path", via.to_str().unwrap())]), &agent);
        assert_eq!(r.status, "400 Bad Request", "{}", r.body);
        assert_eq!(code_of(&r), "path_escape");
        #[cfg(unix)]
        {
            let link = dir.join("link.txt");
            std::os::unix::fs::symlink(&outside, &link).expect("symlink");
            let r = handle_passport(ADD, true, &params(&[("path", link.to_str().unwrap())]), &agent);
            assert_eq!(r.status, "400 Bad Request", "{}", r.body);
            assert_eq!(code_of(&r), "path_escape");
        }
        assert_eq!(count_rows(&id), 0);
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }

    /// GET on a mutating route is 405 for a passport too; a credential
    /// that is not a passport never gets through this door.
    #[test]
    fn agent_passport_get_on_mutating_routes_is_405_and_others_are_refused() {
        let dir = unique_dir("agent-405");
        let file = dir.join("a.csv");
        touch(&file);
        let (id, _) = insert_workspace("agent-405", dir.to_str().unwrap());
        let agent = agent_of(&id);
        let p = params(&[("path", file.to_str().unwrap())]);
        for route in [ADD, REMOVE] {
            let r = handle_passport(route, false, &p, &agent);
            assert_eq!(r.status, "405 Method Not Allowed", "{route}");
        }
        assert_eq!(count_rows(&id), 0);
        for caller in [
            crate::sidecar_routes::Caller::Owner,
            crate::sidecar_routes::Caller::WrongCredential,
            crate::sidecar_routes::Caller::Invalid,
            crate::sidecar_routes::Caller::Login { username: "ann".into() },
        ] {
            let r = handle_passport(ADD, true, &p, &caller);
            assert_eq!(r.status, "403 Forbidden", "{caller:?}");
        }
        assert_eq!(count_rows(&id), 0);
        assert_eq!(handle_passport("/cli/workspace/resources/other", true, &p, &agent).status, "404 Not Found");
        for route in [LIST, ADD, REMOVE] {
            assert!(crate::session_token::is_agent_verb(route), "{route} is an agent verb");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    fn insert_handled(path: &str, name: &str, handle: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, name, path, handle],
        )
        .expect("insert project");
        id
    }

    fn session_pass(project_id: &str, caps: &[&str]) -> SkinPass {
        let mut room_policy = k2_core::skin::RoomPolicy::new();
        room_policy.insert(
            project_id.to_string(),
            caps.iter().map(|c| (*c).to_string()).collect(),
        );
        SkinPass {
            id: uuid::Uuid::new_v4().to_string(),
            principal_id: Some(uuid::Uuid::new_v4().to_string()),
            username: "guest".to_string(),
            caps: caps.iter().map(|c| (*c).to_string()).collect(),
            rooms: vec![project_id.to_string()],
            session: true,
            room_policy,
            app: "host".to_string(),
            room_paths: Default::default(),
            expires_at: None,
            chat: false,
        }
    }

    #[test]
    fn skin_resources_thread_only_missing_files_caps() {
        let dir = unique_dir("skin-cap");
        let file = dir.join("a.csv");
        touch(&file);
        let canon = dunce::canonicalize(&dir).expect("canon");
        let handle = format!("rcap{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let name = format!("rcap-name-{handle}");
        let id = insert_handled(&canon.to_string_lossy(), &name, &handle);
        let thread_only = session_pass(
            &id,
            &[
                k2_core::skin::CAP_THREAD_READ,
                k2_core::skin::CAP_THREAD_POST,
            ],
        );
        let list = handle_list_gated(
            &params(&[("workspace", handle.as_str())]),
            Some(thread_only.clone()),
        );
        assert_eq!(list.status, "403 Forbidden", "{}", list.body);
        assert!(
            list.body.contains("missing capability files:read"),
            "{}",
            list.body
        );
        assert!(!list.body.contains("skin_room"), "{}", list.body);
        let add = handle_add_gated(
            &params(&[("workspace", handle.as_str()), ("path", "a.csv")]),
            Some(thread_only),
        );
        assert_eq!(add.status, "403 Forbidden", "{}", add.body);
        assert!(
            add.body.contains("missing capability files:write"),
            "{}",
            add.body
        );
        assert!(!add.body.contains("skin_room"), "{}", add.body);
        assert_eq!(count_rows(&id), 0);
        let write_only = session_pass(&id, &[k2_core::skin::CAP_FILES_WRITE]);
        let list = handle_list_gated(&params(&[("workspace", handle.as_str())]), Some(write_only));
        assert_eq!(list.status, "403 Forbidden", "{}", list.body);
        assert!(
            list.body.contains("missing capability files:read"),
            "files:write does not imply files:read: {}",
            list.body
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skin_resources_add_outside_jail_writes_no_row() {
        let dir = unique_dir("skin-jail");
        let file = dir.join("a.csv");
        touch(&file);
        let canon = dunce::canonicalize(&dir).expect("canon");
        let handle = format!("rjail{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let name = format!("rjail-name-{handle}");
        let id = insert_handled(&canon.to_string_lossy(), &name, &handle);
        let pass = session_pass(
            &id,
            &[
                k2_core::skin::CAP_FILES_READ,
                k2_core::skin::CAP_FILES_WRITE,
            ],
        );
        let resp = handle_add_gated(
            &params(&[("workspace", handle.as_str()), ("path", "../outside.csv")]),
            Some(pass.clone()),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(
            resp.body.contains("path must not contain '..'"),
            "{}",
            resp.body
        );
        assert_eq!(count_rows(&id), 0);
        let abs = file.to_string_lossy().to_string();
        let resp = handle_add_gated(
            &params(&[("workspace", handle.as_str()), ("path", abs.as_str())]),
            Some(pass),
        );
        assert_eq!(resp.status, "400 Bad Request", "{}", resp.body);
        assert!(
            resp.body.contains("path must be relative to the workspace"),
            "{}",
            resp.body
        );
        assert_eq!(count_rows(&id), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skin_resources_guest_paths_are_relative_and_worktree_is_omitted() {
        let dir = unique_dir("skin-rel");
        let notes = dir.join("notes");
        fs::create_dir_all(&notes).expect("notes");
        let file = notes.join("a.csv");
        touch(&file);
        let canon = dunce::canonicalize(&dir).expect("canon");
        let wt = unique_dir("skin-wt");
        let wt_file = wt.join("note.csv");
        touch(&wt_file);
        let handle = format!("rrel{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let name = format!("rrel-name-{handle}");
        let id = insert_handled(&canon.to_string_lossy(), &name, &handle);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES (?1, ?2, 'wt', ?3)",
                rusqlite::params![
                    uuid::Uuid::new_v4().to_string(),
                    id,
                    dunce::canonicalize(&wt).expect("wt canon").to_string_lossy().to_string()
                ],
            )
            .expect("insert worktree");
        }
        let pass = session_pass(
            &id,
            &[
                k2_core::skin::CAP_FILES_READ,
                k2_core::skin::CAP_FILES_WRITE,
            ],
        );
        let added = handle_add_gated(
            &params(&[("workspace", handle.as_str()), ("path", "notes/a.csv")]),
            Some(pass.clone()),
        );
        assert_eq!(added.status, "200 OK", "{}", added.body);
        let added_json: serde_json::Value = serde_json::from_str(&added.body).expect("json");
        assert_eq!(added_json["filePath"], "notes/a.csv");
        assert_eq!(added_json["fileName"], "a.csv");
        let canon_s = canon.to_string_lossy().to_string();
        assert!(
            !added.body.contains(&canon_s),
            "guest add leaked an absolute path: {}",
            added.body
        );
        let stored: String = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT file_path FROM workspace_resources WHERE workspace_id = ?1",
                rusqlite::params![id],
                |r| r.get(0),
            )
            .expect("stored row")
        };
        assert!(
            stored.starts_with(&canon_s),
            "row must be the jailed absolute path, got {stored}"
        );
        assert_ne!(stored, "notes/a.csv");
        let owner_wt = handle_add(&params(&[
            ("workspace", name.as_str()),
            ("path", wt_file.to_str().expect("wt path")),
        ]));
        assert_eq!(owner_wt.status, "200 OK", "{}", owner_wt.body);
        assert_eq!(count_rows(&id), 2);
        let owner_list = ok_json(handle_list(&params(&[("workspace", name.as_str())])));
        let owner_docs = owner_list["docs"].as_array().expect("owner docs");
        assert_eq!(owner_docs.len(), 2, "{owner_list}");
        for doc in owner_docs {
            let fp = doc["filePath"].as_str().expect("owner filePath");
            assert!(
                std::path::Path::new(fp).is_absolute(),
                "owner list stays absolute: {fp}"
            );
        }
        let guest = handle_list_gated(&params(&[("workspace", handle.as_str())]), Some(pass));
        assert_eq!(guest.status, "200 OK", "{}", guest.body);
        let guest_json: serde_json::Value = serde_json::from_str(&guest.body).expect("json");
        let docs = guest_json["docs"].as_array().expect("docs");
        assert_eq!(docs.len(), 1, "worktree row must be omitted: {guest_json}");
        assert_eq!(docs[0]["filePath"], "notes/a.csv");
        assert!(
            !guest.body.contains("note.csv"),
            "worktree file leaked to the guest: {}",
            guest.body
        );
        assert!(
            !guest.body.contains(&canon_s),
            "guest list leaked an absolute path: {}",
            guest.body
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&wt);
    }
}

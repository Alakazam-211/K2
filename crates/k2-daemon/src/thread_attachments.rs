//! Thread attachments, daemon side (0.46.1, `thread-attachments-v1`; eval
//! `.k2/prds/eval-thread-file-objects-v1.md` S1 + S2). The model and the
//! send-time checks are `k2_core::overlay::attachments`; this module is
//! what viewers get:
//!
//! - **Live state** on every read: each stored attachment gains `state`
//!   (`ok` / `changed` / `gone`) from a stat, never stored.
//! - **Guests** (App passes): an attachment is a pointer, never a grant.
//!   A guest sees it only when their `files:read` and R3 folder scope in
//!   that room already cover the path; otherwise it is
//!   `{kind:"file", state:"hidden"}`, with no name, path or size. Applied
//!   to `GET /cli/thread` (the page, and the thread-delta-v1 `after_seq`
//!   read's `items` and `changed`, through `overlay_routes::
//!   thread_items_view`) and to each guest's overlay WS frames.
//! - **The read door** `GET /cli/thread/attachment` (previews and ranged
//!   downloads for the phone): Thread read rights plus the viewer's own
//!   file rights. POST is 405 (central guard).
//! - **Thumbnails** (thread-images-v1, 0.46.3, S3): `mode=thumb&px=256|512`
//!   for every image type (PNG, JPEG, GIF, WebP, BMP, TIFF, HEIC/HEIF,
//!   SVG), made by `k2_core::overlay::thumbs` and cached. An SVG is never
//!   served raw: thumb and preview both answer the allowlist rewrite
//!   (`sanitized: true`).
//! - **Downloads** (0.46.3, Rosson 2026-10-22): `mode=download` is the
//!   explicit save, the same chunks as `range` plus `name` and `mime`. A
//!   person (owner token, Connect logins) may save whatever they may open;
//!   an App guest also needs `files:download` in the room (403
//!   `cap_not_granted`, `cap: files:download`). Each visible attachment
//!   says `canDownload` for its viewer, so a client draws the Download
//!   button from the daemon's answer. Opening (meta, preview, thumb,
//!   range) is unchanged: `thread:read` plus the guest's own file rights.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use k2_core::overlay::attachments::{self as att, ThreadAttachment};
use k2_core::skin::SkinPass;

use crate::cli::{opt_param, str_param};
use crate::cli_response::CliResponse;
use k2_core::brand::CLI_NAME;

/// `/boot-status` feature key. A client shows no chips without it.
pub const FEATURE: &str = "thread-attachments-v1";
/// `/boot-status` feature key for `mode=thumb` (inline images, S3).
pub const FEATURE_IMAGES: &str = "thread-images-v1";
/// Route path.
pub const ROUTE: &str = "/cli/thread/attachment";
/// `mode=preview` for text: the first this-many bytes.
pub const PREVIEW_TEXT_BYTES: u64 = 512 * 1024;
/// `mode=preview` for an image or a PDF: whole files up to this size.
pub const PREVIEW_BINARY_MAX: u64 = 20 * 1024 * 1024;
/// `mode=range`: the most one chunk carries (as `/cli/fs/read-range`).
pub const RANGE_MAX: u64 = 16 * 1024 * 1024;
/// `mode=range` with no `len`.
pub const RANGE_DEFAULT: u64 = 4 * 1024 * 1024;
/// The explicit save (0.46.3): `range` chunks plus `name` and `mime`; a
/// guest also needs `files:download`.
pub const MODE_DOWNLOAD: &str = "download";
/// A download token (0.46.9, `POST /cli/thread/attachment/token`): the
/// save's rights, answered as a short-lived token for the transfer door.
/// Never a `mode=` a GET can ask for (`parse_door_request` refuses it).
pub const MODE_TOKEN: &str = "token";

/// A workspace's folder as registered.
pub(crate) fn project_root(project_id: &str) -> Option<PathBuf> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let p = k2_core::db::schema::Project::get(&conn, project_id).ok()?;
    let path = p.path.trim().to_string();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Who is looking. A guest is checked per attachment; everyone else
/// (owner token, Connect logins, a same-workspace agent) sees them all.
/// `Full` is a person: every visible attachment says `canDownload: true`.
/// `Agent` (a passport) sees the same files with no `canDownload` (an agent
/// reads files from disk; the attachment door refuses it), so an agent's
/// reads are unchanged.
pub(crate) enum Viewer<'a> {
    Full,
    Agent,
    Guest { pass: &'a SkinPass, project_id: &'a str },
}

/// May this App guest save files from `project_id`'s Thread? Only with
/// `files:download` in that room (never implied by `thread:read` or
/// `files:read`).
pub(crate) fn guest_may_download(pass: &SkinPass, project_id: &str) -> bool {
    pass.has_room(project_id) && pass.has_cap_in_room(project_id, k2_core::skin::CAP_FILES_DOWNLOAD)
}

/// The viewer of a non-guest read: an agent passport on this request is
/// `Agent`, anyone else (the owner token, a Connect login) `Full`.
pub(crate) fn person_or_agent() -> Viewer<'static> {
    if crate::caller_workspace::request_principal().is_some() {
        Viewer::Agent
    } else {
        Viewer::Full
    }
}

fn guest_sees(pass: &SkinPass, project_id: &str, root: &Path, a: &ThreadAttachment) -> bool {
    crate::fs_routes::guest_may_read_rel(pass, project_id, &root.to_string_lossy(), &a.path)
}

/// May an App guest (or App pass) attach these files to a post in
/// `project_id`'s Thread? Each must be named room-relative (no absolute,
/// `~` or `..` path) and sit under its own `files:read` folder scope.
/// Err = the uniform `files:read` missing-cap 403 (no existence oracle).
pub(crate) fn guest_may_attach(
    pass: &SkinPass,
    project_id: &str,
    root: &Path,
    reqs: &[k2_core::overlay::attachments::AttachmentRequest],
) -> Result<(), CliResponse> {
    let root_s = root.to_string_lossy();
    for r in reqs {
        let rel = r.path.trim();
        let relative = !rel.is_empty()
            && !rel.starts_with('/')
            && !rel.starts_with('~')
            && !rel.contains('\\')
            && Path::new(rel).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
        if !relative || !crate::fs_routes::guest_may_read_rel(pass, project_id, &root_s, rel) {
            return Err(cap_refused(crate::skin_routes::FILES_READ));
        }
    }
    Ok(())
}

/// The attachments of one doc as `viewer` sees them, with live state.
/// `live`: stat each file (GET); else every visible one is `ok` (a frame
/// sent at post time).
pub(crate) fn view_list(root: Option<&Path>, atts: &[ThreadAttachment], viewer: &Viewer<'_>, live: bool) -> Vec<serde_json::Value> {
    atts.iter()
        .map(|a| {
            // project-chat-thread-v1: a file kept in another workspace (a
            // project chat's point of contact) is read against that one.
            let own_root = a.workspace.as_deref().and_then(project_root);
            let root = if a.workspace.is_some() { own_root.as_deref() } else { root };
            let ws_viewer;
            let viewer: &Viewer<'_> = match (a.workspace.as_deref(), viewer) {
                (Some(ws), Viewer::Guest { pass, .. }) => {
                    ws_viewer = Viewer::Guest { pass, project_id: ws };
                    &ws_viewer
                }
                (_, v) => v,
            };
            let can_download = match viewer {
                Viewer::Full => Some(true),
                Viewer::Agent => None,
                Viewer::Guest { pass, project_id } => Some(guest_may_download(pass, project_id)),
            };
            if let Viewer::Guest { pass, project_id } = viewer {
                match root {
                    Some(r) if guest_sees(pass, project_id, r, a) => {}
                    _ => return att::hidden_json(),
                }
            }
            let state = match (live, root) {
                (false, _) => att::STATE_OK,
                (true, Some(r)) => att::live_state(r, a, false),
                (true, None) => att::STATE_GONE,
            };
            let mut v = att::view_json(a, state);
            if let (Some(flag), Some(o)) = (can_download, v.as_object_mut()) {
                o.insert("canDownload".into(), serde_json::Value::Bool(flag));
            }
            v
        })
        .collect()
}

/// Rewrite `doc.attachments` in a serialized doc (`doc` is the doc JSON)
/// for `viewer`. No-op when the doc has none.
pub(crate) fn rewrite_doc(doc: &mut serde_json::Value, root: Option<&Path>, viewer: &Viewer<'_>, live: bool) {
    let Some(raw) = doc.get("attachments") else { return };
    let Ok(atts) = serde_json::from_value::<Vec<ThreadAttachment>>(raw.clone()) else {
        // Never pass through what we can't read as attachments.
        if let Some(o) = doc.as_object_mut() {
            o.remove("attachments");
        }
        return;
    };
    if atts.is_empty() {
        return;
    }
    let views = view_list(root, &atts, viewer, live);
    doc["attachments"] = serde_json::Value::Array(views);
}

/// `GET /cli/thread` page items (`[{…, doc}]`): live state, guest strip.
pub(crate) fn rewrite_items(items: &mut serde_json::Value, project_id: &str, pass: Option<&SkinPass>) {
    let Some(arr) = items.as_array_mut() else { return };
    if !arr.iter().any(|it| it["doc"]["attachments"].as_array().is_some_and(|a| !a.is_empty())) {
        return;
    }
    let root = project_root(project_id);
    let viewer = match pass {
        Some(p) => Viewer::Guest { pass: p, project_id },
        None => person_or_agent(),
    };
    for it in arr.iter_mut() {
        if let Some(doc) = it.get_mut("doc") {
            rewrite_doc(doc, root.as_deref(), &viewer, true);
        }
    }
}

fn error_json(status: &'static str, code: &str, hint: impl std::fmt::Display) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint.to_string() } }).to_string(),
    }
}

/// This route's missing-permission refusal: a stable code (the App
/// surfaces' `cap_not_granted`) so a phone never string-matches. The same
/// body whether or not the file exists (no existence oracle).
pub(crate) fn cap_refused(cap: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": { "code": "cap_not_granted", "cap": cap, "hint": format!("missing capability {cap}") },
        })
        .to_string(),
    }
}

/// Every decode slot is taken (TA14); the client retries.
fn busy() -> CliResponse {
    error_json("503 Service Unavailable", "busy", "thumbnails are being made; try again in a moment")
}

fn gone() -> CliResponse {
    error_json("404 Not Found", "attachment_gone", "the file is no longer there (moved or deleted)")
}

/// One audit line (`thread.attachment.*`). Never file contents.
pub(crate) fn audit(event: &str, who: &str, detail: String) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, who, detail, "-", "-", "cli"));
}

/// The resolved Thread the route reads (`overlay_routes` resolves and
/// checks Thread rights).
pub(crate) struct ResolvedThread {
    pub conversation_id: String,
    pub project_id: String,
}

/// A door request's own parameters (`n`, `mode`, `px`), shared by the
/// Thread door and the ticket door (`GET /cli/feedback/attachment`,
/// 0.46.6). Checked before anything is loaded.
pub(crate) struct DoorRequest {
    pub n: usize,
    pub mode: String,
    pub px: u32,
}

/// Parse `n`, `mode` and `px`; a bad one is a 400 `usage`.
pub(crate) fn parse_door_request(params: &HashMap<String, String>) -> Result<DoorRequest, CliResponse> {
    let n: usize = match opt_param(params, "n").unwrap_or_else(|| "0".into()).trim().parse() {
        Ok(n) => n,
        Err(_) => return Err(error_json("400 Bad Request", "usage", "n must be the attachment's index (0-based)")),
    };
    let mode = opt_param(params, "mode").unwrap_or_else(|| "meta".into());
    if !matches!(mode.as_str(), "meta" | "preview" | "range" | "thumb" | MODE_DOWNLOAD) {
        return Err(error_json("400 Bad Request", "usage", "mode is meta, preview, thumb, range or download"));
    }
    let px = match k2_core::overlay::thumbs::parse_px(opt_param(params, "px").as_deref()) {
        Ok(px) => px,
        Err(e) => return Err(error_json("400 Bad Request", "usage", e)),
    };
    Ok(DoorRequest { n, mode, px })
}

/// What a door's audit lines say: the surface (`thread` / `ticket`, the
/// event prefix) and where the attachment hangs (`conversation=… doc=…`
/// or `ticket=… comment=…`). Never file contents.
pub(crate) struct DoorAudit {
    pub surface: &'static str,
    pub detail: String,
}

/// `GET /cli/thread/attachment?addr|conversationId=&id=&n=&mode=meta|preview|thumb|range|download[&offset=&len=]`.
/// `resolved`: the Thread, already resolved for this caller with Thread
/// read rights checked (a guest: room, pinned Chat, `thread:read`).
/// `pass`: the guest's pass, `None` for the owner and Connect logins.
pub(crate) fn handle_get(params: &HashMap<String, String>, resolved: &ResolvedThread, pass: Option<&SkinPass>) -> CliResponse {
    let id = str_param(params, "id");
    if id.trim().is_empty() {
        return error_json("400 Bad Request", "usage", "missing id (the message's doc id)");
    }
    let req = match parse_door_request(params) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let doc = match k2_core::overlay::get_thread_doc(&resolved.conversation_id, id.trim()) {
        Ok(Some(d)) => d,
        Ok(None) => return error_json("404 Not Found", "not_found", "no such message in this Thread"),
        Err(e) => return error_json("500 Internal Server Error", "store", e),
    };
    let Some(a) = doc.attachments.get(req.n) else {
        return error_json("404 Not Found", "not_found", "no such attachment on this message");
    };
    let audit_ctx = DoorAudit {
        surface: "thread",
        detail: format!("conversation={} doc={}", resolved.conversation_id, doc.id),
    };
    serve(params, &req, a, a.workspace.as_deref().unwrap_or(&resolved.project_id), pass, &audit_ctx)
}

/// `POST /cli/thread/attachment/token` (`thread.attachmentToken`, 0.46.9):
/// the same rights as `mode=download` (a guest: its own file rights and
/// `files:download` in the room; a person: what they may open), answered
/// as a short-lived download token for the transfer door
/// (`GET /_k2/transfers/downloads/<id>`, raw bytes, `Range` + `If-Range`).
/// Body: `addr` (or `conversationId`), `id`, `n`, optional `tokenTtlSecs`.
pub(crate) fn handle_token(params: &HashMap<String, String>, resolved: &ResolvedThread, pass: Option<&SkinPass>) -> CliResponse {
    let id = str_param(params, "id");
    if id.trim().is_empty() {
        return error_json("400 Bad Request", "usage", "missing id (the message's doc id)");
    }
    let n: usize = match opt_param(params, "n").unwrap_or_else(|| "0".into()).trim().parse() {
        Ok(n) => n,
        Err(_) => return error_json("400 Bad Request", "usage", "n must be the attachment's index (0-based)"),
    };
    if let Some(p) = pass {
        match k2_core::skin::resolve_skin_token_id(&p.id) {
            Ok(Some(_)) => {}
            Ok(None) => return crate::transfer_routes::guest_pass_required(),
            Err(e) => return error_json("500 Internal Server Error", "failed", e),
        }
    }
    let doc = match k2_core::overlay::get_thread_doc(&resolved.conversation_id, id.trim()) {
        Ok(Some(d)) => d,
        Ok(None) => return error_json("404 Not Found", "not_found", "no such message in this Thread"),
        Err(e) => return error_json("500 Internal Server Error", "store", e),
    };
    let Some(a) = doc.attachments.get(n) else {
        return error_json("404 Not Found", "not_found", "no such attachment on this message");
    };
    let audit_ctx = DoorAudit {
        surface: "thread",
        detail: format!("conversation={} doc={}", resolved.conversation_id, doc.id),
    };
    let req = DoorRequest { n, mode: MODE_TOKEN.to_string(), px: 256 };
    serve(params, &req, a, a.workspace.as_deref().unwrap_or(&resolved.project_id), pass, &audit_ctx)
}

/// Serve one loaded attachment: the part both doors share (Thread and
/// ticket). `project_id`'s folder is the root; `pass` adds the guest's
/// own file rights (a pointer is never a grant).
pub(crate) fn serve(
    params: &HashMap<String, String>,
    req: &DoorRequest,
    a: &ThreadAttachment,
    project_id: &str,
    pass: Option<&SkinPass>,
    audit_ctx: &DoorAudit,
) -> CliResponse {
    let mode = req.mode.as_str();
    let n = req.n;
    // A file sent before its type was in the table (a `.webm` stored as
    // `application/octet-stream`) is served as its name's type now, so a
    // player reads it; a type stored as anything else stays as stored.
    let served;
    let a = match served_mime(a) {
        Some(mime) => {
            served = ThreadAttachment { mime, ..a.clone() };
            &served
        }
        None => a,
    };
    let Some(root) = project_root(project_id) else {
        return gone();
    };
    // A pointer, not a grant: a guest opens only what their own file
    // rights already cover. `meta` answers what the list views show
    // (`hidden`); preview and range are the uniform `cap_not_granted` 403.
    if let Some(p) = pass {
        if !guest_sees(p, project_id, &root, a) {
            if mode == "meta" {
                return CliResponse::ok_json(
                    serde_json::json!({ "ok": true, "kind": att::KIND_FILE, "state": att::STATE_HIDDEN }).to_string(),
                );
            }
            return cap_refused(crate::skin_routes::FILES_READ);
        }
        // The explicit save is its own grant (Rosson 2026-10-22): a guest
        // who may open the file may save it only with files:download in
        // the room. Checked before the file is touched (no existence
        // oracle beyond what opening already shows).
        if (mode == MODE_DOWNLOAD || mode == MODE_TOKEN) && !guest_may_download(p, project_id) {
            audit(
                &format!("{}.attachment.download_refused", audit_ctx.surface),
                &format!("guest:{}", p.username.trim()),
                format!("{} n={n}", audit_ctx.detail),
            );
            return cap_refused(k2_core::skin::CAP_FILES_DOWNLOAD);
        }
    }
    let Some(real) = att::resolve_now(&root, a) else {
        return gone();
    };
    let Ok(meta) = std::fs::metadata(&real) else {
        return gone();
    };
    let who = match pass {
        Some(p) => Some(format!("guest:{}", p.username.trim())),
        None => crate::read_routes::request_login().filter(|l| l != "owner").map(|l| format!("user:{l}")),
    };
    // TA16 (0.46.6): the bytes are re-checked when they would leave the
    // daemon. A file edited into holding a credential after it was sent
    // no longer previews or downloads; meta, thumb and the lists stay
    // stat-only.
    if matches!(mode, "preview" | "range" | MODE_DOWNLOAD | MODE_TOKEN) {
        if let Some(hit) = k2_core::secret_paths::classify(&a.path, &real) {
            audit(
                &format!("{}.attachment.secret_refused", audit_ctx.surface),
                who.as_deref().unwrap_or("owner"),
                format!("{} rel={:?} hit={} mode={mode}", audit_ctx.detail, a.path, hit.as_str()),
            );
            return error_json(
                "403 Forbidden",
                "attachment_secret",
                format!(
                    "{} now looks like a secret and can't be opened here; secrets travel through the vault ({CLI_NAME} vault)",
                    a.path
                ),
            );
        }
    }
    if let Some(who) = who.as_deref() {
        audit(
            &format!("{}.attachment.open", audit_ctx.surface),
            who,
            format!("{} rel={:?} mode={mode}", audit_ctx.detail, a.path),
        );
    }
    let size = meta.len();
    match mode {
        "meta" => {
            let mut v = serde_json::json!({
                "ok": true,
                "kind": a.kind,
                "name": a.name,
                "path": a.path,
                "size": size,
                "mime": a.mime,
                "modifiedAt": att::modified_ms(&meta),
                "sha256": a.sha256,
                "state": att::live_state(&root, a, true),
                "sent": { "size": a.size, "modifiedAt": a.modified_at },
            });
            if let Some(l) = a.line {
                v["line"] = serde_json::json!(l);
            }
            if let Some(l) = a.line_end {
                v["lineEnd"] = serde_json::json!(l);
            }
            CliResponse::ok_json(v.to_string())
        }
        "preview" => preview(a, &real, size, att::live_state(&root, a, true)),
        "thumb" => thumb(project_id, a, &real, &meta, req.px),
        MODE_DOWNLOAD => download(params, a, &real),
        MODE_TOKEN => token(params, a, project_id, &real, &meta, pass, who.as_deref()),
        _ => range(params, &real),
    }
}

/// The types an untyped attachment may be served as by its name: passive
/// media only (raster pictures, video, sound). Never a type a browser runs
/// or renders as a document (HTML, SVG, XML, JSON, script, PDF): an old or
/// crafted untyped `page.html` stays `application/octet-stream`.
pub(crate) const PASSIVE_BY_NAME: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/x-icon",
    "image/bmp",
    "image/heic",
    "image/heif",
    "image/tiff",
    "video/mp4",
    "video/quicktime",
    "video/webm",
    "video/ogg",
    "audio/ogg",
    "audio/mpeg",
    "audio/mp4",
    "audio/aac",
    "audio/wav",
    "audio/flac",
];

/// The content type to serve `a` as when its stored one is unknown (empty
/// or `application/octet-stream`) and its name names passive media
/// ([`PASSIVE_BY_NAME`]; 0.46.20: the media types joined the table).
/// `None` = serve the stored type (an empty one as
/// `application/octet-stream`, [`door_mime`]).
pub(crate) fn served_mime(a: &ThreadAttachment) -> Option<String> {
    let stored = a.mime.trim();
    if !stored.is_empty() && stored != "application/octet-stream" {
        return None;
    }
    let name = if a.name.trim().is_empty() { a.path.as_str() } else { a.name.as_str() };
    let by_name = att::mime_for_name(name);
    PASSIVE_BY_NAME.contains(&by_name).then(|| by_name.to_string()) // passive-only upgrade
}

/// The type the transfer door serves `a` as: its (served) type, and an
/// empty one as `application/octet-stream`, never a type guessed from the
/// name (`serve` already upgraded passive media).
pub(crate) fn door_mime(a: &ThreadAttachment) -> String {
    let m = a.mime.trim();
    if m.is_empty() { "application/octet-stream".to_string() } else { m.to_string() }
}

/// Mint the download grant for an attachment that passed `serve`'s checks.
fn token(
    params: &HashMap<String, String>,
    a: &ThreadAttachment,
    project_id: &str,
    real: &Path,
    meta: &std::fs::Metadata,
    pass: Option<&SkinPass>,
    who: Option<&str>,
) -> CliResponse {
    use k2_core::fs_transfer as ft;
    let ttl = match crate::transfer_routes::download_ttl(params) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let Ok(canon) = dunce::canonicalize(real) else { return gone() };
    let (holder, recheck) = match pass {
        Some(p) => (
            ft::Holder {
                principal: crate::fs_routes::guest_upload_principal(p),
                pass_id: Some(p.id.clone()),
                username: p.username.clone(),
            },
            ft::Recheck::Attachment { project_id: project_id.to_string(), rel_path: a.path.clone() },
        ),
        None => {
            let login = who.map(str::to_string).unwrap_or_else(|| "owner".to_string());
            (ft::Holder { principal: format!("person:{login}"), pass_id: None, username: login }, ft::Recheck::Person)
        }
    };
    let name = if a.name.trim().is_empty() {
        canon.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    } else {
        a.name.clone()
    };
    let mime = door_mime(a);
    match ft::mint_download(&ft::downloads_dir(), holder, canon, name, mime, recheck, ttl, ft::now_secs()) {
        Ok((g, tok)) => {
            audit("thread.attachment.token", who.unwrap_or("owner"), format!("project={project_id} rel={:?} id={}", a.path, g.id));
            crate::transfer_routes::download_token_answer(&g, &tok, meta.len(), &ft::file_etag(meta))
        }
        Err(e) => crate::transfer_routes::error_response(&e),
    }
}

/// May this pass still save the attachment at room-relative `rel` in
/// `project_id`, and where is it now? The transfer door asks on every
/// request of an attachment's download grant.
pub(crate) fn guest_still_may_save(pass: &SkinPass, project_id: &str, rel: &str) -> Option<PathBuf> {
    if !guest_may_download(pass, project_id) {
        return None;
    }
    let root = project_root(project_id)?;
    let rel_path = Path::new(rel);
    if rel.is_empty() || rel_path.is_absolute() || rel_path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return None;
    }
    if !crate::fs_routes::guest_may_read_rel(pass, project_id, &root.to_string_lossy(), rel) {
        return None;
    }
    let real_root = dunce::canonicalize(&root).ok()?;
    let real = dunce::canonicalize(root.join(rel)).ok()?;
    if !real.starts_with(&real_root) || k2_core::secret_paths::is_secret_rel(rel) || k2_core::secret_paths::classify(rel, &real).is_some() {
        return None;
    }
    Some(real)
}

/// `mode=download`: a `range` chunk plus the file's `name` and `mime`, so
/// a client can name the saved file from the first chunk.
fn download(params: &HashMap<String, String>, a: &ThreadAttachment, real: &Path) -> CliResponse {
    let r = range(params, real);
    if r.status != "200 OK" {
        return r;
    }
    let mut v: serde_json::Value = match serde_json::from_str(&r.body) {
        Ok(v) => v,
        Err(e) => return error_json("500 Internal Server Error", "io", e),
    };
    v["name"] = serde_json::json!(a.name);
    v["mime"] = serde_json::json!(a.mime);
    CliResponse::ok_json(v.to_string())
}

fn preview_kind(mime: &str) -> Option<&'static str> {
    if k2_core::overlay::thumbs::is_image_mime(mime) {
        Some("image")
    } else if mime == "application/pdf" {
        Some("pdf")
    } else if mime.starts_with("text/") || matches!(mime, "application/json" | "application/xml") {
        Some("text")
    } else {
        None
    }
}

fn preview(a: &ThreadAttachment, real: &Path, size: u64, state: &str) -> CliResponse {
    match preview_kind(&a.mime) {
        Some("text") => {
            let want = size.min(PREVIEW_TEXT_BYTES) as usize;
            let bytes = match read_prefix(real, want) {
                Ok(b) => b,
                Err(e) => return error_json("500 Internal Server Error", "io", e),
            };
            if bytes[..bytes.len().min(8192)].contains(&0u8) {
                return error_json("415 Unsupported Media Type", "no_preview", "this file has no text preview; download it");
            }
            // Never cut a UTF-8 sequence in half at the 512 KB edge.
            let text = match std::str::from_utf8(&bytes) {
                Ok(s) => s.to_string(),
                Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned(),
                Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
            };
            CliResponse::ok_json(
                serde_json::json!({
                    "ok": true,
                    "kind": "text",
                    "mime": a.mime,
                    "name": a.name,
                    "size": size,
                    "state": state,
                    "text": k2_core::redaction::redact(&text),
                    "truncated": size > PREVIEW_TEXT_BYTES,
                })
                .to_string(),
            )
        }
        Some("image") if a.mime == "image/svg+xml" => {
            // Never the raw SVG: the same allowlist rewrite as a thumb.
            match k2_core::overlay::thumbs::make(real, &a.mime, k2_core::overlay::thumbs::PX_LARGE) {
                Ok(t) => CliResponse::ok_json(
                    serde_json::json!({
                        "ok": true,
                        "kind": "image",
                        "mime": t.mime,
                        "name": a.name,
                        "size": size,
                        "state": state,
                        "sanitized": true,
                        "width": t.width,
                        "height": t.height,
                        "base64": base64::engine::general_purpose::STANDARD.encode(&t.bytes),
                    })
                    .to_string(),
                ),
                Err(e) => thumb_error(e),
            }
        }
        Some(kind) => {
            if size > PREVIEW_BINARY_MAX {
                return error_json(
                    "413 Payload Too Large",
                    "preview_too_large",
                    format!("previews stop at {} MB; download it with mode=range", PREVIEW_BINARY_MAX / (1024 * 1024)),
                );
            }
            match std::fs::read(real) {
                Ok(bytes) => CliResponse::ok_json(
                    serde_json::json!({
                        "ok": true,
                        "kind": kind,
                        "mime": a.mime,
                        "name": a.name,
                        "size": size,
                        "state": state,
                        "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                    })
                    .to_string(),
                ),
                Err(e) => error_json("500 Internal Server Error", "io", e),
            }
        }
        None => error_json("415 Unsupported Media Type", "no_preview", "this file type has no preview; download it"),
    }
}

fn thumb_error(e: k2_core::overlay::thumbs::ThumbError) -> CliResponse {
    use k2_core::overlay::thumbs::ThumbError;
    let status = match &e {
        ThumbError::Unsupported(_) | ThumbError::Bad(_) => "415 Unsupported Media Type",
        ThumbError::TooLarge(_) => "413 Payload Too Large",
        ThumbError::Io(_) => "500 Internal Server Error",
    };
    error_json(status, e.code(), e.hint())
}

/// `mode=thumb` (thread-images-v1): an image attachment's thumbnail, from
/// the cache when the file is unchanged since it was made.
fn thumb(project_id: &str, a: &ThreadAttachment, real: &Path, meta: &std::fs::Metadata, px: u32) -> CliResponse {
    use k2_core::overlay::thumbs;
    if !thumbs::is_image_mime(&a.mime) {
        return error_json("415 Unsupported Media Type", "no_thumbnail", "this file isn't an image; open it or download it");
    }
    let key = thumbs::cache_key(project_id, &a.path, meta.len(), att::modified_ms(meta), px);
    let dir = thumbs::cache_dir();
    let t = match thumbs::cache_get(&dir, &key) {
        Some(t) => t,
        None => {
            // TA14: at most two thumbnails are made at once, daemon-wide.
            let Some(_slot) = thumbs::DecodeSlot::try_take() else {
                return busy();
            };
            match thumbs::make(real, &a.mime, px) {
                Ok(t) => {
                    thumbs::cache_put(&dir, &key, &t, thumbs::CACHE_MAX_BYTES);
                    t
                }
                Err(e) => return thumb_error(e),
            }
        }
    };
    let unchanged = meta.len() == a.size && att::modified_ms(meta) == a.modified_at;
    let mut v = serde_json::json!({
        "ok": true,
        "kind": "image",
        "mime": t.mime,
        "name": a.name,
        "size": meta.len(),
        "state": if unchanged { att::STATE_OK } else { att::STATE_CHANGED },
        "width": t.width,
        "height": t.height,
        "px": px,
        "base64": base64::engine::general_purpose::STANDARD.encode(&t.bytes),
    });
    if t.sanitized {
        v["sanitized"] = serde_json::json!(true);
    }
    CliResponse::ok_json(v.to_string())
}

fn read_prefix(path: &Path, n: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(n);
    f.take(n as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

fn range(params: &HashMap<String, String>, real: &Path) -> CliResponse {
    let offset: u64 = match opt_param(params, "offset").map(|v| v.trim().parse()) {
        Some(Ok(v)) => v,
        Some(Err(_)) => return error_json("400 Bad Request", "usage", "offset must be a byte offset"),
        None => 0,
    };
    let len: u64 = match opt_param(params, "len").map(|v| v.trim().parse()) {
        Some(Ok(v)) => v,
        Some(Err(_)) => return error_json("400 Bad Request", "usage", "len must be a byte count"),
        None => RANGE_DEFAULT,
    };
    if len == 0 || len > RANGE_MAX {
        return error_json("400 Bad Request", "usage", format!("len is 1..={RANGE_MAX}"));
    }
    match k2_core::fs_commands::read_file_range(&real.to_string_lossy(), offset, len) {
        Ok((bytes, size)) => {
            let eof = offset.saturating_add(bytes.len() as u64) >= size;
            CliResponse::ok_json(
                serde_json::json!({
                    "ok": true,
                    "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                    "len": bytes.len() as u64,
                    "offset": offset,
                    "size": size,
                    "eof": eof,
                })
                .to_string(),
            )
        }
        Err(e) => error_json("400 Bad Request", "usage", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_kinds() {
        assert_eq!(preview_kind("image/png"), Some("image"));
        for m in ["image/bmp", "image/heif", "image/heic", "image/tiff", "image/svg+xml", "image/gif", "image/webp"] {
            assert_eq!(preview_kind(m), Some("image"), "{m}");
        }
        assert_eq!(preview_kind("application/pdf"), Some("pdf"));
        assert_eq!(preview_kind("text/markdown"), Some("text"));
        assert_eq!(preview_kind("text/plain"), Some("text"));
        assert_eq!(preview_kind("application/json"), Some("text"));
        assert_eq!(preview_kind("application/zip"), None);
        assert_eq!(preview_kind("application/octet-stream"), None);
    }

    fn attachment(name: &str, mime: &str) -> ThreadAttachment {
        ThreadAttachment {
            kind: "file".into(),
            path: format!("media/{name}"),
            name: name.into(),
            size: 1,
            mime: mime.into(),
            modified_at: 1,
            sha256: None,
            line: None,
            line_end: None,
            workspace: None,
        }
    }

    #[test]
    fn an_unknown_stored_type_is_served_as_its_name_says() {
        // Sent before the media types were in the table.
        for (name, want) in [
            ("clip.webm", "video/webm"),
            ("clip.m4v", "video/mp4"),
            ("clip.ogv", "video/ogg"),
            ("song.mp3", "audio/mpeg"),
            ("song.m4a", "audio/mp4"),
            ("song.flac", "audio/flac"),
            ("song.opus", "audio/ogg"),
            ("pic.avif", "image/avif"),
            ("fav.ico", "image/x-icon"),
        ] {
            assert_eq!(served_mime(&attachment(name, "application/octet-stream")).as_deref(), Some(want), "{name}");
            assert_eq!(served_mime(&attachment(name, "")).as_deref(), Some(want), "{name} (no stored type)");
        }
        // A stored type always wins: never re-typed by a name.
        assert_eq!(served_mime(&attachment("page.mp4", "text/html")), None);
        assert_eq!(served_mime(&attachment("clip.mp4", "video/mp4")), None);
        // An unknown name stays unknown.
        assert_eq!(served_mime(&attachment("blob.xyz", "application/octet-stream")), None);
    }

    #[test]
    fn an_untyped_active_or_document_type_stays_octet_stream() {
        // An old or crafted untyped file named as a page, a picture that is
        // markup, data or a document is never served as that type.
        for name in ["page.html", "page.htm", "x.svg", "feed.xml", "data.json", "run.js", "doc.pdf"] {
            for stored in ["application/octet-stream", ""] {
                let a = attachment(name, stored);
                assert_eq!(served_mime(&a), None, "{name} stored {stored:?}");
                let served = ThreadAttachment { mime: served_mime(&a).unwrap_or_else(|| a.mime.clone()), ..a.clone() };
                assert_eq!(door_mime(&served), "application/octet-stream", "{name} stored {stored:?}");
            }
        }
        // Every type the by-name upgrade may give is passive media.
        for m in PASSIVE_BY_NAME {
            assert!(m.starts_with("image/") || m.starts_with("video/") || m.starts_with("audio/"), "{m}");
            assert!(!m.contains("svg") && !m.contains("xml"), "{m}");
        }
        // A typed attachment keeps its type at the door.
        assert_eq!(door_mime(&attachment("clip.webm", "video/webm")), "video/webm");
    }

    #[test]
    fn preview_kinds_take_the_new_image_types() {
        for m in ["image/avif", "image/x-icon", "image/vnd.microsoft.icon"] {
            assert_eq!(preview_kind(m), Some("image"), "{m}");
        }
        for m in ["video/mp4", "audio/mpeg"] {
            assert_eq!(preview_kind(m), None, "{m}: played from the transfer door, never a base64 preview");
        }
    }

    #[test]
    fn unreadable_attachments_are_dropped_not_passed_through() {
        let mut doc = serde_json::json!({ "id": "x", "attachments": [{ "kind": "file", "path": 3 }] });
        rewrite_doc(&mut doc, None, &Viewer::Full, true);
        assert!(doc.get("attachments").is_none(), "{doc}");
    }

    #[test]
    fn a_missing_root_reads_as_gone() {
        let a = ThreadAttachment {
            kind: "file".into(),
            path: "a.md".into(),
            name: "a.md".into(),
            size: 1,
            mime: "text/markdown".into(),
            modified_at: 1,
            sha256: None,
            line: Some(3),
            line_end: None,
            workspace: None,
        };
        let v = view_list(None, std::slice::from_ref(&a), &Viewer::Full, true);
        assert_eq!(v[0]["state"], "gone");
        assert_eq!(v[0]["line"], 3);
        let v = view_list(None, std::slice::from_ref(&a), &Viewer::Full, false);
        assert_eq!(v[0]["state"], "ok", "a post-time frame says ok");
    }

    #[test]
    fn a_person_may_download_an_agent_view_has_no_flag() {
        let a = ThreadAttachment {
            kind: "file".into(),
            path: "a.md".into(),
            name: "a.md".into(),
            size: 1,
            mime: "text/markdown".into(),
            modified_at: 1,
            sha256: None,
            line: None,
            line_end: None,
            workspace: None,
        };
        let v = view_list(None, std::slice::from_ref(&a), &Viewer::Full, false);
        assert_eq!(v[0]["canDownload"], serde_json::json!(true), "a person may save what they may open: {}", v[0]);
        let v = view_list(None, std::slice::from_ref(&a), &Viewer::Agent, false);
        assert!(v[0].get("canDownload").is_none(), "an agent's view is unchanged: {}", v[0]);
        assert_eq!(v[0]["state"], "ok");
        assert_eq!(v[0]["name"], "a.md");
    }
}

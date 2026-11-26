//! The link preview picture door (`prd-link-previews-v1` §5.3):
//! `GET /cli/thread/link-preview-image?addr=<addr>&id=<docId>` →
//! `{ok, mime, width, height, ref, base64}` (the attachment door's
//! `mode=thumb` keys).
//!
//! - Thread read rights: the Thread is resolved for this caller and read
//!   through `authorize_read`; the message is looked up IN that Thread
//!   (`get_thread_doc(conversation, id)`), so a reader of one Thread can't
//!   fetch another Thread's picture by its doc id.
//! - No App catalog row in v1: an App pass never reaches it (and is
//!   refused here again).
//! - 404 `no_image` when the message has no picture, is deleted, or isn't
//!   in this Thread.

use super::super::*;
use base64::Engine as _;

pub(crate) const ROUTE: &str = "/cli/thread/link-preview-image";

fn no_image() -> CliResponse {
    error_json("404 Not Found", "no_image", "this message has no link preview picture")
}

pub(crate) fn handle_get(params: &HashMap<String, String>) -> CliResponse {
    if request_skin().is_some() {
        return error_json("403 Forbidden", "link_preview_refused", "App passes can't read link preview pictures");
    }
    let addr = opt_param(params, "addr")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| opt_param(params, "conversationId"))
        .unwrap_or_default();
    let id = opt_param(params, "id").unwrap_or_default();
    if addr.trim().is_empty() || id.trim().is_empty() {
        return usage("missing addr or id (the message's doc id)");
    }
    let principal = crate::caller_workspace::principal_from_params(params);
    let resolved = match resolve_thread_addr(&addr) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if let Err(e) = authorize_read(principal.as_ref(), &resolved) {
        return e;
    }
    let doc = match overlay::get_thread_doc(&resolved.conversation_id, id.trim()) {
        Ok(Some(d)) => d,
        Ok(None) => return no_image(),
        Err(e) => return error_json("500 Internal Server Error", "store", e),
    };
    if doc.deleted {
        return no_image();
    }
    let Some(img) = doc.link_preview.as_ref().and_then(|p| p.image.clone()) else { return no_image() };
    let bytes = match overlay::link_preview_image(&doc.id) {
        Ok(Some(b)) => b,
        Ok(None) => return no_image(),
        Err(e) => return error_json("500 Internal Server Error", "store", e),
    };
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "mime": img.mime,
            "width": img.width,
            "height": img.height,
            "ref": img.reference,
            "base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
        })
        .to_string(),
    )
}
